use super::*;
use crate::anim::{AnimFrame, FrameRequest};
use regis_core::shield::{RiskAssessment, RiskTier};
use std::time::Duration;

fn frame(ms: u64, enabled: bool) -> AnimFrame {
    AnimFrame {
        elapsed: Duration::from_millis(ms),
        delta: Duration::ZERO,
        animations_enabled: enabled,
    }
}

fn risk(state: &mut UiState, tier: RiskTier) {
    state.key_risk = Some(RiskAssessment {
        tier,
        rules: Vec::new(),
    });
}

#[test]
fn t1_cancel_does_not_suppress_future_confirmation() {
    let mut state = sample::workspace();
    risk(&mut state, RiskTier::T1);
    state.activate(HitTarget::DeleteValue);
    assert_eq!(state.keyboard_focus, Some(HitTarget::CloseOverlay));
    assert_eq!(state.confirmation_changes.len(), 1);
    state.activate(HitTarget::SkipT1);
    state.activate(HitTarget::CloseOverlay);
    assert!(!state.skip_t1);
    assert!(state.activate(HitTarget::DeleteValue).is_empty());
    state.activate(HitTarget::SkipT1);
    assert!(
        matches!(state.activate(HitTarget::ConfirmDanger).as_slice(),
        [UiCommand::Confirmed { choice, .. }] if choice.suppress_t1)
    );
    assert!(state.skip_t1);
    let mut edit = sample::workspace();
    risk(&mut edit, RiskTier::T1);
    edit.activate(HitTarget::ToggleBit(0));
    assert!(matches!(
        edit.activate(HitTarget::ApplyEdit).as_slice(),
        [UiCommand::ApplyValueEdit { .. }]
    ));
    assert!(edit.inspector_draft.as_ref().unwrap().submitting);
    assert!(edit.active_modal.is_none());
}

#[test]
fn t0_requires_exact_name_and_never_inherits_t1_suppression() {
    let mut state = sample::workspace();
    risk(&mut state, RiskTier::T0);
    state.skip_t1 = true;
    state.activate(HitTarget::DeleteValue);
    state.confirm_name = "advanced".into();
    assert!(!state.can_confirm());
    state.confirm_name = "Advanced".into();
    state.activate(HitTarget::ConfirmBackup);
    assert!(
        matches!(state.activate(HitTarget::ConfirmDanger).as_slice(),
        [UiCommand::Confirmed { command, choice }] if matches!(command.as_ref(), UiCommand::DeleteValue { .. })
            && choice.typed_name.as_deref() == Some("Advanced") && !choice.backup_hive && !choice.suppress_t1)
    );
    assert!(!state.inspector_draft.as_ref().unwrap().submitting);
}

#[test]
fn drafts_survive_switches_and_external_changes_are_marked() {
    let mut state = sample::workspace();
    state.activate(HitTarget::ToggleBit(31));
    let draft = state.inspector_draft.clone();
    state.select_value(0);
    state.current_values[4] =
        ValueState::new(RegValue::new("FeatureFlags", RegValueData::Dword(2)));
    state.select_value(4);
    assert_eq!(state.inspector_draft, draft);
    assert!(state.conflicts.contains("FeatureFlags"));
}

#[test]
fn dismissing_hkcr_notice_does_not_discard_the_write_destination() {
    let mut state = sample::workspace();
    state.hkcr_target = Some(r"HKCU\Software\Classes".into());
    state.activate(HitTarget::DismissInfo);
    assert!(state.hkcr_target.is_some());
    assert!(!state.has_info_bar());
    state.hkcr_target = Some(r"HKLM\Software\Classes".into());
    assert!(state.has_info_bar());
}

#[test]
fn approvals_require_review_and_one_second_but_rejection_is_immediate() {
    let mut state = sample::workspace();
    state.activate(HitTarget::VerifyApproval(1));
    assert!(state.activate(HitTarget::Approve(1)).is_empty());
    state.approval_presented.insert(1, Duration::from_secs(2));
    state.motion.frame = frame(2999, false);
    assert!(state.activate(HitTarget::Approve(1)).is_empty());
    state.motion.frame = frame(3000, false);
    state.read_only_lock = true;
    assert!(state.activate(HitTarget::Approve(1)).is_empty());
    state.read_only_lock = false;
    assert_eq!(
        state.activate(HitTarget::Approve(1)),
        [UiCommand::ApproveMcp(1)]
    );
    assert!(state.activate(HitTarget::Approve(1)).is_empty());
    let mut state = sample::workspace();
    assert_eq!(
        state.activate(HitTarget::Reject(1)),
        [UiCommand::RejectMcp(1)]
    );
}

