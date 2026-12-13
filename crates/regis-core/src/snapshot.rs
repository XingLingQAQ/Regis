mod patch;
pub(crate) mod state;
pub use patch::{PatchOperation, PatchRecord};

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::{
    RegError, RegPath, RegResult, RegValue,
    path::fold_name,
    reg_format::{DiffEntry, RegDocument, export_reg_v5},
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "SnapshotFields", into = "SnapshotFields")]
pub struct KeySnapshot {
    path: RegPath,
    values: Vec<RegValue>,
    children: Vec<KeySnapshot>,
}

#[derive(Serialize, Deserialize)]
struct SnapshotFields {
    path: RegPath,
    values: Vec<RegValue>,
    children: Vec<KeySnapshot>,
}

impl KeySnapshot {
    pub fn new(path: RegPath, values: Vec<RegValue>, children: Vec<Self>) -> RegResult<Self> {
        let mut names = BTreeSet::new();
        for value in &values {
            if value.name.contains('\0') || !names.insert(fold_name(&value.name)) {
                return Err(RegError::Conflict(format!(
                    "invalid or duplicate value name at {path}: {:?}",
                    value.name
                )));
            }
        }
        let mut paths = BTreeSet::new();
        for child in &children {
            if child.path.parent().as_ref() != Some(&path) || !paths.insert(child.path.clone()) {
                return Err(RegError::Conflict(format!(
                    "child {} is not a unique direct child of {path}",
                    child.path
                )));
            }
        }
        Ok(Self {
            path,
            values,
            children,
        })
    }

    pub fn path(&self) -> &RegPath {
        &self.path
    }
    pub fn values(&self) -> &[RegValue] {
        &self.values
    }
    pub fn children(&self) -> &[Self] {
        &self.children
    }

    pub fn to_document(&self) -> RegDocument {
        let mut operations = vec![crate::reg_format::RegOperation::CreateKey {
            path: self.path.clone(),
        }];
        operations.extend(self.values.iter().cloned().map(|value| {
            crate::reg_format::RegOperation::SetValue {
                path: self.path.clone(),
                value,
            }
        }));
        for child in &self.children {
            operations.extend(child.to_document().operations);
        }
        RegDocument { operations }
    }
}

