use std::{
    fs,
    io::{Error as IoError, ErrorKind},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use regis_core::{
    AppEntry, AppFootprintCategory, AppFootprintItem, AppScope, CanonicalPath, CanonicalRoot,
    MatchConfidence, RegError, RegResult, RegView, RemoteRoot,
    path::{escape_utf16, parse_escaped_utf16},
    shield::RiskTier,
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::diagnostics::registry_index::IndexedKeyEntry;

pub const REGISTRY_INDEX_DB_SCHEMA_VERSION: u32 = 3;

static STAGING_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexMeta {
    pub created_unix_secs: u64,
    pub scanned_keys: usize,
    pub indexed_apps: usize,
    #[serde(default)]
    pub skipped_reads: usize,
    #[serde(default)]
    pub skipped_links: usize,
}

pub fn default_index_db_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("Regis").join("cache").join("registry_index.db")
}

pub fn remove_legacy_json_cache(db_path: &Path) {
    if let Some(parent) = db_path.parent() {
        let legacy = parent.join("registry_index_v1.json");
        if legacy.exists() {
            let _ = fs::remove_file(legacy);
        }
    }
}

pub struct RegistryIndexDb {
    path: PathBuf,
    conn: Mutex<Option<Connection>>,
}

impl RegistryIndexDb {
    pub fn open(path: impl Into<PathBuf>) -> RegResult<Self> {
        let path = path.into();
        let conn = open_reader_connection(&path)?;
        Ok(Self {
            path,
            conn: Mutex::new(Some(conn)),
        })
    }

    pub fn open_if_valid(path: &Path) -> Option<Self> {
        Self::open(path).ok()
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn with_conn<T>(&self, f: impl FnOnce(&Connection) -> RegResult<T>) -> RegResult<T> {
        let guard = self
            .conn
            .lock()
            .map_err(|_| RegError::Io(IoError::other("registry index database mutex poisoned")))?;
        let conn = guard.as_ref().ok_or_else(|| {
            RegError::Io(IoError::new(
                ErrorKind::NotConnected,
                "registry index database connection is closed",
            ))
        })?;
        f(conn)
    }

    pub fn matches_roots(&self, roots: &crate::AppScanRoots) -> RegResult<bool> {
        let expected = serde_json::to_string(&(&roots.machine_root, &roots.user_root))
            .map_err(invalid_data)?;
        self.with_conn(|conn| {
            let actual: Option<String> = conn
                .query_row(
                    "SELECT value FROM meta WHERE key = 'scan_roots'",
                    [],
                    |row| row.get(0),
                )
                .optional()
                .map_err(sqlite_err)?;
            Ok(actual.as_deref() == Some(expected.as_str()))
        })
    }

    pub fn meta(&self) -> RegResult<IndexMeta> {
        self.with_conn(|conn| {
            let mut stmt = conn
                .prepare_cached("SELECT key, value FROM meta")
                .map_err(sqlite_err)?;
            let mut rows = stmt.query([]).map_err(sqlite_err)?;
            let mut created_unix_secs: Option<u64> = None;
            let mut scanned_keys: Option<usize> = None;
            let mut indexed_apps: Option<usize> = None;
            let mut skipped_reads = 0;
            let mut skipped_links = 0;

            while let Some(row) = rows.next().map_err(sqlite_err)? {
                let key: String = row.get(0).map_err(sqlite_err)?;
                let value: String = row.get(1).map_err(sqlite_err)?;
                match key.as_str() {
                    "created_unix_secs" => {
                        created_unix_secs = Some(value.parse::<u64>().map_err(invalid_data)?);
                    }
                    "scanned_keys" => {
                        scanned_keys = Some(value.parse::<usize>().map_err(invalid_data)?);
                    }
                    "indexed_apps" => {
                        indexed_apps = Some(value.parse::<usize>().map_err(invalid_data)?);
                    }
                    "skipped_reads" => skipped_reads = value.parse().map_err(invalid_data)?,
                    "skipped_links" => skipped_links = value.parse().map_err(invalid_data)?,
                    _ => {}
                }
            }

            Ok(IndexMeta {
                created_unix_secs: created_unix_secs.unwrap_or(0),
                scanned_keys: scanned_keys.unwrap_or(0),
                indexed_apps: indexed_apps.unwrap_or(0),
                skipped_reads,
                skipped_links,
            })
        })
    }

    pub fn list_apps(&self) -> RegResult<Vec<AppEntry>> {
        self.with_conn(|conn| {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT id, display_name, publisher, version, install_location, display_icon, \
                            uninstall_key, arch, exe_names_json, footprint_count \
                     FROM apps \
                     ORDER BY sort_order ASC",
                )
                .map_err(sqlite_err)?;
            let mut rows = stmt.query([]).map_err(sqlite_err)?;
            let mut apps = Vec::new();
            while let Some(row) = rows.next().map_err(sqlite_err)? {
                apps.push(row_to_app_entry(row)?);
            }
            Ok(apps)
        })
    }

    pub fn app_by_id(&self, app_id: &str) -> RegResult<Option<AppEntry>> {
        self.with_conn(|conn| {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT id, display_name, publisher, version, install_location, display_icon, \
                            uninstall_key, arch, exe_names_json, footprint_count \
                     FROM apps \
                     WHERE id = ?1",
                )
                .map_err(sqlite_err)?;
            let mut rows = stmt.query(params![app_id]).map_err(sqlite_err)?;
            match rows.next().map_err(sqlite_err)? {
                Some(row) => Ok(Some(row_to_app_entry(row)?)),
                None => Ok(None),
            }
        })
    }

    pub fn footprints_for_app(&self, app_id: &str) -> RegResult<Vec<AppFootprintItem>> {
        self.with_conn(|conn| {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT category, confidence, risk_tier, path, view, value_name, value_preview, reason \
                     FROM footprints \
                     WHERE app_id = ?1",
                )
                .map_err(sqlite_err)?;
            let mut rows = stmt.query(params![app_id]).map_err(sqlite_err)?;
            let mut items = Vec::new();
            while let Some(row) = rows.next().map_err(sqlite_err)? {
                let category_str: String = row.get(0).map_err(sqlite_err)?;
                let confidence_str: String = row.get(1).map_err(sqlite_err)?;
                let risk_tier_str: String = row.get(2).map_err(sqlite_err)?;
                let path_str: String = row.get(3).map_err(sqlite_err)?;
                let view_str: String = row.get(4).map_err(sqlite_err)?;
                let value_name: Option<String> = row.get(5).map_err(sqlite_err)?;
                let value_preview: Option<String> = row.get(6).map_err(sqlite_err)?;
                let match_reason: String = row.get(7).map_err(sqlite_err)?;

                items.push(AppFootprintItem {
                    path: decode_canonical_path(&path_str, &view_str)?,
                    value_name,
                    value_preview,
                    category: decode_category(&category_str)?,
                    confidence: decode_confidence(&confidence_str)?,
                    risk_tier: decode_risk_tier(&risk_tier_str)?,
                    match_reason,
                });
            }
            items.sort_by(|a, b| {
                a.category
                    .cmp(&b.category)
                    .then_with(|| a.confidence.cmp(&b.confidence))
                    .then_with(|| a.risk_tier.cmp(&b.risk_tier))
                    .then_with(|| a.path.cmp(&b.path))
                    .then_with(|| a.value_name.cmp(&b.value_name))
            });
            Ok(items)
        })
    }

    pub fn search_keys_by_prefix(
        &self,
        prefix: &str,
        limit: usize,
    ) -> RegResult<Vec<IndexedKeyEntry>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let needle = prefix.trim().to_lowercase();
        let limit_i64 = i64::try_from(limit).unwrap_or(i64::MAX);

        self.with_conn(|conn| {
            let mut out = Vec::new();
            if needle.is_empty() {
                let mut stmt = conn
                    .prepare_cached(
                        "SELECT path_lower, path, view, value_count \
                         FROM key_index \
                         ORDER BY path_lower ASC \
                         LIMIT ?1",
                    )
                    .map_err(sqlite_err)?;
                let mut rows = stmt.query(params![limit_i64]).map_err(sqlite_err)?;
                while let Some(row) = rows.next().map_err(sqlite_err)? {
                    out.push(row_to_indexed_key(row)?);
                }
            } else if let Some(upper) = prefix_upper_bound(&needle) {
                let mut stmt = conn
                    .prepare_cached(
                        "SELECT path_lower, path, view, value_count \
                         FROM key_index \
                         WHERE path_lower >= ?1 AND path_lower < ?2 \
                         ORDER BY path_lower ASC \
                         LIMIT ?3",
                    )
                    .map_err(sqlite_err)?;
                let mut rows = stmt
                    .query(params![needle, upper, limit_i64])
                    .map_err(sqlite_err)?;
                while let Some(row) = rows.next().map_err(sqlite_err)? {
                    out.push(row_to_indexed_key(row)?);
                }
            } else {
                let mut stmt = conn
                    .prepare_cached(
                        "SELECT path_lower, path, view, value_count \
                         FROM key_index \
                         WHERE path_lower >= ?1 \
                         ORDER BY path_lower ASC \
                         LIMIT ?2",
                    )
                    .map_err(sqlite_err)?;
                let mut rows = stmt.query(params![needle, limit_i64]).map_err(sqlite_err)?;
                while let Some(row) = rows.next().map_err(sqlite_err)? {
                    out.push(row_to_indexed_key(row)?);
                }
            }
            Ok(out)
        })
    }

    pub fn search_keys(&self, query: &str, limit: usize) -> RegResult<Vec<IndexedKeyEntry>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let needle = query.trim().to_lowercase();
        let limit_i64 = i64::try_from(limit).unwrap_or(i64::MAX);

        self.with_conn(|conn| {
            let mut out = Vec::new();
            if needle.is_empty() {
                let mut stmt = conn
                    .prepare_cached(
                        "SELECT path_lower, path, view, value_count \
                         FROM key_index \
                         ORDER BY path_lower ASC \
                         LIMIT ?1",
                    )
                    .map_err(sqlite_err)?;
                let mut rows = stmt.query(params![limit_i64]).map_err(sqlite_err)?;
                while let Some(row) = rows.next().map_err(sqlite_err)? {
                    out.push(row_to_indexed_key(row)?);
                }
            } else {
                let mut stmt = conn
                    .prepare_cached(
                        "SELECT path_lower, path, view, value_count \
                         FROM key_index \
                         WHERE instr(path_lower, ?1) > 0 \
                         ORDER BY path_lower ASC \
                         LIMIT ?2",
                    )
                    .map_err(sqlite_err)?;
                let mut rows = stmt.query(params![needle, limit_i64]).map_err(sqlite_err)?;
                while let Some(row) = rows.next().map_err(sqlite_err)? {
                    out.push(row_to_indexed_key(row)?);
                }
            }
            Ok(out)
        })
    }

    pub fn shrink_memory(&self) {
        if let Ok(guard) = self.conn.lock()
            && let Some(conn) = guard.as_ref()
        {
            let _ = conn.execute_batch("PRAGMA shrink_memory;");
        }
    }

    /// Atomically swaps a completed staging DB file into `self.path`, safely releasing
    /// the open Windows reader handle for the duration of the rename and reopening it.
    pub fn replace_from_staging(&self, staging_path: &Path) -> RegResult<()> {
        let mut guard = self
            .conn
            .lock()
            .map_err(|_| RegError::Io(IoError::other("registry index database mutex poisoned")))?;
        // Close active reader connection so Windows releases file lock.
        *guard = None;

        if let Err(err) = replace_db_file(staging_path, &self.path) {
            // Try to restore previous reader connection if swap failed.
            if let Ok(prev) = open_reader_connection(&self.path) {
                *guard = Some(prev);
            }
            return Err(err);
        }

        let new_conn = open_reader_connection(&self.path)?;
        *guard = Some(new_conn);
        Ok(())
    }
}

