use thiserror::Error;

pub type AppResult<T> = Result<T, AppError>;

#[derive(Debug, Error)]
pub enum AppError {
    #[error("{0}")]
    Usage(String),
    #[error(transparent)]
    Registry(#[from] regis_core::RegError),
    #[error(transparent)]
    Mcp(#[from] regis_mcp::McpError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Drawing(#[from] regis_d2d::D2dError),
    #[error("{0}")]
    Operation(String),
}

impl AppError {
    pub fn exit_code(&self) -> u8 {
        if matches!(self, Self::Usage(_)) { 2 } else { 1 }
    }
}
