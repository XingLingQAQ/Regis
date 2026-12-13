mod commands;
mod native;

#[cfg(test)]
mod local_pipe_tests;

use commands::{HostEdit, edit_target};

use std::sync::{Arc, Mutex};

use regis_d2d::{
    DrawCtx, Size,
    ui::RegisView,
    window::{CursorKind, InputEvent, WindowHandler, run_window},
};

use crate::{
    AppError, AppResult,
    cli::GuiOptions,
    controller::{AppController, HostAction},
};

pub struct RegisAppHost<'a> {
    pub view: RegisView,
    pub controller: AppController<'a>,
    pipe: Option<crate::stdio::pipe::PipeService>,
    pipe_retry_after: Option<std::time::Instant>,
    connected: bool,
    audit_wake: Option<crate::platform::DirectoryWake>,
    activation: Option<crate::platform::Activation>,
    clipboard_sequence: u32,
    exit_error: Arc<Mutex<Option<String>>>,
}

impl<'a> RegisAppHost<'a> {
    pub fn new(controller: AppController<'a>, view: RegisView) -> Self {
        Self {
            controller,
            view,
            activation: None,
            clipboard_sequence: 0,
            pipe: None,
            pipe_retry_after: None,
            connected: false,
            audit_wake: None,
            exit_error: Arc::new(Mutex::new(None)),
        }
    }

    fn pump(&mut self, poll: bool) -> bool {
        let _timing = regis_d2d::diagnostics::span("host.pump");
        let mut changed = self.controller.pump_ui_commands(&mut self.view);
        if !poll && !changed {
            return false;
        }
        if poll {
            changed |= self
                .view
                .update_state_if(|state| self.controller.poll(state));
        }
        if self.connected {
            let boundary = self.controller.mcp_server().tools().boundary_state();
            match boundary {
                Ok(boundary)
                    if (!boundary.enabled
                        && (self.pipe.is_some()
                            || self.audit_wake.is_some()
                            || self.pipe_retry_after.is_some()))
                        || (boundary.enabled
                            && (self.pipe.is_none() || self.audit_wake.is_none())
                            && self
                                .pipe_retry_after
                                .is_none_or(|at| std::time::Instant::now() >= at)) =>
                {
                    self.pipe_retry_after = None;
                    if boundary.enabled && self.audit_wake.is_none() {
                        match crate::platform::DirectoryWake::start(
                            &self.controller.audit_directory(),
                            self.controller.wake.clone(),
                        ) {
                            Ok(wake) => self.audit_wake = Some(wake),
                            Err(error) => {
                                changed = true;
                                self.pipe_retry_after = Some(
                                    std::time::Instant::now() + std::time::Duration::from_secs(3),
                                );
                                self.controller.report_error(&mut self.view.state, &error);
                            }
                        }
                    } else if !boundary.enabled
                        && let Some(mut wake) = self.audit_wake.take()
                        && let Err(error) = wake.stop()
                    {
                        self.controller.report_error(&mut self.view.state, &error);
                    }
                    let result = if boundary.enabled && self.pipe.is_none() {
                        crate::stdio::pipe::PipeService::start(
                            self.controller.mcp_server(),
                            self.controller.wake.clone(),
                        )
                        .map(|pipe| self.pipe = Some(pipe))
                    } else if !boundary.enabled
                        && let Some(mut pipe) = self.pipe.take()
                    {
                        pipe.stop()
                    } else {
                        Ok(())
                    };
                    if let Err(error) = result {
                        changed = true;
                        if boundary.enabled {
                            self.pipe_retry_after =
                                Some(std::time::Instant::now() + std::time::Duration::from_secs(3));
                        }
                        self.controller.report_error(&mut self.view.state, &error);
                    }
                }
                Err(error) => self.controller.report_error(&mut self.view.state, &error),
                _ => {}
            }
        }
        if self
            .audit_wake
            .as_ref()
            .is_some_and(crate::platform::DirectoryWake::is_finished)
            && let Some(mut audit) = self.audit_wake.take()
        {
            self.pipe_retry_after =
                Some(std::time::Instant::now() + std::time::Duration::from_secs(3));
            if let Err(error) = audit.stop() {
                changed = true;
                self.controller.report_error(&mut self.view.state, &error);
            }
        }
        if self
            .pipe
            .as_ref()
            .is_some_and(crate::stdio::pipe::PipeService::is_finished)
            && let Some(mut pipe) = self.pipe.take()
        {
            self.pipe_retry_after =
                Some(std::time::Instant::now() + std::time::Duration::from_secs(3));
            if let Err(error) = pipe.stop() {
                self.controller.report_error(&mut self.view.state, &error);
            }
        }
        changed |= self.view.state.mcp_pipe_running != self.pipe.is_some();
        self.view.state.mcp_pipe_running = self.pipe.is_some();
        for action in self.controller.drain_host_actions() {
            if let Err(error) = self.handle_action(action) {
                self.controller.report_error(&mut self.view.state, &error);
            }
        }
        changed
    }

