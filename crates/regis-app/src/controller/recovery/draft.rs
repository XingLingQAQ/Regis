//! Optional human review, deliberately separate from the recovery writer.
//! The result can only be copied to a new JSON document, never applied.
use super::{AppController, AppError, AppResult, RecoveryReview};
use regis_core::{
    RegValueData,
    tx::{
        RawValue,
        draft::{ReviewSource, ValueDraft},
    },
};
use std::path::Path;

const TITLE: &str = "合并草案，未应用";
const MAX_DIALOGS: usize = 16;

pub struct RecoveryProposal<'review, 'backend> {
    owner: &'review AppController<'backend>,
    review: &'review RecoveryReview,
    draft: ValueDraft<'review>,
}

impl<'backend> AppController<'backend> {
    /// Borrow the exact frozen images: this API has no commit operation.
    pub fn review_merge<'review>(
        &'review self,
        review: &'review RecoveryReview,
    ) -> AppResult<Option<RecoveryProposal<'review, 'backend>>> {
        if !review.requires_manual_review() {
            return Ok(None);
        }
        self.check_review_origin(review)?;
        let pending = self
            .writes
            .pipeline
            .journal()
            .pending()
            .filter(|p| p.entry.id == review.id)
            .ok_or_else(|| AppError::Operation("待决记录已变化，请重新核对。".into()))?;
        let Ok(draft) = ValueDraft::inspect(
            &pending.entry.before,
            &pending.entry.desired,
            &review.current,
        ) else {
            return Ok(None);
        };
        if draft.changes().is_empty() || draft.unresolved() > MAX_DIALOGS {
            return Ok(None);
        }
        Ok(Some(RecoveryProposal {
            owner: self,
            review,
            draft,
        }))
    }
}

fn label(text: &str) -> String {
    let mut bounded: String = text
        .chars()
        .take(180)
        .map(|c| {
            if c.is_control() || matches!(c,'\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') {
                '�'
            } else {
                c
            }
        })
        .collect();
    if text.chars().nth(180).is_some() {
        bounded.push('…');
    }
    bounded
}

fn describe(value: Option<&RawValue>) -> String {
    let Some(value) = value else {
        return "值不存在".into();
    };
    match &value.data {
        RegValueData::Dword(n) => format!("DWORD · {n}"),
        RegValueData::Qword(n) => format!("QWORD · {n}"),
        data => format!(
            "{:?} · {} 字节（内容请核对三方备份）",
            data.reg_type(),
            data.raw_len()
        ),
    }
}

impl RecoveryProposal<'_, '_> {
    pub fn offer(&self) -> String {
        format!(
            "{TITLE}\n共 {} 项值变化，{} 项需逐项选择。仅一方修改时沿用该方，双方一致时保留当前。权限与时间不合并。\n\n是否核对后另存到全新 JSON？包含原始值，请仅保存在受保护位置。不会写注册表或解除只读。",
            self.draft.changes().len(),
            self.draft.unresolved()
        )
    }

    /// Cancellation drops the unfinished proposal; no default choice and no save.
    pub fn review_choices(
        &mut self,
        mut prompt: impl FnMut(&str) -> AppResult<Option<bool>>,
    ) -> AppResult<bool> {
        let count = self.draft.unresolved();
        let mut seen = 0;
        for i in 0..self.draft.changes().len() {
            let row = &self.draft.changes()[i];
            if !row.conflict() || row.selection().is_some() {
                continue;
            }
            seen += 1;
            let Some(value) = row.current.or(row.desired).or(row.before) else {
                return Ok(false);
            };
            let name = if value.name.is_empty() {
                "（默认值）".into()
            } else {
                label(&regis_core::path::escape_utf16(&value.name))
            };
            let detail = format!(
                "{TITLE} · {seen}/{count}\n{}\n值：{name}\n原状态：{}\n原意：{}\n当前：{}\n",
                label(&row.path.to_string()),
                describe(row.before),
                describe(row.desired),
                describe(row.current)
            );
            let side = match prompt(&format!(
                "{detail}\n是：草案保留当前。否：从原状态与原意中选择。取消：放弃整个草案。"
            ))? {
                None => return Ok(false),
                Some(true) => ReviewSource::Current,
                Some(false) => match prompt(&format!(
                    "{detail}\n是：草案采用原意。否：采用原状态。取消：放弃整个草案。"
                ))? {
                    None => return Ok(false),
                    Some(true) => ReviewSource::Desired,
                    Some(false) => ReviewSource::Before,
                },
            };
            if !self.draft.choose(i, Some(side)) {
                return Ok(false);
            }
        }
        Ok(self.draft.unresolved() == 0)
    }

    /// New-file only. A changed live state, a stale review, an incomplete
    /// selection, or a non-JSON filename never reaches file creation.
    pub fn save_json(&self, path: &Path) -> AppResult<()> {
        if self.draft.unresolved() != 0 {
            return Err(AppError::Operation("仍有未核对的值，未保存。".into()));
        }
        if !path
            .extension()
            .and_then(|x| x.to_str())
            .is_some_and(|x| x.eq_ignore_ascii_case("json"))
            || path
                .file_name()
                .and_then(|v| v.to_str())
                .is_none_or(|n| n.contains(':'))
        {
            return Err(AppError::Operation("请使用全新 .json 文件名。".into()));
        }
        self.owner.check_review_origin(self.review)?;
        let pipeline = &self.owner.writes.pipeline;
        if pipeline
            .journal()
            .pending()
            .is_none_or(|p| p.entry.id != self.review.id)
            || pipeline.review_recovery()?.0 != self.review.current
        {
            return Err(AppError::Operation(
                "核对后目标已变化，草案未保存。请按 Ctrl+Shift+R 重新检查。".into(),
            ));
        }
        #[derive(serde::Serialize)]
        struct Item<'a> {
            key: &'a regis_core::CanonicalPath,
            before: Option<&'a RawValue>,
            desired: Option<&'a RawValue>,
            current: Option<&'a RawValue>,
            conflict: bool,
            selected_source: &'static str,
            selected_value_absent: bool,
        }
        #[derive(serde::Serialize)]
        struct Document<'a> {
            format: &'static str,
            status: &'static str,
            applied: bool,
            journal_id: u64,
            changes: Vec<Item<'a>>,
        }
        let mut changes = Vec::with_capacity(self.draft.changes().len());
        for r in self.draft.changes() {
            let selected_source = match r.selection() {
                Some(ReviewSource::Before) => "before",
                Some(ReviewSource::Desired) => "desired",
                Some(ReviewSource::Current) => "current",
                None => return Err(AppError::Operation("未完成核对。".into())),
            };
            changes.push(Item {
                key: r.path,
                before: r.before,
                desired: r.desired,
                current: r.current,
                conflict: r.conflict(),
                selected_source,
                selected_value_absent: matches!(r.proposed(), Some(None)),
            });
        }
        let bytes = crate::journal::bounded_json(&Document {
            format: "regis-value-review-draft-v1",
            status: TITLE,
            applied: false,
            journal_id: self.review.id,
            changes,
        })?;
        crate::journal::save_verified_copy(path, &bytes)?;
        Ok(())
    }
}