#[test]
fn pressed_feedback_is_visible_on_the_first_frame() {
    let mut motion = motion::UiMotion::default();
    motion.pressed = Some(HitTarget::Settings);
    motion.advance(
        frame(0, true),
        Some(&HitTarget::Settings),
        InspectorPivot::Data,
        false,
        false,
    );
    assert_eq!(motion.interaction(&HitTarget::Settings, true), 2.0);
    assert_eq!(motion.interaction(&HitTarget::Theme, false), 0.0);
}

#[test]
fn motion_retargets_without_jumps_and_stops_when_focus_leaves() {
    let mut motion = motion::UiMotion::default();
    motion.advance(
        frame(0, true),
        Some(&HitTarget::Settings),
        InspectorPivot::Permissions,
        true,
        true,
    );
    motion.sync_focus(Some(TextFocus::Search));
    motion.advance(
        frame(90, true),
        Some(&HitTarget::Settings),
        InspectorPivot::Permissions,
        true,
        true,
    );
    assert!(motion.interaction(&HitTarget::Settings, true) > 0.0);
    assert!((0.0..1.0).contains(&motion.pivot.value()));
    assert_ne!(motion.request(), FrameRequest::IDLE);
    motion.advance(
        frame(500, false),
        None,
        InspectorPivot::History,
        false,
        false,
    );
    motion.sync_focus(None);
    assert_eq!(motion.pivot.value(), 2.0);
    assert_eq!(motion.request(), FrameRequest::IDLE);
}

#[cfg(windows)]
mod native {
    use super::*;
    use crate::window::{InputEvent, Modifiers, WindowHandler};
    use crate::{
        D2dResources, HitMap, Point, RenderSurface, Size,
        theme::{ThemeMode, ThemePalette},
    };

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

    #[test]
    fn search_toggle_restores_focus_and_uses_grouped_result_order() {
        let mut view = RegisView::new(sample::workspace());
        key(&mut view, 0x46, true);
        assert!(view.state.search_active);
        assert!(view.state.active_modal.is_none());
        view.state.search_key_results.insert(2);
        key(&mut view, 0x28, false);
        assert_eq!(view.state.search_selected, Some(2));
        key(&mut view, 0x28, false);
        assert_eq!(view.state.search_selected, Some(0));
        key(&mut view, 0x1B, false);
        assert!(!view.state.search_active);
        assert!(view.state.text_focus.is_none());
    }

    #[test]
    fn proposal_payload_changes_reset_consent_but_submission_updates_do_not() {
        let mut view = RegisView::new(sample::workspace());
        view.state.approval_verified.insert(1);
        view.state.approval_presented.insert(1, Duration::ZERO);
        view.update_state(|s| s.pending_approvals[0].submitting = true);
        assert!(view.state.approval_verified.contains(&1));
        view.update_state(|s| s.pending_approvals[0].after = Some("different".into()));
        assert!(!view.state.approval_verified.contains(&1));
        assert!(!view.state.approval_presented.contains_key(&1));
        assert!(view.state.keyboard_focus.is_none());
        view.update_state(|s| s.pending_approvals.clear());
        key(&mut view, 13, false);
        assert!(view.drain_commands().is_empty());
    }

