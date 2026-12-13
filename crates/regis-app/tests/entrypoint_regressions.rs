mod common;

use common::{Fixture, SID, confirm, path};
use regis_app::{
    cli::{Command, parse},
    controller::AppController,
};
use regis_core::{
    RegBackend, RegPath, RegReadBackend, RegType, RegValueData, model::PrivilegeLevel,
};
use regis_d2d::ui::{HitTarget, KeyLoadError, LoadState, NewItemKind, UiCommand, UiState};
use std::time::{Duration, Instant};

const KEY: &str = r"HKCU\Software\Fixture";
const MISSING: &str = r"HKCU\Software\Fixture\Removed";

fn settle(app: &mut AppController<'_>, state: &mut UiState) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while state.values_state == LoadState::Loading {
        assert!(Instant::now() < deadline, "navigation timed out");
        std::thread::sleep(Duration::from_millis(1));
        app.poll(state);
    }
}

#[test]
fn restored_tabs_isolate_missing_keys_in_any_position_and_allow_retry() {
    for missing in [1, 2, 0] {
        let fixture = Fixture::new();
        let mut tabs = vec![r"HKCU\Software", KEY];
        tabs.insert(missing, MISSING);
        let args = ["--original-sid", SID]
            .into_iter()
            .chain(tabs.iter().flat_map(|tab| ["--tab", *tab]));
        let Command::Gui(initial) = parse(args).unwrap().command else {
            panic!("expected the GUI restart command");
        };
        let mut options = fixture.options();
        options.sid = "S-1-5-21-999-999-999-500".into();
        options.initial = initial;
        options.privilege = PrivilegeLevel::Admin;
        let (mut app, mut state) = AppController::new(&fixture.router, options).unwrap();

        assert!(state.read_only_lock);
        assert!(state.info_bar.as_ref().unwrap().message.contains(SID));
        assert_eq!(state.tabs.len(), tabs.len());
        for (tab, original) in state.tabs.iter().zip(&tabs) {
            assert_eq!(tab.path, RegPath::parse(original).unwrap().to_string());
        }
        assert_eq!(state.active_tab, tabs.len() - 1);
        assert_eq!(state.values_state, LoadState::Loading);
        settle(&mut app, &mut state);
        if missing != state.active_tab {
            assert_eq!(state.values_state, LoadState::Ready);
            assert_eq!(state.current_values[0].value.name, "Number");
            let id = state.tabs[missing].id;
            app.dispatch(&mut state, UiCommand::SwitchTab(id));
            settle(&mut app, &mut state);
        }
        assert_eq!(state.active_tab, missing);
        assert!(matches!(
            state.key_load_error,
            Some(KeyLoadError::NotFound(_))
        ));
        assert!(state.current_values.is_empty());

        let restored = path()
            .join(&"Removed".encode_utf16().collect::<Vec<_>>())
            .unwrap();
        fixture.memory.create_key(&restored).unwrap();
        app.dispatch(&mut state, UiCommand::Refresh);
        settle(&mut app, &mut state);
        assert_eq!(state.values_state, LoadState::Ready);
        assert!(state.key_load_error.is_none());
        let id = state.active().id;
        app.dispatch(&mut state, UiCommand::CloseTab(id));
        settle(&mut app, &mut state);
        assert_eq!(state.tabs.len(), 2);
        assert_eq!(state.values_state, LoadState::Ready);
        assert!(state.read_only_lock);
    }
}

#[test]
fn unavailable_restored_backend_never_displays_previous_tab_rows() {
    let fixture = Fixture::new();
    let mut options = fixture.options();
    // No native backend is enabled in this synthetic session.
    options.initial.tabs = vec![r"\Registry\Machine\Mock".into(), KEY.into()];
    let (mut app, mut state) = AppController::new(&fixture.router, options).unwrap();
    settle(&mut app, &mut state);
    assert_eq!(state.current_values.len(), 1);
    let id = state.tabs[1].id;
    app.dispatch(&mut state, UiCommand::SwitchTab(id));
    settle(&mut app, &mut state);
    assert_eq!(state.active().id, id);
    assert_eq!(state.address_input, state.path());
    assert!(state.current_values.is_empty());
    assert!(state.key_load_error.is_some());
    app.dispatch(&mut state, UiCommand::CloseTab(id));
    settle(&mut app, &mut state);
    assert_eq!(state.values_state, LoadState::Ready);
    assert_eq!(state.current_values.len(), 1);
}