pub fn replace_db_file(staging_path: &Path, target_path: &Path) -> RegResult<()> {
    if staging_path == target_path || staging_path.parent() != target_path.parent() {
        return Err(RegError::InvalidPath(
            "index staging file must be a distinct sibling".into(),
        ));
    }
    let check = open_reader_connection(staging_path)?;
    let status: String = check
        .query_row("PRAGMA quick_check", [], |row| row.get(0))
        .map_err(sqlite_err)?;
    if status != "ok" {
        return Err(RegError::Io(IoError::other(
            "staging index did not pass quick_check",
        )));
    }
    drop(check);
    fs::OpenOptions::new()
        .write(true)
        .open(staging_path)?
        .sync_all()?;
    if let Some(parent) = target_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let mut last_err: Option<IoError> = None;
    for attempt in 0..5 {
        // A same-directory replace retains the old file if rename fails.
        match fs::rename(staging_path, target_path) {
            Ok(()) => {
                cleanup_sidecar_files(target_path);
                cleanup_sidecar_files(staging_path);
                remove_legacy_json_cache(target_path);
                return Ok(());
            }
            Err(err) => {
                last_err = Some(err);
                std::thread::sleep(Duration::from_millis(10 * (attempt + 1)));
            }
        }
    }

    let _ = fs::remove_file(staging_path);
    cleanup_sidecar_files(staging_path);
    Err(RegError::Io(last_err.unwrap_or_else(|| {
        IoError::other("failed to swap staging registry index database")
    })))
}

