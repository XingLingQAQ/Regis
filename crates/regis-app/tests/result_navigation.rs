mod common;

use common::*;
use regis_app::controller::AppController;
use regis_core::{CanonicalRoot, RegBackend, RegValueData, RegView, RemoteRoot, tx::RawValue};
use regis_d2d::ui::{
    ContextAction, ContextMenu, ContextMenuKind, DiagnosticKind, DockTab, HitTarget, LoadState,
    LogEntry, ResultTarget, UiCommand, UiState,
};
use std::time::{Duration, Instant};

fn activate(app: &mut AppController<'_>, state: &mut UiState, hit: HitTarget) {
    let commands = state.activate(hit);
    assert_eq!(commands.len(), 1);
    for command in commands {
        app.dispatch(state, command);
    }
}

fn wait_for(app: &mut AppController<'_>, state: &mut UiState, ready: impl Fn(&UiState) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready(state) {
        assert!(Instant::now() < deadline, "timed out: {:?}", state.toasts);
        app.poll(state);
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn add_watch(state: &mut UiState, target: Option<ResultTarget>) {
    state.dock_tab = DockTab::Watch;
    state.watch_events = vec![LogEntry {
        id: 1,
        time: String::new(),
        source: String::new(),
        operation: String::new(),
        path: target.as_ref().map_or_else(
            || r"HKCU\Software\Fixture".to_owned(),
            |t| t.path.to_string(),
        ),
        target,
        detail: String::new(),
        status: String::new(),
    }];
}

#[test]
fn watch_uses_original_view_and_preserves_a_literal_display_suffix() {
    let fixture = Fixture::new();
    let mut other = path();
    other.view = RegView::Bits32;
    fixture.memory.create_key(&other.parent().unwrap()).unwrap();
    fixture.memory.create_key(&other).unwrap();
    fixture.memory.set_value(&other, &value(32)).unwrap();
    let mut literal = path();
    literal.subkey.extend(" [Bits64]".encode_utf16());
    fixture.memory.create_key(&literal).unwrap();
    fixture.memory.set_value(&literal, &value(7)).unwrap();

    let (mut app, mut state) = fixture.controller();
    app.enable_background_navigation();
    for (key, expected) in [(other, 32), (path(), 1), (literal, 7)] {
        add_watch(&mut state, Some(ResultTarget::key(&key)));
        activate(&mut app, &mut state, HitTarget::DockResult(0));
        wait_for(&mut app, &mut state, |s| {
            s.values_state != LoadState::Loading
        });
        assert_eq!(state.values_state, LoadState::Ready);
        assert_eq!(state.view_32, key.view == RegView::Bits32);
        assert_eq!(
            state.current_values[0].value.data,
            RegValueData::Dword(expected)
        );
    }
}

#[test]
fn unbound_or_foreign_results_never_use_the_current_session_as_a_fallback() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    let original = state.path().to_owned();
    let mut foreign = path();
    foreign.root = CanonicalRoot::Remote {
        machine: "fixture".into(),
        machine_guid: "other-session".into(),
        root: RemoteRoot::Hku(SID.into()),
    };
    foreign.view = RegView::Bits32;
    for target in [None, Some(ResultTarget::key(&foreign))] {
        state.toasts.clear();
        add_watch(&mut state, target);
        activate(&mut app, &mut state, HitTarget::DockResult(0));
        assert_eq!(state.path(), original);
        assert!(!state.view_32);
        assert!(!state.toasts.is_empty());
        assert_eq!(state.current_values[0].value.data, RegValueData::Dword(1));
    }
}

#[test]
fn diagnostic_jump_and_new_tab_both_use_the_captured_result() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    app.dispatch(
        &mut state,
        UiCommand::AnalyzeKeyBloat(r"HKCU\Software\Fixture".into()),
    );
    wait_for(&mut app, &mut state, |s| {
        s.diagnostic_slot(DiagnosticKind::Bloat).state != LoadState::Loading
    });
    let slot = state.diagnostic_slot(DiagnosticKind::Bloat);
    assert_eq!(slot.state, LoadState::Ready);
    let row = slot.results[0].clone();
    assert_eq!(row.target, Some(ResultTarget::key(&path())));
    activate(&mut app, &mut state, HitTarget::ToolJump(0));
    assert_eq!(state.path(), format!(r"HKEY_USERS\{SID}\Software\Fixture"));

    state.context_menu = Some(ContextMenu::new(
        Default::default(),
        ContextMenuKind::DiagnosticItem {
            target: row.target,
            path: row.path,
            value_text: row.detail,
        },
    ));
    state
        .diagnostic_slot_mut(DiagnosticKind::Bloat)
        .results
        .clear();
    activate(
        &mut app,
        &mut state,
        HitTarget::Context(ContextAction::OpenTab),
    );
    assert_eq!(state.tabs.len(), 2);
    assert_eq!(state.path(), format!(r"HKEY_USERS\{SID}\Software\Fixture"));
}

