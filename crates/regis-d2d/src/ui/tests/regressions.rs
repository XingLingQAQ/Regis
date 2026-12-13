use super::*;

#[test]
fn reselecting_the_same_value_keeps_an_unsaved_draft() {
    let mut state = sample::workspace();
    state.activate(HitTarget::ToggleBit(7));
    let draft = state.inspector_draft.clone();
    state.activate(HitTarget::Value(4));
    assert_eq!(state.inspector_draft, draft);
    state.activate(HitTarget::Value(0));
    assert_eq!(
        state.inspector_draft.as_ref().unwrap().original,
        state.current_values[0].value
    );
}

#[test]
fn removing_a_multistring_line_does_not_accept_another_invalid_line() {
    let original = RegValue::new(
        "Multi",
        RegValueData::MultiSz(vec![
            "first".encode_utf16().collect(),
            "second".encode_utf16().collect(),
        ]),
    );
    let mut draft = InspectorDraft::new("HKCU".into(), original.clone());
    draft.edit(InspectorField::MultiLine(0), "bad\0entry".into());
    draft.remove_line(1);
    assert!(draft.error.is_some());
    assert_eq!(draft.value, original);
    draft.edit(InspectorField::MultiLine(0), "valid".into());
    assert!(draft.error.is_none());
    assert_eq!(
        draft.value.data,
        RegValueData::MultiSz(vec!["valid".encode_utf16().collect()])
    );
}

#[test]
fn malformed_text_and_repeated_hex_prefixes_are_not_coerced() {
    let value = RegValue::new("Text", RegValueData::string("original"));
    let mut draft = InspectorDraft::new("HKCU".into(), value.clone());
    draft.edit(InspectorField::Text, "truncated\0suffix".into());
    assert!(draft.error.is_some());
    assert_eq!(draft.value, value);
    let mut draft =
        InspectorDraft::new("HKCU".into(), RegValue::new("Mask", RegValueData::Dword(0)));
    draft.edit(InspectorField::Hex, "0x0x10".into());
    assert!(draft.error.is_some());
    assert_eq!(draft.number(), Some(0));
}

#[test]
fn backend_edit_failure_is_retryable_without_changing_the_draft() {
    let mut state = sample::workspace();
    let snapshot = state.current_values.clone();
    state.activate(HitTarget::ToggleBit(0));
    let command = state.activate(HitTarget::ApplyEdit);
    state
        .inspector_draft
        .as_mut()
        .unwrap()
        .finish_apply(Err("Access denied".into()));
    let draft = state.inspector_draft.as_ref().unwrap();
    assert!(draft.dirty && draft.error.is_none() && draft.submit_error.is_some());
    assert_eq!(state.activate(HitTarget::ApplyEdit), command);
    state.inspector_draft.as_mut().unwrap().finish_apply(Ok(()));
    let draft = state.inspector_draft.as_ref().unwrap();
    assert!(!draft.dirty && !draft.submitting && draft.submit_error.is_none());
    assert_eq!(draft.original, draft.value);
    assert_eq!(
        state.current_values, snapshot,
        "only the adapter replaces backend snapshots"
    );
}

#[test]
fn opening_another_overlay_cancels_the_old_delete_confirmation() {
    let mut state = sample::workspace();
    state.activate(HitTarget::DeleteValue);
    state.activate(HitTarget::Search);
    assert!(state.pending_command.is_none() && state.danger_guard.is_none());
    state.show_danger_guard(DangerGuard {
        request_id: 87,
        path: "HKLM".into(),
        detail: "Backend request".into(),
        blocked: false,
    });
    assert!(state.activate(HitTarget::ConfirmDanger).is_empty());
    state.confirm_name = "HKLM".into();
    assert!(matches!(
        state.activate(HitTarget::ConfirmDanger).as_slice(),
        [UiCommand::ConfirmRisk { request_id: 87, .. }]
    ));
    assert!(state.danger_guard.is_none());
}

