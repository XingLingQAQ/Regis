mod common;

use std::sync::atomic::{AtomicUsize, Ordering};

use common::{cancelled, seed, units, value};
use regis_backend::{
    AppCatalog, AppFootprintCollector, AppScanRoots, CancellationToken, KeyFlags, MemoryBackend,
    OverlayBackend,
};
use regis_core::{
    AppFilterQuery, AppFilterTarget, AppFootprintCategory, AppFootprintSummary, AppScope,
    CanonicalPath, CanonicalRoot, MatchConfidence, RegBackend, RegError, RegValueData, RegView,
    shield::{RiskTier, Shield},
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

#[test]
fn discover_keeps_separate_uninstall_sources_and_merges_matching_app_paths() {
    let (backend, roots) = setup_backend();

    // 1. HKLM 64-bit: Acme Studio
    let acme_64 = hklm(
        RegView::Bits64,
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\AcmeStudio",
    );
    seed(&backend, &acme_64);
    backend
        .set_value(
            &acme_64,
            &value("DisplayName", RegValueData::string("Acme Studio")),
        )
        .unwrap();
    backend
        .set_value(
            &acme_64,
            &value("Publisher", RegValueData::string("Acme Corp")),
        )
        .unwrap();
    backend
        .set_value(
            &acme_64,
            &value("DisplayVersion", RegValueData::string("2.4.0")),
        )
        .unwrap();
    backend
        .set_value(
            &acme_64,
            &value(
                "InstallLocation",
                RegValueData::string(r"C:\Program Files\Acme Studio\"),
            ),
        )
        .unwrap();
    backend
        .set_value(
            &acme_64,
            &value(
                "DisplayIcon",
                RegValueData::string(r#""C:\Program Files\Acme Studio\acmestudio.exe",0"#),
            ),
        )
        .unwrap();

    // 2. HKLM 32-bit duplicate of Acme Studio with additional helper exe in UninstallString
    let acme_32 = hklm(
        RegView::Bits32,
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\AcmeStudio32",
    );
    seed(&backend, &acme_32);
    backend
        .set_value(
            &acme_32,
            &value("DisplayName", RegValueData::string("Acme Studio")),
        )
        .unwrap();
    backend
        .set_value(
            &acme_32,
            &value("Publisher", RegValueData::string("Acme Corp")),
        )
        .unwrap();
    backend
        .set_value(
            &acme_32,
            &value(
                "UninstallString",
                RegValueData::string(r#""C:\Program Files\Acme Studio\acme-uninst.exe" /S"#),
            ),
        )
        .unwrap();

    // 3. HKCU 64-bit: Beta Note
    let beta_user = hkcu(
        RegView::Bits64,
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\BetaNote",
    );
    seed(&backend, &beta_user);
    backend
        .set_value(
            &beta_user,
            &value("DisplayName", RegValueData::string("Beta Note")),
        )
        .unwrap();
    backend
        .set_value(
            &beta_user,
            &value("Publisher", RegValueData::string("Beta Labs")),
        )
        .unwrap();

    // 4. HKCU 32-bit: SystemComponent=1 must be ignored; Alpha Tool must be included
    let hidden = hkcu(
        RegView::Bits32,
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\HiddenComp",
    );
    seed(&backend, &hidden);
    backend
        .set_value(
            &hidden,
            &value("DisplayName", RegValueData::string("Hidden")),
        )
        .unwrap();
    backend
        .set_value(&hidden, &value("SystemComponent", RegValueData::Dword(1)))
        .unwrap();

    let alpha_32 = hkcu(
        RegView::Bits32,
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\AlphaTool",
    );
    seed(&backend, &alpha_32);
    backend
        .set_value(
            &alpha_32,
            &value("DisplayName", RegValueData::string("Alpha Tool")),
        )
        .unwrap();

    // App Paths: one matching Acme Studio by install_location, one standalone
    let acme_cli_path = hklm(
        RegView::Bits64,
        r"Software\Microsoft\Windows\CurrentVersion\App Paths\acme-cli.exe",
    );
    seed(&backend, &acme_cli_path);
    backend
        .set_value(
            &acme_cli_path,
            &value(
                "",
                RegValueData::string(r"C:\Program Files\Acme Studio\acme-cli.exe"),
            ),
        )
        .unwrap();

    let standalone_path = hklm(
        RegView::Bits64,
        r"Software\Microsoft\Windows\CurrentVersion\App Paths\ZedTool.exe",
    );
    seed(&backend, &standalone_path);
    backend
        .set_value(
            &standalone_path,
            &value("", RegValueData::string(r"D:\Tools\ZedTool\ZedTool.exe")),
        )
        .unwrap();

    let apps =
        AppCatalog::discover_with_roots(&backend, &roots, &CancellationToken::new()).unwrap();
    let names: Vec<&str> = apps.iter().map(|a| a.display_name.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "Acme Studio",
            "Acme Studio",
            "Alpha Tool",
            "Beta Note",
            "ZedTool"
        ]
    );
    let acme = apps
        .iter()
        .find(|a| a.uninstall_key.as_ref() == Some(&acme_64))
        .unwrap();
    let other = apps
        .iter()
        .find(|a| a.uninstall_key.as_ref() == Some(&acme_32))
        .unwrap();
    assert_eq!(acme.scope, AppScope::Machine);
    assert_eq!(acme.reg_view, RegView::Bits64);
    assert_eq!(other.reg_view, RegView::Bits32);
    assert_ne!(acme.id, other.id);
    assert_eq!(acme.exe_names, vec!["acme-cli.exe", "acmestudio.exe"]);
    assert!(other.exe_names.contains(&"acme-uninst.exe".to_string()));
    let zed = &apps[4];
    assert_eq!(zed.uninstall_key, None);
    assert_eq!(zed.install_location.as_deref(), Some(r"D:\Tools\ZedTool"));
    assert_eq!(zed.exe_names, vec!["zedtool.exe"]);
}

#[test]
fn collect_covers_all_five_categories_exact_vs_heuristic_and_shield_risk_tiers() {
    let (backend, roots) = setup_backend();

    // Seed installed app
    let uninstall = hklm(
        RegView::Bits64,
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\AcmeStudio",
    );
    seed(&backend, &uninstall);
    backend
        .set_value(
            &uninstall,
            &value("DisplayName", RegValueData::string("Acme Studio")),
        )
        .unwrap();
    backend
        .set_value(
            &uninstall,
            &value("Publisher", RegValueData::string("Acme Corp")),
        )
        .unwrap();
    backend
        .set_value(
            &uninstall,
            &value(
                "InstallLocation",
                RegValueData::string(r"C:\Program Files\Acme Studio"),
            ),
        )
        .unwrap();
    backend
        .set_value(
            &uninstall,
            &value(
                "DisplayIcon",
                RegValueData::string(r"C:\Program Files\Acme Studio\acmestudio.exe,0"),
            ),
        )
        .unwrap();

    // 1. SoftwareConfig: Exact <Publisher>\<App> + Heuristic vendor key
    let exact_cfg = hkcu(RegView::Bits64, r"Software\Acme Corp\Acme Studio");
    seed(&backend, &exact_cfg);
    let heuristic_cfg = hkcu(RegView::Bits64, r"Software\Acme Studio Legacy");
    seed(&backend, &heuristic_cfg);

    // 2. UninstallAndAppPaths: App Paths exact match
    let app_path = hklm(
        RegView::Bits64,
        r"Software\Microsoft\Windows\CurrentVersion\App Paths\acmestudio.exe",
    );
    seed(&backend, &app_path);
    backend
        .set_value(
            &app_path,
            &value(
                "",
                RegValueData::string(r"C:\Program Files\Acme Studio\acmestudio.exe"),
            ),
        )
        .unwrap();

    // 3. StartupAndServices: Run exact + Run heuristic + Service exact (T0)
    let run_key = hkcu(
        RegView::Bits64,
        r"Software\Microsoft\Windows\CurrentVersion\Run",
    );
    seed(&backend, &run_key);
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
                "Acme Studio Helper",
                RegValueData::string(r"D:\Other\helper.exe"),
            ),
        )
        .unwrap();

    let svc_key = hklm(
        RegView::Bits64,
        r"SYSTEM\CurrentControlSet\Services\AcmeUpdater",
    );
    seed(&backend, &svc_key);
    backend
        .set_value(
            &svc_key,
            &value(
                "ImagePath",
                RegValueData::string(r"C:\Program Files\Acme Studio\updater.exe"),
            ),
        )
        .unwrap();

    // 4. AssociationsAndShell: Applications exact + shell command exact + heuristic
    let classes_app = hkcu(
        RegView::Bits64,
        r"Software\Classes\Applications\acmestudio.exe",
    );
    seed(&backend, &classes_app);
    let shell_cmd = hklm(
        RegView::Bits64,
        r"Software\Classes\.acme\shell\open\command",
    );
    seed(&backend, &shell_cmd);
    backend
        .set_value(
            &shell_cmd,
            &value(
                "",
                RegValueData::string(r#""C:\Program Files\Acme Studio\acmestudio.exe" "%1""#),
            ),
        )
        .unwrap();
    let heuristic_cmd = hkcu(
        RegView::Bits64,
        r"Software\Classes\.oldacme\shell\open\command",
    );
    seed(&backend, &heuristic_cmd);
    backend
        .set_value(
            &heuristic_cmd,
            &value("", RegValueData::string(r#"D:\Old\acmestudio.exe "%1""#)),
        )
        .unwrap();

    // 5. SystemTraces: AppCompatFlags, MuiCache, FirewallRules
    let compat = hkcu(
        RegView::Bits64,
        r"Software\Microsoft\Windows NT\CurrentVersion\AppCompatFlags\Layers",
    );
    seed(&backend, &compat);
    backend
        .set_value(
            &compat,
            &value(
                r"C:\Program Files\Acme Studio\acmestudio.exe",
                RegValueData::string("~ HIGHDPIAWARE"),
            ),
        )
        .unwrap();

    let mui = hkcu(
        RegView::Bits64,
        r"Software\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache",
    );
    seed(&backend, &mui);
    backend
        .set_value(
            &mui,
            &value(
                r"D:\Portable\acmestudio.exe.FriendlyAppName",
                RegValueData::string("Acme Studio"),
            ),
        )
        .unwrap();

    let fw = hklm(
        RegView::Bits64,
        r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules",
    );
    seed(&backend, &fw);
    backend
        .set_value(
            &fw,
            &value(
                "{ACME-FW-1}",
                RegValueData::string(
                    r"v2.31|Action=Allow|Active=TRUE|App=C:\Program Files\Acme Studio\acmestudio.exe|Name=Acme Studio|",
                ),
            ),
        )
        .unwrap();

    let apps =
        AppCatalog::discover_with_roots(&backend, &roots, &CancellationToken::new()).unwrap();
    assert_eq!(apps.len(), 1);

    let progress_calls = AtomicUsize::new(0);
    let items = AppFootprintCollector::collect_with_roots(
        &backend,
        &roots,
        &Shield::new(),
        &AppFilterTarget::installed(apps[0].clone()),
        &CancellationToken::new(),
        |_| {
            progress_calls.fetch_add(1, Ordering::Relaxed);
        },
    )
    .unwrap();
    assert!(progress_calls.load(Ordering::Relaxed) > 0);

    let summary = AppFootprintSummary::from_items(&items);
    for cat in AppFootprintCategory::ALL {
        assert!(
            summary.by_category.get(&cat).copied().unwrap_or(0) > 0,
            "missing category {cat:?}"
        );
    }

    // Verify Exact vs Heuristic distinctions
    assert!(
        items
            .iter()
            .any(|i| i.path == exact_cfg && i.confidence == MatchConfidence::Exact)
    );
    assert!(
        items
            .iter()
            .any(|i| i.path == heuristic_cfg && i.confidence == MatchConfidence::Heuristic)
    );
    assert!(
        items
            .iter()
            .any(|i| i.path == uninstall && i.confidence == MatchConfidence::Exact)
    );
    assert!(items.iter().any(|i| i.path == svc_key
        && i.confidence == MatchConfidence::Exact
        && i.risk_tier == RiskTier::T0));
    assert!(items.iter().any(|i| i.path == run_key
        && i.value_name.as_deref() == Some("AcmeAutoStart")
        && i.confidence == MatchConfidence::Exact
        && i.risk_tier == RiskTier::T1));
    assert!(items.iter().any(|i| i.path == run_key
        && i.value_name.as_deref() == Some("Acme Studio Helper")
        && i.confidence == MatchConfidence::Heuristic));
    assert!(items.iter().any(|i| i.path == shell_cmd
        && i.confidence == MatchConfidence::Exact
        && i.risk_tier == RiskTier::T1));
    assert!(
        items
            .iter()
            .any(|i| i.path == heuristic_cmd && i.confidence == MatchConfidence::Heuristic)
    );
    assert!(items.iter().any(|i| i.path == fw
        && i.confidence == MatchConfidence::Exact
        && i.risk_tier == RiskTier::T0));
    assert!(
        items
            .iter()
            .any(|i| i.path == mui && i.confidence == MatchConfidence::Heuristic)
    );

    // Verify AppFilterQuery works on collected items
    let t0_exact = AppFilterQuery {
        categories: vec![],
        confidence: Some(MatchConfidence::Exact),
        risk_tiers: vec![RiskTier::T0],
        keyword: None,
    }
    .filter(&items);
    assert_eq!(t0_exact.len(), 2); // Service + FirewallRules
}

#[test]
fn portable_keyword_scan_returns_heuristic_matches_and_rejects_empty_keyword() {
    let (backend, roots) = setup_backend();

    let cfg = hkcu(RegView::Bits64, r"Software\PortablePad");
    seed(&backend, &cfg);
    let mui = hkcu(
        RegView::Bits64,
        r"Software\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache",
    );
    seed(&backend, &mui);
    backend
        .set_value(
            &mui,
            &value(
                r"E:\USB\PortablePad\portablepad.exe.FriendlyAppName",
                RegValueData::string("PortablePad"),
            ),
        )
        .unwrap();

    let err = AppFootprintCollector::collect_with_roots(
        &backend,
        &roots,
        &Shield::new(),
        &AppFilterTarget::Keyword("   ".into()),
        &CancellationToken::new(),
        |_| {},
    )
    .unwrap_err();
    assert!(matches!(err, RegError::InvalidPath(_)));

    let items = AppFootprintCollector::collect_with_roots(
        &backend,
        &roots,
        &Shield::new(),
        &AppFilterTarget::Keyword("PortablePad".into()),
        &CancellationToken::new(),
        |_| {},
    )
    .unwrap();
    assert_eq!(items.len(), 2);
    assert!(
        items
            .iter()
            .all(|i| i.confidence == MatchConfidence::Heuristic)
    );
}

#[test]
fn symlinks_are_never_followed_during_discover_or_collect() {
    let (backend, roots) = setup_backend();

    let uninstall_root = hklm(
        RegView::Bits64,
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
    );
    seed(&backend, &uninstall_root);
    let link_uninstall = uninstall_root.join(&units("LinkedApp")).unwrap();
    backend
        .create_key_with_flags(
            &link_uninstall,
            KeyFlags {
                volatile: false,
                symbolic_link: true,
            },
        )
        .unwrap();
    backend
        .set_value(
            &link_uninstall,
            &value("DisplayName", RegValueData::string("LinkedApp")),
        )
        .unwrap();

    let software_root = hkcu(RegView::Bits64, "Software");
    seed(&backend, &software_root);
    let link_cfg = software_root.join(&units("LinkedApp")).unwrap();
    backend
        .create_key_with_flags(
            &link_cfg,
            KeyFlags {
                volatile: false,
                symbolic_link: true,
            },
        )
        .unwrap();

    let apps =
        AppCatalog::discover_with_roots(&backend, &roots, &CancellationToken::new()).unwrap();
    assert!(apps.is_empty());

    let items = AppFootprintCollector::collect_with_roots(
        &backend,
        &roots,
        &Shield::new(),
        &AppFilterTarget::Keyword("LinkedApp".into()),
        &CancellationToken::new(),
        |_| {},
    )
    .unwrap();
    assert!(items.is_empty());
}

#[test]
fn cancellation_stops_discover_and_collect_immediately() {
    let (backend, roots) = setup_backend();
    for name in ["AlphaOne", "AlphaTwo", "AlphaThree"] {
        seed(
            &backend,
            &hkcu(RegView::Bits64, &format!(r"Software\{name}")),
        );
    }

    let pre_cancelled = CancellationToken::new();
    pre_cancelled.cancel();
    assert!(cancelled(
        AppCatalog::discover_with_roots(&backend, &roots, &pre_cancelled).unwrap_err()
    ));
    assert!(cancelled(
        AppFootprintCollector::collect_with_roots(
            &backend,
            &roots,
            &Shield::new(),
            &AppFilterTarget::Keyword("Alpha".into()),
            &pre_cancelled,
            |_| {},
        )
        .unwrap_err()
    ));

    let mid_cancel = CancellationToken::new();
    let seen = AtomicUsize::new(0);
    let err = AppFootprintCollector::collect_with_roots(
        &backend,
        &roots,
        &Shield::new(),
        &AppFilterTarget::Keyword("Alpha".into()),
        &mid_cancel,
        |_| {
            seen.fetch_add(1, Ordering::Relaxed);
            mid_cancel.cancel();
        },
    )
    .unwrap_err();
    assert!(cancelled(err));
    assert_eq!(seen.load(Ordering::Relaxed), 1);
}

#[test]
fn overlay_backend_is_supported_seamlessly() {
    let (memory, roots) = setup_backend();
    let software_root = hkcu(RegView::Bits64, "Software");
    seed(&memory, &software_root);

    let overlay = OverlayBackend::new(std::sync::Arc::new(memory));
    let staged_key = hkcu(RegView::Bits64, r"Software\OverlayOnlyApp");
    overlay.create_key(&staged_key).unwrap();

    let items = AppFootprintCollector::collect_with_roots(
        &overlay,
        &roots,
        &Shield::new(),
        &AppFilterTarget::Keyword("OverlayOnlyApp".into()),
        &CancellationToken::new(),
        |_| {},
    )
    .unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].path, staged_key);
    assert_eq!(items[0].category, AppFootprintCategory::SoftwareConfig);
}

#[test]
fn intermediate_registry_link_is_skipped_without_aborting_app_scan() {
    use regis_backend::RegistryReader;
    use regis_core::{
        RegReadBackend, RegResult,
        backend::CanonicalKeyNode,
        model::{AclSummary, KeyMeta},
        tx::RawValue,
    };

    struct IntermediateLinkReader {
        inner: MemoryBackend,
        blocked_prefixes: Vec<CanonicalPath>,
    }

    impl IntermediateLinkReader {
        fn is_blocked(&self, path: &CanonicalPath) -> bool {
            self.blocked_prefixes
                .iter()
                .any(|prefix| path.is_within(prefix))
        }
    }

    impl RegReadBackend for IntermediateLinkReader {
        fn list_subkeys(&self, path: &CanonicalPath) -> RegResult<Vec<CanonicalKeyNode>> {
            if self.is_blocked(path) {
                return Err(RegError::Unsupported("intermediate registry link".into()));
            }
            self.inner.list_subkeys(path)
        }
        fn list_values(&self, path: &CanonicalPath) -> RegResult<Vec<RawValue>> {
            if self.is_blocked(path) {
                return Err(RegError::Unsupported("intermediate registry link".into()));
            }
            self.inner.list_values(path)
        }
        fn get_key_meta(&self, path: &CanonicalPath) -> RegResult<KeyMeta> {
            if self.is_blocked(path) {
                return Err(RegError::Unsupported("intermediate registry link".into()));
            }
            self.inner.get_key_meta(path)
        }
        fn read_value(&self, path: &CanonicalPath, name: &[u16]) -> RegResult<RawValue> {
            if self.is_blocked(path) {
                return Err(RegError::Unsupported("intermediate registry link".into()));
            }
            self.inner.read_value(path, name)
        }
        fn read_acl(&self, path: &CanonicalPath) -> RegResult<AclSummary> {
            if self.is_blocked(path) {
                return Err(RegError::Unsupported("intermediate registry link".into()));
            }
            self.inner.read_acl(path)
        }
    }

    impl RegistryReader for IntermediateLinkReader {
        fn subkey_names(
            &self,
            path: &CanonicalPath,
            cancel: &CancellationToken,
        ) -> RegResult<Vec<Vec<u16>>> {
            if self.is_blocked(path) {
                return Err(RegError::Unsupported("intermediate registry link".into()));
            }
            self.inner.subkey_names(path, cancel)
        }
        fn is_link(&self, path: &CanonicalPath) -> RegResult<bool> {
            if self.is_blocked(path) {
                return Err(RegError::Unsupported("intermediate registry link".into()));
            }
            self.inner.is_link(path)
        }
    }

    let (memory, roots) = setup_backend();

    // Seed accessible entries across categories alongside blocked intermediate-link branches.
    let cfg_key = hkcu(RegView::Bits64, r"Software\NovaApp");
    seed(&memory, &cfg_key);

    let uninstall_key = hklm(
        RegView::Bits64,
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\NovaApp",
    );
    seed(&memory, &uninstall_key);
    memory
        .set_value(
            &uninstall_key,
            &value("DisplayName", RegValueData::string("NovaApp")),
        )
        .unwrap();

    let run_key = hkcu(
        RegView::Bits64,
        r"Software\Microsoft\Windows\CurrentVersion\Run",
    );
    seed(&memory, &run_key);
    memory
        .set_value(
            &run_key,
            &value(
                "NovaApp",
                RegValueData::string(r"C:\Program Files\NovaApp\nova.exe"),
            ),
        )
        .unwrap();

    let classes_key = hklm(
        RegView::Bits64,
        r"Software\Classes\NovaApp.Document\shell\open\command",
    );
    seed(&memory, &classes_key);
    memory
        .set_value(
            &classes_key,
            &value(
                "",
                RegValueData::string(r#""C:\Program Files\NovaApp\nova.exe" "%1""#),
            ),
        )
        .unwrap();

    let trace_key = hkcu(
        RegView::Bits64,
        r"Software\Microsoft\Windows NT\CurrentVersion\AppCompatFlags\Layers",
    );
    seed(&memory, &trace_key);
    memory
        .set_value(
            &trace_key,
            &value(
                r"C:\Program Files\NovaApp\nova.exe",
                RegValueData::string("RUNASADMIN"),
            ),
        )
        .unwrap();

    let reader = IntermediateLinkReader {
        inner: memory,
        blocked_prefixes: vec![
            hklm(RegView::Bits64, r"SYSTEM\CurrentControlSet\Services"),
            hkcu(RegView::Bits64, r"Software\Classes"),
            hklm(
                RegView::Bits64,
                r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
            ),
        ],
    };

    let apps = AppCatalog::discover_with_roots(&reader, &roots, &CancellationToken::new()).unwrap();
    assert_eq!(apps.len(), 1);
    assert_eq!(apps[0].display_name, "NovaApp");

    let items = AppFootprintCollector::collect_with_roots(
        &reader,
        &roots,
        &Shield::new(),
        &AppFilterTarget::Keyword("NovaApp".into()),
        &CancellationToken::new(),
        |_| {},
    )
    .unwrap();
    let categories: std::collections::BTreeSet<_> = items.iter().map(|i| i.category).collect();
    assert!(categories.contains(&AppFootprintCategory::SoftwareConfig));
    assert!(categories.contains(&AppFootprintCategory::UninstallAndAppPaths));
    assert!(categories.contains(&AppFootprintCategory::StartupAndServices));
    assert!(categories.contains(&AppFootprintCategory::AssociationsAndShell));
    assert!(categories.contains(&AppFootprintCategory::SystemTraces));
}

#[test]
fn app_paths_merges_chrome_into_google_chrome_and_skips_windows_system_stubs() {
    let (backend, roots) = setup_backend();

    // Google Chrome Uninstall entry (WOW6432Node, no InstallLocation, UninstallString uses setup.exe)
    let chrome_uninstall = hklm(
        RegView::Bits64,
        r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\Google Chrome",
    );
    seed(&backend, &chrome_uninstall);
    backend
        .set_value(
            &chrome_uninstall,
            &value("DisplayName", RegValueData::string("Google Chrome")),
        )
        .unwrap();
    backend
        .set_value(
            &chrome_uninstall,
            &value("Publisher", RegValueData::string("Google LLC")),
        )
        .unwrap();
    backend
        .set_value(
            &chrome_uninstall,
            &value(
                "UninstallString",
                RegValueData::string(
                    r#""C:\Program Files\Google\Chrome\Application\131.0.0.0\Installer\setup.exe" --uninstall"#,
                ),
            ),
        )
        .unwrap();

    // App Paths\chrome.exe pointing to Chrome's Application dir
    let chrome_app_path = hklm(
        RegView::Bits64,
        r"Software\Microsoft\Windows\CurrentVersion\App Paths\chrome.exe",
    );
    seed(&backend, &chrome_app_path);
    backend
        .set_value(
            &chrome_app_path,
            &value(
                "",
                RegValueData::string(r"C:\Program Files\Google\Chrome\Application\chrome.exe"),
            ),
        )
        .unwrap();
    backend
        .set_value(
            &chrome_app_path,
            &value(
                "Path",
                RegValueData::string(r"C:\Program Files\Google\Chrome\Application"),
            ),
        )
        .unwrap();

    // Windows system App Paths stubs that must be filtered out
    for (subkey, default_path) in [
        ("cmmgr32.exe", r"%SystemRoot%\System32\cmmgr32.exe"),
        (
            "dfshim.dll",
            r"C:\Windows\Microsoft.NET\Framework64\v4.0.30319\dfshim.dll",
        ),
        ("install.exe", r"C:\Windows\System32\install.exe"),
        ("fsquirt.exe", r"%SystemRoot%\System32\fsquirt.exe"),
        (
            "licensemanagershellext.exe",
            r"C:\Windows\SysWOW64\LicenseManagerShellExt.exe",
        ),
    ] {
        let key = hklm(
            RegView::Bits64,
            &format!(r"Software\Microsoft\Windows\CurrentVersion\App Paths\{subkey}"),
        );
        seed(&backend, &key);
        backend
            .set_value(&key, &value("", RegValueData::string(default_path)))
            .unwrap();
    }

    let apps =
        AppCatalog::discover_with_roots(&backend, &roots, &CancellationToken::new()).unwrap();
    assert_eq!(
        apps.len(),
        1,
        "chrome must merge into Google Chrome and system stubs must be skipped; got: {apps:?}"
    );
    assert_eq!(apps[0].display_name, "Google Chrome");
    assert!(
        apps[0].exe_names.iter().any(|e| e == "chrome.exe"),
        "expected chrome.exe merged into Google Chrome, got: {:?}",
        apps[0].exe_names
    );
    assert_eq!(
        apps[0].install_location.as_deref(),
        Some(r"C:\Program Files\Google\Chrome\Application")
    );
}

#[test]
fn portable_scan_skips_heavy_classes_subtrees_and_avoids_duplicate_software_views() {
    let backend = MemoryBackend::new();
    backend.mount_root(CanonicalRoot::Hklm).unwrap();
    backend
        .mount_root(CanonicalRoot::Hku(TEST_SID.into()))
        .unwrap();

    // Portable software config under HKCU\Software
    let portable = hkcu(RegView::Bits64, r"Software\AcmePortable");
    seed(&backend, &portable);
    backend
        .set_value(&portable, &value("Version", RegValueData::string("1.0")))
        .unwrap();

    // Heavy COM/CLSID subtree under HKLM\Software\Classes must be skipped
    let clsid_entry = hklm(
        RegView::Bits64,
        r"Software\Classes\CLSID\{11111111-1111-1111-1111-111111111111}\InprocServer32",
    );
    seed(&backend, &clsid_entry);
    backend
        .set_value(
            &clsid_entry,
            &value(
                "",
                RegValueData::string(r"C:\Portable\AcmePortable\com.dll"),
            ),
        )
        .unwrap();

    let roots = AppScanRoots::with_user_sid(TEST_SID);
    let target = AppFilterTarget::keyword("AcmePortable");
    let items = AppFootprintCollector::collect_with_roots(
        &backend,
        &roots,
        &Shield::new(),
        &target,
        &CancellationToken::new(),
        |_| {},
    )
    .unwrap();

    assert_eq!(
        items.len(),
        1,
        "expected only the 64-bit HKCU Software key (no CLSID scan, no duplicate 32-bit view), got: {items:?}"
    );
    assert_eq!(items[0].path.view, RegView::Bits64);
    assert_eq!(items[0].path, portable);
}
