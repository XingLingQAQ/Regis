use super::*;
use crate::{
    Rect, Size,
    anim::{AnimFrame, Easing, FrameRequest},
};
use std::time::Duration;

const DELAY: Duration = Duration::from_millis(450);
const FADE: Duration = Duration::from_millis(120);

#[derive(Clone, Debug, PartialEq)]
pub struct Tip {
    pub target: HitTarget,
    pub anchor: Rect,
    pub text: String,
}

#[derive(Clone, Debug, Default)]
pub struct Tooltip {
    tip: Option<Tip>,
    started: Option<Duration>,
    opacity: f32,
}

impl Tooltip {
    pub fn hover(&mut self, tip: Option<Tip>) -> bool {
        if self.tip == tip {
            return false;
        }
        self.tip = tip;
        self.started = None;
        self.opacity = 0.0;
        true
    }

    pub fn hide(&mut self) -> bool {
        self.hover(None)
    }

    pub fn advance(&mut self, frame: AnimFrame) -> bool {
        if self.tip.is_none() {
            return false;
        }
        let start = *self.started.get_or_insert(frame.elapsed);
        let old = self.opacity;
        let elapsed = frame.elapsed - start;
        self.opacity = if elapsed < DELAY {
            0.0
        } else if frame.animations_enabled {
            Easing::EaseOut.sample((elapsed - DELAY).as_secs_f32() / FADE.as_secs_f32())
        } else {
            1.0
        };
        old != self.opacity
    }

    pub fn request(&self, frame: AnimFrame) -> FrameRequest {
        match (&self.tip, self.started) {
            (None, _) => FrameRequest::IDLE,
            (Some(_), None) => FrameRequest::NEXT_FRAME,
            (Some(_), Some(start)) if frame.elapsed < start + DELAY => {
                FrameRequest::at(start + DELAY)
            }
            _ if self.opacity < 1.0 => FrameRequest::NEXT_FRAME,
            _ => FrameRequest::IDLE,
        }
    }

    pub fn reconcile(&mut self, hits: &crate::HitMap<HitTarget>) {
        if self.tip.as_ref().is_some_and(|tip| {
            !hits
                .regions()
                .iter()
                .any(|hit| hit.target == tip.target && hit.rect == tip.anchor)
        }) {
            self.hide();
        }
    }

    pub fn visible(&self) -> Option<(&Tip, f32)> {
        self.tip
            .as_ref()
            .filter(|_| self.opacity > 0.0)
            .map(|tip| (tip, self.opacity))
    }
}

pub fn placement(anchor: Rect, content: Size, bounds: Size) -> Rect {
    let margin = 8.0;
    let width = content.width.min((bounds.width - margin * 2.0).max(0.0));
    let height = content.height.min((bounds.height - margin * 2.0).max(0.0));
    let below = anchor.bottom() + margin;
    let y = if below + height <= bounds.height - margin {
        below
    } else {
        anchor.y - margin - height
    };
    Rect::new(
        (anchor.center().x - width / 2.0).clamp(margin, bounds.width - width - margin),
        y.clamp(margin, bounds.height - height - margin),
        width,
        height,
    )
}

#[cfg(windows)]
pub(crate) fn draw(p: &mut super::primitives::Painter<'_, '_>, bounds: Rect) -> crate::Result<()> {
    use super::primitives::FontStyle;
    let Some((tip, opacity)) = p.state.tooltip.visible() else {
        return Ok(());
    };
    if !p
        .hits
        .regions()
        .iter()
        .any(|hit| hit.target == tip.target && hit.rect == tip.anchor)
    {
        return Ok(());
    }
    let text = tip.text.clone();
    let font = FontStyle::Sans(12.0);
    let width = (p.width(&text, font)? + 20.0).min(420.0);
    let rect = placement(tip.anchor, Size::new(width, 32.0), bounds.size());
    p.faded(bounds, opacity, |p| {
        p.ctx
            .draw_theme_shadow(rect, 4.0, p.state.theme_mode.flyout_shadow());
        p.ctx
            .draw_pill(rect, p.palette.mica, p.palette.stroke_card, 4.0);
        p.text(
            &text,
            rect.inset(crate::Insets::new(10.0, 0.0, 10.0, 0.0)),
            font,
            p.palette.tx,
        )
    })
}

