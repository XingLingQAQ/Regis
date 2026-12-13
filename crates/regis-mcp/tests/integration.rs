#[path = "cases/round2.rs"]
mod round2;
mod support;

use regis_core::{
    CanonicalRoot, RegBackend, RegReadBackend, RegValueData, RegView,
    journal::Journal,
    model::{BackendMode, PrivilegeLevel},
    path::PathResolver,
    pipeline::{DefaultCallerPolicy, WritePipeline},
    shield::Shield,
};
use regis_mcp::{
    AuditLog, AuditStatus, ItemDecision, ItemStatus, McpConfig, McpError, RotationConfig,
    StreamableHttpServer, client_configs,
    policy::{AllowlistEntry, ApprovalPolicy},
    protocol::PROTOCOL_VERSION,
    run_stdio,
};
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, Cursor, Read, Write},
    net::{SocketAddr, TcpStream},
    path::Path,
    sync::atomic::Ordering,
    thread,
    time::{Duration, SystemTime},
};
use support::*;

fn selected(index: usize) -> ItemDecision {
    ItemDecision {
        index,
        selected: true,
        i_have_confirmed: false,
    }
}

#[test]
fn defaults_and_all_twelve_independent_tool_switches() {
    let fixture = Fixture::new(McpConfig::default());
    assert_eq!(fixture.tools.definitions().unwrap().len(), 9);
    for tool in ["reg_write_value", "reg_delete", "reg_propose_changes"] {
        assert!(matches!(
            fixture.execute(tool, json!({})),
            Err(McpError::UnknownTool(_))
        ));
    }
    fixture.policy.replace(writable()).unwrap();
    assert_eq!(fixture.tools.definitions().unwrap().len(), 12);
    for name in regis_mcp::tools::TOOL_NAMES {
        let mut config = writable();
        match name {
            "reg_list_keys" => config.tools.reg_list_keys = false,
            "reg_list_values" => config.tools.reg_list_values = false,
            "reg_read_value" => config.tools.reg_read_value = false,
            "reg_get_key_meta" => config.tools.reg_get_key_meta = false,
            "reg_search" => config.tools.reg_search = false,
            "reg_snapshot" => config.tools.reg_snapshot = false,
            "reg_diff" => config.tools.reg_diff = false,
            "reg_explain_key" => config.tools.reg_explain_key = false,
            "reg_export_patch" => config.tools.reg_export_patch = false,
            "reg_propose_changes" => config.tools.reg_propose_changes = false,
            "reg_write_value" => config.tools.reg_write_value = false,
            "reg_delete" => config.tools.reg_delete = false,
            _ => unreachable!(),
        }
        fixture.policy.replace(config).unwrap();
        assert_eq!(fixture.tools.definitions().unwrap().len(), 11);
        assert!(matches!(
            fixture.execute(name, json!({})),
            Err(McpError::UnknownTool(_))
        ));
    }
}

#[test]
fn runtime_boundary_transitions_revoke_existing_sessions() {
    let fixture = Fixture::new(McpConfig::default());
    ready(&fixture.server);
    let mut config = McpConfig::default();
    config.runtime.privilege = PrivilegeLevel::Admin;
    fixture.policy.replace(config.clone()).unwrap();
    assert!(
        fixture
            .execute("reg_list_values", json!({"path": path()}))
            .is_err()
    );
    assert!(!fixture.tools.boundary_state().unwrap().admin_mcp_active);
    config.admin_opt_in = true;
    fixture.policy.replace(config.clone()).unwrap();
    assert!(fixture.tools.boundary_state().unwrap().admin_mcp_active);
    let response = fixture
        .server
        .handle_value(call("reg_get_key_meta", json!({"path": path()})))
        .unwrap()
        .unwrap();
    assert_eq!(response["result"]["_meta"]["admin_mcp_active"], true);
    assert_eq!(
        response["result"]["structuredContent"]["admin_mcp_active"],
        true
    );
    for (privilege, mode, remote) in [
        (PrivilegeLevel::Standard, BackendMode::NativeNt, false),
        (PrivilegeLevel::Standard, BackendMode::OfflineHive, false),
        (PrivilegeLevel::Standard, BackendMode::Win32, true),
    ] {
        config.runtime.privilege = privilege;
        config.runtime.backend_mode = mode;
        config.runtime.remote_registry = remote;
        fixture.policy.replace(config.clone()).unwrap();
        assert!(!fixture.tools.boundary_state().unwrap().enabled);
        assert!(fixture.tools.definitions().is_err());
        assert!(
            fixture
                .server
                .handle_value(call("reg_list_values", json!({"path": path()})))
                .unwrap()
                .unwrap()
                .get("error")
                .is_some()
        );
        assert!(
            StreamableHttpServer::bind(fixture.server.clone(), "127.0.0.1:0".parse().unwrap())
                .is_err()
        );
    }
    assert!(fixture.audit_entries().iter().any(|e| e.admin_mcp_active));
}

