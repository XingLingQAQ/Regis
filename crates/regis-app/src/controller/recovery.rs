mod draft;
use super::*;
pub use draft::RecoveryProposal;
use regis_core::tx::CapturedState;

/// The host can display and save this exact review. No Debug implementation:
/// raw captured values must not be included in logs or error reports.
pub struct RecoveryReview {
    stamp: regis_core::journal::RecoveryStamp,
    reader: std::sync::Weak<crate::reader::DisplayReader>,
    view: regis_core::RegView,
    id: u64,
    current: CapturedState,
    preview: String,
    recognized: bool,
}
impl RecoveryReview {
    pub fn preview(&self) -> &str {
        &self.preview
    }
    pub fn requires_manual_review(&self) -> bool {
        !self.recognized
    }
}

fn difference(reference: &CapturedState, current: &CapturedState) -> String {
    if [reference, current]
        .iter()
        .any(|s| !s.losses.unreadable_subtrees.is_empty())
    {
        return "有不可读取的分支；未将其判为缺失或冲突。".into();
    }
    let acl_unknown = [reference, current].iter().any(|s| {
        !s.losses.acl.is_empty()
            || s.keys
                .iter()
                .any(|k| k.acl.as_ref().is_none_or(Vec::is_empty))
    });
    let mut changed_keys = 0;
    let mut changed_values = 0;
    let mut metadata = 0;
    let mut examples = Vec::new();
    let mut sample = |path: &regis_core::CanonicalPath, what: &str| {
        if examples.len() < 4 {
            let line = format!("{path} · {what}").replace(['\r', '\n', '\0'], " ");
            let mut chars = line.chars();
            let mut text: String = chars.by_ref().take(140).collect();
            if chars.next().is_some() {
                text.push('…');
            }
            examples.push(text);
        }
    };
    for key in &reference.keys {
        let Ok(index) = current
            .keys
            .binary_search_by(|item| item.path.cmp(&key.path))
        else {
            changed_keys += 1;
            sample(&key.path, "当前不存在");
            continue;
        };
        let live = &current.keys[index];
        if (!acl_unknown && key.acl != live.acl)
            || key.class_name != live.class_name
            || key.last_write_time != live.last_write_time
        {
            metadata += 1;
            sample(
                &key.path,
                if acl_unknown {
                    "类或时间戳不同"
                } else {
                    "权限、类或时间戳不同"
                },
            );
        }
        if key.values == live.values {
            continue;
        }
        let mut remaining: BTreeMap<_, _> =
            live.values.iter().map(|v| (&v.name, &v.data)).collect();
        for value in &key.values {
            let kind = match remaining.remove(&value.name) {
                Some(data) if data.same_bytes(&value.data) => continue,
                Some(_) => "值内容或类型变化",
                None => "当前未见该值名",
            };
            changed_values += 1;
            sample(
                &key.path,
                &format!("{}: {}", kind, regis_core::path::escape_utf16(&value.name)),
            );
        }
        for name in remaining.keys() {
            changed_values += 1;
            sample(
                &key.path,
                &format!("当前新增值: {}", regis_core::path::escape_utf16(name)),
            );
        }
    }
    for key in &current.keys {
        if reference
            .keys
            .binary_search_by(|item| item.path.cmp(&key.path))
            .is_err()
        {
            changed_keys += 1;
            sample(&key.path, "当前新增键");
        }
    }
    let items = if examples.is_empty() {
        String::new()
    } else {
        format!("\n  {}", examples.join("\n  "))
    };
    let unknown = if acl_unknown {
        "；部分权限未知，未计为差异"
    } else {
        ""
    };
    format!(
        "键增减 {changed_keys}，同键值差异 {changed_values}，元数据差异 {metadata}{unknown}（最多列 4 项）{items}"
    )
}

