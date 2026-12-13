//! Host and session lifetime tests; no listening transport.
#[allow(dead_code)]
mod support;
use serde_json::json;
use support::*;

#[test]
fn session_owns_bounded_snapshots_and_disconnect_frees_slots() {
    let fixture = Fixture::new(regis_mcp::McpConfig::default());
    let session = fixture.server.new_session();
    let other = fixture.server.new_session();
    let mut ids = Vec::new();
    for _ in 0..8 {
        ids.push(
            session
                .tools()
                .execute("memory", "reg_snapshot", json!({"path": path()}))
                .unwrap()["data"]["snapshot_id"]
                .as_u64()
                .unwrap(),
        );
    }
    let next = session
        .tools()
        .execute("memory", "reg_snapshot", json!({"path":path()}))
        .unwrap();
    assert_eq!(next["data"]["expired_snapshot_id"], ids[0]);
    assert!(other.tools().release_snapshot(ids[1]).is_err());
    assert!(
        other
            .tools()
            .execute(
                "memory",
                "reg_diff",
                json!({"before":ids[1],"after":ids[2]})
            )
            .is_err()
    );
    assert!(
        session
            .tools()
            .execute(
                "memory",
                "reg_diff",
                json!({"before":ids[1],"after":ids[2]})
            )
            .is_ok()
    );
    drop(session);
    assert!(
        other
            .tools()
            .execute("memory", "reg_snapshot", json!({"path":path()}))
            .is_ok()
    );
}

#[test]
fn export_marks_reference_contract_and_supplies_checked_audit_rows() {
    let fixture = Fixture::new(regis_mcp::McpConfig::default());
    let patch = fixture
        .execute("reg_export_patch", json!({"path": path()}))
        .unwrap();
    assert_eq!(patch["replayable_as_proposal"], false);
    assert_eq!(patch["applied"], false);
    assert!(patch["usage"].as_str().unwrap().contains("missing parents"));
    let recent = fixture.tools.audit().recent_since(0).unwrap();
    assert_eq!(recent.last().unwrap().1.client, "test-client");
    assert!(
        fixture
            .tools
            .audit()
            .recent_since(recent.last().unwrap().0)
            .unwrap()
            .is_empty()
    );
}
