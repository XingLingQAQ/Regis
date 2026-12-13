mod common;

use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};

use common::{seed, units, value};
use regis_backend::{
    AppCatalog, AppFootprintCollector, AppScanRoots, CancellationToken, IndexPhase, IndexProgress,
    KeyFlags, MemoryBackend, REGISTRY_INDEX_SCHEMA_VERSION, RegistryIndex, RegistryIndexDb,
    RegistryIndexer, RegistryReader, default_index_cache_path, default_index_db_path,
};
use regis_core::{
    AppFilterTarget, CanonicalPath, CanonicalRoot, RegBackend, RegError, RegReadBackend, RegResult,
    RegValueData, RegView,
    backend::CanonicalKeyNode,
    model::{AclSummary, KeyMeta},
    shield::Shield,
    tx::RawValue,
};

const TEST_SID: &str = "S-1-5-21-1000-2000-3000-1001";

fn setup_backend() -> (MemoryBackend, AppScanRoots) {
    let backend = MemoryBackend::new();
    backend
        .mount_root(CanonicalRoot::Hku(TEST_SID.into()))
        .unwrap();
    (backend, AppScanRoots::with_user_sid(TEST_SID))
}

fn hklm(view: RegView, subkey: &str) -> CanonicalPath {
    CanonicalPath::new(CanonicalRoot::Hklm, view, units(subkey)).unwrap()
}

fn hkcu(view: RegView, subkey: &str) -> CanonicalPath {
    CanonicalPath::new(CanonicalRoot::Hku(TEST_SID.into()), view, units(subkey)).unwrap()
}

