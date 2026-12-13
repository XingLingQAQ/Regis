use super::widgets::modal::{backdrop, centered, focus_custom_control, shell};
use super::{
    primitives::{FontStyle, Painter},
    *,
};
use crate::{IconKind, Rect, Result, theme};

pub(crate) fn draw(p: &mut Painter<'_, '_>, bounds: Rect) -> Result<()> {
    pinned_cards(p, bounds)?;
    if let Some(modal) = p.state.active_modal {
        p.faded(bounds, p.state.motion.opacity(), |p| {
            backdrop(p, bounds);
            let (target_w, target_h) = modal_size(modal, p.state);
            let mut r = centered(bounds, target_w, target_h);
            r.y += p.state.motion.offset(16.0);
            if matches!(modal, ActiveModal::Search | ActiveModal::DangerGuard) {
                widgets::modal::frame(p, r);
            } else {
                shell(p, r, modal_title(modal), modal_icon(modal), false)?;
            }
            super::modal_views::draw(p, r, modal)?;
            p.paint_scrollbars();
            focus_custom_control(p);
            Ok(())
        })?;
    }
    if let Some(drawer) = p.state.active_drawer {
        p.faded(bounds, p.state.motion.opacity(), |p| {
            backdrop(p, bounds);
            let height = if drawer == ActiveDrawer::History {
                (170.0 + p.state.history.len() as f32 * 158.0).clamp(300.0, 640.0)
            } else {
                600.0
            };
            let mut r = centered(bounds, 680.0, height);
            r.y += p.state.motion.offset(16.0);
            shell(
                p,
                r,
                if drawer == ActiveDrawer::History {
                    "事务撤销与变更历史"
                } else {
                    "MCP 审批与审计"
                },
                if drawer == ActiveDrawer::History {
                    IconKind::History
                } else {
                    IconKind::Cpu
                },
                false,
            )?;
            super::drawer_views::draw(p, r, drawer)?;
            p.paint_scrollbars();
            focus_custom_control(p);
            Ok(())
        })?;
    }
    super::widgets::context_menu::draw(p, bounds)?;
    for (i, toast) in p.state.toasts.iter().rev().enumerate() {
        p.faded(bounds, p.state.motion.toast_opacity(toast.id), |p| {
            let width = (p.width(&toast.message, FontStyle::Sans(12.0))?
                + if toast.undo { 102.0 } else { 48.0 })
            .min(bounds.width - 28.0);
            let r = Rect::new(
                bounds.right() - width - 14.0,
                bounds.bottom() - 70.0 - i as f32 * 54.0
                    + (1.0 - p.state.motion.toast_opacity(toast.id)) * 16.0,
                width,
                38.0,
            );
            p.ctx
                .draw_theme_shadow(r, theme::R_MD, p.state.theme_mode.flyout_shadow());
            p.ctx
                .draw_pill(r, p.palette.card, p.palette.stroke_card, theme::R_MD);
            p.hit(r, HitTarget::ScrollBlock);
            p.text(
                &toast.message,
                Rect::new(
                    r.x + 13.0,
                    r.y,
                    r.width - if toast.undo { 100.0 } else { 42.0 },
                    38.0,
                ),
                FontStyle::Sans(12.0),
                p.palette.tx,
            )?;
            if toast.undo {
                let undo = Rect::new(r.right() - 81.0, r.y + 7.0, 42.0, 24.0);
                p.centered("撤销", undo, FontStyle::Semibold(11.5), p.palette.ac)?;
                p.hit(undo, HitTarget::ToastUndo(toast.id));
            }
            let close = Rect::new(r.right() - 30.0, r.y + 7.0, 24.0, 24.0);
            p.ctx
                .draw_icon(IconKind::Close, close.inset(6.0), p.palette.tx2)?;
            p.hit(close, HitTarget::DismissToast(toast.id));
            Ok(())
        })?;
    }
    Ok(())
}
fn modal_size(modal: ActiveModal, state: &UiState) -> (f32, f32) {
    if let Some(view) = super::diagnostic_views::DiagnosticView::from_modal(modal) {
        return (700.0, view.height(state));
    }
    match modal {
        ActiveModal::Recordings => (720.0, recording_modal_height(state)),
        ActiveModal::Search => (720.0, 520.0),
        ActiveModal::FindReplace => (660.0, 520.0),
        ActiveModal::Commands => (600.0, super::command_palette::modal_height(state)),
        ActiveModal::Export | ActiveModal::Import => (660.0, 470.0),
        ActiveModal::DangerGuard => (620.0, 584.0),
        ActiveModal::SnapshotDiff => (700.0, 520.0),
        ActiveModal::Toolbox(_) => (700.0, 540.0),
        ActiveModal::NewItem(NewItemKind::Key) => (480.0, 624.0),
        ActiveModal::NewItem(NewItemKind::Value) => (480.0, 540.0),
        ActiveModal::NewItem(_) => (460.0, 268.0),
        ActiveModal::Settings => (600.0, 460.0),
        ActiveModal::Privilege => (480.0, 322.0),
    }
}
fn recording_modal_height(state: &UiState) -> f32 {
    if let Some(index) = state.recording_selected {
        let count = state
            .recordings
            .get(index)
            .map_or(0, |recording| recording.changes.len());
        if count == 0 {
            320.0
        } else {
            (228.0 + count as f32 * 134.0).clamp(320.0, 540.0)
        }
    } else if state.recordings.is_empty() {
        320.0
    } else {
        (200.0 + state.recordings.len() as f32 * 64.0).clamp(320.0, 540.0)
    }
}

