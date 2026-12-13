#![cfg(windows)]
mod common;
use common::*;
use std::{
    sync::{Arc, mpsc},
    time::Duration,
};
#[test]
fn audit_append_wakes_without_ui_polling() {
    let directory = Directory::new();
    let audit =
        regis_mcp::AuditLog::open(&directory.0, regis_mcp::RotationConfig::default()).unwrap();
    let wake = regis_app::wake::Wake::default();
    let (tx, rx) = mpsc::channel();
    wake.connect(move || {
        tx.send(()).unwrap();
        Ok(())
    })
    .unwrap();
    rx.recv().unwrap();
    let mut watcher = regis_app::platform::DirectoryWake::start(&directory.0, wake).unwrap();
    std::thread::sleep(Duration::from_millis(50));
    audit
        .append(&regis_mcp::McpAuditEntry::new(
            "test",
            "test",
            regis_mcp::AuditStatus::Started,
        ))
        .unwrap();
    rx.recv_timeout(Duration::from_secs(5)).unwrap();
    watcher.stop().unwrap();
}
fn assert_pipe_identity_and_dacl(pipe: &std::fs::File, expected_session: u32) {
    use std::{os::windows::io::AsRawHandle, ptr};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::{
            Authorization::{
                ConvertSecurityDescriptorToStringSecurityDescriptorW, GetSecurityInfo,
                SE_KERNEL_OBJECT,
            },
            DACL_SECURITY_INFORMATION,
        },
        System::Pipes::GetNamedPipeServerSessionId,
    };
    let mut session = 0;
    assert_ne!(
        unsafe { GetNamedPipeServerSessionId(pipe.as_raw_handle(), &mut session) },
        0
    );
    assert_eq!(session, expected_session);
    let mut descriptor = ptr::null_mut();
    assert_eq!(
        unsafe {
            GetSecurityInfo(
                pipe.as_raw_handle(),
                SE_KERNEL_OBJECT,
                DACL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut descriptor,
            )
        },
        0
    );
    let mut sddl = ptr::null_mut();
    let mut length = 0;
    assert_ne!(
        unsafe {
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor,
                1,
                DACL_SECURITY_INFORMATION,
                &mut sddl,
                &mut length,
            )
        },
        0
    );
    let text = String::from_utf16(unsafe { std::slice::from_raw_parts(sddl, length as usize - 1) })
        .unwrap();
    unsafe {
        LocalFree(sddl.cast());
        LocalFree(descriptor);
    }
    let sid = regis_app::platform::current_sid().unwrap();
    let expected_trustee = if sid.ends_with("-500") {
        "LA"
    } else {
        sid.as_str()
    };
    assert_eq!(text.matches("(A;").count(), 1, "{text}");
    assert!(text.contains(expected_trustee), "{text}");
}

