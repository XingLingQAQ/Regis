use super::*;

mod regressions;
use crate::{
    RegValueData,
    backend::RestoreCapabilities,
    model::{TargetStatus, UndoLossReport, UnreadableSubtree},
    path::CanonicalRoot,
    tx::KeyImage,
};
use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);
pub(crate) struct Directory(pub PathBuf);
impl Directory {
    pub(crate) fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "regis-core-{}-{}",
            std::process::id(),
            NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[derive(Default)]
struct Faults {
    captures: usize,
    mutate_at: Option<usize>,
    error_at: Option<usize>,
    fail_write_before: bool,
    fail_write_after: bool,
    fail_restore: bool,
    partial_restore: bool,
    bad_metadata_restore: bool,
    incomplete: bool,
    no_metadata: bool,
    unstable_timestamps: bool,
    wrong_scope: bool,
    unknown_status: bool,
}
#[derive(Default)]
pub(crate) struct MemoryBackend {
    keys: Mutex<BTreeMap<CanonicalPath, KeyImage>>,
    faults: Mutex<Faults>,
    calls: Mutex<Vec<&'static str>>,
}

pub(crate) fn path(text: &str) -> CanonicalPath {
    CanonicalPath::new(
        CanonicalRoot::Hklm,
        RegView::Bits64,
        text.encode_utf16().collect(),
    )
    .unwrap()
}
fn raw(n: u32) -> RawValue {
    RawValue {
        name: vec![0xDFFF, 0],
        data: RegValueData::Dword(n),
    }
}
impl MemoryBackend {
    pub(crate) fn seeded() -> Self {
        let backend = Self::default();
        for text in ["", "Software", r"Software\Acme"] {
            backend.insert(path(text), vec![raw(1)]);
        }
        backend
    }
    fn insert(&self, path: CanonicalPath, values: Vec<RawValue>) {
        self.keys.lock().unwrap().insert(
            path.clone(),
            KeyImage {
                path,
                values,
                acl: Some(vec![1, 2]),
                last_write_time: Some(100),
                class_name: vec![0xD800],
            },
        );
    }
    fn write(
        &self,
        name: &'static str,
        mutate: impl FnOnce(&mut BTreeMap<CanonicalPath, KeyImage>) -> RegResult<()>,
    ) -> RegResult<()> {
        self.calls.lock().unwrap().push(name);
        if self.faults.lock().unwrap().fail_write_before {
            return Err(RegError::AccessDenied(name.into()));
        }
        mutate(&mut self.keys.lock().unwrap())?;
        if self.faults.lock().unwrap().fail_write_after {
            return Err(RegError::AccessDenied("failed after mutation".into()));
        }
        Ok(())
    }
}
impl RegBackend for MemoryBackend {
    fn target_status(&self, p: &CanonicalPath) -> RegResult<TargetStatus> {
        self.calls.lock().unwrap().push("status");
        if self.faults.lock().unwrap().unknown_status {
            return Ok(TargetStatus::Unknown);
        }
        Ok(if self.keys.lock().unwrap().contains_key(p) {
            TargetStatus::Exists
        } else {
            TargetStatus::Missing
        })
    }
    fn capture(&self, roots: &[CanonicalPath]) -> RegResult<CapturedState> {
        self.calls.lock().unwrap().push("capture");
        let mut faults = self.faults.lock().unwrap();
        faults.captures += 1;
        if faults.error_at == Some(faults.captures) {
            return Err(RegError::AccessDenied("capture".into()));
        }
        if faults.mutate_at == Some(faults.captures) {
            self.keys.lock().unwrap().get_mut(&roots[0]).unwrap().values = vec![raw(99)];
        }
        let mut state = CapturedState {
            roots: roots.to_vec(),
            keys: self
                .keys
                .lock()
                .unwrap()
                .values()
                .filter(|k| roots.iter().any(|r| k.path.is_within(r)))
                .cloned()
                .collect(),
            losses: UndoLossReport::default(),
        };
        if faults.incomplete {
            state.losses.unreadable_subtrees.push(UnreadableSubtree {
                path: roots[0].join(&[88]).unwrap(),
                reason: "access denied".into(),
            });
        }
        if faults.wrong_scope {
            state.roots = vec![path("Else")];
            state.keys.clear();
        }
        Ok(state)
    }
    fn restore_capabilities(&self) -> RestoreCapabilities {
        let faults = self.faults.lock().unwrap();
        let supported = !faults.no_metadata;
        RestoreCapabilities {
            acl: supported,
            last_write_time: supported && !faults.unstable_timestamps,
        }
    }
    fn set_value(&self, p: &CanonicalPath, value: &RawValue) -> RegResult<()> {
        self.write("set", |keys| {
            let key = keys
                .get_mut(p)
                .ok_or_else(|| RegError::NotFound(p.to_string()))?;
            key.values.retain(|v| v.name != value.name);
            key.values.push(value.clone());
            key.last_write_time = Some(if self.faults.lock().unwrap().unstable_timestamps {
                key.last_write_time.unwrap_or_default() + 1
            } else {
                101
            });
            Ok(())
        })
    }
    fn delete_value(&self, p: &CanonicalPath, name: &[u16]) -> RegResult<()> {
        self.write("delete_value", |keys| {
            keys.get_mut(p)
                .ok_or_else(|| RegError::NotFound(p.to_string()))?
                .values
                .retain(|v| v.name != name);
            Ok(())
        })
    }
    fn create_key(&self, p: &CanonicalPath) -> RegResult<()> {
        self.write("create", |keys| {
            if !p.parent().is_some_and(|parent| keys.contains_key(&parent)) {
                return Err(RegError::NotFound("parent".into()));
            }
            keys.insert(
                p.clone(),
                KeyImage {
                    path: p.clone(),
                    values: vec![],
                    acl: Some(vec![1]),
                    last_write_time: Some(101),
                    class_name: vec![],
                },
            );
            Ok(())
        })
    }
    fn delete_key_tree(&self, p: &CanonicalPath) -> RegResult<()> {
        self.write("delete", |keys| {
            keys.retain(|k, _| !k.is_within(p));
            Ok(())
        })
    }
    fn rename_key(&self, source: &CanonicalPath, target: &CanonicalPath) -> RegResult<()> {
        self.write("rename", |keys| {
            let mut moved = vec![];
            for key in keys.values().filter(|k| k.path.is_within(source)) {
                let mut key = key.clone();
                key.path = CanonicalPath {
                    subkey: [
                        target.subkey.as_slice(),
                        &key.path.subkey[source.subkey.len()..],
                    ]
                    .concat(),
                    ..target.clone()
                };
                moved.push(key);
            }
            keys.retain(|p, _| !p.is_within(source));
            for key in moved {
                keys.insert(key.path.clone(), key);
            }
            Ok(())
        })
    }
    fn restore(&self, state: &CapturedState) -> RegResult<()> {
        self.calls.lock().unwrap().push("restore");
        if self.faults.lock().unwrap().fail_restore {
            return Err(RegError::AccessDenied("restore".into()));
        }
        let mut keys = self.keys.lock().unwrap();
        keys.retain(|p, _| !state.roots.iter().any(|r| p.is_within(r)));
        for key in &state.keys {
            keys.insert(key.path.clone(), key.clone());
            if self.faults.lock().unwrap().unstable_timestamps {
                keys.get_mut(&key.path).unwrap().last_write_time = Some(105);
            }
            if self.faults.lock().unwrap().partial_restore {
                return Err(RegError::AccessDenied("partial restore".into()));
            }
            if self.faults.lock().unwrap().bad_metadata_restore {
                keys.get_mut(&key.path).unwrap().acl = Some(vec![99]);
            }
        }
        Ok(())
    }
}

pub(crate) fn operation() -> WriteOperation {
    WriteOperation::SetValue {
        path: path(r"Software\Acme"),
        value: raw(2),
    }
}
pub(crate) fn context(target: ApprovalTarget, tier: RiskTier) -> WriteContext {
    WriteContext {
        caller: CallerKind::Gui,
        origin: Origin::Human,
        expert_mode: ExpertMode::Enabled,
        confirmation: Some(Confirmation {
            target,
            tier,
            human_approval: Some("host-approved".into()),
            allow_lossy_undo: false,
        }),
    }
}
fn write_context(op: &WriteOperation) -> WriteContext {
    context(
        ApprovalTarget::Write(op.clone()),
        Shield::new().assess_all(op.paths()).tier,
    )
}
pub(crate) fn pipeline<'a>(
    b: &'a MemoryBackend,
    policy: &'a dyn CallerPolicy,
    journal: Journal,
) -> WritePipeline<'a> {
    let mut pipeline = WritePipeline::new(
        b,
        PathResolver {
            current_user_sid: "S-1-5-18".into(),
        },
        Shield::new(),
        policy,
        journal,
    );
    pipeline.set_read_only(false);
    pipeline
}
fn undo_context(id: u64, conflict: UndoConflictPolicy) -> WriteContext {
    context(ApprovalTarget::Undo { id, conflict }, RiskTier::T0)
}
fn recovery_context(id: u64, choice: RecoveryChoice, conflict: UndoConflictPolicy) -> WriteContext {
    context(
        ApprovalTarget::Recovery {
            id,
            choice,
            conflict,
        },
        RiskTier::T0,
    )
}

