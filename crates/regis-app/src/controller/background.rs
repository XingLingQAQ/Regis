use super::*;
use regis_backend::{
    BloatAnalyzer, DeadReferenceLinter, ParallelSearcher,
    search::{DataPattern, SearchQuery, SearchTarget},
};
use regis_core::{
    backend::{SearchPattern, SearchScope as BackendScope},
    tx::CapturedState,
};

#[derive(Default)]
struct SearchBuffer {
    batch: Vec<(SearchResult, bool)>,
    kept: usize,
    bytes: usize,
    skipped: usize,
    omitted: usize,
}

impl SearchBuffer {
    fn push(&mut self, mut row: (SearchResult, bool)) -> Option<Vec<(SearchResult, bool)>> {
        let result = &mut row.0;
        if result.preview.len() > 4096 {
            let mut limit = 4096;
            while !result.preview.is_char_boundary(limit) {
                limit -= 1;
            }
            result.preview.truncate(limit);
            result.preview.push('…');
            result.preview.shrink_to_fit();
        }
        let bytes = result.preview.len() + result.path.len() + result.name.len();
        if self.kept >= 8192 || self.bytes.saturating_add(bytes) > 16 * 1024 * 1024 {
            self.omitted = self.omitted.saturating_add(1);
            return None;
        }
        self.bytes += bytes;
        self.kept += 1;
        self.batch.push(row);
        (self.batch.len() >= 64).then(|| std::mem::take(&mut self.batch))
    }
}

#[cfg(test)]
mod search_limits {
    use super::*;

    fn row(preview: String) -> (SearchResult, bool) {
        (
            SearchResult {
                path: r"HKCU\Software".into(),
                name: "Value".into(),
                preview,
                reg_type: RegType::Sz,
            },
            false,
        )
    }

    #[test]
    fn batches_and_bounds_search_results_without_splitting_unicode() {
        let mut buffer = SearchBuffer::default();
        assert!(buffer.push(row("界".repeat(3000))).is_none());
        assert!(buffer.batch[0].0.preview.ends_with('…'));
        assert!(buffer.batch[0].0.preview.len() <= 4099);
        let mut batches = 0;
        for _ in 1..8200 {
            if let Some(batch) = buffer.push(row("1".into())) {
                assert_eq!(batch.len(), 64);
                batches += 1;
            }
        }
        assert_eq!(batches, 128);
        assert!(buffer.batch.is_empty());
        assert_eq!(buffer.omitted, 8);
        let mut bytes = SearchBuffer::default();
        for _ in 0..5000 {
            bytes.push(row("0".repeat(4096)));
        }
        assert!(bytes.bytes <= 16 * 1024 * 1024);
        assert!(bytes.omitted > 0);
    }
}

pub(super) struct SavedSnapshot {
    reader: std::sync::Weak<dyn regis_backend::RegistryReader>,
    data: Arc<CapturedState>,
    bytes: u64,
}

/// The preview text is the authority for both copying and saving.
pub(super) struct ExportPlan {
    generation: u64,
    reader: std::sync::Weak<dyn regis_backend::RegistryReader>,
    view: regis_core::RegView,
    path: String,
    format: ExportFormat,
    requires_panel: bool,
    text: String,
}
impl ExportPlan {
    fn is_current(&self, app: &AppController<'_>, state: &UiState) -> bool {
        self.generation == app.export_generation
            && self.view == app.backend.view
            && self.reader.ptr_eq(&Arc::downgrade(&app.backend.raw))
            && (!self.requires_panel || state.active_modal == Some(ActiveModal::Export))
            && self.path == state.export_path
            && self.format == state.export_format
    }

    fn save(&self) -> HostAction {
        let extension = match self.format {
            ExportFormat::Reg => "reg",
            ExportFormat::Cmd => "cmd",
            ExportFormat::PowerShell => "ps1",
        };
        HostAction::Save {
            suggested_name: format!("regis-export.{extension}"),
            contents: if self.format == ExportFormat::Reg {
                reg_file_bytes(&self.text)
            } else {
                self.text.as_bytes().to_vec()
            },
        }
    }
}

pub(super) struct DiagnosticJobSlot {
    pub(super) generation: u64,
    pub(super) cancel: CancellationToken,
}

impl DiagnosticJobSlot {
    pub(super) fn new() -> Self {
        Self {
            generation: 0,
            cancel: CancellationToken::new(),
        }
    }

    pub(super) fn begin(&mut self) -> (u64, CancellationToken) {
        self.cancel.cancel();
        self.cancel = CancellationToken::new();
        self.generation += 1;
        (self.generation, self.cancel.clone())
    }

