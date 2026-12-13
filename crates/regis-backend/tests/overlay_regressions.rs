mod common;
use common::*;
use regis_backend::{MemoryBackend, OverlayBackend};
use regis_core::{
    RegBackend, RegError, RegReadBackend, RegValueData,
    journal::Journal,
    model::ExpertMode,
    path::PathResolver,
    pipeline::{
        ApprovalTarget, CallerKind, Confirmation, DefaultCallerPolicy, Origin, WriteContext,
        WritePipeline,
    },
    shield::{RiskTier, Shield},
    tx::WriteOperation,
};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "regis-overlay-review-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}
fn pipeline<'a>(backend: &'a dyn RegBackend, directory: &Directory) -> WritePipeline<'a> {
    let mut pipeline = WritePipeline::new(
        backend,
        PathResolver {
            current_user_sid: "sid".into(),
        },
        Shield::new(),
        &DefaultCallerPolicy,
        Journal::open(&directory.0).unwrap(),
    );
    pipeline.set_read_only(false);
    pipeline
}
fn approval(op: &WriteOperation) -> regis_core::RegResult<WriteContext> {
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
}

#[test]
fn rename_is_one_operation_and_a_failed_confirmation_keeps_the_source() {
    let base = Arc::new(MemoryBackend::new());
    let source = path(r"App\Old");
    let target = path(r"App\New");
    seed(base.as_ref(), &path(r"App\Old\Child"));
    let overlay = OverlayBackend::new(base.clone());
    overlay.rename_key(&source, &target).unwrap();
    let operation = WriteOperation::RenameKey {
        source: source.clone(),
        target: target.clone(),
    };
    assert_eq!(
        overlay.diff().unwrap().operations,
        std::slice::from_ref(&operation)
    );
    let dir = Directory::new();
    let mut pipeline = pipeline(base.as_ref(), &dir);
    assert!(
        overlay
            .commit(&mut pipeline, |op| {
                assert_eq!(op, &operation);
                Err(RegError::PolicyDenied("fixture denied".into()))
            })
            .is_err()
    );
    assert!(base.get_key_meta(&source).is_ok());
    assert!(base.get_key_meta(&target).is_err());
    assert_eq!(overlay.commit(&mut pipeline, approval).unwrap().len(), 1);
    assert!(base.get_key_meta(&path(r"App\New\Child")).is_ok());
}

#[test]
fn simulated_child_permissions_are_explicitly_provisional() {
    let base = Arc::new(MemoryBackend::new());
    seed(base.as_ref(), &path("App"));
    let overlay = OverlayBackend::new(base);
    overlay.create_key(&path(r"App\Fresh")).unwrap();
    assert!(
        overlay
            .read_acl(&path(r"App\Fresh"))
            .unwrap()
            .summary
            .iter()
            .any(|line| line.contains("待实际创建确认"))
    );
}

#[test]
fn commit_rejects_self_and_unrelated_backends_before_callbacks() {
    let base = Arc::new(MemoryBackend::new());
    seed(base.as_ref(), &path("App"));
    let overlay = OverlayBackend::new(base.clone());
    overlay
        .set_value(&path("App"), &value("x", RegValueData::Dword(1)))
        .unwrap();
    let other = MemoryBackend::new();
    seed(&other, &path("App"));
    for backend in [&overlay as &dyn RegBackend, &other] {
        let dir = Directory::new();
        let mut pipeline = pipeline(backend, &dir);
        assert!(matches!(
            overlay.commit(&mut pipeline, |_| panic!(
                "wrong backend must not request approval"
            )),
            Err(RegError::Conflict(_))
        ));
        assert!(pipeline.history().is_empty());
    }
    assert!(base.list_values(&path("App")).unwrap().is_empty());
    assert!(other.list_values(&path("App")).unwrap().is_empty());
    assert_eq!(overlay.diff().unwrap().operations.len(), 1);
}

#[test]
fn confirmation_callback_reentry_returns_conflict_instead_of_deadlocking() {
    let base = Arc::new(MemoryBackend::new());
    seed(base.as_ref(), &path("App"));
    let overlay = OverlayBackend::new(base.clone());
    overlay
        .set_value(&path("App"), &value("x", RegValueData::Dword(1)))
        .unwrap();
    let dir = Directory::new();
    let mut pipeline = pipeline(base.as_ref(), &dir);
    overlay
        .commit(&mut pipeline, |op| {
            assert!(matches!(overlay.discard(), Err(RegError::Conflict(_))));
            assert!(matches!(
                overlay.set_value(&path("App"), &value("x", RegValueData::Dword(9))),
                Err(RegError::Conflict(_))
            ));
            approval(op)
        })
        .unwrap();
    assert_eq!(
        base.read_value(&path("App"), &units("x")).unwrap().data,
        RegValueData::Dword(1)
    );
}

