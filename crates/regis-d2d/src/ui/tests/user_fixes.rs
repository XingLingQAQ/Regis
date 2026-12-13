use super::*;
use crate::{
    Point, Rect, Size,
    anim::{AnimFrame, FrameRequest},
};
use std::time::Duration;

fn frame(ms: u64, animations_enabled: bool) -> AnimFrame {
    AnimFrame {
        elapsed: Duration::from_millis(ms),
        delta: Duration::ZERO,
        animations_enabled,
    }
}

fn tip() -> tooltip::Tip {
    tooltip::Tip {
        target: HitTarget::WindowClose,
        anchor: Rect::new(914.0, 0.0, 46.0, 40.0),
        text: "关闭窗口 (Alt+F4)".into(),
    }
}

#[test]
fn tooltip_waits_450ms_fades_then_has_no_idle_timer() {
    let mut tooltip = tooltip::Tooltip::default();
    assert_eq!(tooltip.request(frame(60_000, true)), FrameRequest::IDLE);
    tooltip.hover(Some(tip()));
    tooltip.advance(frame(60_000, true));
    assert_eq!(
        tooltip.request(frame(60_000, true)),
        FrameRequest::at(Duration::from_millis(60_450))
    );
    tooltip.advance(frame(60_449, true));
    assert!(tooltip.visible().is_none());
    tooltip.advance(frame(60_510, true));
    let opacity = tooltip.visible().unwrap().1;
    assert!(opacity > 0.0 && opacity < 1.0);
    tooltip.advance(frame(60_570, true));
    assert_eq!(tooltip.visible().unwrap().1, 1.0);
    assert_eq!(tooltip.request(frame(60_570, true)), FrameRequest::IDLE);
    assert!(tooltip.hide());
    assert!(tooltip.visible().is_none());
    assert_eq!(tooltip.request(frame(60_571, true)), FrameRequest::IDLE);
}

#[test]
fn tooltip_reduced_motion_still_delays_without_animation_frames() {
    let mut tooltip = tooltip::Tooltip::default();
    tooltip.hover(Some(tip()));
    tooltip.advance(frame(0, false));
    tooltip.advance(frame(450, false));
    assert_eq!(tooltip.visible().unwrap().1, 1.0);
    assert_eq!(tooltip.request(frame(450, false)), FrameRequest::IDLE);
    tooltip.hover(None);
    assert_eq!(tooltip.request(frame(450, false)), FrameRequest::IDLE);
}

#[test]
fn tooltip_fits_every_window_edge_and_flips_above_bottom_buttons() {
    let size = Size::new(960.0, 600.0);
    for x in [0.0, 460.0, 940.0] {
        for y in [0.0, 290.0, 580.0] {
            let anchor = Rect::new(x, y, 20.0, 20.0);
            let rect = tooltip::placement(anchor, Size::new(420.0, 32.0), size);
            assert!(rect.x >= 8.0 && rect.y >= 8.0);
            assert!(rect.right() <= 952.0 && rect.bottom() <= 592.0);
            if y == 580.0 {
                assert!(rect.bottom() < anchor.y);
            }
        }
    }
    let rect = tooltip::placement(Rect::default(), Size::new(2000.0, 32.0), size);
    assert_eq!(rect.width, 944.0);
}

#[test]
fn direct_tool_actions_open_their_own_modal_and_start_once() {
    for (target, tab, kind, command) in [
        (
            HitTarget::RunLinter,
            ToolboxTab::Linter,
            DiagnosticKind::Linter,
            UiCommand::RunLinter,
        ),
        (
            HitTarget::RunBloat,
            ToolboxTab::Bloat,
            DiagnosticKind::Bloat,
            UiCommand::RunBloat,
        ),
    ] {
        let mut state = UiState::default();
        assert_eq!(state.activate(target.clone()), [command]);
        assert_eq!(state.active_modal, Some(ActiveModal::Toolbox(tab)));
        assert_eq!(state.diagnostic_slot(kind).state, LoadState::Loading);
        assert_eq!(state.diagnostic_slot(kind).progress, 0);
        assert!(state.activate(target).is_empty());
    }
    let mut state = UiState::default();
    assert_eq!(
        state.activate(HitTarget::Snapshot),
        [UiCommand::TakeSnapshot]
    );
    assert_eq!(
        state.active_modal,
        Some(ActiveModal::Toolbox(ToolboxTab::Snapshot))
    );
    assert!(state.activate(HitTarget::Snapshot).is_empty());
    assert_eq!(state.snapshot_slot.state, LoadState::Loading);
    assert!(state.activate(HitTarget::TakeSnapshot).is_empty());
}

