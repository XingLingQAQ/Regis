use crate::{
    audit::{AuditLog, AuditStatus, McpAuditEntry},
    error::{McpError, McpResult, lock_error},
    policy::PolicyState,
    registry::{Before, Registry},
};
use regis_core::{
    model::ExpertMode,
    pipeline::{ApprovalTarget, CallerKind, Confirmation, Origin, WriteContext, WritePipeline},
    shield::{RiskAssessment, RiskTier, Shield},
    tx::WriteOperation,
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};

pub const APPROVAL_TIMEOUT: Duration = Duration::from_secs(10 * 60);
pub const MAX_PROPOSAL_ITEMS: usize = 100;
const MAX_PROPOSALS: usize = 128;

#[cfg(test)]
#[path = "approval_tests.rs"]
mod tests;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum ItemStatus {
    Pending,
    Rejected,
    Expired,
    Stale,
    Applied { journal_id: u64 },
    Failed,
}

#[derive(Debug, Clone, Serialize)]
pub struct ApprovalItem {
    pub index: usize,
    pub operation: WriteOperation,
    pub before: serde_json::Value,
    pub risk: RiskAssessment,
    pub warning_color: Option<&'static str>,
    pub confirmation_label: Option<&'static str>,
    pub auto_eligible: bool,
    pub status: ItemStatus,
}

#[derive(Debug, Clone, Serialize)]
pub struct ApprovalRequest {
    pub id: u64,
    pub client: String,
    pub created_at: SystemTime,
    pub expires_at: SystemTime,
    pub items: Vec<ApprovalItem>,
}

/// UI decisions only; never deserialize an approval from a tool argument.
#[derive(Debug, Clone)]
pub struct ItemDecision {
    pub index: usize,
    pub selected: bool,
    pub i_have_confirmed: bool,
}

struct Item {
    operation: WriteOperation,
    before: Before,
    risk: RiskAssessment,
    status: ItemStatus,
}

struct Proposal {
    id: u64,
    client: String,
    tool: String,
    admin_mcp_active: bool,
    created_at: SystemTime,
    deadline: Instant,
    items: Vec<Item>,
}

#[derive(Default)]
struct State {
    next_id: u64,
    proposals: BTreeMap<u64, Proposal>,
}

pub struct ApprovalHub {
    registry: Arc<Registry>,
    policy: Arc<PolicyState>,
    shield: Arc<Shield>,
    audit: Arc<AuditLog>,
    state: Mutex<State>,
}

impl ApprovalHub {
    pub(crate) fn new(
        registry: Arc<Registry>,
        policy: Arc<PolicyState>,
        shield: Arc<Shield>,
        audit: Arc<AuditLog>,
    ) -> Self {
        Self {
            registry,
            policy,
            shield,
            audit,
            state: Mutex::new(State::default()),
        }
    }

    pub(crate) fn submit(
        &self,
        client: &str,
        tool: &str,
        operations: Vec<WriteOperation>,
    ) -> McpResult<u64> {
        if operations.is_empty() || operations.len() > MAX_PROPOSAL_ITEMS {
            return Err(McpError::Limit(
                "a proposal must contain 1..=100 items".into(),
            ));
        }
        let config = self.policy.read()?;
        // Validate the entire proposal before capturing or enqueueing any item.
        let risks = operations
            .iter()
            .map(|op| config.check_write(op, &self.shield))
            .collect::<McpResult<Vec<_>>>()?;
        let mut items = Vec::new();
        for (operation, risk) in operations.into_iter().zip(risks) {
            let before = self.registry.before(&operation, &config)?;
            items.push(Item {
                operation,
                risk,
                before,
                status: ItemStatus::Pending,
            });
        }
        let mut state = self.state.lock().map_err(lock_error)?;
        self.expire_locked(&mut state, Instant::now())?;
        if state.proposals.len() >= MAX_PROPOSALS {
            return Err(McpError::Limit(
                "host must dismiss completed proposals before adding more".into(),
            ));
        }
        state.next_id += 1;
        let id = state.next_id;
        let proposal = Proposal {
            id,
            client: client.into(),
            tool: tool.into(),
            admin_mcp_active: config.boundary_state().admin_mcp_active,
            created_at: SystemTime::now(),
            deadline: Instant::now() + APPROVAL_TIMEOUT,
            items,
        };
        self.record(
            &proposal,
            None,
            AuditStatus::Queued,
            config.boundary_state().admin_mcp_active,
        )?;
        state.proposals.insert(id, proposal);
        Ok(id)
    }

