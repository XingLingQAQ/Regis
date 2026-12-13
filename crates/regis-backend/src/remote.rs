use crate::{
    CancellationToken,
    util::poisoned,
    win32::{
        KeyHandle, RemoteHandles, Win32Backend, is_link_handle, open_relative, read_value_handle,
    },
    windows,
};
use regis_core::{
    CanonicalPath, CanonicalRoot, RegBackend, RegError, RegReadBackend, RegResult, RegValueData,
    RegView, RemoteRoot,
    backend::{CanonicalKeyNode, RestoreCapabilities},
    model::{AclSummary, KeyMeta, TargetStatus},
    tx::{CapturedState, RawValue},
};
use std::{
    ptr::null_mut,
    sync::{Arc, RwLock},
};
use windows_sys::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, HKEY_USERS, KEY_ENUMERATE_SUB_KEYS, KEY_QUERY_VALUE, RegConnectRegistryW,
};

mod limit;
#[cfg(test)]
mod tests;

#[derive(Clone)]
pub struct RemoteBackend {
    backend: Win32Backend,
    read_only: Arc<RwLock<bool>>,
    limit: Arc<limit::Limit>,
    disconnected: Arc<std::sync::atomic::AtomicBool>,
}
impl RemoteBackend {
    pub fn connect(
        machine: &str,
        expected_guid: Option<&str>,
        cancel: CancellationToken,
    ) -> RegResult<Self> {
        if machine.is_empty() || machine.contains(['\\', '\0']) {
            return Err(RegError::InvalidPath(
                "expected a machine name, not a registry path".into(),
            ));
        }
        let machine = machine.to_owned();
        let expected = expected_guid.map(str::to_owned);
        limit::bounded(&cancel, move |worker| {
            Self::connect_inner(&machine, expected.as_deref(), worker)
        })
    }
    fn connect_inner(
        machine: &str,
        expected_guid: Option<&str>,
        cancel: CancellationToken,
    ) -> RegResult<Self> {
        cancel.check()?;
        let name = windows::wide(&format!(r"\\{machine}"))?;
        let connect = |root| {
            cancel.check()?;
            let mut key = null_mut();
            windows::check("RegConnectRegistryW", unsafe {
                RegConnectRegistryW(name.as_ptr(), root, &mut key)
            })?;
            Ok::<_, RegError>(Arc::new(KeyHandle(key)))
        };
        let machine_key = connect(HKEY_LOCAL_MACHINE)?;
        let users_key = connect(HKEY_USERS)?;
        let guid = machine_guid(machine_key.0, &cancel)?;
        if expected_guid.is_some_and(|expected| !expected.eq_ignore_ascii_case(&guid)) {
            return Err(RegError::Conflict(
                "remote MachineGuid does not match the expected machine".into(),
            ));
        }
        Ok(Self {
            backend: Win32Backend {
                cancel,
                backup: false,
                remote: Some(RemoteHandles {
                    machine: machine.into(),
                    guid,
                    machine_key,
                    users_key,
                }),
            },
            read_only: Arc::new(RwLock::new(true)),
            limit: Arc::default(),
            disconnected: Arc::default(),
        })
    }
    pub fn machine_guid(&self) -> &str {
        &self
            .backend
            .remote
            .as_ref()
            .expect("remote connection")
            .guid
    }
    pub fn root(&self, root: RemoteRoot, view: RegView) -> CanonicalPath {
        let connection = self.backend.remote.as_ref().expect("remote connection");
        CanonicalPath {
            root: CanonicalRoot::Remote {
                machine: connection.machine.clone(),
                machine_guid: connection.guid.clone(),
                root,
            },
            view,
            subkey: vec![],
        }
    }
    pub fn set_read_only(&self, locked: bool) -> RegResult<()> {
        *self.read_only.try_write().map_err(|error| match error {
            std::sync::TryLockError::WouldBlock => RegError::Conflict(
                "remote write in progress; retry changing the lock after completion".into(),
            ),
            std::sync::TryLockError::Poisoned(_) => poisoned("RemoteBackend"),
        })? = locked;
        Ok(())
    }
    pub fn is_disconnected(&self) -> bool {
        self.disconnected.load(std::sync::atomic::Ordering::Acquire)
    }
    fn permit(&self) -> RegResult<limit::Permit<'_>> {
        let permit = self.limit.acquire(&self.backend.cancel)?;
        if self.is_disconnected() {
            return Err(RegError::Backend {
                operation: "remote connection".into(),
                code: 1722,
                message: "connection disconnected; reconnect and validate MachineGuid".into(),
            });
        }
        Ok(permit)
    }
    fn read<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&Win32Backend) -> RegResult<T> + Send + 'static,
    ) -> RegResult<T> {
        let mut reader = self.clone();
        let result = limit::bounded(&self.backend.cancel, move |token| {
            reader.backend.cancel = token;
            reader.run(false, operation)
        });
        if matches!(&result,Err(RegError::Io(e)) if e.kind()==std::io::ErrorKind::TimedOut) {
            self.disconnected
                .store(true, std::sync::atomic::Ordering::Release);
        }
        result
    }
    fn run<T>(
        &self,
        write: bool,
        operation: impl FnOnce(&Win32Backend) -> RegResult<T>,
    ) -> RegResult<T> {
        let _permit = self.permit()?;
        // Never allow a lock toggle to wait on a read-only RPC. Once a
        // mutation starts, keep its final outcome observable to the caller.
        let _write_guard = if write {
            let guard = self
                .read_only
                .read()
                .map_err(|_| poisoned("RemoteBackend"))?;
            if *guard {
                return Err(RegError::ReadOnlyLocked);
            }
            Some(guard)
        } else {
            None
        };
        let remote = self.backend.remote.as_ref().expect("remote connection");
        let result = (|| {
            let guid = machine_guid(remote.machine_key.0, &self.backend.cancel)?;
            if !guid.eq_ignore_ascii_case(&remote.guid) {
                self.disconnected
                    .store(true, std::sync::atomic::Ordering::Release);
                return Err(RegError::Conflict(
                    "remote MachineGuid changed; reconnect".into(),
                ));
            }
            operation(&self.backend)
        })();
        if matches!(
            &result,
            Err(RegError::Backend {
                code: 53 | 64 | 67 | 121 | 1231 | 1232 | 1722 | 1726 | 1727,
                ..
            })
        ) {
            self.disconnected
                .store(true, std::sync::atomic::Ordering::Release);
        }
        result
    }
    pub fn user_roots(&self, view: RegView) -> RegResult<Vec<CanonicalPath>> {
        self.read(move |b| b.user_roots(view))
    }
    pub fn check_connection(&self) -> RegResult<()> {
        self.read(|_| Ok(()))
    }
    pub fn list_subkey_names(&self, path: &CanonicalPath) -> RegResult<Vec<Vec<u16>>> {
        let path = path.clone();
        self.read(move |b| b.list_subkey_names(&path))
    }
    pub(crate) fn subkey_names_cancellable(
        &self,
        path: &CanonicalPath,
        cancel: &CancellationToken,
    ) -> RegResult<Vec<Vec<u16>>> {
        let mut reader = self.clone();
        reader.backend.cancel = reader.backend.cancel.linked(cancel);
        reader.list_subkey_names(path)
    }
}
fn machine_guid(
    root: windows_sys::Win32::System::Registry::HKEY,
    cancel: &CancellationToken,
) -> RegResult<String> {
    cancel.check()?;
    let view = RegView::Bits64.access_flag();
    let mut key = open_relative(root, &[], KEY_ENUMERATE_SUB_KEYS | view, false)?;
    for (component, access) in [
        ("SOFTWARE", KEY_QUERY_VALUE | KEY_ENUMERATE_SUB_KEYS),
        ("Microsoft", KEY_QUERY_VALUE | KEY_ENUMERATE_SUB_KEYS),
        ("Cryptography", KEY_QUERY_VALUE),
    ] {
        cancel.check()?;
        key = open_relative(
            key.0,
            &component.encode_utf16().collect::<Vec<_>>(),
            access | view,
            false,
        )?;
        if is_link_handle(key.0)? {
            return Err(RegError::Unsupported(
                "MachineGuid path contains a registry link".into(),
            ));
        }
    }
    let value = read_value_handle(
        key.0,
        &"MachineGuid".encode_utf16().collect::<Vec<_>>(),
        true,
        cancel,
    )?;
    let RegValueData::Sz(units) = value.data else {
        return Err(RegError::Unsupported("MachineGuid is not REG_SZ".into()));
    };
    let guid = String::from_utf16(units.strip_suffix(&[0]).unwrap_or(&units))
        .map_err(|e| RegError::Unsupported(e.to_string()))?;
    validate_guid(&guid)?;
    Ok(guid)
}
fn validate_guid(guid: &str) -> RegResult<()> {
    let parts: Vec<_> = guid.split('-').collect();
    if parts.len() != 5
        || parts
            .iter()
            .zip([8, 4, 4, 4, 12])
            .any(|(p, n)| p.len() != n || !p.bytes().all(|c| c.is_ascii_hexdigit()))
    {
        return Err(RegError::Unsupported("invalid MachineGuid".into()));
    }
    Ok(())
}
impl RegReadBackend for RemoteBackend {
    fn list_subkeys(&self, p: &CanonicalPath) -> RegResult<Vec<CanonicalKeyNode>> {
        let p = p.clone();
        self.read(move |b| b.list_subkeys(&p))
    }
    fn list_values(&self, p: &CanonicalPath) -> RegResult<Vec<RawValue>> {
        let p = p.clone();
        self.read(move |b| b.list_values(&p))
    }
    fn get_key_meta(&self, p: &CanonicalPath) -> RegResult<KeyMeta> {
        let p = p.clone();
        self.read(move |b| b.get_key_meta(&p))
    }
    fn read_value(&self, p: &CanonicalPath, n: &[u16]) -> RegResult<RawValue> {
        let p = p.clone();
        let n = n.to_vec();
        self.read(move |b| b.read_value(&p, &n))
    }
    fn read_acl(&self, p: &CanonicalPath) -> RegResult<AclSummary> {
        let p = p.clone();
        self.read(move |b| b.read_acl(&p))
    }
}
impl RegBackend for RemoteBackend {
    fn target_status(&self, p: &CanonicalPath) -> RegResult<TargetStatus> {
        let p = p.clone();
        self.read(move |b| b.target_status(&p))
    }
    fn capture(&self, p: &[CanonicalPath]) -> RegResult<CapturedState> {
        let p = p.to_vec();
        self.read(move |b| b.capture(&p))
    }
    fn restore_capabilities(&self) -> RestoreCapabilities {
        self.backend.restore_capabilities()
    }
    fn set_value(&self, p: &CanonicalPath, v: &RawValue) -> RegResult<()> {
        self.run(true, |b| b.set_value(p, v))
    }
    fn delete_value(&self, p: &CanonicalPath, n: &[u16]) -> RegResult<()> {
        self.run(true, |b| b.delete_value(p, n))
    }
    fn create_key(&self, p: &CanonicalPath) -> RegResult<()> {
        self.run(true, |b| b.create_key(p))
    }
    fn delete_key_tree(&self, p: &CanonicalPath) -> RegResult<()> {
        self.run(true, |b| b.delete_key_tree(p))
    }
    fn rename_key(&self, p: &CanonicalPath, t: &CanonicalPath) -> RegResult<()> {
        self.run(true, |b| b.rename_key(p, t))
    }
    fn validate_restore(&self, s: &CapturedState) -> RegResult<()> {
        self.backend.validate_restore(s)
    }
    fn restore(&self, s: &CapturedState) -> RegResult<()> {
        self.validate_restore(s)?;
        self.run(true, |b| b.restore(s))
    }
}
