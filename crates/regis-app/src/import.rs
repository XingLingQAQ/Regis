use crate::{AppResult, reader::DisplayReader};
use regis_core::{CanonicalPath, tx::CapturedState};
use regis_core::{
    RegError,
    reg_format::{RegDocument, RegOperation},
    tx::{RawValue, WriteOperation},
};
use std::collections::{BTreeMap, BTreeSet};

pub fn plan(reader: &DisplayReader, document: &RegDocument) -> AppResult<Vec<WriteOperation>> {
    let mut operations = Vec::new();
    let mut created = BTreeSet::new();
    let mut values = BTreeMap::<(CanonicalPath, Vec<u16>), bool>::new();
    let mut deleted = Vec::new();
    for directive in &document.operations {
        let path = reader.resolve_legacy(directive.path())?;
        match directive {
            RegOperation::CreateKey { .. } => {
                let mut missing = Vec::new();
                let mut ancestor = Some(path);
                while let Some(path) = ancestor {
                    if created.contains(&path) {
                        break;
                    }
                    let deleted_scope = deleted.iter().any(|root| path.is_within(root));
                    if !deleted_scope {
                        match reader.raw.get_key_meta(&path) {
                            Ok(_) => break,
                            Err(RegError::NotFound(_)) => {}
                            Err(error) => return Err(error.into()),
                        }
                    }
                    ancestor = path.parent();
                    missing.push(path);
                }
                for path in missing.into_iter().rev() {
                    created.insert(path.clone());
                    operations.push(WriteOperation::CreateKey { path });
                }
            }
            RegOperation::DeleteKey { .. } => {
                if !created.contains(&path) {
                    if deleted.iter().any(|root| path.is_within(root)) {
                        continue;
                    }
                    match reader.raw.get_key_meta(&path) {
                        Err(RegError::NotFound(_)) => continue,
                        Err(error) => return Err(error.into()),
                        Ok(_) => {}
                    }
                }
                values.retain(|(p, _), _| !p.is_within(&path));
                created.retain(|p| !p.is_within(&path));
                deleted.push(path.clone());
                operations.push(WriteOperation::DeleteKey { path });
            }
            RegOperation::SetValue { value, .. } => {
                let name = value.name.encode_utf16().collect::<Vec<_>>();
                values.insert(
                    (path.clone(), regis_core::path::canonical_fold(&name)),
                    true,
                );
                operations.push(WriteOperation::SetValue {
                    path,
                    value: RawValue {
                        name,
                        data: value.data.clone(),
                    },
                });
            }
            RegOperation::DeleteValue { name, .. } => {
                let name = name.encode_utf16().collect::<Vec<_>>();
                let key = (path.clone(), regis_core::path::canonical_fold(&name));
                let exists = match values.get(&key) {
                    Some(present) => *present,
                    None if created.contains(&path)
                        || deleted.iter().any(|root| path.is_within(root)) =>
                    {
                        false
                    }
                    None => match reader.raw.read_value(&path, &name) {
                        Ok(_) => true,
                        Err(RegError::NotFound(_)) => false,
                        Err(error) => return Err(error.into()),
                    },
                };
                if exists {
                    values.insert(key, false);
                    operations.push(WriteOperation::DeleteValue { path, name });
                }
            }
        }
    }
    for operation in &operations {
        operation.validate()?;
    }
    Ok(operations)
}

/// Limit the confirmed image to exactly the roots checked by the write pipeline.
/// Never substitute a fresh capture for an already reviewed image.
pub(crate) fn scope(state: &CapturedState, op: &WriteOperation) -> Result<CapturedState, RegError> {
    let roots = op.paths().into_iter().cloned().collect::<Vec<_>>();
    if roots
        .iter()
        .any(|p| !state.roots.iter().any(|r| p.is_within(r)))
    {
        return Err(RegError::Conflict(
            "Operation outside confirmed scope".into(),
        ));
    }
    let inside = |path: &CanonicalPath| roots.iter().any(|r| path.is_within(r));
    let mut image = state.clone();
    image.keys.retain(|k| inside(&k.path));
    image.losses.acl.retain(inside);
    image.losses.last_write_time.retain(inside);
    image.losses.unreadable_subtrees.retain(|l| inside(&l.path));
    image.roots = roots;
    image.normalize()?;
    Ok(image)
}

