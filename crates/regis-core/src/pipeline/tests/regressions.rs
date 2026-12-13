use super::*;

#[test]
fn validated_prefix_is_byte_exact_locked_and_never_skips_invalid_lines() {
    let dir = Directory::new();
    let backend = MemoryBackend::seeded();
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&dir.0).unwrap(),
    );
    p.execute(operation().into(), &write_context(&operation()))
        .unwrap();
    let path = p.journal().path().to_owned();
    assert!(Journal::validated_torn_prefix(&dir.0).is_err());
    drop(p);
    let good = fs::read(&path).unwrap();
    assert!(Journal::validated_torn_prefix(&dir.0).is_err());
    let partial = [good.as_slice(), b"{\"version\":"].concat();
    fs::write(&path, &partial).unwrap();
    assert_eq!(Journal::validated_torn_prefix(&dir.0).unwrap(), good);
    assert_eq!(fs::read(&path).unwrap(), partial);
    for bad in [
        b"partial".as_slice(),
        b"malformed\npartial",
        b"{\"version\":9}\npartial",
    ] {
        fs::write(&path, bad).unwrap();
        assert!(Journal::validated_torn_prefix(&dir.0).is_err());
        assert_eq!(fs::read(&path).unwrap(), bad);
    }
    let out_of_order = [good.as_slice(), good.as_slice(), b"partial"].concat();
    fs::write(&path, &out_of_order).unwrap();
    assert!(Journal::validated_torn_prefix(&dir.0).is_err());
}

#[test]
fn recovered_audits_retain_original_request_and_resolution() {
    let dir = Directory::new();
    let b = MemoryBackend::seeded();
    b.faults.lock().unwrap().fail_write_after = true;
    let mut p = pipeline(&b, &DefaultCallerPolicy, Journal::open(&dir.0).unwrap());
    let mut ctx = write_context(&operation());
    ctx.caller = CallerKind::Import;
    assert!(p.execute(operation().into(), &ctx).is_err());
    let id = p.journal().pending().unwrap().entry.id;
    let choice = RecoveryChoice::Complete;
    let abort = UndoConflictPolicy::Abort;
    p.recover(choice, abort, &recovery_context(id, choice, abort))
        .unwrap();
    drop(p);
    let log = Journal::open(&dir.0).unwrap();
    let audit = &log.audits()[0];
    assert_eq!(audit.requested_by.caller, CallerKind::Import);
    assert_eq!(audit.context.caller, CallerKind::Gui);
    assert_eq!(audit.recovery_choice, Some(choice));
}

#[test]
fn consecutive_value_undo_rebases_only_the_previous_matching_image_on_reopen() {
    for root in ["", r"Software\Acme"] {
        for external in [false, true] {
            let dir = Directory::new();
            let b = MemoryBackend::seeded();
            b.faults.lock().unwrap().unstable_timestamps = true;
            b.faults.lock().unwrap().fail_restore = true;
            let mut p = pipeline(&b, &DefaultCallerPolicy, Journal::open(&dir.0).unwrap());
            let mut write = |number| {
                let op = WriteOperation::SetValue {
                    path: path(root),
                    value: raw(number),
                };
                p.execute(op.clone().into(), &write_context(&op)).unwrap()
            };
            let first = write(2);
            let second = write(3);
            let abort = UndoConflictPolicy::Abort;
            p.undo(second, abort, &undo_context(second, abort)).unwrap();
            drop(p);
            assert_eq!(
                b.keys.lock().unwrap()[&path(root)].last_write_time,
                Some(103)
            );
            if external {
                b.keys
                    .lock()
                    .unwrap()
                    .get_mut(&path(root))
                    .unwrap()
                    .last_write_time = Some(104);
            }
            let mut p = pipeline(&b, &DefaultCallerPolicy, Journal::open(&dir.0).unwrap());
            let undo = p.undo(first, abort, &undo_context(first, abort));
            if external {
                assert!(matches!(undo, Err(RegError::Conflict(_))));
                assert_eq!(p.history().len(), 1);
            } else {
                undo.unwrap();
                assert!(p.history().is_empty());
                assert_eq!(b.keys.lock().unwrap()[&path(root)].values, vec![raw(1)]);
            }
            assert!(!b.calls.lock().unwrap().contains(&"restore"));
        }
    }
}

