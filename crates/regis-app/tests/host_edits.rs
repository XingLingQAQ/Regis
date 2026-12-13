mod common;

use common::*;
use regis_core::{
    CanonicalPath, CanonicalRoot, RegBackend, RegError, RegPath, RegReadBackend, RegValueData,
    RegView, model::ExpertMode, shield::RiskTier, tx::RawValue,
};
use regis_d2d::ui::*;

fn display() -> RegPath {
    RegPath::parse(r"HKCU\Software\Fixture").unwrap()
}

#[test]
fn delete_key_requires_confirmation_and_restores_the_whole_subtree() {
    let fixture = Fixture::new();
    let child = path().join(&[b'C' as u16]).unwrap();
    fixture.memory.create_key(&child).unwrap();
    fixture.memory.set_value(&child, &value(9)).unwrap();
    let before = fixture.memory.capture(&[path()]).unwrap();
    let (mut app, mut state) = fixture.controller();
    assert!(app.delete_key(&mut state, display()).is_err());
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    app.delete_key(&mut state, display()).unwrap();
    assert_eq!(state.confirmation_tier, RiskTier::T2);
    assert_eq!(fixture.memory.capture(&[path()]).unwrap(), before);
    confirm(&mut app, &mut state);
    assert!(matches!(
        fixture.memory.get_key_meta(&path()),
        Err(RegError::NotFound(_))
    ));
    assert!(state.path().ends_with("\\Software"));
    assert_eq!(state.undo_depth, 1);
    app.dispatch(&mut state, UiCommand::Undo);
    confirm(&mut app, &mut state);
    assert_eq!(fixture.memory.capture(&[path()]).unwrap(), before);
    app.dispatch(&mut state, UiCommand::Redo);
    confirm(&mut app, &mut state);
    assert!(fixture.memory.get_key_meta(&path()).is_err());
    assert_eq!(app.writes.pipeline.journal().audits().len(), 3);
    assert!(app.writes.pipeline.journal().pending().is_none());
}

#[test]
fn rename_value_preserves_raw_data_and_each_step_has_durable_undo_redo() {
    let fixture = Fixture::new();
    let original = RawValue {
        name: vec![0xd800],
        data: RegValueData::Binary(vec![0, 255, 1]),
    };
    fixture.memory.set_value(&path(), &original).unwrap();
    let (mut app, mut state) = fixture.controller();
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    app.rename_value(
        &mut state,
        display(),
        &regis_core::path::escape_utf16(&original.name),
        r"New\Name",
    )
    .unwrap();
    assert_eq!(state.confirmation_changes.len(), 2);
    assert_eq!(app.writes.pipeline.history().len(), 0);
    confirm(&mut app, &mut state);
    let target: Vec<_> = r"New\Name".encode_utf16().collect();
    assert_eq!(
        fixture.memory.read_value(&path(), &target).unwrap().data,
        original.data
    );
    assert!(fixture.memory.read_value(&path(), &original.name).is_err());
    assert_eq!(state.undo_depth, 2);
    for _ in 0..2 {
        app.dispatch(&mut state, UiCommand::Undo);
        confirm(&mut app, &mut state);
    }
    assert_eq!(
        fixture.memory.read_value(&path(), &original.name).unwrap(),
        original
    );
    assert!(fixture.memory.read_value(&path(), &target).is_err());
    assert_eq!(state.redo_depth, 2);
    for _ in 0..2 {
        app.dispatch(&mut state, UiCommand::Redo);
        confirm(&mut app, &mut state);
    }
    assert_eq!(
        fixture.memory.read_value(&path(), &target).unwrap().data,
        original.data
    );
    assert!(fixture.memory.read_value(&path(), &original.name).is_err());
    assert_eq!(state.undo_depth, 2);
    assert_eq!(state.redo_depth, 0);
    assert_eq!(app.writes.pipeline.journal().audits().len(), 6);
    drop(app);
    let (app, state) = fixture.controller();
    assert_eq!(state.undo_depth, 2);
    assert!(app.writes.pipeline.journal().pending().is_none());
}

