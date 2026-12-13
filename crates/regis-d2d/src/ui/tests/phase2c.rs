use super::*;
use crate::{
    D2dResources, Point, RenderSurface, Result, Size, WorkspaceLayout, WorkspaceOptions,
    window::{InputEvent, Modifiers, MouseButton, WindowHandler},
};
use regis_core::shield::RiskTier;

const CTRL: Modifiers = Modifiers {
    control: true,
    shift: false,
    alt: false,
    windows: false,
};
const ALT: Modifiers = Modifiers {
    alt: true,
    control: false,
    shift: false,
    windows: false,
};

fn key(view: &mut RegisView, key: u32, modifiers: Modifiers) {
    view.on_event(InputEvent::KeyDown {
        key,
        repeat: false,
        modifiers,
    });
}
fn plain(view: &mut RegisView, code: u32) {
    key(view, code, Modifiers::default());
}
fn resize(view: &mut RegisView, width: f32) {
    view.on_event(InputEvent::Resize {
        size: Size::new(width, 600.0),
        dpi: 96.0,
    });
}
fn paint(view: &mut RegisView, surface: &mut RenderSurface, size: Size) -> Result<()> {
    surface.draw(|ctx| {
        view.paint(ctx, size);
        Ok(())
    })
}
fn click(view: &mut RegisView, point: Point) {
    for event in [
        InputEvent::MouseDown {
            position: point,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
        },
        InputEvent::MouseUp {
            position: point,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
        },
    ] {
        view.on_event(event);
    }
}
fn rect(view: &RegisView, target: HitTarget) -> crate::Rect {
    view.hit_map()
        .regions()
        .iter()
        .rev()
        .find(|h| h.target == target)
        .unwrap_or_else(|| panic!("missing {target:?}"))
        .rect
}

#[test]
fn shortcut_tabs_wrap_and_last_tab_cannot_close() {
    let mut view = RegisView::new(sample::workspace());
    key(&mut view, b'T' as u32, CTRL);
    assert_eq!(view.drain_commands(), [UiCommand::NewTab]);
    key(&mut view, b'W' as u32, CTRL);
    assert_eq!(view.drain_commands(), [UiCommand::CloseTab(1)]);
    key(&mut view, 9, CTRL);
    assert_eq!(view.drain_commands(), [UiCommand::SwitchTab(2)]);
    key(
        &mut view,
        9,
        Modifiers {
            shift: true,
            ..CTRL
        },
    );
    assert_eq!(view.drain_commands(), [UiCommand::SwitchTab(3)]);
    view.state.active_tab = 2;
    key(&mut view, 9, CTRL);
    assert_eq!(view.drain_commands(), [UiCommand::SwitchTab(1)]);
    view.state.active_tab = 0;
    view.state.tabs.truncate(1);
    key(&mut view, b'W' as u32, CTRL);
    assert!(view.drain_commands().is_empty());
    view.state.open_modal(ActiveModal::Settings);
    for code in [9, b'T' as u32, b'W' as u32] {
        key(&mut view, code, CTRL);
    }
    assert!(view.drain_commands().is_empty());
}

#[test]
fn command_palette_filters_executes_and_gates_disabled_actions() {
    let mut view = RegisView::new(sample::workspace());
    key(
        &mut view,
        b'P' as u32,
        Modifiers {
            shift: true,
            ..CTRL
        },
    );
    assert_eq!(view.state.active_modal, Some(ActiveModal::Commands));
    assert_eq!(view.state.text_focus, Some(TextFocus::Command));
    view.insert_text(TextFocus::Command, "Ctrl+T");
    plain(&mut view, 13);
    assert_eq!(view.drain_commands(), [UiCommand::NewTab]);
    assert!(view.state.active_modal.is_none());
    key(
        &mut view,
        b'P' as u32,
        Modifiers {
            shift: true,
            ..CTRL
        },
    );
    view.insert_text(TextFocus::Command, "不存在的命令");
    plain(&mut view, 13);
    assert!(view.drain_commands().is_empty());
    view.activate(HitTarget::Focus(TextFocus::Command));
    view.insert_text(TextFocus::Command, "Ctrl+Z");
    view.state.read_only_lock = true;
    plain(&mut view, 13);
    assert!(view.drain_commands().is_empty());
    assert_eq!(view.state.active_modal, Some(ActiveModal::Commands));
}

#[test]
fn filters_and_address_shortcuts_target_visible_inputs() {
    let mut view = RegisView::new(sample::workspace());
    resize(&mut view, 960.0);
    key(&mut view, b'F' as u32, CTRL);
    assert_eq!(view.state.text_focus, Some(TextFocus::Search));
    assert!(view.state.search_active);
    plain(&mut view, 27);
    assert!(!view.state.search_active);
    key(&mut view, b'E' as u32, CTRL);
    assert_eq!(view.state.text_focus, Some(TextFocus::Search));
    assert!(view.state.search_active);
    plain(&mut view, 27);
    view.activate(HitTarget::Focus(TextFocus::ValueFilter));
    assert!(!view.state.right_open);
    view.insert_text(TextFocus::ValueFilter, "HideFileExt");
    assert_eq!(view.state.visible_values(), [1]);
    view.activate(HitTarget::ClearValueFilter);
    for modifiers in [CTRL, ALT] {
        view.state.right_open = true;
        key(
            &mut view,
            if modifiers.alt {
                b'D' as u32
            } else {
                b'L' as u32
            },
            modifiers,
        );
        assert!(!view.state.right_open);
        assert_eq!(view.state.text_focus, Some(TextFocus::Address));
        assert_eq!(
            view.state.text_selection.range(),
            0..view.state.path().len()
        );
    }
    view.insert_text(TextFocus::Address, r"HKCU\Software");
    plain(&mut view, 13);
    assert_eq!(
        view.drain_commands(),
        [UiCommand::Navigate(r"HKCU\Software".into())]
    );
}

#[test]
fn tree_alt_navigation_is_not_consumed_by_arrow_expansion() {
    let mut view = RegisView::new(sample::workspace());
    view.state.tabs[0].can_forward = true;
    view.state.keyboard_focus = Some(HitTarget::Tree(3));
    let expanded = view.state.tree_nodes[3].expanded;
    for (code, expected) in [
        (0x25, UiCommand::Back),
        (0x27, UiCommand::Forward),
        (0x26, UiCommand::Up),
    ] {
        key(&mut view, code, ALT);
        assert_eq!(view.drain_commands(), [expected]);
        assert_eq!(view.state.tree_nodes[3].expanded, expanded);
    }
    view.state.tree_filter = "no matching tree node".into();
    plain(&mut view, 0x28);
    assert!(view.state.keyboard_focus.is_none());
}

