mod common;

use common::*;
use regis_app::{backend::BackendRouter, controller::AppController};
use regis_backend::{CancellationToken, MemoryBackend, RegistryReader};
use regis_core::{
    CanonicalPath, RegBackend, RegError, RegPath, RegReadBackend, RegResult,
    backend::{CanonicalKeyNode, RestoreCapabilities},
    journal::RecoveryChoice,
    model::{AclSummary, KeyMeta, TargetStatus},
    tx::{CapturedState, RawValue},
};
use regis_d2d::ui::UiCommand;
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

struct Fault {
    memory: Arc<MemoryBackend>,
    mode: AtomicU8,
}

impl RegReadBackend for Fault {
    fn list_subkeys(&self, p: &CanonicalPath) -> RegResult<Vec<CanonicalKeyNode>> {
        self.memory.list_subkeys(p)
    }
    fn list_values(&self, p: &CanonicalPath) -> RegResult<Vec<RawValue>> {
        if self.mode.load(Ordering::SeqCst) == 5 {
            return Err(RegError::AccessDenied("injected observer failure".into()));
        }
        self.memory.list_values(p)
    }
    fn get_key_meta(&self, p: &CanonicalPath) -> RegResult<KeyMeta> {
        self.memory.get_key_meta(p)
    }
    fn read_value(&self, p: &CanonicalPath, n: &[u16]) -> RegResult<RawValue> {
        self.memory.read_value(p, n)
    }
    fn read_acl(&self, p: &CanonicalPath) -> RegResult<AclSummary> {
        self.memory.read_acl(p)
    }
}
impl RegistryReader for Fault {
    fn subkey_names(&self, p: &CanonicalPath, c: &CancellationToken) -> RegResult<Vec<Vec<u16>>> {
        self.memory.subkey_names(p, c)
    }
    fn is_link(&self, p: &CanonicalPath) -> RegResult<bool> {
        self.memory.is_link(p)
    }
}
impl RegBackend for Fault {
    fn target_status(&self, p: &CanonicalPath) -> RegResult<TargetStatus> {
        self.memory.target_status(p)
    }
    fn capture(&self, roots: &[CanonicalPath]) -> RegResult<CapturedState> {
        if self.mode.load(Ordering::SeqCst) == 3 {
            return Err(RegError::AccessDenied("injected capture failure".into()));
        }
        self.memory.capture(roots)
    }
    fn restore_capabilities(&self) -> RestoreCapabilities {
        self.memory.restore_capabilities()
    }
    fn set_value(&self, p: &CanonicalPath, v: &RawValue) -> RegResult<()> {
        self.memory.set_value(p, v)?;
        if self.mode.load(Ordering::SeqCst) == 2 {
            self.memory.set_value(p, &value(9))?;
        }
        Ok(())
    }
    fn delete_value(&self, p: &CanonicalPath, n: &[u16]) -> RegResult<()> {
        let mode = self.mode.swap(0, Ordering::SeqCst);
        if mode == 4 {
            self.mode.store(5, Ordering::SeqCst);
        }
        if matches!(mode, 1 | 4) {
            return Err(RegError::AccessDenied("injected delete failure".into()));
        }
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
    fn restore(&self, image: &CapturedState) -> RegResult<()> {
        self.memory.restore(image)
    }
}

#[test]
fn failed_second_rename_step_keeps_the_source_and_requires_journal_recovery() {
    let fixture = Fixture::new();
    let router = Arc::new(BackendRouter::new(Arc::new(Fault {
        memory: fixture.memory.clone(),
        mode: AtomicU8::new(1),
    })));
    let (mut app, mut state) = AppController::new(&router, fixture.options()).unwrap();
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    app.rename_value(
        &mut state,
        RegPath::parse(r"HKCU\Software\Fixture").unwrap(),
        "Number",
        "New",
    )
    .unwrap();
    confirm(&mut app, &mut state);
    assert!(
        state
            .toasts
            .iter()
            .any(|toast| toast.message.contains("injected delete failure"))
    );
    assert_eq!(
        fixture.memory.read_value(&path(), &value(0).name).unwrap(),
        value(1)
    );
    assert_eq!(state.undo_depth, 1);
    assert!(app.writes.pipeline.journal().pending().is_some());
    app.recover_confirmed(RecoveryChoice::Rollback, false)
        .unwrap();
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    app.dispatch(&mut state, UiCommand::Undo);
    confirm(&mut app, &mut state);
    assert_eq!(fixture.memory.list_values(&path()).unwrap(), vec![value(1)]);
    assert!(app.writes.pipeline.journal().pending().is_none());
}

#[test]
fn a_source_change_during_rename_never_reaches_the_delete_step() {
    let fixture = Fixture::new();
    let router = Arc::new(BackendRouter::new(Arc::new(Fault {
        memory: fixture.memory.clone(),
        mode: AtomicU8::new(2),
    })));
    let (mut app, mut state) = AppController::new(&router, fixture.options()).unwrap();
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    app.rename_value(
        &mut state,
        RegPath::parse(r"HKCU\Software\Fixture").unwrap(),
        "Number",
        "New",
    )
    .unwrap();
    confirm(&mut app, &mut state);
    assert_eq!(
        fixture.memory.read_value(&path(), &value(0).name).unwrap(),
        value(9)
    );
    assert!(app.writes.pipeline.history().is_empty());
    assert!(app.writes.pipeline.journal().pending().is_some());
    assert!(
        state
            .toasts
            .iter()
            .any(|toast| toast.message.contains("intended write"))
    );
}

#[test]
fn capture_errors_are_not_treated_as_missing_or_empty_values() {
    let fixture = Fixture::new();
    let router = Arc::new(BackendRouter::new(Arc::new(Fault {
        memory: fixture.memory.clone(),
        mode: AtomicU8::new(3),
    })));
    let (mut app, mut state) = AppController::new(&router, fixture.options()).unwrap();
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    let result = app.rename_value(
        &mut state,
        RegPath::parse(r"HKCU\Software\Fixture").unwrap(),
        "Number",
        "New",
    );
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("injected capture failure")
    );
    assert!(app.writes.pipeline.history().is_empty());
    assert!(app.writes.pipeline.journal().pending().is_none());
}

