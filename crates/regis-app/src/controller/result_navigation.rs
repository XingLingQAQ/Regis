use super::*;
use regis_core::path::escape_utf16;

/// Preserve the operation's key identity; labels like "(键)" are not value names.
pub(super) fn operation_target(op: &WriteOperation) -> ResultTarget {
    let value_name = match op {
        WriteOperation::SetValue { value, .. } => Some(value.name.clone()),
        WriteOperation::DeleteValue { name, .. } => Some(name.clone()),
        _ => None,
    };
    ResultTarget {
        path: op.paths()[0].clone(),
        value_name,
    }
}

impl AppController<'_> {
    pub(super) fn navigate_result(
        &mut self,
        state: &mut UiState,
        target: Option<ResultTarget>,
        new_tab: bool,
    ) -> AppResult<()> {
        // Do not route a navigation refusal into an unrelated edit's submit handler.
        if state.form_submitting
            || state
                .inspector_draft
                .as_ref()
                .is_some_and(|draft| draft.dirty || draft.submitting)
        {
            self.toast(state, "请先完成或取消当前编辑，再定位结果。".into(), false);
            return Ok(());
        }
        let target = target.ok_or_else(|| {
            AppError::Operation("此记录缺少原始定位信息，请重新获取结果。".into())
        })?;
        target.path.validate()?;

        // Format a browsable path with the *original* view, not CanonicalPath's
        // diagnostic Display output. Never reconnect or bind to a different machine.
        let mut reader = self.backend.as_ref().clone();
        reader.sync_view(target.path.view);
        let path = reader.display(&target.path)?;
        if reader.resolve(&path)? != target.path {
            return Err(AppError::Operation(
                "当前连接无法准确定位原始目标，请切回原连接或重新获取结果。".into(),
            ));
        }

        if new_tab {
            self.open_tab_in_view(state, path, target.path.view)?;
        } else {
            self.change_registry_view(state, target.path.view)?;
            self.navigate(state, path, true)?;
        }
        if let Some(name) = target.value_name {
            self.select_named_value(state, &escape_utf16(&name))?;
        }
        Ok(())
    }
}