impl TryFrom<SnapshotFields> for KeySnapshot {
    type Error = RegError;
    fn try_from(fields: SnapshotFields) -> RegResult<Self> {
        Self::new(fields.path, fields.values, fields.children)
    }
}
impl From<KeySnapshot> for SnapshotFields {
    fn from(snapshot: KeySnapshot) -> Self {
        Self {
            path: snapshot.path,
            values: snapshot.values,
            children: snapshot.children,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotDiff {
    pub entries: Vec<DiffEntry>,
}

impl SnapshotDiff {
    /// Snapshots cover registry data and empty keys, not ACLs or last-write timestamps.
    pub fn between(before: &[KeySnapshot], after: &[KeySnapshot]) -> RegResult<Self> {
        let roots = |snapshots: &[KeySnapshot]| {
            snapshots
                .iter()
                .map(|s| s.path.clone())
                .collect::<BTreeSet<_>>()
        };
        let scope = roots(before);
        if scope != roots(after)
            || scope.iter().any(|path| {
                let mut ancestor = path.parent();
                while let Some(parent) = ancestor {
                    if scope.contains(&parent) {
                        return true;
                    }
                    ancestor = parent.parent();
                }
                false
            })
        {
            return Err(RegError::Conflict(
                "snapshot comparison requires the same disjoint capture roots".into(),
            ));
        }
        Ok(state::RegistryImage::from_snapshots(before)?
            .diff(&state::RegistryImage::from_snapshots(after)?))
    }

    pub fn forward_patch(&self) -> RegDocument {
        crate::reg_format::diff_document(&self.entries)
    }

    pub fn reverse_patch(&self) -> RegDocument {
        let reverse: Vec<_> = self.entries.iter().map(DiffEntry::reversed).collect();
        crate::reg_format::diff_document(&reverse)
    }
}

#[derive(Debug, Default)]
pub struct SessionRecorder {
    records: Vec<PatchRecord>,
}

impl SessionRecorder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(&mut self, record: PatchRecord) {
        self.records.push(record);
    }

    pub fn records(&self) -> &[PatchRecord] {
        &self.records
    }

    pub fn configuration_patch(&self) -> RegDocument {
        let mut operations = Vec::new();
        for record in self.records.iter().filter(|r| keep_record(r)) {
            operations.extend(record.forward_patch().operations.iter().cloned());
        }
        RegDocument { operations }
    }

    pub fn uninstall_patch(&self) -> RegDocument {
        let mut operations = Vec::new();
        for record in self.records.iter().rev().filter(|r| keep_record(r)) {
            operations.extend(record.reverse_patch().operations.iter().cloned());
        }
        RegDocument { operations }
    }

    pub fn export_configuration(&self) -> RegResult<String> {
        export_reg_v5(&self.configuration_patch())
    }
    pub fn export_uninstall(&self) -> RegResult<String> {
        export_reg_v5(&self.uninstall_patch())
    }
}

// The forward and reverse operations are paired. Filtering individual
// descendants would make an ancestor deletion irreversible.
fn keep_record(record: &PatchRecord) -> bool {
    record
        .forward_patch()
        .operations
        .iter()
        .chain(&record.reverse_patch().operations)
        .any(|op| !is_telemetry_path(op.path()))
}

pub fn is_telemetry_path(path: &RegPath) -> bool {
    let parts: Vec<String> = path
        .components()
        .iter()
        .map(|part| part.to_ascii_lowercase())
        .collect();
    parts
        .iter()
        .any(|part| matches!(part.as_str(), "muicache" | "userassist" | "diagnostics"))
        || parts.windows(2).any(|pair| {
            matches!(pair[0].as_str(), "sessionmanager" | "session manager")
                && pair[1] == "memory management"
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RegValueData, reg_format::DiffKind};

    #[test]
    fn snapshot_diff_tracks_empty_keys_and_raw_data() {
        let path = RegPath::parse(r"HKCU\Acme").unwrap();
        let before = KeySnapshot::new(
            path.clone(),
            vec![RegValue::new("", RegValueData::Sz(vec![0xD800]))],
            vec![],
        )
        .unwrap();
        let after = KeySnapshot::new(
            path.clone(),
            vec![RegValue::new("", RegValueData::Sz(vec![0xD800, 0]))],
            vec![KeySnapshot::new(path.join("Empty").unwrap(), vec![], vec![]).unwrap()],
        )
        .unwrap();
        let diff = SnapshotDiff::between(std::slice::from_ref(&before), &[after]).unwrap();
        assert_eq!(
            diff.entries
                .iter()
                .filter(|e| e.kind() == DiffKind::Modified)
                .count(),
            1
        );
        let mut image =
            state::RegistryImage::from_snapshots(std::slice::from_ref(&before)).unwrap();
        image.apply(&diff.forward_patch()).unwrap();
        image.apply(&diff.reverse_patch()).unwrap();
        assert!(
            image
                .diff(&state::RegistryImage::from_snapshots(&[before]).unwrap())
                .entries
                .is_empty()
        );
    }

    #[test]
    fn partial_snapshots_require_equal_disjoint_scopes() {
        let leaf =
            KeySnapshot::new(RegPath::parse(r"HKCU\Acme\Leaf").unwrap(), vec![], vec![]).unwrap();
        let parent = KeySnapshot::new(leaf.path().parent().unwrap(), vec![], vec![]).unwrap();
        assert!(SnapshotDiff::between(std::slice::from_ref(&leaf), &[]).is_err());
        let overlapping = [parent, leaf.clone()];
        assert!(SnapshotDiff::between(&overlapping, &overlapping).is_err());
        let both = std::slice::from_ref(&leaf);
        assert!(
            SnapshotDiff::between(both, both)
                .unwrap()
                .entries
                .is_empty()
        );
    }

    #[test]
    fn unicode_expansions_do_not_merge_sibling_keys_or_values() {
        let path = RegPath::parse(r"HKCU\Acme").unwrap();
        let sharp = path.join("ß").unwrap();
        let pair = path.join("SS").unwrap();
        assert_ne!(sharp, pair);
        let image = KeySnapshot::new(
            path.clone(),
            vec![
                RegValue::new("ß", RegValueData::Dword(1)),
                RegValue::new("SS", RegValueData::Dword(2)),
            ],
            vec![
                KeySnapshot::new(sharp, vec![], vec![]).unwrap(),
                KeySnapshot::new(pair, vec![], vec![]).unwrap(),
            ],
        )
        .unwrap();
        let state = state::RegistryImage::from_snapshots(&[image]).unwrap();
        let copy = state.snapshot(&path).unwrap();
        assert_eq!(copy.children().len(), 2);
        assert_eq!(copy.values().len(), 2);
        assert_eq!(path.join("é").unwrap(), path.join("É").unwrap());
    }

    #[test]
    fn recorder_keeps_full_inverse_of_parent_deletion() {
        let path = RegPath::parse(r"HKCU\Acme").unwrap();
        let child = KeySnapshot::new(
            path.join("Diagnostics").unwrap(),
            vec![RegValue::new("customer", RegValueData::Sz(vec![0xD800, 0]))],
            vec![],
        )
        .unwrap();
        let before = [KeySnapshot::new(path.clone(), vec![], vec![child]).unwrap()];
        let mut recorder = SessionRecorder::new();
        recorder.record(
            PatchRecord::prepare(1, "delete", PatchOperation::DeleteKey { path }, &before).unwrap(),
        );
        let original = state::RegistryImage::from_snapshots(&before).unwrap();
        let mut image = original.clone();
        image.apply(&recorder.configuration_patch()).unwrap();
        assert!(!image.diff(&original).entries.is_empty());
        image.apply(&recorder.uninstall_patch()).unwrap();
        assert!(image.diff(&original).entries.is_empty());
    }

    #[test]
    fn duplicate_names_and_bad_child_edges_are_rejected() {
        let path = RegPath::parse(r"HKCU\Acme").unwrap();
        assert!(
            KeySnapshot::new(
                path.clone(),
                vec![
                    RegValue::new("A", RegValueData::Dword(1)),
                    RegValue::new("a", RegValueData::Dword(2))
                ],
                vec![]
            )
            .is_err()
        );
        let json = r#"{"path":"HKCU\\Acme","values":[],"children":[{"path":"HKCU\\Else","values":[],"children":[]}]}"#;
        assert!(serde_json::from_str::<KeySnapshot>(json).is_err());
    }

    #[test]
    fn recorder_filters_noise_and_reverses_repeated_edits() {
        let path = RegPath::parse(r"HKCU\Acme").unwrap();
        let before = KeySnapshot::new(path.clone(), vec![], vec![]).unwrap();
        let first = PatchRecord::prepare(
            1,
            "set",
            PatchOperation::SetValue {
                path: path.clone(),
                value: RegValue::new("X", RegValueData::Dword(1)),
            },
            std::slice::from_ref(&before),
        )
        .unwrap();
        let mut image =
            state::RegistryImage::from_snapshots(std::slice::from_ref(&before)).unwrap();
        image.apply(first.forward_patch()).unwrap();
        let second = PatchRecord::prepare(
            2,
            "set again",
            PatchOperation::SetValue {
                path: path.clone(),
                value: RegValue::new("X", RegValueData::Dword(2)),
            },
            &[image.snapshot(&path).unwrap()],
        )
        .unwrap();
        let noise_path = RegPath::parse(r"HKCU\Software\Explorer\UserAssist").unwrap();
        let noise = PatchRecord::prepare(
            3,
            "noise",
            PatchOperation::SetValue {
                path: noise_path.clone(),
                value: RegValue::new("N", RegValueData::Dword(99)),
            },
            &[KeySnapshot::new(noise_path, vec![], vec![]).unwrap()],
        )
        .unwrap();
        let mut recorder = SessionRecorder::new();
        recorder.record(first);
        recorder.record(second);
        recorder.record(noise);
        assert!(
            recorder
                .configuration_patch()
                .operations
                .iter()
                .all(|op| !is_telemetry_path(op.path()))
        );
        image.apply(&recorder.configuration_patch()).unwrap();
        image.apply(&recorder.uninstall_patch()).unwrap();
        assert!(
            image
                .diff(&state::RegistryImage::from_snapshots(&[before]).unwrap())
                .entries
                .is_empty()
        );
        assert!(!is_telemetry_path(&path.join("DiagnosticsBackup").unwrap()));
    }
}