    #[test]
    fn approval_arrival_does_not_redirect_typing_or_replace_an_open_page() {
        for tab in [McpTab::Config, McpTab::Security, McpTab::Conversation] {
            let mut view = RegisView::new(sample::workspace());
            let proposal = view.state.pending_approvals.remove(0);
            view.state.right_open = tab != McpTab::Conversation;
            view.state.right_mode = RightMode::Mcp;
            view.state.mcp_tab = tab;
            view.state.approvals_scroll = 840.0;
            view.state.keyboard_focus = None;
            view.state.text_focus = None;
            view.update_state(|s| s.pending_approvals.push(proposal));
            assert_eq!(view.state.right_open, tab != McpTab::Conversation);
            assert_eq!(view.state.mcp_tab, tab);
            assert_eq!(view.state.approvals_scroll, 840.0);
            assert!(view.state.keyboard_focus.is_none());
            view.state.selected_value = None;
            key(&mut view, 32, false);
            key(&mut view, 13, false);
            assert!(view.drain_commands().is_empty());
            assert!(!view.state.pending_approvals[0].submitting);
        }

        let mut view = RegisView::new(sample::workspace());
        key(&mut view, 0x46, true);
        let focus = view.state.keyboard_focus.clone();
        let pane = (view.state.right_open, view.state.right_mode);
        view.update_state(|s| {
            s.approval_reasons.insert(1, "updated".into());
        });
        assert_eq!(view.state.text_focus, Some(TextFocus::Search));
        assert_eq!(view.state.keyboard_focus, focus);
        assert_eq!((view.state.right_open, view.state.right_mode), pane);
        key(&mut view, 32, false);
        key(&mut view, 13, false);
        assert!(!view.state.pending_approvals[0].submitting);
    }

    #[test]
    fn approval_requires_visible_current_target_and_deliberate_focus() -> crate::Result<()> {
        let resources = D2dResources::new()?;
        let mut surface = RenderSurface::offscreen(&resources, 1440, 900, 96.0)?;
        let mut view = RegisView::new(sample::workspace());
        view.state.right_open = false;
        view.state.mcp_tab = McpTab::Config;
        view.state.approvals_scroll = 840.0;
        view.activate(HitTarget::OpenMcp);
        assert_eq!(view.state.mcp_tab, McpTab::Conversation);
        assert_eq!(view.state.approvals_scroll, 0.0);
        assert_eq!(
            view.state.keyboard_focus,
            Some(HitTarget::McpTab(McpTab::Conversation))
        );
        view.on_frame(frame(0, false));
        let paint = |view: &mut RegisView, surface: &mut RenderSurface| {
            surface.draw(|ctx| {
                view.paint(ctx, Size::new(1440.0, 900.0));
                Ok(())
            })
        };
        paint(&mut view, &mut surface)?;
        view.state.keyboard_focus = Some(HitTarget::Reject(1));
        view.state.return_focus = Some(HitTarget::Approve(1));
        view.update_state(|s| s.pending_approvals[0].after = Some("revised".into()));
        assert!(view.state.keyboard_focus.is_none());
        assert!(view.state.return_focus.is_none());
        view.activate(HitTarget::Reject(1)); // stale hit before repaint
        paint(&mut view, &mut surface)?;
        view.state.mcp_tab = McpTab::Security;
        view.state.keyboard_focus = Some(HitTarget::Reject(1));
        key(&mut view, 13, false);
        assert!(view.drain_commands().is_empty());
        view.activate(HitTarget::McpTab(McpTab::Conversation));
        paint(&mut view, &mut surface)?;
        view.state.keyboard_focus = Some(HitTarget::Reject(1));
        key(&mut view, 32, false);
        key(&mut view, 13, false);
        assert_eq!(view.drain_commands(), [UiCommand::RejectMcp(1)]);
        Ok(())
    }

    #[test]
    fn safe_default_enter_and_focus_trap_do_not_dispatch_a_write() -> crate::Result<()> {
        let resources = D2dResources::new()?;
        let mut surface = RenderSurface::offscreen(&resources, 1440, 900, 96.0)?;
        let mut view = RegisView::new(sample::workspace());
        risk(&mut view.state, RiskTier::T1);
        view.activate(HitTarget::DeleteValue);
        surface.draw(|ctx| {
            view.paint(ctx, Size::new(1440.0, 900.0));
            Ok(())
        })?;
        key(&mut view, 13, false);
        assert!(view.state.active_modal.is_none());
        assert!(view.drain_commands().is_empty());
        view.activate(HitTarget::DeleteValue);
        surface.draw(|ctx| {
            view.paint(ctx, Size::new(1440.0, 900.0));
            Ok(())
        })?;
        for _ in 0..12 {
            key(&mut view, 9, false);
            assert!(matches!(
                view.state.keyboard_focus,
                Some(HitTarget::SkipT1 | HitTarget::ConfirmDanger | HitTarget::CloseOverlay)
            ));
        }
        Ok(())
    }