#[test]
fn hard_blocks_are_not_queued_under_any_approval_policy() {
    let fixture = Fixture::new(writable());
    for policy in [
        ApprovalPolicy::ReadOnly,
        ApprovalPolicy::HumanInTheLoop,
        ApprovalPolicy::AllowlistAutoApprove,
    ] {
        let mut config = writable();
        config.policy = policy;
        config.write_blocked.push(user_path(r"Software\Forbidden"));
        fixture.policy.replace(config).unwrap();
        for text in [
            r"HKLM\SAM",
            r"HKLM\SECURITY",
            r"HKLM\SYSTEM\Unlisted",
            r"HKLM\SYSTEM",
            r"HKLM",
            r"HKLM\SOFTWARE\WOW6432Node\Microsoft\Windows NT\CurrentVersion\Winlogon",
            r"HKLM\SOFTWARE\Microsoft\Windows Defender",
            r"HKLM\BCD00000000",
            r"HKLM\SYSTEM\ControlSet002\Services",
            r"HKCC\Child",
            r"\REGISTRY\MACHINE\Software\Acme",
            r"OFFLINE\Mounted\Software",
            r"HKCU\Software\Regis",
            r"HKCU\Software\WOW6432Node\Regis\Allowlist",
            r"HKCU\Software\Forbidden\Child",
            r"HKCU\Software",
        ] {
            let mut args = write_args("Count", 4);
            args["path"] = json!(text);
            assert!(
                fixture.execute("reg_write_value", args).is_err(),
                "{policy:?} {text}"
            );
        }
        assert!(fixture.tools.approval_hub().proposals().unwrap().is_empty());
    }
    let mut remote = path();
    remote.root = CanonicalRoot::Remote {
        machine: "pc".into(),
        machine_guid: "id".into(),
        root: regis_core::RemoteRoot::Hklm,
    };
    assert!(
        fixture
            .execute("reg_list_keys", json!({"path": remote}))
            .is_err()
    );
    assert!(fixture.backend.reads.lock().unwrap().is_empty());
}

#[test]
fn no_reg_link_acl_config_or_approval_argument_bypasses() {
    let fixture = Fixture::new(writable());
    let mut link = write_args("SymbolicLinkValue", 1);
    link["type_code"] = json!(6);
    assert!(fixture.execute("reg_write_value", link).is_err());
    for op in ["set_acl", "create_link", "approve", "set_allowlist"] {
        assert!(
            fixture
                .execute(
                    "reg_propose_changes",
                    json!({"changes": [{"op": op, "path": path()}]})
                )
                .is_err()
        );
    }
    for field in [
        "approval",
        "confirmation",
        "human_approval",
        "allow_lossy_undo",
    ] {
        let mut args = write_args("Count", 2);
        args[field] = json!(true);
        assert!(matches!(
            fixture.execute("reg_write_value", args),
            Err(McpError::InvalidParams(_))
        ));
    }
    assert!(fixture.tools.approval_hub().proposals().unwrap().is_empty());
    assert_eq!(fixture.backend.writes.load(Ordering::SeqCst), 0);
}

#[test]
fn reads_reject_sensitive_scopes_before_backend_access() {
    let mut config = McpConfig::default();
    config.ai_unreadable.push(user_path(r"Software\Acme\Child"));
    let fixture = Fixture::new(config);
    for text in [
        r"HKLM\SAM",
        r"hklm\security\Policy",
        r"HKCU\Software\Acme\Child",
        r"HKCU\Software\WOW6432Node\Acme\Child",
    ] {
        for tool in [
            "reg_list_keys",
            "reg_list_values",
            "reg_get_key_meta",
            "reg_snapshot",
            "reg_explain_key",
            "reg_export_patch",
        ] {
            assert!(
                matches!(
                    fixture.execute(tool, json!({"path": text, "view": "Bits32"})),
                    Err(McpError::Denied(_))
                ),
                "{tool} {text}"
            );
        }
    }
    assert!(fixture.backend.reads.lock().unwrap().is_empty());
    for tool in ["reg_snapshot", "reg_export_patch"] {
        assert!(matches!(
            fixture.execute(tool, json!({"path": path()})),
            Err(McpError::Denied(_))
        ));
    }
    assert!(
        fixture
            .execute("reg_search", json!({"path": path(), "query": "hello"}))
            .is_err()
    );
    let keys = fixture
        .execute("reg_list_keys", json!({"path": path()}))
        .unwrap();
    assert!(keys["keys"].as_array().unwrap().is_empty());
}

