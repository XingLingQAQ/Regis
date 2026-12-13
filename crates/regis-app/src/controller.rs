mod app_filter;
mod background;
mod import_plan;
mod recovery;
pub use recovery::{RecoveryProposal, RecoveryReview};
mod mcp;
mod modes;
mod navigation;
mod persistence;
mod power_features;
mod recordings;
mod result_navigation;
mod submission;

use crate::{
    AppError, AppResult, backend::BackendRouter, cli::GuiOptions, journal::WriteSession,
    reader::DisplayReader, service::HttpService, wake::Wake,
};
use background::{BackgroundEvent, EventSender};
use navigation::Navigation;
use regis_backend::{CancellationToken, SessionRecorder};
use regis_core::{
    Hive, RegError, RegPath, RegType, RegValue, RegValueData,
    model::{ExpertMode, PrivilegeLevel},
    pipeline::CallerKind,
    recipes::builtin_recipes,
    reg_format::{RegDocument, export_powershell, export_reg_exe, export_reg_v5},
    shield::Shield,
    tx::{RawValue, WriteOperation},
};
use regis_d2d::ui::*;
use regis_mcp::{
    ApprovalHub, AuditLog, McpConfig, McpServer, PolicyState, RotationConfig, ToolDispatcher,
};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{self, Receiver},
    },
    thread::JoinHandle,
};

pub const ROOTS: [Hive; 4] = [Hive::Hkcr, Hive::Hkcu, Hive::Hklm, Hive::Hkcc];

pub fn resolve_session_sid(current_sid: &str, original_sid: Option<&str>) -> (String, bool) {
    match original_sid.map(str::trim).filter(|sid| !sid.is_empty()) {
        Some(original) if !original.eq_ignore_ascii_case(current_sid.trim()) => {
            (original.to_string(), true)
        }
        _ => (current_sid.to_string(), false),
    }
}

#[derive(Clone)]
pub struct ControllerOptions {
    pub initial: GuiOptions,
    pub privilege: PrivilegeLevel,
    pub mcp: McpConfig,
    pub start_http: bool,
    pub windows_watch: bool,
    pub directory: PathBuf,
    pub sid: String,
    pub index_cache_path: Option<PathBuf>,
    pub auto_index: bool,
    pub auto_refresh_interval: Option<std::time::Duration>,
    #[cfg(windows)]
    pub remote: Option<Arc<regis_backend::RemoteBackend>>,
}
impl Default for ControllerOptions {
    fn default() -> Self {
        Self {
            initial: GuiOptions::default(),
            privilege: PrivilegeLevel::Standard,
            mcp: McpConfig::default(),
            start_http: false,
            windows_watch: false,
            directory: PathBuf::from("regis-data"),
            sid: String::new(),
            index_cache_path: None,
            auto_index: false,
            auto_refresh_interval: None,
            #[cfg(windows)]
            remote: None,
        }
    }
}

#[derive(Debug)]
pub enum HostAction {
    Copy(String),
    CopyMcpToken,
    Paste(TextFocus),
    Save {
        suggested_name: String,
        contents: Vec<u8>,
    },
    Import,
    Recovery,
    ConfirmDiscardRehearsal,
    SavePreimage {
        id: u64,
    },
    ConfirmLoss {
        id: u64,
        detail: String,
    },
    Elevate,
    RevealInExplorer {
        path: String,
        select: bool,
    },
    Close,
    Minimize,
    Maximize,
}

struct HostConfirmation {
    submission: Option<submission::Submission>,
    guard: DangerGuard,
    tier: regis_core::shield::RiskTier,
    losses: Vec<String>,
    accepted: bool,
    snapshot_pending: bool,
    before: regis_core::tx::CapturedState,
    pending: PendingWrite,
    lossy: bool,
}

enum PendingWrite {
    Operations(Vec<WriteOperation>, CallerKind),
    RenameValue(Box<[WriteOperation; 2]>),
    Undo(Vec<u64>),
    Redo,
    OverlayCommit,
}

pub struct AppController<'a> {
    router: &'a Arc<BackendRouter>,
    backend: Arc<DisplayReader>,
    pub writes: WriteSession<'a>,
    pub approval_hub: Arc<ApprovalHub>,
    mcp_config: McpConfig,
    mcp_server: Arc<McpServer>,
    http: Option<HttpService>,
    native: Option<Arc<DisplayReader>>,
    navigation: BTreeMap<u64, Navigation>,
    history_journal: Option<PathBuf>,
    background_navigation: bool,
    navigation_generation: u64,
    navigation_selection: Option<String>,
    mirror_available: bool,
    tree_requests: BTreeMap<String, u64>,
    next_id: u64,
    confirmation: Option<HostConfirmation>,
    force_read_only: bool,
    journal_unavailable: bool,
    approval_deadlines: BTreeMap<u64, std::time::Instant>,
    expiry: crate::deadline::DeadlineWake,
    search_cancel: CancellationToken,
    search_generation: u64,
    active_search: Option<(SearchRequest, SearchFilters)>,
    linter_job: background::DiagnosticJobSlot,
    bloat_job: background::DiagnosticJobSlot,
    snapshot_job: background::DiagnosticJobSlot,
    app_catalog_cache: Option<Vec<regis_core::AppEntry>>,
    app_catalog_cancel: CancellationToken,
    app_catalog_generation: u64,
    app_icon_cancel: CancellationToken,
    app_icon_generation: u64,
    extracted_icon_ids: std::collections::HashSet<String>,
    index_db: Option<Arc<regis_backend::RegistryIndexDb>>,
    index_cache_path: Option<PathBuf>,
    auto_index: bool,
    index_cancel: Arc<std::sync::atomic::AtomicBool>,
    index_generation: u64,
    index_in_flight: bool,
    index_manual_in_flight: bool,
    periodic_refresh_stop: Option<mpsc::Sender<()>>,
    app_scan_cancel: CancellationToken,
    app_scan_generation: u64,
    app_scan_target: Option<(String, regis_core::AppFilterTarget)>,
    app_ready_scan: Option<app_filter::ReadyAppScan>,
    sender: EventSender,
    receiver: Receiver<BackgroundEvent>,
    workers: Vec<JoinHandle<()>>,
    read_workers: Vec<JoinHandle<()>>,
    read_cancel: CancellationToken,
    snapshots: BTreeMap<u64, background::SavedSnapshot>,
    export_generation: u64,
    export_plan: Option<background::ExportPlan>,
    host_actions: Vec<HostAction>,
    windows_watch: bool,
    recorder: Option<SessionRecorder>,
    recording_started: Option<(u64, std::time::Instant)>,
    import: Option<(Vec<WriteOperation>, regis_core::tx::CapturedState)>,
    approval_ids: BTreeMap<u64, (u64, usize)>,
    pub wake: Wake,
    directory: PathBuf,
    base: Option<Arc<dyn crate::backend::AppBackend>>,
    overlay: Option<Arc<regis_backend::OverlayBackend>>,
    base_writes: Option<WriteSession<'a>>,
    internal_clipboard: Option<power_features::InternalClipboard>,
    #[cfg(windows)]
    remote: Option<Arc<regis_backend::RemoteBackend>>,
    #[cfg(windows)]
    remote_connect: Option<modes::PendingRemote>,
    #[cfg(windows)]
    watcher: Option<(regis_core::CanonicalPath, regis_backend::KeyWatcher)>,
    #[cfg(windows)]
    watch_generation: u64,
    #[cfg(windows)]
    recording_generation: u64,
    #[cfg(windows)]
    recording_watchers: Vec<regis_backend::KeyWatcher>,
}

impl<'a> AppController<'a> {
    pub fn new(
        router: &'a Arc<BackendRouter>,
        options: ControllerOptions,
    ) -> AppResult<(Self, UiState)> {
        let startup =
            crate::journal::StartupJournal::load(&options.directory, options.initial.read_only);
        Self::with_startup_journal(router, options, startup)
    }