    pub fn proposals(&self) -> McpResult<Vec<ApprovalRequest>> {
        let config = self.policy.read()?;
        let mut state = self.state.lock().map_err(lock_error)?;
        self.expire_locked(&mut state, Instant::now())?;
        state
            .proposals
            .values()
            .map(|p| {
                let items = p
                    .items
                    .iter()
                    .enumerate()
                    .map(|(index, item)| {
                        Ok(ApprovalItem {
                            index,
                            operation: item.operation.clone(),
                            before: serde_json::to_value(&item.before)?,
                            risk: item.risk.clone(),
                            warning_color: (item.risk.tier == RiskTier::T1).then_some("#DC2626"),
                            confirmation_label: (item.risk.tier == RiskTier::T1)
                                .then_some("我已确认"),
                            auto_eligible: config.tools.is_enabled(&p.tool)
                                && config.check_write(&item.operation, &self.shield).is_ok()
                                && config.auto_approves(
                                    &item.operation,
                                    item.risk.tier,
                                    SystemTime::now(),
                                ),
                            status: item.status.clone(),
                        })
                    })
                    .collect::<McpResult<_>>()?;
                Ok(ApprovalRequest {
                    id: p.id,
                    client: p.client.clone(),
                    created_at: p.created_at,
                    expires_at: p.created_at + APPROVAL_TIMEOUT,
                    items,
                })
            })
            .collect()
    }

    pub(crate) fn next_deadline(&self) -> McpResult<Option<Instant>> {
        let state = self.state.lock().map_err(lock_error)?;
        Ok(state
            .proposals
            .values()
            .filter(|proposal| {
                proposal
                    .items
                    .iter()
                    .any(|item| item.status == ItemStatus::Pending)
            })
            .map(|proposal| proposal.deadline)
            .min())
    }

    pub fn expire(&self) -> McpResult<()> {
        let mut state = self.state.lock().map_err(lock_error)?;
        self.expire_locked(&mut state, Instant::now())
    }

    fn expire_locked(&self, state: &mut State, now: Instant) -> McpResult<()> {
        for proposal in state.proposals.values_mut().filter(|p| now >= p.deadline) {
            for index in 0..proposal.items.len() {
                if proposal.items[index].status == ItemStatus::Pending {
                    self.record(
                        proposal,
                        Some(index),
                        AuditStatus::Expired,
                        proposal.admin_mcp_active,
                    )?;
                    proposal.items[index].status = ItemStatus::Expired;
                }
            }
        }
        Ok(())
    }

    /// Host must supply the pipeline backed by the same registry as this hub.
    pub fn approve(
        &self,
        id: u64,
        human: &str,
        decisions: &[ItemDecision],
        pipeline: &mut WritePipeline<'_>,
    ) -> McpResult<()> {
        if human.trim().is_empty() {
            return Err(McpError::InvalidParams(
                "human approval identity is required".into(),
            ));
        }
        self.apply(id, Some((human, decisions)), pipeline)
    }

    pub fn apply_auto_approved(&self, id: u64, pipeline: &mut WritePipeline<'_>) -> McpResult<()> {
        self.apply(id, None, pipeline)
    }

