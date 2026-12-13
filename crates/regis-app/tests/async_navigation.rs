mod common;

use common::*;
use regis_app::{backend::BackendRouter, controller::AppController};
use regis_backend::{CancellationToken, MemoryBackend, RegistryReader};
use regis_core::{
    CanonicalPath, RegBackend, RegReadBackend, RegResult,
    backend::{CanonicalKeyNode, RestoreCapabilities},
    model::{AclSummary, KeyMeta, TargetStatus},
    tx::{CapturedState, RawValue},
};
use regis_d2d::ui::{HitTarget, LoadState, TreeNode, UiCommand};
use std::{
    sync::{Arc, Condvar, Mutex, mpsc},
    time::{Duration, Instant},
};

struct Gate {
    blocked: Mutex<bool>,
    released: Condvar,
    entered: mpsc::Sender<()>,
}

impl Gate {
    fn wait(&self) {
        let mut blocked = self.blocked.lock().unwrap();
        if *blocked {
            self.entered.send(()).unwrap();
            while *blocked {
                blocked = self.released.wait(blocked).unwrap();
            }
        }
    }

    fn release(&self) {
        *self.blocked.lock().unwrap() = false;
        self.released.notify_all();
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        self.release();
    }
}

struct SlowReader {
    memory: Arc<MemoryBackend>,
    gate: Arc<Gate>,
}

impl RegReadBackend for SlowReader {
    fn list_subkeys(&self, path: &CanonicalPath) -> RegResult<Vec<CanonicalKeyNode>> {
        self.gate.wait();
        self.memory.list_subkeys(path)
    }
    fn list_values(&self, path: &CanonicalPath) -> RegResult<Vec<RawValue>> {
        if path
            .subkey
            .ends_with(&"Slow".encode_utf16().collect::<Vec<_>>())
        {
            self.gate.wait();
        }
        self.memory.list_values(path)
    }
    fn get_key_meta(&self, path: &CanonicalPath) -> RegResult<KeyMeta> {
        self.memory.get_key_meta(path)
    }
    fn read_value(&self, path: &CanonicalPath, name: &[u16]) -> RegResult<RawValue> {
        self.memory.read_value(path, name)
    }
    fn read_acl(&self, path: &CanonicalPath) -> RegResult<AclSummary> {
        self.memory.read_acl(path)
    }
}
impl RegistryReader for SlowReader {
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
impl RegBackend for SlowReader {
    fn target_status(&self, path: &CanonicalPath) -> RegResult<TargetStatus> {
        self.memory.target_status(path)
    }
    fn capture(&self, roots: &[CanonicalPath]) -> RegResult<CapturedState> {
        self.memory.capture(roots)
    }
    fn restore_capabilities(&self) -> RestoreCapabilities {
        self.memory.restore_capabilities()
    }
    fn set_value(&self, path: &CanonicalPath, value: &RawValue) -> RegResult<()> {
        self.memory.set_value(path, value)
    }
    fn delete_value(&self, path: &CanonicalPath, name: &[u16]) -> RegResult<()> {
        self.memory.delete_value(path, name)
    }
    fn create_key(&self, path: &CanonicalPath) -> RegResult<()> {
        self.memory.create_key(path)
    }
    fn delete_key_tree(&self, path: &CanonicalPath) -> RegResult<()> {
        self.memory.delete_key_tree(path)
    }
    fn rename_key(&self, from: &CanonicalPath, to: &CanonicalPath) -> RegResult<()> {
        self.memory.rename_key(from, to)
    }
    fn restore(&self, image: &CapturedState) -> RegResult<()> {
        self.memory.restore(image)
    }
}

fn setup(fixture: &Fixture) -> (Arc<BackendRouter>, Arc<Gate>, mpsc::Receiver<()>) {
    for (name, number) in [("Slow", 2), ("Fast", 3)] {
        let child = path()
            .join(&name.encode_utf16().collect::<Vec<_>>())
            .unwrap();
        fixture.memory.create_key(&child).unwrap();
        fixture.memory.set_value(&child, &value(number)).unwrap();
    }
    let (entered, receiver) = mpsc::channel();
    let gate = Arc::new(Gate {
        blocked: Mutex::new(true),
        released: Condvar::new(),
        entered,
    });
    let router = Arc::new(BackendRouter::new(Arc::new(SlowReader {
        memory: fixture.memory.clone(),
        gate: gate.clone(),
    })));
    (router, gate, receiver)
}

fn loaded(app: &mut AppController<'_>, state: &mut regis_d2d::ui::UiState) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while state.values_state == LoadState::Loading {
        assert!(Instant::now() < deadline, "navigation completion");
        std::thread::sleep(Duration::from_millis(1));
        app.poll(state);
    }
    assert_eq!(state.values_state, LoadState::Ready);
}

