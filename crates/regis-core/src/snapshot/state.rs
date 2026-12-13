use std::collections::{BTreeMap, BTreeSet};

use crate::{
    Hive, RegError, RegPath, RegResult, RegValue,
    path::fold_name,
    reg_format::{DiffChange, DiffEntry, RegDocument, RegOperation},
};

use super::{KeySnapshot, SnapshotDiff};

#[derive(Debug, Clone)]
pub(crate) struct RegistryImage {
    pub(crate) keys: BTreeMap<RegPath, BTreeMap<String, RegValue>>,
}

impl RegistryImage {
    pub(crate) fn from_snapshots(snapshots: &[KeySnapshot]) -> RegResult<Self> {
        let mut image = Self {
            keys: BTreeMap::new(),
        };
        for hive in [
            Hive::Hklm,
            Hive::Hkcu,
            Hive::Hkcr,
            Hive::Hku,
            Hive::Hkcc,
            Hive::NativeNt,
            Hive::OfflineHive,
        ] {
            image.keys.insert(RegPath::root(hive), BTreeMap::new());
        }
        let mut seen = BTreeSet::new();
        for snapshot in snapshots {
            image.add_snapshot(snapshot, &mut seen)?;
        }
        Ok(image)
    }

    fn add_snapshot(
        &mut self,
        snapshot: &KeySnapshot,
        seen: &mut BTreeSet<RegPath>,
    ) -> RegResult<()> {
        if !seen.insert(snapshot.path.clone()) {
            return Err(RegError::Conflict(format!(
                "overlapping snapshots at {}",
                snapshot.path
            )));
        }
        self.ensure_key(&snapshot.path);
        self.keys.insert(
            snapshot.path.clone(),
            snapshot
                .values
                .iter()
                .map(|v| (fold_name(&v.name), v.clone()))
                .collect(),
        );
        for child in &snapshot.children {
            self.add_snapshot(child, seen)?;
        }
        Ok(())
    }

    fn ensure_key(&mut self, path: &RegPath) {
        self.keys.entry(path.clone()).or_default();
        let mut ancestor = path.parent();
        while let Some(path) = ancestor {
            self.keys.entry(path.clone()).or_default();
            ancestor = path.parent();
        }
    }

    pub(crate) fn apply(&mut self, document: &RegDocument) -> RegResult<()> {
        for operation in &document.operations {
            match operation {
                RegOperation::CreateKey { path } => self.ensure_key(path),
                RegOperation::DeleteKey { path } => {
                    if path.subkey().is_empty() {
                        return Err(RegError::InvalidPath("cannot delete a hive root".into()));
                    }
                    self.keys.retain(|key, _| !key.is_within(path));
                }
                RegOperation::SetValue { path, value } => {
                    if value.name.contains('\0') {
                        return Err(RegError::parse("value name contains NUL"));
                    }
                    self.ensure_key(path);
                    self.keys
                        .get_mut(path)
                        .expect("ensure_key inserted key")
                        .insert(fold_name(&value.name), value.clone());
                }
                RegOperation::DeleteValue { path, name } => {
                    if let Some(values) = self.keys.get_mut(path) {
                        values.remove(&fold_name(name));
                    }
                }
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn snapshot(&self, path: &RegPath) -> RegResult<KeySnapshot> {
        let values = self
            .keys
            .get(path)
            .ok_or_else(|| RegError::NotFound(path.to_string()))?;
        let children = self
            .keys
            .keys()
            .filter(|child| child.parent().as_ref() == Some(path))
            .map(|child| self.snapshot(child))
            .collect::<RegResult<Vec<_>>>()?;
        KeySnapshot::new(path.clone(), values.values().cloned().collect(), children)
    }

    pub(crate) fn diff(&self, after: &Self) -> SnapshotDiff {
        let paths: BTreeSet<_> = self.keys.keys().chain(after.keys.keys()).collect();
        let mut entries = Vec::new();
        for path in paths {
            let before_values = self.keys.get(path);
            let after_values = after.keys.get(path);
            match (before_values, after_values) {
                (None, Some(_)) => entries.push(DiffEntry {
                    path: path.clone(),
                    change: DiffChange::KeyAdded,
                }),
                (Some(_), None) => entries.push(DiffEntry {
                    path: path.clone(),
                    change: DiffChange::KeyDeleted,
                }),
                _ => {}
            }
            let names: BTreeSet<_> = before_values
                .into_iter()
                .flat_map(|v| v.keys())
                .chain(after_values.into_iter().flat_map(|v| v.keys()))
                .collect();
            for name in names {
                let before = before_values.and_then(|v| v.get(name));
                let after = after_values.and_then(|v| v.get(name));
                let change = match (before, after) {
                    (None, Some(value)) => DiffChange::ValueAdded(value.clone()),
                    (Some(value), None) => DiffChange::ValueDeleted(value.clone()),
                    (Some(before), Some(after)) if !before.data.same_bytes(&after.data) => {
                        DiffChange::ValueModified {
                            before: before.clone(),
                            after: after.clone(),
                        }
                    }
                    _ => continue,
                };
                entries.push(DiffEntry {
                    path: path.clone(),
                    change,
                });
            }
        }
        SnapshotDiff { entries }
    }

    pub(crate) fn rename_key(&mut self, path: &RegPath, new_name: &str) -> RegResult<()> {
        if new_name.is_empty() || new_name.contains('\\') {
            return Err(RegError::InvalidPath(
                "rename needs a single key component".into(),
            ));
        }
        let parent = path
            .parent()
            .ok_or_else(|| RegError::InvalidPath("cannot rename a hive root".into()))?;
        let target = parent.join(new_name)?;
        if !self.keys.contains_key(path) {
            return Err(RegError::NotFound(path.to_string()));
        }
        if self.keys.contains_key(&target) {
            return Err(RegError::Conflict(format!(
                "rename destination exists: {target}"
            )));
        }
        let old_depth = path.components().len();
        let moved = self
            .keys
            .iter()
            .filter(|(key, _)| key.is_within(path))
            .map(|(key, values)| {
                let relative = key.components()[old_depth..].join(r"\");
                let destination = if relative.is_empty() {
                    target.clone()
                } else {
                    target.join(&relative)?
                };
                Ok((destination, values.clone()))
            })
            .collect::<RegResult<Vec<_>>>()?;
        self.keys.retain(|key, _| !key.is_within(path));
        self.keys.extend(moved);
        Ok(())
    }
}
