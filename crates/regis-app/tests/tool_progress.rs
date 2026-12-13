mod common;
use common::*;
use regis_core::RegBackend;
use regis_d2d::ui::{
    ActiveModal, DiagnosticKind, HitTarget, LoadState, ToolboxTab, UiCommand, UiState,
};
use std::time::{Duration, Instant};

fn wait(
    app: &mut regis_app::controller::AppController<'_>,
    state: &mut UiState,
    kind: DiagnosticKind,
) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while state.diagnostic_slot(kind).state == LoadState::Loading {
        assert!(Instant::now() < deadline);
        app.poll(state);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(state.diagnostic_slot(kind).state, LoadState::Ready);
}

#[test]
fn toolbar_scans_deliver_real_progress_and_results_to_the_open_modal() {
    let fixture = Fixture::new();
    fixture
        .memory
        .create_key(
            &path()
                .join(&"Child".encode_utf16().collect::<Vec<_>>())
                .unwrap(),
        )
        .unwrap();
    let (mut app, mut state) = fixture.controller();
    for (target, tab, kind) in [
        (
            HitTarget::RunLinter,
            ToolboxTab::Linter,
            DiagnosticKind::Linter,
        ),
        (
            HitTarget::RunBloat,
            ToolboxTab::Bloat,
            DiagnosticKind::Bloat,
        ),
    ] {
        let commands = state.activate(target);
        assert_eq!(commands.len(), 1);
        for command in commands {
            app.dispatch(&mut state, command);
        }
        assert_eq!(state.active_modal, Some(ActiveModal::Toolbox(tab)));
        wait(&mut app, &mut state, kind);
        assert_eq!(state.diagnostic_slot(kind).progress, 5);
        assert!(!state.diagnostic_slot(kind).path.is_empty());
        if tab == ToolboxTab::Bloat {
            assert_eq!(state.bloat_slot.results.len(), 5);
            assert!(
                state
                    .bloat_slot
                    .results
                    .iter()
                    .any(|r| r.path.starts_with("HKLM"))
            );
        }
    }
}

#[test]
fn cancellation_discards_queued_progress_and_results_before_restart() {
    for (target, kind) in [
        (HitTarget::RunLinter, DiagnosticKind::Linter),
        (HitTarget::RunBloat, DiagnosticKind::Bloat),
        (HitTarget::Snapshot, DiagnosticKind::Snapshot),
    ] {
        let fixture = Fixture::new();
        let (mut app, mut state) = fixture.controller();
        for command in state.activate(target) {
            app.dispatch(&mut state, command);
        }
        state.diagnostic_slot_mut(kind).progress = 7;
        for command in state.activate(HitTarget::CancelTool(kind)) {
            app.dispatch(&mut state, command);
        }
        assert_eq!(state.diagnostic_slot(kind).state, LoadState::Idle);
        assert!(state.diagnostic_slot(kind).cancelled);
        app.shutdown().unwrap();
        app.poll(&mut state);
        assert_eq!(state.diagnostic_slot(kind).state, LoadState::Idle);
        assert_eq!(state.diagnostic_slot(kind).progress, 7);
        assert!(state.diagnostic_slot(kind).results.is_empty());
        assert!(state.snapshots.is_empty());
        for command in state.activate(HitTarget::RunBloat) {
            app.dispatch(&mut state, command);
        }
        wait(&mut app, &mut state, DiagnosticKind::Bloat);
        assert!(!state.bloat_slot.cancelled);
        assert_eq!(state.bloat_slot.progress, 4);
        assert_eq!(state.bloat_slot.results.len(), 4);
    }
}

#[test]
fn changing_diagnostic_scope_restarts_the_running_scan() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    for command in state.activate(HitTarget::RunBloat) {
        app.dispatch(&mut state, command);
    }
    let commands = state.activate(HitTarget::DiagnosticScope(false));
    assert_eq!(
        commands,
        [
            UiCommand::CancelTool(DiagnosticKind::Bloat),
            UiCommand::RunBloat
        ]
    );
    for command in commands {
        app.dispatch(&mut state, command);
    }
    wait(&mut app, &mut state, DiagnosticKind::Bloat);
    assert_eq!(state.bloat_slot.progress, 1);
    assert_eq!(state.bloat_slot.results.len(), 1);
    for command in state.activate(HitTarget::DiagnosticScope(true)) {
        app.dispatch(&mut state, command);
    }
    wait(&mut app, &mut state, DiagnosticKind::Bloat);
    assert_eq!(state.bloat_slot.progress, 4);
    assert_eq!(state.bloat_slot.results.len(), 4);
}

#[test]
fn failed_snapshot_start_leaves_loading_state() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    for command in state.activate(HitTarget::CompareSnapshot(u64::MAX)) {
        app.dispatch(&mut state, command);
    }
    assert!(matches!(state.snapshot_slot.state, LoadState::Error(_)));
    assert_eq!(state.snapshot_diff_state, state.snapshot_slot.state);
}

#[test]
fn snapshot_capture_and_diff_finish_the_actual_preview_state() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    let commands = state.activate(HitTarget::Snapshot);
    assert_eq!(commands, [UiCommand::TakeSnapshot]);
    for command in commands {
        app.dispatch(&mut state, command);
    }
    wait(&mut app, &mut state, DiagnosticKind::Snapshot);
    assert_eq!(state.snapshot_slot.progress, 1);
    fixture.memory.set_value(&path(), &value(42)).unwrap();
    let commands = state.activate(HitTarget::CompareSnapshot(state.snapshots[0].id));
    for command in commands {
        app.dispatch(&mut state, command);
    }
    assert_eq!(state.active_modal, Some(ActiveModal::SnapshotDiff));
    assert_eq!(state.snapshot_diff_state, LoadState::Loading);
    wait(&mut app, &mut state, DiagnosticKind::SnapshotDiff);
    assert_eq!(state.snapshot_diff_state, LoadState::Ready);
    assert_eq!(state.snapshot_slot.progress, 1);
    assert!(
        state
            .snapshot_diff
            .iter()
            .any(|change| change.name == "Number"
                && change.before.as_deref() == Some("Dword(1)")
                && change.after.as_deref() == Some("Dword(42)"))
    );
}

