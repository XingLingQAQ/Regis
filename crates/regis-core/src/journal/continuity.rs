//! No registry access. Only synthetic per-test directories created by Directory.
use super::*;
use crate::pipeline::{
    ApprovalTarget, DefaultCallerPolicy,
    tests::{Directory, MemoryBackend, context, operation, pipeline},
};
use crate::shield::RiskTier;

fn v1_lines() -> Vec<Vec<u8>> {
    let dir = Directory::new();
    let b = MemoryBackend::seeded();
    let mut write = pipeline(&b, &DefaultCallerPolicy, Journal::open(&dir.0).unwrap());
    let op = operation();
    let ctx = context(ApprovalTarget::Write(op.clone()), RiskTier::T2);
    write.execute(op.into(), &ctx).unwrap();
    drop(write);
    let data = fs::read(dir.0.join(LOG_NAME)).unwrap();
    let mut lines: Vec<_> = data
        .split_inclusive(|b| *b == b'\n')
        .map(<[u8]>::to_vec)
        .collect();
    let line: Line<Event> = serde_json::from_slice(&lines[0]).unwrap();
    let Event::Prepared(entry) = line.event else {
        panic!()
    };
    let attempt = RecoveryAttempt {
        before: entry.before,
        desired: entry.desired,
        choice: RecoveryChoice::Complete,
        verify_metadata: true,
        audit: entry.audit,
        forced: false,
    };
    let mut old = serde_json::to_value(Line {
        version: 1,
        event: Event::Recovery {
            id: 1,
            attempt: Box::new(attempt),
        },
    })
    .unwrap();
    old["event"]["Recovery"]["attempt"]
        .as_object_mut()
        .unwrap()
        .remove("verify_metadata")
        .unwrap();
    let mut recovery = serde_json::to_vec(&old).unwrap();
    recovery.push(b'\n');
    lines.insert(1, recovery);
    lines
}

#[test]
fn bounded_frame_respects_large_crlf_record_following_event_and_torn_input() {
    let dir = Directory::new();
    let file = dir.0.join(LOG_NAME);
    let lines = v1_lines();
    let mut first = lines[0][..lines[0].len() - 1].to_vec();
    first.resize(REPLAY_BUFFER + 12_345, b' ');
    first.extend_from_slice(b"\r\n");
    let data = [first.as_slice(), &lines[1], &lines[2]].concat();
    let mut reader = BufReader::with_capacity(2033, std::io::Cursor::new(&data));
    let mut scratch = Vec::new();
    assert_eq!(
        scan_frame(&mut reader, &mut scratch).unwrap(),
        (first.len(), true)
    );
    assert_eq!(scratch.len(), REPLAY_BUFFER);
    assert_eq!(
        scan_frame(&mut reader, &mut scratch).unwrap(),
        (lines[1].len(), true)
    );
    fs::write(&file, &data).unwrap();
    let w = Journal::open(&dir.0).unwrap();
    assert_eq!(w.history().len(), 1);
    assert_eq!(w.next_id(), 2);
    drop(w);
    let partial = [first.as_slice(), &lines[1][..11]].concat();
    fs::write(&file, &partial).unwrap();
    assert_eq!(Journal::validated_torn_prefix(&dir.0).unwrap(), first);
    assert_eq!(fs::read(&file).unwrap(), partial);
    let mut invalid = first.clone();
    invalid[1] = b'!';
    invalid.extend_from_slice(b"truncated");
    fs::write(&file, &invalid).unwrap();
    assert!(Journal::repair_torn_tail(&dir.0).is_err());
    assert_eq!(fs::read(&file).unwrap(), invalid);
}

#[test]
fn synthetic_v1_prepare_recovery_finish_boundaries_and_single_writer() {
    let dir = Directory::new();
    let file = dir.0.join(LOG_NAME);
    let lines = v1_lines();
    for boundary in 0..=3 {
        let bytes = lines[..boundary].concat();
        fs::write(&file, &bytes).unwrap();
        let j = Journal::open(&dir.0).unwrap();
        assert_eq!(j.pending().is_some(), matches!(boundary, 1 | 2));
        if boundary == 2 {
            assert!(
                j.pending()
                    .unwrap()
                    .recovery
                    .as_ref()
                    .unwrap()
                    .verify_metadata
            );
        }
        assert_eq!(j.audits().len(), usize::from(boundary == 3));
        assert_eq!(j.history().len(), usize::from(boundary == 3));
        assert_eq!(j.next_id(), if boundary == 0 { 1 } else { 2 });
        assert!(Journal::open(&dir.0).is_err());
        assert!(Journal::read_only_snapshot(&dir.0).is_err());
        assert!(Journal::repair_torn_tail(&dir.0).is_err());
        assert!(!j.write_failed);
        drop(j);
        let ro = Journal::read_only_snapshot(&dir.0).unwrap();
        assert!(ro.ensure_ready().is_err());
        assert_eq!(fs::read(&file).unwrap(), bytes);
        assert_eq!(
            Journal::open(&dir.0).unwrap().history().len(),
            usize::from(boundary == 3)
        );
    }
}

