mod common;

use common::*;
use regis_app::{cli, controller::AppController, journal::WriteSession};
use regis_core::{RegReadBackend, journal::Journal, pipeline::CallerKind, tx::WriteOperation};
use regis_d2d::ui::UiCommand;
use regis_mcp::{AuditLog, AuditStatus, McpAuditEntry, RotationConfig};

#[test]
fn locked_journal_allows_read_only_jump_without_granting_writes() {
    let f = Fixture::new();
    let _owner = Journal::open(f.directory.0.join("journal")).unwrap();
    for read_only in [true, false] {
        let mut args = vec!["jump", r"HKCU\Software\Fixture", "/v", "Number"];
        if read_only {
            args.push("--read-only");
        }
        let cli::Command::Gui(initial) = cli::parse(args).unwrap().command else {
            panic!("jump should select the GUI");
        };
        let mut options = f.options();
        options.initial = initial;
        let (mut app, mut state) = AppController::new(&f.router, options).unwrap();
        assert!(app.requires_read_only());
        assert!(state.read_only_lock);
        assert!(state.selected_value.is_some());
        assert!(state.info_bar.as_ref().unwrap().message.contains("只读"));
        assert!(!app.mcp_server().tools().boundary_state().unwrap().enabled);
        app.dispatch(&mut state, UiCommand::ToggleReadOnly);
        assert!(state.read_only_lock);
        assert!(app.writes.pipeline.is_read_only());
        // Verify the journal independently, even if a caller changes the pipeline flag.
        app.writes.pipeline.set_read_only(false);
        let result = app.writes.execute(
            WriteOperation::SetValue {
                path: path(),
                value: value(22),
            },
            CallerKind::Gui,
            false,
        );
        assert!(result.is_err());
        assert_eq!(
            f.memory.read_value(&path(), &value(0).name).unwrap(),
            value(1)
        );
        assert!(Journal::open(f.directory.0.join("journal")).is_err());
    }
}

#[test]
fn forced_read_only_does_not_create_a_log_or_retain_the_writer_lock() {
    let f = Fixture::new();
    let path = f.directory.0.join("journal");
    let mut options = f.options();
    options.initial.read_only = true;
    options.mcp.enabled = false;
    let (reader, _) = AppController::new(&f.router, options.clone()).unwrap();
    assert!(!path.exists());
    assert!(!f.directory.0.join("mcp").exists());
    let writer = WriteSession::open(f.memory.as_ref(), SID.into(), &path).unwrap();
    drop(writer);
    let (reader2, _) = AppController::new(&f.router, options).unwrap();
    let _owner = Journal::open(&path).unwrap();
    assert!(reader.requires_read_only() && reader2.requires_read_only());
}

#[test]
fn corrupt_journal_stays_untouched_and_cannot_be_unlocked() {
    let f = Fixture::new();
    let dir = f.directory.0.join("journal");
    std::fs::create_dir(&dir).unwrap();
    let log = dir.join("undo.jsonl");
    std::fs::write(&log, b"partial").unwrap();
    let (app, state) = f.controller();
    assert!(app.requires_read_only());
    assert!(state.info_bar.as_ref().unwrap().message.contains("恢复"));
    assert!(!app.mcp_server().tools().boundary_state().unwrap().enabled);
    assert!(Journal::open(&dir).is_err());
    assert_eq!(std::fs::read(log).unwrap(), b"partial");
}

#[test]
fn disabled_mcp_neither_opens_nor_blocks_on_the_audit_writer() {
    let f = Fixture::new();
    let dir = f.directory.0.join("mcp");
    let mut options = f.options();
    options.mcp.enabled = false;
    let (app, state) = AppController::new(&f.router, options.clone()).unwrap();
    assert!(!dir.exists());
    assert!(!state.mcp_connected);
    let _other = AuditLog::open(&dir, RotationConfig::default()).unwrap();
    drop(app);
    let (second, state) = AppController::new(&f.router, options).unwrap();
    assert!(
        !second
            .mcp_server()
            .tools()
            .boundary_state()
            .unwrap()
            .enabled
    );
    assert!(!state.mcp_connected);
    assert!(!second.requires_read_only());
}

#[test]
fn audit_contention_disables_only_mcp_and_a_fresh_session_can_retry() {
    let f = Fixture::new();
    let dir = f.directory.0.join("mcp");
    let owner = AuditLog::open(&dir, RotationConfig::default()).unwrap();
    let (app, state) = f.controller();
    assert!(!app.requires_read_only());
    assert!(!state.mcp_connected);
    assert!(state.mcp_error.unwrap().contains("审计"));
    assert!(!app.mcp_server().tools().boundary_state().unwrap().enabled);
    assert_eq!(state.current_values.len(), 1);
    drop(app);
    drop(owner);
    let (next, state) = f.controller();
    assert!(next.mcp_server().tools().boundary_state().unwrap().enabled);
    assert!(!state.mcp_connected); // The fixture never opens HTTP or a named pipe.
}

#[test]
fn truncated_audit_cannot_disable_registry_browsing_or_be_repaired_implicitly() {
    let f = Fixture::new();
    let dir = f.directory.0.join("mcp");
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("mcp.jsonl");
    std::fs::write(&file, b"partial").unwrap();
    let (app, state) = f.controller();
    assert_eq!(state.current_values.len(), 1);
    assert!(!app.mcp_server().tools().boundary_state().unwrap().enabled);
    assert!(state.mcp_error.unwrap().contains("审计"));
    assert_eq!(std::fs::read(file).unwrap(), b"partial");
}

#[test]
fn deferred_audit_requires_explicit_exclusive_activation_and_retries_cleanly() {
    let f = Fixture::new();
    let dir = f.directory.0.join("mcp");
    let log = AuditLog::deferred(&dir, RotationConfig::default()).unwrap();
    let event = McpAuditEntry::new("fixture", "fixture", AuditStatus::Completed);
    assert!(log.append(&event).is_err());
    assert!(!dir.exists());
    let other = AuditLog::open(&dir, RotationConfig::default()).unwrap();
    assert!(log.ensure_open().is_err());
    assert!(log.append(&event).is_err());
    drop(other);
    log.ensure_open().unwrap();
    log.ensure_open().unwrap();
    log.append(&event).unwrap();
    assert!(AuditLog::open(&dir, RotationConfig::default()).is_err());
    drop(log);
    assert_eq!(
        std::fs::read_to_string(dir.join("mcp.jsonl"))
            .unwrap()
            .lines()
            .count(),
        1
    );
}