    pub(crate) fn with_startup_journal(
        router: &'a Arc<BackendRouter>,
        mut options: ControllerOptions,
        startup: crate::journal::StartupJournal,
    ) -> AppResult<(Self, UiState)> {
        let journal_unavailable = startup.warning.is_some();
        let mcp_disabled = options.directory.join("mcp-disabled");
        if mcp_disabled.try_exists().unwrap_or(true) {
            options.mcp.enabled = false;
            options.mcp.admin_opt_in = false;
        }
        let remote_recovery = Self::remote_target(&startup.journal);
        if journal_unavailable {
            options.initial.read_only = true;
        }
        if journal_unavailable || remote_recovery.is_some() {
            options.mcp.enabled = false;
            options.auto_index = false;
            options.auto_refresh_interval = None;
            options.index_cache_path = None;
        }
        let (effective_sid, hkcu_redirected) =
            resolve_session_sid(&options.sid, options.initial.original_sid.as_deref());
        let mut reader = DisplayReader::new(router.current()?, effective_sid.clone());
        #[cfg(windows)]
        if let Some(remote) = &options.remote {
            if let regis_core::CanonicalRoot::Remote {
                machine,
                machine_guid,
                ..
            } = remote.root(regis_core::RemoteRoot::Hklm, reader.view).root
            {
                reader.remote = Some((machine, machine_guid));
            }
            options.mcp.runtime.remote_registry = true;
        }
        let backend = Arc::new(reader);
        let mut writes = WriteSession::from_journal(
            router.live().as_ref(),
            effective_sid.clone(),
            startup.journal,
        );
        if !journal_unavailable
            && let Ok(batches) = persistence::load_undo_batches(&options.directory)
        {
            writes.undo_batches = batches;
            writes.prune_undo_batches();
        }
        options.mcp.runtime.privilege = options.privilege;
        options.mcp.read_only = true;
        let audit = Arc::new(AuditLog::deferred(
            options.directory.join("mcp"),
            RotationConfig::default(),
        )?);
        let mut mcp_warning = None;
        if options.mcp.boundary_state().enabled
            && let Err(error) = audit.ensure_open()
        {
            options.mcp.enabled = false;
            mcp_warning = Some(format!("MCP 审计日志不可用，服务已停用：{error}"));
        }
        let policy = Arc::new(PolicyState::new(options.mcp.clone())?);
        let dispatcher = Arc::new(ToolDispatcher::new(
            router.clone(),
            effective_sid,
            policy,
            Shield::new(),
            audit,
        ));
        let approval_hub = dispatcher.approval_hub().clone();
        let mcp_server = Arc::new(McpServer::from_dispatcher(dispatcher));
        let (tx, receiver) = mpsc::channel();
        let wake = Wake::default();
        if options.initial.path.is_none()
            && options.initial.tabs.is_empty()
            && backend.remote.is_none()
            && let Some(saved) = persistence::load_session(&options.directory)?
        {
            options.initial.tabs = saved.tabs.iter().map(|tab| tab.path.clone()).collect();
            options.initial.tab_views = saved.tabs.iter().map(|tab| tab.view).collect();
            options.initial.active_tab = Some(saved.active_tab);
        }
        if options.initial.path.is_none() && !options.initial.tabs.is_empty() {
            options.initial.path = Some(RegPath::parse(&options.initial.tabs.remove(0))?);
        }
        let initial = match options.initial.path.clone() {
            Some(path) => path,
            None => RegPath::parse(r"HKCU\Software")?,
        };
        let mut this = Self {
            router,
            backend,
            writes,
            approval_hub,
            mcp_config: options.mcp,
            mcp_server,
            http: None,
            native: None,
            navigation: BTreeMap::new(),
            history_journal: None,
            background_navigation: false,
            navigation_generation: 0,
            navigation_selection: None,
            mirror_available: false,
            tree_requests: BTreeMap::new(),
            next_id: 1,
            confirmation: None,
            force_read_only: options.initial.read_only,
            journal_unavailable,
            approval_deadlines: BTreeMap::new(),
            expiry: crate::deadline::DeadlineWake::new(wake.clone())?,
            search_cancel: CancellationToken::new(),
            search_generation: 0,
            active_search: None,
            linter_job: background::DiagnosticJobSlot::new(),
            bloat_job: background::DiagnosticJobSlot::new(),
            snapshot_job: background::DiagnosticJobSlot::new(),
            app_catalog_cache: None,
            app_catalog_cancel: CancellationToken::new(),
            app_catalog_generation: 0,
            app_icon_cancel: CancellationToken::new(),
            app_icon_generation: 0,
            extracted_icon_ids: std::collections::HashSet::new(),
            index_db: None,
            index_cache_path: options.index_cache_path,
            auto_index: options.auto_index,
            index_cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            index_generation: 0,
            index_in_flight: false,
            index_manual_in_flight: false,
            periodic_refresh_stop: None,
            app_scan_cancel: CancellationToken::new(),
            app_scan_generation: 0,
            app_scan_target: None,
            app_ready_scan: None,
            sender: EventSender {
                tx,
                wake: wake.clone(),
            },
            receiver,
            workers: vec![],
            read_workers: vec![],
            read_cancel: CancellationToken::new(),
            snapshots: BTreeMap::new(),
            export_generation: 0,
            export_plan: None,
            host_actions: vec![],
            windows_watch: options.windows_watch,
            recorder: None,
            recording_started: None,
            import: None,
            approval_ids: BTreeMap::new(),
            wake,
            directory: options.directory,
            base: None,
            overlay: None,
            base_writes: None,
            internal_clipboard: None,
            #[cfg(windows)]
            remote: options.remote,
            #[cfg(windows)]
            remote_connect: None,
            #[cfg(windows)]
            watcher: None,
            #[cfg(windows)]
            watch_generation: 0,
            #[cfg(windows)]
            recording_generation: 0,
            #[cfg(windows)]
            recording_watchers: vec![],
        };
        let bookmarks = if this.backend.remote.is_none() {
            persistence::load_bookmarks(&this.directory)?
        } else {
            Vec::new()
        };
        let mut state = UiState {
            tabs: vec![TabState::new(1, initial.to_string())],
            bookmarks,
            privilege_level: options.privilege,
            read_only_lock: true,
            recipes: builtin_recipes()
                .into_iter()
                .map(|r| RecipeCard {
                    id: r.id,
                    title: r.title,
                    description: format!(
                        "权限：{:?} · 重启：{:?} · {} · {}",
                        r.required_privilege,
                        r.restart,
                        r.operations
                            .iter()
                            .map(|op| op.path().to_string())
                            .collect::<std::collections::BTreeSet<_>>()
                            .into_iter()
                            .collect::<Vec<_>>()
                            .join(", "),
                        r.description
                    ),
                })
                .collect(),
            environment: std::env::vars_os()
                .map(|(key, value)| {
                    let text = |s: std::ffi::OsString| {
                        s.into_string().map_err(|_| {
                            AppError::Operation("Environment contains non-Unicode text".into())
                        })
                    };
                    Ok((text(key)?, text(value)?))
                })
                .collect::<AppResult<_>>()?,
            ..Default::default()
        };
        this.navigation.insert(1, Navigation::new(initial.clone()));
        let target = this.restore_tab_paths(&mut state, initial.clone(), &options.initial.tabs)?;
        for (tab, view) in state.tabs.iter().zip(&options.initial.tab_views) {
            if let Some(nav) = this.navigation.get_mut(&tab.id) {
                nav.view = *view;
            }
        }
        let initial = if let Some(index) = options.initial.active_tab {
            state.active_tab = index.min(state.tabs.len() - 1);
            RegPath::parse(state.path())?
        } else if options.initial.value.is_some() {
            state.active_tab = 0;
            initial
        } else {
            target
        };
        if let Some(view) = options.initial.tab_views.get(state.active_tab) {
            this.activate_view(&mut state, *view);
        }
        this.load_roots(&mut state);
        if let Err(error) = this.navigate(&mut state, initial, false) {
            state.set_key_load_error(navigation::map_key_load_error(&error));
            this.report_error(&mut state, &error);
        }
        if hkcu_redirected {
            state.info_bar = Some(InfoBar {
                kind: InfoKind::Warning,
                message: format!(
                    "管理员会话：当前 HKCU 仍指向原用户（HKU\\{}），而非管理员账户的 HKCU。",
                    this.backend.sid
                ),
                action: None,
            });
        }
        if let Some(name) = options.initial.value {
            this.select_named_value(&mut state, &name)?;
        } else if let Some(name) = options.initial.selected_name
            && let Err(error) = this.select_named_value(&mut state, &name)
        {
            this.report_error(&mut state, &error);
        }
        if let Some((machine, _)) = remote_recovery
            && this.check_recovery_target().is_err()
        {
            let message = format!(
                "有待恢复的远程事务（{machine}）。未自动连接，当前仅可浏览本机。请手动连接原计算机核对身份后继续恢复。"
            );
            if let Some(bar) = &mut state.info_bar {
                bar.message.push_str(&format!("；{message}"));
            } else {
                state.info_bar = Some(InfoBar {
                    kind: InfoKind::Warning,
                    message,
                    action: None,
                });
            }
        } else if this.writes.pipeline.journal().pending().is_some() {
            this.host_actions.push(HostAction::Recovery);
        }
        if options.start_http
            && this.mcp_config.boundary_state().enabled
            && let Err(error) = this.start_http(&mut state)
        {
            this.mcp_config.enabled = false;
            this.replace_policy(&mut state)?;
            mcp_warning = Some(format!("MCP 启动失败，服务已停用：{error}"));
        }
        this.sync_mcp_settings(&mut state)?;
        if let Some(message) = mcp_warning {
            state.mcp_error = Some(message.clone());
            this.report_error(&mut state, &message);
        }
        if let Some(message) = startup.warning {
            if let Some(bar) = &mut state.info_bar {
                bar.message.push_str(&format!("；{message}"));
            } else {
                state.info_bar = Some(InfoBar {
                    kind: InfoKind::Warning,
                    message,
                    action: None,
                });
            }
        }
        this.sync_history(&mut state);
        if this.auto_index {
            this.start_startup_index(&mut state)?;
        }
        if let Some(interval) = options.auto_refresh_interval {
            this.start_periodic_index_refresh(interval)?;
        }
        Ok((this, state))
    }