#[test]
fn synthetic_short_writes_are_detected_without_touching_the_input() {
    let dir = Directory::new();
    let file = dir.0.join(LOG_NAME);
    let lines = v1_lines();
    for i in 0..lines.len() {
        let prefix = lines[..i].concat();
        for cut in [1, lines[i].len() / 2, lines[i].len() - 1] {
            let bytes = [prefix.as_slice(), &lines[i][..cut]].concat();
            fs::write(&file, &bytes).unwrap();
            assert!(Journal::open(&dir.0).is_err());
            if i == 0 {
                assert!(Journal::validated_torn_prefix(&dir.0).is_err());
            } else {
                assert_eq!(Journal::validated_torn_prefix(&dir.0).unwrap(), prefix);
            }
            assert_eq!(fs::read(&file).unwrap(), bytes);
            assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
        }
    }
}

#[test]
fn synthetic_complete_unknown_or_wrong_order_records_never_become_torn() {
    let dir = Directory::new();
    let file = dir.0.join(LOG_NAME);
    let rows = v1_lines();
    let mut unsupported: serde_json::Value = serde_json::from_slice(&rows[0]).unwrap();
    unsupported["version"] = serde_json::json!(2);
    let mut unsupported = serde_json::to_vec(&unsupported).unwrap();
    unsupported.push(b'\n');
    for bytes in [
        unsupported,
        rows[1].clone(),
        rows[2].clone(),
        [rows[0].as_slice(), &rows[0]].concat(),
        b"not-json\nshort".to_vec(),
    ] {
        fs::write(&file, &bytes).unwrap();
        assert!(Journal::read_only_snapshot(&dir.0).is_err());
        assert!(Journal::validated_torn_prefix(&dir.0).is_err());
        assert_eq!(fs::read(&file).unwrap(), bytes);
    }
}

#[test]
fn value_replay_checks_exact_v1_projection_without_rebuilding_unchanged_subtrees() {
    use crate::{
        RegBackend, RegValueData,
        pipeline::tests::path,
        tx::{RawValue, WriteOperation},
    };
    let key = path(r"Software\Acme");
    let mut before = MemoryBackend::seeded()
        .capture(std::slice::from_ref(&key))
        .unwrap();
    let mut child = before.keys[0].clone();
    child.path = path(r"Software\Acme\Child");
    child.values[0].data = RegValueData::Binary(vec![9; 128 * 1024]);
    before.keys.push(child);
    before.keys[0].values.push(RawValue {
        name: vec![65],
        data: RegValueData::Dword(7),
    });
    before.normalize().unwrap();
    let replace = |name| WriteOperation::SetValue {
        path: key.clone(),
        value: RawValue {
            name,
            data: RegValueData::Dword(2),
        },
    };
    for op in [
        replace(vec![97]),
        replace(vec![]),
        replace(vec![0xdfff, 0]),
        replace(vec![90]),
        WriteOperation::DeleteValue {
            path: key.clone(),
            name: vec![97],
        },
    ] {
        let mut after = before.project(&op).unwrap();
        assert!(before.matches_projection(&op, &after).unwrap());
        after.keys[1].acl = Some(vec![42]);
        assert!(!before.matches_projection(&op, &after).unwrap());
        after.keys[1].acl = before.keys[1].acl.clone();
        after.keys[0].last_write_time = Some(77);
        assert!(!before.matches_projection(&op, &after).unwrap());
        after.keys[0].last_write_time = before.keys[0].last_write_time;
        after.keys[0].values.clear();
        assert!(!before.matches_projection(&op, &after).unwrap());
    }
    let missing = WriteOperation::DeleteValue {
        path: key,
        name: vec![90],
    };
    assert!(!before.matches_projection(&missing, &before).unwrap());
}

#[test]
fn review_stamp_is_local_to_one_open_pending_revision() {
    let d = Directory::new();
    let lines = v1_lines();
    fs::write(d.0.join(LOG_NAME), &lines[0]).unwrap();
    let mut journal = Journal::open(&d.0).unwrap();
    let first = journal.recovery_stamp().unwrap();
    let other = journal.recovery_stamp().unwrap();
    assert!(journal.accepts_recovery_stamp(&first));
    assert!(journal.accepts_recovery_stamp(&other));
    let line: Line<Event> = serde_json::from_slice(&lines[1]).unwrap();
    let Event::Recovery { id, attempt } = line.event else {
        unreachable!()
    };
    journal.start_recovery(id, *attempt).unwrap();
    assert_eq!(journal.pending().unwrap().entry.id, id);
    assert!(!journal.accepts_recovery_stamp(&first));
    assert!(!journal.accepts_recovery_stamp(&other));
    let second = journal.recovery_stamp().unwrap();
    assert!(journal.accepts_recovery_stamp(&second));
    drop(journal);
    let mut reopened = Journal::open(&d.0).unwrap();
    assert!(!reopened.accepts_recovery_stamp(&second));
    let fresh = reopened.recovery_stamp().unwrap();
    assert!(reopened.accepts_recovery_stamp(&fresh));
    let line: Line<Event> = serde_json::from_slice(&lines[2]).unwrap();
    let Event::Finished {
        id,
        after,
        outcome,
        audit,
        forced,
    } = line.event
    else {
        unreachable!()
    };
    reopened.finish(id, *after, outcome, audit, forced).unwrap();
    assert!(reopened.recovery_stamp().is_none());
    assert!(!reopened.accepts_recovery_stamp(&fresh));
}
