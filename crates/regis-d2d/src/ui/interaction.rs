use super::*;
use crate::Point;
use regis_core::RegType;

impl UiState {
    pub fn context_entries(&self, menu: &ContextMenu) -> Vec<ContextMenuEntry> {
        use ContextAction as A;
        use ContextMenuEntry::{Item, Separator};
        let item = |label: &'static str,
                    action: ContextAction,
                    shortcut: &'static str,
                    enabled: bool,
                    danger: bool| Item {
            label,
            action,
            shortcut,
            enabled,
            danger,
        };
        let writable = !self.read_only_lock;
        match &menu.kind {
            ContextMenuKind::NewMenu { .. } => vec![
                item("新建子键", A::NewKey, "", writable, false),
                item("新建值", A::NewValue, "", writable, false),
            ],
            ContextMenuKind::TreeNode { path, index } => {
                let node = self.tree_nodes.get(*index);
                let expandable = node.is_some_and(TreeNode::expandable);
                let expanded = node.is_some_and(|n| n.expanded);
                let is_subkey = path.contains('\\');
                let can_mirror = path
                    .parse::<regis_core::RegPath>()
                    .is_ok_and(|p| p.mirror_hklm_hkcu().is_some());
                let bookmarked = self.bookmarks.iter().any(|b| b.path == *path);
                let paste_label = match self.internal_clipboard {
                    Some(ClipboardItemKind::Key) => "粘贴子键到此处",
                    Some(ClipboardItemKind::Values(_)) => "粘贴值到此处",
                    None => "粘贴到此处",
                };
                vec![
                    item(
                        if expanded { "折叠" } else { "展开" },
                        A::ToggleExpand,
                        "",
                        expandable,
                        false,
                    ),
                    Separator,
                    item("新建子键", A::NewKey, "", writable, false),
                    item("复制子键", A::CopySubkey, "Ctrl+C", is_subkey, false),
                    item(
                        paste_label,
                        A::PasteHere,
                        "Ctrl+V",
                        writable && self.internal_clipboard.is_some(),
                        false,
                    ),
                    item("重命名", A::Rename, "F2", writable && is_subkey, false),
                    item("删除键", A::Delete, "Del", writable && is_subkey, true),
                    Separator,
                    item("复制完整路径", A::CopyPath, "", true, false),
                    item("复制键名", A::CopyKeyName, "", true, false),
                    item("切换 HKLM⇄HKCU", A::MirrorHive, "", can_mirror, false),
                    item("切换 64⇄32 视图", A::MirrorWow64, "", true, false),
                    item(
                        if bookmarked {
                            "取消收藏"
                        } else {
                            "收藏此键"
                        },
                        A::ToggleBookmark,
                        "Ctrl+D",
                        true,
                        false,
                    ),
                    Separator,
                    item("导出此键 (.reg)", A::ExportKeyReg, "", true, false),
                    item("扫描此键死链", A::ScanKeyLinter, "", true, false),
                    item("此键膨胀分析", A::AnalyzeKeyBloat, "", true, false),
                ]
            }
            ContextMenuKind::ValueRow { index, .. } => {
                let value = self.current_values.get(*index);
                let can_rename = writable && value.is_some_and(|v| !v.value.name.is_empty());
                let paste_label = match self.internal_clipboard {
                    Some(ClipboardItemKind::Key) => "粘贴子键到此处",
                    Some(ClipboardItemKind::Values(_)) => "粘贴值到此处",
                    None => "粘贴到此处",
                };
                let has_file_jump = value.is_some_and(|v| {
                    v.cards
                        .iter()
                        .any(|c| c.kind == SemanticKind::FilePath && c.jump.is_some())
                });
                let has_clsid_jump = value.is_some_and(|v| {
                    v.cards
                        .iter()
                        .any(|c| c.kind == SemanticKind::Clsid && c.jump.is_some())
                });
                let has_reg_jump = value.is_some_and(|v| {
                    v.cards
                        .iter()
                        .any(|c| c.kind == SemanticKind::RegistryPath && c.jump.is_some())
                });
                let mut entries = vec![
                    item("编辑值", A::EditValue, "Enter", writable, false),
                    item("复制值", A::CopyValueItem, "Ctrl+C", value.is_some(), false),
                    item(
                        paste_label,
                        A::PasteHere,
                        "Ctrl+V",
                        writable && self.internal_clipboard.is_some(),
                        false,
                    ),
                    item("重命名值", A::RenameValue, "F2", can_rename, false),
                    item("删除值", A::Delete, "Del", writable, true),
                ];
                if has_file_jump || has_clsid_jump || has_reg_jump {
                    entries.push(Separator);
                    if has_file_jump {
                        entries.push(item(
                            "在资源管理器中定位文件",
                            A::LocateFile,
                            "",
                            true,
                            false,
                        ));
                    }
                    if has_clsid_jump {
                        entries.push(item("跳转到 CLSID 键", A::JumpClsid, "", true, false));
                    }
                    if has_reg_jump {
                        entries.push(item("跳转到注册表键", A::JumpRegistryPath, "", true, false));
                    }
                }
                entries.extend([
                    Separator,
                    item("复制值名称", A::CopyName, "", value.is_some(), false),
                    item("复制值数据", A::CopyData, "", value.is_some(), false),
                    item("复制十六进制", A::CopyHex, "", value.is_some(), false),
                    item("固定为浮动对比卡片", A::Pin, "", value.is_some(), false),
                    Separator,
                    item(
                        "新建字符串值 (REG_SZ)",
                        A::NewTypedValue(RegType::Sz),
                        "",
                        writable,
                        false,
                    ),
                    item(
                        "新建 DWORD (32 位)",
                        A::NewTypedValue(RegType::Dword),
                        "",
                        writable,
                        false,
                    ),
                    item(
                        "新建 QWORD (64 位)",
                        A::NewTypedValue(RegType::Qword),
                        "",
                        writable,
                        false,
                    ),
                    item(
                        "新建多字符串 (REG_MULTI_SZ)",
                        A::NewTypedValue(RegType::MultiSz),
                        "",
                        writable,
                        false,
                    ),
                    item(
                        "新建可扩展字符串 (REG_EXPAND_SZ)",
                        A::NewTypedValue(RegType::ExpandSz),
                        "",
                        writable,
                        false,
                    ),
                    item(
                        "新建二进制值 (REG_BINARY)",
                        A::NewTypedValue(RegType::Binary),
                        "",
                        writable,
                        false,
                    ),
                ]);
                entries
            }
            ContextMenuKind::ValueBlank { .. } => {
                let paste_label = match self.internal_clipboard {
                    Some(ClipboardItemKind::Key) => "粘贴子键到此处",
                    Some(ClipboardItemKind::Values(_)) => "粘贴值到此处",
                    None => "粘贴到此处",
                };
                vec![
                    item("新建子键", A::NewKey, "", writable, false),
                    item(
                        paste_label,
                        A::PasteHere,
                        "Ctrl+V",
                        writable && self.internal_clipboard.is_some(),
                        false,
                    ),
                    Separator,
                    item(
                        "新建字符串值 (REG_SZ)",
                        A::NewTypedValue(RegType::Sz),
                        "",
                        writable,
                        false,
                    ),
                    item(
                        "新建 DWORD (32 位)",
                        A::NewTypedValue(RegType::Dword),
                        "",
                        writable,
                        false,
                    ),
                    item(
                        "新建 QWORD (64 位)",
                        A::NewTypedValue(RegType::Qword),
                        "",
                        writable,
                        false,
                    ),
                    item(
                        "新建多字符串 (REG_MULTI_SZ)",
                        A::NewTypedValue(RegType::MultiSz),
                        "",
                        writable,
                        false,
                    ),
                    item(
                        "新建可扩展字符串 (REG_EXPAND_SZ)",
                        A::NewTypedValue(RegType::ExpandSz),
                        "",
                        writable,
                        false,
                    ),
                    item(
                        "新建二进制值 (REG_BINARY)",
                        A::NewTypedValue(RegType::Binary),
                        "",
                        writable,
                        false,
                    ),
                    Separator,
                    item("刷新", A::Refresh, "F5", true, false),
                    item("复制当前键路径", A::CopyPath, "", true, false),
                ]
            }
            ContextMenuKind::Tab { index, .. } => {
                let multi = self.tabs.len() > 1;
                let has_right = *index + 1 < self.tabs.len();
                vec![
                    item("新建标签", A::NewTab, "Ctrl+T", true, false),
                    item("复制标签", A::DuplicateTab, "", true, false),
                    Separator,
                    item("关闭标签", A::CloseTab, "Ctrl+W", multi, false),
                    item("关闭其他标签", A::CloseOtherTabs, "", multi, false),
                    item("关闭右侧标签", A::CloseTabsToRight, "", has_right, false),
                ]
            }
            ContextMenuKind::TextInput { .. } => {
                let editable = self.text_editable();
                let text = self.focused_text().unwrap_or("");
                let has_selection = !self.text_selection.range().is_empty();
                let non_empty = !text.is_empty();
                vec![
                    item(
                        "撤销",
                        A::TextUndo,
                        "Ctrl+Z",
                        editable && self.text_can_undo,
                        false,
                    ),
                    item(
                        "重做",
                        A::TextRedo,
                        "Ctrl+Y",
                        editable && self.text_can_redo,
                        false,
                    ),
                    Separator,
                    item(
                        "剪切",
                        A::TextCut,
                        "Ctrl+X",
                        editable && has_selection,
                        false,
                    ),
                    item("复制", A::TextCopy, "Ctrl+C", has_selection, false),
                    item("粘贴", A::TextPaste, "Ctrl+V", editable, false),
                    Separator,
                    item("全选", A::TextSelectAll, "Ctrl+A", non_empty, false),
                    item("清空", A::TextClear, "", editable && non_empty, true),
                ]
            }
            ContextMenuKind::InspectorItem { value_text, .. }
            | ContextMenuKind::RecordingChange { value_text, .. } => vec![
                item("在树中定位", A::LocateInTree, "", true, false),
                item("在新标签页打开", A::OpenTab, "", true, false),
                Separator,
                item("复制完整路径", A::CopyPath, "", true, false),
                item(
                    "复制值 / 解码内容",
                    A::CopyValueOrDecode,
                    "",
                    value_text.as_deref().is_some_and(|t| !t.is_empty()),
                    false,
                ),
            ],
            ContextMenuKind::InspectorMore { .. } => {
                let mut entries = vec![item("复制键路径", A::CopyPath, "", true, false)];
                if self.selected_value.is_some() {
                    entries.push(item("复制值名称", A::CopyName, "", true, false));
                    entries.push(item("复制值数据", A::CopyData, "", true, false));
                    entries.push(item("固定为浮动对比卡片", A::Pin, "", true, false));
                }
                if self.sidebar_mode == SidebarMode::ByApp {
                    entries.push(item("在注册表树中打开", A::LocateInTree, "", true, false));
                }
                entries.push(Separator);
                entries.push(item("刷新当前键", A::Refresh, "F5", true, false));
                entries.push(item("关闭键检查器", A::CloseInspector, "", true, false));
                entries
            }
            ContextMenuKind::DiagnosticItem { value_text, .. }
            | ContextMenuKind::AppHit { value_text, .. }
            | ContextMenuKind::SearchHit { value_text, .. } => vec![
                item("在树中定位", A::LocateInTree, "", true, false),
                item("在新标签页打开", A::OpenTab, "", true, false),
                Separator,
                item("复制完整路径", A::CopyPath, "", true, false),
                item(
                    "复制值 / 解码内容",
                    A::CopyValueOrDecode,
                    "",
                    !value_text.is_empty(),
                    false,
                ),
            ],
            ContextMenuKind::HistoryEntry { value_text, .. } => vec![
                item("在树中定位", A::LocateInTree, "", true, false),
                item("在新标签页打开", A::OpenTab, "", true, false),
                Separator,
                item("复制完整路径", A::CopyPath, "", true, false),
                item(
                    "复制值 / 解码内容",
                    A::CopyValueOrDecode,
                    "",
                    value_text.as_deref().is_some_and(|t| !t.is_empty()),
                    false,
                ),
                Separator,
                item("撤销此项", A::RollbackHistory, "", writable, true),
            ],
        }
    }