#[test]
fn secrets_are_redacted_across_reads_search_snapshots_diff_and_export() {
    let fixture = Fixture::new(writable());
    let names = [
        "DefaultPassword",
        "AltDefaultPassword",
        "password",
        "passwd",
        "secret",
        "accessTOKEN",
        "ApiKey",
        "api_key",
    ];
    let secret = "synthetic-secret-needle";
    for name in names {
        fixture
            .backend
            .set_value(
                &path(),
                &regis_core::tx::RawValue {
                    name: units(name),
                    data: RegValueData::string(secret),
                },
            )
            .unwrap();
        let value = fixture
            .execute(
                "reg_read_value",
                json!({"path": path(), "value_name": name}),
            )
            .unwrap();
        assert_eq!(value["data"], "<已隐藏>");
    }
    let values = fixture
        .execute("reg_list_values", json!({"path": path()}))
        .unwrap();
    assert!(!values.to_string().contains(secret));
    let hits = fixture
        .execute("reg_search", json!({"path": path(), "query": secret}))
        .unwrap();
    assert!(hits["hits"].as_array().unwrap().is_empty());
    let first = fixture
        .execute("reg_snapshot", json!({"path": path()}))
        .unwrap();
    fixture
        .backend
        .set_value(
            &path(),
            &regis_core::tx::RawValue {
                name: units("secret"),
                data: RegValueData::string("changed-secret"),
            },
        )
        .unwrap();
    let second = fixture
        .execute("reg_snapshot", json!({"path": path()}))
        .unwrap();
    let difference = fixture
        .execute(
            "reg_diff",
            json!({"before": first["snapshot_id"], "after": second["snapshot_id"]}),
        )
        .unwrap();
    assert!(difference["changes"].as_array().unwrap().is_empty());
    let patch = fixture
        .execute("reg_export_patch", json!({"path": path()}))
        .unwrap();
    assert_eq!(patch["format"], "regis.patch.v1");
    assert_eq!(patch["omitted"].as_array().unwrap().len(), names.len());
    assert_eq!(patch["applied"], false);
    let audit = fs::read_to_string(fixture.directory.0.join("audit/mcp.jsonl")).unwrap();
    assert!(!audit.contains(secret));
    assert!(!audit.contains("changed-secret"));
    let mut config = writable();
    config.ai_unreadable.push(path());
    fixture.policy.replace(config).unwrap();
    assert!(
        fixture
            .execute(
                "reg_diff",
                json!({"before": first["snapshot_id"], "after": second["snapshot_id"]})
            )
            .is_err()
    );
}

#[test]
fn raw_utf16_and_view_identity_are_preserved() {
    let fixture = Fixture::new(McpConfig::default());
    let mut raw_path = path().join(&[0xDFFF]).unwrap();
    raw_path.view = RegView::Bits32;
    fixture.backend.insert(
        raw_path.clone(),
        vec![regis_core::tx::RawValue {
            name: vec![0xD800],
            data: RegValueData::from_raw(regis_core::RegType::Sz, vec![0, 216, 255]),
        }],
    );
    let value = fixture
        .execute(
            "reg_read_value",
            json!({"path": raw_path, "value_name": "`u{D800}"}),
        )
        .unwrap();
    assert_eq!(value["name"], json!([0xD800]));
    assert_eq!(value["data"], json!([0, 216, 255]));
    raw_path.view = RegView::Bits64;
    assert!(
        fixture
            .execute(
                "reg_read_value",
                json!({"path": raw_path, "value_name": "`u{D800}"})
            )
            .is_err()
    );
    let value = fixture
        .execute(
            "reg_read_value",
            json!({"path": r"HKCU\Software\Acme", "value_name": "Count"}),
        )
        .unwrap();
    assert_eq!(value["data"], json!([1, 0, 0, 0]));
}

#[test]
fn search_caps_results_and_traversal_without_secret_or_silent_fallbacks() {
    let fixture = Fixture::new(McpConfig::default());
    for i in 0..510 {
        fixture
            .backend
            .keys
            .lock()
            .unwrap()
            .get_mut(&path())
            .unwrap()
            .values
            .push(raw(&format!("Match{i}"), i));
    }
    let result = fixture
        .execute(
            "reg_search",
            json!({"path": path(), "query": "match", "limit": 500}),
        )
        .unwrap();
    assert_eq!(result["hits"].as_array().unwrap().len(), 500);
    assert_eq!(result["stopped_by"], "limit");
    assert!(
        fixture
            .execute(
                "reg_search",
                json!({"path": path(), "query": "x", "limit": 501})
            )
            .is_err()
    );
    let result = fixture
        .execute(
            "reg_search",
            json!({"path": path(), "query": "absent", "max_keys": 1}),
        )
        .unwrap();
    assert_eq!(result["visited_keys"], 1);
    assert_eq!(result["stopped_by"], "max_keys");
    fixture.backend.fail_reads.store(true, Ordering::SeqCst);
    assert!(matches!(
        fixture.execute("reg_read_value", json!({"path": path()})),
        Err(McpError::Backend(_))
    ));
}

