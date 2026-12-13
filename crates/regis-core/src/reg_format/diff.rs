use serde::{Deserialize, Serialize};

use crate::{
    RegPath, RegResult, RegValue,
    path::fold_name,
    snapshot::{KeySnapshot, state::RegistryImage},
};

use super::{RegDocument, RegOperation};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiffKind {
    Added,
    Modified,
    Deleted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiffChange {
    KeyAdded,
    KeyDeleted,
    ValueAdded(RegValue),
    ValueModified { before: RegValue, after: RegValue },
    ValueDeleted(RegValue),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffEntry {
    pub path: RegPath,
    pub change: DiffChange,
}

impl DiffEntry {
    pub fn kind(&self) -> DiffKind {
        match self.change {
            DiffChange::KeyAdded | DiffChange::ValueAdded(_) => DiffKind::Added,
            DiffChange::KeyDeleted | DiffChange::ValueDeleted(_) => DiffKind::Deleted,
            DiffChange::ValueModified { .. } => DiffKind::Modified,
        }
    }

    pub fn value_name(&self) -> Option<&str> {
        match &self.change {
            DiffChange::KeyAdded | DiffChange::KeyDeleted => None,
            DiffChange::ValueAdded(value) | DiffChange::ValueDeleted(value) => Some(&value.name),
            DiffChange::ValueModified { after, .. } => Some(&after.name),
        }
    }

    pub fn reversed(&self) -> Self {
        let change = match &self.change {
            DiffChange::KeyAdded => DiffChange::KeyDeleted,
            DiffChange::KeyDeleted => DiffChange::KeyAdded,
            DiffChange::ValueAdded(value) => DiffChange::ValueDeleted(value.clone()),
            DiffChange::ValueDeleted(value) => DiffChange::ValueAdded(value.clone()),
            DiffChange::ValueModified { before, after } => DiffChange::ValueModified {
                before: after.clone(),
                after: before.clone(),
            },
        };
        Self {
            path: self.path.clone(),
            change,
        }
    }
}

/// Supply complete snapshots of affected subtrees; an absent key/value means it does not exist.
pub fn compute_import_diff(
    current: &[KeySnapshot],
    import: &RegDocument,
) -> RegResult<Vec<DiffEntry>> {
    let before = RegistryImage::from_snapshots(current)?;
    let mut after = before.clone();
    after.apply(import)?;
    Ok(before.diff(&after).entries)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportPreview {
    pub changes: Vec<DiffEntry>,
    /// Local edits that would be overwritten, not automatically resolved.
    pub conflicts: Vec<DiffEntry>,
}

pub fn compute_three_way_import_diff(
    base: &[KeySnapshot],
    current: &[KeySnapshot],
    import: &RegDocument,
) -> RegResult<ImportPreview> {
    let base = RegistryImage::from_snapshots(base)?;
    let current = RegistryImage::from_snapshots(current)?;
    let mut desired = base.clone();
    desired.apply(import)?;
    let local_changes = base.diff(&current);
    let conflicts = local_changes
        .entries
        .into_iter()
        .filter(|entry| {
            import
                .operations
                .iter()
                .any(|operation| touches(operation, entry))
                && !same_target(&current, &desired, entry)
        })
        .collect();
    let mut after = current.clone();
    after.apply(import)?;
    Ok(ImportPreview {
        changes: current.diff(&after).entries,
        conflicts,
    })
}

fn touches(operation: &RegOperation, entry: &DiffEntry) -> bool {
    match operation {
        RegOperation::DeleteKey { path } => entry.path.is_within(path),
        RegOperation::SetValue { path, value } => {
            if entry.value_name().is_none() {
                path.is_within(&entry.path)
            } else {
                path == &entry.path
                    && entry
                        .value_name()
                        .is_some_and(|name| fold_name(name) == fold_name(&value.name))
            }
        }
        RegOperation::DeleteValue { path, name } => {
            path == &entry.path
                && entry
                    .value_name()
                    .is_some_and(|value| fold_name(value) == fold_name(name))
        }
        RegOperation::CreateKey { path } => {
            entry.value_name().is_none() && path.is_within(&entry.path)
        }
    }
}

fn same_target(left: &RegistryImage, right: &RegistryImage, entry: &DiffEntry) -> bool {
    match entry.value_name() {
        Some(name) => {
            let name = fold_name(name);
            let left = left.keys.get(&entry.path).and_then(|v| v.get(&name));
            let right = right.keys.get(&entry.path).and_then(|v| v.get(&name));
            match (left, right) {
                (Some(left), Some(right)) => left.data.same_bytes(&right.data),
                (None, None) => true,
                _ => false,
            }
        }
        None => left.keys.contains_key(&entry.path) == right.keys.contains_key(&entry.path),
    }
}

pub(crate) fn diff_document(entries: &[DiffEntry]) -> RegDocument {
    let mut deleted_keys = Vec::new();
    let mut created_keys = Vec::new();
    let mut values = Vec::new();
    for entry in entries {
        let path = entry.path.clone();
        match &entry.change {
            DiffChange::KeyAdded => created_keys.push(path),
            DiffChange::KeyDeleted => deleted_keys.push(path),
            DiffChange::ValueAdded(value) | DiffChange::ValueModified { after: value, .. } => {
                values.push(RegOperation::SetValue {
                    path,
                    value: value.clone(),
                });
            }
            DiffChange::ValueDeleted(value) => values.push(RegOperation::DeleteValue {
                path,
                name: value.name.clone(),
            }),
        }
    }
    deleted_keys.sort_by_key(|path| std::cmp::Reverse(path.components().len()));
    created_keys.sort_by_key(|path| path.components().len());
    // Do not re-create deleted keys via .reg value-section headers.
    values.retain(|operation| {
        !deleted_keys
            .iter()
            .any(|path| operation.path().is_within(path))
    });
    let operations = deleted_keys
        .into_iter()
        .map(|path| RegOperation::DeleteKey { path })
        .chain(
            created_keys
                .into_iter()
                .map(|path| RegOperation::CreateKey { path }),
        )
        .chain(values)
        .collect();
    RegDocument { operations }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RegValueData, reg_format::parse_reg};

    fn snapshot(n: u32) -> KeySnapshot {
        KeySnapshot::new(
            RegPath::parse(r"HKCU\Test").unwrap(),
            vec![RegValue::new("X", RegValueData::Dword(n))],
            vec![],
        )
        .unwrap()
    }

    #[test]
    fn import_preview_respects_order_and_reports_three_kinds() {
        let import = parse_reg(b"Windows Registry Editor Version 5.00\n[HKCU\\Test]\n\"X\"=dword:2\n\"Y\"=hex:ff\n[-HKCU\\Gone]").unwrap();
        let gone = KeySnapshot::new(RegPath::parse(r"HKCU\Gone").unwrap(), vec![], vec![]).unwrap();
        let diff = compute_import_diff(&[snapshot(1), gone], &import).unwrap();
        for kind in [DiffKind::Added, DiffKind::Modified, DiffKind::Deleted] {
            assert!(diff.iter().any(|entry| entry.kind() == kind));
        }
        let cancel = parse_reg(
            b"Windows Registry Editor Version 5.00\n[HKCU\\Test]\n\"X\"=dword:2\n\"X\"=dword:1",
        )
        .unwrap();
        assert!(
            compute_import_diff(&[snapshot(1)], &cancel)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn three_way_conflicts_do_not_overwrite_local_edits_silently() {
        let import =
            parse_reg(b"Windows Registry Editor Version 5.00\n[HKCU\\Test]\n\"X\"=dword:3")
                .unwrap();
        let preview =
            compute_three_way_import_diff(&[snapshot(1)], &[snapshot(2)], &import).unwrap();
        assert_eq!(preview.conflicts.len(), 1);
        assert!(
            compute_three_way_import_diff(&[snapshot(1)], &[snapshot(3)], &import)
                .unwrap()
                .conflicts
                .is_empty()
        );
    }

    #[test]
    fn parent_deletion_conflicts_with_new_local_descendants() {
        let base = snapshot(1);
        let current = KeySnapshot::new(
            base.path().clone(),
            base.values().to_vec(),
            vec![KeySnapshot::new(base.path().join("New").unwrap(), vec![], vec![]).unwrap()],
        )
        .unwrap();
        let import = RegDocument {
            operations: vec![RegOperation::DeleteKey {
                path: base.path().clone(),
            }],
        };
        assert_eq!(
            compute_three_way_import_diff(&[base], &[current], &import)
                .unwrap()
                .conflicts
                .len(),
            1
        );
    }
}