    pub fn step_context_menu(&mut self, down: bool) {
        let Some(menu) = self.context_menu.clone() else {
            return;
        };
        let entries = self.context_entries(&menu);
        let enabled_indices: Vec<usize> = entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| {
                matches!(e, ContextMenuEntry::Item { enabled: true, .. }).then_some(i)
            })
            .collect();
        if enabled_indices.is_empty() {
            return;
        }
        let next = match menu
            .selected
            .and_then(|sel| enabled_indices.iter().position(|&i| i == sel))
        {
            Some(pos) if down => enabled_indices[(pos + 1) % enabled_indices.len()],
            Some(pos) => enabled_indices[(pos + enabled_indices.len() - 1) % enabled_indices.len()],
            None if down => enabled_indices[0],
            None => *enabled_indices.last().expect("nonempty"),
        };
        if let Some(m) = &mut self.context_menu {
            m.selected = Some(next);
        }
    }

    pub fn activate(&mut self, target: HitTarget) -> Vec<UiCommand> {
        use HitTarget as H;
        use UiCommand as C;
        let previous_focus = self.text_focus;
        let mut out = Vec::new();
        if matches!(
            target,
            H::ClearSearch
                | H::SearchCase
                | H::SearchMatch(_)
                | H::SearchRange
                | H::SearchType
                | H::SearchModified
        ) {
            if self.search_state == LoadState::Loading {
                out.push(C::StopSearch);
            }
            self.invalidate_search_results();
        }
        match target {
            H::Import => {
                self.open_modal(ActiveModal::Import);
                self.import_state = LoadState::Loading;
                self.import_preview.clear();
                out.push(C::RequestImport);
            }
            H::ImportSubmit => {
                if self.import_state == LoadState::Ready
                    && !self.import_preview.is_empty()
                    && !self.read_only_lock
                {
                    self.import_state = LoadState::Loading;
                    out.push(C::CommitImport);
                }
            }
            H::Theme => {
                if self.theme_mode != crate::theme::ThemeMode::HighContrast {
                    self.theme_mode = if self.theme_mode == crate::theme::ThemeMode::Light {
                        crate::theme::ThemeMode::Dark
                    } else {
                        crate::theme::ThemeMode::Light
                    };
                    self.palette = if self.theme_mode == crate::theme::ThemeMode::Dark {
                        crate::theme::ThemePalette::DARK
                    } else {
                        crate::theme::ThemePalette::LIGHT
                    };
                }
            }
            H::Minimize => out.push(C::MinimizeWindow),
            H::Maximize => out.push(C::MaximizeWindow),
            H::WindowClose => out.push(C::CloseWindow),
            H::InspectorPivot(pivot) => {
                self.right_open = true;
                self.right_mode = RightMode::Inspector;
                self.inspector_pivot = pivot;
                self.inspector_scroll = 0.0;
                self.text_focus = None;
                self.keyboard_focus = None;
            }
            H::VerifyApproval(id) => {
                if !self.approval_verified.remove(&id) {
                    self.approval_verified.insert(id);
                }
            }
            H::DismissInfo => {
                if self.info_bar.take().is_some() {
                    if self.rehearsing {
                        self.rehearsing = false;
                        out.push(C::ToggleRehearsal);
                    }
                } else {
                    self.dismissed_hkcr_target = self.hkcr_target.clone();
                }
            }
            H::InfoAction => {
                if let Some(info) = &self.info_bar {
                    if let Some((_, command)) = &info.action {
                        out.push(command.clone());
                    }
                } else if let Some(target) = &self.hkcr_target {
                    out.push(C::Navigate(target.clone()));
                }
            }
            // No hive writer is available in this build. Never imply backup coverage.
            H::ConfirmBackup => {
                self.backup_hive = false;
                if self.confirmation_tier == regis_core::shield::RiskTier::T0
                    && !self.rehearsing
                    && let Some(guard) = &self.danger_guard
                    && guard.request_id != 0
                    && !guard.blocked
                {
                    self.snapshot_before_confirmation = (self.snapshot_before_confirmation
                        != Some(guard.request_id))
                    .then_some(guard.request_id);
                }
            }
            H::SkipT1 => self.confirmation_skip_t1 = !self.confirmation_skip_t1,
            H::SearchCase => {
                self.search_filters.case_sensitive = !self.search_filters.case_sensitive;
            }
            H::SearchRange => {
                self.search_filters.range = match self.search_filters.range {
                    SearchRange::All => SearchRange::Hive,
                    SearchRange::Hive => SearchRange::CurrentKey,
                    SearchRange::CurrentKey => SearchRange::All,
                }
            }
            H::SearchType => {
                self.search_filters.reg_type = match self.search_filters.reg_type {
                    None => Some(RegType::Sz),
                    Some(RegType::Sz) => Some(RegType::ExpandSz),
                    Some(RegType::ExpandSz) => Some(RegType::Dword),
                    Some(RegType::Dword) => Some(RegType::Qword),
                    Some(RegType::Qword) => Some(RegType::MultiSz),
                    Some(RegType::MultiSz) => Some(RegType::Binary),
                    _ => None,
                }
            }
            H::SearchModified => {
                self.search_filters.modified_within_days =
                    match self.search_filters.modified_within_days {
                        None => Some(1),
                        Some(1) => Some(7),
                        _ => None,
                    }
            }
            H::SearchMatch(field) => {
                let flag = match field {
                    SearchField::Keys => &mut self.search_filters.keys,
                    SearchField::Names => &mut self.search_filters.names,
                    SearchField::Data => &mut self.search_filters.data,
                };
                *flag = !*flag;
            }
            H::StopSearch => out.push(C::StopSearch),
            H::NewMenu | H::MoreKey | H::MoreValue => {
                self.new_menu = target == H::NewMenu;
                let pos = Point::new(self.left_width + 30.0, 140.0);
                let kind = if target == H::NewMenu {
                    ContextMenuKind::NewMenu {
                        path: self.path().into(),
                    }
                } else if target == H::MoreValue {
                    let path = self
                        .inspected_app_hit()
                        .map(|hit| hit.path.clone())
                        .unwrap_or_else(|| self.path().into());
                    ContextMenuKind::InspectorMore { path }
                } else {
                    let index = self
                        .tree_nodes
                        .iter()
                        .position(|n| n.path == self.path())
                        .unwrap_or(0);
                    ContextMenuKind::TreeNode {
                        path: self.path().into(),
                        index,
                    }
                };
                self.context_menu = Some(ContextMenu::new(pos, kind));
                self.text_focus = None;
            }
            H::Byte(index) => self.byte_cursor = Some(index),
            H::Block
            | H::Disabled(_)
            | H::ScrollBlock
            | H::Scroll(_)
            | H::ScrollThumb { .. }
            | H::Splitter(_)
            | H::PinDrag(_) => {}
            H::DismissOverlay | H::CloseOverlay => {
                if self.context_menu.take().is_none() {
                    if self.active_modal == Some(ActiveModal::DangerGuard)
                        && self.pending_command.is_none()
                        && let Some(guard) = &self.danger_guard
                        && guard.request_id != 0
                    {
                        out.push(C::CancelConfirmation(guard.request_id));
                    }
                    self.close_overlays();
                }
            }
            H::Focus(focus) => {
                if focus == TextFocus::Address && previous_focus != Some(focus) {
                    self.address_input = self.path().into();
                }
                if focus == TextFocus::Search && self.active_modal != Some(ActiveModal::Search) {
                    self.sidebar_mode = SidebarMode::RegistryTree;
                    self.search_active = true;
                }
                self.text_focus = Some(focus);
                self.keyboard_focus = Some(H::Focus(focus));
            }
            H::Search => {
                self.close_overlays();
                self.sidebar_mode = SidebarMode::RegistryTree;
                self.search_active = true;
                self.text_focus = Some(TextFocus::Search);
                self.keyboard_focus = Some(H::Focus(TextFocus::Search));
            }
            H::CloseSearch => {
                self.search_active = false;
                if self.text_focus == Some(TextFocus::Search) {
                    self.text_focus = None;
                }
                if matches!(
                    self.keyboard_focus,
                    Some(HitTarget::SearchResult(_) | HitTarget::Focus(TextFocus::Search))
                ) {
                    self.keyboard_focus = None;
                }
            }
            H::SearchScope(global) => {
                self.search_filters.range = if global {
                    SearchRange::All
                } else {
                    SearchRange::CurrentKey
                };
                if self.search_state == LoadState::Loading {
                    out.push(C::StopSearch);
                }
                self.invalidate_search_results();
                if !self.search.query.trim().is_empty() {
                    out.extend(self.activate(H::RunSearch));
                }
            }
            H::Record => out.push(if self.recording {
                C::ToggleRecord
            } else {
                C::OpenRecordings
            }),
            H::StartRecording => {
                self.close_overlays();
                out.push(C::ToggleRecord);
            }
            H::Recording(index) => {
                self.recording_selected = Some(index);
                self.overlay_scroll = 0.0;
            }
            H::RecordingList => {
                self.recording_selected = None;
                self.overlay_scroll = 0.0;
            }
            H::DiagnosticScope(global) => {
                self.diagnostic_global = global;
                let kind = if self.active_modal == Some(ActiveModal::Toolbox(ToolboxTab::Linter)) {
                    DiagnosticKind::Linter
                } else {
                    DiagnosticKind::Bloat
                };
                out.push(C::CancelTool(kind));
                self.diagnostic_slot_mut(kind).start(kind);
                out.push(if kind == DiagnosticKind::Linter {
                    C::RunLinter
                } else {
                    C::RunBloat
                });
            }
            H::ClearSearch => {
                self.search.query.clear();
                self.text_focus = Some(TextFocus::Search);
                self.text_selection = Default::default();
            }
            H::Rehearsal => out.push(C::ToggleRehearsal),
            H::Toolbox => self.open_modal(ActiveModal::Toolbox(ToolboxTab::Recipes)),
            H::History => self.open_drawer(ActiveDrawer::History),
            H::Settings => self.open_modal(ActiveModal::Settings),
            H::Privilege => self.open_modal(ActiveModal::Privilege),
            H::ReadOnly => out.push(C::ToggleReadOnly),
            H::Pro => out.push(C::TogglePro),
            H::OpenMcp => {
                if self.right_open && self.right_mode == RightMode::Mcp {
                    self.right_open = false;
                    self.keyboard_focus = None;
                } else {
                    self.right_mode = RightMode::Mcp;
                    self.right_open = true;
                    if !self.pending_approvals.is_empty() {
                        self.mcp_tab = McpTab::Conversation;
                        self.approvals_scroll = 0.0;
                    }
                    self.keyboard_focus = Some(H::McpTab(self.mcp_tab));
                }
                self.text_focus = None;
            }
            H::ToggleLeft => {
                self.left_open = !self.left_open;
                self.text_focus = None;
            }
            H::CloseRight | H::DismissRight => {
                self.right_open = false;
                self.text_focus = None;
                self.keyboard_focus = None;
            }
            H::CommandPalette => {
                self.open_modal(ActiveModal::Commands);
                self.command_query.clear();
                self.text_selection = Default::default();
                self.command_selected = 0;
                self.text_focus = Some(TextFocus::Command);
                self.keyboard_focus = Some(H::Focus(TextFocus::Command));
            }
            H::RunCommand(index) => {
                if let Some(target) = self.palette_target(index) {
                    self.close_overlays();
                    self.text_focus = None;
                    self.keyboard_focus = None;
                    if target == H::NewMenu {
                        self.open_new(NewItemKind::Key);
                    } else {
                        out.extend(self.activate(target));
                    }
                }
            }
            H::ClearValueFilter => {
                self.value_filter.clear();
                self.values_scroll = 0.0;
                self.text_focus = None;
                self.keyboard_focus = None;
            }
            H::RenameKey => {
                let path = match self.keyboard_focus {
                    Some(H::Tree(index) | H::ExpandTree(index)) => {
                        self.tree_nodes[index].path.clone()
                    }
                    _ => self.path().to_owned(),
                };
                if !self.read_only_lock && path.contains('\\') {
                    self.open_new(NewItemKind::RenameKey);
                    self.new_name = path.rsplit('\\').next().expect("key name").into();
                    self.new_item_path = path;
                }
            }
            H::ToggleRight => {
                self.right_open = !self.right_open;
                self.text_focus = None;
                self.keyboard_focus = None;
            }
            H::ToggleDock => self.dock_open = !self.dock_open,
            H::DismissClipboard => self.clipboard_hint = None,
            H::JumpClipboard => {
                if let Some(path) = self.clipboard_hint.take() {
                    out.push(C::Navigate(path));
                }
            }
            H::Bookmark(i) => out.push(C::Navigate(self.bookmarks[i].path.clone())),
            H::ToggleBookmarks => self.bookmarks_collapsed = !self.bookmarks_collapsed,
            H::Tree(i) => {
                self.keyboard_focus = Some(HitTarget::Tree(i));
                self.text_focus = None;
                out.push(C::Navigate(self.tree_nodes[i].path.clone()));
            }
            H::ExpandTree(i) if self.tree_nodes[i].expandable() => {
                self.keyboard_focus = Some(H::Tree(i));
                self.text_focus = None;
                let n = &mut self.tree_nodes[i];
                if n.expanded && !matches!(n.children_state, LoadState::Error(_)) {
                    n.expanded = false;
                } else {
                    n.expanded = true;
                    if matches!(n.children_state, LoadState::Idle | LoadState::Error(_)) {
                        n.children_state = LoadState::Loading;
                        out.push(C::ExpandTreeNode(n.path.clone()));
                    }
                }
            }
            H::ExpandTree(_) => {}
            H::Tab(id) => out.push(C::SwitchTab(id)),
            H::CloseTab(id) if self.tabs.len() > 1 => out.push(C::CloseTab(id)),
            H::CloseTab(_) => {}
            H::NewTab => out.push(C::NewTab),
            H::Back if self.active().can_back => out.push(C::Back),
            H::Forward if self.active().can_forward => out.push(C::Forward),
            H::Up if self.path().contains('\\') => out.push(C::Up),
            H::Back | H::Forward | H::Up => {}
            H::Refresh => out.push(C::Refresh),
            H::Breadcrumb(path) | H::DecodeJump(path) => out.push(C::Navigate(path)),
            H::ToggleBookmark => out.push(C::ToggleBookmark),
            H::CopyPath => out.push(C::CopyText(self.path().to_owned())),
            H::MirrorHive if self.can_mirror_hive() => out.push(C::ToggleMirrorHive),
            H::MirrorHive => {}
            H::MirrorWow64 => out.push(C::ToggleMirrorWow64),
            H::Sort(column) => {
                self.value_sort = Some(ValueSort {
                    column,
                    descending: self
                        .value_sort
                        .is_some_and(|s| s.column == column && !s.descending),
                });
                self.values_scroll = 0.0;
            }
            H::Value(index) => {
                self.select_value(index);
                self.keyboard_focus = Some(H::Value(index));
                out.push(C::SelectValue(index));
            }
            H::CheckValue(i) => {
                if !self.checked_values.remove(&i) {
                    self.checked_values.insert(i);
                }
            }
            H::CheckAll => {
                let rows = self.visible_values();
                if rows.iter().all(|i| self.checked_values.contains(i)) {
                    for i in rows {
                        self.checked_values.remove(&i);
                    }
                } else {
                    self.checked_values.extend(rows);
                }
            }
            H::NewValue => self.open_new(NewItemKind::Value),
            H::Export => {
                self.open_export(self.path().to_owned(), &mut out);
            }
            H::Watch => out.push(C::ToggleWatch(self.path().into())),
            H::RightMode(mode) => {
                self.right_mode = mode;
                self.text_focus = None;
            }
            H::Pin => self.pin_selected(),
            H::DeleteValue => {
                if !self.read_only_lock
                    && !self.search_active
                    && self.sidebar_mode == SidebarMode::RegistryTree
                    && let Some(i) = self.selected_value
                    && self.current_values.get(i).is_some()
                {
                    let name = self.current_values[i].value.name.clone();
                    self.open_modal(ActiveModal::DangerGuard);
                    self.pending_command = Some(C::DeleteValue {
                        path: self.path().into(),
                        name: name.clone(),
                    });
                    let detail = format!("删除值：{name}");
                    self.confirmation_changes = vec![PreviewChange {
                        target: None,
                        path: self.path().into(),
                        name,
                        before: Some(self.current_values[i].copy_data()),
                        after: None,
                        tier: self
                            .key_risk
                            .as_ref()
                            .map_or(regis_core::shield::RiskTier::T2, |r| r.tier),
                    }];
                    self.confirmation_tier = self
                        .key_risk
                        .as_ref()
                        .map_or(regis_core::shield::RiskTier::T2, |r| r.tier);
                    self.danger_guard = Some(DangerGuard {
                        request_id: 0,
                        path: self.path().into(),
                        detail,
                        blocked: false,
                    });
                }
            }
            H::ApplyEdit => {
                if !self.read_only_lock
                    && let Some(d) = &mut self.inspector_draft
                    && d.dirty
                    && d.error.is_none()
                    && !d.submitting
                {
                    let command = C::ApplyValueEdit {
                        path: d.path.clone(),
                        value: d.value.clone(),
                    };
                    // The host owns the final target, before-image and risk decision.
                    // Submission never means consent; the host may require a guard.
                    d.submitting = true;
                    d.submit_error = None;
                    out.push(command);
                }
            }
            H::ResetEdit => {
                if let Some(d) = &mut self.inspector_draft
                    && !d.submitting
                {
                    d.reset();
                    d.update_environment(&self.environment);
                    self.text_focus = None;
                }
            }
            H::ToggleBit(bit) => {
                if !self.read_only_lock
                    && let Some(d) = &mut self.inspector_draft
                    && !d.submitting
                {
                    d.toggle_bit(bit);
                    self.text_focus = None;
                }
            }
            H::AddMultiLine => {
                if !self.read_only_lock
                    && let Some(d) = &mut self.inspector_draft
                    && !d.submitting
                {
                    d.add_line();
                }
            }
            H::RemoveMultiLine(i) => {
                if !self.read_only_lock
                    && let Some(d) = &mut self.inspector_draft
                    && !d.submitting
                {
                    d.remove_line(i);
                    self.text_focus = None;
                }
            }
            H::Approve(id) => self.resolve_approval(id, true, &mut out),
            H::Reject(id) => self.resolve_approval(id, false, &mut out),
            H::RejectAll => {
                let ids: Vec<_> = self.pending_approvals.iter().map(|a| a.id).collect();
                for id in ids {
                    self.resolve_approval(id, false, &mut out);
                }
            }
            H::ApprovalJump(id) => {
                let a = self
                    .pending_approvals
                    .iter()
                    .find(|a| a.id == id)
                    .expect("approval hit");
                out.push(C::NavigateToValue {
                    path: a.path.clone(),
                    name: a.name.clone(),
                });
                self.right_mode = RightMode::Inspector;
                self.close_overlays();
            }
            H::McpQuick(prompt) => {
                if self.mcp_connected && !self.mcp_submitting {
                    self.mcp_input = prompt;
                    self.text_focus = None;
                    out.extend(self.activate(H::SendMcp));
                }
            }
            H::SendMcp => {
                if self.mcp_connected && !self.mcp_submitting && !self.mcp_input.trim().is_empty() {
                    self.mcp_submitting = true;
                    self.mcp_error = None;
                    out.push(C::SendMcp(self.mcp_input.clone()));
                }
            }
            H::McpTab(tab) => {
                self.mcp_tab = tab;
                self.keyboard_focus = Some(H::McpTab(tab));
                if tab == McpTab::Conversation {
                    self.approvals_scroll = 0.0;
                }
                self.mcp_scroll = 0.0;
                self.text_focus = None;
            }
            H::McpPolicy(policy) => out.push(C::SetMcpPolicy(policy)),
            H::ToggleMcp => out.push(C::ToggleMcp),
            H::McpTool(i) => out.push(C::ToggleMcpTool(self.mcp_tools[i].0.clone())),
            H::OpenMcpDrawer => self.open_drawer(ActiveDrawer::Mcp),
            H::CopyMcpToken if self.mcp_connected => out.push(C::CopyMcpToken),
            H::CopyMcpToken => {}
            H::CopyMcpConfig => out.push(C::CopyText(self.mcp_config.clone())),
            H::DockTab(tab) => {
                self.dock_tab = tab;
                self.dock_open = true;
                self.dock_scroll = 0.0;
            }
            H::DockResult(i) => {
                out.push(match self.dock_tab {
                    DockTab::Search if i >= self.search_results.len() => return out,
                    DockTab::Search => self.search_navigation(i),
                    DockTab::McpAudit => C::Navigate(self.audit_logs[i].path.clone()),
                    DockTab::Watch => C::NavigateResult {
                        target: self
                            .watch_events
                            .get(i)
                            .and_then(|event| event.target.clone()),
                        new_tab: false,
                    },
                });
            }
            H::Undo if self.undo_depth > 0 && !self.read_only_lock => out.push(C::Undo),
            H::Redo if self.redo_depth > 0 && !self.read_only_lock => out.push(C::Redo),
            H::Undo | H::Redo => {}
            H::SearchRegex => {
                self.search.regex = !self.search.regex;
                if self.search_state == LoadState::Loading {
                    out.push(C::StopSearch);
                }
                self.invalidate_search_results();
            }
            H::RunSearch => {
                if !self.search.query.trim().is_empty() && self.search_state != LoadState::Loading {
                    if self.active_modal != Some(ActiveModal::Search) {
                        self.sidebar_mode = SidebarMode::RegistryTree;
                        self.search_active = true;
                    }
                    self.search_state = LoadState::Loading;
                    self.overlay_scroll = 0.0;
                    self.search_scroll = 0.0;
                    self.search_selected = None;
                    self.search_results.clear();
                    self.search_key_results.clear();
                    self.search_scanned = None;
                    self.dock_scroll = 0.0;
                    out.push(if self.search_filters == SearchFilters::default() {
                        C::RunSearch(self.search.clone())
                    } else {
                        C::SearchFiltered {
                            request: self.search.clone(),
                            filters: self.search_filters.clone(),
                        }
                    });
                }
            }
            H::PinSearch => {
                self.close_overlays();
                self.search_active = false;
                self.dock_tab = DockTab::Search;
                self.dock_open = true;
                self.dock_scroll = 0.0;
            }
            H::SearchResult(i) => {
                if i >= self.search_results.len() {
                    return out;
                }
                out.push(self.search_navigation(i));
                if self.search_active {
                    self.search_selected = Some(i);
                    self.right_open = true;
                    self.right_mode = RightMode::Inspector;
                    self.keyboard_focus = Some(H::SearchResult(i));
                    self.text_focus = None;
                } else {
                    self.close_overlays();
                }
            }
            H::ExportChoice(format) => {
                self.export_format = format;
                self.export_preview.clear();
                out.push(C::RequestExportPreview {
                    path: self.export_path.clone(),
                    format,
                });
            }
            H::ExportSubmit | H::ExportCopy if self.export_preview.is_empty() => {}
            H::ExportSubmit => out.push(C::ExportFormat {
                path: self.export_path.clone(),
                format: self.export_format,
            }),
            H::ExportCopy => out.push(C::CopyText(self.export_preview.clone())),
            H::ToolboxTab(tab) => {
                self.active_modal = Some(ActiveModal::Toolbox(tab));
                self.overlay_scroll = 0.0;
            }
            H::RunLinter | H::RunBloat => {
                let kind = if target == H::RunLinter {
                    DiagnosticKind::Linter
                } else {
                    DiagnosticKind::Bloat
                };
                let modal = kind.modal();
                let already_open = self.active_modal == Some(modal);
                let slot = self.diagnostic_slot(kind);
                if slot.is_busy() {
                    if !already_open {
                        self.open_modal(modal);
                    }
                } else if !already_open && slot.state == LoadState::Ready {
                    self.open_modal(modal);
                } else {
                    self.open_modal(modal);
                    self.diagnostic_slot_mut(kind).start(kind);
                    out.push(if kind == DiagnosticKind::Linter {
                        C::RunLinter
                    } else {
                        C::RunBloat
                    });
                }
            }
            H::CancelTool(kind) => out.push(C::CancelTool(kind)),
            H::ResumeDiagnostic(kind) => {
                self.open_modal(kind.modal());
            }
            H::Snapshot => {
                if self.snapshot_slot.is_busy() {
                    let modal = self.snapshot_slot.active_kind.modal();
                    if self.active_modal != Some(modal) {
                        self.open_modal(modal);
                    }
                } else if self.snapshots.is_empty() {
                    self.open_modal(ActiveModal::Toolbox(ToolboxTab::Snapshot));
                    out.extend(self.activate(H::TakeSnapshot));
                } else {
                    if self.snapshot_slot.cancelled
                        || matches!(self.snapshot_slot.state, LoadState::Error(_))
                    {
                        self.snapshot_slot.state = LoadState::Ready;
                        self.snapshot_slot.cancelled = false;
                    }
                    self.open_modal(ActiveModal::Toolbox(ToolboxTab::Snapshot));
                }
            }
            H::TakeSnapshot => {
                if !self.snapshot_slot.is_busy() {
                    self.snapshot_slot.start(DiagnosticKind::Snapshot);
                    out.push(C::TakeSnapshot);
                }
            }
            H::CompareSnapshot(id) if !self.snapshot_slot.is_busy() => {
                self.open_modal(ActiveModal::SnapshotDiff);
                self.snapshot_diff.clear();
                self.snapshot_diff_state = LoadState::Loading;
                self.snapshot_slot.start(DiagnosticKind::SnapshotDiff);
                out.push(C::CompareSnapshot(id));
            }
            H::CompareSnapshot(_) => {}
            H::Recipe(id) => {
                if !self.read_only_lock {
                    out.push(C::ApplyRecipe(id));
                }
            }
            H::ToolJump(i) => {
                let kind = match self.active_modal {
                    Some(ActiveModal::Toolbox(ToolboxTab::Bloat)) => DiagnosticKind::Bloat,
                    _ => DiagnosticKind::Linter,
                };
                if let Some(result) = self.diagnostic_slot(kind).results.get(i) {
                    out.push(C::NavigateResult {
                        target: result.target.clone(),
                        new_tab: false,
                    });
                }
                self.close_overlays();
            }
            H::NewKind(kind) => self.open_new(kind),
            H::NewType(kind) => {
                if !self.form_submitting {
                    self.new_type = kind;
                    self.form_error = None;
                }
            }
            H::SubmitNew => self.submit_new(&mut out),
            H::ConfirmDanger => {
                if self.can_confirm() {
                    let g = self.danger_guard.as_ref().expect("confirmation guard");
                    let choice = ConfirmationChoice {
                        tier: self.confirmation_tier,
                        typed_name: (self.confirmation_tier == regis_core::shield::RiskTier::T0)
                            .then(|| self.confirm_name.clone()),
                        backup_hive: self.backup_hive,
                        suppress_t1: self.confirmation_tier == regis_core::shield::RiskTier::T1
                            && self.confirmation_skip_t1,
                    };
                    let applying_draft =
                        matches!(self.pending_command, Some(C::ApplyValueEdit { .. }));
                    if choice.suppress_t1 {
                        self.skip_t1 = true;
                    }
                    let command = match self.pending_command.take() {
                        Some(command)
                            if self.confirmation_tier == regis_core::shield::RiskTier::T2 =>
                        {
                            command
                        }
                        Some(command) => C::Confirmed {
                            command: Box::new(command),
                            choice,
                        },
                        None => C::ConfirmRisk {
                            request_id: g.request_id,
                            choice,
                        },
                    };
                    if applying_draft && let Some(d) = &mut self.inspector_draft {
                        d.submitting = true;
                        d.submit_error = None;
                    }
                    out.push(command);
                    self.close_overlays();
                }
            }
            H::Context(action) => self.context_action(action, &mut out),
            H::ClosePin(id) => self.pinned_cards.retain(|p| p.id != id),
            H::DismissToast(id) => self.toasts.retain(|t| t.id != id),
            H::ToastUndo(id) => {
                if self.undo_depth > 0 && !self.read_only_lock {
                    out.push(C::Undo);
                    self.toasts.retain(|t| t.id != id);
                }
            }
            H::Rollback(id) => {
                if !self.read_only_lock {
                    out.push(C::RollbackHistory(id));
                }
            }
            H::RollbackAll => {
                if !self.read_only_lock && !self.history.is_empty() {
                    out.push(C::RollbackAll);
                }
            }
            H::ExportUndo => out.push(C::ExportUndo),
            H::SetPrivilege(level) => {
                self.pending_privilege = level;
            }
            H::ConfirmPrivilege => {
                let target = self.pending_privilege;
                let changed = target != self.privilege_level;
                self.close_overlays();
                if changed {
                    out.push(C::SetPrivilege(target));
                }
            }
            H::TakeOwnership => {
                if self.pro_mode && !self.read_only_lock {
                    out.push(C::TakeOwnership(self.path().into()));
                }
            }
            H::SidebarMode(mode) => {
                self.sidebar_mode = mode;
                self.text_focus = None;
                self.keyboard_focus = None;
                if mode == SidebarMode::ByApp && self.app_filter.apps_state == LoadState::Idle {
                    self.app_filter.apps_state = LoadState::Loading;
                    out.push(C::LoadInstalledApps);
                }
            }
            H::AppScanPortable => {
                let query = self.app_filter.app_query.trim().to_owned();
                if !query.is_empty() {
                    self.app_filter.hits.clear();
                    self.app_filter.hits_state = LoadState::Loading;
                    self.app_filter.selected_hit = None;
                    self.app_filter.results_scroll = 0.0;
                    out.push(C::ScanPortableApp(query));
                }
            }
            H::AppItem(index) => {
                if let Some(app) = self.app_filter.apps.get(index) {
                    let id = app.id.clone();
                    self.app_filter.selected_app = Some(index);
                    self.app_filter.selected_hit = None;
                    self.app_filter.results_scroll = 0.0;
                    self.app_filter.hits.clear();
                    self.app_filter.hits_state = LoadState::Loading;
                    self.keyboard_focus = Some(H::AppItem(index));
                    self.text_focus = None;
                    out.push(C::SelectApp(id));
                }
            }
            H::AppCategory(category) => {
                self.app_filter.category = category;
                self.app_filter.results_scroll = 0.0;
            }
            H::AppConfidence(include_inferred) => {
                self.app_filter.include_inferred = include_inferred;
                self.app_filter.results_scroll = 0.0;
            }
            H::AppExport => {
                if self.app_filter.can_export_hits()
                    && let Some(app) = self.app_filter.selected_app_entry()
                {
                    out.push(C::ExportAppReg(app.id.clone()));
                }
            }
            H::AppRefresh => {
                self.app_filter.begin_indexing("正在索引应用与注册表…");
                out.push(C::RefreshAppFilter);
            }
            H::AppResult(index) => {
                if let Some(hit) = self.app_filter.hits.get(index).cloned() {
                    self.app_filter.selected_hit = Some(index);
                    self.right_open = true;
                    self.right_mode = RightMode::Inspector;
                    self.inspector_scroll = 0.0;
                    self.keyboard_focus = Some(H::AppResult(index));
                    self.text_focus = None;
                    if self.view_32 != hit.view_32 {
                        self.view_32 = hit.view_32;
                        out.push(C::SetWow64View(hit.view_32));
                    }
                    if let Some(name) = hit.value_name {
                        out.push(C::NavigateToValue {
                            path: hit.path,
                            name,
                        });
                    } else {
                        // The controller saves the old draft before navigating.
                        out.push(C::Navigate(hit.path));
                    }
                }
            }
            H::InspectorOpenInTree => {
                self.sidebar_mode = SidebarMode::RegistryTree;
                self.text_focus = None;
                if let Some(hit) = self.app_filter.selected_hit_entry().cloned() {
                    if self.view_32 != hit.view_32 {
                        self.view_32 = hit.view_32;
                        out.push(C::SetWow64View(hit.view_32));
                    }
                    if let Some(name) = hit.value_name {
                        out.push(C::NavigateToValue {
                            path: hit.path,
                            name,
                        });
                    } else {
                        out.push(C::Navigate(hit.path));
                    }
                } else {
                    out.push(C::Navigate(self.path().to_owned()));
                }
            }
            H::HistoryRow(_)
            | H::DiagnosticRow(_)
            | H::RecordingChangeRow(_)
            | H::InspectorHistoryRow(_)
            | H::DecodeCardRow(_) => {}
            H::LocateFile(path) => out.push(C::LocateFile(path)),
            H::JumpClsid(path) => out.push(C::JumpClsid(path)),
            H::SearchCheck(i) => {
                if i < self.search_results.len() {
                    if !self.search_checked.remove(&i) {
                        self.search_checked.insert(i);
                    }
                    self.search_anchor = Some(i);
                }
            }
            H::SearchSelectAllToggle => {
                let total = self.search_results.len();
                if total > 0 {
                    if self.search_checked.len() == total {
                        self.search_checked.clear();
                    } else {
                        self.search_checked = (0..total).collect();
                    }
                }
            }
            H::SearchBatchDelete => {
                if !self.read_only_lock {
                    let items = self.search_selection_items();
                    if !items.is_empty() {
                        out.push(C::BatchDeleteSearchResults(items));
                    }
                }
            }
            H::SearchBatchExport => {
                let items = self.search_selection_items();
                if !items.is_empty() {
                    out.push(C::BatchExportSearchResults(items));
                }
            }
            H::OpenFindReplace => {
                if self.find_replace.find.is_empty() && !self.search.query.is_empty() {
                    self.find_replace.find = self.search.query.clone();
                }
                self.find_replace.case_sensitive = self.search_filters.case_sensitive;
                self.find_replace.selected_only = !self.search_checked.is_empty();
                self.find_replace.error = None;
                self.open_modal(ActiveModal::FindReplace);
                self.text_focus = Some(TextFocus::ReplaceFind);
                self.keyboard_focus = Some(H::Focus(TextFocus::ReplaceFind));
                out.push(self.preview_find_replace_command());
            }
            H::ReplaceCaseToggle => {
                self.find_replace.case_sensitive = !self.find_replace.case_sensitive;
                out.push(self.preview_find_replace_command());
            }
            H::ReplaceScopeToggle => {
                self.find_replace.selected_only = !self.find_replace.selected_only;
                out.push(self.preview_find_replace_command());
            }
            H::ApplyFindReplace => {
                if !self.read_only_lock && !self.find_replace.preview.is_empty() {
                    let targets = self.find_replace_targets();
                    out.push(C::ApplyFindReplace {
                        find: self.find_replace.find.clone(),
                        replace: self.find_replace.replace.clone(),
                        case_sensitive: self.find_replace.case_sensitive,
                        targets,
                    });
                    self.close_overlays();
                }
            }
        }
        if matches!(self.active_modal, Some(ActiveModal::NewItem(_))) {
            match self.text_focus {
                Some(TextFocus::NewName | TextFocus::NewValueName) => self.overlay_scroll = 0.0,
                Some(TextFocus::NewValueData) => self.overlay_scroll = 480.0,
                _ => {}
            }
        }
        if previous_focus != self.text_focus
            && let Some(text) = self.focused_text()
        {
            let len = text.len();
            self.text_selection.anchor = 0;
            self.text_selection.caret = len;
        }
        out
    }

    pub(crate) fn invalidate_search_results(&mut self) {
        self.search_results.clear();
        self.search_key_results.clear();
        self.search_checked.clear();
        self.search_anchor = None;
        self.search_state = LoadState::Idle;
        self.search_scanned = None;
        self.search_selected = None;
        self.search_scroll = 0.0;
        if matches!(self.keyboard_focus, Some(HitTarget::SearchResult(_))) {
            self.keyboard_focus = None;
        }
    }

    pub fn open_modal(&mut self, modal: ActiveModal) {
        self.begin_overlay();
        self.active_modal = Some(modal);
        if modal == ActiveModal::Privilege {
            self.pending_privilege = self.privilege_level;
            self.keyboard_focus = Some(HitTarget::ConfirmPrivilege);
        }
        self.form_error = None;
        self.confirm_name.clear();
        self.backup_hive = false;
        self.snapshot_before_confirmation = None;
        self.confirmation_skip_t1 = false;
    }
    pub fn show_danger_guard(&mut self, guard: DangerGuard) {
        self.open_modal(ActiveModal::DangerGuard);
        self.confirmation_tier = regis_core::shield::RiskTier::T0;
        self.danger_guard = Some(guard);
    }
    pub fn show_confirmation(&mut self, guard: DangerGuard, tier: regis_core::shield::RiskTier) {
        self.show_danger_guard(guard);
        self.confirmation_tier = tier;
    }
    pub fn open_drawer(&mut self, drawer: ActiveDrawer) {
        self.begin_overlay();
        self.active_drawer = Some(drawer);
    }
    fn begin_overlay(&mut self) {
        let focus = self.return_focus.clone().or_else(|| {
            self.text_focus
                .map(HitTarget::Focus)
                .or(self.keyboard_focus.clone())
        });
        self.close_overlays();
        self.return_focus = focus;
        self.text_focus = None;
        self.keyboard_focus = Some(HitTarget::CloseOverlay);
        self.motion.overlay = crate::anim::PresenceAnim::new(false);
        self.motion.overlay.set_visible(true, self.motion.frame);
    }
    pub fn open_new(&mut self, kind: NewItemKind) {
        if self.read_only_lock {
            return;
        }
        self.new_name.clear();
        self.new_value_name.clear();
        self.new_value_data.clear();
        self.form_error = None;
        self.new_item_path = self.path().into();
        self.form_submitting = false;
        self.open_modal(ActiveModal::NewItem(kind));
        self.text_focus = Some(TextFocus::NewName);
        self.keyboard_focus = Some(HitTarget::Focus(TextFocus::NewName));
    }
    pub fn open_rename_value(&mut self, path: String, name: String) {
        self.open_new(NewItemKind::RenameValue);
        self.new_item_path = path;
        self.original_name.clone_from(&name);
        self.new_name = name;
        self.text_selection.all(&self.new_name);
    }
    fn pin_selected(&mut self) {
        if let Some(index) = self.selected_value {
            let id = self.pinned_cards.iter().map(|p| p.id).max().unwrap_or(0) + 1;
            self.pinned_cards.push(PinnedCard {
                id,
                position: Point::new(
                    310.0 + (id % 5) as f32 * 22.0,
                    170.0 + (id % 5) as f32 * 22.0,
                ),
                path: self.path().into(),
                value: self.current_values[index].clone(),
            });
        }
    }
    fn resolve_approval(&mut self, id: u64, approve: bool, out: &mut Vec<UiCommand>) {
        if approve
            && (self.read_only_lock
                || !self.approval_verified.contains(&id)
                || !self.approval_wait_remaining(id).is_zero())
        {
            return;
        }
        let a = self
            .pending_approvals
            .iter_mut()
            .find(|a| a.id == id)
            .expect("approval hit");
        if !a.submitting {
            a.submitting = true;
            a.error = None;
            out.push(if approve {
                UiCommand::ApproveMcp(id)
            } else {
                UiCommand::RejectMcp(id)
            });
        }
    }
    fn submit_new(&mut self, out: &mut Vec<UiCommand>) {
        if self.read_only_lock || self.form_submitting {
            return;
        }
        let Some(ActiveModal::NewItem(kind)) = self.active_modal else {
            return;
        };
        if (kind != NewItemKind::RenameValue && self.new_name.trim().is_empty())
            || self.new_name.contains('\0')
            || (matches!(kind, NewItemKind::Key | NewItemKind::RenameKey)
                && self.new_name.contains('\\'))
        {
            self.form_error = Some("名称不能为空或包含 NUL；键名称不能包含反斜杠。".into());
            return;
        }
        let path = self.new_item_path.clone();
        let name = self.new_name.clone();
        let command = match kind {
            NewItemKind::Key => {
                if self.new_value_name.contains('\0') {
                    self.form_error = Some("初始值名称不能包含 NUL 字符。".into());
                    return;
                }
                let initial_value =
                    if !self.new_value_data.is_empty() || !self.new_value_name.is_empty() {
                        match parse_new_value_data(self.new_type, &self.new_value_data) {
                            Ok(data) => {
                                Some(regis_core::RegValue::new(self.new_value_name.clone(), data))
                            }
                            Err(error) => {
                                self.form_error = Some(error);
                                return;
                            }
                        }
                    } else {
                        None
                    };
                UiCommand::CreateKey {
                    path,
                    name,
                    initial_value,
                }
            }
            NewItemKind::Value => {
                let data = match parse_new_value_data(self.new_type, &self.new_value_data) {
                    Ok(data) => data,
                    Err(error) => {
                        self.form_error = Some(error);
                        return;
                    }
                };
                UiCommand::CreateValue {
                    path,
                    name,
                    reg_type: self.new_type,
                    data: Some(data),
                }
            }
            NewItemKind::RenameKey => UiCommand::RenameKey { path, name },
            NewItemKind::RenameValue => UiCommand::RenameValue {
                path,
                name: self.original_name.clone(),
                new_name: name,
            },
        };
        out.push(command);
        self.form_submitting = true;
    }
    pub fn finish_new_item(&mut self, result: Result<(), String>) {
        self.form_submitting = false;
        match result {
            Ok(()) => self.close_overlays(),
            Err(error) => self.form_error = Some(error),
        }
    }
    pub fn finish_mcp_prompt(&mut self, result: Result<(), String>) {
        self.mcp_submitting = false;
        match result {
            Ok(()) => {
                self.mcp_input.clear();
                self.mcp_error = None;
                if self.text_focus == Some(TextFocus::Mcp) {
                    self.text_selection = Default::default();
                }
            }
            Err(error) => self.mcp_error = Some(error),
        }
    }
    fn open_export(&mut self, path: String, out: &mut Vec<UiCommand>) {
        self.open_modal(ActiveModal::Export);
        self.export_path = path;
        self.export_preview.clear();
        out.push(UiCommand::RequestExportPreview {
            path: self.export_path.clone(),
            format: self.export_format,
        });
    }
    fn context_action(&mut self, action: ContextAction, out: &mut Vec<UiCommand>) {
        let Some(menu) = self.context_menu.take() else {
            return;
        };
        if let ContextMenuKind::ValueRow { path, index } = &menu.kind
            && (path != self.path()
                || self.sidebar_mode == SidebarMode::ByApp
                || self.search_active
                || self.current_values.get(*index).is_none())
        {
            return;
        }
        self.new_menu = false;
        // Use the identity captured when opening the menu, even if the list refreshed.
        if let ContextMenuKind::HistoryEntry { target, .. }
        | ContextMenuKind::DiagnosticItem { target, .. }
        | ContextMenuKind::RecordingChange { target, .. } = &menu.kind
            && matches!(action, ContextAction::OpenTab | ContextAction::LocateInTree)
        {
            let new_tab = action == ContextAction::OpenTab;
            if !new_tab {
                self.sidebar_mode = SidebarMode::RegistryTree;
                self.search_active = false;
                self.close_overlays();
            }
            out.push(UiCommand::NavigateResult {
                target: target.clone(),
                new_tab,
            });
            return;
        }
        let path = match &menu.kind {
            ContextMenuKind::NewMenu { path }
            | ContextMenuKind::TreeNode { path, .. }
            | ContextMenuKind::ValueRow { path, .. }
            | ContextMenuKind::ValueBlank { path }
            | ContextMenuKind::InspectorItem { path, .. }
            | ContextMenuKind::InspectorMore { path }
            | ContextMenuKind::HistoryEntry { path, .. }
            | ContextMenuKind::DiagnosticItem { path, .. }
            | ContextMenuKind::RecordingChange { path, .. }
            | ContextMenuKind::AppHit { path, .. }
            | ContextMenuKind::SearchHit { path, .. } => path.clone(),
            ContextMenuKind::Tab { index, .. } => self
                .tabs
                .get(*index)
                .map_or_else(|| self.path().to_owned(), |t| t.path.clone()),
            ContextMenuKind::TextInput { .. } => self.path().to_owned(),
        };
        match action {
            ContextAction::OpenTab => out.push(UiCommand::OpenTab(path)),
            ContextAction::CopyPath => out.push(UiCommand::CopyText(path)),
            ContextAction::CopyKeyName => {
                let name = path.rsplit('\\').next().unwrap_or(&path).to_owned();
                out.push(UiCommand::CopyText(name));
            }
            ContextAction::Watch => out.push(UiCommand::ToggleWatch(path)),
            ContextAction::ToggleExpand => {
                if let ContextMenuKind::TreeNode { index, .. } = menu.kind {
                    out.extend(self.activate(HitTarget::ExpandTree(index)));
                }
            }
            ContextAction::MirrorHive => {
                if path
                    .parse::<regis_core::RegPath>()
                    .is_ok_and(|p| p.mirror_hklm_hkcu().is_some())
                {
                    out.push(UiCommand::ToggleMirrorHive);
                }
            }
            ContextAction::MirrorWow64 => out.push(UiCommand::ToggleMirrorWow64),
            ContextAction::ToggleBookmark => out.push(UiCommand::ToggleBookmark),
            ContextAction::ExportKeyReg => out.push(UiCommand::ExportKeyReg(path)),
            ContextAction::ScanKeyLinter => out.push(UiCommand::ScanKeyLinter(path)),
            ContextAction::AnalyzeKeyBloat => out.push(UiCommand::AnalyzeKeyBloat(path)),
            ContextAction::Refresh => out.push(UiCommand::Refresh),
            ContextAction::CopyName => {
                let index = match menu.kind {
                    ContextMenuKind::ValueRow { index, .. } => Some(index),
                    ContextMenuKind::InspectorMore { .. } => self.selected_value,
                    _ => None,
                };
                if let Some(index) = index
                    && let Some(v) = self.current_values.get(index)
                {
                    out.push(UiCommand::CopyText(v.value.name.clone()));
                }
            }
            ContextAction::CopyData => {
                let index = match menu.kind {
                    ContextMenuKind::ValueRow { index, .. } => Some(index),
                    ContextMenuKind::InspectorMore { .. } => self.selected_value,
                    _ => None,
                };
                if let Some(index) = index
                    && let Some(v) = self.current_values.get(index)
                {
                    out.push(UiCommand::CopyText(v.copy_data()));
                }
            }
            ContextAction::CopyHex => {
                if let ContextMenuKind::ValueRow { index, .. } = menu.kind
                    && let Some(v) = self.current_values.get(index)
                {
                    let hex = v
                        .value
                        .data
                        .to_raw()
                        .iter()
                        .map(|b| format!("{b:02X}"))
                        .collect::<Vec<_>>()
                        .join(" ");
                    out.push(UiCommand::CopyText(hex));
                }
            }
            ContextAction::EditValue => {
                if let ContextMenuKind::ValueRow { index, .. } = menu.kind
                    && !self.read_only_lock
                {
                    self.select_value(index);
                    self.inspector_pivot = InspectorPivot::Data;
                    if let Some(d) = &self.inspector_draft {
                        let field = match &d.editor {
                            DraftEditor::Text(_) => Some(InspectorField::Text),
                            DraftEditor::Bytes(_) => Some(InspectorField::Binary),
                            DraftEditor::Number { .. } => Some(InspectorField::Hex),
                            DraftEditor::Multi(lines) if !lines.is_empty() => {
                                Some(InspectorField::MultiLine(0))
                            }
                            DraftEditor::Multi(_) => None,
                        };
                        if let Some(field) = field {
                            out.extend(
                                self.activate(HitTarget::Focus(TextFocus::Inspector(field))),
                            );
                        }
                    }
                }
            }
            ContextAction::RenameValue => {
                if let ContextMenuKind::ValueRow { path, index } = menu.kind
                    && !self.read_only_lock
                    && let Some(v) = self.current_values.get(index)
                    && !v.value.name.is_empty()
                {
                    let name = v.value.name.clone();
                    self.open_rename_value(path, name);
                }
            }
            ContextAction::Pin => self.pin_selected(),
            ContextAction::Delete => match menu.kind {
                ContextMenuKind::TreeNode { path, .. } => {
                    if !self.read_only_lock && path.contains('\\') {
                        out.push(UiCommand::DeleteKey(path));
                    }
                }
                ContextMenuKind::ValueRow { index, .. } => {
                    self.selected_value = Some(index);
                    out.extend(self.activate(HitTarget::DeleteValue));
                }
                _ => {}
            },
            ContextAction::Export => self.open_export(path, out),
            ContextAction::NewKey | ContextAction::NewValue | ContextAction::Rename => {
                self.open_new(match action {
                    ContextAction::NewKey => NewItemKind::Key,
                    ContextAction::NewValue => NewItemKind::Value,
                    _ => NewItemKind::RenameKey,
                });
                if action == ContextAction::Rename {
                    self.new_name = path.rsplit('\\').next().expect("key name").into();
                }
                self.new_item_path = path;
            }
            ContextAction::NewTypedValue(reg_type) => {
                if !self.read_only_lock {
                    self.new_type = reg_type;
                    self.open_new(NewItemKind::Value);
                    self.new_item_path = path;
                }
            }
            ContextAction::NewTab => out.push(UiCommand::NewTab),
            ContextAction::DuplicateTab => {
                if let ContextMenuKind::Tab { tab_id, .. } = menu.kind {
                    out.push(UiCommand::DuplicateTab(tab_id));
                }
            }
            ContextAction::CloseTab => {
                if let ContextMenuKind::Tab { tab_id, .. } = menu.kind
                    && self.tabs.len() > 1
                {
                    out.push(UiCommand::CloseTab(tab_id));
                }
            }
            ContextAction::CloseOtherTabs => {
                if let ContextMenuKind::Tab { tab_id, .. } = menu.kind
                    && self.tabs.len() > 1
                {
                    out.push(UiCommand::CloseOtherTabs(tab_id));
                }
            }
            ContextAction::CloseTabsToRight => {
                if let ContextMenuKind::Tab { tab_id, index } = menu.kind
                    && index + 1 < self.tabs.len()
                {
                    out.push(UiCommand::CloseTabsToRight(tab_id));
                }
            }
            ContextAction::LocateInTree => {
                self.sidebar_mode = SidebarMode::RegistryTree;
                self.search_active = false;
                self.close_overlays();
                match menu.kind {
                    ContextMenuKind::AppHit {
                        index,
                        path,
                        value_name,
                        ..
                    } => {
                        if let Some(hit) = self.app_filter.hits.get(index)
                            && self.view_32 != hit.view_32
                        {
                            self.view_32 = hit.view_32;
                            out.push(UiCommand::SetWow64View(hit.view_32));
                        }
                        if let Some(name) = value_name {
                            out.push(UiCommand::NavigateToValue { path, name });
                        } else {
                            out.push(UiCommand::Navigate(path));
                        }
                    }
                    ContextMenuKind::InspectorMore { .. } => {
                        if let Some(hit) = self.app_filter.selected_hit_entry().cloned() {
                            if self.view_32 != hit.view_32 {
                                self.view_32 = hit.view_32;
                                out.push(UiCommand::SetWow64View(hit.view_32));
                            }
                            if let Some(name) = hit.value_name {
                                out.push(UiCommand::NavigateToValue {
                                    path: hit.path,
                                    name,
                                });
                            } else {
                                out.push(UiCommand::Navigate(hit.path));
                            }
                        } else {
                            out.push(UiCommand::Navigate(path));
                        }
                    }
                    ContextMenuKind::SearchHit {
                        path,
                        value_name: Some(name),
                        ..
                    } => {
                        out.push(UiCommand::NavigateToValue { path, name });
                    }
                    _ => out.push(UiCommand::Navigate(path)),
                }
            }
            ContextAction::CloseInspector => {
                self.right_open = false;
            }
            ContextAction::CopyValueOrDecode => {
                let text = match menu.kind {
                    ContextMenuKind::InspectorItem { value_text, .. }
                    | ContextMenuKind::HistoryEntry { value_text, .. }
                    | ContextMenuKind::RecordingChange { value_text, .. } => value_text,
                    ContextMenuKind::DiagnosticItem { value_text, .. }
                    | ContextMenuKind::AppHit { value_text, .. }
                    | ContextMenuKind::SearchHit { value_text, .. } => Some(value_text),
                    _ => None,
                };
                if let Some(text) = text
                    && !text.is_empty()
                {
                    out.push(UiCommand::CopyText(text));
                }
            }
            ContextAction::RollbackHistory => {
                if let ContextMenuKind::HistoryEntry { id, .. } = menu.kind
                    && !self.read_only_lock
                {
                    out.push(UiCommand::RollbackHistory(id));
                }
            }
            ContextAction::LocateFile => {
                if let ContextMenuKind::ValueRow { index, .. } = menu.kind
                    && let Some(val) = self.current_values.get(index)
                    && let Some(target) = val
                        .cards
                        .iter()
                        .find(|c| c.kind == SemanticKind::FilePath)
                        .and_then(|c| c.jump.clone())
                {
                    out.push(UiCommand::LocateFile(target));
                }
            }
            ContextAction::JumpClsid => {
                if let ContextMenuKind::ValueRow { index, .. } = menu.kind
                    && let Some(val) = self.current_values.get(index)
                    && let Some(target) = val
                        .cards
                        .iter()
                        .find(|c| c.kind == SemanticKind::Clsid)
                        .and_then(|c| c.jump.clone())
                {
                    out.push(UiCommand::JumpClsid(target));
                }
            }
            ContextAction::JumpRegistryPath => {
                if let ContextMenuKind::ValueRow { index, .. } = menu.kind
                    && let Some(val) = self.current_values.get(index)
                    && let Some(target) = val
                        .cards
                        .iter()
                        .find(|c| c.kind == SemanticKind::RegistryPath)
                        .and_then(|c| c.jump.clone())
                {
                    out.push(UiCommand::Navigate(target));
                }
            }
            ContextAction::CopySubkey => {
                if let ContextMenuKind::TreeNode { path, .. } = menu.kind
                    && path.contains('\\')
                {
                    out.push(UiCommand::CopySubkey(path));
                }
            }
            ContextAction::CopyValueItem => {
                if let ContextMenuKind::ValueRow { path, index, .. } = menu.kind {
                    let names = if self.checked_values.contains(&index) {
                        self.selected_copy_value_names()
                    } else if let Some(val) = self.current_values.get(index) {
                        vec![val.value.name.clone()]
                    } else {
                        Vec::new()
                    };
                    if !names.is_empty() {
                        out.push(UiCommand::CopyValues { path, names });
                    }
                }
            }
            ContextAction::PasteHere => {
                if !self.read_only_lock && self.internal_clipboard.is_some() {
                    out.push(UiCommand::PasteToKey(path));
                }
            }
            ContextAction::TextUndo
            | ContextAction::TextRedo
            | ContextAction::TextCut
            | ContextAction::TextCopy
            | ContextAction::TextPaste
            | ContextAction::TextSelectAll
            | ContextAction::TextClear => {}
        }
    }
}

