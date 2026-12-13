use super::*;
use crate::{
    D2dResources, Rect, RenderSurface,
    anim::{AnimFrame, FrameRequest},
};
use std::time::Duration;

#[test]
fn value_rename_uses_shared_editor_including_default_and_unicode_names() {
    for name in ["", "中文", "New\\Name", "`{D800}"] {
        let mut state = UiState::default();
        state.open_rename_value("HKCU\\Software\\Fixture".into(), "Old".into());
        assert_eq!(
            state.active_modal,
            Some(ActiveModal::NewItem(NewItemKind::RenameValue))
        );
        assert_eq!(state.text_focus, Some(TextFocus::NewName));
        let mut history = text_input::TextHistory::default();
        history.edit(&mut state, |selection, text| selection.replace(text, name));
        assert_eq!(
            state.activate(HitTarget::SubmitNew),
            [UiCommand::RenameValue {
                path: "HKCU\\Software\\Fixture".into(),
                name: "Old".into(),
                new_name: name.into()
            }]
        );
    }
    let mut state = UiState::default();
    state.open_rename_value("HKCU".into(), "Old".into());
    assert!(state.activate(HitTarget::CloseOverlay).is_empty());
    assert!(state.active_modal.is_none());
}

#[test]
fn revised_surfaces_render_at_minimum_and_desktop_sizes()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let resources = D2dResources::new()?;
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../artifacts/widgets-screenshots");
    std::fs::create_dir_all(&directory)?;
    for (width, height) in [(960, 600), (1440, 900)] {
        let mut surface = RenderSurface::offscreen(&resources, width, height, 96.0)?;
        for variant in [
            "search",
            "search-loading",
            "history",
            "history-empty",
            "rehearsal",
            "recordings-empty",
            "rename",
        ] {
            let mut state = sample::workspace();
            state.right_open = false;
            match variant {
                "search" | "search-loading" => {
                    state.open_modal(ActiveModal::Search);
                    state.search.query = "Explorer".into();
                    state.search_state = if variant == "search" {
                        LoadState::Ready
                    } else {
                        LoadState::Loading
                    };
                    state.search_selected = Some(0);
                }
                "history" | "history-empty" => {
                    if variant == "history-empty" {
                        state.history.clear();
                    }
                    state.open_drawer(ActiveDrawer::History);
                }
                "recordings-empty" => {
                    state.open_modal(ActiveModal::Recordings);
                    state.recordings.clear();
                }
                "rename" => state.open_rename_value(state.path().into(), "DisplayName".into()),
                "rehearsal" => state.rehearsing = true,
                _ => unreachable!(),
            }
            let mut hits = HitMap::new();
            surface.draw(|ctx| {
                render(
                    ctx,
                    Size::new(width as f32, height as f32),
                    &state,
                    &mut hits,
                )
            })?;
            surface.save_png(directory.join(format!("{variant}-{width}.png")))?;
        }
    }
    Ok(())
}

const INPUT: Rect = Rect::new(40.0, 60.0, 240.0, 42.0);
fn paint_input(
    view: &mut RegisView,
    surface: &mut RenderSurface,
    focus: TextFocus,
    value: &str,
) -> Result<()> {
    surface.draw(|ctx| {
        view.resources = Some(ctx.resources());
        view.hits.clear();
        let mut painter = Painter::new(
            ctx,
            &mut view.hits,
            &view.state,
            Rect::new(0.0, 0.0, 960.0, 600.0),
        );
        painter.input(INPUT, value, "", focus)
    })
}
fn position(resources: &D2dResources, text: &str, focus: TextFocus, byte: usize) -> Result<Point> {
    let mut p = resources
        .editor_layout(
            text,
            text_input::text_rect(INPUT, focus),
            text_input::font(focus).style(),
            0,
            text_input::multiline(focus),
        )?
        .position(byte)?;
    p.x += 0.1;
    Ok(p)
}
fn key(view: &mut RegisView, key: u32, control: bool, shift: bool) {
    view.key(
        key,
        Modifiers {
            control,
            shift,
            ..Modifiers::default()
        },
    );
}
fn rect(view: &RegisView, target: HitTarget) -> Rect {
    view.hits
        .regions()
        .iter()
        .find(|h| h.target == target)
        .unwrap()
        .rect
}