    #[test]
    fn mcp_countdown_only_starts_for_cards_that_were_painted() -> crate::Result<()> {
        let resources = D2dResources::new()?;
        let mut surface = RenderSurface::offscreen(&resources, 1440, 760, 96.0)?;
        let mut view = RegisView::new(sample::workspace());
        view.state.right_mode = RightMode::Mcp;
        let mut second = view.state.pending_approvals[0].clone();
        second.id = 2;
        view.state.pending_approvals.push(second);
        view.on_frame(frame(0, false));
        surface.draw(|ctx| {
            view.paint(ctx, Size::new(1440.0, 760.0));
            Ok(())
        })?;
        assert!(view.state.approval_presented.contains_key(&1));
        assert!(!view.state.approval_presented.contains_key(&2));
        assert!(!view.hit_map().regions().iter().any(|h| matches!(
            h.target,
            HitTarget::SendMcp | HitTarget::Focus(TextFocus::Mcp)
        )));
        // A focus left on the clipped second card must not trigger its action.
        view.state.keyboard_focus = Some(HitTarget::Reject(2));
        key(&mut view, 32, false);
        assert!(view.drain_commands().is_empty());
        assert!(!view.state.pending_approvals[1].submitting);
        Ok(())
    }

    #[test]
    fn opacity_layers_and_clips_unwind_after_render_errors() -> crate::Result<()> {
        let resources = D2dResources::new()?;
        let mut surface = RenderSurface::offscreen(&resources, 32, 32, 96.0)?;
        let error = surface.draw(|ctx| {
            ctx.push_opacity(crate::Rect::new(0.0, 0.0, 32.0, 32.0), 0.5);
            ctx.push_clip(crate::Rect::new(0.0, 0.0, 16.0, 16.0));
            Err(crate::D2dError::InteriorNul)
        });
        assert!(matches!(error, Err(crate::D2dError::InteriorNul)));
        surface.draw(|ctx| {
            ctx.clear(ThemePalette::LIGHT.base);
            Ok(())
        })
    }

    #[test]
    fn custom_chrome_keeps_buttons_client_owned_and_exposes_resize_edges() {
        use windows::Win32::UI::WindowsAndMessaging::*;
        let size = Size::new(1440.0, 900.0);
        assert_eq!(
            crate::window::chrome_hit_test(Point::new(1360.0, 20.0), size, false),
            HTCLIENT
        );
        assert_eq!(
            crate::window::chrome_hit_test(Point::new(3.0, 3.0), size, false),
            HTTOPLEFT
        );
        assert_eq!(
            crate::window::chrome_hit_test(Point::new(30.0, 20.0), size, true),
            HTCAPTION
        );
        assert_eq!(
            crate::window::chrome_hit_test(Point::new(200.0, 20.0), size, true),
            HTCLIENT
        );
    }

