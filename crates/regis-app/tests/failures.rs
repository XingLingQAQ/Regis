mod common;
use common::*;
use regis_app::journal::WriteSession;
use regis_core::{
    CanonicalPath, RegBackend, RegError, RegResult,
    backend::RestoreCapabilities,
    model::TargetStatus,
    tx::{CapturedState, RawValue, WriteOperation},
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
struct Interrupted {
    memory: Arc<regis_backend::MemoryBackend>,
    fail: AtomicBool,
}
impl RegBackend for Interrupted {
    fn target_status(&self, p: &CanonicalPath) -> RegResult<TargetStatus> {
        self.memory.target_status(p)
    }
    fn capture(&self, p: &[CanonicalPath]) -> RegResult<CapturedState> {
        self.memory.capture(p)
    }
    fn restore_capabilities(&self) -> RestoreCapabilities {
        self.memory.restore_capabilities()
    }
    fn set_value(&self, p: &CanonicalPath, v: &RawValue) -> RegResult<()> {
        self.memory.set_value(p, v)?;
        if self.fail.swap(false, Ordering::SeqCst) {
            return Err(RegError::Conflict("injected failure after mutation".into()));
        }
        Ok(())
    }
    fn delete_value(&self, p: &CanonicalPath, n: &[u16]) -> RegResult<()> {
        self.memory.delete_value(p, n)
    }
    fn create_key(&self, p: &CanonicalPath) -> RegResult<()> {
        self.memory.create_key(p)
    }
    fn delete_key_tree(&self, p: &CanonicalPath) -> RegResult<()> {
        self.memory.delete_key_tree(p)
    }
    fn rename_key(&self, p: &CanonicalPath, t: &CanonicalPath) -> RegResult<()> {
        self.memory.rename_key(p, t)
    }
    fn restore(&self, s: &CapturedState) -> RegResult<()> {
        self.memory.restore(s)
    }
}
#[test]
fn interrupted_write_requires_explicit_disk_recovery_after_reopen() {
    use regis_core::{RegReadBackend, journal::RecoveryChoice, pipeline::CallerKind};
    let fixture = Fixture::new();
    let backend = Interrupted {
        memory: fixture.memory.clone(),
        fail: AtomicBool::new(true),
    };
    let mut session = WriteSession::open(&backend, SID.into(), &fixture.directory.0).unwrap();
    session.pipeline.set_read_only(false);
    let op = WriteOperation::SetValue {
        path: path(),
        value: value(8),
    };
    assert!(session.execute(op.clone(), CallerKind::Gui, false).is_err());
    assert!(session.pipeline.journal().pending().is_some());
    assert!(matches!(
        session.execute(op, CallerKind::Gui, false),
        Err(RegError::RecoveryRequired)
    ));
    drop(session);
    let mut session = WriteSession::open(&backend, SID.into(), &fixture.directory.0).unwrap();
    assert!(session.recover(RecoveryChoice::Rollback, false).is_err());
    session.pipeline.set_read_only(false);
    session.recover(RecoveryChoice::Rollback, false).unwrap();
    assert_eq!(
        fixture.memory.read_value(&path(), &value(0).name).unwrap(),
        value(1)
    );
    assert!(session.pipeline.journal().pending().is_none());
}
#[test]
fn startup_exposes_pending_recovery_and_readonly_still_blocks_it() {
    use regis_app::controller::{AppController, HostAction};
    use regis_core::{RegReadBackend, journal::RecoveryChoice, pipeline::CallerKind};
    for read_only in [false, true] {
        let fixture = Fixture::new();
        let backend = Interrupted {
            memory: fixture.memory.clone(),
            fail: AtomicBool::new(true),
        };
        let mut session =
            WriteSession::open(&backend, SID.into(), &fixture.directory.0.join("journal")).unwrap();
        session.pipeline.set_read_only(false);
        assert!(
            session
                .execute(
                    WriteOperation::SetValue {
                        path: path(),
                        value: value(8)
                    },
                    CallerKind::Gui,
                    false
                )
                .is_err()
        );
        drop(session);
        let mut options = fixture.options();
        options.initial.read_only = read_only;
        let (mut app, state) = AppController::new(&fixture.router, options).unwrap();
        assert!(state.read_only_lock);
        assert!(
            app.drain_host_actions()
                .iter()
                .any(|action| matches!(action, HostAction::Recovery))
        );
        assert_eq!(
            app.recover_confirmed(RecoveryChoice::Rollback, false)
                .is_err(),
            read_only
        );
        assert!(app.writes.pipeline.is_read_only());
        assert_eq!(
            fixture.memory.read_value(&path(), &value(0).name).unwrap(),
            value(if read_only { 8 } else { 1 })
        );
    }
}

#[test]
fn corrupt_journal_is_not_silently_repaired() {
    let fixture = Fixture::new();
    std::fs::write(fixture.directory.0.join("undo.jsonl"), b"not-json\n").unwrap();
    assert!(WriteSession::open(fixture.memory.as_ref(), SID.into(), &fixture.directory.0).is_err());
}
#[test]
fn journal_exclusive_lock_is_not_bypassed() {
    let fixture = Fixture::new();
    let _session =
        WriteSession::open(fixture.memory.as_ref(), SID.into(), &fixture.directory.0).unwrap();
    assert!(WriteSession::open(fixture.memory.as_ref(), SID.into(), &fixture.directory.0).is_err());
}
#[test]
fn overlay_commit_and_discard_never_bypass_live_lock() {
    use regis_core::RegReadBackend;
    use regis_d2d::ui::UiCommand;
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    app.begin_rehearsal(&mut state).unwrap();
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    edit(&mut app, &mut state, 6);
    confirm(&mut app, &mut state);
    assert_eq!(
        fixture.memory.read_value(&path(), &value(0).name).unwrap(),
        value(1)
    );
    assert_eq!(app.rehearsal_diff().unwrap().operations.len(), 1);
    app.discard_rehearsal(&mut state).unwrap();
    assert!(app.writes.pipeline.history().is_empty());
    app.begin_rehearsal(&mut state).unwrap();
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    edit(&mut app, &mut state, 7);
    confirm(&mut app, &mut state);
    app.commit_rehearsal(&mut state, true).unwrap();
    assert_eq!(
        fixture.memory.read_value(&path(), &value(0).name).unwrap(),
        value(7)
    );
    assert_eq!(app.writes.pipeline.history().len(), 1);
}