#[test]
fn text_undo_redo_is_local_unicode_safe_and_never_dispatches_registry_history() {
    let focuses = [
        TextFocus::Address,
        TextFocus::TreeFilter,
        TextFocus::ValueFilter,
        TextFocus::Search,
        TextFocus::Command,
        TextFocus::NewName,
        TextFocus::ConfirmName,
        TextFocus::Mcp,
        TextFocus::Inspector(InspectorField::Text),
    ];
    for focus in focuses {
        let mut view = RegisView::new(sample::workspace());
        view.state.select_value(6);
        view.activate(HitTarget::Focus(focus));
        let before = view.state.focused_text().unwrap().to_owned();
        view.insert_text(focus, "路径🚀");
        assert_eq!(view.state.focused_text(), Some("路径🚀"));
        key(&mut view, b'Z' as u32, CTRL);
        assert_eq!(
            view.state.focused_text(),
            Some(before.as_str()),
            "{focus:?}"
        );
        key(&mut view, b'Y' as u32, CTRL);
        assert_eq!(view.state.focused_text(), Some("路径🚀"));
        assert!(view.drain_commands().is_empty(), "{focus:?}");
        plain(&mut view, 8);
        assert_eq!(view.state.focused_text(), Some("路径"));
        key(&mut view, b'Z' as u32, CTRL);
        assert_eq!(view.state.focused_text(), Some("路径🚀"));
    }
    let mut view = RegisView::new(sample::workspace());
    view.activate(HitTarget::Focus(TextFocus::Address));
    view.insert_text(TextFocus::Address, "first");
    view.activate(HitTarget::Focus(TextFocus::ValueFilter));
    key(&mut view, b'Z' as u32, CTRL);
    assert!(view.state.value_filter.is_empty());
    plain(&mut view, 27);
    key(&mut view, b'Z' as u32, CTRL);
    key(&mut view, b'Y' as u32, CTRL);
    assert_eq!(view.drain_commands(), [UiCommand::Undo, UiCommand::Redo]);
}

#[test]
fn copy_bookmark_refresh_and_rename_follow_the_current_context() {
    let mut view = RegisView::new(sample::workspace());
    view.activate(HitTarget::Value(1));
    view.drain_commands();
    key(&mut view, b'C' as u32, CTRL);
    assert_eq!(
        view.drain_commands(),
        [UiCommand::CopyValues {
            path: view.state.path().to_owned(),
            names: vec![view.state.current_values[1].value.name.clone()],
        }]
    );
    view.state.keyboard_focus = Some(HitTarget::Tree(3));
    key(&mut view, b'C' as u32, CTRL);
    assert_eq!(
        view.drain_commands(),
        [UiCommand::CopySubkey(view.state.tree_nodes[3].path.clone())]
    );
    key(&mut view, b'D' as u32, CTRL);
    plain(&mut view, 0x74);
    assert_eq!(
        view.drain_commands(),
        [UiCommand::ToggleBookmark, UiCommand::Refresh]
    );
    plain(&mut view, 0x71);
    assert_eq!(
        view.state.active_modal,
        Some(ActiveModal::NewItem(NewItemKind::RenameKey))
    );
    assert_eq!(view.state.new_item_path, view.state.tree_nodes[3].path);
    assert_eq!(view.state.new_name, "Software");
    view.insert_text(TextFocus::NewName, "Renamed");
    plain(&mut view, 13);
    assert_eq!(
        view.drain_commands(),
        [UiCommand::RenameKey {
            path: view.state.tree_nodes[3].path.clone(),
            name: "Renamed".into()
        }]
    );
}

#[test]
fn delete_does_not_escape_text_or_tree_focus_and_enter_applies_only_the_editor() {
    let mut view = RegisView::new(sample::workspace());
    view.state.keyboard_focus = Some(HitTarget::Tree(3));
    plain(&mut view, 0x2E);
    assert!(view.state.active_modal.is_none());
    assert!(view.drain_commands().is_empty());
    view.activate(HitTarget::Value(0));
    view.drain_commands();
    plain(&mut view, 13);
    assert_eq!(
        view.state.text_focus,
        Some(TextFocus::Inspector(InspectorField::Hex))
    );
    view.insert_text(TextFocus::Inspector(InspectorField::Hex), "02");
    key(&mut view, 13, CTRL);
    assert!(matches!(
        view.drain_commands().as_slice(),
        [UiCommand::ApplyValueEdit { .. }]
    ));
    key(&mut view, 13, CTRL);
    assert!(view.drain_commands().is_empty());

    let mut view = RegisView::new(sample::workspace());
    view.activate(HitTarget::Focus(TextFocus::Address));
    plain(&mut view, 0x2E);
    assert!(view.state.address_input.is_empty());
    assert!(view.state.active_modal.is_none());
    plain(&mut view, 27);
    plain(&mut view, 0x2E);
    assert_eq!(view.state.active_modal, Some(ActiveModal::DangerGuard));
    assert!(view.drain_commands().is_empty());
}

#[test]
fn escape_cancels_edit_then_modal_then_narrow_drawer() {
    let mut view = RegisView::new(sample::workspace());
    resize(&mut view, 960.0);
    view.activate(HitTarget::Value(0));
    plain(&mut view, 13);
    view.insert_text(TextFocus::Inspector(InspectorField::Hex), "02");
    plain(&mut view, 27);
    assert!(!view.state.inspector_draft.as_ref().unwrap().dirty);
    assert!(view.state.right_open);
    view.activate(HitTarget::CommandPalette);
    plain(&mut view, 27);
    assert_eq!(view.state.active_modal, Some(ActiveModal::Commands));
    plain(&mut view, 27);
    assert!(view.state.active_modal.is_none());
    assert!(view.state.right_open);
    plain(&mut view, 27);
    assert!(!view.state.right_open);
}

#[test]
fn minimum_layout_reserves_table_space_and_switches_at_1200_dip() {
    for width in [960.0, 1199.0, 1200.0, 1440.0] {
        for left_width in [200.0, 260.0, 440.0] {
            let l = WorkspaceLayout::new(
                Size::new(width, 600.0),
                WorkspaceOptions {
                    clipboard_banner_open: true,
                    dock_open: true,
                    dock_height: 300.0,
                    left_width,
                    right_width: 560.0,
                    ..Default::default()
                },
            );
            assert_eq!(l.right_is_drawer, width < 1200.0);
            assert!(l.center.width >= crate::theme::CENTER_MIN_W);
            assert!(l.table.height >= 216.0);
            if l.right_is_drawer {
                assert_eq!(l.right.width, 560.0);
                assert_eq!(l.center.right(), width);
                assert_eq!(l.right_splitter.width, 0.0);
            } else {
                assert_eq!(l.center.right(), l.right_splitter.x);
            }
        }
    }
}

