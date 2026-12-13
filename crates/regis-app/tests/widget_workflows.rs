mod common;

use common::*;
use regis_app::controller::HostAction;
use regis_core::{RegBackend, RegReadBackend};
use regis_d2d::ui::{ActiveModal, HitTarget, UiCommand, UiState};

fn activate(
    app: &mut regis_app::controller::AppController<'_>,
    state: &mut UiState,
    target: HitTarget,
) {
    for command in state.activate(target) {
        app.dispatch(state, command);
    }
}

#[test]
fn rehearsal_button_discards_pending_changes_and_restores_live_history() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    for number in 2..12 {
        activate(&mut app, &mut state, HitTarget::Rehearsal);
        assert!(state.rehearsing && app.is_rehearsing());
        app.dispatch(&mut state, UiCommand::ToggleReadOnly);
        edit(&mut app, &mut state, number);
        confirm(&mut app, &mut state);
        assert!(!app.rehearsal_diff().unwrap().operations.is_empty());
        activate(&mut app, &mut state, HitTarget::Rehearsal);
        // Cancelling the host prompt must leave the overlay and its diff intact.
        assert!(matches!(
            app.drain_host_actions().as_slice(),
            [HostAction::ConfirmDiscardRehearsal]
        ));
        assert!(state.rehearsing && app.is_rehearsing());
        assert!(!app.rehearsal_diff().unwrap().operations.is_empty());
        activate(&mut app, &mut state, HitTarget::Rehearsal);
        assert!(matches!(
            app.drain_host_actions().as_slice(),
            [HostAction::ConfirmDiscardRehearsal]
        ));
        app.discard_rehearsal(&mut state).unwrap();
        assert!(!state.rehearsing && !app.is_rehearsing());
        assert!(state.info_bar.is_none());
        assert!(app.writes.pipeline.history().is_empty());
        assert!(state.inspector_draft.is_none());
        assert_eq!(
            fixture.memory.read_value(&path(), &value(0).name).unwrap(),
            value(1)
        );
    }
}

#[test]
fn rehearsal_empty_and_invalid_paths_do_not_partially_switch_backend() {
    let fixture = Fixture::new();
    let empty = path()
        .join(&"Empty".encode_utf16().collect::<Vec<_>>())
        .unwrap();
    fixture.memory.create_key(&empty).unwrap();
    let (mut app, mut state) = fixture.controller();
    app.dispatch(
        &mut state,
        UiCommand::Navigate(r"HKCU\Software\Fixture\Empty".into()),
    );
    for _ in 0..20 {
        app.toggle_rehearsal(&mut state).unwrap();
        app.toggle_rehearsal(&mut state).unwrap();
        assert!(state.current_values.is_empty());
    }
    state.tabs[0].path.clear();
    assert!(app.begin_rehearsal(&mut state).is_err());
    assert!(!state.rehearsing && !app.is_rehearsing());
    assert!(
        fixture
            .router
            .current()
            .unwrap()
            .list_values(&path())
            .is_ok()
    );
}

#[test]
fn recording_button_opens_history_then_stop_saves_empty_and_changed_sessions() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    activate(&mut app, &mut state, HitTarget::Record);
    assert_eq!(state.active_modal, Some(ActiveModal::Recordings));
    assert!(!state.recording);
    activate(&mut app, &mut state, HitTarget::StartRecording);
    assert!(state.recording);
    assert!(state.active_modal.is_none());
    activate(&mut app, &mut state, HitTarget::Record);
    assert!(!state.recording);
    assert_eq!(state.recording_selected, Some(0));
    assert!(state.recordings[0].changes.is_empty());
    activate(&mut app, &mut state, HitTarget::StartRecording);
    fixture.memory.set_value(&path(), &value(9)).unwrap();
    activate(&mut app, &mut state, HitTarget::Record);
    assert_eq!(state.recordings.len(), 2);
    assert!(
        state.recordings[state.recording_selected.unwrap()]
            .changes
            .iter()
            .any(|c| c.name == "Number")
    );
    assert!(app.drain_host_actions().is_empty());
    assert_eq!(
        std::fs::read_dir(fixture.directory.0.join("recordings"))
            .unwrap()
            .count(),
        2
    );
    app.shutdown().unwrap();
    drop(app);
    let (mut app, mut state) = fixture.controller();
    activate(&mut app, &mut state, HitTarget::Record);
    assert_eq!(state.recordings.len(), 2);
    assert_eq!(
        state
            .recordings
            .iter()
            .filter(|r| r.changes.is_empty())
            .count(),
        1
    );
}

#[test]
fn rehearsal_exit_releases_modal_return_focus_to_discarded_editor() {
    use regis_d2d::ui::{InspectorField, TextFocus};
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    app.begin_rehearsal(&mut state).unwrap();
    state.select_value(0);
    state.activate(HitTarget::Focus(TextFocus::Inspector(
        InspectorField::Unsigned,
    )));
    state.open_modal(ActiveModal::Search);
    app.discard_rehearsal(&mut state).unwrap();
    assert!(state.text_focus.is_none());
    assert!(state.return_focus.is_none());
    assert!(state.keyboard_focus.is_none());
}

#[test]
fn refresh_releases_focus_when_the_selected_value_is_removed() {
    use regis_d2d::ui::{InspectorField, TextFocus};
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    state.select_value(0);
    state.activate(HitTarget::Focus(TextFocus::Inspector(
        InspectorField::Unsigned,
    )));
    fixture
        .memory
        .delete_value(&path(), &value(0).name)
        .unwrap();
    app.dispatch(&mut state, UiCommand::Refresh);
    assert!(state.inspector_draft.is_none());
    assert!(state.text_focus.is_none());
}

#[test]
fn rehearsal_exit_finishes_recording_before_discarding_the_overlay() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    app.begin_rehearsal(&mut state).unwrap();
    app.dispatch(&mut state, UiCommand::ToggleRecord);
    assert!(state.recording);
    app.discard_rehearsal(&mut state).unwrap();
    assert!(!state.recording);
    assert_eq!(state.recordings.len(), 1);
    assert!(!app.is_rehearsing());
}
