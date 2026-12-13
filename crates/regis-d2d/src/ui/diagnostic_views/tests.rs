use super::*;
use crate::{
    D2dResources, RenderSurface, Size,
    anim::{AnimFrame, FrameRequest},
    window::WindowHandler,
};
use std::time::Duration;

fn frame(ms: u64, animations_enabled: bool) -> AnimFrame {
    AnimFrame {
        elapsed: Duration::from_millis(ms),
        delta: Duration::ZERO,
        animations_enabled,
    }
}

#[test]
fn diagnostic_states_use_compact_heights_and_stop_timers() -> Result<()> {
    let resources = D2dResources::new()?;
    let mut surface = RenderSurface::offscreen(&resources, 960, 600, 96.0)?;
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../artifacts/user-fixes-screenshots");
    std::fs::create_dir_all(&directory).unwrap();
    for (name, action, mode, retry) in [
        (
            "linter",
            HitTarget::RunLinter,
            DiagnosticView::Linter,
            HitTarget::RunLinter,
        ),
        (
            "bloat",
            HitTarget::RunBloat,
            DiagnosticView::Bloat,
            HitTarget::RunBloat,
        ),
        (
            "snapshot",
            HitTarget::Snapshot,
            DiagnosticView::Snapshots,
            HitTarget::TakeSnapshot,
        ),
    ] {
        let mut view = RegisView::new(UiState {
            values_state: LoadState::Ready,
            right_open: false,
            ..UiState::default()
        });
        view.activate(action);
        assert_eq!(view.drain_commands().len(), 1);
        view.on_frame(frame(0, true));
        view.on_frame(frame(1000, true));
        assert_eq!(mode.height(&view.state), 300.0);
        assert_ne!(view.frame_request(frame(1000, true)), FrameRequest::IDLE);
        surface.draw(|ctx| {
            view.paint(ctx, Size::new(960.0, 600.0));
            Ok(())
        })?;
        fn modal_regions(v: &RegisView) -> &[crate::HitRegion<HitTarget>] {
            let regions = v.hit_map().regions();
            let start = regions
                .iter()
                .rposition(|h| h.target == HitTarget::ScrollBlock)
                .map_or(0, |i| i + 1);
            &regions[start..]
        }
        assert!(
            modal_regions(&view)
                .iter()
                .any(|h| h.target == HitTarget::CancelTool(mode.kind()))
        );
        assert!(!modal_regions(&view).iter().any(|h| h.target == retry));
        surface.save_png(directory.join(format!("{name}-loading-960.png")))?;

        let slot = view.state.diagnostic_slot_mut(mode.kind());
        slot.state = LoadState::Ready;
        slot.progress = 42;
        view.on_frame(frame(1100, true));
        assert_eq!(view.frame_request(frame(1100, true)), FrameRequest::IDLE);
        assert_eq!(mode.height(&view.state), 280.0);
        if mode == DiagnosticView::Snapshots {
            view.state.snapshots.push(SnapshotItem {
                id: 1,
                title: "HKCU\\Environment".into(),
                detail: "已捕获基线".into(),
            });
        }
        surface.draw(|ctx| {
            view.paint(ctx, Size::new(960.0, 600.0));
            Ok(())
        })?;
        assert!(
            !modal_regions(&view)
                .iter()
                .any(|h| matches!(h.target, HitTarget::CancelTool(_)))
        );
        assert!(modal_regions(&view).iter().any(|h| h.target == retry));
        surface.save_png(directory.join(format!("{name}-complete-960.png")))?;

        view.state.diagnostic_slot_mut(mode.kind()).results = (0..30)
            .map(|i| ToolResult {
                target: None,
                path: format!("HKCU\\Environment\\Key{i}"),
                title: "失效引用".into(),
                detail: "引用的本地文件不存在".into(),
                bytes: i * 1024,
            })
            .collect();
        if mode != DiagnosticView::Snapshots {
            assert_eq!(mode.height(&view.state), 580.0);
            surface.draw(|ctx| {
                view.paint(ctx, Size::new(960.0, 600.0));
                Ok(())
            })?;
            assert!(
                view.hit_map()
                    .regions()
                    .iter()
                    .any(|h| matches!(h.target, HitTarget::ToolJump(0)))
            );
            assert!(
                !view
                    .hit_map()
                    .regions()
                    .iter()
                    .any(|h| matches!(h.target, HitTarget::ToolJump(29)))
            );
            surface.save_png(directory.join(format!("{name}-results-960.png")))?;
        }
        view.state.diagnostic_slot_mut(mode.kind()).state = LoadState::Loading;
        view.on_frame(frame(1200, false));
        assert_eq!(view.frame_request(frame(1200, false)), FrameRequest::IDLE);
        view.state.diagnostic_slot_mut(mode.kind()).cancel();
        view.on_frame(frame(1300, true));
        assert_eq!(mode.height(&view.state), 280.0);
        assert_eq!(view.frame_request(frame(1300, true)), FrameRequest::IDLE);
    }
    Ok(())
}

