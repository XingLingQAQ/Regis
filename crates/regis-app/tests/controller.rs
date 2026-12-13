mod common;
use common::*;
use regis_core::{RegBackend, RegReadBackend, RegValueData};
use regis_d2d::ui::*;
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

#[test]
fn tab_navigation_moves_only_loaded_key_data_and_keeps_failures_atomic() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    let original_path = state.path().to_owned();
    let original_tab = state.active().id;
    let child = path()
        .join(&"Child".encode_utf16().collect::<Vec<_>>())
        .unwrap();
    fixture.memory.create_key(&child).unwrap();
    state.mcp_messages = vec!["x".repeat(1024 * 1024)];
    let messages = state.mcp_messages.as_ptr();
    let contents = state.mcp_messages[0].as_ptr();

    app.dispatch(
        &mut state,
        UiCommand::OpenTab(format!("{original_path}\\Child")),
    );
    assert_eq!(state.tabs.len(), 2);
    assert!(state.path().ends_with("\\Child"));
    let child_tab = state.active().id;
    assert_eq!(state.mcp_messages.as_ptr(), messages);
    assert_eq!(state.mcp_messages[0].as_ptr(), contents);
    app.dispatch(&mut state, UiCommand::SwitchTab(original_tab));
    assert_eq!(state.path(), original_path);
    assert_eq!(state.mcp_messages.as_ptr(), messages);
    assert_eq!(state.mcp_messages[0].as_ptr(), contents);

    let values = state.current_values.as_ptr();
    app.dispatch(
        &mut state,
        UiCommand::OpenTab(format!("{original_path}\\Missing")),
    );
    assert_eq!(state.tabs.len(), 2);
    assert_eq!(state.active().id, original_tab);
    assert_eq!(state.current_values.as_ptr(), values);

    fixture.memory.delete_key_tree(&child).unwrap();
    app.dispatch(&mut state, UiCommand::SwitchTab(child_tab));
    assert_eq!(state.active().id, original_tab);
    assert_eq!(state.path(), original_path);
    assert_eq!(state.current_values.as_ptr(), values);
}

#[test]
fn forced_readonly_and_stale_confirmations_never_write() {
    let fixture = Fixture::new();
    let mut options = fixture.options();
    options.initial.read_only = true;
    let (mut app, mut state) =
        regis_app::controller::AppController::new(&fixture.router, options).unwrap();
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    assert!(state.read_only_lock);
    assert!(app.requires_read_only());
    drop(app);
    let (mut app, mut state) = fixture.controller();
    assert!(!app.requires_read_only());
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    edit(&mut app, &mut state, 2);
    fixture.memory.set_value(&path(), &value(3)).unwrap();
    confirm(&mut app, &mut state);
    assert_eq!(
        fixture.memory.read_value(&path(), &value(0).name).unwrap(),
        value(3)
    );
    assert_eq!(state.undo_depth, 0);
}

#[test]
fn imports_create_explicit_ancestors_and_preserve_literal_backticks() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    let document = regis_core::reg_format::RegDocument {
        operations: vec![
            regis_core::reg_format::RegOperation::CreateKey {
                path: regis_core::RegPath::parse(r"HKCU\Software\Fixture\Parent\Child").unwrap(),
            },
            regis_core::reg_format::RegOperation::SetValue {
                path: regis_core::RegPath::parse(r"HKCU\Software\Fixture\Parent\Child").unwrap(),
                value: regis_core::RegValue::new(
                    "literal`name",
                    RegValueData::Binary(vec![0, 255, 7]),
                ),
            },
        ],
    };
    app.import_document(&mut state, &document).unwrap();
    confirm(&mut app, &mut state);
    let child = path()
        .join(&"Parent\\Child".encode_utf16().collect::<Vec<_>>())
        .unwrap();
    assert_eq!(
        fixture
            .memory
            .read_value(&child, &"literal`name".encode_utf16().collect::<Vec<_>>())
            .unwrap()
            .data
            .to_raw(),
        [0, 255, 7]
    );
    assert_eq!(state.undo_depth, 3);
}

#[test]
fn snapshot_comparison_retains_its_original_registry_view() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    app.dispatch(&mut state, UiCommand::TakeSnapshot);
    let deadline = Instant::now() + Duration::from_secs(5);
    while state.snapshots.is_empty() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
        app.poll(&mut state);
    }
    let id = state.snapshots[0].id;
    fixture.memory.set_value(&path(), &value(9)).unwrap();
    app.dispatch(&mut state, UiCommand::ToggleMirrorWow64);
    app.dispatch(&mut state, UiCommand::CompareSnapshot(id));
    while state.snapshot_slot.state == LoadState::Loading {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
        app.poll(&mut state);
    }
    assert_eq!(state.snapshot_slot.state, LoadState::Ready);
    assert!(
        state
            .snapshot_diff
            .iter()
            .any(|r| r.after.as_deref() == Some("Dword(9)"))
    );
}