#[test]
fn rename_rejects_missing_source_case_alias_and_existing_target() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    for (source, target) in [
        ("Missing", "New"),
        ("Number", "number"),
        ("Number", "Number"),
    ] {
        assert!(
            app.rename_value(&mut state, display(), source, target)
                .is_err()
        );
    }
    fixture
        .memory
        .set_value(
            &path(),
            &RawValue {
                name: "Other".encode_utf16().collect(),
                data: RegValueData::Dword(8),
            },
        )
        .unwrap();
    assert!(
        app.rename_value(&mut state, display(), "Number", "OTHER")
            .is_err()
    );
    assert!(app.writes.pipeline.history().is_empty());
    assert!(state.danger_guard.is_none());
    assert_eq!(
        fixture.memory.read_value(&path(), &value(0).name).unwrap(),
        value(1)
    );
}

#[test]
fn rename_supports_the_default_value_without_changing_its_type() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    app.rename_value(&mut state, display(), "Number", "")
        .unwrap();
    confirm(&mut app, &mut state);
    assert_eq!(
        fixture.memory.read_value(&path(), &[]).unwrap().data,
        RegValueData::Dword(1)
    );
    app.rename_value(&mut state, display(), "", "Restored")
        .unwrap();
    confirm(&mut app, &mut state);
    assert!(fixture.memory.read_value(&path(), &[]).is_err());
    assert_eq!(state.undo_depth, 4);
}

#[test]
fn stale_rename_and_delete_previews_never_write() {
    for delete in [false, true] {
        let fixture = Fixture::new();
        let (mut app, mut state) = fixture.controller();
        app.dispatch(&mut state, UiCommand::ToggleReadOnly);
        if delete {
            app.delete_key(&mut state, display()).unwrap();
        } else {
            app.rename_value(&mut state, display(), "Number", "New")
                .unwrap();
        }
        fixture.memory.set_value(&path(), &value(7)).unwrap();
        confirm(&mut app, &mut state);
        assert_eq!(
            fixture.memory.read_value(&path(), &value(0).name).unwrap(),
            value(7)
        );
        assert!(app.writes.pipeline.history().is_empty());
        assert!(state.danger_guard.is_none());
        assert!(
            state
                .toasts
                .iter()
                .any(|toast| toast.message.contains("changed"))
        );
    }
}

#[test]
fn rename_and_delete_respect_readonly_even_after_confirmation_is_opened() {
    for delete in [false, true] {
        let fixture = Fixture::new();
        let (mut app, mut state) = fixture.controller();
        assert!(
            app.rename_value(&mut state, display(), "Number", "New")
                .is_err()
        );
        app.dispatch(&mut state, UiCommand::ToggleReadOnly);
        if delete {
            app.delete_key(&mut state, display()).unwrap();
        } else {
            app.rename_value(&mut state, display(), "Number", "New")
                .unwrap();
        }
        app.dispatch(&mut state, UiCommand::ToggleReadOnly);
        confirm(&mut app, &mut state);
        assert_eq!(
            fixture.memory.read_value(&path(), &value(0).name).unwrap(),
            value(1)
        );
        assert!(app.writes.pipeline.history().is_empty());
    }
}

fn protected(fixture: &Fixture, subkey: &str) -> CanonicalPath {
    fixture.memory.mount_root(CanonicalRoot::Hklm).unwrap();
    let mut path = CanonicalPath::new(CanonicalRoot::Hklm, RegView::Bits64, vec![]).unwrap();
    for component in subkey.split('\\') {
        path = path
            .join(&component.encode_utf16().collect::<Vec<_>>())
            .unwrap();
        fixture.memory.create_key(&path).unwrap();
    }
    fixture.memory.set_value(&path, &value(1)).unwrap();
    path
}