fn cleanup_sidecar_files(db_path: &Path) {
    let base = db_path.as_os_str().to_string_lossy();
    for suffix in ["-journal", "-wal", "-shm"] {
        let sidecar = PathBuf::from(format!("{base}{suffix}"));
        if sidecar.exists() {
            let _ = fs::remove_file(sidecar);
        }
    }
}

fn open_reader_connection(path: &Path) -> RegResult<Connection> {
    if !path.is_file() {
        return Err(RegError::Io(IoError::new(
            ErrorKind::NotFound,
            format!("registry index database not found: {}", path.display()),
        )));
    }

    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(sqlite_err)?;

    conn.execute_batch(
        "PRAGMA cache_size = -2048;
         PRAGMA temp_store = FILE;
         PRAGMA query_only = ON;",
    )
    .map_err(sqlite_err)?;

    let user_version: u32 = conn
        .query_row("PRAGMA user_version;", [], |row| row.get(0))
        .map_err(sqlite_err)?;
    if user_version != REGISTRY_INDEX_DB_SCHEMA_VERSION {
        return Err(RegError::Io(IoError::new(
            ErrorKind::InvalidData,
            format!(
                "unsupported registry index db schema version: {user_version} (expected {REGISTRY_INDEX_DB_SCHEMA_VERSION})"
            ),
        )));
    }

    // Verify core tables exist and are readable (catches truncated/corrupt files immediately).
    for table in ["meta", "apps", "footprints", "key_index"] {
        let found: Option<String> = conn
            .query_row(
                "SELECT name FROM sqlite_master WHERE type = 'table' AND name = ?1",
                params![table],
                |row| row.get(0),
            )
            .optional()
            .map_err(sqlite_err)?;
        if found.is_none() {
            return Err(RegError::Io(IoError::new(
                ErrorKind::InvalidData,
                format!("registry index db missing required table '{table}'"),
            )));
        }
    }
    let _: i64 = conn
        .query_row("SELECT COUNT(*) FROM meta", [], |row| row.get(0))
        .map_err(sqlite_err)?;

    Ok(conn)
}

