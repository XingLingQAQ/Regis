//! No native windows, network listeners, OS registry or clipboard.
mod common;
use common::*;
use regis_app::{
    AppError,
    cli::{self, Command, Flags},
    controller::AppController,
    journal::WriteSession,
    reader::DisplayReader,
};
use regis_core::{
    RegBackend, RegReadBackend, RegView,
    reg_format::{RegDocument, parse_reg},
};
use regis_d2d::ui::{ActiveModal, LoadState, McpPolicy, UiCommand};
use serde_json::json;

fn doc(body: &str) -> RegDocument {
    parse_reg(format!("Windows Registry Editor Version 5.00\n{body}\n").as_bytes()).unwrap()
}

#[test]
fn dry_run_and_error_format_are_parser_decisions() {
    for command in [
        vec!["export", "HKCU", "unused", "--dry-run"],
        vec!["snapshot", "HKCU", "unused", "--dry-run"],
        vec!["mcp", "--stdio", "--dry-run"],
        vec!["--recover-regedit", "--dry-run"],
        vec!["--dry-run"],
    ] {
        assert!(cli::parse(command).is_err());
    }
    assert!(cli::parse(["import", "unused", "--dry-run"]).is_ok());
    assert!(!cli::parse_with_format(["jump", "?", "/v", "--json"]).1);
    assert!(!cli::parse_with_format(["query", "--", "--json"]).1);
    assert!(!cli::parse_with_format(["--tab", "--json"]).1);
    assert!(cli::parse_with_format(["--json", "unknown"]).1);
}

