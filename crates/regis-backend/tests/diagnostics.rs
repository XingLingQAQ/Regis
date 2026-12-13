mod common;
use common::*;
use regis_backend::{
    BloatAnalyzer, CancellationToken, DeadReferenceLinter, MemoryBackend,
    diagnostics::{
        DeadReferenceStatus, FileStatus, ReferenceEnvironment, command_line_args,
        executable_candidates,
    },
};
use regis_core::{RegBackend, RegResult, RegValueData, RegView};
#[test]
fn diagnostics_and_capture_report_each_visited_key_without_a_polling_worker() {
    let backend = MemoryBackend::new();
    let root = path("Progress");
    seed(&backend, &root);
    for name in ["One", "Two"] {
        backend
            .create_key(&root.join(&name.encode_utf16().collect::<Vec<_>>()).unwrap())
            .unwrap();
    }
    let count = std::sync::atomic::AtomicUsize::new(0);
    let progress = || {
        count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    };
    let cancel = CancellationToken::new();
    let entries = BloatAnalyzer::new(&backend)
        .analyze_with_progress(&root, &cancel, &progress)
        .unwrap();
    assert_eq!(entries.len(), 3);
    assert_eq!(count.swap(0, std::sync::atomic::Ordering::Relaxed), 3);
    DeadReferenceLinter::new(&backend)
        .scan_with_environment_and_progress(&root, &Env, &cancel, &progress)
        .unwrap();
    assert_eq!(count.swap(0, std::sync::atomic::Ordering::Relaxed), 3);
    let snapshot =
        regis_backend::capture::capture_read_with_progress(&backend, &[root], &cancel, &progress)
            .unwrap();
    assert_eq!(snapshot.keys.len(), 3);
    assert_eq!(count.load(std::sync::atomic::Ordering::Relaxed), 3);
}

#[test]
fn global_scans_deduplicate_roots_skip_links_and_cancel_between_keys() {
    let backend = MemoryBackend::new();
    let first = path("GlobalA");
    let second = path("GlobalB");
    seed(&backend, &first);
    seed(&backend, &second);
    let link = first
        .join(&"Link".encode_utf16().collect::<Vec<_>>())
        .unwrap();
    backend.create_key(&link).unwrap();
    backend
        .set_value(
            &link,
            &value("SymbolicLinkValue", RegValueData::Link(vec![1])),
        )
        .unwrap();
    let roots = [
        first.clone(),
        second.clone(),
        first.clone(),
        path("Missing"),
    ];
    let entries = BloatAnalyzer::new(&backend)
        .analyze_roots(&roots, &CancellationToken::new(), &|_| {})
        .unwrap();
    assert_eq!(entries.len(), 2);
    let count = std::sync::atomic::AtomicUsize::new(0);
    let cancel = CancellationToken::new();
    let result = BloatAnalyzer::new(&backend).analyze_roots(&roots, &cancel, &|_| {
        count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        cancel.cancel();
    });
    assert!(cancelled(result.unwrap_err()));
    assert_eq!(count.load(std::sync::atomic::Ordering::Relaxed), 1);
    let seen = std::sync::Mutex::new(Vec::new());
    DeadReferenceLinter::new(&backend)
        .scan_roots(&roots, &CancellationToken::new(), &|p| {
            seen.lock().unwrap().push(p.clone())
        })
        .unwrap();
    let mut seen = seen.into_inner().unwrap();
    seen.sort();
    let mut expected = vec![first, second];
    expected.sort();
    assert_eq!(seen, expected);
}

