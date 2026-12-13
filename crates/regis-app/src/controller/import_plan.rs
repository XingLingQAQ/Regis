use super::*;

impl AppController<'_> {
    pub fn document_operations(&self, document: &RegDocument) -> AppResult<Vec<WriteOperation>> {
        crate::import::plan(&self.backend, document)
    }
    /// File-picker completion. Keep the approved targets and preimage together;
    /// changing the input file after selection must not change the submitted plan.
    pub fn finish_import(
        &mut self,
        state: &mut UiState,
        selected: AppResult<Option<RegDocument>>,
    ) -> AppResult<()> {
        self.import = None;
        state.import_preview.clear();
        let result = (|| -> AppResult<()> {
            let Some(document) = selected? else {
                state.import_state = LoadState::Idle;
                state.close_overlays();
                return Ok(());
            };
            let ops = self.document_operations(&document)?;
            if !ops.is_empty() {
                let before = self.writes.capture(&crate::import::roots(&ops))?;
                state.import_preview = Self::preview_steps(&before, &ops)?;
                self.import = Some((ops, before));
            }
            state.import_state = LoadState::Ready;
            Ok(())
        })();
        if let Err(error) = &result {
            state.import_state = LoadState::Error(error.to_string());
        }
        result
    }

    pub(super) fn submit_import(&mut self, state: &mut UiState) -> AppResult<()> {
        let (ops, expected) = self
            .import
            .take()
            .ok_or_else(|| AppError::Operation("请重新选择导入文件。".into()))?;
        self.request_operations(state, ops, CallerKind::Import)?;
        if !self
            .confirmation
            .as_ref()
            .is_some_and(|c| c.before == expected)
        {
            self.cancel_confirmation(state);
            state.open_modal(ActiveModal::Import);
            return Err(RegError::Conflict("导入目标已变化，请重新预览。".into()).into());
        }
        state.import_preview.clear();
        Ok(())
    }

    pub(super) fn preview_steps(
        before: &regis_core::tx::CapturedState,
        operations: &[WriteOperation],
    ) -> AppResult<Vec<PreviewChange>> {
        let mut projected = before.clone();
        operations
            .iter()
            .map(|op| {
                let change = background::snapshot_change(&projected, op);
                projected = projected.project(op)?;
                Ok(change)
            })
            .collect()
    }

    pub fn import_document(
        &mut self,
        state: &mut UiState,
        document: &RegDocument,
    ) -> AppResult<()> {
        if state.active_modal == Some(ActiveModal::Import) {
            return self.finish_import(state, Ok(Some(document.clone())));
        }
        let operations = self.document_operations(document)?;
        self.request_operations(state, operations, CallerKind::Import)
    }
}