#[test]
fn native_current_sid_and_uac_quoting_preserve_identity() {
    let sid = regis_app::platform::current_sid().unwrap();
    assert!(sid.starts_with("S-1-"));
    assert_eq!(
        regis_app::platform::quote(std::ffi::OsStr::new("a b\\"))
            .to_str()
            .unwrap(),
        "\"a b\\\\\""
    );
}
#[test]
fn pipe_service_starts_and_stops_without_idle_polling() {
    let fixture = Fixture::new();
    regis_core::RegBackend::set_value(
        fixture.memory.as_ref(),
        &path(),
        &regis_core::tx::RawValue {
            name: "Payload".encode_utf16().collect(),
            data: regis_core::RegValueData::Binary(vec![255; 300_000]),
        },
    )
    .unwrap();
    let (app, _state) = fixture.controller();
    let wake = regis_app::wake::Wake::default();
    wake.connect(|| Ok(())).unwrap();
    let mut service =
        regis_app::stdio::pipe::PipeService::start(Arc::clone(&app.mcp_server()), wake.clone())
            .unwrap();
    use std::{
        io::{Read, Write},
        process::{Command, Stdio},
    };
    let mut session = 0;
    assert_ne!(
        unsafe {
            windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId(
                std::process::id(),
                &mut session,
            )
        },
        0
    );
    let pipe_name = format!(
        r"\\.\pipe\Regis-{}-{session}",
        regis_app::platform::current_sid().unwrap()
    );
    let mut connection = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&pipe_name)
        .unwrap();
    assert_pipe_identity_and_dacl(&connection, session);
    let oversized = vec![b'x'; 1_048_577];
    let _ = connection.write_all(&oversized);
    let mut reply = Vec::new();
    let _ = connection.read_to_end(&mut reply);
    drop(connection);
    assert!(!service.is_finished());
    let pipe_name = regis_app::platform::wide(std::ffi::OsStr::new(&pipe_name));
    assert_ne!(
        unsafe { windows_sys::Win32::System::Pipes::WaitNamedPipeW(pipe_name.as_ptr(), 5000) },
        0
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_regis"))
        .args(["mcp", "--stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for request in [
        serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"pipe-test","version":"1"}}}),
        serde_json::json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"reg_list_values","arguments":{"path":r"HKCU\Software\Fixture"}}}),
    ] {
        writeln!(input, "{request}").unwrap();
    }
    drop(input);
    let result = child.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let text = String::from_utf8(result.stdout).unwrap();
    assert!(text.len() > 1_048_576);
    let responses: Vec<serde_json::Value> = text
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(responses.len(), 2);
    assert_eq!(responses[1]["result"]["isError"], false);
    assert_eq!(
        responses[1]["result"]["structuredContent"]["data"][0]["name"],
        serde_json::json!(value(0).name)
    );
    service.stop().unwrap();
    for _ in 0..10 {
        let mut service =
            regis_app::stdio::pipe::PipeService::start(app.mcp_server(), wake.clone()).unwrap();
        service.stop().unwrap();
    }
}

