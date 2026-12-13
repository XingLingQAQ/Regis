//! Exercises the real UI command -> controller -> save handoff with in-memory
//! registry data. No platform backend, Shell icon lookup or file dialog.
use super::*;
use regis_backend::{MemoryBackend, RegistryReader};
use regis_core::{
    CanonicalPath, RegBackend, RegReadBackend, RegResult,
    backend::CanonicalKeyNode,
    model::{AclSummary, KeyMeta},
    reg_format::parse_reg_v5,
    shield::RiskTier,
};
use std::sync::atomic::AtomicUsize;

const SID: &str = "S-1-5-21-100-200-300-1001";

struct TempDirectory(PathBuf);

impl Drop for TempDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn with_app(test: impl FnOnce(&mut AppController<'_>, &mut UiState, &Arc<MemoryBackend>)) {
    let path = std::env::temp_dir().join(format!(
        "regis-export-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&path).unwrap();
    let dir = TempDirectory(path);
    let memory = Arc::new(MemoryBackend::new());
    memory.mount_root(CanonicalRoot::Hku(SID.into())).unwrap();
    key(&memory, CanonicalRoot::Hku(SID.into()), "Software");
    let router = Arc::new(BackendRouter::new(memory.clone()));
    let options = ControllerOptions {
        directory: dir.0.clone(),
        sid: SID.into(),
        ..Default::default()
    };
    let (mut app, mut state) = AppController::new(&router, options).unwrap();
    test(&mut app, &mut state, &memory);
}

fn key(memory: &MemoryBackend, root: CanonicalRoot, path: &str) -> CanonicalPath {
    let path = CanonicalPath::new(root, RegView::Bits64, path.encode_utf16().collect()).unwrap();
    let mut parents = vec![path.clone()];
    while let Some(parent) = parents.last().and_then(CanonicalPath::parent) {
        if parent.subkey.is_empty() {
            break;
        }
        parents.push(parent);
    }
    for key in parents.into_iter().rev() {
        if memory.get_key_meta(&key).is_err() {
            memory.create_key(&key).unwrap();
        }
    }
    path
}

fn set(memory: &MemoryBackend, key: &CanonicalPath, name: &str, value: &str) {
    let value = RawValue {
        name: name.encode_utf16().collect(),
        data: RegValueData::string(value),
    };
    memory.set_value(key, &value).unwrap();
}

fn click(app: &mut AppController<'_>, state: &mut UiState, target: HitTarget) {
    let commands = state.activate(target);
    assert_eq!(commands.len(), 1);
    for command in commands {
        app.dispatch(state, command);
    }
}

fn settle(app: &mut AppController<'_>, state: &mut UiState) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while state.app_filter.hits_state == LoadState::Loading || !app.workers.is_empty() {
        app.poll(state);
        assert!(Instant::now() < deadline, "scan did not complete");
        std::thread::sleep(Duration::from_millis(1));
    }
    app.poll(state);
}

struct FailSecondRead {
    memory: Arc<MemoryBackend>,
    count: AtomicUsize,
    ui_thread: std::thread::ThreadId,
    fail: AtomicBool,
}

impl RegReadBackend for FailSecondRead {
    fn list_subkeys(&self, path: &CanonicalPath) -> RegResult<Vec<CanonicalKeyNode>> {
        self.memory.list_subkeys(path)
    }
    fn list_values(&self, path: &CanonicalPath) -> RegResult<Vec<RawValue>> {
        self.memory.list_values(path)
    }
    fn get_key_meta(&self, path: &CanonicalPath) -> RegResult<KeyMeta> {
        self.memory.get_key_meta(path)
    }
    fn read_value(&self, path: &CanonicalPath, name: &[u16]) -> RegResult<RawValue> {
        assert_ne!(
            std::thread::current().id(),
            self.ui_thread,
            "indexed value read on the UI thread"
        );
        if self.fail.load(Ordering::Relaxed)
            && String::from_utf16_lossy(name).starts_with("Beta Writer")
            && self.count.fetch_add(1, Ordering::Relaxed) == 1
        {
            return Err(RegError::Conflict("fixture read failure".into()));
        }
        self.memory.read_value(path, name)
    }
    fn read_acl(&self, path: &CanonicalPath) -> RegResult<AclSummary> {
        self.memory.read_acl(path)
    }
}

impl RegistryReader for FailSecondRead {
    fn subkey_names(
        &self,
        path: &CanonicalPath,
        cancel: &CancellationToken,
    ) -> RegResult<Vec<Vec<u16>>> {
        self.memory.subkey_names(path, cancel)
    }
    fn is_link(&self, path: &CanonicalPath) -> RegResult<bool> {
        self.memory.is_link(path)
    }
}

#[test]
fn failed_indexed_selection_revokes_previous_export_and_ignores_late_save() {
    with_app(|app, state, memory| {
        let run = key(
            memory,
            CanonicalRoot::Hku(SID.into()),
            r"Software\Microsoft\Windows\CurrentVersion\Run",
        );
        for name in ["Alpha Studio", "Beta Writer"] {
            let uninstall = key(
                memory,
                CanonicalRoot::Hklm,
                &format!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{name}"),
            );
            set(memory, &uninstall, "DisplayName", name);
            set(
                memory,
                &uninstall,
                "InstallLocation",
                &format!(r"C:\Apps\{name}"),
            );
            for suffix in ["One", "Two"] {
                set(
                    memory,
                    &run,
                    &format!("{name}{suffix}"),
                    &format!(r"C:\Apps\{name}\{suffix}.exe"),
                );
            }
        }
        let path = app.directory.join("fixture.db");
        let roots = AppScanRoots::new(
            Some(CanonicalRoot::Hklm),
            Some(CanonicalRoot::Hku(SID.into())),
        );
        RegistryIndexer::build_to_db_with_roots(
            memory.as_ref(),
            &roots,
            &Shield::new(),
            &path,
            None,
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap();
        let db = Arc::new(RegistryIndexDb::open(path).unwrap());
        let mut apps = db.list_apps().unwrap();
        apps.sort_by(|left, right| left.display_name.cmp(&right.display_name));
        assert_eq!(apps.len(), 2);
        app.app_catalog_cache = Some(apps.clone());
        app.apply_app_catalog(state, apps);
        app.index_db = Some(db);
        let reader = Arc::new(FailSecondRead {
            memory: memory.clone(),
            count: AtomicUsize::new(0),
            ui_thread: std::thread::current().id(),
            fail: AtomicBool::new(false),
        });
        Arc::make_mut(&mut app.backend).raw = reader.clone();

        click(app, state, HitTarget::AppItem(0));
        assert_eq!(state.app_filter.hits_state, LoadState::Loading);
        settle(app, state);
        assert!(state.app_filter.can_export_hits());
        let previous = app.app_scan_generation;
        let old_id = state.app_filter.apps[0].id.clone();
        click(app, state, HitTarget::AppExport);
        reader.fail.store(true, Ordering::Relaxed);
        click(app, state, HitTarget::AppItem(1));
        settle(app, state);
        assert_eq!(reader.count.load(Ordering::Relaxed), 2);
        assert!(matches!(state.app_filter.hits_state, LoadState::Error(_)));
        assert!(state.app_filter.hits.is_empty());
        assert!(state.activate(HitTarget::AppExport).is_empty());
        let selected = state.app_filter.apps[1].id.clone();
        assert!(app.export_app_reg(state, &selected).is_err());
        assert!(!app.app_export_is_current(state, &old_id, previous));

        assert!(
            !app.drain_host_actions()
                .iter()
                .any(|a| matches!(a, HostAction::Save { .. }))
        );
        reader.fail.store(false, Ordering::Relaxed);
        click(app, state, HitTarget::AppItem(1));
        settle(app, state);
        assert!(state.app_filter.can_export_hits());
    });
}

#[test]
fn export_respects_visible_indices_without_expanding_key_values() {
    with_app(|app, state, memory| {
        let path = key(memory, CanonicalRoot::Hku(SID.into()), r"Software\Fixture");
        let mut items = Vec::new();
        for (name, category, confidence) in [
            (
                Some("KeepHidden"),
                AppFootprintCategory::SoftwareConfig,
                MatchConfidence::Heuristic,
            ),
            (
                Some("KeepOther"),
                AppFootprintCategory::StartupAndServices,
                MatchConfidence::Exact,
            ),
            (
                Some("WrongText"),
                AppFootprintCategory::SoftwareConfig,
                MatchConfidence::Exact,
            ),
            (
                None,
                AppFootprintCategory::SoftwareConfig,
                MatchConfidence::Exact,
            ),
            (
                Some("KeepThis"),
                AppFootprintCategory::SoftwareConfig,
                MatchConfidence::Exact,
            ),
        ] {
            if let Some(name) = name {
                set(memory, &path, name, "fixture");
            }
            items.push(AppFootprintItem {
                path: path.clone(),
                value_name: name.map(str::to_owned),
                value_preview: None,
                category,
                confidence,
                risk_tier: RiskTier::T2,
                match_reason: if name.is_none() { "keep key" } else { "value" }.into(),
            });
        }
        set(memory, &path, "NeverListed", "not a hit");
        let mut mixed = items.clone();
        mixed[0].path.view = RegView::Bits32;
        assert!(build_app_reg_export(&app.backend, &mixed).is_err());
        // A visible key without a visible value must still produce a header.
        let key_only = build_app_reg_export(&app.backend, &items[3..4]).unwrap();
        let parsed = parse_reg_v5(key_only.as_bytes()).unwrap();
        assert!(matches!(
            parsed.operations.as_slice(),
            [RegOperation::CreateKey { .. }]
        ));
        let hits = items
            .iter()
            .map(|item| to_ui_hit(&app.backend, item).unwrap())
            .collect();
        let id = "portable:fixture".to_owned();
        state.app_filter.apps.push(AppEntry {
            id: id.clone(),
            name: "Fixture".into(),
            publisher: String::new(),
            version: String::new(),
            install_path: String::new(),
            arch: AppArch::Portable,
            hit_count: 0,
            portable: true,
        });
        state.app_filter.selected_app = Some(0);
        app.app_scan_target = Some((id.clone(), AppFilterTarget::keyword("Fixture")));
        app.finish_app_scan(
            state,
            app.app_scan_generation,
            id.clone(),
            Ok(AppScanOutput { items, hits }),
        )
        .unwrap();
        state.activate(HitTarget::AppCategory(AppCategory::Config));
        state.activate(HitTarget::AppConfidence(false));
        state.app_filter.result_query = "keep".into();
        assert_eq!(state.app_filter.visible_hits(), [3, 4]);
        click(app, state, HitTarget::AppExport);
        let deadline = Instant::now() + Duration::from_secs(5);
        let document = loop {
            app.poll(state);
            if let Some(contents) =
                app.drain_host_actions()
                    .into_iter()
                    .find_map(|action| match action {
                        HostAction::Save { contents, .. } => Some(contents),
                        _ => None,
                    })
            {
                break parse_reg_v5(&contents).unwrap();
            }
            assert!(Instant::now() < deadline, "missing save action");
            std::thread::sleep(Duration::from_millis(1));
        };
        assert_eq!(document.operations.len(), 2);
        assert!(matches!(
            &document.operations[0],
            RegOperation::CreateKey { .. }
        ));
        assert!(
            matches!(&document.operations[1], RegOperation::SetValue { value, .. } if value.name == "KeepThis")
        );

        state.app_filter.result_query = "no such result".into();
        assert!(state.activate(HitTarget::AppExport).is_empty());
        assert!(app.export_app_reg(state, &id).is_err());
        state.app_filter.result_query.clear();
        state.app_filter.hits.swap(0, 4);
        assert!(app.export_app_reg(state, &id).is_err());
    });
}
#[test]
fn hkcr_display_and_resolution_agree_at_the_classes_root() {
    with_app(|app, _, memory| {
        let user = CanonicalRoot::Hku(SID.into());
        let machine = CanonicalRoot::Hklm;
        for (parent, name) in [
            (&user, "OnlyUser"),
            (&user, "Common"),
            (&machine, "OnlyMachine"),
            (&machine, "COMMON"),
        ] {
            key(memory, parent.clone(), &format!(r"Software\Classes\{name}"));
        }
        let nodes = app
            .backend
            .list_subkeys(&RegPath::root(Hive::Hkcr))
            .unwrap();
        assert_eq!(nodes.len(), 3);
        for node in nodes {
            let actual = app.backend.resolve(&node.path).unwrap();
            let expected = match node.path.subkey() {
                "OnlyMachine" => &machine,
                "OnlyUser" | "Common" => &user,
                name => panic!("unexpected name {name}"),
            };
            assert_eq!(&actual.root, expected);
        }
    });
}

#[test]
fn remote_display_never_inherits_local_user_or_local_index() {
    with_app(|app, _, _| {
        assert!(app.local_index_allowed());
        Arc::make_mut(&mut app.backend).remote = Some(("fixture".into(), "identity".into()));
        assert!(!app.local_index_allowed());
        for hive in [Hive::Hkcu, Hive::Hkcr, Hive::Hkcc] {
            assert!(app.backend.resolve(&RegPath::root(hive)).is_err());
            assert!(app.backend.resolve_legacy(&RegPath::root(hive)).is_err());
        }
        let roots = app
            .backend
            .diagnostic_roots(&RegPath::root(Hive::Hklm), true)
            .unwrap();
        assert_eq!(roots.len(), 1);
        let path = RegPath::parse(&format!(r"HKU\{SID}\Software")).unwrap();
        let roots = app.backend.diagnostic_roots(&path, true).unwrap();
        assert_eq!(roots.len(), 2);
        assert!(
            roots
                .iter()
                .all(|r| matches!(&r.root,CanonicalRoot::Remote{machine,..} if machine=="fixture"))
        );
    });
}

#[test]
fn rehearsal_keeps_live_lock_and_pending_edits_until_confirmed() {
    with_app(|app, state, memory| {
        let root = key(memory, CanonicalRoot::Hku(SID.into()), "Software");
        app.writes.pipeline.set_read_only(true);
        app.begin_rehearsal(state).unwrap();
        assert!(state.read_only_lock && app.mcp_config.read_only && !app.local_index_allowed());
        let v = RawValue {
            name: "Fixture".encode_utf16().collect(),
            data: RegValueData::Dword(1),
        };
        app.overlay.as_ref().unwrap().set_value(&root, &v).unwrap();
        app.request_discard_rehearsal(state).unwrap();
        assert!(matches!(
            app.host_actions.pop(),
            Some(HostAction::ConfirmDiscardRehearsal)
        ));
        assert!(app.is_rehearsing() && !app.rehearsal_diff().unwrap().operations.is_empty());
        assert!(memory.read_value(&root, &v.name).is_err());
        app.discard_rehearsal(state).unwrap();
        assert!(!app.is_rehearsing() && app.local_index_allowed());
        assert!(
            app.writes.pipeline.is_read_only() && app.mcp_config.read_only && state.read_only_lock
        );
    });
}

#[test]
fn leaving_native_dispatches_real_navigation_after_invalidating_old_requests() {
    with_app(|app, state, _| {
        // Simulate an existing Native tab, never initialize the platform backend.
        state.pro_mode = true;
        let path = RegPath::root(Hive::NativeNt).to_string();
        state.tabs[state.active_tab].path = path;
        app.toggle_pro(state).unwrap();
        assert!(!state.pro_mode);
        settle(app, state);
        assert_eq!(
            RegPath::parse(state.path()).unwrap(),
            RegPath::parse(r"HKCU\Software").unwrap()
        );
    });
}