#[test]
fn snapshot_reopen_uses_existing_baseline_and_diff_height_tracks_results() {
    let mut state = UiState {
        snapshots: vec![SnapshotItem {
            id: 1,
            title: "HKCU".into(),
            detail: "基线".into(),
        }],
        ..UiState::default()
    };
    assert!(state.activate(HitTarget::Snapshot).is_empty());
    assert_eq!(
        state.activate(HitTarget::CompareSnapshot(1)),
        [UiCommand::CompareSnapshot(1)]
    );
    assert!(state.activate(HitTarget::CompareSnapshot(1)).is_empty());
    assert_eq!(DiagnosticView::Differences.height(&state), 300.0);
    state.snapshot_slot.state = LoadState::Ready;
    state.snapshot_diff_state = LoadState::Ready;
    assert_eq!(DiagnosticView::Differences.height(&state), 280.0);
    state.snapshot_diff.push(PreviewChange {
        target: None,
        path: "HKCU".into(),
        name: "Number".into(),
        before: Some("1".into()),
        after: Some("2".into()),
        tier: regis_core::shield::RiskTier::T2,
    });
    assert_eq!(DiagnosticView::Differences.height(&state), 342.0);
}

#[test]
fn closing_diagnostic_modal_mid_scan_preserves_cursor_clicks_and_reopens_live() -> Result<()> {
    use crate::window::{CursorKind, InputEvent, Modifiers, MouseButton};

    let resources = D2dResources::new()?;
    let mut surface = RenderSurface::offscreen(&resources, 1280, 720, 96.0)?;
    let size = Size::new(1280.0, 720.0);

    for (target, kind, expected_cmd) in [
        (
            HitTarget::RunLinter,
            DiagnosticKind::Linter,
            UiCommand::RunLinter,
        ),
        (
            HitTarget::RunBloat,
            DiagnosticKind::Bloat,
            UiCommand::RunBloat,
        ),
        (
            HitTarget::Snapshot,
            DiagnosticKind::Snapshot,
            UiCommand::TakeSnapshot,
        ),
    ] {
        let mut view = RegisView::new(sample::workspace());
        view.state.snapshots.clear();
        surface.draw(|ctx| {
            view.paint(ctx, size);
            Ok(())
        })?;

        // 1. Start the diagnostic scan.
        view.activate(target.clone());
        assert_eq!(view.drain_commands(), [expected_cmd]);
        assert_eq!(view.state.active_modal, Some(kind.modal()));
        assert_eq!(view.state.diagnostic_slot(kind).state, LoadState::Loading);
        assert_eq!(view.state.diagnostic_slot(kind).active_kind, kind);

        // 2. Close modal mid-scan via Esc — must NOT cancel the background task.
        view.on_event(InputEvent::KeyDown {
            key: 0x1B,
            repeat: false,
            modifiers: Modifiers::default(),
        });
        assert_eq!(view.state.active_modal, None);
        assert_eq!(view.state.diagnostic_slot(kind).state, LoadState::Loading);
        assert!(!view.state.diagnostic_slot(kind).cancelled);
        assert!(view.drain_commands().is_empty());
        assert_eq!(view.state.background_running_diagnostics(), vec![kind]);

        // Paint main page with background scan running -> status bar pill must appear.
        surface.draw(|ctx| {
            view.paint(ctx, size);
            Ok(())
        })?;
        assert!(
            view.hit_map()
                .regions()
                .iter()
                .any(|h| h.target == HitTarget::ResumeDiagnostic(kind))
        );

        // 3. Hover over a main-page button (Theme) and receive background progress ticks.
        let theme_pos = view
            .hit_map()
            .regions()
            .iter()
            .find(|h| h.target == HitTarget::Theme)
            .expect("theme button")
            .rect
            .center();
        view.on_event(InputEvent::MouseMove {
            position: theme_pos,
            modifiers: Modifiers::default(),
        });
        assert_eq!(view.state.hovered, Some(HitTarget::Theme));
        assert_eq!(view.cursor(), CursorKind::Hand);

        // Background progress updates must NOT reopen modal, reset hover/cursor, or clear hits.
        assert!(view.update_state_if(|state| {
            let slot = state.diagnostic_slot_mut(kind);
            slot.progress = 123;
            slot.path = r"HKCU\Software\Active".into();
            true
        }));
        assert_eq!(view.state.active_modal, None);
        assert_eq!(view.state.hovered, Some(HitTarget::Theme));
        assert_eq!(view.cursor(), CursorKind::Hand);
        assert!(!view.hit_map().regions().is_empty());

        // 4. Press button, receive another progress tick mid-click, then release -> click succeeds!
        let theme_before = view.state.theme_mode;
        view.on_event(InputEvent::MouseDown {
            position: theme_pos,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
        });
        assert_eq!(view.state.motion.pressed, Some(HitTarget::Theme));
        assert!(view.update_state_if(|state| {
            state.diagnostic_slot_mut(kind).progress = 456;
            true
        }));
        assert_eq!(view.state.motion.pressed, Some(HitTarget::Theme));
        view.on_event(InputEvent::MouseUp {
            position: theme_pos,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
        });
        assert_ne!(view.state.theme_mode, theme_before);

        // 5. Reopen modal via status bar pill while still scanning -> shows live progress, no restart.
        let pill_pos = view
            .hit_map()
            .regions()
            .iter()
            .find(|h| h.target == HitTarget::ResumeDiagnostic(kind))
            .expect("status bar diagnostic pill")
            .rect
            .center();
        view.on_event(InputEvent::MouseDown {
            position: pill_pos,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
        });
        view.on_event(InputEvent::MouseUp {
            position: pill_pos,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
        });
        assert_eq!(view.state.active_modal, Some(kind.modal()));
        assert_eq!(view.state.diagnostic_slot(kind).progress, 456);
        assert!(view.drain_commands().is_empty());

        // 6. Close modal again, reopen via navbar button while still scanning -> still no restart.
        view.activate(HitTarget::CloseOverlay);
        assert_eq!(view.state.active_modal, None);
        view.activate(target.clone());
        assert_eq!(view.state.active_modal, Some(kind.modal()));
        assert_eq!(view.state.diagnostic_slot(kind).progress, 456);
        assert!(view.drain_commands().is_empty());

        // 7. Close modal, finish scan in background, reopen via navbar -> shows completed results immediately without restarting.
        view.activate(HitTarget::CloseOverlay);
        assert!(view.update_state_if(|state| {
            let slot = state.diagnostic_slot_mut(kind);
            slot.state = LoadState::Ready;
            slot.progress = 999;
            if kind == DiagnosticKind::Snapshot {
                state.snapshots.push(SnapshotItem {
                    id: 1,
                    title: r"HKCU\Software".into(),
                    detail: "done".into(),
                });
            } else {
                slot.results.push(ToolResult {
                    target: None,
                    path: r"HKCU\Software\Done".into(),
                    title: "OK".into(),
                    detail: "finished".into(),
                    bytes: 64,
                });
            }
            true
        }));
        assert_eq!(view.state.active_modal, None);
        assert!(view.state.background_running_diagnostics().is_empty());
        view.activate(target.clone());
        assert_eq!(view.state.active_modal, Some(kind.modal()));
        assert_eq!(view.state.diagnostic_slot(kind).state, LoadState::Ready);
        assert_eq!(view.state.diagnostic_slot(kind).progress, 999);
        assert!(view.drain_commands().is_empty());

        // 8. Clicking rerun inside the open modal starts a fresh scan.
        if kind != DiagnosticKind::Snapshot {
            view.activate(target);
            assert_eq!(view.state.diagnostic_slot(kind).state, LoadState::Loading);
            assert_eq!(view.drain_commands().len(), 1);
        }
    }
    Ok(())
}