#[test]
fn missing_and_existing_targets_are_not_interchangeable() {
    let directory = Directory::new();
    let backend = MemoryBackend::seeded();
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&directory.0).unwrap(),
    );
    for op in [
        WriteOperation::SetValue {
            path: path("Missing"),
            value: raw(2),
        },
        WriteOperation::DeleteKey {
            path: path("Missing"),
        },
        WriteOperation::DeleteValue {
            path: path(r"Software\Acme"),
            name: vec![99],
        },
        WriteOperation::CreateKey {
            path: path(r"Software\Acme"),
        },
        WriteOperation::RenameKey {
            source: path(r"Software\Acme"),
            target: path(r"Software\Taken"),
        },
    ] {
        backend.insert(path(r"Software\Taken"), vec![]);
        assert!(matches!(
            p.execute(op.clone().into(), &write_context(&op)),
            Err(RegError::NotFound(_) | RegError::Conflict(_))
        ));
        assert!(p.journal().pending().is_none());
    }
}

#[test]
fn unknown_capture_is_not_treated_as_a_missing_key_even_with_loss_confirmation() {
    let directory = Directory::new();
    let backend = MemoryBackend::seeded();
    backend.faults.lock().unwrap().incomplete = true;
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&directory.0).unwrap(),
    );
    let op = WriteOperation::CreateKey {
        path: path(r"Software\Missing"),
    };
    let mut ctx = write_context(&op);
    ctx.confirmation.as_mut().unwrap().allow_lossy_undo = true;
    assert!(matches!(
        p.execute(op.into(), &ctx),
        Err(RegError::UnknownTarget(_))
    ));
}

#[test]
fn create_records_parent_timestamp_loss_and_preserves_existing_parent() {
    let directory = Directory::new();
    let backend = MemoryBackend::seeded();
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&directory.0).unwrap(),
    );
    let op = WriteOperation::CreateKey {
        path: path(r"Software\New"),
    };
    let id = p.execute(op.clone().into(), &write_context(&op)).unwrap();
    assert!(
        p.history()
            .get(id)
            .unwrap()
            .loss_report
            .last_write_time
            .contains(&path("Software"))
    );
    p.undo(
        id,
        UndoConflictPolicy::Abort,
        &undo_context(id, UndoConflictPolicy::Abort),
    )
    .unwrap();
    assert!(backend.keys.lock().unwrap().contains_key(&path("Software")));
}

