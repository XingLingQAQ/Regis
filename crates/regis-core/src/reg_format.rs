mod diff;
mod export;
mod parser;

use serde::{Deserialize, Serialize};

use crate::{RegPath, RegValue};

pub(crate) use diff::diff_document;
pub use diff::{
    DiffChange, DiffEntry, DiffKind, ImportPreview, compute_import_diff,
    compute_three_way_import_diff,
};
pub use export::{export_powershell, export_reg_exe, export_reg_v5, export_reg_v5_utf16};
pub use parser::{parse_reg, parse_reg_v5};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct RegDocument {
    pub operations: Vec<RegOperation>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RegOperation {
    CreateKey { path: RegPath },
    DeleteKey { path: RegPath },
    SetValue { path: RegPath, value: RegValue },
    DeleteValue { path: RegPath, name: String },
}

impl RegOperation {
    pub fn path(&self) -> &RegPath {
        match self {
            Self::CreateKey { path }
            | Self::DeleteKey { path }
            | Self::SetValue { path, .. }
            | Self::DeleteValue { path, .. } => path,
        }
    }
}