#[test]
fn all_input_roles_share_exact_click_and_drag_selection() -> Result<()> {
    let resources = D2dResources::new()?;
    let mut surface = RenderSurface::offscreen(&resources, 960, 600, 96.0)?;
    for focus in [
        TextFocus::Address,
        TextFocus::Search,
        TextFocus::TreeFilter,
        TextFocus::ValueFilter,
        TextFocus::Command,
        TextFocus::NewName,
        TextFocus::ConfirmName,
        TextFocus::Mcp,
        TextFocus::Inspector(InspectorField::Text),
    ] {
        let mut view = RegisView::new(sample::workspace());
        view.state.read_only_lock = false;
        view.state.select_value(6);
        view.state.text_focus = Some(focus);
        let value = "alpha 注册表 omega";
        view.state.set_focused_text(value.into());
        view.state.text_selection.place(0, false);
        paint_input(&mut view, &mut surface, focus, value)?;
        let start = position(&resources, value, focus, 2)?;
        let end = position(&resources, value, focus, 6 + "注册表".len())?;
        view.mouse_down(start, MouseButton::Left);
        assert_eq!(view.state.text_selection.range(), 2..2, "{focus:?}");
        view.mouse_move(end);
        view.mouse_up(end, MouseButton::Left);
        assert_eq!(view.state.text_selection.range(), 2..15, "{focus:?}");
        view.mouse_down(end, MouseButton::Left);
        view.mouse_move(start);
        view.mouse_up(start, MouseButton::Left);
        assert_eq!(view.state.text_selection.range(), 2..15, "{focus:?}");
    }
    Ok(())
}

#[test]
fn first_click_on_unfocused_long_input_does_not_scroll_before_hit_test() -> Result<()> {
    let resources = D2dResources::new()?;
    let mut surface = RenderSurface::offscreen(&resources, 960, 600, 96.0)?;
    let mut view = RegisView::default();
    view.state.search.query = "abcdefghij".repeat(30);
    let value = view.state.search.query.clone();
    paint_input(&mut view, &mut surface, TextFocus::Search, &value)?;
    view.mouse_down(
        position(&resources, &value, TextFocus::Search, 3)?,
        MouseButton::Left,
    );
    assert_eq!(view.state.text_selection.range(), 3..3);
    Ok(())
}

#[test]
fn double_click_selects_word_and_third_click_selects_all() -> Result<()> {
    let resources = D2dResources::new()?;
    let mut surface = RenderSurface::offscreen(&resources, 960, 600, 96.0)?;
    let mut view = RegisView::default();
    view.state.search.query = "first second third".into();
    let text = view.state.search.query.clone();
    paint_input(&mut view, &mut surface, TextFocus::Search, &text)?;
    let p = position(&resources, &text, TextFocus::Search, 9)?;
    view.double_click(p, MouseButton::Left);
    view.mouse_up(p, MouseButton::Left);
    assert_eq!(view.state.text_selection.range(), 6..12);
    view.mouse_down(p, MouseButton::Left);
    view.mouse_up(p, MouseButton::Left);
    assert_eq!(view.state.text_selection.range(), 0..text.len());
    Ok(())
}