    pub fn enable_background_navigation(&mut self) {
        self.background_navigation = true;
    }

    pub fn journal_unavailable(&self) -> bool {
        self.journal_unavailable
    }
    pub fn validated_journal_copy(&self) -> AppResult<Vec<u8>> {
        if !self.journal_unavailable {
            return Err(AppError::Operation("日志无需断尾诊断".into()));
        }
        Ok(regis_core::journal::Journal::validated_torn_prefix(
            self.directory.join("journal"),
        )?)
    }
    pub fn data_directory(&self) -> &std::path::Path {
        &self.directory
    }
    pub fn restart_tabs(&self, state: &UiState) -> Vec<(String, regis_core::RegView)> {
        state
            .tabs
            .iter()
            .map(|tab| {
                let view = self
                    .navigation
                    .get(&tab.id)
                    .map_or(self.backend.view, |nav| nav.view);
                (tab.path.clone(), view)
            })
            .collect()
    }

    pub fn original_sid(&self) -> &str {
        &self.backend.sid
    }
    pub fn requires_read_only(&self) -> bool {
        self.force_read_only
    }
    pub fn audit_directory(&self) -> PathBuf {
        self.directory.join("mcp")
    }
    pub fn mcp_server(&self) -> Arc<McpServer> {
        self.mcp_server.clone()
    }
    #[cfg(windows)]
    pub(crate) fn mcp_token_for_copy(&self) -> AppResult<&str> {
        self.mcp_config.ensure_active()?;
        self.http
            .as_ref()
            .filter(|service| !service.is_finished())
            .map(|service| service.token.as_str())
            .ok_or_else(|| AppError::Operation("HTTP 服务未启动，无法复制令牌。".into()))
    }