#[cfg(windows)]
mod native {
    use super::*;
    use crate::{
        D2dResources, RenderSurface, Result,
        chrome::{CaptionButton, physical_to_dip},
        window::{InputEvent, Modifiers, MouseButton, WindowHandler, chrome_hit_test},
    };
    use windows::Win32::UI::WindowsAndMessaging::HTCLIENT;

    fn paint(view: &mut RegisView, surface: &mut RenderSurface, size: Size) -> Result<()> {
        surface.draw(|ctx| {
            view.paint(ctx, size);
            Ok(())
        })
    }
    fn rect(view: &RegisView, target: HitTarget) -> Rect {
        view.hit_map()
            .regions()
            .iter()
            .find(|hit| hit.target == target)
            .unwrap()
            .rect
    }
    fn down(view: &mut RegisView, position: Point) {
        view.on_event(InputEvent::MouseDown {
            position,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
        });
    }
    fn up(view: &mut RegisView, position: Point) {
        view.on_event(InputEvent::MouseUp {
            position,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
        });
    }
    fn double(view: &mut RegisView, position: Point) {
        view.on_event(InputEvent::DoubleClick {
            position,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
        });
        up(view, position);
    }

    #[test]
    fn caption_pixels_match_paint_at_all_dpis_and_window_states() -> Result<()> {
        let resources = D2dResources::new()?;
        let size = Size::new(960.0, 600.0);
        for dpi in [96.0, 144.0, 192.0] {
            let scale = dpi / 96.0;
            let physical = Size::new(size.width * scale, size.height * scale);
            let mut surface = RenderSurface::offscreen(
                &resources,
                physical.width as u32,
                physical.height as u32,
                dpi,
            )?;
            for maximized in [false, true] {
                let mut view = RegisView::default();
                view.on_event(InputEvent::Maximized(maximized));
                paint(&mut view, &mut surface, size)?;
                for (button, target, command) in [
                    (
                        CaptionButton::Minimize,
                        HitTarget::Minimize,
                        UiCommand::MinimizeWindow,
                    ),
                    (
                        CaptionButton::Maximize,
                        HitTarget::Maximize,
                        UiCommand::MaximizeWindow,
                    ),
                    (
                        CaptionButton::Close,
                        HitTarget::WindowClose,
                        UiCommand::CloseWindow,
                    ),
                ] {
                    let expected = button.rect(size);
                    assert_eq!(rect(&view, target), expected);
                    for point in [
                        Point::new(expected.x * scale, 0.0),
                        Point::new(expected.right() * scale - 1.0, 0.0),
                        Point::new(
                            expected.right() * scale - 1.0,
                            expected.bottom() * scale - 1.0,
                        ),
                    ] {
                        let (dip, dip_size) = physical_to_dip(point, physical, dpi);
                        assert_eq!(chrome_hit_test(dip, dip_size, maximized), HTCLIENT);
                        assert_eq!(CaptionButton::at(dip, dip_size), Some(button));
                        down(&mut view, dip);
                        up(&mut view, dip);
                        assert_eq!(view.drain_commands(), std::slice::from_ref(&command));
                    }
                    down(&mut view, expected.center());
                    up(&mut view, Point::new(400.0, 120.0));
                    assert!(view.drain_commands().is_empty());
                }
                assert_eq!(view.state.maximized, maximized);
            }
        }
        Ok(())
    }

    #[test]
    fn caption_click_survives_background_progress_and_capture_cancel_does_not_click() -> Result<()>
    {
        let resources = D2dResources::new()?;
        let mut surface = RenderSurface::offscreen(&resources, 960, 600, 96.0)?;
        let mut view = RegisView::default();
        let size = Size::new(960.0, 600.0);
        paint(&mut view, &mut surface, size)?;
        view.state
            .open_modal(ActiveModal::Toolbox(ToolboxTab::Linter));
        paint(&mut view, &mut surface, size)?;
        let position = rect(&view, HitTarget::WindowClose).center();
        assert_eq!(
            view.hit_map().hit_test(position),
            Some(&HitTarget::WindowClose)
        );
        down(&mut view, position);
        view.update_state(|state| state.linter_slot.progress = 42);
        up(&mut view, position);
        assert_eq!(view.drain_commands(), [UiCommand::CloseWindow]);
        down(&mut view, position);
        view.on_event(InputEvent::CancelPointer);
        up(&mut view, position);
        assert!(view.drain_commands().is_empty());
        Ok(())
    }