#[test]
fn ordered_tree_reset_and_unique_lint_risks() {
    let a = doc(r"[HKEY_CURRENT_USER\Software\Fixture]");
    let b = doc("[-HKEY_CURRENT_USER\\Software\\Fixture]\n[HKEY_CURRENT_USER\\Software\\Fixture]");
    assert!(
        !cli::diff_documents(&a, &b)["changes"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        cli::diff_documents(&b, &b)["changes"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let report = cli::lint_bytes(b"Windows Registry Editor Version 5.00\n[-HKEY_LOCAL_MACHINE\\SYSTEM]\n[-HKEY_LOCAL_MACHINE\\SYSTEM]\n");
    assert_eq!(report["risks"].as_array().unwrap().len(), 2);
}

#[test]
fn import_reports_only_current_journal_ids_and_skips_missing_targets() {
    let f = Fixture::new();
    let reader = DisplayReader::new(f.memory.clone(), SID.into());
    let mut session = WriteSession::open(f.memory.as_ref(), SID.into(), &f.directory.0).unwrap();
    let flags = Flags {
        yes: true,
        ..Default::default()
    };
    let mut apply =
        |body| cli::apply_document_ids(&reader, &mut session, &doc(body), &flags, false).unwrap();
    let change = "[HKEY_CURRENT_USER\\Software\\Fixture]\n\"Number\"=dword:00000009";
    let first = apply(change);
    let second = apply(change);
    assert_eq!(first.len(), 1);
    assert_eq!(second.len(), 1);
    assert_ne!(second, first);
    assert!(apply("[HKEY_CURRENT_USER\\Software\\Missing]\n\"Absent\"=-").is_empty());
    assert!(apply("[-HKEY_CURRENT_USER\\Software\\Missing]").is_empty());
    assert!(apply("[HKEY_CURRENT_USER\\Software\\Fixture]\n\"Absent\"=-").is_empty());
    let ids = apply("[HKEY_CURRENT_USER\\Software\\Fixture]\n\"Number\"=-\n\"NUMBER\"=-");
    assert_eq!(ids.len(), 1);
    assert_eq!(session.pipeline.history().len(), 3);
}

#[test]
fn file_selection_has_cancel_error_preview_and_stale_terminals() {
    let f = Fixture::new();
    let (mut app, mut state) = f.controller();
    state.active_modal = Some(ActiveModal::Import);
    app.finish_import(&mut state, Ok(None)).unwrap();
    assert_eq!(state.import_state, LoadState::Idle);
    assert!(state.active_modal.is_none());
    state.active_modal = Some(ActiveModal::Import);
    assert!(
        app.finish_import(&mut state, Err(AppError::Operation("fixture".into())))
            .is_err()
    );
    assert!(matches!(state.import_state, LoadState::Error(_)));
    let document = doc(
        "[HKEY_CURRENT_USER\\Software\\Fixture]\n\"Number\"=dword:00000009\n\"Number\"=dword:0000000a",
    );
    app.finish_import(&mut state, Ok(Some(document.clone())))
        .unwrap();
    assert_eq!(state.import_state, LoadState::Ready);
    assert!(state.danger_guard.is_none());
    assert_eq!(state.import_preview.len(), 2);
    assert_eq!(state.import_preview[1].before.as_deref(), Some("Dword(9)"));
    app.dispatch(&mut state, UiCommand::CommitImport);
    assert!(matches!(state.import_state, LoadState::Error(_)));
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    app.finish_import(&mut state, Ok(Some(document.clone())))
        .unwrap();
    f.memory.set_value(&path(), &value(3)).unwrap();
    app.dispatch(&mut state, UiCommand::CommitImport);
    assert!(state.danger_guard.is_none());
    assert!(matches!(state.import_state, LoadState::Error(_)));
    app.finish_import(&mut state, Ok(Some(document))).unwrap();
    app.dispatch(&mut state, UiCommand::CommitImport);
    confirm(&mut app, &mut state);
    assert_eq!(
        f.memory.read_value(&path(), &value(0).name).unwrap(),
        value(10)
    );
}

#[test]
fn undo_preview_is_inverse_and_matches_execution() {
    let f = Fixture::new();
    let (mut app, mut state) = f.controller();
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    edit(&mut app, &mut state, 12);
    confirm(&mut app, &mut state);
    app.dispatch(&mut state, UiCommand::Undo);
    let change = &state.confirmation_changes[0];
    assert_eq!(change.before.as_deref(), Some("Dword(12)"));
    assert_eq!(change.after.as_deref(), Some("Dword(1)"));
    confirm(&mut app, &mut state);
    assert_eq!(
        f.memory.read_value(&path(), &value(0).name).unwrap(),
        value(1)
    );
}

#[test]
fn restart_preserves_tab_views_index_and_selected_name_without_launch() {
    let f = Fixture::new();
    let mut opts = f.options();
    let Command::Gui(options) = cli::parse([
        "--tab",
        r"HKCU\Software\Fixture",
        "--tab-view",
        "64",
        "--tab",
        r"HKCU\Software",
        "--tab-view",
        "32",
        "--active-tab",
        "0",
        "--selected-name",
        "Number",
    ])
    .unwrap()
    .command
    else {
        panic!()
    };
    opts.initial = options;
    let (mut app, mut state) = AppController::new(&f.router, opts).unwrap();
    for _ in 0..200 {
        app.poll(&mut state);
        if state.selected_value.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(3));
    }
    assert_eq!(state.active_tab, 0);
    assert_eq!(app.restart_tabs(&state)[1].1, RegView::Bits32);
    assert_eq!(
        state.current_values[state.selected_value.unwrap()].name(),
        "Number"
    );
}

#[test]
fn mcp_config_is_json_and_disable_survives_restart_rejects_without_writing() {
    let f = Fixture::new();
    let (mut app, mut state) = f.controller();
    let client = serde_json::from_str::<serde_json::Value>(&state.mcp_config).unwrap();
    assert!(client.is_object());
    assert!(!state.mcp_config.contains("Bearer"));
    assert!(!state.mcp_allowlist_ready);
    app.dispatch(&mut state, UiCommand::SetMcpPolicy(McpPolicy::SafePaths));
    assert_ne!(state.mcp_policy, McpPolicy::SafePaths);
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    app.dispatch(
        &mut state,
        UiCommand::ToggleMcpTool("reg_write_value".into()),
    );
    app.mcp_server()
        .tools()
        .execute(
            "test-client",
            "reg_write_value",
            json!({"path":path(),"value_name":"Number","type_code":4,"bytes":[3,0,0,0]}),
        )
        .unwrap();
    app.poll(&mut state);
    let id = state.pending_approvals[0].id;
    assert!(state.approval_reasons[&id].contains("test-client"));
    assert!(
        state
            .audit_logs
            .iter()
            .any(|log| log.source == "test-client")
    );
    app.dispatch(&mut state, UiCommand::ToggleMcp);
    assert!(!state.mcp_enabled);
    app.dispatch(&mut state, UiCommand::RejectMcp(id));
    assert!(state.pending_approvals.is_empty());
    assert_eq!(
        f.memory.read_value(&path(), &value(0).name).unwrap(),
        value(1)
    );
    drop(app);
    let (app, state) = f.controller();
    assert!(!state.mcp_enabled);
    assert!(!app.mcp_server().tools().boundary_state().unwrap().enabled);
}

#[test]
fn stale_auto_proposal_does_not_clear_redo_history() {
    use regis_mcp::{ApprovalPolicy, policy::AllowlistEntry};
    use std::time::{Duration, SystemTime};
    let f = Fixture::new();
    let mut opts = f.options();
    opts.mcp.tools.reg_write_value = true;
    opts.mcp.policy = ApprovalPolicy::AllowlistAutoApprove;
    opts.mcp.allowlist.push(
        AllowlistEntry::manually_added(
            path(),
            "fixture".into(),
            SystemTime::now() + Duration::from_secs(120),
        )
        .unwrap(),
    );
    let (mut app, mut state) = AppController::new(&f.router, opts).unwrap();
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    edit(&mut app, &mut state, 7);
    confirm(&mut app, &mut state);
    app.dispatch(&mut state, UiCommand::Undo);
    confirm(&mut app, &mut state);
    assert_eq!(state.redo_depth, 1);
    app.mcp_server()
        .tools()
        .execute(
            "test-client",
            "reg_write_value",
            json!({"path":path(),"value_name":"Number","type_code":4,"bytes":[5,0,0,0]}),
        )
        .unwrap();
    f.memory.set_value(&path(), &value(4)).unwrap();
    app.poll(&mut state);
    assert_eq!(
        f.memory.read_value(&path(), &value(0).name).unwrap(),
        value(4)
    );
    assert_eq!(app.writes.redo.len(), 1);
    assert!(app.writes.pipeline.history().is_empty());
}

mod recovery {
    use super::{Fixture, SID, WriteSession, path, value};
    use regis_core::{
        CanonicalPath, RegBackend, RegError, RegResult,
        backend::RestoreCapabilities,
        model::TargetStatus,
        tx::{CapturedState, RawValue, WriteOperation},
    };
    use regis_core::{RegReadBackend, journal::RecoveryChoice, pipeline::CallerKind};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    struct Interrupted {
        memory: Arc<regis_backend::MemoryBackend>,
        fail: AtomicBool,
    }
    impl RegBackend for Interrupted {
        fn target_status(&self, p: &CanonicalPath) -> RegResult<TargetStatus> {
            self.memory.target_status(p)
        }
        fn capture(&self, p: &[CanonicalPath]) -> RegResult<CapturedState> {
            self.memory.capture(p)
        }
        fn restore_capabilities(&self) -> RestoreCapabilities {
            self.memory.restore_capabilities()
        }
        fn set_value(&self, p: &CanonicalPath, v: &RawValue) -> RegResult<()> {
            self.memory.set_value(p, v)?;
            if self.fail.swap(false, Ordering::SeqCst) {
                return Err(RegError::Conflict("injected failure after mutation".into()));
            }
            Ok(())
        }
        fn delete_value(&self, p: &CanonicalPath, n: &[u16]) -> RegResult<()> {
            self.memory.delete_value(p, n)
        }
        fn create_key(&self, p: &CanonicalPath) -> RegResult<()> {
            self.memory.create_key(p)
        }
        fn delete_key_tree(&self, p: &CanonicalPath) -> RegResult<()> {
            self.memory.delete_key_tree(p)
        }
        fn rename_key(&self, p: &CanonicalPath, t: &CanonicalPath) -> RegResult<()> {
            self.memory.rename_key(p, t)
        }
        fn restore(&self, s: &CapturedState) -> RegResult<()> {
            self.memory.restore(s)
        }
    }

    #[test]
    fn local_three_way_backup_and_sync_do_not_force_conflicts() {
        for changed in [false, true] {
            let f = Fixture::new();
            let interrupted = Interrupted {
                memory: f.memory.clone(),
                fail: AtomicBool::new(true),
            };
            let mut session =
                WriteSession::open(&interrupted, SID.into(), &f.directory.0.join("journal"))
                    .unwrap();
            session.pipeline.set_read_only(false);
            assert!(
                session
                    .execute(
                        WriteOperation::SetValue {
                            path: path(),
                            value: value(8)
                        },
                        CallerKind::Gui,
                        false
                    )
                    .is_err()
            );
            drop(session);
            if changed {
                f.memory.set_value(&path(), &value(17)).unwrap();
            }
            let (mut app, mut state) = f.controller();
            let review = app.review_pending_recovery().unwrap();
            assert_eq!(review.requires_manual_review(), changed);
            assert!(review.preview().contains("同键值差异"));
            if changed {
                assert!(!review.preview().contains("是：完成原操作"));
                assert!(review.preview().contains("Ctrl+Shift+R"));
            }
            let preview = app.recovery_preview().unwrap();
            assert!(preview.contains("原状态"));
            let backup: serde_json::Value =
                serde_json::from_slice(&app.recovery_backup().unwrap()).unwrap();
            assert_ne!(backup["before"], backup["desired"]);
            assert!(backup["current"].is_object());
            let outcome = app.recover_reviewed(&review, RecoveryChoice::Rollback, false);
            app.sync_recovery(&mut state).unwrap();
            assert_eq!(outcome.is_err(), changed);
            assert_eq!(app.writes.pipeline.journal().pending().is_some(), changed);
            assert!(state.read_only_lock);
            assert_eq!(state.undo_depth, app.writes.pipeline.history().len());
            let expected = value(if changed { 17 } else { 1 });
            assert_eq!(
                f.memory.read_value(&path(), &expected.name).unwrap(),
                expected
            );
            assert!(
                state
                    .current_values
                    .iter()
                    .any(|v| v.value.data == expected.data)
            );
        }
    }

    #[test]
    fn manual_draft_requires_a_choice_and_a_fresh_file_without_consuming_recovery() {
        let f = Fixture::new();
        let interrupted = Interrupted {
            memory: f.memory.clone(),
            fail: AtomicBool::new(true),
        };
        let mut session =
            WriteSession::open(&interrupted, SID.into(), &f.directory.0.join("journal")).unwrap();
        session.pipeline.set_read_only(false);
        assert!(
            session
                .execute(
                    WriteOperation::SetValue {
                        path: path(),
                        value: value(8)
                    },
                    CallerKind::Gui,
                    false
                )
                .is_err()
        );
        drop(session);
        f.memory.set_value(&path(), &value(17)).unwrap();
        let logfile = f.directory.0.join("journal").join("undo.jsonl");
        let original = std::fs::read(&logfile).unwrap();
        {
            let (app, _) = f.controller();
            let review = app.review_pending_recovery().unwrap();
            let frozen = app.reviewed_backup(&review).unwrap();
            let mut cancelled = app.review_merge(&review).unwrap().unwrap();
            assert!(cancelled.offer().contains("合并草案，未应用"));
            assert!(!cancelled.review_choices(|_| Ok(None)).unwrap());
            let file = f.directory.0.join("cancelled.json");
            assert!(cancelled.save_json(&file).is_err() && !file.exists());
            for (name, answers) in [
                ("current", vec![true]),
                ("desired", vec![false, true]),
                ("before", vec![false, false]),
            ] {
                let mut proposal = app.review_merge(&review).unwrap().unwrap();
                let mut answers = answers.into_iter();
                assert!(
                    proposal
                        .review_choices(|message| {
                            assert!(message.contains("Number") && message.contains("未应用"));
                            Ok(answers.next())
                        })
                        .unwrap()
                );
                assert!(
                    proposal
                        .save_json(&f.directory.0.join("wrong.reg"))
                        .is_err()
                );
                let dest = f.directory.0.join(format!("{name}.json"));
                proposal.save_json(&dest).unwrap();
                let saved = std::fs::read(&dest).unwrap();
                let doc: serde_json::Value = serde_json::from_slice(&saved).unwrap();
                assert_eq!(doc["format"], "regis-value-review-draft-v1");
                assert_eq!(doc["applied"], false);
                assert_eq!(doc["changes"][0]["selected_source"], name);
                assert_eq!(doc["changes"][0]["conflict"], true);
                assert!(proposal.save_json(&dest).is_err());
                assert_eq!(std::fs::read(&dest).unwrap(), saved);
            }
            assert_eq!(app.reviewed_backup(&review).unwrap(), frozen);
            assert_eq!(
                f.memory.read_value(&path(), &value(17).name).unwrap(),
                value(17)
            );
            let mut stale = app.review_merge(&review).unwrap().unwrap();
            assert!(stale.review_choices(|_| Ok(Some(true))).unwrap());
            f.memory.set_value(&path(), &value(18)).unwrap();
            assert!(stale.save_json(&file).is_err() && !file.exists());
            assert!(app.writes.pipeline.is_read_only());
            assert!(app.writes.pipeline.journal().pending().is_some());
        }
        assert_eq!(std::fs::read(logfile).unwrap(), original);
    }

    #[test]
    fn reviewed_backup_is_frozen_and_a_changed_target_never_unlocks() {
        let f = Fixture::new();
        let interrupted = Interrupted {
            memory: f.memory.clone(),
            fail: AtomicBool::new(true),
        };
        let mut session =
            WriteSession::open(&interrupted, SID.into(), &f.directory.0.join("journal")).unwrap();
        session.pipeline.set_read_only(false);
        assert!(
            session
                .execute(
                    WriteOperation::SetValue {
                        path: path(),
                        value: value(8)
                    },
                    CallerKind::Gui,
                    false
                )
                .is_err()
        );
        drop(session);
        let (mut app, _) = f.controller();
        let review = app.review_pending_recovery().unwrap();
        assert!(!review.requires_manual_review());
        let frozen = app.reviewed_backup(&review).unwrap();
        f.memory.set_value(&path(), &value(17)).unwrap();
        assert_eq!(app.reviewed_backup(&review).unwrap(), frozen);
        assert!(
            app.recover_reviewed(&review, RecoveryChoice::Rollback, false)
                .is_err()
        );
        assert!(app.writes.pipeline.is_read_only());
        assert!(app.writes.pipeline.journal().pending().is_some());
        assert_eq!(
            f.memory.read_value(&path(), &value(17).name).unwrap(),
            value(17)
        );
        assert!(
            app.review_pending_recovery()
                .unwrap()
                .requires_manual_review()
        );
    }

    // Synthetic interrupted writes use only the in-memory fixture.
    fn partial(desired: u32) -> Fixture {
        let f = Fixture::new();
        let failed = Interrupted {
            memory: f.memory.clone(),
            fail: AtomicBool::new(true),
        };
        let mut session =
            WriteSession::open(&failed, SID.into(), &f.directory.0.join("journal")).unwrap();
        session.pipeline.set_read_only(false);
        assert!(
            session
                .execute(
                    WriteOperation::SetValue {
                        path: path(),
                        value: value(desired)
                    },
                    CallerKind::Gui,
                    false
                )
                .is_err()
        );
        assert!(session.pipeline.journal().pending().is_some());
        drop(session);
        f.memory.set_value(&path(), &value(17)).unwrap();
        f
    }
    #[test]
    fn identity_topology_conflicts_never_offer_value_merge() {
        for child in [false, true] {
            let f = partial(7);
            let file = f.directory.0.join("journal/undo.jsonl");
            let original = std::fs::read(&file).unwrap();
            if child {
                let p = path()
                    .join(&"External".encode_utf16().collect::<Vec<_>>())
                    .unwrap();
                f.memory.create_key(&p).unwrap();
                f.memory.set_value(&p, &value(11)).unwrap();
            } else {
                f.memory.delete_key_tree(&path()).unwrap();
            }
            let image = f.memory.capture(&[path()]).unwrap();
            let (app, _) = f.controller();
            let review = app.review_pending_recovery().unwrap();
            assert!(review.requires_manual_review());
            assert!(app.review_merge(&review).unwrap().is_none());
            assert!(app.writes.pipeline.is_read_only());
            assert!(app.writes.pipeline.journal().pending().is_some());
            assert_eq!(image, f.memory.capture(&[path()]).unwrap());
            drop(app);
            assert_eq!(std::fs::read(&file).unwrap(), original);
        }
    }
    #[test]
    fn identity_external_child_during_review_blocks_new_file() {
        let f = partial(7);
        let (app, _) = f.controller();
        let review = app.review_pending_recovery().unwrap();
        let mut draft = app.review_merge(&review).unwrap().unwrap();
        assert!(draft.review_choices(|_| Ok(Some(true))).unwrap());
        let p = path()
            .join(&"Concurrent".encode_utf16().collect::<Vec<_>>())
            .unwrap();
        f.memory.create_key(&p).unwrap();
        let image = f.memory.capture(&[path()]).unwrap();
        let target = f.directory.0.join("new.json");
        assert!(draft.save_json(&target).is_err());
        assert!(!target.exists());
        assert!(app.writes.pipeline.is_read_only());
        assert_eq!(image, f.memory.capture(&[path()]).unwrap());
    }
    #[test]
    fn identity_reopen_must_require_a_fresh_review() {
        let f = partial(7);
        let first = {
            let (app, _) = f.controller();
            app.review_pending_recovery().unwrap()
        };
        let (app, _) = f.controller();
        let fresh = app.review_pending_recovery().unwrap();
        assert!(app.review_merge(&fresh).unwrap().is_some());
        assert!(app.reviewed_backup(&fresh).is_ok());
        assert!(app.writes.pipeline.is_read_only());
        let stale_export = app.reviewed_backup(&first).is_ok();
        let stale_draft = matches!(app.review_merge(&first), Ok(Some(_)));
        assert_eq!(
            (stale_export, stale_draft),
            (false, false),
            "old review token must not survive reopening"
        );
    }
    #[test]
    fn identity_distinct_workspaces_same_id_and_view_are_not_interchangeable() {
        let a = partial(7);
        let b = partial(19);
        let (one, _) = a.controller();
        let (two, _) = b.controller();
        let review = one.review_pending_recovery().unwrap();
        let own = two.review_pending_recovery().unwrap();
        assert!(review.requires_manual_review() && own.requires_manual_review());
        assert_eq!(
            one.writes.pipeline.journal().pending().unwrap().entry.id,
            two.writes.pipeline.journal().pending().unwrap().entry.id
        );
        assert!(one.writes.pipeline.is_read_only() && two.writes.pipeline.is_read_only());
        assert!(
            one.review_merge(&review).unwrap().is_some()
                && two.review_merge(&own).unwrap().is_some()
        );
        let cross_backup = two.reviewed_backup(&review).is_ok();
        let cross_draft = matches!(two.review_merge(&review), Ok(Some(_)));
        assert_eq!(
            (cross_backup, cross_draft),
            (false, false),
            "only originating journal can use a review"
        );
    }

    #[test]
    fn identity_view_switch_requires_rechecking_even_after_switching_back() {
        let f = partial(7);
        let (mut app, mut state) = f.controller();
        let original = app.review_pending_recovery().unwrap();
        let start = state.view_32;
        assert!(app.reviewed_backup(&original).is_ok());
        for next in [!start, start] {
            app.dispatch(&mut state, regis_d2d::ui::UiCommand::SetWow64View(next));
            assert_eq!(state.view_32, next);
            assert!(app.reviewed_backup(&original).is_err());
            assert!(app.review_merge(&original).is_err());
            assert!(app.writes.pipeline.is_read_only());
        }
        let current = app.review_pending_recovery().unwrap();
        assert!(app.reviewed_backup(&current).is_ok());
        assert!(app.review_merge(&current).unwrap().is_some());
    }
}

#[test]
fn bookmarks_persist_across_restart_and_allow_delete() {
    let f = Fixture::new();
    let child = path()
        .join(&"BmChild".encode_utf16().collect::<Vec<_>>())
        .unwrap();
    f.memory.create_key(&child).unwrap();
    {
        let (mut app, mut state) = f.controller();
        app.dispatch(&mut state, UiCommand::ToggleBookmark);
        app.dispatch(
            &mut state,
            UiCommand::Navigate(r"HKCU\Software\Fixture\BmChild".into()),
        );
        app.dispatch(&mut state, UiCommand::ToggleBookmark);
        assert_eq!(state.bookmarks.len(), 2);
    }
    let (mut app2, mut state2) = f.controller();
    assert_eq!(state2.bookmarks.len(), 2);
    let target = state2.bookmarks[1].path.clone();
    app2.dispatch(&mut state2, UiCommand::Navigate(target.clone()));
    assert_eq!(state2.path(), target);
    app2.dispatch(&mut state2, UiCommand::ToggleBookmark);
    assert_eq!(state2.bookmarks.len(), 1);
    drop(app2);

    let (_app3, state3) = f.controller();
    assert_eq!(state3.bookmarks.len(), 1);
    assert_eq!(
        state3.bookmarks[0].path,
        r"HKEY_CURRENT_USER\Software\Fixture"
    );
}

#[test]
fn session_tabs_and_views_persist_across_normal_restart() {
    let f = Fixture::new();
    let second = path()
        .join(&"TabTwo".encode_utf16().collect::<Vec<_>>())
        .unwrap();
    f.memory.create_key(&second).unwrap();
    let expected_tabs;
    let expected_active;
    {
        let (mut app, mut state) = f.controller();
        app.dispatch(
            &mut state,
            UiCommand::OpenTab(r"HKCU\Software\Fixture\TabTwo".into()),
        );
        app.dispatch(&mut state, UiCommand::SetWow64View(true));
        assert_eq!(state.tabs.len(), 2);
        expected_tabs = app.restart_tabs(&state);
        expected_active = state.active_tab;
    }
    let mut opts = f.options();
    opts.initial = regis_app::cli::GuiOptions::default();
    let (app2, state2) = AppController::new(&f.router, opts).unwrap();
    assert_eq!(state2.tabs.len(), 2);
    assert_eq!(state2.active_tab, expected_active);
    assert_eq!(app2.restart_tabs(&state2), expected_tabs);
    assert!(state2.view_32);
}