#[test]
fn history_locates_the_original_value_not_the_description() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    if state.read_only_lock {
        app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    }
    edit(&mut app, &mut state, 2);
    confirm(&mut app, &mut state);
    let row = state.history[0].clone();
    assert_eq!(row.target.as_ref().unwrap().path, path());
    state.context_menu = Some(ContextMenu::new(
        Default::default(),
        ContextMenuKind::HistoryEntry {
            id: row.id,
            path: row.path,
            target: row.target,
            value_text: row.after,
        },
    ));
    activate(
        &mut app,
        &mut state,
        HitTarget::Context(ContextAction::LocateInTree),
    );
    let row = &state.current_values[state.selected_value.unwrap()];
    assert_eq!(row.value.name, "Number");
    assert_eq!(row.value.data, RegValueData::Dword(2));
}

#[test]
fn recording_preserves_raw_default_and_metadata_like_names() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    activate(&mut app, &mut state, HitTarget::Record);
    activate(&mut app, &mut state, HitTarget::StartRecording);
    for name in ["", "(元数据)", "a\tspecial"] {
        fixture
            .memory
            .set_value(
                &path(),
                &RawValue {
                    name: name.encode_utf16().collect(),
                    data: RegValueData::Dword(9),
                },
            )
            .unwrap();
    }
    activate(&mut app, &mut state, HitTarget::Record);
    let rows = state.recordings[state.recording_selected.unwrap()]
        .changes
        .clone();
    for raw_name in ["", "(元数据)", "a\tspecial"] {
        let units = raw_name.encode_utf16().collect::<Vec<_>>();
        let change = rows
            .iter()
            .find(|row| {
                row.target
                    .as_ref()
                    .is_some_and(|t| t.value_name.as_ref() == Some(&units))
            })
            .unwrap();
        state.context_menu = Some(ContextMenu::new(
            Default::default(),
            ContextMenuKind::RecordingChange {
                path: change.path.clone(),
                target: change.target.clone(),
                name: change.name.clone(),
                value_text: None,
            },
        ));
        activate(
            &mut app,
            &mut state,
            HitTarget::Context(ContextAction::LocateInTree),
        );
        let row = &state.current_values[state.selected_value.unwrap()];
        assert_eq!(row.value.name, regis_core::path::escape_utf16(&units));
    }
    // A metadata label must not turn into a request for the identically named value.
    state.context_menu = Some(ContextMenu::new(
        Default::default(),
        ContextMenuKind::RecordingChange {
            path: path().to_string(),
            target: Some(ResultTarget::key(&path())),
            name: "(元数据)".into(),
            value_text: None,
        },
    ));
    assert_eq!(
        state.activate(HitTarget::Context(ContextAction::LocateInTree)),
        [UiCommand::NavigateResult {
            target: Some(ResultTarget::key(&path())),
            new_tab: false
        }]
    );
}

#[cfg(windows)]
#[test]
fn native_view_pumps_the_original_target_and_rejects_lossy_projection() {
    use regis_d2d::ui::RegisView;

    let fixture = Fixture::new();
    let (mut app, state) = fixture.controller();
    let mut view = RegisView::new(state);
    add_watch(&mut view.state, Some(ResultTarget::key(&path())));
    view.activate(HitTarget::DockResult(0));
    assert!(app.pump_ui_commands(&mut view));
    assert_eq!(
        view.state.path(),
        format!(r"HKEY_USERS\{SID}\Software\Fixture")
    );
    assert_eq!(
        view.state.current_values[0].value.data,
        RegValueData::Dword(1)
    );

    // Address parsing trims trailing whitespace. It must never silently select
    // the otherwise identical existing key when a lossless rebind is impossible.
    let mut lossy = path();
    lossy.subkey.push(u16::from(b' '));
    view.state.toasts.clear();
    add_watch(&mut view.state, Some(ResultTarget::key(&lossy)));
    view.activate(HitTarget::DockResult(0));
    assert!(app.pump_ui_commands(&mut view));
    assert!(
        view.state
            .toasts
            .iter()
            .any(|t| t.message.contains("原始目标"))
    );
    assert_eq!(
        view.state.path(),
        format!(r"HKEY_USERS\{SID}\Software\Fixture")
    );
}

