use crate::{
    RegError, RegResult,
    model::UndoLossReport,
    pipeline::{CallerKind, Origin},
    shield::RiskAssessment,
    tx::{CapturedState, UndoRecord, UndoStack, WriteOperation},
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

const LOG_NAME: &str = "undo.jsonl";
// Bound individual JSON allocations, not the total file readable by a stream.
const MAX_RECORD_BYTES: usize = 384 * 1024 * 1024;
const MAX_PREFIX_BYTES: usize = 512 * 1024 * 1024;

// Keep the v1 wire format and the lock on the original log. Small records are
// serialized once; for large ones only the byte count is retained until a full
// preflight succeeds. No oversized event reaches the file.
const INLINE_BYTES: usize = 64 * 1024;
// Ordinary replay keeps at most this much raw JSON for each record. An
// explicit prefix export must, independently, preserve every original byte.
const REPLAY_BUFFER: usize = 2 * 1024 * 1024;

fn scan_frame(reader: &mut impl BufRead, bytes: &mut Vec<u8>) -> RegResult<(usize, bool)> {
    bytes.clear();
    let limit = REPLAY_BUFFER;
    let mut count = reader
        .by_ref()
        .take(limit as u64)
        .read_until(b'\n', bytes)?;
    let mut complete = bytes.last() == Some(&b'\n');
    // Determine completeness before decoding: a torn last line and malformed
    // JSON terminated by LF must not take the same repair path.
    while !complete && count >= limit && count <= MAX_RECORD_BYTES {
        let block = reader.fill_buf()?;
        if block.is_empty() {
            break;
        }
        let newline = block.iter().position(|b| *b == b'\n');
        let n = newline.map_or(block.len(), |p| p + 1);
        complete = newline.is_some();
        reader.consume(n);
        count = count.saturating_add(n);
    }
    Ok((count, complete))
}
#[derive(Default)]
struct RecordBuffer {
    bytes: Vec<u8>,
    len: usize,
    oversized: bool,
}
impl Write for RecordBuffer {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        // One byte is reserved for the record delimiter.
        let next = self.len.saturating_add(data.len());
        if next >= MAX_RECORD_BYTES {
            self.oversized = true;
            return Err(std::io::Error::other(
                "journal record exceeds the size limit",
            ));
        }
        if next <= INLINE_BYTES {
            self.bytes
                .try_reserve(data.len())
                .map_err(std::io::Error::other)?;
            self.bytes.extend_from_slice(data);
        }
        self.len = next;
        Ok(data.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Manual tail repair is never implicit. Preserve the original bytes before
/// shortening anything, and never overwrite an earlier recovery copy.
fn preserve_before_repair(directory: &Path, source: &mut File) -> RegResult<()> {
    let mut copy = None;
    for slot in 0..100 {
        let name = directory.join(format!("undo.pre-repair-{slot:02}.jsonl"));
        match OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(name)
        {
            Ok(file) => {
                copy = Some(file);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    let mut copy = copy.ok_or_else(|| {
        RegError::Unsupported("archive slots full; retain the original journal".into())
    })?;
    source.rewind()?;
    let count = std::io::copy(source, &mut copy)?;
    copy.sync_all()?;
    if count != source.metadata()?.len() || copy.metadata()?.len() != count {
        return Err(RegError::InvalidJournal(
            "repair archive length mismatch".into(),
        ));
    }
    source.rewind()?;
    copy.rewind()?;
    let mut chunk = [0u8; 8192];
    let mut saved = [0u8; 8192];
    loop {
        let n = source.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        copy.read_exact(&mut saved[..n])?;
        if chunk[..n] != saved[..n] {
            return Err(RegError::InvalidJournal(
                "repair archive verification failed".into(),
            ));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecoveryChoice {
    Complete,
    Rollback,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum JournalAction {
    Write(WriteOperation),
    Undo { record_id: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditContext {
    pub caller: CallerKind,
    pub origin: Origin,
    pub risk: RiskAssessment,
    pub unix_millis: u128,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FinishOutcome {
    Committed,
    RolledBack,
    Aborted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditRecord {
    pub id: u64,
    /// Context that finalized the transaction (kept for existing callers).
    pub context: AuditContext,
    pub requested_by: AuditContext,
    pub recovery_choice: Option<RecoveryChoice>,
    pub outcome: FinishOutcome,
    pub forced: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreparedEntry {
    pub id: u64,
    pub action: JournalAction,
    pub before: CapturedState,
    pub desired: CapturedState,
    pub loss_report: UndoLossReport,
    pub large_subtree: bool,
    pub audit: AuditContext,
    pub forced: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryAttempt {
    pub before: CapturedState,
    pub desired: CapturedState,
    pub choice: RecoveryChoice,
    #[serde(default = "require_metadata")]
    pub verify_metadata: bool,
    pub audit: AuditContext,
    pub forced: bool,
}

fn require_metadata() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingEntry {
    pub entry: PreparedEntry,
    pub recovery: Option<RecoveryAttempt>,
}

#[derive(Debug, Serialize, Deserialize)]
enum Event {
    Prepared(Box<PreparedEntry>),
    Recovery {
        id: u64,
        attempt: Box<RecoveryAttempt>,
    },
    Finished {
        id: u64,
        after: Box<CapturedState>,
        outcome: FinishOutcome,
        audit: AuditContext,
        forced: bool,
    },
}

#[derive(Serialize, Deserialize)]
struct Line<T> {
    version: u32,
    event: T,
}

/// Process-local identity for a single outstanding event in one open journal.
/// This is never serialized, compared by path, or used as write authorization.
pub struct RecoveryStamp(std::sync::Arc<()>);

#[derive(Debug)]
pub struct Journal {
    review_epoch: std::sync::OnceLock<std::sync::Arc<()>>,
    file: Option<File>,
    path: PathBuf,
    pending: Option<PendingEntry>,
    history: UndoStack,
    audits: Vec<AuditRecord>,
    next_id: u64,
    write_failed: bool,
}

impl Journal {
    pub fn open(directory: impl AsRef<Path>) -> RegResult<Self> {
        fs::create_dir_all(directory.as_ref())?;
        let path = directory.as_ref().join(LOG_NAME);
        let file = OpenOptions::new()
            .read(true)
            .append(true)
            .create(true)
            .open(&path)?;
        file.try_lock().map_err(std::io::Error::other)?;
        Self::load(path, file, false)
    }

    /// Read history without creating files or retaining a writer lock.
    pub fn read_only_snapshot(directory: impl AsRef<Path>) -> RegResult<Self> {
        let path = directory.as_ref().join(LOG_NAME);
        let file = match File::open(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::unavailable(directory));
            }
            Err(e) => return Err(e.into()),
        };
        file.try_lock_shared().map_err(std::io::Error::other)?;
        Self::load(path, file, true)
    }

    /// Inert view for a host which cannot acquire or validate its journal.
    /// Never use this to replace or repair the on-disk log.
    pub fn unavailable(directory: impl AsRef<Path>) -> Self {
        Self {
            file: None,
            path: directory.as_ref().join(LOG_NAME),
            pending: None,
            history: UndoStack::default(),
            audits: vec![],
            next_id: 1,
            write_failed: false,
            review_epoch: std::sync::OnceLock::new(),
        }
    }

    fn load(path: PathBuf, file: File, read_only: bool) -> RegResult<Self> {
        let mut journal = Self::unavailable(path.parent().unwrap_or(Path::new("")));
        journal.path = path;
        journal.replay(&file, None, None)?;
        journal.file = (!read_only).then_some(file);
        Ok(journal)
    }

    /// Return the exact complete prefix of a torn file. The source is opened
    /// read-only and stays locked through validation; no directory is created.
    pub fn validated_torn_prefix(directory: impl AsRef<Path>) -> RegResult<Vec<u8>> {
        let mut journal = Self::unavailable(directory);
        let file = File::open(&journal.path)?;
        file.try_lock_shared().map_err(std::io::Error::other)?;
        let mut prefix = Vec::new();
        journal.replay(&file, Some(&mut prefix), None)?;
        Ok(prefix)
    }

    fn replay(
        &mut self,
        file: &File,
        mut prefix: Option<&mut Vec<u8>>,
        repair: Option<&mut u64>,
    ) -> RegResult<()> {
        let mut validated = 0u64;
        let mut reader = BufReader::new(file);
        let mut bytes = Vec::new();
        let mut index = 0;
        loop {
            let (count, complete) = scan_frame(&mut reader, &mut bytes)?;
            if count == 0 {
                return if prefix.is_some() || repair.is_some() {
                    Err(RegError::InvalidJournal(
                        "no incomplete final record".into(),
                    ))
                } else {
                    Ok(())
                };
            }
            if count > MAX_RECORD_BYTES {
                return Err(RegError::InvalidJournal(
                    "journal record exceeds the size limit".into(),
                ));
            }
            if !complete {
                if let Some(end) = repair {
                    *end = validated;
                    return Ok(());
                }
                return if prefix.is_some() && index > 0 {
                    Ok(())
                } else {
                    Err(RegError::InvalidJournal(
                        "incomplete final line; retain the original journal for review".into(),
                    ))
                };
            }
            index += 1;
            let decoded = if count == bytes.len() {
                serde_json::from_slice(&bytes[..count - 1])
            } else {
                // Replay from the same locked handle, at the validated byte
                // offset; never reopen or replace the journal path. The take
                // boundary keeps serde from consuming a following transaction.
                reader.seek(SeekFrom::Start(validated))?;
                serde_json::from_reader(reader.by_ref().take(count as u64))
            };
            let line: Line<Event> =
                decoded.map_err(|e| RegError::InvalidJournal(format!("line {index}: {e}")))?;
            if line.version != 1 {
                return Err(RegError::InvalidJournal(format!(
                    "unsupported journal version: {}",
                    line.version
                )));
            }
            self.check_event(&line.event)?;
            self.apply_event(line.event);
            validated = validated
                .checked_add(count as u64)
                .ok_or_else(|| RegError::InvalidJournal("journal length overflow".into()))?;
            if let Some(out) = prefix.as_deref_mut() {
                if out.len().saturating_add(count) > MAX_PREFIX_BYTES {
                    return Err(RegError::Unsupported(
                        "journal prefix too large for in-memory export".into(),
                    ));
                }
                if count == bytes.len() {
                    out.extend_from_slice(&bytes);
                } else {
                    // Export uses original bytes, not normalized serialization.
                    let initial = out.len();
                    out.try_reserve_exact(count).map_err(|_| {
                        RegError::Unsupported("not enough memory for journal prefix".into())
                    })?;
                    out.resize(initial + count, 0);
                    reader.seek(SeekFrom::Start(validated - count as u64))?;
                    reader.read_exact(&mut out[initial..])?;
                }
            }
        }
    }

    /// Discard only an unterminated final record after validating the complete
    /// prefix under the writer lock and verifying a byte-for-byte recovery copy
    /// (undo.pre-repair-NN.jsonl) in the same directory. No automatic repair.
    pub fn repair_torn_tail(directory: impl AsRef<Path>) -> RegResult<u64> {
        let directory = directory.as_ref();
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(directory.join(LOG_NAME))?;
        file.try_lock().map_err(std::io::Error::other)?;
        let length = file.metadata()?.len();
        if length == 0 {
            return Ok(0);
        }
        file.seek(SeekFrom::End(-1))?;
        let mut last = [0u8; 1];
        file.read_exact(&mut last)?;
        if last[0] == b'\n' {
            return Ok(0);
        }
        file.rewind()?;
        let mut validated = 0;
        Self::unavailable(directory).replay(&file, None, Some(&mut validated))?;
        preserve_before_repair(directory, &mut file)?;
        file.set_len(validated)?;
        file.sync_all()?;
        Ok(length - validated)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn recovery_stamp(&self) -> Option<RecoveryStamp> {
        if self.write_failed || self.pending.is_none() {
            return None;
        }
        let token = self.review_epoch.get_or_init(|| std::sync::Arc::new(()));
        Some(RecoveryStamp(token.clone()))
    }

    pub fn accepts_recovery_stamp(&self, stamp: &RecoveryStamp) -> bool {
        !self.write_failed
            && self.pending.is_some()
            && self
                .review_epoch
                .get()
                .is_some_and(|current| std::sync::Arc::ptr_eq(current, &stamp.0))
    }

    pub fn pending(&self) -> Option<&PendingEntry> {
        self.pending.as_ref()
    }
    pub fn history(&self) -> &UndoStack {
        &self.history
    }
    pub fn audits(&self) -> &[AuditRecord] {
        &self.audits
    }
    pub(crate) fn next_id(&self) -> u64 {
        self.next_id
    }

    pub(crate) fn ensure_ready(&self) -> RegResult<()> {
        if self.file.is_none() {
            Err(RegError::ReadOnlyLocked)
        } else if self.write_failed || self.pending.is_some() {
            Err(RegError::RecoveryRequired)
        } else {
            Ok(())
        }
    }

    pub(crate) fn prepare(&mut self, entry: PreparedEntry) -> RegResult<()> {
        self.append(Event::Prepared(Box::new(entry)))
    }
    pub(crate) fn start_recovery(&mut self, id: u64, attempt: RecoveryAttempt) -> RegResult<()> {
        self.append(Event::Recovery {
            id,
            attempt: Box::new(attempt),
        })
    }
    pub(crate) fn finish(
        &mut self,
        id: u64,
        after: CapturedState,
        outcome: FinishOutcome,
        audit: AuditContext,
        forced: bool,
    ) -> RegResult<()> {
        self.append(Event::Finished {
            id,
            after: Box::new(after),
            outcome,
            audit,
            forced,
        })
    }

    fn append(&mut self, event: Event) -> RegResult<()> {
        if self.write_failed {
            return Err(RegError::RecoveryRequired);
        }
        self.check_event(&event)?;
        let line = Line {
            version: 1,
            event: &event,
        };
        let mut preflight = RecordBuffer::default();
        if let Err(error) = serde_json::to_writer(&mut preflight, &line) {
            if preflight.oversized {
                return Err(RegError::Unsupported(
                    "journal record exceeds the size limit".into(),
                ));
            }
            return Err(error.into());
        }
        let file = self.file.as_mut().ok_or(RegError::ReadOnlyLocked)?;
        self.write_failed = true;
        if preflight.len == preflight.bytes.len() {
            preflight.bytes.push(b'\n');
            file.write_all(&preflight.bytes)?;
        } else {
            let mut writer = BufWriter::with_capacity(INLINE_BYTES, &mut *file);
            serde_json::to_writer(&mut writer, &line)?;
            writer.write_all(b"\n")?;
            writer.flush()?;
        }
        file.flush()?;
        file.sync_data()?;
        self.write_failed = false;
        self.apply_event(event);
        Ok(())
    }

    fn check_event(&self, event: &Event) -> RegResult<()> {
        let invalid = |text: &str| RegError::InvalidJournal(text.into());
        match event {
            Event::Prepared(entry) => {
                if self.pending.is_some() || entry.id != self.next_id || entry.id == u64::MAX {
                    return Err(invalid("invalid preparation order or ID"));
                }
                check_states(&entry.before, &entry.desired)?;
                match &entry.action {
                    JournalAction::Write(op) => {
                        op.validate()?;
                        let mut roots: Vec<_> = op.paths().into_iter().cloned().collect();
                        roots.sort();
                        if roots != entry.before.roots
                            || !entry.before.matches_projection(op, &entry.desired)?
                        {
                            return Err(invalid(
                                "prepared state does not match the write operation",
                            ));
                        }
                    }
                    JournalAction::Undo { record_id } => {
                        let record = self.history.get(*record_id)?;
                        if entry.desired != record.before {
                            return Err(invalid(
                                "undo target does not match the recorded preimage",
                            ));
                        }
                    }
                }
            }
            Event::Recovery { id, attempt } => {
                let pending = self
                    .pending
                    .as_ref()
                    .filter(|p| p.entry.id == *id)
                    .ok_or_else(|| invalid("recovery has no pending entry"))?;
                check_states(&attempt.before, &attempt.desired)?;
                let expected = match attempt.choice {
                    RecoveryChoice::Complete => &pending.entry.desired,
                    RecoveryChoice::Rollback => &pending.entry.before,
                };
                if &attempt.desired != expected {
                    return Err(invalid("recovery target differs from recorded state"));
                }
            }
            Event::Finished {
                id, after, outcome, ..
            } => {
                let pending = self
                    .pending
                    .as_ref()
                    .filter(|p| p.entry.id == *id)
                    .ok_or_else(|| invalid("completion has no pending entry"))?;
                check_states(&pending.entry.before, after)?;
                match (&pending.recovery, outcome) {
                    (None, FinishOutcome::RolledBack) | (Some(_), FinishOutcome::Aborted) => {
                        return Err(invalid("completion has no matching recovery intent"));
                    }
                    (Some(attempt), outcome) => {
                        let expected = match attempt.choice {
                            RecoveryChoice::Complete => FinishOutcome::Committed,
                            RecoveryChoice::Rollback => FinishOutcome::RolledBack,
                        };
                        if *outcome != expected {
                            return Err(invalid("completion contradicts recovery intent"));
                        }
                    }
                    _ => {}
                }
                let expected = match outcome {
                    FinishOutcome::Committed => Some(&pending.entry.desired),
                    FinishOutcome::RolledBack => Some(&pending.entry.before),
                    FinishOutcome::Aborted => None,
                };
                if expected.is_some_and(|expected| !expected.same_data(after)) {
                    return Err(invalid("completed state differs from intended state"));
                }
            }
        }
        Ok(())
    }

    fn apply_event(&mut self, event: Event) {
        // Recovery attempts can change the active revision without changing ID.
        // During replay no token is created; normal append invalidates old ones.
        self.review_epoch.take();
        match event {
            Event::Prepared(entry) => {
                self.next_id = entry.id + 1;
                self.pending = Some(PendingEntry {
                    entry: *entry,
                    recovery: None,
                });
            }
            Event::Recovery { attempt, .. } => {
                self.pending
                    .as_mut()
                    .expect("validated pending recovery")
                    .recovery = Some(*attempt);
            }
            Event::Finished {
                id,
                after,
                outcome,
                audit,
                forced,
            } => {
                let pending = self.pending.take().expect("validated pending completion");
                let recovery_choice = pending.recovery.as_ref().map(|attempt| attempt.choice);
                let entry = pending.entry;
                if outcome == FinishOutcome::Committed {
                    match entry.action {
                        JournalAction::Write(operation) => self.history.push(UndoRecord {
                            id,
                            operation,
                            before: entry.before,
                            after: *after,
                            loss_report: entry.loss_report,
                            large_subtree: entry.large_subtree,
                        }),
                        JournalAction::Undo { record_id } => {
                            self.history.remove(record_id);
                            if !forced {
                                self.history.rebase_after_restore(
                                    &entry.desired,
                                    &after,
                                    &entry.loss_report.last_write_time,
                                );
                            }
                        }
                    }
                } else if outcome == FinishOutcome::RolledBack && !forced {
                    self.history.rebase_after_restore(
                        &entry.before,
                        &after,
                        &entry.loss_report.last_write_time,
                    );
                }
                self.audits.push(AuditRecord {
                    id,
                    context: audit,
                    requested_by: entry.audit,
                    recovery_choice,
                    outcome,
                    forced,
                });
            }
        }
    }
}

fn check_states(before: &CapturedState, after: &CapturedState) -> RegResult<()> {
    for state in [before, after] {
        state
            .validate_normalized()
            .map_err(|e| RegError::InvalidJournal(e.to_string()))?;
    }
    if before.roots != after.roots {
        return Err(RegError::InvalidJournal("snapshot scopes differ".into()));
    }
    Ok(())
}

#[cfg(test)]
mod continuity;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        RegBackend,
        pipeline::{
            ApprovalTarget, DefaultCallerPolicy,
            tests::{Directory, MemoryBackend, context, operation, pipeline},
        },
        shield::RiskTier,
    };

    #[test]
    fn streamed_v1_reopen_preserves_history_metadata_and_partial_commit() {
        let dir = Directory::new();
        let backend = MemoryBackend::seeded();
        let mut p = pipeline(
            &backend,
            &DefaultCallerPolicy,
            Journal::open(&dir.0).unwrap(),
        );
        let mut op = operation();
        let WriteOperation::SetValue { value, .. } = &mut op else {
            unreachable!()
        };
        value.data = crate::RegValueData::Binary(vec![199; INLINE_BYTES + 3]);
        let ctx = context(ApprovalTarget::Write(op.clone()), RiskTier::T2);
        p.execute(op.into(), &ctx).unwrap();
        let expected = p.history().get(1).unwrap().clone();
        let audits = p.journal().audits().to_vec();
        let path = p.journal().path().to_owned();
        assert!(Journal::open(&dir.0).is_err());
        assert!(Journal::repair_torn_tail(&dir.0).is_err());
        drop(p);
        let complete = fs::read(&path).unwrap();
        for bytes in complete
            .split(|b| *b == b'\n')
            .filter(|line| !line.is_empty())
        {
            assert!(bytes.len() > INLINE_BYTES);
            let event: Line<Event> = serde_json::from_slice(bytes).unwrap();
            assert_eq!(event.version, 1);
            assert_eq!(serde_json::to_vec(&event).unwrap(), bytes);
        }
        let journal = Journal::open(&dir.0).unwrap();
        assert_eq!(journal.audits(), audits);
        assert_eq!(journal.history().get(1).unwrap(), &expected);
        assert_eq!(journal.next_id(), 2);
        drop(journal);

        // Simulated interruption: durable Prepared, unterminated Finished.
        let torn = &complete[..complete.len() - 1];
        let prepared_len = torn.iter().position(|b| *b == b'\n').unwrap() + 1;
        fs::write(&path, torn).unwrap();
        assert!(Journal::open(&dir.0).is_err());
        assert_eq!(
            Journal::validated_torn_prefix(&dir.0).unwrap(),
            &complete[..prepared_len]
        );
        assert_eq!(fs::read(&path).unwrap(), torn);
        let earlier = dir.0.join("undo.pre-repair-00.jsonl");
        fs::write(&earlier, b"retain").unwrap();
        assert_eq!(
            Journal::repair_torn_tail(&dir.0).unwrap(),
            (torn.len() - prepared_len) as u64
        );
        assert_eq!(fs::read(earlier).unwrap(), b"retain");
        assert_eq!(
            fs::read(dir.0.join("undo.pre-repair-01.jsonl")).unwrap(),
            torn
        );
        let reopened = Journal::open(&dir.0).unwrap();
        let pending = &reopened.pending().unwrap().entry;
        assert_eq!(pending.id, 1);
        assert_eq!(pending.before, expected.before);
        assert_eq!(
            pending.desired,
            expected.before.project(&expected.operation).unwrap()
        );
        assert!(reopened.history().is_empty() && reopened.audits().is_empty());
    }

    #[test]
    fn corrupt_complete_prefix_and_exhausted_archive_slots_never_shorten_source() {
        let dir = Directory::new();
        let file = dir.0.join(LOG_NAME);
        let corrupt = b"not a record\npartial";
        fs::write(&file, corrupt).unwrap();
        assert!(Journal::repair_torn_tail(&dir.0).is_err());
        assert_eq!(fs::read(&file).unwrap(), corrupt);
        assert!(!dir.0.join("undo.pre-repair-00.jsonl").exists());
        fs::write(&file, b"partial").unwrap();
        for slot in 0..100 {
            fs::write(
                dir.0.join(format!("undo.pre-repair-{slot:02}.jsonl")),
                b"retain",
            )
            .unwrap();
        }
        assert!(Journal::repair_torn_tail(&dir.0).is_err());
        assert_eq!(fs::read(&file).unwrap(), b"partial");
    }

    #[test]
    fn preflight_caps_staging_and_reserves_newline() {
        let mut buffer = RecordBuffer::default();
        buffer.write_all(&vec![0; INLINE_BYTES]).unwrap();
        buffer.write_all(&[1; 9000]).unwrap();
        assert_eq!(buffer.bytes.len(), INLINE_BYTES);
        buffer.len = MAX_RECORD_BYTES - 2;
        buffer.write_all(&[0]).unwrap();
        assert!(buffer.write_all(&[0]).is_err());
        assert!(buffer.oversized);
    }

    #[test]
    fn journal_io_failure_prevents_mutation_and_poisoned_writer_cannot_continue() {
        let directory = Directory::new();
        let backend = MemoryBackend::seeded();
        let operation = operation();
        let roots: Vec<_> = operation.paths().into_iter().cloned().collect();
        let original = backend.capture(&roots).unwrap();
        let mut journal = Journal::open(&directory.0).unwrap();
        journal.file = Some(File::open(journal.path()).unwrap());
        let mut p = pipeline(&backend, &DefaultCallerPolicy, journal);
        let context = context(ApprovalTarget::Write(operation.clone()), RiskTier::T2);
        assert!(matches!(
            p.execute(operation.clone().into(), &context),
            Err(RegError::Io(_))
        ));
        assert_eq!(backend.capture(&roots).unwrap(), original);
        assert!(p.history().is_empty());
        assert!(matches!(
            p.execute(operation.into(), &context),
            Err(RegError::RecoveryRequired)
        ));
    }
}