#[test]
fn keyboard_selection_clipboard_and_history_use_one_editor() {
    let mut view = RegisView::default();
    view.activate(HitTarget::Search);
    view.state.search.query = "one two 三".into();
    view.state.text_selection.place(0, false);
    key(&mut view, 0x27, true, false);
    assert_eq!(view.state.text_selection.caret, 4);
    key(&mut view, 0x27, true, true);
    assert_eq!(view.state.text_selection.range(), 4..8);
    key(&mut view, 0x43, true, false);
    assert_eq!(view.drain_commands(), [UiCommand::CopyText("two ".into())]);
    key(&mut view, 0x58, true, false);
    assert_eq!(view.drain_commands(), [UiCommand::CopyText("two ".into())]);
    assert_eq!(view.state.search.query, "one 三");
    key(&mut view, 0x5A, true, false);
    assert_eq!(view.state.search.query, "one two 三");
    key(&mut view, 0x59, true, false);
    assert_eq!(view.state.search.query, "one 三");
    key(&mut view, 0x56, true, false);
    assert_eq!(
        view.drain_commands(),
        [UiCommand::PasteText(TextFocus::Search)]
    );
    view.insert_text(TextFocus::Search, "pasted ");
    assert_eq!(view.state.search.query, "one pasted 三");
    key(&mut view, 0x23, false, false);
    key(&mut view, 8, true, false);
    assert_eq!(view.state.search.query, "one pasted ");
    key(&mut view, 0x24, false, true);
    assert_eq!(view.state.text_selection.range(), 0..11);
    key(&mut view, 0x2E, false, false);
    assert_eq!(view.state.search.query, "");
    view.insert_text(TextFocus::Search, "😀中");
    key(&mut view, 0x25, false, false);
    assert_eq!(view.state.text_selection.caret, 4);
    key(&mut view, 8, false, false);
    assert_eq!(view.state.search.query, "中");
    key(&mut view, 0x41, true, false);
    assert_eq!(view.state.text_selection.range(), 0..3);
}

#[test]
fn dwrite_roundtrip_and_horizontal_scroll_preserve_clicked_position() -> Result<()> {
    let resources = D2dResources::new()?;
    let value = "alpha 中文 😀 omega ".repeat(10);
    let rect = text_input::text_rect(INPUT, TextFocus::Search);
    let style = text_input::font(TextFocus::Search).style();
    let end = resources.editor_layout(&value, rect, style, value.len(), false)?;
    assert!((end.position(value.len())?.x - rect.right()).abs() <= 1.1);
    let offset = resources
        .editor_layout(&value, rect, style, 0, false)?
        .position(value.len())?
        .x
        - end.position(value.len())?.x;
    let clicked = Point::new(rect.right() - 70.0, end.position(value.len())?.y);
    let index = end.hit_test(clicked)?;
    let after = resources.scrolled_editor_layout(
        &value,
        rect,
        style,
        index,
        false,
        Point::new(offset, 0.0),
    )?;
    assert!((after.position(index)?.x - end.position(index)?.x).abs() < 0.1);
    for byte in value.char_indices().map(|(i, _)| i) {
        let layout =
            resources.editor_layout(&value, Rect::new(0.0, 0.0, 4000.0, 40.0), style, 0, false)?;
        let mut p = layout.position(byte)?;
        p.x += 0.1;
        assert_eq!(layout.hit_test(p)?, byte);
    }
    Ok(())
}

#[test]
fn copy_path_and_inspector_stay_on_one_key_header_row() -> Result<()> {
    let resources = D2dResources::new()?;
    for width in [960, 1180, 1440] {
        let mut surface = RenderSurface::offscreen(&resources, width, 600, 96.0)?;
        let mut view = RegisView::new(sample::workspace());
        view.state.right_open = false;
        surface.draw(|ctx| {
            view.paint(ctx, Size::new(width as f32, 600.0));
            Ok(())
        })?;
        let copy = rect(&view, HitTarget::CopyPath);
        let inspector = rect(&view, HitTarget::ToggleRight);
        assert_eq!(copy.y, inspector.y);
        assert!(copy.right() < inspector.x);
        assert!(copy.y > rect(&view, HitTarget::Rehearsal).bottom());
        assert!(tooltip::label(&HitTarget::CopyPath, &view.state).is_some());
    }
    Ok(())
}