#[test]
fn narrow_drawer_blocks_background_mouse_wheel_and_traps_keyboard_focus() -> Result<()> {
    let resources = D2dResources::new()?;
    let mut surface = RenderSurface::offscreen(&resources, 960, 600, 96.0)?;
    let size = Size::new(960.0, 600.0);
    let mut view = RegisView::new(sample::workspace());
    resize(&mut view, 960.0);
    assert!(!view.state.right_open);
    view.activate(HitTarget::Value(0));
    view.drain_commands();
    paint(&mut view, &mut surface, size)?;
    assert_eq!(
        view.hit_map().hit_test(Point::new(300.0, 300.0)),
        Some(&HitTarget::DismissRight)
    );
    view.on_event(InputEvent::MouseWheel {
        position: Point::new(300.0, 300.0),
        delta: -3.0,
        horizontal: false,
        modifiers: Modifiers::default(),
    });
    assert_eq!(view.state.values_scroll, 0.0);
    for _ in 0..20 {
        plain(&mut view, 9);
        let target = view.state.keyboard_focus.clone().unwrap();
        assert!(rect(&view, target).x >= 640.0);
    }
    let close = rect(&view, HitTarget::CloseRight).center();
    click(&mut view, close);
    assert!(!view.state.right_open);
    assert!(view.drain_commands().is_empty());
    Ok(())
}

#[test]
fn narrow_drawer_and_backdrop_never_overlap_chrome_or_dock() -> Result<()> {
    fn overlaps(a: crate::Rect, b: crate::Rect) -> bool {
        a.width > 0.0
            && a.height > 0.0
            && b.width > 0.0
            && b.height > 0.0
            && a.x < b.right()
            && a.right() > b.x
            && a.y < b.bottom()
            && a.bottom() > b.y
    }

    let size = Size::new(960.0, 640.0);
    for dock_open in [false, true] {
        for clipboard_banner_open in [false, true] {
            let l = WorkspaceLayout::new(
                size,
                WorkspaceOptions {
                    right_open: true,
                    dock_open,
                    clipboard_banner_open,
                    ..Default::default()
                },
            );
            assert!(l.right_is_drawer);
            assert!(l.right.y >= l.pathbar.bottom());
            assert!(l.right.bottom() <= l.statusbar.y);
            assert!(l.right.bottom() <= l.dock.y);
            assert!(l.right_drawer_backdrop.y >= l.pathbar.bottom());
            assert!(l.right_drawer_backdrop.bottom() <= l.statusbar.y);
            assert!(l.right_drawer_backdrop.bottom() <= l.dock.y);
            for chrome in [l.topbar, l.pathbar, l.clipboard_banner, l.dock, l.statusbar] {
                assert!(!overlaps(l.right, chrome));
                assert!(!overlaps(l.right_drawer_backdrop, chrome));
            }
        }
    }

    let resources = D2dResources::new()?;
    let mut surface = RenderSurface::offscreen(&resources, 960, 640, 96.0)?;
    for dock_open in [false, true] {
        let mut view = RegisView::new(sample::workspace());
        view.on_event(InputEvent::Resize { size, dpi: 96.0 });
        view.state.dock_open = dock_open;
        view.activate(HitTarget::Value(0));
        assert!(view.state.right_open);
        paint(&mut view, &mut surface, size)?;
        let l = WorkspaceLayout::new(size, view.state.workspace_options());
        let backdrop_rect = rect(&view, HitTarget::DismissRight);
        assert_eq!(backdrop_rect, l.right_drawer_backdrop);
        assert!(backdrop_rect.y >= l.pathbar.bottom());
        assert!(backdrop_rect.bottom() <= l.statusbar.y);
        assert!(backdrop_rect.bottom() <= l.dock.y);
        for chrome in [l.topbar, l.pathbar, l.dock, l.statusbar] {
            assert!(!overlaps(backdrop_rect, chrome));
            assert_ne!(
                view.hit_map().hit_test(chrome.center()),
                Some(&HitTarget::DismissRight)
            );
        }
    }
    Ok(())
}

#[test]
fn minimum_size_renders_all_surfaces_and_confirmation_has_one_action_row() -> Result<()> {
    let resources = D2dResources::new()?;
    for dpi in [96.0, 144.0, 192.0] {
        let scale = dpi / 96.0;
        let size = Size::new(960.0, 600.0);
        let mut surface = RenderSurface::offscreen(
            &resources,
            (960.0 * scale) as u32,
            (600.0 * scale) as u32,
            dpi,
        )?;
        let mut view = RegisView::new(sample::workspace());
        resize(&mut view, 960.0);
        for modal in [
            ActiveModal::Commands,
            ActiveModal::Search,
            ActiveModal::Export,
            ActiveModal::Import,
            ActiveModal::SnapshotDiff,
            ActiveModal::Toolbox(ToolboxTab::Recipes),
            ActiveModal::Toolbox(ToolboxTab::Linter),
            ActiveModal::Toolbox(ToolboxTab::Bloat),
            ActiveModal::Toolbox(ToolboxTab::Snapshot),
            ActiveModal::Settings,
            ActiveModal::Privilege,
            ActiveModal::NewItem(NewItemKind::Key),
            ActiveModal::NewItem(NewItemKind::Value),
        ] {
            view.state.open_modal(modal);
            paint(&mut view, &mut surface, size)?;
            for h in view.hit_map().regions() {
                assert!(h.rect.x >= 0.0 && h.rect.y >= 0.0);
                assert!(
                    h.rect.right() <= 960.01 && h.rect.bottom() <= 600.01,
                    "{modal:?}: {h:?}"
                );
            }
        }
        for tier in [RiskTier::T0, RiskTier::T1, RiskTier::T2] {
            view.state.show_confirmation(
                DangerGuard {
                    request_id: 42,
                    path: r"HKCU\Software\Example".into(),
                    detail: "核对目标后继续。".into(),
                    blocked: false,
                },
                tier,
            );
            view.state.confirm_name = "Example".into();
            paint(&mut view, &mut surface, size)?;
            for target in [HitTarget::ConfirmDanger, HitTarget::CloseOverlay] {
                assert_eq!(
                    view.hit_map()
                        .regions()
                        .iter()
                        .filter(|h| h.target == target)
                        .count(),
                    1
                );
                assert_eq!(rect(&view, target).height, 32.0);
            }
            if tier == RiskTier::T0 {
                assert_eq!(
                    rect(&view, HitTarget::Focus(TextFocus::ConfirmName)).height,
                    34.0
                );
            }
        }
    }
    Ok(())
}

