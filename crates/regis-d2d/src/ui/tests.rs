use super::*;
use regis_core::{RegValue, RegValueData};
mod phase2b;
#[cfg(windows)]
mod phase2c;
mod regressions;
mod round3c;
mod upgrades;
mod user_fixes;

#[test]
fn lazy_tree_only_loads_once_and_keeps_collapsed_children_hidden() {
    let mut s = UiState {
        tree_nodes: vec![
            TreeNode::new("HKCU", 0, 1),
            TreeNode::new(r"HKCU\Software", 1, 1),
            TreeNode::new(r"HKCU\Software\Regis", 2, 0),
        ],
        ..UiState::default()
    };
    assert_eq!(s.visible_tree(), [0]);
    assert_eq!(
        s.activate(HitTarget::ExpandTree(0)),
        [UiCommand::ExpandTreeNode("HKCU".into())]
    );
    assert_eq!(s.visible_tree(), [0, 1]);
    assert!(s.activate(HitTarget::ExpandTree(0)).is_empty());
    assert_eq!(s.visible_tree(), [0]);
    assert!(s.activate(HitTarget::ExpandTree(0)).is_empty());
    s.tree_nodes[0].children_state = LoadState::Error("Access denied".into());
    assert_eq!(s.activate(HitTarget::ExpandTree(0)).len(), 1);
    s.tree_filter = "regis".into();
    assert_eq!(s.visible_tree(), [0, 1, 2]);
}

#[test]
fn sorting_preserves_source_indices_and_selection() {
    let mut s = sample::workspace();
    let original = s.current_values.clone();
    s.activate(HitTarget::Sort(SortColumn::Name));
    let rows = s.visible_values();
    assert_eq!(s.current_values[rows[0]].value.name, "AllowedApps");
    assert_eq!(s.current_values, original);
    assert_eq!(s.selected_value, Some(4));
    s.value_filter = "hidefile".into();
    assert_eq!(s.visible_values(), [1]);
}

#[test]
fn numeric_draft_preserves_all_qword_bits_and_rejects_overflow() {
    let mut d = InspectorDraft::new(
        "HKCU".into(),
        RegValue::new("Qword", RegValueData::Qword(u64::MAX)),
    );
    d.toggle_bit(31);
    assert_eq!(d.number(), Some(u64::MAX ^ (1_u64 << 31)));
    d.edit(InspectorField::Signed, "-1".into());
    assert_eq!(d.value.data, RegValueData::Qword(u64::MAX));
    assert!(!d.dirty);
    d.edit(InspectorField::Unsigned, "18446744073709551616".into());
    assert!(d.error.is_some());
    assert_eq!(d.value.data, RegValueData::Qword(u64::MAX));
    d.reset();
    assert!(!d.dirty && d.error.is_none());
    let mut d = InspectorDraft::new(
        "HKCU".into(),
        RegValue::new("DWORD", RegValueData::Dword(0)),
    );
    d.edit(InspectorField::Hex, "0x100000000".into());
    assert!(d.error.is_some());
    d.edit(InspectorField::Hex, "0x80000000".into());
    assert!(d.error.is_none());
    assert_eq!(d.buffer(InspectorField::Signed), "-2147483648");
}

#[test]
fn writes_emit_commands_without_mutating_backend_snapshots() {
    let mut s = sample::workspace();
    let original = s.current_values.clone();
    assert!(s.activate(HitTarget::ToggleBit(31)).is_empty());
    assert!(s.inspector_draft.as_ref().unwrap().dirty);
    let commands = s.activate(HitTarget::ApplyEdit);
    assert!(matches!(&commands[..], [UiCommand::ApplyValueEdit { .. }]));
    assert!(s.inspector_draft.as_ref().unwrap().submitting);
    assert!(s.activate(HitTarget::ApplyEdit).is_empty());
    assert_eq!(s.current_values, original);
    s.inspector_draft.as_mut().unwrap().submitting = false;
    s.inspector_draft.as_mut().unwrap().error = Some("Access denied".into());
    assert!(s.activate(HitTarget::ApplyEdit).is_empty());
    assert!(s.inspector_draft.as_ref().unwrap().dirty);
}

