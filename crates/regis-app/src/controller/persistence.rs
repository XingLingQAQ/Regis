use crate::AppResult;
use regis_core::{RegPath, RegView};
use regis_d2d::ui::Bookmark;
use serde::{Deserialize, Serialize};
use std::{
    io::Write,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

const BOOKMARKS_FILE: &str = "bookmarks.json";
const SESSION_FILE: &str = "session.json";
const UNDO_BATCHES_FILE: &str = "undo-batches.json";

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Serialize, Deserialize)]
struct SavedBookmark {
    label: String,
    path: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct SavedSessionTab {
    pub path: String,
    pub view: RegView,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct SavedSession {
    pub tabs: Vec<SavedSessionTab>,
    pub active_tab: usize,
}

fn write_json_atomic(path: &Path, value: &impl Serialize) -> AppResult<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let bytes = serde_json::to_vec_pretty(value)?;
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("tmp.{}.{seq}", std::process::id()));
    let write = (|| -> AppResult<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)?;
        Ok(())
    })();
    if let Err(error) = write {
        let _ = std::fs::remove_file(&tmp);
        return Err(error);
    }
    Ok(())
}

pub(super) fn load_bookmarks(directory: &Path) -> AppResult<Vec<Bookmark>> {
    let path = directory.join(BOOKMARKS_FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let saved: Vec<SavedBookmark> = serde_json::from_slice(&bytes)?;
    Ok(saved
        .into_iter()
        .filter(|item| RegPath::parse(&item.path).is_ok())
        .map(|item| Bookmark {
            label: item.label,
            path: item.path,
        })
        .collect())
}

pub(super) fn save_bookmarks(directory: &Path, bookmarks: &[Bookmark]) -> AppResult<()> {
    let saved: Vec<SavedBookmark> = bookmarks
        .iter()
        .map(|b| SavedBookmark {
            label: b.label.clone(),
            path: b.path.clone(),
        })
        .collect();
    write_json_atomic(&directory.join(BOOKMARKS_FILE), &saved)
}

pub(super) fn load_session(directory: &Path) -> AppResult<Option<SavedSession>> {
    let path = directory.join(SESSION_FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let saved: SavedSession = serde_json::from_slice(&bytes)?;
    let tabs: Vec<SavedSessionTab> = saved
        .tabs
        .into_iter()
        .filter(|tab| RegPath::parse(&tab.path).is_ok())
        .collect();
    if tabs.is_empty() {
        return Ok(None);
    }
    let active_tab = saved.active_tab.min(tabs.len() - 1);
    Ok(Some(SavedSession { tabs, active_tab }))
}

pub(super) fn save_session(
    directory: &Path,
    tabs: &[(String, RegView)],
    active_tab: usize,
) -> AppResult<()> {
    let saved = SavedSession {
        tabs: tabs
            .iter()
            .map(|(path, view)| SavedSessionTab {
                path: path.clone(),
                view: *view,
            })
            .collect(),
        active_tab: active_tab.min(tabs.len().saturating_sub(1)),
    };
    write_json_atomic(&directory.join(SESSION_FILE), &saved)
}

pub(super) fn load_undo_batches(directory: &Path) -> AppResult<Vec<Vec<u64>>> {
    let path = directory.join(UNDO_BATCHES_FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    Ok(serde_json::from_slice(&bytes)?)
}

pub(super) fn save_undo_batches(directory: &Path, batches: &[Vec<u64>]) -> AppResult<()> {
    write_json_atomic(&directory.join(UNDO_BATCHES_FILE), &batches)
}