#[test]
fn real_win32_wow64_switch_and_hklm_privilege_gate() {
    use regis_app::{
        backend::BackendRouter,
        controller::{AppController, ControllerOptions},
    };
    use regis_backend::Win32Backend;
    use regis_core::model::PrivilegeLevel;
    use regis_d2d::ui::UiCommand;

    let directory = Directory::new();
    let router = Arc::new(BackendRouter::new(Arc::new(Win32Backend::new())));
    let sid = regis_app::platform::current_sid().unwrap();

    // Standard user: HKEY_LOCAL_MACHINE is locked in tree; switching 64<->32 on readable roots has 0 errors.
    let (mut std_app, mut std_state) = AppController::new(
        &router,
        ControllerOptions {
            privilege: PrivilegeLevel::Standard,
            sid: sid.clone(),
            directory: directory.0.join("std"),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(std_state.toasts.is_empty(), "{:?}", std_state.toasts);
    let hklm = std_state
        .tree_nodes
        .iter()
        .find(|n| n.path == "HKEY_LOCAL_MACHINE")
        .expect("HKLM root");
    assert!(hklm.restricted);
    assert!(!hklm.expandable());

    for root in [
        "HKEY_CLASSES_ROOT",
        "HKEY_CURRENT_USER",
        "HKEY_CURRENT_CONFIG",
        r"HKEY_CURRENT_USER\Software",
    ] {
        std_app.dispatch(&mut std_state, UiCommand::Navigate(root.into()));
        assert!(std_state.key_load_error.is_none(), "{root}");
        std_app.dispatch(&mut std_state, UiCommand::ToggleMirrorWow64);
        assert!(std_state.view_32);
        assert!(std_state.key_load_error.is_none(), "{root} (32)");
        assert!(
            std_state.toasts.is_empty(),
            "{root} (32): {:?}",
            std_state.toasts
        );
        std_app.dispatch(&mut std_state, UiCommand::ToggleMirrorWow64);
        assert!(!std_state.view_32);
        assert!(std_state.key_load_error.is_none(), "{root} (64)");
        assert!(
            std_state.toasts.is_empty(),
            "{root} (64): {:?}",
            std_state.toasts
        );
    }

    // Admin privilege: HKEY_LOCAL_MACHINE is unlocked and expandable; switching 64<->32 on all roots has 0 errors.
    let (mut admin_app, mut admin_state) = AppController::new(
        &router,
        ControllerOptions {
            privilege: PrivilegeLevel::Admin,
            sid,
            directory: directory.0.join("admin"),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(admin_state.toasts.is_empty(), "{:?}", admin_state.toasts);
    let hklm = admin_state
        .tree_nodes
        .iter()
        .find(|n| n.path == "HKEY_LOCAL_MACHINE")
        .expect("HKLM root");
    assert!(!hklm.restricted);
    assert!(hklm.expandable());

    for root in [
        "HKEY_CLASSES_ROOT",
        "HKEY_CURRENT_USER",
        "HKEY_LOCAL_MACHINE",
        "HKEY_CURRENT_CONFIG",
    ] {
        admin_app.dispatch(&mut admin_state, UiCommand::ExpandTreeNode(root.into()));
        admin_app.dispatch(&mut admin_state, UiCommand::Navigate(root.into()));
        assert!(admin_state.key_load_error.is_none(), "{root}");
        admin_app.dispatch(&mut admin_state, UiCommand::ToggleMirrorWow64);
        assert!(admin_state.key_load_error.is_none(), "{root} (32)");
        assert!(
            admin_state.toasts.is_empty(),
            "{root} (32): {:?}",
            admin_state.toasts
        );
        admin_app.dispatch(&mut admin_state, UiCommand::ToggleMirrorWow64);
        assert!(admin_state.key_load_error.is_none(), "{root} (64)");
        assert!(
            admin_state.toasts.is_empty(),
            "{root} (64): {:?}",
            admin_state.toasts
        );
    }
}

#[cfg(windows)]
#[test]
fn elevated_session_banner_and_privilege_feedback_are_localized() {
    use regis_app::{
        backend::BackendRouter,
        cli::GuiOptions,
        controller::{AppController, ControllerOptions},
    };
    use regis_backend::Win32Backend;
    use regis_core::model::PrivilegeLevel;
    use regis_d2d::ui::UiCommand;

    let directory = Directory::new();
    let router = Arc::new(BackendRouter::new(Arc::new(Win32Backend::new())));
    let original_sid = "S-1-5-21-100-200-300-1000".to_string();
    let admin_sid = "S-1-5-21-100-200-300-500".to_string();

    // Same-account UAC split-token elevation (case-insensitive SID match) must NOT redirect HKCU
    // or show the cross-account warning banner.
    let (same_app, same_state) = AppController::new(
        &router,
        ControllerOptions {
            initial: GuiOptions {
                original_sid: Some(original_sid.to_ascii_lowercase()),
                ..Default::default()
            },
            privilege: PrivilegeLevel::Admin,
            sid: original_sid.clone(),
            directory: directory.0.join("elevated-same-sid"),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(same_app.original_sid(), original_sid);
    assert!(
        same_state.info_bar.is_none(),
        "same-account elevation should not show HKCU redirect banner: {:?}",
        same_state.info_bar
    );

    // Cross-account Over-the-Shoulder UAC elevation must redirect HKCU to original_sid and show banner.
    let (mut app, mut state) = AppController::new(
        &router,
        ControllerOptions {
            initial: GuiOptions {
                original_sid: Some(original_sid.clone()),
                ..Default::default()
            },
            privilege: PrivilegeLevel::Admin,
            sid: admin_sid,
            directory: directory.0.join("elevated-cross-sid"),
            ..Default::default()
        },
    )
    .unwrap();

    assert_eq!(app.original_sid(), original_sid);
    let banner = state.info_bar.as_ref().expect("elevated info bar");
    assert_eq!(
        banner.message,
        format!(
            "管理员会话：当前 HKCU 仍指向原用户（HKU\\{original_sid}），而非管理员账户的 HKCU。"
        )
    );

    app.dispatch(&mut state, UiCommand::SetPrivilege(PrivilegeLevel::Admin));
    assert!(app.drain_host_actions().is_empty());
    assert!(
        state
            .toasts
            .iter()
            .any(|t| t.message == "当前已处于管理员权限"),
        "{:?}",
        state.toasts
    );

    state.toasts.clear();
    app.dispatch(
        &mut state,
        UiCommand::SetPrivilege(PrivilegeLevel::Standard),
    );
    assert!(
        state
            .toasts
            .iter()
            .any(|t| t.message.contains("以标准用户身份重新启动")),
        "{:?}",
        state.toasts
    );
}