#[test]
fn read_only_and_pending_approval_states_gate_writes() {
    let mut s = sample::workspace();
    s.read_only_lock = true;
    for action in [
        HitTarget::ApplyEdit,
        HitTarget::DeleteValue,
        HitTarget::NewValue,
        HitTarget::Approve(1),
        HitTarget::ToggleBit(0),
        HitTarget::Undo,
        HitTarget::Recipe("test".into()),
    ] {
        assert!(s.activate(action).is_empty());
    }
    assert!(s.active_modal.is_none());
    assert!(!s.inspector_draft.as_ref().unwrap().dirty);
    assert_eq!(s.activate(HitTarget::Reject(1)), [UiCommand::RejectMcp(1)]);
    assert!(s.pending_approvals[0].submitting);
    assert!(s.activate(HitTarget::Reject(1)).is_empty());
}

#[test]
fn delete_needs_confirmation_and_cancel_does_not_dispatch() {
    let mut s = sample::workspace();
    assert!(s.activate(HitTarget::DeleteValue).is_empty());
    assert_eq!(s.active_modal, Some(ActiveModal::DangerGuard));
    s.activate(HitTarget::CloseOverlay);
    assert!(s.pending_command.is_none());
    s.activate(HitTarget::DeleteValue);
    assert!(matches!(
        s.activate(HitTarget::ConfirmDanger).as_slice(),
        [UiCommand::DeleteValue { .. }]
    ));
    assert!(s.active_modal.is_none());
}

#[test]
fn text_selection_handles_unicode_insert_delete_and_surrogate_safe_boundaries() {
    let mut text = "注册表🚀".to_owned();
    let mut selection = text_input::TextSelection::default();
    selection.end(&text);
    selection.backspace(&mut text);
    assert_eq!(text, "注册表");
    selection.step(&text, false, false);
    selection.delete(&mut text);
    assert_eq!(text, "注册");
    selection.all(&text);
    selection.replace(&mut text, "HKCU");
    assert_eq!(text, "HKCU");
}
#[test]
fn binary_validation_does_not_silently_drop_bytes() {
    let value = RegValue::new("Blob", RegValueData::Binary(vec![1, 2, 255]));
    let mut draft = InspectorDraft::new("HKCU".into(), value.clone());
    draft.edit(InspectorField::Binary, "01 GG FF".into());
    assert!(draft.error.is_some());
    assert_eq!(draft.value, value);
    draft.edit(InspectorField::Binary, "00 7F FF".into());
    assert_eq!(draft.value.data, RegValueData::Binary(vec![0, 127, 255]));
    assert!(draft.error.is_none());
}
#[test]
fn malformed_utf16_is_exposed_as_lossless_hex_instead_of_replacement_text() {
    let value = RegValue::new("Raw", RegValueData::Sz(vec![0xD800, 0]));
    let draft = InspectorDraft::new("HKCU".into(), value.clone());
    assert_eq!(draft.editor, DraftEditor::Bytes("00 D8 00 00".into()));
    assert_eq!(draft.value, value);
}

#[test]
fn form_commands_keep_the_context_path_and_preserve_failed_input() {
    let mut s = sample::workspace();
    let path = r"HKLM\SOFTWARE\Other";
    s.context_menu = Some(ContextMenu::new(
        crate::Point::default(),
        ContextMenuKind::TreeNode {
            path: path.into(),
            index: 0,
        },
    ));
    assert!(
        s.activate(HitTarget::Context(ContextAction::NewKey))
            .is_empty()
    );
    s.new_name = "Created".into();
    assert_eq!(
        s.activate(HitTarget::SubmitNew),
        [UiCommand::CreateKey {
            path: path.into(),
            name: "Created".into(),
            initial_value: None,
        }]
    );
    assert!(s.activate(HitTarget::SubmitNew).is_empty());
    s.finish_new_item(Err("Access denied".into()));
    assert_eq!(s.new_name, "Created");
    assert!(s.form_error.is_some());
    assert!(s.active_modal.is_some());

    s.context_menu = Some(ContextMenu::new(
        crate::Point::default(),
        ContextMenuKind::TreeNode {
            path: path.into(),
            index: 0,
        },
    ));
    assert_eq!(
        s.activate(HitTarget::Context(ContextAction::Export)),
        [UiCommand::RequestExportPreview {
            path: path.into(),
            format: ExportFormat::Reg
        }]
    );
    assert!(s.activate(HitTarget::ExportSubmit).is_empty());
    assert!(s.activate(HitTarget::ExportCopy).is_empty());
    s.export_preview = "ready".to_string();
    assert_eq!(
        s.activate(HitTarget::ExportSubmit),
        [UiCommand::ExportFormat {
            path: path.into(),
            format: ExportFormat::Reg
        }]
    );
}

