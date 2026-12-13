use std::{
    path::Path,
    sync::{RwLock, RwLockReadGuard},
    time::SystemTime,
};

use regis_core::{
    CanonicalPath, CanonicalRoot, RegView,
    model::{BackendMode, PrivilegeLevel},
    shield::{RiskAssessment, RiskTier, Shield},
    tx::WriteOperation,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::error::{McpError, McpResult, lock_error};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ApprovalPolicy {
    ReadOnly,
    #[default]
    HumanInTheLoop,
    AllowlistAutoApprove,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolConfig {
    pub reg_list_keys: bool,
    pub reg_list_values: bool,
    pub reg_read_value: bool,
    pub reg_get_key_meta: bool,
    pub reg_search: bool,
    pub reg_snapshot: bool,
    pub reg_diff: bool,
    pub reg_explain_key: bool,
    pub reg_export_patch: bool,
    pub reg_propose_changes: bool,
    pub reg_write_value: bool,
    pub reg_delete: bool,
}

impl Default for ToolConfig {
    fn default() -> Self {
        Self {
            reg_list_keys: true,
            reg_list_values: true,
            reg_read_value: true,
            reg_get_key_meta: true,
            reg_search: true,
            reg_snapshot: true,
            reg_diff: true,
            reg_explain_key: true,
            reg_export_patch: true,
            reg_propose_changes: false,
            reg_write_value: false,
            reg_delete: false,
        }
    }
}

impl ToolConfig {
    pub fn is_enabled(&self, name: &str) -> bool {
        match name {
            "reg_list_keys" => self.reg_list_keys,
            "reg_list_values" => self.reg_list_values,
            "reg_read_value" => self.reg_read_value,
            "reg_get_key_meta" => self.reg_get_key_meta,
            "reg_search" => self.reg_search,
            "reg_snapshot" => self.reg_snapshot,
            "reg_diff" => self.reg_diff,
            "reg_explain_key" => self.reg_explain_key,
            "reg_export_patch" => self.reg_export_patch,
            "reg_propose_changes" => self.reg_propose_changes,
            "reg_write_value" => self.reg_write_value,
            "reg_delete" => self.reg_delete,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuntimeContext {
    pub privilege: PrivilegeLevel,
    pub backend_mode: BackendMode,
    pub remote_registry: bool,
}

impl Default for RuntimeContext {
    fn default() -> Self {
        Self {
            privilege: PrivilegeLevel::Standard,
            backend_mode: BackendMode::Win32,
            remote_registry: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum DisabledReason {
    UserDisabled,
    AdminOptInRequired,
    RemoteRegistry,
    NativeNt,
    OfflineHive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct BoundaryState {
    pub enabled: bool,
    pub admin_mcp_active: bool,
    pub disabled_reason: Option<DisabledReason>,
}

/// Host-only configuration; deliberately not deserializable from MCP input.
#[derive(Debug, Clone)]
pub struct AllowlistEntry {
    pub path: CanonicalPath,
    pub added_by: String,
    pub expires_at: SystemTime,
}

impl AllowlistEntry {
    pub fn manually_added(
        path: CanonicalPath,
        added_by: String,
        expires_at: SystemTime,
    ) -> McpResult<Self> {
        path.validate()?;
        if added_by.trim().is_empty() || expires_at <= SystemTime::now() {
            return Err(McpError::InvalidParams(
                "allowlist needs a human identity and a future expiry".into(),
            ));
        }
        Ok(Self {
            path,
            added_by,
            expires_at,
        })
    }
}

#[derive(Debug, Clone)]
pub struct McpConfig {
    pub enabled: bool,
    pub admin_opt_in: bool,
    pub runtime: RuntimeContext,
    pub read_only: bool,
    pub policy: ApprovalPolicy,
    pub tools: ToolConfig,
    pub ai_unreadable: Vec<CanonicalPath>,
    pub write_blocked: Vec<CanonicalPath>,
    pub configuration_paths: Vec<CanonicalPath>,
    pub allowlist: Vec<AllowlistEntry>,
}

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            admin_opt_in: false,
            runtime: RuntimeContext::default(),
            read_only: true,
            policy: ApprovalPolicy::default(),
            tools: ToolConfig::default(),
            ai_unreadable: vec![],
            write_blocked: vec![],
            configuration_paths: vec![],
            allowlist: vec![],
        }
    }
}

impl McpConfig {
    pub fn boundary_state(&self) -> BoundaryState {
        let disabled_reason = match self.runtime {
            RuntimeContext {
                remote_registry: true,
                ..
            } => Some(DisabledReason::RemoteRegistry),
            RuntimeContext {
                backend_mode: BackendMode::NativeNt,
                ..
            } => Some(DisabledReason::NativeNt),
            RuntimeContext {
                backend_mode: BackendMode::OfflineHive,
                ..
            } => Some(DisabledReason::OfflineHive),
            _ if !self.enabled => Some(DisabledReason::UserDisabled),
            RuntimeContext {
                privilege: PrivilegeLevel::Admin,
                ..
            } if !self.admin_opt_in => Some(DisabledReason::AdminOptInRequired),
            _ => None,
        };
        BoundaryState {
            enabled: disabled_reason.is_none(),
            admin_mcp_active: disabled_reason.is_none()
                && self.runtime.privilege == PrivilegeLevel::Admin,
            disabled_reason,
        }
    }

    pub fn ensure_active(&self) -> McpResult<()> {
        let state = self.boundary_state();
        if !state.enabled {
            return Err(McpError::Denied(format!(
                "MCP disabled: {:?}",
                state.disabled_reason
            )));
        }
        Ok(())
    }

    pub fn check_read(&self, path: &CanonicalPath, subtree: bool) -> McpResult<()> {
        self.ensure_active()?;
        local_path(path)?;
        let builtin = ["SAM", "SECURITY"].map(|key| CanonicalPath {
            root: CanonicalRoot::Hklm,
            view: path.view,
            subkey: key.encode_utf16().collect(),
        });
        if builtin.iter().chain(&self.ai_unreadable).any(|blocked| {
            security_within(path, blocked) || subtree && security_within(blocked, path)
        }) {
            return Err(McpError::Denied(
                "AI cannot read this registry scope".into(),
            ));
        }
        Ok(())
    }

    pub fn check_write(
        &self,
        operation: &WriteOperation,
        shield: &Shield,
    ) -> McpResult<RiskAssessment> {
        self.ensure_active()?;
        if self.read_only {
            return Err(McpError::Denied("global read-only lock is enabled".into()));
        }
        operation.validate()?;
        let risk = shield.assess_all(operation.paths());
        if risk.tier == RiskTier::T0 {
            return Err(McpError::Denied(
                "T0 writes are permanently blocked for MCP".into(),
            ));
        }
        for path in operation.paths() {
            self.check_read(
                path,
                matches!(
                    operation,
                    WriteOperation::DeleteKey { .. } | WriteOperation::RenameKey { .. }
                ),
            )?;
            let system = CanonicalPath {
                root: CanonicalRoot::Hklm,
                view: path.view,
                subkey: "SYSTEM".encode_utf16().collect(),
            };
            let own = CanonicalPath {
                root: path.root.clone(),
                view: path.view,
                subkey: r"Software\Regis".encode_utf16().collect(),
            };
            if [&system, &own]
                .into_iter()
                .chain(&self.write_blocked)
                .chain(&self.configuration_paths)
                .any(|blocked| security_within(path, blocked) || security_within(blocked, path))
            {
                return Err(McpError::Denied(
                    "MCP cannot modify protected system or Regis configuration paths".into(),
                ));
            }
        }
        if matches!(operation, WriteOperation::SetValue { value, .. } if value.data.reg_type().code() == 6)
        {
            return Err(McpError::Denied(
                "REG_LINK writes and link creation are forbidden".into(),
            ));
        }
        if self.policy == ApprovalPolicy::ReadOnly {
            return Err(McpError::Denied("ReadOnly policy forbids proposals".into()));
        }
        Ok(risk)
    }

    pub fn auto_approves(
        &self,
        operation: &WriteOperation,
        tier: RiskTier,
        now: SystemTime,
    ) -> bool {
        self.boundary_state().enabled
            && !self.read_only
            && self.policy == ApprovalPolicy::AllowlistAutoApprove
            && tier == RiskTier::T2
            && operation.paths().iter().all(|path| {
                self.allowlist.iter().any(|entry| {
                    !entry.added_by.trim().is_empty()
                        && now < entry.expires_at
                        && path.is_within(&entry.path)
                })
            })
    }

    fn validate(&self) -> McpResult<()> {
        for path in self
            .ai_unreadable
            .iter()
            .chain(&self.write_blocked)
            .chain(&self.configuration_paths)
            .chain(self.allowlist.iter().map(|e| &e.path))
        {
            path.validate()?;
        }
        Ok(())
    }
}

pub struct PolicyState(RwLock<McpConfig>);

impl PolicyState {
    pub fn new(config: McpConfig) -> McpResult<Self> {
        config.validate()?;
        Ok(Self(RwLock::new(config)))
    }

    pub fn read(&self) -> McpResult<RwLockReadGuard<'_, McpConfig>> {
        self.0.read().map_err(lock_error)
    }

    /// Called by the trusted host on privilege, backend, or settings changes.
    pub fn replace(&self, config: McpConfig) -> McpResult<()> {
        config.validate()?;
        *self.0.write().map_err(lock_error)? = config;
        Ok(())
    }
}

fn local_path(path: &CanonicalPath) -> McpResult<()> {
    path.validate()?;
    if !matches!(path.root, CanonicalRoot::Hklm | CanonicalRoot::Hku(_)) || path.subkey.contains(&0)
    {
        return Err(McpError::Denied(
            "MCP only supports local Win32 registry paths without NUL".into(),
        ));
    }
    Ok(())
}

fn security_path(path: &CanonicalPath) -> CanonicalPath {
    let wow: Vec<u16> = "WOW6432NODE".encode_utf16().collect();
    let mut parts: Vec<Vec<u16>> = path
        .components()
        .map(<[u16]>::to_vec)
        .filter(|p| {
            let test = CanonicalPath {
                subkey: p.clone(),
                ..path.clone()
            };
            test != CanonicalPath {
                subkey: wow.clone(),
                ..path.clone()
            }
        })
        .collect();
    if matches!(path.root, CanonicalRoot::Hklm) && parts.len() > 1 {
        let first = String::from_utf16_lossy(&parts[0]).to_ascii_uppercase();
        let set = String::from_utf16_lossy(&parts[1]).to_ascii_uppercase();
        if first == "SYSTEM"
            && set.len() == 13
            && set.starts_with("CONTROLSET")
            && set[10..].bytes().all(|c| c.is_ascii_digit())
        {
            parts[1] = "CurrentControlSet".encode_utf16().collect();
        }
    }
    CanonicalPath {
        subkey: parts.join(&92),
        view: RegView::Bits64,
        ..path.clone()
    }
}

fn security_within(path: &CanonicalPath, base: &CanonicalPath) -> bool {
    security_path(path).is_within(&security_path(base))
}

#[derive(Debug, Clone)]
pub struct ClientConfigs {
    pub claude_code_json: Value,
    pub claude_code_command: String,
    pub cursor_json: Value,
    pub codex_cli_toml: String,
}

/// The command string is PowerShell-quoted; credentials never enter generated stdio configs.
pub fn client_configs(executable: &Path) -> McpResult<ClientConfigs> {
    let path = executable
        .to_str()
        .ok_or_else(|| McpError::InvalidParams("executable path must be UTF-8".into()))?;
    let filename = path.rsplit(['/', '\\']).next();
    if !filename.is_some_and(|name| name.eq_ignore_ascii_case("regis.com")) {
        return Err(McpError::InvalidParams(
            "MCP clients must launch regis.com".into(),
        ));
    }
    if path.chars().any(char::is_control) {
        return Err(McpError::InvalidParams(
            "executable path contains control characters".into(),
        ));
    }
    let config = json!({"mcpServers": {"regis": {"command": path, "args": ["mcp", "--stdio"]}}});
    Ok(ClientConfigs {
        claude_code_json: config.clone(),
        cursor_json: config,
        claude_code_command: format!(
            "claude mcp add --transport stdio regis -- '{}' mcp --stdio",
            path.replace('\'', "''")
        ),
        codex_cli_toml: format!(
            "[mcp_servers.regis]\ncommand = {}\nargs = [\"mcp\", \"--stdio\"]\n",
            json!(path)
        ),
    })
}