#[test]
fn unavailable_mirror_is_disabled_and_generic_notices_do_not_dismiss_hkcr() -> Result<()> {
    let resources = D2dResources::new()?;
    let mut surface = RenderSurface::offscreen(&resources, 960, 600, 96.0)?;
    let mut view = RegisView::new(sample::workspace());
    resize(&mut view, 960.0);
    for path in [
        "HKCR",
        "HKEY_USERS",
        "HKCC",
        r"HKLM\Software",
        r"HKCU\Software",
    ] {
        view.state.tabs[0].path = path.into();
        let enabled = path.starts_with("HKLM") || path.starts_with("HKCU");
        paint(&mut view, &mut surface, Size::new(960.0, 600.0))?;
        assert_eq!(
            view.hit_map()
                .regions()
                .iter()
                .any(|h| h.target == HitTarget::MirrorHive),
            enabled
        );
        assert_eq!(
            !view.state.activate(HitTarget::MirrorHive).is_empty(),
            enabled
        );
    }
    view.state.hkcr_target = Some(r"HKLM\SOFTWARE\Classes\.txt".into());
    view.state.info_bar = Some(InfoBar {
        message: "刷新完成".into(),
        kind: InfoKind::Info,
        action: None,
    });
    view.activate(HitTarget::DismissInfo);
    assert!(view.state.has_info_bar());
    paint(&mut view, &mut surface, Size::new(960.0, 600.0))?;
    let point = rect(&view, HitTarget::InfoAction).center();
    click(&mut view, point);
    assert_eq!(
        view.drain_commands(),
        [UiCommand::Navigate(r"HKLM\SOFTWARE\Classes\.txt".into())]
    );
    view.activate(HitTarget::DismissInfo);
    assert!(!view.state.has_info_bar());
    assert!(view.state.hkcr_target.is_some());
    Ok(())
}

#[test]
fn minimum_empty_states_expose_reachable_actions_without_readonly_write_buttons() -> Result<()> {
    let resources = D2dResources::new()?;
    let mut surface = RenderSurface::offscreen(&resources, 960, 600, 96.0)?;
    let mut view = RegisView::new(sample::workspace());
    resize(&mut view, 960.0);
    view.state.clipboard_hint = Some("HKCU".into());
    view.state.hkcr_target = Some(r"HKLM\SOFTWARE\Classes\.txt".into());
    view.state.current_values.clear();
    view.state.selected_value = None;
    view.state.inspector_draft = None;
    for (load, filter, target) in [
        (LoadState::Idle, "", HitTarget::Focus(TextFocus::Address)),
        (LoadState::Ready, "", HitTarget::NewValue),
        (LoadState::Ready, "unmatched", HitTarget::ClearValueFilter),
        (
            LoadState::Error("读取被拒绝".into()),
            "",
            HitTarget::InspectorPivot(InspectorPivot::Permissions),
        ),
    ] {
        view.state.values_state = load;
        view.state.value_filter = filter.into();
        paint(&mut view, &mut surface, Size::new(960.0, 600.0))?;
        let r = rect(&view, target.clone());
        assert!(r.height >= 28.0);
        assert_eq!(view.hit_map().hit_test(r.center()), Some(&target));
    }
    view.state.values_state = LoadState::Ready;
    view.state.read_only_lock = true;
    paint(&mut view, &mut surface, Size::new(960.0, 600.0))?;
    assert!(
        !view
            .hit_map()
            .regions()
            .iter()
            .any(|h| h.target == HitTarget::NewValue)
    );
    Ok(())
}

#[test]
fn search_enter_respects_the_query_and_focused_controls() {
    let mut view = RegisView::new(sample::workspace());
    key(&mut view, b'F' as u32, CTRL);
    assert!(view.state.search_active);
    plain(&mut view, 0x28);
    assert!(view.state.search_selected.is_some());
    view.insert_text(TextFocus::Search, "updated query");
    assert!(view.state.search_selected.is_none());
    plain(&mut view, 13);
    assert!(matches!(view.drain_commands().as_slice(),
        [UiCommand::RunSearch(request)] if request.query == "updated query"));
    assert!(view.state.search_active);
    assert!(view.state.active_modal.is_none());

    let mut view = RegisView::new(sample::workspace());
    view.activate(HitTarget::Search);
    plain(&mut view, 0x28);
    view.state.text_focus = None;
    view.state.keyboard_focus = Some(HitTarget::StopSearch);
    plain(&mut view, 13);
    assert_eq!(view.drain_commands(), [UiCommand::StopSearch]);
    assert!(view.state.search_active);
    view.activate(HitTarget::Focus(TextFocus::Search));
    plain(&mut view, 13);
    assert!(matches!(
        view.drain_commands().as_slice(),
        [UiCommand::NavigateToValue { .. }]
    ));
    assert!(!view.state.search_active);
}

#[test]
fn drawer_keyboard_does_not_navigate_or_delete_background_rows() {
    let mut view = RegisView::new(sample::workspace());
    resize(&mut view, 960.0);
    view.state.keyboard_focus = Some(HitTarget::Tree(3));
    view.activate(HitTarget::ToggleRight);
    assert!(view.state.keyboard_focus.is_none());
    let selected = view.state.selected_value;
    for code in [0x25, 0x27, 0x26, 0x28, 0x2E, 32] {
        plain(&mut view, code);
    }
    assert_eq!(view.state.selected_value, selected);
    assert!(view.state.active_modal.is_none());
    assert!(view.drain_commands().is_empty());

    view.activate(HitTarget::Value(0));
    view.drain_commands();
    for code in [0x28, 0x2E, 32] {
        plain(&mut view, code);
    }
    assert!(view.drain_commands().is_empty());
    plain(&mut view, 13);
    assert_eq!(
        view.state.text_focus,
        Some(TextFocus::Inspector(InspectorField::Hex))
    );

    view.activate(HitTarget::CloseRight);
    view.activate(HitTarget::OpenMcp);
    view.activate(HitTarget::CloseRight);
    plain(&mut view, 13);
    assert!(view.drain_commands().is_empty());
    assert_eq!(view.state.right_mode, RightMode::Inspector);
}

#[test]
fn palette_actions_do_not_restore_obscured_or_wrong_key_focus() {
    let mut view = RegisView::new(sample::workspace());
    resize(&mut view, 960.0);
    view.activate(HitTarget::ToggleRight);
    view.activate(HitTarget::CommandPalette);
    view.insert_text(TextFocus::Command, "Ctrl+L");
    plain(&mut view, 13);
    assert!(!view.state.right_open);
    assert_eq!(view.state.text_focus, Some(TextFocus::Address));
    assert_eq!(
        view.state.keyboard_focus,
        Some(HitTarget::Focus(TextFocus::Address))
    );

    let path = view.state.path().to_owned();
    view.state.text_focus = None;
    view.state.keyboard_focus = Some(HitTarget::Tree(3));
    view.activate(HitTarget::CommandPalette);
    view.insert_text(TextFocus::Command, "F2");
    plain(&mut view, 13);
    assert_eq!(view.state.new_item_path, path);
    assert_eq!(view.state.new_name, "Advanced");
}

