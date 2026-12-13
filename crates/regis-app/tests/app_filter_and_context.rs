mod common;
use common::*;
use regis_app::controller::HostAction;
use regis_core::{
    CanonicalPath, CanonicalRoot, RegBackend, RegReadBackend, RegValueData, RegView, tx::RawValue,
};
use regis_d2d::ui::{ActiveModal, LoadState, ToolboxTab, UiCommand, UiState};
use std::time::{Duration, Instant};

fn canonical(root: CanonicalRoot, subkey: &str) -> CanonicalPath {
    CanonicalPath::new(root, RegView::Bits64, subkey.encode_utf16().collect()).unwrap()
}

fn str_val(name: &str, value: &str) -> RawValue {
    RawValue {
        name: name.encode_utf16().collect(),
        data: RegValueData::string(value),
    }
}

fn create_chain(memory: &regis_backend::MemoryBackend, target: &CanonicalPath) {
    let mut chain = vec![target.clone()];
    while let Some(parent) = chain.last().and_then(CanonicalPath::parent) {
        if parent.subkey.is_empty() {
            break;
        }
        chain.push(parent);
    }
    for key in chain.into_iter().rev() {
        let _ = memory.create_key(&key);
    }
}

fn wait_until(
    app: &mut regis_app::controller::AppController<'_>,
    state: &mut UiState,
    cond: impl Fn(&UiState) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !cond(state) {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for background event"
        );
        app.poll(state);
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn decode_utf16le_reg(bytes: &[u8]) -> String {
    assert!(bytes.starts_with(&[0xff, 0xfe]), "expected UTF-16LE BOM");
    let units: Vec<u16> = bytes[2..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|chunk| u16::from_le_bytes(*chunk))
        .collect();
    String::from_utf16(&units).unwrap()
}

#[test]
fn app_catalog_select_refresh_and_export_reg_work_asynchronously() {
    let fixture = Fixture::new();
    let uninstall = canonical(
        CanonicalRoot::Hklm,
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\AcmeStudio",
    );
    create_chain(&fixture.memory, &uninstall);
    fixture
        .memory
        .set_value(&uninstall, &str_val("DisplayName", "Acme Studio"))
        .unwrap();
    fixture
        .memory
        .set_value(&uninstall, &str_val("Publisher", "Acme Corp"))
        .unwrap();
    fixture
        .memory
        .set_value(&uninstall, &str_val("DisplayVersion", "2.4.0"))
        .unwrap();
    fixture
        .memory
        .set_value(
            &uninstall,
            &str_val("InstallLocation", r"C:\Program Files\Acme Studio"),
        )
        .unwrap();

    let cfg = canonical(CanonicalRoot::Hku(SID.into()), r"Software\Acme Studio");
    create_chain(&fixture.memory, &cfg);
    fixture
        .memory
        .set_value(&cfg, &str_val("Theme", "Light"))
        .unwrap();

    let (mut app, mut state) = fixture.controller();

    app.dispatch(&mut state, UiCommand::LoadInstalledApps);
    assert_eq!(state.app_filter.apps_state, LoadState::Loading);
    wait_until(&mut app, &mut state, |s| {
        s.app_filter.apps_state == LoadState::Ready
    });
    assert_eq!(state.app_filter.apps.len(), 1);
    let acme = state.app_filter.apps[0].clone();
    assert_eq!(acme.name, "Acme Studio");
    assert_eq!(acme.publisher, "Acme Corp");
    assert_eq!(acme.version, "2.4.0");

    // Second load serves from cache synchronously.
    state.app_filter.apps.clear();
    state.app_filter.apps_state = LoadState::Loading;
    app.dispatch(&mut state, UiCommand::LoadInstalledApps);
    assert_eq!(state.app_filter.apps_state, LoadState::Ready);
    assert_eq!(state.app_filter.apps.len(), 1);

    // Select installed app and collect footprints asynchronously.
    app.dispatch(&mut state, UiCommand::SelectApp(acme.id.clone()));
    assert_eq!(state.app_filter.hits_state, LoadState::Loading);
    wait_until(&mut app, &mut state, |s| {
        s.app_filter.hits_state == LoadState::Ready
    });
    assert!(!state.app_filter.hits.is_empty());
    assert_eq!(
        state.app_filter.apps[0].hit_count,
        state.app_filter.hits.len()
    );
    assert!(
        state
            .app_filter
            .hits
            .iter()
            .any(|hit| hit.path.contains("Acme Studio"))
    );

    // Refresh re-runs the current app filter scan.
    app.dispatch(&mut state, UiCommand::RefreshAppFilter);
    assert_eq!(state.app_filter.hits_state, LoadState::Loading);
    wait_until(&mut app, &mut state, |s| {
        s.app_filter.hits_state == LoadState::Ready
    });
    assert!(!state.app_filter.hits.is_empty());

    // Export current app hits as .reg v5.
    app.dispatch(&mut state, UiCommand::ExportAppReg(acme.id));
    let deadline = Instant::now() + Duration::from_secs(5);
    let save = loop {
        app.poll(&mut state);
        if let Some(action) = app
            .drain_host_actions()
            .into_iter()
            .find(|a| matches!(a, HostAction::Save { .. }))
        {
            break action;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for app export"
        );
        std::thread::sleep(Duration::from_millis(1));
    };
    let HostAction::Save {
        suggested_name,
        contents,
    } = save
    else {
        unreachable!();
    };
    assert!(suggested_name.ends_with(".reg"));
    let reg_text = decode_utf16le_reg(&contents);
    assert!(reg_text.contains("Windows Registry Editor Version 5.00"));
    assert!(reg_text.contains("AcmeStudio"));
}

#[test]
fn portable_keyword_scan_populates_portable_entry_and_hits() {
    let fixture = Fixture::new();
    let portable_key = canonical(CanonicalRoot::Hku(SID.into()), r"Software\ZetaPortable");
    create_chain(&fixture.memory, &portable_key);
    fixture
        .memory
        .set_value(&portable_key, &str_val("Mode", "Fast"))
        .unwrap();

    let (mut app, mut state) = fixture.controller();
    app.dispatch(
        &mut state,
        UiCommand::ScanPortableApp("ZetaPortable".into()),
    );
    assert_eq!(state.app_filter.hits_state, LoadState::Loading);
    wait_until(&mut app, &mut state, |s| {
        s.app_filter.hits_state == LoadState::Ready
    });
    let selected = state
        .app_filter
        .selected_app_entry()
        .expect("portable selected");
    assert!(selected.portable);
    assert_eq!(selected.name, "ZetaPortable");
    assert!(selected.hit_count >= 1);
    assert!(
        state.app_filter.include_inferred,
        "portable scan must enable inferred hits so results are visible and exportable"
    );
    assert!(!state.app_filter.visible_hits().is_empty());
    assert!(
        state
            .app_filter
            .hits
            .iter()
            .any(|hit| hit.path.contains("ZetaPortable"))
    );

    let app_id = selected.id.clone();
    app.dispatch(&mut state, UiCommand::ExportAppReg(app_id));
    let mut exported = None;
    for _ in 0..200 {
        app.poll(&mut state);
        for action in app.drain_host_actions() {
            if let HostAction::Save { contents, .. } = action {
                exported = Some(contents);
            }
        }
        if exported.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let contents = exported.expect("portable scan export should produce HostAction::Save");
    let doc = regis_app::reg_file::parse(&contents).unwrap();
    assert!(!doc.operations.is_empty());
}

#[test]
fn tab_duplicate_close_right_and_close_others_keep_active_and_history_consistent() {
    let fixture = Fixture::new();
    let child = canonical(CanonicalRoot::Hku(SID.into()), r"Software\Fixture\Sub");
    fixture.memory.create_key(&child).unwrap();
    let (mut app, mut state) = fixture.controller();

    // Navigate in tab 1 so it has back history.
    app.dispatch(
        &mut state,
        UiCommand::Navigate(r"HKCU\Software\Fixture\Sub".into()),
    );
    assert!(state.active().can_back);
    let tab1 = state.tabs[0].id;

    // Duplicate tab 1 -> inserted right after tab 1 with cloned back history.
    app.dispatch(&mut state, UiCommand::DuplicateTab(tab1));
    assert_eq!(state.tabs.len(), 2);
    assert_eq!(state.active_tab, 1);
    assert_eq!(state.path(), r"HKEY_CURRENT_USER\Software\Fixture\Sub");
    assert!(state.active().can_back);
    app.dispatch(&mut state, UiCommand::Back);
    assert_eq!(state.path(), r"HKEY_CURRENT_USER\Software\Fixture");
    let tab2 = state.tabs[1].id;

    // Open two more tabs so we have [tab1, tab2, tab3, tab4] with tab4 active.
    app.dispatch(&mut state, UiCommand::OpenTab(r"HKCU\Software".into()));
    app.dispatch(
        &mut state,
        UiCommand::OpenTab(r"HKCU\Software\Fixture".into()),
    );
    assert_eq!(state.tabs.len(), 4);
    assert_eq!(state.active_tab, 3);

    // Close tabs to the right of tab2 -> active switches to tab2, tabs 3 & 4 removed.
    app.dispatch(&mut state, UiCommand::CloseTabsToRight(tab2));
    assert_eq!(state.tabs.len(), 2);
    assert_eq!(state.active().id, tab2);

    // Close other tabs keeping tab1 -> only tab1 remains and is active.
    app.dispatch(&mut state, UiCommand::CloseOtherTabs(tab1));
    assert_eq!(state.tabs.len(), 1);
    assert_eq!(state.active_tab, 0);
    assert_eq!(state.active().id, tab1);
    assert_eq!(state.path(), r"HKEY_CURRENT_USER\Software\Fixture\Sub");
}

#[test]
fn context_key_export_diagnostics_and_delete_go_through_pipeline() {
    let fixture = Fixture::new();
    let target = canonical(CanonicalRoot::Hku(SID.into()), r"Software\Fixture\Doomed");
    fixture.memory.create_key(&target).unwrap();
    fixture
        .memory
        .set_value(&target, &str_val("Marker", "Yes"))
        .unwrap();

    let (mut app, mut state) = fixture.controller();

    // 1. ExportKeyReg exports the specified key asynchronously.
    app.dispatch(
        &mut state,
        UiCommand::ExportKeyReg(r"HKCU\Software\Fixture\Doomed".into()),
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    let save = loop {
        app.poll(&mut state);
        if let Some(action) = app
            .drain_host_actions()
            .into_iter()
            .find(|a| matches!(a, HostAction::Save { .. }))
        {
            break action;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for key export"
        );
        std::thread::sleep(Duration::from_millis(1));
    };
    let HostAction::Save { contents, .. } = save else {
        unreachable!();
    };
    let reg_text = decode_utf16le_reg(&contents);
    assert!(reg_text.contains("Doomed"));
    assert!(reg_text.contains("Marker"));

    // 2. ScanKeyLinter and AnalyzeKeyBloat open modal and scan the specified key.
    for (cmd, expected_tab, kind) in [
        (
            UiCommand::ScanKeyLinter(r"HKCU\Software\Fixture\Doomed".into()),
            ToolboxTab::Linter,
            regis_d2d::ui::DiagnosticKind::Linter,
        ),
        (
            UiCommand::AnalyzeKeyBloat(r"HKCU\Software\Fixture\Doomed".into()),
            ToolboxTab::Bloat,
            regis_d2d::ui::DiagnosticKind::Bloat,
        ),
    ] {
        app.dispatch(&mut state, cmd);
        assert_eq!(state.active_modal, Some(ActiveModal::Toolbox(expected_tab)));
        assert!(!state.diagnostic_global);
        wait_until(&mut app, &mut state, |s| {
            s.diagnostic_slot(kind).state == LoadState::Ready
        });
        assert_eq!(state.diagnostic_slot(kind).progress, 1);
    }

    // 3. DeleteKey goes through WritePipeline + Shield confirmation + Undo journal.
    app.dispatch(&mut state, UiCommand::ToggleReadOnly);
    assert!(!state.read_only_lock);
    app.dispatch(
        &mut state,
        UiCommand::DeleteKey(r"HKCU\Software\Fixture\Doomed".into()),
    );
    assert_eq!(state.active_modal, Some(ActiveModal::DangerGuard));
    assert!(state.danger_guard.is_some());
    confirm(&mut app, &mut state);
    assert!(fixture.memory.get_key_meta(&target).is_err());
    assert_eq!(state.undo_depth, 1);

    // Undo restores the deleted key through WritePipeline.
    app.dispatch(&mut state, UiCommand::Undo);
    confirm(&mut app, &mut state);
    assert!(fixture.memory.get_key_meta(&target).is_ok());
}

#[test]
fn startup_cache_instant_select_and_manual_refresh_progress_work_end_to_end() {
    let fixture = Fixture::new();
    let uninstall = canonical(
        CanonicalRoot::Hklm,
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\NovaTool",
    );
    create_chain(&fixture.memory, &uninstall);
    fixture
        .memory
        .set_value(&uninstall, &str_val("DisplayName", "Nova Tool"))
        .unwrap();
    fixture
        .memory
        .set_value(&uninstall, &str_val("Publisher", "Nova Labs"))
        .unwrap();
    fixture
        .memory
        .set_value(
            &uninstall,
            &str_val("InstallLocation", r"C:\Program Files\Nova Tool"),
        )
        .unwrap();

    let cfg = canonical(CanonicalRoot::Hku(SID.into()), r"Software\Nova Tool");
    create_chain(&fixture.memory, &cfg);
    fixture
        .memory
        .set_value(&cfg, &str_val("Mode", "Turbo"))
        .unwrap();

    // Seed a pre-existing SQLite index DB + legacy JSON file to verify cache-first startup load
    // and automatic cleanup of legacy JSON cache.
    let cache_path = fixture.directory.0.join("registry_index.db");
    let legacy_json = fixture.directory.0.join("registry_index_v1.json");
    std::fs::write(&legacy_json, b"{}").unwrap();
    let roots = regis_backend::AppScanRoots::new(
        Some(CanonicalRoot::Hklm),
        Some(CanonicalRoot::Hku(SID.into())),
    );
    let cancel = std::sync::atomic::AtomicBool::new(false);
    regis_backend::RegistryIndexer::build_to_db_with_roots(
        fixture.memory.as_ref(),
        &roots,
        &regis_core::shield::Shield::new(),
        &cache_path,
        None,
        &cancel,
        |_| {},
    )
    .unwrap();
    assert!(cache_path.is_file());
    assert!(!legacy_json.exists());

    // Start controller with auto_index + cache_path enabled.
    let mut opts = fixture.options();
    opts.index_cache_path = Some(cache_path.clone());
    opts.auto_index = true;
    opts.auto_refresh_interval = Some(Duration::from_secs(600));
    let (mut app, mut state) =
        regis_app::controller::AppController::new(&fixture.router, opts).unwrap();

    // Wait for startup index to settle (cached SQLite load -> fresh background build + atomic swap).
    wait_until(&mut app, &mut state, |s| {
        s.app_filter.apps_state == LoadState::Ready
            && !s.app_filter.index_in_progress
            && !s.app_filter.index_from_cache
            && s.app_filter.index_last_updated_label == "刚刚更新"
    });
    assert_eq!(state.app_filter.apps.len(), 1);
    let nova = state.app_filter.apps[0].clone();
    assert_eq!(nova.name, "Nova Tool");
    assert!(nova.hit_count >= 1);

    // The dispatch returns immediately; even cached registry reads stay off the UI thread.
    app.dispatch(&mut state, UiCommand::SelectApp(nova.id.clone()));
    assert_eq!(state.app_filter.hits_state, LoadState::Loading);
    wait_until(&mut app, &mut state, |s| {
        s.app_filter.hits_state == LoadState::Ready
    });
    assert!(!state.app_filter.hits.is_empty());
    assert!(
        state
            .app_filter
            .hits
            .iter()
            .any(|hit| hit.path.contains("Nova Tool"))
    );

    // Add a new startup entry and trigger manual RefreshAppFilter.
    let run_key = canonical(
        CanonicalRoot::Hku(SID.into()),
        r"Software\Microsoft\Windows\CurrentVersion\Run",
    );
    create_chain(&fixture.memory, &run_key);
    fixture
        .memory
        .set_value(
            &run_key,
            &str_val("NovaTool", r"C:\Program Files\Nova Tool\nova.exe"),
        )
        .unwrap();

    let hits_before = state.app_filter.hits.len();
    app.dispatch(&mut state, UiCommand::RefreshAppFilter);
    assert!(state.app_filter.index_in_progress);
    assert_eq!(state.app_filter.hits_state, LoadState::Loading);

    let mut saw_progress = false;
    let deadline = Instant::now() + Duration::from_secs(5);
    while state.app_filter.index_in_progress || state.app_filter.hits_state != LoadState::Ready {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for manual refresh"
        );
        if app.poll(&mut state) && state.app_filter.index_in_progress {
            saw_progress = true;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(
        saw_progress || state.app_filter.index_progress >= 1.0,
        "expected progress reporting during manual refresh"
    );
    assert!(!state.app_filter.index_from_cache);
    assert_eq!(state.app_filter.index_last_updated_label, "刚刚更新");
    assert!(
        state.app_filter.hits.len() > hits_before
            && state
                .app_filter
                .hits
                .iter()
                .any(|hit| hit.path.contains(r"\Run")),
        "manual refresh should pick up newly added startup entry"
    );

    // Verify clean shutdown with periodic refresh thread active.
    app.shutdown().unwrap();
}
