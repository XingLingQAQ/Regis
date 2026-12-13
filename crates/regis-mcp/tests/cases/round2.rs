use super::support::*;
use regis_core::{
    RegReadBackend, RegValueData,
    journal::Journal,
    path::PathResolver,
    pipeline::{DefaultCallerPolicy, WritePipeline},
    shield::Shield,
};
use regis_mcp::{ApprovalPolicy, AuditStatus, ItemDecision, ItemStatus, policy::AllowlistEntry};
use serde_json::json;
use std::time::{Duration, SystemTime};

#[test]
fn multiple_values_in_one_key_do_not_invalidate_each_other() {
    let fixture = Fixture::new(writable());
    let id = fixture.propose(
        "reg_propose_changes",
        json!({"changes": [
            {"op":"write_value","path":path(),"value_name":"Count","type_code":4,"bytes":[2,0,0,0]},
            {"op":"delete_value","path":path(),"value_name":""}
        ]}),
    );
    let mut pipeline = WritePipeline::new(
        fixture.backend.as_ref(),
        PathResolver {
            current_user_sid: "S-1-5-21-test".into(),
        },
        Shield::new(),
        &DefaultCallerPolicy,
        Journal::open(fixture.directory.0.join("undo")).unwrap(),
    );
    pipeline.set_read_only(false);
    fixture
        .tools
        .approval_hub()
        .approve(
            id,
            "human",
            &[
                ItemDecision {
                    index: 0,
                    selected: true,
                    i_have_confirmed: false,
                },
                ItemDecision {
                    index: 1,
                    selected: true,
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
    assert!(fixture.backend.read_value(&path(), &[]).is_err());
    assert!(
        fixture.tools.approval_hub().proposals().unwrap()[0]
            .items
            .iter()
            .all(|i| matches!(i.status, ItemStatus::Applied { .. }))
    );
}

#[test]
fn password_spellings_are_redacted_in_every_read_surface() {
    let fixture = Fixture::new(writable());
    let names = [
        "Password",
        "DatabasePASSWORD",
        "Pwd",
        "登录密码",
        "api_token",
        "API-KEY",
    ];
    fixture.backend.insert(
        path(),
        names
            .iter()
            .map(|name| regis_core::tx::RawValue {
                name: units(name),
                data: RegValueData::string("private-marker"),
            })
            .collect(),
    );
    for name in names {
        let value = fixture
            .execute("reg_read_value", json!({"path":path(), "value_name":name}))
            .unwrap();
        assert_eq!(value["data"], "<已隐藏>", "{name}");
    }
    for tool in ["reg_list_values", "reg_snapshot", "reg_export_patch"] {
        let result = fixture.execute(tool, json!({"path":path()})).unwrap();
        let text = result.to_string();
        assert!(!text.contains("private-marker"));
        let secret_bytes =
            serde_json::to_string(&RegValueData::string("private-marker").to_raw()).unwrap();
        assert!(!text.contains(&secret_bytes));
    }
    let search = fixture
        .execute(
            "reg_search",
            json!({"path":path(), "query":"private-marker"}),
        )
        .unwrap();
    assert!(search["hits"].as_array().unwrap().is_empty());
}

#[test]
fn automatic_eligibility_tracks_revoked_tools_locks_and_boundaries() {
    let mut config = writable();
    config.policy = ApprovalPolicy::AllowlistAutoApprove;
    config.allowlist.push(
        AllowlistEntry::manually_added(
            path(),
            "human".into(),
            SystemTime::now() + Duration::from_secs(600),
        )
        .unwrap(),
    );
    let fixture = Fixture::new(config.clone());
    fixture.propose("reg_write_value", write_args("Count", 2));
    for changed in 0..5 {
        let mut next = config.clone();
        match changed {
            0 => next.read_only = true,
            1 => next.enabled = false,
            2 => next.tools.reg_write_value = false,
            3 => next.allowlist[0].expires_at = SystemTime::now() - Duration::from_secs(1),
            _ => next.write_blocked.push(path()),
        }
        fixture.policy.replace(next).unwrap();
        assert!(!fixture.tools.approval_hub().proposals().unwrap()[0].items[0].auto_eligible);
    }
}

#[test]
fn rejected_admin_proposals_keep_the_audit_privilege_marker() {
    let mut config = writable();
    config.runtime.privilege = regis_core::model::PrivilegeLevel::Admin;
    config.admin_opt_in = true;
    let fixture = Fixture::new(config);
    let id = fixture.propose("reg_write_value", write_args("Count", 2));
    fixture.tools.approval_hub().reject(id).unwrap();
    let entries = fixture.audit_entries();
    let entry = entries
        .iter()
        .find(|e| e.status == AuditStatus::Rejected)
        .unwrap();
    assert_eq!(entry.proposal_id, Some(id));
    assert!(entry.admin_mcp_active);
}
