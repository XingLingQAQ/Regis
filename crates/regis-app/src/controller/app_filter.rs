use super::*;
use regis_backend::{
    AppCatalog, AppFootprintCollector, AppScanRoots, IndexMeta, IndexPhase, IndexProgress,
    RegistryIndexDb, RegistryIndexer,
};
use regis_core::{
    AppEntry as CoreAppEntry, AppFilterTarget, AppFootprintCategory, AppFootprintItem,
    AppScanProgress, CanonicalRoot, MatchConfidence, RegView, RemoteRoot,
    path::parse_escaped_utf16, reg_format::RegOperation,
};
use std::{
    collections::BTreeSet,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub(super) struct AppScanOutput {
    pub items: Vec<AppFootprintItem>,
    pub hits: Vec<AppRegistryHit>,
}

// Publish the UI rows and their canonical items together, never an unlabelled
// vector left over from the previous selection.
pub(super) struct ReadyAppScan {
    generation: u64,
    app_id: String,
    backend: std::sync::Weak<DisplayReader>,
    output: AppScanOutput,
}

impl AppController<'_> {
    fn app_scan_roots(&self) -> AppResult<AppScanRoots> {
        if let Some((machine, machine_guid)) = &self.backend.remote {
            // Never reinterpret a local user SID as a remote HKCU.
            return Ok(AppScanRoots::new(
                Some(CanonicalRoot::Remote {
                    machine: machine.clone(),
                    machine_guid: machine_guid.clone(),
                    root: RemoteRoot::Hklm,
                }),
                None,
            ));
        }
        if self.backend.sid.is_empty() {
            return Ok(AppScanRoots::local_default()?);
        }
        Ok(AppScanRoots::new(
            Some(CanonicalRoot::Hklm),
            Some(CanonicalRoot::Hku(self.backend.sid.clone())),
        ))
    }

    fn local_index_allowed(&self) -> bool {
        self.backend.remote.is_none() && self.overlay.is_none() && self.native.is_none()
    }

    fn effective_index_db_path(&self) -> PathBuf {
        self.index_cache_path
            .clone()
            .unwrap_or_else(|| self.directory.join("registry_index.db"))
    }

    /// Startup flow: open cached SQLite `RegistryIndexDb` immediately if present, then stream a
    /// fresh background `RegistryIndexer::build_to_db_with_roots` pass and atomically swap the DB.
    pub(super) fn start_startup_index(&mut self, state: &mut UiState) -> AppResult<()> {
        if !self.local_index_allowed() {
            return self.load_installed_apps(state, true);
        }
        self.index_cancel.store(true, Ordering::Relaxed);
        self.index_cancel = Arc::new(AtomicBool::new(false));
        self.index_generation += 1;
        let generation = self.index_generation;
        self.index_in_flight = true;
        self.index_manual_in_flight = false;

        let cancel = self.index_cancel.clone();
        let backend = self.backend.clone();
        let roots = self.app_scan_roots()?;
        let db_path = self.effective_index_db_path();
        let mut swap_db = self.index_db.clone();

        if state.app_filter.apps.is_empty() {
            state.app_filter.apps_state = LoadState::Loading;
        }
        state.app_filter.begin_indexing("正在加载应用索引…");

        self.spawn(move |sender| {
            let mut had_cache = false;
            if swap_db.is_none()
                && !cancel.load(Ordering::Relaxed)
                && let Some(cached_db) = RegistryIndexDb::open_if_valid(&db_path)
                && cached_db.matches_roots(&roots).unwrap_or(false)
            {
                let db = Arc::new(cached_db);
                if let (Ok(apps), Ok(meta)) = (db.list_apps(), db.meta()) {
                    db.shrink_memory();
                    had_cache = true;
                    swap_db = Some(db.clone());
                    background::deliver(
                        &sender,
                        BackgroundEvent::IndexLoaded {
                            generation,
                            db,
                            apps,
                            meta,
                            from_cache: true,
                            silent: false,
                        },
                    );
                }
            }

            if cancel.load(Ordering::Relaxed) {
                return;
            }

            run_index_build_worker(
                &sender, generation, &backend, &roots, &db_path, swap_db, &cancel, had_cache,
            );
        })
    }

    pub(super) fn start_periodic_index_refresh(&mut self, interval: Duration) -> AppResult<()> {
        if interval.is_zero() {
            return Ok(());
        }
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        self.periodic_refresh_stop = Some(stop_tx);
        self.spawn(move |sender| {
            loop {
                match stop_rx.recv_timeout(interval) {
                    Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        background::deliver(&sender, BackgroundEvent::PeriodicIndexRefresh);
                    }
                }
            }
        })
    }

    pub(super) fn trigger_periodic_index_refresh(&mut self, state: &mut UiState) -> AppResult<()> {
        if !self.local_index_allowed() || self.index_in_flight || self.index_manual_in_flight {
            return Ok(());
        }
        self.start_index_build(state, false, true)
    }

    fn start_index_build(
        &mut self,
        state: &mut UiState,
        manual: bool,
        silent: bool,
    ) -> AppResult<()> {
        if !self.local_index_allowed() {
            state.app_filter.cancel_indexing();
            return self.load_installed_apps(state, true);
        }
        self.index_cancel.store(true, Ordering::Relaxed);
        self.index_cancel = Arc::new(AtomicBool::new(false));
        self.index_generation += 1;
        let generation = self.index_generation;
        self.index_in_flight = true;
        self.index_manual_in_flight = manual;

        let cancel = self.index_cancel.clone();
        let backend = self.backend.clone();
        let roots = self.app_scan_roots()?;
        let db_path = self.effective_index_db_path();
        let swap_db = self.index_db.clone();

        if !silent {
            if state.app_filter.apps.is_empty() {
                state.app_filter.apps_state = LoadState::Loading;
            }
            state.app_filter.begin_indexing("正在索引应用与注册表…");
        }

        self.spawn(move |sender| {
            run_index_build_worker(
                &sender, generation, &backend, &roots, &db_path, swap_db, &cancel, silent,
            );
        })
    }

    pub(super) fn handle_index_progress(
        &mut self,
        state: &mut UiState,
        generation: u64,
        progress: IndexProgress,
        silent: bool,
    ) {
        if generation != self.index_generation || silent {
            return;
        }
        state.app_filter.update_indexing(
            progress.progress,
            index_phase_label_zh(progress.phase),
            progress.scanned_keys,
            progress.indexed_apps,
        );
    }

    pub(super) fn handle_index_apps_discovered(
        &mut self,
        state: &mut UiState,
        generation: u64,
        apps: Vec<CoreAppEntry>,
        silent: bool,
    ) -> AppResult<()> {
        if generation != self.index_generation {
            return Ok(());
        }
        if silent && !state.app_filter.apps.is_empty() {
            return Ok(());
        }
        self.app_catalog_cache = Some(apps.clone());
        self.apply_app_catalog(state, apps.clone());
        if self.backend.remote.is_none() {
            let missing: Vec<CoreAppEntry> = apps
                .into_iter()
                .filter(|entry| !self.extracted_icon_ids.contains(&entry.id))
                .collect();
            if !missing.is_empty() {
                self.spawn_icon_extraction(missing)?;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn finish_index_load(
        &mut self,
        state: &mut UiState,
        generation: u64,
        db: Arc<RegistryIndexDb>,
        apps: Vec<CoreAppEntry>,
        meta: IndexMeta,
        from_cache: bool,
        _silent: bool,
    ) -> AppResult<()> {
        if generation != self.index_generation {
            return Ok(());
        }
        if !from_cache {
            self.index_in_flight = false;
            self.index_manual_in_flight = false;
        }

        self.index_db = Some(db.clone());
        self.app_catalog_cache = Some(apps.clone());
        self.apply_app_catalog(state, apps.clone());

        let freshness = if meta.skipped_reads > 0 || meta.skipped_links > 0 {
            format!(
                "部分完成：{} 次读取失败，跳过 {} 个链接",
                meta.skipped_reads, meta.skipped_links
            )
        } else if from_cache {
            format_cache_age_label(meta.created_unix_secs, now_unix_secs())
        } else {
            "刚刚更新".to_owned()
        };
        state
            .app_filter
            .finish_indexing(apps.len(), meta.scanned_keys, freshness, from_cache);

        // If a non-portable app is currently selected, immediately sync its hits from SQLite.
        if let Some(selected) = state
            .app_filter
            .selected_app_entry()
            .filter(|entry| !entry.portable)
            .map(|entry| entry.id.clone())
        {
            self.select_app(state, &selected)?;
        }

        // Kick off async icon extraction for any newly discovered apps on local Windows backend.
        if self.backend.remote.is_none() {
            let missing: Vec<CoreAppEntry> = apps
                .into_iter()
                .filter(|entry| !self.extracted_icon_ids.contains(&entry.id))
                .collect();
            if !missing.is_empty() {
                self.spawn_icon_extraction(missing)?;
            }
        }

        Ok(())
    }

    pub(super) fn fail_index_load(
        &mut self,
        state: &mut UiState,
        generation: u64,
        error: AppError,
        silent: bool,
    ) -> AppResult<()> {
        if generation != self.index_generation {
            return Ok(());
        }
        self.index_in_flight = false;
        self.index_manual_in_flight = false;
        state.app_filter.cancel_indexing();
        if !silent {
            if state.app_filter.apps.is_empty() {
                state.app_filter.apps_state = LoadState::Error(error.to_string());
            }
            if state.app_filter.hits_state == LoadState::Loading {
                state.app_filter.hits_state = LoadState::Error(error.to_string());
            }
            return Err(error);
        }
        Ok(())
    }

    fn spawn_icon_extraction(&mut self, entries: Vec<CoreAppEntry>) -> AppResult<()> {
        self.app_icon_cancel.cancel();
        self.app_icon_cancel = CancellationToken::new();
        self.app_icon_generation += 1;
        let generation = self.app_icon_generation;
        let cancel = self.app_icon_cancel.clone();
        let backend = self.backend.clone();

        self.spawn(move |sender| {
            let start_menu = crate::app_icons::StartMenuIndex::build_default();
            const ICON_BATCH_SIZE: usize = 16;
            let mut batch = Vec::with_capacity(ICON_BATCH_SIZE);
            for entry in &entries {
                if cancel.is_cancelled() {
                    break;
                }
                if let Some(bitmap) = crate::app_icons::extract_app_icon_with(
                    entry,
                    Some(backend.raw.as_ref()),
                    Some(&start_menu),
                ) {
                    batch.push((entry.id.clone(), bitmap));
                    if batch.len() >= ICON_BATCH_SIZE {
                        let icons =
                            std::mem::replace(&mut batch, Vec::with_capacity(ICON_BATCH_SIZE));
                        background::deliver(
                            &sender,
                            BackgroundEvent::AppIconsLoaded { generation, icons },
                        );
                    }
                }
            }
            if !batch.is_empty() && !cancel.is_cancelled() {
                background::deliver(
                    &sender,
                    BackgroundEvent::AppIconsLoaded {
                        generation,
                        icons: batch,
                    },
                );
            }
        })
    }

    pub(super) fn load_installed_apps(
        &mut self,
        state: &mut UiState,
        force: bool,
    ) -> AppResult<()> {
        if !force && let Some(cached) = self.app_catalog_cache.clone() {
            self.apply_app_catalog(state, cached);
            return Ok(());
        }
        if !force && self.index_in_flight {
            if state.app_filter.apps.is_empty() {
                state.app_filter.apps_state = LoadState::Loading;
            }
            return Ok(());
        }
        if self.local_index_allowed() && (self.auto_index || self.index_cache_path.is_some()) {
            return self.start_index_build(state, force, false);
        }

        self.app_catalog_cancel.cancel();
        self.app_catalog_cancel = CancellationToken::new();
        self.app_catalog_generation += 1;
        let generation = self.app_catalog_generation;
        let cancel = self.app_catalog_cancel.clone();
        let backend = self.backend.clone();
        let roots = self.app_scan_roots()?;
        state.app_filter.apps_state = LoadState::Loading;
        self.spawn(move |sender| {
            let result = AppCatalog::discover_with_roots(backend.raw.as_ref(), &roots, &cancel)
                .map_err(Into::into);
            background::deliver(
                &sender,
                BackgroundEvent::AppCatalogLoaded { generation, result },
            );
        })
    }

    pub(super) fn finish_app_icons(
        &mut self,
        state: &mut UiState,
        generation: u64,
        icons: Vec<(String, regis_d2d::ui::state::AppIconBitmap)>,
    ) {
        if generation != self.app_icon_generation {
            return;
        }
        for (app_id, bitmap) in icons {
            self.extracted_icon_ids.insert(app_id.clone());
            state.app_filter.set_app_icon(app_id, bitmap);
        }
    }

    pub(super) fn finish_app_catalog(
        &mut self,
        state: &mut UiState,
        generation: u64,
        result: AppResult<Vec<CoreAppEntry>>,
    ) -> AppResult<()> {
        if generation != self.app_catalog_generation {
            return Ok(());
        }
        match result {
            Ok(entries) => {
                self.app_catalog_cache = Some(entries.clone());
                self.apply_app_catalog(state, entries.clone());
                if state.app_filter.hits_state == LoadState::Loading
                    && let Some(selected) = state
                        .app_filter
                        .selected_app_entry()
                        .filter(|app| !app.portable)
                {
                    let id = selected.id.clone();
                    self.select_app(state, &id)?;
                }
                if self.backend.remote.is_none() {
                    let missing: Vec<CoreAppEntry> = entries
                        .into_iter()
                        .filter(|entry| !self.extracted_icon_ids.contains(&entry.id))
                        .collect();
                    if !missing.is_empty() {
                        self.spawn_icon_extraction(missing)?;
                    }
                }
                Ok(())
            }
            Err(error) => {
                state.app_filter.apps_state = LoadState::Error(error.to_string());
                Err(error)
            }
        }
    }

    fn apply_app_catalog(&mut self, state: &mut UiState, entries: Vec<CoreAppEntry>) {
        let selected_id = state
            .app_filter
            .selected_app_entry()
            .map(|entry| entry.id.clone());
        let portable: Vec<AppEntry> = state
            .app_filter
            .apps
            .iter()
            .filter(|entry| entry.portable)
            .cloned()
            .collect();
        let mut apps: Vec<AppEntry> = portable;
        apps.extend(entries.into_iter().map(to_ui_app_entry));
        state.app_filter.apps = apps;
        state.app_filter.selected_app = selected_id
            .as_deref()
            .and_then(|id| state.app_filter.apps.iter().position(|app| app.id == id));
        state.app_filter.apps_state = LoadState::Ready;
        if selected_id.is_some() && state.app_filter.selected_app.is_none() {
            self.reset_app_scan(state, LoadState::Idle);
        }
    }

    pub(super) fn reset_app_scan(&mut self, state: &mut UiState, status: LoadState) {
        self.app_scan_cancel.cancel();
        self.app_scan_cancel = CancellationToken::new();
        self.app_scan_generation += 1;
        self.app_scan_target = None;
        self.app_ready_scan = None;
        state.app_filter.hits.clear();
        state.app_filter.selected_hit = None;
        state.app_filter.results_scroll = 0.0;
        state.app_filter.hits_state = status;
    }

    pub(super) fn select_app(&mut self, state: &mut UiState, app_id: &str) -> AppResult<()> {
        // Invalidate before *any* fallible lookup, including app_by_id and scan roots.
        self.reset_app_scan(state, LoadState::Loading);
        state.app_filter.selected_app = state
            .app_filter
            .apps
            .iter()
            .position(|app| app.id == app_id);
        let result = self.load_selected_app(state, app_id);
        if let Err(error) = &result {
            self.app_scan_target = None;
            state.app_filter.hits_state = LoadState::Error(error.to_string());
        }
        result
    }

    fn load_selected_app(&mut self, state: &mut UiState, app_id: &str) -> AppResult<()> {
        let unknown = || AppError::Operation(format!("Unknown application: {app_id}"));
        let entry = state.app_filter.selected_app_entry().ok_or_else(unknown)?;
        if entry.portable {
            let name = entry.name.clone();
            state.app_filter.include_inferred = true;
            let target = AppFilterTarget::keyword(name);
            return self.start_app_scan(target, app_id.to_owned());
        }

        if self.local_index_allowed()
            && let Some(db) = self.index_db.clone()
        {
            let core = self
                .app_catalog_cache
                .as_ref()
                .and_then(|apps| apps.iter().find(|core| core.id == app_id))
                .cloned()
                .ok_or_else(unknown)?;
            self.app_scan_target = Some((app_id.to_owned(), AppFilterTarget::installed(core)));
            let generation = self.app_scan_generation;
            let app_id = app_id.to_owned();
            let backend = self.backend.clone();
            let cancel = self.app_scan_cancel.clone();
            // Neither SQLite waits nor registry reads belong on the UI thread.
            return self.spawn(move |sender| {
                let result = (|| -> AppResult<AppScanOutput> {
                    cancel.check()?;
                    let items = db.footprints_for_app(&app_id)?;
                    let mut hits = Vec::with_capacity(items.len());
                    for item in &items {
                        cancel.check()?;
                        hits.push(to_ui_hit(&backend, item)?);
                    }
                    Ok(AppScanOutput { items, hits })
                })();
                background::deliver(
                    &sender,
                    BackgroundEvent::AppScanDone {
                        generation,
                        app_id,
                        result,
                    },
                );
            });
        }
        let core = self
            .app_catalog_cache
            .as_ref()
            .and_then(|apps| apps.iter().find(|app| app.id == app_id))
            .ok_or_else(unknown)?;
        self.start_app_scan(AppFilterTarget::installed(core.clone()), app_id.to_owned())
    }

    pub(super) fn scan_portable_app(
        &mut self,
        state: &mut UiState,
        keyword: &str,
    ) -> AppResult<()> {
        let keyword = keyword.trim();
        if keyword.is_empty() {
            return Err(AppError::Operation("Enter a keyword to scan".into()));
        }
        let app_id = format!("portable:{}", keyword.to_ascii_lowercase());
        let index = if let Some(existing) = state
            .app_filter
            .apps
            .iter()
            .position(|app| app.id == app_id)
        {
            existing
        } else {
            state.app_filter.apps.insert(
                0,
                AppEntry {
                    id: app_id.clone(),
                    name: keyword.to_owned(),
                    publisher: "绿色软件关键词扫描".into(),
                    version: String::new(),
                    install_path: String::new(),
                    arch: AppArch::Portable,
                    hit_count: 0,
                    portable: true,
                },
            );
            0
        };
        state.app_filter.selected_app = Some(index);
        self.select_app(state, &app_id)
    }

    pub(super) fn refresh_app_filter(&mut self, state: &mut UiState) -> AppResult<()> {
        if let Some(selected) = state.app_filter.selected_app_entry() {
            if selected.portable {
                let id = selected.id.clone();
                return self.select_app(state, &id);
            }
            self.reset_app_scan(state, LoadState::Loading);
        }
        let result = self.start_index_build(state, true, false);
        if let Err(error) = &result {
            state.app_filter.hits_state = LoadState::Error(error.to_string());
        }
        result
    }

    fn start_app_scan(&mut self, target: AppFilterTarget, app_id: String) -> AppResult<()> {
        let generation = self.app_scan_generation;
        let cancel = self.app_scan_cancel.clone();
        let backend = self.backend.clone();
        let roots = self.app_scan_roots()?;
        self.app_scan_target = Some((app_id.clone(), target.clone()));
        self.spawn(move |sender| {
            let started = Instant::now();
            let last_sent_ms = std::sync::atomic::AtomicU64::new(0);
            let result = (|| -> AppResult<AppScanOutput> {
                let shield = Shield::new();
                let items = AppFootprintCollector::collect_with_roots(
                    backend.raw.as_ref(),
                    &roots,
                    &shield,
                    &target,
                    &cancel,
                    |progress| {
                        let elapsed = started.elapsed().as_millis() as u64;
                        let prev = last_sent_ms.load(Ordering::Relaxed);
                        if elapsed.saturating_sub(prev) >= 100
                            && last_sent_ms
                                .compare_exchange(
                                    prev,
                                    elapsed,
                                    Ordering::AcqRel,
                                    Ordering::Relaxed,
                                )
                                .is_ok()
                        {
                            background::deliver(
                                &sender,
                                BackgroundEvent::AppScanProgress {
                                    generation,
                                    progress,
                                },
                            );
                        }
                    },
                )?;
                let mut hits = Vec::with_capacity(items.len());
                for item in &items {
                    hits.push(to_ui_hit(&backend, item)?);
                }
                Ok(AppScanOutput { items, hits })
            })();
            background::deliver(
                &sender,
                BackgroundEvent::AppScanDone {
                    generation,
                    app_id,
                    result,
                },
            );
        })
    }

    pub(super) fn handle_app_scan_progress(
        &mut self,
        _state: &mut UiState,
        generation: u64,
        _progress: AppScanProgress,
    ) {
        let _ = generation == self.app_scan_generation;
    }

    pub(super) fn finish_app_scan(
        &mut self,
        state: &mut UiState,
        generation: u64,
        app_id: String,
        result: AppResult<AppScanOutput>,
    ) -> AppResult<()> {
        if generation != self.app_scan_generation
            || self
                .app_scan_target
                .as_ref()
                .is_none_or(|(id, _)| id != &app_id)
            || state
                .app_filter
                .selected_app_entry()
                .is_none_or(|app| app.id != app_id)
        {
            return Ok(());
        }
        match result {
            Ok(output) => {
                let count = output.hits.len();
                state.app_filter.hits = output.hits.clone();
                if let Some(app) = state
                    .app_filter
                    .apps
                    .iter_mut()
                    .find(|app| app.id == app_id)
                {
                    app.hit_count = count;
                }
                self.app_ready_scan = Some(ReadyAppScan {
                    generation,
                    app_id,
                    backend: Arc::downgrade(&self.backend),
                    output,
                });
                state.app_filter.hits_state = LoadState::Ready;
                Ok(())
            }
            Err(error) => {
                self.app_ready_scan = None;
                state.app_filter.hits_state = LoadState::Error(error.to_string());
                Err(error)
            }
        }
    }

    pub(super) fn app_export_is_current(
        &self,
        state: &UiState,
        app_id: &str,
        generation: u64,
    ) -> bool {
        state.app_filter.hits_state == LoadState::Ready
            && generation == self.app_scan_generation
            && state
                .app_filter
                .selected_app_entry()
                .is_some_and(|app| app.id == app_id)
            && self.app_ready_scan.as_ref().is_some_and(|scan| {
                scan.generation == generation
                    && scan.app_id == app_id
                    && scan.backend.ptr_eq(&Arc::downgrade(&self.backend))
                    && scan.output.items.len() == scan.output.hits.len()
                    && scan.output.hits == state.app_filter.hits
            })
    }

    pub(super) fn export_app_reg(&mut self, state: &mut UiState, app_id: &str) -> AppResult<()> {
        let generation = self.app_scan_generation;
        let Some(scan) = self
            .app_ready_scan
            .as_ref()
            .filter(|_| self.app_export_is_current(state, app_id, generation))
        else {
            return Err(AppError::Operation(
                "请重新选择应用，待扫描完成后再导出".into(),
            ));
        };
        // Snapshot exactly the rows that pass the same category, confidence and
        // keyword predicates used by the result list at the time of the click.
        let items: Vec<_> = state
            .app_filter
            .visible_hits()
            .into_iter()
            .map(|index| scan.output.items[index].clone())
            .collect();
        if items.is_empty() {
            return Err(AppError::Operation("当前筛选条件下没有可导出的结果".into()));
        }
        let app_name = state
            .app_filter
            .selected_app_entry()
            .map_or(app_id, |app| app.name.as_str());
        let suggested_name = format!("regis-app-{}.reg", sanitize_filename(app_name));
        let backend = self.backend.clone();
        let app_id = app_id.to_owned();
        self.spawn(move |sender| {
            let result = build_app_reg_export(&backend, &items);
            background::deliver(
                &sender,
                BackgroundEvent::AppExport {
                    generation,
                    app_id,
                    suggested_name,
                    result,
                },
            );
        })
    }
}

#[allow(clippy::too_many_arguments)]
fn run_index_build_worker(
    sender: &EventSender,
    generation: u64,
    backend: &Arc<DisplayReader>,
    roots: &AppScanRoots,
    db_path: &std::path::Path,
    swap_db: Option<Arc<RegistryIndexDb>>,
    cancel: &AtomicBool,
    silent: bool,
) {
    let shield = Shield::new();
    let started = Instant::now();
    let mut last_sent_ms: u64 = 0;
    let mut last_phase: Option<IndexPhase> = None;

    let result = RegistryIndexer::build_to_db_with_roots_and_apps(
        backend.raw.as_ref(),
        roots,
        &shield,
        db_path,
        swap_db.as_deref(),
        cancel,
        |apps| {
            if !cancel.load(Ordering::Relaxed) {
                background::deliver(
                    sender,
                    BackgroundEvent::IndexAppsDiscovered {
                        generation,
                        apps,
                        silent,
                    },
                );
            }
        },
        |progress| {
            if silent {
                return;
            }
            let elapsed = started.elapsed().as_millis() as u64;
            let phase_changed = last_phase != Some(progress.phase);
            if phase_changed || elapsed.saturating_sub(last_sent_ms) >= 80 {
                last_sent_ms = elapsed;
                last_phase = Some(progress.phase);
                background::deliver(
                    sender,
                    BackgroundEvent::IndexProgress {
                        generation,
                        progress,
                        silent,
                    },
                );
            }
        },
    );

    match result {
        Ok(meta) => {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let db = match swap_db {
                Some(existing) if existing.path() == db_path => existing,
                _ => match RegistryIndexDb::open(db_path) {
                    Ok(opened) => Arc::new(opened),
                    Err(error) => {
                        background::deliver(
                            sender,
                            BackgroundEvent::IndexFailed {
                                generation,
                                error: error.into(),
                                silent,
                            },
                        );
                        return;
                    }
                },
            };
            let apps = match db.list_apps() {
                Ok(apps) => apps,
                Err(error) => {
                    background::deliver(
                        sender,
                        BackgroundEvent::IndexFailed {
                            generation,
                            error: error.into(),
                            silent,
                        },
                    );
                    return;
                }
            };
            db.shrink_memory();
            background::deliver(
                sender,
                BackgroundEvent::IndexLoaded {
                    generation,
                    db,
                    apps,
                    meta,
                    from_cache: false,
                    silent,
                },
            );
        }
        Err(_) if cancel.load(Ordering::Relaxed) => {}
        Err(RegError::Io(ref err)) if err.kind() == std::io::ErrorKind::Interrupted => {}
        Err(error) => {
            background::deliver(
                sender,
                BackgroundEvent::IndexFailed {
                    generation,
                    error: error.into(),
                    silent,
                },
            );
        }
    }
}

fn index_phase_label_zh(phase: IndexPhase) -> &'static str {
    match phase {
        IndexPhase::DiscoveringApps => "正在扫描已安装应用…",
        IndexPhase::PreparingMatchers => "正在准备应用匹配规则…",
        IndexPhase::ScanningRegistry => "正在索引应用与注册表…",
        IndexPhase::BuildingIndex => "正在构建索引…",
        IndexPhase::Completed => "索引完成",
    }
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn format_cache_age_label(created_unix_secs: u64, now_unix_secs: u64) -> String {
    let diff = now_unix_secs.saturating_sub(created_unix_secs);
    if diff < 60 {
        "已缓存 · 刚刚更新".to_owned()
    } else if diff < 3600 {
        format!("已缓存 · {}分钟前更新", diff / 60)
    } else if diff < 86_400 {
        format!("已缓存 · {}小时前更新", diff / 3600)
    } else {
        format!("已缓存 · {}天前更新", diff / 86_400)
    }
}

fn build_app_reg_export(backend: &DisplayReader, items: &[AppFootprintItem]) -> AppResult<String> {
    if items.iter().any(|item| item.path.view != backend.view) {
        return Err(AppError::Operation("当前 .reg 文件不能保留多个注册表视图。请切换到命中项所属视图并缩小筛选范围，或使用原始快照。".into()));
    }
    let mut operations = Vec::new();
    let mut explicit_keys = BTreeSet::new();
    let mut populated_keys = BTreeSet::new();
    let mut seen_values = BTreeSet::new();
    for item in items {
        let display_path = backend.display(&item.path)?;
        let raw_path = parse_escaped_utf16(display_path.subkey())?;
        let path_text = String::from_utf16(&raw_path).map_err(|_| {
            AppError::Operation("键路径包含 .reg 无法表示的 UTF-16 码元，请使用原始快照。".into())
        })?;
        if path_text.contains(['\r', '\n', '\0']) {
            return Err(AppError::Operation(
                "键路径无法无损导出为 .reg，请使用原始快照。".into(),
            ));
        }
        let display_path = RegPath::new(display_path.hive(), path_text)?;
        // A key-level hit represents only that key. Enumerating every value
        // here would also include hidden and unrelated entries.
        let Some(name) = &item.value_name else {
            explicit_keys.insert(display_path);
            continue;
        };
        let raw_name = parse_escaped_utf16(name)?;
        let dedup_key = (item.path.clone(), raw_name.clone());
        if seen_values.insert(dedup_key) {
            let value = backend.raw.read_value(&item.path, &raw_name)?;
            let literal = String::from_utf16(&value.name).map_err(|_| {
                AppError::Operation(
                    "值名称包含 .reg 无法表示的 UTF-16 码元，请使用原始快照。".into(),
                )
            })?;
            if literal.contains(['\r', '\n', '\0']) {
                return Err(AppError::Operation(
                    "值名称无法无损导出为 .reg，请使用原始快照。".into(),
                ));
            }
            populated_keys.insert(display_path.clone());
            operations.push(RegOperation::SetValue {
                path: display_path,
                value: RegValue::new(literal, value.data),
            });
        }
    }
    // The .reg serializer already writes a key header for each SetValue.
    for path in explicit_keys.difference(&populated_keys) {
        operations.push(RegOperation::CreateKey { path: path.clone() });
    }
    Ok(export_reg_v5(&RegDocument { operations })?)
}

fn to_ui_app_entry(entry: CoreAppEntry) -> AppEntry {
    AppEntry {
        id: entry.id,
        name: entry.display_name,
        publisher: entry.publisher.unwrap_or_default(),
        version: entry.version.unwrap_or_default(),
        install_path: entry.install_location.unwrap_or_default(),
        arch: match entry.reg_view {
            RegView::Bits64 => AppArch::X64,
            RegView::Bits32 => AppArch::X86,
        },
        hit_count: entry.footprint_count,
        portable: false,
    }
}

fn to_ui_hit(backend: &DisplayReader, item: &AppFootprintItem) -> AppResult<AppRegistryHit> {
    let display_path = backend.display(&item.path)?.to_string();
    let reg_type = match &item.value_name {
        Some(name) => {
            let raw_name = parse_escaped_utf16(name)?;
            match backend.raw.read_value(&item.path, &raw_name) {
                Ok(value) => Some(value.data.reg_type()),
                Err(RegError::NotFound(_) | RegError::AccessDenied(_)) => None,
                Err(error) => return Err(error.into()),
            }
        }
        None => None,
    };
    let preview = item
        .value_preview
        .clone()
        .unwrap_or_else(|| item.match_reason.clone());
    Ok(AppRegistryHit {
        path: display_path,
        value_name: item.value_name.clone(),
        preview,
        reg_type,
        category: match item.category {
            AppFootprintCategory::SoftwareConfig => AppCategory::Config,
            AppFootprintCategory::UninstallAndAppPaths => AppCategory::InstallUninstall,
            AppFootprintCategory::StartupAndServices => AppCategory::StartupService,
            AppFootprintCategory::AssociationsAndShell => AppCategory::FileAssoc,
            AppFootprintCategory::SystemTraces => AppCategory::SystemCache,
        },
        confidence: match item.confidence {
            MatchConfidence::Exact => AppConfidence::Exact,
            MatchConfidence::Heuristic => AppConfidence::Inferred,
        },
        tier: item.risk_tier,
        view_32: item.path.view == RegView::Bits32,
    })
}

fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('_');
    if trimmed.is_empty() {
        "export".into()
    } else {
        trimmed.to_owned()
    }
}

#[cfg(test)]
#[path = "app_filter_export_tests.rs"]
mod export_tests;
