use super::*;

/// Submission identity belongs to a single host confirmation, not to the window.
/// An unrelated navigation failure must not change the state of this editor.
#[derive(Clone)]
pub(super) enum Submission {
    Draft {
        path: String,
        name: String,
    },
    Form {
        kind: NewItemKind,
        path: String,
        name: String,
    },
}

impl Submission {
    pub(super) fn capture(command: &UiCommand, state: &UiState) -> Option<Self> {
        match command {
            UiCommand::Confirmed { command, .. } => Self::capture(command, state),
            UiCommand::ApplyValueEdit { path, value } => state
                .inspector_draft
                .as_ref()
                .filter(|d| d.submitting && d.path == *path && d.value.name == value.name)
                .map(|_| Self::Draft {
                    path: path.clone(),
                    name: value.name.clone(),
                }),
            UiCommand::CreateKey { .. }
            | UiCommand::CreateValue { .. }
            | UiCommand::RenameKey { .. }
            | UiCommand::RenameValue { .. }
                if state.form_submitting =>
            {
                let Some(ActiveModal::NewItem(kind)) = state.active_modal else {
                    return None;
                };
                Some(Self::Form {
                    kind,
                    path: state.new_item_path.clone(),
                    name: state.new_name.clone(),
                })
            }
            _ => None,
        }
    }

    pub(super) fn finish(&self, state: &mut UiState, result: Result<(), Option<String>>) {
        match self {
            Self::Draft { path, name } => {
                if let Some(draft) = &mut state.inspector_draft
                    && draft.submitting
                    && draft.path == *path
                    && draft.value.name == *name
                {
                    match result {
                        Ok(()) => draft.finish_apply(Ok(())),
                        Err(Some(message)) => draft.finish_apply(Err(message)),
                        Err(None) => {
                            draft.submitting = false;
                            draft.submit_error = None;
                        }
                    }
                }
            }
            Self::Form { kind, path, name } => {
                if state.form_submitting && state.new_item_path == *path && state.new_name == *name
                {
                    state.form_submitting = false;
                    state.form_error = result.as_ref().err().cloned().flatten();
                    if result.is_err()
                        && state.active_modal.is_none()
                        && state.context_menu.is_none()
                        && state.active_drawer.is_none()
                    {
                        // open_new would clear the fields required for a retry.
                        state.open_modal(ActiveModal::NewItem(*kind));
                    }
                }
            }
        }
    }
}