#[test]
fn invalid_tab_syntax_is_not_treated_as_a_missing_registry_key() {
    let fixture = Fixture::new();
    let mut options = fixture.options();
    options.initial.tabs.push(r"UNKNOWN\Software".into());
    assert!(AppController::new(&fixture.router, options).is_err());
}

#[test]
fn explicit_jump_keeps_the_named_value_when_other_tabs_are_restored() {
    let fixture = Fixture::new();
    let Command::Gui(initial) = parse(["jump", KEY, "/v", "Number", "--tab", MISSING])
        .unwrap()
        .command
    else {
        panic!("expected the GUI jump command");
    };
    let mut options = fixture.options();
    options.initial = initial;
    let (mut app, mut state) = AppController::new(&fixture.router, options).unwrap();
    settle(&mut app, &mut state);
    assert_eq!(state.tabs.len(), 2);
    assert_eq!(state.active_tab, 0);
    assert_eq!(
        state.current_values[state.selected_value.unwrap()]
            .value
            .name,
        "Number"
    );
}

#[test]
fn new_key_form_preserves_exact_initial_value_name_through_confirmation() {
    for (name, data) in [
        (" Name ", "text"),
        ("   ", ""),
        ("\u{3000}名称\u{3000}", "text"),
        ("", "default"),
    ] {
        let fixture = Fixture::new();
        let (mut app, mut state) = fixture.controller();
        app.dispatch(&mut state, UiCommand::ToggleReadOnly);
        state.open_new(NewItemKind::Key);
        state.new_name = "Child".into();
        state.new_type = RegType::Sz;
        state.new_value_name = name.into();
        state.new_value_data = data.into();
        let commands = state.activate(HitTarget::SubmitNew);
        let [
            UiCommand::CreateKey {
                initial_value: Some(initial),
                ..
            },
        ] = commands.as_slice()
        else {
            panic!("expected one initial value for {name:?}");
        };
        assert_eq!(initial.name, name);
        app.dispatch(&mut state, commands.into_iter().next().unwrap());
        assert_eq!(state.confirmation_changes.len(), 2);
        assert_eq!(state.confirmation_changes[1].name, name);
        confirm(&mut app, &mut state);

        let child = path()
            .join(&"Child".encode_utf16().collect::<Vec<_>>())
            .unwrap();
        let written = fixture.memory.list_values(&child).unwrap();
        assert_eq!(written.len(), 1);
        assert_eq!(written[0].name, name.encode_utf16().collect::<Vec<_>>());
        assert_eq!(
            written[0].data,
            RegValueData::Sz(data.encode_utf16().chain([0]).collect())
        );
    }
}

#[test]
fn empty_initial_fields_omit_the_value_and_nul_is_rejected() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    state.open_new(NewItemKind::Key);
    state.new_name = "Empty".into();
    state.new_value_name = "bad\0name".into();
    assert!(state.activate(HitTarget::SubmitNew).is_empty());
    assert!(state.form_error.is_some());
    assert!(!state.form_submitting);
    state.new_value_name.clear();
    assert!(matches!(
        state.activate(HitTarget::SubmitNew).as_slice(),
        [UiCommand::CreateKey {
            initial_value: None,
            ..
        }]
    ));
}

#[test]
fn standalone_value_form_uses_the_same_exact_name_as_the_initial_value() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    state.open_new(NewItemKind::Value);
    state.new_name = " Name ".into();
    state.new_type = RegType::Sz;
    state.new_value_data = "text".into();
    let commands = state.activate(HitTarget::SubmitNew);
    assert_eq!(commands.len(), 1);
    app.dispatch(&mut state, commands.into_iter().next().unwrap());
    assert_eq!(state.confirmation_changes[0].name, " Name ");
    confirm(&mut app, &mut state);
    let raw_name = " Name ".encode_utf16().collect::<Vec<_>>();
    let written = fixture.memory.read_value(&path(), &raw_name).unwrap();
    assert_eq!(written.name, raw_name);
}
