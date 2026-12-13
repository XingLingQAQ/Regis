//! Architecture regressions: private temporary files and MemoryBackend only.
mod common;
use common::*;
use regis_app::{
    controller::{AppController, HostAction},
    journal::{WriteSession, index_cache_path, save_verified_copy},
};
use regis_core::{
    CanonicalRoot, RegBackend, RegReadBackend, RegValueData, RemoteRoot, journal::RecoveryChoice,
    pipeline::CallerKind, tx::WriteOperation,
};
use regis_d2d::ui::{
    ActiveModal, ExportFormat, HitTarget, LoadState, NewItemKind, UiCommand, UiState,
};
use std::{
    fs,
    time::{Duration, Instant},
};

fn await_state(app: &mut AppController<'_>, state: &mut UiState, ready: impl Fn(&UiState) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready(state) {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for the controller"
        );
        app.poll(state);
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn unrelated_error_and_obsolete_cancel_never_settle_a_new_submission() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    app.dispatch(&mut state, UiCommand::SelectValue(0));
    app.dispatch(&mut state, UiCommand::Navigate("InvalidHive".into()));
    let draft = state.inspector_draft.as_mut().unwrap();
    assert!(!draft.submitting && draft.submit_error.is_none());
    draft.value.data = RegValueData::Dword(19);
    draft.dirty = true;
    for c in state.activate(HitTarget::ApplyEdit) {
        app.dispatch(&mut state, c);
    }
    let first = state.danger_guard.as_ref().unwrap().request_id;
    let change = &state.confirmation_changes[0];
    assert_eq!(change.before.as_deref(), Some("Dword(1)"));
    assert_eq!(change.after.as_deref(), Some("Dword(19)"));
    app.dispatch(&mut state, UiCommand::Navigate("InvalidHive".into()));
    assert!(state.inspector_draft.as_ref().unwrap().submitting);
    for c in state.activate(HitTarget::CloseOverlay) {
        app.dispatch(&mut state, c);
    }
    app.poll(&mut state);
    let draft = state.inspector_draft.as_ref().unwrap();
    assert!(draft.dirty && !draft.submitting);
    assert_eq!(
        fixture.memory.read_value(&path(), &value(0).name).unwrap(),
        value(1)
    );
    for c in state.activate(HitTarget::ApplyEdit) {
        app.dispatch(&mut state, c);
    }
    assert_ne!(state.danger_guard.as_ref().unwrap().request_id, first);
    app.dispatch(&mut state, UiCommand::CancelConfirmation(first));
    assert!(state.inspector_draft.as_ref().unwrap().submitting);
    confirm(&mut app, &mut state);
    assert_eq!(
        fixture.memory.read_value(&path(), &value(0).name).unwrap(),
        value(19)
    );
}

#[test]
fn cancelled_form_can_retry_without_retyping_or_writing_before_consent() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    state.open_new(NewItemKind::Key);
    state.new_name = "Pending".into();
    for c in state.activate(HitTarget::SubmitNew) {
        app.dispatch(&mut state, c);
    }
    assert!(state.form_submitting);
    for c in state.activate(HitTarget::CloseOverlay) {
        app.dispatch(&mut state, c);
    }
    app.poll(&mut state);
    assert!(!state.form_submitting);
    assert_eq!(
        state.active_modal,
        Some(ActiveModal::NewItem(NewItemKind::Key))
    );
    assert_eq!(state.new_name, "Pending");
    let key = path()
        .join(&"Pending".encode_utf16().collect::<Vec<_>>())
        .unwrap();
    assert!(fixture.memory.get_key_meta(&key).is_err());
    for c in state.activate(HitTarget::SubmitNew) {
        app.dispatch(&mut state, c);
    }
    confirm(&mut app, &mut state);
    assert!(!state.form_submitting);
    assert!(fixture.memory.get_key_meta(&key).is_ok());
}

#[test]
fn torn_tail_export_is_verified_and_never_overwrites_either_file() {
    let fixture = Fixture::new();
    let file = fixture.directory.0.join("journal").join("undo.jsonl");
    {
        let (mut app, mut state) = fixture.controller();
        app.dispatch(&mut state, UiCommand::ToggleReadOnly);
        edit(&mut app, &mut state, 5);
        confirm(&mut app, &mut state);
    }
    let complete = fs::read(&file).unwrap();
    let mut damaged = complete.clone();
    damaged.extend_from_slice(b"{\"incomplete\"");
    fs::write(&file, &damaged).unwrap();
    let (app, state) = fixture.controller();
    assert!(state.read_only_lock && app.journal_unavailable());
    let bytes = app.validated_journal_copy().unwrap();
    assert_eq!(bytes, complete);
    let copy = fixture.directory.0.join("prefix.jsonl");
    save_verified_copy(&copy, &bytes).unwrap();
    assert_eq!(fs::read(&copy).unwrap(), complete);
    assert!(save_verified_copy(&copy, b"wrong").is_err());
    assert!(save_verified_copy(&file, b"wrong").is_err());
    assert_eq!(fs::read(&file).unwrap(), damaged);
}