#[test]
fn mcp_prompt_waits_for_acknowledgment_and_retains_failed_draft() {
    let mut s = sample::workspace();
    s.mcp_input = "检查当前键".into();
    assert_eq!(
        s.activate(HitTarget::SendMcp),
        [UiCommand::SendMcp("检查当前键".into())]
    );
    assert!(s.activate(HitTarget::SendMcp).is_empty());
    s.finish_mcp_prompt(Err("Disconnected".into()));
    assert_eq!(s.mcp_input, "检查当前键");
    assert!(!s.mcp_submitting);
    s.activate(HitTarget::SendMcp);
    s.finish_mcp_prompt(Ok(()));
    assert!(s.mcp_input.is_empty());
}

#[test]
fn presentation_decodes_draft_without_touching_source_data() {
    let mut s = sample::workspace();
    assert_eq!(s.current_values[6].preview, "Windows Explorer");
    assert_eq!(s.current_values[0].preview, "0x00000001 (1)");
    s.select_value(7);
    s.activate(HitTarget::Focus(TextFocus::Inspector(InspectorField::Text)));
    s.set_focused_text(r"%systemroot%\System32".into());
    assert_eq!(
        s.inspector_draft
            .as_ref()
            .unwrap()
            .environment_preview
            .as_deref(),
        Some(r"C:\Windows\System32")
    );
    s.select_value(5);
    s.activate(HitTarget::Focus(TextFocus::Inspector(
        InspectorField::Unsigned,
    )));
    s.set_focused_text("116444736000000000".into());
    assert_eq!(
        s.inspector_draft.as_ref().unwrap().filetime.as_deref(),
        Some("1970-01-01T00:00:00Z")
    );
}

#[test]
fn search_result_dispatch_includes_the_value_name() {
    let mut s = sample::workspace();
    let result = s.search_results[1].clone();
    assert_eq!(
        s.activate(HitTarget::SearchResult(1)),
        [UiCommand::NavigateToValue {
            path: result.path,
            name: result.name
        }]
    );
}

#[cfg(windows)]
mod native {
    use super::*;
    use crate::{
        D2dResources, HitMap, RenderSurface, Result, Size, render_offscreen_png,
        window::{InputEvent, Modifiers, MouseButton, WindowHandler},
    };

