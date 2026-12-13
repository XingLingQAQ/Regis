use crate::{
    RegBackend, RegError, RegResult,
    journal::{
        AuditContext, FinishOutcome, Journal, JournalAction, PreparedEntry, RecoveryAttempt,
        RecoveryChoice,
    },
    model::ExpertMode,
    path::{CanonicalPath, PathResolver, RegView},
    shield::{RiskAssessment, RiskTier, Shield},
    tx::{CapturedState, RawValue, UndoConflictPolicy, UndoOutcome, UndoStack, WriteOperation},
};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CallerKind {
    Gui,
    Cli,
    Mcp,
    Recipe,
    Import,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Origin {
    Human,
    Ai,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathInput {
    Display { text: String, view: RegView },
    Canonical(CanonicalPath),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteRequest {
    SetValue {
        path: PathInput,
        value: RawValue,
    },
    DeleteValue {
        path: PathInput,
        name: Vec<u16>,
    },
    CreateKey {
        path: PathInput,
    },
    DeleteKey {
        path: PathInput,
    },
    RenameKey {
        source: PathInput,
        target: PathInput,
    },
}

impl From<WriteOperation> for WriteRequest {
    fn from(op: WriteOperation) -> Self {
        match op {
            WriteOperation::SetValue { path, value } => Self::SetValue {
                path: PathInput::Canonical(path),
                value,
            },
            WriteOperation::DeleteValue { path, name } => Self::DeleteValue {
                path: PathInput::Canonical(path),
                name,
            },
            WriteOperation::CreateKey { path } => Self::CreateKey {
                path: PathInput::Canonical(path),
            },
            WriteOperation::DeleteKey { path } => Self::DeleteKey {
                path: PathInput::Canonical(path),
            },
            WriteOperation::RenameKey { source, target } => Self::RenameKey {
                source: PathInput::Canonical(source),
                target: PathInput::Canonical(target),
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApprovalTarget {
    Write(WriteOperation),
    Undo {
        id: u64,
        conflict: UndoConflictPolicy,
    },
    Recovery {
        id: u64,
        choice: RecoveryChoice,
        conflict: UndoConflictPolicy,
    },
}

/// Construct only after the host validates a human decision; do not deserialize from AI arguments.
#[derive(Debug, Clone)]
pub struct Confirmation {
    pub target: ApprovalTarget,
    pub tier: RiskTier,
    pub human_approval: Option<String>,
    pub allow_lossy_undo: bool,
}

#[derive(Debug, Clone)]
pub struct WriteContext {
    pub caller: CallerKind,
    pub origin: Origin,
    pub expert_mode: ExpertMode,
    pub confirmation: Option<Confirmation>,
}

pub trait CallerPolicy {
    fn check(&self, context: &WriteContext, risk: &RiskAssessment) -> RegResult<()>;
}

pub struct DefaultCallerPolicy;
impl CallerPolicy for DefaultCallerPolicy {
    fn check(&self, context: &WriteContext, risk: &RiskAssessment) -> RegResult<()> {
        if risk.tier == RiskTier::T0 && context.expert_mode != ExpertMode::Enabled {
            return Err(RegError::PolicyDenied(
                "T0 human writes require ExpertMode".into(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests;

pub struct WritePipeline<'a> {
    backend: &'a dyn RegBackend,
    resolver: PathResolver,
    shield: Shield,
    policy: &'a dyn CallerPolicy,
    journal: Journal,
    read_only: bool,
}

impl<'a> WritePipeline<'a> {
    pub fn new(
        backend: &'a dyn RegBackend,
        resolver: PathResolver,
        shield: Shield,
        policy: &'a dyn CallerPolicy,
        journal: Journal,
    ) -> Self {
        Self {
            backend,
            resolver,
            shield,
            policy,
            journal,
            read_only: true,
        }
    }

    pub fn set_read_only(&mut self, locked: bool) {
        self.read_only = locked;
    }
    pub fn is_read_only(&self) -> bool {
        self.read_only
    }
    pub fn journal(&self) -> &Journal {
        &self.journal
    }
    pub fn history(&self) -> &UndoStack {
        self.journal.history()
    }

    /// Compare adapter instances without exposing the backend's write methods.
    pub fn targets_backend<T: ?Sized>(&self, backend: &T) -> bool {
        std::ptr::addr_eq(
            self.backend as *const dyn RegBackend as *const (),
            backend as *const T as *const (),
        )
    }

    pub fn normalize(&self, request: WriteRequest) -> RegResult<WriteOperation> {
        let resolve = |input| match input {
            PathInput::Canonical(path) => {
                path.validate()?;
                Ok(path)
            }
            PathInput::Display { text, view } => self
                .resolver
                .resolve_display(&text, view, |p| self.backend.target_status(p)),
        };
        let operation = match request {
            WriteRequest::SetValue { path, value } => WriteOperation::SetValue {
                path: resolve(path)?,
                value,
            },
            WriteRequest::DeleteValue { path, name } => WriteOperation::DeleteValue {
                path: resolve(path)?,
                name,
            },
            WriteRequest::CreateKey { path } => WriteOperation::CreateKey {
                path: resolve(path)?,
            },
            WriteRequest::DeleteKey { path } => WriteOperation::DeleteKey {
                path: resolve(path)?,
            },
            WriteRequest::RenameKey { source, target } => WriteOperation::RenameKey {
                source: resolve(source)?,
                target: resolve(target)?,
            },
        };
        operation.validate()?;
        Ok(operation)
    }

    pub fn execute(&mut self, request: WriteRequest, context: &WriteContext) -> RegResult<u64> {
        self.execute_checked(request, context, None)
    }

    /// Bind a planned write to its baseline, in addition to the post-journal recheck.
    pub fn execute_if_unchanged(
        &mut self,
        request: WriteRequest,
        context: &WriteContext,
        expected: &CapturedState,
    ) -> RegResult<u64> {
        self.execute_checked(request, context, Some(expected))
    }

    fn execute_checked(
        &mut self,
        request: WriteRequest,
        context: &WriteContext,
        expected: Option<&CapturedState>,
    ) -> RegResult<u64> {
        let operation = self.normalize(request)?;
        let target = ApprovalTarget::Write(operation.clone());
        let audit = self.authorize(&target, operation.paths(), context)?;
        self.journal.ensure_ready()?;
        let roots: Vec<_> = operation.paths().into_iter().cloned().collect();
        let before = self.capture(&roots)?;
        if let Some(expected) = expected {
            let mut expected = expected.clone();
            self.normalize_capture(&mut expected)?;
            if before != expected {
                return Err(RegError::Conflict("planned write baseline changed".into()));
            }
        }
        let desired = before.project(&operation)?;
        match &operation {
            WriteOperation::CreateKey { path } => {
                let parent = path
                    .parent()
                    .ok_or_else(|| RegError::InvalidPath(path.to_string()))?;
                match self.backend.target_status(&parent)? {
                    crate::model::TargetStatus::Exists => {}
                    crate::model::TargetStatus::Missing => {
                        return Err(RegError::NotFound(parent.to_string()));
                    }
                    crate::model::TargetStatus::Unknown => {
                        return Err(RegError::UnknownTarget(parent.to_string()));
                    }
                }
            }
            WriteOperation::DeleteKey { .. } | WriteOperation::RenameKey { .. } => {
                self.backend.validate_restore(&before)?;
            }
            _ => {}
        }
        let large_subtree = before.size().is_large() || desired.size().is_large();
        self.check_loss_confirmation(&before, large_subtree, context)?;
        let mut loss_report = before.losses.clone();
        if matches!(
            operation,
            WriteOperation::CreateKey { .. }
                | WriteOperation::DeleteKey { .. }
                | WriteOperation::RenameKey { .. }
        ) {
            for path in operation.paths() {
                if let Some(parent) = path.parent() {
                    loss_report.last_write_time.push(parent);
                }
            }
            loss_report.last_write_time.sort();
            loss_report.last_write_time.dedup();
        }
        let id = self.journal.next_id();
        let entry = PreparedEntry {
            id,
            action: JournalAction::Write(operation),
            loss_report,
            before,
            desired,
            large_subtree,
            audit,
            forced: false,
        };
        self.apply_prepared(entry)?;
        Ok(id)
    }

    pub fn undo(
        &mut self,
        id: u64,
        conflict: UndoConflictPolicy,
        context: &WriteContext,
    ) -> RegResult<UndoOutcome> {
        let record = self.history().get(id)?.clone();
        let audit = self.authorize(
            &ApprovalTarget::Undo { id, conflict },
            record.operation.paths(),
            context,
        )?;
        self.journal.ensure_ready()?;
        let before = self.capture(&record.after.roots)?;
        let changed = !self.history().matches_postimage(id, &before);
        if changed {
            match conflict {
                UndoConflictPolicy::Abort => {
                    return Err(RegError::Conflict(format!(
                        "undo {id}: current state differs from its postimage"
                    )));
                }
                UndoConflictPolicy::Skip => return Ok(UndoOutcome::Skipped(id)),
                UndoConflictPolicy::ForceUndo => {}
            }
        }
        let large_subtree = record.large_subtree || before.size().is_large();
        self.check_loss_confirmation(&record.before, large_subtree, context)?;
        self.check_loss_confirmation(&before, large_subtree, context)?;
        let entry = PreparedEntry {
            id: self.journal.next_id(),
            action: JournalAction::Undo { record_id: id },
            loss_report: record.loss_report,
            before,
            desired: record.before,
            large_subtree,
            audit,
            forced: changed,
        };
        self.apply_prepared(entry)?;
        Ok(UndoOutcome::Undone(id))
    }

    /// Freeze the exact normalized image for a human review without authorizing
    /// a write. A missing ACL or unreadable branch is uncertainty, not equality.
    pub fn review_recovery(&self) -> RegResult<(CapturedState, bool)> {
        let pending = self
            .journal
            .pending()
            .ok_or(RegError::EmptyHistory("recover"))?;
        let entry = &pending.entry;
        let current = self.capture(&entry.before.roots)?;
        let created = matches!(
            entry.action,
            JournalAction::Write(WriteOperation::CreateKey { .. })
        );
        let complete = [&entry.before, &entry.desired, &current]
            .iter()
            .all(|s| s.losses.unreadable_subtrees.is_empty() && s.losses.acl.is_empty())
            && [&entry.before, &current].iter().all(|s| {
                s.keys
                    .iter()
                    .all(|key| key.acl.as_ref().is_some_and(|acl| !acl.is_empty()))
            });
        let recognized = current == entry.before
            || Self::matches_recovery_image(&entry.desired, &current, created);
        Ok((current, complete && recognized))
    }

    pub fn recover(
        &mut self,
        choice: RecoveryChoice,
        conflict: UndoConflictPolicy,
        context: &WriteContext,
    ) -> RegResult<UndoOutcome> {
        self.recover_if_reviewed(choice, conflict, context, None)
    }

    pub fn recover_if_reviewed(
        &mut self,
        choice: RecoveryChoice,
        conflict: UndoConflictPolicy,
        context: &WriteContext,
        reviewed: Option<(u64, &CapturedState)>,
    ) -> RegResult<UndoOutcome> {
        let pending = self
            .journal
            .pending()
            .ok_or(RegError::EmptyHistory("recover"))?
            .clone();
        let entry = pending.entry;
        let id = entry.id;
        let audit = self.authorize(
            &ApprovalTarget::Recovery {
                id,
                choice,
                conflict,
            },
            entry.before.roots.iter().collect(),
            context,
        )?;
        let current = self.capture(&entry.before.roots)?;
        if reviewed.is_some_and(|(reviewed_id, image)| reviewed_id != id || image != &current) {
            return Err(RegError::Conflict(
                "recovery target changed since review; no write was attempted".into(),
            ));
        }
        let (desired, write_to_complete) = match (&entry.action, choice) {
            (JournalAction::Write(op), RecoveryChoice::Complete) => (&entry.desired, Some(op)),
            (JournalAction::Undo { .. }, RecoveryChoice::Complete) => (&entry.desired, None),
            (_, RecoveryChoice::Rollback) => (&entry.before, None),
        };
        let completing_write = write_to_complete.is_some();
        let target_data_present = current.same_data(desired);
        // A restore may already have succeeded before its final capture failed. Do not
        // rebuild a matching tree, or silently accept an ambiguous metadata change.
        let restore_candidate = !completing_write && target_data_present;
        let already_restored =
            restore_candidate && self.restored_metadata_matches(desired, &current);
        // A new key has no projected ACL until creation. It can be accepted as
        // a completed create, but not silently removed by a rollback.
        let created =
            completing_write && matches!(write_to_complete, Some(WriteOperation::CreateKey { .. }));
        let recognized = current == entry.before
            || Self::matches_recovery_image(&entry.desired, &current, created)
            || pending.recovery.as_ref().is_some_and(|r| {
                current == r.before || Self::matches_recovery_image(&r.desired, &current, false)
            });
        let matches = recognized && (!restore_candidate || already_restored);
        if !matches {
            match conflict {
                UndoConflictPolicy::Abort => {
                    return Err(RegError::Conflict(format!(
                        "recovery {id}: data or metadata could not be verified; review before forcing"
                    )));
                }
                UndoConflictPolicy::Skip => return Ok(UndoOutcome::Skipped(id)),
                UndoConflictPolicy::ForceUndo => {}
            }
        }
        let forced =
            !matches || entry.forced || pending.recovery.as_ref().is_some_and(|r| r.forced);
        let large = entry.large_subtree || current.size().is_large();
        self.check_loss_confirmation(desired, large, context)?;
        self.check_loss_confirmation(&current, large, context)?;
        let verify_metadata = !completing_write
            || pending
                .recovery
                .as_ref()
                .is_some_and(|attempt| attempt.choice == choice && attempt.verify_metadata)
            || (!target_data_present && current != entry.before);
        let already_applied = already_restored
            || (completing_write
                && target_data_present
                && (!verify_metadata || self.metadata_mismatch(desired, &current).is_none()));
        let replay_write = write_to_complete
            .filter(|_| !verify_metadata && !already_applied && current == entry.before);
        let needs_restore = replay_write.is_none() && !already_applied && &current != desired;
        let value_restore = if needs_restore {
            self.restore_plan(&entry.action, &current, desired)?
        } else {
            None
        };
        self.journal.start_recovery(
            id,
            RecoveryAttempt {
                before: current.clone(),
                desired: desired.clone(),
                choice,
                verify_metadata,
                audit: audit.clone(),
                forced,
            },
        )?;
        if self.capture(&current.roots)? != current {
            return Err(RegError::Conflict(format!(
                "recovery {id}: state changed after the recovery preimage was saved"
            )));
        }
        if let Some(operation) = replay_write.or(value_restore.as_ref()) {
            self.apply_operation(operation)?;
        } else if needs_restore {
            self.backend.restore(desired)?;
        }
        let after = self.capture(&desired.roots)?;
        if already_restored && after != current {
            return Err(RegError::Conflict(format!(
                "recovery {id}: state changed while verifying the restored image"
            )));
        }
        if value_restore.is_some() {
            Self::verify_value_restore(desired, &after)?;
        } else if !verify_metadata {
            if !desired.same_data(&after) {
                return Err(RegError::Conflict(
                    "recovered write differs from the intended result".into(),
                ));
            }
        } else {
            self.verify_restored(desired, &after)?;
        }
        let outcome = match choice {
            RecoveryChoice::Complete => FinishOutcome::Committed,
            RecoveryChoice::Rollback => FinishOutcome::RolledBack,
        };
        self.journal.finish(id, after, outcome, audit, forced)?;
        Ok(UndoOutcome::Undone(id))
    }

    fn authorize(
        &self,
        target: &ApprovalTarget,
        paths: Vec<&CanonicalPath>,
        context: &WriteContext,
    ) -> RegResult<AuditContext> {
        if self.read_only {
            return Err(RegError::ReadOnlyLocked);
        }
        let risk = self.shield.assess_all(paths);
        let ai = context.origin == Origin::Ai || context.caller == CallerKind::Mcp;
        if ai && risk.tier == RiskTier::T0 {
            return Err(RegError::HighRiskBlocked(
                "T0 writes are permanently denied to AI, including approved requests".into(),
            ));
        }
        self.policy.check(context, &risk)?;
        let confirmation = context.confirmation.as_ref().ok_or_else(|| {
            RegError::ConfirmationRequired("confirm this exact operation before writing".into())
        })?;
        if &confirmation.target != target || confirmation.tier > risk.tier {
            return Err(RegError::ConfirmationRequired(
                "confirmation does not cover this operation and risk tier".into(),
            ));
        }
        if ai
            && risk.tier == RiskTier::T1
            && !confirmation
                .human_approval
                .as_ref()
                .is_some_and(|s| !s.trim().is_empty())
        {
            return Err(RegError::ConfirmationRequired(
                "T1 AI writes need host-validated human approval".into(),
            ));
        }
        Ok(AuditContext {
            caller: context.caller,
            origin: context.origin,
            risk,
            unix_millis: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(std::io::Error::other)?
                .as_millis(),
        })
    }

    fn check_loss_confirmation(
        &self,
        state: &CapturedState,
        large: bool,
        context: &WriteContext,
    ) -> RegResult<()> {
        if (large || !state.losses.unreadable_subtrees.is_empty())
            && !context
                .confirmation
                .as_ref()
                .is_some_and(|c| c.allow_lossy_undo)
        {
            return Err(RegError::LossyUndoConfirmationRequired);
        }
        Ok(())
    }

    fn capture(&self, roots: &[CanonicalPath]) -> RegResult<CapturedState> {
        let mut captured = self.backend.capture(roots)?;
        let mut expected = roots.to_vec();
        expected.sort();
        captured.normalize()?;
        if captured.roots != expected {
            return Err(RegError::Conflict(
                "backend capture did not cover the requested roots".into(),
            ));
        }
        self.normalize_capture(&mut captured)?;
        Ok(captured)
    }

    fn normalize_capture(&self, captured: &mut CapturedState) -> RegResult<()> {
        let capabilities = self.backend.restore_capabilities();
        for key in &captured.keys {
            if !capabilities.acl || key.acl.is_none() {
                captured.losses.acl.push(key.path.clone());
            }
            if !capabilities.last_write_time || key.last_write_time.is_none() {
                captured.losses.last_write_time.push(key.path.clone());
            }
        }
        captured.normalize()
    }

    fn apply_prepared(&mut self, entry: PreparedEntry) -> RegResult<()> {
        let inverse = if matches!(entry.action, JournalAction::Undo { .. }) {
            self.restore_plan(&entry.action, &entry.before, &entry.desired)?
        } else {
            None
        };
        self.journal.prepare(entry.clone())?;
        let current = self.capture(&entry.before.roots)?;
        if current != entry.before {
            self.journal.finish(
                entry.id,
                current,
                FinishOutcome::Aborted,
                entry.audit,
                entry.forced,
            )?;
            return Err(RegError::Conflict(
                "state changed after the preimage was saved; refresh and confirm again".into(),
            ));
        }
        match &entry.action {
            JournalAction::Write(operation) => self.apply_operation(operation)?,
            JournalAction::Undo { .. } => match &inverse {
                Some(op) => self.apply_operation(op)?,
                None => self.backend.restore(&entry.desired)?,
            },
        }
        let after = self.capture(&entry.desired.roots)?;
        match entry.action {
            JournalAction::Write(_) if !entry.desired.same_data(&after) =>
                return Err(RegError::Conflict("backend result differs from the intended write; recover the pending journal entry".into())),
            JournalAction::Undo { .. } if inverse.is_some() => Self::verify_value_restore(&entry.desired, &after)?,
            JournalAction::Undo { .. } => self.verify_restored(&entry.desired, &after)?,
            _ => {}
        }
        self.journal.finish(
            entry.id,
            after,
            FinishOutcome::Committed,
            entry.audit,
            entry.forced,
        )
    }

    fn matches_recovery_image(
        expected: &CapturedState,
        actual: &CapturedState,
        created: bool,
    ) -> bool {
        expected.same_data(actual)
            && expected.losses.unreadable_subtrees.is_empty()
            && expected.losses.acl.is_empty()
            && actual.losses.acl.is_empty()
            && expected
                .keys
                .iter()
                .zip(&actual.keys)
                .all(|(a, b)| b.acl.is_some() && (a.acl == b.acl || (created && a.acl.is_none())))
    }

    // On adapters that cannot restore timestamps (including Win32), and at
    // hive roots, change just the original value. Never replace a tree when
    // the proposed single-value operation cannot explain the entire delta.
    fn restore_plan(
        &self,
        action: &JournalAction,
        current: &CapturedState,
        desired: &CapturedState,
    ) -> RegResult<Option<WriteOperation>> {
        let original = match action {
            JournalAction::Write(op) => op,
            JournalAction::Undo { record_id } => &self.history().get(*record_id)?.operation,
        };
        let target = match original {
            WriteOperation::SetValue { path, value } => Some((path, &value.name)),
            WriteOperation::DeleteValue { path, name } => Some((path, name)),
            _ => None,
        };
        if let Some((path, name)) = target
            && (!self.backend.restore_capabilities().last_write_time || path.parent().is_none())
        {
            let key = desired
                .keys
                .iter()
                .find(|key| &key.path == path)
                .ok_or_else(|| RegError::NotFound(path.to_string()))?;
            let folded = crate::path::canonical_fold(name);
            let op = match key
                .values
                .iter()
                .find(|v| crate::path::canonical_fold(&v.name) == folded)
            {
                Some(value) => WriteOperation::SetValue {
                    path: path.clone(),
                    value: value.clone(),
                },
                None => WriteOperation::DeleteValue {
                    path: path.clone(),
                    name: name.clone(),
                },
            };
            Self::verify_value_restore(desired, &current.project(&op)?)?;
            return Ok(Some(op));
        }
        self.backend.validate_restore(desired)?;
        current.validate_for_restore()?;
        Ok(None)
    }

    fn verify_value_restore(expected: &CapturedState, actual: &CapturedState) -> RegResult<()> {
        if !Self::matches_recovery_image(expected, actual, false)
            || expected.keys.iter().zip(&actual.keys).any(|(a, b)| {
                !expected.roots.contains(&a.path) && a.last_write_time != b.last_write_time
            })
        {
            return Err(RegError::Conflict(
                "value recovery would change unrelated data or unverified metadata".into(),
            ));
        }
        Ok(())
    }

    fn apply_operation(&self, operation: &WriteOperation) -> RegResult<()> {
        match operation {
            WriteOperation::SetValue { path, value } => self.backend.set_value(path, value),
            WriteOperation::DeleteValue { path, name } => self.backend.delete_value(path, name),
            WriteOperation::CreateKey { path } => self.backend.create_key(path),
            WriteOperation::DeleteKey { path } => self.backend.delete_key_tree(path),
            WriteOperation::RenameKey { source, target } => self.backend.rename_key(source, target),
        }
    }

    // Called only after same_data has matched the full scope, class names and values.
    // Win32 can read last-write times but cannot put them back. Only tolerate that
    // known loss here, never in the pre-write, ordinary undo or race checks.
    fn restored_metadata_matches(&self, desired: &CapturedState, current: &CapturedState) -> bool {
        let caps = self.backend.restore_capabilities();
        desired.losses.unreadable_subtrees.is_empty()
            && desired.losses.acl.is_empty()
            && current.losses.acl.is_empty()
            && desired.losses.last_write_time == current.losses.last_write_time
            && desired
                .keys
                .iter()
                .zip(&current.keys)
                .all(|(expected, actual)| {
                    expected.acl.is_some()
                        && expected.acl == actual.acl
                        && expected.last_write_time.is_some()
                        && actual.last_write_time.is_some()
                        && (!caps.last_write_time
                            || expected.last_write_time == actual.last_write_time)
                })
    }

    fn verify_restored(&self, desired: &CapturedState, after: &CapturedState) -> RegResult<()> {
        if !desired.same_data(after) {
            return Err(RegError::Conflict(
                "restored data differs from the recorded image; recovery remains pending".into(),
            ));
        }
        if let Some(path) = self.metadata_mismatch(desired, after) {
            return Err(RegError::Conflict(format!(
                "metadata was not restored at {path}"
            )));
        }
        Ok(())
    }

    fn metadata_mismatch<'s>(
        &self,
        desired: &'s CapturedState,
        after: &CapturedState,
    ) -> Option<&'s CanonicalPath> {
        let caps = self.backend.restore_capabilities();
        desired
            .keys
            .iter()
            .zip(&after.keys)
            .find_map(|(expected, actual)| {
                (caps.acl && expected.acl.is_some() && expected.acl != actual.acl
                    || caps.last_write_time
                        && expected.last_write_time.is_some()
                        && expected.last_write_time != actual.last_write_time)
                    .then_some(&expected.path)
            })
    }
}