#[test]
fn history_and_mcp_use_centered_modal_bounds_and_focus_trap() -> Result<()> {
    let resources = D2dResources::new()?;
    for size in [Size::new(960.0, 600.0), Size::new(1440.0, 900.0)] {
        let mut surface =
            RenderSurface::offscreen(&resources, size.width as u32, size.height as u32, 96.0)?;
        for drawer in [ActiveDrawer::History, ActiveDrawer::Mcp] {
            let mut view = RegisView::new(sample::workspace());
            view.state.open_drawer(drawer);
            surface.draw(|ctx| {
                view.paint(ctx, size);
                Ok(())
            })?;
            let frame = view
                .hits
                .regions()
                .iter()
                .rev()
                .find(|h| h.target == HitTarget::ScrollBlock)
                .unwrap()
                .rect;
            assert!(frame.x >= 24.0 && frame.y >= 24.0);
            assert!(frame.right() <= size.width - 24.0 && frame.bottom() <= size.height - 24.0);
            assert!((frame.center().x - size.width / 2.0).abs() < 0.1);
            for _ in 0..20 {
                view.cycle_focus(false);
                assert_ne!(view.state.keyboard_focus, Some(HitTarget::Rehearsal));
            }
        }
    }
    Ok(())
}

#[test]
fn scroll_thumb_drag_and_wheel_share_state() -> Result<()> {
    let resources = D2dResources::new()?;
    let mut surface = RenderSurface::offscreen(&resources, 960, 600, 96.0)?;
    let mut view = RegisView::default();
    surface.draw(|ctx| {
        let mut p = Painter::new(
            ctx,
            &mut view.hits,
            &view.state,
            Rect::new(0.0, 0.0, 960.0, 600.0),
        );
        p.scroll(
            Rect::new(40.0, 100.0, 300.0, 200.0),
            ScrollArea::Overlay,
            0.0,
            1000.0,
        );
        p.paint_scrollbars();
        Ok(())
    })?;
    let h = view.hits.regions().last().unwrap().clone();
    view.mouse_down(h.rect.center(), MouseButton::Left);
    view.mouse_move(Point::new(h.rect.center().x, h.rect.center().y + 80.0));
    view.mouse_up(h.rect.center(), MouseButton::Left);
    assert_eq!(view.state.overlay_scroll, 400.0);
    view.scroll(Point::new(50.0, 120.0), 1.0, false);
    assert_eq!(view.state.overlay_scroll, 322.0);
    Ok(())
}

#[test]
fn model_replacement_invalidates_index_hits_before_next_paint() -> Result<()> {
    let resources = D2dResources::new()?;
    let mut surface = RenderSurface::offscreen(&resources, 1440, 900, 96.0)?;
    let mut view = RegisView::new(sample::workspace());
    surface.draw(|ctx| {
        view.paint(ctx, Size::new(1440.0, 900.0));
        Ok(())
    })?;
    let point = rect(&view, HitTarget::Value(0)).center();
    view.update_state(|s| {
        s.current_values.clear();
        s.selected_value = None;
        s.inspector_draft = None;
    });
    view.mouse_down(point, MouseButton::Left);
    view.mouse_up(point, MouseButton::Left);
    assert!(view.drain_commands().is_empty());
    Ok(())
}

#[test]
fn caret_stops_waking_after_idle_timeout_and_resumes_on_edit() {
    let frame = |seconds| AnimFrame {
        elapsed: Duration::from_secs(seconds),
        delta: Duration::ZERO,
        animations_enabled: true,
    };
    let mut caret = crate::anim::CaretBlink::default();
    caret.reset(true, frame(0));
    assert_ne!(caret.frame_request(frame(1)), FrameRequest::IDLE);
    assert_eq!(caret.frame_request(frame(10)), FrameRequest::IDLE);
    assert!(caret.visible(frame(11)));
    caret.reset(true, frame(12));
    assert_ne!(caret.frame_request(frame(12)), FrameRequest::IDLE);
}