pub(crate) fn parse_new_value_data(
    reg_type: regis_core::RegType,
    raw: &str,
) -> Result<regis_core::RegValueData, String> {
    use regis_core::{RegType, RegValueData};
    match reg_type {
        RegType::Sz | RegType::ExpandSz => {
            if raw.contains('\0') {
                return Err("字符串内容不能包含 NUL 字符。".into());
            }
            let bytes = raw
                .encode_utf16()
                .chain([0])
                .flat_map(u16::to_le_bytes)
                .collect();
            Ok(RegValueData::from_raw(reg_type, bytes))
        }
        RegType::Dword | RegType::DwordBigEndian => {
            let trimmed = raw.trim();
            let value = if trimmed.is_empty() {
                0_u32
            } else if let Some(hex) = trimmed
                .strip_prefix("0x")
                .or_else(|| trimmed.strip_prefix("0X"))
            {
                u32::from_str_radix(hex, 16)
                    .map_err(|_| "无效的 32 位十六进制整数（范围 0x0–0xFFFFFFFF）。".to_owned())?
            } else {
                trimmed.parse::<u32>().map_err(|_| {
                    "无效的 32 位整数；请输入十进制数或 0x 开头的十六进制数。".to_owned()
                })?
            };
            if reg_type == RegType::DwordBigEndian {
                Ok(RegValueData::DwordBigEndian(value))
            } else {
                Ok(RegValueData::Dword(value))
            }
        }
        RegType::Qword => {
            let trimmed = raw.trim();
            let value = if trimmed.is_empty() {
                0_u64
            } else if let Some(hex) = trimmed
                .strip_prefix("0x")
                .or_else(|| trimmed.strip_prefix("0X"))
            {
                u64::from_str_radix(hex, 16).map_err(|_| "无效的 64 位十六进制整数。".to_owned())?
            } else {
                trimmed.parse::<u64>().map_err(|_| {
                    "无效的 64 位整数；请输入十进制数或 0x 开头的十六进制数。".to_owned()
                })?
            };
            Ok(RegValueData::Qword(value))
        }
        RegType::MultiSz => {
            if raw.contains('\0') {
                return Err("多字符串内容不能包含 NUL 字符。".into());
            }
            let lines: Vec<Vec<u16>> = raw
                .lines()
                .map(|line| line.trim_end_matches('\r'))
                .filter(|line| !line.is_empty())
                .map(|line| line.encode_utf16().collect())
                .collect();
            Ok(RegValueData::MultiSz(lines))
        }
        RegType::Binary => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Ok(RegValueData::Binary(Vec::new()));
            }
            let tokens: Vec<&str> = trimmed
                .split(|c: char| c.is_whitespace() || c == ',' || c == '-')
                .filter(|t| !t.is_empty())
                .collect();
            let bytes = if tokens.len() == 1 && tokens[0].len() > 2 {
                let compact = tokens[0]
                    .strip_prefix("0x")
                    .or_else(|| tokens[0].strip_prefix("0X"))
                    .unwrap_or(tokens[0]);
                if !compact.len().is_multiple_of(2) {
                    return Err("无效的二进制数据；十六进制字符长度必须为偶数。".into());
                }
                (0..compact.len())
                    .step_by(2)
                    .map(|i| {
                        u8::from_str_radix(&compact[i..i + 2], 16)
                            .map_err(|_| format!("无效字节 {}；请输入 00–FF。", &compact[i..i + 2]))
                    })
                    .collect::<Result<Vec<_>, _>>()?
            } else {
                tokens
                    .into_iter()
                    .map(|part| {
                        let part = part
                            .strip_prefix("0x")
                            .or_else(|| part.strip_prefix("0X"))
                            .unwrap_or(part);
                        if part.len() != 2 {
                            return Err("每个字节需为两位十六进制数（如 01 02 FF）。".to_owned());
                        }
                        u8::from_str_radix(part, 16)
                            .map_err(|_| format!("无效字节 {part}；请输入 00–FF。"))
                    })
                    .collect::<Result<Vec<_>, _>>()?
            };
            Ok(RegValueData::Binary(bytes))
        }
        _ => Ok(RegValueData::from_raw(reg_type, Vec::new())),
    }
}