    fn handle_action(&mut self, action: HostAction) -> AppResult<()> {
        match action {
            HostAction::Copy(text) => {
                native::copy(&text)?;
                self.clipboard_sequence = native::clipboard_sequence();
                self.view.state.clipboard_hint = None;
            }
            HostAction::CopyMcpToken => {
                native::copy(self.controller.mcp_token_for_copy()?)?;
                self.clipboard_sequence = native::clipboard_sequence();
                self.view.state.clipboard_hint = None;
            }
            HostAction::Paste(focus) => {
                if let Some(text) = native::paste()? {
                    self.view.insert_text(focus, &text);
                }
            }
            HostAction::Save {
                suggested_name,
                contents,
            } => {
                if let Some(path) = native::save_path(&suggested_name)? {
                    std::fs::write(&path, contents)?;
                    self.controller
                        .report_error(&mut self.view.state, &format!("Saved {}", path.display()));
                }
            }
            HostAction::Import => {
                let selected = native::open_path().and_then(|path| {
                    path.map(|path| crate::reg_file::parse(&std::fs::read(path)?))
                        .transpose()
                });
                self.controller
                    .finish_import(&mut self.view.state, selected)?;
            }
            HostAction::ConfirmDiscardRehearsal => {
                if confirm_discard_rehearsal()? {
                    self.controller.discard_rehearsal(&mut self.view.state)?;
                }
            }
            HostAction::Recovery if self.controller.journal_unavailable() => {
                let contents = self.controller.validated_journal_copy()?;
                if let Some(path) = native::save_path("regis-verified-prefix.jsonl")? {
                    crate::journal::save_verified_copy(&path, &contents)?;
                    self.controller.report_error(
                        &mut self.view.state,
                        &"已另存验证通过的完整记录。原日志未修改，工作区仍为只读。",
                    );
                }
            }
            HostAction::Recovery => {
                let review = self.controller.review_pending_recovery()?;
                let preview = review.preview();
                if native::offer_recovery_backup(preview)? {
                    let Some(path) = native::save_path("regis-recovery.json")? else {
                        return Ok(());
                    };
                    crate::journal::save_verified_copy(
                        &path,
                        &self.controller.reviewed_backup(&review)?,
                    )?;
                }
                if review.requires_manual_review() {
                    let message = if let Some(mut proposal) =
                        self.controller.review_merge(&review)?
                    {
                        if native::draft_prompt(&proposal.offer())? == Some(true)
                            && proposal.review_choices(native::draft_prompt)?
                            && let Some(path) = native::save_path("regis-value-review-draft.json")?
                        {
                            proposal.save_json(&path)?;
                            "已另存合并草案，未应用。保留原始日志和只读状态；按 Ctrl+Shift+R 重新核对。"
                        } else {
                            "未保存草案。保留待恢复记录和只读状态；按 Ctrl+Shift+R 重新核对。"
                        }
                    } else {
                        "仅为权限完整、键结构一致且不超过 16 个冲突、4096 处值变化的记录提供草案。请核对三方备份，按 Ctrl+Shift+R 重查。未写入。"
                    };
                    self.controller.report_error(&mut self.view.state, &message);
                    return Ok(());
                }
                if let Some(choice) = native::recovery_choice(preview)? {
                    let pending = self
                        .controller
                        .writes
                        .pipeline
                        .journal()
                        .pending()
                        .ok_or_else(|| {
                            AppError::Operation("Pending recovery entry missing".into())
                        })?;
                    let lossy = pending.entry.large_subtree
                        || !pending.entry.loss_report.unreadable_subtrees.is_empty();
                    if !lossy || native::confirm_loss(preview)? {
                        let outcome = self.controller.recover_reviewed(&review, choice, lossy);
                        let sync = self.controller.sync_recovery(&mut self.view.state);
                        outcome?;
                        sync?;
                    }
                }
            }
            HostAction::SavePreimage { id } => {
                let destination = native::save_path(&format!("regis-preimage-{id}.json"));
                match destination {
                    Ok(path) => self.controller.finish_preimage_snapshot(
                        &mut self.view.state,
                        id,
                        path.as_deref(),
                    )?,
                    Err(error) => {
                        let _ = self.controller.finish_preimage_snapshot(
                            &mut self.view.state,
                            id,
                            None,
                        );
                        return Err(error);
                    }
                }
            }
            HostAction::ConfirmLoss { id, detail } => {
                if native::confirm_loss(&detail)? {
                    self.controller
                        .confirm_with_loss(&mut self.view.state, id, true)?;
                } else {
                    self.controller.cancel_confirmation(&mut self.view.state);
                }
            }
            HostAction::Elevate => {
                let state = &self.view.state;
                let tabs = self.controller.restart_tabs(state);
                let selected = state
                    .selected_value
                    .and_then(|index| state.current_values.get(index))
                    .map(|value| value.name());
                crate::platform::elevate(
                    &tabs,
                    state.active_tab,
                    selected,
                    self.controller.original_sid(),
                    self.controller.requires_read_only(),
                    self.controller.data_directory(),
                )?;
                native::close_window()?;
            }
            HostAction::RevealInExplorer { path, select } => {
                native::reveal_in_explorer(&path, select)?;
            }
            HostAction::Minimize => native::minimize_window(),
            HostAction::Maximize => native::maximize_window(),
            HostAction::Close => native::close_window()?,
        }
        Ok(())
    }