#[test]
fn remote_pending_starts_without_connecting_or_offering_local_recovery() {
    let f = Fixture::new();
    let mut target = path();
    target.root = CanonicalRoot::Remote {
        machine: "OFFLINE-FIXTURE".into(),
        machine_guid: "00000000-0000-0000-0000-000000000001".into(),
        root: RemoteRoot::Hku(SID.into()),
    };
    f.memory.mount_root(target.root.clone()).unwrap();
    f.memory.create_key(&target.parent().unwrap()).unwrap();
    f.memory.create_key(&target).unwrap();
    let directory = f.directory.0.join("journal");
    let mut session = WriteSession::open(f.memory.as_ref(), SID.into(), &directory).unwrap();
    session.pipeline.set_read_only(false);
    session
        .execute(
            WriteOperation::SetValue {
                path: target,
                value: value(7),
            },
            CallerKind::Gui,
            false,
        )
        .unwrap();
    drop(session);
    let file = directory.join("undo.jsonl");
    let data = fs::read(&file).unwrap();
    // Keep only a valid prepared record in this isolated fixture.
    let end = data.iter().position(|b| *b == b'\n').unwrap();
    fs::write(&file, &data[..=end]).unwrap();
    let (mut app, mut state) = f.controller();
    assert!(
        state
            .info_bar
            .as_ref()
            .unwrap()
            .message
            .contains("OFFLINE-FIXTURE")
    );
    assert!(state.read_only_lock);
    assert!(app.drain_host_actions().is_empty());
    assert!(app.recovery_preview().is_err());
    assert!(
        app.recover_confirmed(RecoveryChoice::Rollback, false)
            .is_err()
    );
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    assert!(state.read_only_lock);
    assert_eq!(
        f.memory.read_value(&path(), &value(0).name).unwrap(),
        value(1)
    );
}

#[test]
fn index_cache_is_workspace_and_principal_scoped() {
    let a = Directory::new();
    let b = Directory::new();
    let index = index_cache_path(&a.0, SID).unwrap();
    assert!(index.starts_with(&a.0));
    assert_ne!(Some(index.clone()), index_cache_path(&a.0, "S-1-5-18"));
    assert_ne!(Some(index), index_cache_path(&b.0, SID));
    assert_eq!(None, index_cache_path(&a.0, "S-1-5-../other"));
}

#[test]
fn save_uses_the_previewed_bytes_and_closed_or_unready_views_cannot_save() {
    let f = Fixture::new();
    let (mut app, mut state) = f.controller();
    let target = state.path().to_owned();
    state.open_modal(ActiveModal::Export);
    let save = || UiCommand::ExportFormat {
        path: target.clone(),
        format: ExportFormat::Reg,
    };
    app.dispatch(
        &mut state,
        UiCommand::RequestExportPreview {
            path: target.clone(),
            format: ExportFormat::Reg,
        },
    );
    app.dispatch(&mut state, save());
    assert!(app.drain_host_actions().is_empty());
    await_state(&mut app, &mut state, |s| !s.export_preview.is_empty());
    let expected = state.export_preview.clone();
    f.memory.set_value(&path(), &value(92)).unwrap();
    app.dispatch(&mut state, save());
    let HostAction::Save { contents, .. } = app.drain_host_actions().pop().unwrap() else {
        panic!()
    };
    let units: Vec<_> = contents[2..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| u16::from_le_bytes(*p))
        .collect();
    assert_eq!(String::from_utf16(&units).unwrap(), expected);
    state.close_overlays();
    app.dispatch(&mut state, save());
    assert!(app.drain_host_actions().is_empty());
}

#[test]
fn snapshots_expire_and_rehearsal_data_cannot_be_compared_as_live() {
    let f = Fixture::new();
    let (mut app, mut state) = f.controller();
    for _ in 0..17 {
        app.dispatch(&mut state, UiCommand::TakeSnapshot);
        await_state(&mut app, &mut state, |s| {
            s.snapshot_slot.state != LoadState::Loading
        });
        assert_eq!(state.snapshot_slot.state, LoadState::Ready);
    }
    assert_eq!(state.snapshots.len(), 16);
    app.begin_rehearsal(&mut state).unwrap();
    app.dispatch(&mut state, UiCommand::TakeSnapshot);
    await_state(&mut app, &mut state, |s| {
        s.snapshot_slot.state != LoadState::Loading
    });
    let old = state.snapshots.last().unwrap().id;
    app.discard_rehearsal(&mut state).unwrap();
    app.dispatch(&mut state, UiCommand::CompareSnapshot(old));
    assert!(matches!(state.snapshot_diff_state, LoadState::Error(_)));
}

#[test]
fn editing_the_query_rejects_a_queued_search_result() {
    use regis_d2d::ui::{SearchRange, SearchRequest, SearchScope};
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    state.search_filters.range = SearchRange::CurrentKey;
    app.dispatch(
        &mut state,
        UiCommand::RunSearch(SearchRequest {
            query: "Number".into(),
            scope: SearchScope::Names,
            regex: false,
        }),
    );
    state.search.query = "different".into();
    app.poll(&mut state);
    assert!(state.search_results.is_empty());
    assert_ne!(state.search_state, LoadState::Loading);
    app.shutdown().unwrap();
    app.poll(&mut state);
    assert!(state.search_results.is_empty());
}
