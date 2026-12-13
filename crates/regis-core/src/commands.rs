//! Commands shared by input adapters and the application layer.
//! Task and focus identities are deliberately generic, keeping this module
//! independent of the native renderer, its window types, and platform handles.
use crate::{RegType, RegValue, RegValueData, model::PrivilegeLevel};

/// A result keeps its original identity, separate from the string painted in the row.
/// None means the key itself; Some(vec![]) is the unnamed registry value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResultTarget {
    pub path: crate::CanonicalPath,
    pub value_name: Option<Vec<u16>>,
}

impl ResultTarget {
    pub fn key(path: &crate::CanonicalPath) -> Self {
        Self {
            path: path.clone(),
            value_name: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchSelectionItem {
    pub path: String,
    pub value_name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApplicationCommand<Task, Focus> {
    SearchFiltered {
        request: SearchRequest,
        filters: SearchFilters,
    },
    StopSearch,
    Navigate(String),
    NavigateResult {
        target: Option<ResultTarget>,
        new_tab: bool,
    },
    NavigateToValue {
        path: String,
        name: String,
    },
    Refresh,
    Back,
    Forward,
    Up,
    ToggleMirrorHive,
    ToggleMirrorWow64,
    SetWow64View(bool),
    ToggleBookmark,
    NewTab,
    OpenTab(String),
    CloseTab(u64),
    SwitchTab(u64),
    ExpandTreeNode(String),
    SelectValue(usize),
    ApplyValueEdit {
        path: String,
        value: RegValue,
    },
    DeleteValue {
        path: String,
        name: String,
    },
    CreateKey {
        path: String,
        name: String,
        initial_value: Option<RegValue>,
    },
    CreateValue {
        path: String,
        name: String,
        reg_type: RegType,
        data: Option<RegValueData>,
    },
    RenameKey {
        path: String,
        name: String,
    },
    RenameValue {
        path: String,
        name: String,
        new_name: String,
    },
    Undo,
    Redo,
    RunSearch(SearchRequest),
    ApproveMcp(u64),
    RejectMcp(u64),
    ToggleReadOnly,
    TogglePro,
    ToggleRecord,
    OpenRecordings,
    ToggleRehearsal,
    ExportFormat {
        path: String,
        format: ExportFormat,
    },
    RequestExportPreview {
        path: String,
        format: ExportFormat,
    },
    RunLinter,
    RunBloat,
    CancelTool(Task),
    TakeSnapshot,
    CompareSnapshot(u64),
    ApplyRecipe(String),
    SendMcp(String),
    CopyMcpToken,
    CopyText(String),
    PasteText(Focus),
    ToggleWatch(String),
    RollbackHistory(u64),
    RollbackAll,
    ExportUndo,
    SetPrivilege(PrivilegeLevel),
    ToggleMcp,
    SetMcpPolicy(McpPolicy),
    ToggleMcpTool(String),
    TakeOwnership(String),
    ConfirmDanger(u64),
    CancelConfirmation(u64),
    CloseWindow,
    MinimizeWindow,
    MaximizeWindow,
    ConfirmRisk {
        request_id: u64,
        choice: ConfirmationChoice,
    },
    Confirmed {
        command: Box<ApplicationCommand<Task, Focus>>,
        choice: ConfirmationChoice,
    },
    RequestImport,
    CommitImport,
    DeleteKey(String),
    ExportKeyReg(String),
    ScanKeyLinter(String),
    AnalyzeKeyBloat(String),
    DuplicateTab(u64),
    CloseOtherTabs(u64),
    CloseTabsToRight(u64),
    LoadInstalledApps,
    SelectApp(String),
    ScanPortableApp(String),
    RefreshAppFilter,
    ExportAppReg(String),
    LocateFile(String),
    JumpClsid(String),
    BatchDeleteSearchResults(Vec<SearchSelectionItem>),
    BatchExportSearchResults(Vec<SearchSelectionItem>),
    PreviewFindReplace {
        find: String,
        replace: String,
        case_sensitive: bool,
        targets: Vec<SearchSelectionItem>,
    },
    ApplyFindReplace {
        find: String,
        replace: String,
        case_sensitive: bool,
        targets: Vec<SearchSelectionItem>,
    },
    CopySubkey(String),
    CopyValues {
        path: String,
        names: Vec<String>,
    },
    PasteToKey(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    Reg,
    Cmd,
    PowerShell,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum McpPolicy {
    ReadOnly,
    HumanInTheLoop,
    SafePaths,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchScope {
    All,
    Keys,
    Names,
    Data,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SearchRange {
    #[default]
    All,
    Hive,
    CurrentKey,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchFilters {
    pub range: SearchRange,
    pub keys: bool,
    pub names: bool,
    pub data: bool,
    pub reg_type: Option<RegType>,
    pub modified_within_days: Option<u32>,
    pub case_sensitive: bool,
}
impl Default for SearchFilters {
    fn default() -> Self {
        Self {
            range: SearchRange::All,
            keys: true,
            names: true,
            data: true,
            reg_type: None,
            modified_within_days: None,
            case_sensitive: false,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchRequest {
    pub query: String,
    pub scope: SearchScope,
    pub regex: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfirmationChoice {
    pub tier: crate::shield::RiskTier,
    pub typed_name: Option<String>,
    pub backup_hive: bool,
    pub suppress_t1: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_headless_adapter_does_not_need_a_renderer_or_window() {
        type Headless = ApplicationCommand<(), ()>;
        let command = Headless::CancelConfirmation(42);
        assert_eq!(command, Headless::CancelConfirmation(42));
        let filters = SearchFilters::default();
        assert!(filters.keys && filters.names && filters.data);
    }
}