pub(crate) struct StagingIndexWriter {
    staging_path: PathBuf,
    conn: Option<Connection>,
}

impl StagingIndexWriter {
    pub(crate) fn create(target_db_path: &Path) -> RegResult<Self> {
        if let Some(parent) = target_db_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }

        let staging_path = staging_sibling_path(target_db_path);
        let _ = fs::remove_file(&staging_path);
        cleanup_sidecar_files(&staging_path);

        let conn = Connection::open_with_flags(
            &staging_path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(sqlite_err)?;

        conn.execute_batch(
            "PRAGMA journal_mode = MEMORY;
             PRAGMA synchronous = OFF;
             PRAGMA temp_store = FILE;
             PRAGMA cache_size = -4096;
             PRAGMA user_version = 3;

             CREATE TABLE meta (
                 key TEXT PRIMARY KEY,
                 value TEXT NOT NULL
             );

             CREATE TABLE apps (
                 id TEXT PRIMARY KEY,
                 sort_order INTEGER NOT NULL,
                 display_name TEXT NOT NULL,
                 publisher TEXT,
                 version TEXT,
                 install_location TEXT,
                 display_icon TEXT,
                 uninstall_key TEXT,
                 arch TEXT NOT NULL,
                 exe_names_json TEXT NOT NULL,
                 footprint_count INTEGER NOT NULL
             );

             CREATE TABLE footprints (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 app_id TEXT NOT NULL,
                 category TEXT NOT NULL,
                 confidence TEXT NOT NULL,
                 risk_tier TEXT NOT NULL,
                 path TEXT NOT NULL,
                 view TEXT NOT NULL,
                 value_name TEXT,
                 value_preview TEXT,
                 reason TEXT NOT NULL
             );

             CREATE TABLE key_index (
                 path_lower TEXT NOT NULL,
                 path TEXT NOT NULL,
                 view TEXT NOT NULL,
                 value_count INTEGER NOT NULL,
                 PRIMARY KEY(path_lower, view)
             ) WITHOUT ROWID;",
        )
        .map_err(sqlite_err)?;

        Ok(Self {
            staging_path,
            conn: Some(conn),
        })
    }