pub fn label(target: &HitTarget, state: &UiState) -> Option<String> {
    use HitTarget as H;
    let text = match target {
        H::Disabled(target) => return label(target, state),
        H::Block
        | H::ScrollBlock
        | H::Scroll(_)
        | H::ScrollThumb { .. }
        | H::Splitter(_)
        | H::PinDrag(_)
        | H::DismissOverlay
        | H::DismissRight
        | H::Tree(_)
        | H::Value(_)
        | H::Byte(_) => return None,
        H::Focus(TextFocus::Address) => "编辑路径 (Ctrl+L / Alt+D)",
        H::Focus(TextFocus::TreeFilter) => "筛选已展开的树节点",
        H::Focus(TextFocus::ValueFilter) => "筛选当前键的值",
        H::Focus(TextFocus::Search) => "全局搜索注册表 (Ctrl+F / Ctrl+E)",
        H::Focus(TextFocus::AppSearch) => "搜索已安装应用，回车扫描绿色软件",
        H::Focus(TextFocus::AppResultFilter) => "筛选当前应用的注册表项",
        H::Focus(_) => return None,
        H::SidebarMode(SidebarMode::RegistryTree) => "切换到注册表树视图",
        H::SidebarMode(SidebarMode::ByApp) => "切换到按应用筛选视图",
        H::AppScanPortable => "按关键词扫描绿色软件注册表痕迹",
        H::AppExport => "仅导出当前筛选结果 (.reg)，键项不附带未列出的值",
        H::AppRefresh => "刷新该应用的注册表扫描结果",
        H::InspectorOpenInTree => "切换到注册表树并定位到该键",
        H::AppItem(_)
        | H::AppCategory(_)
        | H::AppConfidence(_)
        | H::AppResult(_)
        | H::HistoryRow(_)
        | H::DiagnosticRow(_)
        | H::RecordingChangeRow(_)
        | H::InspectorHistoryRow(_)
        | H::DecodeCardRow(_) => return None,
        H::Minimize => "最小化",
        H::Maximize => {
            if state.maximized {
                "还原窗口"
            } else {
                "最大化窗口"
            }
        }
        H::WindowClose => "关闭窗口 (Alt+F4)",
        H::Theme => "切换浅色 / 深色主题",
        H::Tab(id) => {
            return Some(format!(
                "切换标签：{}",
                state.tabs.iter().find(|t| t.id == *id)?.title
            ));
        }
        H::CloseTab(_) => "关闭标签 (Ctrl+W)",
        H::NewTab => "新建标签 (Ctrl+T)",
        H::ReadOnly => "切换只读锁",
        H::Privilege => "权限与提权",
        H::Back => "后退 (Alt+←)",
        H::Forward => "前进 (Alt+→)",
        H::Up => "上级 (Alt+↑)",
        H::Refresh => "刷新 (F5)",
        H::MirrorHive => {
            if let Some(mirror) = state.mirror_path() {
                if state.mirror_available {
                    return Some(format!("切换 HKLM / HKCU（{mirror}）"));
                }
                return Some(format!("对应根键不存在（{mirror}）"));
            }
            "当前根键不支持 HKLM / HKCU 切换"
        }
        H::MirrorWow64 => "切换 64 / 32 位视图",
        H::ToggleBookmark => "收藏当前键 (Ctrl+D)",
        H::Search => "全局搜索 (Ctrl+F / Ctrl+E)",
        H::Record => {
            if state.recording {
                "正在录制，点击停止并保存"
            } else {
                "录制历史与新录制"
            }
        }
        H::StartRecording => "开始新录制",
        H::Recording(_) => "查看录制差异",
        H::RecordingList => "返回录制历史",
        H::DiagnosticScope(_) => "切换范围并重新扫描",
        H::ClearSearch => "清除搜索内容",
        H::Rehearsal => {
            if state.rehearsing {
                "演练模式已开启，点击退出"
            } else {
                "开始演练 (Ctrl+Shift+D)"
            }
        }
        H::Toolbox => "微调配方",
        H::RunLinter => {
            if state.linter_slot.is_busy() {
                "死链扫描运行中，点击查看实时进度"
            } else {
                "死链扫描"
            }
        }
        H::RunBloat => {
            if state.bloat_slot.is_busy() {
                "膨胀分析运行中，点击查看实时进度"
            } else {
                "膨胀分析"
            }
        }
        H::CancelTool(_) => "取消当前后台扫描",
        H::ResumeDiagnostic(kind) => match kind {
            DiagnosticKind::Linter => "死链扫描运行中，点击查看实时进度",
            DiagnosticKind::Bloat => "膨胀分析运行中，点击查看实时进度",
            DiagnosticKind::Snapshot | DiagnosticKind::SnapshotDiff => {
                "快照任务运行中，点击查看实时进度"
            }
        },
        H::Snapshot => {
            if state.snapshot_slot.is_busy() {
                "快照任务运行中，点击查看实时进度"
            } else {
                "快照对比"
            }
        }
        H::TakeSnapshot => "捕获当前子树快照",
        H::History => "变更历史",
        H::Settings => "设置",
        H::Undo | H::ToastUndo(_) => {
            return Some(format!("撤销 (Ctrl+Z) · 可撤销 {} 步", state.undo_depth));
        }
        H::Redo => return Some(format!("重做 (Ctrl+Y) · 可重做 {} 步", state.redo_depth)),
        H::ToggleLeft => "显示 / 隐藏注册表树",
        H::ToggleRight => "显示 / 隐藏检查器",
        H::CloseRight => "关闭右侧面板",
        H::ToggleDock => "展开 / 收起底部面板",
        H::CommandPalette => "命令面板 (Ctrl+K / Ctrl+Shift+P)",
        H::ClearValueFilter => "清除值筛选",
        H::RenameKey => "重命名注册表键 (F2)",
        H::CopyPath => "复制完整路径",
        H::MoreKey => "注册表键操作",
        H::MoreValue => "值操作",
        H::NewMenu => "新建键或值",
        H::NewValue => "新建注册表值",
        H::DeleteValue => "删除选中值 (Delete)",
        H::CheckValue(_) => "勾选 / 取消勾选此值",
        H::CheckAll => "全选 / 取消全选",
        H::Sort(_) => "按此列排序",
        H::Export => "导出当前子树",
        H::Import => "导入注册表文件并预览",
        H::ImportSubmit => "确认导入",
        H::Watch => "开启 / 停止实时监控",
        H::Pin => "固定为浮动对比卡片",
        H::ApplyEdit => "应用编辑 (Ctrl+Enter)",
        H::ResetEdit => "放弃编辑 (Esc)",
        H::ToggleBit(_) => "切换此位",
        H::AddMultiLine => "添加一行",
        H::RemoveMultiLine(_) => "删除此行",
        H::Bookmark(i) => return Some(format!("打开收藏：{}", state.bookmarks[*i].path)),
        H::ToggleBookmarks => "展开 / 收起收藏",
        H::ExpandTree(i) => {
            if state.tree_nodes[*i].expanded {
                "折叠子键 (←)"
            } else {
                "展开子键 (→)"
            }
        }
        H::Breadcrumb(path) | H::DecodeJump(path) => return Some(format!("转到 {path}")),
        H::LocateFile(path) => return Some(format!("在资源管理器中定位 {path}")),
        H::JumpClsid(path) => return Some(format!("跳转到 CLSID 键 {path}")),
        H::SearchCheck(_) => "勾选 / 取消勾选此搜索结果",
        H::SearchSelectAllToggle => "全选或取消全选当前搜索结果",
        H::SearchBatchDelete => "批量删除已选中的搜索结果（单事务可撤销）",
        H::SearchBatchExport => "将已选中的搜索结果导出为 UTF-16LE .reg 文件",
        H::OpenFindReplace => "在搜索结果中查找并替换字符串值 (Ctrl+H)",
        H::ReplaceCaseToggle => "切换查找替换区分大小写",
        H::ReplaceScopeToggle => "切换仅替换已勾选的搜索结果",
        H::ApplyFindReplace => "按预览差异单事务应用全部替换",
        H::OpenMcp => "显示 / 隐藏 MCP 助手",
        H::RightMode(RightMode::Inspector) => "检查器",
        H::RightMode(RightMode::Mcp) => "MCP 助手",
        H::InspectorPivot(InspectorPivot::Data) => "值数据",
        H::InspectorPivot(InspectorPivot::Permissions) => "访问权限",
        H::InspectorPivot(InspectorPivot::History) => "此键的变更历史",
        H::Approve(_) => "批准此变更",
        H::Reject(_) => "拒绝此变更",
        H::RejectAll => "拒绝全部待审批变更",
        H::VerifyApproval(_) => "确认已核对路径与变更内容",
        H::ApprovalJump(_) => "定位审批目标",
        H::McpQuick(prompt) => return Some(prompt.clone()),
        H::SendMcp => "发送消息 (Enter)",
        H::McpTab(McpTab::Conversation) => "MCP 对话",
        H::McpTab(McpTab::Config) => "MCP 配置",
        H::McpTab(McpTab::Security) => "MCP 安全策略",
        H::McpPolicy(McpPolicy::ReadOnly) => "仅允许只读工具",
        H::McpPolicy(McpPolicy::HumanInTheLoop) => "写入前人工审批",
        H::McpPolicy(McpPolicy::SafePaths) => "仅允许安全路径",
        H::ToggleMcp => "启用 / 停用 MCP 服务",
        H::McpTool(_) => "启用 / 停用此 MCP 工具",
        H::OpenMcpDrawer => "MCP 连接配置",
        H::CopyMcpToken => "单独复制 HTTP 令牌",
        H::CopyMcpConfig => "复制 MCP 配置",
        H::DockTab(DockTab::Search) => "搜索结果",
        H::DockTab(DockTab::McpAudit) => "MCP 审计日志",
        H::DockTab(DockTab::Watch) => "实时监控日志",
        H::DockResult(_) | H::SearchResult(_) | H::ToolJump(_) => "定位结果",
        H::SearchRegex => "正则表达式搜索",
        H::SearchScope(true) => "在全局注册表搜索",
        H::SearchScope(false) => "仅在当前键子树搜索",
        H::CloseSearch => "返回值表 (Esc)",
        H::SearchCase => "区分大小写",
        H::SearchRange => "切换搜索范围",
        H::SearchType => "筛选值类型",
        H::SearchModified => "筛选修改时间",
        H::SearchMatch(SearchField::Keys) => "搜索键名称",
        H::SearchMatch(SearchField::Names) => "搜索值名称",
        H::SearchMatch(SearchField::Data) => "搜索值数据",
        H::StopSearch => "停止搜索",
        H::RunSearch => "开始搜索 (Enter)",
        H::PinSearch => "固定搜索结果到底部面板 (Ctrl+Enter)",
        H::ExportChoice(_) => "选择导出格式",
        H::ExportSubmit => "保存导出文件",
        H::ExportCopy => "复制导出内容",
        H::ToolboxTab(ToolboxTab::Recipes) => "微调配方",
        H::ToolboxTab(ToolboxTab::Linter) => "死链扫描",
        H::ToolboxTab(ToolboxTab::Bloat) => "膨胀分析",
        H::ToolboxTab(ToolboxTab::Snapshot) => "快照对比",
        H::CompareSnapshot(_) => "与当前子树对比",
        H::Recipe(_) => "应用此配方",
        H::NewKind(NewItemKind::Key) => "新建键",
        H::NewKind(NewItemKind::Value) => "新建值",
        H::NewKind(NewItemKind::RenameKey) => "重命名键",
        H::NewKind(NewItemKind::RenameValue) => "重命名值",
        H::NewType(_) => "选择值类型",
        H::SubmitNew => "确认 (Enter)",
        H::ConfirmDanger => "确认执行变更",
        H::ConfirmBackup => {
            "先另存操作前 JSON 快照并校验。不是系统 hive，取消或保存失败不会执行变更。"
        }
        H::SkipT1 => "跳过后续 T1 级别确认",
        H::Context(action) => match action {
            ContextAction::OpenTab => "在新标签页打开",
            ContextAction::CopyPath => "复制完整路径",
            ContextAction::CopyName => "复制值名称",
            ContextAction::CopyData => "复制值数据",
            ContextAction::Pin => "固定对比卡片",
            ContextAction::Export => "导出当前子树",
            ContextAction::Delete => "删除",
            ContextAction::NewKey => "新建键",
            ContextAction::NewValue => "新建值",
            ContextAction::Rename => "重命名",
            ContextAction::Watch => "开启实时监控",
            ContextAction::ToggleExpand => "展开或折叠子键",
            ContextAction::CopyKeyName => "复制键名",
            ContextAction::MirrorHive => "切换 HKLM ⇄ HKCU",
            ContextAction::MirrorWow64 => "切换 64 位 ⇄ 32 位视图",
            ContextAction::ToggleBookmark => "收藏或取消收藏",
            ContextAction::ExportKeyReg => "导出此键为 .reg 文件",
            ContextAction::ScanKeyLinter => "扫描此键死链",
            ContextAction::AnalyzeKeyBloat => "分析此键体积膨胀",
            ContextAction::EditValue => "编辑值 (Enter)",
            ContextAction::RenameValue => "重命名值 (F2)",
            ContextAction::CopyHex => "复制十六进制字节",
            ContextAction::NewTypedValue(_) => "新建指定类型的注册表值",
            ContextAction::Refresh => "刷新当前键 (F5)",
            ContextAction::NewTab => "新建标签页 (Ctrl+T)",
            ContextAction::DuplicateTab => "复制当前标签页",
            ContextAction::CloseTab => "关闭标签页 (Ctrl+W)",
            ContextAction::CloseOtherTabs => "关闭其他标签页",
            ContextAction::CloseTabsToRight => "关闭右侧标签页",
            ContextAction::TextUndo => "撤销输入 (Ctrl+Z)",
            ContextAction::TextRedo => "重做输入 (Ctrl+Y)",
            ContextAction::TextCut => "剪切文本 (Ctrl+X)",
            ContextAction::TextCopy => "复制文本 (Ctrl+C)",
            ContextAction::TextPaste => "粘贴文本 (Ctrl+V)",
            ContextAction::TextSelectAll => "全选文本 (Ctrl+A)",
            ContextAction::TextClear => "清空文本",
            ContextAction::LocateInTree => "在注册表树中定位",
            ContextAction::CopyValueOrDecode => "复制值或解码内容",
            ContextAction::RollbackHistory => "撤销此项变更",
            ContextAction::CloseInspector => "关闭右侧键检查器面板",
            ContextAction::LocateFile => "在资源管理器中定位关联文件",
            ContextAction::JumpClsid => "跳转到对应 CLSID 注册表键",
            ContextAction::JumpRegistryPath => "跳转到引用的注册表键",
            ContextAction::CopySubkey => "复制整棵子键到剪贴板 (Ctrl+C)",
            ContextAction::CopyValueItem => "复制选中值到剪贴板 (Ctrl+C)",
            ContextAction::PasteHere => "粘贴剪贴板中的子键或值到此处 (Ctrl+V)",
        },
        H::ClosePin(_) => "关闭对比卡片",
        H::DismissToast(_) | H::DismissInfo => "关闭提示",
        H::InfoAction => "查看详情",
        H::CloseOverlay => "关闭弹窗 (Esc)",
        H::DismissClipboard => "忽略剪贴板路径",
        H::JumpClipboard => "打开剪贴板路径",
        H::Rollback(_) => "回滚此变更",
        H::RollbackAll => "回滚全部变更",
        H::ExportUndo => "导出撤销记录",
        H::SetPrivilege(_) => "选择目标权限级别",
        H::ConfirmPrivilege => "确认权限切换 (Enter)",
        H::TakeOwnership => "取得此键所有权",
        H::Pro => "切换专业模式",
        H::RunCommand(i) => return Some(state.palette_tooltip(*i)),
    };
    Some(text.into())
}