struct Env;
impl ReferenceEnvironment for Env {
    fn variable(&self, n: &str) -> RegResult<Option<String>> {
        Ok(n.eq_ignore_ascii_case("SystemRoot")
            .then(|| r"C:\Windows".into()))
    }
    fn probe(&self, p: &str) -> RegResult<FileStatus> {
        Ok(if p.starts_with(r"\\") || p.starts_with("Z:") {
            FileStatus::Offline
        } else if p.contains("present") || p.contains("SysWOW64") {
            FileStatus::Exists
        } else {
            FileStatus::Missing
        })
    }
}
fn scan(
    command: &str,
    service: bool,
    view: RegView,
) -> Vec<regis_backend::diagnostics::DeadReference> {
    let b = MemoryBackend::new();
    let mut p = path(if service { "Services\\Test" } else { "Run" });
    p.view = view;
    seed(&b, &p);
    b.set_value(&p, &value("ImagePath", RegValueData::string(command)))
        .unwrap();
    DeadReferenceLinter::new(&b)
        .scan_with_environment(&p, &Env, &CancellationToken::new())
        .unwrap()
}
#[test]
fn quoted_missing_is_confirmed_unquoted_ambiguous_is_suspected() {
    let issues = scan(r#""C:\Program Files\gone.exe" /x"#, false, RegView::Bits64);
    assert_eq!(issues[0].status, DeadReferenceStatus::ConfirmedDead);
    assert!(issues[0].cleanup_allowed);
    let issues = scan(r"C:\Program Files\gone.exe /x", false, RegView::Bits64);
    assert!(
        issues
            .iter()
            .all(|i| i.status == DeadReferenceStatus::SuspectedDead)
    );
}
#[test]
fn network_aliases_relative_and_unresolved_are_unknown() {
    for command in [
        r"Z:\gone.exe",
        r"\\host\share\gone.exe",
        r"C:\Program Files\WindowsApps\gone.exe",
        "relative.exe",
        r"%MISSING%\x.exe",
    ] {
        assert!(
            scan(command, false, RegView::Bits64)
                .iter()
                .any(|i| i.status == DeadReferenceStatus::Unknown),
            "{command}"
        );
    }
}
#[test]
fn host_filesystem_is_not_used_to_classify_remote_or_offline_references() {
    let backend = MemoryBackend::new();
    let linter = DeadReferenceLinter::new(&backend);
    for root in [
        regis_core::CanonicalRoot::Remote {
            machine: "not-connected".into(),
            machine_guid: "guid".into(),
            root: regis_core::RemoteRoot::Hklm,
        },
        regis_core::CanonicalRoot::OfflineHive("image".into()),
    ] {
        let target = regis_core::CanonicalPath {
            root,
            ..path("Run")
        };
        assert!(matches!(
            linter.scan(&target, &CancellationToken::new()),
            Err(regis_core::RegError::Unsupported(_))
        ));
    }
}

#[test]
fn drive_relative_and_root_relative_references_are_unknown() {
    for command in [
        r#""C:missing.exe""#,
        r#""\missing.exe""#,
        r#""/missing.exe""#,
    ] {
        let issues = scan(command, false, RegView::Bits64);
        assert_eq!(issues[0].status, DeadReferenceStatus::Unknown);
        assert!(!issues[0].cleanup_allowed);
    }
}

#[test]
fn wow64_checks_native_candidate_and_respects_redirector_exemptions() {
    use regis_backend::classify_value_target;
    use regis_core::model::TargetStatus;
    struct Fixture;
    impl ReferenceEnvironment for Fixture {
        fn variable(&self, name: &str) -> RegResult<Option<String>> {
            Env.variable(name)
        }
        fn probe(&self, path: &str) -> RegResult<FileStatus> {
            Ok(if path == r"C:\Windows\System32\native.exe" {
                FileStatus::Exists
            } else if path == r"C:\Windows\SysWOW64\uncertain.exe" {
                FileStatus::Inaccessible
            } else {
                FileStatus::Missing
            })
        }
    }
    let classify = |p: &str| {
        classify_value_target(&RegValueData::string(p), RegView::Bits32, &Fixture).unwrap()
    };
    assert_eq!(
        classify(r"C:\Windows\System32\native.exe"),
        TargetStatus::Exists
    );
    assert_eq!(
        classify(r"C:\Windows\System32\uncertain.exe"),
        TargetStatus::Unknown
    );
    assert_eq!(
        classify(r"C:\Windows\System32\missing.exe"),
        TargetStatus::Missing
    );
    for folder in [
        r"drivers\etc",
        "driverstore",
        "CatRoot2",
        "spool",
        "logfiles",
    ] {
        let original = format!(r"C:\Windows\System32\{folder}\absent.exe");
        let report = scan(&original, false, RegView::Bits32);
        assert_eq!(report[0].status, DeadReferenceStatus::ConfirmedDead);
        assert_eq!(report[0].reference, original);
    }
    assert!(
        scan(
            r"C:\Windows\System32\spooler\alt.exe",
            false,
            RegView::Bits32
        )
        .is_empty()
    );
}
#[test]
fn systemroot_nt_prefix_and_wow64_redirection() {
    assert!(scan(r"\SystemRoot\System32\gone.exe", false, RegView::Bits32).is_empty());
    assert!(scan(r"\??\C:\Windows\System32\gone.exe", false, RegView::Bits32).is_empty());
    assert_eq!(
        scan(r"\SystemRoot\System32\gone.exe", false, RegView::Bits64)[0].status,
        DeadReferenceStatus::ConfirmedDead
    );
}
#[test]
fn services_and_drivers_never_offer_cleanup() {
    assert!(
        scan(r"C:\gone.exe", true, RegView::Bits64)
            .iter()
            .all(|i| !i.cleanup_allowed)
    );
    assert!(
        scan(r"C:\gone.sys", false, RegView::Bits64)
            .iter()
            .all(|i| !i.cleanup_allowed)
    );
}
#[test]
fn command_line_rules_and_dll_arguments() {
    assert_eq!(
        command_line_args(r#""C:\a b.exe" "hello world""#).unwrap(),
        [r"C:\a b.exe", "hello world"]
    );
    assert_eq!(
        executable_candidates(r"C:\Program Files\app.exe /x"),
        [r"C:\Program.exe", r"C:\Program Files\app.exe"]
    );
    let issues = scan(
        r#"rundll32.exe "C:\missing dll.dll",Entry"#,
        false,
        RegView::Bits64,
    );
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].reference, r"C:\missing dll.dll");
}
#[test]
fn bloat_counts_raw_payloads_and_skips_links() {
    let b = MemoryBackend::new();
    seed(&b, &path("Bloat\\Large"));
    seed(&b, &path("Bloat\\Link"));
    b.set_value(
        &path("Bloat\\Large"),
        &value("data", RegValueData::Binary(vec![7; 128])),
    )
    .unwrap();
    b.set_value(&path("Bloat"), &value("", RegValueData::Sz(vec![0xd800])))
        .unwrap();
    b.set_value(
        &path("Bloat\\Link"),
        &value("SymbolicLinkValue", RegValueData::Link(vec![1])),
    )
    .unwrap();
    let entries = BloatAnalyzer::new(&b)
        .analyze(&path("Bloat"), &CancellationToken::new())
        .unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].subtree_bytes, 130);
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert!(cancelled(
        BloatAnalyzer::new(&b)
            .analyze(&path("Bloat"), &cancel)
            .unwrap_err()
    ));
}