    pub(crate) fn insert_apps(&mut self, apps: &[AppEntry]) -> RegResult<()> {
        let Some(conn) = self.conn.as_mut() else {
            return Err(RegError::Io(IoError::other(
                "staging writer already closed",
            )));
        };
        let tx = conn.transaction().map_err(sqlite_err)?;
        {
            let mut stmt = tx
                .prepare_cached(
                    "INSERT INTO apps \
                     (id, sort_order, display_name, publisher, version, install_location, \
                      display_icon, uninstall_key, arch, exe_names_json, footprint_count) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                )
                .map_err(sqlite_err)?;
            for (idx, app) in apps.iter().enumerate() {
                let sort_order = i64::try_from(idx).unwrap_or(i64::MAX);
                let uninstall_key = encode_optional_uninstall_key(app.uninstall_key.as_ref());
                let arch = encode_arch(app.scope, app.reg_view);
                let exe_names_json = serde_json::to_string(&app.exe_names).map_err(invalid_data)?;
                let footprint_count = i64::try_from(app.footprint_count).unwrap_or(0);
                stmt.execute(params![
                    app.id,
                    sort_order,
                    app.display_name,
                    app.publisher,
                    app.version,
                    app.install_location,
                    app.display_icon,
                    uninstall_key,
                    arch,
                    exe_names_json,
                    footprint_count,
                ])
                .map_err(sqlite_err)?;
            }
        }
        tx.commit().map_err(sqlite_err)?;
        Ok(())
    }

    pub(crate) fn insert_key_batch(&mut self, keys: &[(CanonicalPath, usize)]) -> RegResult<()> {
        if keys.is_empty() {
            return Ok(());
        }
        let Some(conn) = self.conn.as_mut() else {
            return Err(RegError::Io(IoError::other(
                "staging writer already closed",
            )));
        };
        let tx = conn.transaction().map_err(sqlite_err)?;
        {
            let mut stmt = tx
                .prepare_cached(
                    "INSERT INTO key_index (path_lower, path, view, value_count) \
                     VALUES (?1, ?2, ?3, ?4) \
                     ON CONFLICT(path_lower,view) DO UPDATE SET \
                         value_count = MAX(key_index.value_count, excluded.value_count)",
                )
                .map_err(sqlite_err)?;
            for (path, value_count) in keys {
                let path_lower = path.to_string().to_lowercase();
                let encoded_path = encode_canonical_root_subkey(path);
                let view = encode_reg_view(path.view);
                let vc = i64::try_from(*value_count).unwrap_or(i64::MAX);
                stmt.execute(params![path_lower, encoded_path, view, vc])
                    .map_err(sqlite_err)?;
            }
        }
        tx.commit().map_err(sqlite_err)?;
        Ok(())
    }

    pub(crate) fn insert_footprint_batch(
        &mut self,
        app_ids: &[String],
        items: &[(usize, AppFootprintItem)],
    ) -> RegResult<()> {
        if items.is_empty() {
            return Ok(());
        }
        let Some(conn) = self.conn.as_mut() else {
            return Err(RegError::Io(IoError::other(
                "staging writer already closed",
            )));
        };
        let tx = conn.transaction().map_err(sqlite_err)?;
        {
            let mut stmt = tx
                .prepare_cached(
                    "INSERT INTO footprints \
                     (app_id, category, confidence, risk_tier, path, view, value_name, value_preview, reason) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                )
                .map_err(sqlite_err)?;
            for (app_idx, item) in items {
                let Some(app_id) = app_ids.get(*app_idx) else {
                    continue;
                };
                let encoded_path = encode_canonical_root_subkey(&item.path);
                let view = encode_reg_view(item.path.view);
                stmt.execute(params![
                    app_id,
                    encode_category(item.category),
                    encode_confidence(item.confidence),
                    encode_risk_tier(item.risk_tier),
                    encoded_path,
                    view,
                    item.value_name,
                    item.value_preview,
                    item.match_reason,
                ])
                .map_err(sqlite_err)?;
            }
        }
        tx.commit().map_err(sqlite_err)?;
        Ok(())
    }

    pub(crate) fn finalize(
        mut self,
        meta: IndexMeta,
        roots: &crate::AppScanRoots,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> RegResult<(PathBuf, usize)> {
        let IndexMeta {
            created_unix_secs,
            scanned_keys,
            indexed_apps,
            skipped_reads,
            skipped_links,
        } = meta;
        if cancel.load(Ordering::Acquire) {
            return Err(RegError::Io(IoError::new(
                ErrorKind::Interrupted,
                "index cancelled before finalization",
            )));
        }
        let Some(mut conn) = self.conn.take() else {
            return Err(RegError::Io(IoError::other(
                "staging writer already closed",
            )));
        };

        let tx = conn.transaction().map_err(sqlite_err)?;
        // Deduplicate footprints per (app_id, path, view, value_name), preferring Exact over Heuristic.
        let interrupt = tx.get_interrupt_handle();
        let finalized = std::thread::scope(|scope| {
            let (stop, done) = std::sync::mpsc::channel::<()>();
            scope.spawn(move || {
                while let Err(std::sync::mpsc::RecvTimeoutError::Timeout) =
                    done.recv_timeout(Duration::from_millis(15))
                {
                    if cancel.load(Ordering::Acquire) {
                        interrupt.interrupt();
                    }
                }
            });
            let result = tx.execute_batch(
                "DELETE FROM footprints
             WHERE id IN (
                 SELECT id FROM (
                     SELECT id,
                            ROW_NUMBER() OVER (
                                PARTITION BY app_id, lower(path), view, IFNULL(value_name, char(0))
                                ORDER BY CASE confidence WHEN 'Exact' THEN 0 ELSE 1 END, id
                            ) AS rn
                     FROM footprints
                 )
                 WHERE rn > 1
             );
             CREATE INDEX idx_footprints_app_id ON footprints(app_id);
             UPDATE apps
             SET footprint_count = (
                 SELECT COUNT(*) FROM footprints WHERE footprints.app_id = apps.id
             );",
            );
            drop(stop);
            result
        });
        if cancel.load(Ordering::Acquire) {
            return Err(RegError::Io(IoError::new(
                ErrorKind::Interrupted,
                "index finalization cancelled",
            )));
        }
        finalized.map_err(sqlite_err)?;

        let total_footprints: i64 = tx
            .query_row("SELECT COUNT(*) FROM footprints", [], |row| row.get(0))
            .map_err(sqlite_err)?;

        {
            let mut meta_stmt = tx
                .prepare_cached("INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)")
                .map_err(sqlite_err)?;
            meta_stmt
                .execute(params!["created_unix_secs", created_unix_secs.to_string()])
                .map_err(sqlite_err)?;
            meta_stmt
                .execute(params!["scanned_keys", scanned_keys.to_string()])
                .map_err(sqlite_err)?;
            meta_stmt
                .execute(params!["indexed_apps", indexed_apps.to_string()])
                .map_err(sqlite_err)?;
            let identity = serde_json::to_string(&(&roots.machine_root, &roots.user_root))
                .map_err(invalid_data)?;
            for (key, value) in [
                ("scan_roots", identity),
                ("skipped_reads", skipped_reads.to_string()),
                ("skipped_links", skipped_links.to_string()),
            ] {
                meta_stmt.execute(params![key, value]).map_err(sqlite_err)?;
            }
        }
        tx.commit().map_err(sqlite_err)?;

        conn.execute_batch(
            "PRAGMA journal_mode = DELETE;
             PRAGMA optimize;
             PRAGMA shrink_memory;",
        )
        .map_err(sqlite_err)?;
        drop(conn);

        let path = std::mem::take(&mut self.staging_path);
        let count = usize::try_from(total_footprints).unwrap_or(0);
        Ok((path, count))
    }

    pub(crate) fn abort(mut self) {
        drop(self.conn.take());
        if !self.staging_path.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.staging_path);
            cleanup_sidecar_files(&self.staging_path);
            self.staging_path.clear();
        }
    }
}

impl Drop for StagingIndexWriter {
    fn drop(&mut self) {
        drop(self.conn.take());
        if !self.staging_path.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.staging_path);
            cleanup_sidecar_files(&self.staging_path);
        }
    }
}