fn modal_icon(modal: ActiveModal) -> IconKind {
    match modal {
        ActiveModal::Recordings => IconKind::Record,
        ActiveModal::Search | ActiveModal::FindReplace | ActiveModal::Commands => IconKind::Search,
        ActiveModal::Export => IconKind::Export,
        ActiveModal::Import => IconKind::Import,
        ActiveModal::SnapshotDiff => IconKind::History,
        ActiveModal::DangerGuard => IconKind::Shield,
        ActiveModal::Toolbox(_) => IconKind::Wrench,
        ActiveModal::NewItem(_) => IconKind::Plus,
        ActiveModal::Settings => IconKind::Settings,
        ActiveModal::Privilege => IconKind::Shield,
    }
}
fn modal_title(modal: ActiveModal) -> &'static str {
    match modal {
        ActiveModal::Recordings => "录制历史与变更",
        ActiveModal::Search => "搜索注册表",
        ActiveModal::FindReplace => "查找并替换 · 预览变更",
        ActiveModal::Commands => "命令面板",
        ActiveModal::Export => "导出当前注册表键",
        ActiveModal::Import => "导入预演 · 写入前核对差异",
        ActiveModal::SnapshotDiff => "快照对比 · 变更预览",
        ActiveModal::DangerGuard => "高危系统路径拦截 (Dangerous Path Guard)",
        ActiveModal::Toolbox(ToolboxTab::Recipes) => "微调配方",
        ActiveModal::Toolbox(ToolboxTab::Linter) => "死链扫描",
        ActiveModal::Toolbox(ToolboxTab::Bloat) => "膨胀分析",
        ActiveModal::Toolbox(ToolboxTab::Snapshot) => "快照捕获与对比",
        ActiveModal::NewItem(NewItemKind::Key) => "新建注册表键",
        ActiveModal::NewItem(NewItemKind::Value) => "新建注册表值",
        ActiveModal::NewItem(NewItemKind::RenameKey) => "重命名注册表键",
        ActiveModal::NewItem(NewItemKind::RenameValue) => "重命名注册表值",
        ActiveModal::Settings => "设置与系统集成",
        ActiveModal::Privilege => "切换权限令牌（保留当前标签页）",
    }
}
fn pinned_cards(p: &mut Painter<'_, '_>, bounds: Rect) -> Result<()> {
    for pin in &p.state.pinned_cards {
        let r = Rect::new(
            pin.position
                .x
                .clamp(bounds.x, (bounds.right() - 310.0).max(bounds.x)),
            pin.position
                .y
                .clamp(bounds.y, (bounds.bottom() - 170.0).max(bounds.y)),
            310.0,
            170.0,
        );
        p.ctx
            .draw_theme_shadow(r, 8.0, p.state.theme_mode.flyout_shadow());
        p.ctx
            .draw_pill(r, p.palette.card, p.palette.field_b, theme::R_LG);
        p.hit(r, HitTarget::ScrollBlock);
        let head = r.split_top(35.0).0;
        p.ctx.fill_rounded_rect(head, theme::R_LG, p.palette.base);
        p.text(
            pin.value.name(),
            head.inset(crate::Insets::new(10.0, 0.0, 40.0, 0.0)),
            FontStyle::MonoMedium(11.5),
            p.palette.tx,
        )?;
        p.hit(head, HitTarget::PinDrag(pin.id));
        p.icon_button(
            Rect::new(r.right() - 30.0, r.y + 5.0, 24.0, 24.0),
            IconKind::Close,
            HitTarget::ClosePin(pin.id),
            true,
        )?;
        p.text(
            &pin.path,
            Rect::new(r.x + 12.0, r.y + 43.0, r.width - 24.0, 25.0),
            FontStyle::Mono(10.5),
            p.palette.tx3,
        )?;
        p.badge(
            Rect::new(
                r.x + 12.0,
                r.y + 75.0,
                p.badge_width(pin.value.value.reg_type())?,
                17.0,
            ),
            pin.value.value.reg_type(),
        )?;
        p.wrapped(
            &pin.value.preview,
            Rect::new(r.x + 12.0, r.y + 104.0, r.width - 24.0, 54.0),
            FontStyle::Mono(12.0),
            p.palette.tx,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        D2dResources, Point, RenderSurface, Size,
        anim::AnimFrame,
        window::{InputEvent, Modifiers, WindowHandler},
    };
    use regis_core::shield::RiskTier;
    use std::time::Duration;

    fn key(view: &mut RegisView, key: u32, control: bool) {
        view.on_event(InputEvent::KeyDown {
            key,
            repeat: false,
            modifiers: Modifiers {
                control,
                ..Modifiers::default()
            },
        });
    }

    fn paint(view: &mut RegisView, surface: &mut RenderSurface, size: Size) -> Result<()> {
        surface.draw(|ctx| {
            view.paint(ctx, size);
            Ok(())
        })
    }

    #[test]
    fn search_keys_follow_groups_open_keys_and_pin_without_navigation() -> Result<()> {
        let resources = D2dResources::new()?;
        let mut surface = RenderSurface::offscreen(&resources, 1180, 640, 96.0)?;
        let size = Size::new(1180.0, 640.0);
        let mut view = RegisView::new(sample::workspace());
        view.activate(HitTarget::Focus(TextFocus::Address));
        view.state.search_results = (0..50)
            .map(|i| SearchResult {
                path: format!(r"HKCU\Software\Result{i}"),
                name: format!("Value{i}"),
                preview: String::new(),
                reg_type: regis_core::RegType::Sz,
            })
            .collect();
        view.state.search_key_results.extend([2, 4, 6]);
        let order = view.state.search_order();
        key(&mut view, b'F' as u32, true);
        assert!(view.state.search_active);
        assert!(view.state.active_modal.is_none());
        key(&mut view, 0x28, false);
        assert_eq!(view.state.search_selected, Some(2));
        key(&mut view, 0x28, false);
        key(&mut view, 0x26, false);
        assert_eq!(view.state.search_selected, Some(2));
        key(&mut view, 13, false);
        assert_eq!(
            view.drain_commands(),
            [UiCommand::Navigate(r"HKCU\Software\Result2".into())]
        );
        assert!(!view.state.search_active);
        key(&mut view, b'F' as u32, true);
        for _ in 0..order.len() + 1 {
            key(&mut view, 0x28, false);
        }
        assert_eq!(view.state.search_selected, order.last().copied());
        paint(&mut view, &mut surface, size)?;
        let selected = HitTarget::SearchResult(*order.last().unwrap());
        assert!(
            view.hit_map()
                .regions()
                .iter()
                .any(|hit| hit.target == selected && hit.rect.height == 44.0)
        );
        key(&mut view, 13, true);
        assert!(!view.state.search_active);
        assert!(view.state.dock_open);
        assert_eq!(view.state.dock_tab, DockTab::Search);
        assert!(view.drain_commands().is_empty());
        key(&mut view, b'F' as u32, true);
        assert!(view.state.search_active);
        key(&mut view, 0x1B, false);
        assert!(!view.state.search_active);
        assert!(view.state.text_focus.is_none());
        Ok(())
    }

    #[test]
    fn confirmation_defaults_to_cancel_and_validates_each_edit() -> Result<()> {
        let resources = D2dResources::new()?;
        let mut surface = RenderSurface::offscreen(&resources, 1180, 640, 96.0)?;
        let size = Size::new(1180.0, 640.0);
        let mut view = RegisView::new(sample::workspace());
        let guard = DangerGuard {
            request_id: 1,
            path: r"HKCU\Software\Example".into(),
            detail: "删除此键？".into(),
            blocked: false,
        };
        for tier in [RiskTier::T0, RiskTier::T1] {
            view.state.show_confirmation(guard.clone(), tier);
            paint(&mut view, &mut surface, size)?;
            assert_eq!(view.state.keyboard_focus, Some(HitTarget::CloseOverlay));
            assert_eq!(
                view.hit_map()
                    .regions()
                    .iter()
                    .filter(|hit| hit.target == HitTarget::CloseOverlay)
                    .count(),
                1
            );
            key(&mut view, 13, false);
            assert!(view.state.active_modal.is_none());
            assert_eq!(view.drain_commands(), [UiCommand::CancelConfirmation(1)]);
        }
        view.state.show_confirmation(guard, RiskTier::T0);
        view.activate(HitTarget::Focus(TextFocus::ConfirmName));
        for c in "Example".chars() {
            view.on_event(InputEvent::Char(c));
            paint(&mut view, &mut surface, size)?;
            let enabled = view
                .hit_map()
                .regions()
                .iter()
                .any(|hit| hit.target == HitTarget::ConfirmDanger);
            assert_eq!(enabled, view.state.confirm_name == "Example");
        }
        key(&mut view, 13, false);
        assert!(view.drain_commands().is_empty());
        assert_eq!(view.state.active_modal, Some(ActiveModal::DangerGuard));
        key(&mut view, 8, false);
        paint(&mut view, &mut surface, size)?;
        assert!(!view.state.can_confirm());
        assert!(
            !view
                .hit_map()
                .regions()
                .iter()
                .any(|hit| hit.target == HitTarget::ConfirmDanger)
        );
        Ok(())
    }

    #[test]
    fn all_overlay_surfaces_isolate_wheel_events() -> Result<()> {
        let resources = D2dResources::new()?;
        let mut surface = RenderSurface::offscreen(&resources, 1440, 900, 96.0)?;
        let size = Size::new(1440.0, 900.0);
        for target in [
            HitTarget::CommandPalette,
            HitTarget::Settings,
            HitTarget::Toolbox,
            HitTarget::CompareSnapshot(1),
            HitTarget::Import,
            HitTarget::History,
            HitTarget::OpenMcpDrawer,
            HitTarget::MoreValue,
        ] {
            let mut view = RegisView::new(sample::workspace());
            view.state.tree_scroll = 30.0;
            view.state.values_scroll = 40.0;
            view.state.inspector_scroll = 50.0;
            view.state.dock_scroll = 60.0;
            view.activate(target);
            paint(&mut view, &mut surface, size)?;
            let panel = view
                .hit_map()
                .regions()
                .iter()
                .rev()
                .find(|hit| hit.target == HitTarget::ScrollBlock)
                .unwrap()
                .rect;
            for position in [Point::new(20.0, 300.0), panel.center()] {
                view.on_event(InputEvent::MouseWheel {
                    position,
                    delta: -1.0,
                    horizontal: false,
                    modifiers: Modifiers::default(),
                });
            }
            assert_eq!(
                (
                    view.state.tree_scroll,
                    view.state.values_scroll,
                    view.state.inspector_scroll,
                    view.state.dock_scroll
                ),
                (30.0, 40.0, 50.0, 60.0)
            );
        }
        Ok(())
    }

    #[test]
    fn context_menu_entry_moves_with_its_presence_animation() -> Result<()> {
        let resources = D2dResources::new()?;
        let mut surface = RenderSurface::offscreen(&resources, 1440, 900, 96.0)?;
        let size = Size::new(1440.0, 900.0);
        let mut view = RegisView::new(sample::workspace());
        view.activate(HitTarget::MoreValue);
        let frame = |ms| AnimFrame {
            elapsed: Duration::from_millis(ms),
            delta: Duration::ZERO,
            animations_enabled: true,
        };
        let mut positions = Vec::new();
        for ms in [0, 125, 250] {
            view.on_frame(frame(ms));
            paint(&mut view, &mut surface, size)?;
            positions.push(
                view.hit_map()
                    .regions()
                    .iter()
                    .find(|hit| hit.target == HitTarget::Context(ContextAction::CopyName))
                    .unwrap()
                    .rect
                    .y,
            );
        }
        assert!(positions[0] > positions[1] && positions[1] > positions[2]);
        assert_eq!(positions[0] - positions[2], 8.0);
        assert_eq!(view.state.motion.menu.opacity(), 1.0);
        Ok(())
    }

    #[test]
    #[ignore = "manual visual review; outputs stay inside regis-d2d"]
    fn overlay_review_screenshots() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".validation/review");
        std::fs::create_dir_all(&dir)?;
        let resources = D2dResources::new()?;
        for variant in [
            "search-idle",
            "search-loading",
            "t0",
            "t1",
            "menu",
            "history",
            "settings",
            "toolbox",
            "snapshot",
            "import",
        ] {
            let mut state = sample::workspace();
            match variant {
                "search-idle" | "search-loading" => {
                    state.activate(HitTarget::Search);
                    state.search_state = if variant == "search-loading" {
                        LoadState::Loading
                    } else {
                        LoadState::Idle
                    };
                    state.search_selected = Some(0);
                }
                "t0" | "t1" => {
                    state.show_confirmation(
                        DangerGuard {
                            request_id: 1,
                            path: r"HKCU\Software\Example".into(),
                            detail: "请核对完整路径与下面的变更。".into(),
                            blocked: false,
                        },
                        if variant == "t0" {
                            RiskTier::T0
                        } else {
                            RiskTier::T1
                        },
                    );
                    state.confirm_name = "Example".into();
                    state.confirmation_changes = vec![PreviewChange {
                        target: None,
                        path: r"HKCU\Software\Example".into(),
                        name: "Value".into(),
                        before: Some("1".into()),
                        after: Some("0".into()),
                        tier: RiskTier::T1,
                    }];
                }
                "menu" => {
                    state.activate(HitTarget::MoreValue);
                }
                "history" => state.open_drawer(ActiveDrawer::History),
                "settings" => state.open_modal(ActiveModal::Settings),
                "toolbox" => {
                    state.open_modal(ActiveModal::Toolbox(ToolboxTab::Recipes));
                    state.keyboard_focus = Some(HitTarget::ToolboxTab(ToolboxTab::Recipes));
                }
                "snapshot" => state.open_modal(ActiveModal::SnapshotDiff),
                "import" => state.open_modal(ActiveModal::Import),
                _ => unreachable!(),
            }
            let mut surface = RenderSurface::offscreen(&resources, 1440, 900, 96.0)?;
            let mut view = RegisView::new(state);
            paint(&mut view, &mut surface, Size::new(1440.0, 900.0))?;
            surface.save_png(dir.join(format!("{variant}.png")))?;
        }
        println!("{}", dir.display());
        Ok(())
    }
}
