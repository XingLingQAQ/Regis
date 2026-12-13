use thiserror::Error;

pub type RegResult<T> = Result<T, RegError>;

#[derive(Debug, Error)]
pub enum RegError {
    #[error("Registry item not found: {0}")]
    NotFound(String),
    #[error("Access denied: {0}")]
    AccessDenied(String),
    #[error("Invalid registry path: {0}")]
    InvalidPath(String),
    #[error("Writes are disabled by the read-only lock")]
    ReadOnlyLocked,
    #[error("High-risk operation blocked: {0}")]
    HighRiskBlocked(String),
    #[error("Parse error at line {line}: {message}")]
    ParseError { line: usize, message: String },
    #[error("Backend operation {operation} failed ({code}): {message}")]
    Backend {
        operation: String,
        code: i64,
        message: String,
    },
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Regex(#[from] regex::Error),
    #[error("Unsupported operation: {0}")]
    Unsupported(String),
    #[error("Change conflicts with current state: {0}")]
    Conflict(String),
    #[error("No undo record available to {0}")]
    EmptyHistory(&'static str),
    #[error("Undo record not found: {0}")]
    UndoNotFound(u64),
    #[error("Target status is unknown: {0}")]
    UnknownTarget(String),
    #[error("Caller policy denied the write: {0}")]
    PolicyDenied(String),
    #[error("Confirmation or human approval is required: {0}")]
    ConfirmationRequired(String),
    #[error("Lossy undo requires explicit confirmation")]
    LossyUndoConfirmationRequired,
    #[error("Journal needs recovery before another write")]
    RecoveryRequired,
    #[error("Invalid journal: {0}")]
    InvalidJournal(String),
}

impl RegError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotFound(_) => "REG_BIZ_001",
            Self::AccessDenied(_) => "REG_AUTH_100",
            Self::InvalidPath(_) => "REG_VAL_100",
            Self::ReadOnlyLocked => "REG_AUTH_101",
            Self::HighRiskBlocked(_) => "REG_AUTH_102",
            Self::ParseError { .. } => "REG_VAL_101",
            Self::Backend { .. } => "REG_SYS_001",
            Self::Io(_) => "REG_SYS_002",
            Self::Json(_) => "REG_VAL_102",
            Self::Regex(_) => "REG_VAL_103",
            Self::Unsupported(_) => "REG_BIZ_100",
            Self::Conflict(_) => "REG_BIZ_002",
            Self::EmptyHistory(_) => "REG_BIZ_003",
            Self::UndoNotFound(_) => "REG_BIZ_004",
            Self::UnknownTarget(_) => "REG_BIZ_005",
            Self::PolicyDenied(_) => "REG_AUTH_103",
            Self::ConfirmationRequired(_) => "REG_AUTH_104",
            Self::LossyUndoConfirmationRequired => "REG_AUTH_105",
            Self::RecoveryRequired => "REG_BIZ_006",
            Self::InvalidJournal(_) => "REG_VAL_104",
        }
    }

    pub(crate) fn parse(message: impl Into<String>) -> Self {
        Self::ParseError {
            line: 0,
            message: message.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error;

    #[test]
    fn io_preserves_source() {
        let error = RegError::from(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "hive",
        ));
        assert_eq!(error.code(), "REG_SYS_002");
        assert_eq!(error.source().unwrap().to_string(), "hive");
    }
}