#[test]
fn unsupported_modifiers_never_trigger_plain_workspace_or_text_actions() {
    let mut view = RegisView::new(sample::workspace());
    let selected = view.state.selected_value;
    for modifiers in [
        CTRL,
        Modifiers {
            windows: true,
            ..Modifiers::default()
        },
        Modifiers { alt: true, ..CTRL },
    ] {
        for code in [0x2E, 0x28, 0x71, 0x74, 13, 32] {
            key(&mut view, code, modifiers);
        }
    }
    assert!(view.drain_commands().is_empty());
    assert!(view.state.active_modal.is_none());
    assert_eq!(view.state.selected_value, selected);
    view.activate(HitTarget::Focus(TextFocus::Address));
    let text = view.state.address_input.clone();
    for modifiers in [
        ALT,
        Modifiers {
            windows: true,
            ..Modifiers::default()
        },
        Modifiers { alt: true, ..CTRL },
    ] {
        key(&mut view, 0x2E, modifiers);
    }
    assert_eq!(view.state.address_input, text);
}

#[test]
fn resize_and_new_approvals_preserve_modal_input_focus() {
    let mut view = RegisView::new(sample::workspace());
    view.activate(HitTarget::CommandPalette);
    view.insert_text(TextFocus::Command, "search");
    resize(&mut view, 960.0);
    assert!(!view.state.right_open);
    assert_eq!(view.state.text_focus, Some(TextFocus::Command));
    assert_eq!(view.state.command_query, "search");
    key(&mut view, b'Z' as u32, CTRL);
    assert!(view.state.command_query.is_empty());
    view.update_state(|state| state.pending_approvals[0].after = Some("new proposal".into()));
    assert_eq!(view.state.text_focus, Some(TextFocus::Command));
    assert_eq!(
        view.state.keyboard_focus,
        Some(HitTarget::Focus(TextFocus::Command))
    );

    let mut view = RegisView::new(sample::workspace());
    view.activate(HitTarget::Focus(TextFocus::Address));
    view.insert_text(TextFocus::Address, "unfinished");
    resize(&mut view, 960.0);
    assert_eq!(view.state.text_focus, Some(TextFocus::Address));
    assert_eq!(view.state.address_input, "unfinished");
}

#[test]
fn closing_or_collapsing_mcp_cannot_leave_hidden_approval_focus() {
    for collapse in [false, true] {
        let mut view = RegisView::new(sample::workspace());
        view.activate(HitTarget::OpenMcp);
        assert!(matches!(
            view.state.keyboard_focus,
            Some(HitTarget::McpTab(McpTab::Conversation))
        ));
        if collapse {
            resize(&mut view, 960.0);
        } else {
            view.activate(HitTarget::OpenMcp);
        }
        assert!(!view.state.right_open);
        assert!(view.state.keyboard_focus.is_none());
        plain(&mut view, 13);
        assert!(view.drain_commands().is_empty());
    }

    let mut view = RegisView::new(sample::workspace());
    view.activate(HitTarget::OpenMcp);
    view.activate(HitTarget::Search);
    resize(&mut view, 960.0);
    assert!(view.state.return_focus.is_none());
    assert_eq!(view.state.text_focus, Some(TextFocus::Search));
    view.activate(HitTarget::CloseOverlay);
    plain(&mut view, 13);
    assert!(view.drain_commands().is_empty());

    let mut view = RegisView::new(sample::workspace());
    view.activate(HitTarget::OpenMcpDrawer);
    view.activate(HitTarget::Focus(TextFocus::Mcp));
    resize(&mut view, 960.0);
    assert_eq!(view.state.active_drawer, Some(ActiveDrawer::Mcp));
    assert_eq!(view.state.text_focus, Some(TextFocus::Mcp));
    assert_eq!(
        view.state.keyboard_focus,
        Some(HitTarget::Focus(TextFocus::Mcp))
    );
}

#[test]
fn escape_resets_a_dirty_draft_even_after_its_input_loses_focus() {
    let mut view = RegisView::new(sample::workspace());
    resize(&mut view, 960.0);
    view.activate(HitTarget::Value(0));
    view.activate(HitTarget::ToggleBit(0));
    assert!(view.state.text_focus.is_none());
    assert!(view.state.inspector_draft.as_ref().unwrap().dirty);
    plain(&mut view, 27);
    assert!(!view.state.inspector_draft.as_ref().unwrap().dirty);
    assert!(view.state.right_open);
    plain(&mut view, 27);
    assert!(!view.state.right_open);
}

#[test]
fn text_history_cannot_leak_between_tabs_at_the_same_path() {
    let mut view = RegisView::new(sample::workspace());
    view.activate(HitTarget::Focus(TextFocus::Address));
    view.insert_text(TextFocus::Address, "edited");
    view.update_state(|state| state.tabs[0].id = 99);
    key(&mut view, b'Z' as u32, CTRL);
    assert_eq!(view.state.address_input, "edited");
    assert!(view.drain_commands().is_empty());
}

#[test]
fn multiline_create_form_keeps_final_field_visible_and_moves_by_unicode_line() -> Result<()> {
    let resources = D2dResources::new()?;
    let size = Size::new(960.0, 600.0);
    let mut surface = RenderSurface::offscreen(&resources, 960, 600, 96.0)?;
    let mut view = RegisView::new(sample::workspace());
    resize(&mut view, 960.0);
    view.state.read_only_lock = false;
    view.activate(HitTarget::NewKind(NewItemKind::Key));
    view.state.new_type = regis_core::RegType::MultiSz;
    view.state.form_error = Some("测试提示".into());
    paint(&mut view, &mut surface, size)?;
    plain(&mut view, 0x22);
    paint(&mut view, &mut surface, size)?;
    let data = HitTarget::Focus(TextFocus::NewValueData);
    assert_eq!(rect(&view, data.clone()).height, 70.0);
    view.activate(data);
    view.insert_text(TextFocus::NewValueData, "中文🚀\n甲乙\n终");
    plain(&mut view, 0x26);
    assert_eq!(view.state.text_selection.caret, "中文🚀\n甲".len());
    plain(&mut view, 0x24);
    assert_eq!(view.state.text_selection.caret, "中文🚀\n".len());
    plain(&mut view, 0x23);
    assert_eq!(view.state.text_selection.caret, "中文🚀\n甲乙".len());
    plain(&mut view, 0x28);
    assert_eq!(
        view.state.text_selection.caret,
        view.state.new_value_data.len()
    );
    key(&mut view, b'K' as u32, CTRL);
    assert_eq!(
        view.state.active_modal,
        Some(ActiveModal::NewItem(NewItemKind::Key))
    );
    assert!(view.drain_commands().is_empty());
    Ok(())
}