    pub(super) fn cancel(&mut self) {
        self.cancel.cancel();
        self.generation += 1;
    }
}

pub(super) enum BackgroundEvent {
    Navigation {
        generation: u64,
        tab: u64,
        path: RegPath,
        backend: Arc<DisplayReader>,
        same_path: bool,
        result: AppResult<navigation::LoadedNavigation>,
    },
    Tree {
        request: u64,
        path: RegPath,
        backend: Arc<DisplayReader>,
        result: AppResult<Vec<regis_core::model::KeyNode>>,
        silent: bool,
    },
    SearchBatch(u64, Vec<(SearchResult, bool)>),
    SearchDone(u64, AppResult<(usize, usize)>),
    ToolProgress(DiagnosticKind, u64, u64, String),
    Tools {
        kind: DiagnosticKind,
        generation: u64,
        skipped_count: usize,
        result: AppResult<Vec<ToolResult>>,
    },
    SnapshotDiff(u64, AppResult<Vec<PreviewChange>>),
    Snapshot(
        u64,
        u64,
        Arc<dyn regis_backend::RegistryReader>,
        AppResult<CapturedState>,
    ),
    Export {
        plan: ExportPlan,
        save: bool,
        result: AppResult<String>,
    },
    AppCatalogLoaded {
        generation: u64,
        result: AppResult<Vec<regis_core::AppEntry>>,
    },
    AppIconsLoaded {
        generation: u64,
        icons: Vec<(String, regis_d2d::ui::state::AppIconBitmap)>,
    },
    IndexProgress {
        generation: u64,
        progress: regis_backend::IndexProgress,
        silent: bool,
    },
    IndexAppsDiscovered {
        generation: u64,
        apps: Vec<regis_core::AppEntry>,
        silent: bool,
    },
    IndexLoaded {
        generation: u64,
        db: Arc<regis_backend::RegistryIndexDb>,
        apps: Vec<regis_core::AppEntry>,
        meta: regis_backend::IndexMeta,
        from_cache: bool,
        silent: bool,
    },
    IndexFailed {
        generation: u64,
        error: AppError,
        silent: bool,
    },
    PeriodicIndexRefresh,
    AppScanProgress {
        generation: u64,
        progress: regis_core::AppScanProgress,
    },
    AppScanDone {
        generation: u64,
        app_id: String,
        result: AppResult<app_filter::AppScanOutput>,
    },
    AppExport {
        generation: u64,
        app_id: String,
        suggested_name: String,
        result: AppResult<String>,
    },
    Mcp(AppResult<serde_json::Value>),
    Sid(String, AppResult<String>, u64),
    #[cfg(windows)]
    Watch(regis_backend::watcher::WatchEvent, u64, bool),
}
#[derive(Clone)]
pub(super) struct EventSender {
    pub tx: mpsc::Sender<BackgroundEvent>,
    pub wake: Wake,
}
pub(super) fn deliver(sender: &EventSender, event: BackgroundEvent) {
    if sender.tx.send(event).is_err() {
        return;
    }
    if let Err(error) = sender.wake.wake() {
        eprintln!("Window wake: {error}");
    }
}
pub(super) fn snapshot_change(before: &CapturedState, op: &WriteOperation) -> PreviewChange {
    let path = op.paths()[0];
    let name = match op {
        WriteOperation::SetValue { value, .. } => Some(&value.name),
        WriteOperation::DeleteValue { name, .. } => Some(name),
        _ => None,
    };
    let old = before.keys.iter().find(|key| &key.path == path);
    let previous = match name {
        Some(name) => old
            .and_then(|key| {
                key.values.iter().find(|value| {
                    regis_core::path::canonical_fold(&value.name)
                        == regis_core::path::canonical_fold(name)
                })
            })
            .map(|value| format!("{:?}", value.data)),
        None => old.map(|key| format!("{key:?}")),
    };
    PreviewChange {
        target: Some(result_navigation::operation_target(op)),
        path: path.to_string(),
        name: name.map_or_else(
            || "(键)".into(),
            |name| regis_core::path::escape_utf16(name),
        ),
        before: previous,
        after: match op {
            WriteOperation::DeleteValue { .. } | WriteOperation::DeleteKey { .. } => None,
            WriteOperation::SetValue { value, .. } => Some(format!("{:?}", value.data)),
            _ => Some(format!("{op:?}")),
        },
        tier: Shield::new().assess_all(op.paths()).tier,
    }
}