    fn poll_clipboard(&mut self) -> bool {
        if !native::is_foreground_process() {
            return false;
        }
        let sequence = native::clipboard_sequence();
        if sequence == self.clipboard_sequence {
            return false;
        }
        let preview = native::preview_clipboard();
        if preview.is_ok() {
            // A locked clipboard is not consumed. Retry the same sequence on the next activation.
            self.clipboard_sequence = sequence;
        }
        let had_hint = self.view.state.clipboard_hint.take().is_some();
        match preview {
            Ok(Some(text)) => {
                if let Ok(path) = regis_core::RegPath::parse(&text) {
                    self.view.state.clipboard_hint = Some(path.to_string());
                    return true;
                }
            }
            Ok(None) => {}
            Err(error) => {
                self.controller.report_error(&mut self.view.state, &error);
                return true;
            }
        }
        had_hint
    }

    fn handle_edit(&mut self, edit: HostEdit) -> AppResult<()> {
        if self.controller.writes.pipeline.is_read_only() {
            return Err(regis_core::RegError::ReadOnlyLocked.into());
        }
        self.view.state.context_menu = None;
        match edit {
            HostEdit::DeleteKey(path) => self
                .controller
                .delete_key(&mut self.view.state, regis_core::RegPath::parse(&path)?),
            HostEdit::RenameValue { path, name } => {
                self.view
                    .update_state(|state| state.open_rename_value(path, name));
                Ok(())
            }
        }
    }
}