#[test]
fn timestamp_only_conflict_and_backend_metadata_restore_failure_are_reported() {
    let directory = Directory::new();
    let backend = MemoryBackend::seeded();
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&directory.0).unwrap(),
    );
    let id = p
        .execute(operation().into(), &write_context(&operation()))
        .unwrap();
    backend
        .keys
        .lock()
        .unwrap()
        .get_mut(&path(r"Software\Acme"))
        .unwrap()
        .last_write_time = Some(999);
    assert!(matches!(
        p.undo(
            id,
            UndoConflictPolicy::Abort,
            &undo_context(id, UndoConflictPolicy::Abort)
        ),
        Err(RegError::Conflict(_))
    ));
    backend.faults.lock().unwrap().bad_metadata_restore = true;
    assert!(matches!(
        p.undo(
            id,
            UndoConflictPolicy::ForceUndo,
            &undo_context(id, UndoConflictPolicy::ForceUndo)
        ),
        Err(RegError::Conflict(_))
    ));
    assert!(p.journal().pending().is_some());
    assert_eq!(p.history().len(), 1);
}

#[test]
fn partial_restore_can_be_recovered_explicitly_after_restart() {
    let directory = Directory::new();
    let backend = MemoryBackend::seeded();
    backend.insert(path(r"Software\Acme\Child"), vec![raw(3)]);
    let original = backend.keys.lock().unwrap().clone();
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&directory.0).unwrap(),
    );
    let op = WriteOperation::DeleteKey {
        path: path(r"Software\Acme"),
    };
    let id = p.execute(op.clone().into(), &write_context(&op)).unwrap();
    backend.faults.lock().unwrap().partial_restore = true;
    assert!(
        p.undo(
            id,
            UndoConflictPolicy::Abort,
            &undo_context(id, UndoConflictPolicy::Abort)
        )
        .is_err()
    );
    let pending = p.journal().pending().unwrap().entry.id;
    drop(p);
    backend.faults.lock().unwrap().partial_restore = false;
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&directory.0).unwrap(),
    );
    let choice = RecoveryChoice::Complete;
    assert!(matches!(
        p.recover(
            choice,
            UndoConflictPolicy::Abort,
            &recovery_context(pending, choice, UndoConflictPolicy::Abort)
        ),
        Err(RegError::Conflict(_))
    ));
    p.recover(
        choice,
        UndoConflictPolicy::ForceUndo,
        &recovery_context(pending, choice, UndoConflictPolicy::ForceUndo),
    )
    .unwrap();
    assert_eq!(*backend.keys.lock().unwrap(), original);
    assert!(p.history().is_empty());
}

#[test]
fn torn_completion_keeps_preimage_recoverable() {
    use std::io::Write;
    let directory = Directory::new();
    let backend = MemoryBackend::seeded();
    backend.faults.lock().unwrap().fail_write_after = true;
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&directory.0).unwrap(),
    );
    assert!(
        p.execute(operation().into(), &write_context(&operation()))
            .is_err()
    );
    let id = p.journal().pending().unwrap().entry.id;
    let file = p.journal().path().to_owned();
    drop(p);
    std::fs::OpenOptions::new()
        .append(true)
        .open(&file)
        .unwrap()
        .write_all(b"{\"version\":1,")
        .unwrap();
    assert!(Journal::open(&directory.0).is_err());
    assert_eq!(Journal::repair_torn_tail(&directory.0).unwrap(), 13);
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&directory.0).unwrap(),
    );
    p.recover(
        RecoveryChoice::Complete,
        UndoConflictPolicy::Abort,
        &recovery_context(id, RecoveryChoice::Complete, UndoConflictPolicy::Abort),
    )
    .unwrap();
    assert_eq!(p.history().len(), 1);
}

#[test]
fn postimage_mismatch_keeps_a_pending_entry_instead_of_false_success() {
    let directory = Directory::new();
    let backend = MemoryBackend::seeded();
    backend.faults.lock().unwrap().mutate_at = Some(3);
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&directory.0).unwrap(),
    );
    assert!(matches!(
        p.execute(operation().into(), &write_context(&operation())),
        Err(RegError::Conflict(_))
    ));
    assert!(p.history().is_empty());
    assert!(p.journal().pending().is_some());
}

#[test]
fn recovery_rechecks_after_its_own_durable_preimage() {
    let directory = Directory::new();
    let backend = MemoryBackend::seeded();
    backend.faults.lock().unwrap().fail_write_before = true;
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&directory.0).unwrap(),
    );
    assert!(
        p.execute(operation().into(), &write_context(&operation()))
            .is_err()
    );
    let id = p.journal().pending().unwrap().entry.id;
    backend.faults.lock().unwrap().mutate_at = Some(4);
    assert!(matches!(
        p.recover(
            RecoveryChoice::Complete,
            UndoConflictPolicy::Abort,
            &recovery_context(id, RecoveryChoice::Complete, UndoConflictPolicy::Abort)
        ),
        Err(RegError::Conflict(_))
    ));
    assert!(!backend.calls.lock().unwrap().contains(&"restore"));
}