    fn apply(
        &self,
        id: u64,
        human: Option<(&str, &[ItemDecision])>,
        pipeline: &mut WritePipeline<'_>,
    ) -> McpResult<()> {
        let config = self.policy.read()?;
        // Disabling a transport cannot grant writes. Only a host decision that
        // rejects every selected item may clear a proposal while disabled.
        if !human.is_some_and(|(_, decisions)| {
            !decisions.is_empty() && decisions.iter().all(|d| !d.selected)
        }) {
            config.ensure_active()?;
        }
        let mut state = self.state.lock().map_err(lock_error)?;
        self.expire_locked(&mut state, Instant::now())?;
        let proposal = state
            .proposals
            .get_mut(&id)
            .ok_or_else(|| McpError::InvalidParams("unknown proposal".into()))?;
        let mut selected = BTreeSet::new();
        if let Some((_, decisions)) = human {
            let mut seen = BTreeSet::new();
            for decision in decisions {
                let item = proposal
                    .items
                    .get(decision.index)
                    .ok_or_else(|| McpError::InvalidParams("unknown proposal item".into()))?;
                if !seen.insert(decision.index) || item.status != ItemStatus::Pending {
                    return Err(McpError::Denied(
                        "item is duplicate or no longer pending".into(),
                    ));
                }
                if decision.selected {
                    if item.risk.tier == RiskTier::T1 && !decision.i_have_confirmed {
                        return Err(McpError::Denied(
                            "T1 item requires its own 我已确认 checkbox".into(),
                        ));
                    }
                    selected.insert(decision.index);
                }
            }
            for decision in decisions.iter().filter(|d| !d.selected) {
                self.record(
                    proposal,
                    Some(decision.index),
                    AuditStatus::Rejected,
                    config.boundary_state().admin_mcp_active,
                )?;
                proposal.items[decision.index].status = ItemStatus::Rejected;
            }
        } else {
            for (index, item) in proposal.items.iter().enumerate() {
                if item.status == ItemStatus::Pending
                    && config.auto_approves(&item.operation, item.risk.tier, SystemTime::now())
                {
                    selected.insert(index);
                }
            }
            if selected.is_empty() {
                return Err(McpError::Denied(
                    "no pending T2 items have an unexpired manual allowlist entry".into(),
                ));
            }
        }

        for index in selected {
            if Instant::now() >= proposal.deadline {
                self.record(
                    proposal,
                    Some(index),
                    AuditStatus::Expired,
                    config.boundary_state().admin_mcp_active,
                )?;
                proposal.items[index].status = ItemStatus::Expired;
                return Err(McpError::Denied("proposal expired".into()));
            }
            let item = &proposal.items[index];
            let risk = config.check_write(&item.operation, &self.shield)?;
            if !config.tools.is_enabled(&proposal.tool) {
                return Err(McpError::UnknownTool(proposal.tool.clone()));
            }
            if human.is_none()
                && !config.auto_approves(&item.operation, risk.tier, SystemTime::now())
            {
                return Err(McpError::Denied("allowlist entry expired".into()));
            }
            if pipeline.is_read_only() {
                return Err(McpError::Denied("write pipeline is read-only".into()));
            }
            let current = self.registry.before(&item.operation, &config);
            let current = match current {
                Ok(current) => current,
                Err(error) => {
                    proposal.items[index].status = ItemStatus::Failed;
                    self.record(
                        proposal,
                        Some(index),
                        AuditStatus::Error,
                        config.boundary_state().admin_mcp_active,
                    )?;
                    return Err(error);
                }
            };
            if !item.before.same_preimage(&current) {
                self.record(
                    proposal,
                    Some(index),
                    AuditStatus::Stale,
                    config.boundary_state().admin_mcp_active,
                )?;
                proposal.items[index].status = ItemStatus::Stale;
                return Err(regis_core::RegError::Conflict(
                    "proposal preimage changed; submit a new proposal".into(),
                )
                .into());
            }
            if Instant::now() >= proposal.deadline {
                self.record(
                    proposal,
                    Some(index),
                    AuditStatus::Expired,
                    config.boundary_state().admin_mcp_active,
                )?;
                proposal.items[index].status = ItemStatus::Expired;
                return Err(McpError::Denied(
                    "proposal expired during preimage verification".into(),
                ));
            }
            if human.is_none()
                && !config.auto_approves(&item.operation, risk.tier, SystemTime::now())
            {
                return Err(McpError::Denied(
                    "allowlist entry expired during preimage verification".into(),
                ));
            }
            let context = WriteContext {
                caller: CallerKind::Mcp,
                origin: Origin::Ai,
                expert_mode: ExpertMode::Disabled,
                confirmation: Some(Confirmation {
                    target: ApprovalTarget::Write(item.operation.clone()),
                    tier: risk.tier,
                    human_approval: human
                        .map(|(name, _)| format!("{name}: proposal {id}, item {index}")),
                    allow_lossy_undo: false,
                }),
            };
            let mut approval = self.event(
                proposal,
                Some(index),
                AuditStatus::Approved,
                config.boundary_state().admin_mcp_active,
            );
            approval.actor = Some(match human {
                Some((name, _)) => name.into(),
                None => "manual_allowlist".into(),
            });
            self.audit.append(&approval)?;
            let result = pipeline.execute(item.operation.clone().into(), &context);
            match result {
                Ok(journal_id) => {
                    self.record_applied(
                        proposal,
                        index,
                        journal_id,
                        config.boundary_state().admin_mcp_active,
                    )?;
                }
                Err(error) => {
                    proposal.items[index].status = ItemStatus::Failed;
                    self.record(
                        proposal,
                        Some(index),
                        AuditStatus::Error,
                        config.boundary_state().admin_mcp_active,
                    )?;
                    return Err(error.into());
                }
            }
        }
        Ok(())
    }

