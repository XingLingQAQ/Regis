use super::*;

#[test]
fn typed_search_fields_toggle_independently() {
    let mut state = sample::workspace();
    for (field, expected) in [
        (SearchField::Keys, (false, true, true)),
        (SearchField::Names, (false, false, true)),
        (SearchField::Data, (false, false, false)),
        (SearchField::Keys, (true, false, false)),
    ] {
        assert!(state.activate(HitTarget::SearchMatch(field)).is_empty());
        let filters = &state.search_filters;
        assert_eq!((filters.keys, filters.names, filters.data), expected);
    }
}

#[test]
fn context_actions_expose_supported_operations_per_kind() {
    let state = sample::workspace();
    let tree_menu = ContextMenu::new(
        crate::Point::new(0.0, 0.0),
        ContextMenuKind::TreeNode {
            path: state.path().into(),
            index: 0,
        },
    );
    let entries = state.context_entries(&tree_menu);
    assert!(entries.iter().any(|e| matches!(
        e,
        ContextMenuEntry::Item {
            action: ContextAction::Rename,
            ..
        }
    )));
    assert!(entries.iter().any(|e| matches!(
        e,
        ContextMenuEntry::Item {
            action: ContextAction::Delete,
            ..
        }
    )));

    let value_menu = ContextMenu::new(
        crate::Point::new(0.0, 0.0),
        ContextMenuKind::ValueRow {
            path: state.path().into(),
            index: 0,
        },
    );
    let entries = state.context_entries(&value_menu);
    assert!(entries.iter().any(|e| matches!(
        e,
        ContextMenuEntry::Item {
            action: ContextAction::RenameValue,
            ..
        }
    )));
    assert!(entries.iter().any(|e| matches!(
        e,
        ContextMenuEntry::Item {
            action: ContextAction::Delete,
            ..
        }
    )));

    let new_menu = ContextMenu::new(
        crate::Point::new(0.0, 0.0),
        ContextMenuKind::NewMenu {
            path: state.path().into(),
        },
    );
    let new_entries = state.context_entries(&new_menu);
    assert_eq!(new_entries.len(), 2);
    assert!(matches!(
        new_entries[0],
        ContextMenuEntry::Item {
            action: ContextAction::NewKey,
            ..
        }
    ));
    assert!(matches!(
        new_entries[1],
        ContextMenuEntry::Item {
            action: ContextAction::NewValue,
            ..
        }
    ));
}

#[test]
fn numeric_edits_preserve_type_endianness_and_the_active_buffer() {
    for data in [
        RegValueData::Dword(0),
        RegValueData::DwordBigEndian(0),
        RegValueData::Qword(0),
    ] {
        let kind = data.reg_type();
        let mut draft = InspectorDraft::new("HKCU".into(), RegValue::new("n", data));
        draft.edit(InspectorField::Hex, "0000002a".into());
        assert_eq!(draft.buffer(InspectorField::Hex), "0000002a");
        assert_eq!(draft.buffer(InspectorField::Unsigned), "42");
        assert_eq!(draft.buffer(InspectorField::Signed), "42");
        assert_eq!(draft.number(), Some(42));
        assert_eq!(draft.value.reg_type(), kind);
        let raw = draft.value.data.to_raw();
        assert_eq!(RegValueData::from_raw(kind, raw), draft.value.data);
        draft.edit(InspectorField::Signed, "-1".into());
        assert_eq!(draft.buffer(InspectorField::Signed), "-1");
        assert!(draft.value.data.to_raw().iter().all(|b| *b == 255));
        let valid = draft.value.data.clone();
        draft.edit(InspectorField::Unsigned, "18446744073709551616".into());
        assert!(draft.error.is_some());
        assert_eq!(draft.value.data, valid);
        assert_eq!(
            draft.buffer(InspectorField::Unsigned),
            "18446744073709551616"
        );
    }
}