#[test]
fn all_mutations_round_trip_and_rebuild_history_from_disk() {
    for op in [
        operation(),
        WriteOperation::DeleteValue {
            path: path(r"Software\Acme"),
            name: raw(1).name,
        },
        WriteOperation::CreateKey {
            path: path(r"Software\New"),
        },
        WriteOperation::DeleteKey {
            path: path(r"Software\Acme"),
        },
        WriteOperation::RenameKey {
            source: path(r"Software\Acme"),
            target: path(r"Software\Renamed"),
        },
    ] {
        let directory = Directory::new();
        let backend = MemoryBackend::seeded();
        backend.insert(
            path(r"Software\Acme\Child"),
            vec![RawValue {
                name: vec![0],
                data: RegValueData::Sz(vec![0xD800, 0, 96]),
            }],
        );
        let initial = backend.keys.lock().unwrap().clone();
        let mut p = pipeline(
            &backend,
            &DefaultCallerPolicy,
            Journal::open(&directory.0).unwrap(),
        );
        let id = p.execute(op.clone().into(), &write_context(&op)).unwrap();
        assert_eq!(p.history().len(), 1);
        assert_eq!(p.journal().audits().len(), 1);
        assert!(p.journal().pending().is_none());
        drop(p);
        let mut p = pipeline(
            &backend,
            &DefaultCallerPolicy,
            Journal::open(&directory.0).unwrap(),
        );
        assert_eq!(p.history().get(id).unwrap().operation, op);
        p.undo(
            id,
            UndoConflictPolicy::Abort,
            &undo_context(id, UndoConflictPolicy::Abort),
        )
        .unwrap();
        assert_eq!(*backend.keys.lock().unwrap(), initial);
        assert!(p.history().is_empty());
        drop(p);
        let journal = Journal::open(&directory.0).unwrap();
        assert!(journal.history().is_empty());
        assert_eq!(journal.audits().len(), 2);
    }
}

struct DenyPolicy;
impl CallerPolicy for DenyPolicy {
    fn check(&self, _: &WriteContext, _: &RiskAssessment) -> RegResult<()> {
        Err(RegError::PolicyDenied("test policy".into()))
    }
}

#[test]
fn priority_is_readonly_then_t0_ai_then_policy_then_confirmation() {
    let directory = Directory::new();
    let backend = MemoryBackend::seeded();
    let op = WriteOperation::DeleteKey { path: path("SAM") };
    let mut ctx = write_context(&op);
    ctx.caller = CallerKind::Mcp;
    ctx.confirmation = None;
    let mut p = pipeline(&backend, &DenyPolicy, Journal::open(&directory.0).unwrap());
    p.set_read_only(true);
    assert!(matches!(
        p.execute(op.clone().into(), &ctx),
        Err(RegError::ReadOnlyLocked)
    ));
    p.set_read_only(false);
    assert!(matches!(
        p.execute(op.clone().into(), &ctx),
        Err(RegError::HighRiskBlocked(_))
    ));
    ctx.caller = CallerKind::Gui;
    assert!(matches!(
        p.execute(op.into(), &ctx),
        Err(RegError::PolicyDenied(_))
    ));
    drop(p);
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&directory.0).unwrap(),
    );
    assert!(matches!(
        p.execute(operation().into(), &ctx),
        Err(RegError::ConfirmationRequired(_))
    ));
    assert!(backend.calls.lock().unwrap().is_empty());
}

#[test]
fn ai_origin_is_not_laundered_through_any_caller_or_human_approval() {
    let directory = Directory::new();
    let backend = MemoryBackend::seeded();
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&directory.0).unwrap(),
    );
    let op = WriteOperation::DeleteKey { path: path("SAM") };
    for caller in [
        CallerKind::Gui,
        CallerKind::Cli,
        CallerKind::Mcp,
        CallerKind::Recipe,
        CallerKind::Import,
    ] {
        let mut ctx = write_context(&op);
        ctx.caller = caller;
        ctx.origin = Origin::Ai;
        assert!(matches!(
            p.execute(op.clone().into(), &ctx),
            Err(RegError::HighRiskBlocked(_))
        ));
    }
    assert!(backend.calls.lock().unwrap().is_empty());
}

#[test]
fn t1_ai_needs_human_approval_and_t0_human_needs_expert_mode() {
    let directory = Directory::new();
    let backend = MemoryBackend::seeded();
    let key = path(r"Software\Microsoft\Windows\CurrentVersion\Run");
    backend.insert(key.clone(), vec![raw(1)]);
    let op = WriteOperation::SetValue {
        path: key,
        value: raw(2),
    };
    let mut ctx = write_context(&op);
    ctx.caller = CallerKind::Mcp;
    ctx.confirmation.as_mut().unwrap().human_approval = None;
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&directory.0).unwrap(),
    );
    assert!(matches!(
        p.execute(op.clone().into(), &ctx),
        Err(RegError::ConfirmationRequired(_))
    ));
    ctx.confirmation.as_mut().unwrap().human_approval = Some("approval 42".into());
    p.execute(op.into(), &ctx).unwrap();
    let op = WriteOperation::DeleteKey { path: path("SAM") };
    let mut ctx = write_context(&op);
    ctx.expert_mode = ExpertMode::Disabled;
    assert!(matches!(
        p.execute(op.into(), &ctx),
        Err(RegError::PolicyDenied(_))
    ));
}

#[test]
fn approvals_bind_operation_risk_and_force_choice() {
    let directory = Directory::new();
    let backend = MemoryBackend::seeded();
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&directory.0).unwrap(),
    );
    let mut ctx = write_context(&operation());
    let other = WriteOperation::DeleteKey {
        path: path(r"Software\Acme"),
    };
    assert!(matches!(
        p.execute(other.into(), &ctx),
        Err(RegError::ConfirmationRequired(_))
    ));
    let t1 = WriteOperation::DeleteKey {
        path: path(r"Software\Classes"),
    };
    ctx.confirmation.as_mut().unwrap().target = ApprovalTarget::Write(t1.clone());
    assert!(matches!(
        p.execute(t1.into(), &ctx),
        Err(RegError::ConfirmationRequired(_))
    ));
    let id = p
        .execute(operation().into(), &write_context(&operation()))
        .unwrap();
    assert!(matches!(
        p.undo(
            id,
            UndoConflictPolicy::ForceUndo,
            &undo_context(id, UndoConflictPolicy::Abort)
        ),
        Err(RegError::ConfirmationRequired(_))
    ));
}

