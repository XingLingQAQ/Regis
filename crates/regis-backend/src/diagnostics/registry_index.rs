use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use regis_core::{
    AppEntry, AppFootprintCategory, AppFootprintItem, CanonicalPath, CanonicalRoot,
    MatchConfidence, RegError, RegResult, RegView, path::escape_utf16, shield::Shield,
    tx::RawValue,
};
use serde::{Deserialize, Serialize};

use crate::{
    CancellationToken, RegistryReader,
    diagnostics::app_footprint::{
        APP_PATHS_SUBKEY, APP_PATHS_WOW64_SUBKEY, APPCOMPAT_LAYERS_SUBKEY, APPCOMPAT_STORE_SUBKEY,
        AppCatalog, AppScanRoots, CLASSES_SUBKEY, FIREWALL_RULES_SUBKEY, MUICACHE_SUBKEY,
        SERVICES_SUBKEY, STARTUP_APPROVED_SUBKEYS, STARTUP_SUBKEYS, STARTUP_WOW64_SUBKEYS,
        UNINSTALL_SUBKEY, UNINSTALL_WOW64_SUBKEY, canonical_path, contains_token_boundary,
        find_string_value, is_generic_launcher, normalize_windows_dir, publishers_compatible,
        utf16, value_preview, value_strings,
    },
    diagnostics::registry_index_db::{
        IndexMeta, RegistryIndexDb, StagingIndexWriter, replace_db_file,
    },
    traversal::is_skippable_entry_error,
    util::fold,
};

pub const REGISTRY_INDEX_SCHEMA_VERSION: u32 = 2;

// Covers both discovery and parallel scans. Track actual lost reads separately
// from intentionally absent optional roots or skipped registry links.
struct IndexInput<'a> {
    inner: &'a dyn RegistryReader,
    cancelled: &'a AtomicBool,
    skipped_reads: AtomicUsize,
    skipped_links: AtomicUsize,
}

impl<'a> IndexInput<'a> {
    fn new(inner: &'a dyn RegistryReader, cancelled: &'a AtomicBool) -> Self {
        Self {
            inner,
            cancelled,
            skipped_reads: AtomicUsize::new(0),
            skipped_links: AtomicUsize::new(0),
        }
    }
    fn read<T>(&self, work: impl FnOnce() -> RegResult<T>) -> RegResult<T> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(RegError::Io(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "index scan cancelled",
            )));
        }
        let result = work();
        if let Err(err) = &result {
            if crate::traversal::is_intermediate_link_error(err) {
                self.skipped_links.fetch_add(1, Ordering::Relaxed);
            } else if !matches!(err, RegError::NotFound(_)) && is_skippable_entry_error(err) {
                self.skipped_reads.fetch_add(1, Ordering::Relaxed);
            }
        }
        result
    }
}
impl regis_core::RegReadBackend for IndexInput<'_> {
    fn list_subkeys(
        &self,
        p: &CanonicalPath,
    ) -> RegResult<Vec<regis_core::backend::CanonicalKeyNode>> {
        self.read(|| self.inner.list_subkeys(p))
    }
    fn list_values(&self, p: &CanonicalPath) -> RegResult<Vec<RawValue>> {
        self.read(|| self.inner.list_values(p))
    }
    fn get_key_meta(&self, p: &CanonicalPath) -> RegResult<regis_core::model::KeyMeta> {
        self.read(|| self.inner.get_key_meta(p))
    }
    fn read_value(&self, p: &CanonicalPath, n: &[u16]) -> RegResult<RawValue> {
        self.read(|| self.inner.read_value(p, n))
    }
    fn read_acl(&self, p: &CanonicalPath) -> RegResult<regis_core::model::AclSummary> {
        self.read(|| self.inner.read_acl(p))
    }
}
impl RegistryReader for IndexInput<'_> {
    fn subkey_names(&self, p: &CanonicalPath, c: &CancellationToken) -> RegResult<Vec<Vec<u16>>> {
        self.read(|| self.inner.subkey_names(p, c))
    }
    fn is_link(&self, p: &CanonicalPath) -> RegResult<bool> {
        let linked = self.read(|| self.inner.is_link(p))?;
        if linked {
            self.skipped_links.fetch_add(1, Ordering::Relaxed);
        }
        Ok(linked)
    }
}

static TMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum IndexPhase {
    DiscoveringApps,
    PreparingMatchers,
    ScanningRegistry,
    BuildingIndex,
    Completed,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct IndexProgress {
    pub phase: IndexPhase,
    pub scanned_keys: usize,
    pub indexed_apps: usize,
    pub matched_items: usize,
    pub progress: f32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexedKeyEntry {
    pub path: CanonicalPath,
    pub path_lower: String,
    pub value_count: usize,
    pub app_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryIndex {
    pub schema_version: u32,
    pub created_unix_secs: u64,
    pub apps: Vec<AppEntry>,
    pub footprints_by_app: HashMap<String, Vec<AppFootprintItem>>,
    pub key_index: Vec<IndexedKeyEntry>,
}

impl RegistryIndex {
    pub fn footprints_for_app(&self, app_id: &str) -> &[AppFootprintItem] {
        self.footprints_by_app
            .get(app_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn app_by_id(&self, app_id: &str) -> Option<&AppEntry> {
        self.apps.iter().find(|app| app.id == app_id)
    }

    pub fn search_keys_by_prefix(&self, prefix: &str, limit: usize) -> Vec<&IndexedKeyEntry> {
        if limit == 0 {
            return Vec::new();
        }
        let needle = prefix.trim().to_lowercase();
        if needle.is_empty() {
            return self.key_index.iter().take(limit).collect();
        }
        let start = self
            .key_index
            .partition_point(|entry| entry.path_lower.as_str() < needle.as_str());
        self.key_index[start..]
            .iter()
            .take_while(|entry| entry.path_lower.starts_with(&needle))
            .take(limit)
            .collect()
    }

    pub fn search_keys(&self, query: &str, limit: usize) -> Vec<&IndexedKeyEntry> {
        if limit == 0 {
            return Vec::new();
        }
        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            return self.key_index.iter().take(limit).collect();
        }
        self.key_index
            .iter()
            .filter(|entry| entry.path_lower.contains(&needle))
            .take(limit)
            .collect()
    }

    pub fn apps_for_key(&self, path: &CanonicalPath) -> Vec<&AppEntry> {
        let needle = path.to_string().to_lowercase();
        let start = self
            .key_index
            .partition_point(|entry| entry.path_lower.as_str() < needle.as_str());
        let Some(entry) = self.key_index[start..]
            .iter()
            .take_while(|entry| entry.path_lower == needle)
            .find(|entry| &entry.path == path)
        else {
            return Vec::new();
        };
        entry
            .app_ids
            .iter()
            .filter_map(|id| self.app_by_id(id))
            .collect()
    }

    pub fn save_to_cache(&self, path: &Path) -> RegResult<()> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }

        let payload = serde_json::to_vec(self).map_err(|err| {
            RegError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("failed to serialize registry index: {err}"),
            ))
        })?;

        let tmp_path = temp_sibling_path(path);
        let write_result = (|| -> std::io::Result<()> {
            let mut file = fs::File::create(&tmp_path)?;
            file.write_all(&payload)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp_path, path)?;
            Ok(())
        })();

        if let Err(err) = write_result {
            let _ = fs::remove_file(&tmp_path);
            return Err(RegError::Io(err));
        }

        Ok(())
    }

    pub fn load_from_cache(path: &Path) -> Option<Self> {
        let bytes = fs::read(path).ok()?;
        let index: Self = serde_json::from_slice(&bytes).ok()?;
        if index.schema_version != REGISTRY_INDEX_SCHEMA_VERSION {
            return None;
        }
        Some(index)
    }
}

pub fn default_index_cache_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("Regis")
        .join("cache")
        .join("registry_index_v1.json")
}

pub struct RegistryIndexer;

