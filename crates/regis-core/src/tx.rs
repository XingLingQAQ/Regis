use crate::{
    RegError, RegResult, RegValueData,
    model::UndoLossReport,
    path::{CanonicalPath, canonical_fold},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub mod draft;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawValue {
    pub name: Vec<u16>,
    pub data: RegValueData,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyImage {
    pub path: CanonicalPath,
    pub values: Vec<RawValue>,
    pub acl: Option<Vec<u8>>,
    pub last_write_time: Option<u64>,
    pub class_name: Vec<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapturedState {
    pub roots: Vec<CanonicalPath>,
    pub keys: Vec<KeyImage>,
    pub losses: UndoLossReport,
}

impl CapturedState {
    pub fn normalize(&mut self) -> RegResult<()> {
        self.roots.sort();
        self.keys.sort_by(|a, b| a.path.cmp(&b.path));
        for key in &mut self.keys {
            key.values.sort_by_key(|v| canonical_fold(&v.name));
        }
        self.losses.acl.sort();
        self.losses.acl.dedup();
        self.losses.last_write_time.sort();
        self.losses.last_write_time.dedup();
        self.losses
            .unreadable_subtrees
            .sort_by(|a, b| a.path.cmp(&b.path));
        self.validate_normalized()
    }

    /// Validate the on-disk ordering without cloning value payloads, security
    /// descriptors or class data. Sorting and validation share the same rules.
    pub(crate) fn validate_normalized(&self) -> RegResult<()> {
        if !self.roots.is_sorted()
            || !self.keys.iter().is_sorted_by(|a, b| a.path < b.path)
            || !self.losses.acl.iter().is_sorted_by(|a, b| a < b)
            || !self
                .losses
                .last_write_time
                .iter()
                .is_sorted_by(|a, b| a < b)
            || !self
                .losses
                .unreadable_subtrees
                .iter()
                .is_sorted_by(|a, b| a.path <= b.path)
        {
            return Err(RegError::Conflict(
                "snapshot is not in canonical order".into(),
            ));
        }
        for (i, root) in self.roots.iter().enumerate() {
            root.validate()?;
            if self.roots[..i]
                .iter()
                .any(|other| root.is_within(other) || other.is_within(root))
            {
                return Err(RegError::Conflict("capture roots overlap".into()));
            }
        }
        let contains =
            |path: &CanonicalPath| self.keys.binary_search_by(|k| k.path.cmp(path)).is_ok();
        for key in &self.keys {
            key.path.validate()?;
            if !self.roots.iter().any(|root| key.path.is_within(root)) {
                return Err(RegError::Conflict(format!(
                    "out-of-scope snapshot key: {}",
                    key.path
                )));
            }
            if !key
                .values
                .iter()
                .map(|v| canonical_fold(&v.name))
                .is_sorted_by(|a, b| a < b)
            {
                return Err(RegError::Conflict(format!(
                    "duplicate or unordered snapshot value at {}",
                    key.path
                )));
            }
            if !self.roots.contains(&key.path)
                && key.path.parent().is_some_and(|parent| !contains(&parent))
            {
                return Err(RegError::Conflict(format!(
                    "snapshot is missing the parent of {}",
                    key.path
                )));
            }
        }
        for loss in &self.losses.unreadable_subtrees {
            let root = self
                .roots
                .iter()
                .find(|root| loss.path.is_within(root))
                .ok_or_else(|| {
                    RegError::Conflict("unreadable subtree is outside capture scope".into())
                })?;
            if !contains(root) {
                return Err(RegError::UnknownTarget(root.to_string()));
            }
        }
        Ok(())
    }

    pub fn same_data(&self, other: &Self) -> bool {
        self.roots == other.roots
            && self.losses.unreadable_subtrees == other.losses.unreadable_subtrees
            && self.keys.len() == other.keys.len()
            && self.keys.iter().zip(&other.keys).all(|(a, b)| {
                a.path == b.path
                    && a.class_name == b.class_name
                    && a.values.len() == b.values.len()
                    && a.values.iter().zip(&b.values).all(|(a, b)| {
                        canonical_fold(&a.name) == canonical_fold(&b.name)
                            && a.data.same_bytes(&b.data)
                    })
            })
    }

    pub fn size(&self) -> CaptureSize {
        CaptureSize {
            keys: self.keys.len(),
            bytes: self
                .keys
                .iter()
                .map(|k| {
                    (k.path.subkey.len() * 2
                        + k.class_name.len() * 2
                        + k.acl.as_ref().map_or(0, Vec::len)) as u64
                        + k.values
                            .iter()
                            .map(|v| (v.name.len() * 2 + v.data.raw_len()) as u64)
                            .sum::<u64>()
                })
                .sum(),
        }
    }

    /// Validate all portable requirements before replacing even the first root.
    /// Timestamps may be read-only on the backend, unlike missing security data.
    pub fn validate_for_restore(&self) -> RegResult<()> {
        if self.roots.is_empty() || self.roots.iter().any(|root| root.parent().is_none()) {
            return Err(RegError::Unsupported(
                "cannot replace a registry root".into(),
            ));
        }
        if !self.losses.unreadable_subtrees.is_empty()
            || !self.losses.acl.is_empty()
            || self
                .keys
                .iter()
                .any(|key| key.acl.as_ref().is_none_or(Vec::is_empty))
        {
            return Err(RegError::Unsupported(
                "cannot replace a partial tree or a tree with unknown security descriptors".into(),
            ));
        }
        self.validate_normalized()
    }

    /// Validate a v1 Prepared event without constructing a second copy of the
    /// whole subtree for one value. The caller already checked both canonical
    /// images and the exact scope against the operation.
    pub(crate) fn matches_projection(
        &self,
        op: &WriteOperation,
        desired: &Self,
    ) -> RegResult<bool> {
        let (path, name, replacement) = match op {
            WriteOperation::SetValue { path, value } => (path, &value.name, Some(value)),
            WriteOperation::DeleteValue { path, name } => (path, name, None),
            _ => return Ok(self.project(op)? == *desired),
        };
        if self.roots != desired.roots
            || self.losses != desired.losses
            || self.keys.len() != desired.keys.len()
        {
            return Ok(false);
        }
        let Ok(i) = self.keys.binary_search_by(|k| k.path.cmp(path)) else {
            return Ok(false);
        };
        let a = &self.keys[i];
        let b = &desired.keys[i];
        if a.path != b.path
            || a.acl != b.acl
            || a.last_write_time != b.last_write_time
            || a.class_name != b.class_name
            || self.keys[..i] != desired.keys[..i]
            || self.keys[i + 1..] != desired.keys[i + 1..]
        {
            return Ok(false);
        }
        let folded = canonical_fold(name);
        let found = a
            .values
            .binary_search_by(|v| canonical_fold(&v.name).cmp(&folded));
        if replacement.is_none() && found.is_err() {
            return Ok(false);
        }
        let index = found.unwrap_or_else(|idx| idx);
        let suffix = index + usize::from(found.is_ok());
        // Compare the expected concatenation by reference, including exact
        // UTF-16 name spelling, data variants, metadata, and unchanged values.
        Ok(a.values[..index]
            .iter()
            .chain(replacement)
            .chain(&a.values[suffix..])
            .eq(&b.values))
    }

    /// Simulate a change within this capture's scope, without touching the backend.
    /// The caller must check any parent outside the captured roots separately.
    pub fn project(&self, operation: &WriteOperation) -> RegResult<Self> {
        operation.validate()?;
        let mut after = self.clone();
        match operation {
            WriteOperation::SetValue { path, value } => {
                let key = after.key_mut(path)?;
                key.values
                    .retain(|v| canonical_fold(&v.name) != canonical_fold(&value.name));
                key.values.push(value.clone());
            }
            WriteOperation::DeleteValue { path, name } => {
                let key = after.key_mut(path)?;
                let length = key.values.len();
                key.values
                    .retain(|v| canonical_fold(&v.name) != canonical_fold(name));
                if key.values.len() == length {
                    return Err(RegError::NotFound(format!("value at {path}")));
                }
            }
            WriteOperation::CreateKey { path } => {
                if after.keys.iter().any(|k| &k.path == path) {
                    return Err(RegError::Conflict(format!("key exists: {path}")));
                }
                after.keys.push(KeyImage {
                    path: path.clone(),
                    values: vec![],
                    acl: None,
                    last_write_time: None,
                    class_name: vec![],
                });
            }
            WriteOperation::DeleteKey { path } => {
                after.key_mut(path)?;
                after.keys.retain(|k| !k.path.is_within(path));
                after.losses.acl.retain(|p| !p.is_within(path));
                after.losses.last_write_time.retain(|p| !p.is_within(path));
                after
                    .losses
                    .unreadable_subtrees
                    .retain(|loss| !loss.path.is_within(path));
            }
            WriteOperation::RenameKey { source, target } => {
                after.key_mut(source)?;
                if after.keys.iter().any(|k| &k.path == target) {
                    return Err(RegError::Conflict(format!(
                        "rename destination exists: {target}"
                    )));
                }
                let rebase = |path: &mut CanonicalPath| {
                    if path.is_within(source) {
                        let suffix = &path.subkey[source.subkey.len()..];
                        *path = CanonicalPath {
                            subkey: [target.subkey.as_slice(), suffix].concat(),
                            ..target.clone()
                        };
                    }
                };
                for key in &mut after.keys {
                    rebase(&mut key.path);
                }
                for path in after
                    .losses
                    .acl
                    .iter_mut()
                    .chain(&mut after.losses.last_write_time)
                {
                    rebase(path);
                }
                for loss in &mut after.losses.unreadable_subtrees {
                    rebase(&mut loss.path);
                }
            }
        }
        after.normalize()?;
        Ok(after)
    }

    fn key_mut(&mut self, path: &CanonicalPath) -> RegResult<&mut KeyImage> {
        self.keys
            .iter_mut()
            .find(|k| &k.path == path)
            .ok_or_else(|| RegError::NotFound(path.to_string()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureSize {
    pub keys: usize,
    pub bytes: u64,
}
impl CaptureSize {
    pub const fn is_large(self) -> bool {
        self.keys > 10_000 || self.bytes > 64 * 1024 * 1024
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum WriteOperation {
    SetValue {
        path: CanonicalPath,
        value: RawValue,
    },
    DeleteValue {
        path: CanonicalPath,
        name: Vec<u16>,
    },
    CreateKey {
        path: CanonicalPath,
    },
    DeleteKey {
        path: CanonicalPath,
    },
    RenameKey {
        source: CanonicalPath,
        target: CanonicalPath,
    },
}

impl WriteOperation {
    pub fn paths(&self) -> Vec<&CanonicalPath> {
        match self {
            Self::SetValue { path, .. }
            | Self::DeleteValue { path, .. }
            | Self::CreateKey { path }
            | Self::DeleteKey { path } => vec![path],
            Self::RenameKey { source, target } => vec![source, target],
        }
    }

    pub fn validate(&self) -> RegResult<()> {
        for path in self.paths() {
            path.validate()?;
        }
        match self {
            Self::CreateKey { path } | Self::DeleteKey { path } if path.subkey.is_empty() => Err(
                RegError::InvalidPath("cannot create or delete a canonical root".into()),
            ),
            Self::RenameKey { source, target }
                if source.parent().is_none()
                    || source.parent() != target.parent()
                    || source == target =>
            {
                Err(RegError::InvalidPath(
                    "rename requires distinct sibling keys in the same root and view".into(),
                ))
            }
            _ => Ok(()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UndoRecord {
    pub id: u64,
    pub operation: WriteOperation,
    pub before: CapturedState,
    pub after: CapturedState,
    pub loss_report: UndoLossReport,
    pub large_subtree: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UndoConflictPolicy {
    Abort,
    ForceUndo,
    Skip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UndoOutcome {
    Undone(u64),
    Skipped(u64),
}

#[derive(Debug, Default)]
pub struct UndoStack {
    records: BTreeMap<u64, UndoRecord>,
    rebased_parent_times: BTreeMap<u64, BTreeSet<CanonicalPath>>,
}
impl UndoStack {
    pub fn len(&self) -> usize {
        self.records.len()
    }
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
    pub fn records(&self) -> impl DoubleEndedIterator<Item = &UndoRecord> {
        self.records.values()
    }
    pub fn get(&self, id: u64) -> RegResult<&UndoRecord> {
        self.records.get(&id).ok_or(RegError::UndoNotFound(id))
    }
    pub(crate) fn push(&mut self, record: UndoRecord) {
        self.records.insert(record.id, record);
    }
    pub(crate) fn matches_postimage(&self, id: u64, current: &CapturedState) -> bool {
        let Some(record) = self.records.get(&id) else {
            return false;
        };
        let Some(rebased) = self.rebased_parent_times.get(&id) else {
            return current == &record.after;
        };
        if rebased.is_empty() {
            return current == &record.after;
        }
        current.roots == record.after.roots
            && current.losses == record.after.losses
            && current.keys.len() == record.after.keys.len()
            && current
                .keys
                .iter()
                .zip(&record.after.keys)
                .all(|(live, recorded)| {
                    live.path == recorded.path
                        && live.values == recorded.values
                        && live.acl == recorded.acl
                        && live.class_name == recorded.class_name
                        && (live.last_write_time == recorded.last_write_time
                            || (rebased.contains(&live.path)
                                && live.last_write_time.is_some()
                                && recorded.last_write_time.is_some()))
                })
    }
    // Replayed from a durable Finished event. Only the nearest overlapping
    // record with this exact prior image may acquire the new write time.
    pub(crate) fn rebase_after_restore(
        &mut self,
        expected: &CapturedState,
        actual: &CapturedState,
        parent_time_losses: &[CanonicalPath],
    ) {
        if !expected.same_data(actual)
            || expected.losses != actual.losses
            || !expected.losses.acl.is_empty()
            || !expected.losses.unreadable_subtrees.is_empty()
            || !expected.keys.iter().zip(&actual.keys).all(|(a, b)| {
                a.acl.is_some()
                    && a.acl == b.acl
                    && a.last_write_time.is_some()
                    && b.last_write_time.is_some()
            })
        {
            return;
        }
        let Some(previous) = self.records.values_mut().rev().find(|record| {
            record.after.roots.iter().any(|old| {
                expected
                    .roots
                    .iter()
                    .any(|root| root.is_within(old) || old.is_within(root))
            })
        }) else {
            return;
        };
        let in_roots = |roots: &[CanonicalPath], path: &CanonicalPath| {
            roots.iter().any(|root| path.is_within(root))
        };
        let losses_within = |losses: &UndoLossReport, roots: &[CanonicalPath]| UndoLossReport {
            acl: losses
                .acl
                .iter()
                .filter(|p| in_roots(roots, p))
                .cloned()
                .collect(),
            last_write_time: losses
                .last_write_time
                .iter()
                .filter(|p| in_roots(roots, p))
                .cloned()
                .collect(),
            unreadable_subtrees: losses
                .unreadable_subtrees
                .iter()
                .filter(|p| in_roots(roots, &p.path))
                .cloned()
                .collect(),
        };
        let expected_within_prev = expected
            .roots
            .iter()
            .all(|root| in_roots(&previous.after.roots, root));
        let prev_within_expected = previous
            .after
            .roots
            .iter()
            .all(|old| in_roots(&expected.roots, old));
        if expected_within_prev {
            let matching_indices: Vec<usize> = previous
                .after
                .keys
                .iter()
                .enumerate()
                .filter_map(|(idx, key)| in_roots(&expected.roots, &key.path).then_some(idx))
                .collect();
            if matching_indices.len() == expected.keys.len()
                && matching_indices
                    .iter()
                    .zip(&expected.keys)
                    .all(|(&idx, exp)| previous.after.keys[idx] == *exp)
                && losses_within(&previous.after.losses, &expected.roots) == expected.losses
            {
                for (&idx, act) in matching_indices.iter().zip(&actual.keys) {
                    let prev_path = &previous.after.keys[idx].path;
                    let expected_image = &previous.after.keys[idx];
                    if !previous.before.roots.contains(prev_path)
                        && let Some(before_key) = previous
                            .before
                            .keys
                            .iter_mut()
                            .find(|k| &k.path == prev_path && *k == expected_image)
                    {
                        before_key.last_write_time = act.last_write_time;
                    }
                    previous.after.keys[idx].last_write_time = act.last_write_time;
                }
                for parent in parent_time_losses {
                    if !in_roots(&expected.roots, parent)
                        && expected
                            .roots
                            .iter()
                            .any(|root| root.parent().as_ref() == Some(parent))
                        && previous.after.keys.iter().any(|k| &k.path == parent)
                    {
                        self.rebased_parent_times
                            .entry(previous.id)
                            .or_default()
                            .insert(parent.clone());
                    }
                }
            }
        } else if prev_within_expected {
            let exp_in_prev: Vec<&KeyImage> = expected
                .keys
                .iter()
                .filter(|key| in_roots(&previous.after.roots, &key.path))
                .collect();
            let act_in_prev: Vec<&KeyImage> = actual
                .keys
                .iter()
                .filter(|key| in_roots(&previous.after.roots, &key.path))
                .collect();
            if exp_in_prev.len() == previous.after.keys.len()
                && act_in_prev.len() == previous.after.keys.len()
                && exp_in_prev
                    .iter()
                    .zip(&previous.after.keys)
                    .all(|(exp, prev)| *exp == prev)
                && losses_within(&expected.losses, &previous.after.roots) == previous.after.losses
            {
                for (prev, act) in previous.after.keys.iter_mut().zip(act_in_prev) {
                    prev.last_write_time = act.last_write_time;
                }
            }
        }
    }
    pub(crate) fn remove(&mut self, id: u64) {
        self.records.remove(&id);
        self.rebased_parent_times.remove(&id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn capture_validation_rejects_duplicates_overlapping_scopes_and_incomplete_edges() {
        use crate::{
            RegBackend,
            path::{CanonicalRoot, RegView},
            pipeline::tests::{MemoryBackend, path},
        };
        let b = MemoryBackend::seeded();
        let base = b.capture(&[path(r"Software\Acme")]).unwrap();
        let mut duplicate = base.clone();
        duplicate.keys.push(duplicate.keys[0].clone());
        assert!(duplicate.normalize().is_err());
        let mut names = base.clone();
        names.keys[0].values = vec![
            RawValue {
                name: vec![65],
                data: RegValueData::Dword(1),
            },
            RawValue {
                name: vec![97],
                data: RegValueData::Dword(2),
            },
        ];
        assert!(names.normalize().is_err());
        let mut overlap = base.clone();
        overlap.roots.push(path("Software"));
        assert!(overlap.normalize().is_err());
        let mut edge = base.clone();
        edge.keys[0].path = path(r"Software\Acme\Missing\Child");
        assert!(edge.normalize().is_err());
        let mut outside = base;
        outside.keys[0].path = CanonicalPath::new(
            CanonicalRoot::Hklm,
            RegView::Bits32,
            r"Software\Acme".encode_utf16().collect(),
        )
        .unwrap();
        assert!(outside.normalize().is_err());
    }

    #[test]
    fn projection_moves_loss_locations_but_preserves_original_loss_report() {
        use crate::{
            RegBackend,
            model::UnreadableSubtree,
            pipeline::tests::{MemoryBackend, path},
        };
        let backend = MemoryBackend::seeded();
        let source = path(r"Software\Acme");
        let target = path(r"Software\Renamed");
        let mut before = backend.capture(std::slice::from_ref(&source)).unwrap();
        before.losses.unreadable_subtrees.push(UnreadableSubtree {
            path: source.join(&[88]).unwrap(),
            reason: "access denied".into(),
        });
        before.losses.acl.push(source.clone());
        before.losses.last_write_time.push(source.clone());
        before.normalize().unwrap();
        let deleted = before
            .project(&WriteOperation::DeleteKey {
                path: source.clone(),
            })
            .unwrap();
        assert!(deleted.keys.is_empty());
        assert!(deleted.losses.is_empty());
        before.roots.push(target.clone());
        before.normalize().unwrap();
        let renamed = before
            .project(&WriteOperation::RenameKey {
                source: source.clone(),
                target: target.clone(),
            })
            .unwrap();
        assert_eq!(renamed.losses.acl, std::slice::from_ref(&target));
        assert_eq!(
            renamed.losses.last_write_time,
            std::slice::from_ref(&target)
        );
        assert!(
            renamed.losses.unreadable_subtrees[0]
                .path
                .is_within(&target)
        );
        assert!(before.losses.unreadable_subtrees[0].path.is_within(&source));
        let mut uncertain = renamed.clone();
        uncertain.losses.unreadable_subtrees.clear();
        assert!(!renamed.same_data(&uncertain));
    }

    #[test]
    fn large_capture_thresholds_are_strict() {
        assert!(
            !CaptureSize {
                keys: 10_000,
                bytes: 64 * 1024 * 1024
            }
            .is_large()
        );
        assert!(
            CaptureSize {
                keys: 10_001,
                bytes: 0
            }
            .is_large()
        );
        assert!(
            CaptureSize {
                keys: 0,
                bytes: 64 * 1024 * 1024 + 1
            }
            .is_large()
        );
    }
}