    #[test]
    fn tree_double_click_excludes_arrow_and_leaf_and_deduplicates_loading() -> Result<()> {
        let resources = D2dResources::new()?;
        let size = Size::new(960.0, 600.0);
        let mut surface = RenderSurface::offscreen(&resources, 960, 600, 96.0)?;
        let mut view = RegisView::new(UiState {
            right_open: false,
            tree_nodes: vec![TreeNode::new("HKCU", 0, 1), TreeNode::new("HKLM", 0, 0)],
            ..UiState::default()
        });
        paint(&mut view, &mut surface, size)?;
        let row = rect(&view, HitTarget::Tree(0)).center();
        down(&mut view, row);
        up(&mut view, row);
        assert_eq!(view.drain_commands(), [UiCommand::Navigate("HKCU".into())]);
        view.update_state(|state| state.linter_slot.progress = 1);
        double(&mut view, row);
        assert_eq!(
            view.drain_commands(),
            [UiCommand::ExpandTreeNode("HKCU".into())]
        );
        assert!(view.state.tree_nodes[0].expanded);
        assert_eq!(view.state.keyboard_focus, Some(HitTarget::Tree(0)));
        double(&mut view, row);
        assert!(!view.state.tree_nodes[0].expanded);
        double(&mut view, row);
        assert!(view.state.tree_nodes[0].expanded);
        assert!(view.drain_commands().is_empty());
        paint(&mut view, &mut surface, size)?;
        let arrow = rect(&view, HitTarget::ExpandTree(0)).center();
        down(&mut view, arrow);
        up(&mut view, arrow);
        assert!(!view.state.tree_nodes[0].expanded);
        double(&mut view, arrow);
        assert!(!view.state.tree_nodes[0].expanded);
        assert!(view.drain_commands().is_empty());
        let leaf = rect(&view, HitTarget::Tree(1)).center();
        down(&mut view, leaf);
        up(&mut view, leaf);
        assert_eq!(view.drain_commands(), [UiCommand::Navigate("HKLM".into())]);
        double(&mut view, leaf);
        assert!(!view.state.tree_nodes[1].expanded);
        assert!(view.drain_commands().is_empty());
        Ok(())
    }

    #[test]
    fn toolbar_tools_are_disjoint_at_minimum_and_standard_widths() -> Result<()> {
        let resources = D2dResources::new()?;
        for width in [960.0, 1440.0] {
            let size = Size::new(width, 600.0);
            let mut surface = RenderSurface::offscreen(&resources, width as u32, 600, 96.0)?;
            let mut view = RegisView::new(UiState {
                right_open: false,
                ..UiState::default()
            });
            paint(&mut view, &mut surface, size)?;
            for target in [
                HitTarget::RunLinter,
                HitTarget::Snapshot,
                HitTarget::RunBloat,
            ] {
                let bounds = rect(&view, target.clone());
                assert_eq!(bounds.width, 28.0);
                assert_eq!(view.hit_map().hit_test(bounds.center()), Some(&target));
                assert!(bounds.x > 154.0 && bounds.right() < width);
                for other in view
                    .hit_map()
                    .regions()
                    .iter()
                    .filter(|h| h.rect.y == bounds.y && h.target != target)
                {
                    assert!(other.rect.right() <= bounds.x || other.rect.x >= bounds.right());
                }
            }
            assert!(
                !view
                    .hit_map()
                    .regions()
                    .iter()
                    .any(|h| h.target == HitTarget::Toolbox)
            );
        }
        Ok(())
    }