#[test]
fn active_long_tab_and_add_button_fit_after_switching_both_ways() -> Result<()> {
    let resources = D2dResources::new()?;
    let size = Size::new(960.0, 600.0);
    let mut surface = RenderSurface::offscreen(&resources, 960, 600, 96.0)?;
    let mut view = RegisView::new(sample::workspace());
    resize(&mut view, 960.0);
    view.state.tabs = (0..10)
        .map(|i| {
            TabState::new(
                i,
                format!(r"HKCU\Software\层级{i}\公司\应用程序\非常长的同名末级标题及更多内容"),
            )
        })
        .collect();
    for index in [0, 9, 8, 1, 0] {
        view.update_state(|s| s.active_tab = index);
        paint(&mut view, &mut surface, size)?;
        let add = rect(&view, HitTarget::NewTab);
        let close = rect(&view, HitTarget::CloseTab(index as u64));
        assert_eq!((add.width, close.width), (28.0, 22.0));
        assert!(close.right() <= add.x);
        assert!(rect(&view, HitTarget::Tab(index as u64)).width > 100.0);
        assert!(rect(&view, HitTarget::Focus(TextFocus::Address)).width > 0.0);
    }
    assert_eq!(view.state.tab_scroll, 0.0);
    Ok(())
}

#[test]
fn diagnostic_end_and_home_follow_items_beyond_the_initial_viewport() -> Result<()> {
    let resources = D2dResources::new()?;
    let size = Size::new(960.0, 600.0);
    let mut surface = RenderSurface::offscreen(&resources, 960, 600, 96.0)?;
    let mut view = RegisView::new(sample::workspace());
    resize(&mut view, 960.0);
    view.state
        .open_modal(ActiveModal::Toolbox(ToolboxTab::Linter));
    view.state.linter_slot.state = LoadState::Ready;
    view.state.linter_slot.results = (0..30)
        .map(|i| ToolResult {
            path: format!(r"HKCU\示例\{i}"),
            target: None,
            title: "示例".into(),
            detail: "测试".into(),
            bytes: 0,
        })
        .collect();
    paint(&mut view, &mut surface, size)?;
    for (direction, item) in [(0x23, 29), (0x26, 28), (0x24, 0)] {
        plain(&mut view, direction);
        paint(&mut view, &mut surface, size)?;
        let hit = HitTarget::ToolJump(item);
        assert_eq!(view.state.keyboard_focus, Some(hit.clone()));
        assert_eq!(rect(&view, hit).height, 28.0);
    }
    Ok(())
}

#[test]
fn replacement_rows_invalidate_menu_and_hidden_workspace_rejects_shortcuts() {
    let mut view = RegisView::new(sample::workspace());
    view.state.read_only_lock = false;
    view.state.context_menu = Some(ContextMenu::new(
        Point::new(40.0, 40.0),
        ContextMenuKind::ValueRow {
            path: view.state.path().into(),
            index: 0,
        },
    ));
    view.update_state(|s| s.current_values.swap(0, 1));
    assert!(view.state.context_menu.is_none());
    view.activate(HitTarget::Context(ContextAction::Delete));
    view.state.sidebar_mode = SidebarMode::ByApp;
    for code in [0x2E, 0x71, 13] {
        plain(&mut view, code);
    }
    assert!(view.state.active_modal.is_none());
    assert!(view.drain_commands().is_empty());
}

#[test]
fn copied_unicode_text_preserves_the_full_value_and_no_terminator() {
    let text = "路径 🚀 内容".repeat(150);
    let units = text.encode_utf16().chain([0u16]).collect();
    let value = ValueState::new(RegValue::new("内容", RegValueData::Sz(units)));
    assert_eq!(value.copy_data(), text);
    assert_eq!(
        ValueState::new(RegValue::new(
            "二进制",
            RegValueData::Binary(vec![1, 255, 0])
        ))
        .copy_data(),
        "01 FF 00"
    );
}

#[test]
fn search_edits_stop_loading_and_discard_previous_selection() {
    let mut view = RegisView::new(sample::workspace());
    key(&mut view, b'F' as u32, CTRL);
    assert!(!view.state.search_results.is_empty());
    view.state.search_selected = Some(0);
    view.state.search_state = LoadState::Loading;
    view.on_event(InputEvent::Char('文'));
    assert_eq!(view.drain_commands(), [UiCommand::StopSearch]);
    assert_eq!(view.state.search_selected, None);
    assert!(view.state.search_results.is_empty());
    view.activate(HitTarget::ClearSearch);
    plain(&mut view, 13);
    assert!(view.drain_commands().is_empty());
}

#[test]
#[ignore = "manual 2C visual review; outputs stay inside regis-d2d"]
fn phase2c_screenshots() -> Result<()> {
    let resources = D2dResources::new()?;
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".validation/phase2c");
    std::fs::create_dir_all(&dir).expect("screenshot directory");
    let mut surface = RenderSurface::offscreen(&resources, 960, 600, 96.0)?;
    for variant in [
        "minimum", "drawer", "mcp", "commands", "hkcr", "empty", "t0",
    ] {
        let mut view = RegisView::new(sample::workspace());
        resize(&mut view, 960.0);
        match variant {
            "drawer" => view.activate(HitTarget::Value(0)),
            "mcp" => view.activate(HitTarget::OpenMcp),
            "commands" => view.activate(HitTarget::CommandPalette),
            "hkcr" => {
                view.state.hkcr_target = Some(
                    r"HKLM\SOFTWARE\Classes\CLSID\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}".into(),
                )
            }
            "empty" => {
                view.state.current_values.clear();
                view.state.selected_value = None;
                view.state.inspector_draft = None;
            }
            "t0" => view.state.show_danger_guard(DangerGuard {
                request_id: 1,
                path: r"HKLM\SYSTEM\CurrentControlSet\Services".into(),
                detail: "修改系统服务。请核对路径和备份策略。".into(),
                blocked: false,
            }),
            _ => {}
        }
        paint(&mut view, &mut surface, Size::new(960.0, 600.0))?;
        surface.save_png(dir.join(format!("{variant}.png")))?;
    }
    Ok(())
}

// Exercise the production D2D renderer, hit map and keyboard routing with only
// synthetic state. No desktop color, registry or clipboard changes are needed.
fn painted_scroll(view: &RegisView, area: ScrollArea) -> (crate::Rect, f32) {
    view.hit_map()
        .regions()
        .iter()
        .rev()
        .find_map(|h| match h.target {
            HitTarget::Scroll(s) if s.area == area => Some((h.rect, s.max_offset)),
            _ => None,
        })
        .expect("scroll area missing from painted hit map")
}

fn contrast_view() -> RegisView {
    use crate::theme::{Color, ThemeMode, ThemePalette};
    let mut state = sample::workspace();
    state.theme_mode = ThemeMode::HighContrast;
    let black = Color::from_hex(0);
    state.palette = ThemePalette {
        sel: black,
        sel_h: black,
        ac: black,
        tx: black,
        tx2: black,
        on_ac: Color::from_hex(0xffffff),
        ..ThemePalette::LIGHT
    };
    state.right_open = false;
    let mut view = RegisView::new(state);
    resize(&mut view, 960.0);
    view
}