#[test]
fn mcp_quick_actions_share_the_composer_submission_gate() {
    let mut state = sample::workspace();
    let prompt = "检查自启路径";
    assert_eq!(
        state.activate(HitTarget::McpQuick(prompt.into())),
        [UiCommand::SendMcp(prompt.into())]
    );
    assert!(
        state
            .activate(HitTarget::McpQuick("另一个任务".into()))
            .is_empty()
    );
    assert!(state.activate(HitTarget::SendMcp).is_empty());
    state.finish_mcp_prompt(Err("Disconnected".into()));
    assert_eq!(state.mcp_input, prompt);
    assert_eq!(
        state.activate(HitTarget::SendMcp),
        [UiCommand::SendMcp(prompt.into())]
    );
}

#[cfg(windows)]
mod native {
    use super::*;
    use crate::window::{InputEvent, Modifiers, WindowHandler};
    use crate::{D2dResources, HitMap, Point, RenderSurface, Result, Size};

    fn wheel(view: &mut RegisView, point: Point, delta: f32) {
        view.on_event(InputEvent::MouseWheel {
            position: point,
            delta,
            horizontal: false,
            modifiers: Modifiers::default(),
        });
    }

    #[test]
    fn backend_updates_preserve_caret_and_bound_it_when_text_is_replaced() {
        let mut view = RegisView::new(sample::workspace());
        view.activate(HitTarget::Focus(TextFocus::Address));
        view.insert_text(TextFocus::Address, "注册表路径");
        view.on_event(InputEvent::KeyDown {
            key: 0x25,
            repeat: false,
            modifiers: Modifiers::default(),
        });
        let selection = view.state.text_selection.clone();
        view.update_state(|state| state.undo_depth += 1);
        assert_eq!(view.state.text_selection, selection);
        view.update_state(|state| state.address_input = "HKCU".into());
        assert_eq!(view.state.text_selection.caret, 4);
        view.update_state(|state| state.address_input = "注册".into());
        assert_eq!(view.state.text_selection.caret, 3);
        view.insert_text(TextFocus::Address, "册");
        assert_eq!(view.state.address_input, "注册册");
    }

    #[test]
    fn virtualized_lists_remain_visible_after_their_contents_shrink() -> Result<()> {
        let resources = D2dResources::new()?;
        let mut surface = RenderSurface::offscreen(&resources, 1440, 900, 96.0)?;
        let mut state = sample::workspace();
        state.select_value(0);
        state.current_values.truncate(2);
        state.values_scroll = 300_000.0;
        state.tree_scroll = 300_000.0;
        let mut hits = HitMap::new();
        surface.draw(|ctx| render(ctx, Size::new(1440.0, 900.0), &state, &mut hits))?;
        assert!(
            hits.regions()
                .iter()
                .any(|h| h.target == HitTarget::Value(0))
        );
        assert!(
            hits.regions()
                .iter()
                .any(|h| h.target == HitTarget::Tree(0))
        );
        assert_eq!(
            state.values_scroll, 300_000.0,
            "render does not mutate UI state"
        );
        Ok(())
    }

    #[test]
    fn large_tree_and_value_lists_register_only_visible_rows() -> Result<()> {
        let resources = D2dResources::new()?;
        let mut surface = RenderSurface::offscreen(&resources, 1440, 900, 96.0)?;
        let mut state = sample::workspace();
        state.current_values = (0..10_000)
            .map(|i| ValueState::new(RegValue::new(format!("Value{i}"), RegValueData::Dword(i))))
            .collect();
        state.tree_nodes = (0..10_000)
            .map(|i| TreeNode::new(format!("Root{i}"), 0, 0))
            .collect();
        state.values_scroll = 20_000.0;
        state.tree_scroll = 20_000.0;
        state.select_value(0);
        let mut hits = HitMap::new();
        surface.draw(|ctx| render(ctx, Size::new(1440.0, 900.0), &state, &mut hits))?;
        let values = hits
            .regions()
            .iter()
            .filter(|h| matches!(h.target, HitTarget::Value(_)))
            .count();
        let nodes = hits
            .regions()
            .iter()
            .filter(|h| matches!(h.target, HitTarget::Tree(_)))
            .count();
        assert!((1..30).contains(&values));
        assert!((1..40).contains(&nodes));
        Ok(())
    }