#[test]
fn parent_preflight_distinguishes_missing_and_unknown_without_pending() {
    for unknown in [false, true] {
        let dir = Directory::new();
        let b = MemoryBackend::seeded();
        b.faults.lock().unwrap().unknown_status = unknown;
        let mut p = pipeline(&b, &DefaultCallerPolicy, Journal::open(&dir.0).unwrap());
        let op = WriteOperation::CreateKey {
            path: path(r"Software\Missing\New"),
        };
        let error = p
            .execute(op.clone().into(), &write_context(&op))
            .unwrap_err();
        assert!(matches!(
            (unknown, error),
            (true, RegError::UnknownTarget(_)) | (false, RegError::NotFound(_))
        ));
        assert!(p.journal().pending().is_none());
        assert!(p.history().is_empty());
        assert!(!b.calls.lock().unwrap().contains(&"create"));
        p.execute(operation().into(), &write_context(&operation()))
            .unwrap();
    }
}

#[test]
fn no_tree_delete_or_rename_without_a_restorable_preimage() {
    for missing_acl in [false, true] {
        let dir = Directory::new();
        let b = MemoryBackend::seeded();
        let child = path(r"Software\Acme\Child");
        b.insert(child.clone(), vec![]);
        if missing_acl {
            b.keys.lock().unwrap().get_mut(&child).unwrap().acl = None;
        } else {
            b.faults.lock().unwrap().incomplete = true;
        }
        let mut p = pipeline(&b, &DefaultCallerPolicy, Journal::open(&dir.0).unwrap());
        for op in [
            WriteOperation::DeleteKey {
                path: path(r"Software\Acme"),
            },
            WriteOperation::RenameKey {
                source: path(r"Software\Acme"),
                target: path(r"Software\Other"),
            },
        ] {
            let mut ctx = write_context(&op);
            ctx.confirmation.as_mut().unwrap().allow_lossy_undo = true;
            assert!(matches!(
                p.execute(op.into(), &ctx),
                Err(RegError::Unsupported(_))
            ));
            assert!(p.journal().pending().is_none());
        }
        assert!(b.keys.lock().unwrap().contains_key(&child));
    }
}

#[test]
fn interrupted_forward_write_never_silently_replaces_an_external_acl() {
    for choice in [RecoveryChoice::Complete, RecoveryChoice::Rollback] {
        for acl in [Some(vec![77]), None] {
            let dir = Directory::new();
            let b = MemoryBackend::seeded();
            b.faults.lock().unwrap().fail_write_after = true;
            let mut p = pipeline(&b, &DefaultCallerPolicy, Journal::open(&dir.0).unwrap());
            assert!(
                p.execute(operation().into(), &write_context(&operation()))
                    .is_err()
            );
            let id = p.journal().pending().unwrap().entry.id;
            drop(p);
            b.keys
                .lock()
                .unwrap()
                .get_mut(&path(r"Software\Acme"))
                .unwrap()
                .acl = acl.clone();
            let mut p = pipeline(&b, &DefaultCallerPolicy, Journal::open(&dir.0).unwrap());
            let abort = UndoConflictPolicy::Abort;
            assert!(matches!(
                p.recover(choice, abort, &recovery_context(id, choice, abort)),
                Err(RegError::Conflict(_))
            ));
            assert!(p.journal().pending().is_some());
            assert!(!b.calls.lock().unwrap().contains(&"restore"));
            assert_eq!(b.keys.lock().unwrap()[&path(r"Software\Acme")].acl, acl);
        }
    }
}

#[test]
fn planned_baseline_is_checked_after_authorization_and_before_journaling() {
    let dir = Directory::new();
    let backend = MemoryBackend::seeded();
    let mut baseline = backend.capture(&[path(r"Software\Acme")]).unwrap();
    baseline.keys[0].values = vec![raw(99)];
    let op = operation();
    let ctx = write_context(&op);
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&dir.0).unwrap(),
    );
    p.set_read_only(true);
    assert!(matches!(
        p.execute_if_unchanged(op.clone().into(), &ctx, &baseline),
        Err(RegError::ReadOnlyLocked)
    ));
    p.set_read_only(false);
    assert!(matches!(
        p.execute_if_unchanged(op.clone().into(), &ctx, &baseline),
        Err(RegError::Conflict(_))
    ));
    assert!(p.journal().pending().is_none());
    assert!(p.history().is_empty());
    assert!(!backend.calls.lock().unwrap().contains(&"set"));

    let critical = WriteOperation::DeleteKey { path: path("SAM") };
    let mut ai = write_context(&critical);
    ai.origin = Origin::Ai;
    assert!(matches!(
        p.execute_if_unchanged(critical.into(), &ai, &baseline),
        Err(RegError::HighRiskBlocked(_))
    ));
    let baseline = backend.capture(&[path(r"Software\Acme")]).unwrap();
    p.execute_if_unchanged(op.into(), &ctx, &baseline).unwrap();
}