    #[test]
    fn full_workspace_offscreen_png_is_valid_and_nonempty()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let state = sample::workspace();
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".validation/screenshots");
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("workspace-1440x900.png");
        let mut hits = HitMap::new();
        render_offscreen_png(1440, 900, 96.0, &path, |ctx| {
            render(ctx, Size::new(1440.0, 900.0), &state, &mut hits)
        })?;
        let bytes = std::fs::read(&path)?;
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(u32::from_be_bytes(bytes[16..20].try_into()?), 1440);
        assert_eq!(u32::from_be_bytes(bytes[20..24].try_into()?), 900);
        assert!(
            bytes.len() > 30_000,
            "full interface must contain real rendered content"
        );
        assert_eq!(
            hits.regions()
                .iter()
                .filter(|h| matches!(h.target, HitTarget::ToggleBit(_)))
                .count(),
            32
        );
        assert!(
            hits.regions()
                .iter()
                .any(|h| h.target == HitTarget::Value(4))
        );
        Ok(())
    }

    #[test]
    fn workspace_variant_pngs_cover_mcp_binary_overlays_and_text_selection()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".validation/screenshots");
        std::fs::create_dir_all(&dir)?;
        let mut hits = HitMap::new();
        for variant in [
            "mcp",
            "binary",
            "search",
            "history",
            "settings",
            "new-value",
            "text-selection",
            "compact",
        ] {
            let mut state = sample::workspace();
            let width = if variant == "compact" { 1100 } else { 1440 };
            match variant {
                "mcp" => state.right_mode = RightMode::Mcp,
                "binary" => {
                    state.select_value(10);
                    state.hovered_byte = Some(2);
                }
                "search" => {
                    state.activate(HitTarget::Search);
                }
                "history" => state.open_drawer(ActiveDrawer::History),
                "settings" => state.open_modal(ActiveModal::Settings),
                "new-value" => {
                    state.activate(HitTarget::NewValue);
                }
                "text-selection" => {
                    state.select_value(6);
                    state.activate(HitTarget::Focus(TextFocus::Inspector(InspectorField::Text)));
                }
                "compact" => state.clipboard_hint = Some(r"HKCU\Software\Regis".into()),
                _ => unreachable!(),
            }
            render_offscreen_png(
                width,
                900,
                96.0,
                dir.join(format!("{variant}.png")),
                |ctx| render(ctx, Size::new(width as f32, 900.0), &state, &mut hits),
            )?;
        }
        Ok(())
    }

    #[test]
    fn background_updates_invalidate_hits_only_when_state_changes() -> Result<()> {
        let resources = D2dResources::new()?;
        let mut surface = RenderSurface::offscreen(&resources, 1440, 900, 96.0)?;
        let mut view = RegisView::new(sample::workspace());
        surface.draw(|ctx| {
            view.paint(ctx, Size::new(1440.0, 900.0));
            Ok(())
        })?;
        let position = view
            .hit_map()
            .regions()
            .iter()
            .find(|hit| hit.target == HitTarget::Theme)
            .unwrap()
            .rect
            .center();
        view.on_event(InputEvent::MouseDown {
            position,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
        });
        assert!(!view.update_state_if(|_| false));
        assert_eq!(view.state.motion.pressed, Some(HitTarget::Theme));
        let theme = view.state.theme_mode;
        view.on_event(InputEvent::MouseUp {
            position,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
        });
        assert_ne!(view.state.theme_mode, theme);

        view.on_event(InputEvent::MouseDown {
            position,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
        });
        assert!(view.update_state_if(|state| {
            state.selected_value = None;
            state.current_values.clear();
            true
        }));
        assert!(view.hit_map().regions().is_empty());
        assert_eq!(view.state.motion.pressed, None);
        let theme = view.state.theme_mode;
        view.on_event(InputEvent::MouseUp {
            position,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
        });
        assert_eq!(view.state.theme_mode, theme);
        Ok(())
    }

    #[test]
    fn readonly_input_does_not_move_selection_past_unchanged_text() -> Result<()> {
        let resources = D2dResources::new()?;
        let mut surface = RenderSurface::offscreen(&resources, 1440, 900, 96.0)?;
        let mut view = RegisView::new(sample::workspace());
        view.state.read_only_lock = true;
        view.activate(HitTarget::Focus(TextFocus::Inspector(InspectorField::Hex)));
        let selection = view.state.text_selection.range();
        view.insert_text(
            TextFocus::Inspector(InspectorField::Hex),
            "00000000000000000000000000000000",
        );
        assert_eq!(view.state.text_selection.range(), selection);
        surface.draw(|ctx| {
            view.paint(ctx, Size::new(1440.0, 900.0));
            Ok(())
        })?;
        Ok(())
    }

    #[test]
    fn modal_input_wheel_never_scrolls_the_obscured_workspace() -> Result<()> {
        let resources = D2dResources::new()?;
        let mut surface = RenderSurface::offscreen(&resources, 1440, 900, 96.0)?;
        let mut state = sample::workspace();
        state.current_values = (0..500)
            .map(|i| ValueState::new(RegValue::new(format!("Value{i}"), RegValueData::Dword(i))))
            .collect();
        let mut view = RegisView::new(state);
        view.activate(HitTarget::Search);
        surface.draw(|ctx| {
            view.paint(ctx, Size::new(1440.0, 900.0));
            Ok(())
        })?;
        let position = view
            .hit_map()
            .regions()
            .iter()
            .find(|h| h.target == HitTarget::Focus(TextFocus::Search))
            .unwrap()
            .rect
            .center();
        view.on_event(InputEvent::MouseWheel {
            position,
            delta: -4.0,
            horizontal: false,
            modifiers: Modifiers::default(),
        });
        assert_eq!(view.state.values_scroll, 0.0);
        assert_eq!(view.state.tree_scroll, 0.0);
        assert_eq!(view.state.inspector_scroll, 0.0);
        Ok(())
    }

    #[test]
    fn every_inspector_and_overlay_renders_without_error() -> Result<()> {
        let resources = D2dResources::new()?;
        let mut surface = RenderSurface::offscreen(&resources, 1440, 900, 96.0)?;
        let mut state = sample::workspace();
        let mut hits = HitMap::new();
        for index in 0..state.current_values.len() {
            state.select_value(index);
            surface.draw(|ctx| render(ctx, Size::new(1440.0, 900.0), &state, &mut hits))?;
        }
        for modal in [
            ActiveModal::Search,
            ActiveModal::Export,
            ActiveModal::DangerGuard,
            ActiveModal::Toolbox(ToolboxTab::Recipes),
            ActiveModal::Toolbox(ToolboxTab::Linter),
            ActiveModal::Toolbox(ToolboxTab::Bloat),
            ActiveModal::Toolbox(ToolboxTab::Snapshot),
            ActiveModal::NewItem(NewItemKind::Value),
            ActiveModal::Settings,
            ActiveModal::Privilege,
        ] {
            state.open_modal(modal);
            surface.draw(|ctx| render(ctx, Size::new(1440.0, 900.0), &state, &mut hits))?;
            assert_eq!(
                hits.hit_test(crate::Point::new(10.0, 10.0)),
                Some(&HitTarget::DismissOverlay)
            );
        }
        for drawer in [ActiveDrawer::History, ActiveDrawer::Mcp] {
            state.open_drawer(drawer);
            for tab in [McpTab::Conversation, McpTab::Config, McpTab::Security] {
                state.mcp_tab = tab;
                surface.draw(|ctx| render(ctx, Size::new(1440.0, 900.0), &state, &mut hits))?;
            }
        }
        Ok(())
    }

    #[test]
    fn view_shortcuts_focus_text_and_emit_commands() {
        let mut view = RegisView::new(sample::workspace());
        let ctrl = Modifiers {
            control: true,
            ..Modifiers::default()
        };
        view.on_event(InputEvent::KeyDown {
            key: b'L' as u32,
            repeat: false,
            modifiers: ctrl,
        });
        assert_eq!(view.state.text_focus, Some(TextFocus::Address));
        view.insert_text(TextFocus::Address, r"HKLM\SOFTWARE");
        view.on_event(InputEvent::KeyDown {
            key: 13,
            repeat: false,
            modifiers: Modifiers::default(),
        });
        assert_eq!(
            view.drain_commands(),
            [UiCommand::Navigate(r"HKLM\SOFTWARE".into())]
        );
        assert!(view.drain_commands().is_empty());
        view.on_event(InputEvent::KeyDown {
            key: b'T' as u32,
            repeat: false,
            modifiers: ctrl,
        });
        assert_eq!(view.drain_commands(), [UiCommand::NewTab]);
        view.on_event(InputEvent::KeyDown {
            key: b'K' as u32,
            repeat: false,
            modifiers: ctrl,
        });
        assert_eq!(view.state.active_modal, Some(ActiveModal::Commands));
        view.on_event(InputEvent::KeyDown {
            key: b'T' as u32,
            repeat: false,
            modifiers: ctrl,
        });
        assert!(
            view.drain_commands().is_empty(),
            "modal blocks workspace shortcuts"
        );
        view.on_event(InputEvent::KeyDown {
            key: 27,
            repeat: false,
            modifiers: Modifiers::default(),
        });
        assert_eq!(view.state.active_modal, Some(ActiveModal::Commands));
        assert!(view.state.text_focus.is_none());
        view.on_event(InputEvent::KeyDown {
            key: 27,
            repeat: false,
            modifiers: Modifiers::default(),
        });
        assert!(view.state.active_modal.is_none());
    }

    #[test]
    fn click_drag_scroll_and_overlay_hit_testing() -> Result<()> {
        let resources = D2dResources::new()?;
        let mut surface = RenderSurface::offscreen(&resources, 1440, 900, 96.0)?;
        let mut view = RegisView::new(sample::workspace());
        surface.draw(|ctx| {
            view.paint(ctx, Size::new(1440.0, 900.0));
            Ok(())
        })?;
        let hit = |view: &RegisView, target: HitTarget| {
            view.hit_map()
                .regions()
                .iter()
                .find(|h| h.target == target)
                .unwrap()
                .rect
                .center()
        };
        let position = hit(&view, HitTarget::ToggleBit(0));
        for event in [
            InputEvent::MouseDown {
                position,
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
            },
            InputEvent::MouseUp {
                position,
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
            },
        ] {
            view.on_event(event);
        }
        assert!(view.state.inspector_draft.as_ref().unwrap().dirty);
        let position = hit(&view, HitTarget::Splitter(Splitter::Left));
        view.on_event(InputEvent::MouseDown {
            position,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
        });
        view.on_event(InputEvent::MouseMove {
            position: crate::Point::new(position.x + 90.0, position.y),
            modifiers: Modifiers::default(),
        });
        assert_eq!(view.state.left_width, 350.0);
        Ok(())
    }
}