#[test]
fn diagnostic_tools_are_independent_in_navbar_and_status_bar() -> Result<()> {
    let resources = D2dResources::new()?;
    let mut surface = RenderSurface::offscreen(&resources, 1280, 720, 96.0)?;
    let size = Size::new(1280.0, 720.0);
    let mut view = RegisView::new(sample::workspace());
    view.state.snapshots.clear();

    // 1. Start Linter and close its modal so it runs in the background.
    view.activate(HitTarget::RunLinter);
    assert_eq!(view.drain_commands(), [UiCommand::RunLinter]);
    assert!(view.state.linter_slot.is_busy());
    view.activate(HitTarget::CloseOverlay);

    // Paint main view -> Bloat and Snapshot navbar buttons MUST remain enabled & clickable!
    surface.draw(|ctx| {
        view.paint(ctx, size);
        Ok(())
    })?;
    let regions = view.hit_map().regions();
    assert!(regions.iter().any(|h| h.target == HitTarget::RunLinter));
    assert!(regions.iter().any(|h| h.target == HitTarget::RunBloat));
    assert!(regions.iter().any(|h| h.target == HitTarget::Snapshot));
    assert!(
        !regions
            .iter()
            .any(|h| matches!(&h.target, HitTarget::Disabled(inner) if matches!(
                inner.as_ref(),
                HitTarget::RunLinter | HitTarget::RunBloat | HitTarget::Snapshot
            )))
    );

    // 2. Start Bloat and Snapshot while Linter is still busy.
    view.activate(HitTarget::RunBloat);
    assert_eq!(view.drain_commands(), [UiCommand::RunBloat]);
    assert!(view.state.linter_slot.is_busy());
    assert!(view.state.bloat_slot.is_busy());
    view.activate(HitTarget::CloseOverlay);

    view.activate(HitTarget::Snapshot);
    assert_eq!(view.drain_commands(), [UiCommand::TakeSnapshot]);
    assert!(view.state.linter_slot.is_busy());
    assert!(view.state.bloat_slot.is_busy());
    assert!(view.state.snapshot_slot.is_busy());
    view.activate(HitTarget::CloseOverlay);

    // 3. Status bar shows 3 independent clickable pills for all 3 running tools.
    assert_eq!(
        view.state.background_running_diagnostics(),
        vec![
            DiagnosticKind::Linter,
            DiagnosticKind::Bloat,
            DiagnosticKind::Snapshot,
        ]
    );
    surface.draw(|ctx| {
        view.paint(ctx, size);
        Ok(())
    })?;
    for kind in [
        DiagnosticKind::Linter,
        DiagnosticKind::Bloat,
        DiagnosticKind::Snapshot,
    ] {
        assert!(
            view.hit_map()
                .regions()
                .iter()
                .any(|h| h.target == HitTarget::ResumeDiagnostic(kind))
        );
    }

    // 4. Clicking each pill opens its own modal without restarting or cancelling any other tool.
    view.activate(HitTarget::ResumeDiagnostic(DiagnosticKind::Bloat));
    assert_eq!(
        view.state.active_modal,
        Some(ActiveModal::Toolbox(ToolboxTab::Bloat))
    );
    assert!(view.drain_commands().is_empty());
    // While Bloat modal is open, only Linter and Snapshot appear in background pills.
    assert_eq!(
        view.state.background_running_diagnostics(),
        vec![DiagnosticKind::Linter, DiagnosticKind::Snapshot]
    );

    // 5. Clicking Linter pill switches to Linter modal and cancel button emits CancelTool(Linter).
    view.activate(HitTarget::ResumeDiagnostic(DiagnosticKind::Linter));
    assert_eq!(
        view.state.active_modal,
        Some(ActiveModal::Toolbox(ToolboxTab::Linter))
    );
    surface.draw(|ctx| {
        view.paint(ctx, size);
        Ok(())
    })?;
    assert!(
        view.hit_map()
            .regions()
            .iter()
            .any(|h| h.target == HitTarget::CancelTool(DiagnosticKind::Linter))
    );
    view.activate(HitTarget::CancelTool(DiagnosticKind::Linter));
    assert_eq!(
        view.drain_commands(),
        [UiCommand::CancelTool(DiagnosticKind::Linter)]
    );
    Ok(())
}
