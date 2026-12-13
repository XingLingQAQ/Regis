use serde::{Deserialize, Serialize};

use crate::{
    RegError, RegPath, RegResult, RegValue,
    path::fold_name,
    reg_format::{RegDocument, RegOperation, export_reg_v5},
    snapshot::{KeySnapshot, state::RegistryImage},
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PatchOperation {
    SetValue { path: RegPath, value: RegValue },
    DeleteValue { path: RegPath, name: String },
    CreateKey { path: RegPath },
    DeleteKey { path: RegPath },
    RenameKey { path: RegPath, new_name: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PatchRecord {
    id: u64,
    description: String,
    operation: PatchOperation,
    forward: RegDocument,
    reverse: RegDocument,
}

impl PatchRecord {
    /// Capture before applying; deleted/renamed subtrees must be complete.
    pub fn prepare(
        id: u64,
        description: impl Into<String>,
        operation: PatchOperation,
        before: &[KeySnapshot],
    ) -> RegResult<Self> {
        let image = RegistryImage::from_snapshots(before)?;
        let mut after = image.clone();
        match &operation {
            PatchOperation::SetValue { path, value } => {
                if !image.keys.contains_key(path) {
                    return Err(RegError::NotFound(path.to_string()));
                }
                after.apply(&RegDocument {
                    operations: vec![RegOperation::SetValue {
                        path: path.clone(),
                        value: value.clone(),
                    }],
                })?;
            }
            PatchOperation::DeleteValue { path, name } => {
                if !image
                    .keys
                    .get(path)
                    .is_some_and(|values| values.contains_key(&fold_name(name)))
                {
                    return Err(RegError::NotFound(format!(r"{path}\{name}")));
                }
                after.apply(&RegDocument {
                    operations: vec![RegOperation::DeleteValue {
                        path: path.clone(),
                        name: name.clone(),
                    }],
                })?;
            }
            PatchOperation::CreateKey { path } => {
                if image.keys.contains_key(path) {
                    return Err(RegError::Conflict(format!("key already exists: {path}")));
                }
                after.apply(&RegDocument {
                    operations: vec![RegOperation::CreateKey { path: path.clone() }],
                })?;
            }
            PatchOperation::DeleteKey { path } => {
                if !image.keys.contains_key(path) {
                    return Err(RegError::NotFound(path.to_string()));
                }
                after.apply(&RegDocument {
                    operations: vec![RegOperation::DeleteKey { path: path.clone() }],
                })?;
            }
            PatchOperation::RenameKey { path, new_name } => after.rename_key(path, new_name)?,
        }
        let diff = image.diff(&after);
        Ok(Self {
            id,
            description: description.into(),
            operation,
            forward: diff.forward_patch(),
            reverse: diff.reverse_patch(),
        })
    }

    pub const fn id(&self) -> u64 {
        self.id
    }
    pub fn description(&self) -> &str {
        &self.description
    }
    pub fn operation(&self) -> &PatchOperation {
        &self.operation
    }
    pub fn forward_patch(&self) -> &RegDocument {
        &self.forward
    }
    pub fn reverse_patch(&self) -> &RegDocument {
        &self.reverse
    }
    pub fn export_reverse_reg(&self) -> RegResult<String> {
        export_reg_v5(&self.reverse)
    }
}