impl RegistryIndexer {
    pub fn build_to_db(
        backend: &dyn RegistryReader,
        db_path: &Path,
        cancel: &AtomicBool,
        on_progress: impl FnMut(IndexProgress),
    ) -> RegResult<IndexMeta> {
        let roots = AppScanRoots::local_default()?;
        let shield = Shield::new();
        Self::build_to_db_with_roots(backend, &roots, &shield, db_path, None, cancel, on_progress)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn build_to_db_with_roots(
        backend: &dyn RegistryReader,
        roots: &AppScanRoots,
        shield: &Shield,
        db_path: &Path,
        swap_target: Option<&RegistryIndexDb>,
        cancel: &AtomicBool,
        on_progress: impl FnMut(IndexProgress),
    ) -> RegResult<IndexMeta> {
        Self::build_to_db_with_roots_and_apps(
            backend,
            roots,
            shield,
            db_path,
            swap_target,
            cancel,
            |_| {},
            on_progress,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn build_to_db_with_roots_and_apps(
        backend: &dyn RegistryReader,
        roots: &AppScanRoots,
        shield: &Shield,
        db_path: &Path,
        swap_target: Option<&RegistryIndexDb>,
        cancel: &AtomicBool,
        mut on_apps_discovered: impl FnMut(Vec<AppEntry>),
        mut on_progress: impl FnMut(IndexProgress),
    ) -> RegResult<IndexMeta> {
        let cancel_token = CancellationToken::new();
        check_cancel(cancel, &cancel_token)?;

        let mut reporter = MonotonicProgress::new(&mut on_progress);
        reporter.emit(IndexPhase::DiscoveringApps, 0, 0, 0, 0.0);

        check_cancel(cancel, &cancel_token)?;
        let input = IndexInput::new(backend, cancel);
        let backend: &dyn RegistryReader = &input;
        let apps = AppCatalog::discover_with_roots(backend, roots, &cancel_token)?;
        check_cancel(cancel, &cancel_token)?;

        let indexed_apps = apps.len();
        on_apps_discovered(apps.clone());
        reporter.emit(IndexPhase::PreparingMatchers, 0, indexed_apps, 0, 0.10);

        let matcher = MultiAppMatcher::compile(&apps);
        let app_ids: Vec<String> = apps.iter().map(|app| app.id.clone()).collect();
        check_cancel(cancel, &cancel_token)?;

        let mut writer = StagingIndexWriter::create(db_path)?;
        writer.insert_apps(&apps)?;
        drop(apps);

        let tasks = build_scan_tasks(roots);
        let task_weights: Vec<u32> = tasks.iter().map(ScanTask::weight).collect();
        let task_progress: Vec<AtomicU32> = tasks.iter().map(|_| AtomicU32::new(0)).collect();
        reporter.emit(IndexPhase::ScanningRegistry, 0, indexed_apps, 0, 0.15);

        let scanned_keys = AtomicUsize::new(0);
        let matched_items = AtomicUsize::new(0);

        let (worker_results, writer_result): (Vec<RegResult<()>>, RegResult<StagingIndexWriter>) =
            std::thread::scope(|scope| {
                let (progress_tx, progress_rx) = mpsc::channel::<()>();
                let (batch_tx, batch_rx) = mpsc::sync_channel::<StreamBatch>(16);

                let writer_handle = scope.spawn(move || -> RegResult<StagingIndexWriter> {
                    loop {
                        if cancel.load(Ordering::Acquire) {
                            writer.abort();
                            return Err(RegError::Io(std::io::Error::new(
                                std::io::ErrorKind::Interrupted,
                                "registry indexing cancelled",
                            )));
                        }
                        match batch_rx.recv_timeout(Duration::from_millis(50)) {
                            Ok(StreamBatch::Keys(keys)) => {
                                if let Err(err) = writer.insert_key_batch(&keys) {
                                    writer.abort();
                                    return Err(err);
                                }
                            }
                            Ok(StreamBatch::Footprints(items)) => {
                                if let Err(err) = writer.insert_footprint_batch(&app_ids, &items) {
                                    writer.abort();
                                    return Err(err);
                                }
                            }
                            Err(mpsc::RecvTimeoutError::Timeout) => {}
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        }
                    }
                    Ok(writer)
                });

                let mut handles = Vec::with_capacity(tasks.len());
                for (task_idx, task) in tasks.into_iter().enumerate() {
                    let progress_tx = progress_tx.clone();
                    let batch_tx = batch_tx.clone();
                    let cancel_token = cancel_token.clone();
                    let matcher = &matcher;
                    let scanned_keys = &scanned_keys;
                    let matched_items = &matched_items;
                    let my_progress = &task_progress[task_idx];
                    handles.push(scope.spawn(move || {
                        let result = run_scan_task_streaming(
                            backend,
                            roots,
                            shield,
                            matcher,
                            task,
                            cancel,
                            &cancel_token,
                            scanned_keys,
                            matched_items,
                            my_progress,
                            &progress_tx,
                            batch_tx,
                        );
                        my_progress.store(1000, Ordering::Relaxed);
                        let _ = progress_tx.send(());
                        result
                    }));
                }
                drop(progress_tx);
                drop(batch_tx);

                let mut permilles = vec![0u32; task_weights.len()];
                while progress_rx.recv().is_ok() {
                    if cancel.load(Ordering::Acquire) {
                        cancel_token.cancel();
                        break;
                    }
                    let scanned = scanned_keys.load(Ordering::Relaxed);
                    let matched = matched_items.load(Ordering::Relaxed);
                    for (slot, atom) in permilles.iter_mut().zip(task_progress.iter()) {
                        *slot = atom.load(Ordering::Relaxed);
                    }
                    let progress = compute_weighted_scan_progress(&task_weights, &permilles);
                    reporter.emit(
                        IndexPhase::ScanningRegistry,
                        scanned,
                        indexed_apps,
                        matched,
                        progress,
                    );
                    if cancel.load(Ordering::Acquire) {
                        cancel_token.cancel();
                        break;
                    }
                }

                let worker_results = handles
                    .into_iter()
                    .map(|handle| {
                        handle.join().unwrap_or_else(|_| {
                            Err(RegError::Backend {
                                operation: "registry_index".into(),
                                code: 0,
                                message: "registry indexer worker thread panicked".into(),
                            })
                        })
                    })
                    .collect();

                let writer_result = writer_handle.join().unwrap_or_else(|_| {
                    Err(RegError::Backend {
                        operation: "registry_index".into(),
                        code: 0,
                        message: "registry indexer writer thread panicked".into(),
                    })
                });

                (worker_results, writer_result)
            });

        let writer = writer_result?;

        for res in worker_results {
            if let Err(err) = res {
                writer.abort();
                return Err(err);
            }
        }
        if let Err(err) = check_cancel(cancel, &cancel_token) {
            writer.abort();
            return Err(err);
        }

        let final_scanned = scanned_keys.load(Ordering::Relaxed);
        let approx_matched = matched_items.load(Ordering::Relaxed);
        reporter.emit(
            IndexPhase::BuildingIndex,
            final_scanned,
            indexed_apps,
            approx_matched,
            0.95,
        );

        let created_unix_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        check_cancel(cancel, &cancel_token)?;
        let meta = IndexMeta {
            created_unix_secs,
            scanned_keys: final_scanned,
            indexed_apps,
            skipped_reads: input.skipped_reads.load(Ordering::Relaxed),
            skipped_links: input.skipped_links.load(Ordering::Relaxed),
        };
        let (staging_path, total_matched) = writer.finalize(meta, roots, cancel)?;

        if let Err(err) = check_cancel(cancel, &cancel_token) {
            let _ = fs::remove_file(&staging_path);
            return Err(err);
        }

        match swap_target {
            Some(db) if db.path() == db_path => db.replace_from_staging(&staging_path)?,
            _ => replace_db_file(&staging_path, db_path)?,
        }

        reporter.emit(
            IndexPhase::Completed,
            final_scanned,
            indexed_apps,
            total_matched,
            1.0,
        );

        Ok(meta)
    }

    pub fn build(
        backend: &dyn RegistryReader,
        cancel: &AtomicBool,
        on_progress: impl FnMut(IndexProgress),
    ) -> RegResult<RegistryIndex> {
        let roots = AppScanRoots::local_default()?;
        let shield = Shield::new();
        Self::build_with_roots(backend, &roots, &shield, cancel, on_progress)
    }

    pub fn build_with_roots(
        backend: &dyn RegistryReader,
        roots: &AppScanRoots,
        shield: &Shield,
        cancel: &AtomicBool,
        mut on_progress: impl FnMut(IndexProgress),
    ) -> RegResult<RegistryIndex> {
        let cancel_token = CancellationToken::new();
        check_cancel(cancel, &cancel_token)?;

        let mut reporter = MonotonicProgress::new(&mut on_progress);
        reporter.emit(IndexPhase::DiscoveringApps, 0, 0, 0, 0.0);

        check_cancel(cancel, &cancel_token)?;
        let input = IndexInput::new(backend, cancel);
        let backend: &dyn RegistryReader = &input;
        let mut apps = AppCatalog::discover_with_roots(backend, roots, &cancel_token)?;
        check_cancel(cancel, &cancel_token)?;

        let indexed_apps = apps.len();
        reporter.emit(IndexPhase::PreparingMatchers, 0, indexed_apps, 0, 0.10);

        let matcher = MultiAppMatcher::compile(&apps);
        check_cancel(cancel, &cancel_token)?;

        let tasks = build_scan_tasks(roots);
        let task_weights: Vec<u32> = tasks.iter().map(ScanTask::weight).collect();
        let task_progress: Vec<AtomicU32> = tasks.iter().map(|_| AtomicU32::new(0)).collect();
        reporter.emit(IndexPhase::ScanningRegistry, 0, indexed_apps, 0, 0.15);

        let scanned_keys = AtomicUsize::new(0);
        let matched_items = AtomicUsize::new(0);

        let worker_outputs: Vec<RegResult<WorkerOutput>> = std::thread::scope(|scope| {
            let (tx, rx) = mpsc::channel::<()>();
            let mut handles = Vec::with_capacity(tasks.len());

            for (task_idx, task) in tasks.into_iter().enumerate() {
                let tx = tx.clone();
                let cancel_token = cancel_token.clone();
                let matcher = &matcher;
                let scanned_keys = &scanned_keys;
                let matched_items = &matched_items;
                let my_progress = &task_progress[task_idx];
                handles.push(scope.spawn(move || {
                    let result = run_scan_task(
                        backend,
                        roots,
                        shield,
                        matcher,
                        task,
                        cancel,
                        &cancel_token,
                        scanned_keys,
                        matched_items,
                        my_progress,
                        &tx,
                    );
                    my_progress.store(1000, Ordering::Relaxed);
                    let _ = tx.send(());
                    result
                }));
            }
            drop(tx);

            let mut permilles = vec![0u32; task_weights.len()];
            while rx.recv().is_ok() {
                if cancel.load(Ordering::Acquire) {
                    cancel_token.cancel();
                    break;
                }
                let scanned = scanned_keys.load(Ordering::Relaxed);
                let matched = matched_items.load(Ordering::Relaxed);
                for (slot, atom) in permilles.iter_mut().zip(task_progress.iter()) {
                    *slot = atom.load(Ordering::Relaxed);
                }
                let progress = compute_weighted_scan_progress(&task_weights, &permilles);
                reporter.emit(
                    IndexPhase::ScanningRegistry,
                    scanned,
                    indexed_apps,
                    matched,
                    progress,
                );
                if cancel.load(Ordering::Acquire) {
                    cancel_token.cancel();
                    break;
                }
            }

            handles
                .into_iter()
                .map(|handle| {
                    handle.join().unwrap_or_else(|_| {
                        Err(RegError::Backend {
                            operation: "registry_index".into(),
                            code: 0,
                            message: "registry indexer worker thread panicked".into(),
                        })
                    })
                })
                .collect()
        });

        check_cancel(cancel, &cancel_token)?;

        let mut merged_per_app: Vec<BTreeMap<(CanonicalPath, Option<String>), AppFootprintItem>> =
            (0..apps.len()).map(|_| BTreeMap::new()).collect();
        let mut merged_keys: HashMap<CanonicalPath, (usize, BTreeSet<usize>)> = HashMap::new();

        for output in worker_outputs {
            let output = output?;
            check_cancel(cancel, &cancel_token)?;
            for (app_idx, map) in output.per_app.into_iter().enumerate() {
                let dest = &mut merged_per_app[app_idx];
                for (key, candidate) in map {
                    match dest.get_mut(&key) {
                        Some(existing) => {
                            if candidate.confidence < existing.confidence {
                                *existing = candidate;
                            }
                        }
                        None => {
                            dest.insert(key, candidate);
                        }
                    }
                }
            }
            for raw_key in output.keys {
                let entry = merged_keys
                    .entry(raw_key.path)
                    .or_insert_with(|| (raw_key.value_count, BTreeSet::new()));
                entry.0 = entry.0.max(raw_key.value_count);
                entry.1.extend(raw_key.app_indices);
            }
        }

        let final_scanned = scanned_keys.load(Ordering::Relaxed);
        let total_matched: usize = merged_per_app.iter().map(BTreeMap::len).sum();
        reporter.emit(
            IndexPhase::BuildingIndex,
            final_scanned,
            indexed_apps,
            total_matched,
            0.95,
        );

        let mut footprints_by_app: HashMap<String, Vec<AppFootprintItem>> =
            HashMap::with_capacity(apps.len());
        for (app, app_map) in apps.iter_mut().zip(merged_per_app) {
            let mut items: Vec<AppFootprintItem> = app_map.into_values().collect();
            items.sort_by(|a, b| {
                a.category
                    .cmp(&b.category)
                    .then_with(|| a.confidence.cmp(&b.confidence))
                    .then_with(|| a.risk_tier.cmp(&b.risk_tier))
                    .then_with(|| a.path.cmp(&b.path))
                    .then_with(|| a.value_name.cmp(&b.value_name))
            });
            app.footprint_count = items.len();
            footprints_by_app
                .entry(app.id.clone())
                .and_modify(|existing| {
                    existing.extend(items.iter().cloned());
                })
                .or_insert(items);
        }

        let mut key_index: Vec<IndexedKeyEntry> = Vec::with_capacity(merged_keys.len());
        for (path, (value_count, app_indices)) in merged_keys {
            let path_lower = path.to_string().to_lowercase();
            let mut app_ids: Vec<String> = app_indices
                .into_iter()
                .filter_map(|idx| apps.get(idx).map(|app| app.id.clone()))
                .collect();
            app_ids.sort();
            app_ids.dedup();
            key_index.push(IndexedKeyEntry {
                path,
                path_lower,
                value_count,
                app_ids,
            });
        }
        key_index.sort_by(|a, b| {
            a.path_lower
                .cmp(&b.path_lower)
                .then_with(|| a.path.cmp(&b.path))
        });

        let created_unix_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        reporter.emit(
            IndexPhase::Completed,
            final_scanned,
            indexed_apps,
            total_matched,
            1.0,
        );

        Ok(RegistryIndex {
            schema_version: REGISTRY_INDEX_SCHEMA_VERSION,
            created_unix_secs,
            apps,
            footprints_by_app,
            key_index,
        })
    }
}

struct MonotonicProgress<'a, F: FnMut(IndexProgress)> {
    callback: &'a mut F,
    last_progress: f32,
}

impl<'a, F: FnMut(IndexProgress)> MonotonicProgress<'a, F> {
    fn new(callback: &'a mut F) -> Self {
        Self {
            callback,
            last_progress: 0.0,
        }
    }

    fn emit(
        &mut self,
        phase: IndexPhase,
        scanned_keys: usize,
        indexed_apps: usize,
        matched_items: usize,
        raw_progress: f32,
    ) {
        let clamped = raw_progress.clamp(0.0, 1.0);
        let progress = clamped.max(self.last_progress).clamp(0.0, 1.0);
        self.last_progress = progress;
        (self.callback)(IndexProgress {
            phase,
            scanned_keys,
            indexed_apps,
            matched_items,
            progress,
        });
    }
}

#[derive(Debug, Clone)]
enum ScanTask {
    SoftwareConfig(CanonicalRoot),
    UninstallAndAppPaths(CanonicalRoot),
    Startup(CanonicalRoot),
    Services(CanonicalRoot),
    AssociationsAndShell(CanonicalRoot),
    SystemTraces,
}

impl ScanTask {
    fn weight(&self) -> u32 {
        match self {
            Self::AssociationsAndShell(_) => 4,
            Self::SoftwareConfig(_) => 3,
            Self::UninstallAndAppPaths(_) => 1,
            Self::Startup(_) => 1,
            Self::Services(_) => 1,
            Self::SystemTraces => 1,
        }
    }
}

pub(crate) fn compute_weighted_scan_progress(weights: &[u32], permilles: &[u32]) -> f32 {
    let total_weight: u64 = weights.iter().map(|&w| u64::from(w)).sum();
    if total_weight == 0 {
        return 0.94;
    }
    let weighted_done: u64 = weights
        .iter()
        .zip(permilles.iter())
        .map(|(&w, &p)| u64::from(w) * u64::from(p.min(1000)))
        .sum();
    let frac = (weighted_done as f64 / (total_weight as f64 * 1000.0)) as f32;
    (0.15 + frac * 0.79).clamp(0.15, 0.94)
}

fn build_scan_tasks(roots: &AppScanRoots) -> Vec<ScanTask> {
    let mut tasks = Vec::new();
    for (root, _) in roots.scoped_roots() {
        tasks.push(ScanTask::SoftwareConfig(root.clone()));
        tasks.push(ScanTask::UninstallAndAppPaths(root.clone()));
        tasks.push(ScanTask::Startup(root.clone()));
        tasks.push(ScanTask::AssociationsAndShell(root.clone()));
    }
    if let Some(machine_root) = &roots.machine_root {
        tasks.push(ScanTask::Services(machine_root.clone()));
    }
    if roots.machine_root.is_some() || roots.user_root.is_some() {
        tasks.push(ScanTask::SystemTraces);
    }
    tasks
}

struct CompiledAppMatcher {
    display_name_lower: String,
    display_name_mask: u64,
    publisher_lower: Option<String>,
    install_location_norm: Option<String>,
    install_location_mask: u64,
    exe_names_lower: Vec<(String, u64)>,
    exe_stems_lower: Vec<(String, u64)>,
}

impl CompiledAppMatcher {
    fn matches_install_location_pre_norm(&self, win_norm: &str, win_mask: u64) -> bool {
        let Some(install_dir) = self.install_location_norm.as_deref() else {
            return false;
        };
        if win_norm.len() < install_dir.len()
            || (win_mask & self.install_location_mask) != self.install_location_mask
        {
            return false;
        }
        text_references_dir_pre_norm(win_norm, install_dir)
    }

    fn matches_heuristic_pre_lower(&self, lower: &str, mask: u64) -> bool {
        if !self.display_name_lower.is_empty()
            && lower.len() >= self.display_name_lower.len()
            && (mask & self.display_name_mask) == self.display_name_mask
            && lower.contains(&self.display_name_lower)
        {
            return true;
        }
        for (exe, exe_mask) in &self.exe_names_lower {
            if lower.len() >= exe.len() && (mask & *exe_mask) == *exe_mask && lower.contains(exe) {
                return true;
            }
        }
        for (stem, stem_mask) in &self.exe_stems_lower {
            if lower.len() >= stem.len()
                && (mask & *stem_mask) == *stem_mask
                && contains_token_boundary(lower, stem)
            {
                return true;
            }
        }
        false
    }
}

struct MultiAppMatcher {
    apps: Vec<CompiledAppMatcher>,
    uninstall_key_to_apps: HashMap<CanonicalPath, Vec<usize>>,
    publisher_app_to_apps: HashMap<(String, String), Vec<usize>>,
    exe_to_apps: HashMap<String, Vec<usize>>,
    display_name_to_apps: HashMap<String, Vec<usize>>,
    install_location_apps: Vec<usize>,
    microsoft_child_apps: Vec<usize>,
}

impl MultiAppMatcher {
    fn compile(entries: &[AppEntry]) -> Self {
        let mut apps = Vec::with_capacity(entries.len());
        let mut uninstall_key_to_apps: HashMap<CanonicalPath, Vec<usize>> = HashMap::new();
        let mut publisher_app_to_apps: HashMap<(String, String), Vec<usize>> = HashMap::new();
        let mut exe_to_apps: HashMap<String, Vec<usize>> = HashMap::new();
        let mut display_name_to_apps: HashMap<String, Vec<usize>> = HashMap::new();
        let mut install_location_apps = Vec::new();
        let mut microsoft_child_apps = Vec::new();

        for (idx, entry) in entries.iter().enumerate() {
            let display_name_lower = entry.display_name.trim().to_ascii_lowercase();
            let display_name_mask = byte_presence_mask(&display_name_lower);
            let publisher_lower = entry
                .publisher
                .as_deref()
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(str::to_ascii_lowercase);
            let install_location_norm = entry
                .install_location
                .as_deref()
                .and_then(normalize_windows_dir);
            let install_location_mask = install_location_norm
                .as_deref()
                .map(byte_presence_mask)
                .unwrap_or(0);

            let exe_names_lower: Vec<(String, u64)> = entry
                .exe_names
                .iter()
                .map(|n| n.trim().to_ascii_lowercase())
                .filter(|n| !n.is_empty() && !is_generic_launcher(n))
                .map(|n| {
                    let m = byte_presence_mask(&n);
                    (n, m)
                })
                .collect();
            let exe_stems_lower: Vec<(String, u64)> = exe_names_lower
                .iter()
                .filter_map(|(exe, _)| exe.strip_suffix(".exe"))
                .filter(|stem| stem.len() >= 3)
                .map(|stem| {
                    let s = stem.to_owned();
                    let m = byte_presence_mask(&s);
                    (s, m)
                })
                .collect();

            if let Some(uninstall_key) = &entry.uninstall_key {
                uninstall_key_to_apps
                    .entry(uninstall_key.clone())
                    .or_default()
                    .push(idx);
            }
            if !display_name_lower.is_empty() {
                display_name_to_apps
                    .entry(display_name_lower.clone())
                    .or_default()
                    .push(idx);
                if let Some(pub_lower) = &publisher_lower {
                    publisher_app_to_apps
                        .entry((pub_lower.clone(), display_name_lower.clone()))
                        .or_default()
                        .push(idx);
                }
            }
            for (exe, _) in &exe_names_lower {
                exe_to_apps.entry(exe.clone()).or_default().push(idx);
            }
            if install_location_norm.is_some() {
                install_location_apps.push(idx);
            }
            let is_ms_publisher = publisher_lower.as_deref() == Some("microsoft");
            if is_ms_publisher || install_location_norm.is_some() {
                microsoft_child_apps.push(idx);
            }

            apps.push(CompiledAppMatcher {
                display_name_lower,
                display_name_mask,
                publisher_lower,
                install_location_norm,
                install_location_mask,
                exe_names_lower,
                exe_stems_lower,
            });
        }

        Self {
            apps,
            uninstall_key_to_apps,
            publisher_app_to_apps,
            exe_to_apps,
            display_name_to_apps,
            install_location_apps,
            microsoft_child_apps,
        }
    }

    fn len(&self) -> usize {
        self.apps.len()
    }
}

struct PreparedText {
    lower: String,
    mask: u64,
    win_norm: String,
    win_mask: u64,
}

impl PreparedText {
    fn from_str(text: &str) -> Self {
        let lower = text.to_ascii_lowercase();
        let mask = byte_presence_mask(&lower);
        let win_norm = if lower.contains('/') {
            lower.replace('/', "\\")
        } else {
            lower.clone()
        };
        let win_mask = byte_presence_mask(&win_norm);
        Self {
            lower,
            mask,
            win_norm,
            win_mask,
        }
    }
}

struct PreparedValue {
    name: String,
    name_lower: String,
    name_mask: u64,
    texts: Vec<PreparedText>,
    looks_like_exec: bool,
    raw_idx: usize,
}

impl PreparedValue {
    fn prepare_all(values: &[RawValue]) -> Vec<Self> {
        let mut out = Vec::with_capacity(values.len());
        for (raw_idx, value) in values.iter().enumerate() {
            let name = escape_utf16(&value.name);
            let name_lower = name.to_ascii_lowercase();
            let name_mask = byte_presence_mask(&name_lower);
            let strings = value_strings(&value.data);
            let mut looks_like_exec = false;
            let mut texts = Vec::with_capacity(strings.len());
            for s in strings {
                let prepared = PreparedText::from_str(&s);
                if !looks_like_exec
                    && (prepared.lower.contains(".exe")
                        || prepared.lower.contains(".dll")
                        || prepared.lower.contains(".com"))
                {
                    looks_like_exec = true;
                }
                texts.push(prepared);
            }
            out.push(Self {
                name,
                name_lower,
                name_mask,
                texts,
                looks_like_exec,
                raw_idx,
            });
        }
        out
    }

    fn matches_install_location(&self, app: &CompiledAppMatcher) -> bool {
        self.texts
            .iter()
            .any(|t| app.matches_install_location_pre_norm(&t.win_norm, t.win_mask))
    }

    fn matches_heuristic(&self, app: &CompiledAppMatcher) -> bool {
        self.texts
            .iter()
            .any(|t| app.matches_heuristic_pre_lower(&t.lower, t.mask))
    }
}

struct RawIndexedKey {
    path: CanonicalPath,
    value_count: usize,
    app_indices: Vec<usize>,
}

struct WorkerOutput {
    per_app: Vec<BTreeMap<(CanonicalPath, Option<String>), AppFootprintItem>>,
    keys: Vec<RawIndexedKey>,
}

const STREAM_BATCH_SIZE: usize = 1024;

enum StreamBatch {
    Keys(Vec<(CanonicalPath, usize)>),
    Footprints(Vec<(usize, AppFootprintItem)>),
}

enum WorkerSink {
    Memory {
        per_app: Vec<BTreeMap<(CanonicalPath, Option<String>), AppFootprintItem>>,
        keys: Vec<RawIndexedKey>,
    },
    Stream {
        tx: mpsc::SyncSender<StreamBatch>,
        key_buf: Vec<(CanonicalPath, usize)>,
        footprint_buf: Vec<(usize, AppFootprintItem)>,
    },
}

struct WorkerState<'a> {
    shield: &'a Shield,
    scanned_keys: &'a AtomicUsize,
    matched_items: &'a AtomicUsize,
    task_progress: &'a AtomicU32,
    progress_tx: &'a mpsc::Sender<()>,
    sink: WorkerSink,
    local_scanned: usize,
}

impl<'a> WorkerState<'a> {
    fn new(
        app_count: usize,
        shield: &'a Shield,
        scanned_keys: &'a AtomicUsize,
        matched_items: &'a AtomicUsize,
        task_progress: &'a AtomicU32,
        progress_tx: &'a mpsc::Sender<()>,
    ) -> Self {
        Self {
            shield,
            scanned_keys,
            matched_items,
            task_progress,
            progress_tx,
            sink: WorkerSink::Memory {
                per_app: (0..app_count).map(|_| BTreeMap::new()).collect(),
                keys: Vec::new(),
            },
            local_scanned: 0,
        }
    }