#[test]
fn normalized_display_path_and_rename_target_are_checked() {
    let directory = Directory::new();
    let backend = MemoryBackend::seeded();
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&directory.0).unwrap(),
    );
    let request = WriteRequest::SetValue {
        path: PathInput::Display {
            text: r"Registry::HKEY_LOCAL_MACHINE\Software\Acme".into(),
            view: RegView::Bits64,
        },
        value: raw(2),
    };
    p.execute(request, &write_context(&operation())).unwrap();
    let request = WriteRequest::RenameKey {
        source: PathInput::Canonical(path(r"Software\Acme")),
        target: PathInput::Canonical(path(r"Software\Classes")),
    };
    let op = p.normalize(request.clone()).unwrap();
    let mut ctx = write_context(&op);
    ctx.caller = CallerKind::Mcp;
    ctx.confirmation.as_mut().unwrap().human_approval = None;
    assert!(matches!(
        p.execute(request, &ctx),
        Err(RegError::ConfirmationRequired(_))
    ));
    let invalid = WriteOperation::RenameKey {
        source: path(r"Software\Acme"),
        target: path(r"SYSTEM\Acme"),
    };
    assert!(p.normalize(invalid.into()).is_err());
}

#[test]
fn prewrite_race_aborts_without_backend_mutation_and_is_audited() {
    let directory = Directory::new();
    let backend = MemoryBackend::seeded();
    backend.faults.lock().unwrap().mutate_at = Some(2);
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&directory.0).unwrap(),
    );
    assert!(matches!(
        p.execute(operation().into(), &write_context(&operation())),
        Err(RegError::Conflict(_))
    ));
    assert_eq!(*backend.calls.lock().unwrap(), ["capture", "capture"]);
    assert!(p.journal().pending().is_none());
    assert_eq!(p.journal().audits()[0].outcome, FinishOutcome::Aborted);
    assert!(p.history().is_empty());
}

#[test]
fn successful_write_has_capture_recheck_mutate_postimage_order() {
    let directory = Directory::new();
    let backend = MemoryBackend::seeded();
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&directory.0).unwrap(),
    );
    p.execute(operation().into(), &write_context(&operation()))
        .unwrap();
    assert_eq!(
        *backend.calls.lock().unwrap(),
        ["capture", "capture", "set", "capture"]
    );
}

#[test]
fn capture_errors_propagate_before_and_after_prepare() {
    for at in [1, 2, 3] {
        let directory = Directory::new();
        let backend = MemoryBackend::seeded();
        backend.faults.lock().unwrap().error_at = Some(at);
        let mut p = pipeline(
            &backend,
            &DefaultCallerPolicy,
            Journal::open(&directory.0).unwrap(),
        );
        assert!(matches!(
            p.execute(operation().into(), &write_context(&operation())),
            Err(RegError::AccessDenied(_))
        ));
        assert_eq!(p.journal().pending().is_some(), at > 1);
        assert!(p.history().is_empty());
        assert_eq!(backend.calls.lock().unwrap().contains(&"set"), at == 3);
    }
}

#[test]
fn undo_conflicts_abort_skip_or_force_without_losing_history() {
    let directory = Directory::new();
    let backend = MemoryBackend::seeded();
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&directory.0).unwrap(),
    );
    let id = p
        .execute(operation().into(), &write_context(&operation()))
        .unwrap();
    backend
        .keys
        .lock()
        .unwrap()
        .get_mut(&path(r"Software\Acme"))
        .unwrap()
        .values = vec![raw(3)];
    assert!(matches!(
        p.undo(
            id,
            UndoConflictPolicy::Abort,
            &undo_context(id, UndoConflictPolicy::Abort)
        ),
        Err(RegError::Conflict(_))
    ));
    assert_eq!(
        p.undo(
            id,
            UndoConflictPolicy::Skip,
            &undo_context(id, UndoConflictPolicy::Skip)
        )
        .unwrap(),
        UndoOutcome::Skipped(id)
    );
    assert_eq!(p.history().len(), 1);
    p.undo(
        id,
        UndoConflictPolicy::ForceUndo,
        &undo_context(id, UndoConflictPolicy::ForceUndo),
    )
    .unwrap();
    assert_eq!(
        backend.keys.lock().unwrap()[&path(r"Software\Acme")].values,
        vec![raw(1)]
    );
    assert!(p.journal().audits().last().unwrap().forced);
}

#[test]
fn force_undo_still_rechecks_for_a_race_after_journaling() {
    let directory = Directory::new();
    let backend = MemoryBackend::seeded();
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&directory.0).unwrap(),
    );
    let id = p
        .execute(operation().into(), &write_context(&operation()))
        .unwrap();
    backend.faults.lock().unwrap().mutate_at = Some(5);
    assert!(matches!(
        p.undo(
            id,
            UndoConflictPolicy::ForceUndo,
            &undo_context(id, UndoConflictPolicy::ForceUndo)
        ),
        Err(RegError::Conflict(_))
    ));
    assert!(!backend.calls.lock().unwrap().contains(&"restore"));
    assert_eq!(p.history().len(), 1);
}

#[test]
fn restart_recovers_failures_before_or_after_backend_side_effects() {
    for after_mutation in [false, true] {
        for choice in [RecoveryChoice::Complete, RecoveryChoice::Rollback] {
            let directory = Directory::new();
            let backend = MemoryBackend::seeded();
            {
                let mut f = backend.faults.lock().unwrap();
                f.fail_write_before = !after_mutation;
                f.fail_write_after = after_mutation;
            }
            let mut p = pipeline(
                &backend,
                &DefaultCallerPolicy,
                Journal::open(&directory.0).unwrap(),
            );
            assert!(
                p.execute(operation().into(), &write_context(&operation()))
                    .is_err()
            );
            assert!(p.history().is_empty());
            assert!(matches!(
                p.execute(operation().into(), &write_context(&operation())),
                Err(RegError::RecoveryRequired)
            ));
            let id = p.journal().pending().unwrap().entry.id;
            drop(p);
            *backend.faults.lock().unwrap() = Faults::default();
            let mut p = pipeline(
                &backend,
                &DefaultCallerPolicy,
                Journal::open(&directory.0).unwrap(),
            );
            p.recover(
                choice,
                UndoConflictPolicy::Abort,
                &recovery_context(id, choice, UndoConflictPolicy::Abort),
            )
            .unwrap();
            assert!(p.journal().pending().is_none());
            let expected = if choice == RecoveryChoice::Complete {
                2
            } else {
                1
            };
            assert_eq!(
                backend.keys.lock().unwrap()[&path(r"Software\Acme")].values,
                vec![raw(expected)]
            );
            assert_eq!(
                p.history().len(),
                usize::from(choice == RecoveryChoice::Complete)
            );
        }
    }
}