/// Replace only a successfully committed operation's scope with its verified
/// postimage. Other parts of the reviewed baseline must remain unchanged.
pub(crate) fn advance(state: &mut CapturedState, after: &CapturedState) -> Result<(), RegError> {
    let outside = |path: &CanonicalPath| !after.roots.iter().any(|r| path.is_within(r));
    state.keys.retain(|k| outside(&k.path));
    state.keys.extend_from_slice(&after.keys);
    state.losses.acl.retain(outside);
    state.losses.acl.extend_from_slice(&after.losses.acl);
    state.losses.last_write_time.retain(outside);
    state
        .losses
        .last_write_time
        .extend_from_slice(&after.losses.last_write_time);
    state
        .losses
        .unreadable_subtrees
        .retain(|l| outside(&l.path));
    state
        .losses
        .unreadable_subtrees
        .extend_from_slice(&after.losses.unreadable_subtrees);
    state.normalize()
}

/// Creating, deleting, or renaming a child key updates its direct parent's
/// Win32 last-write timestamp. Refresh only that parent timestamp in the
/// planned baseline without overwriting values, ACLs, or class metadata.
pub(crate) fn refresh_parent_times(
    state: &mut CapturedState,
    backend: &dyn regis_core::RegReadBackend,
    operation: &WriteOperation,
) -> Result<(), RegError> {
    if !matches!(
        operation,
        WriteOperation::CreateKey { .. }
            | WriteOperation::DeleteKey { .. }
            | WriteOperation::RenameKey { .. }
    ) {
        return Ok(());
    }
    for path in operation.paths() {
        let Some(parent) = path.parent() else {
            continue;
        };
        if let Some(key) = state.keys.iter_mut().find(|k| k.path == parent)
            && key.last_write_time.is_some()
        {
            let meta = backend.get_key_meta(&parent)?;
            if meta.class_name == key.class_name {
                key.last_write_time = Some(meta.last_write_filetime);
            }
        }
    }
    Ok(())
}

pub(crate) fn roots(operations: &[WriteOperation]) -> Vec<CanonicalPath> {
    let mut roots: Vec<_> = operations
        .iter()
        .flat_map(WriteOperation::paths)
        .cloned()
        .collect();
    roots.sort();
    roots.dedup();
    let all = roots.clone();
    roots.retain(|p| !all.iter().any(|parent| parent != p && p.is_within(parent)));
    roots
}

pub(crate) fn preflight(
    before: &CapturedState,
    operations: &[WriteOperation],
) -> Result<(), RegError> {
    let mut state = before.clone();
    for op in operations {
        if let WriteOperation::CreateKey { path } = op
            && let Some(parent) = path.parent()
            && state.roots.iter().any(|root| parent.is_within(root))
            && !state.keys.iter().any(|key| key.path == parent)
        {
            return Err(RegError::NotFound(parent.to_string()));
        }
        state = state.project(op)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use regis_backend::MemoryBackend;
    use regis_core::{CanonicalRoot, RegBackend, RegReadBackend, RegValueData, RegView};

    #[test]
    fn refresh_parent_times_updates_only_direct_parent_timestamp() {
        let backend = MemoryBackend::new();
        let root = CanonicalRoot::Hku("S-1-5-21-1-2-3-1000".into());
        backend.mount_root(root.clone()).unwrap();
        let parent = CanonicalPath::new(root, RegView::Bits64, vec![])
            .unwrap()
            .join(&"Software".encode_utf16().collect::<Vec<_>>())
            .unwrap();
        let child = parent
            .join(&"Child".encode_utf16().collect::<Vec<_>>())
            .unwrap();
        backend.create_key(&parent).unwrap();
        backend
            .set_value(
                &parent,
                &RawValue {
                    name: "Keep".encode_utf16().collect(),
                    data: RegValueData::Dword(7),
                },
            )
            .unwrap();
        let mut baseline = backend.capture(std::slice::from_ref(&parent)).unwrap();
        let original_values = baseline.keys[0].values.clone();
        baseline.keys[0].last_write_time = Some(1);

        backend.create_key(&child).unwrap();
        let live_meta = backend.get_key_meta(&parent).unwrap();
        refresh_parent_times(
            &mut baseline,
            &backend,
            &WriteOperation::CreateKey { path: child },
        )
        .unwrap();

        assert_eq!(
            baseline.keys[0].last_write_time,
            Some(live_meta.last_write_filetime)
        );
        assert_eq!(baseline.keys[0].values, original_values);
    }
}
