mod common;
use common::*;
use regis_backend::{
    CancellationToken, MemoryBackend, OverlayBackend, SessionRecorder,
    search::{DataPattern, SearchQuery},
    session::PatchDirection,
};
use regis_core::{
    CanonicalRoot, RegBackend, RegError, RegReadBackend, RegValueData,
    backend::SearchScope,
    journal::Journal,
    model::ExpertMode,
    path::PathResolver,
    pipeline::{
        ApprovalTarget, CallerKind, Confirmation, DefaultCallerPolicy, Origin, WriteContext,
        WritePipeline,
    },
    shield::{RiskTier, Shield},
};
use std::sync::Arc;
#[test]
fn all_roots_deduplicates_classes_and_system_aliases() {
    let users = ["S-1-test", "S-1-test_Classes", "S-1-5-18", ".DEFAULT"].map(|sid| {
        regis_core::CanonicalPath {
            root: CanonicalRoot::Hku(sid.into()),
            ..path("")
        }
    });
    let query =
        SearchQuery::all_roots(path(""), users, DataPattern::Hex(vec![7]), SearchScope::All)
            .unwrap();
    assert_eq!(query.roots.len(), 3);
}
#[test]
fn session_keeps_acl_only_deltas_and_shared_ancestor_warnings() {
    let base = Arc::new(MemoryBackend::new());
    seed(base.as_ref(), &path("App\\COM"));
    let mut session = SessionRecorder::baseline(
        base.clone(),
        &[path("App")],
        vec![],
        CancellationToken::new(),
    )
    .unwrap();
    base.set_acl(&path("App\\COM"), "O:SYD:(A;;KR;;;BU)")
        .unwrap();
    session.observe(&path("App\\COM")).unwrap();
    assert_eq!(session.metadata_changes().len(), 1);
    assert!(
        !session
            .patch(PatchDirection::Extract)
            .unwrap()
            .warnings
            .is_empty()
    );
    base.delete_key_tree(&path("App")).unwrap();
    session.observe(&path("App")).unwrap();
    assert!(
        !session
            .patch(PatchDirection::Extract)
            .unwrap()
            .warnings
            .is_empty()
    );
}
#[test]
fn partial_overlay_commit_retains_unsubmitted_diff() {
    let base = Arc::new(MemoryBackend::new());
    base.create_key(&path("App")).unwrap();
    let overlay = OverlayBackend::new(base.clone());
    overlay.create_key(&path("App\\Created")).unwrap();
    overlay
        .set_value(&path("App\\Created"), &value("v", RegValueData::Dword(1)))
        .unwrap();
    let dir = std::env::temp_dir().join(format!("regis-overlay-partial-{}", std::process::id()));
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
        pipeline.set_read_only(false);
        let context = |op: &regis_core::tx::WriteOperation| {
            Ok(WriteContext {
                caller: CallerKind::Gui,
                origin: Origin::Human,
                expert_mode: ExpertMode::Disabled,
                confirmation: Some(Confirmation {
                    target: ApprovalTarget::Write(op.clone()),
                    tier: RiskTier::T2,
                    human_approval: None,
                    allow_lossy_undo: false,
                }),
            })
        };
        let error = overlay
            .commit(&mut pipeline, |op| {
                if matches!(op, regis_core::tx::WriteOperation::SetValue { .. }) {
                    Err(RegError::PolicyDenied("test approval declined".into()))
                } else {
                    context(op)
                }
            })
            .unwrap_err();
        assert!(matches!(error, RegError::PolicyDenied(_)));
        assert_eq!(pipeline.history().len(), 1);
        assert_eq!(overlay.diff().unwrap().operations.len(), 1);
        assert!(base.list_values(&path("App\\Created")).unwrap().is_empty());
        overlay.commit(&mut pipeline, context).unwrap();
        assert_eq!(
            base.read_value(&path("App\\Created"), &units("v"))
                .unwrap()
                .data,
            RegValueData::Dword(1)
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}
#[test]
fn metadata_changes_cannot_be_silently_committed_as_data_only() {
    let base = Arc::new(MemoryBackend::new());
    base.create_key(&path("App")).unwrap();
    let overlay = OverlayBackend::new(base.clone());
    let mut state = base.capture(&[path("App")]).unwrap();
    state.keys[0].class_name = units("custom");
    overlay.restore(&state).unwrap();
    assert_eq!(overlay.diff().unwrap().metadata.len(), 1);
    assert!(overlay.diff().unwrap().operations.is_empty());
    assert!(
        base.get_key_meta(&path("App"))
            .unwrap()
            .class_name
            .is_empty()
    );
}