#[test]
fn proposals_are_atomic_to_enqueue_bounded_and_never_write_directly() {
    let fixture = Fixture::new(writable());
    let change = json!({"op": "write_value", "path": path(), "value_name": "Count", "type_code": 4, "bytes": [2,0,0,0]});
    assert!(
        fixture
            .execute(
                "reg_propose_changes",
                json!({"changes": vec![change.clone(); 101]})
            )
            .is_err()
    );
    assert!(
        fixture
            .execute("reg_propose_changes", json!({"changes": []}))
            .is_err()
    );
    let forbidden = json!({"op": "delete_key", "path": "HKLM\\SYSTEM"});
    assert!(
        fixture
            .execute(
                "reg_propose_changes",
                json!({"changes": [change.clone(), forbidden]})
            )
            .is_err()
    );
    assert!(fixture.tools.approval_hub().proposals().unwrap().is_empty());
    let id = fixture.propose("reg_propose_changes", json!({"changes": vec![change; 100]}));
    assert_eq!(
        fixture.tools.approval_hub().proposals().unwrap()[0]
            .items
            .len(),
        100
    );
    assert_eq!(fixture.backend.writes.load(Ordering::SeqCst), 0);
    fixture.tools.approval_hub().reject(id).unwrap();
    fixture.tools.approval_hub().dismiss(id).unwrap();
    assert!(fixture.tools.approval_hub().proposals().unwrap().is_empty());
}

#[test]
fn selection_t1_checkbox_and_pipeline_journaling_are_bound_to_each_item() {
    let fixture = Fixture::new(writable());
    let t1 = user_path(r"Software\Microsoft\Windows\CurrentVersion\Run");
    fixture.backend.insert(t1.clone(), vec![raw("Program", 1)]);
    let id = fixture.propose("reg_propose_changes", json!({"changes": [
        {"op": "write_value", "path": path(), "value_name": "Count", "type_code": 4, "bytes": [2,0,0,0]},
        {"op": "write_value", "path": t1, "value_name": "Program", "type_code": 4, "bytes": [3,0,0,0]},
        {"op": "delete_value", "path": path(), "value_name": ""}
    ]}));
    let hub = fixture.tools.approval_hub();
    let proposals = hub.proposals().unwrap();
    assert_eq!(proposals[0].items[1].warning_color, Some("#DC2626"));
    assert_eq!(proposals[0].items[1].confirmation_label, Some("我已确认"));
    let journal = Journal::open(fixture.directory.0.join("undo")).unwrap();
    let mut pipeline = WritePipeline::new(
        fixture.backend.as_ref(),
        PathResolver {
            current_user_sid: "S-1-5-21-test".into(),
        },
        Shield::new(),
        &DefaultCallerPolicy,
        journal,
    );
    pipeline.set_read_only(false);
    assert!(
        hub.approve(id, "local-user", &[selected(0), selected(1)], &mut pipeline)
            .is_err()
    );
    assert_eq!(fixture.backend.writes.load(Ordering::SeqCst), 0);
    hub.approve(
        id,
        "local-user",
        &[
            selected(0),
            ItemDecision {
                i_have_confirmed: true,
                ..selected(1)
            },
            ItemDecision {
                index: 2,
                selected: false,
                i_have_confirmed: false,
            },
        ],
        &mut pipeline,
    )
    .unwrap();
    assert_eq!(pipeline.history().len(), 2);
    assert_eq!(
        fixture
            .backend
            .read_value(&path(), &units("Count"))
            .unwrap()
            .data,
        RegValueData::Dword(2)
    );
    let items = &hub.proposals().unwrap()[0].items;
    assert!(matches!(items[0].status, ItemStatus::Applied { .. }));
    assert_eq!(items[2].status, ItemStatus::Rejected);
    assert!(
        hub.approve(id, "local-user", &[selected(0)], &mut pipeline)
            .is_err()
    );
    assert!(
        fixture
            .audit_entries()
            .iter()
            .any(|e| e.status == AuditStatus::Applied && e.proposal_id == Some(id))
    );
}

#[test]
fn stale_value_and_descendant_changes_invalidate_approval() {
    for delete_tree in [false, true] {
        let fixture = Fixture::new(writable());
        let id = if delete_tree {
            fixture.propose("reg_delete", json!({"path": path()}))
        } else {
            fixture.propose("reg_write_value", write_args("Count", 2))
        };
        let changed = if delete_tree {
            path().join(&units("Child")).unwrap()
        } else {
            path()
        };
        fixture
            .backend
            .set_value(&changed, &raw("Count", 9))
            .unwrap();
        let journal = Journal::open(fixture.directory.0.join("undo")).unwrap();
        let mut pipeline = WritePipeline::new(
            fixture.backend.as_ref(),
            PathResolver {
                current_user_sid: "S-1-5-21-test".into(),
            },
            Shield::new(),
            &DefaultCallerPolicy,
            journal,
        );
        pipeline.set_read_only(false);
        assert!(
            fixture
                .tools
                .approval_hub()
                .approve(id, "human", &[selected(0)], &mut pipeline)
                .is_err()
        );
        assert_eq!(
            fixture.tools.approval_hub().proposals().unwrap()[0].items[0].status,
            ItemStatus::Stale
        );
        assert!(pipeline.history().is_empty());
    }
}