#[test]
fn partial_rename_refreshes_visible_values_and_saves_only_applied_steps() {
    for mode in [1, 4] {
        let fixture = Fixture::new();
        let fault = Arc::new(Fault {
            memory: fixture.memory.clone(),
            mode: AtomicU8::new(mode),
        });
        let router = Arc::new(BackendRouter::new(fault.clone()));
        let (mut app, mut state) = AppController::new(&router, fixture.options()).unwrap();
        app.dispatch(&mut state, UiCommand::ToggleReadOnly);
        app.dispatch(&mut state, UiCommand::ToggleRecord);
        assert!(state.recording);
        app.rename_value(
            &mut state,
            RegPath::parse(r"HKCU\Software\Fixture").unwrap(),
            "Number",
            "New",
        )
        .unwrap();
        confirm(&mut app, &mut state);

        assert!(app.writes.pipeline.journal().pending().is_some());
        assert_eq!(state.undo_depth, 1);
        assert_eq!(state.history.len(), 1);
        assert_eq!(fixture.memory.list_values(&path()).unwrap().len(), 2);
        assert!(state.recording);
        let message = state
            .toasts
            .iter()
            .find(|t| t.message.contains("injected delete failure"))
            .expect("the failed step should stay visible");
        assert!(message.message.contains("已变更的历史编号"));
        if mode == 4 {
            assert!(message.message.contains("录制同步也失败"));
            app.dispatch(&mut state, UiCommand::ToggleRecord);
            assert!(state.recording, "unsaved recording should remain retryable");
            assert!(state.recordings.is_empty());
            fault.mode.store(0, Ordering::SeqCst);
        } else {
            let names: Vec<_> = state
                .current_values
                .iter()
                .map(|row| row.value.name.as_str())
                .collect();
            assert!(names.contains(&"Number") && names.contains(&"New"));
        }
        app.dispatch(&mut state, UiCommand::ToggleRecord);
        assert!(!state.recording);
        assert_eq!(state.recordings.len(), 1);
        let changes = &state.recordings[0].changes;
        assert!(changes.iter().any(|change| change.name.contains("New")));
        assert!(!changes.iter().any(|change| change.name.contains("Number")));
        assert!(app.writes.pipeline.journal().pending().is_some());
    }
}