struct FaultyReader {
    inner: MemoryBackend,
    os123_path: regis_core::CanonicalPath,
    fatal_path: Option<regis_core::CanonicalPath>,
}

impl regis_core::RegReadBackend for FaultyReader {
    fn list_subkeys(
        &self,
        p: &regis_core::CanonicalPath,
    ) -> RegResult<Vec<regis_core::backend::CanonicalKeyNode>> {
        self.inner.list_subkeys(p)
    }
    fn list_values(
        &self,
        p: &regis_core::CanonicalPath,
    ) -> RegResult<Vec<regis_core::tx::RawValue>> {
        if p == &self.os123_path {
            return Err(regis_core::RegError::Io(std::io::Error::from_raw_os_error(
                123,
            )));
        }
        if self.fatal_path.as_ref() == Some(p) {
            return Err(regis_core::RegError::Backend {
                operation: "RegEnumValueW".into(),
                code: 50,
                message: "simulated fatal backend failure".into(),
            });
        }
        self.inner.list_values(p)
    }
    fn get_key_meta(&self, p: &regis_core::CanonicalPath) -> RegResult<regis_core::model::KeyMeta> {
        self.inner.get_key_meta(p)
    }
    fn read_value(
        &self,
        p: &regis_core::CanonicalPath,
        name: &[u16],
    ) -> RegResult<regis_core::tx::RawValue> {
        self.inner.read_value(p, name)
    }
    fn read_acl(&self, p: &regis_core::CanonicalPath) -> RegResult<regis_core::model::AclSummary> {
        self.inner.read_acl(p)
    }
}

impl regis_backend::RegistryReader for FaultyReader {
    fn subkey_names(
        &self,
        p: &regis_core::CanonicalPath,
        cancel: &CancellationToken,
    ) -> RegResult<Vec<Vec<u16>>> {
        self.inner.subkey_names(p, cancel)
    }
    fn is_link(&self, p: &regis_core::CanonicalPath) -> RegResult<bool> {
        if p == &self.os123_path {
            return Err(regis_core::RegError::Io(std::io::Error::from_raw_os_error(
                123,
            )));
        }
        self.inner.is_link(p)
    }
}

