use crate::error::{McpError, McpResult, lock_error};
use regis_core::CanonicalPath;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::SystemTime,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuditStatus {
    Started,
    Completed,
    Rejected,
    Error,
    Queued,
    Approved,
    Applied,
    Expired,
    Stale,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpAuditEntry {
    pub timestamp: SystemTime,
    pub client: String,
    pub action: String,
    pub status: AuditStatus,
    pub proposal_id: Option<u64>,
    pub item: Option<usize>,
    pub paths: Vec<CanonicalPath>,
    pub admin_mcp_active: bool,
    pub actor: Option<String>,
}

impl McpAuditEntry {
    pub fn new(client: &str, action: &str, status: AuditStatus) -> Self {
        Self {
            timestamp: SystemTime::now(),
            client: client.into(),
            action: action.into(),
            status,
            proposal_id: None,
            item: None,
            paths: vec![],
            admin_mcp_active: false,
            actor: None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct RotationConfig {
    pub max_bytes: u64,
    pub retained_files: usize,
}

impl Default for RotationConfig {
    fn default() -> Self {
        Self {
            max_bytes: 8 * 1024 * 1024,
            retained_files: 5,
        }
    }
}

struct LogState {
    file: Option<File>,
    _lock: File,
    length: u64,
    recent: std::collections::VecDeque<(u64, McpAuditEntry)>,
    sequence: u64,
}

pub struct AuditLog {
    directory: PathBuf,
    rotation: RotationConfig,
    state: Mutex<Option<LogState>>,
}

impl AuditLog {
    pub fn open(directory: impl AsRef<Path>, rotation: RotationConfig) -> McpResult<Self> {
        let log = Self::deferred(directory, rotation)?;
        log.ensure_open()?;
        Ok(log)
    }

    /// Construct an inactive sink without touching the audit directory.
    /// Call ensure_open before publishing an enabled policy.
    pub fn deferred(directory: impl AsRef<Path>, rotation: RotationConfig) -> McpResult<Self> {
        if rotation.max_bytes == 0 || rotation.retained_files == 0 {
            return Err(McpError::InvalidParams(
                "audit rotation limits must be positive".into(),
            ));
        }
        Ok(Self {
            directory: directory.as_ref().to_owned(),
            rotation,
            state: Mutex::new(None),
        })
    }

    pub fn ensure_open(&self) -> McpResult<()> {
        let mut slot = self.state.lock().map_err(lock_error)?;
        if let Some(state) = slot.as_ref() {
            return if state.file.is_some() {
                Ok(())
            } else {
                Err(McpError::Internal("audit unavailable; reopen it".into()))
            };
        }
        let directory = &self.directory;
        fs::create_dir_all(directory)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(directory.join("mcp.lock"))?;
        lock.try_lock()
            .map_err(|e| McpError::Io(std::io::Error::other(e)))?;
        let file = open_log(directory)?;
        let length = file.metadata()?.len();
        let mut reader = BufReader::new(File::open(directory.join("mcp.jsonl"))?);
        let mut line = Vec::new();
        let mut recent = std::collections::VecDeque::new();
        let mut sequence = 0;
        while reader.read_until(b'\n', &mut line)? != 0 {
            if !line.ends_with(b"\n") {
                return Err(McpError::Internal(
                    "audit has an incomplete tail; host repair is required".into(),
                ));
            }
            sequence += 1;
            recent.push_back((sequence, serde_json::from_slice::<McpAuditEntry>(&line)?));
            if recent.len() > 100 {
                recent.pop_front();
            }
            line.clear();
        }
        *slot = Some(LogState {
            file: Some(file),
            _lock: lock,
            length,
            recent,
            sequence,
        });
        Ok(())
    }

    /// The host reads only checked, durably appended events. No log parsing
    /// or new file opens on the UI polling path.
    pub fn recent_since(&self, seen: u64) -> McpResult<Vec<(u64, McpAuditEntry)>> {
        let state = self.state.lock().map_err(lock_error)?;
        Ok(state
            .as_ref()
            .map(|s| {
                s.recent
                    .iter()
                    .filter(|(id, _)| *id > seen)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default())
    }

    pub fn append(&self, entry: &McpAuditEntry) -> McpResult<()> {
        let mut line = serde_json::to_vec(entry)?;
        line.push(b'\n');
        if line.len() as u64 > self.rotation.max_bytes {
            return Err(McpError::Limit("audit event exceeds rotation size".into()));
        }
        let mut slot = self.state.lock().map_err(lock_error)?;
        let state = slot
            .as_mut()
            .ok_or_else(|| McpError::Internal("audit is inactive".into()))?;
        if state.file.is_none() {
            return Err(McpError::Internal(
                "audit log is unavailable after an I/O failure; reopen it".into(),
            ));
        }
        if state.length + line.len() as u64 > self.rotation.max_bytes {
            drop(state.file.take());
            self.rotate()?;
            state.file = Some(open_log(&self.directory)?);
            state.length = 0;
        }
        let Some(file) = state.file.as_mut() else {
            return Err(McpError::Internal(
                "audit log is unavailable after an I/O failure; reopen it".into(),
            ));
        };
        let result = file
            .write_all(&line)
            .and_then(|()| file.flush())
            .and_then(|()| file.sync_data());
        if let Err(error) = result {
            state.file = None;
            return Err(error.into());
        }
        state.length += line.len() as u64;
        state.sequence += 1;
        state.recent.push_back((state.sequence, entry.clone()));
        if state.recent.len() > 100 {
            state.recent.pop_front();
        }
        Ok(())
    }

    fn rotate(&self) -> McpResult<()> {
        let archived = |n| self.directory.join(format!("mcp.{n}.jsonl"));
        let oldest = archived(self.rotation.retained_files);
        if oldest.try_exists()? {
            fs::remove_file(oldest)?;
        }
        for n in (1..self.rotation.retained_files).rev() {
            let path = archived(n);
            if path.try_exists()? {
                fs::rename(path, archived(n + 1))?;
            }
        }
        fs::rename(self.directory.join("mcp.jsonl"), archived(1))?;
        Ok(())
    }
}

fn open_log(directory: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(directory.join("mcp.jsonl"))
}
