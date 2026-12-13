mod common;
use common::*;
use regis_app::{cli::GuiOptions, controller::AppController};
use regis_core::{RegBackend, RegReadBackend, RegValueData, model::PrivilegeLevel};
use regis_d2d::ui::UiCommand;
use regis_mcp::{ApprovalPolicy, ItemStatus, policy::AllowlistEntry};
use serde_json::json;
use std::time::{Duration, SystemTime};

fn write(app: &AppController<'_>, path: regis_core::CanonicalPath, n: u32) -> u64 {
    app.mcp_server()
        .tools()
        .execute(
            "fixture",
            "reg_write_value",
            json!({
                "path": path, "value_name": "Number", "type_code": 4, "bytes": n.to_le_bytes()
            }),
        )
        .unwrap()["data"]["proposal_id"]
        .as_u64()
        .unwrap()
}

#[test]
fn host_auto_approval_executes_only_allowlisted_t2_and_updates_history() {
    let fixture = Fixture::new();
    let t1 = path()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join(&"Environment".encode_utf16().collect::<Vec<_>>())
        .unwrap();
    fixture.memory.create_key(&t1).unwrap();
    fixture.memory.set_value(&t1, &value(1)).unwrap();
    let mut options = fixture.options();
    options.mcp.policy = ApprovalPolicy::AllowlistAutoApprove;
    options.mcp.tools.reg_write_value = true;
    for path in [path(), t1.clone()] {
        options.mcp.allowlist.push(
            AllowlistEntry::manually_added(
                path,
                "local human".into(),
                SystemTime::now() + Duration::from_secs(600),
            )
            .unwrap(),
        );
    }
    let (mut app, mut state) = AppController::new(&fixture.router, options).unwrap();
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    let id = write(&app, path(), 9);
    let t1_id = write(&app, t1.clone(), 8);
    assert!(app.poll(&mut state));
    assert_eq!(
        fixture.memory.read_value(&path(), &value(0).name).unwrap(),
        value(9)
    );
    assert_eq!(
        fixture.memory.read_value(&t1, &value(0).name).unwrap(),
        value(1)
    );
    assert_eq!(state.undo_depth, 1);
    assert_eq!(app.writes.pipeline.history().len(), 1);
    let proposals = app.approval_hub.proposals().unwrap();
    assert!(matches!(
        proposals.iter().find(|p| p.id == id).unwrap().items[0].status,
        ItemStatus::Applied { .. }
    ));
    assert_eq!(
        proposals.iter().find(|p| p.id == t1_id).unwrap().items[0].status,
        ItemStatus::Pending
    );
    assert_eq!(state.pending_approvals.len(), 1);
}

#[test]
fn queued_auto_approval_respects_lock_and_stale_value() {
    let fixture = Fixture::new();
    let mut options = fixture.options();
    options.mcp.policy = ApprovalPolicy::AllowlistAutoApprove;
    options.mcp.tools.reg_write_value = true;
    options.mcp.allowlist.push(
        AllowlistEntry::manually_added(
            path(),
            "human".into(),
            SystemTime::now() + Duration::from_secs(600),
        )
        .unwrap(),
    );
    let (mut app, mut state) = AppController::new(&fixture.router, options).unwrap();
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    write(&app, path(), 9);
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    app.poll(&mut state);
    assert_eq!(
        fixture.memory.read_value(&path(), &value(0).name).unwrap(),
        value(1)
    );
    fixture.memory.set_value(&path(), &value(7)).unwrap();
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    app.poll(&mut state);
    assert_eq!(
        fixture.memory.read_value(&path(), &value(0).name).unwrap(),
        value(7)
    );
    assert!(app.writes.pipeline.history().is_empty());
    assert_eq!(
        app.approval_hub.proposals().unwrap()[0].items[0].status,
        ItemStatus::Stale
    );
}

#[test]
fn completed_host_proposals_release_queue_capacity() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    app.dispatch(
        &mut state,
        UiCommand::ToggleMcpTool("reg_write_value".into()),
    );
    for n in 0..130 {
        let id = write(&app, path(), n);
        app.approval_hub.reject(id).unwrap();
        app.poll(&mut state);
        assert!(app.approval_hub.proposals().unwrap().is_empty());
    }
    assert!(state.pending_approvals.is_empty());
}