#[test]
fn failed_undo_is_recoverable_and_only_completed_undo_pops_history() {
    for choice in [RecoveryChoice::Complete, RecoveryChoice::Rollback] {
        let directory = Directory::new();
        let backend = MemoryBackend::seeded();
        let mut p = pipeline(
            &backend,
            &DefaultCallerPolicy,
            Journal::open(&directory.0).unwrap(),
        );
        let id = p
            .execute(operation().into(), &write_context(&operation()))
            .unwrap();
        backend.faults.lock().unwrap().fail_restore = true;
        assert!(
            p.undo(
                id,
                UndoConflictPolicy::Abort,
                &undo_context(id, UndoConflictPolicy::Abort)
            )
            .is_err()
        );
        assert_eq!(p.history().len(), 1);
        let pending = p.journal().pending().unwrap().entry.id;
        drop(p);
        backend.faults.lock().unwrap().fail_restore = false;
        let mut p = pipeline(
            &backend,
            &DefaultCallerPolicy,
            Journal::open(&directory.0).unwrap(),
        );
        p.recover(
            choice,
            UndoConflictPolicy::Abort,
            &recovery_context(pending, choice, UndoConflictPolicy::Abort),
        )
        .unwrap();
        assert_eq!(
            p.history().len(),
            usize::from(choice == RecoveryChoice::Rollback)
        );
    }
}

#[test]
fn recovery_conflict_and_recovery_attempt_survive_another_restart() {
    let directory = Directory::new();
    let backend = MemoryBackend::seeded();
    backend.faults.lock().unwrap().fail_write_before = true;
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&directory.0).unwrap(),
    );
    assert!(
        p.execute(operation().into(), &write_context(&operation()))
            .is_err()
    );
    let id = p.journal().pending().unwrap().entry.id;
    backend
        .keys
        .lock()
        .unwrap()
        .get_mut(&path(r"Software\Acme"))
        .unwrap()
        .values = vec![raw(99)];
    let choice = RecoveryChoice::Rollback;
    assert!(matches!(
        p.recover(
            choice,
            UndoConflictPolicy::Abort,
            &recovery_context(id, choice, UndoConflictPolicy::Abort)
        ),
        Err(RegError::Conflict(_))
    ));
    assert_eq!(
        p.recover(
            choice,
            UndoConflictPolicy::Skip,
            &recovery_context(id, choice, UndoConflictPolicy::Skip)
        )
        .unwrap(),
        UndoOutcome::Skipped(id)
    );
    backend.faults.lock().unwrap().fail_restore = true;
    assert!(
        p.recover(
            choice,
            UndoConflictPolicy::ForceUndo,
            &recovery_context(id, choice, UndoConflictPolicy::ForceUndo)
        )
        .is_err()
    );
    assert!(p.journal().pending().unwrap().recovery.is_some());
    drop(p);
    backend.faults.lock().unwrap().fail_restore = false;
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&directory.0).unwrap(),
    );
    p.recover(
        choice,
        UndoConflictPolicy::Abort,
        &recovery_context(id, choice, UndoConflictPolicy::Abort),
    )
    .unwrap();
    assert_eq!(
        backend.keys.lock().unwrap()[&path(r"Software\Acme")].values,
        vec![raw(1)]
    );
}

#[test]
fn recovery_and_undo_do_not_bypass_readonly_or_ai_shields() {
    let directory = Directory::new();
    let backend = MemoryBackend::seeded();
    backend.insert(path("SAM"), vec![raw(1)]);
    let op = WriteOperation::DeleteKey { path: path("SAM") };
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&directory.0).unwrap(),
    );
    let id = p
        .execute(
            op.into(),
            &write_context(&WriteOperation::DeleteKey { path: path("SAM") }),
        )
        .unwrap();
    let mut ctx = undo_context(id, UndoConflictPolicy::Abort);
    ctx.caller = CallerKind::Mcp;
    p.set_read_only(true);
    assert!(matches!(
        p.undo(id, UndoConflictPolicy::Abort, &ctx),
        Err(RegError::ReadOnlyLocked)
    ));
    p.set_read_only(false);
    assert!(matches!(
        p.undo(id, UndoConflictPolicy::Abort, &ctx),
        Err(RegError::HighRiskBlocked(_))
    ));
    backend.faults.lock().unwrap().fail_restore = true;
    assert!(
        p.undo(
            id,
            UndoConflictPolicy::Abort,
            &undo_context(id, UndoConflictPolicy::Abort)
        )
        .is_err()
    );
    let pending = p.journal().pending().unwrap().entry.id;
    let mut ctx = recovery_context(pending, RecoveryChoice::Complete, UndoConflictPolicy::Abort);
    ctx.caller = CallerKind::Mcp;
    assert!(matches!(
        p.recover(RecoveryChoice::Complete, UndoConflictPolicy::Abort, &ctx),
        Err(RegError::HighRiskBlocked(_))
    ));
    p.set_read_only(true);
    assert!(matches!(
        p.recover(RecoveryChoice::Complete, UndoConflictPolicy::Abort, &ctx),
        Err(RegError::ReadOnlyLocked)
    ));
}