fn green_band(surface: &RenderSurface, r: crate::Rect) -> Result<Vec<u8>> {
    let mut values = Vec::new();
    for y in r.y.ceil() as u32..r.bottom() as u32 {
        for x in r.x.ceil() as u32..r.right() as u32 {
            values.push(surface.read_pixel(x, y)?[1]);
        }
    }
    Ok(values)
}

fn assert_light_ink(surface: &RenderSurface, r: crate::Rect) -> Result<()> {
    let pixels = green_band(surface, r)?;
    assert!(pixels.iter().any(|&v| v < 20), "missing dark fill {r:?}");
    assert!(pixels.iter().any(|&v| v > 140), "missing light ink {r:?}");
    Ok(())
}

#[test]
fn targeted_hc_diagnostic_and_index_progress_remain_visible() -> Result<()> {
    let resources = D2dResources::new()?;
    let mut surface = RenderSurface::offscreen(&resources, 960, 600, 96.0)?;
    let mut view = contrast_view();
    view.state.linter_slot.state = LoadState::Loading;
    view.state.linter_slot.progress = 345;
    view.state.app_filter.index_in_progress = true;
    view.state.app_filter.index_progress = 0.42;
    let hit = HitTarget::ResumeDiagnostic(DiagnosticKind::Linter);
    for hovered in [None, Some(hit.clone())] {
        view.state.hovered = hovered;
        paint(&mut view, &mut surface, Size::new(960.0, 600.0))?;
        let r = rect(&view, hit.clone());
        for x in [r.x, r.right() + 10.0] {
            assert_light_ink(&surface, crate::Rect::new(x + 20.0, r.y + 3.0, 42.0, 12.0))?;
        }
    }
    Ok(())
}

#[test]
fn targeted_hc_search_preserves_name_icon_leaf_and_independent_preview() -> Result<()> {
    let resources = D2dResources::new()?;
    let mut surface = RenderSurface::offscreen(&resources, 960, 600, 96.0)?;
    let mut view = contrast_view();
    view.state.search_active = true;
    view.state.search_selected = Some(0);
    view.state.search.query = "Unique".into();
    let path = format!(r"HKCU\{}\测试键", "中间 目录".repeat(100));
    view.state.search_results[0].path = path.clone();
    view.state.search_results[0].name = "UniqueName".into();
    view.state.search_results[0].preview = "MMMMMMMMMMMM".into();
    let size = Size::new(960.0, 600.0);
    paint(&mut view, &mut surface, size)?;
    let r = rect(&view, HitTarget::SearchResult(0));
    assert_light_ink(
        &surface,
        crate::Rect::new(r.x + 10.0, r.center().y - 7.0, 15.0, 14.0),
    )?;
    assert_light_ink(
        &surface,
        crate::Rect::new(r.x + 36.0, r.y + 5.0, 80.0, 14.0),
    )?;
    let left = crate::Rect::new(r.x + 36.0, r.y + 24.0, 100.0, 16.0);
    let right = crate::Rect::new(r.center().x, r.y + 24.0, r.width / 2.0 - 90.0, 16.0);
    let leaf = green_band(&surface, left)?;
    let preview = green_band(&surface, right)?;
    view.state.search_results[0].preview = "111111111111".into();
    paint(&mut view, &mut surface, size)?;
    assert_eq!(green_band(&surface, left)?, leaf);
    assert_ne!(green_band(&surface, right)?, preview);
    assert_eq!(view.state.search_results[0].path, path);
    view.state.search_results[0].path.push_str("新版");
    paint(&mut view, &mut surface, size)?;
    assert_ne!(green_band(&surface, left)?, leaf);
    Ok(())
}

#[test]
fn targeted_primary_action_focus_uses_accent_foreground_in_both_themes() -> Result<()> {
    use crate::theme::{ThemeMode, ThemePalette};
    let resources = D2dResources::new()?;
    let mut surface = RenderSurface::offscreen(&resources, 960, 600, 96.0)?;
    for (mode, palette) in [
        (ThemeMode::Light, ThemePalette::LIGHT),
        (ThemeMode::Dark, ThemePalette::DARK),
    ] {
        let mut view = RegisView::new(sample::workspace());
        resize(&mut view, 960.0);
        view.state.theme_mode = mode;
        view.state.palette = palette;
        view.state.open_modal(ActiveModal::Export);
        view.state.export_preview = "Windows Registry Editor Version 5.00".into();
        view.state.keyboard_focus = Some(HitTarget::ExportSubmit);
        paint(&mut view, &mut surface, Size::new(960.0, 600.0))?;
        let r = rect(&view, HitTarget::ExportSubmit);
        let ring = surface.read_pixel((r.x + 2.0) as u32, r.center().y as u32)?[1];
        let fill = surface.read_pixel((r.x + 6.0) as u32, r.center().y as u32)?[1];
        assert!(ring.abs_diff(fill) > 65, "{mode:?}: {ring} vs {fill}");
        assert!(ring.abs_diff((palette.on_ac.g * 255.0) as u8) < 10);
    }
    Ok(())
}

#[test]
fn targeted_search_scroll_keeps_caret_and_clear_hit_separate() -> Result<()> {
    let resources = D2dResources::new()?;
    let text = "带 空格 中文".repeat(75);
    for w in [960, 1440] {
        let mut surface = RenderSurface::offscreen(&resources, w, 600, 96.0)?;
        let mut view = RegisView::new(sample::workspace());
        resize(&mut view, w as f32);
        let focus = TextFocus::Search;
        view.activate(HitTarget::Focus(focus));
        view.insert_text(focus, &text);
        plain(&mut view, 0x23);
        paint(&mut view, &mut surface, Size::new(w as f32, 600.0))?;
        let body = text_input::text_rect(rect(&view, HitTarget::Focus(focus)), focus);
        let clear = rect(&view, HitTarget::ClearSearch);
        assert!(body.right() <= clear.x);
        assert!(view.state.text_viewport.for_focus(focus).get().x > 0.0);
        click(&mut view, Point::new(body.right() - 0.5, body.center().y));
        assert!(view.state.text_selection.caret >= text.len() - 6);
        click(&mut view, clear.center());
        assert!(view.state.search.query.is_empty());
    }
    Ok(())
}

