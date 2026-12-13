//! Targeted acceptance checks with MemoryBackend; no desktop or registry access.
mod common;

use common::*;
use regis_app::controller::HostAction;
use regis_core::{RegBackend, RegPath, RegReadBackend};
use regis_d2d::{
    ui::*,
    window::{InputEvent, Modifiers, WindowHandler},
};

fn key(view: &mut RegisView, key: u32, control: bool) {
    view.on_event(InputEvent::KeyDown {
        key,
        repeat: false,
        modifiers: Modifiers {
            control,
            ..Default::default()
        },
    });
}

#[test]
fn reopening_commands_after_unicode_selection_uses_the_new_input_range() {
    let fixture = Fixture::new();
    let (_app, state) = fixture.controller();
    let mut view = RegisView::new(state);
    key(&mut view, b'K'.into(), true);
    assert_eq!(view.state.active_modal, Some(ActiveModal::Commands));
    view.insert_text(TextFocus::Command, "上次的命令🧭");
    key(&mut view, b'A'.into(), true);
    key(&mut view, 27, false);
    assert_eq!(view.state.active_modal, Some(ActiveModal::Commands));
    key(&mut view, 27, false);
    assert!(view.state.active_modal.is_none());
    key(&mut view, b'K'.into(), true);
    assert_eq!(view.state.text_focus, Some(TextFocus::Command));
    assert!(view.state.command_query.is_empty());
    key(&mut view, 8, false);
    view.insert_text(TextFocus::Command, "中");
    assert_eq!(view.state.command_query, "中");
    key(&mut view, 8, false);
    assert!(view.state.command_query.is_empty());
}

#[test]
fn new_subkey_command_opens_the_form_not_another_menu() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    let mut view = RegisView::new(state);
    key(&mut view, b'K'.into(), true);
    view.insert_text(TextFocus::Command, "新建子键");
    key(&mut view, 13, false);
    assert_eq!(
        view.state.active_modal,
        Some(ActiveModal::NewItem(NewItemKind::Key))
    );
    assert!(view.state.context_menu.is_none());
    assert!(view.drain_commands().is_empty());
    assert_eq!(
        fixture.memory.read_value(&path(), &value(0).name).unwrap(),
        value(1)
    );
}

#[test]
fn recipe_cards_declare_targets_and_gate_missing_prerequisites_before_approval() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    assert!(!state.recipes.is_empty());
    for recipe in regis_core::recipes::builtin_recipes() {
        let card = state.recipes.iter().find(|r| r.id == recipe.id).unwrap();
        assert!(card.description.contains("权限："));
        assert!(card.description.contains("重启："));
        for op in &recipe.operations {
            assert!(card.description.contains(&op.path().to_string()));
        }
    }
    let recipe = regis_core::recipes::builtin_recipes()
        .into_iter()
        .find(|r| !r.required_keys().is_empty())
        .unwrap();
    app.dispatch(&mut state, UiCommand::ApplyRecipe(recipe.id));
    assert!(state.danger_guard.is_none());
    assert!(app.writes.pipeline.journal().pending().is_none());
    assert!(app.writes.pipeline.journal().audits().is_empty());
    assert!(
        state
            .toasts
            .iter()
            .any(|t| t.message.contains("前置条件") || t.message.contains("权限"))
    );
}

#[test]
fn missing_background_roots_are_inline_but_requested_missing_targets_still_report() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    assert!(state.tree_nodes.iter().any(|root| {
        root.path == "HKEY_CLASSES_ROOT" && matches!(root.children_state, LoadState::Error(_))
    }));
    state.toasts.clear();
    app.dispatch(
        &mut state,
        UiCommand::Navigate(r"HKCU\Software\Absent".into()),
    );
    assert!(
        state
            .toasts
            .iter()
            .any(|toast| toast.message.contains("未找到"))
    );
}

#[test]
fn undoing_a_large_deletion_requires_loss_review_even_when_the_tree_is_absent() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    let parent = path();
    let child = |index: u32| {
        parent
            .join(&format!("K{index}").encode_utf16().collect::<Vec<_>>())
            .unwrap()
    };
    for index in 0..10_000 {
        fixture.memory.create_key(&child(index)).unwrap();
    }
    app.delete_key(
        &mut state,
        RegPath::parse(r"HKCU\Software\Fixture").unwrap(),
    )
    .unwrap();
    let id = state.danger_guard.as_ref().unwrap().request_id;
    confirm(&mut app, &mut state);
    assert!(
        app.drain_host_actions()
            .iter()
            .any(|a| matches!(a, HostAction::ConfirmLoss { id: current, .. } if *current == id))
    );
    assert!(fixture.memory.get_key_meta(&child(9999)).is_ok());
    app.confirm_with_loss(&mut state, id, true).unwrap();
    assert!(fixture.memory.get_key_meta(&parent).is_err());
    app.dispatch(&mut state, UiCommand::Undo);
    let undo_id = state.danger_guard.as_ref().unwrap().request_id;
    assert_ne!(id, undo_id);
    confirm(&mut app, &mut state);
    assert!(app.drain_host_actions().iter().any(|a| matches!(a, HostAction::ConfirmLoss { id, detail } if *id == undo_id && detail.contains("撤销"))));
    assert!(fixture.memory.get_key_meta(&parent).is_err());
    assert!(app.confirm_with_loss(&mut state, id, true).is_err());
    app.confirm_with_loss(&mut state, undo_id, true).unwrap();
    assert_eq!(
        fixture
            .memory
            .capture(std::slice::from_ref(&parent))
            .unwrap()
            .keys
            .len(),
        10_001
    );
    assert!(fixture.memory.get_key_meta(&child(9999)).is_ok());
    assert!(app.writes.pipeline.journal().pending().is_none());
}