#[test]
fn closing_diagnostic_modal_mid_scan_continues_in_background_and_reopens_completed() {
    for (target, tab, kind) in [
        (
            HitTarget::RunLinter,
            ToolboxTab::Linter,
            DiagnosticKind::Linter,
        ),
        (
            HitTarget::RunBloat,
            ToolboxTab::Bloat,
            DiagnosticKind::Bloat,
        ),
        (
            HitTarget::Snapshot,
            ToolboxTab::Snapshot,
            DiagnosticKind::Snapshot,
        ),
    ] {
        let fixture = Fixture::new();
        let (mut app, mut state) = fixture.controller();

        let start_commands = state.activate(target.clone());
        assert_eq!(start_commands.len(), 1);
        for command in start_commands {
            app.dispatch(&mut state, command);
        }
        assert_eq!(state.active_modal, Some(ActiveModal::Toolbox(tab)));
        assert_eq!(state.diagnostic_slot(kind).state, LoadState::Loading);

        // Close modal mid-scan: must NOT emit CancelTool and must NOT cancel background scan.
        let close_commands = state.activate(HitTarget::CloseOverlay);
        assert!(close_commands.is_empty());
        assert_eq!(state.active_modal, None);
        assert_eq!(state.diagnostic_slot(kind).state, LoadState::Loading);
        assert!(!state.diagnostic_slot(kind).cancelled);

        // Background scan completes while modal stays closed (never auto-reopens).
        wait(&mut app, &mut state, kind);
        assert_eq!(state.active_modal, None);
        assert_eq!(state.diagnostic_slot(kind).state, LoadState::Ready);
        assert!(!state.diagnostic_slot(kind).cancelled);
        assert!(state.diagnostic_slot(kind).progress > 0);
        if tab == ToolboxTab::Snapshot {
            assert_eq!(state.snapshots.len(), 1);
        } else if tab == ToolboxTab::Bloat {
            assert!(!state.bloat_slot.results.is_empty());
        }

        // Reopening via navbar button shows completed results immediately without restarting.
        let reopen_commands = state.activate(target.clone());
        assert!(reopen_commands.is_empty());
        assert_eq!(state.active_modal, Some(ActiveModal::Toolbox(tab)));
        assert_eq!(state.diagnostic_slot(kind).state, LoadState::Ready);

        // Explicit rerun inside the open modal starts a fresh scan.
        let rerun_target = if tab == ToolboxTab::Snapshot {
            HitTarget::TakeSnapshot
        } else {
            target
        };
        let rerun_commands = state.activate(rerun_target);
        assert_eq!(rerun_commands.len(), 1);
        for command in rerun_commands {
            app.dispatch(&mut state, command);
        }
        wait(&mut app, &mut state, kind);
        assert_eq!(state.diagnostic_slot(kind).state, LoadState::Ready);
    }
}

#[test]
fn linter_bloat_and_snapshot_run_concurrently_and_cancel_independently() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();

    // 1. Start all 3 tools concurrently without waiting for Linter to finish.
    for target in [
        HitTarget::RunLinter,
        HitTarget::RunBloat,
        HitTarget::Snapshot,
    ] {
        let commands = state.activate(target);
        assert_eq!(commands.len(), 1);
        for command in commands {
            app.dispatch(&mut state, command);
        }
    }
    assert!(state.linter_slot.is_busy());
    assert!(state.bloat_slot.is_busy());
    assert!(state.snapshot_slot.is_busy());

    // Wait for all 3 to complete concurrently without overwriting each other.
    wait(&mut app, &mut state, DiagnosticKind::Linter);
    wait(&mut app, &mut state, DiagnosticKind::Bloat);
    wait(&mut app, &mut state, DiagnosticKind::Snapshot);
    assert_eq!(state.linter_slot.progress, 4);
    assert_eq!(state.bloat_slot.progress, 4);
    assert_eq!(state.bloat_slot.results.len(), 4);
    assert_eq!(state.snapshot_slot.progress, 1);
    assert_eq!(state.snapshots.len(), 1);

    // 2. Restart all 3 concurrently, then cancel ONLY Linter — Bloat and Snapshot must finish cleanly!
    for cmd in [
        UiCommand::RunLinter,
        UiCommand::RunBloat,
        UiCommand::TakeSnapshot,
    ] {
        app.dispatch(&mut state, cmd);
    }
    app.dispatch(&mut state, UiCommand::CancelTool(DiagnosticKind::Linter));
    assert_eq!(state.linter_slot.state, LoadState::Idle);
    assert!(state.linter_slot.cancelled);
    assert!(state.bloat_slot.is_busy());
    assert!(state.snapshot_slot.is_busy());

    wait(&mut app, &mut state, DiagnosticKind::Bloat);
    wait(&mut app, &mut state, DiagnosticKind::Snapshot);
    assert_eq!(state.linter_slot.state, LoadState::Idle);
    assert!(state.linter_slot.cancelled);
    assert!(!state.bloat_slot.cancelled);
    assert_eq!(state.bloat_slot.results.len(), 4);
    assert!(!state.snapshot_slot.cancelled);
    assert_eq!(state.snapshots.len(), 2);
}