#[test]
fn critical_snapshot_is_verified_before_the_reviewed_operation() {
    use regis_app::controller::HostAction;
    for scenario in ["cancel", "existing", "changed", "save"] {
        let fixture = Fixture::new();
        let target = protected(&fixture, "SAM");
        let before = fixture
            .memory
            .capture(std::slice::from_ref(&target))
            .unwrap();
        let (mut app, mut state) = fixture.controller();
        app.dispatch(&mut state, UiCommand::ToggleReadOnly);
        app.writes.expert = ExpertMode::Enabled;
        app.delete_key(&mut state, RegPath::parse(r"HKLM\SAM").unwrap())
            .unwrap();
        let id = state.danger_guard.as_ref().unwrap().request_id;
        assert_eq!(state.confirmation_tier, RiskTier::T0);
        assert!(state.activate(HitTarget::ConfirmBackup).is_empty());
        assert_eq!(state.snapshot_before_confirmation, Some(id));
        state.confirm_name = state
            .danger_guard
            .as_ref()
            .unwrap()
            .path
            .rsplit('\\')
            .next()
            .unwrap()
            .into();
        assert!(
            state.can_confirm(),
            "check read-only lock: {}",
            state.read_only_lock
        );
        let commands = state.activate(HitTarget::ConfirmDanger);
        assert_eq!(commands.len(), 1);
        for cmd in commands {
            app.dispatch(&mut state, cmd);
        }
        assert!(
            app.drain_host_actions()
                .iter()
                .any(|a| matches!(a,HostAction::SavePreimage{id:expected} if *expected==id))
        );
        assert!(fixture.memory.get_key_meta(&target).is_ok());
        let dest = fixture.directory.0.join("before.json");
        if scenario == "existing" {
            std::fs::write(&dest, b"keep").unwrap();
        }
        if scenario == "changed" {
            fixture.memory.set_value(&target, &value(19)).unwrap();
        }
        let result = app.finish_preimage_snapshot(
            &mut state,
            id,
            (scenario != "cancel").then_some(dest.as_path()),
        );
        match scenario {
            "save" => {
                result.unwrap();
                let saved: serde_json::Value =
                    serde_json::from_slice(&std::fs::read(&dest).unwrap()).unwrap();
                assert_eq!(saved["format"], "regis-preimage-v1");
                assert_eq!(saved["before"], serde_json::to_value(&before).unwrap());
                assert!(fixture.memory.get_key_meta(&target).is_err());
                assert_eq!(app.writes.pipeline.history().len(), 1);
            }
            _ => {
                assert_eq!(result.is_ok(), scenario == "cancel");
                assert!(fixture.memory.get_key_meta(&target).is_ok());
                assert!(app.writes.pipeline.history().is_empty());
                if scenario == "existing" {
                    assert_eq!(std::fs::read(&dest).unwrap(), b"keep");
                } else {
                    assert!(!dest.exists());
                }
            }
        }
    }
}

#[test]
fn t0_and_t1_host_edits_cannot_bypass_shield() {
    for (subkey, tier) in [
        (
            r"Software\Microsoft\Windows\CurrentVersion\Run",
            RiskTier::T1,
        ),
        ("SAM", RiskTier::T0),
    ] {
        for delete in [false, true] {
            let fixture = Fixture::new();
            let path = protected(&fixture, subkey);
            let display = RegPath::parse(&format!("HKLM\\{subkey}")).unwrap();
            let (mut app, mut state) = fixture.controller();
            app.dispatch(&mut state, UiCommand::ToggleReadOnly);
            let request = |app: &mut regis_app::controller::AppController<'_>,
                           state: &mut UiState| {
                if delete {
                    app.delete_key(state, display.clone())
                } else {
                    app.rename_value(state, display.clone(), "Number", "New")
                }
            };
            request(&mut app, &mut state).unwrap();
            assert_eq!(state.confirmation_tier, tier);
            if tier == RiskTier::T0 {
                state.confirmation_tier = RiskTier::T2;
                let id = state.danger_guard.as_ref().unwrap().request_id;
                app.dispatch(&mut state, UiCommand::ConfirmDanger(id));
                assert!(app.writes.pipeline.history().is_empty());
                confirm(&mut app, &mut state);
                assert!(app.writes.pipeline.history().is_empty());
                assert_eq!(
                    fixture.memory.read_value(&path, &value(0).name).unwrap(),
                    value(1)
                );
                app.writes.expert = ExpertMode::Enabled;
                request(&mut app, &mut state).unwrap();
            }
            confirm(&mut app, &mut state);
            assert_eq!(
                app.writes.pipeline.history().len(),
                if delete { 1 } else { 2 }
            );
            assert!(app.writes.pipeline.journal().pending().is_none());
        }
    }
}

#[test]
fn empty_batches_are_reported_instead_of_confirmed_as_success() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    app.dispatch(&mut state, UiCommand::RollbackAll);
    assert!(state.danger_guard.is_none());
    assert!(
        state
            .toasts
            .iter()
            .any(|toast| toast.message.contains("No changes"))
    );
}