#[test]
fn recovery_completes_created_key_without_restoring_unknown_metadata() {
    for after_mutation in [false, true] {
        let dir = Directory::new();
        let backend = MemoryBackend::seeded();
        let op = WriteOperation::CreateKey {
            path: path(r"Software\New"),
        };
        {
            let mut faults = backend.faults.lock().unwrap();
            faults.fail_write_before = !after_mutation;
            faults.fail_write_after = after_mutation;
        }
        let mut p = pipeline(
            &backend,
            &DefaultCallerPolicy,
            Journal::open(&dir.0).unwrap(),
        );
        assert!(p.execute(op.clone().into(), &write_context(&op)).is_err());
        let id = p.journal().pending().unwrap().entry.id;
        drop(p);
        *backend.faults.lock().unwrap() = Faults {
            fail_restore: true,
            ..Faults::default()
        };
        let mut p = pipeline(
            &backend,
            &DefaultCallerPolicy,
            Journal::open(&dir.0).unwrap(),
        );
        p.recover(
            RecoveryChoice::Complete,
            UndoConflictPolicy::Abort,
            &recovery_context(id, RecoveryChoice::Complete, UndoConflictPolicy::Abort),
        )
        .unwrap();
        assert!(!backend.calls.lock().unwrap().contains(&"restore"));
        assert_eq!(
            backend.keys.lock().unwrap()[&path(r"Software\New")].last_write_time,
            Some(101)
        );
        assert_eq!(p.history().len(), 1);
        assert!(p.journal().pending().is_none());
    }
}

#[test]
fn completion_of_applied_write_preserves_actual_postimage() {
    let dir = Directory::new();
    let backend = MemoryBackend::seeded();
    backend.faults.lock().unwrap().fail_write_after = true;
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&dir.0).unwrap(),
    );
    assert!(
        p.execute(operation().into(), &write_context(&operation()))
            .is_err()
    );
    let actual = backend.keys.lock().unwrap().clone();
    let id = p.journal().pending().unwrap().entry.id;
    drop(p);
    backend.faults.lock().unwrap().fail_restore = true;
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&dir.0).unwrap(),
    );
    p.recover(
        RecoveryChoice::Complete,
        UndoConflictPolicy::Abort,
        &recovery_context(id, RecoveryChoice::Complete, UndoConflictPolicy::Abort),
    )
    .unwrap();
    assert_eq!(*backend.keys.lock().unwrap(), actual);
    assert!(!backend.calls.lock().unwrap().contains(&"restore"));
}

#[test]
fn journal_rejects_rollback_completion_without_a_durable_recovery_intent() {
    let dir = Directory::new();
    let backend = MemoryBackend::seeded();
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&dir.0).unwrap(),
    );
    let op = WriteOperation::SetValue {
        path: path(r"Software\Acme"),
        value: raw(1),
    };
    p.execute(op.clone().into(), &write_context(&op)).unwrap();
    let file = p.journal().path().to_owned();
    drop(p);
    let log = fs::read_to_string(&file)
        .unwrap()
        .replace("\"Committed\"", "\"RolledBack\"");
    fs::write(file, log).unwrap();
    assert!(matches!(
        Journal::open(&dir.0),
        Err(RegError::InvalidJournal(_))
    ));
}