struct ToolProgress<'a> {
    sender: &'a EventSender,
    kind: DiagnosticKind,
    generation: u64,
    state: std::sync::Mutex<(u64, std::time::Instant, String)>,
}

impl<'a> ToolProgress<'a> {
    fn new(sender: &'a EventSender, kind: DiagnosticKind, generation: u64) -> Self {
        Self {
            sender,
            kind,
            generation,
            state: std::sync::Mutex::new((0, std::time::Instant::now(), String::new())),
        }
    }

    fn advance(&self) {
        self.advance_path(None);
    }

    fn advance_path(&self, path: Option<&regis_core::CanonicalPath>) {
        let mut state = self.state.lock().expect("tool progress lock");
        state.0 += 1;
        if let Some(path) = path {
            state.2 = path.to_string();
        }
        if state.1.elapsed() >= std::time::Duration::from_millis(100) {
            deliver(
                self.sender,
                BackgroundEvent::ToolProgress(self.kind, self.generation, state.0, state.2.clone()),
            );
            state.1 = std::time::Instant::now();
        }
    }

    fn finish(&self) {
        let state = self.state.lock().expect("tool progress lock");
        deliver(
            self.sender,
            BackgroundEvent::ToolProgress(self.kind, self.generation, state.0, state.2.clone()),
        );
    }
}