    pub fn reject(&self, id: u64) -> McpResult<()> {
        let mut state = self.state.lock().map_err(lock_error)?;
        self.expire_locked(&mut state, Instant::now())?;
        let proposal = state
            .proposals
            .get_mut(&id)
            .ok_or_else(|| McpError::InvalidParams("unknown proposal".into()))?;
        for index in 0..proposal.items.len() {
            if proposal.items[index].status == ItemStatus::Pending {
                self.record(
                    proposal,
                    Some(index),
                    AuditStatus::Rejected,
                    proposal.admin_mcp_active,
                )?;
                proposal.items[index].status = ItemStatus::Rejected;
            }
        }
        Ok(())
    }

    pub fn dismiss(&self, id: u64) -> McpResult<()> {
        let mut state = self.state.lock().map_err(lock_error)?;
        self.expire_locked(&mut state, Instant::now())?;
        let proposal = state
            .proposals
            .get(&id)
            .ok_or_else(|| McpError::InvalidParams("unknown proposal".into()))?;
        if proposal
            .items
            .iter()
            .any(|i| i.status == ItemStatus::Pending)
        {
            return Err(McpError::Denied(
                "reject pending items before dismissing a proposal".into(),
            ));
        }
        state.proposals.remove(&id);
        Ok(())
    }

    fn record_applied(
        &self,
        proposal: &mut Proposal,
        index: usize,
        journal_id: u64,
        admin: bool,
    ) -> McpResult<()> {
        proposal.items[index].status = ItemStatus::Applied { journal_id };
        self.record(proposal, Some(index), AuditStatus::Applied, admin)
            .map_err(|error| McpError::CommittedAuditFailure {
                journal_id,
                detail: error.to_string(),
            })
    }

    fn record(
        &self,
        proposal: &Proposal,
        item: Option<usize>,
        status: AuditStatus,
        admin: bool,
    ) -> McpResult<()> {
        self.audit
            .append(&self.event(proposal, item, status, admin))
    }

    fn event(
        &self,
        proposal: &Proposal,
        item: Option<usize>,
        status: AuditStatus,
        admin: bool,
    ) -> McpAuditEntry {
        let mut entry = McpAuditEntry::new(&proposal.client, &proposal.tool, status);
        entry.proposal_id = Some(proposal.id);
        entry.item = item;
        entry.admin_mcp_active = admin;
        entry.paths = match item {
            Some(index) => proposal.items[index]
                .operation
                .paths()
                .into_iter()
                .cloned()
                .collect(),
            None => proposal
                .items
                .iter()
                .flat_map(|i| i.operation.paths().into_iter().cloned())
                .collect(),
        };
        entry
    }
}