#[test]
fn large_trees_require_loss_confirmation_and_keep_a_durable_marker() {
    let directory = Directory::new();
    let backend = MemoryBackend::seeded();
    for index in 0..10_000 {
        backend.insert(path(&format!(r"Software\Acme\K{index}")), vec![]);
    }
    let op = WriteOperation::DeleteKey {
        path: path(r"Software\Acme"),
    };
    let mut ctx = write_context(&op);
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&directory.0).unwrap(),
    );
    assert!(matches!(
        p.execute(op.clone().into(), &ctx),
        Err(RegError::LossyUndoConfirmationRequired)
    ));
    assert!(p.journal().pending().is_none());
    ctx.confirmation.as_mut().unwrap().allow_lossy_undo = true;
    let id = p.execute(op.into(), &ctx).unwrap();
    assert!(p.history().get(id).unwrap().large_subtree);
    assert_eq!(p.history().get(id).unwrap().before.size().keys, 10_001);
}

#[test]
fn metadata_loss_is_explicit_and_unreadable_subtrees_need_confirmation() {
    let directory = Directory::new();
    let backend = MemoryBackend::seeded();
    {
        let mut f = backend.faults.lock().unwrap();
        f.no_metadata = true;
        f.incomplete = true;
    }
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&directory.0).unwrap(),
    );
    let mut ctx = write_context(&operation());
    assert!(matches!(
        p.execute(operation().into(), &ctx),
        Err(RegError::LossyUndoConfirmationRequired)
    ));
    ctx.confirmation.as_mut().unwrap().allow_lossy_undo = true;
    let id = p.execute(operation().into(), &ctx).unwrap();
    let losses = &p.history().get(id).unwrap().loss_report;
    assert_eq!(losses.acl, [path(r"Software\Acme")]);
    assert_eq!(losses.last_write_time, losses.acl);
    assert_eq!(losses.unreadable_subtrees.len(), 1);
}

#[test]
fn wrong_backend_scope_is_an_error_not_a_missing_target() {
    let directory = Directory::new();
    let backend = MemoryBackend::seeded();
    backend.faults.lock().unwrap().wrong_scope = true;
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&directory.0).unwrap(),
    );
    assert!(matches!(
        p.execute(operation().into(), &write_context(&operation())),
        Err(RegError::Conflict(_))
    ));
    assert!(p.journal().pending().is_none());
}

#[test]
fn journal_is_exclusively_locked_and_raw_utf16_is_structured() {
    let directory = Directory::new();
    let backend = MemoryBackend::seeded();
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&directory.0).unwrap(),
    );
    assert!(Journal::open(&directory.0).is_err());
    p.execute(operation().into(), &write_context(&operation()))
        .unwrap();
    let log = p.journal().path().to_owned();
    drop(p);
    let text = fs::read_to_string(log).unwrap();
    assert!(text.contains("[57343,0]"));
    assert_eq!(text.lines().count(), 2);
    assert!(text.ends_with('\n'));
}

#[test]
fn torn_tail_requires_explicit_repair_and_complete_corruption_is_never_skipped() {
    let directory = Directory::new();
    let log = directory.0.join("undo.jsonl");
    fs::write(&log, b"{\"version\":1").unwrap();
    assert!(matches!(
        Journal::open(&directory.0),
        Err(RegError::InvalidJournal(_))
    ));
    assert_eq!(Journal::repair_torn_tail(&directory.0).unwrap(), 12);
    assert!(Journal::open(&directory.0).unwrap().history().is_empty());
    fs::write(&log, b"not json\n").unwrap();
    assert_eq!(Journal::repair_torn_tail(&directory.0).unwrap(), 0);
    assert!(matches!(
        Journal::open(&directory.0),
        Err(RegError::InvalidJournal(_))
    ));
}

#[test]
fn malformed_log_state_transitions_are_rejected() {
    let directory = Directory::new();
    let backend = MemoryBackend::seeded();
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&directory.0).unwrap(),
    );
    p.execute(operation().into(), &write_context(&operation()))
        .unwrap();
    let file = p.journal().path().to_owned();
    drop(p);
    let original = fs::read_to_string(&file).unwrap();
    let lines: Vec<_> = original.lines().collect();
    for text in [
        format!("{}\n", lines[1]),
        format!("{}\n{}\n", lines[0], lines[0]),
        original.replace("\"version\":1", "\"version\":2"),
    ] {
        fs::write(&file, text).unwrap();
        assert!(matches!(
            Journal::open(&directory.0),
            Err(RegError::InvalidJournal(_))
        ));
    }
}

// Leave a durable intent with its data already restored but no final capture.
fn interrupt_applied_restore(
    backend: &MemoryBackend,
    directory: &Directory,
    choice: RecoveryChoice,
) -> u64 {
    let mut p = pipeline(
        backend,
        &DefaultCallerPolicy,
        Journal::open(&directory.0).unwrap(),
    );
    let abort = UndoConflictPolicy::Abort;
    let op = WriteOperation::DeleteKey {
        path: path(r"Software\Acme"),
    };
    backend.faults.lock().unwrap().fail_write_after = choice == RecoveryChoice::Rollback;
    let write = p.execute(op.clone().into(), &write_context(&op));
    {
        let mut faults = backend.faults.lock().unwrap();
        faults.fail_write_after = false;
        faults.error_at = Some(faults.captures + 3);
    }
    let result = match choice {
        RecoveryChoice::Complete => {
            let id = write.unwrap();
            p.undo(id, abort, &undo_context(id, abort))
        }
        RecoveryChoice::Rollback => {
            assert!(write.is_err());
            let id = p.journal().pending().unwrap().entry.id;
            p.recover(choice, abort, &recovery_context(id, choice, abort))
        }
    };
    assert!(matches!(result, Err(RegError::AccessDenied(ref s)) if s == "capture"));
    assert_eq!(
        backend.keys.lock().unwrap()[&path(r"Software\Acme")].values,
        vec![raw(1)]
    );
    p.journal().pending().unwrap().entry.id
}