#[test]
fn create_subkey_with_initial_value_and_create_value_with_data_in_one_step() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);

    // Create subkey with optional initial (default) string value in one transaction
    app.dispatch(
        &mut state,
        UiCommand::CreateKey {
            path: r"HKCU\Software\Fixture".into(),
            name: "WithInitial".into(),
            initial_value: Some(regis_core::RegValue::new(
                "",
                RegValueData::Sz("HelloWorld".encode_utf16().collect()),
            )),
        },
    );
    if state.danger_guard.is_some() {
        confirm(&mut app, &mut state);
    }
    let created_key = path()
        .join(&"WithInitial".encode_utf16().collect::<Vec<_>>())
        .unwrap();
    let read_default = fixture.memory.read_value(&created_key, &[]).unwrap();
    assert_eq!(
        read_default.data,
        RegValueData::Sz("HelloWorld".encode_utf16().collect())
    );

    // Create value with direct DWORD content in one step
    app.dispatch(
        &mut state,
        UiCommand::CreateValue {
            path: r"HKCU\Software\Fixture".into(),
            name: "DirectDword".into(),
            reg_type: regis_core::RegType::Dword,
            data: Some(RegValueData::Dword(0x2A)),
        },
    );
    if state.danger_guard.is_some() {
        confirm(&mut app, &mut state);
    }
    let read_dword = fixture
        .memory
        .read_value(&path(), &"DirectDword".encode_utf16().collect::<Vec<_>>())
        .unwrap();
    assert_eq!(read_dword.data, RegValueData::Dword(42));
}