#[test]
fn admin_warning_persists_and_disable_revokes_all_transports() {
    let fixture = Fixture::new();
    let mut options = fixture.options();
    options.privilege = PrivilegeLevel::Admin;
    let (mut app, mut state) = AppController::new(&fixture.router, options).unwrap();
    assert!(!app.mcp_server().tools().boundary_state().unwrap().enabled);
    app.dispatch(&mut state, UiCommand::ToggleMcp);
    assert!(state.mcp_connected);
    assert!(
        app.mcp_server()
            .tools()
            .boundary_state()
            .unwrap()
            .admin_mcp_active
    );
    state.info_bar = None;
    state.mcp_error = None;
    app.poll(&mut state);
    assert!(
        state
            .info_bar
            .as_ref()
            .unwrap()
            .message
            .contains("Administrator MCP")
    );
    assert!(state.mcp_error.as_ref().unwrap().contains("WARNING"));
    app.dispatch(&mut state, UiCommand::ToggleMcp);
    assert!(!state.mcp_connected);
    assert!(!app.mcp_server().tools().boundary_state().unwrap().enabled);
    assert!(state.info_bar.is_none());
}

#[test]
fn stdio_only_host_can_be_disabled_without_starting_http() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    assert!(!state.mcp_connected);
    assert!(app.mcp_server().tools().boundary_state().unwrap().enabled);
    app.dispatch(&mut state, UiCommand::ToggleMcp);
    assert!(!state.mcp_connected);
    assert!(!app.mcp_server().tools().boundary_state().unwrap().enabled);
}

#[test]
fn elevated_restart_restores_tabs_and_explains_original_hkcu() {
    let fixture = Fixture::new();
    let mut options = fixture.options();
    options.sid = "S-1-5-21-999-999-999-500".into();
    options.initial = GuiOptions {
        tabs: vec![r"HKCU\Software".into(), r"HKCU\Software\Fixture".into()],
        original_sid: Some(SID.into()),
        ..Default::default()
    };
    options.privilege = PrivilegeLevel::Admin;
    let (app, state) = AppController::new(&fixture.router, options).unwrap();
    assert_eq!(state.tabs.len(), 2);
    assert_eq!(state.tabs[0].path, r"HKEY_CURRENT_USER\Software");
    assert!(
        state
            .info_bar
            .as_ref()
            .unwrap()
            .message
            .contains(&format!(r"HKU\{SID}"))
    );
    assert_eq!(app.original_sid(), SID);

    // Same-account UAC elevation restores tabs without redirecting HKCU or showing the banner.
    let same_fixture = Fixture::new();
    let mut same_options = same_fixture.options();
    same_options.initial = GuiOptions {
        tabs: vec![r"HKCU\Software".into(), r"HKCU\Software\Fixture".into()],
        original_sid: Some(SID.to_ascii_lowercase()),
        ..Default::default()
    };
    same_options.privilege = PrivilegeLevel::Admin;
    let (same_app, same_state) = AppController::new(&same_fixture.router, same_options).unwrap();
    assert_eq!(same_state.tabs.len(), 2);
    assert_eq!(same_state.tabs[0].path, r"HKEY_CURRENT_USER\Software");
    assert!(same_state.info_bar.is_none());
    assert_eq!(same_app.original_sid(), SID);
}

#[test]
fn restricted_host_modes_cannot_enable_mcp() {
    use regis_core::model::BackendMode;
    for (privilege, mode, remote) in [
        (PrivilegeLevel::Standard, BackendMode::NativeNt, false),
        (PrivilegeLevel::Standard, BackendMode::OfflineHive, false),
        (PrivilegeLevel::Standard, BackendMode::Win32, true),
    ] {
        let fixture = Fixture::new();
        let mut options = fixture.options();
        options.privilege = privilege;
        options.mcp.admin_opt_in = true;
        options.mcp.runtime.backend_mode = mode;
        options.mcp.runtime.remote_registry = remote;
        options.start_http = true;
        let (mut app, mut state) = AppController::new(&fixture.router, options).unwrap();
        app.dispatch(&mut state, UiCommand::ToggleMcp);
        assert!(!state.mcp_connected);
        assert!(!app.mcp_server().tools().boundary_state().unwrap().enabled);
        assert!(
            app.mcp_server()
                .tools()
                .execute("test", "reg_list_values", json!({"path": path()}))
                .is_err()
        );
        assert_eq!(
            fixture
                .memory
                .read_value(&path(), &value(0).name)
                .unwrap()
                .data,
            RegValueData::Dword(1)
        );
    }
}