fn staging_sibling_path(target: &Path) -> PathBuf {
    let seq = STAGING_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("registry_index.db");
    let staging_name = format!("{file_name}.{pid}.{seq}.building");
    match target.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(staging_name),
        _ => PathBuf::from(staging_name),
    }
}

fn row_to_app_entry(row: &rusqlite::Row<'_>) -> RegResult<AppEntry> {
    let id: String = row.get(0).map_err(sqlite_err)?;
    let display_name: String = row.get(1).map_err(sqlite_err)?;
    let publisher: Option<String> = row.get(2).map_err(sqlite_err)?;
    let version: Option<String> = row.get(3).map_err(sqlite_err)?;
    let install_location: Option<String> = row.get(4).map_err(sqlite_err)?;
    let display_icon: Option<String> = row.get(5).map_err(sqlite_err)?;
    let uninstall_key_raw: Option<String> = row.get(6).map_err(sqlite_err)?;
    let arch_str: String = row.get(7).map_err(sqlite_err)?;
    let exe_names_json: String = row.get(8).map_err(sqlite_err)?;
    let footprint_count_i64: i64 = row.get(9).map_err(sqlite_err)?;

    let (scope, reg_view) = decode_arch(&arch_str)?;
    let uninstall_key = decode_optional_uninstall_key(uninstall_key_raw)?;
    let exe_names: Vec<String> = serde_json::from_str(&exe_names_json).map_err(invalid_data)?;
    let footprint_count = usize::try_from(footprint_count_i64).unwrap_or(0);

    Ok(AppEntry {
        id,
        display_name,
        publisher,
        version,
        install_location,
        display_icon,
        uninstall_key,
        reg_view,
        scope,
        exe_names,
        footprint_count,
    })
}