impl AppController<'_> {
    pub(super) fn remote_target(
        journal: &regis_core::journal::Journal,
    ) -> Option<(String, String)> {
        journal
            .pending()?
            .entry
            .before
            .roots
            .iter()
            .find_map(|path| {
                if let regis_core::CanonicalRoot::Remote {
                    machine,
                    machine_guid,
                    ..
                } = &path.root
                {
                    Some((machine.clone(), machine_guid.clone()))
                } else {
                    None
                }
            })
    }
    pub(super) fn pending_remote_target(&self) -> Option<(String, String)> {
        Self::remote_target(self.writes.pipeline.journal())
    }
    pub(super) fn check_recovery_target(&self) -> AppResult<()> {
        if let Some((machine, guid)) = self.pending_remote_target() {
            #[cfg(windows)]
            if let Some((connected, connected_guid)) = &self.backend.remote
                && connected.eq_ignore_ascii_case(&machine)
                && connected_guid.eq_ignore_ascii_case(&guid)
            {
                return Ok(());
            }
            let _ = guid;
            return Err(AppError::Operation(format!(
                "待恢复事务属于 {machine}，请先手动连接并核对原计算机身份。"
            )));
        }
        Ok(())
    }
    fn check_review_origin(&self, review: &RecoveryReview) -> AppResult<()> {
        self.check_recovery_target()?;
        let journal = self.writes.pipeline.journal();
        let same_reader = review.reader.ptr_eq(&Arc::downgrade(&self.backend));
        if !same_reader
            || review.view != self.backend.view
            || !journal.accepts_recovery_stamp(&review.stamp)
            || journal.pending().is_none_or(|p| {
                p.entry.id != review.id || p.entry.before.roots != review.current.roots
            })
        {
            return Err(RegError::Conflict(
                "恢复记录、会话或读取视图已变化。请按 Ctrl+Shift+R 重新核对。".into(),
            )
            .into());
        }
        Ok(())
    }

    pub fn review_pending_recovery(&self) -> AppResult<RecoveryReview> {
        self.check_recovery_target()?;
        let pipeline = &self.writes.pipeline;
        let pending = pipeline
            .journal()
            .pending()
            .ok_or(RegError::EmptyHistory("recover"))?;
        let (current, recognized) = pipeline.review_recovery()?;
        let entry = &pending.entry;
        let incomplete = [&entry.before, &entry.desired, &current]
            .iter()
            .any(|s| !s.losses.unreadable_subtrees.is_empty() || !s.losses.acl.is_empty())
            || [&entry.before, &current].iter().any(|s| {
                s.keys
                    .iter()
                    .any(|k| k.acl.as_ref().is_none_or(Vec::is_empty))
            });
        let instructions = if !recognized {
            if incomplete {
                "部分内容或权限无法读取。未判定为删除，不会写入。请先核对目标与读取权限。"
            } else {
                "当前数据或权限无法与已记录状态核对。已暂停恢复，不会覆盖或清除待处理记录。"
            }
        } else {
            "已识别当前状态，提交前会复核目标及元数据。"
        };
        let mut preview = format!(
            "恢复记录 #{} · {}\n{}\n原状态 → 当前：{}\n拟恢复状态 → 当前：{}\n",
            entry.id,
            entry
                .before
                .roots
                .iter()
                .take(3)
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", "),
            instructions,
            difference(&entry.before, &current),
            difference(&entry.desired, &current)
        );
        if entry.large_subtree {
            preview.push_str("大型子树：撤销与恢复可能耗时、占用大量空间。\n");
        }
        let losses = &entry.loss_report;
        if !losses.acl.is_empty()
            || !losses.last_write_time.is_empty()
            || !losses.unreadable_subtrees.is_empty()
        {
            preview.push_str(&format!(
                "可能无法还原：权限 {}、时间戳 {}、未读分支 {}。\n",
                losses.acl.len(),
                losses.last_write_time.len(),
                losses.unreadable_subtrees.len()
            ));
        }
        if recognized {
            preview.push_str("是：完成原操作。否：还原原状态。取消：保持只读。仅本次恢复会临时解锁并按原风险策略核验。");
        } else {
            preview.push_str("请另存三方 JSON，核对目标、视图、键值和权限。经授权的人工核对完成后，按 Ctrl+Shift+R 重新读取。仍有差异时保留只读和原日志。");
        }
        Ok(RecoveryReview {
            stamp: pipeline
                .journal()
                .recovery_stamp()
                .ok_or(RegError::RecoveryRequired)?,
            reader: Arc::downgrade(&self.backend),
            view: self.backend.view,
            id: entry.id,
            current,
            preview,
            recognized,
        })
    }

    /// Export the reviewed data, not a second independently captured image.
    pub fn reviewed_backup(&self, review: &RecoveryReview) -> AppResult<Vec<u8>> {
        self.check_review_origin(review)?;
        let pending = self
            .writes
            .pipeline
            .journal()
            .pending()
            .filter(|p| p.entry.id == review.id && p.entry.before.roots == review.current.roots)
            .ok_or_else(|| RegError::Conflict("待恢复记录已变化，请重新核对。".into()))?;
        #[derive(serde::Serialize)]
        struct Backup<'a> {
            journal_id: u64,
            before: &'a CapturedState,
            desired: &'a CapturedState,
            current: &'a CapturedState,
            manual_review: bool,
            summary: &'a str,
        }
        Ok(crate::journal::bounded_json(&Backup {
            journal_id: review.id,
            before: &pending.entry.before,
            desired: &pending.entry.desired,
            current: &review.current,
            manual_review: !review.recognized,
            summary: &review.preview,
        })?)
    }

    pub fn recovery_backup(&self) -> AppResult<Vec<u8>> {
        self.reviewed_backup(&self.review_pending_recovery()?)
    }

    pub fn sync_recovery(&mut self, state: &mut UiState) -> AppResult<()> {
        state.read_only_lock = self.writes.pipeline.is_read_only();
        self.mcp_config.read_only = state.read_only_lock;
        self.sync_history(state);
        if self.writes.pipeline.journal().pending().is_none() {
            self.writes.redo.clear();
            self.sync_history(state);
            state.release_value_focus();
            state.selected_value = None;
            self.load_roots(state);
            self.refresh_after_write(state);
        }
        self.replace_policy(state)
    }

    pub fn recovery_preview(&self) -> AppResult<String> {
        Ok(self.review_pending_recovery()?.preview)
    }
    pub fn recover_confirmed(
        &mut self,
        choice: regis_core::journal::RecoveryChoice,
        allow_loss: bool,
    ) -> AppResult<()> {
        let review = self.review_pending_recovery()?;
        self.recover_reviewed(&review, choice, allow_loss)
    }

    pub fn recover_reviewed(
        &mut self,
        review: &RecoveryReview,
        choice: regis_core::journal::RecoveryChoice,
        allow_loss: bool,
    ) -> AppResult<()> {
        if self.force_read_only {
            return Err(RegError::ReadOnlyLocked.into());
        }
        self.check_review_origin(review)?;
        if review.requires_manual_review() {
            return Err(RegError::Conflict(
                "请先核对三方备份，再按 Ctrl+Shift+R 重查；未写入。".into(),
            )
            .into());
        }
        let (current, recognized) = self.writes.pipeline.review_recovery()?;
        if !recognized
            || current != review.current
            || self
                .writes
                .pipeline
                .journal()
                .pending()
                .is_none_or(|p| p.entry.id != review.id)
        {
            return Err(RegError::Conflict("预览后目标已变化，请重新核对；未写入。".into()).into());
        }
        drop(current);
        let expert = self.writes.expert;
        #[cfg(windows)]
        if let Some(remote) = &self.remote {
            remote.set_read_only(false)?;
        }
        self.writes.pipeline.set_read_only(false);
        self.writes.expert = ExpertMode::Enabled;
        let result =
            self.writes
                .recover_if_reviewed(choice, allow_loss, Some((review.id, &review.current)));
        self.writes.pipeline.set_read_only(true);
        self.writes.expert = expert;
        #[cfg(windows)]
        if let Some(remote) = &self.remote {
            remote.set_read_only(true)?;
        }
        result?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use regis_core::{
        CanonicalPath, CanonicalRoot, RegView,
        model::{UndoLossReport, UnreadableSubtree},
        tx::KeyImage,
    };

    #[test]
    fn incomplete_review_never_counts_unreadable_data_as_a_deletion() {
        let root = CanonicalPath::new(
            CanonicalRoot::Hklm,
            RegView::Bits64,
            "Fixture".encode_utf16().collect(),
        )
        .unwrap();
        let state = CapturedState {
            roots: vec![root.clone()],
            keys: vec![KeyImage {
                path: root.clone(),
                values: vec![],
                acl: Some(vec![1]),
                last_write_time: Some(1),
                class_name: vec![],
            }],
            losses: UndoLossReport::default(),
        };
        let mut live = state.clone();
        live.keys[0].acl = None;
        let summary = difference(&state, &live);
        assert!(summary.contains("部分权限未知") && summary.contains("元数据差异 0"));
        live.losses.unreadable_subtrees.push(UnreadableSubtree {
            path: root.join(&[88]).unwrap(),
            reason: "fixture".into(),
        });
        let summary = difference(&state, &live);
        assert!(summary.contains("不可读取") && !summary.contains("当前不存在"));
    }
}