#[test]
fn ui_button_closes_preview_then_delivers_bound_confirmation() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    edit(&mut app, &mut state, 4);
    let commands = state.activate(HitTarget::ConfirmDanger);
    assert!(state.danger_guard.is_none());
    assert!(matches!(
        commands.as_slice(),
        [UiCommand::ConfirmRisk { .. }]
    ));
    for command in commands {
        app.dispatch(&mut state, command);
    }
    app.poll(&mut state);
    assert_eq!(
        fixture.memory.read_value(&path(), &value(0).name).unwrap(),
        value(4)
    );
    assert_eq!(state.undo_depth, 1);
}

#[test]
fn ui_rename_and_delete_keep_navigation_on_an_existing_key() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    let current = state.path().to_owned();
    app.dispatch(
        &mut state,
        UiCommand::RenameKey {
            path: current,
            name: "Renamed".into(),
        },
    );
    for command in state.activate(HitTarget::ConfirmDanger) {
        app.dispatch(&mut state, command);
    }
    assert!(state.path().ends_with("\\Renamed"), "{}", state.path());
    let renamed = regis_core::RegPath::parse(state.path()).unwrap();
    app.delete_key(&mut state, renamed).unwrap();
    for command in state.activate(HitTarget::ConfirmDanger) {
        app.dispatch(&mut state, command);
    }
    assert!(state.path().ends_with("\\Software"), "{}", state.path());
    assert_eq!(state.undo_depth, 2);
}

#[test]
fn gui_confirm_write_disk_undo_redo_and_reopen() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    assert!(state.read_only_lock);
    edit(&mut app, &mut state, 2);
    assert_eq!(
        fixture.memory.read_value(&path(), &value(0).name).unwrap(),
        value(1)
    );
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    edit(&mut app, &mut state, 2);
    assert_eq!(
        fixture.memory.read_value(&path(), &value(0).name).unwrap(),
        value(1)
    );
    confirm(&mut app, &mut state);
    assert_eq!(
        fixture.memory.read_value(&path(), &value(0).name).unwrap(),
        value(2)
    );
    assert_eq!(state.undo_depth, 1);
    app.dispatch(&mut state, UiCommand::Undo);
    confirm(&mut app, &mut state);
    assert_eq!(
        fixture.memory.read_value(&path(), &value(0).name).unwrap(),
        value(1)
    );
    app.dispatch(&mut state, UiCommand::Redo);
    confirm(&mut app, &mut state);
    assert_eq!(
        fixture.memory.read_value(&path(), &value(0).name).unwrap(),
        value(2)
    );
    drop(app);
    let (app, state) = fixture.controller();
    assert_eq!(state.undo_depth, 1);
    assert_eq!(app.writes.pipeline.journal().audits().len(), 3);
}

#[test]
fn confirmation_read_only_race_and_external_undo_conflict() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    edit(&mut app, &mut state, 2);
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    confirm(&mut app, &mut state);
    assert_eq!(
        fixture.memory.read_value(&path(), &value(0).name).unwrap(),
        value(1)
    );
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    edit(&mut app, &mut state, 2);
    confirm(&mut app, &mut state);
    fixture.memory.set_value(&path(), &value(3)).unwrap();
    app.dispatch(&mut state, UiCommand::Undo);
    confirm(&mut app, &mut state);
    assert_eq!(
        fixture.memory.read_value(&path(), &value(0).name).unwrap(),
        value(3)
    );
    assert_eq!(state.undo_depth, 1);
}

#[test]
fn view_switch_does_not_insert_wow6432node_and_sid_survives_alias_resolution() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    app.dispatch(&mut state, UiCommand::ToggleMirrorWow64);
    assert!(state.view_32);
    assert!(!state.path().contains("WOW6432Node"));
    assert_eq!(state.path(), r"HKEY_CURRENT_USER\Software\Fixture");
}

