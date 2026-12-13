use thiserror::Error;

#[derive(Debug, Error)]
pub enum McpError {
    #[error("Invalid parameters: {0}")]
    InvalidParams(String),
    #[error("Tool is unknown or disabled: {0}")]
    UnknownTool(String),
    #[error("{0}")]
    Denied(String),
    #[error("Limit exceeded: {0}")]
    Limit(String),
    #[error(transparent)]
    Backend(#[from] regis_core::RegError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(
        "Journal #{journal_id} committed; post-commit MCP audit failed: {detail}. Do not retry."
    )]
    CommittedAuditFailure { journal_id: u64, detail: String },
    #[error("Internal error: {0}")]
    Internal(String),
}

pub type McpResult<T> = Result<T, McpError>;

pub(crate) fn lock_error<T>(error: std::sync::PoisonError<T>) -> McpError {
    McpError::Internal(error.to_string())
}
