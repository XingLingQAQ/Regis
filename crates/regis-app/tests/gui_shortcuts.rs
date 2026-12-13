#![cfg(windows)]
mod common;

use common::*;
use regis_app::gui::RegisAppHost;
use regis_core::{
    CanonicalPath, CanonicalRoot, RegBackend, RegError, RegReadBackend, RegView, model::ExpertMode,
    shield::RiskTier,
};
use regis_d2d::{
    ui::*,
    window::{InputEvent, Modifiers, WindowHandler},
};

fn key(host: &mut RegisAppHost<'_>, key: u32) {
    assert!(host.on_event(InputEvent::KeyDown {
        key,
        repeat: false,
        modifiers: Modifiers::default(),
    }));
}

fn activate(host: &mut RegisAppHost<'_>, target: HitTarget) {
    host.view.activate(target);
    host.on_event(InputEvent::Tick);
}

fn confirm_ui(host: &mut RegisAppHost<'_>) {
    let state = &mut host.view.state;
    assert_eq!(state.active_modal, Some(ActiveModal::DangerGuard));
    assert_eq!(state.keyboard_focus, Some(HitTarget::CloseOverlay));
    assert!(state.text_focus.is_none());
    assert!(state.pending_command.is_none());
    assert!(!state.confirmation_changes.is_empty());
    if state.confirmation_tier == RiskTier::T0 {
        activate(host, HitTarget::ConfirmDanger);
        assert_eq!(host.view.state.active_modal, Some(ActiveModal::DangerGuard));
        let name = host
            .view
            .state
            .danger_guard
            .as_ref()
            .unwrap()
            .path
            .rsplit('\\')
            .next()
            .unwrap()
            .to_owned();
        activate(host, HitTarget::Focus(TextFocus::ConfirmName));
        host.view.insert_text(TextFocus::ConfirmName, &name);
    }
    activate(host, HitTarget::ConfirmDanger);
    assert!(host.view.state.active_modal.is_none());
}

fn protected(fixture: &Fixture, subkey: &str) -> CanonicalPath {
    fixture.memory.mount_root(CanonicalRoot::Hklm).unwrap();
    let mut path = CanonicalPath::new(CanonicalRoot::Hklm, RegView::Bits64, vec![]).unwrap();
    for component in subkey.split('\\') {
        path = path
            .join(&component.encode_utf16().collect::<Vec<_>>())
            .unwrap();
        fixture.memory.create_key(&path).unwrap();
    }
    fixture.memory.set_value(&path, &value(1)).unwrap();
    path
}

#[test]
fn tree_delete_flows_through_host_shield_confirmation_and_undo_for_all_tiers() {
    for (subkey, tier) in [
        (r"Software\Fixture", RiskTier::T2),
        (
            r"Software\Microsoft\Windows\CurrentVersion\Run",
            RiskTier::T1,
        ),
        ("SAM", RiskTier::T0),
    ] {
        for expand in [false, true] {
            let fixture = Fixture::new();
            let target = protected(&fixture, subkey);
            let child = target.join(&[b'C' as u16]).unwrap();
            fixture.memory.create_key(&child).unwrap();
            fixture.memory.set_value(&child, &value(7)).unwrap();
            let before = fixture
                .memory
                .capture(std::slice::from_ref(&target))
                .unwrap();
            let (app, state) = fixture.controller();
            let mut host = RegisAppHost::new(app, RegisView::new(state));
            activate(&mut host, HitTarget::ReadOnly);
            host.controller.writes.expert = ExpertMode::Enabled;
            activate(&mut host, HitTarget::Value(0));
            let index = host.view.state.tree_nodes.len();
            host.view
                .state
                .tree_nodes
                .push(TreeNode::new(format!("HKLM\\{subkey}"), 1, 0));
            host.view.state.keyboard_focus = Some(if expand {
                HitTarget::ExpandTree(index)
            } else {
                HitTarget::Tree(index)
            });
            key(&mut host, 0x2e);
            assert_eq!(host.view.state.confirmation_tier, tier);
            assert_eq!(host.view.state.confirmation_changes.len(), 1);
            assert_eq!(
                fixture
                    .memory
                    .capture(std::slice::from_ref(&target))
                    .unwrap(),
                before
            );
            assert!(host.controller.writes.pipeline.history().is_empty());
            key(&mut host, 13);
            assert!(host.view.state.active_modal.is_none());
            assert!(host.controller.writes.pipeline.history().is_empty());
            key(&mut host, 0x2e);
            confirm_ui(&mut host);
            assert!(matches!(
                fixture.memory.get_key_meta(&target),
                Err(RegError::NotFound(_))
            ));
            assert_eq!(
                fixture.memory.read_value(&path(), &value(0).name).unwrap(),
                value(1)
            );
            assert_eq!(host.view.state.undo_depth, 1);
            activate(&mut host, HitTarget::Undo);
            confirm_ui(&mut host);
            assert_eq!(
                fixture
                    .memory
                    .capture(std::slice::from_ref(&target))
                    .unwrap(),
                before
            );
            assert_eq!(host.controller.writes.pipeline.journal().audits().len(), 2);
            assert!(
                host.controller
                    .writes
                    .pipeline
                    .journal()
                    .pending()
                    .is_none()
            );
        }
    }
}