impl WindowHandler for RegisAppHost<'_> {
    fn connected(&mut self, wake: regis_d2d::window::WindowWake) {
        self.controller.enable_background_navigation();
        let result = (|| {
            self.controller.wake.connect(move || {
                wake.wake()?;
                Ok(())
            })?;
            self.activation = Some(crate::platform::Activation::subscribe(
                self.controller.wake.clone(),
            )?);
            self.connected = true;
            Ok::<_, AppError>(())
        })();
        if let Err(error) = result {
            self.controller.report_error(&mut self.view.state, &error);
        }
    }
    fn on_frame(&mut self, frame: regis_d2d::anim::AnimFrame) -> bool {
        let mut changed = self.view.on_frame(frame);
        if self.connected
            && self
                .pipe_retry_after
                .is_some_and(|at| std::time::Instant::now() >= at)
        {
            changed |= self.pump(true);
        }
        changed
    }
    fn frame_request(&self, frame: regis_d2d::anim::AnimFrame) -> regis_d2d::anim::FrameRequest {
        let request = self.view.frame_request(frame);
        if self.connected
            && let Some(at) = self.pipe_retry_after
        {
            // Do not depend on another input event or a background job to retry.
            let remaining = at.saturating_duration_since(std::time::Instant::now());
            request.merge(regis_d2d::anim::FrameRequest::at(
                frame.elapsed.saturating_add(remaining),
            ))
        } else {
            request
        }
    }
    fn preferred_theme(&self) -> regis_d2d::theme::ThemeMode {
        self.view.preferred_theme()
    }
    fn theme_changed(
        &mut self,
        mode: regis_d2d::theme::ThemeMode,
        palette: regis_d2d::theme::ThemePalette,
    ) {
        self.view.theme_changed(mode, palette);
    }
    fn render_mode_changed(&mut self, mode: regis_d2d::RenderMode) {
        self.view.render_mode_changed(mode);
    }
    fn on_event(&mut self, event: InputEvent) -> bool {
        let _timing = regis_d2d::diagnostics::span("host.event");
        let closing = matches!(event, InputEvent::Close);
        if closing {
            self.connected = false;
            self.pipe_retry_after = None;
            self.view.state.mcp_pipe_running = false;
            // A transport error must not skip journal/recording shutdown.
            let mut errors = Vec::new();
            if let Some(mut pipe) = self.pipe.take()
                && let Err(error) = pipe.stop()
            {
                errors.push(error.to_string());
            }
            if let Some(mut audit) = self.audit_wake.take()
                && let Err(error) = audit.stop()
            {
                errors.push(error.to_string());
            }
            if let Err(error) = self.controller.shutdown() {
                errors.push(error.to_string());
            }
            if !errors.is_empty() {
                let message = errors.join("; ");
                eprintln!("Regis shutdown: {message}");
                *self.exit_error.lock().expect("exit error lock") = Some(message);
            }
            return false;
        }
        if matches!(event, InputEvent::KeyDown { .. }) {
            self.view.state.tooltip.hide();
        }
        let poll = matches!(event, InputEvent::Tick);
        if let InputEvent::KeyDown { key, modifiers, .. } = &event
            && modifiers.control
            && modifiers.shift
            && self.view.state.active_modal.is_none()
            && self.view.state.active_drawer.is_none()
            && self.view.state.context_menu.is_none()
        {
            let result = match *key {
                0x44 => Some(self.controller.toggle_rehearsal(&mut self.view.state)),
                0x0d if self.controller.is_rehearsing() => Some(
                    self.controller
                        .request_rehearsal_commit(&mut self.view.state),
                ),
                0x08 if self.controller.is_rehearsing() => Some(
                    self.controller
                        .request_discard_rehearsal(&mut self.view.state),
                ),
                0x52 => Some(self.handle_action(HostAction::Recovery)),
                _ => None,
            };
            if let Some(result) = result {
                if let Err(error) = result {
                    self.controller.report_error(&mut self.view.state, &error);
                }
                self.view.update_state(|_| {});
                if self.controller.is_rehearsing() {
                    self.view.state.info_bar = Some(regis_d2d::ui::InfoBar {
                        kind: regis_d2d::ui::InfoKind::Warning,
                        message: "演练模式：真实注册表保持不变。有变更时，退出演练需确认放弃。"
                            .into(),
                        action: None,
                    });
                } else if result_is_mode_shortcut(*key) {
                    self.view.state.info_bar = None;
                }
                return true;
            }
        }
        if let Some(edit) = edit_target(&self.view, &event) {
            if let Err(error) = self.handle_edit(edit) {
                self.controller.report_error(&mut self.view.state, &error);
            }
            return true;
        }
        let clipboard_changed = self
            .activation
            .as_ref()
            .is_some_and(|activation| activation.take())
            && self.poll_clipboard();
        let changed = self.view.on_event(event);
        let updated = self.pump(poll);
        !closing && (changed || updated || clipboard_changed)
    }

    fn paint(&mut self, ctx: &mut DrawCtx<'_>, size: Size) {
        let _timing = regis_d2d::diagnostics::span("host.paint");
        self.view.paint(ctx, size);
    }

    fn cursor(&self) -> CursorKind {
        self.view.cursor()
    }

    fn is_dragging(&self) -> bool {
        self.view.is_dragging()
    }

    fn accessibility_elements(&self) -> Vec<regis_d2d::accessibility::Element> {
        regis_d2d::accessibility::visible_controls(&self.view)
    }

    fn titlebar_interactive_rects(&self) -> Vec<regis_d2d::Rect> {
        self.view.titlebar_interactive_rects()
    }
}