#[test]
fn targeted_sidebar_empty_copy_and_case_insensitive_bookmark() -> Result<()> {
    assert_eq!(
        sidebar::tree_empty_message(""),
        sidebar::tree_empty_message("  ")
    );
    assert_ne!(
        sidebar::tree_empty_message(""),
        sidebar::tree_empty_message("needle")
    );
    let resources = D2dResources::new()?;
    let mut surface = RenderSurface::offscreen(&resources, 960, 600, 96.0)?;
    let mut view = contrast_view();
    view.state.bookmarks[0].path.make_ascii_lowercase();
    paint(&mut view, &mut surface, Size::new(960.0, 600.0))?;
    for (i, selected) in [(0, true), (1, false)] {
        let r = rect(&view, HitTarget::Bookmark(i));
        assert_eq!(
            surface.read_pixel((r.x + 4.0) as u32, r.center().y as u32)?[1] < 30,
            selected
        );
    }
    Ok(())
}

#[test]
fn targeted_tab_search_and_inspector_history_across_drawer_breakpoint() -> Result<()> {
    let resources = D2dResources::new()?;
    let mut surface = RenderSurface::offscreen(&resources, 1200, 600, 96.0)?;
    let mut view = RegisView::new(sample::workspace());
    resize(&mut view, 1200.0);
    paint(&mut view, &mut surface, Size::new(1200.0, 600.0))?;
    let search = Some(HitTarget::Focus(TextFocus::Search));
    for _ in 0..view.hit_map().regions().len() + 2 {
        plain(&mut view, 9);
        if view.state.keyboard_focus == search {
            break;
        }
    }
    assert_eq!(view.state.keyboard_focus, search);
    assert!(!view.state.search_active && view.state.text_focus.is_none());
    plain(&mut view, 13);
    assert!(view.state.search_active);
    let mut view = RegisView::new(sample::workspace());
    resize(&mut view, 1200.0);
    view.state.right_open = true;
    view.state.select_value(6);
    let focus = TextFocus::Inspector(InspectorField::Text);
    view.activate(HitTarget::Focus(focus));
    let before = view.state.focused_text().unwrap().to_owned();
    view.insert_text(focus, "路径🚀");
    resize(&mut view, 1199.0);
    paint(&mut view, &mut surface, Size::new(1199.0, 600.0))?;
    assert!(view.state.right_open);
    assert_eq!(view.state.text_focus, Some(focus));
    key(&mut view, b'Z' as u32, CTRL);
    assert_eq!(view.state.focused_text(), Some(before.as_str()));
    resize(&mut view, 1200.0);
    key(&mut view, b'Y' as u32, CTRL);
    assert_eq!(view.state.focused_text(), Some("路径🚀"));
    assert!(view.drain_commands().is_empty());
    Ok(())
}

#[test]
fn targeted_wrapped_previews_reach_last_change_and_export_copies_whole_text() -> Result<()> {
    let resources = D2dResources::new()?;
    let mut surface = RenderSurface::offscreen(&resources, 960, 600, 96.0)?;
    let mut view = RegisView::new(sample::workspace());
    resize(&mut view, 960.0);
    let size = Size::new(960.0, 600.0);
    view.state.open_modal(ActiveModal::Export);
    let full = format!("{}\n", "数据 🚀 ".repeat(55)).repeat(50);
    view.state.export_preview = full.clone();
    paint(&mut view, &mut surface, size)?;
    let (bounds, max) = painted_scroll(&view, ScrollArea::Overlay);
    assert!(max > bounds.height);
    plain(&mut view, 0x23);
    assert_eq!(view.state.overlay_scroll, max);
    plain(&mut view, 0x21);
    assert!(view.state.overlay_scroll < max);
    plain(&mut view, 0x24);
    assert_eq!(view.state.overlay_scroll, 0.0);
    let copy = rect(&view, HitTarget::ExportCopy);
    click(&mut view, copy.center());
    assert_eq!(view.drain_commands(), [UiCommand::CopyText(full)]);
    view.state.close_overlays();
    view.state.open_modal(ActiveModal::Import);
    view.state.import_state = LoadState::Ready;
    view.state.import_preview = (0..30)
        .map(|i| PreviewChange {
            target: None,
            path: r"HKCU\虚拟键".into(),
            name: format!("值{i}"),
            before: Some("旧值".into()),
            after: Some("跨行文字🚀 ".repeat(if i == 29 { 550 } else { 5 })),
            tier: RiskTier::T2,
        })
        .collect();
    paint(&mut view, &mut surface, size)?;
    let (body, max) = painted_scroll(&view, ScrollArea::Overlay);
    plain(&mut view, 0x23);
    assert_eq!(view.state.overlay_scroll, max);
    paint(&mut view, &mut surface, size)?;
    let last = rect(&view, HitTarget::RecordingChangeRow(29));
    assert!(last.bottom() <= body.bottom() && last.height > body.height * 0.8);
    assert!(
        !view
            .hit_map()
            .regions()
            .iter()
            .any(|h| h.target == HitTarget::RecordingChangeRow(28))
    );
    Ok(())
}

#[test]
fn targeted_arrow_navigation_uses_painted_bounds_with_banners_and_dpi() -> Result<()> {
    let resources = D2dResources::new()?;
    for dpi in [96.0, 144.0, 192.0] {
        let mut surface = RenderSurface::offscreen(
            &resources,
            (1200.0 * dpi / 96.0) as u32,
            (600.0 * dpi / 96.0) as u32,
            dpi,
        )?;
        let mut view = RegisView::new(sample::workspace());
        let size = Size::new(1200.0, 600.0);
        view.on_event(InputEvent::Resize { size, dpi });
        view.state.clipboard_hint = Some(r"HKCU\虚拟键".into());
        view.state.info_bar = Some(InfoBar {
            kind: InfoKind::Warning,
            message: "示例警告".into(),
            action: None,
        });
        view.state.tree_nodes = (0..42)
            .map(|i| TreeNode::new(format!(r"HKCU\示例{i}"), 0, 0))
            .collect();
        view.state.current_values = (0..42)
            .map(|i| ValueState::new(RegValue::new(format!("值{i:02}"), RegValueData::Dword(i))))
            .collect();
        view.state.values_state = LoadState::Ready;
        for (area, first, last, height) in [
            (
                ScrollArea::Tree,
                HitTarget::Tree(0),
                HitTarget::Tree(41),
                30.0,
            ),
            (
                ScrollArea::Values,
                HitTarget::Value(0),
                HitTarget::Value(41),
                32.0,
            ),
        ] {
            view.state.selected_value = Some(0);
            view.state.keyboard_focus = Some(first);
            paint(&mut view, &mut surface, size)?;
            for _ in 0..41 {
                plain(&mut view, 0x28);
            }
            paint(&mut view, &mut surface, size)?;
            let body = painted_scroll(&view, area).0;
            assert_eq!(view.state.keyboard_focus, Some(last.clone()));
            let r = rect(&view, last);
            assert!(r.y >= body.y && r.bottom() <= body.bottom());
            assert_eq!(r.height, height, "{area:?} {dpi}: {r:?} within {body:?}");
        }
    }
    Ok(())
}