    #[test]
    fn pinned_cards_and_toasts_block_wheel_events_from_the_workspace() -> Result<()> {
        let resources = D2dResources::new()?;
        let mut surface = RenderSurface::offscreen(&resources, 1440, 900, 96.0)?;
        let mut view = RegisView::new(sample::workspace());
        view.state.current_values.extend(
            (0..500).map(|i| {
                ValueState::new(RegValue::new(format!("Value{i}"), RegValueData::Dword(i)))
            }),
        );
        view.activate(HitTarget::Pin);
        surface.draw(|ctx| {
            view.paint(ctx, Size::new(1440.0, 900.0));
            Ok(())
        })?;
        let position = view.state.pinned_cards[0].position;
        wheel(
            &mut view,
            Point::new(position.x + 20.0, position.y + 80.0),
            -4.0,
        );
        assert_eq!(view.state.values_scroll, 0.0);
        view.state.toasts.push(Toast {
            id: 1,
            message: "状态已更新".into(),
            undo: false,
        });
        surface.draw(|ctx| {
            view.paint(ctx, Size::new(1440.0, 900.0));
            Ok(())
        })?;
        wheel(&mut view, Point::new(1380.0, 847.0), -4.0);
        assert_eq!(view.state.inspector_scroll, 0.0);
        Ok(())
    }

    #[test]
    fn tab_scroll_uses_measured_widths_and_keeps_the_add_button_reachable() -> Result<()> {
        let resources = D2dResources::new()?;
        let mut surface = RenderSurface::offscreen(&resources, 1440, 900, 96.0)?;
        let mut view = RegisView::new(sample::workspace());
        view.state.tabs = (0..30)
            .map(|id| TabState::new(id, format!("HKCU\\Key{id}")))
            .collect();
        surface.draw(|ctx| {
            view.paint(ctx, Size::new(1440.0, 900.0));
            Ok(())
        })?;
        let (position, limit) = view
            .hit_map()
            .regions()
            .iter()
            .find_map(|h| match h.target {
                HitTarget::Scroll(s) if s.area == ScrollArea::Tabs => {
                    Some((h.rect.center(), s.max_offset))
                }
                _ => None,
            })
            .unwrap();
        wheel(&mut view, position, -100.0);
        assert_eq!(view.state.tab_scroll, limit);
        surface.draw(|ctx| {
            view.paint(ctx, Size::new(1440.0, 900.0));
            Ok(())
        })?;
        assert!(
            view.hit_map()
                .regions()
                .iter()
                .any(|h| h.target == HitTarget::NewTab)
        );
        view.update_state(|state| state.tabs.truncate(1));
        surface.draw(|ctx| {
            view.paint(ctx, Size::new(1440.0, 900.0));
            Ok(())
        })?;
        assert!(
            view.hit_map()
                .regions()
                .iter()
                .any(|h| h.target == HitTarget::Tab(0))
        );
        Ok(())
    }

    #[test]
    fn navigation_and_history_shortcuts_dispatch_without_backend_mutation() {
        let mut view = RegisView::new(sample::workspace());
        view.state.tabs[0].can_forward = true;
        let path = view.state.path().to_owned();
        let ctrl = Modifiers {
            control: true,
            ..Modifiers::default()
        };
        let alt = Modifiers {
            alt: true,
            ..Modifiers::default()
        };
        for (key, modifiers, command) in [
            (0x5A, ctrl, UiCommand::Undo),
            (0x59, ctrl, UiCommand::Redo),
            (0x25, alt, UiCommand::Back),
            (0x27, alt, UiCommand::Forward),
            (0x26, alt, UiCommand::Up),
            (0x74, Modifiers::default(), UiCommand::Refresh),
        ] {
            view.on_event(InputEvent::KeyDown {
                key,
                repeat: false,
                modifiers,
            });
            assert_eq!(view.drain_commands(), [command]);
            assert_eq!(view.state.path(), path);
        }
    }
}
