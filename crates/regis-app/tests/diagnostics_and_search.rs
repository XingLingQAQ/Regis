mod common;
use common::*;
use regis_backend::{CancellationToken, RegistryReader};
use regis_core::{
    CanonicalPath, CanonicalRoot, RegBackend, RegError, RegPath, RegReadBackend, RegResult,
    RegValueData, RegView,
    backend::{CanonicalKeyNode, RestoreCapabilities},
    model::{AclSummary, KeyMeta, TargetStatus as CoreTargetStatus},
    tx::{CapturedState, RawValue},
};
use regis_d2d::ui::{
    DiagnosticKind, KeyLoadError, LoadState, SearchRange, SearchRequest, SearchScope, TargetStatus,
    UiCommand, UiState,
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

struct FlakyKeyReader {
    inner: Arc<regis_backend::MemoryBackend>,
    bad_key: CanonicalPath,
    error_kind: fn(&CanonicalPath) -> RegError,
}

impl RegReadBackend for FlakyKeyReader {
    fn list_subkeys(&self, path: &CanonicalPath) -> RegResult<Vec<CanonicalKeyNode>> {
        if *path == self.bad_key {
            return Err((self.error_kind)(path));
        }
        self.inner.list_subkeys(path)
    }

    fn list_values(&self, path: &CanonicalPath) -> RegResult<Vec<RawValue>> {
        if *path == self.bad_key {
            return Err((self.error_kind)(path));
        }
        self.inner.list_values(path)
    }

    fn read_value(&self, path: &CanonicalPath, name: &[u16]) -> RegResult<RawValue> {
        if *path == self.bad_key {
            return Err((self.error_kind)(path));
        }
        self.inner.read_value(path, name)
    }

    fn get_key_meta(&self, path: &CanonicalPath) -> RegResult<KeyMeta> {
        if *path == self.bad_key {
            return Err((self.error_kind)(path));
        }
        self.inner.get_key_meta(path)
    }

    fn read_acl(&self, path: &CanonicalPath) -> RegResult<AclSummary> {
        if *path == self.bad_key {
            return Err((self.error_kind)(path));
        }
        self.inner.read_acl(path)
    }
}

impl RegistryReader for FlakyKeyReader {
    fn subkey_names(
        &self,
        path: &CanonicalPath,
        cancel: &CancellationToken,
    ) -> RegResult<Vec<Vec<u16>>> {
        if *path == self.bad_key {
            return Err((self.error_kind)(path));
        }
        self.inner.subkey_names(path, cancel)
    }

    fn is_link(&self, path: &CanonicalPath) -> RegResult<bool> {
        self.inner.is_link(path)
    }
}

impl RegBackend for FlakyKeyReader {
    fn target_status(&self, path: &CanonicalPath) -> RegResult<CoreTargetStatus> {
        self.inner.target_status(path)
    }

    fn capture(&self, roots: &[CanonicalPath]) -> RegResult<CapturedState> {
        self.inner.capture(roots)
    }

    fn restore_capabilities(&self) -> RestoreCapabilities {
        self.inner.restore_capabilities()
    }

    fn set_value(&self, path: &CanonicalPath, value: &RawValue) -> RegResult<()> {
        self.inner.set_value(path, value)
    }

    fn delete_value(&self, path: &CanonicalPath, name: &[u16]) -> RegResult<()> {
        self.inner.delete_value(path, name)
    }

    fn create_key(&self, path: &CanonicalPath) -> RegResult<()> {
        self.inner.create_key(path)
    }

    fn delete_key_tree(&self, path: &CanonicalPath) -> RegResult<()> {
        self.inner.delete_key_tree(path)
    }

    fn rename_key(&self, source: &CanonicalPath, target: &CanonicalPath) -> RegResult<()> {
        self.inner.rename_key(source, target)
    }

    fn restore(&self, state: &CapturedState) -> RegResult<()> {
        self.inner.restore(state)
    }
}

fn wait_until(
    app: &mut regis_app::controller::AppController<'_>,
    state: &mut UiState,
    cond: impl Fn(&UiState) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !cond(state) {
        assert!(Instant::now() < deadline, "timed out waiting for state");
        app.poll(state);
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn global_scans_tolerate_invalid_path_entries_and_report_skipped_count() {
    let fixture = Fixture::new();
    let bad_key = path()
        .join(&"Broken".encode_utf16().collect::<Vec<_>>())
        .unwrap();
    fixture.memory.create_key(&bad_key).unwrap();
    let reader = Arc::new(FlakyKeyReader {
        inner: fixture.memory.clone(),
        bad_key,
        error_kind: |p| RegError::InvalidPath(format!("{p}: os error 123")),
    });
    let router = Arc::new(regis_app::backend::BackendRouter::new(reader));
    let (mut app, mut state) =
        regis_app::controller::AppController::new(&router, fixture.options()).unwrap();

    for (cmd, kind) in [
        (UiCommand::RunLinter, DiagnosticKind::Linter),
        (UiCommand::RunBloat, DiagnosticKind::Bloat),
    ] {
        state.toasts.clear();
        app.dispatch(&mut state, cmd);
        wait_until(&mut app, &mut state, |s| {
            s.diagnostic_slot(kind).state != LoadState::Loading
        });
        assert_eq!(state.diagnostic_slot(kind).state, LoadState::Ready);
        assert!(
            state
                .diagnostic_slot(kind)
                .path
                .contains("已跳过 1 个异常条目")
        );
        assert!(
            state
                .toasts
                .iter()
                .any(|t| t.message.contains("已跳过 1 个异常条目"))
        );
    }
}

#[test]
fn navigation_classifies_local_value_targets_and_checks_mirror_hive() {
    let fixture = Fixture::new();
    let existing_file = fixture.directory.0.join("present.txt");
    std::fs::write(&existing_file, b"ok").unwrap();
    let missing_file = fixture.directory.0.join("missing.exe");

    fixture
        .memory
        .set_value(
            &path(),
            &RawValue {
                name: "ExistingPath".encode_utf16().collect(),
                data: RegValueData::string(&existing_file.display().to_string()),
            },
        )
        .unwrap();
    fixture
        .memory
        .set_value(
            &path(),
            &RawValue {
                name: "MissingPath".encode_utf16().collect(),
                data: RegValueData::string(&missing_file.display().to_string()),
            },
        )
        .unwrap();
    fixture
        .memory
        .set_value(
            &path(),
            &RawValue {
                name: "PlainText".encode_utf16().collect(),
                data: RegValueData::string("not-a-path"),
            },
        )
        .unwrap();

    let (mut app, mut state) = fixture.controller();
    assert_eq!(
        state.targets.get("ExistingPath").copied(),
        Some(TargetStatus::Exists)
    );
    assert_eq!(
        state.targets.get("MissingPath").copied(),
        Some(TargetStatus::Missing)
    );
    assert_eq!(
        state.targets.get("PlainText").copied(),
        Some(TargetStatus::Unknown)
    );

    // HKLM\Software\Fixture does not exist: ToggleMirrorHive toasts instead of breaking view.
    let before_path = state.path().to_owned();
    app.dispatch(&mut state, UiCommand::ToggleMirrorHive);
    assert_eq!(state.path(), before_path);
    assert_eq!(state.values_state, LoadState::Ready);
    assert!(state.key_load_error.is_none());
    assert!(
        state
            .toasts
            .iter()
            .any(|t| t.message.contains("对应根键不存在"))
    );
}

#[test]
fn key_load_errors_distinguish_not_found_and_access_denied() {
    let fixture = Fixture::new();
    let denied_key = path()
        .join(&"Secret".encode_utf16().collect::<Vec<_>>())
        .unwrap();
    fixture.memory.create_key(&denied_key).unwrap();
    let reader = Arc::new(FlakyKeyReader {
        inner: fixture.memory.clone(),
        bad_key: denied_key,
        error_kind: |p| RegError::AccessDenied(format!("{p}: os error 5")),
    });
    let router = Arc::new(regis_app::backend::BackendRouter::new(reader));
    let (mut app, mut state) =
        regis_app::controller::AppController::new(&router, fixture.options()).unwrap();
    app.enable_background_navigation();

    app.dispatch(
        &mut state,
        UiCommand::Navigate(r"HKCU\Software\Fixture\Missing".into()),
    );
    wait_until(&mut app, &mut state, |s| {
        s.values_state != LoadState::Loading
    });
    assert!(matches!(
        state.effective_key_load_error(),
        Some(KeyLoadError::NotFound(_))
    ));

    app.dispatch(
        &mut state,
        UiCommand::Navigate(r"HKCU\Software\Fixture\Secret".into()),
    );
    wait_until(&mut app, &mut state, |s| {
        s.values_state != LoadState::Loading
    });
    assert!(matches!(
        state.effective_key_load_error(),
        Some(KeyLoadError::AccessDenied(_))
    ));

    // Navigating back to valid key clears key_load_error.
    app.dispatch(
        &mut state,
        UiCommand::Navigate(r"HKCU\Software\Fixture".into()),
    );
    wait_until(&mut app, &mut state, |s| s.values_state == LoadState::Ready);
    assert!(state.key_load_error.is_none());
}

#[test]
fn inline_search_tracks_key_results_and_stop_search_finishes_cleanly() {
    let fixture = Fixture::new();
    let match_key = CanonicalPath::new(
        CanonicalRoot::Hku(SID.into()),
        RegView::Bits64,
        r"Software\Fixture\NeedleKey".encode_utf16().collect(),
    )
    .unwrap();
    fixture.memory.create_key(&match_key).unwrap();

    let (mut app, mut state) = fixture.controller();
    state.search_filters.range = SearchRange::CurrentKey;
    app.dispatch(
        &mut state,
        UiCommand::RunSearch(SearchRequest {
            query: "NeedleKey".into(),
            scope: SearchScope::Keys,
            regex: false,
        }),
    );
    assert!(!state.dock_open);
    wait_until(&mut app, &mut state, |s| {
        s.search_state != LoadState::Loading
    });
    assert_eq!(state.search_state, LoadState::Ready);
    assert_eq!(state.search_results.len(), 1);
    assert!(state.search_key_results.contains(&0));

    // StopSearch transitions loading -> Ready without popping an error toast.
    state.toasts.clear();
    state.search_state = LoadState::Loading;
    app.dispatch(&mut state, UiCommand::StopSearch);
    assert_eq!(state.search_state, LoadState::Ready);
    app.shutdown().unwrap();
    app.poll(&mut state);
    assert!(state.toasts.is_empty());
    assert!(RegPath::parse(&state.search_results[0].path).is_ok());
}