fn row_to_indexed_key(row: &rusqlite::Row<'_>) -> RegResult<IndexedKeyEntry> {
    let path_lower: String = row.get(0).map_err(sqlite_err)?;
    let path_str: String = row.get(1).map_err(sqlite_err)?;
    let view_str: String = row.get(2).map_err(sqlite_err)?;
    let value_count_i64: i64 = row.get(3).map_err(sqlite_err)?;

    let path = decode_canonical_path(&path_str, &view_str)?;
    let value_count = usize::try_from(value_count_i64).unwrap_or(0);
    Ok(IndexedKeyEntry {
        path,
        path_lower,
        value_count,
        app_ids: Vec::new(),
    })
}

fn prefix_upper_bound(prefix: &str) -> Option<String> {
    let mut chars: Vec<char> = prefix.chars().collect();
    while let Some(ch) = chars.pop() {
        let code = ch as u32;
        if let Some(next_ch) = next_unicode_scalar(code) {
            let mut out: String = chars.into_iter().collect();
            out.push(next_ch);
            return Some(out);
        }
    }
    None
}

fn next_unicode_scalar(code: u32) -> Option<char> {
    let mut next = code.checked_add(1)?;
    if (0xD800..=0xDFFF).contains(&next) {
        next = 0xE000;
    }
    char::from_u32(next)
}

fn encode_canonical_root_subkey(path: &CanonicalPath) -> String {
    let prefix = match &path.root {
        CanonicalRoot::Hklm => "HKLM".to_owned(),
        CanonicalRoot::Hku(sid) => format!(r"HKU\{sid}"),
        CanonicalRoot::OfflineHive(id) => format!(r"OFFLINE\{id}"),
        CanonicalRoot::Remote {
            machine,
            machine_guid,
            root,
        } => match root {
            RemoteRoot::Hklm => format!(r"REMOTE\{machine}\{machine_guid}\HKLM"),
            RemoteRoot::Hku(sid) => format!(r"REMOTE\{machine}\{machine_guid}\HKU\{sid}"),
        },
    };
    if path.subkey.is_empty() {
        prefix
    } else {
        format!(r"{prefix}\{}", escape_utf16(&path.subkey))
    }
}

fn decode_canonical_path(encoded: &str, view_str: &str) -> RegResult<CanonicalPath> {
    let view = decode_reg_view(view_str)?;
    let (root, rest) = if encoded == "HKLM" {
        (CanonicalRoot::Hklm, "")
    } else if let Some(sub) = encoded.strip_prefix(r"HKLM\") {
        (CanonicalRoot::Hklm, sub)
    } else if let Some(after) = encoded.strip_prefix(r"HKU\") {
        match after.split_once('\\') {
            Some((sid, sub)) => (CanonicalRoot::Hku(sid.to_owned()), sub),
            None => (CanonicalRoot::Hku(after.to_owned()), ""),
        }
    } else if let Some(after) = encoded.strip_prefix(r"OFFLINE\") {
        match after.split_once('\\') {
            Some((id, sub)) => (CanonicalRoot::OfflineHive(id.to_owned()), sub),
            None => (CanonicalRoot::OfflineHive(after.to_owned()), ""),
        }
    } else if let Some(after) = encoded.strip_prefix(r"REMOTE\") {
        let mut parts = after.splitn(4, '\\');
        let machine = parts
            .next()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid_data("missing remote machine"))?;
        let machine_guid = parts
            .next()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid_data("missing remote machine_guid"))?;
        let root_kind = parts
            .next()
            .ok_or_else(|| invalid_data("missing remote root kind"))?;
        let tail = parts.next().unwrap_or("");
        match root_kind {
            "HKLM" => (
                CanonicalRoot::Remote {
                    machine: machine.to_owned(),
                    machine_guid: machine_guid.to_owned(),
                    root: RemoteRoot::Hklm,
                },
                tail,
            ),
            "HKU" => {
                let (sid, sub) = match tail.split_once('\\') {
                    Some((sid, sub)) => (sid, sub),
                    None => (tail, ""),
                };
                (
                    CanonicalRoot::Remote {
                        machine: machine.to_owned(),
                        machine_guid: machine_guid.to_owned(),
                        root: RemoteRoot::Hku(sid.to_owned()),
                    },
                    sub,
                )
            }
            _ => {
                return Err(invalid_data(format!("unknown remote root: {root_kind}")));
            }
        }
    } else {
        return Err(invalid_data(format!(
            "unrecognized canonical path encoding: {encoded}"
        )));
    };

    let subkey = if rest.is_empty() {
        Vec::new()
    } else {
        parse_escaped_utf16(rest)?
    };
    CanonicalPath::new(root, view, subkey)
}

