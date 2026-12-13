use super::*;
use crate::audit::RotationConfig;
use regis_core::{
    CanonicalPath, CanonicalRoot, RegReadBackend, RegResult, RegView,
    backend::CanonicalKeyNode,
    model::{AclSummary, KeyMeta},
    tx::RawValue,
};

struct NoReads;
impl RegReadBackend for NoReads {
    fn list_subkeys(&self, _: &CanonicalPath) -> RegResult<Vec<CanonicalKeyNode>> {
        panic!("expiry must not read")
    }
    fn list_values(&self, _: &CanonicalPath) -> RegResult<Vec<RawValue>> {
        panic!("expiry must not read")
    }
    fn get_key_meta(&self, _: &CanonicalPath) -> RegResult<KeyMeta> {
        panic!("expiry must not read")
    }
    fn read_value(&self, _: &CanonicalPath, _: &[u16]) -> RegResult<RawValue> {
        panic!("expiry must not read")
    }
    fn read_acl(&self, _: &CanonicalPath) -> RegResult<AclSummary> {
        panic!("expiry must not read")
    }
}

#[test]
fn ten_minute_deadline_rejects_each_pending_item_exactly_once() {
    assert_eq!(APPROVAL_TIMEOUT, Duration::from_secs(600));
    let directory = std::env::temp_dir().join(format!("regis-mcp-expiry-{}", std::process::id()));
    std::fs::create_dir(&directory).unwrap();
    {
        let audit = Arc::new(AuditLog::open(&directory, RotationConfig::default()).unwrap());
        let hub = ApprovalHub::new(
            Arc::new(Registry::new(Arc::new(NoReads), "sid".into())),
            Arc::new(PolicyState::new(crate::policy::McpConfig::default()).unwrap()),
            Arc::new(Shield::new()),
            audit,
        );
        let deadline = Instant::now() + APPROVAL_TIMEOUT;
        let path = CanonicalPath::new(CanonicalRoot::Hku("sid".into()), RegView::Bits64, vec![65])
            .unwrap();
        let item = |status| Item {
            operation: WriteOperation::CreateKey { path: path.clone() },
            before: Before::MissingKey {
                parent: KeyMeta {
                    subkey_count: 0,
                    value_count: 0,
                    last_write_filetime: 0,
                    class_name: vec![],
                },
            },
            risk: RiskAssessment {
                tier: RiskTier::T2,
                rules: vec![],
            },
            status,
        };
        assert_eq!(hub.next_deadline().unwrap(), None);
        let mut state = State::default();
        state.proposals.insert(
            1,
            Proposal {
                id: 1,
                client: "test".into(),
                tool: "reg_propose_changes".into(),
                admin_mcp_active: true,
                created_at: SystemTime::now(),
                deadline,
                items: vec![
                    item(ItemStatus::Pending),
                    item(ItemStatus::Rejected),
                    item(ItemStatus::Pending),
                ],
            },
        );
        *hub.state.lock().unwrap() = state;
        assert_eq!(hub.next_deadline().unwrap(), Some(deadline));
        let mut state = hub.state.lock().unwrap();
        hub.expire_locked(&mut state, deadline - Duration::from_nanos(1))
            .unwrap();
        assert_eq!(state.proposals[&1].items[0].status, ItemStatus::Pending);
        hub.expire_locked(&mut state, deadline).unwrap();
        hub.expire_locked(&mut state, deadline + Duration::from_secs(1))
            .unwrap();
        assert_eq!(state.proposals[&1].items[0].status, ItemStatus::Expired);
        assert_eq!(state.proposals[&1].items[1].status, ItemStatus::Rejected);
        assert_eq!(state.proposals[&1].items[2].status, ItemStatus::Expired);
        drop(state);
        assert_eq!(hub.next_deadline().unwrap(), None);
        let entries = std::fs::read_to_string(directory.join("mcp.jsonl")).unwrap();
        assert_eq!(entries.lines().count(), 2);
        for line in entries.lines() {
            let entry: McpAuditEntry = serde_json::from_str(line).unwrap();
            assert_eq!(entry.status, AuditStatus::Expired);
            assert!(entry.admin_mcp_active);
        }
    }
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn post_commit_sink_failure_retains_terminal_id_and_outcome() {
    // Deferred unopened sink intentionally fails without accessing any file.
    let audit = Arc::new(AuditLog::deferred("unused", RotationConfig::default()).unwrap());
    let hub = ApprovalHub::new(
        Arc::new(Registry::new(Arc::new(NoReads), "sid".into())),
        Arc::new(PolicyState::new(crate::policy::McpConfig::default()).unwrap()),
        Arc::new(Shield::new()),
        audit,
    );
    let path =
        CanonicalPath::new(CanonicalRoot::Hku("sid".into()), RegView::Bits64, vec![65]).unwrap();
    let mut proposal = Proposal {
        id: 1,
        client: "memory".into(),
        tool: "reg_write_value".into(),
        admin_mcp_active: false,
        created_at: SystemTime::now(),
        deadline: Instant::now() + APPROVAL_TIMEOUT,
        items: vec![Item {
            operation: WriteOperation::CreateKey { path },
            before: Before::MissingKey {
                parent: KeyMeta {
                    subkey_count: 0,
                    value_count: 0,
                    last_write_filetime: 0,
                    class_name: vec![],
                },
            },
            risk: RiskAssessment {
                tier: RiskTier::T2,
                rules: vec![],
            },
            status: ItemStatus::Pending,
        }],
    };
    assert!(matches!(
        hub.record_applied(&mut proposal, 0, 17, false),
        Err(McpError::CommittedAuditFailure { journal_id: 17, .. })
    ));
    assert_eq!(
        proposal.items[0].status,
        ItemStatus::Applied { journal_id: 17 }
    );
}