#[test]
fn interrupted_forced_restore_still_requires_metadata_on_restart() {
    let dir = Directory::new();
    let backend = MemoryBackend::seeded();
    backend.faults.lock().unwrap().fail_write_before = true;
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&dir.0).unwrap(),
    );
    assert!(
        p.execute(operation().into(), &write_context(&operation()))
            .is_err()
    );
    let id = p.journal().pending().unwrap().entry.id;
    backend
        .keys
        .lock()
        .unwrap()
        .get_mut(&path(r"Software\Acme"))
        .unwrap()
        .values = vec![raw(99)];
    backend.faults.lock().unwrap().bad_metadata_restore = true;
    assert!(matches!(
        p.recover(
            RecoveryChoice::Complete,
            UndoConflictPolicy::ForceUndo,
            &recovery_context(id, RecoveryChoice::Complete, UndoConflictPolicy::ForceUndo),
        ),
        Err(RegError::Conflict(_))
    ));
    drop(p);
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&dir.0).unwrap(),
    );
    assert!(matches!(
        p.recover(
            RecoveryChoice::Complete,
            UndoConflictPolicy::Abort,
            &recovery_context(id, RecoveryChoice::Complete, UndoConflictPolicy::Abort),
        ),
        Err(RegError::Conflict(_))
    ));
    assert!(p.history().is_empty());
    backend.faults.lock().unwrap().bad_metadata_restore = false;
    // The failed attempt left an unexpected ACL. A fresh, explicitly
    // authorized decision is required before replacing it.
    p.recover(
        RecoveryChoice::Complete,
        UndoConflictPolicy::ForceUndo,
        &recovery_context(id, RecoveryChoice::Complete, UndoConflictPolicy::ForceUndo),
    )
    .unwrap();
    assert_eq!(
        backend.keys.lock().unwrap()[&path(r"Software\Acme")].acl,
        Some(vec![1, 2])
    );
    assert_eq!(p.history().len(), 1);
}

#[test]
fn rollback_of_unapplied_write_does_not_mutate_the_preimage() {
    let dir = Directory::new();
    let backend = MemoryBackend::seeded();
    backend.faults.lock().unwrap().fail_write_before = true;
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&dir.0).unwrap(),
    );
    assert!(
        p.execute(operation().into(), &write_context(&operation()))
            .is_err()
    );
    let id = p.journal().pending().unwrap().entry.id;
    backend.faults.lock().unwrap().fail_restore = true;
    p.recover(
        RecoveryChoice::Rollback,
        UndoConflictPolicy::Abort,
        &recovery_context(id, RecoveryChoice::Rollback, UndoConflictPolicy::Abort),
    )
    .unwrap();
    assert!(!backend.calls.lock().unwrap().contains(&"restore"));
    assert!(p.history().is_empty());
}

#[test]
fn nested_parent_child_undo_rebases_descendants_and_parent_timestamp_across_restart() {
    let dir = Directory::new();
    let backend = MemoryBackend::seeded();
    let parent = path(r"Software\Acme");
    let alpha = path(r"Software\Acme\Alpha");
    let beta = path(r"Software\Acme\Beta");
    backend.insert(alpha.clone(), vec![raw(10)]);
    backend.insert(beta.clone(), vec![raw(20)]);
    backend.faults.lock().unwrap().unstable_timestamps = true;

    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&dir.0).unwrap(),
    );
    let op_parent = WriteOperation::SetValue {
        path: parent.clone(),
        value: raw(99),
    };
    let op_alpha = WriteOperation::SetValue {
        path: alpha.clone(),
        value: raw(11),
    };
    let op_beta = WriteOperation::DeleteKey { path: beta.clone() };

    let id_parent = p
        .execute(op_parent.clone().into(), &write_context(&op_parent))
        .unwrap();
    let id_alpha = p
        .execute(op_alpha.clone().into(), &write_context(&op_alpha))
        .unwrap();
    let id_beta = p
        .execute(op_beta.clone().into(), &write_context(&op_beta))
        .unwrap();
    // Simulate Win32 bumping parent last_write_time when a direct child key is deleted.
    backend
        .keys
        .lock()
        .unwrap()
        .get_mut(&parent)
        .unwrap()
        .last_write_time = Some(200);
    drop(p);

    // Reopen journal across simulated restart and undo all 3 steps in reverse order.
    let mut p = pipeline(
        &backend,
        &DefaultCallerPolicy,
        Journal::open(&dir.0).unwrap(),
    );
    let abort = UndoConflictPolicy::Abort;
    p.undo(id_beta, abort, &undo_context(id_beta, abort))
        .unwrap();
    // Simulate Win32 bumping parent last_write_time when Beta is recreated during undo.
    backend
        .keys
        .lock()
        .unwrap()
        .get_mut(&parent)
        .unwrap()
        .last_write_time = Some(201);
    p.undo(id_alpha, abort, &undo_context(id_alpha, abort))
        .unwrap();
    p.undo(id_parent, abort, &undo_context(id_parent, abort))
        .unwrap();

    assert!(p.history().is_empty());
    assert_eq!(backend.keys.lock().unwrap()[&parent].values, vec![raw(1)]);
    assert_eq!(backend.keys.lock().unwrap()[&alpha].values, vec![raw(10)]);
    assert_eq!(backend.keys.lock().unwrap()[&beta].values, vec![raw(20)]);
}
