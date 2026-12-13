use regis_backend::{CancellationToken, RegistryReader};
use regis_core::{
    CanonicalPath, RegBackend, RegError, RegReadBackend, RegResult,
    backend::{CanonicalKeyNode, RestoreCapabilities},
    model::{AclSummary, KeyMeta, TargetStatus},
    tx::{CapturedState, RawValue},
};
use std::sync::{Arc, RwLock};

pub trait AppBackend: RegBackend + RegistryReader {}
impl<T: RegBackend + RegistryReader> AppBackend for T {}

pub struct BackendSlot(RwLock<Arc<dyn AppBackend>>);
impl BackendSlot {
    pub fn new(backend: Arc<dyn AppBackend>) -> Self {
        Self(RwLock::new(backend))
    }
    pub fn current(&self) -> RegResult<Arc<dyn AppBackend>> {
        Ok(self
            .0
            .read()
            .map_err(|e| RegError::Conflict(e.to_string()))?
            .clone())
    }
    pub fn replace(&self, backend: Arc<dyn AppBackend>) -> RegResult<()> {
        *self
            .0
            .write()
            .map_err(|e| RegError::Conflict(e.to_string()))? = backend;
        Ok(())
    }
}
pub struct BackendRouter {
    live: Arc<BackendSlot>,
    rehearsal: RwLock<Option<Arc<dyn AppBackend>>>,
}
impl BackendRouter {
    pub fn new(backend: Arc<dyn AppBackend>) -> Self {
        Self {
            live: Arc::new(BackendSlot::new(backend)),
            rehearsal: RwLock::new(None),
        }
    }
    pub fn live(&self) -> &Arc<BackendSlot> {
        &self.live
    }
    pub fn current(&self) -> RegResult<Arc<dyn AppBackend>> {
        match &*self
            .rehearsal
            .read()
            .map_err(|e| RegError::Conflict(e.to_string()))?
        {
            Some(backend) => Ok(backend.clone()),
            None => self.live.current(),
        }
    }
    pub fn replace(&self, backend: Arc<dyn AppBackend>) -> RegResult<()> {
        self.live.replace(backend)
    }
    pub fn set_rehearsal(&self, backend: Option<Arc<dyn AppBackend>>) -> RegResult<()> {
        *self
            .rehearsal
            .write()
            .map_err(|e| RegError::Conflict(e.to_string()))? = backend;
        Ok(())
    }
}

macro_rules! forward_backend {
    ($backend:ty) => {
        impl RegReadBackend for $backend {
            fn list_subkeys(&self, p: &CanonicalPath) -> RegResult<Vec<CanonicalKeyNode>> {
                self.current()?.list_subkeys(p)
            }
            fn list_values(&self, p: &CanonicalPath) -> RegResult<Vec<RawValue>> {
                self.current()?.list_values(p)
            }
            fn get_key_meta(&self, p: &CanonicalPath) -> RegResult<KeyMeta> {
                self.current()?.get_key_meta(p)
            }
            fn read_value(&self, p: &CanonicalPath, n: &[u16]) -> RegResult<RawValue> {
                self.current()?.read_value(p, n)
            }
            fn read_acl(&self, p: &CanonicalPath) -> RegResult<AclSummary> {
                self.current()?.read_acl(p)
            }
        }
        impl RegistryReader for $backend {
            fn subkey_names(
                &self,
                p: &CanonicalPath,
                c: &CancellationToken,
            ) -> RegResult<Vec<Vec<u16>>> {
                self.current()?.subkey_names(p, c)
            }
            fn is_link(&self, p: &CanonicalPath) -> RegResult<bool> {
                self.current()?.is_link(p)
            }
        }
        impl RegBackend for $backend {
            fn target_status(&self, p: &CanonicalPath) -> RegResult<TargetStatus> {
                self.current()?.target_status(p)
            }
            fn capture(&self, p: &[CanonicalPath]) -> RegResult<CapturedState> {
                self.current()?.capture(p)
            }
            fn restore_capabilities(&self) -> RestoreCapabilities {
                self.current()
                    .expect("backend router lock poisoned")
                    .restore_capabilities()
            }
            fn validate_restore(&self, state: &CapturedState) -> RegResult<()> {
                self.current()?.validate_restore(state)
            }
            fn set_value(&self, p: &CanonicalPath, v: &RawValue) -> RegResult<()> {
                self.current()?.set_value(p, v)
            }
            fn delete_value(&self, p: &CanonicalPath, n: &[u16]) -> RegResult<()> {
                self.current()?.delete_value(p, n)
            }
            fn create_key(&self, p: &CanonicalPath) -> RegResult<()> {
                self.current()?.create_key(p)
            }
            fn delete_key_tree(&self, p: &CanonicalPath) -> RegResult<()> {
                self.current()?.delete_key_tree(p)
            }
            fn rename_key(&self, p: &CanonicalPath, t: &CanonicalPath) -> RegResult<()> {
                self.current()?.rename_key(p, t)
            }
            fn restore(&self, s: &CapturedState) -> RegResult<()> {
                self.current()?.restore(s)
            }
        }
    };
}
forward_backend!(BackendSlot);
forward_backend!(BackendRouter);
