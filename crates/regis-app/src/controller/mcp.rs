use super::*;
use regis_mcp::{ApprovalPolicy, ItemDecision, ItemStatus};

impl AppController<'_> {
    pub(super) fn start_http(&mut self, state: &mut UiState) -> AppResult<()> {
        self.mcp_config.ensure_active()?;
        let service = HttpService::start(self.mcp_server.clone())?;
        state.mcp_port = service.address.port();
        state.mcp_connected = true;
        self.http = Some(service);
        Ok(())
    }
    pub(super) fn sync_mcp_settings(&self, state: &mut UiState) -> AppResult<()> {
        state.mcp_tools = regis_mcp::tools::TOOL_NAMES
            .into_iter()
            .map(|n| (n.into(), self.mcp_config.tools.is_enabled(n)))
            .collect();
        state.mcp_policy = match self.mcp_config.policy {
            ApprovalPolicy::ReadOnly => McpPolicy::ReadOnly,
            ApprovalPolicy::HumanInTheLoop => McpPolicy::HumanInTheLoop,
            ApprovalPolicy::AllowlistAutoApprove => McpPolicy::SafePaths,
        };
        let config =
            regis_mcp::client_configs(&std::env::current_exe()?.with_file_name("regis.com"))?;
        state.mcp_config = serde_json::to_string_pretty(&config.claude_code_json)?;
        let boundary = self.mcp_config.boundary_state();
        state.mcp_enabled = boundary.enabled;
        state.mcp_connected = self.http.as_ref().is_some_and(|http| !http.is_finished());
        state.mcp_allowlist_ready = self.has_allowlist();
        if boundary.admin_mcp_active {
            state.info_bar = Some(InfoBar {
                kind: InfoKind::Warning,
                message: "Administrator MCP is active. Approved operations run with the administrator token.".into(),
                action: Some(("Disable MCP".into(), UiCommand::ToggleMcp)),
            });
        }
        if !boundary.admin_mcp_active
            && state
                .info_bar
                .as_ref()
                .is_some_and(|bar| bar.message.starts_with("Administrator MCP is active."))
        {
            state.info_bar = None;
        }
        state.mcp_error = if boundary.admin_mcp_active {
            Some("WARNING: MCP is running with administrator privileges".into())
        } else {
            boundary
                .disabled_reason
                .map(|reason| format!("MCP disabled: {reason:?}"))
        };
        Ok(())
    }
    pub(super) fn replace_policy(&mut self, state: &mut UiState) -> AppResult<()> {
        // Check the audit sink before exposing this policy to HTTP or the stdio pipe.
        let mut audit_error = None;
        if self.mcp_config.boundary_state().enabled
            && let Err(error) = self.mcp_server.tools().audit().ensure_open()
        {
            self.mcp_config.enabled = false;
            audit_error = Some(format!("MCP 审计日志不可用，服务已停用：{error}"));
        }
        self.mcp_server
            .tools()
            .policy()
            .replace(self.mcp_config.clone())?;
        if !self.mcp_config.boundary_state().enabled {
            if let Some(mut http) = self.http.take() {
                http.stop()?;
            }
            state.mcp_connected = false;
        }
        self.sync_mcp_settings(state)?;
        if let Some(message) = audit_error {
            state.mcp_error = Some(message.clone());
            return Err(AppError::Operation(message));
        }
        Ok(())
    }
    fn has_allowlist(&self) -> bool {
        self.mcp_config.allowlist.iter().any(|entry| {
            !entry.added_by.trim().is_empty() && entry.expires_at > std::time::SystemTime::now()
        })
    }

    pub(super) fn toggle_mcp(&mut self, state: &mut UiState) -> AppResult<()> {
        if self.journal_unavailable {
            return Err(AppError::Operation(
                "撤销日志不可用，无法启动 MCP。请检查日志后重启。".into(),
            ));
        }
        let marker = self.directory.join("mcp-disabled");
        if self.mcp_config.boundary_state().enabled {
            self.mcp_config.enabled = false;
            self.mcp_config.admin_opt_in = false;
            self.replace_policy(state)?;
            if let Err(error) = std::fs::File::options()
                .write(true)
                .create_new(true)
                .open(&marker)
                && error.kind() != std::io::ErrorKind::AlreadyExists
            {
                return Err(AppError::Operation(format!(
                    "本次已停用，无法保存停用设置：{error}"
                )));
            }
            return Ok(());
        } else {
            // A new listener generation must not auto-approve a stale proposal
            // from a stopped session, even if its previous allowlist still matches.
            for proposal in self.approval_hub.proposals()? {
                self.approval_hub.reject(proposal.id)?;
            }
            self.mcp_config.enabled = true;
            if state.privilege_level == PrivilegeLevel::Admin {
                self.mcp_config.admin_opt_in = true;
            }
            self.replace_policy(state)?;
            if let Err(error) = self.start_http(state) {
                self.mcp_config.enabled = false;
                self.mcp_config.admin_opt_in = false;
                self.replace_policy(state)?;
                state.mcp_error = Some(format!("MCP 启动失败，服务已停用：{error}"));
                return Err(error);
            }
            if let Err(error) = std::fs::remove_file(&marker)
                && error.kind() != std::io::ErrorKind::NotFound
            {
                self.mcp_config.enabled = false;
                self.mcp_config.admin_opt_in = false;
                self.replace_policy(state)?;
                return Err(AppError::Operation(format!(
                    "无法保存启用设置，已停用：{error}"
                )));
            }
        }
        self.replace_policy(state)
    }
    pub(super) fn set_mcp_policy(
        &mut self,
        state: &mut UiState,
        policy: McpPolicy,
    ) -> AppResult<()> {
        self.mcp_config.policy = match policy {
            McpPolicy::ReadOnly => ApprovalPolicy::ReadOnly,
            McpPolicy::HumanInTheLoop => ApprovalPolicy::HumanInTheLoop,
            McpPolicy::SafePaths if self.has_allowlist() => ApprovalPolicy::AllowlistAutoApprove,
            McpPolicy::SafePaths => {
                return Err(AppError::Operation(
                    "没有有效的人工白名单，不能开启自动审批。".into(),
                ));
            }
        };
        self.replace_policy(state)
    }
    pub(super) fn toggle_mcp_tool(&mut self, state: &mut UiState, name: &str) -> AppResult<()> {
        let t = &mut self.mcp_config.tools;
        let value = match name {
            "reg_list_keys" => &mut t.reg_list_keys,
            "reg_list_values" => &mut t.reg_list_values,
            "reg_read_value" => &mut t.reg_read_value,
            "reg_get_key_meta" => &mut t.reg_get_key_meta,
            "reg_search" => &mut t.reg_search,
            "reg_snapshot" => &mut t.reg_snapshot,
            "reg_diff" => &mut t.reg_diff,
            "reg_explain_key" => &mut t.reg_explain_key,
            "reg_export_patch" => &mut t.reg_export_patch,
            "reg_propose_changes" => &mut t.reg_propose_changes,
            "reg_write_value" => &mut t.reg_write_value,
            "reg_delete" => &mut t.reg_delete,
            _ => return Err(AppError::Operation(format!("Unknown tool: {name}"))),
        };
        *value = !*value;
        self.replace_policy(state)
    }
    pub(super) fn decide_mcp(
        &mut self,
        state: &mut UiState,
        id: u64,
        approve: bool,
    ) -> AppResult<()> {
        let &(proposal, index) = self
            .approval_ids
            .get(&id)
            .ok_or_else(|| AppError::Operation("Approval expired".into()))?;
        let prior = self
            .writes
            .pipeline
            .history()
            .records()
            .next_back()
            .map(|r| r.id);
        let result = self.approval_hub.approve(
            proposal,
            &self.backend.sid,
            &[ItemDecision {
                index,
                selected: approve,
                i_have_confirmed: state.approval_verified.contains(&id),
            }],
            &mut self.writes.pipeline,
        );
        let committed = prior
            != self
                .writes
                .pipeline
                .history()
                .records()
                .next_back()
                .map(|r| r.id);
        if committed {
            self.sync_mcp_commit(state);
        }
        if let Err(error @ regis_mcp::McpError::CommittedAuditFailure { .. }) = &result {
            self.pause_audit_failure(state, error);
        }
        if let Some(item) = state.pending_approvals.iter_mut().find(|a| a.id == id) {
            item.submitting = false;
            item.error = result.as_ref().err().map(ToString::to_string);
        }
        if committed || result.is_ok() {
            let update = self.poll_mcp(state);
            result?;
            update?;
        } else {
            result?;
        }
        Ok(())
    }
    fn sync_mcp_commit(&mut self, state: &mut UiState) {
        self.writes.redo.clear();
        self.sync_history(state);
        self.refresh_after_write(state);
        if let Err(error) = self.observe_recording() {
            self.report_error(state, &format!("已提交，录制未能同步：{error}"));
        }
    }

    fn pause_audit_failure(&mut self, state: &mut UiState, error: &regis_mcp::McpError) {
        self.mcp_config.enabled = false;
        self.mcp_config.admin_opt_in = false;
        if let Err(stop) = self.replace_policy(state) {
            self.report_error(state, &stop);
        }
        state.mcp_error = Some(format!(
            "变更已提交，后续审计失败，已暂停 MCP。请核对历史，不要重复提交：{error}"
        ));
    }

    pub(super) fn poll_mcp(&mut self, state: &mut UiState) -> AppResult<bool> {
        let seen = state.audit_logs.first().map_or(0, |log| log.id);
        let recent = self.mcp_server.tools().audit().recent_since(seen)?;
        let mut updated = !recent.is_empty();
        for (id, event) in recent {
            let source: String = event
                .client
                .chars()
                .filter(|c| !c.is_control())
                .take(120)
                .collect();
            state.audit_logs.insert(
                0,
                LogEntry {
                    id,
                    time: format!(
                        "Unix {} s",
                        event
                            .timestamp
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_secs()
                    ),
                    source,
                    target: event.paths.first().map(ResultTarget::key),
                    operation: event.action,
                    path: event
                        .paths
                        .first()
                        .map(ToString::to_string)
                        .unwrap_or_default(),
                    detail: format!(
                        "提案 {:?} · 条目 {:?} · 管理员 {}",
                        event.proposal_id, event.item, event.admin_mcp_active
                    ),
                    status: format!("{:?}", event.status),
                },
            );
        }
        state.audit_logs.truncate(100);
        let allowlist = self.has_allowlist();
        updated |= state.mcp_allowlist_ready != allowlist;
        state.mcp_allowlist_ready = allowlist;
        let mut proposals = self.approval_hub.proposals()?;
        for proposal in &proposals {
            if proposal
                .items
                .iter()
                .all(|item| item.status != ItemStatus::Pending)
            {
                self.approval_hub.dismiss(proposal.id)?;
            }
        }
        proposals.retain(|proposal| {
            proposal
                .items
                .iter()
                .any(|item| item.status == ItemStatus::Pending)
        });
        let prior = self
            .writes
            .pipeline
            .history()
            .records()
            .next_back()
            .map(|r| r.id);
        let mut attempted = false;
        if self.mcp_config.boundary_state().enabled
            && !self.writes.pipeline.is_read_only()
            && self.writes.pipeline.journal().pending().is_none()
        {
            for proposal in &proposals {
                if proposal
                    .items
                    .iter()
                    .any(|item| item.status == ItemStatus::Pending && item.auto_eligible)
                {
                    attempted = true;
                    if let Err(error) = self
                        .approval_hub
                        .apply_auto_approved(proposal.id, &mut self.writes.pipeline)
                    {
                        self.report_error(state, &error);
                        if matches!(error, regis_mcp::McpError::CommittedAuditFailure { .. }) {
                            self.pause_audit_failure(state, &error);
                            break;
                        }
                    }
                }
            }
        }
        let applied = prior
            != self
                .writes
                .pipeline
                .history()
                .records()
                .next_back()
                .map(|r| r.id);
        if applied {
            self.sync_mcp_commit(state);
        }
        if attempted {
            proposals = self.approval_hub.proposals()?;
        }
        self.approval_deadlines.retain(|id, _| {
            proposals
                .iter()
                .any(|p| p.id == *id && p.items.iter().any(|i| i.status == ItemStatus::Pending))
        });
        for proposal in &proposals {
            if proposal
                .items
                .iter()
                .any(|i| i.status == ItemStatus::Pending)
            {
                let remaining = proposal
                    .expires_at
                    .duration_since(std::time::SystemTime::now())
                    .unwrap_or_default();
                self.approval_deadlines
                    .entry(proposal.id)
                    .or_insert_with(|| {
                        std::time::Instant::now()
                            + remaining.min(regis_mcp::approval::APPROVAL_TIMEOUT)
                    });
            }
        }
        self.expiry
            .schedule(self.approval_deadlines.values().copied().min())?;
        let mut pending = vec![];
        for proposal in proposals {
            for item in proposal
                .items
                .into_iter()
                .filter(|i| i.status == ItemStatus::Pending)
            {
                let pair = (proposal.id, item.index);
                let id = match self.approval_ids.iter().find(|(_, p)| **p == pair) {
                    Some((&id, _)) => id,
                    None => {
                        let id = self.id();
                        self.approval_ids.insert(id, pair);
                        id
                    }
                };
                let (name, reg_type) = match &item.operation {
                    WriteOperation::SetValue { value, .. } => (
                        regis_core::path::escape_utf16(&value.name),
                        value.data.reg_type(),
                    ),
                    WriteOperation::DeleteValue { name, .. } => {
                        (regis_core::path::escape_utf16(name), RegType::None)
                    }
                    _ => ("(key)".into(), RegType::None),
                };
                state.approval_reasons.insert(
                    id,
                    format!(
                        "{} · {:?} · {}",
                        proposal
                            .client
                            .chars()
                            .filter(|c| !c.is_control())
                            .take(80)
                            .collect::<String>(),
                        item.risk.tier,
                        item.confirmation_label.unwrap_or("请核对目标与数据")
                    ),
                );
                pending.push(Approval {
                    id,
                    operation: if matches!(
                        item.operation,
                        WriteOperation::DeleteKey { .. } | WriteOperation::DeleteValue { .. }
                    ) {
                        ApprovalOperation::Delete
                    } else {
                        ApprovalOperation::Write
                    },
                    path: item.operation.paths()[0].to_string(),
                    name,
                    reg_type,
                    before: Some(serde_json::to_string(&item.before)?),
                    after: Some(serde_json::to_string(&item.operation)?),
                    submitting: false,
                    error: state
                        .pending_approvals
                        .iter()
                        .find(|old| old.id == id)
                        .and_then(|old| old.error.clone()),
                });
            }
        }
        let mut changed = pending != state.pending_approvals;
        self.approval_ids
            .retain(|id, _| pending.iter().any(|item| item.id == *id));
        state
            .approval_reasons
            .retain(|id, _| self.approval_ids.contains_key(id));
        state
            .approval_verified
            .retain(|id| self.approval_ids.contains_key(id));
        state.pending_approvals = pending;
        if self.mcp_config.boundary_state().admin_mcp_active {
            const WARNING: &str = "Administrator MCP is active. Approved operations run with the administrator token.";
            const ERROR: &str = "WARNING: MCP is running with administrator privileges";
            changed |= state
                .info_bar
                .as_ref()
                .is_none_or(|bar| bar.message != WARNING)
                || state.mcp_error.as_deref() != Some(ERROR);
            state.info_bar = Some(InfoBar {
                kind: InfoKind::Warning,
                message: WARNING.into(),
                action: Some(("Disable MCP".into(), UiCommand::ToggleMcp)),
            });
            state.mcp_error = Some(ERROR.into());
        }
        Ok(changed || applied || updated)
    }
    pub(super) fn send_mcp(&mut self, state: &mut UiState, prompt: &str) -> AppResult<()> {
        let request: serde_json::Value = serde_json::from_str(prompt)?;
        let name = request["tool"]
            .as_str()
            .ok_or_else(|| {
                AppError::Usage("MCP host expects tool and arguments, not an LLM prompt".into())
            })?
            .to_owned();
        let arguments = request["arguments"].clone();
        let tools = self.mcp_server.tools().clone();
        self.spawn(move |sender| {
            background::deliver(
                &sender,
                BackgroundEvent::Mcp(
                    tools
                        .execute("local host console", &name, arguments)
                        .map_err(Into::into),
                ),
            );
        })?;
        state.mcp_submitting = true;
        Ok(())
    }
}