#[test]
fn shutdown_cancels_blocked_navigation_without_delivering_its_result() {
    let fixture = Fixture::new();
    let (router, gate, entered) = setup(&fixture);
    let (mut app, mut state) = AppController::new(&router, fixture.options()).unwrap();
    app.enable_background_navigation();
    app.dispatch(
        &mut state,
        UiCommand::Navigate(r"HKCU\Software\Fixture\Slow".into()),
    );
    entered.recv_timeout(Duration::from_secs(5)).unwrap();
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(1));
        gate.release();
    });
    let start = Instant::now();
    app.shutdown().unwrap();
    let duration = start.elapsed();
    release.join().unwrap();
    assert!(
        duration < Duration::from_millis(500),
        "shutdown took {duration:?}"
    );
    for _ in 0..20 {
        app.poll(&mut state);
        assert!(state.current_values.is_empty());
        assert_ne!(state.values_state, LoadState::Ready);
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn delayed_navigation_does_not_block_ui_or_replace_a_newer_result() {
    let fixture = Fixture::new();
    let (router, gate, entered) = setup(&fixture);
    let (mut app, mut state) = AppController::new(&router, fixture.options()).unwrap();
    app.enable_background_navigation();
    let start = Instant::now();
    app.dispatch(
        &mut state,
        UiCommand::Navigate(r"HKCU\Software\Fixture\Slow".into()),
    );
    eprintln!("asynchronous navigation dispatch: {:?}", start.elapsed());
    entered.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(state.values_state, LoadState::Loading);
    assert!(state.current_values.is_empty());
    let theme = state.theme_mode;
    assert!(state.activate(HitTarget::Theme).is_empty());
    assert_ne!(state.theme_mode, theme);
    app.dispatch(
        &mut state,
        UiCommand::NavigateToValue {
            path: r"HKCU\Software\Fixture\Fast".into(),
            name: "Number".into(),
        },
    );
    loaded(&mut app, &mut state);
    assert!(state.path().ends_with("\\Fast"));
    assert!(state.key_risk.is_some());
    assert_eq!(state.selected_value, Some(0));
    assert_eq!(
        state.current_values[0].value.data,
        regis_core::RegValueData::Dword(3)
    );
    gate.release();
    app.shutdown().unwrap();
    app.poll(&mut state);
    assert!(state.path().ends_with("\\Fast"));
    assert_eq!(
        state.current_values[0].value.data,
        regis_core::RegValueData::Dword(3)
    );
}

#[test]
fn closing_a_loading_tab_discards_its_late_result() {
    let fixture = Fixture::new();
    let (router, gate, entered) = setup(&fixture);
    let (mut app, mut state) = AppController::new(&router, fixture.options()).unwrap();
    app.enable_background_navigation();
    let original = state.active().id;
    app.dispatch(
        &mut state,
        UiCommand::OpenTab(r"HKCU\Software\Fixture\Slow".into()),
    );
    entered.recv_timeout(Duration::from_secs(5)).unwrap();
    let pending = state.active().id;
    assert_ne!(pending, original);
    app.dispatch(&mut state, UiCommand::CloseTab(pending));
    loaded(&mut app, &mut state);
    assert_eq!(state.active().id, original);
    gate.release();
    app.shutdown().unwrap();
    app.poll(&mut state);
    assert_eq!(state.tabs.len(), 1);
    assert_eq!(
        state.current_values[0].value.data,
        regis_core::RegValueData::Dword(1)
    );
}

#[test]
fn tree_completion_keeps_a_node_collapsed_while_its_read_was_pending() {
    let fixture = Fixture::new();
    let (router, gate, entered) = setup(&fixture);
    let (mut app, mut state) = AppController::new(&router, fixture.options()).unwrap();
    app.enable_background_navigation();
    let key = state.path().to_owned();
    state.tree_nodes = vec![TreeNode::new(key.clone(), 0, 2)];
    app.dispatch(&mut state, UiCommand::ExpandTreeNode(key));
    entered.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(state.tree_nodes[0].children_state, LoadState::Loading);
    assert!(state.activate(HitTarget::ExpandTree(0)).is_empty());
    assert!(!state.tree_nodes[0].expanded);
    gate.release();
    // Shutdown cancels reads, so drain the live UI queue before shutting down.
    let deadline = Instant::now() + Duration::from_secs(5);
    while state.tree_nodes[0].children_state == LoadState::Loading {
        assert!(Instant::now() < deadline, "tree completion");
        std::thread::sleep(Duration::from_millis(1));
        app.poll(&mut state);
    }
    app.shutdown().unwrap();
    assert_eq!(state.tree_nodes[0].children_state, LoadState::Ready);
    assert_eq!(state.tree_nodes.len(), 3);
    assert!(!state.tree_nodes[0].expanded);
    assert_eq!(state.visible_tree(), [0]);
}

#[test]
fn failed_async_navigation_clears_loading_and_reports_the_error() {
    let fixture = Fixture::new();
    let (mut app, mut state) = fixture.controller();
    app.enable_background_navigation();
    app.dispatch(
        &mut state,
        UiCommand::Navigate(r"HKCU\Software\Fixture\Missing".into()),
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while state.values_state == LoadState::Loading {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
        app.poll(&mut state);
    }
    assert!(matches!(state.values_state, LoadState::Error(_)));
    assert!(state.current_values.is_empty());
    assert!(state.key_risk.is_none());
    assert!(!state.toasts.is_empty());
}

#[test]
fn rehearsal_switches_invalidate_inflight_navigation_and_tree_results() {
    let fixture = Fixture::new();
    let (router, gate, entered) = setup(&fixture);
    let (mut app, mut state) = AppController::new(&router, fixture.options()).unwrap();
    app.enable_background_navigation();
    app.dispatch(
        &mut state,
        UiCommand::Navigate(r"HKCU\Software\Fixture\Slow".into()),
    );
    entered.recv_timeout(Duration::from_secs(5)).unwrap();
    app.begin_rehearsal(&mut state).unwrap();
    app.discard_rehearsal(&mut state).unwrap();
    app.dispatch(
        &mut state,
        UiCommand::Navigate(r"HKCU\Software\Fixture\Fast".into()),
    );
    loaded(&mut app, &mut state);
    gate.release();
    app.shutdown().unwrap();
    app.poll(&mut state);
    assert!(!state.rehearsing);
    assert!(state.path().ends_with("\\Fast"));
    assert_eq!(
        state.current_values[0].value.data,
        regis_core::RegValueData::Dword(3)
    );
}

#[test]
fn repeated_refresh_keeps_pending_named_value_for_the_same_tab_and_key() {
    let fixture = Fixture::new();
    let (router, gate, entered) = setup(&fixture);
    let (mut app, mut state) = AppController::new(&router, fixture.options()).unwrap();
    app.enable_background_navigation();
    app.dispatch(
        &mut state,
        UiCommand::NavigateToValue {
            path: r"HKCU\Software\Fixture\Slow".into(),
            name: "Number".into(),
        },
    );
    let started = entered.recv_timeout(Duration::from_secs(5));
    app.dispatch(&mut state, UiCommand::Refresh);
    gate.release();
    started.unwrap();
    loaded(&mut app, &mut state);
    assert!(state.path().ends_with("\\Slow"));
    assert_eq!(state.selected_value, Some(0));
    assert_eq!(state.current_values[0].value.name, "Number");
}
