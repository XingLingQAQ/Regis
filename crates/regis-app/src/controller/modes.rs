use super::*;
use regis_core::model::BackendMode;

#[cfg(windows)]
#[path = "remote_identity.rs"]
mod remote_identity;

#[cfg(windows)]
pub(super) struct PendingRemote {
    machine: String,
    path: RegPath,
    generation: u64,
    cancel: CancellationToken,
    receiver: Receiver<AppResult<Arc<regis_backend::RemoteBackend>>>,
}

impl AppController<'_> {
    pub(crate) fn request_discard_rehearsal(&mut self, state: &mut UiState) -> AppResult<()> {
        let diff = self.rehearsal_diff()?;
        if !diff.operations.is_empty() || !diff.metadata.is_empty() {
            self.host_actions.push(HostAction::ConfirmDiscardRehearsal);
            return Ok(());
        }
        self.discard_rehearsal(state)
    }
    pub fn toggle_rehearsal(&mut self, state: &mut UiState) -> AppResult<()> {
        if self.is_rehearsing() {
            self.request_discard_rehearsal(state)
        } else {
            self.begin_rehearsal(state)
        }
    }
    pub(super) fn invalidate_app_target(&mut self, state: &mut UiState) {
        self.app_catalog_cancel.cancel();
        self.app_catalog_cancel = CancellationToken::new();
        self.app_catalog_generation += 1;
        self.app_catalog_cache = None;
        self.reset_app_scan(state, LoadState::Idle);
        self.app_icon_cancel.cancel();
        self.app_icon_generation += 1;
        self.extracted_icon_ids.clear();
        self.index_cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self.index_generation += 1;
        self.index_db = None;
        self.index_in_flight = false;
        self.index_manual_in_flight = false;
        state.app_filter = Default::default();
    }
    fn invalidate_backend_jobs(&mut self, state: &mut UiState) {
        self.invalidate_result_targets(state);
        #[cfg(windows)]
        if let Some(job) = self.remote_connect.take() {
            job.cancel.cancel();
        }
        self.navigation_generation += 1;
        self.navigation_selection = None;
        self.tree_requests.clear();
        self.search_cancel.cancel();
        self.search_cancel = CancellationToken::new();
        self.search_generation += 1;
        state.search_state = LoadState::Idle;
        self.invalidate_app_target(state);
        self.cancel_all_tools(state);
        state.text_focus = None;
        state.keyboard_focus = None;
        state.return_focus = None;
        state.inspector_draft = None;
        state.selected_value = None;
        state.checked_values.clear();
        state.drafts.clear();
    }

    pub fn begin_rehearsal(&mut self, state: &mut UiState) -> AppResult<()> {
        if self.has_unsaved_navigation(state) {
            return Err(AppError::Operation(
                "请先保存或放弃当前编辑，再切换目标。".into(),
            ));
        }
        if self.overlay.is_some() {
            return Err(AppError::Operation("Already rehearsing".into()));
        }
        self.check_switch()?;
        RegPath::parse(state.path())?;
        if state.pro_mode {
            return Err(AppError::Operation(
                "Leave Native NT / ExpertMode before starting a rehearsal".into(),
            ));
        }
        let base = self.router.current()?;
        let overlay = Arc::new(regis_backend::OverlayBackend::new(
            self.router.live().clone(),
        ));
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(std::io::Error::other)?
            .as_nanos();
        let rehearsal = WriteSession::open(
            self.router.as_ref(),
            self.backend.sid.clone(),
            &self.directory.join(format!("rehearsal-{nonce}")),
        )?;
        self.mcp_config.read_only = true;
        self.mcp_config.enabled = false;
        self.replace_policy(state)?;
        self.invalidate_backend_jobs(state);
        self.router.set_rehearsal(Some(overlay.clone()))?;
        Arc::make_mut(&mut self.backend).raw = overlay.clone();
        self.base_writes = Some(std::mem::replace(&mut self.writes, rehearsal));
        self.base = Some(base);
        self.overlay = Some(overlay);
        self.writes.pipeline.set_read_only(true);
        state.read_only_lock = true;
        state.rehearsing = true;
        state.info_bar = Some(InfoBar {
            kind: InfoKind::Warning,
            message: if self
                .base_writes
                .as_ref()
                .is_some_and(|live| live.pipeline.is_read_only())
            {
                "演练模式：真实库只读，不能提交。若需提交，请在演练前明确解锁真实库。".into()
            } else {
                "演练模式：更改尚未提交。新键的继承权限须待创建后确认。".into()
            },
            action: None,
        });
        self.refresh(state)
    }
    pub fn rehearsal_diff(&self) -> AppResult<regis_backend::overlay::OverlayDiff> {
        Ok(self
            .overlay
            .as_ref()
            .ok_or_else(|| AppError::Operation("Not rehearsing".into()))?
            .diff()?)
    }
    pub fn discard_rehearsal(&mut self, state: &mut UiState) -> AppResult<()> {
        if self.recorder.is_some() {
            self.toggle_record(state)?;
        }
        if self.writes.pipeline.journal().pending().is_some() {
            return Err(RegError::RecoveryRequired.into());
        }
        let overlay = self
            .overlay
            .as_ref()
            .ok_or_else(|| AppError::Operation("Not rehearsing".into()))?;
        overlay.discard()?;
        self.invalidate_backend_jobs(state);
        let base = self
            .base
            .take()
            .ok_or_else(|| AppError::Operation("Missing rehearsal base backend".into()))?;
        self.router.set_rehearsal(None)?;
        Arc::make_mut(&mut self.backend).raw = base;
        self.overlay = None;
        state.rehearsing = false;
        state.info_bar = None;
        self.cancel_confirmation(state);
        if let Some(live) = self.base_writes.take() {
            self.writes = live;
        }
        self.sync_mode_lock(state)?;
        self.refresh(state)
    }
    pub fn commit_rehearsal(&mut self, state: &mut UiState, confirmed: bool) -> AppResult<()> {
        self.commit_rehearsal_with_loss(state, confirmed, false)
    }
    pub(super) fn commit_rehearsal_with_loss(
        &mut self,
        state: &mut UiState,
        confirmed: bool,
        allow_loss: bool,
    ) -> AppResult<()> {
        if !confirmed {
            return Err(RegError::ConfirmationRequired("Review the rehearsal diff".into()).into());
        }
        let overlay = self
            .overlay
            .as_ref()
            .ok_or_else(|| AppError::Operation("Not rehearsing".into()))?;
        let base = self
            .base
            .as_ref()
            .ok_or_else(|| AppError::Operation("Missing rehearsal base backend".into()))?
            .clone();
        let Some(mut live) = self.base_writes.take() else {
            return Err(AppError::Operation("Missing live write session".into()));
        };
        if live.pipeline.is_read_only() || self.requires_read_only() {
            self.base_writes = Some(live);
            return Err(AppError::Operation("真实库只读，演练更改已保留。须在演练前明确解锁真实库才能提交；演练内的解锁只对模拟库有效。".into()));
        }
        let expert = live.expert;
        let result = overlay.commit(&mut live.pipeline, |op| {
            Ok(crate::journal::confirmed(
                op,
                CallerKind::Gui,
                expert,
                allow_loss,
            ))
        });
        if let Err(error) = result {
            self.base_writes = Some(live);
            return Err(error.into());
        }
        self.router.set_rehearsal(None)?;
        self.writes = live;
        self.overlay = None;
        state.rehearsing = false;
        state.info_bar = None;
        self.base = None;
        self.writes.redo.clear();
        Arc::make_mut(&mut self.backend).raw = base;
        self.invalidate_backend_jobs(state);
        self.sync_mode_lock(state)?;
        self.refresh(state)
    }
    fn sync_mode_lock(&mut self, state: &mut UiState) -> AppResult<()> {
        if self.requires_read_only() {
            self.writes.pipeline.set_read_only(true);
        }
        state.read_only_lock = self.writes.pipeline.is_read_only();
        self.mcp_config.read_only = state.read_only_lock;
        self.mcp_config.enabled = false;
        self.replace_policy(state)
    }

    fn check_switch(&self) -> AppResult<()> {
        if self.writes.pipeline.journal().pending().is_some() {
            return Err(RegError::RecoveryRequired.into());
        }
        if self.confirmation.is_some() || self.recorder.is_some() {
            return Err(AppError::Operation(
                "Finish the confirmation or recording before switching backends".into(),
            ));
        }
        if self.overlay.is_some() {
            return Err(AppError::Operation(
                "Commit or discard the rehearsal before switching backends".into(),
            ));
        }
        Ok(())
    }
    pub fn is_rehearsing(&self) -> bool {
        self.overlay.is_some()
    }
    pub(super) fn navigate_target(&mut self, state: &mut UiState, text: &str) -> AppResult<()> {
        #[cfg(windows)]
        if let Some(remote) = text.strip_prefix(r"\\") {
            let (machine, path) = remote
                .split_once('\\')
                .ok_or_else(|| RegError::InvalidPath(text.into()))?;
            return self.start_remote_connect(state, machine, None, RegPath::parse(path)?);
        }
        self.navigate(state, RegPath::parse(text)?, true)
    }
    #[cfg(windows)]
    pub fn connect_remote(
        &mut self,
        state: &mut UiState,
        machine: &str,
        expected_guid: Option<&str>,
    ) -> AppResult<()> {
        self.start_remote_connect(state, machine, expected_guid, RegPath::root(Hive::Hklm))
    }

    #[cfg(windows)]
    fn check_remote_switch(&self, state: &UiState, machine: &str) -> AppResult<Option<String>> {
        if state.pro_mode
            || self.overlay.is_some()
            || self.has_unsaved_navigation(state)
            || self.confirmation.is_some()
            || self.recorder.is_some()
        {
            return Err(AppError::Operation(
                "请先结束演练、录制或确认，保存当前编辑并退出 Native NT 后再连接。".into(),
            ));
        }
        if let Some((pending, guid)) = self.pending_remote_target() {
            if !pending.eq_ignore_ascii_case(machine) {
                return Err(RegError::RecoveryRequired.into());
            }
            return Ok(Some(guid));
        }
        self.check_switch()?;
        Ok(None)
    }

    #[cfg(windows)]
    fn start_remote_connect(
        &mut self,
        state: &mut UiState,
        machine: &str,
        expected_guid: Option<&str>,
        path: RegPath,
    ) -> AppResult<()> {
        let recovery = self.check_remote_switch(state, machine)?;
        if !matches!(path.hive(), Hive::Hklm | Hive::Hku) {
            return Err(AppError::Operation(
                "请使用远端 HKLM 或 HKU 下已加载用户的显式 SID 路径。".into(),
            ));
        }
        let machine = machine.trim().to_owned();
        let expected = remote_identity::expected(
            &self.directory,
            &machine,
            recovery.as_deref(),
            expected_guid,
        )?;
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        let name = machine.clone();
        let (tx, receiver) = mpsc::channel();
        let wake = self.wake.clone();
        std::thread::Builder::new()
            .name("regis-remote-connect".into())
            .spawn(move || {
                let result =
                    regis_backend::RemoteBackend::connect(&name, expected.as_deref(), token)
                        .map(Arc::new)
                        .map_err(AppError::from);
                if tx.send(result).is_ok() {
                    let _ = wake.wake();
                }
            })?;
        if let Some(old) = self.remote_connect.replace(PendingRemote {
            machine,
            path,
            generation: self.navigation_generation,
            cancel,
            receiver,
        }) {
            old.cancel.cancel();
        }
        self.toast(state, "正在连接远程注册表，当前目标尚未切换。".into(), true);
        Ok(())
    }

    #[cfg(windows)]
    pub(super) fn poll_remote_connect(&mut self, state: &mut UiState) -> bool {
        let Some(job) = self.remote_connect.as_ref() else {
            return false;
        };
        let response = match job.receiver.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(AppError::Operation("远程连接工作线程已退出".into()))
            }
            Ok(result) => result,
        };
        let job = self.remote_connect.take().expect("checked pending remote");
        if job.generation != self.navigation_generation {
            job.cancel.cancel();
            return true;
        }
        if let Err(error) =
            response.and_then(|remote| self.finish_remote_connect(state, job, remote))
        {
            self.report_error(state, &error);
        }
        true
    }

    #[cfg(windows)]
    fn finish_remote_connect(
        &mut self,
        state: &mut UiState,
        job: PendingRemote,
        remote: Arc<regis_backend::RemoteBackend>,
    ) -> AppResult<()> {
        let machine = job.machine;
        let recovery = self.check_remote_switch(state, &machine)?;
        remote_identity::remember(
            &self.directory,
            &machine,
            remote.machine_guid(),
            recovery.as_deref(),
        )?;
        self.mcp_config.enabled = false;
        self.mcp_config.read_only = true;
        self.mcp_config.runtime.remote_registry = true;
        self.replace_policy(state)?;
        self.router.replace(remote.clone())?;
        self.invalidate_backend_jobs(state);
        state.info_bar = Some(InfoBar {
            kind: InfoKind::Warning,
            message: format!(
                "远程：\\\\{machine} · MachineGuid {} · 已锁定。仅浏览 HKLM，或使用 HKU\\远端用户 SID。",
                remote.machine_guid()
            ),
            action: None,
        });
        let reader = Arc::make_mut(&mut self.backend);
        reader.raw = remote.clone();
        reader.remote = Some((machine, remote.machine_guid().into()));
        self.remote = Some(remote);
        self.writes.pipeline.set_read_only(true);
        state.read_only_lock = true;
        self.reset_remote_navigation(state);
        if recovery.is_some() {
            self.host_actions.push(HostAction::Recovery);
            return Ok(());
        }
        self.navigate(state, job.path, true)
    }
    #[cfg(windows)]
    pub fn set_remote_read_only(&self, locked: bool) -> AppResult<()> {
        self.remote
            .as_ref()
            .ok_or_else(|| AppError::Operation("No remote connection".into()))?
            .set_read_only(locked)?;
        Ok(())
    }
    pub(super) fn set_privilege(
        &mut self,
        state: &mut UiState,
        level: PrivilegeLevel,
    ) -> AppResult<()> {
        if self.has_unsaved_navigation(state) {
            return Err(AppError::Operation(
                "请先保存或放弃当前编辑，再切换目标。".into(),
            ));
        }
        self.check_switch()?;
        #[cfg(windows)]
        if self.remote.is_some() {
            return Err(AppError::Operation(
                "请先切换回本地注册表，再调整进程权限".into(),
            ));
        }
        if state.privilege_level == level {
            self.toast(
                state,
                format!("当前已处于{}权限", privilege_label(level)),
                false,
            );
            return Ok(());
        }
        match level {
            PrivilegeLevel::Admin => self.host_actions.push(HostAction::Elevate),
            PrivilegeLevel::Standard => {
                return Err(AppError::Operation(
                    "请关闭 Regis 后以标准用户身份重新启动以降低权限".into(),
                ));
            }
        }
        Ok(())
    }
    // Entering Native NT ends the current service generation. Leaving it
    // restores Win32 browsing, never a previously active service or opt-in.
    pub(crate) fn sync_expert_boundary(&mut self, state: &mut UiState) -> AppResult<()> {
        self.mcp_config.runtime.backend_mode = if state.pro_mode {
            BackendMode::NativeNt
        } else {
            BackendMode::Win32
        };
        self.mcp_config.enabled = false;
        self.mcp_config.admin_opt_in = false;
        self.replace_policy(state)
    }

    pub(super) fn toggle_pro(&mut self, state: &mut UiState) -> AppResult<()> {
        self.check_switch()?;
        if self.has_unsaved_navigation(state) {
            return Err(AppError::Operation(
                "请先保存或放弃当前编辑，再切换目标。".into(),
            ));
        }
        #[cfg(windows)]
        if self.remote.is_some() {
            return Err(AppError::Operation("Native NT is a local-only view".into()));
        }
        let leave_native = state.pro_mode && RegPath::parse(state.path())?.hive() == Hive::NativeNt;
        if state.pro_mode {
            self.native = None;
            state.tree_nodes.retain(|n| !n.pro_only);
            state.pro_mode = false;
            self.writes.expert = ExpertMode::Disabled;
        } else {
            #[cfg(windows)]
            {
                let native =
                    Arc::new(regis_backend::NativeNtBackend::new()?.with_view(self.backend.view));
                let mut reader = DisplayReader::new(native.clone(), self.backend.sid.clone());
                reader.view = self.backend.view;
                reader.native = Some(native);
                let root = RegPath::root(Hive::NativeNt);
                let meta = reader.get_key_meta(&root)?;
                let mut node = TreeNode::new(root.to_string(), 0, meta.subkey_count as usize);
                node.pro_only = true;
                state.tree_nodes.push(node);
                self.native = Some(Arc::new(reader));
                state.pro_mode = true;
                self.writes.expert = ExpertMode::Enabled;
            }
            #[cfg(not(windows))]
            return Err(AppError::Operation("Native NT requires Windows".into()));
        }
        self.invalidate_backend_jobs(state);
        self.sync_expert_boundary(state)?;
        if leave_native {
            self.navigate(state, RegPath::parse(r"HKCU\Software")?, true)?;
        }
        Ok(())
    }
    pub(super) fn toggle_watch(&mut self, state: &mut UiState, path: RegPath) -> AppResult<()> {
        if !self.windows_watch
            || self.backend.remote.is_some()
            || self.overlay.is_some()
            || !matches!(
                path.hive(),
                Hive::Hklm | Hive::Hkcu | Hive::Hku | Hive::Hkcr | Hive::Hkcc
            )
        {
            return Err(AppError::Operation(
                "Watcher requires the live local backend".into(),
            ));
        }
        #[cfg(windows)]
        {
            let canonical = self.backend.resolve(&path)?;
            self.watch_generation = self.watch_generation.wrapping_add(1);
            let generation = self.watch_generation;
            if let Some((old, watcher)) = self.watcher.take() {
                watcher.stop()?;
                if old == canonical {
                    return Ok(());
                }
            }
            let (tx, rx) = mpsc::channel();
            let watcher = regis_backend::KeyWatcher::start(canonical.clone(), tx)?;
            self.spawn(move |sender| {
                for event in rx {
                    background::deliver(&sender, BackgroundEvent::Watch(event, generation, false));
                }
            })?;
            self.watcher = Some((canonical, watcher));
            state.dock_open = true;
            state.dock_tab = DockTab::Watch;
            Ok(())
        }
        #[cfg(not(windows))]
        {
            let _ = (state, path);
            Err(AppError::Operation("Watcher requires Windows".into()))
        }
    }
}

fn privilege_label(level: PrivilegeLevel) -> &'static str {
    match level {
        PrivilegeLevel::Standard => "标准用户",
        PrivilegeLevel::Admin => "管理员",
    }
}
