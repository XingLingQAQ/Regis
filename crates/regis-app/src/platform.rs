use crate::{AppError, AppResult, backend::BackendRouter};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

#[cfg(windows)]
#[path = "platform/io.rs"]
pub(crate) mod io;

#[cfg(windows)]
#[path = "platform/windows.rs"]
mod windows;
#[cfg(windows)]
pub use windows::*;

#[cfg(windows)]
pub fn system_backend() -> AppResult<Arc<BackendRouter>> {
    Ok(Arc::new(BackendRouter::new(Arc::new(
        regis_backend::Win32Backend::new(),
    ))))
}
#[cfg(not(windows))]
pub fn system_backend() -> AppResult<Arc<BackendRouter>> {
    Err(AppError::Operation(
        "Windows registry access requires Windows".into(),
    ))
}
pub fn data_directory(executable: &Path) -> AppResult<PathBuf> {
    let parent = executable
        .parent()
        .ok_or_else(|| AppError::Operation("Executable has no directory".into()))?;
    if parent.join("regis.portable").try_exists()? {
        return Ok(parent.join("regis-data"));
    }
    let appdata = std::env::var_os("LOCALAPPDATA").ok_or_else(|| {
        AppError::Operation("LOCALAPPDATA is not set; use regis.portable for portable mode".into())
    })?;
    Ok(PathBuf::from(appdata).join("Regis"))
}
#[cfg(not(windows))]
pub fn current_sid() -> AppResult<String> {
    Err(AppError::Operation("SID lookup requires Windows".into()))
}
#[cfg(not(windows))]
pub fn resolve_sid(_: &str) -> AppResult<String> {
    Err(AppError::Operation("SID lookup requires Windows".into()))
}
