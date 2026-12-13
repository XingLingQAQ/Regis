use regis_d2d::{
    ui::{HitTarget, RegisView},
    window::InputEvent,
};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum HostEdit {
    DeleteKey(String),
    RenameValue { path: String, name: String },
}

pub(super) fn edit_target(view: &RegisView, event: &InputEvent) -> Option<HostEdit> {
    let state = &view.state;
    if state.active_modal.is_some()
        || state.active_drawer.is_some()
        || state.sidebar_mode == regis_d2d::ui::SidebarMode::ByApp
        || state.search_active
    {
        return None;
    }
    // The view owns menu activation for pointer and keyboard alike. Running
    // edits before dispatch leaves its pressed/capture state uncleared.
    let InputEvent::KeyDown {
        key,
        repeat: false,
        modifiers,
    } = event
    else {
        return None;
    };
    if modifiers.control
        || modifiers.alt
        || modifiers.windows
        || modifiers.shift
        || state.text_focus.is_some()
        || state.context_menu.is_some()
        || (view.size().width < regis_d2d::layout::NARROW_WIDTH && state.right_open)
    {
        return None;
    }
    if let Some(HitTarget::Tree(index) | HitTarget::ExpandTree(index)) = state.keyboard_focus {
        let node = state.tree_nodes.get(index)?;
        return (*key == 0x2e).then(|| HostEdit::DeleteKey(node.path.clone()));
    }
    if !matches!(state.keyboard_focus, Some(HitTarget::Value(_)) | None) {
        return None;
    }
    match (*key, state.selected_value) {
        (0x2e, None) => Some(HostEdit::DeleteKey(state.path().into())),
        (0x71, Some(index)) => Some(HostEdit::RenameValue {
            path: state.path().into(),
            name: state.current_values.get(index)?.value.name.clone(),
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use regis_core::{RegValue, RegValueData};
    use regis_d2d::{
        Point, Size,
        ui::*,
        window::{Modifiers, MouseButton, WindowHandler},
    };

    fn view() -> RegisView {
        RegisView::new(UiState {
            tabs: vec![TabState::new(1, r"HKCU\Software\Fixture")],
            current_values: vec![ValueState::new(RegValue::new(
                "Number",
                RegValueData::Dword(1),
            ))],
            selected_value: Some(0),
            ..Default::default()
        })
    }

    fn key(key: u32) -> InputEvent {
        InputEvent::KeyDown {
            key,
            repeat: false,
            modifiers: Modifiers::default(),
        }
    }

    #[test]
    fn f2_renames_the_value_not_its_parent_key() {
        let view = view();
        assert_eq!(
            edit_target(&view, &key(0x71)),
            Some(HostEdit::RenameValue {
                path: view.state.path().into(),
                name: "Number".into(),
            })
        );
    }

    #[test]
    fn delete_uses_tree_focus_even_with_a_selected_value() {
        let mut view = view();
        view.state
            .tree_nodes
            .push(TreeNode::new(r"HKCU\Software\Other", 1, 0));
        view.state.keyboard_focus = Some(HitTarget::Tree(0));
        assert_eq!(
            edit_target(&view, &key(0x2e)),
            Some(HostEdit::DeleteKey(r"HKCU\Software\Other".into()))
        );
        assert_eq!(edit_target(&view, &key(0x71)), None);
    }

    #[test]
    fn delete_without_a_value_targets_the_current_key() {
        let mut view = view();
        assert_eq!(edit_target(&view, &key(0x2e)), None);
        view.state.selected_value = None;
        assert_eq!(
            edit_target(&view, &key(0x2e)),
            Some(HostEdit::DeleteKey(view.state.path().into()))
        );
    }

    #[test]
    fn text_overlays_and_windows_shortcuts_do_not_trigger_writes() {
        let mut view = view();
        view.state.text_focus = Some(TextFocus::Address);
        assert_eq!(edit_target(&view, &key(0x71)), None);
        view.state.text_focus = None;
        view.state.active_modal = Some(ActiveModal::Settings);
        assert_eq!(edit_target(&view, &key(0x71)), None);
        view.state.active_modal = None;
        let event = InputEvent::KeyDown {
            key: 0x71,
            repeat: false,
            modifiers: Modifiers {
                windows: true,
                ..Default::default()
            },
        };
        assert_eq!(edit_target(&view, &event), None);
    }

    #[test]
    fn unrelated_controls_do_not_reuse_the_selected_value_or_current_key() {
        let mut view = view();
        for focus in [
            HitTarget::Refresh,
            HitTarget::CheckValue(0),
            HitTarget::OpenMcp,
        ] {
            view.state.keyboard_focus = Some(focus);
            assert_eq!(edit_target(&view, &key(0x71)), None);
            view.state.selected_value = None;
            assert_eq!(edit_target(&view, &key(0x2e)), None);
            view.state.selected_value = Some(0);
        }
    }

    #[test]
    fn narrow_inspector_blocks_background_tree_and_value_shortcuts() {
        let mut view = view();
        view.on_event(InputEvent::Resize {
            size: Size::new(1180.0, 640.0),
            dpi: 96.0,
        });
        view.state
            .tree_nodes
            .push(TreeNode::new(r"HKCU\Software\Other", 1, 0));
        view.state.right_open = true;
        for focus in [
            HitTarget::Tree(0),
            HitTarget::ExpandTree(0),
            HitTarget::Value(0),
        ] {
            view.state.keyboard_focus = Some(focus);
            for key_code in [0x2e, 0x71] {
                assert_eq!(edit_target(&view, &key(key_code)), None);
            }
        }
        view.state.right_open = false;
        assert!(matches!(
            edit_target(&view, &key(0x71)),
            Some(HostEdit::RenameValue { .. })
        ));
    }

    #[test]
    fn hidden_or_stale_edit_targets_never_receive_shortcuts() {
        let mut view = view();
        view.state.sidebar_mode = regis_d2d::ui::SidebarMode::ByApp;
        assert_eq!(edit_target(&view, &key(0x71)), None);
        view.state.sidebar_mode = regis_d2d::ui::SidebarMode::RegistryTree;
        view.state.search_active = true;
        assert_eq!(edit_target(&view, &key(0x2e)), None);
        view.state.search_active = false;
        view.state.selected_value = Some(usize::MAX);
        assert_eq!(edit_target(&view, &key(0x71)), None);
        view.state.keyboard_focus = Some(HitTarget::Tree(usize::MAX));
        assert_eq!(edit_target(&view, &key(0x2e)), None);
    }

    #[test]
    fn repeats_and_modified_keys_do_not_request_host_edits() {
        let view = view();
        for key in [0x2e, 0x71] {
            for (repeat, modifiers) in [
                (true, Modifiers::default()),
                (
                    false,
                    Modifiers {
                        control: true,
                        ..Default::default()
                    },
                ),
                (
                    false,
                    Modifiers {
                        alt: true,
                        ..Default::default()
                    },
                ),
                (
                    false,
                    Modifiers {
                        shift: true,
                        ..Default::default()
                    },
                ),
                (
                    false,
                    Modifiers {
                        windows: true,
                        ..Default::default()
                    },
                ),
            ] {
                assert_eq!(
                    edit_target(
                        &view,
                        &InputEvent::KeyDown {
                            key,
                            repeat,
                            modifiers
                        },
                    ),
                    None
                );
            }
        }
    }

    #[test]
    fn context_commands_are_reserved_for_the_view_for_mouse_and_keyboard() {
        let mut view = view();
        view.state.context_menu = Some(ContextMenu {
            position: Point::new(0.0, 0.0),
            kind: ContextMenuKind::TreeNode {
                path: r"HKCU\Software\Other".into(),
                index: 0,
            },
            selected: None,
        });
        let target = HitTarget::Context(ContextAction::Delete);
        let event = InputEvent::MouseUp {
            position: Point::new(0.0, 0.0),
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
        };
        assert_eq!(edit_target(&view, &event), None);
        view.state.keyboard_focus = Some(target);
        assert_eq!(edit_target(&view, &key(13)), None);
        assert_eq!(edit_target(&view, &key(32)), None);
    }
}
