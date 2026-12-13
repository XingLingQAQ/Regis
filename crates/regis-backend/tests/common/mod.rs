#![allow(dead_code)]
use regis_core::{
    CanonicalPath, CanonicalRoot, RegBackend, RegError, RegValueData, RegView, tx::RawValue,
};
pub fn units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}
pub fn path(s: &str) -> CanonicalPath {
    CanonicalPath::new(CanonicalRoot::Hklm, RegView::Bits64, units(s)).unwrap()
}
pub fn value(s: &str, data: RegValueData) -> RawValue {
    RawValue {
        name: units(s),
        data,
    }
}
pub fn seed(backend: &dyn RegBackend, p: &CanonicalPath) {
    if backend.target_status(p).unwrap() == regis_core::model::TargetStatus::Exists {
        return;
    }
    seed(backend, &p.parent().unwrap());
    backend.create_key(p).unwrap();
}
pub fn cancelled(error: RegError) -> bool {
    matches!(error,RegError::Io(e) if e.kind()==std::io::ErrorKind::Interrupted)
}
#[cfg(windows)]
pub struct Sandbox(pub CanonicalPath);
#[cfg(windows)]
impl Sandbox {
    pub fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let root = regis_backend::Win32Backend::current_user_root(RegView::Bits64).unwrap();
        let p = root
            .join(&units(&format!(
                "Software\\RegisPhase1B-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            )))
            .unwrap();
        regis_backend::Win32Backend::new().create_key(&p).unwrap();
        Self(p)
    }
}
#[cfg(windows)]
impl Drop for Sandbox {
    fn drop(&mut self) {
        regis_backend::Win32Backend::new()
            .delete_key_tree(&self.0)
            .unwrap();
    }
}
