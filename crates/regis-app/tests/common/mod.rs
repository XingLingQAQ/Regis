#![allow(dead_code)]
use regis_app::{
    backend::BackendRouter,
    cli::GuiOptions,
    controller::{AppController, ControllerOptions},
};
use regis_backend::MemoryBackend;
use regis_core::{
    CanonicalPath, CanonicalRoot, RegBackend, RegPath, RegValueData, RegView, tx::RawValue,
};
use regis_d2d::ui::{UiCommand, UiState};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
pub const SID: &str = "S-1-5-21-100-200-300-1001";
static ID: AtomicU64 = AtomicU64::new(0);
pub struct Directory(pub PathBuf);
impl Directory {
    pub fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "regis-app-test-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}
pub fn path() -> CanonicalPath {
    CanonicalPath::new(
        CanonicalRoot::Hku(SID.into()),
        RegView::Bits64,
        "Software\\Fixture".encode_utf16().collect(),
    )
    .unwrap()
}
pub fn value(n: u32) -> RawValue {
    RawValue {
        name: "Number".encode_utf16().collect(),
        data: RegValueData::Dword(n),
    }
}
pub struct Fixture {
    pub memory: Arc<MemoryBackend>,
    pub router: Arc<BackendRouter>,
    pub directory: Directory,
}
impl Fixture {
    pub fn new() -> Self {
        let memory = Arc::new(MemoryBackend::new());
        memory.mount_root(CanonicalRoot::Hku(SID.into())).unwrap();
        memory.create_key(&path().parent().unwrap()).unwrap();
        memory.create_key(&path()).unwrap();
        memory.set_value(&path(), &value(1)).unwrap();
        let router = Arc::new(BackendRouter::new(memory.clone()));
        Self {
            memory,
            router,
            directory: Directory::new(),
        }
    }
    pub fn options(&self) -> ControllerOptions {
        ControllerOptions {
            initial: GuiOptions {
                path: Some(RegPath::parse(r"HKCU\Software\Fixture").unwrap()),
                ..Default::default()
            },
            directory: self.directory.0.clone(),
            sid: SID.into(),
            ..Default::default()
        }
    }
    pub fn controller(&self) -> (AppController<'_>, UiState) {
        AppController::new(&self.router, self.options()).unwrap()
    }
}
pub fn edit(app: &mut AppController<'_>, state: &mut UiState, n: u32) {
    app.dispatch(
        state,
        UiCommand::ApplyValueEdit {
            path: state.path().into(),
            value: regis_core::RegValue::new("Number", RegValueData::Dword(n)),
        },
    );
}
pub fn confirm(app: &mut AppController<'_>, state: &mut UiState) {
    let guard = state.danger_guard.as_ref().unwrap();
    let id = guard.request_id;
    state.confirm_name = guard.path.rsplit('\\').next().unwrap().into();
    app.dispatch(state, UiCommand::ConfirmDanger(id));
}