#[test]
fn text_edits_preserve_string_kind_and_reject_nul_without_changing_value() {
    for data in [
        RegValueData::Sz(vec![0]),
        RegValueData::ExpandSz(vec![0]),
        RegValueData::Link(vec![0]),
    ] {
        let kind = data.reg_type();
        let mut draft = InspectorDraft::new("HKCU".into(), RegValue::new("text", data));
        draft.edit(InspectorField::Text, "路径🦀".into());
        assert_eq!(draft.value.reg_type(), kind);
        assert_eq!(draft.buffer(InspectorField::Text), "路径🦀");
        let valid = draft.value.data.clone();
        draft.edit(InspectorField::Text, "bad\0text".into());
        assert!(draft.error.is_some());
        assert_eq!(draft.value.data, valid);
    }
}

#[cfg(windows)]
mod native {
    use super::*;
    use crate::window::{InputEvent, Modifiers, WindowHandler};

    fn key(view: &mut RegisView, key: u32) {
        view.on_event(InputEvent::KeyDown {
            key,
            repeat: false,
            modifiers: Modifiers::default(),
        });
    }

    #[test]
    fn f2_does_not_rename_a_key_from_value_or_unrelated_focus() {
        for target in [
            None,
            Some(HitTarget::Value(1)),
            Some(HitTarget::CheckValue(1)),
            Some(HitTarget::Refresh),
        ] {
            let mut view = RegisView::new(sample::workspace());
            view.state.keyboard_focus = target;
            let path = view.state.path().to_owned();
            key(&mut view, 0x71);
            assert!(view.state.active_modal.is_none());
            assert!(view.drain_commands().is_empty());
            assert_eq!(view.state.path(), path);
        }
    }

    #[test]
    fn f2_uses_the_focused_tree_path_for_both_tree_targets() {
        for target in [HitTarget::Tree(3), HitTarget::ExpandTree(3)] {
            let mut view = RegisView::new(sample::workspace());
            let path = view.state.tree_nodes[3].path.clone();
            view.state.keyboard_focus = Some(target);
            key(&mut view, 0x71);
            assert_eq!(
                view.state.active_modal,
                Some(ActiveModal::NewItem(NewItemKind::RenameKey))
            );
            assert_eq!(view.state.new_item_path, path);
            view.insert_text(TextFocus::NewName, "Renamed");
            key(&mut view, 13);
            assert_eq!(
                view.drain_commands(),
                [UiCommand::RenameKey {
                    path,
                    name: "Renamed".into(),
                }]
            );
        }
    }

    #[test]
    fn f2_respects_readonly_root_text_and_overlay_boundaries() {
        let mut view = RegisView::new(sample::workspace());
        view.state.keyboard_focus = Some(HitTarget::Tree(0));
        key(&mut view, 0x71);
        assert!(view.state.active_modal.is_none());
        view.state.keyboard_focus = Some(HitTarget::Tree(3));
        view.state.read_only_lock = true;
        key(&mut view, 0x71);
        assert!(view.state.active_modal.is_none());
        view.state.read_only_lock = false;
        view.activate(HitTarget::Focus(TextFocus::Address));
        key(&mut view, 0x71);
        assert!(view.state.active_modal.is_none());
        view.activate(HitTarget::Settings);
        key(&mut view, 0x71);
        assert_eq!(view.state.active_modal, Some(ActiveModal::Settings));
        assert!(view.drain_commands().is_empty());
    }

    #[test]
    fn tree_delete_cannot_dispatch_a_stale_selected_value_delete() {
        for target in [
            HitTarget::Tree(0),
            HitTarget::Tree(3),
            HitTarget::ExpandTree(3),
        ] {
            let mut view = RegisView::new(sample::workspace());
            view.activate(HitTarget::Value(1));
            view.drain_commands();
            view.state.keyboard_focus = Some(target);
            key(&mut view, 0x2E);
            assert!(view.state.active_modal.is_none());
            assert!(view.state.pending_command.is_none());
            assert!(view.drain_commands().is_empty());
            view.state.keyboard_focus = Some(HitTarget::Value(1));
            key(&mut view, 0x2E);
            assert_eq!(view.state.active_modal, Some(ActiveModal::DangerGuard));
            assert_eq!(
                view.state.pending_command,
                Some(UiCommand::DeleteValue {
                    path: view.state.path().into(),
                    name: view.state.current_values[1].value.name.clone(),
                })
            );
            assert!(view.drain_commands().is_empty());
        }
    }
}