    pub fn drain_host_actions(&mut self) -> Vec<HostAction> {
        std::mem::take(&mut self.host_actions)
    }
    #[cfg(windows)]
    pub fn pump_ui_commands(&mut self, view: &mut RegisView) -> bool {
        let commands = view.drain_commands();
        let changed = !commands.is_empty();
        for command in commands {
            view.update_state(|state| self.dispatch(state, command));
        }
        changed
    }
    pub fn dispatch(&mut self, state: &mut UiState, command: UiCommand) {
        let diagnostic_kind = match &command {
            UiCommand::RunLinter | UiCommand::ScanKeyLinter(_) => Some(DiagnosticKind::Linter),
            UiCommand::RunBloat | UiCommand::AnalyzeKeyBloat(_) => Some(DiagnosticKind::Bloat),
            UiCommand::TakeSnapshot => Some(DiagnosticKind::Snapshot),
            UiCommand::CompareSnapshot(_) => Some(DiagnosticKind::SnapshotDiff),
            _ => None,
        };
        let submission = submission::Submission::capture(&command, state);
        let should_persist_session = matches!(
            &command,
            UiCommand::Navigate(_)
                | UiCommand::NavigateToValue { .. }
                | UiCommand::NavigateResult { .. }
                | UiCommand::Back
                | UiCommand::Forward
                | UiCommand::Up
                | UiCommand::ToggleMirrorHive
                | UiCommand::ToggleMirrorWow64
                | UiCommand::SetWow64View(_)
                | UiCommand::NewTab
                | UiCommand::OpenTab(_)
                | UiCommand::SwitchTab(_)
                | UiCommand::CloseTab(_)
                | UiCommand::DuplicateTab(_)
                | UiCommand::CloseOtherTabs(_)
                | UiCommand::CloseTabsToRight(_)
        );
        let old_id = self.confirmation.as_ref().map(|c| c.guard.request_id);
        if let Err(error) = self.execute_command(state, command) {
            if let Some(kind) = diagnostic_kind {
                let slot = state.diagnostic_slot_mut(kind);
                slot.active_kind = kind;
                slot.state = LoadState::Error(error.to_string());
                if kind == DiagnosticKind::SnapshotDiff {
                    state.snapshot_diff_state = slot.state.clone();
                }
            }
            if let Some(submission) = submission {
                submission.finish(state, Err(Some(error.to_string())));
            }
            self.report_error(state, &error);
        } else {
            if let Some(confirmation) = self.confirmation.as_mut()
                && Some(confirmation.guard.request_id) != old_id
            {
                confirmation.submission = submission;
            }
            if should_persist_session
                && self.backend.remote.is_none()
                && self.overlay.is_none()
                && let Err(error) = persistence::save_session(
                    &self.directory,
                    &self.restart_tabs(state),
                    state.active_tab,
                )
            {
                self.report_error(state, &error);
            }
        }
        self.sync_history(state);
    }
    pub fn report_error(&mut self, state: &mut UiState, error: &impl std::fmt::Display) {
        let raw = error.to_string();
        let message = if raw.starts_with("Registry item not found:") {
            "未找到目标键（当前视图下不存在）".to_owned()
        } else if let Some(detail) = raw.strip_prefix("Access denied:") {
            let detail = detail.trim();
            if detail.is_empty()
                || detail.contains("os error 5")
                || detail.contains("拒绝访问")
                || detail.contains("Access is denied")
            {
                "拒绝访问：当前权限不足，需要管理员权限".to_owned()
            } else {
                format!("拒绝访问：{detail}")
            }
        } else {
            raw
        };
        self.toast(state, message, false);
    }
    fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }
    fn toast(&mut self, state: &mut UiState, message: String, undo: bool) {
        let id = self.id();
        state.push_toast(id, message, undo);
    }

    fn execute_command(&mut self, state: &mut UiState, command: UiCommand) -> AppResult<()> {
        match command {
            UiCommand::NavigateResult { target, new_tab } => {
                self.navigate_result(state, target, new_tab)?
            }
            UiCommand::Navigate(path) => self.navigate_target(state, &path)?,
            UiCommand::NavigateToValue { path, name } => {
                self.navigate_target(state, &path)?;
                self.select_named_value(state, &name)?;
            }
            UiCommand::Refresh => self.refresh(state)?,
            UiCommand::Back => self.travel(state, false)?,
            UiCommand::Forward => self.travel(state, true)?,
            UiCommand::Up => self.navigate(
                state,
                RegPath::parse(state.path())?
                    .parent()
                    .ok_or_else(|| AppError::Operation("Already at root".into()))?,
                true,
            )?,
            UiCommand::ToggleMirrorHive => {
                let path = RegPath::parse(state.path())?
                    .mirror_hklm_hkcu()
                    .ok_or_else(|| AppError::Operation("No mirror hive".into()))?;
                if !self.mirror_available {
                    match self.backend_for(&path)?.get_key_meta(&path) {
                        Ok(_) => {}
                        Err(RegError::NotFound(_)) => {
                            self.toast(state, format!("对应根键不存在：{path}"), false);
                            return Ok(());
                        }
                        Err(error) => return Err(error.into()),
                    }
                }
                self.navigate(state, path, true)?;
            }
            UiCommand::ToggleMirrorWow64 => {
                self.change_registry_view(state, self.backend.view.toggled())?;
                self.refresh(state)?;
            }
            UiCommand::SetWow64View(view_32) => {
                let view = if view_32 {
                    regis_core::RegView::Bits32
                } else {
                    regis_core::RegView::Bits64
                };
                self.change_registry_view(state, view)?;
            }
            UiCommand::ExpandTreeNode(path) => self.expand_tree(state, &RegPath::parse(&path)?)?,
            UiCommand::SelectValue(index) => {
                if index < state.current_values.len() {
                    self.navigation_selection = None;
                    state.select_value(index);
                }
            }
            UiCommand::NewTab => self.open_tab(state, state.path().into())?,
            UiCommand::OpenTab(path) => self.open_tab(state, path)?,
            UiCommand::SwitchTab(id) => self.switch_tab(state, id)?,
            UiCommand::CloseTab(id) => self.close_tab(state, id)?,
            UiCommand::ToggleBookmark => {
                let path = state.path().to_owned();
                if let Some(i) = state.bookmarks.iter().position(|b| b.path == path) {
                    state.bookmarks.remove(i);
                } else {
                    state.bookmarks.push(Bookmark {
                        label: RegPath::parse(&path)?.leaf().into(),
                        path,
                    });
                }
                if self.backend.remote.is_none() {
                    persistence::save_bookmarks(&self.directory, &state.bookmarks)?;
                }
            }
            UiCommand::ApplyValueEdit { path, value } => {
                let path = RegPath::parse(&path)?;
                if let Some(draft) = &state.inspector_draft
                    && !self
                        .backend_for(&path)?
                        .read_value(&path, &value.name)?
                        .data
                        .same_bytes(&draft.original.data)
                {
                    return Err(
                        RegError::Conflict("Value changed; refresh before saving".into()).into(),
                    );
                }
                let operation = WriteOperation::SetValue {
                    path: self.backend.resolve(&path)?,
                    value: raw_value(value)?,
                };
                self.request_operations(state, vec![operation], CallerKind::Gui)?;
            }
            UiCommand::DeleteValue { path, name } => {
                let operation = WriteOperation::DeleteValue {
                    path: self.backend.resolve(&RegPath::parse(&path)?)?,
                    name: regis_core::path::parse_escaped_utf16(&name)?,
                };
                self.request_operations(state, vec![operation], CallerKind::Gui)?;
            }
            UiCommand::CreateKey {
                path,
                name,
                initial_value,
            } => {
                validate_key_name(&name)?;
                let new_key_path = self.backend.resolve(&RegPath::parse(&path)?.join(&name)?)?;
                let mut operations = vec![WriteOperation::CreateKey {
                    path: new_key_path.clone(),
                }];
                if let Some(value) = initial_value {
                    operations.push(WriteOperation::SetValue {
                        path: new_key_path,
                        value: raw_value(value)?,
                    });
                }
                self.request_operations(state, operations, CallerKind::Gui)?;
            }
            UiCommand::CreateValue {
                path,
                name,
                reg_type,
                data,
            } => {
                let path = self.backend.resolve(&RegPath::parse(&path)?)?;
                let value_data = data.unwrap_or_else(|| empty_value(reg_type));
                let value = raw_value(RegValue::new(name, value_data))?;
                match self.backend.raw.read_value(&path, &value.name) {
                    Ok(_) => return Err(RegError::Conflict("Value already exists".into()).into()),
                    Err(RegError::NotFound(_)) => {}
                    Err(e) => return Err(e.into()),
                }
                self.request_operations(
                    state,
                    vec![WriteOperation::SetValue { path, value }],
                    CallerKind::Gui,
                )?;
            }
            UiCommand::RenameValue {
                path,
                name,
                new_name,
            } => {
                self.rename_value(state, RegPath::parse(&path)?, &name, &new_name)?;
            }
            UiCommand::RenameKey { path, name } => {
                validate_key_name(&name)?;
                let source = self.backend.resolve(&RegPath::parse(&path)?)?;
                let target = source
                    .parent()
                    .ok_or_else(|| RegError::InvalidPath("Cannot rename root".into()))?
                    .join(&regis_core::path::parse_escaped_utf16(&name)?)?;
                self.request_operations(
                    state,
                    vec![WriteOperation::RenameKey { source, target }],
                    CallerKind::Gui,
                )?;
            }
            UiCommand::Undo => {
                let ids = self.writes.next_undo_ids()?;
                self.request_undo(state, ids)?;
            }
            UiCommand::RollbackHistory(id) => self.request_undo(state, vec![id])?,
            UiCommand::RollbackAll => self.request_undo(
                state,
                self.writes
                    .pipeline
                    .history()
                    .records()
                    .rev()
                    .map(|r| r.id)
                    .collect(),
            )?,
            UiCommand::Redo => {
                self.guard(state, PendingWrite::Redo)?;
            }
            UiCommand::CancelConfirmation(id) => {
                if self
                    .confirmation
                    .as_ref()
                    .is_some_and(|c| c.guard.request_id == id)
                {
                    self.cancel_confirmation(state);
                }
            }
            UiCommand::ConfirmDanger(id) => self.confirm_danger(state, id)?,
            UiCommand::ConfirmRisk { request_id, choice } => {
                self.confirm_choice(state, request_id, choice)?
            }
            UiCommand::Confirmed { command, .. } => self.execute_command(state, *command)?,
            UiCommand::RunSearch(request) => self.start_search(state, request)?,
            UiCommand::SearchFiltered { request, filters } => {
                state.search_filters = filters;
                self.start_search(state, request)?;
            }
            UiCommand::StopSearch => {
                self.search_cancel.cancel();
                self.search_generation += 1;
                self.active_search = None;
                if state.search_state == LoadState::Loading {
                    state.search_state = LoadState::Ready;
                }
            }
            UiCommand::RunLinter => self.start_diagnostic(state, false, None)?,
            UiCommand::RunBloat => self.start_diagnostic(state, true, None)?,
            UiCommand::ScanKeyLinter(path) => self.start_diagnostic(state, false, Some(&path))?,
            UiCommand::AnalyzeKeyBloat(path) => self.start_diagnostic(state, true, Some(&path))?,
            UiCommand::CancelTool(kind) => self.cancel_tool(state, kind),
            UiCommand::TakeSnapshot => self.take_snapshot(state)?,
            UiCommand::CompareSnapshot(id) => self.compare_snapshot(state, id)?,
            UiCommand::RequestExportPreview { path, format } => {
                self.start_export(state, &path, format, false)?
            }
            UiCommand::ExportFormat { path, format } => {
                self.save_export_preview(state, &path, format)?
            }
            UiCommand::ExportUndo => self.host_actions.push(HostAction::Save {
                suggested_name: "regis-history.json".into(),
                contents: serde_json::to_vec_pretty(
                    &self.writes.pipeline.history().records().collect::<Vec<_>>(),
                )?,
            }),
            UiCommand::ToggleReadOnly => {
                if self.force_read_only || self.pending_remote_target().is_some() {
                    return Err(RegError::ReadOnlyLocked.into());
                }
                #[cfg(windows)]
                if let Some(remote) = &self.remote {
                    remote.set_read_only(!self.writes.pipeline.is_read_only())?;
                }
                self.writes
                    .pipeline
                    .set_read_only(!self.writes.pipeline.is_read_only());
                state.read_only_lock = self.writes.pipeline.is_read_only();
                self.mcp_config.read_only = state.read_only_lock;
                self.replace_policy(state)?;
            }
            UiCommand::ToggleRecord => self.toggle_record(state)?,
            UiCommand::ToggleRehearsal => self.toggle_rehearsal(state)?,
            UiCommand::OpenRecordings => self.open_recordings(state)?,
            UiCommand::TogglePro => self.toggle_pro(state)?,
            UiCommand::ToggleWatch(path) => self.toggle_watch(state, RegPath::parse(&path)?)?,
            UiCommand::ApproveMcp(id) => self.decide_mcp(state, id, true)?,
            UiCommand::RejectMcp(id) => self.decide_mcp(state, id, false)?,
            UiCommand::ToggleMcp => self.toggle_mcp(state)?,
            UiCommand::SetMcpPolicy(policy) => self.set_mcp_policy(state, policy)?,
            UiCommand::ToggleMcpTool(name) => self.toggle_mcp_tool(state, &name)?,
            UiCommand::SendMcp(prompt) => self.send_mcp(state, &prompt)?,
            UiCommand::ApplyRecipe(id) => {
                let recipe = builtin_recipes()
                    .into_iter()
                    .find(|r| r.id == id)
                    .ok_or_else(|| AppError::Operation(format!("Unknown recipe: {id}")))?;
                if recipe.required_privilege != PrivilegeLevel::Standard
                    && state.privilege_level == PrivilegeLevel::Standard
                {
                    return Err(AppError::Operation(format!(
                        "此配方需要 {:?} 权限。",
                        recipe.required_privilege
                    )));
                }
                for path in recipe.required_keys() {
                    let target = self.backend.resolve_legacy(path)?;
                    self.backend.raw.get_key_meta(&target).map_err(|error| {
                        AppError::Operation(format!(
                            "配方前置条件未满足：{path}（{:?}）: {error}",
                            self.backend.view
                        ))
                    })?;
                }
                let operations = self.document_operations(&recipe.document())?;
                self.request_operations(state, operations, CallerKind::Recipe)?;
            }
            UiCommand::CopyText(text) => self.host_actions.push(HostAction::Copy(text)),
            UiCommand::CopyMcpToken => {
                if self.mcp_config.boundary_state().enabled && self.http.is_some() {
                    self.host_actions.push(HostAction::CopyMcpToken);
                }
            }
            UiCommand::PasteText(focus) => self.host_actions.push(HostAction::Paste(focus)),
            UiCommand::CloseWindow => self.host_actions.push(HostAction::Close),
            UiCommand::MinimizeWindow => self.host_actions.push(HostAction::Minimize),
            UiCommand::MaximizeWindow => self.host_actions.push(HostAction::Maximize),
            UiCommand::SetPrivilege(level) => self.set_privilege(state, level)?,
            UiCommand::TakeOwnership(_) => {
                return Err(AppError::Operation(
                    "Ownership changes are outside the write pipeline".into(),
                ));
            }
            UiCommand::RequestImport => {
                self.import = None;
                state.import_preview.clear();
                state.import_state = LoadState::Loading;
                self.host_actions.push(HostAction::Import);
            }
            UiCommand::CommitImport => {
                let result = self.submit_import(state);
                state.import_state = match &result {
                    Ok(()) => LoadState::Idle,
                    Err(error) => LoadState::Error(error.to_string()),
                };
                result?;
            }
            UiCommand::DeleteKey(path) => self.delete_key(state, RegPath::parse(&path)?)?,
            UiCommand::ExportKeyReg(path) => {
                self.start_export(state, &path, ExportFormat::Reg, true)?
            }
            UiCommand::DuplicateTab(id) => self.duplicate_tab(state, id)?,
            UiCommand::CloseOtherTabs(id) => self.close_other_tabs(state, id)?,
            UiCommand::CloseTabsToRight(id) => self.close_tabs_to_right(state, id)?,
            UiCommand::LoadInstalledApps => self.load_installed_apps(state, false)?,
            UiCommand::SelectApp(app_id) => self.select_app(state, &app_id)?,
            UiCommand::ScanPortableApp(keyword) => self.scan_portable_app(state, &keyword)?,
            UiCommand::RefreshAppFilter => self.refresh_app_filter(state)?,
            UiCommand::ExportAppReg(app_id) => self.export_app_reg(state, &app_id)?,
            UiCommand::LocateFile(path) => self.locate_file(state, &path)?,
            UiCommand::JumpClsid(input) => self.jump_clsid(state, &input)?,
            UiCommand::BatchDeleteSearchResults(items) => {
                self.batch_delete_search_results(state, &items)?;
            }
            UiCommand::BatchExportSearchResults(items) => {
                self.batch_export_search_results(state, &items)?;
            }
            UiCommand::PreviewFindReplace {
                find,
                replace,
                case_sensitive,
                targets,
            } => {
                self.preview_find_replace(state, &find, &replace, case_sensitive, &targets)?;
            }
            UiCommand::ApplyFindReplace {
                find,
                replace,
                case_sensitive,
                targets,
            } => {
                self.apply_find_replace(state, &find, &replace, case_sensitive, &targets)?;
            }
            UiCommand::CopySubkey(path) => self.copy_subkey(state, &path)?,
            UiCommand::CopyValues { path, names } => self.copy_values(state, &path, &names)?,
            UiCommand::PasteToKey(path) => self.paste_to_key(state, &path)?,
        }
        Ok(())
    }

    pub fn delete_key(&mut self, state: &mut UiState, path: RegPath) -> AppResult<()> {
        let operation = WriteOperation::DeleteKey {
            path: self.backend.resolve(&path)?,
        };
        self.request_operations(state, vec![operation], CallerKind::Gui)
    }
    pub fn rename_value(
        &mut self,
        state: &mut UiState,
        path: RegPath,
        name: &str,
        new_name: &str,
    ) -> AppResult<()> {
        let path = self.backend.resolve(&path)?;
        let name = regis_core::path::parse_escaped_utf16(name)?;
        let target = regis_core::path::parse_escaped_utf16(new_name)?;
        let before =
            regis_core::RegBackend::capture(self.router.as_ref(), std::slice::from_ref(&path))?;
        let key = before
            .keys
            .iter()
            .find(|key| key.path == path)
            .ok_or_else(|| RegError::NotFound(path.to_string()))?;
        let source = key
            .values
            .iter()
            .find(|value| {
                regis_core::path::canonical_fold(&value.name)
                    == regis_core::path::canonical_fold(&name)
            })
            .ok_or_else(|| RegError::NotFound(regis_core::path::escape_utf16(&name)))?;
        if key.values.iter().any(|value| {
            regis_core::path::canonical_fold(&value.name)
                == regis_core::path::canonical_fold(&target)
        }) {
            return Err(RegError::Conflict(
                "Rename destination already exists (names are case-insensitive)".into(),
            )
            .into());
        }
        let operations = [
            WriteOperation::SetValue {
                path: path.clone(),
                value: RawValue {
                    name: target,
                    data: source.data.clone(),
                },
            },
            WriteOperation::DeleteValue { path, name },
        ];
        self.guard(state, PendingWrite::RenameValue(Box::new(operations)))?;
        if self
            .confirmation
            .as_ref()
            .is_some_and(|confirmation| confirmation.before != before)
        {
            self.cancel_confirmation(state);
            return Err(RegError::Conflict(
                "Value changed while preparing the rename; refresh and try again".into(),
            )
            .into());
        }
        Ok(())
    }
    pub fn request_rehearsal_commit(&mut self, state: &mut UiState) -> AppResult<()> {
        self.guard(state, PendingWrite::OverlayCommit)
    }
    fn request_operations(
        &mut self,
        state: &mut UiState,
        operations: Vec<WriteOperation>,
        caller: CallerKind,
    ) -> AppResult<()> {
        self.guard(state, PendingWrite::Operations(operations, caller))
    }
    fn request_undo(&mut self, state: &mut UiState, ids: Vec<u64>) -> AppResult<()> {
        self.guard(state, PendingWrite::Undo(ids))
    }
    fn guard(&mut self, state: &mut UiState, pending: PendingWrite) -> AppResult<()> {
        if self.overlay.is_some() && self.base_writes.is_none() {
            return Err(AppError::Operation("The rehearsal commit stopped. Recover the live journal, then commit or discard the remaining diff".into()));
        }
        let derived;
        let operations: &[WriteOperation] = match &pending {
            PendingWrite::Operations(operations, _) => operations,
            PendingWrite::RenameValue(operations) => operations.as_slice(),
            PendingWrite::Undo(ids) => {
                derived = ids
                    .iter()
                    .map(|id| Ok(self.writes.pipeline.history().get(*id)?.operation.clone()))
                    .collect::<regis_core::RegResult<Vec<_>>>()?;
                &derived
            }
            PendingWrite::Redo => {
                let count = self.writes.next_redo_count();
                if count == 0 {
                    return Err(RegError::EmptyHistory("redo").into());
                }
                derived = self.writes.redo[self.writes.redo.len() - count..]
                    .iter()
                    .rev()
                    .map(|r| r.operation.clone())
                    .collect();
                &derived
            }
            PendingWrite::OverlayCommit => {
                derived = self.rehearsal_diff()?.operations;
                &derived
            }
        };
        if operations.is_empty() {
            return Err(AppError::Operation("No changes to confirm".into()));
        }
        for operation in operations {
            operation.validate()?;
        }
        if self.writes.pipeline.is_read_only() {
            return Err(RegError::ReadOnlyLocked.into());
        }
        if self.writes.pipeline.journal().pending().is_some() {
            return Err(RegError::RecoveryRequired.into());
        }
        let shield = Shield::new();
        let risk = shield.assess_all(operations.iter().flat_map(WriteOperation::paths));
        let confirmation_path = operations
            .iter()
            .flat_map(WriteOperation::paths)
            .find(|path| shield.assess(path).tier == risk.tier)
            .ok_or_else(|| AppError::Operation("No target matches the assessed risk".into()))?
            .to_string();
        let roots = crate::import::roots(operations);
        let before = regis_core::RegBackend::capture(self.router.as_ref(), &roots)?;
        let mut lossy = before.size().is_large() || !before.losses.unreadable_subtrees.is_empty();
        let mut history_losses = Vec::new();
        let preview = match &pending {
            PendingWrite::Undo(ids) => {
                let mut changes = Vec::new();
                for id in ids {
                    let record = self.writes.pipeline.history().get(*id)?;
                    if record.large_subtree || !record.loss_report.unreadable_subtrees.is_empty() {
                        lossy = true;
                        history_losses
                            .push(format!("撤销 #{id}：原记录涉及大子树或不可读取的内容。"));
                    }
                    if !record.loss_report.acl.is_empty()
                        || !record.loss_report.last_write_time.is_empty()
                    {
                        history_losses.push(format!("撤销 #{id}：权限或时间戳可能无法完整还原。"));
                    }
                    let op = &record.operation;
                    let mut change = background::snapshot_change(&record.after, op);
                    if matches!(
                        op,
                        WriteOperation::SetValue { .. } | WriteOperation::DeleteValue { .. }
                    ) {
                        change.after = background::snapshot_change(&record.before, op).before;
                    } else {
                        let summary = |image: &regis_core::tx::CapturedState| {
                            let first = image.keys.first()?;
                            Some(format!(
                                "{} · {} 个键 / {} 个值",
                                first.path,
                                image.keys.len(),
                                image.keys.iter().map(|k| k.values.len()).sum::<usize>()
                            ))
                        };
                        change.before = summary(&record.after);
                        change.after = summary(&record.before);
                        if let WriteOperation::RenameKey { source, target } = op {
                            change.path = format!("{target} → {source}");
                        }
                    }
                    changes.push(change);
                }
                changes
            }
            PendingWrite::Operations(..) | PendingWrite::RenameValue(_) => {
                crate::import::preflight(&before, operations)?;
                Self::preview_steps(&before, operations)?
            }
            _ => operations
                .iter()
                .map(|op| background::snapshot_change(&before, op))
                .collect(),
        };
        let capabilities = regis_core::RegBackend::restore_capabilities(self.router.as_ref());
        state.open_modal(ActiveModal::DangerGuard);
        state.confirmation_losses = before
            .losses
            .unreadable_subtrees
            .iter()
            .map(|s| format!("Unreadable: {} — {}", s.path, s.reason))
            .collect();
        if before.size().is_large() {
            state
                .confirmation_losses
                .push("Large subtree: more than 10,000 keys or 64 MiB".into());
        }
        if !capabilities.acl {
            state
                .confirmation_losses
                .push("This backend cannot restore ACLs".into());
        }
        if !capabilities.last_write_time {
            state
                .confirmation_losses
                .push("LastWriteTime cannot be restored by this backend".into());
        }
        state.confirmation_losses.extend(history_losses);
        state.confirmation_changes = preview;
        let detail = format!("{} operation(s): {:?}", operations.len(), risk.rules);
        let id = self.id();
        state.confirmation_tier = risk.tier;
        let guard = DangerGuard {
            request_id: id,
            path: confirmation_path,
            detail,
            blocked: false,
        };
        state.danger_guard = Some(guard.clone());
        self.confirmation = Some(HostConfirmation {
            submission: None,
            guard,
            tier: risk.tier,
            losses: state.confirmation_losses.clone(),
            accepted: false,
            snapshot_pending: false,
            before,
            pending,
            lossy,
        });
        Ok(())
    }
    fn confirm_choice(
        &mut self,
        state: &mut UiState,
        id: u64,
        choice: ConfirmationChoice,
    ) -> AppResult<()> {
        let confirmation = self
            .confirmation
            .as_mut()
            .filter(|c| c.guard.request_id == id)
            .ok_or_else(|| RegError::ConfirmationRequired("Confirmation expired".into()))?;
        if choice.tier != confirmation.tier
            || (confirmation.tier == regis_core::shield::RiskTier::T0
                && choice.typed_name.as_deref() != confirmation.guard.path.rsplit('\\').next())
        {
            return Err(RegError::ConfirmationRequired(
                "Review the risk and type the exact key name".into(),
            )
            .into());
        }
        if choice.backup_hive {
            return Err(RegError::Unsupported(
                "Export a snapshot before confirming; hive backup is not implemented".into(),
            )
            .into());
        }
        confirmation.accepted = true;
        self.confirm_danger(state, id)
    }
    fn confirm_danger(&mut self, state: &mut UiState, id: u64) -> AppResult<()> {
        let confirmation = self
            .confirmation
            .as_mut()
            .filter(|c| c.guard.request_id == id)
            .ok_or_else(|| RegError::ConfirmationRequired("Confirmation expired".into()))?;
        if !confirmation.accepted
            && !state.backup_hive
            && (confirmation.tier != regis_core::shield::RiskTier::T0
                || Some(state.confirm_name.as_str()) == confirmation.guard.path.rsplit('\\').next())
        {
            confirmation.accepted = true;
        }
        if !confirmation.accepted || self.writes.pipeline.is_read_only() {
            return Err(RegError::ConfirmationRequired(
                "Complete the confirmation fields and unlock writes".into(),
            )
            .into());
        }
        if confirmation.snapshot_pending {
            return Err(RegError::ConfirmationRequired("等待操作前快照核验。".into()).into());
        }
        if state.snapshot_before_confirmation.take() == Some(id) {
            if confirmation.tier != regis_core::shield::RiskTier::T0 || self.overlay.is_some() {
                self.cancel_confirmation(state);
                return Err(
                    RegError::ConfirmationRequired("快照请求已失效，请重新预览。".into()).into(),
                );
            }
            confirmation.snapshot_pending = true;
            self.host_actions.push(HostAction::SavePreimage { id });
            return Ok(());
        }
        if confirmation.lossy {
            self.host_actions.push(HostAction::ConfirmLoss {
                id,
                detail: confirmation.losses.join("\n"),
            });
            return Ok(());
        }
        self.confirm_with_loss(state, id, false)
    }
    /// A cancelled dialog, stale review, incomplete capture or failed verification
    /// never falls through to the mutation. Successful saves still pass through
    /// the normal loss confirmation and unchanged-target check.
    pub fn finish_preimage_snapshot(
        &mut self,
        state: &mut UiState,
        id: u64,
        path: Option<&std::path::Path>,
    ) -> AppResult<()> {
        let confirmation = self
            .confirmation
            .as_ref()
            .filter(|c| c.guard.request_id == id && c.accepted && c.snapshot_pending)
            .ok_or_else(|| RegError::ConfirmationRequired("快照请求已失效。".into()))?;
        let Some(path) = path else {
            self.cancel_confirmation(state);
            return Ok(());
        };
        let saved = (|| -> AppResult<()> {
            let before = &confirmation.before;
            if self.writes.pipeline.is_read_only() || self.overlay.is_some() {
                return Err(RegError::ReadOnlyLocked.into());
            }
            if !before.losses.unreadable_subtrees.is_empty()
                || !before.losses.acl.is_empty()
                || before
                    .keys
                    .iter()
                    .any(|k| k.acl.as_ref().is_none_or(Vec::is_empty))
            {
                return Err(RegError::Unsupported(
                    "存在未读取的数据或权限，不能生成完整快照。".into(),
                )
                .into());
            }
            if regis_core::RegBackend::capture(self.router.as_ref(), &before.roots)? != *before {
                return Err(RegError::Conflict("预览后目标已变化，请重新核对。".into()).into());
            }
            #[derive(serde::Serialize)]
            struct Preimage<'a> {
                format: &'static str,
                request_id: u64,
                before: &'a regis_core::tx::CapturedState,
            }
            let data = crate::journal::bounded_json(&Preimage {
                format: "regis-preimage-v1",
                request_id: id,
                before,
            })?;
            crate::journal::save_verified_copy(path, &data)?;
            Ok(())
        })();
        if let Err(error) = saved {
            self.cancel_confirmation(state);
            return Err(error);
        }
        self.confirmation
            .as_mut()
            .expect("snapshot request remains active")
            .snapshot_pending = false;
        self.toast(
            state,
            "已另存并校验 JSON 快照（非系统 hive）。".into(),
            true,
        );
        self.confirm_danger(state, id)
    }

    pub fn cancel_confirmation(&mut self, state: &mut UiState) {
        if let Some(confirmation) = self.confirmation.take() {
            if state
                .danger_guard
                .as_ref()
                .is_some_and(|guard| guard.request_id == confirmation.guard.request_id)
            {
                state.close_overlays();
            }
            if let Some(submission) = confirmation.submission {
                submission.finish(state, Err(None));
            }
        }
    }
    pub fn confirm_with_loss(
        &mut self,
        state: &mut UiState,
        id: u64,
        allow_loss: bool,
    ) -> AppResult<()> {
        let submission = self
            .confirmation
            .as_ref()
            .filter(|c| c.guard.request_id == id && c.accepted)
            .and_then(|c| c.submission.clone());
        let result = self.complete_confirmation(state, id, allow_loss);
        if let Some(submission) = submission {
            if result.is_err()
                && self
                    .confirmation
                    .as_ref()
                    .is_some_and(|c| c.guard.request_id == id)
            {
                self.cancel_confirmation(state);
            }
            submission.finish(
                state,
                result.as_ref().map(|_| ()).map_err(|e| Some(e.to_string())),
            );
        }
        result
    }
    fn complete_confirmation(
        &mut self,
        state: &mut UiState,
        id: u64,
        allow_loss: bool,
    ) -> AppResult<()> {
        let confirmation = self
            .confirmation
            .as_ref()
            .filter(|c| c.guard.request_id == id && c.accepted)
            .ok_or_else(|| {
                RegError::ConfirmationRequired("Confirm the exact operation first".into())
            })?;
        if confirmation.snapshot_pending {
            return Err(RegError::ConfirmationRequired("操作前快照尚未核验。".into()).into());
        }
        let before = &confirmation.before;
        if regis_core::RegBackend::capture(self.router.as_ref(), &before.roots)? != *before {
            self.cancel_confirmation(state);
            return Err(RegError::Conflict(
                "Registry changed while confirmation was open; review a new preview".into(),
            )
            .into());
        }
        let confirmation = self
            .confirmation
            .take()
            .ok_or_else(|| RegError::ConfirmationRequired("Confirmation expired".into()))?;
        state.close_overlays();
        let prior = self
            .writes
            .pipeline
            .history()
            .records()
            .map(|r| r.id)
            .collect::<std::collections::BTreeSet<_>>();
        let result = (|| -> AppResult<()> {
            match confirmation.pending {
                PendingWrite::RenameValue(operations) => {
                    let mut baseline = confirmation.before;
                    for operation in *operations {
                        let id = self.writes.execute_if_unchanged(
                            operation,
                            CallerKind::Gui,
                            allow_loss,
                            &baseline,
                        )?;
                        baseline = self.writes.pipeline.history().get(id)?.after.clone();
                    }
                    state.release_value_focus();
                    state.inspector_draft = None;
                    state.selected_value = None;
                }
                PendingWrite::Operations(operations, caller) => {
                    let mut baseline = confirmation.before;
                    let mut committed_ids = Vec::with_capacity(operations.len());
                    for operation in operations {
                        let expected = crate::import::scope(&baseline, &operation)?;
                        let id = self.apply_confirmed_operation(
                            state,
                            operation.clone(),
                            caller,
                            allow_loss,
                            &expected,
                        )?;
                        committed_ids.push(id);
                        crate::import::advance(
                            &mut baseline,
                            &self.writes.pipeline.history().get(id)?.after,
                        )?;
                        crate::import::refresh_parent_times(
                            &mut baseline,
                            self.router.as_ref(),
                            &operation,
                        )?;
                    }
                    self.writes.record_undo_batch(committed_ids);
                    self.persist_undo_batches();
                }
                PendingWrite::Undo(ids) => {
                    let count = ids.len();
                    for id in ids {
                        self.writes.undo(id, allow_loss)?;
                    }
                    if count > 1 {
                        self.writes.redo_batches.push(count);
                    }
                    self.writes.prune_undo_batches();
                    self.persist_undo_batches();
                }
                PendingWrite::Redo => {
                    self.writes.redo_batch(allow_loss)?;
                    self.persist_undo_batches();
                }
                PendingWrite::OverlayCommit => {
                    self.commit_rehearsal_with_loss(state, true, allow_loss)?
                }
            }
            Ok(())
        })();
        let committed = self
            .writes
            .pipeline
            .history()
            .records()
            .map(|r| r.id)
            .collect::<std::collections::BTreeSet<_>>();
        let changed = committed
            .symmetric_difference(&prior)
            .copied()
            .collect::<Vec<_>>();
        let recorded = self.observe_recording();
        self.sync_history(state);
        self.sync_search_results_after_write(state);
        self.refresh_after_write(state);
        if let Err(error) = result {
            let error = match recorded {
                Ok(()) => error,
                Err(observe) => AppError::Operation(format!("{error}；录制同步也失败：{observe}")),
            };
            if changed.is_empty() {
                return Err(error);
            }
            return Err(AppError::Operation(format!(
                "操作未完整结束；已变更的历史编号：{changed:?}。请核对状态后处理剩余项：{error}"
            )));
        }
        recorded.map_err(|error| AppError::Operation(format!("写入已完成，但录制失败：{error}")))
    }
    fn apply_confirmed_operation(
        &mut self,
        state: &mut UiState,
        operation: WriteOperation,
        caller: CallerKind,
        allow_loss: bool,
        before: &regis_core::tx::CapturedState,
    ) -> AppResult<u64> {
        let display = RegPath::parse(state.path())?;
        let current = if display.hive() == Hive::NativeNt {
            None
        } else {
            Some(self.backend.resolve(&display)?)
        };
        let destination = match (&operation, &current) {
            (WriteOperation::RenameKey { source, target }, Some(current))
                if current.is_within(source) =>
            {
                let mut path = target.clone();
                path.subkey
                    .extend_from_slice(&current.subkey[source.subkey.len()..]);
                Some(self.backend.display(&path)?)
            }
            (WriteOperation::DeleteKey { path }, Some(current)) if current.is_within(path) => path
                .parent()
                .map(|parent| self.backend.display(&parent))
                .transpose()?,
            _ => None,
        };
        let edited = if let WriteOperation::SetValue { path, value } = &operation
            && current.as_ref() == Some(path)
            && let Some(draft) = &state.inspector_draft
            && regis_core::path::parse_escaped_utf16(&draft.value.name)? == value.name
        {
            Some(value.clone())
        } else {
            None
        };
        let id = self
            .writes
            .execute_if_unchanged(operation, caller, allow_loss, before)?;
        if let Some(value) = edited {
            let mut draft = InspectorDraft::new(
                state.tabs[state.active_tab].path.clone(),
                crate::reader::display_value(value),
            );
            draft.update_environment(&state.environment);
            state.inspector_draft = Some(draft);
        }
        if let Some(path) = destination {
            self.navigate(state, path, true)?;
        }
        Ok(id)
    }
    fn refresh_after_write(&mut self, state: &mut UiState) {
        if let Err(error) = self.refresh(state) {
            state.set_key_load_error(navigation::map_key_load_error(&error));
            self.report_error(state, &error);
        }
    }
    fn backend_for(&self, path: &RegPath) -> AppResult<Arc<DisplayReader>> {
        if path.hive() == Hive::NativeNt {
            self.native
                .clone()
                .ok_or_else(|| AppError::Operation("Enable ExpertMode for Native NT".into()))
        } else {
            Ok(self.backend.clone())
        }
    }
    fn sync_history(&mut self, state: &mut UiState) {
        state.undo_depth = self.writes.pipeline.history().len();
        state.redo_depth = self.writes.redo.len();
        let journal = self.writes.pipeline.journal().path();
        if self.history_journal.as_deref() == Some(journal)
            && state.history.iter().map(|entry| entry.id).eq(self
                .writes
                .pipeline
                .history()
                .records()
                .map(|record| record.id))
        {
            return;
        }
        self.history_journal = Some(journal.to_owned());
        state.history = self
            .writes
            .pipeline
            .history()
            .records()
            .map(|r| HistoryEntry {
                target: Some(result_navigation::operation_target(&r.operation)),
                id: r.id,
                time: format!("#{}", r.id),
                actor: "WritePipeline".into(),
                path: r.operation.paths()[0].to_string(),
                name: format!("{:?}", r.operation),
                before: Some(format!("{:?}", r.before)),
                after: Some(format!("{:?}", r.after)),
            })
            .collect();
    }
    fn observe_recording(&mut self) -> AppResult<()> {
        if let Some(recorder) = &mut self.recorder {
            let roots = recorder.snapshot().roots.clone();
            for root in roots {
                recorder.observe(&root)?;
            }
        }
        Ok(())
    }
    pub fn shutdown(&mut self) -> AppResult<()> {
        self.read_cancel.cancel();
        // Do not join a blocking registry read on the UI thread. The read-only
        // jobs own their inputs, check cancellation and cannot commit a write.
        self.read_workers.clear();
        let recording_result = self.persist_recording();
        self.search_cancel.cancel();
        self.linter_job.cancel.cancel();
        self.bloat_job.cancel.cancel();
        self.snapshot_job.cancel.cancel();
        self.app_catalog_cancel.cancel();
        self.app_icon_cancel.cancel();
        self.app_scan_cancel.cancel();
        self.index_cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self.periodic_refresh_stop.take();
        self.expiry.stop()?;
        self.writes.pipeline.set_read_only(true);
        self.mcp_config.enabled = false;
        self.mcp_server
            .tools()
            .policy()
            .replace(self.mcp_config.clone())?;
        if let Some(mut http) = self.http.take() {
            http.stop()?;
        }
        #[cfg(windows)]
        if let Some((_, watcher)) = self.watcher.take() {
            watcher.stop()?;
        }
        #[cfg(windows)]
        for watcher in self.recording_watchers.drain(..) {
            watcher.stop()?;
        }
        for worker in self.workers.drain(..) {
            worker
                .join()
                .map_err(|_| AppError::Operation("Background worker panicked".into()))?;
        }
        recording_result
    }
}
impl Drop for AppController<'_> {
    fn drop(&mut self) {
        if let Err(e) = self.shutdown() {
            eprintln!("Regis shutdown: {e}");
        }
    }
}
fn validate_key_name(name: &str) -> AppResult<()> {
    if name.is_empty() || name.contains(['\\', '\0']) {
        return Err(RegError::InvalidPath(name.into()).into());
    }
    Ok(())
}
pub fn raw_value(value: RegValue) -> AppResult<RawValue> {
    Ok(RawValue {
        name: regis_core::path::parse_escaped_utf16(&value.name)?,
        data: value.data,
    })
}
fn empty_value(kind: RegType) -> RegValueData {
    match kind {
        RegType::Sz => RegValueData::string(""),
        RegType::Dword => RegValueData::Dword(0),
        RegType::Qword => RegValueData::Qword(0),
        _ => RegValueData::from_raw(kind, vec![]),
    }
}
fn reg_file_bytes(text: &str) -> Vec<u8> {
    [0xff, 0xfe]
        .into_iter()
        .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
        .collect()
}
fn export(document: &RegDocument, format: ExportFormat) -> regis_core::RegResult<String> {
    match format {
        ExportFormat::Reg => export_reg_v5(document),
        ExportFormat::Cmd => export_reg_exe(document),
        ExportFormat::PowerShell => export_powershell(document),
    }
}