    fn new_streaming(
        shield: &'a Shield,
        scanned_keys: &'a AtomicUsize,
        matched_items: &'a AtomicUsize,
        task_progress: &'a AtomicU32,
        progress_tx: &'a mpsc::Sender<()>,
        batch_tx: mpsc::SyncSender<StreamBatch>,
    ) -> Self {
        Self {
            shield,
            scanned_keys,
            matched_items,
            task_progress,
            progress_tx,
            sink: WorkerSink::Stream {
                tx: batch_tx,
                key_buf: Vec::with_capacity(STREAM_BATCH_SIZE),
                footprint_buf: Vec::with_capacity(STREAM_BATCH_SIZE),
            },
            local_scanned: 0,
        }
    }

    fn set_task_progress(&self, permille: u32) {
        let clamped = permille.min(990);
        let prev = self.task_progress.fetch_max(clamped, Ordering::Relaxed);
        if clamped >= prev.saturating_add(10) || (prev == 0 && clamped > 0) {
            let _ = self.progress_tx.send(());
        }
    }

    fn record_key(&mut self, path: CanonicalPath, value_count: usize, app_indices: Vec<usize>) {
        match &mut self.sink {
            WorkerSink::Memory { keys, .. } => {
                keys.push(RawIndexedKey {
                    path,
                    value_count,
                    app_indices,
                });
            }
            WorkerSink::Stream { tx, key_buf, .. } => {
                key_buf.push((path, value_count));
                if key_buf.len() >= STREAM_BATCH_SIZE {
                    let batch = std::mem::replace(key_buf, Vec::with_capacity(STREAM_BATCH_SIZE));
                    let _ = tx.send(StreamBatch::Keys(batch));
                }
            }
        }
        self.local_scanned += 1;
        let total = self.scanned_keys.fetch_add(1, Ordering::Relaxed) + 1;
        if total <= 32 || self.local_scanned.is_multiple_of(64) {
            let _ = self.progress_tx.send(());
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit(
        &mut self,
        app_idx: usize,
        path: CanonicalPath,
        value_name: Option<String>,
        value_preview: Option<String>,
        category: AppFootprintCategory,
        confidence: MatchConfidence,
        match_reason: impl Into<String>,
        key_apps: &mut Vec<usize>,
    ) {
        let risk_tier = self.shield.assess(&path).tier;
        match &mut self.sink {
            WorkerSink::Memory { per_app, .. } => {
                key_apps.push(app_idx);
                let key = (path.clone(), value_name.clone());
                let candidate = AppFootprintItem {
                    path,
                    value_name,
                    value_preview,
                    category,
                    confidence,
                    risk_tier,
                    match_reason: match_reason.into(),
                };
                let dest = &mut per_app[app_idx];
                match dest.get_mut(&key) {
                    Some(existing) => {
                        if candidate.confidence < existing.confidence {
                            *existing = candidate;
                        }
                    }
                    None => {
                        dest.insert(key, candidate);
                        self.matched_items.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
            WorkerSink::Stream {
                tx, footprint_buf, ..
            } => {
                let candidate = AppFootprintItem {
                    path,
                    value_name,
                    value_preview,
                    category,
                    confidence,
                    risk_tier,
                    match_reason: match_reason.into(),
                };
                footprint_buf.push((app_idx, candidate));
                self.matched_items.fetch_add(1, Ordering::Relaxed);
                if footprint_buf.len() >= STREAM_BATCH_SIZE {
                    let batch =
                        std::mem::replace(footprint_buf, Vec::with_capacity(STREAM_BATCH_SIZE));
                    let _ = tx.send(StreamBatch::Footprints(batch));
                }
            }
        }
    }

    fn finish(self) -> WorkerOutput {
        match self.sink {
            WorkerSink::Memory { per_app, keys } => WorkerOutput { per_app, keys },
            WorkerSink::Stream { .. } => WorkerOutput {
                per_app: Vec::new(),
                keys: Vec::new(),
            },
        }
    }

    fn flush_stream(self) {
        if let WorkerSink::Stream {
            tx,
            key_buf,
            footprint_buf,
        } = self.sink
        {
            if !key_buf.is_empty() {
                let _ = tx.send(StreamBatch::Keys(key_buf));
            }
            if !footprint_buf.is_empty() {
                let _ = tx.send(StreamBatch::Footprints(footprint_buf));
            }
        }
    }
}

fn dispatch_scan_task(
    backend: &dyn RegistryReader,
    roots: &AppScanRoots,
    matcher: &MultiAppMatcher,
    task: ScanTask,
    cancel: &AtomicBool,
    cancel_token: &CancellationToken,
    state: &mut WorkerState<'_>,
) -> RegResult<()> {
    match task {
        ScanTask::SoftwareConfig(root) => {
            scan_software_config(backend, &root, matcher, cancel, cancel_token, state)
        }
        ScanTask::UninstallAndAppPaths(root) => {
            scan_uninstall_and_app_paths(backend, &root, matcher, cancel, cancel_token, state)
        }
        ScanTask::Startup(root) => {
            scan_startup(backend, &root, matcher, cancel, cancel_token, state)
        }
        ScanTask::Services(machine_root) => {
            scan_services(backend, &machine_root, matcher, cancel, cancel_token, state)
        }
        ScanTask::AssociationsAndShell(root) => {
            scan_associations_and_shell(backend, &root, matcher, cancel, cancel_token, state)
        }
        ScanTask::SystemTraces => {
            scan_system_traces(backend, roots, matcher, cancel, cancel_token, state)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_scan_task(
    backend: &dyn RegistryReader,
    roots: &AppScanRoots,
    shield: &Shield,
    matcher: &MultiAppMatcher,
    task: ScanTask,
    cancel: &AtomicBool,
    cancel_token: &CancellationToken,
    scanned_keys: &AtomicUsize,
    matched_items: &AtomicUsize,
    task_progress: &AtomicU32,
    progress_tx: &mpsc::Sender<()>,
) -> RegResult<WorkerOutput> {
    let mut state = WorkerState::new(
        matcher.len(),
        shield,
        scanned_keys,
        matched_items,
        task_progress,
        progress_tx,
    );
    dispatch_scan_task(
        backend,
        roots,
        matcher,
        task,
        cancel,
        cancel_token,
        &mut state,
    )?;
    Ok(state.finish())
}

#[allow(clippy::too_many_arguments)]
fn run_scan_task_streaming(
    backend: &dyn RegistryReader,
    roots: &AppScanRoots,
    shield: &Shield,
    matcher: &MultiAppMatcher,
    task: ScanTask,
    cancel: &AtomicBool,
    cancel_token: &CancellationToken,
    scanned_keys: &AtomicUsize,
    matched_items: &AtomicUsize,
    task_progress: &AtomicU32,
    progress_tx: &mpsc::Sender<()>,
    batch_tx: mpsc::SyncSender<StreamBatch>,
) -> RegResult<()> {
    let mut state = WorkerState::new_streaming(
        shield,
        scanned_keys,
        matched_items,
        task_progress,
        progress_tx,
        batch_tx,
    );
    dispatch_scan_task(
        backend,
        roots,
        matcher,
        task,
        cancel,
        cancel_token,
        &mut state,
    )?;
    state.flush_stream();
    Ok(())
}

fn scan_software_config(
    backend: &dyn RegistryReader,
    root: &CanonicalRoot,
    matcher: &MultiAppMatcher,
    cancel: &AtomicBool,
    cancel_token: &CancellationToken,
    state: &mut WorkerState<'_>,
) -> RegResult<()> {
    let mut visited = HashSet::new();
    let app_count = matcher.len();
    let mut vendor_exact_flags = vec![false; app_count];

    for (pass_idx, (view, subkey)) in [
        (RegView::Bits64, "Software"),
        (RegView::Bits32, "Software"),
        (RegView::Bits64, r"Software\WOW6432Node"),
    ]
    .into_iter()
    .enumerate()
    {
        check_cancel(cancel, cancel_token)?;
        let base = canonical_path(root, view, subkey)?;
        let Some(vendors) = read_subkey_names_skippable(backend, &base, cancel, cancel_token)?
        else {
            state.set_task_progress(((pass_idx + 1) * 320) as u32);
            continue;
        };
        let vendor_total = vendors.len().max(1);
        for (vendor_idx, vendor_units) in vendors.into_iter().enumerate() {
            state.set_task_progress(
                (pass_idx * 320 + (vendor_idx + 1) * 320 / vendor_total) as u32,
            );
            check_cancel(cancel, cancel_token)?;
            let vendor_name = escape_utf16(&vendor_units);
            if vendor_name.eq_ignore_ascii_case("Classes")
                || vendor_name.eq_ignore_ascii_case("WOW6432Node")
            {
                continue;
            }
            let Some(vendor_path) = join_skippable(&base, &vendor_units)? else {
                continue;
            };
            if !visited.insert(vendor_path.clone()) {
                continue;
            }
            let Some(vendor_values) =
                read_values_skippable(backend, &vendor_path, cancel, cancel_token)?
            else {
                continue;
            };

            let mut key_apps = Vec::new();
            if app_count > 0 {
                let prepared = PreparedValue::prepare_all(&vendor_values);
                let vendor_lower = vendor_name.trim().to_ascii_lowercase();
                let vendor_full_lower = vendor_name.to_ascii_lowercase();
                let vendor_mask = byte_presence_mask(&vendor_full_lower);

                vendor_exact_flags.fill(false);
                for &app_idx in &matcher.install_location_apps {
                    check_cancel(cancel, cancel_token)?;
                    let app = &matcher.apps[app_idx];
                    for pv in &prepared {
                        if pv.matches_install_location(app) {
                            vendor_exact_flags[app_idx] = true;
                            state.emit(
                                app_idx,
                                vendor_path.clone(),
                                Some(pv.name.clone()),
                                Some(value_preview(&vendor_values[pv.raw_idx].data)),
                                AppFootprintCategory::SoftwareConfig,
                                MatchConfidence::Exact,
                                "software config value path under install_location",
                                &mut key_apps,
                            );
                        }
                    }
                }
                for (app_idx, app) in matcher.apps.iter().enumerate() {
                    if !vendor_exact_flags[app_idx]
                        && app.matches_heuristic_pre_lower(&vendor_full_lower, vendor_mask)
                    {
                        state.emit(
                            app_idx,
                            vendor_path.clone(),
                            None,
                            None,
                            AppFootprintCategory::SoftwareConfig,
                            MatchConfidence::Heuristic,
                            "heuristic software config key match",
                            &mut key_apps,
                        );
                    }
                }

                state.record_key(vendor_path.clone(), vendor_values.len(), key_apps);

                let is_microsoft = vendor_lower == "microsoft";
                if is_microsoft && matcher.microsoft_child_apps.is_empty() {
                    continue;
                }

                let Some(children) =
                    read_subkey_names_skippable(backend, &vendor_path, cancel, cancel_token)?
                else {
                    continue;
                };
                for child_units in children {
                    check_cancel(cancel, cancel_token)?;
                    let child_name = escape_utf16(&child_units);
                    if is_microsoft && child_name.eq_ignore_ascii_case("Windows") {
                        continue;
                    }
                    let Some(child_path) = join_skippable(&vendor_path, &child_units)? else {
                        continue;
                    };
                    if !visited.insert(child_path.clone()) {
                        continue;
                    }
                    let Some(child_values) =
                        read_values_skippable(backend, &child_path, cancel, cancel_token)?
                    else {
                        continue;
                    };

                    let mut child_key_apps = Vec::new();
                    let child_prepared = PreparedValue::prepare_all(&child_values);
                    let child_trim_lower = child_name.trim().to_ascii_lowercase();
                    let child_full_lower = child_name.to_ascii_lowercase();
                    let child_mask = byte_presence_mask(&child_full_lower);

                    let exact_pub_apps: Option<&Vec<usize>> = matcher
                        .publisher_app_to_apps
                        .get(&(vendor_lower.clone(), child_trim_lower));

                    if is_microsoft {
                        for &app_idx in &matcher.microsoft_child_apps {
                            check_cancel(cancel, cancel_token)?;
                            evaluate_software_child(
                                app_idx,
                                &matcher.apps[app_idx],
                                exact_pub_apps,
                                &child_path,
                                &child_values,
                                &child_prepared,
                                &child_full_lower,
                                child_mask,
                                state,
                                &mut child_key_apps,
                            );
                        }
                    } else {
                        for app_idx in 0..app_count {
                            check_cancel(cancel, cancel_token)?;
                            evaluate_software_child(
                                app_idx,
                                &matcher.apps[app_idx],
                                exact_pub_apps,
                                &child_path,
                                &child_values,
                                &child_prepared,
                                &child_full_lower,
                                child_mask,
                                state,
                                &mut child_key_apps,
                            );
                        }
                    }

                    state.record_key(child_path, child_values.len(), child_key_apps);
                }
            } else {
                state.record_key(vendor_path, vendor_values.len(), key_apps);
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn evaluate_software_child(
    app_idx: usize,
    app: &CompiledAppMatcher,
    exact_pub_apps: Option<&Vec<usize>>,
    child_path: &CanonicalPath,
    child_values: &[RawValue],
    child_prepared: &[PreparedValue],
    child_full_lower: &str,
    child_mask: u64,
    state: &mut WorkerState<'_>,
    child_key_apps: &mut Vec<usize>,
) {
    if exact_pub_apps.is_some_and(|list| list.contains(&app_idx)) {
        state.emit(
            app_idx,
            child_path.clone(),
            None,
            None,
            AppFootprintCategory::SoftwareConfig,
            MatchConfidence::Exact,
            "exact <Publisher>\\<App> software config key",
            child_key_apps,
        );
        return;
    }

    let mut child_exact = false;
    if app.install_location_norm.is_some() {
        for pv in child_prepared {
            if pv.matches_install_location(app) {
                child_exact = true;
                state.emit(
                    app_idx,
                    child_path.clone(),
                    Some(pv.name.clone()),
                    Some(value_preview(&child_values[pv.raw_idx].data)),
                    AppFootprintCategory::SoftwareConfig,
                    MatchConfidence::Exact,
                    "software config value path under install_location",
                    child_key_apps,
                );
            }
        }
    }

    if !child_exact && app.matches_heuristic_pre_lower(child_full_lower, child_mask) {
        state.emit(
            app_idx,
            child_path.clone(),
            None,
            None,
            AppFootprintCategory::SoftwareConfig,
            MatchConfidence::Heuristic,
            "heuristic software config subkey match",
            child_key_apps,
        );
    }
}

fn scan_uninstall_and_app_paths(
    backend: &dyn RegistryReader,
    root: &CanonicalRoot,
    matcher: &MultiAppMatcher,
    cancel: &AtomicBool,
    cancel_token: &CancellationToken,
    state: &mut WorkerState<'_>,
) -> RegResult<()> {
    let mut visited = HashSet::new();
    let app_count = matcher.len();

    for (view, subkey) in [
        (RegView::Bits64, UNINSTALL_SUBKEY),
        (RegView::Bits32, UNINSTALL_SUBKEY),
        (RegView::Bits64, UNINSTALL_WOW64_SUBKEY),
    ] {
        check_cancel(cancel, cancel_token)?;
        let base = canonical_path(root, view, subkey)?;
        let Some(children) = read_subkey_names_skippable(backend, &base, cancel, cancel_token)?
        else {
            continue;
        };
        for child_units in children {
            check_cancel(cancel, cancel_token)?;
            let Some(key_path) = join_skippable(&base, &child_units)? else {
                continue;
            };
            if !visited.insert(key_path.clone()) {
                continue;
            }
            let Some(values) = read_values_skippable(backend, &key_path, cancel, cancel_token)?
            else {
                continue;
            };

            let mut key_apps = Vec::new();
            if app_count > 0 {
                let prepared = PreparedValue::prepare_all(&values);
                let exact_uninstall_apps = matcher.uninstall_key_to_apps.get(&key_path);
                let display_name = find_string_value(&values, "DisplayName");
                let display_name_lower = display_name.as_deref().map(|d| d.to_ascii_lowercase());
                let display_name_trim_lower = display_name
                    .as_deref()
                    .map(|d| d.trim().to_ascii_lowercase());
                let display_name_mask = display_name_lower
                    .as_deref()
                    .map(byte_presence_mask)
                    .unwrap_or(0);
                let exact_dn_apps = display_name_trim_lower
                    .as_deref()
                    .and_then(|dn| matcher.display_name_to_apps.get(dn));
                let publisher = find_string_value(&values, "Publisher");
                let uninstall_str = find_string_value(&values, "UninstallString");
                let uninstall_lower = uninstall_str.as_deref().map(|u| u.to_ascii_lowercase());
                let uninstall_mask = uninstall_lower
                    .as_deref()
                    .map(byte_presence_mask)
                    .unwrap_or(0);
                let leaf_name_lower = escape_utf16(&child_units).to_ascii_lowercase();
                let leaf_mask = byte_presence_mask(&leaf_name_lower);

                for (app_idx, app) in matcher.apps.iter().enumerate() {
                    check_cancel(cancel, cancel_token)?;
                    if exact_uninstall_apps.is_some_and(|list| list.contains(&app_idx)) {
                        state.emit(
                            app_idx,
                            key_path.clone(),
                            None,
                            None,
                            AppFootprintCategory::UninstallAndAppPaths,
                            MatchConfidence::Exact,
                            "exact uninstall key",
                            &mut key_apps,
                        );
                        continue;
                    }

                    let mut matched_exact = false;
                    if app.install_location_norm.is_some() {
                        for pv in &prepared {
                            if pv.matches_install_location(app) {
                                matched_exact = true;
                                state.emit(
                                    app_idx,
                                    key_path.clone(),
                                    Some(pv.name.clone()),
                                    Some(value_preview(&values[pv.raw_idx].data)),
                                    AppFootprintCategory::UninstallAndAppPaths,
                                    MatchConfidence::Exact,
                                    "uninstall value path under install_location",
                                    &mut key_apps,
                                );
                            }
                        }
                    }
                    if matched_exact {
                        continue;
                    }

                    if exact_dn_apps.is_some_and(|list| list.contains(&app_idx))
                        && publishers_compatible(
                            publisher.as_deref(),
                            app.publisher_lower.as_deref(),
                        )
                        && let Some(dn) = display_name.as_deref()
                    {
                        state.emit(
                            app_idx,
                            key_path.clone(),
                            Some("DisplayName".into()),
                            Some(dn.to_owned()),
                            AppFootprintCategory::UninstallAndAppPaths,
                            MatchConfidence::Exact,
                            "exact uninstall display name match",
                            &mut key_apps,
                        );
                        continue;
                    }

                    let heuristic_hit = app
                        .matches_heuristic_pre_lower(&leaf_name_lower, leaf_mask)
                        || display_name_lower.as_deref().is_some_and(|dn| {
                            app.matches_heuristic_pre_lower(dn, display_name_mask)
                        })
                        || uninstall_lower
                            .as_deref()
                            .is_some_and(|u| app.matches_heuristic_pre_lower(u, uninstall_mask));
                    if heuristic_hit {
                        state.emit(
                            app_idx,
                            key_path.clone(),
                            display_name.as_ref().map(|_| "DisplayName".into()),
                            display_name.clone(),
                            AppFootprintCategory::UninstallAndAppPaths,
                            MatchConfidence::Heuristic,
                            "heuristic uninstall key match",
                            &mut key_apps,
                        );
                    }
                }
            }
            state.record_key(key_path, values.len(), key_apps);
        }
    }

    for (view, subkey) in [
        (RegView::Bits64, APP_PATHS_SUBKEY),
        (RegView::Bits32, APP_PATHS_SUBKEY),
        (RegView::Bits64, APP_PATHS_WOW64_SUBKEY),
    ] {
        check_cancel(cancel, cancel_token)?;
        let base = canonical_path(root, view, subkey)?;
        let Some(children) = read_subkey_names_skippable(backend, &base, cancel, cancel_token)?
        else {
            continue;
        };
        for child_units in children {
            check_cancel(cancel, cancel_token)?;
            let Some(key_path) = join_skippable(&base, &child_units)? else {
                continue;
            };
            if !visited.insert(key_path.clone()) {
                continue;
            }
            let Some(values) = read_values_skippable(backend, &key_path, cancel, cancel_token)?
            else {
                continue;
            };

            let mut key_apps = Vec::new();
            if app_count > 0 {
                let prepared = PreparedValue::prepare_all(&values);
                let exe_name = escape_utf16(&child_units);
                let exe_trim_lower = exe_name.trim().to_ascii_lowercase();
                let exe_full_lower = exe_name.to_ascii_lowercase();
                let exe_mask = byte_presence_mask(&exe_full_lower);
                let exact_exe_apps = matcher.exe_to_apps.get(&exe_trim_lower);
                let default_preview = find_string_value(&values, "");

                for (app_idx, app) in matcher.apps.iter().enumerate() {
                    check_cancel(cancel, cancel_token)?;
                    let mut matched_exact = false;
                    if app.install_location_norm.is_some() {
                        for pv in &prepared {
                            if pv.matches_install_location(app) {
                                matched_exact = true;
                                state.emit(
                                    app_idx,
                                    key_path.clone(),
                                    Some(pv.name.clone()),
                                    Some(value_preview(&values[pv.raw_idx].data)),
                                    AppFootprintCategory::UninstallAndAppPaths,
                                    MatchConfidence::Exact,
                                    "App Paths target under install_location",
                                    &mut key_apps,
                                );
                            }
                        }
                    }
                    if matched_exact {
                        continue;
                    }

                    if exact_exe_apps.is_some_and(|list| list.contains(&app_idx)) {
                        state.emit(
                            app_idx,
                            key_path.clone(),
                            default_preview.as_ref().map(|_| String::new()),
                            default_preview.clone(),
                            AppFootprintCategory::UninstallAndAppPaths,
                            MatchConfidence::Exact,
                            "exact App Paths executable match",
                            &mut key_apps,
                        );
                        continue;
                    }

                    if app.matches_heuristic_pre_lower(&exe_full_lower, exe_mask)
                        || prepared.iter().any(|pv| pv.matches_heuristic(app))
                    {
                        state.emit(
                            app_idx,
                            key_path.clone(),
                            default_preview.as_ref().map(|_| String::new()),
                            default_preview.clone(),
                            AppFootprintCategory::UninstallAndAppPaths,
                            MatchConfidence::Heuristic,
                            "heuristic App Paths match",
                            &mut key_apps,
                        );
                    }
                }
            }
            state.record_key(key_path, values.len(), key_apps);
        }
    }

    Ok(())
}

fn scan_startup(
    backend: &dyn RegistryReader,
    root: &CanonicalRoot,
    matcher: &MultiAppMatcher,
    cancel: &AtomicBool,
    cancel_token: &CancellationToken,
    state: &mut WorkerState<'_>,
) -> RegResult<()> {
    let mut visited = HashSet::new();

    for subkey in STARTUP_SUBKEYS {
        for view in [RegView::Bits64, RegView::Bits32] {
            check_cancel(cancel, cancel_token)?;
            let path = canonical_path(root, view, subkey)?;
            if visited.insert(path.clone()) {
                scan_startup_key(backend, &path, matcher, cancel, cancel_token, state)?;
            }
        }
    }
    for subkey in STARTUP_WOW64_SUBKEYS {
        check_cancel(cancel, cancel_token)?;
        let path = canonical_path(root, RegView::Bits64, subkey)?;
        if visited.insert(path.clone()) {
            scan_startup_key(backend, &path, matcher, cancel, cancel_token, state)?;
        }
    }
    for subkey in STARTUP_APPROVED_SUBKEYS {
        check_cancel(cancel, cancel_token)?;
        let path = canonical_path(root, RegView::Bits64, subkey)?;
        if visited.insert(path.clone()) {
            scan_startup_key(backend, &path, matcher, cancel, cancel_token, state)?;
        }
    }
    Ok(())
}

fn scan_startup_key(
    backend: &dyn RegistryReader,
    path: &CanonicalPath,
    matcher: &MultiAppMatcher,
    cancel: &AtomicBool,
    cancel_token: &CancellationToken,
    state: &mut WorkerState<'_>,
) -> RegResult<()> {
    let Some(values) = read_values_skippable(backend, path, cancel, cancel_token)? else {
        return Ok(());
    };
    let mut key_apps = Vec::new();
    if matcher.len() > 0 {
        let prepared = PreparedValue::prepare_all(&values);
        for pv in &prepared {
            check_cancel(cancel, cancel_token)?;
            for (app_idx, app) in matcher.apps.iter().enumerate() {
                if app.install_location_norm.is_some() && pv.matches_install_location(app) {
                    state.emit(
                        app_idx,
                        path.clone(),
                        Some(pv.name.clone()),
                        Some(value_preview(&values[pv.raw_idx].data)),
                        AppFootprintCategory::StartupAndServices,
                        MatchConfidence::Exact,
                        "startup command under install_location",
                        &mut key_apps,
                    );
                } else if app.matches_heuristic_pre_lower(&pv.name_lower, pv.name_mask)
                    || pv.matches_heuristic(app)
                {
                    state.emit(
                        app_idx,
                        path.clone(),
                        Some(pv.name.clone()),
                        Some(value_preview(&values[pv.raw_idx].data)),
                        AppFootprintCategory::StartupAndServices,
                        MatchConfidence::Heuristic,
                        "heuristic startup entry match",
                        &mut key_apps,
                    );
                }
            }
        }
    }
    state.record_key(path.clone(), values.len(), key_apps);
    Ok(())
}

fn scan_services(
    backend: &dyn RegistryReader,
    machine_root: &CanonicalRoot,
    matcher: &MultiAppMatcher,
    cancel: &AtomicBool,
    cancel_token: &CancellationToken,
    state: &mut WorkerState<'_>,
) -> RegResult<()> {
    let services_root = canonical_path(machine_root, RegView::Bits64, SERVICES_SUBKEY)?;
    let Some(services) =
        read_subkey_names_skippable(backend, &services_root, cancel, cancel_token)?
    else {
        return Ok(());
    };
    let app_count = matcher.len();
    let mut matched_exact_flags = vec![false; app_count];

    let total_services = services.len().max(1);
    for (service_idx, service_units) in services.into_iter().enumerate() {
        state.set_task_progress(((service_idx + 1) * 980 / total_services) as u32);
        check_cancel(cancel, cancel_token)?;
        let Some(service_path) = join_skippable(&services_root, &service_units)? else {
            continue;
        };
        let Some(values) = read_values_skippable(backend, &service_path, cancel, cancel_token)?
        else {
            continue;
        };

        let mut service_key_apps = Vec::new();
        matched_exact_flags.fill(false);

        if app_count > 0 {
            let prepared = PreparedValue::prepare_all(&values);
            for &app_idx in &matcher.install_location_apps {
                check_cancel(cancel, cancel_token)?;
                let app = &matcher.apps[app_idx];
                for pv in &prepared {
                    if pv.matches_install_location(app) {
                        matched_exact_flags[app_idx] = true;
                        state.emit(
                            app_idx,
                            service_path.clone(),
                            Some(pv.name.clone()),
                            Some(value_preview(&values[pv.raw_idx].data)),
                            AppFootprintCategory::StartupAndServices,
                            MatchConfidence::Exact,
                            "service image path under install_location",
                            &mut service_key_apps,
                        );
                    }
                }
            }

            if let Some(params_path) = join_skippable(&service_path, &utf16("Parameters"))?
                && let Some(param_values) =
                    read_values_skippable(backend, &params_path, cancel, cancel_token)?
            {
                let mut params_key_apps = Vec::new();
                let param_prepared = PreparedValue::prepare_all(&param_values);
                for &app_idx in &matcher.install_location_apps {
                    check_cancel(cancel, cancel_token)?;
                    let app = &matcher.apps[app_idx];
                    for pv in &param_prepared {
                        if pv.matches_install_location(app) {
                            matched_exact_flags[app_idx] = true;
                            state.emit(
                                app_idx,
                                params_path.clone(),
                                Some(pv.name.clone()),
                                Some(value_preview(&param_values[pv.raw_idx].data)),
                                AppFootprintCategory::StartupAndServices,
                                MatchConfidence::Exact,
                                "service parameter path under install_location",
                                &mut params_key_apps,
                            );
                        }
                    }
                }
                state.record_key(params_path, param_values.len(), params_key_apps);
            }

            let service_name_lower = escape_utf16(&service_units).to_ascii_lowercase();
            let service_name_mask = byte_presence_mask(&service_name_lower);
            let display_name = find_string_value(&values, "DisplayName");
            let display_name_lower = display_name.as_deref().map(|d| d.to_ascii_lowercase());
            let display_name_mask = display_name_lower
                .as_deref()
                .map(byte_presence_mask)
                .unwrap_or(0);
            let image_path = find_string_value(&values, "ImagePath");
            let image_path_lower = image_path.as_deref().map(|p| p.to_ascii_lowercase());
            let image_path_mask = image_path_lower
                .as_deref()
                .map(byte_presence_mask)
                .unwrap_or(0);

            for (app_idx, app) in matcher.apps.iter().enumerate() {
                if matched_exact_flags[app_idx] {
                    continue;
                }
                let heuristic_hit = app
                    .matches_heuristic_pre_lower(&service_name_lower, service_name_mask)
                    || display_name_lower
                        .as_deref()
                        .is_some_and(|d| app.matches_heuristic_pre_lower(d, display_name_mask))
                    || image_path_lower
                        .as_deref()
                        .is_some_and(|p| app.matches_heuristic_pre_lower(p, image_path_mask));
                if heuristic_hit {
                    let (vname, preview) = match &image_path {
                        Some(img) => (Some("ImagePath".into()), Some(img.clone())),
                        None => (
                            display_name.as_ref().map(|_| "DisplayName".into()),
                            display_name.clone(),
                        ),
                    };
                    state.emit(
                        app_idx,
                        service_path.clone(),
                        vname,
                        preview,
                        AppFootprintCategory::StartupAndServices,
                        MatchConfidence::Heuristic,
                        "heuristic service match",
                        &mut service_key_apps,
                    );
                }
            }
        }
        state.record_key(service_path, values.len(), service_key_apps);
    }

    Ok(())
}

const MAX_CLASSES_DEPTH: usize = 5;

fn is_skipped_classes_top_key(name: &str) -> bool {
    name.eq_ignore_ascii_case("CLSID")
        || name.eq_ignore_ascii_case("Interface")
        || name.eq_ignore_ascii_case("TypeLib")
        || name.eq_ignore_ascii_case("WOW6432Node")
        || name.eq_ignore_ascii_case("Installer")
        || name.eq_ignore_ascii_case("PackagedCom")
        || name.eq_ignore_ascii_case("ActivatableClasses")
        || name.eq_ignore_ascii_case("AppID")
        || name.eq_ignore_ascii_case("DirectShow")
        || name.eq_ignore_ascii_case("Media Type")
        || name.eq_ignore_ascii_case("MediaFoundation")
        || name.eq_ignore_ascii_case("MIME")
        || name.eq_ignore_ascii_case("Component Categories")
        || name.eq_ignore_ascii_case("Record")
        || name.eq_ignore_ascii_case("Extensions")
        || name.eq_ignore_ascii_case("Local Settings")
        || name.eq_ignore_ascii_case("VirtualStore")
        || name.eq_ignore_ascii_case("Component Based Servicing")
}

fn scan_associations_and_shell(
    backend: &dyn RegistryReader,
    root: &CanonicalRoot,
    matcher: &MultiAppMatcher,
    cancel: &AtomicBool,
    cancel_token: &CancellationToken,
    state: &mut WorkerState<'_>,
) -> RegResult<()> {
    let mut visited = HashSet::new();
    let mui_suffix = fold(&utf16(
        r"Local Settings\Software\Microsoft\Windows\Shell\MuiCache",
    ));

    check_cancel(cancel, cancel_token)?;
    let classes_root = canonical_path(root, RegView::Bits64, CLASSES_SUBKEY)?;
    let Some(top_children) =
        read_subkey_names_skippable(backend, &classes_root, cancel, cancel_token)?
    else {
        return Ok(());
    };

    let total_top = top_children.len().max(1);
    let mut stack: Vec<(CanonicalPath, usize)> = Vec::new();
    for (top_idx, top_child) in top_children.into_iter().enumerate() {
        check_cancel(cancel, cancel_token)?;
        let top_name = escape_utf16(&top_child);
        if is_skipped_classes_top_key(&top_name) {
            state.set_task_progress(((top_idx + 1) * 980 / total_top) as u32);
            continue;
        }
        if let Some(path) = join_skippable(&classes_root, &top_child)? {
            stack.push((path, 1));
        }

        while let Some((path, depth)) = stack.pop() {
            check_cancel(cancel, cancel_token)?;
            if !visited.insert(path.clone()) {
                continue;
            }
            if fold(&path.subkey).ends_with(&mui_suffix) {
                continue;
            }
            let Some(values) = read_values_skippable(backend, &path, cancel, cancel_token)? else {
                continue;
            };

            let mut key_apps = Vec::new();
            if matcher.len() > 0 {
                let rel_components: Vec<String> = path
                    .components()
                    .skip(2) // skip Software, Classes
                    .map(escape_utf16)
                    .collect();

                if rel_components.len() == 2
                    && rel_components[0].eq_ignore_ascii_case("Applications")
                {
                    let exe_lower = rel_components[1].trim().to_ascii_lowercase();
                    if let Some(exact_apps) = matcher.exe_to_apps.get(&exe_lower) {
                        for &app_idx in exact_apps {
                            state.emit(
                                app_idx,
                                path.clone(),
                                None,
                                None,
                                AppFootprintCategory::AssociationsAndShell,
                                MatchConfidence::Exact,
                                "exact Applications shell registration",
                                &mut key_apps,
                            );
                        }
                    }
                }

                let is_exec_key = rel_components.last().is_some_and(|leaf| {
                    leaf.eq_ignore_ascii_case("command")
                        || leaf.eq_ignore_ascii_case("DefaultIcon")
                        || leaf.eq_ignore_ascii_case("LocalServer32")
                        || leaf.eq_ignore_ascii_case("InprocServer32")
                });

                if !values.is_empty() {
                    let prepared = PreparedValue::prepare_all(&values);
                    for pv in &prepared {
                        check_cancel(cancel, cancel_token)?;
                        if pv.texts.is_empty() {
                            continue;
                        }
                        let check_heuristic = is_exec_key || pv.looks_like_exec;
                        if check_heuristic {
                            for (app_idx, app) in matcher.apps.iter().enumerate() {
                                if app.install_location_norm.is_some()
                                    && pv.matches_install_location(app)
                                {
                                    state.emit(
                                        app_idx,
                                        path.clone(),
                                        Some(pv.name.clone()),
                                        Some(value_preview(&values[pv.raw_idx].data)),
                                        AppFootprintCategory::AssociationsAndShell,
                                        MatchConfidence::Exact,
                                        "shell/association path under install_location",
                                        &mut key_apps,
                                    );
                                } else if pv.matches_heuristic(app) {
                                    state.emit(
                                        app_idx,
                                        path.clone(),
                                        Some(pv.name.clone()),
                                        Some(value_preview(&values[pv.raw_idx].data)),
                                        AppFootprintCategory::AssociationsAndShell,
                                        MatchConfidence::Heuristic,
                                        "heuristic shell/association executable reference",
                                        &mut key_apps,
                                    );
                                }
                            }
                        } else {
                            for &app_idx in &matcher.install_location_apps {
                                let app = &matcher.apps[app_idx];
                                if pv.matches_install_location(app) {
                                    state.emit(
                                        app_idx,
                                        path.clone(),
                                        Some(pv.name.clone()),
                                        Some(value_preview(&values[pv.raw_idx].data)),
                                        AppFootprintCategory::AssociationsAndShell,
                                        MatchConfidence::Exact,
                                        "shell/association path under install_location",
                                        &mut key_apps,
                                    );
                                }
                            }
                        }
                    }
                }
            }

            state.record_key(path.clone(), values.len(), key_apps);

            if depth < MAX_CLASSES_DEPTH
                && let Some(children) =
                    read_subkey_names_skippable(backend, &path, cancel, cancel_token)?
            {
                for child in children {
                    if let Some(child_path) = join_skippable(&path, &child)? {
                        stack.push((child_path, depth + 1));
                    }
                }
            }
        }
        state.set_task_progress(((top_idx + 1) * 980 / total_top) as u32);
    }

    Ok(())
}

fn scan_system_traces(
    backend: &dyn RegistryReader,
    roots: &AppScanRoots,
    matcher: &MultiAppMatcher,
    cancel: &AtomicBool,
    cancel_token: &CancellationToken,
    state: &mut WorkerState<'_>,
) -> RegResult<()> {
    let mut trace_paths = Vec::new();
    if let Some(user_root) = &roots.user_root {
        trace_paths.push(canonical_path(
            user_root,
            RegView::Bits64,
            APPCOMPAT_LAYERS_SUBKEY,
        )?);
        trace_paths.push(canonical_path(
            user_root,
            RegView::Bits64,
            APPCOMPAT_STORE_SUBKEY,
        )?);
        trace_paths.push(canonical_path(user_root, RegView::Bits64, MUICACHE_SUBKEY)?);
    }
    if let Some(machine_root) = &roots.machine_root {
        trace_paths.push(canonical_path(
            machine_root,
            RegView::Bits64,
            APPCOMPAT_LAYERS_SUBKEY,
        )?);
        trace_paths.push(canonical_path(
            machine_root,
            RegView::Bits64,
            FIREWALL_RULES_SUBKEY,
        )?);
    }

    for path in trace_paths {
        check_cancel(cancel, cancel_token)?;
        let Some(values) = read_values_skippable(backend, &path, cancel, cancel_token)? else {
            continue;
        };

        let mut key_apps = Vec::new();
        if matcher.len() > 0 {
            let prepared = PreparedValue::prepare_all(&values);
            for pv in &prepared {
                check_cancel(cancel, cancel_token)?;
                let name_win_norm = if pv.name_lower.contains('/') {
                    pv.name_lower.replace('/', "\\")
                } else {
                    pv.name_lower.clone()
                };
                let name_win_mask = byte_presence_mask(&name_win_norm);

                for (app_idx, app) in matcher.apps.iter().enumerate() {
                    let exact = app.install_location_norm.is_some()
                        && (app.matches_install_location_pre_norm(&name_win_norm, name_win_mask)
                            || pv.matches_install_location(app));
                    if exact {
                        state.emit(
                            app_idx,
                            path.clone(),
                            Some(pv.name.clone()),
                            Some(value_preview(&values[pv.raw_idx].data)),
                            AppFootprintCategory::SystemTraces,
                            MatchConfidence::Exact,
                            "system trace path under install_location",
                            &mut key_apps,
                        );
                    } else if app.matches_heuristic_pre_lower(&pv.name_lower, pv.name_mask)
                        || pv.matches_heuristic(app)
                    {
                        state.emit(
                            app_idx,
                            path.clone(),
                            Some(pv.name.clone()),
                            Some(value_preview(&values[pv.raw_idx].data)),
                            AppFootprintCategory::SystemTraces,
                            MatchConfidence::Heuristic,
                            "heuristic system trace match",
                            &mut key_apps,
                        );
                    }
                }
            }
        }
        state.record_key(path, values.len(), key_apps);
    }

    Ok(())
}

fn check_cancel(cancel: &AtomicBool, token: &CancellationToken) -> RegResult<()> {
    if cancel.load(Ordering::Acquire) {
        token.cancel();
        Err(RegError::Io(std::io::Error::new(
            std::io::ErrorKind::Interrupted,
            "registry indexing cancelled",
        )))
    } else {
        Ok(())
    }
}

fn join_skippable(base: &CanonicalPath, child: &[u16]) -> RegResult<Option<CanonicalPath>> {
    match base.join(child) {
        Ok(path) => Ok(Some(path)),
        Err(err) if is_skippable_entry_error(&err) => Ok(None),
        Err(err) => Err(err),
    }
}

fn read_subkey_names_skippable(
    backend: &dyn RegistryReader,
    path: &CanonicalPath,
    cancel: &AtomicBool,
    cancel_token: &CancellationToken,
) -> RegResult<Option<Vec<Vec<u16>>>> {
    check_cancel(cancel, cancel_token)?;
    match backend.is_link(path) {
        Ok(true) => return Ok(None),
        Ok(false) => {}
        Err(err) if is_skippable_entry_error(&err) => return Ok(None),
        Err(err) => return Err(err),
    }
    match backend.subkey_names(path, cancel_token) {
        Ok(names) => Ok(Some(names)),
        Err(err) if is_skippable_entry_error(&err) => Ok(None),
        Err(err) => Err(err),
    }
}

fn read_values_skippable(
    backend: &dyn RegistryReader,
    path: &CanonicalPath,
    cancel: &AtomicBool,
    cancel_token: &CancellationToken,
) -> RegResult<Option<Vec<RawValue>>> {
    check_cancel(cancel, cancel_token)?;
    match backend.is_link(path) {
        Ok(true) => return Ok(None),
        Ok(false) => {}
        Err(err) if is_skippable_entry_error(&err) => return Ok(None),
        Err(err) => return Err(err),
    }
    match backend.list_values(path) {
        Ok(values) => Ok(Some(values)),
        Err(err) if is_skippable_entry_error(&err) => Ok(None),
        Err(err) => Err(err),
    }
}

fn byte_presence_mask(s: &str) -> u64 {
    let mut mask = 0u64;
    for &b in s.as_bytes() {
        mask |= 1u64 << (b & 63);
    }
    mask
}

fn text_references_dir_pre_norm(normalized_text: &str, normalized_dir: &str) -> bool {
    for (idx, _) in normalized_text.match_indices(normalized_dir) {
        let before_ok = idx == 0
            || matches!(
                normalized_text.as_bytes()[idx - 1],
                b'"' | b'\'' | b'=' | b' ' | b'\t' | b'|' | b';' | b',' | b'\\'
            );
        let after_idx = idx + normalized_dir.len();
        let after_ok = after_idx == normalized_text.len()
            || matches!(
                normalized_text.as_bytes()[after_idx],
                b'\\' | b'"' | b'\'' | b' ' | b'\t' | b'|' | b';' | b','
            );
        if before_ok && after_ok {
            return true;
        }
    }
    false
}

fn temp_sibling_path(target: &Path) -> PathBuf {
    let seq = TMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("registry_index");
    let tmp_name = format!("{file_name}.{pid}.{seq}.tmp");
    match target.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
        _ => PathBuf::from(tmp_name),
    }
}