#[test]
fn new_subkey_and_value_modals_submit_initial_data_and_validate() {
    use regis_core::RegType;
    let mut s = sample::workspace();
    s.read_only_lock = false;
    let path = s.path().to_owned();

    // New subkey with optional default value data
    s.open_new(NewItemKind::Key);
    s.new_name = "WithDefault".into();
    s.new_value_data = "hello".into();
    let cmds = s.activate(HitTarget::SubmitNew);
    assert_eq!(
        cmds,
        [UiCommand::CreateKey {
            path: path.clone(),
            name: "WithDefault".into(),
            initial_value: Some(RegValue::new(
                "",
                RegValueData::Sz("hello\0".encode_utf16().collect()),
            )),
        }]
    );

    // New subkey with named DWORD initial value + invalid input validation
    s.open_new(NewItemKind::Key);
    s.new_name = "WithDword".into();
    s.new_value_name = "Enabled".into();
    s.activate(HitTarget::NewType(RegType::Dword));
    s.new_value_data = "not_a_number".into();
    assert!(s.activate(HitTarget::SubmitNew).is_empty());
    assert!(s.form_error.is_some());
    assert!(!s.form_submitting);

    s.new_value_data = "0x2A".into();
    let cmds = s.activate(HitTarget::SubmitNew);
    assert_eq!(
        cmds,
        [UiCommand::CreateKey {
            path: path.clone(),
            name: "WithDword".into(),
            initial_value: Some(RegValue::new("Enabled", RegValueData::Dword(42))),
        }]
    );

    // New value with direct binary hex data
    s.open_new(NewItemKind::Value);
    s.new_name = "Blob".into();
    s.activate(HitTarget::NewType(RegType::Binary));
    s.new_value_data = "01 02 FF".into();
    let cmds = s.activate(HitTarget::SubmitNew);
    assert_eq!(
        cmds,
        [UiCommand::CreateValue {
            path,
            name: "Blob".into(),
            reg_type: RegType::Binary,
            data: Some(RegValueData::Binary(vec![0x01, 0x02, 0xFF])),
        }]
    );
}

#[test]
fn push_toast_deduplicates_identical_messages_and_refreshes_timer() {
    let mut s = UiState::default();
    s.motion.frame.elapsed = std::time::Duration::from_secs(1);
    s.push_toast(1, "拒绝访问：当前权限不足，需要管理员权限".into(), false);
    assert_eq!(s.toasts.len(), 1);
    assert_eq!(
        s.motion.toast_started.get(&1),
        Some(&std::time::Duration::from_secs(1))
    );

    s.motion.frame.elapsed = std::time::Duration::from_secs(4);
    s.push_toast(2, "拒绝访问：当前权限不足，需要管理员权限".into(), false);
    assert_eq!(s.toasts.len(), 1);
    assert_eq!(s.toasts[0].id, 1);
    assert_eq!(
        s.motion.toast_started.get(&1),
        Some(&std::time::Duration::from_secs(4))
    );

    s.push_toast(3, "另一条消息".into(), false);
    assert_eq!(s.toasts.len(), 2);
}