fn seed_multi_app_registry(backend: &MemoryBackend) {
    // App 1: Acme Studio (HKLM 64-bit, with install_location, publisher, DisplayIcon)
    let acme_uninst = hklm(
        RegView::Bits64,
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\AcmeStudio",
    );
    seed(backend, &acme_uninst);
    backend
        .set_value(
            &acme_uninst,
            &value("DisplayName", RegValueData::string("Acme Studio")),
        )
        .unwrap();
    backend
        .set_value(
            &acme_uninst,
            &value("Publisher", RegValueData::string("Acme Corp")),
        )
        .unwrap();
    backend
        .set_value(
            &acme_uninst,
            &value(
                "InstallLocation",
                RegValueData::string(r"C:\Program Files\Acme Studio"),
            ),
        )
        .unwrap();
    backend
        .set_value(
            &acme_uninst,
            &value(
                "DisplayIcon",
                RegValueData::string(r"C:\Program Files\Acme Studio\acmestudio.exe,0"),
            ),
        )
        .unwrap();

    // App 2: Nova Player (HKCU 64-bit)
    let nova_uninst = hkcu(
        RegView::Bits64,
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\NovaPlayer",
    );
    seed(backend, &nova_uninst);
    backend
        .set_value(
            &nova_uninst,
            &value("DisplayName", RegValueData::string("Nova Player")),
        )
        .unwrap();
    backend
        .set_value(
            &nova_uninst,
            &value("Publisher", RegValueData::string("Nova Media")),
        )
        .unwrap();
    backend
        .set_value(
            &nova_uninst,
            &value(
                "InstallLocation",
                RegValueData::string(r"D:\Apps\NovaPlayer"),
            ),
        )
        .unwrap();
    backend
        .set_value(
            &nova_uninst,
            &value(
                "UninstallString",
                RegValueData::string(r#""D:\Apps\NovaPlayer\novaplayer.exe" --uninstall"#),
            ),
        )
        .unwrap();

    // App 3: Microsoft PowerToys (tests Microsoft vendor child inspection)
    let pt_uninst = hklm(
        RegView::Bits64,
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\PowerToys",
    );
    seed(backend, &pt_uninst);
    backend
        .set_value(
            &pt_uninst,
            &value("DisplayName", RegValueData::string("PowerToys")),
        )
        .unwrap();
    backend
        .set_value(
            &pt_uninst,
            &value("Publisher", RegValueData::string("Microsoft")),
        )
        .unwrap();
    backend
        .set_value(
            &pt_uninst,
            &value(
                "InstallLocation",
                RegValueData::string(r"C:\Program Files\PowerToys"),
            ),
        )
        .unwrap();

    // App 4: Standalone App Paths entry
    let zed_app_path = hklm(
        RegView::Bits64,
        r"Software\Microsoft\Windows\CurrentVersion\App Paths\ZedTool.exe",
    );
    seed(backend, &zed_app_path);
    backend
        .set_value(
            &zed_app_path,
            &value("", RegValueData::string(r"D:\Tools\ZedTool\ZedTool.exe")),
        )
        .unwrap();

    // SoftwareConfig keys
    let acme_cfg = hkcu(RegView::Bits64, r"Software\Acme Corp\Acme Studio");
    seed(backend, &acme_cfg);
    let acme_legacy = hkcu(RegView::Bits64, r"Software\Acme Studio Legacy");
    seed(backend, &acme_legacy);
    let nova_cfg = hkcu(RegView::Bits64, r"Software\Nova Media\Nova Player");
    seed(backend, &nova_cfg);
    let ms_pt = hkcu(RegView::Bits64, r"Software\Microsoft\PowerToys");
    seed(backend, &ms_pt);
    let ms_win = hkcu(RegView::Bits64, r"Software\Microsoft\Windows\Ignored");
    seed(backend, &ms_win);

    // App Paths for Acme
    let acme_app_path = hklm(
        RegView::Bits64,
        r"Software\Microsoft\Windows\CurrentVersion\App Paths\acmestudio.exe",
    );
    seed(backend, &acme_app_path);
    backend
        .set_value(
            &acme_app_path,
            &value(
                "",
                RegValueData::string(r"C:\Program Files\Acme Studio\acmestudio.exe"),
            ),
        )
        .unwrap();

    // Startup & Services
    let run_key = hkcu(
        RegView::Bits64,
        r"Software\Microsoft\Windows\CurrentVersion\Run",
    );
    seed(backend, &run_key);
    backend
        .set_value(
            &run_key,
            &value(
                "AcmeAutoStart",
                RegValueData::string(r#""C:\Program Files\Acme Studio\acmestudio.exe" --tray"#),
            ),
        )
        .unwrap();
    backend
        .set_value(
            &run_key,
            &value(
                "Nova Tray",
                RegValueData::string(r"D:\Apps\NovaPlayer\novaplayer.exe"),
            ),
        )
        .unwrap();

    let svc_key = hklm(
        RegView::Bits64,
        r"SYSTEM\CurrentControlSet\Services\AcmeUpdater",
    );
    seed(backend, &svc_key);
    backend
        .set_value(
            &svc_key,
            &value(
                "ImagePath",
                RegValueData::string(r"C:\Program Files\Acme Studio\updater.exe"),
            ),
        )
        .unwrap();
    let svc_params = hklm(
        RegView::Bits64,
        r"SYSTEM\CurrentControlSet\Services\AcmeUpdater\Parameters",
    );
    seed(backend, &svc_params);
    backend
        .set_value(
            &svc_params,
            &value(
                "AppDir",
                RegValueData::string(r"C:\Program Files\Acme Studio\bin"),
            ),
        )
        .unwrap();

    // Associations & Shell
    let classes_app = hkcu(
        RegView::Bits64,
        r"Software\Classes\Applications\novaplayer.exe",
    );
    seed(backend, &classes_app);
    let classes_cmd = hkcu(
        RegView::Bits64,
        r"Software\Classes\Acme.Document\shell\open\command",
    );
    seed(backend, &classes_cmd);
    backend
        .set_value(
            &classes_cmd,
            &value(
                "",
                RegValueData::string(r#""C:\Program Files\Acme Studio\acmestudio.exe" "%1""#),
            ),
        )
        .unwrap();

    // System Traces
    let mui_cache = hkcu(
        RegView::Bits64,
        r"Software\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache",
    );
    seed(backend, &mui_cache);
    backend
        .set_value(
            &mui_cache,
            &value(
                r"D:\Apps\NovaPlayer\novaplayer.exe.FriendlyAppName",
                RegValueData::string("Nova Player"),
            ),
        )
        .unwrap();

    let fw_rules = hklm(
        RegView::Bits64,
        r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules",
    );
    seed(backend, &fw_rules);
    backend
        .set_value(
            &fw_rules,
            &value(
                "{ACME-FW-1}",
                RegValueData::string(
                    r"v2.31|Action=Allow|Active=TRUE|App=C:\Program Files\Acme Studio\acmestudio.exe|",
                ),
            ),
        )
        .unwrap();

    // Symbolic link that must never be followed
    let link_key = hkcu(RegView::Bits64, r"Software\AcmeLink");
    backend
        .create_key_with_flags(
            &link_key,
            KeyFlags {
                volatile: false,
                symbolic_link: true,
            },
        )
        .unwrap();
}

#[test]
fn single_pass_index_matches_single_app_collector_exactly_for_all_apps() {
    let (backend, roots) = setup_backend();
    seed_multi_app_registry(&backend);

    let shield = Shield::new();
    let cancel = AtomicBool::new(false);
    let index = RegistryIndexer::build_with_roots(&backend, &roots, &shield, &cancel, |_| {})
        .expect("single-pass indexing should succeed");

    assert_eq!(index.schema_version, REGISTRY_INDEX_SCHEMA_VERSION);
    assert_eq!(index.apps.len(), 4);

    let token = CancellationToken::new();
    let baseline_apps = AppCatalog::discover_with_roots(&backend, &roots, &token).unwrap();
    assert_eq!(index.apps.len(), baseline_apps.len());

    for (indexed_app, baseline_app) in index.apps.iter().zip(baseline_apps.iter()) {
        assert_eq!(indexed_app.id, baseline_app.id);
        let expected_items = AppFootprintCollector::collect_with_roots(
            &backend,
            &roots,
            &shield,
            &AppFilterTarget::installed(baseline_app.clone()),
            &token,
            |_| {},
        )
        .unwrap();
        let actual_items = index.footprints_for_app(&indexed_app.id);
        assert_eq!(
            actual_items,
            expected_items.as_slice(),
            "footprint mismatch for app {}",
            indexed_app.display_name
        );
        assert_eq!(indexed_app.footprint_count, expected_items.len());
        assert!(
            indexed_app.footprint_count > 0,
            "expected non-zero footprints for {}",
            indexed_app.display_name
        );
    }

    // Verify lightweight key-path search index and reverse lookup
    let prefix_hits = index.search_keys_by_prefix("hklm\\system\\currentcontrolset\\services", 10);
    assert!(!prefix_hits.is_empty());

    let query_hits = index.search_keys("acmeupdater", 10);
    assert!(!query_hits.is_empty());

    let svc_path = hklm(
        RegView::Bits64,
        r"SYSTEM\CurrentControlSet\Services\AcmeUpdater",
    );
    let owning_apps = index.apps_for_key(&svc_path);
    assert_eq!(owning_apps.len(), 1);
    assert_eq!(owning_apps[0].display_name, "Acme Studio");
}

#[test]
fn progress_callback_is_monotonic_and_clamped() {
    let (backend, roots) = setup_backend();
    seed_multi_app_registry(&backend);

    let shield = Shield::new();
    let cancel = AtomicBool::new(false);
    let mut events: Vec<IndexProgress> = Vec::new();

    let index = RegistryIndexer::build_with_roots(&backend, &roots, &shield, &cancel, |p| {
        events.push(p);
    })
    .unwrap();

    assert!(events.len() >= 4, "expected multiple progress phases");
    assert_eq!(events.first().unwrap().phase, IndexPhase::DiscoveringApps);
    assert_eq!(events.first().unwrap().progress, 0.0);

    let last = events.last().unwrap();
    assert_eq!(last.phase, IndexPhase::Completed);
    assert_eq!(last.progress, 1.0);
    assert_eq!(last.indexed_apps, index.apps.len());
    assert!(last.scanned_keys > 0);
    assert!(last.matched_items > 0);

    for pair in events.windows(2) {
        let prev = pair[0];
        let next = pair[1];
        assert!(
            (0.0..=1.0).contains(&next.progress),
            "progress out of bounds: {}",
            next.progress
        );
        assert!(
            next.progress >= prev.progress,
            "progress went backwards: {} -> {}",
            prev.progress,
            next.progress
        );
    }
}

#[test]
fn cancellation_before_and_during_scan_stops_cleanly() {
    let (backend, roots) = setup_backend();
    seed_multi_app_registry(&backend);
    // Add extra keys so mid-scan cancellation reliably triggers during scanning
    for i in 0..80 {
        let extra = hkcu(
            RegView::Bits64,
            &format!(r"Software\Classes\AcmeExtra.{i}\shell\open\command"),
        );
        seed(&backend, &extra);
        backend
            .set_value(
                &extra,
                &value(
                    "",
                    RegValueData::string(r"C:\Program Files\Acme Studio\acmestudio.exe"),
                ),
            )
            .unwrap();
    }

    let shield = Shield::new();

    // 1. Pre-cancelled
    let pre_cancel = AtomicBool::new(true);
    let err = RegistryIndexer::build_with_roots(&backend, &roots, &shield, &pre_cancel, |_| {})
        .expect_err("pre-cancelled indexer must fail");
    assert!(matches!(
        err,
        RegError::Io(ref io_err) if io_err.kind() == std::io::ErrorKind::Interrupted
    ));

    // 2. Cancelled mid-scan from progress callback
    let mid_cancel = AtomicBool::new(false);
    let seen_callbacks = AtomicUsize::new(0);
    let err = RegistryIndexer::build_with_roots(&backend, &roots, &shield, &mid_cancel, |p| {
        seen_callbacks.fetch_add(1, Ordering::Relaxed);
        if p.phase == IndexPhase::ScanningRegistry && p.scanned_keys >= 2 {
            mid_cancel.store(true, Ordering::Release);
        }
    })
    .expect_err("mid-scan cancelled indexer must fail");
    assert!(matches!(
        err,
        RegError::Io(ref io_err) if io_err.kind() == std::io::ErrorKind::Interrupted
    ));
    assert!(seen_callbacks.load(Ordering::Relaxed) >= 2);
}

struct FaultInjectingReader {
    inner: MemoryBackend,
    bad_name_key: CanonicalPath,
    bad_pathname_key: CanonicalPath,
    filename_range_key: CanonicalPath,
    access_denied_key: CanonicalPath,
    intermediate_link_key: CanonicalPath,
}

impl RegReadBackend for FaultInjectingReader {
    fn list_subkeys(&self, path: &CanonicalPath) -> RegResult<Vec<CanonicalKeyNode>> {
        self.inner.list_subkeys(path)
    }

    fn list_values(&self, path: &CanonicalPath) -> RegResult<Vec<RawValue>> {
        if path == &self.bad_name_key {
            return Err(RegError::Io(std::io::Error::from_raw_os_error(123)));
        }
        if path == &self.bad_pathname_key {
            return Err(RegError::Backend {
                operation: "list_values".into(),
                code: 161,
                message: "ERROR_BAD_PATHNAME".into(),
            });
        }
        if path == &self.filename_range_key {
            return Err(RegError::Backend {
                operation: "list_values".into(),
                code: 206,
                message: "ERROR_FILENAME_EXCED_RANGE".into(),
            });
        }
        if path == &self.access_denied_key {
            return Err(RegError::AccessDenied(path.to_string()));
        }
        if path == &self.intermediate_link_key {
            return Err(RegError::Unsupported(
                "cannot traverse through intermediate registry link".into(),
            ));
        }
        self.inner.list_values(path)
    }

    fn get_key_meta(&self, path: &CanonicalPath) -> RegResult<KeyMeta> {
        self.inner.get_key_meta(path)
    }

    fn read_value(&self, path: &CanonicalPath, name: &[u16]) -> RegResult<RawValue> {
        self.inner.read_value(path, name)
    }

    fn read_acl(&self, path: &CanonicalPath) -> RegResult<AclSummary> {
        self.inner.read_acl(path)
    }
}

impl RegistryReader for FaultInjectingReader {
    fn subkey_names(
        &self,
        path: &CanonicalPath,
        cancel: &CancellationToken,
    ) -> RegResult<Vec<Vec<u16>>> {
        self.inner.subkey_names(path, cancel)
    }

    fn is_link(&self, path: &CanonicalPath) -> RegResult<bool> {
        if path == &self.intermediate_link_key {
            return Err(RegError::Unsupported(
                "cannot traverse through intermediate registry link".into(),
            ));
        }
        self.inner.is_link(path)
    }
}

#[test]
fn indexer_skips_links_access_denied_and_invalid_name_errors_without_aborting() {
    let (backend, roots) = setup_backend();
    seed_multi_app_registry(&backend);

    let bad_name_key = hkcu(RegView::Bits64, r"Software\FaultBadName");
    let bad_pathname_key = hkcu(RegView::Bits64, r"Software\FaultBadPathname");
    let filename_range_key = hkcu(RegView::Bits64, r"Software\FaultFilenameRange");
    let access_denied_key = hkcu(RegView::Bits64, r"Software\FaultAccessDenied");
    let intermediate_link_key = hkcu(RegView::Bits64, r"Software\FaultIntermediateLink");

    for k in [
        &bad_name_key,
        &bad_pathname_key,
        &filename_range_key,
        &access_denied_key,
        &intermediate_link_key,
    ] {
        seed(&backend, k);
    }

    let faulty = FaultInjectingReader {
        inner: backend,
        bad_name_key,
        bad_pathname_key,
        filename_range_key,
        access_denied_key,
        intermediate_link_key,
    };

    let shield = Shield::new();
    let cancel = AtomicBool::new(false);
    let index = RegistryIndexer::build_with_roots(&faulty, &roots, &shield, &cancel, |_| {})
        .expect("skippable errors must not abort indexing");

    assert_eq!(index.apps.len(), 4);
    assert!(index.apps.iter().all(|app| app.footprint_count > 0));
    let dir = unique_test_dir("coverage");
    let file = dir.join("coverage.db");
    let meta = RegistryIndexer::build_to_db_with_roots(
        &faulty,
        &roots,
        &shield,
        &file,
        None,
        &cancel,
        |_| {},
    )
    .unwrap();
    assert!(meta.skipped_reads > 0);
    assert!(meta.skipped_links > 0);
    assert_eq!(RegistryIndexDb::open(&file).unwrap().meta().unwrap(), meta);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn atomic_cache_save_load_round_trip_and_rejection_cases() {
    let (backend, roots) = setup_backend();
    seed_multi_app_registry(&backend);

    let shield = Shield::new();
    let cancel = AtomicBool::new(false);
    let index =
        RegistryIndexer::build_with_roots(&backend, &roots, &shield, &cancel, |_| {}).unwrap();

    let dir = unique_test_dir("registry_index_cache");
    let cache_path = dir.join("nested").join("registry_index_v1.json");

    // Missing cache -> None
    assert!(RegistryIndex::load_from_cache(&cache_path).is_none());

    // Save + load round-trip
    index.save_to_cache(&cache_path).unwrap();
    let loaded = RegistryIndex::load_from_cache(&cache_path).expect("saved cache must load");
    assert_eq!(loaded, index);

    // Overwrite existing cache atomically + verify no .tmp siblings left behind
    index.save_to_cache(&cache_path).unwrap();
    let leftovers: Vec<_> = fs::read_dir(cache_path.parent().unwrap())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(
        leftovers.is_empty(),
        "temp files must not remain after save"
    );

    // Corrupt JSON -> None
    fs::write(&cache_path, b"{not valid json!!!").unwrap();
    assert!(RegistryIndex::load_from_cache(&cache_path).is_none());

    // Empty file -> None
    fs::write(&cache_path, b"").unwrap();
    assert!(RegistryIndex::load_from_cache(&cache_path).is_none());

    // Schema version mismatch -> None
    let mut wrong_version = index.clone();
    wrong_version.schema_version = REGISTRY_INDEX_SCHEMA_VERSION + 99;
    wrong_version.save_to_cache(&cache_path).unwrap();
    assert!(RegistryIndex::load_from_cache(&cache_path).is_none());

    // Verify default_index_cache_path format
    let default_path = default_index_cache_path();
    assert!(
        default_path.ends_with(
            PathBuf::from("Regis")
                .join("cache")
                .join("registry_index_v1.json")
        )
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn chinese_apps_keep_distinct_sources_and_failed_replacement_keeps_cache() {
    let (memory, roots) = setup_backend();
    for (index, name) in ["绘图工具", "数据助手", "绘图工具"].iter().enumerate() {
        let component =
            format!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Product{index}");
        let path = if index == 2 {
            hkcu(RegView::Bits64, &component)
        } else {
            hklm(RegView::Bits32, &component)
        };
        seed(&memory, &path);
        memory
            .set_value(&path, &value("DisplayName", RegValueData::string(name)))
            .unwrap();
    }
    let dir = unique_test_dir("source-identities");
    let file = dir.join("source.db");
    let shield = Shield::new();
    let cancel = AtomicBool::new(false);
    RegistryIndexer::build_to_db_with_roots(&memory, &roots, &shield, &file, None, &cancel, |_| {})
        .unwrap();
    let db = RegistryIndexDb::open(&file).unwrap();
    assert!(db.matches_roots(&roots).unwrap());
    assert!(
        !db.matches_roots(&AppScanRoots::with_user_sid("S-1-5-21-42"))
            .unwrap()
    );
    let apps = db.list_apps().unwrap();
    assert_eq!(apps.len(), 3);
    let ids: std::collections::HashSet<_> = apps.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids.len(), 3);
    for app in &apps {
        let key = app.uninstall_key.as_ref().unwrap();
        assert_eq!(app.reg_view, key.view);
        assert_eq!(
            app.scope == regis_core::AppScope::Machine,
            key.root == CanonicalRoot::Hklm
        );
    }
    assert!(db.replace_from_staging(&dir.join("missing.db")).is_err());
    assert_eq!(db.list_apps().unwrap(), apps);
    for phase in [IndexPhase::DiscoveringApps, IndexPhase::BuildingIndex] {
        cancel.store(false, Ordering::Release);
        let outcome = RegistryIndexer::build_to_db_with_roots(
            &memory,
            &roots,
            &shield,
            &file,
            Some(&db),
            &cancel,
            |p| {
                if p.phase == phase {
                    cancel.store(true, Ordering::Release);
                }
            },
        );
        assert!(outcome.is_err());
        assert_eq!(db.list_apps().unwrap(), apps);
    }
    drop(db);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn sqlite_db_build_queries_atomic_swap_and_error_handling() {
    let (backend, roots) = setup_backend();
    seed_multi_app_registry(&backend);

    let shield = Shield::new();
    let cancel = AtomicBool::new(false);
    let mem_index =
        RegistryIndexer::build_with_roots(&backend, &roots, &shield, &cancel, |_| {}).unwrap();

    let dir = unique_test_dir("registry_index_db");
    let db_dir = dir.join("nested");
    let db_path = db_dir.join("registry_index.db");
    let legacy_json = db_dir.join("registry_index_v1.json");
    fs::create_dir_all(&db_dir).unwrap();
    fs::write(&legacy_json, b"{}").unwrap();
    assert!(legacy_json.is_file());

    // Missing DB -> None
    assert!(RegistryIndexDb::open_if_valid(&db_path).is_none());

    // Stream directly into SQLite DB
    let mut phases = Vec::new();
    let meta = RegistryIndexer::build_to_db_with_roots(
        &backend,
        &roots,
        &shield,
        &db_path,
        None,
        &cancel,
        |p| phases.push(p),
    )
    .unwrap();

    assert!(db_path.is_file());
    assert!(
        !legacy_json.exists(),
        "legacy registry_index_v1.json must be removed on DB swap"
    );
    assert!(meta.indexed_apps == mem_index.apps.len());
    assert!(meta.scanned_keys > 0);
    assert_eq!(phases.last().map(|p| p.phase), Some(IndexPhase::Completed));

    // Open reader DB and verify exact parity with in-memory RegistryIndex
    let db = RegistryIndexDb::open(&db_path).expect("built DB must open");
    let db_meta = db.meta().unwrap();
    assert_eq!(db_meta, meta);

    let db_apps = db.list_apps().unwrap();
    assert_eq!(db_apps, mem_index.apps);

    for app in &mem_index.apps {
        assert_eq!(db.app_by_id(&app.id).unwrap().as_ref(), Some(app));
        let db_items = db.footprints_for_app(&app.id).unwrap();
        let mem_items = mem_index.footprints_for_app(&app.id);
        assert_eq!(
            db_items, mem_items,
            "SQLite footprints for {} must match in-memory index",
            app.display_name
        );
    }

    // Prefix & substring key search on disk
    let prefix_hits = db
        .search_keys_by_prefix(r"HKLM\SYSTEM\CurrentControlSet\Services\Acme", 10)
        .unwrap();
    assert!(
        !prefix_hits.is_empty(),
        "prefix search must find HKLM\\SYSTEM\\CurrentControlSet\\Services\\Acme keys"
    );
    assert!(prefix_hits.iter().all(|k| {
        k.path_lower
            .starts_with(r"hklm\system\currentcontrolset\services\acme")
    }));

    let sub_hits = db.search_keys("acme", 10).unwrap();
    assert!(!sub_hits.is_empty());
    assert!(sub_hits.iter().all(|k| k.path_lower.contains("acme")));

    // shrink_memory runs cleanly
    db.shrink_memory();

    // Mutate registry and atomically swap while `db` reader connection is actively open
    let run_key = hkcu(
        RegView::Bits64,
        r"Software\Microsoft\Windows\CurrentVersion\Run",
    );
    seed(&backend, &run_key);
    backend
        .set_value(
            &run_key,
            &value(
                "AcmePostSwap",
                RegValueData::string(r"C:\Program Files\Acme Studio\acme.exe"),
            ),
        )
        .unwrap();

    let updated_meta = RegistryIndexer::build_to_db_with_roots(
        &backend,
        &roots,
        &shield,
        &db_path,
        Some(&db),
        &cancel,
        |_| {},
    )
    .unwrap();
    assert!(updated_meta.scanned_keys >= meta.scanned_keys);

    // No .building leftovers after atomic swap
    let leftovers: Vec<_> = fs::read_dir(&db_dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().ends_with(".building"))
        .collect();
    assert!(leftovers.is_empty(), "no .building files should remain");

    // Existing `db` handle immediately reflects swapped data
    let widget_app = db
        .list_apps()
        .unwrap()
        .into_iter()
        .find(|a| a.display_name.contains("Acme"))
        .expect("Acme app must exist");
    let widget_items = db.footprints_for_app(&widget_app.id).unwrap();
    assert!(
        widget_items
            .iter()
            .any(|item| item.value_name.as_deref() == Some("AcmePostSwap")),
        "swapped DB must reflect newly added Run entry"
    );

    // Drop reader handle before corrupting file on Windows
    drop(db);

    // Corrupt file -> rejected
    fs::write(&db_path, b"not a sqlite database").unwrap();
    assert!(RegistryIndexDb::open_if_valid(&db_path).is_none());

    // Schema version mismatch -> rejected (empty valid SQLite header with user_version=0)
    let bad_ver_path = db_dir.join("wrong_version.db");
    RegistryIndexer::build_to_db_with_roots(
        &backend,
        &roots,
        &shield,
        &bad_ver_path,
        None,
        &cancel,
        |_| {},
    )
    .unwrap();
    // Overwrite user_version bytes at offset 60..64 in SQLite header to version 99
    let mut bytes = fs::read(&bad_ver_path).unwrap();
    bytes[60..64].copy_from_slice(&99u32.to_be_bytes());
    fs::write(&bad_ver_path, &bytes).unwrap();
    assert!(RegistryIndexDb::open_if_valid(&bad_ver_path).is_none());

    // Verify default_index_db_path format
    let default_db = default_index_db_path();
    assert!(
        default_db.ends_with(
            PathBuf::from("Regis")
                .join("cache")
                .join("registry_index.db")
        )
    );

    let _ = fs::remove_dir_all(&dir);
}

fn unique_test_dir(prefix: &str) -> PathBuf {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("regis_{prefix}_{}_{}", std::process::id(), seq))
}

#[test]
fn indexer_emits_discovered_apps_early_skips_com_trees_and_advances_progress_smoothly() {
    let (backend, roots) = setup_backend();
    seed_multi_app_registry(&backend);

    // Seed massive-style COM/Windows class subtrees that should be skipped, plus real ProgIDs.
    for skipped in ["CLSID", "Interface", "TypeLib", "WOW6432Node", "Installer"] {
        for idx in 0..15 {
            let p = hklm(
                RegView::Bits64,
                &format!(r"Software\Classes\{skipped}\{{00000000-0000-0000-0000-{idx:012}}}"),
            );
            seed(&backend, &p);
            backend
                .set_value(
                    &p,
                    &value(
                        "",
                        RegValueData::string(r"C:\Program Files\Acme Studio\acme.exe"),
                    ),
                )
                .unwrap();
        }
    }
    // Seed 30 real ProgIDs so AssociationsAndShell produces multiple progress steps.
    for idx in 0..30 {
        let p = hklm(
            RegView::Bits64,
            &format!(r"Software\Classes\AcmeExt{idx}\shell\open\command"),
        );
        seed(&backend, &p);
        backend
            .set_value(
                &p,
                &value(
                    "",
                    RegValueData::string(r#""C:\Program Files\Acme Studio\acme.exe" "%1""#),
                ),
            )
            .unwrap();
    }

    let shield = Shield::new();
    let cancel = AtomicBool::new(false);
    let dir = unique_test_dir("early_apps_and_progress");
    let db_path = dir.join("index.db");

    let events: std::cell::RefCell<Vec<&'static str>> = std::cell::RefCell::new(Vec::new());
    let mut early_apps = Vec::new();
    let mut scan_progress_values = Vec::new();

    let meta = RegistryIndexer::build_to_db_with_roots_and_apps(
        &backend,
        &roots,
        &shield,
        &db_path,
        None,
        &cancel,
        |apps| {
            events.borrow_mut().push("apps_discovered");
            early_apps = apps;
        },
        |p| {
            if p.phase == IndexPhase::ScanningRegistry {
                let mut log = events.borrow_mut();
                if log.last() != Some(&"scanning") {
                    log.push("scanning");
                }
                scan_progress_values.push(p.progress);
            }
        },
    )
    .unwrap();

    assert!(
        !early_apps.is_empty(),
        "on_apps_discovered must deliver discovered apps immediately after AppCatalog::discover"
    );
    let events = events.into_inner();
    let apps_pos = events
        .iter()
        .position(|e| *e == "apps_discovered")
        .expect("apps_discovered event must fire");
    let scan_pos = events
        .iter()
        .position(|e| *e == "scanning")
        .expect("scanning event must fire");
    assert!(
        apps_pos < scan_pos,
        "apps_discovered must fire before ScanningRegistry starts"
    );

    // Progress must advance beyond 0.83 and stay monotonic up to ~0.94 during ScanningRegistry.
    assert!(
        scan_progress_values.windows(2).all(|w| w[1] >= w[0]),
        "scanning progress must be monotonic: {scan_progress_values:?}"
    );
    assert!(
        scan_progress_values.last().copied().unwrap_or(0.0) > 0.90,
        "scanning progress must advance smoothly past 83% toward 94%, got {scan_progress_values:?}"
    );

    // Skipped COM/Installer trees must not appear in key_index.
    let db = RegistryIndexDb::open(&db_path).unwrap();
    let clsid_hits = db.search_keys("clsid", 10).unwrap();
    assert!(
        clsid_hits.is_empty(),
        "CLSID subtree must be skipped during indexing, found {clsid_hits:?}"
    );
    let iface_hits = db.search_keys("interface", 10).unwrap();
    assert!(
        iface_hits.is_empty(),
        "Interface subtree must be skipped during indexing, found {iface_hits:?}"
    );
    assert!(meta.scanned_keys > 0);

    drop(db);
    let _ = fs::remove_dir_all(&dir);
}