fn rename_with_f2(host: &mut RegisAppHost<'_>) {
    key(host, 0x71);
    assert_eq!(
        host.view.state.active_modal,
        Some(ActiveModal::NewItem(NewItemKind::RenameValue))
    );
    assert_eq!(host.view.state.text_focus, Some(TextFocus::NewName));
    host.view.insert_text(TextFocus::NewName, "Renamed");
    key(host, 13);
}

#[test]
fn value_f2_flows_through_shared_input_shield_and_durable_undo_for_all_tiers() {
    for (subkey, tier) in [
        (r"Software\Fixture", RiskTier::T2),
        (
            r"Software\Microsoft\Windows\CurrentVersion\Run",
            RiskTier::T1,
        ),
        ("SAM", RiskTier::T0),
    ] {
        let fixture = Fixture::new();
        let target = protected(&fixture, subkey);
        let (mut app, mut state) = fixture.controller();
        app.dispatch(&mut state, UiCommand::Navigate(format!("HKLM\\{subkey}")));
        let mut host = RegisAppHost::new(app, RegisView::new(state));
        activate(&mut host, HitTarget::ReadOnly);
        host.controller.writes.expert = ExpertMode::Enabled;
        activate(&mut host, HitTarget::Value(0));
        rename_with_f2(&mut host);
        assert_eq!(host.view.state.confirmation_tier, tier);
        assert_eq!(host.view.state.confirmation_changes.len(), 2);
        assert_eq!(fixture.memory.list_values(&target).unwrap(), [value(1)]);
        assert!(host.controller.writes.pipeline.history().is_empty());
        confirm_ui(&mut host);
        let renamed: Vec<_> = "Renamed".encode_utf16().collect();
        assert_eq!(
            fixture.memory.read_value(&target, &renamed).unwrap().data,
            value(1).data
        );
        assert!(matches!(
            fixture.memory.read_value(&target, &value(0).name),
            Err(RegError::NotFound(_))
        ));
        assert_eq!(host.view.state.undo_depth, 2);
        for _ in 0..2 {
            activate(&mut host, HitTarget::Undo);
            confirm_ui(&mut host);
        }
        assert_eq!(fixture.memory.list_values(&target).unwrap(), [value(1)]);
        assert_eq!(host.controller.writes.pipeline.journal().audits().len(), 4);
        assert!(
            host.controller
                .writes
                .pipeline
                .journal()
                .pending()
                .is_none()
        );
    }
}

#[test]
fn host_shortcuts_report_readonly_instead_of_silently_dropping_writes() {
    let fixture = Fixture::new();
    let (app, state) = fixture.controller();
    let mut host = RegisAppHost::new(app, RegisView::new(state));
    activate(&mut host, HitTarget::Value(0));
    let initial_toasts = host.view.state.toasts.len();
    key(&mut host, 0x71);
    assert_eq!(host.view.state.toasts.len(), initial_toasts + 1);
    host.view
        .state
        .tree_nodes
        .push(TreeNode::new(r"HKCU\Software\Fixture", 1, 0));
    host.view.state.keyboard_focus = Some(HitTarget::Tree(host.view.state.tree_nodes.len() - 1));
    key(&mut host, 0x2e);
    // Identical ReadOnlyLocked toasts are deduplicated in place rather than stacked.
    assert_eq!(host.view.state.toasts.len(), initial_toasts + 1);
    assert!(
        host.view.state.toasts[initial_toasts..]
            .iter()
            .all(|toast| toast.message == RegError::ReadOnlyLocked.to_string())
    );
    assert!(host.view.state.active_modal.is_none());
    assert!(host.controller.writes.pipeline.history().is_empty());
}

#[test]
fn stale_shortcut_confirmation_surfaces_conflict_without_a_write() {
    let fixture = Fixture::new();
    let (app, state) = fixture.controller();
    let mut host = RegisAppHost::new(app, RegisView::new(state));
    activate(&mut host, HitTarget::ReadOnly);
    host.view
        .state
        .tree_nodes
        .push(TreeNode::new(r"HKCU\Software\Fixture", 1, 0));
    host.view.state.keyboard_focus = Some(HitTarget::Tree(host.view.state.tree_nodes.len() - 1));
    key(&mut host, 0x2e);
    fixture.memory.set_value(&path(), &value(7)).unwrap();
    confirm_ui(&mut host);
    assert_eq!(
        fixture.memory.read_value(&path(), &value(0).name).unwrap(),
        value(7)
    );
    assert!(host.controller.writes.pipeline.history().is_empty());
    assert!(
        host.view
            .state
            .toasts
            .iter()
            .any(|toast| toast.message.contains("changed"))
    );
}