#[test]
fn allowlist_is_manual_expiring_t2_only_and_rechecked_at_execution() {
    let mut config = writable();
    config.policy = ApprovalPolicy::AllowlistAutoApprove;
    config.allowlist.push(
        AllowlistEntry::manually_added(
            path(),
            "local-user".into(),
            SystemTime::now() + Duration::from_secs(600),
        )
        .unwrap(),
    );
    let fixture = Fixture::new(config.clone());
    let id = fixture.propose("reg_write_value", write_args("Count", 2));
    assert!(fixture.tools.approval_hub().proposals().unwrap()[0].items[0].auto_eligible);
    assert_eq!(fixture.backend.writes.load(Ordering::SeqCst), 0);
    let journal = Journal::open(fixture.directory.0.join("undo")).unwrap();
    let mut pipeline = WritePipeline::new(
        fixture.backend.as_ref(),
        PathResolver {
            current_user_sid: "S-1-5-21-test".into(),
        },
        Shield::new(),
        &DefaultCallerPolicy,
        journal,
    );
    pipeline.set_read_only(false);
    config.allowlist[0].expires_at = SystemTime::now() - Duration::from_secs(1);
    fixture.policy.replace(config.clone()).unwrap();
    assert!(
        fixture
            .tools
            .approval_hub()
            .apply_auto_approved(id, &mut pipeline)
            .is_err()
    );
    config.allowlist[0].expires_at = SystemTime::now() + Duration::from_secs(600);
    fixture.policy.replace(config.clone()).unwrap();
    fixture
        .tools
        .approval_hub()
        .apply_auto_approved(id, &mut pipeline)
        .unwrap();
    let t1 = user_path("Environment");
    fixture.backend.insert(t1.clone(), vec![]);
    config.allowlist.push(
        AllowlistEntry::manually_added(
            t1.clone(),
            "human".into(),
            SystemTime::now() + Duration::from_secs(600),
        )
        .unwrap(),
    );
    fixture.policy.replace(config).unwrap();
    let mut args = write_args("Count", 2);
    args["path"] = json!(t1);
    let t1_id = fixture.propose("reg_write_value", args);
    assert!(
        fixture
            .tools
            .approval_hub()
            .apply_auto_approved(t1_id, &mut pipeline)
            .is_err()
    );
    assert!(!fixture.tools.approval_hub().proposals().unwrap()[1].items[0].auto_eligible);
}

#[test]
fn readonly_and_revoked_tool_are_rechecked_after_enqueue() {
    for revoke_tool in [false, true] {
        let fixture = Fixture::new(writable());
        let id = fixture.propose("reg_write_value", write_args("Count", 2));
        let mut config = writable();
        if revoke_tool {
            config.tools.reg_write_value = false;
        } else {
            config.read_only = true;
        }
        fixture.policy.replace(config).unwrap();
        let journal = Journal::open(fixture.directory.0.join("undo")).unwrap();
        let mut pipeline = WritePipeline::new(
            fixture.backend.as_ref(),
            PathResolver {
                current_user_sid: "S-1-5-21-test".into(),
            },
            Shield::new(),
            &DefaultCallerPolicy,
            journal,
        );
        pipeline.set_read_only(false);
        assert!(
            fixture
                .tools
                .approval_hub()
                .approve(id, "human", &[selected(0)], &mut pipeline)
                .is_err()
        );
        assert_eq!(fixture.backend.writes.load(Ordering::SeqCst), 0);
    }
}

#[test]
fn subtree_delete_limit_is_exact() {
    let fixture = Fixture::new(writable());
    for i in 0..98 {
        fixture
            .backend
            .insert(path().join(&units(&format!("K{i}"))).unwrap(), vec![]);
    }
    let id = fixture.propose("reg_delete", json!({"path": path()}));
    fixture.tools.approval_hub().reject(id).unwrap();
    fixture
        .backend
        .insert(path().join(&units("TooMany")).unwrap(), vec![]);
    assert!(matches!(
        fixture.execute("reg_delete", json!({"path": path()})),
        Err(McpError::Limit(_))
    ));
}

#[test]
fn snapshots_enforce_key_and_byte_caps() {
    let fixture = Fixture::new(McpConfig::default());
    for i in 0..9999 {
        fixture
            .backend
            .insert(path().join(&units(&format!("K{i}"))).unwrap(), vec![]);
    }
    assert!(matches!(
        fixture.execute("reg_snapshot", json!({"path": path()})),
        Err(McpError::Limit(_))
    ));
    fixture
        .backend
        .keys
        .lock()
        .unwrap()
        .retain(|p, _| *p == path() || !p.is_within(&path()));
    fixture
        .backend
        .keys
        .lock()
        .unwrap()
        .get_mut(&path())
        .unwrap()
        .values
        .push(regis_core::tx::RawValue {
            name: units("Large"),
            data: RegValueData::Binary(vec![255; 16 * 1024 * 1024]),
        });
    assert!(matches!(
        fixture.execute("reg_snapshot", json!({"path": path()})),
        Err(McpError::Limit(_))
    ));
}