#[test]
fn applied_restore_retries_only_finish_the_journal() {
    for choice in [RecoveryChoice::Complete, RecoveryChoice::Rollback] {
        for drift in [false, true] {
            let dir = Directory::new();
            let backend = MemoryBackend::seeded();
            backend.insert(path(r"Software\Acme\Child"), vec![raw(3)]);
            backend.faults.lock().unwrap().unstable_timestamps = drift;
            let id = interrupt_applied_restore(&backend, &dir, choice);
            let expected = backend.keys.lock().unwrap().clone();
            assert_eq!(
                expected[&path(r"Software\Acme")].last_write_time,
                Some(if drift { 105 } else { 100 })
            );
            backend.faults.lock().unwrap().fail_restore = true;
            let mut p = pipeline(
                &backend,
                &DefaultCallerPolicy,
                Journal::open(&dir.0).unwrap(),
            );
            let abort = UndoConflictPolicy::Abort;
            p.recover(choice, abort, &recovery_context(id, choice, abort))
                .unwrap();
            drop(p);
            let reopened = Journal::open(&dir.0).unwrap();
            assert!(reopened.pending().is_none());
            assert!(reopened.history().is_empty());
            assert_eq!(*backend.keys.lock().unwrap(), expected);
            assert_eq!(
                backend
                    .calls
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|&&call| call == "restore")
                    .count(),
                1
            );
        }
    }
}

#[test]
fn applied_restore_retries_reject_changed_or_unknown_metadata() {
    for choice in [RecoveryChoice::Complete, RecoveryChoice::Rollback] {
        for problem in [
            "acl",
            "missing_acl",
            "missing_time",
            "supported_time",
            "unreadable",
            "value",
        ] {
            let dir = Directory::new();
            let backend = MemoryBackend::seeded();
            let child = path(r"Software\Acme\Child");
            backend.insert(child.clone(), vec![raw(3)]);
            backend.faults.lock().unwrap().unstable_timestamps = problem != "supported_time";
            let id = interrupt_applied_restore(&backend, &dir, choice);
            {
                let mut keys = backend.keys.lock().unwrap();
                let key = keys.get_mut(&child).unwrap();
                match problem {
                    "acl" => key.acl = Some(vec![8]),
                    "missing_acl" => key.acl = None,
                    "missing_time" => key.last_write_time = None,
                    "supported_time" => key.last_write_time = Some(999),
                    "unreadable" => backend.faults.lock().unwrap().incomplete = true,
                    "value" => key.values = vec![raw(8)],
                    _ => unreachable!(),
                }
            }
            let mut p = pipeline(
                &backend,
                &DefaultCallerPolicy,
                Journal::open(&dir.0).unwrap(),
            );
            let abort = UndoConflictPolicy::Abort;
            let skip = UndoConflictPolicy::Skip;
            let unchanged = backend.keys.lock().unwrap().clone();
            let calls = backend.calls.lock().unwrap().len();
            assert!(
                matches!(
                    p.recover(choice, abort, &recovery_context(id, choice, abort)),
                    Err(RegError::Conflict(_))
                ),
                "{choice:?} {problem}"
            );
            assert_eq!(
                p.recover(choice, skip, &recovery_context(id, choice, skip))
                    .unwrap(),
                UndoOutcome::Skipped(id)
            );
            assert!(p.journal().pending().is_some());
            assert_eq!(*backend.keys.lock().unwrap(), unchanged);
            assert!(!backend.calls.lock().unwrap()[calls..].contains(&"restore"));
        }
    }
}

#[test]
fn applied_restore_retries_do_not_hide_a_race_after_the_intent() {
    for capture in [2, 3] {
        let dir = Directory::new();
        let backend = MemoryBackend::seeded();
        backend.faults.lock().unwrap().unstable_timestamps = true;
        let choice = RecoveryChoice::Complete;
        let id = interrupt_applied_restore(&backend, &dir, choice);
        {
            let mut faults = backend.faults.lock().unwrap();
            faults.mutate_at = Some(faults.captures + capture);
        }
        let mut p = pipeline(
            &backend,
            &DefaultCallerPolicy,
            Journal::open(&dir.0).unwrap(),
        );
        let abort = UndoConflictPolicy::Abort;
        let calls = backend.calls.lock().unwrap().len();
        assert!(matches!(
            p.recover(choice, abort, &recovery_context(id, choice, abort)),
            Err(RegError::Conflict(_))
        ));
        assert!(p.journal().pending().is_some());
        assert!(!backend.calls.lock().unwrap()[calls..].contains(&"restore"));
    }
}

#[test]
fn applied_restore_retries_do_not_treat_identical_unknowns_as_proof() {
    for missing_acl in [false, true] {
        let dir = Directory::new();
        let backend = MemoryBackend::seeded();
        if missing_acl {
            backend
                .keys
                .lock()
                .unwrap()
                .get_mut(&path(r"Software\Acme"))
                .unwrap()
                .acl = None;
        } else {
            backend.faults.lock().unwrap().incomplete = true;
        }
        let mut p = pipeline(
            &backend,
            &DefaultCallerPolicy,
            Journal::open(&dir.0).unwrap(),
        );
        let op = operation();
        let mut ctx = write_context(&op);
        ctx.confirmation.as_mut().unwrap().allow_lossy_undo = true;
        backend.faults.lock().unwrap().fail_write_before = true;
        assert!(p.execute(op.into(), &ctx).is_err());
        let id = p.journal().pending().unwrap().entry.id;
        let (_, recognized) = p.review_recovery().unwrap();
        assert!(
            !recognized,
            "incomplete ACL/subtree is not a recognized state"
        );
        let choice = RecoveryChoice::Rollback;
        let abort = UndoConflictPolicy::Abort;
        let mut recovery = recovery_context(id, choice, abort);
        recovery.confirmation.as_mut().unwrap().allow_lossy_undo = true;
        assert!(matches!(
            p.recover(choice, abort, &recovery),
            Err(RegError::Conflict(_))
        ));
        assert!(p.journal().pending().is_some());
        assert!(!backend.calls.lock().unwrap().contains(&"restore"));
    }
}