#[test]
fn menu_gestures_are_owned_by_view_and_never_apply_an_unconfirmed_edit() {
    use regis_app::controller::AppController;
    use regis_d2d::{D2dResources, Point, RenderSurface, Size, window::MouseButton};

    fn center(host: &RegisAppHost<'_>, target: HitTarget) -> Point {
        host.view
            .hit_map()
            .regions()
            .iter()
            .rev()
            .find(|region| region.target == target)
            .unwrap_or_else(|| panic!("missing target: {target:?}"))
            .rect
            .center()
    }
    fn down(host: &mut RegisAppHost<'_>, position: Point, button: MouseButton) {
        host.on_event(InputEvent::MouseDown {
            position,
            button,
            modifiers: Modifiers::default(),
        });
    }
    fn up(host: &mut RegisAppHost<'_>, position: Point) {
        host.on_event(InputEvent::MouseUp {
            position,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
        });
    }
    let resources = D2dResources::new().unwrap();
    let mut surface = RenderSurface::offscreen(&resources, 1440, 900, 96.).unwrap();
    let mut render = |host: &mut RegisAppHost<'_>| {
        surface
            .draw(|ctx| {
                host.paint(ctx, Size::new(1440., 900.));
                Ok(())
            })
            .unwrap();
    };
    for tree in [false, true] {
        for mode in ["disabled", "pointer", "keyboard"] {
            let fixture = Fixture::new();
            let mut options = fixture.options();
            options.start_http = false;
            options.auto_index = false;
            options.index_cache_path = None;
            options.windows_watch = false;
            options.auto_refresh_interval = None;
            let (controller, mut state) = AppController::new(&fixture.router, options).unwrap();
            state.tree_nodes = vec![TreeNode::new(state.path().to_owned(), 0, 0)];
            let mut host = RegisAppHost::new(controller, RegisView::new(state));
            if mode != "disabled" {
                activate(&mut host, HitTarget::ReadOnly);
            }
            render(&mut host);
            let original = fixture.memory.list_values(&path()).unwrap();
            let row = if tree {
                HitTarget::Tree(0)
            } else {
                HitTarget::Value(0)
            };
            let point = center(&host, row);
            down(&mut host, point, MouseButton::Right);
            render(&mut host);
            let action = if tree {
                ContextAction::Delete
            } else {
                ContextAction::RenameValue
            };
            let target = HitTarget::Context(action);
            if mode == "disabled" {
                let point = center(&host, HitTarget::Disabled(Box::new(target)));
                down(&mut host, point, MouseButton::Left);
                up(&mut host, point);
                assert!(host.view.state.active_modal.is_none());
            } else {
                let point = center(&host, target);
                let other = center(
                    &host,
                    HitTarget::Context(if tree {
                        ContextAction::CopyPath
                    } else {
                        ContextAction::CopyName
                    }),
                );
                up(&mut host, point);
                down(&mut host, other, MouseButton::Left);
                up(&mut host, point);
                down(&mut host, point, MouseButton::Left);
                up(&mut host, Point::new(-1., -1.));
                down(&mut host, point, MouseButton::Left);
                host.on_event(InputEvent::CancelPointer);
                up(&mut host, point);
                assert!(host.view.state.active_modal.is_none());
                assert!(host.view.state.context_menu.is_some());
                if mode == "keyboard" {
                    let menu = host.view.state.context_menu.as_ref().unwrap();
                    let index = host.view.state.context_entries(menu).iter().position(|entry| {
                        matches!(entry, ContextMenuEntry::Item { action: item, enabled: true, .. } if *item == action)
                    }).unwrap();
                    for _ in 0..24 {
                        if host.view.state.context_menu.as_ref().unwrap().selected == Some(index) {
                            break;
                        }
                        key(&mut host, 0x28);
                    }
                    key(&mut host, 13);
                } else {
                    down(&mut host, point, MouseButton::Left);
                    up(&mut host, point);
                }
                assert!(host.view.pressed_target().is_none());
                assert!(host.view.state.context_menu.is_none());
                assert_eq!(
                    host.view.state.active_modal,
                    Some(if tree {
                        ActiveModal::DangerGuard
                    } else {
                        ActiveModal::NewItem(NewItemKind::RenameValue)
                    })
                );
            }
            assert_eq!(fixture.memory.list_values(&path()).unwrap(), original);
            assert!(host.controller.writes.pipeline.history().is_empty());
        }
    }
}