#[test]
fn global_scans_skip_os_error_123_and_continue_while_propagating_fatal_errors() {
    let inner = MemoryBackend::new();
    let root = path("Run");
    let bad = path(r"Run\BadSyntax");
    let good = path(r"Run\GoodSibling");
    seed(&inner, &bad);
    seed(&inner, &good);
    inner
        .set_value(&good, &value("Data", RegValueData::Binary(vec![1; 64])))
        .unwrap();
    // Also place a syntactically invalid path value (contains '|' which triggers os error 123 on Windows)
    // alongside a normal missing path in the good key.
    inner
        .set_value(
            &good,
            &value("BadPipe", RegValueData::string(r#""C:\bad|pipe\app.exe""#)),
        )
        .unwrap();

    let faulty = FaultyReader {
        inner,
        os123_path: bad.clone(),
        fatal_path: None,
    };

    let bloat_report = BloatAnalyzer::new(&faulty)
        .analyze_roots_with_report(
            std::slice::from_ref(&root),
            &CancellationToken::new(),
            &|_| {},
        )
        .unwrap();
    assert_eq!(bloat_report.skipped_count, 1);
    assert_eq!(bloat_report.skipped_errors[0].path, bad);
    assert!(bloat_report.entries.iter().any(|e| e.path == good));

    let dead_report = DeadReferenceLinter::new(&faulty)
        .scan_roots_with_report(
            std::slice::from_ref(&root),
            &CancellationToken::new(),
            &|_| {},
        )
        .unwrap();
    // At least the os error 123 key is skipped without aborting the scan.
    assert!(dead_report.skipped_count >= 1);
    assert!(dead_report.skipped_errors.iter().any(|s| s.path == bad));

    // Serious non-syntax backend errors must still propagate.
    let fatal_reader = FaultyReader {
        inner: faulty.inner,
        os123_path: bad,
        fatal_path: Some(good),
    };
    let err = BloatAnalyzer::new(&fatal_reader)
        .analyze_roots_with_report(&[root], &CancellationToken::new(), &|_| {})
        .unwrap_err();
    assert!(matches!(
        err,
        regis_core::RegError::Backend { code: 50, .. }
    ));
}

#[test]
fn classify_value_target_handles_local_directories_env_vars_and_non_paths() {
    use regis_backend::{classify_local_value_target, classify_value_target};
    use regis_core::model::TargetStatus;

    struct DirEnv;
    impl ReferenceEnvironment for DirEnv {
        fn variable(&self, name: &str) -> RegResult<Option<String>> {
            if name.eq_ignore_ascii_case("USERPROFILE") {
                Ok(Some(r"C:\Users\XingLing".into()))
            } else if name.eq_ignore_ascii_case("SystemRoot") {
                Ok(Some(r"C:\Windows".into()))
            } else {
                Ok(None)
            }
        }
        fn probe(&self, p: &str) -> RegResult<FileStatus> {
            if p.contains('|') {
                return Err(regis_core::RegError::InvalidPath(p.into()));
            }
            if p.eq_ignore_ascii_case(r"C:\Users\XingLing\scoop\persist\rustup\.cargo")
                || p.eq_ignore_ascii_case(r"C:\Program Files\My App\present.exe")
            {
                Ok(FileStatus::Exists)
            } else {
                Ok(FileStatus::Missing)
            }
        }
    }

    // Standard local directory path (no file extension) -> Exists / Missing
    assert_eq!(
        classify_value_target(
            &RegValueData::string(r"C:\Users\XingLing\scoop\persist\rustup\.cargo"),
            RegView::Bits64,
            &DirEnv,
        )
        .unwrap(),
        TargetStatus::Exists
    );
    assert_eq!(
        classify_value_target(
            &RegValueData::string(r"C:\Users\XingLing\scoop\persist\rustup\.missing"),
            RegView::Bits64,
            &DirEnv,
        )
        .unwrap(),
        TargetStatus::Missing
    );

    // Environment variable expansion (%USERPROFILE%) in REG_EXPAND_SZ and REG_SZ
    let expand_units: Vec<u16> = r"%USERPROFILE%\scoop\persist\rustup\.cargo"
        .encode_utf16()
        .chain([0])
        .collect();
    assert_eq!(
        classify_value_target(
            &RegValueData::ExpandSz(expand_units),
            RegView::Bits64,
            &DirEnv,
        )
        .unwrap(),
        TargetStatus::Exists
    );
    assert_eq!(
        classify_value_target(
            &RegValueData::string(r"%USERPROFILE%\scoop\persist\rustup\.cargo"),
            RegView::Bits64,
            &DirEnv,
        )
        .unwrap(),
        TargetStatus::Exists
    );

    // Quoted directory and unquoted executable command with arguments
    assert_eq!(
        classify_value_target(
            &RegValueData::string(r#""C:\Users\XingLing\scoop\persist\rustup\.cargo""#),
            RegView::Bits64,
            &DirEnv,
        )
        .unwrap(),
        TargetStatus::Exists
    );
    assert_eq!(
        classify_value_target(
            &RegValueData::string(r"C:\Program Files\My App\present.exe /silent"),
            RegView::Bits64,
            &DirEnv,
        )
        .unwrap(),
        TargetStatus::Exists
    );

    // Relative, non-path, unresolved env, invalid syntax -> Unknown
    for raw in [
        "plain text",
        "relative.exe",
        r"C:drive-relative\foo",
        r"\root-relative\foo",
        r"%UNSET_VAR%\scoop",
        r"C:\bad|path\foo.exe",
    ] {
        assert_eq!(
            classify_value_target(&RegValueData::string(raw), RegView::Bits64, &DirEnv).unwrap(),
            TargetStatus::Unknown,
            "{raw}"
        );
    }

    // Remote/offline roots never probe the host filesystem
    let remote = regis_core::CanonicalPath {
        root: regis_core::CanonicalRoot::OfflineHive("offline".into()),
        ..path("Environment")
    };
    assert_eq!(
        classify_local_value_target(
            &remote,
            &RegValueData::string(r"C:\Users\XingLing\scoop\persist\rustup\.cargo"),
        )
        .unwrap(),
        TargetStatus::Unknown
    );
}

#[test]
fn dead_reference_scan_skips_intermediate_registry_links_and_continues() {
    use regis_backend::RegistryReader;
    use regis_core::{
        CanonicalPath, RegError, RegReadBackend,
        backend::CanonicalKeyNode,
        model::{AclSummary, KeyMeta},
        tx::RawValue,
    };

    struct LinkErrorReader {
        inner: MemoryBackend,
        link_root: CanonicalPath,
    }
    impl RegReadBackend for LinkErrorReader {
        fn list_subkeys(&self, p: &CanonicalPath) -> RegResult<Vec<CanonicalKeyNode>> {
            self.inner.list_subkeys(p)
        }
        fn list_values(&self, p: &CanonicalPath) -> RegResult<Vec<RawValue>> {
            self.inner.list_values(p)
        }
        fn get_key_meta(&self, p: &CanonicalPath) -> RegResult<KeyMeta> {
            self.inner.get_key_meta(p)
        }
        fn read_value(&self, p: &CanonicalPath, n: &[u16]) -> RegResult<RawValue> {
            self.inner.read_value(p, n)
        }
        fn read_acl(&self, p: &CanonicalPath) -> RegResult<AclSummary> {
            self.inner.read_acl(p)
        }
    }
    impl RegistryReader for LinkErrorReader {
        fn subkey_names(
            &self,
            p: &CanonicalPath,
            c: &CancellationToken,
        ) -> RegResult<Vec<Vec<u16>>> {
            if p.is_within(&self.link_root) {
                return Err(RegError::Unsupported("intermediate registry link".into()));
            }
            self.inner.subkey_names(p, c)
        }
        fn is_link(&self, p: &CanonicalPath) -> RegResult<bool> {
            if p.is_within(&self.link_root) {
                return Err(RegError::Unsupported("intermediate registry link".into()));
            }
            self.inner.is_link(p)
        }
    }

    let inner = MemoryBackend::new();
    let link_root = path(r"SYSTEM\CurrentControlSet\Services");
    let ok_root = path(r"Software\Readable");
    seed(&inner, &ok_root);
    let reader = LinkErrorReader {
        inner,
        link_root: link_root.clone(),
    };
    let seen = std::sync::Mutex::new(Vec::new());
    let report = DeadReferenceLinter::new(&reader)
        .scan_roots_with_report(
            &[link_root.clone(), ok_root.clone()],
            &CancellationToken::new(),
            &|p| seen.lock().unwrap().push(p.clone()),
        )
        .unwrap();
    assert_eq!(report.skipped_count, 1);
    assert_eq!(report.skipped_errors[0].path, link_root);
    assert_eq!(seen.into_inner().unwrap(), vec![ok_root]);
}