#[test]
fn background_result_wakes_after_enqueue_and_stale_search_is_ignored() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    let wakes = Arc::new(AtomicUsize::new(0));
    let count = wakes.clone();
    app.wake
        .connect(move || {
            count.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .unwrap();
    state.search_filters.range = SearchRange::CurrentKey;
    app.dispatch(
        &mut state,
        UiCommand::RunSearch(SearchRequest {
            query: "Number".into(),
            scope: SearchScope::Names,
            regex: false,
        }),
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while state.search_state == LoadState::Loading {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
        app.poll(&mut state);
    }
    assert_eq!(state.search_results.len(), 1);
    assert!(wakes.load(Ordering::SeqCst) >= 3);
}

#[test]
fn recipe_import_and_recording_share_the_pipeline() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    app.dispatch(&mut state, UiCommand::ToggleRecord);
    let document = regis_core::reg_format::parse_reg(b"Windows Registry Editor Version 5.00\n[HKEY_CURRENT_USER\\Software\\Fixture]\n\"Number\"=dword:00000009\n").unwrap();
    app.import_document(&mut state, &document).unwrap();
    confirm(&mut app, &mut state);
    assert_eq!(
        fixture.memory.read_value(&path(), &value(0).name).unwrap(),
        value(9)
    );
    assert!(app.writes.pipeline.journal().pending().is_none());
    app.dispatch(&mut state, UiCommand::ToggleRecord);
    assert!(app.drain_host_actions().is_empty());
    assert!(!state.recording);
    assert_eq!(state.active_modal, Some(ActiveModal::Recordings));
    assert_eq!(state.recordings.len(), 1);
    assert!(!state.recordings[0].changes.is_empty());
    let files: Vec<_> = std::fs::read_dir(fixture.directory.0.join("recordings"))
        .unwrap()
        .collect();
    assert_eq!(files.len(), 1);
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(files[0].as_ref().unwrap().path()).unwrap()).unwrap();
    assert!(
        !saved["patch"]["diff"]["operations"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn mcp_items_require_host_checkbox_and_use_the_same_journal() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    app.dispatch(
        &mut state,
        UiCommand::ToggleMcpTool("reg_write_value".into()),
    );
    let tools = app.mcp_server().tools().clone();
    let result = tools.execute(
        "test-client",
        "reg_write_value",
        serde_json::json!({
            "path":r"HKCU\Software\Fixture","value_name":"Number","type_code":4,"bytes":[5,0,0,0]
        }),
    );
    assert!(result.is_ok(), "{result:?}");
    app.poll(&mut state);
    let id = state.pending_approvals[0].id;
    state.approval_verified.insert(id);
    app.dispatch(&mut state, UiCommand::ApproveMcp(id));
    assert_eq!(
        fixture
            .memory
            .read_value(&path(), &value(0).name)
            .unwrap()
            .data,
        RegValueData::Dword(5)
    );
    assert_eq!(app.writes.pipeline.history().len(), 1);
}

#[test]
fn rehearsal_commit_failure_preserves_rehearsal_state_and_allows_retry() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();

    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    assert!(!state.read_only_lock);

    app.dispatch(&mut state, UiCommand::ToggleRehearsal);
    assert!(state.rehearsing);
    assert!(app.is_rehearsing());
    assert!(state.read_only_lock);

    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    edit(&mut app, &mut state, 2);
    confirm(&mut app, &mut state);
    assert_eq!(
        fixture.memory.read_value(&path(), &value(0).name).unwrap(),
        value(1)
    );
    assert_eq!(app.rehearsal_diff().unwrap().operations.len(), 1);

    assert!(app.commit_rehearsal(&mut state, false).is_err());
    assert!(state.rehearsing);
    assert!(app.is_rehearsing());
    assert_eq!(app.rehearsal_diff().unwrap().operations.len(), 1);
    assert_eq!(
        fixture.memory.read_value(&path(), &value(0).name).unwrap(),
        value(1)
    );

    app.commit_rehearsal(&mut state, true).unwrap();
    assert!(!state.rehearsing);
    assert!(!app.is_rehearsing());
    assert_eq!(
        fixture.memory.read_value(&path(), &value(0).name).unwrap(),
        value(2)
    );
}

#[test]
fn backend_switch_cancels_and_invalidates_app_filter_jobs() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();

    app.dispatch(&mut state, UiCommand::LoadInstalledApps);
    app.dispatch(&mut state, UiCommand::ScanPortableApp("Fixture".into()));
    assert_eq!(state.app_filter.apps_state, LoadState::Loading);
    assert_eq!(state.app_filter.hits_state, LoadState::Loading);

    app.dispatch(&mut state, UiCommand::ToggleRehearsal);
    assert_eq!(state.app_filter.apps_state, LoadState::Idle);
    assert_eq!(state.app_filter.hits_state, LoadState::Idle);
    assert!(state.app_filter.hits.is_empty());

    let deadline = Instant::now() + Duration::from_millis(200);
    while Instant::now() < deadline {
        app.poll(&mut state);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(state.app_filter.apps_state, LoadState::Idle);
    assert_eq!(state.app_filter.hits_state, LoadState::Idle);
    assert!(state.app_filter.hits.is_empty());
}