fn confirm_discard_rehearsal() -> AppResult<bool> {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let prompt: Vec<u16> = "确定放弃本次演练中尚未提交的更改吗？选择“否”将继续演练。"
        .encode_utf16()
        .chain([0])
        .collect();
    let title: Vec<u16> = "Regis · 退出演练".encode_utf16().chain([0]).collect();
    // SAFETY: both NUL-terminated UTF-16 buffers outlive the synchronous call.
    let choice = unsafe {
        MessageBoxW(
            windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow(),
            prompt.as_ptr(),
            title.as_ptr(),
            MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING,
        )
    };
    Ok(choice == IDYES)
}

fn result_is_mode_shortcut(key: u32) -> bool {
    matches!(key, 0x44 | 0x0d | 0x08)
}

pub fn run(options: GuiOptions) -> AppResult<()> {
    if let Some(pid) = options.wait_pid {
        native::wait_for_process(pid)?;
    }
    let directory = match &options.data_directory {
        Some(path) => path.clone(),
        None => crate::platform::data_directory(&std::env::current_exe()?)?,
    };
    let backend = crate::platform::system_backend()?;
    let startup = crate::journal::StartupJournal::load(&directory, options.read_only);

    let current_sid = crate::platform::current_sid()?;
    let (effective_sid, _) =
        crate::controller::resolve_session_sid(&current_sid, options.original_sid.as_deref());
    let privilege = regis_backend::try_detect_privilege_level()?;
    let index_cache_path = super::journal::index_cache_path(&directory, &effective_sid);
    let (controller, state) = AppController::with_startup_journal(
        &backend,
        crate::controller::ControllerOptions {
            initial: options,
            privilege,
            windows_watch: true,
            start_http: true,
            sid: current_sid,
            directory,
            auto_index: index_cache_path.is_some(),
            auto_refresh_interval: index_cache_path
                .as_ref()
                .map(|_| std::time::Duration::from_secs(600)),
            index_cache_path,
            ..Default::default()
        },
        startup,
    )?;
    let host = RegisAppHost::new(controller, RegisView::new(state));
    let error = host.exit_error.clone();
    run_window(
        concat!("Regis v", env!("CARGO_PKG_VERSION")),
        1440.0,
        900.0,
        host,
    )?;
    if let Some(error) = error
        .lock()
        .map_err(|e| AppError::Operation(e.to_string()))?
        .take()
    {
        return Err(AppError::Operation(error));
    }
    Ok(())
}
