use regis_core::{
    RegBackend, RegResult,
    journal::{Journal, RecoveryChoice},
    model::ExpertMode,
    path::PathResolver,
    pipeline::{
        ApprovalTarget, CallerKind, Confirmation, DefaultCallerPolicy, Origin, WriteContext,
        WritePipeline,
    },
    shield::Shield,
    tx::{CapturedState, UndoConflictPolicy, UndoRecord, WriteOperation},
};
use std::path::Path;

/// Keep a portable workspace self-contained and never use an untrusted SID as a path.
pub fn index_cache_path(directory: &Path, sid: &str) -> Option<std::path::PathBuf> {
    let rest = sid.strip_prefix("S-")?;
    let parts = rest.split('-');
    if sid.len() > 184
        || parts.clone().count() < 3
        || !parts
            .into_iter()
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    Some(directory.join(format!("registry-index-{sid}.sqlite3")))
}

/// Bound the actual serialized size, including JSON escapes and raw arrays.
pub(crate) fn bounded_json(value: &impl serde::Serialize) -> Result<Vec<u8>, serde_json::Error> {
    struct Output(Vec<u8>);
    impl std::io::Write for Output {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            const LIMIT: usize = 128 * 1024 * 1024;
            if self.0.len().saturating_add(buf.len()) > LIMIT {
                return Err(std::io::Error::other("快照超过 128 MiB 导出上限，未写入。"));
            }
            self.0
                .try_reserve(buf.len())
                .map_err(std::io::Error::other)?;
            self.0.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut output = Output(Vec::new());
    serde_json::to_writer(&mut output, value)?;
    Ok(output.0)
}

/// Never replace the original journal or overwrite an existing destination.
pub fn save_verified_copy(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::{Read, Seek, Write};
    let mut file = std::fs::OpenOptions::new()
        .create_new(true)
        .read(true)
        .write(true)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    file.rewind()?;
    let mut buffer = [0_u8; 16384];
    for expected in bytes.chunks(buffer.len()) {
        let actual = &mut buffer[..expected.len()];
        file.read_exact(actual)?;
        if actual != expected {
            return Err(std::io::Error::other(
                "saved snapshot failed read-back verification",
            ));
        }
    }
    if file.read(&mut buffer[..1])? != 0 {
        return Err(std::io::Error::other("saved snapshot changed length"));
    }
    Ok(())
}

pub(crate) struct StartupJournal {
    pub(crate) journal: Journal,
    pub(crate) warning: Option<String>,
}

impl StartupJournal {
    pub(crate) fn load(directory: &Path, read_only: bool) -> Self {
        let path = directory.join("journal");
        let opened = if read_only {
            Journal::read_only_snapshot(&path)
        } else {
            Journal::open(&path)
        };
        match opened {
            Ok(journal) => Self {
                journal,
                warning: None,
            },
            Err(error) => Self {
                journal: Journal::unavailable(path),
                warning: Some(format!(
                    "撤销日志不可用，已强制只读并停用 MCP。未读取历史或恢复状态。日志断尾时按 Ctrl+Shift+R 另存已验证的完整记录，或关闭其他实例后重启：{error}"
                )),
            },
        }
    }
}

pub struct WriteSession<'a> {
    backend: &'a dyn RegBackend,
    pub pipeline: WritePipeline<'a>,
    pub expert: ExpertMode,
    pub redo: Vec<UndoRecord>,
    pub undo_batches: Vec<Vec<u64>>,
    pub redo_batches: Vec<usize>,
}

impl<'a> WriteSession<'a> {
    pub fn open(backend: &'a dyn RegBackend, sid: String, directory: &Path) -> RegResult<Self> {
        Ok(Self::from_journal(backend, sid, Journal::open(directory)?))
    }

    pub(crate) fn from_journal(backend: &'a dyn RegBackend, sid: String, journal: Journal) -> Self {
        Self {
            backend,
            pipeline: WritePipeline::new(
                backend,
                PathResolver {
                    current_user_sid: sid,
                },
                Shield::new(),
                &DefaultCallerPolicy,
                journal,
            ),
            expert: ExpertMode::Disabled,
            redo: vec![],
            undo_batches: vec![],
            redo_batches: vec![],
        }
    }

    pub fn record_undo_batch(&mut self, ids: Vec<u64>) {
        if ids.len() > 1 {
            self.undo_batches.push(ids);
        }
        self.prune_undo_batches();
    }

    pub fn prune_undo_batches(&mut self) {
        let history = self.pipeline.history();
        for batch in &mut self.undo_batches {
            batch.retain(|id| history.get(*id).is_ok());
        }
        self.undo_batches.retain(|batch| batch.len() > 1);
    }

    /// Returns the IDs to undo in execution order (reverse of commit order) for a single `Ctrl+Z`.
    pub fn next_undo_ids(&self) -> RegResult<Vec<u64>> {
        let last_id = self
            .pipeline
            .history()
            .records()
            .next_back()
            .ok_or(regis_core::RegError::EmptyHistory("undo"))?
            .id;
        if let Some(batch) = self
            .undo_batches
            .iter()
            .rev()
            .find(|batch| batch.contains(&last_id))
        {
            let mut ids: Vec<u64> = batch
                .iter()
                .copied()
                .filter(|id| self.pipeline.history().get(*id).is_ok())
                .collect();
            ids.reverse();
            if !ids.is_empty() {
                return Ok(ids);
            }
        }
        Ok(vec![last_id])
    }