#[test]
fn dirty_editor_blocks_cross_view_navigation_without_losing_work() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    state.select_value(0);
    state.inspector_draft.as_mut().unwrap().dirty = true;
    let mut other = path();
    other.view = RegView::Bits32;
    add_watch(&mut state, Some(ResultTarget::key(&other)));
    activate(&mut app, &mut state, HitTarget::DockResult(0));
    assert!(!state.view_32);
    assert!(state.inspector_draft.as_ref().unwrap().dirty);
    assert!(state.toasts.iter().any(|t| t.message.contains("当前编辑")));
}

#[test]
fn same_key_two_tabs_and_two_views_keep_independent_unsaved_drafts() {
    let fixture = Fixture::new();
    let mut second = path();
    second.view = RegView::Bits32;
    fixture
        .memory
        .create_key(&second.parent().unwrap())
        .unwrap();
    fixture.memory.create_key(&second).unwrap();
    fixture.memory.set_value(&second, &value(1)).unwrap();
    let (mut app, mut state) = fixture.controller();
    let original = state.active().id;
    state.select_value(0);
    let draft = state.inspector_draft.as_mut().unwrap();
    draft.value.data = RegValueData::Dword(99);
    draft.dirty = true;
    app.dispatch(&mut state, UiCommand::NewTab);
    let copy = state.active().id;
    assert_ne!(original, copy);
    state.select_value(0);
    assert!(!state.inspector_draft.as_ref().unwrap().dirty);
    state.search_selected = Some(0);
    state.search_state = regis_d2d::ui::LoadState::Loading;
    app.dispatch(&mut state, UiCommand::ToggleMirrorWow64);
    assert!(state.view_32);
    assert!(state.search_selected.is_none());
    assert_eq!(state.search_state, regis_d2d::ui::LoadState::Idle);
    app.dispatch(&mut state, UiCommand::SwitchTab(original));
    assert!(!state.view_32);
    assert_eq!(
        state.inspector_draft.as_ref().unwrap().value.data,
        RegValueData::Dword(99)
    );
    app.dispatch(&mut state, UiCommand::ToggleMirrorWow64);
    assert!(state.view_32);
    state.select_value(0);
    assert!(!state.inspector_draft.as_ref().unwrap().dirty);
    app.dispatch(&mut state, UiCommand::ToggleMirrorWow64);
    assert_eq!(
        state.inspector_draft.as_ref().unwrap().value.data,
        RegValueData::Dword(99)
    );
    app.dispatch(&mut state, UiCommand::CloseTab(original));
    assert_eq!(state.tabs.len(), 2);
}

#[test]
fn shutdown_saves_last_recording_and_corrupt_sibling_does_not_hide_it() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    activate(&mut app, &mut state, HitTarget::Record);
    activate(&mut app, &mut state, HitTarget::StartRecording);
    fixture.memory.set_value(&path(), &value(15)).unwrap();
    app.shutdown().unwrap();
    drop(app);
    let records = fixture.directory.0.join("recordings");
    assert_eq!(std::fs::read_dir(&records).unwrap().count(), 1);
    std::fs::write(records.join("incomplete.json"), b"{").unwrap();
    let (mut app, mut state) = fixture.controller();
    activate(&mut app, &mut state, HitTarget::Record);
    assert_eq!(state.recordings.len(), 1);
    assert!(
        state.recordings[0]
            .changes
            .iter()
            .any(|c| c.name == "Number")
    );
    assert!(state.toasts.iter().any(|t| t.message.contains("跳过 1")));
}

#[test]
fn recording_can_retry_a_failed_save_without_losing_its_final_snapshot() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    let directory = fixture.directory.0.join("recordings");
    std::fs::write(&directory, b"fixture blocking output path").unwrap();
    activate(&mut app, &mut state, HitTarget::StartRecording);
    fixture.memory.set_value(&path(), &value(13)).unwrap();
    activate(&mut app, &mut state, HitTarget::Record);
    assert!(state.recording);
    std::fs::remove_file(directory).unwrap();
    activate(&mut app, &mut state, HitTarget::Record);
    assert!(!state.recording);
    assert_eq!(state.recordings.len(), 1);
    assert!(
        state.recordings[0]
            .changes
            .iter()
            .any(|c| c.name == "Number")
    );
}