fn encode_optional_uninstall_key(path: Option<&CanonicalPath>) -> Option<String> {
    path.map(|p| {
        format!(
            "{}|{}",
            encode_reg_view(p.view),
            encode_canonical_root_subkey(p)
        )
    })
}

fn decode_optional_uninstall_key(raw: Option<String>) -> RegResult<Option<CanonicalPath>> {
    match raw {
        None => Ok(None),
        Some(text) => {
            let (view_str, encoded) = text
                .split_once('|')
                .ok_or_else(|| invalid_data("invalid uninstall_key encoding"))?;
            Ok(Some(decode_canonical_path(encoded, view_str)?))
        }
    }
}

fn encode_reg_view(view: RegView) -> &'static str {
    match view {
        RegView::Bits64 => "64",
        RegView::Bits32 => "32",
    }
}

fn decode_reg_view(s: &str) -> RegResult<RegView> {
    match s {
        "64" | "Bits64" => Ok(RegView::Bits64),
        "32" | "Bits32" => Ok(RegView::Bits32),
        _ => Err(invalid_data(format!("unknown reg view: {s}"))),
    }
}

fn encode_arch(scope: AppScope, view: RegView) -> &'static str {
    match (scope, view) {
        (AppScope::Machine, RegView::Bits64) => "Machine:64",
        (AppScope::Machine, RegView::Bits32) => "Machine:32",
        (AppScope::User, RegView::Bits64) => "User:64",
        (AppScope::User, RegView::Bits32) => "User:32",
    }
}

fn decode_arch(s: &str) -> RegResult<(AppScope, RegView)> {
    match s {
        "Machine:64" => Ok((AppScope::Machine, RegView::Bits64)),
        "Machine:32" => Ok((AppScope::Machine, RegView::Bits32)),
        "User:64" => Ok((AppScope::User, RegView::Bits64)),
        "User:32" => Ok((AppScope::User, RegView::Bits32)),
        _ => Err(invalid_data(format!("unknown app arch: {s}"))),
    }
}

fn encode_category(category: AppFootprintCategory) -> &'static str {
    match category {
        AppFootprintCategory::SoftwareConfig => "SoftwareConfig",
        AppFootprintCategory::UninstallAndAppPaths => "UninstallAndAppPaths",
        AppFootprintCategory::StartupAndServices => "StartupAndServices",
        AppFootprintCategory::AssociationsAndShell => "AssociationsAndShell",
        AppFootprintCategory::SystemTraces => "SystemTraces",
    }
}

fn decode_category(s: &str) -> RegResult<AppFootprintCategory> {
    match s {
        "SoftwareConfig" => Ok(AppFootprintCategory::SoftwareConfig),
        "UninstallAndAppPaths" => Ok(AppFootprintCategory::UninstallAndAppPaths),
        "StartupAndServices" => Ok(AppFootprintCategory::StartupAndServices),
        "AssociationsAndShell" => Ok(AppFootprintCategory::AssociationsAndShell),
        "SystemTraces" => Ok(AppFootprintCategory::SystemTraces),
        _ => Err(invalid_data(format!("unknown footprint category: {s}"))),
    }
}

fn encode_confidence(confidence: MatchConfidence) -> &'static str {
    match confidence {
        MatchConfidence::Exact => "Exact",
        MatchConfidence::Heuristic => "Heuristic",
    }
}

fn decode_confidence(s: &str) -> RegResult<MatchConfidence> {
    match s {
        "Exact" => Ok(MatchConfidence::Exact),
        "Heuristic" => Ok(MatchConfidence::Heuristic),
        _ => Err(invalid_data(format!("unknown match confidence: {s}"))),
    }
}

fn encode_risk_tier(tier: RiskTier) -> &'static str {
    match tier {
        RiskTier::T0 => "T0",
        RiskTier::T1 => "T1",
        RiskTier::T2 => "T2",
    }
}

fn decode_risk_tier(s: &str) -> RegResult<RiskTier> {
    match s {
        "T0" => Ok(RiskTier::T0),
        "T1" => Ok(RiskTier::T1),
        "T2" => Ok(RiskTier::T2),
        _ => Err(invalid_data(format!("unknown risk tier: {s}"))),
    }
}

fn sqlite_err(err: rusqlite::Error) -> RegError {
    RegError::Io(IoError::other(format!("sqlite error: {err}")))
}

fn invalid_data(msg: impl std::fmt::Display) -> RegError {
    RegError::Io(IoError::new(ErrorKind::InvalidData, msg.to_string()))
}