    pub fn next_redo_count(&self) -> usize {
        self.redo_batches
            .last()
            .copied()
            .unwrap_or(1)
            .min(self.redo.len())
            .max(usize::from(!self.redo.is_empty()))
    }

    pub(crate) fn capture(&self, roots: &[regis_core::CanonicalPath]) -> RegResult<CapturedState> {
        self.backend.capture(roots)
    }

    pub fn execute(
        &mut self,
        operation: WriteOperation,
        caller: CallerKind,
        allow_loss: bool,
    ) -> RegResult<u64> {
        let context = confirmed(&operation, caller, self.expert, allow_loss);
        let id = self.pipeline.execute(operation.into(), &context)?;
        self.redo.clear();
        self.redo_batches.clear();
        Ok(id)
    }

    pub fn execute_if_unchanged(
        &mut self,
        operation: WriteOperation,
        caller: CallerKind,
        allow_loss: bool,
        before: &CapturedState,
    ) -> RegResult<u64> {
        let context = confirmed(&operation, caller, self.expert, allow_loss);
        let id = self
            .pipeline
            .execute_if_unchanged(operation.into(), &context, before)?;
        self.redo.clear();
        self.redo_batches.clear();
        Ok(id)
    }

    pub fn undo(&mut self, id: u64, allow_loss: bool) -> RegResult<()> {
        let record = self.pipeline.history().get(id)?.clone();
        let context = WriteContext {
            caller: CallerKind::Gui,
            origin: Origin::Human,
            expert_mode: self.expert,
            confirmation: Some(Confirmation {
                target: ApprovalTarget::Undo {
                    id,
                    conflict: UndoConflictPolicy::Abort,
                },
                tier: Shield::new().assess_all(record.operation.paths()).tier,
                human_approval: None,
                allow_lossy_undo: allow_loss,
            }),
        };
        self.pipeline
            .undo(id, UndoConflictPolicy::Abort, &context)?;
        let mut record = record;
        record.before = self.backend.capture(&record.before.roots)?;
        self.redo.push(record);
        Ok(())
    }

    pub fn redo(&mut self, allow_loss: bool) -> RegResult<()> {
        let _ = self.redo_one(allow_loss)?;
        Ok(())
    }

    pub fn redo_one(&mut self, allow_loss: bool) -> RegResult<u64> {
        let record = self
            .redo
            .last()
            .ok_or(regis_core::RegError::EmptyHistory("redo"))?;
        let context = confirmed(&record.operation, CallerKind::Gui, self.expert, allow_loss);
        let rebase_next = self
            .redo
            .iter()
            .rev()
            .nth(1)
            .is_some_and(|next| next.before.same_data(&record.after));
        let id = self.pipeline.execute_if_unchanged(
            record.operation.clone().into(),
            &context,
            &record.before,
        )?;
        let after = rebase_next
            .then(|| self.pipeline.history().get(id).map(|r| r.after.clone()))
            .transpose()?;
        self.redo.pop();
        if let (Some(next), Some(after)) = (self.redo.last_mut(), after) {
            next.before = after;
        }
        Ok(id)
    }

    pub fn redo_batch(&mut self, allow_loss: bool) -> RegResult<Vec<u64>> {
        let count = self.next_redo_count();
        if count == 0 {
            return Err(regis_core::RegError::EmptyHistory("redo"));
        }
        let mut ids = Vec::with_capacity(count);
        for _ in 0..count {
            ids.push(self.redo_one(allow_loss)?);
        }
        if self.redo_batches.last().copied() == Some(count) {
            self.redo_batches.pop();
        }
        self.record_undo_batch(ids.clone());
        Ok(ids)
    }

    pub fn recover(&mut self, choice: RecoveryChoice, allow_loss: bool) -> RegResult<()> {
        self.recover_if_reviewed(choice, allow_loss, None)
    }

    pub(crate) fn recover_if_reviewed(
        &mut self,
        choice: RecoveryChoice,
        allow_loss: bool,
        reviewed: Option<(u64, &CapturedState)>,
    ) -> RegResult<()> {
        let pending = self
            .pipeline
            .journal()
            .pending()
            .ok_or(regis_core::RegError::EmptyHistory("recover"))?;
        let risk = Shield::new().assess_all(pending.entry.before.roots.iter());
        let context = WriteContext {
            caller: CallerKind::Gui,
            origin: Origin::Human,
            expert_mode: self.expert,
            confirmation: Some(Confirmation {
                target: ApprovalTarget::Recovery {
                    id: pending.entry.id,
                    choice,
                    conflict: UndoConflictPolicy::Abort,
                },
                tier: risk.tier,
                human_approval: None,
                allow_lossy_undo: allow_loss,
            }),
        };
        self.pipeline
            .recover_if_reviewed(choice, UndoConflictPolicy::Abort, &context, reviewed)?;
        Ok(())
    }
}

pub fn confirmed(
    operation: &WriteOperation,
    caller: CallerKind,
    expert: ExpertMode,
    allow_loss: bool,
) -> WriteContext {
    WriteContext {
        caller,
        origin: Origin::Human,
        expert_mode: expert,
        confirmation: Some(Confirmation {
            target: ApprovalTarget::Write(operation.clone()),
            tier: Shield::new().assess_all(operation.paths()).tier,
            human_approval: None,
            allow_lossy_undo: allow_loss,
        }),
    }
}