#[test]
fn hklm_is_locked_for_standard_user_and_expandable_for_admin_across_wow64_switch() {
    use regis_app::{backend::BackendRouter, controller::AppController};
    use regis_backend::{CancellationToken, MemoryBackend, RegistryReader};
    use regis_core::{
        RegResult,
        backend::{CanonicalKeyNode, RestoreCapabilities},
        model::{AclSummary, KeyMeta, PrivilegeLevel, TargetStatus},
        tx::CapturedState,
    };
    use std::sync::Arc;

    #[derive(Clone)]
    struct RestrictedSubtreeBackend {
        inner: Arc<MemoryBackend>,
        deny_list_in_32bit: CanonicalPath,
    }
    impl RegReadBackend for RestrictedSubtreeBackend {
        fn list_subkeys(&self, p: &CanonicalPath) -> RegResult<Vec<CanonicalKeyNode>> {
            if p == &self.deny_list_in_32bit {
                return Err(RegError::AccessDenied(
                    "RegOpenKeyExW: 拒绝访问。(os error 5)".into(),
                ));
            }
            self.inner.list_subkeys(p)
        }
        fn list_values(&self, p: &CanonicalPath) -> RegResult<Vec<RawValue>> {
            self.inner.list_values(p)
        }
        fn get_key_meta(&self, p: &CanonicalPath) -> RegResult<KeyMeta> {
            self.inner.get_key_meta(p)
        }
        fn read_value(&self, p: &CanonicalPath, name: &[u16]) -> RegResult<RawValue> {
            self.inner.read_value(p, name)
        }
        fn read_acl(&self, p: &CanonicalPath) -> RegResult<AclSummary> {
            self.inner.read_acl(p)
        }
    }
    impl RegistryReader for RestrictedSubtreeBackend {
        fn subkey_names(
            &self,
            p: &CanonicalPath,
            cancel: &CancellationToken,
        ) -> RegResult<Vec<Vec<u16>>> {
            self.inner.subkey_names(p, cancel)
        }
        fn is_link(&self, p: &CanonicalPath) -> RegResult<bool> {
            self.inner.is_link(p)
        }
    }
    impl RegBackend for RestrictedSubtreeBackend {
        fn target_status(&self, p: &CanonicalPath) -> RegResult<TargetStatus> {
            self.inner.target_status(p)
        }
        fn capture(&self, roots: &[CanonicalPath]) -> RegResult<CapturedState> {
            self.inner.capture(roots)
        }
        fn restore_capabilities(&self) -> RestoreCapabilities {
            self.inner.restore_capabilities()
        }
        fn set_value(&self, p: &CanonicalPath, v: &RawValue) -> RegResult<()> {
            self.inner.set_value(p, v)
        }
        fn delete_value(&self, p: &CanonicalPath, name: &[u16]) -> RegResult<()> {
            self.inner.delete_value(p, name)
        }
        fn create_key(&self, p: &CanonicalPath) -> RegResult<()> {
            self.inner.create_key(p)
        }
        fn delete_key_tree(&self, p: &CanonicalPath) -> RegResult<()> {
            self.inner.delete_key_tree(p)
        }
        fn rename_key(&self, s: &CanonicalPath, t: &CanonicalPath) -> RegResult<()> {
            self.inner.rename_key(s, t)
        }
        fn restore(&self, s: &CapturedState) -> RegResult<()> {
            self.inner.restore(s)
        }
    }

    let fixture = Fixture::new();
    let hklm_sw_64 = CanonicalPath::new(
        CanonicalRoot::Hklm,
        RegView::Bits64,
        "SOFTWARE".encode_utf16().collect(),
    )
    .unwrap();
    let hklm_32 = CanonicalPath::new(CanonicalRoot::Hklm, RegView::Bits32, vec![]).unwrap();
    let hkcu_sw_32 = CanonicalPath::new(
        CanonicalRoot::Hku(SID.into()),
        RegView::Bits32,
        "Software".encode_utf16().collect(),
    )
    .unwrap();
    let hkcu_fix_32 = CanonicalPath::new(
        CanonicalRoot::Hku(SID.into()),
        RegView::Bits32,
        r"Software\Fixture".encode_utf16().collect(),
    )
    .unwrap();
    fixture.memory.create_key(&hklm_sw_64).unwrap();
    fixture.memory.create_key(&hkcu_sw_32).unwrap();
    fixture.memory.create_key(&hkcu_fix_32).unwrap();

    let backend = Arc::new(RestrictedSubtreeBackend {
        inner: fixture.memory.clone(),
        deny_list_in_32bit: hklm_32,
    });
    let router = Arc::new(BackendRouter::new(backend));

    // Standard user: HKEY_LOCAL_MACHINE is locked/restricted and cannot be expanded in the tree.
    let (mut std_app, mut std_state) = AppController::new(&router, fixture.options()).unwrap();
    std_state.toasts.clear();
    let std_hklm = std_state
        .tree_nodes
        .iter()
        .find(|n| n.path == "HKEY_LOCAL_MACHINE")
        .expect("HKLM root node");
    assert!(std_hklm.restricted);
    assert!(!std_hklm.expandable());
    std_app.dispatch(
        &mut std_state,
        UiCommand::ExpandTreeNode("HKEY_LOCAL_MACHINE".into()),
    );
    let std_hklm = std_state
        .tree_nodes
        .iter()
        .find(|n| n.path == "HKEY_LOCAL_MACHINE")
        .unwrap();
    assert!(std_hklm.restricted);
    assert!(!std_hklm.expanded);
    assert!(!std_hklm.expandable());
    drop(std_app);

    // Administrator: HKEY_LOCAL_MACHINE is unlocked and expandable, and 64/32 switch produces no toast spam.
    let mut admin_options = fixture.options();
    admin_options.privilege = PrivilegeLevel::Admin;
    let (mut app, mut state) = AppController::new(&router, admin_options).unwrap();
    state.toasts.clear();

    let hklm_node = state
        .tree_nodes
        .iter()
        .find(|n| n.path == "HKEY_LOCAL_MACHINE")
        .expect("HKLM root node");
    assert!(!hklm_node.restricted);
    assert!(hklm_node.expandable());

    app.dispatch(
        &mut state,
        UiCommand::ExpandTreeNode("HKEY_LOCAL_MACHINE".into()),
    );
    let hklm_node = state
        .tree_nodes
        .iter()
        .find(|n| n.path == "HKEY_LOCAL_MACHINE")
        .unwrap();
    assert!(!hklm_node.restricted);
    assert!(hklm_node.expanded);
    assert!(hklm_node.expandable());
    assert!(state.toasts.is_empty());

    app.dispatch(&mut state, UiCommand::ToggleMirrorWow64);
    assert!(state.view_32);
    assert!(
        state.toasts.is_empty(),
        "unexpected toast spam on 64/32 view switch: {:?}",
        state.toasts
    );

    let err = RegError::AccessDenied("RegOpenKeyExW: 拒绝访问。(os error 5)".into());
    app.report_error(&mut state, &err);
    app.report_error(&mut state, &err);
    assert_eq!(state.toasts.len(), 1);
    assert_eq!(
        state.toasts[0].message,
        "拒绝访问：当前权限不足，需要管理员权限"
    );
}
