use super::draft::InspectorDraft;
use crate::{Point, WorkspaceOptions, theme};
use regis_core::{RegType, RegValue, model::PrivilegeLevel};
use std::collections::BTreeSet;

pub use regis_core::commands::{
    ConfirmationChoice, ExportFormat, McpPolicy, ResultTarget, SearchFilters, SearchRange,
    SearchRequest, SearchScope, SearchSelectionItem,
};
/// Preserve the desktop-facing API while keeping its wire types independent of D2D.
pub type UiCommand = regis_core::commands::ApplicationCommand<DiagnosticKind, TextFocus>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabState {
    pub id: u64,
    pub title: String,
    pub path: String,
    pub can_back: bool,
    pub can_forward: bool,
}
impl TabState {
    pub fn new(id: u64, path: impl Into<String>) -> Self {
        let path = path.into();
        let title = path.rsplit('\\').next().expect("path component").to_owned();
        Self {
            id,
            title,
            path,
            can_back: false,
            can_forward: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bookmark {
    pub label: String,
    pub path: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum LoadState {
    #[default]
    Idle,
    Loading,
    Ready,
    Error(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyLoadError {
    NotFound(String),
    AccessDenied(String),
    Other(String),
}
impl KeyLoadError {
    pub fn not_found(detail: impl Into<String>) -> Self {
        Self::NotFound(detail.into())
    }

    pub fn access_denied(detail: impl Into<String>) -> Self {
        Self::AccessDenied(detail.into())
    }

    pub fn classify(detail: &str) -> Self {
        let lower = detail.to_ascii_lowercase();
        if lower.contains("os error 2")
            || lower.contains("error_file_not_found")
            || lower.contains("0x80070002")
            || lower.contains("not found")
            || detail.contains("不存在")
            || detail.contains("找不到")
        {
            Self::NotFound(detail.to_owned())
        } else if lower.contains("os error 5")
            || lower.contains("error_access_denied")
            || lower.contains("0x80070005")
            || lower.contains("access is denied")
            || lower.contains("access denied")
            || detail.contains("拒绝访问")
            || detail.contains("被拒绝")
            || detail.contains("无读取权限")
            || detail.contains("无访问权限")
        {
            Self::AccessDenied(detail.to_owned())
        } else {
            Self::Other(detail.to_owned())
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Self::NotFound(msg) | Self::AccessDenied(msg) | Self::Other(msg) => msg,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeNode {
    pub path: String,
    pub label: String,
    pub depth: usize,
    pub child_count: usize,
    pub expanded: bool,
    pub children_state: LoadState,
    pub restricted: bool,
    pub pro_only: bool,
}
impl TreeNode {
    pub fn expandable(&self) -> bool {
        !self.restricted && self.child_count > 0
    }

    pub fn new(path: impl Into<String>, depth: usize, child_count: usize) -> Self {
        let path = path.into();
        let label = path.rsplit('\\').next().expect("path component").to_owned();
        Self {
            path,
            label,
            depth,
            child_count,
            expanded: false,
            children_state: LoadState::Idle,
            restricted: false,
            pro_only: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SemanticKind {
    Clsid,
    Dead,
    Rot13,
    Sid,
    Mui,
    Environment,
    Filetime,
    FilePath,
    RegistryPath,
}
impl SemanticKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Clsid => "CLSID",
            Self::Dead => "DEAD",
            Self::Rot13 => "ROT13",
            Self::Sid => "SID",
            Self::Mui => "MUI",
            Self::Environment => "Env",
            Self::Filetime => "FILETIME",
            Self::FilePath => "文件",
            Self::RegistryPath => "注册表",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodeCard {
    pub kind: SemanticKind,
    pub title: String,
    pub text: String,
    pub jump: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValueState {
    pub value: RegValue,
    pub preview: String,
    pub byte_size: usize,
    pub cards: Vec<DecodeCard>,
}
impl ValueState {
    pub fn new(value: RegValue) -> Self {
        Self {
            preview: super::presentation::value_preview(&value.data),
            byte_size: value.data.raw_len(),
            value,
            cards: Vec::new(),
        }
    }
    pub fn copy_data(&self) -> String {
        use regis_core::RegValueData;
        let decode = |units: &[u16]| {
            String::from_utf16(units)
                .unwrap_or_else(|_| regis_core::path::escape_utf16(units))
                .replace('\0', "\\0")
        };
        match &self.value.data {
            RegValueData::Sz(text) | RegValueData::ExpandSz(text) | RegValueData::Link(text) => {
                decode(text.strip_suffix(&[0]).unwrap_or(text))
            }
            RegValueData::Dword(n) | RegValueData::DwordBigEndian(n) => n.to_string(),
            RegValueData::Qword(n) => n.to_string(),
            RegValueData::MultiSz(lines) => lines
                .iter()
                .map(|line| decode(line))
                .collect::<Vec<_>>()
                .join("\r\n"),
            data => data
                .to_raw()
                .iter()
                .map(|b| format!("{b:02X}"))
                .collect::<Vec<_>>()
                .join(" "),
        }
    }
    pub fn name(&self) -> &str {
        if self.value.name.is_empty() {
            "(默认)"
        } else {
            &self.value.name
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortColumn {
    Name,
    Type,
    Data,
    Size,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ValueSort {
    pub column: SortColumn,
    pub descending: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RightMode {
    Inspector,
    Mcp,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockTab {
    Search,
    McpAudit,
    Watch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolboxTab {
    Recipes,
    Linter,
    Bloat,
    Snapshot,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DiagnosticKind {
    Linter,
    Bloat,
    Snapshot,
    SnapshotDiff,
}
impl DiagnosticKind {
    pub fn modal(self) -> ActiveModal {
        match self {
            Self::Linter => ActiveModal::Toolbox(ToolboxTab::Linter),
            Self::Bloat => ActiveModal::Toolbox(ToolboxTab::Bloat),
            Self::Snapshot => ActiveModal::Toolbox(ToolboxTab::Snapshot),
            Self::SnapshotDiff => ActiveModal::SnapshotDiff,
        }
    }

    pub fn running_label(self) -> &'static str {
        match self {
            Self::Linter => "死链扫描中",
            Self::Bloat => "膨胀分析中",
            Self::Snapshot => "快照捕获中",
            Self::SnapshotDiff => "快照对比中",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagnosticTaskSlot {
    pub state: LoadState,
    pub progress: u64,
    pub path: String,
    pub cancelled: bool,
    pub results: Vec<ToolResult>,
    pub active_kind: DiagnosticKind,
}
impl DiagnosticTaskSlot {
    pub fn new(kind: DiagnosticKind) -> Self {
        Self {
            state: LoadState::Idle,
            progress: 0,
            path: String::new(),
            cancelled: false,
            results: Vec::new(),
            active_kind: kind,
        }
    }

    pub fn is_busy(&self) -> bool {
        self.state == LoadState::Loading
    }

    pub fn error(&self) -> Option<&str> {
        match &self.state {
            LoadState::Error(msg) => Some(msg.as_str()),
            _ => None,
        }
    }

    pub fn start(&mut self, kind: DiagnosticKind) {
        self.active_kind = kind;
        self.state = LoadState::Loading;
        self.progress = 0;
        self.cancelled = false;
        self.results.clear();
    }

    pub fn cancel(&mut self) {
        self.state = LoadState::Idle;
        self.cancelled = true;
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewItemKind {
    Key,
    Value,
    RenameKey,
    RenameValue,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActiveModal {
    Recordings,
    Search,
    FindReplace,
    Commands,
    Import,
    Export,
    DangerGuard,
    SnapshotDiff,
    Toolbox(ToolboxTab),
    NewItem(NewItemKind),
    Settings,
    Privilege,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipboardItemKind {
    Key,
    Values(usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplacePreviewItem {
    pub path: String,
    pub value_name: String,
    pub reg_type: RegType,
    pub before: String,
    pub after: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FindReplaceState {
    pub find: String,
    pub replace: String,
    pub case_sensitive: bool,
    pub selected_only: bool,
    pub preview: Vec<ReplacePreviewItem>,
    pub error: Option<String>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActiveDrawer {
    History,
    Mcp,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum McpTab {
    Conversation,
    Config,
    Security,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalOperation {
    Write,
    Delete,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Approval {
    pub id: u64,
    pub operation: ApprovalOperation,
    pub path: String,
    pub name: String,
    pub reg_type: RegType,
    pub before: Option<String>,
    pub after: Option<String>,
    pub submitting: bool,
    pub error: Option<String>,
}
impl Approval {
    pub fn same_proposal(&self, other: &Self) -> bool {
        self.id == other.id
            && self.operation == other.operation
            && self.path == other.path
            && self.name == other.name
            && self.reg_type == other.reg_type
            && self.before == other.before
            && self.after == other.after
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogEntry {
    pub target: Option<ResultTarget>,
    pub id: u64,
    pub time: String,
    pub source: String,
    pub operation: String,
    pub path: String,
    pub detail: String,
    pub status: String,
}
#[derive(Clone, Debug)]
pub struct Recording {
    pub time: String,
    pub duration_ms: u64,
    pub changes: Vec<PreviewChange>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    pub target: Option<ResultTarget>,
    pub id: u64,
    pub time: String,
    pub actor: String,
    pub path: String,
    pub name: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchField {
    Keys,
    Names,
    Data,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchResult {
    pub path: String,
    pub name: String,
    pub preview: String,
    pub reg_type: RegType,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InspectorField {
    Text,
    Hex,
    Unsigned,
    Signed,
    MultiLine(usize),
    Binary,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SidebarMode {
    #[default]
    RegistryTree,
    ByApp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppArch {
    X64,
    X86,
    Arm64,
    Portable,
}
impl AppArch {
    pub const fn label(self) -> &'static str {
        match self {
            Self::X64 => "x64",
            Self::X86 => "x86",
            Self::Arm64 => "ARM64",
            Self::Portable => "绿色",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppIconBitmap {
    pub width: u32,
    pub height: u32,
    pub bgra: std::sync::Arc<[u8]>,
}

impl AppIconBitmap {
    pub fn from_bgra(width: u32, height: u32, bgra: std::sync::Arc<[u8]>) -> Option<Self> {
        let expected = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?;
        (width > 0 && height > 0 && bgra.len() == expected).then_some(Self {
            width,
            height,
            bgra,
        })
    }

    pub fn from_rgba(width: u32, height: u32, rgba: &[u8]) -> Option<Self> {
        let expected = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?;
        if width == 0 || height == 0 || rgba.len() != expected {
            return None;
        }
        let mut bgra = Vec::with_capacity(expected);
        for px in rgba.as_chunks::<4>().0 {
            let a = u16::from(px[3]);
            let r = ((u16::from(px[0]) * a + 127) / 255) as u8;
            let g = ((u16::from(px[1]) * a + 127) / 255) as u8;
            let b = ((u16::from(px[2]) * a + 127) / 255) as u8;
            bgra.extend_from_slice(&[b, g, r, px[3]]);
        }
        Some(Self {
            width,
            height,
            bgra: bgra.into(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppEntry {
    pub id: String,
    pub name: String,
    pub publisher: String,
    pub version: String,
    pub install_path: String,
    pub arch: AppArch,
    pub hit_count: usize,
    pub portable: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AppCategory {
    #[default]
    All,
    Config,
    InstallUninstall,
    StartupService,
    FileAssoc,
    SystemCache,
}
impl AppCategory {
    pub const ALL: &[Self] = &[
        Self::All,
        Self::Config,
        Self::InstallUninstall,
        Self::StartupService,
        Self::FileAssoc,
        Self::SystemCache,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Config => "软件配置",
            Self::InstallUninstall => "安装与卸载",
            Self::StartupService => "自启与服务",
            Self::FileAssoc => "文件关联",
            Self::SystemCache => "系统缓存",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppConfidence {
    Exact,
    Inferred,
}
impl AppConfidence {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Exact => "精确",
            Self::Inferred => "推测",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppRegistryHit {
    pub path: String,
    pub value_name: Option<String>,
    pub preview: String,
    pub reg_type: Option<RegType>,
    pub category: AppCategory,
    pub confidence: AppConfidence,
    pub tier: regis_core::shield::RiskTier,
    pub view_32: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AppFilterState {
    pub apps: Vec<AppEntry>,
    pub app_icons: std::collections::HashMap<String, AppIconBitmap>,
    pub apps_state: LoadState,
    pub selected_app: Option<usize>,
    pub app_query: String,
    pub hits: Vec<AppRegistryHit>,
    pub hits_state: LoadState,
    pub selected_hit: Option<usize>,
    pub category: AppCategory,
    pub include_inferred: bool,
    pub result_query: String,
    pub apps_scroll: f32,
    pub results_scroll: f32,
    pub index_in_progress: bool,
    pub index_progress: f32,
    pub index_phase: String,
    pub index_scanned_keys: usize,
    pub index_indexed_apps: usize,
    pub index_last_updated_label: String,
    pub index_from_cache: bool,
}

fn format_count_with_commas(value: usize) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (idx, ch) in digits.chars().enumerate() {
        let remaining = digits.len() - idx;
        if idx > 0 && remaining.is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

impl AppFilterState {
    pub fn can_export_hits(&self) -> bool {
        self.hits_state == LoadState::Ready
            && self.selected_app_entry().is_some()
            && !self.visible_hits().is_empty()
    }

    pub fn begin_indexing(&mut self, phase: impl Into<String>) {
        self.index_in_progress = true;
        self.index_progress = 0.0;
        self.index_phase = phase.into();
        self.index_scanned_keys = 0;
        self.index_indexed_apps = self.apps.len();
    }

    pub fn update_indexing(
        &mut self,
        progress: f32,
        phase: impl Into<String>,
        scanned_keys: usize,
        indexed_apps: usize,
    ) {
        self.index_in_progress = true;
        self.index_progress = if progress.is_finite() {
            progress.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let phase = phase.into();
        if !phase.is_empty() {
            self.index_phase = phase;
        }
        self.index_scanned_keys = scanned_keys;
        self.index_indexed_apps = indexed_apps;
    }

    pub fn finish_indexing(
        &mut self,
        indexed_apps: usize,
        scanned_keys: usize,
        last_updated_label: impl Into<String>,
        from_cache: bool,
    ) {
        self.index_in_progress = false;
        self.index_progress = 1.0;
        self.index_phase.clear();
        self.index_indexed_apps = indexed_apps;
        self.index_scanned_keys = scanned_keys;
        self.index_last_updated_label = last_updated_label.into();
        self.index_from_cache = from_cache;
    }

    pub fn cancel_indexing(&mut self) {
        self.index_in_progress = false;
        self.index_phase.clear();
    }

    pub fn indexing_summary_text(&self) -> String {
        let phase = if self.index_phase.trim().is_empty() {
            "正在索引应用与注册表…"
        } else {
            self.index_phase.trim()
        };
        let mut parts = Vec::with_capacity(3);
        if self.index_progress > 0.0 {
            let pct = (self.index_progress.clamp(0.0, 1.0) * 100.0).round() as u32;
            parts.push(format!("{phase} {pct}%"));
        } else {
            parts.push(phase.to_owned());
        }
        if self.index_scanned_keys > 0 {
            parts.push(format!(
                "已扫描 {} 键",
                format_count_with_commas(self.index_scanned_keys)
            ));
        }
        if self.index_indexed_apps > 0 {
            parts.push(format!(
                "已索引 {} 个应用",
                format_count_with_commas(self.index_indexed_apps)
            ));
        }
        parts.join(" · ")
    }

    pub fn freshness_label(&self) -> String {
        let updated = self.index_last_updated_label.trim();
        if !updated.is_empty() {
            if self.index_from_cache && !updated.starts_with("已缓存") {
                format!("已缓存 · {updated}")
            } else {
                updated.to_owned()
            }
        } else if self.index_from_cache {
            "已缓存 · 索引就绪".into()
        } else {
            "索引就绪".into()
        }
    }
    pub fn visible_apps(&self) -> Vec<usize> {
        let query = self.app_query.trim().to_lowercase();
        self.apps
            .iter()
            .enumerate()
            .filter(|(_, app)| {
                query.is_empty()
                    || app.name.to_lowercase().contains(&query)
                    || app.publisher.to_lowercase().contains(&query)
                    || app.install_path.to_lowercase().contains(&query)
            })
            .map(|(i, _)| i)
            .collect()
    }

    pub fn visible_hits(&self) -> Vec<usize> {
        let query = self.result_query.trim().to_lowercase();
        self.hits
            .iter()
            .enumerate()
            .filter(|(_, hit)| {
                (self.category == AppCategory::All || hit.category == self.category)
                    && (self.include_inferred || hit.confidence == AppConfidence::Exact)
                    && (query.is_empty()
                        || hit.path.to_lowercase().contains(&query)
                        || hit
                            .value_name
                            .as_deref()
                            .is_some_and(|n| n.to_lowercase().contains(&query))
                        || hit.preview.to_lowercase().contains(&query))
            })
            .map(|(i, _)| i)
            .collect()
    }

    pub fn selected_app_entry(&self) -> Option<&AppEntry> {
        self.selected_app.and_then(|i| self.apps.get(i))
    }

    pub fn selected_hit_entry(&self) -> Option<&AppRegistryHit> {
        self.selected_hit.and_then(|i| self.hits.get(i))
    }

    pub fn hidden_inferred_count(&self) -> usize {
        if self.include_inferred {
            return 0;
        }
        let query = self.result_query.trim().to_lowercase();
        self.hits
            .iter()
            .filter(|hit| {
                hit.confidence == AppConfidence::Inferred
                    && (self.category == AppCategory::All || hit.category == self.category)
                    && (query.is_empty()
                        || hit.path.to_lowercase().contains(&query)
                        || hit
                            .value_name
                            .as_deref()
                            .is_some_and(|n| n.to_lowercase().contains(&query))
                        || hit.preview.to_lowercase().contains(&query))
            })
            .count()
    }

    pub fn set_app_icon(&mut self, app_id: impl Into<String>, icon: AppIconBitmap) {
        self.app_icons.insert(app_id.into(), icon);
    }

    pub fn app_icon(&self, app_id: &str) -> Option<&AppIconBitmap> {
        self.app_icons.get(app_id)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextFocus {
    Address,
    TreeFilter,
    ValueFilter,
    Command,
    Inspector(InspectorField),
    Search,
    Mcp,
    NewName,
    NewValueName,
    NewValueData,
    ConfirmName,
    AppSearch,
    AppResultFilter,
    ReplaceFind,
    ReplaceWith,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Splitter {
    Left,
    Right,
    Dock,
    TableCol(usize),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollArea {
    Tree,
    Bookmarks,
    Values,
    Inspector,
    Dock,
    Approvals,
    Mcp,
    Overlay,
    Tabs,
    AppList,
    AppResults,
    SearchResults,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollTarget {
    pub area: ScrollArea,
    pub max_offset: f32,
    pub horizontal: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextAction {
    OpenTab,
    CopyPath,
    CopyName,
    CopyData,
    Pin,
    Export,
    Delete,
    NewKey,
    NewValue,
    Rename,
    Watch,
    ToggleExpand,
    CopyKeyName,
    MirrorHive,
    MirrorWow64,
    ToggleBookmark,
    ExportKeyReg,
    ScanKeyLinter,
    AnalyzeKeyBloat,
    EditValue,
    RenameValue,
    CopyHex,
    NewTypedValue(RegType),
    Refresh,
    NewTab,
    DuplicateTab,
    CloseTab,
    CloseOtherTabs,
    CloseTabsToRight,
    TextUndo,
    TextRedo,
    TextCut,
    TextCopy,
    TextPaste,
    TextSelectAll,
    TextClear,
    LocateInTree,
    CopyValueOrDecode,
    RollbackHistory,
    CloseInspector,
    LocateFile,
    JumpClsid,
    JumpRegistryPath,
    CopySubkey,
    CopyValueItem,
    PasteHere,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextMenuEntry {
    Item {
        label: &'static str,
        action: ContextAction,
        shortcut: &'static str,
        enabled: bool,
        danger: bool,
    },
    Separator,
}
#[derive(Clone, Debug, PartialEq)]
pub enum ContextMenuKind {
    NewMenu {
        path: String,
    },
    TreeNode {
        path: String,
        index: usize,
    },
    ValueRow {
        path: String,
        index: usize,
    },
    ValueBlank {
        path: String,
    },
    Tab {
        tab_id: u64,
        index: usize,
    },
    TextInput {
        focus: TextFocus,
    },
    InspectorItem {
        path: String,
        value_text: Option<String>,
    },
    InspectorMore {
        path: String,
    },
    HistoryEntry {
        target: Option<ResultTarget>,
        id: u64,
        path: String,
        value_text: Option<String>,
    },
    DiagnosticItem {
        target: Option<ResultTarget>,
        path: String,
        value_text: String,
    },
    RecordingChange {
        target: Option<ResultTarget>,
        path: String,
        name: String,
        value_text: Option<String>,
    },
    AppHit {
        index: usize,
        path: String,
        value_name: Option<String>,
        value_text: String,
    },
    SearchHit {
        index: usize,
        path: String,
        value_name: Option<String>,
        value_text: String,
    },
}
#[derive(Clone, Debug, PartialEq)]
pub struct ContextMenu {
    pub position: Point,
    pub kind: ContextMenuKind,
    pub selected: Option<usize>,
}
impl ContextMenu {
    pub fn new(position: Point, kind: ContextMenuKind) -> Self {
        Self {
            position,
            kind,
            selected: None,
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct PinnedCard {
    pub id: u64,
    pub position: Point,
    pub path: String,
    pub value: ValueState,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Toast {
    pub id: u64,
    pub message: String,
    pub undo: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DangerGuard {
    pub request_id: u64,
    pub path: String,
    pub detail: String,
    pub blocked: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecipeCard {
    pub id: String,
    pub title: String,
    pub description: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolResult {
    pub target: Option<ResultTarget>,
    pub path: String,
    pub title: String,
    pub detail: String,
    pub bytes: usize,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotItem {
    pub id: u64,
    pub title: String,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum HitTarget {
    Import,
    ImportSubmit,
    SearchRange,
    SearchType,
    SearchModified,
    SearchMatch(SearchField),
    StopSearch,
    Theme,
    Minimize,
    Maximize,
    WindowClose,
    InspectorPivot(InspectorPivot),
    VerifyApproval(u64),
    DismissInfo,
    InfoAction,
    ConfirmBackup,
    SkipT1,
    SearchCase,
    MoreKey,
    MoreValue,
    NewMenu,
    Block,
    Disabled(Box<HitTarget>),
    ScrollBlock,
    DismissOverlay,
    CloseOverlay,
    Focus(TextFocus),
    Scroll(ScrollTarget),
    ScrollThumb { target: ScrollTarget, travel: f32 },
    Search,
    Record,
    StartRecording,
    Recording(usize),
    RecordingList,
    DiagnosticScope(bool),
    ClearSearch,
    Rehearsal,
    Toolbox,
    History,
    Settings,
    Privilege,
    ReadOnly,
    Pro,
    OpenMcp,
    ToggleLeft,
    ToggleRight,
    CloseRight,
    DismissRight,
    CommandPalette,
    RunCommand(usize),
    ClearValueFilter,
    RenameKey,
    ToggleDock,
    DismissClipboard,
    JumpClipboard,
    Bookmark(usize),
    ToggleBookmarks,
    Tree(usize),
    ExpandTree(usize),
    Tab(u64),
    CloseTab(u64),
    NewTab,
    Back,
    Forward,
    Up,
    Refresh,
    Breadcrumb(String),
    ToggleBookmark,
    CopyPath,
    MirrorHive,
    MirrorWow64,
    Sort(SortColumn),
    Value(usize),
    CheckValue(usize),
    CheckAll,
    NewValue,
    Export,
    Watch,
    RightMode(RightMode),
    Pin,
    DeleteValue,
    ApplyEdit,
    ResetEdit,
    ToggleBit(u8),
    Byte(usize),
    AddMultiLine,
    RemoveMultiLine(usize),
    DecodeJump(String),
    Approve(u64),
    Reject(u64),
    ApprovalJump(u64),
    RejectAll,
    McpQuick(String),
    SendMcp,
    McpTab(McpTab),
    McpPolicy(McpPolicy),
    ToggleMcp,
    McpTool(usize),
    OpenMcpDrawer,
    CopyMcpToken,
    CopyMcpConfig,
    DockTab(DockTab),
    DockResult(usize),
    Undo,
    Redo,
    SearchRegex,
    SearchScope(bool),
    CloseSearch,
    RunSearch,
    PinSearch,
    SearchResult(usize),
    ExportChoice(ExportFormat),
    ExportSubmit,
    ExportCopy,
    ToolboxTab(ToolboxTab),
    RunLinter,
    RunBloat,
    CancelTool(DiagnosticKind),
    ResumeDiagnostic(DiagnosticKind),
    Snapshot,
    TakeSnapshot,
    CompareSnapshot(u64),
    Recipe(String),
    ToolJump(usize),
    NewKind(NewItemKind),
    NewType(RegType),
    SubmitNew,
    ConfirmDanger,
    Context(ContextAction),
    PinDrag(u64),
    ClosePin(u64),
    DismissToast(u64),
    ToastUndo(u64),
    Splitter(Splitter),
    Rollback(u64),
    RollbackAll,
    ExportUndo,
    SetPrivilege(PrivilegeLevel),
    ConfirmPrivilege,
    TakeOwnership,
    SidebarMode(SidebarMode),
    AppScanPortable,
    AppItem(usize),
    AppCategory(AppCategory),
    AppConfidence(bool),
    AppExport,
    AppRefresh,
    AppResult(usize),
    InspectorOpenInTree,
    HistoryRow(u64),
    DiagnosticRow(usize),
    RecordingChangeRow(usize),
    InspectorHistoryRow(u64),
    DecodeCardRow(usize),
    LocateFile(String),
    JumpClsid(String),
    SearchCheck(usize),
    SearchSelectAllToggle,
    SearchBatchDelete,
    SearchBatchExport,
    OpenFindReplace,
    ReplaceCaseToggle,
    ReplaceScopeToggle,
    ApplyFindReplace,
}

#[derive(Clone, Debug)]
pub struct UiState {
    pub import_preview: Vec<PreviewChange>,
    pub import_state: LoadState,
    pub snapshot_diff: Vec<PreviewChange>,
    pub snapshot_diff_state: LoadState,
    pub confirmation_changes: Vec<PreviewChange>,
    pub confirmation_losses: Vec<String>,
    pub confirmation_skip_t1: bool,
    pub return_focus: Option<HitTarget>,
    pub new_menu: bool,
    pub dismissed_hkcr_target: Option<String>,
    pub byte_cursor: Option<usize>,
    pub theme_mode: theme::ThemeMode,
    pub palette: theme::ThemePalette,
    pub motion: super::motion::UiMotion,
    pub tooltip: super::tooltip::Tooltip,
    pub maximized: bool,
    pub keyboard_focus: Option<HitTarget>,
    pub inspector_pivot: InspectorPivot,
    pub view_32: bool,
    pub info_bar: Option<InfoBar>,
    pub tree_links: std::collections::BTreeMap<String, String>,
    pub targets: std::collections::BTreeMap<String, TargetStatus>,
    pub conflicts: BTreeSet<String>,
    pub approval_verified: BTreeSet<u64>,
    pub approval_presented: std::collections::BTreeMap<u64, std::time::Duration>,
    pub approval_reasons: std::collections::BTreeMap<u64, String>,
    pub confirm_name: String,
    pub backup_hive: bool,
    /// The separate JSON backup is always bound to a host confirmation ID.
    pub snapshot_before_confirmation: Option<u64>,
    pub skip_t1: bool,
    pub confirmation_tier: regis_core::shield::RiskTier,
    pub key_risk: Option<regis_core::shield::RiskAssessment>,
    pub search_selected: Option<usize>,
    pub search_active: bool,
    pub search_scroll: f32,
    pub key_load_error: Option<KeyLoadError>,
    pub search_filters: SearchFilters,
    pub search_key_results: BTreeSet<usize>,
    pub search_checked: BTreeSet<usize>,
    pub search_anchor: Option<usize>,
    pub search_scanned: Option<u64>,
    pub find_replace: FindReplaceState,
    pub internal_clipboard: Option<ClipboardItemKind>,
    pub memory_bytes: Option<u64>,
    pub render_label: String,
    pub tabs: Vec<TabState>,
    pub active_tab: usize,
    pub bookmarks: Vec<Bookmark>,
    pub bookmarks_collapsed: bool,
    pub bookmarks_scroll: f32,
    pub tree_nodes: Vec<TreeNode>,
    pub tree_filter: String,
    pub tree_scroll: f32,
    pub current_values: Vec<ValueState>,
    pub values_scroll: f32,
    pub selected_value: Option<usize>,
    pub value_filter: String,
    pub value_sort: Option<ValueSort>,
    pub checked_values: BTreeSet<usize>,
    pub values_state: LoadState,
    pub subkey_count: usize,
    pub last_write: String,
    pub hkcr_target: Option<String>,
    pub mirror_available: bool,
    pub suppress_focus_ring: bool,
    pub inspector_draft: Option<InspectorDraft>,
    pub drafts: std::collections::BTreeMap<(String, String), InspectorDraft>,
    pub inspector_scroll: f32,
    pub hovered_byte: Option<usize>,
    pub acl_summary: Vec<String>,
    pub owner: String,
    pub environment: std::collections::BTreeMap<String, String>,
    pub right_open: bool,
    pub left_open: bool,
    pub right_mode: RightMode,
    pub left_width: f32,
    pub right_width: f32,
    pub table_col_name_width: f32,
    pub table_col_type_width: f32,
    pub table_col_target_width: f32,
    pub dock_open: bool,
    pub dock_tab: DockTab,
    pub dock_height: f32,
    pub dock_scroll: f32,
    pub read_only_lock: bool,
    pub pro_mode: bool,
    pub recording: bool,
    pub rehearsing: bool,
    pub recordings: Vec<Recording>,
    pub recording_selected: Option<usize>,
    pub privilege_level: PrivilegeLevel,
    pub pending_privilege: PrivilegeLevel,
    pub mcp_enabled: bool,
    pub mcp_pipe_running: bool,
    pub mcp_allowlist_ready: bool,
    pub mcp_connected: bool,
    pub mcp_port: u16,
    pub pending_approvals: Vec<Approval>,
    pub audit_logs: Vec<LogEntry>,
    pub mcp_tab: McpTab,
    pub mcp_policy: McpPolicy,
    pub mcp_tools: Vec<(String, bool)>,
    pub mcp_input: String,
    pub mcp_messages: Vec<String>,
    pub mcp_config: String,
    pub mcp_submitting: bool,
    pub mcp_error: Option<String>,
    pub approvals_scroll: f32,
    pub mcp_scroll: f32,
    pub undo_depth: usize,
    pub redo_depth: usize,
    pub history: Vec<HistoryEntry>,
    pub clipboard_hint: Option<String>,
    pub active_modal: Option<ActiveModal>,
    pub active_drawer: Option<ActiveDrawer>,
    pub context_menu: Option<ContextMenu>,
    pub pinned_cards: Vec<PinnedCard>,
    pub toasts: Vec<Toast>,
    pub text_focus: Option<TextFocus>,
    pub text_selection: super::text_input::TextSelection,
    pub text_viewport: super::text_input::TextViewport,
    pub address_input: String,
    pub command_query: String,
    pub command_selected: usize,
    pub search: SearchRequest,
    pub search_results: Vec<SearchResult>,
    pub search_state: LoadState,
    pub watch_events: Vec<LogEntry>,
    pub export_format: ExportFormat,
    pub export_path: String,
    pub export_preview: String,
    pub danger_guard: Option<DangerGuard>,
    pub pending_command: Option<UiCommand>,
    pub new_name: String,
    pub new_value_name: String,
    pub new_value_data: String,
    pub new_item_path: String,
    pub original_name: String,
    pub new_type: RegType,
    pub form_error: Option<String>,
    pub form_submitting: bool,
    pub recipes: Vec<RecipeCard>,
    pub linter_slot: DiagnosticTaskSlot,
    pub bloat_slot: DiagnosticTaskSlot,
    pub snapshot_slot: DiagnosticTaskSlot,
    pub diagnostic_global: bool,
    pub snapshots: Vec<SnapshotItem>,
    pub overlay_scroll: f32,
    pub tab_scroll: f32,
    /// Last painted active tab and extent, so deliberate wheel scrolling still works.
    pub tab_viewport: std::cell::Cell<(u64, f32, f32, f32, f32)>,
    pub hovered: Option<HitTarget>,
    pub software_rendering: bool,
    pub sidebar_mode: SidebarMode,
    pub app_filter: AppFilterState,
    pub text_can_undo: bool,
    pub text_can_redo: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewChange {
    pub target: Option<ResultTarget>,
    pub path: String,
    pub name: String,
    pub before: Option<String>,
    pub after: Option<String>,
    pub tier: regis_core::shield::RiskTier,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InspectorPivot {
    Data,
    Permissions,
    History,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetStatus {
    Exists,
    Missing,
    Unknown,
}
#[derive(Clone, Debug)]
pub struct InfoBar {
    pub message: String,
    pub kind: InfoKind,
    pub action: Option<(String, UiCommand)>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InfoKind {
    Info,
    Success,
    Warning,
    Error,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            import_preview: Vec::new(),
            import_state: LoadState::Idle,
            snapshot_diff: Vec::new(),
            snapshot_diff_state: LoadState::Idle,
            confirmation_changes: Vec::new(),
            confirmation_losses: Vec::new(),
            confirmation_skip_t1: false,
            return_focus: None,
            new_menu: false,
            dismissed_hkcr_target: None,
            byte_cursor: None,
            theme_mode: theme::ThemeMode::Light,
            palette: theme::ThemePalette::LIGHT,
            motion: super::motion::UiMotion::default(),
            tooltip: super::tooltip::Tooltip::default(),
            maximized: false,
            keyboard_focus: None,
            inspector_pivot: InspectorPivot::Data,
            view_32: false,
            info_bar: None,
            tree_links: Default::default(),
            targets: Default::default(),
            conflicts: Default::default(),
            approval_verified: Default::default(),
            approval_presented: Default::default(),
            approval_reasons: Default::default(),
            confirm_name: String::new(),
            backup_hive: false,
            snapshot_before_confirmation: None,
            skip_t1: false,
            confirmation_tier: regis_core::shield::RiskTier::T2,
            key_risk: None,
            search_selected: None,
            search_active: false,
            search_scroll: 0.0,
            key_load_error: None,
            search_filters: SearchFilters::default(),
            search_key_results: BTreeSet::new(),
            search_checked: BTreeSet::new(),
            search_anchor: None,
            search_scanned: None,
            find_replace: FindReplaceState::default(),
            internal_clipboard: None,
            memory_bytes: None,
            render_label: "尚未初始化".into(),
            tabs: vec![TabState::new(1, "HKEY_CURRENT_USER")],
            active_tab: 0,
            bookmarks: Vec::new(),
            bookmarks_collapsed: false,
            bookmarks_scroll: 0.0,
            tree_nodes: Vec::new(),
            tree_filter: String::new(),
            tree_scroll: 0.0,
            current_values: Vec::new(),
            values_scroll: 0.0,
            selected_value: None,
            value_filter: String::new(),
            value_sort: None,
            checked_values: BTreeSet::new(),
            values_state: LoadState::Idle,
            subkey_count: 0,
            last_write: String::new(),
            hkcr_target: None,
            mirror_available: false,
            suppress_focus_ring: false,
            inspector_draft: None,
            drafts: Default::default(),
            inspector_scroll: 0.0,
            hovered_byte: None,
            acl_summary: Vec::new(),
            owner: String::new(),
            environment: Default::default(),
            right_open: true,
            left_open: true,
            right_mode: RightMode::Inspector,
            left_width: theme::LEFT_DEFAULT_W,
            right_width: theme::RIGHT_DEFAULT_W,
            table_col_name_width: theme::TABLE_COL_NAME_DEFAULT,
            table_col_type_width: theme::TABLE_COL_TYPE_DEFAULT,
            table_col_target_width: theme::TABLE_COL_TARGET_DEFAULT,
            dock_open: false,
            dock_tab: DockTab::Search,
            dock_height: theme::DOCK_DEFAULT_H,
            dock_scroll: 0.0,
            read_only_lock: false,
            pro_mode: false,
            recording: false,
            rehearsing: false,
            recordings: Vec::new(),
            recording_selected: None,
            privilege_level: PrivilegeLevel::Standard,
            pending_privilege: PrivilegeLevel::Standard,
            mcp_enabled: false,
            mcp_pipe_running: false,
            mcp_allowlist_ready: false,
            mcp_connected: false,
            mcp_port: 19420,
            pending_approvals: Vec::new(),
            audit_logs: Vec::new(),
            mcp_tab: McpTab::Conversation,
            mcp_policy: McpPolicy::HumanInTheLoop,
            mcp_tools: Vec::new(),
            mcp_input: String::new(),
            mcp_messages: Vec::new(),
            mcp_config: String::new(),
            mcp_submitting: false,
            mcp_error: None,
            approvals_scroll: 0.0,
            mcp_scroll: 0.0,
            undo_depth: 0,
            redo_depth: 0,
            history: Vec::new(),
            clipboard_hint: None,
            active_modal: None,
            active_drawer: None,
            context_menu: None,
            pinned_cards: Vec::new(),
            toasts: Vec::new(),
            text_focus: None,
            text_selection: super::text_input::TextSelection::default(),
            text_viewport: super::text_input::TextViewport::default(),
            address_input: String::new(),
            command_query: String::new(),
            command_selected: 0,
            search: SearchRequest {
                query: String::new(),
                scope: SearchScope::All,
                regex: false,
            },
            search_results: Vec::new(),
            search_state: LoadState::Idle,
            watch_events: Vec::new(),
            export_format: ExportFormat::Reg,
            export_path: String::new(),
            export_preview: String::new(),
            danger_guard: None,
            pending_command: None,
            new_name: String::new(),
            new_value_name: String::new(),
            new_value_data: String::new(),
            new_item_path: String::new(),
            original_name: String::new(),
            new_type: RegType::Sz,
            form_error: None,
            form_submitting: false,
            recipes: Vec::new(),
            linter_slot: DiagnosticTaskSlot::new(DiagnosticKind::Linter),
            bloat_slot: DiagnosticTaskSlot::new(DiagnosticKind::Bloat),
            snapshot_slot: DiagnosticTaskSlot::new(DiagnosticKind::Snapshot),
            diagnostic_global: true,
            snapshots: Vec::new(),
            overlay_scroll: 0.0,
            tab_scroll: 0.0,
            tab_viewport: Default::default(),
            hovered: None,
            software_rendering: false,
            sidebar_mode: SidebarMode::RegistryTree,
            app_filter: AppFilterState::default(),
            text_can_undo: false,
            text_can_redo: false,
        }
    }
}

impl UiState {
    pub fn inspected_app_hit(&self) -> Option<&AppRegistryHit> {
        (self.sidebar_mode == SidebarMode::ByApp)
            .then(|| self.app_filter.selected_hit_entry())
            .flatten()
    }

    pub fn table_column_widths(&self, width: f32) -> [f32; 4] {
        let compact = width < 600.0;
        let target = if compact {
            28.0
        } else {
            self.table_col_target_width
                .clamp(theme::TABLE_COL_TARGET_MIN, theme::TABLE_COL_TARGET_MAX)
        };
        let type_max = (width - theme::TABLE_COL_NAME_MIN - theme::TABLE_COL_DATA_MIN - target)
            .clamp(theme::TABLE_COL_TYPE_MIN, theme::TABLE_COL_TYPE_MAX);
        let type_w = self
            .table_col_type_width
            .clamp(theme::TABLE_COL_TYPE_MIN, type_max);
        let name_max = (width - type_w - theme::TABLE_COL_DATA_MIN - target)
            .clamp(theme::TABLE_COL_NAME_MIN, theme::TABLE_COL_NAME_MAX);
        let name = if compact {
            self.table_col_name_width
                .min((width * 0.38).max(theme::TABLE_COL_NAME_MIN))
                .clamp(theme::TABLE_COL_NAME_MIN, name_max)
        } else {
            self.table_col_name_width
                .clamp(theme::TABLE_COL_NAME_MIN, name_max)
        };
        let data = (width - name - type_w - target).max(0.0);
        [name, type_w, data, target]
    }

    pub fn active(&self) -> &TabState {
        &self.tabs[self.active_tab]
    }
    pub fn path(&self) -> &str {
        &self.active().path
    }
    pub fn workspace_options(&self) -> WorkspaceOptions {
        WorkspaceOptions {
            left_open: self.left_open,
            left_width: self.left_width,
            right_open: self.right_open,
            right_width: self.right_width,
            clipboard_banner_open: self.clipboard_hint.is_some(),
            dock_open: self.dock_open,
            dock_height: self.dock_height,
        }
    }

    pub fn set_key_load_error(&mut self, error: KeyLoadError) {
        self.values_state = LoadState::Error(error.message().to_owned());
        self.key_load_error = Some(error);
    }

    pub fn effective_key_load_error(&self) -> Option<KeyLoadError> {
        let LoadState::Error(message) = &self.values_state else {
            return None;
        };
        Some(
            self.key_load_error
                .clone()
                .unwrap_or_else(|| KeyLoadError::classify(message)),
        )
    }
    pub fn push_toast(&mut self, id: u64, message: String, undo: bool) {
        if let Some(existing) = self.toasts.iter_mut().find(|t| t.message == message) {
            existing.undo |= undo;
            self.motion
                .toast_started
                .insert(existing.id, self.motion.frame.elapsed);
            return;
        }
        self.motion
            .toast_started
            .insert(id, self.motion.frame.elapsed);
        self.toasts.push(Toast { id, message, undo });
    }
    pub fn release_value_focus(&mut self) {
        if matches!(self.text_focus, Some(TextFocus::Inspector(_))) {
            self.text_focus = None;
        }
        for focus in [&mut self.keyboard_focus, &mut self.return_focus] {
            if matches!(
                focus,
                Some(
                    HitTarget::Value(_)
                        | HitTarget::CheckValue(_)
                        | HitTarget::Byte(_)
                        | HitTarget::Focus(TextFocus::Inspector(_))
                )
            ) {
                *focus = None;
            }
        }
    }
    pub fn select_value(&mut self, index: usize) {
        self.release_value_focus();
        self.right_open = true;
        self.right_mode = RightMode::Inspector;
        let value = self.current_values[index].value.clone();
        let key = (self.path().to_owned(), value.name.clone());
        if let Some(draft) = self.inspector_draft.take() {
            let draft_key = (draft.path.clone(), draft.value.name.clone());
            if draft.dirty || draft.submitting {
                self.drafts.insert(draft_key, draft);
            }
        }
        let mut draft = match self.drafts.remove(&key) {
            Some(draft) => {
                if !draft.original.data.same_bytes(&value.data) {
                    self.conflicts.insert(value.name.clone());
                }
                draft
            }
            None => InspectorDraft::new(key.0, value),
        };
        draft.update_environment(&self.environment);
        self.selected_value = Some(index);
        self.inspector_draft = Some(draft);
        self.inspector_scroll = 0.0;
        self.hovered_byte = None;
        self.byte_cursor = None;
        self.text_focus = None;
    }
    pub fn search_order(&self) -> Vec<usize> {
        [true, false]
            .into_iter()
            .flat_map(|keys| {
                (0..self.search_results.len())
                    .filter(move |i| self.search_key_results.contains(i) == keys)
            })
            .collect()
    }
    pub(crate) fn search_navigation(&self, index: usize) -> UiCommand {
        let result = &self.search_results[index];
        if self.search_key_results.contains(&index) {
            UiCommand::Navigate(result.path.clone())
        } else {
            UiCommand::NavigateToValue {
                path: result.path.clone(),
                name: result.name.clone(),
            }
        }
    }
    pub fn search_selection_items(&self) -> Vec<SearchSelectionItem> {
        self.search_checked
            .iter()
            .filter_map(|&i| {
                let row = self.search_results.get(i)?;
                let value_name = (!self.search_key_results.contains(&i)).then(|| row.name.clone());
                Some(SearchSelectionItem {
                    path: row.path.clone(),
                    value_name,
                })
            })
            .collect()
    }
    pub fn find_replace_targets(&self) -> Vec<SearchSelectionItem> {
        let use_selected = self.find_replace.selected_only && !self.search_checked.is_empty();
        (0..self.search_results.len())
            .filter(|i| !self.search_key_results.contains(i))
            .filter(|i| !use_selected || self.search_checked.contains(i))
            .filter_map(|i| {
                let row = self.search_results.get(i)?;
                matches!(
                    row.reg_type,
                    RegType::Sz | RegType::ExpandSz | RegType::MultiSz
                )
                .then(|| SearchSelectionItem {
                    path: row.path.clone(),
                    value_name: Some(row.name.clone()),
                })
            })
            .collect()
    }
    pub(crate) fn preview_find_replace_command(&self) -> UiCommand {
        UiCommand::PreviewFindReplace {
            find: self.find_replace.find.clone(),
            replace: self.find_replace.replace.clone(),
            case_sensitive: self.find_replace.case_sensitive,
            targets: self.find_replace_targets(),
        }
    }
    pub fn selected_copy_value_names(&self) -> Vec<String> {
        if !self.checked_values.is_empty() {
            self.checked_values
                .iter()
                .filter_map(|&i| self.current_values.get(i).map(|v| v.value.name.clone()))
                .collect()
        } else if let Some(i) = self.selected_value
            && let Some(v) = self.current_values.get(i)
        {
            vec![v.value.name.clone()]
        } else {
            Vec::new()
        }
    }
    pub fn mirror_path(&self) -> Option<String> {
        self.path()
            .parse::<regis_core::RegPath>()
            .ok()
            .and_then(|path| path.mirror_hklm_hkcu())
            .map(|path| path.to_string())
    }
    pub fn can_mirror_hive(&self) -> bool {
        self.mirror_available && self.mirror_path().is_some()
    }
    pub fn has_info_bar(&self) -> bool {
        self.info_bar.is_some()
            || self
                .hkcr_target
                .as_ref()
                .is_some_and(|target| Some(target) != self.dismissed_hkcr_target.as_ref())
    }
    pub fn visible_values(&self) -> Vec<usize> {
        let query = self.value_filter.to_lowercase();
        let mut rows: Vec<_> = self
            .current_values
            .iter()
            .enumerate()
            .filter(|(_, v)| {
                v.value.name.to_lowercase().contains(&query)
                    || v.preview.to_lowercase().contains(&query)
            })
            .map(|(i, _)| i)
            .collect();
        if let Some(sort) = self.value_sort {
            rows.sort_by(|&a, &b| {
                let (a, b) = (&self.current_values[a], &self.current_values[b]);
                let order = match sort.column {
                    SortColumn::Name => a
                        .value
                        .name
                        .to_lowercase()
                        .cmp(&b.value.name.to_lowercase()),
                    SortColumn::Type => a.value.reg_type().code().cmp(&b.value.reg_type().code()),
                    SortColumn::Data => a.preview.cmp(&b.preview),
                    SortColumn::Size => a.byte_size.cmp(&b.byte_size),
                };
                if sort.descending {
                    order.reverse()
                } else {
                    order
                }
            });
        }
        rows
    }
    /// Nodes are supplied in preorder; filtering retains loaded ancestors.
    pub fn visible_tree(&self) -> Vec<usize> {
        let query = self.tree_filter.trim().to_lowercase();
        let mut stack: Vec<usize> = Vec::new();
        let mut parents = Vec::with_capacity(self.tree_nodes.len());
        let mut visible = Vec::with_capacity(self.tree_nodes.len());
        let mut matched = Vec::with_capacity(self.tree_nodes.len());
        for (i, node) in self.tree_nodes.iter().enumerate() {
            while stack
                .last()
                .is_some_and(|&parent| self.tree_nodes[parent].depth >= node.depth)
            {
                stack.pop();
            }
            let parent = stack.last().copied();
            let shown = (!node.pro_only || self.pro_mode)
                && parent.is_none_or(|parent| {
                    visible[parent] && (!query.is_empty() || self.tree_nodes[parent].expanded)
                });
            parents.push(parent);
            visible.push(shown);
            matched.push(shown && (query.is_empty() || node.label.to_lowercase().contains(&query)));
            stack.push(i);
        }
        if !query.is_empty() {
            for i in (0..matched.len()).rev() {
                if matched[i]
                    && let Some(parent) = parents[i]
                {
                    matched[parent] = true;
                }
            }
        }
        matched
            .iter()
            .enumerate()
            .filter_map(|(i, &matched)| matched.then_some(i))
            .collect()
    }
    pub fn approval_wait_remaining(&self, id: u64) -> std::time::Duration {
        let wait = std::time::Duration::from_secs(1);
        match self.approval_presented.get(&id) {
            Some(start) => wait.saturating_sub(self.motion.frame.elapsed - *start),
            None => wait,
        }
    }
    pub fn can_confirm(&self) -> bool {
        !self.read_only_lock
            && self.danger_guard.as_ref().is_some_and(|g| {
                !g.blocked
                    && (self.confirmation_tier != regis_core::shield::RiskTier::T0
                        || self.confirm_name == g.path.rsplit('\\').next().expect("path component"))
            })
    }
    pub fn diagnostic_slot(&self, kind: DiagnosticKind) -> &DiagnosticTaskSlot {
        match kind {
            DiagnosticKind::Linter => &self.linter_slot,
            DiagnosticKind::Bloat => &self.bloat_slot,
            DiagnosticKind::Snapshot | DiagnosticKind::SnapshotDiff => &self.snapshot_slot,
        }
    }

    pub fn diagnostic_slot_mut(&mut self, kind: DiagnosticKind) -> &mut DiagnosticTaskSlot {
        match kind {
            DiagnosticKind::Linter => &mut self.linter_slot,
            DiagnosticKind::Bloat => &mut self.bloat_slot,
            DiagnosticKind::Snapshot | DiagnosticKind::SnapshotDiff => &mut self.snapshot_slot,
        }
    }

    pub fn any_diagnostic_busy(&self) -> bool {
        self.linter_slot.is_busy() || self.bloat_slot.is_busy() || self.snapshot_slot.is_busy()
    }

    pub fn background_running_diagnostics(&self) -> Vec<DiagnosticKind> {
        [&self.linter_slot, &self.bloat_slot, &self.snapshot_slot]
            .into_iter()
            .filter(|slot| slot.is_busy() && self.active_modal != Some(slot.active_kind.modal()))
            .map(|slot| slot.active_kind)
            .collect()
    }

    pub fn close_overlays(&mut self) {
        self.active_modal = None;
        self.active_drawer = None;
        self.context_menu = None;
        self.new_menu = false;
        self.pending_command = None;
        self.danger_guard = None;
        self.text_focus = None;
        self.overlay_scroll = 0.0;
        self.confirmation_changes.clear();
        self.confirmation_losses.clear();
        self.keyboard_focus = self.return_focus.take();
        if let Some(HitTarget::Focus(focus)) = self.keyboard_focus {
            self.text_focus = Some(focus);
            if let Some(text) = self.focused_text() {
                self.text_selection = self.text_selection.constrained(text);
            } else {
                self.text_focus = None;
                self.keyboard_focus = None;
            }
        }
    }
}

#[cfg(test)]
mod overlay_tests {
    use super::*;
    use crate::anim::{AnimFrame, FrameRequest};
    use std::time::Duration;

    #[test]
    fn search_navigation_distinguishes_keys_from_default_values() {
        let mut state = UiState {
            search_results: vec![
                SearchResult {
                    path: r"HKCU\Software\Example".into(),
                    name: String::new(),
                    preview: String::new(),
                    reg_type: RegType::None,
                },
                SearchResult {
                    path: r"HKCU\Software\Example".into(),
                    name: String::new(),
                    preview: "default".into(),
                    reg_type: RegType::Sz,
                },
            ],
            ..UiState::default()
        };
        state.search_key_results.insert(0);
        assert_eq!(
            state.search_navigation(0),
            UiCommand::Navigate(r"HKCU\Software\Example".into())
        );
        assert_eq!(
            state.search_navigation(1),
            UiCommand::NavigateToValue {
                path: r"HKCU\Software\Example".into(),
                name: String::new(),
            }
        );
        state.activate(HitTarget::PinSearch);
        assert_eq!(
            state.activate(HitTarget::DockResult(0)),
            [state.search_navigation(0)]
        );
        assert_eq!(
            state.activate(HitTarget::DockResult(1)),
            [state.search_navigation(1)]
        );
    }

    #[test]
    fn new_search_clears_results_and_grouping_together() {
        let mut state = super::super::sample::workspace();
        state.search.query = "Example".into();
        state.search_selected = Some(1);
        state.search_key_results.insert(2);
        state.search_scanned = Some(200);
        state.dock_scroll = 100.0;
        state.activate(HitTarget::RunSearch);
        assert!(state.search_results.is_empty());
        assert!(state.search_key_results.is_empty());
        assert_eq!(state.search_selected, None);
        assert_eq!(state.search_scanned, None);
        assert_eq!(state.dock_scroll, 0.0);
        assert_eq!(state.search_state, LoadState::Loading);
    }

    #[test]
    fn overlay_replacement_restarts_entry_and_preserves_return_focus() {
        let mut state = UiState::default();
        state.activate(HitTarget::Focus(TextFocus::Address));
        state.motion.live = true;
        state.motion.frame = AnimFrame {
            elapsed: Duration::ZERO,
            delta: Duration::ZERO,
            animations_enabled: true,
        };
        state.open_modal(ActiveModal::Settings);
        state.motion.frame.elapsed = Duration::from_millis(300);
        state.motion.overlay.set_visible(true, state.motion.frame);
        assert_eq!(state.motion.opacity(), 1.0);
        state.open_drawer(ActiveDrawer::History);
        assert_eq!(state.motion.opacity(), 0.0);
        assert_eq!(
            state.motion.overlay.frame_request(state.motion.frame),
            FrameRequest::NEXT_FRAME
        );
        state.close_overlays();
        assert_eq!(state.text_focus, Some(TextFocus::Address));
        state.motion.frame.animations_enabled = false;
        state.open_modal(ActiveModal::Settings);
        assert_eq!(state.motion.opacity(), 1.0);
    }
}