impl AppController<'_> {
    pub(super) fn spawn(
        &mut self,
        job: impl FnOnce(EventSender) + Send + 'static,
    ) -> AppResult<()> {
        let sender = self.sender.clone();
        self.workers.push(
            std::thread::Builder::new()
                .name("regis-background".into())
                .spawn(move || job(sender))?,
        );
        Ok(())
    }
    // Only navigation and tree reads may use this bounded, non-owning shutdown path.
    pub(super) fn spawn_read(
        &mut self,
        job: impl FnOnce(EventSender, CancellationToken) + Send + 'static,
    ) -> AppResult<()> {
        self.read_workers.retain(|worker| !worker.is_finished());
        if self.read_cancel.is_cancelled() || self.read_workers.len() >= 16 {
            return Err(AppError::Operation(
                "后台读取繁忙或窗口已关闭，请稍后再试".into(),
            ));
        }
        let sender = self.sender.clone();
        let cancel = self.read_cancel.clone();
        let worker = std::thread::Builder::new()
            .name("regis-navigation".into())
            .spawn(move || {
                if !cancel.is_cancelled() {
                    job(sender, cancel);
                }
            })?;
        self.read_workers.push(worker);
        Ok(())
    }

    pub(super) fn start_search(
        &mut self,
        state: &mut UiState,
        request: SearchRequest,
    ) -> AppResult<()> {
        let filters = state.search_filters.clone();
        let pattern = if request.regex {
            SearchPattern::Regex {
                expression: request.query.clone(),
                case_sensitive: filters.case_sensitive,
            }
        } else {
            SearchPattern::Literal {
                text: request.query.clone(),
                case_sensitive: filters.case_sensitive,
            }
        };
        pattern.compile()?;
        self.search_cancel.cancel();
        self.search_cancel = CancellationToken::new();
        self.search_generation += 1;
        let generation = self.search_generation;
        let cancel = self.search_cancel.clone();
        let backend = self.backend_for(&RegPath::parse(state.path())?)?;
        let current = backend.resolve(&RegPath::parse(state.path())?)?;
        let roots = match filters.range {
            SearchRange::CurrentKey => vec![current],
            SearchRange::Hive => vec![regis_core::CanonicalPath {
                subkey: vec![],
                ..current
            }],
            SearchRange::All => backend.diagnostic_roots(&RegPath::parse(state.path())?, true)?,
        };
        let scope = match request.scope {
            SearchScope::All => BackendScope::All,
            SearchScope::Keys => BackendScope::Keys,
            SearchScope::Names => BackendScope::ValueNames,
            SearchScope::Data => BackendScope::ValueData,
        };
        self.spawn(move |sender| {
            let query = SearchQuery {
                roots,
                pattern: DataPattern::Text(pattern),
                scope,
                types: filters.reg_type.into_iter().collect(),
            };
            // Cap the entire retained result set, not just a single message.
            // This also bounds the number of queued batches when the window is busy.
            let buffer = std::sync::Mutex::new(SearchBuffer::default());
            let result = ParallelSearcher::new(backend.raw.as_ref()).search_interactive(
                &query,
                &cancel,
                |hit| {
                    let enabled = match &hit.target {
                        SearchTarget::Key => filters.keys,
                        SearchTarget::ValueName(_) => filters.names,
                        SearchTarget::ValueData { .. } => filters.data,
                    };
                    if !enabled {
                        return;
                    }
                    let row: AppResult<Option<(SearchResult, bool)>> = (|| {
                        if let Some(days) = filters.modified_within_days {
                            let now = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map_err(std::io::Error::other)?;
                            let earliest = (now.as_secs() + 11_644_473_600)
                                .saturating_sub(u64::from(days) * 86400)
                                * 10_000_000;
                            if backend.raw.get_key_meta(&hit.path)?.last_write_filetime < earliest {
                                return Ok(None);
                            }
                        }
                        let is_key = matches!(hit.target, SearchTarget::Key);
                        let (name, reg_type) = match hit.target {
                            SearchTarget::Key => (String::new(), RegType::None),
                            SearchTarget::ValueData { name, reg_type } => {
                                (regis_core::path::escape_utf16(&name), reg_type)
                            }
                            SearchTarget::ValueName(name) => {
                                let value = backend.raw.read_value(&hit.path, &name)?;
                                (regis_core::path::escape_utf16(&name), value.data.reg_type())
                            }
                        };
                        Ok(Some((
                            SearchResult {
                                path: backend.display(&hit.path)?.to_string(),
                                name,
                                reg_type,
                                preview: hit.preview,
                            },
                            is_key,
                        )))
                    })();
                    let mut buffer = buffer.lock().unwrap_or_else(|e| e.into_inner());
                    match row {
                        Ok(Some(row)) => {
                            if let Some(batch) = buffer.push(row) {
                                deliver(&sender, BackgroundEvent::SearchBatch(generation, batch));
                            }
                        }
                        Ok(None) => {}
                        Err(_) => buffer.skipped = buffer.skipped.saturating_add(1),
                    }
                },
            );
            let buffer = buffer.into_inner().unwrap_or_else(|e| e.into_inner());
            if !buffer.batch.is_empty() && !cancel.is_cancelled() {
                deliver(
                    &sender,
                    BackgroundEvent::SearchBatch(generation, buffer.batch),
                );
            }
            let result = result
                .map(|(_, skipped)| (skipped.saturating_add(buffer.skipped), buffer.omitted))
                .map_err(Into::into);
            deliver(&sender, BackgroundEvent::SearchDone(generation, result));
        })?;
        self.active_search = Some((request.clone(), state.search_filters.clone()));
        state.search = request;
        state.search_results.clear();
        state.search_key_results.clear();
        state.search_scanned = None;
        state.search_state = LoadState::Loading;
        Ok(())
    }
    fn diagnostic_job_mut(&mut self, kind: DiagnosticKind) -> &mut DiagnosticJobSlot {
        match kind {
            DiagnosticKind::Linter => &mut self.linter_job,
            DiagnosticKind::Bloat => &mut self.bloat_job,
            DiagnosticKind::Snapshot | DiagnosticKind::SnapshotDiff => &mut self.snapshot_job,
        }
    }

    fn diagnostic_generation(&self, kind: DiagnosticKind) -> u64 {
        match kind {
            DiagnosticKind::Linter => self.linter_job.generation,
            DiagnosticKind::Bloat => self.bloat_job.generation,
            DiagnosticKind::Snapshot | DiagnosticKind::SnapshotDiff => self.snapshot_job.generation,
        }
    }

    fn begin_tool(
        &mut self,
        state: &mut UiState,
        kind: DiagnosticKind,
    ) -> (u64, CancellationToken) {
        let (generation, cancel) = self.diagnostic_job_mut(kind).begin();
        state.diagnostic_slot_mut(kind).start(kind);
        (generation, cancel)
    }

    pub(super) fn cancel_tool(&mut self, state: &mut UiState, kind: DiagnosticKind) {
        self.diagnostic_job_mut(kind).cancel();
        state.diagnostic_slot_mut(kind).cancel();
        if matches!(
            kind,
            DiagnosticKind::Snapshot | DiagnosticKind::SnapshotDiff
        ) {
            state.snapshot_diff_state = LoadState::Idle;
        }
    }

    pub(super) fn cancel_all_tools(&mut self, state: &mut UiState) {
        self.export_generation = self.export_generation.wrapping_add(1);
        self.export_plan = None;
        state.export_preview.clear();
        for kind in [
            DiagnosticKind::Linter,
            DiagnosticKind::Bloat,
            DiagnosticKind::Snapshot,
        ] {
            if state.diagnostic_slot(kind).is_busy() {
                self.cancel_tool(state, kind);
            } else {
                self.diagnostic_job_mut(kind).cancel();
            }
        }
    }

    pub(super) fn start_diagnostic(
        &mut self,
        state: &mut UiState,
        bloat: bool,
        target_path: Option<&str>,
    ) -> AppResult<()> {
        let kind = if bloat {
            DiagnosticKind::Bloat
        } else {
            DiagnosticKind::Linter
        };
        let (backend, roots) = match target_path {
            Some(path) => {
                let target = RegPath::parse(path)?;
                let backend = self.backend_for(&target)?;
                let root = backend.resolve(&target)?;
                state.diagnostic_global = false;
                state.open_modal(kind.modal());
                (backend, vec![root])
            }
            None => {
                let current = RegPath::parse(state.path())?;
                let backend = self.backend_for(&current)?;
                let roots = backend.diagnostic_roots(&current, state.diagnostic_global)?;
                (backend, roots)
            }
        };
        let (generation, cancel) = self.begin_tool(state, kind);
        state.diagnostic_slot_mut(kind).path = roots
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(" · ");
        self.spawn(move |sender| {
            let progress = ToolProgress::new(&sender, kind, generation);
            let result: AppResult<(usize, Vec<ToolResult>)> = (|| {
                if bloat {
                    let report = BloatAnalyzer::new(backend.raw.as_ref())
                        .analyze_roots_with_report(&roots, &cancel, &|path| {
                            progress.advance_path(Some(path))
                        })?;
                    let skipped = report.skipped_count;
                    let entries = report
                        .entries
                        .into_iter()
                        .map(|entry| ToolResult {
                            target: Some(ResultTarget::key(&entry.path)),
                            path: entry.path.to_string(),
                            title: format!("{} bytes", entry.subtree_bytes),
                            detail: format!(
                                "{} values / {} keys",
                                entry.value_count, entry.subkey_count
                            ),
                            bytes: entry.subtree_bytes as usize,
                        })
                        .collect();
                    Ok((skipped, entries))
                } else {
                    let report = DeadReferenceLinter::new(backend.raw.as_ref())
                        .scan_roots_with_report(&roots, &cancel, &|path| {
                            progress.advance_path(Some(path))
                        })?;
                    let skipped = report.skipped_count;
                    let issues = report
                        .issues
                        .into_iter()
                        .map(|issue| ToolResult {
                            target: Some(ResultTarget {
                                path: issue.path.clone(),
                                value_name: Some(issue.value_name),
                            }),
                            path: issue.path.to_string(),
                            title: format!("{:?}", issue.status),
                            detail: issue.reason,
                            bytes: 0,
                        })
                        .collect();
                    Ok((skipped, issues))
                }
            })();
            progress.finish();
            let (skipped_count, result) = match result {
                Ok((skipped_count, items)) => (skipped_count, Ok(items)),
                Err(error) => (0, Err(error)),
            };
            deliver(
                &sender,
                BackgroundEvent::Tools {
                    kind,
                    generation,
                    skipped_count,
                    result,
                },
            );
        })?;
        Ok(())
    }
    pub(super) fn take_snapshot(&mut self, state: &mut UiState) -> AppResult<()> {
        let path = RegPath::parse(state.path())?;
        let backend = self.backend_for(&path)?;
        let id = self.id();
        let root = backend.resolve(&path)?;
        let (generation, cancel) = self.begin_tool(state, DiagnosticKind::Snapshot);
        self.spawn(move |sender| {
            let progress = ToolProgress::new(&sender, DiagnosticKind::Snapshot, generation);
            let result = regis_backend::capture::capture_read_with_progress(
                backend.raw.as_ref(),
                &[root],
                &cancel,
                &|| progress.advance(),
            )
            .map_err(Into::into);
            progress.finish();
            deliver(
                &sender,
                BackgroundEvent::Snapshot(generation, id, backend.raw.clone(), result),
            );
        })?;
        Ok(())
    }
    pub(super) fn compare_snapshot(&mut self, state: &mut UiState, id: u64) -> AppResult<()> {
        let saved = self
            .snapshots
            .get(&id)
            .ok_or_else(|| AppError::Operation("快照已过期或不存在".into()))?;
        let backend = saved
            .reader
            .upgrade()
            .filter(|reader| Arc::ptr_eq(reader, &self.backend.raw))
            .ok_or_else(|| {
                AppError::Operation("快照所属会话已关闭或已切换，不能与其他目标比较".into())
            })?;
        let before = saved.data.clone();
        let (generation, cancel) = self.begin_tool(state, DiagnosticKind::SnapshotDiff);
        state.snapshot_diff.clear();
        state.snapshot_diff_state = LoadState::Loading;
        self.spawn(move |sender| {
            let progress = ToolProgress::new(&sender, DiagnosticKind::SnapshotDiff, generation);
            let result = (|| {
                let after = regis_backend::capture::capture_read_with_progress(
                    backend.as_ref(),
                    &before.roots,
                    &cancel,
                    &|| progress.advance(),
                )?;
                let diff = regis_backend::overlay::diff_states(&before, &after)?;
                let mut results: Vec<_> = diff
                    .operations
                    .into_iter()
                    .map(|op| snapshot_change(&before, &op))
                    .collect();
                results.extend(diff.metadata.into_iter().map(|change| PreviewChange {
                    target: Some(ResultTarget::key(&change.path)),
                    path: change.path.to_string(),
                    name: "(元数据)".into(),
                    before: change.before.map(|key| format!("{key:?}")),
                    after: change.after.map(|key| format!("{key:?}")),
                    tier: Shield::new().assess_all([&change.path]).tier,
                }));
                Ok(results)
            })();
            progress.finish();
            deliver(&sender, BackgroundEvent::SnapshotDiff(generation, result));
        })?;
        Ok(())
    }
    pub(super) fn start_export(
        &mut self,
        state: &mut UiState,
        path: &str,
        format: ExportFormat,
        save: bool,
    ) -> AppResult<()> {
        self.export_generation = self.export_generation.wrapping_add(1);
        self.export_plan = None;
        state.export_preview.clear();
        let path = RegPath::parse(path)?;
        let backend = self.backend_for(&path)?;
        state.export_path = path.to_string();
        state.export_format = format;
        let plan = ExportPlan {
            generation: self.export_generation,
            reader: Arc::downgrade(&self.backend.raw),
            view: self.backend.view,
            path: state.export_path.clone(),
            format,
            requires_panel: !save && state.active_modal == Some(ActiveModal::Export),
            text: String::new(),
        };
        self.spawn_read(move |sender, cancel| {
            let result = backend
                .snapshot_subtree(&path)
                .and_then(|s| export(&s.to_document(), format))
                .map_err(Into::into);
            if !cancel.is_cancelled() {
                deliver(&sender, BackgroundEvent::Export { plan, save, result });
            }
        })
    }
    pub(super) fn save_export_preview(
        &mut self,
        state: &UiState,
        path: &str,
        format: ExportFormat,
    ) -> AppResult<()> {
        let plan = self
            .export_plan
            .as_ref()
            .filter(|plan| {
                plan.path == path
                    && plan.format == format
                    && plan.is_current(self, state)
                    && !plan.text.is_empty()
                    && plan.text == state.export_preview
            })
            .ok_or_else(|| AppError::Operation("导出预览不可用或已过期，请重新加载".into()))?;
        self.host_actions.push(plan.save());
        Ok(())
    }
    pub fn resolve_sid(&mut self, sid: String) -> AppResult<()> {
        let generation = self.navigation_generation;
        self.spawn(move |sender| {
            let result = crate::platform::resolve_sid(&sid);
            deliver(&sender, BackgroundEvent::Sid(sid, result, generation));
        })
    }
    pub fn poll(&mut self, state: &mut UiState) -> bool {
        let _timing = regis_d2d::diagnostics::span("controller.poll");
        let mut changed = false;
        if self
            .export_plan
            .as_ref()
            .is_some_and(|plan| !plan.is_current(self, state))
        {
            self.export_plan = None;
            state.export_preview.clear();
            changed = true;
        }
        if self
            .active_search
            .as_ref()
            .is_some_and(|(request, filters)| {
                request != &state.search || filters != &state.search_filters
            })
        {
            self.search_cancel.cancel();
            self.search_generation = self.search_generation.wrapping_add(1);
            self.active_search = None;
            state.search_results.clear();
            state.search_key_results.clear();
            state.search_selected = None;
            state.search_scanned = None;
            state.search_state = LoadState::Ready;
            changed = true;
        }
        #[cfg(windows)]
        {
            changed |= self.poll_remote_connect(state);
        }
        for index in 0..256 {
            let Ok(event) = self.receiver.try_recv() else {
                break;
            };
            changed = true;
            if let Err(error) = self.handle_background(state, event) {
                self.report_error(state, &error);
            }
            if index == 255
                && let Err(error) = self.wake.wake()
            {
                self.report_error(state, &error);
            }
        }
        let mut i = 0;
        while i < self.workers.len() {
            if self.workers[i].is_finished() {
                if self.workers.swap_remove(i).join().is_err() {
                    self.toast(state, "Background worker panicked".into(), false);
                }
            } else {
                i += 1;
            }
        }
        if self.confirmation.as_ref().is_some_and(|c| {
            !c.accepted
                && state
                    .danger_guard
                    .as_ref()
                    .is_none_or(|guard| guard.request_id != c.guard.request_id)
        }) {
            self.cancel_confirmation(state);
            changed = true;
        }
        if self.http.as_ref().is_some_and(HttpService::is_finished) {
            let mut http = self.http.take().expect("finished HTTP");
            state.mcp_connected = false;
            state.mcp_port = 0;
            let detail = match http.stop() {
                Ok(()) => "HTTP 服务已停止，请检查配置后重新启用。".to_owned(),
                Err(error) => format!("HTTP 服务异常停止：{error}"),
            };
            state.mcp_error = Some(detail.clone());
            self.report_error(state, &detail);
            changed = true;
        }
        match self.poll_mcp(state) {
            Ok(update) => changed |= update,
            Err(e) => {
                self.report_error(state, &e);
                changed = true;
            }
        }
        changed
    }
    fn handle_background(&mut self, state: &mut UiState, event: BackgroundEvent) -> AppResult<()> {
        match event {
            BackgroundEvent::Navigation {
                generation,
                tab,
                path,
                backend,
                same_path,
                result,
            } => {
                if generation == self.navigation_generation
                    && tab == state.active().id
                    && Arc::ptr_eq(&backend, &self.backend_for(&path)?)
                {
                    self.finish_navigation(state, result, same_path)?;
                }
            }
            BackgroundEvent::Tree {
                request,
                path,
                backend,
                result,
                silent,
            } => {
                if self.tree_requests.get(&path.to_string()) == Some(&request)
                    && Arc::ptr_eq(&backend, &self.backend_for(&path)?)
                {
                    self.tree_requests.remove(&path.to_string());
                    self.finish_tree(state, &path, result, silent)?;
                }
            }
            BackgroundEvent::SearchBatch(generation, rows) => {
                if generation == self.search_generation {
                    for (row, is_key) in rows {
                        let index = state.search_results.len();
                        state.search_results.push(row);
                        if is_key {
                            state.search_key_results.insert(index);
                        }
                    }
                }
            }
            BackgroundEvent::SearchDone(generation, result) => {
                if generation == self.search_generation {
                    state.search_state = match &result {
                        Ok(_) => LoadState::Ready,
                        Err(e) => LoadState::Error(e.to_string()),
                    };
                    let (skipped, omitted) = result?;
                    if skipped != 0 || omitted != 0 {
                        self.toast(state, format!(
                            "搜索结果不完整：跳过 {skipped} 个不可读或链接项，{omitted} 个结果超出显示上限。请缩小范围。"
                        ), false);
                    }
                }
            }
            BackgroundEvent::ToolProgress(kind, generation, count, path) => {
                if generation == self.diagnostic_generation(kind) {
                    let slot = state.diagnostic_slot_mut(kind);
                    slot.progress = count;
                    slot.path = path;
                }
            }
            BackgroundEvent::SnapshotDiff(generation, result) => {
                if generation == self.snapshot_job.generation {
                    state.snapshot_diff_state = match &result {
                        Ok(_) => LoadState::Ready,
                        Err(error) => LoadState::Error(error.to_string()),
                    };
                    state.snapshot_slot.state = state.snapshot_diff_state.clone();
                    state.snapshot_diff = result?;
                }
            }
            BackgroundEvent::Tools {
                kind,
                generation,
                skipped_count,
                result,
            } => {
                if generation == self.diagnostic_generation(kind) {
                    let slot = state.diagnostic_slot_mut(kind);
                    slot.state = match &result {
                        Ok(_) => LoadState::Ready,
                        Err(e) => LoadState::Error(e.to_string()),
                    };
                    slot.results = result?;
                    if skipped_count > 0 {
                        slot.path = format!("已跳过 {skipped_count} 个异常条目");
                        self.toast(
                            state,
                            format!("扫描完成，已跳过 {skipped_count} 个异常条目"),
                            false,
                        );
                    }
                }
            }
            BackgroundEvent::Snapshot(generation, id, backend, result) => {
                if generation != self.snapshot_job.generation {
                    return Ok(());
                }
                state.snapshot_slot.state = match &result {
                    Ok(_) => LoadState::Ready,
                    Err(e) => LoadState::Error(e.to_string()),
                };
                let snapshot = result?;
                let bytes = snapshot.size().bytes;
                const BUDGET: u64 = 128 * 1024 * 1024;
                if bytes > BUDGET {
                    state.snapshot_slot.state =
                        LoadState::Error("快照超出 128 MiB 内存预算".into());
                    return Err(AppError::Operation("快照超出 128 MiB 内存预算".into()));
                }
                while self.snapshots.len() >= 16
                    || self.snapshots.values().map(|item| item.bytes).sum::<u64>() > BUDGET - bytes
                {
                    let Some((expired, _)) = self.snapshots.pop_first() else {
                        break;
                    };
                    state.snapshots.retain(|item| item.id != expired);
                }
                state.snapshots.push(SnapshotItem {
                    id,
                    title: snapshot.roots[0].to_string(),
                    detail: format!(
                        "Canonical {:?}; reported losses: {:?}",
                        snapshot.roots[0].view, snapshot.losses
                    ),
                });
                self.snapshots.insert(
                    id,
                    SavedSnapshot {
                        reader: Arc::downgrade(&backend),
                        data: Arc::new(snapshot),
                        bytes,
                    },
                );
            }
            BackgroundEvent::Export {
                mut plan,
                save,
                result,
            } => {
                if !plan.is_current(self, state) {
                    return Ok(());
                }
                plan.text = result?;
                if save {
                    self.host_actions.push(plan.save());
                } else {
                    state.export_preview.clone_from(&plan.text);
                    self.export_plan = Some(plan);
                }
            }
            BackgroundEvent::AppCatalogLoaded { generation, result } => {
                self.finish_app_catalog(state, generation, result)?;
            }
            BackgroundEvent::AppIconsLoaded { generation, icons } => {
                self.finish_app_icons(state, generation, icons);
            }
            BackgroundEvent::IndexProgress {
                generation,
                progress,
                silent,
            } => {
                self.handle_index_progress(state, generation, progress, silent);
            }
            BackgroundEvent::IndexAppsDiscovered {
                generation,
                apps,
                silent,
            } => {
                self.handle_index_apps_discovered(state, generation, apps, silent)?;
            }
            BackgroundEvent::IndexLoaded {
                generation,
                db,
                apps,
                meta,
                from_cache,
                silent,
            } => {
                self.finish_index_load(state, generation, db, apps, meta, from_cache, silent)?;
            }
            BackgroundEvent::IndexFailed {
                generation,
                error,
                silent,
            } => {
                self.fail_index_load(state, generation, error, silent)?;
            }
            BackgroundEvent::PeriodicIndexRefresh => {
                self.trigger_periodic_index_refresh(state)?;
            }
            BackgroundEvent::AppScanProgress {
                generation,
                progress,
            } => {
                self.handle_app_scan_progress(state, generation, progress);
            }
            BackgroundEvent::AppScanDone {
                generation,
                app_id,
                result,
            } => {
                self.finish_app_scan(state, generation, app_id, result)?;
            }
            BackgroundEvent::AppExport {
                generation,
                app_id,
                suggested_name,
                result,
            } => {
                if !self.app_export_is_current(state, &app_id, generation) {
                    return Ok(());
                }
                let contents = result?;
                self.host_actions.push(HostAction::Save {
                    suggested_name,
                    contents: reg_file_bytes(&contents),
                });
            }
            BackgroundEvent::Mcp(result) => {
                state.finish_mcp_prompt(result.as_ref().map(|_| ()).map_err(ToString::to_string));
                state
                    .mcp_messages
                    .push(serde_json::to_string_pretty(&result?)?);
            }
            BackgroundEvent::Sid(sid, result, generation) => {
                if let Ok(text) = result {
                    self.accept_owner_name(state, &sid, &text, generation);
                }
            }
            #[cfg(windows)]
            BackgroundEvent::Watch(event, generation, recording) => {
                if !self.watch_event_current(&event.path, generation, recording) {
                    return Ok(());
                }
                state.watch_events.push(LogEntry {
                    id: self.id(),
                    time: regis_core::decoder::decode_filetime(event.timestamp_filetime),
                    source: "RegNotifyChangeKeyValue".into(),
                    operation: format!("{:?}", event.change),
                    target: Some(ResultTarget::key(&event.path)),
                    path: event.path.to_string(),
                    detail: "Registry invalidation".into(),
                    status: "Changed".into(),
                });
                if let Some(recorder) = &mut self.recorder
                    && recorder
                        .snapshot()
                        .roots
                        .iter()
                        .any(|root| event.path.is_within(root))
                {
                    recorder.observe(&event.path)?;
                }
                self.refresh_after_write(state);
            }
        }
        Ok(())
    }
}