#[test]
fn stdio_lifecycle_ids_errors_and_notifications() {
    let fixture = Fixture::new(writable());
    let mut notification = call("reg_write_value", write_args("Count", 2));
    notification.as_object_mut().unwrap().remove("id");
    let input = [
        initialize("Claude Code"),
        initialized(),
        call("reg_list_values", json!({"path": path()})),
        notification,
    ]
    .iter()
    .map(Value::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let mut output = vec![];
    run_stdio(&fixture.server, Cursor::new(input), &mut output).unwrap();
    let responses: Vec<Value> = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(responses.len(), 2);
    assert_eq!(responses[0]["result"]["protocolVersion"], PROTOCOL_VERSION);
    assert_eq!(responses[1]["id"], 7);
    assert_eq!(
        responses[1]["result"]["structuredContent"]["untrusted"],
        true
    );
    assert!(fixture.tools.approval_hub().proposals().unwrap().is_empty());
    for value in [
        json!([]),
        json!([{"jsonrpc":"2.0","id":1,"method":"ping"}]),
        json!({"jsonrpc":"1.0","id":1,"method":"ping"}),
        json!({"jsonrpc":"2.0","id":null,"method":"ping"}),
    ] {
        assert_eq!(
            fixture.server.handle_value(value).unwrap().unwrap()["error"]["code"],
            -32600
        );
    }
    assert_eq!(
        fixture.server.handle_json("{").unwrap().unwrap()["error"]["code"],
        -32700
    );
    assert_eq!(
        fixture
            .server
            .handle_value(call("unknown", json!({})))
            .unwrap()
            .unwrap()["error"]["code"],
        -32602
    );
    assert!(
        fixture
            .audit_entries()
            .iter()
            .any(|e| e.action == "invalid_json")
    );
}

#[test]
fn stdio_io_errors_and_oversize_messages_propagate() {
    let fixture = Fixture::new(McpConfig::default());
    struct Broken;
    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    assert!(run_stdio(&fixture.server, Cursor::new(b"{}\n"), Broken).is_err());
    assert!(matches!(
        run_stdio(
            &fixture.server,
            Cursor::new(vec![b' '; 1024 * 1024 + 1]),
            vec![]
        ),
        Err(McpError::Limit(_))
    ));
}

#[test]
fn audit_is_persistent_rotated_exclusive_and_not_an_ai_tool() {
    let directory = Directory::new();
    let rotation = RotationConfig {
        max_bytes: 512,
        retained_files: 2,
    };
    {
        let log = AuditLog::open(&directory.0, rotation).unwrap();
        assert!(AuditLog::open(&directory.0, rotation).is_err());
        for _ in 0..10 {
            log.append(&regis_mcp::McpAuditEntry::new(
                "client",
                "read",
                AuditStatus::Completed,
            ))
            .unwrap();
        }
    }
    assert!(directory.0.join("mcp.1.jsonl").is_file());
    assert!(directory.0.join("mcp.2.jsonl").is_file());
    assert!(!directory.0.join("mcp.3.jsonl").exists());
    for name in ["mcp.jsonl", "mcp.1.jsonl", "mcp.2.jsonl"] {
        for line in fs::read_to_string(directory.0.join(name)).unwrap().lines() {
            serde_json::from_str::<regis_mcp::McpAuditEntry>(line).unwrap();
        }
    }
    let log = AuditLog::open(&directory.0, rotation).unwrap();
    log.append(&regis_mcp::McpAuditEntry::new(
        "client",
        "reopened",
        AuditStatus::Completed,
    ))
    .unwrap();
    let fixture = Fixture::new(writable());
    for tool in [
        "clear_audit",
        "configure",
        "approve",
        "llm_chat",
        "set_api_key",
    ] {
        assert!(matches!(
            fixture.execute(tool, json!({})),
            Err(McpError::UnknownTool(_))
        ));
    }
}

#[test]
fn corrupt_audit_is_not_silently_repaired_or_appended() {
    for bytes in [b"{".as_slice(), b"not-json\n".as_slice()] {
        let directory = Directory::new();
        fs::write(directory.0.join("mcp.jsonl"), bytes).unwrap();
        assert!(AuditLog::open(&directory.0, RotationConfig::default()).is_err());
        assert_eq!(fs::read(directory.0.join("mcp.jsonl")).unwrap(), bytes);
    }
}

#[test]
fn pipeline_failure_is_terminal_and_keeps_the_recovery_journal() {
    let fixture = Fixture::new(writable());
    let id = fixture.propose("reg_write_value", write_args("Count", 2));
    fixture.backend.fail_writes.store(true, Ordering::SeqCst);
    let journal = Journal::open(fixture.directory.0.join("undo")).unwrap();
    let mut pipeline = WritePipeline::new(
        fixture.backend.as_ref(),
        PathResolver {
            current_user_sid: "S-1-5-21-test".into(),
        },
        Shield::new(),
        &DefaultCallerPolicy,
        journal,
    );
    pipeline.set_read_only(false);
    assert!(
        fixture
            .tools
            .approval_hub()
            .approve(id, "human", &[selected(0)], &mut pipeline)
            .is_err()
    );
    assert_eq!(
        fixture.tools.approval_hub().proposals().unwrap()[0].items[0].status,
        ItemStatus::Failed
    );
    assert!(pipeline.journal().pending().is_some());
    assert_eq!(
        fixture
            .backend
            .read_value(&path(), &units("Count"))
            .unwrap()
            .data,
        RegValueData::Dword(1)
    );
    assert!(
        fixture
            .tools
            .approval_hub()
            .approve(id, "human", &[selected(0)], &mut pipeline)
            .is_err()
    );
}

#[test]
fn metadata_annotations_export_and_snapshot_release_are_read_only() {
    let fixture = Fixture::new(McpConfig::default());
    let metadata = fixture
        .execute("reg_get_key_meta", json!({"path": path()}))
        .unwrap();
    assert_eq!(metadata["value_count"], 2);
    assert!(
        fixture
            .audit_entries()
            .iter()
            .any(|entry| entry.action == "reg_get_key_meta"
                && entry.status == AuditStatus::Completed
                && entry.paths == vec![path()])
    );
    let notes = fixture
        .execute(
            "reg_explain_key",
            json!({"path": r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run"}),
        )
        .unwrap();
    assert_eq!(notes["notes"][0]["name"], "Run");
    let first = fixture
        .execute("reg_snapshot", json!({"path": path()}))
        .unwrap()["snapshot_id"]
        .as_u64()
        .unwrap();
    fixture
        .backend
        .set_value(&path(), &raw("Count", 8))
        .unwrap();
    let second = fixture
        .execute("reg_snapshot", json!({"path": path()}))
        .unwrap()["snapshot_id"]
        .as_u64()
        .unwrap();
    let difference = fixture
        .execute("reg_diff", json!({"before": first, "after": second}))
        .unwrap();
    assert_eq!(difference["changes"].as_array().unwrap().len(), 1);
    let writes = fixture.backend.writes.load(Ordering::SeqCst);
    let exported = fixture
        .execute("reg_export_patch", json!({"path": path()}))
        .unwrap();
    assert!(
        exported["operations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|op| op["value_name"] == "Count" && op["bytes"] == json!([8, 0, 0, 0]))
    );
    assert_eq!(fixture.backend.writes.load(Ordering::SeqCst), writes);
    fixture.tools.release_snapshot(first).unwrap();
    assert!(
        fixture
            .execute("reg_diff", json!({"before": first, "after": second}))
            .is_err()
    );
}

#[test]
fn generated_configs_launch_console_shim_not_gui_and_quote_paths() {
    let configs = client_configs(Path::new(r"C:\Program Files\Regis\regis.com")).unwrap();
    assert_eq!(configs.claude_code_json, configs.cursor_json);
    assert_eq!(
        configs.cursor_json["mcpServers"]["regis"]["command"],
        r"C:\Program Files\Regis\regis.com"
    );
    assert!(configs.claude_code_command.contains("--transport stdio"));
    assert!(configs.codex_cli_toml.starts_with("[mcp_servers.regis]\n"));
    assert!(
        configs
            .codex_cli_toml
            .contains(r#"command = "C:\\Program Files\\Regis\\regis.com""#)
    );
    assert!(client_configs(Path::new("regis.exe")).is_err());
    let quoted = client_configs(Path::new("C:/it's/regis.com")).unwrap();
    assert!(quoted.claude_code_command.contains("'C:/it''s/regis.com'"));
}

struct RunningHttp {
    address: SocketAddr,
    token: String,
    shutdown: regis_mcp::HttpShutdown,
    worker: thread::JoinHandle<regis_mcp::McpResult<()>>,
}
impl RunningHttp {
    fn new(fixture: &Fixture) -> Self {
        let http =
            StreamableHttpServer::bind(fixture.server.clone(), "127.0.0.1:0".parse().unwrap())
                .unwrap();
        let address = http.local_addr().unwrap();
        let token = http.bearer_token().to_owned();
        let shutdown = http.shutdown_handle();
        let worker = thread::spawn(move || http.run());
        Self {
            address,
            token,
            shutdown,
            worker,
        }
    }
    fn request(&self, request: String) -> (String, String) {
        let mut stream = TcpStream::connect(self.address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        let (head, body) = response.split_once("\r\n\r\n").unwrap();
        (head.into(), body.into())
    }
    fn send(
        &self,
        method: &str,
        target: &str,
        session: Option<&str>,
        body: Option<Value>,
        extra: &str,
    ) -> (String, String) {
        let body = body.map(|b| b.to_string()).unwrap_or_default();
        let session = session
            .map(|s| format!("Mcp-Session-Id: {s}\r\nMCP-Protocol-Version: {PROTOCOL_VERSION}\r\n"))
            .unwrap_or_default();
        self.request(format!("{method} {target} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nAccept: application/json, text/event-stream\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{session}{extra}\r\n{body}", self.address, self.token, body.len()))
    }
    fn init(&self, client: &str) -> String {
        let (head, body) = self.send("POST", "/mcp", None, Some(initialize(client)), "");
        assert!(head.starts_with("HTTP/1.1 200"), "{head} {body}");
        head.lines()
            .find_map(|line| line.strip_prefix("Mcp-Session-Id: "))
            .unwrap()
            .into()
    }
    fn stop(self) {
        self.shutdown.stop().unwrap();
        self.worker.join().unwrap().unwrap();
    }
}

#[test]
fn streamable_http_session_lifecycle_and_isolation_over_real_sockets() {
    let fixture = Fixture::new(McpConfig::default());
    let http = RunningHttp::new(&fixture);
    let alice = http.init("alice");
    let bob = http.init("bob");
    assert_ne!(alice, bob);
    assert_eq!(alice.len(), 64);
    for id in [&alice, &bob] {
        let (head, body) = http.send("POST", "/mcp", Some(id), Some(initialized()), "");
        assert!(head.starts_with("HTTP/1.1 202"));
        assert!(body.is_empty());
        let (head, body) = http.send(
            "POST",
            "/mcp",
            Some(id),
            Some(call("reg_list_values", json!({"path": path()}))),
            "",
        );
        assert!(head.starts_with("HTTP/1.1 200"));
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap()["result"]["isError"],
            false
        );
    }
    assert!(
        http.send("GET", "/mcp", Some(&alice), None, "")
            .0
            .starts_with("HTTP/1.1 405")
    );
    assert!(
        http.send("DELETE", "/mcp", Some(&alice), None, "")
            .0
            .starts_with("HTTP/1.1 204")
    );
    assert!(
        http.send("POST", "/mcp", Some(&alice), Some(initialized()), "")
            .0
            .starts_with("HTTP/1.1 404")
    );
    assert!(
        http.send(
            "POST",
            "/mcp",
            Some(&bob),
            Some(call("reg_list_values", json!({"path": path()}))),
            ""
        )
        .0
        .starts_with("HTTP/1.1 200")
    );
    http.stop();
    let audit = fixture.audit_entries();
    assert!(audit.iter().any(|e| e.client == "alice"));
    assert!(audit.iter().any(|e| e.client == "bob"));
}

#[test]
fn http_host_origin_token_version_framing_and_legacy_endpoints_are_strict() {
    let fixture = Fixture::new(McpConfig::default());
    for address in ["0.0.0.0:0", "127.0.0.2:0", "[::1]:0"] {
        assert!(
            StreamableHttpServer::bind(fixture.server.clone(), address.parse().unwrap()).is_err()
        );
    }
    let http = RunningHttp::new(&fixture);
    let second =
        StreamableHttpServer::bind(fixture.server.clone(), "127.0.0.1:0".parse().unwrap()).unwrap();
    assert_ne!(http.token, second.bearer_token());
    assert_eq!(http.token.len(), 64);
    for host in [
        "evil.test".into(),
        format!("localhost:{}", http.address.port()),
        format!("127.0.0.1:{}", http.address.port() + 1),
    ] {
        assert!(
            http.request(format!(
                "GET /mcp HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {}\r\n\r\n",
                http.token
            ))
            .0
            .starts_with("HTTP/1.1 403")
        );
    }
    assert!(
        http.request(format!(
            "GET /mcp HTTP/1.1\r\nHost: {}\r\n\r\n",
            http.address
        ))
        .0
        .starts_with("HTTP/1.1 401")
    );
    for origin in ["null", "https://evil.test", "http://127.0.0.1.evil.test"] {
        assert!(
            http.send(
                "POST",
                "/mcp",
                None,
                Some(initialize("evil")),
                &format!("Origin: {origin}\r\n")
            )
            .0
            .starts_with("HTTP/1.1 403")
        );
    }
    for target in ["/sse", "/message", "/message?sessionId=1"] {
        assert!(
            http.send("POST", target, None, Some(initialize("legacy")), "")
                .0
                .starts_with("HTTP/1.1 404")
        );
    }
    for headers in [
        "Content-Length: 0\r\nContent-Length: 0\r\n",
        "Content-Length: 0\r\nTransfer-Encoding: chunked\r\n",
        "Content-Length: +0\r\n",
        "Content-Length: 1048577\r\n",
    ] {
        assert!(
            http.request(format!(
                "POST /mcp HTTP/1.1\r\nHost: {}\r\n{headers}\r\n",
                http.address
            ))
            .0
            .starts_with("HTTP/1.1 400")
        );
    }
    assert!(
        http.send("POST", "/mcp", None, Some(initialized()), "")
            .0
            .starts_with("HTTP/1.1 400")
    );
    let id = http.init("test");
    assert!(
        http.send(
            "POST",
            "/mcp",
            Some(&id),
            Some(initialized()),
            "MCP-Protocol-Version: bad\r\n"
        )
        .0
        .starts_with("HTTP/1.1 400")
    );
    let mut config = McpConfig::default();
    config.runtime.backend_mode = BackendMode::NativeNt;
    fixture.policy.replace(config).unwrap();
    assert!(
        http.send("POST", "/mcp", Some(&id), Some(initialized()), "")
            .0
            .starts_with("HTTP/1.1 403")
    );
    http.stop();
}