#[test]
fn commit_does_not_overwrite_changes_made_during_confirmation() {
    let base = Arc::new(MemoryBackend::new());
    seed(base.as_ref(), &path("App"));
    let overlay = OverlayBackend::new(base.clone());
    overlay
        .set_value(&path("App"), &value("x", RegValueData::Dword(1)))
        .unwrap();
    let dir = Directory::new();
    let mut pipeline = pipeline(base.as_ref(), &dir);
    assert!(matches!(
        overlay.commit(&mut pipeline, |op| {
            base.set_value(&path("App"), &value("x", RegValueData::Dword(9)))?;
            approval(op)
        }),
        Err(RegError::Conflict(_))
    ));
    assert_eq!(
        base.read_value(&path("App"), &units("x")).unwrap().data,
        RegValueData::Dword(9)
    );
    assert!(pipeline.history().is_empty());
    assert!(pipeline.journal().pending().is_none());
}

#[test]
fn commit_does_not_absorb_external_changes_between_operations() {
    let base = Arc::new(MemoryBackend::new());
    seed(base.as_ref(), &path("App\\A"));
    seed(base.as_ref(), &path("App\\B"));
    let overlay = OverlayBackend::new(base.clone());
    for name in ["App\\A", "App\\B"] {
        overlay
            .set_value(&path(name), &value("x", RegValueData::Dword(1)))
            .unwrap();
    }
    let dir = Directory::new();
    let mut pipeline = pipeline(base.as_ref(), &dir);
    assert!(matches!(
        overlay.commit(&mut pipeline, |op| {
            if op.paths()[0] == &path("App\\A") {
                base.set_value(&path("App\\B"), &value("x", RegValueData::Dword(9)))?;
            }
            approval(op)
        }),
        Err(RegError::Conflict(_))
    ));
    assert_eq!(
        base.read_value(&path("App\\B"), &units("x")).unwrap().data,
        RegValueData::Dword(9)
    );
    assert_eq!(pipeline.history().len(), 1);
    assert_eq!(overlay.diff().unwrap().operations.len(), 1);
}

#[test]
fn partial_commit_updates_parent_time_without_repeating_completed_operations() {
    let base = Arc::new(MemoryBackend::new());
    seed(base.as_ref(), &path("App"));
    base.set_value(&path("App"), &value("same", RegValueData::Dword(0)))
        .unwrap();
    let overlay = OverlayBackend::new(base.clone());
    overlay
        .set_value(&path("App"), &value("same", RegValueData::Dword(0)))
        .unwrap();
    overlay.create_key(&path("App\\Child")).unwrap();
    overlay
        .set_value(&path("App\\Child"), &value("x", RegValueData::Dword(1)))
        .unwrap();
    let dir = Directory::new();
    let mut pipeline = pipeline(base.as_ref(), &dir);
    assert!(matches!(
        overlay.commit(&mut pipeline, |op| {
            if matches!(op, WriteOperation::SetValue { .. }) {
                Err(RegError::PolicyDenied("declined".into()))
            } else {
                approval(op)
            }
        }),
        Err(RegError::PolicyDenied(_))
    ));
    assert_eq!(pipeline.history().len(), 1);
    assert_eq!(overlay.diff().unwrap().operations.len(), 1);
    assert_eq!(overlay.commit(&mut pipeline, approval).unwrap().len(), 1);
    assert_eq!(pipeline.history().len(), 2);
    assert!(overlay.diff().unwrap().operations.is_empty());
}

#[test]
fn unicode_value_names_do_not_expand_into_other_registry_names() {
    let base = Arc::new(MemoryBackend::new());
    seed(base.as_ref(), &path("App"));
    base.set_value(&path("App"), &value("SS", RegValueData::Dword(1)))
        .unwrap();
    base.set_value(&path("App"), &value("ß", RegValueData::Dword(2)))
        .unwrap();
    assert_eq!(base.list_values(&path("App")).unwrap().len(), 2);
    let overlay = OverlayBackend::new(base.clone());
    overlay.delete_value(&path("App"), &units("ß")).unwrap();
    assert_eq!(
        overlay.read_value(&path("App"), &units("ss")).unwrap().data,
        RegValueData::Dword(1)
    );
    let dir = Directory::new();
    let mut pipeline = pipeline(base.as_ref(), &dir);
    let id = overlay.commit(&mut pipeline, approval).unwrap()[0];
    assert_eq!(base.list_values(&path("App")).unwrap().len(), 1);
    let conflict = regis_core::tx::UndoConflictPolicy::Abort;
    let mut context = approval(&WriteOperation::DeleteValue {
        path: path("App"),
        name: units("ß"),
    })
    .unwrap();
    context.confirmation.as_mut().unwrap().target = ApprovalTarget::Undo { id, conflict };
    pipeline.undo(id, conflict, &context).unwrap();
    assert_eq!(base.list_values(&path("App")).unwrap().len(), 2);
}

#[test]
fn live_parent_counts_do_not_underflow_or_double_count_overlay_roots() {
    let base = Arc::new(MemoryBackend::new());
    seed(base.as_ref(), &path("App\\Child"));
    let overlay = OverlayBackend::new(base.clone());
    overlay.delete_key_tree(&path("App\\Child")).unwrap();
    base.delete_key_tree(&path("App\\Child")).unwrap();
    assert_eq!(overlay.get_key_meta(&path("App")).unwrap().subkey_count, 0);
    overlay.discard().unwrap();
    overlay.create_key(&path("App\\Child")).unwrap();
    base.create_key(&path("App\\Child")).unwrap();
    assert_eq!(overlay.get_key_meta(&path("App")).unwrap().subkey_count, 1);
}