    #[test]
    fn edit_history_is_separate_next_to_writes_and_tooltips_include_depth() -> Result<()> {
        let resources = D2dResources::new()?;
        for width in [960.0, 1440.0] {
            for left_width in [260.0, 440.0] {
                let mut view = RegisView::new(UiState {
                    right_open: false,
                    left_width,
                    undo_depth: 3,
                    redo_depth: 2,
                    read_only_lock: false,
                    ..UiState::default()
                });
                let mut surface = RenderSurface::offscreen(&resources, width as u32, 600, 96.0)?;
                paint(&mut view, &mut surface, Size::new(width, 600.0))?;
                let undo = rect(&view, HitTarget::Undo);
                let redo = rect(&view, HitTarget::Redo);
                let new = rect(&view, HitTarget::NewMenu);
                assert!(undo.y > rect(&view, HitTarget::RunBloat).bottom());
                assert_eq!(undo.y, new.y);
                assert_eq!(redo.y, new.y);
                assert!(undo.right() < redo.x && redo.right() + 10.0 <= new.x);
                for target in [HitTarget::Undo, HitTarget::Redo] {
                    let r = rect(&view, target.clone());
                    assert_eq!(view.hit_map().hit_test(r.center()), Some(&target));
                }
                assert_eq!(
                    tooltip::label(&HitTarget::Undo, &view.state).as_deref(),
                    Some("撤销 (Ctrl+Z) · 可撤销 3 步")
                );
                assert_eq!(
                    tooltip::label(&HitTarget::Redo, &view.state).as_deref(),
                    Some("重做 (Ctrl+Y) · 可重做 2 步")
                );
                view.state.read_only_lock = true;
                paint(&mut view, &mut surface, Size::new(width, 600.0))?;
                let disabled = HitTarget::Disabled(Box::new(HitTarget::Undo));
                assert_eq!(rect(&view, disabled.clone()), undo);
                assert!(
                    tooltip::label(&disabled, &view.state)
                        .unwrap()
                        .contains("3 步")
                );
            }
        }
        Ok(())
    }

    #[test]
    fn tooltip_hides_on_leave_click_key_and_has_no_timer_when_visible() -> Result<()> {
        let resources = D2dResources::new()?;
        let size = Size::new(960.0, 600.0);
        let mut surface = RenderSurface::offscreen(&resources, 960, 600, 96.0)?;
        for event in [
            InputEvent::MouseLeave,
            InputEvent::MouseDown {
                position: Point::new(20.0, 200.0),
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
            },
            InputEvent::KeyDown {
                key: 0x1b,
                repeat: false,
                modifiers: Modifiers::default(),
            },
        ] {
            let mut view = RegisView::default();
            paint(&mut view, &mut surface, size)?;
            let position = rect(&view, HitTarget::WindowClose).center();
            view.on_event(InputEvent::MouseMove {
                position,
                modifiers: Modifiers::default(),
            });
            view.on_frame(frame(100_000, true));
            view.on_frame(frame(100_570, true));
            assert!(view.state.tooltip.visible().is_some());
            assert_eq!(view.frame_request(frame(100_570, true)), FrameRequest::IDLE);
            view.on_event(event);
            assert!(view.state.tooltip.visible().is_none());
            assert_eq!(
                view.state.tooltip.request(frame(100_570, true)),
                FrameRequest::IDLE
            );
        }
        Ok(())
    }

    #[test]
    fn tooltips_render_in_all_themes_and_disabled_buttons_keep_their_labels() -> Result<()> {
        use crate::theme::{ThemeMode, ThemePalette};
        let resources = D2dResources::new()?;
        let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../artifacts/user-fixes-screenshots");
        std::fs::create_dir_all(&directory).unwrap();
        for (name, mode, palette) in [
            ("light", ThemeMode::Light, ThemePalette::LIGHT),
            ("dark", ThemeMode::Dark, ThemePalette::DARK),
            (
                "contrast",
                ThemeMode::HighContrast,
                ThemePalette::high_contrast(),
            ),
        ] {
            let mut view = RegisView::new(UiState {
                theme_mode: mode,
                palette,
                right_open: false,
                ..UiState::default()
            });
            let size = Size::new(960.0, 600.0);
            let mut surface = RenderSurface::offscreen(&resources, 960, 600, 96.0)?;
            paint(&mut view, &mut surface, size)?;
            let back = HitTarget::Disabled(Box::new(HitTarget::Back));
            assert_eq!(
                tooltip::label(&back, &view.state).as_deref(),
                Some("后退 (Alt+←)")
            );
            let position = rect(&view, HitTarget::WindowClose).center();
            view.on_event(InputEvent::MouseMove {
                position,
                modifiers: Modifiers::default(),
            });
            view.on_frame(frame(0, false));
            view.on_frame(frame(450, false));
            paint(&mut view, &mut surface, size)?;
            surface.save_png(directory.join(format!("{name}-960.png")))?;
            assert!(view.state.tooltip.visible().is_some());
        }
        Ok(())
    }
}
