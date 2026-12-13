mod common;
use common::*;
use regis_backend::{
    CancellationToken, MemoryBackend, OverlayBackend, SessionRecorder,
    session::{NoiseRule, PatchDirection},
};
use regis_core::{
    RegBackend, RegError, RegReadBackend, RegValueData,
    journal::Journal,
    model::ExpertMode,
    path::PathResolver,
    pipeline::{
        ApprovalTarget, CallerKind, Confirmation, DefaultCallerPolicy, Origin, WriteContext,
        WritePipeline,
    },
    shield::Shield,
    tx::WriteOperation,
};
use std::sync::Arc;
fn approval(op: &WriteOperation) -> WriteContext {
    WriteContext {
        caller: CallerKind::Gui,
        origin: Origin::Human,
        expert_mode: ExpertMode::Disabled,
        confirmation: Some(Confirmation {
            target: ApprovalTarget::Write(op.clone()),
            tier: regis_core::shield::RiskTier::T2,
            human_approval: None,
            allow_lossy_undo: false,
        }),
    }
}
#[test]
fn overlay_merges_live_untouched_keys_and_keeps_writes_private() {
    let base = Arc::new(MemoryBackend::new());
    seed(base.as_ref(), &path("App\\Old"));
    base.set_value(&path("App"), &value("a", RegValueData::Dword(1)))
        .unwrap();
    let overlay = OverlayBackend::new(base.clone());
    overlay
        .set_value(&path("App\\Old"), &value("x", RegValueData::Dword(2)))
        .unwrap();
    base.create_key(&path("App\\Live")).unwrap();
    assert_eq!(overlay.list_subkeys(&path("App")).unwrap().len(), 2);
    assert!(base.list_values(&path("App\\Old")).unwrap().is_empty());
    assert_eq!(overlay.diff().unwrap().operations.len(), 1);
    overlay.discard().unwrap();
    assert!(overlay.list_values(&path("App\\Old")).unwrap().is_empty());
}
#[test]
fn overlay_delete_recreate_rename_and_diff_keep_empty_keys() {
    let base = Arc::new(MemoryBackend::new());
    seed(base.as_ref(), &path("App\\Old\\Empty"));
    base.set_value(
        &path("App\\Old"),
        &value("raw", RegValueData::Sz(vec![0xD800])),
    )
    .unwrap();
    let overlay = OverlayBackend::new(base.clone());
    let mut expected = overlay.capture(&[path("App\\Old")]).unwrap();
    assert_eq!(expected.keys.len(), 2);
    expected.roots = vec![path("App\\New")];
    expected.keys[0].path = path("App\\New");
    expected.keys[1].path = path("App\\New\\Empty");
    overlay
        .rename_key(&path("App\\Old"), &path("App\\New"))
        .unwrap();
    assert!(matches!(
        overlay.get_key_meta(&path("App\\Old")),
        Err(RegError::NotFound(_))
    ));
    assert!(overlay.get_key_meta(&path("App\\New\\Empty")).is_ok());
    assert_eq!(overlay.capture(&[path("App\\New")]).unwrap(), expected);
    assert!(
        overlay
            .diff()
            .unwrap()
            .operations
            .iter()
            .any(|op| matches!(op, WriteOperation::RenameKey { .. }))
    );
    overlay.delete_key_tree(&path("App\\New")).unwrap();
    overlay.create_key(&path("App\\New")).unwrap();
    assert_eq!(
        overlay
            .get_key_meta(&path("App\\New"))
            .unwrap()
            .subkey_count,
        0
    );
    assert!(base.get_key_meta(&path("App\\Old\\Empty")).is_ok());
}
#[test]
fn overlay_parent_cover_preserves_earlier_changes_and_baseline() {
    let base = Arc::new(MemoryBackend::new());
    seed(base.as_ref(), &path("App\\Child"));
    let overlay = OverlayBackend::new(base.clone());
    overlay
        .set_value(&path("App\\Child"), &value("x", RegValueData::Dword(1)))
        .unwrap();
    overlay
        .set_value(&path("App"), &value("y", RegValueData::Dword(2)))
        .unwrap();
    assert_eq!(overlay.diff().unwrap().operations.len(), 2);
    assert!(base.list_values(&path("App")).unwrap().is_empty());
}
#[test]
fn overlay_commits_only_through_pipeline_and_detects_baseline_conflicts() {
    let base = Arc::new(MemoryBackend::new());
    base.create_key(&path("App")).unwrap();
    let overlay = OverlayBackend::new(base.clone());
    overlay
        .set_value(&path("App"), &value("x", RegValueData::Dword(1)))
        .unwrap();
    let dir = std::env::temp_dir().join(format!("regis-overlay-journal-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    {
        let mut pipeline = WritePipeline::new(
            base.as_ref(),
            PathResolver {
                current_user_sid: "S-1-test".into(),
            },
            Shield::new(),
            &DefaultCallerPolicy,
            Journal::open(&dir).unwrap(),
        );
        assert!(matches!(
            overlay.commit(&mut pipeline, |op| Ok(approval(op))),
            Err(RegError::ReadOnlyLocked)
        ));
        pipeline.set_read_only(false);
        assert_eq!(
            overlay
                .commit(&mut pipeline, |op| Ok(approval(op)))
                .unwrap()
                .len(),
            1
        );
        assert!(overlay.diff().unwrap().operations.is_empty());
        overlay
            .set_value(&path("App"), &value("x", RegValueData::Dword(2)))
            .unwrap();
        base.set_value(&path("App"), &value("external", RegValueData::Dword(3)))
            .unwrap();
        assert!(matches!(
            overlay.commit(&mut pipeline, |op| Ok(approval(op))),
            Err(RegError::Conflict(_))
        ));
    }
    std::fs::remove_dir_all(dir).unwrap();
}
#[test]
fn session_noise_is_collapsed_not_discarded_and_both_patches_export() {
    let base = Arc::new(MemoryBackend::new());
    seed(base.as_ref(), &path("App\\Uninstall"));
    let mut recorder = SessionRecorder::baseline(
        base.clone(),
        &[path("App")],
        vec![NoiseRule {
            root: path("App"),
            value_prefix: Some(units("noise")),
            label: "background".into(),
        }],
        CancellationToken::new(),
    )
    .unwrap();
    base.set_value(
        &path("App\\Uninstall"),
        &value("noise-count", RegValueData::Dword(1)),
    )
    .unwrap();
    recorder.observe(&path("App\\Uninstall")).unwrap();
    assert_eq!(recorder.changes().len(), 1);
    assert!(recorder.changes()[0].collapsed_by.is_some());
    let extract = recorder.patch(PatchDirection::Extract).unwrap();
    let restore = recorder.patch(PatchDirection::Restore).unwrap();
    assert!(matches!(
        &extract.diff.operations[0],
        WriteOperation::SetValue { .. }
    ));
    assert!(matches!(
        &restore.diff.operations[0],
        WriteOperation::DeleteValue { .. }
    ));
    assert!(!extract.warnings.is_empty());
    let mut output = Vec::new();
    recorder
        .export(PatchDirection::Restore, &mut output)
        .unwrap();
    let decoded: regis_backend::session::SessionPatch = serde_json::from_slice(&output).unwrap();
    assert_eq!(decoded.diff, restore.diff);
}
#[test]
fn session_incremental_subtree_delete_and_scope_validation() {
    let base = Arc::new(MemoryBackend::new());
    seed(base.as_ref(), &path("App\\Child"));
    let mut recorder = SessionRecorder::baseline(
        base.clone(),
        &[path("App")],
        vec![],
        CancellationToken::new(),
    )
    .unwrap();
    base.delete_key_tree(&path("App\\Child")).unwrap();
    recorder.observe(&path("App\\Child")).unwrap();
    assert_eq!(recorder.snapshot().keys.len(), 1);
    assert!(recorder.observe(&path("Other")).is_err());
    assert!(matches!(
        recorder
            .patch(PatchDirection::Restore)
            .unwrap()
            .diff
            .operations[0],
        WriteOperation::CreateKey { .. }
    ));
}
#[cfg(windows)]
#[test]
fn live_session_records_notification_delta() {
    let sandbox = Sandbox::new();
    let mut session = SessionRecorder::start(
        std::slice::from_ref(&sandbox.0),
        vec![],
        CancellationToken::new(),
    )
    .unwrap();
    regis_backend::Win32Backend::new()
        .set_value(&sandbox.0, &value("live", RegValueData::Dword(7)))
        .unwrap();
    let start = std::time::Instant::now();
    while session.changes().is_empty() {
        session.poll(std::time::Duration::from_millis(100)).unwrap();
        assert!(start.elapsed() < std::time::Duration::from_secs(5));
    }
    session.stop_notifications().unwrap();
    assert_eq!(session.changes().len(), 1);
}