    #[test]
    fn phase2b_screenshots() -> Result<(), Box<dyn std::error::Error>> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".validation/phase2b");
        std::fs::create_dir_all(&dir)?;
        let resources = D2dResources::new()?;
        for variant in [
            "light",
            "dark",
            "search",
            "t0",
            "t1",
            "mcp",
            "high-contrast",
            "binary",
            "settings",
            "snapshot",
            "import",
            "menu",
            "empty",
            "denied",
            "minimum",
        ] {
            let (width, height) = if variant == "minimum" {
                (1180, 640)
            } else if variant == "mcp" {
                (1440, 1000)
            } else {
                (1440, 900)
            };
            let mut surface = RenderSurface::offscreen(&resources, width, height, 96.0)?;
            let mut state = sample::workspace();
            state.dock_open = false;
            state.select_value(7);
            state.inspector_draft.as_mut().unwrap().edit(
                InspectorField::Text,
                r#""%SystemRoot%\explorer.exe" /factory"#.into(),
            );
            state
                .inspector_draft
                .as_mut()
                .unwrap()
                .update_environment(&state.environment);
            state
                .targets
                .insert("ShellPath".into(), TargetStatus::Exists);
            state
                .targets
                .insert("ContextMenu".into(), TargetStatus::Missing);
            state.memory_bytes = Some(34 * 1024 * 1024);
            state.approval_reasons.insert(
                1,
                "显示文件扩展名，便于识别文件类型。此理由由客户端提供。".into(),
            );
            match variant {
                "dark" => {
                    state.theme_mode = ThemeMode::Dark;
                    state.palette = ThemePalette::DARK;
                }
                "high-contrast" => {
                    state.theme_mode = ThemeMode::HighContrast;
                    state.palette = ThemePalette::high_contrast();
                }
                "search" => {
                    state.activate(HitTarget::Search);
                    state.search.query = "Hide".into();
                    state.search_selected = Some(0);
                    state.search_key_results.insert(2);
                }
                "t0" => {
                    state.show_confirmation(
                        DangerGuard {
                            request_id: 1,
                            path:
                                r"HKEY_LOCAL_MACHINE\SYSTEM\CurrentControlSet\Services\DemoService"
                                    .into(),
                            detail: "删除该子树及其值？请先核对预演结果。".into(),
                            blocked: false,
                        },
                        RiskTier::T0,
                    );
                    state.confirmation_losses = vec![
                        "未能读取的子键和数据".into(),
                        "备份范围以宿主返回的预演结果为准".into(),
                    ];
                }
                "t1" => {
                    risk(&mut state, RiskTier::T1);
                    state.activate(HitTarget::DeleteValue);
                }
                "mcp" => {
                    state.right_mode = RightMode::Mcp;
                    state.keyboard_focus = Some(HitTarget::Reject(1));
                    state.audit_logs = vec![
                        LogEntry {
                            target: None,
                            id: 2,
                            time: "10:15:02".into(),
                            source: "MCP client".into(),
                            operation: "set_value".into(),
                            path: r"HKLM\SYSTEM\CurrentControlSet\Services".into(),
                            detail: "T0：AI 写入被核心拒绝。".into(),
                            status: "blocked".into(),
                        },
                        LogEntry {
                            target: None,
                            id: 3,
                            time: "10:15:03".into(),
                            source: "MCP client".into(),
                            operation: "get_value".into(),
                            path: r"HKCU\Software\Example".into(),
                            detail: "敏感内容未返回，仅保留操作和状态。".into(),
                            status: "redacted".into(),
                        },
                    ];
                }
                "binary" => {
                    state.select_value(10);
                    state.byte_cursor = Some(2);
                }
                "settings" => state.open_modal(ActiveModal::Settings),
                "snapshot" | "import" => {
                    let change = PreviewChange {
                        target: None,
                        path: state.path().into(),
                        name: "HideFileExt".into(),
                        before: Some("1".into()),
                        after: Some("0".into()),
                        tier: RiskTier::T1,
                    };
                    if variant == "snapshot" {
                        state.open_modal(ActiveModal::SnapshotDiff);
                        state.snapshot_diff = vec![change];
                        state.snapshot_diff_state = LoadState::Ready;
                    } else {
                        state.open_modal(ActiveModal::Import);
                        state.import_preview = vec![change];
                        state.import_state = LoadState::Ready;
                    }
                }
                "menu" => {
                    state.activate(HitTarget::MoreValue);
                }
                "empty" => {
                    state.current_values.clear();
                    state.selected_value = None;
                    state.inspector_draft = None;
                }
                "denied" => {
                    state.values_state = LoadState::Error(
                        "拒绝访问：当前令牌无读取权限。请检查权限或切换令牌。".into(),
                    );
                    state.selected_value = None;
                    state.inspector_draft = None;
                }
                _ => {}
            }
            let mut view = RegisView::new(state);
            view.render_mode_changed(surface.mode());
            let size = Size::new(width as f32, height as f32);
            surface.draw(|ctx| {
                view.paint(ctx, size);
                Ok(())
            })?;
            surface.save_png(dir.join(format!("{variant}.png")))?;
            let mut hits = HitMap::new();
            surface.draw(|ctx| render(ctx, size, &view.state, &mut hits))?;
            assert!(hits.regions().iter().all(|h| h.rect.x >= 0.0
                && h.rect.y >= 0.0
                && h.rect.right() <= width as f32
                && h.rect.bottom() <= height as f32));
        }
        Ok(())
    }
}
