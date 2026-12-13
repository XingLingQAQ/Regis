use crate::{
    CancellationToken,
    capture::capture_read,
    util::{leaf, parent},
    windows::{self, check, terminated},
};
use regis_core::{
    CanonicalPath, CanonicalRoot, RegBackend, RegError, RegReadBackend, RegResult, RegType,
    RegValueData, RegView, RemoteRoot,
    backend::{CanonicalKeyNode, RestoreCapabilities},
    model::{AclSummary, KeyMeta, TargetStatus},
    tx::{CapturedState, WriteOperation},
};
use std::{
    ptr::{null, null_mut},
    sync::Arc,
};
use windows_sys::Win32::{
    Foundation::{ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, FILETIME},
    Security::{
        Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW,
        DACL_SECURITY_INFORMATION, GROUP_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
    },
    Storage::FileSystem::{DELETE, READ_CONTROL, WRITE_DAC, WRITE_OWNER},
    System::Registry::*,
};
mod privilege;
mod sid;
pub use privilege::{BackupPrivileges, detect_privilege_level, try_detect_privilege_level};
pub use regis_core::tx::RawValue;

fn is_predefined(handle: HKEY) -> bool {
    [
        HKEY_LOCAL_MACHINE,
        HKEY_USERS,
        HKEY_CURRENT_CONFIG,
        HKEY_CURRENT_USER,
        HKEY_CLASSES_ROOT,
    ]
    .contains(&handle)
}
pub(crate) struct KeyHandle(pub HKEY);
unsafe impl Send for KeyHandle {}
unsafe impl Sync for KeyHandle {}
impl Drop for KeyHandle {
    fn drop(&mut self) {
        // RegOpenKeyExW(root, "") can return the borrowed pseudo-handle.
        if !self.0.is_null() && !is_predefined(self.0) {
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }
}

#[derive(Clone)]
pub(crate) struct RemoteHandles {
    pub machine: String,
    pub guid: String,
    pub machine_key: Arc<KeyHandle>,
    pub users_key: Arc<KeyHandle>,
}

#[derive(Clone, Default)]
pub struct Win32Backend {
    pub(crate) cancel: CancellationToken,
    pub(crate) backup: bool,
    pub(crate) remote: Option<RemoteHandles>,
}

impl Win32Backend {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn current_user_root(view: RegView) -> RegResult<CanonicalPath> {
        CanonicalPath::new(CanonicalRoot::Hku(sid::current_sid()?), view, vec![])
    }
    pub fn with_cancellation(mut self, cancel: CancellationToken) -> Self {
        self.cancel = self.cancel.linked(&cancel);
        self
    }

    pub(crate) fn open(&self, path: &CanonicalPath, access: u32) -> RegResult<KeyHandle> {
        self.open_inner(path, access, true)
    }

    fn open_inner(
        &self,
        path: &CanonicalPath,
        access: u32,
        follow_exact_user_classes: bool,
    ) -> RegResult<KeyHandle> {
        self.cancel.check()?;
        path.validate()?;
        let (root, units) = match (&path.root, &self.remote) {
            (CanonicalRoot::Hklm, None) => (HKEY_LOCAL_MACHINE, path.subkey.clone()),
            (CanonicalRoot::Hku(sid), None) => (HKEY_USERS, user_path(sid, &path.subkey)),
            (
                CanonicalRoot::Remote {
                    machine,
                    machine_guid,
                    root,
                },
                Some(remote),
            ) if machine.eq_ignore_ascii_case(&remote.machine)
                && machine_guid.eq_ignore_ascii_case(&remote.guid) =>
            {
                match root {
                    RemoteRoot::Hklm => (remote.machine_key.0, path.subkey.clone()),
                    RemoteRoot::Hku(sid) => (remote.users_key.0, user_path(sid, &path.subkey)),
                }
            }
            _ => {
                return Err(RegError::InvalidPath(
                    "path does not belong to this Win32 connection".into(),
                ));
            }
        };
        // Open each component separately so an intermediate link cannot redirect the operation.
        let all_parts: Vec<_> = units
            .split(|u| *u == 92)
            .filter(|p| !p.is_empty())
            .collect();
        // On Windows, HKU\<SID>\Software\Classes is a kernel REG_LINK to HKU\<SID>_Classes.
        // Resolve it to the physical _Classes hive for normal reads/writes and descendant paths,
        // while keeping exact-key link inspection and deletion on the link object itself.
        if (follow_exact_user_classes || all_parts.len() > 3)
            && matches!(
                path.root,
                CanonicalRoot::Hku(_)
                    | CanonicalRoot::Remote {
                        root: RemoteRoot::Hku(_),
                        ..
                    }
            )
            && is_user_classes_canonical_parts(&all_parts)
        {
            let mut classes_sid = all_parts[0].to_vec();
            classes_sid.extend("_Classes".encode_utf16());
            let tail = &all_parts[3..];
            let sid_rights = if tail.is_empty() {
                access
            } else {
                KEY_QUERY_VALUE
            };
            let users_root = if self.remote.is_none() {
                open_predefined_root(root, KEY_QUERY_VALUE | path.view.access_flag())?
            } else {
                open_relative(root, &[], KEY_QUERY_VALUE | path.view.access_flag(), false)?
            };
            match open_relative(
                users_root.0,
                &classes_sid,
                sid_rights | path.view.access_flag(),
                self.backup,
            ) {
                Ok(classes_key) => {
                    return self.open_remaining(classes_key, tail, path.view, access, 1);
                }
                Err(RegError::NotFound(_)) => {}
                Err(error) => return Err(error),
            }
        }
        let (root, parts) = if self.remote.is_none()
            && matches!(path.root, CanonicalRoot::Hklm)
            && is_read_only_access(access)
            && is_hkcc_canonical_parts(&all_parts)
        {
            (HKEY_CURRENT_CONFIG, &all_parts[4..])
        } else {
            (root, all_parts.as_slice())
        };
        let root_access = if parts.is_empty() {
            access
        } else {
            KEY_QUERY_VALUE
        };
        let key = if self.remote.is_none() {
            open_predefined_root(root, root_access | path.view.access_flag())?
        } else {
            open_relative(root, &[], root_access | path.view.access_flag(), false)?
        };
        self.open_remaining(key, parts, path.view, access, 0)
    }

    fn open_remaining(
        &self,
        mut key: KeyHandle,
        parts: &[&[u16]],
        view: RegView,
        access: u32,
        start_index: usize,
    ) -> RegResult<KeyHandle> {
        for (offset, part) in parts.iter().enumerate() {
            self.cancel.check()?;
            if start_index + offset != 0 && is_link_handle(key.0)? {
                return Err(RegError::Unsupported("intermediate registry link".into()));
            }
            let rights = if offset + 1 == parts.len() {
                access
            } else {
                KEY_QUERY_VALUE
            };
            key = open_relative(key.0, part, rights | view.access_flag(), self.backup)?;
        }
        Ok(key)
    }

    pub fn user_roots(&self, view: RegView) -> RegResult<Vec<CanonicalPath>> {
        let (handle, remote) = match &self.remote {
            Some(connection) => (connection.users_key.0, Some(connection)),
            None => (HKEY_USERS, None),
        };
        let key = open_relative(
            handle,
            &[],
            KEY_ENUMERATE_SUB_KEYS | view.access_flag(),
            false,
        )?;
        subkeys(key.0, &self.cancel)?
            .iter()
            .map(|name| {
                let sid = windows::strict_name(name)?;
                let root = match remote {
                    Some(connection) => CanonicalRoot::Remote {
                        machine: connection.machine.clone(),
                        machine_guid: connection.guid.clone(),
                        root: RemoteRoot::Hku(sid),
                    },
                    None => CanonicalRoot::Hku(sid),
                };
                CanonicalPath::new(root, view, vec![])
            })
            .collect()
    }

    pub fn list_subkey_names(&self, path: &CanonicalPath) -> RegResult<Vec<Vec<u16>>> {
        subkeys(self.open(path, KEY_ENUMERATE_SUB_KEYS)?.0, &self.cancel)
    }
    pub fn is_symbolic_link(&self, path: &CanonicalPath) -> RegResult<bool> {
        is_link_handle(self.open_inner(path, KEY_QUERY_VALUE, false)?.0)
    }
    pub(crate) fn create_with_class(&self, path: &CanonicalPath, class: &[u16]) -> RegResult<()> {
        let parent_path = parent(path)?;
        let key = self.open(&parent_path, KEY_CREATE_SUB_KEY | KEY_QUERY_VALUE)?;
        if is_link_handle(key.0)? {
            return Err(RegError::Unsupported(
                "cannot create children of a link".into(),
            ));
        }
        let name = terminated(leaf(path))?;
        let class = terminated(class)?;
        let mut handle = null_mut();
        let mut disposition = 0;
        check("RegCreateKeyExW", unsafe {
            RegCreateKeyExW(
                key.0,
                name.as_ptr(),
                0,
                class.as_ptr(),
                // Backup-restore ignores samDesired, including the requested view.
                // Use the checked parent and an explicit view, or fail on access.
                REG_OPTION_NON_VOLATILE,
                KEY_QUERY_VALUE | path.view.access_flag(),
                null(),
                &mut handle,
                &mut disposition,
            )
        })?;
        let _handle = KeyHandle(handle);
        if disposition == REG_OPENED_EXISTING_KEY {
            return Err(RegError::Conflict(path.to_string()));
        }
        Ok(())
    }
    fn delete_open_tree(&self, path: &CanonicalPath) -> RegResult<()> {
        self.cancel.check()?;
        let key = self.open_inner(
            path,
            KEY_QUERY_VALUE | KEY_ENUMERATE_SUB_KEYS | DELETE,
            false,
        )?;
        if !is_link_handle(key.0)? {
            let names = subkeys(key.0, &self.cancel)?;
            for name in names {
                self.delete_open_tree(&path.join(&name)?)?;
            }
        }
        self.cancel.check()?;
        if self.remote.is_some() {
            if is_link_handle(key.0)? {
                return Err(RegError::Unsupported(
                    "remote link deletion cannot use a local NT handle".into(),
                ));
            }
            let parent = self.open(&parent(path)?, KEY_ENUMERATE_SUB_KEYS)?;
            let name = terminated(leaf(path))?;
            check("RegDeleteKeyExW", unsafe {
                RegDeleteKeyExW(parent.0, name.as_ptr(), path.view.access_flag(), 0)
            })
        } else {
            type Delete = unsafe extern "system" fn(HKEY) -> i32;
            let delete: Delete =
                unsafe { std::mem::transmute(windows::procedure("ntdll.dll", c"NtDeleteKey")?) };
            windows::nt_check("NtDeleteKey", unsafe { delete(key.0) })
        }
    }
    fn parse_restore_acl(bytes: &[u8]) -> RegResult<windows::LocalAllocation> {
        let sddl = std::str::from_utf8(bytes).map_err(|e| RegError::Unsupported(e.to_string()))?;
        let sddl = windows::wide(sddl)?;
        let mut descriptor = null_mut();
        windows::check_bool(
            "ConvertStringSecurityDescriptorToSecurityDescriptorW",
            unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl.as_ptr(),
                    1,
                    &mut descriptor,
                    null_mut(),
                )
            },
        )?;
        Ok(windows::LocalAllocation(descriptor))
    }
    fn write_acl(&self, path: &CanonicalPath, bytes: &[u8]) -> RegResult<()> {
        let descriptor = Self::parse_restore_acl(bytes)?;
        let key = self.open(path, WRITE_DAC | WRITE_OWNER)?;
        check("RegSetKeySecurity", unsafe {
            RegSetKeySecurity(
                key.0,
                OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                descriptor.0,
            )
        })
    }
}

fn is_read_only_access(access: u32) -> bool {
    const READ_MASK: u32 = KEY_QUERY_VALUE | KEY_ENUMERATE_SUB_KEYS | READ_CONTROL;
    access != 0 && (access & !READ_MASK) == 0
}

fn eq_ascii_wide(units: &[u16], ascii: &str) -> bool {
    units.len() == ascii.len()
        && units
            .iter()
            .zip(ascii.bytes())
            .all(|(&u, b)| u <= 0x7F && (u as u8).eq_ignore_ascii_case(&b))
}

fn ends_with_ascii_wide(units: &[u16], ascii: &str) -> bool {
    units.len() >= ascii.len() && eq_ascii_wide(&units[units.len() - ascii.len()..], ascii)
}

fn is_user_classes_canonical_parts(parts: &[&[u16]]) -> bool {
    parts.len() >= 3
        && !ends_with_ascii_wide(parts[0], "_Classes")
        && eq_ascii_wide(parts[1], "Software")
        && eq_ascii_wide(parts[2], "Classes")
}

fn is_hkcc_canonical_parts(parts: &[&[u16]]) -> bool {
    parts.len() >= 4
        && eq_ascii_wide(parts[0], "SYSTEM")
        && eq_ascii_wide(parts[1], "CurrentControlSet")
        && eq_ascii_wide(parts[2], "Hardware Profiles")
        && eq_ascii_wide(parts[3], "Current")
}

fn open_predefined_root(root: HKEY, access: u32) -> RegResult<KeyHandle> {
    let empty = terminated(&[])?;
    let mut handle = null_mut();
    check("RegOpenKeyExW", unsafe {
        RegOpenKeyExW(root, empty.as_ptr(), 0, access, &mut handle)
    })?;
    Ok(KeyHandle(handle))
}

fn user_path(sid: &str, subkey: &[u16]) -> Vec<u16> {
    let mut units: Vec<_> = sid.encode_utf16().collect();
    if !subkey.is_empty() {
        units.push(92);
        units.extend_from_slice(subkey);
    }
    units
}

pub(crate) fn open_relative(
    root: HKEY,
    name: &[u16],
    access: u32,
    backup: bool,
) -> RegResult<KeyHandle> {
    let name = terminated(name)?;
    let mut handle = null_mut();
    // Pseudo-handles are interpreted by Win32, not by the native open API.
    if backup && !is_predefined(root) {
        // NtOpenKeyEx has open-only semantics; RegCreateKeyExW would create missing read targets.
        type Open = unsafe extern "system" fn(*mut HKEY, u32, *const NativeAttributes, u32) -> i32;
        let open: Open =
            unsafe { std::mem::transmute(windows::procedure("ntdll.dll", c"NtOpenKeyEx")?) };
        let mut unicode = windows::UnicodeString::new(&name[..name.len() - 1])?;
        let attributes = NativeAttributes {
            length: std::mem::size_of::<NativeAttributes>() as u32,
            root,
            name: &mut unicode,
            attributes: 0x40 | 0x100,
            security: null_mut(),
            qos: null_mut(),
        };
        windows::nt_check("NtOpenKeyEx(backup/restore)", unsafe {
            open(
                &mut handle,
                access,
                &attributes,
                REG_OPTION_BACKUP_RESTORE | REG_OPTION_OPEN_LINK,
            )
        })?;
    } else {
        check("RegOpenKeyExW", unsafe {
            RegOpenKeyExW(
                root,
                name.as_ptr(),
                REG_OPTION_OPEN_LINK,
                access,
                &mut handle,
            )
        })?;
    }
    Ok(KeyHandle(handle))
}

#[repr(C)]
struct NativeAttributes {
    length: u32,
    root: HKEY,
    name: *mut windows::UnicodeString,
    attributes: u32,
    security: *mut std::ffi::c_void,
    qos: *mut std::ffi::c_void,
}

pub(crate) fn size_u32(length: usize) -> RegResult<u32> {
    length
        .try_into()
        .map_err(|_| RegError::Unsupported("Win32 buffer exceeds u32 length".into()))
}

pub(crate) fn subkeys(handle: HKEY, cancel: &CancellationToken) -> RegResult<Vec<Vec<u16>>> {
    let mut nodes = Vec::new();
    let mut name = vec![0; 256];
    let mut index = 0;
    loop {
        cancel.check()?;
        let mut length = size_u32(name.len())?;
        let status = unsafe {
            RegEnumKeyExW(
                handle,
                index,
                name.as_mut_ptr(),
                &mut length,
                null(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        if status == ERROR_NO_MORE_ITEMS {
            return Ok(nodes);
        }
        if status == ERROR_MORE_DATA {
            name.resize(name.len() * 2, 0);
            continue;
        }
        check("RegEnumKeyExW", status)?;
        nodes.push(name[..length as usize].to_vec());
        index += 1;
    }
}

pub(crate) fn key_meta(handle: HKEY, cancel: &CancellationToken) -> RegResult<KeyMeta> {
    let mut class = vec![0; 256];
    loop {
        cancel.check()?;
        let mut length = size_u32(class.len())?;
        let mut subkeys = 0;
        let mut values = 0;
        let mut time = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let status = unsafe {
            RegQueryInfoKeyW(
                handle,
                class.as_mut_ptr(),
                &mut length,
                null(),
                &mut subkeys,
                null_mut(),
                null_mut(),
                &mut values,
                null_mut(),
                null_mut(),
                null_mut(),
                &mut time,
            )
        };
        if status == ERROR_MORE_DATA {
            class.resize((length as usize + 1).max(class.len() * 2), 0);
            continue;
        }
        check("RegQueryInfoKeyW", status)?;
        class.truncate(length as usize);
        return Ok(KeyMeta {
            subkey_count: subkeys,
            value_count: values,
            last_write_filetime: (u64::from(time.dwHighDateTime) << 32)
                | u64::from(time.dwLowDateTime),
            class_name: class,
        });
    }
}

fn query_link_kind_with<F>(mut query: F) -> RegResult<Option<u32>>
where
    F: FnMut(Option<&mut [u8]>) -> (u32, u32, u32),
{
    let (status, kind, needed) = query(None);
    if status == windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if status != ERROR_MORE_DATA {
        check("RegQueryValueExW(link)", status)?;
        return Ok(Some(kind));
    }
    let mut bytes = vec![0u8; (needed as usize).max(256)];
    loop {
        let (status, kind, needed) = query(Some(&mut bytes));
        if status == windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if status == ERROR_MORE_DATA {
            let next = (needed as usize).max(bytes.len().saturating_mul(2));
            let _ = size_u32(next)?;
            bytes.resize(next, 0);
            continue;
        }
        check("RegQueryValueExW(link)", status)?;
        return Ok(Some(kind));
    }
}

pub(crate) fn is_link_handle(handle: HKEY) -> RegResult<bool> {
    let name = windows::wide("SymbolicLinkValue")?;
    let kind = query_link_kind_with(|buf| {
        let mut kind = 0;
        let (ptr, mut size) = match buf {
            Some(buf) => (
                buf.as_mut_ptr(),
                u32::try_from(buf.len()).unwrap_or(u32::MAX),
            ),
            None => (null_mut(), 0),
        };
        let status =
            unsafe { RegQueryValueExW(handle, name.as_ptr(), null(), &mut kind, ptr, &mut size) };
        (status, kind, size)
    })?;
    Ok(kind == Some(REG_LINK))
}

pub(crate) fn read_value_handle(
    handle: HKEY,
    name: &[u16],
    remote: bool,
    cancel: &CancellationToken,
) -> RegResult<RawValue> {
    if name.contains(&0) {
        if remote {
            return Err(RegError::Unsupported(
                "RPC cannot address a counted NUL value name".into(),
            ));
        }
        return Ok(RawValue {
            name: name.to_vec(),
            data: windows::query_value_exact(handle, name, cancel)?,
        });
    }
    let terminated_name = terminated(name)?;
    let mut bytes = vec![0; 256];
    loop {
        cancel.check()?;
        let mut length = size_u32(bytes.len())?;
        let mut kind = 0;
        let status = unsafe {
            RegQueryValueExW(
                handle,
                terminated_name.as_ptr(),
                null(),
                &mut kind,
                bytes.as_mut_ptr(),
                &mut length,
            )
        };
        if status == ERROR_MORE_DATA {
            bytes.resize((length as usize).max(bytes.len() * 2), 0);
            continue;
        }
        check("RegQueryValueExW", status)?;
        bytes.truncate(length as usize);
        let kind = RegType::from_code(kind);
        let data = if matches!(
            kind,
            RegType::Sz | RegType::ExpandSz | RegType::MultiSz | RegType::Link
        ) && !bytes.len().is_multiple_of(2)
        {
            if remote {
                return Err(RegError::Unsupported(
                    "RPC cannot provide an exact odd-length string read".into(),
                ));
            }
            windows::query_value_exact(handle, name, cancel)?
        } else {
            RegValueData::from_raw(kind, bytes)
        };
        return Ok(RawValue {
            name: name.to_vec(),
            data,
        });
    }
}

impl RegReadBackend for Win32Backend {
    fn list_subkeys(&self, path: &CanonicalPath) -> RegResult<Vec<CanonicalKeyNode>> {
        let mut nodes = Vec::new();
        for name in self.list_subkey_names(path)? {
            let child_path = path.join(&name)?;
            match self.get_key_meta(&child_path) {
                Ok(meta) => nodes.push(CanonicalKeyNode {
                    path: child_path,
                    meta,
                }),
                Err(RegError::AccessDenied(_)) | Err(RegError::Unsupported(_)) => {
                    nodes.push(CanonicalKeyNode {
                        path: child_path,
                        meta: KeyMeta {
                            subkey_count: 0,
                            value_count: 0,
                            last_write_filetime: 0,
                            class_name: Vec::new(),
                        },
                    });
                }
                Err(RegError::NotFound(_)) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(nodes)
    }
    fn list_values(&self, path: &CanonicalPath) -> RegResult<Vec<RawValue>> {
        let key = self.open(path, KEY_QUERY_VALUE)?;
        let mut names = Vec::new();
        let mut buffer = vec![0; 256];
        let mut index = 0;
        loop {
            self.cancel.check()?;
            let mut length = size_u32(buffer.len())?;
            let status = unsafe {
                RegEnumValueW(
                    key.0,
                    index,
                    buffer.as_mut_ptr(),
                    &mut length,
                    null(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                )
            };
            if status == ERROR_NO_MORE_ITEMS {
                break;
            }
            if status == ERROR_MORE_DATA {
                buffer.resize(buffer.len() * 2, 0);
                continue;
            }
            check("RegEnumValueW", status)?;
            names.push(buffer[..length as usize].to_vec());
            index += 1;
        }
        names
            .iter()
            .map(|name| read_value_handle(key.0, name, self.remote.is_some(), &self.cancel))
            .collect()
    }
    fn get_key_meta(&self, path: &CanonicalPath) -> RegResult<KeyMeta> {
        key_meta(self.open(path, KEY_QUERY_VALUE)?.0, &self.cancel)
    }
    fn read_value(&self, path: &CanonicalPath, name: &[u16]) -> RegResult<RawValue> {
        read_value_handle(
            self.open(path, KEY_QUERY_VALUE)?.0,
            name,
            self.remote.is_some(),
            &self.cancel,
        )
    }
    fn read_acl(&self, path: &CanonicalPath) -> RegResult<AclSummary> {
        windows::read_acl(self.open(path, READ_CONTROL)?.0, &self.cancel)
    }
}

fn check_persistent_key_flags(flags: &[u32; 3], bytes: u32) -> RegResult<()> {
    // KEY_FLAGS_INFORMATION = Wow64Flags, KeyFlags, ControlFlags. Unknown
    // layouts must not be interpreted as a persisted, restorable key.
    if bytes != std::mem::size_of_val(flags) as u32 || flags[1] & 3 != 0 {
        return Err(RegError::Unsupported(
            "volatile, linked or unverified registry key cannot be restored faithfully".into(),
        ));
    }
    Ok(())
}

fn verify_persistent_key(handle: HKEY) -> RegResult<()> {
    if is_predefined(handle) {
        return Err(RegError::Unsupported(
            "cannot verify flags on a predefined root".into(),
        ));
    }
    type Query = unsafe extern "system" fn(HKEY, u32, *mut std::ffi::c_void, u32, *mut u32) -> i32;
    let query: Query =
        unsafe { std::mem::transmute(windows::procedure("ntdll.dll", c"NtQueryKey")?) };
    let mut flags = [0u32; 3];
    let mut bytes = 0;
    // SAFETY: the key is open for query; the fixed output buffer and returned
    // length stay live until the synchronous native query finishes.
    windows::nt_check("NtQueryKey(KeyFlagsInformation)", unsafe {
        query(
            handle,
            5,
            flags.as_mut_ptr().cast(),
            std::mem::size_of_val(&flags) as u32,
            &mut bytes,
        )
    })?;
    check_persistent_key_flags(&flags, bytes)
}

fn preflight_restore_value(value: &RawValue, is_remote: bool) -> RegResult<()> {
    windows::UnicodeString::new(&value.name)?;
    let bytes = value.data.to_raw();
    size_u32(bytes.len())?;
    if is_remote {
        let exact = value.name.contains(&0)
            || match value.data.reg_type() {
                RegType::Sz | RegType::ExpandSz => {
                    !bytes.len().is_multiple_of(2) || !bytes.ends_with(&[0, 0])
                }
                RegType::MultiSz => {
                    !bytes.len().is_multiple_of(2) || !bytes.ends_with(&[0, 0, 0, 0])
                }
                _ => false,
            };
        if exact {
            return Err(RegError::Unsupported(
                "cannot guarantee a lossless remote Win32 tree restore of this raw registry value"
                    .into(),
            ));
        }
    }
    Ok(())
}

impl RegBackend for Win32Backend {
    fn target_status(&self, path: &CanonicalPath) -> RegResult<TargetStatus> {
        match self.open(path, KEY_QUERY_VALUE) {
            Ok(_) => Ok(TargetStatus::Exists),
            Err(RegError::NotFound(_)) => Ok(TargetStatus::Missing),
            Err(e) => Err(e),
        }
    }
    fn capture(&self, roots: &[CanonicalPath]) -> RegResult<CapturedState> {
        let _privileges = if !self.backup && self.remote.is_none() {
            privilege::BackupPrivileges::enter_if_admin()?
        } else {
            None
        };
        if _privileges.is_some() {
            let active = Self {
                backup: true,
                ..self.clone()
            };
            capture_read(&active, roots, &self.cancel)
        } else {
            capture_read(self, roots, &self.cancel)
        }
    }
    fn restore_capabilities(&self) -> RestoreCapabilities {
        RestoreCapabilities {
            acl: true,
            last_write_time: false,
        }
    }
    fn set_value(&self, path: &CanonicalPath, value: &RawValue) -> RegResult<()> {
        let key = self.open(path, KEY_SET_VALUE)?;
        let bytes = value.data.to_raw();
        let exact = value.name.contains(&0)
            || match value.data.reg_type() {
                RegType::Sz | RegType::ExpandSz => {
                    !bytes.len().is_multiple_of(2) || !bytes.ends_with(&[0, 0])
                }
                RegType::MultiSz => {
                    !bytes.len().is_multiple_of(2) || !bytes.ends_with(&[0, 0, 0, 0])
                }
                _ => false,
            };
        if exact {
            if self.remote.is_some() {
                return Err(RegError::Unsupported(
                    "RPC cannot guarantee a noncanonical string write".into(),
                ));
            }
            type Set = unsafe extern "system" fn(
                HKEY,
                *const windows::UnicodeString,
                u32,
                u32,
                *const std::ffi::c_void,
                u32,
            ) -> i32;
            let set: Set =
                unsafe { std::mem::transmute(windows::procedure("ntdll.dll", c"NtSetValueKey")?) };
            let name = windows::UnicodeString::new(&value.name)?;
            return windows::nt_check("NtSetValueKey", unsafe {
                set(
                    key.0,
                    &name,
                    0,
                    value.data.reg_type().code(),
                    bytes.as_ptr().cast(),
                    size_u32(bytes.len())?,
                )
            });
        }
        let name = terminated(&value.name)?;
        check("RegSetValueExW", unsafe {
            RegSetValueExW(
                key.0,
                name.as_ptr(),
                0,
                value.data.reg_type().code(),
                bytes.as_ptr(),
                size_u32(bytes.len())?,
            )
        })
    }
    fn delete_value(&self, path: &CanonicalPath, name: &[u16]) -> RegResult<()> {
        let key = self.open(path, KEY_SET_VALUE)?;
        if name.contains(&0) {
            if self.remote.is_some() {
                return Err(RegError::Unsupported(
                    "RPC cannot address a counted NUL value name".into(),
                ));
            }
            type Delete = unsafe extern "system" fn(HKEY, *const windows::UnicodeString) -> i32;
            let delete: Delete = unsafe {
                std::mem::transmute(windows::procedure("ntdll.dll", c"NtDeleteValueKey")?)
            };
            let name = windows::UnicodeString::new(name)?;
            return windows::nt_check("NtDeleteValueKey", unsafe { delete(key.0, &name) });
        }
        let name = terminated(name)?;
        check("RegDeleteValueW", unsafe {
            RegDeleteValueW(key.0, name.as_ptr())
        })
    }
    fn create_key(&self, path: &CanonicalPath) -> RegResult<()> {
        self.create_with_class(path, &[])
    }
    fn delete_key_tree(&self, path: &CanonicalPath) -> RegResult<()> {
        parent(path)?;
        self.delete_open_tree(path)
    }
    fn rename_key(&self, source: &CanonicalPath, target: &CanonicalPath) -> RegResult<()> {
        WriteOperation::RenameKey {
            source: source.clone(),
            target: target.clone(),
        }
        .validate()?;
        type Rename = unsafe extern "system" fn(HKEY, *const u16, *const u16) -> u32;
        let rename: Rename =
            unsafe { std::mem::transmute(windows::procedure("advapi32.dll", c"RegRenameKey")?) };
        let key = self.open(source, KEY_WRITE | DELETE)?;
        let name = terminated(leaf(target))?;
        check("RegRenameKey", unsafe {
            rename(key.0, null(), name.as_ptr())
        })
    }
    fn validate_restore(&self, state: &CapturedState) -> RegResult<()> {
        let _privileges = if !self.backup && self.remote.is_none() {
            privilege::BackupPrivileges::enter_if_admin()?
        } else {
            None
        };
        if _privileges.is_some() {
            let active = Self {
                backup: true,
                ..self.clone()
            };
            return active.validate_restore(state);
        }
        state.validate_for_restore()?;
        self.cancel.check()?;
        if self.remote.is_some() {
            return Err(RegError::Unsupported(
                "remote tree replacement cannot verify key persistence and access before deletion"
                    .into(),
            ));
        }
        // Complete all format checks before attempting a destructive operation.
        for image in &state.keys {
            self.cancel.check()?;
            terminated(&image.class_name)?;
            terminated(&image.path.subkey)?;
            if image.class_name.len() > 255 || leaf(&image.path).len() > 255 {
                return Err(RegError::InvalidPath(
                    "key name or class exceeds Win32 limits".into(),
                ));
            }
            Self::parse_restore_acl(
                image
                    .acl
                    .as_deref()
                    .ok_or_else(|| RegError::Unsupported("missing restore ACL".into()))?,
            )?;
            for value in &image.values {
                preflight_restore_value(value, self.remote.is_some())?;
            }
        }
        for root in &state.roots {
            let parent_key = self.open(&parent(root)?, KEY_CREATE_SUB_KEY | KEY_QUERY_VALUE)?;
            if is_link_handle(parent_key.0)? {
                return Err(RegError::Unsupported(
                    "cannot restore into a registry link".into(),
                ));
            }
            if self.target_status(root)? == TargetStatus::Exists {
                let mut pending = vec![root.clone()];
                while let Some(path) = pending.pop() {
                    self.cancel.check()?;
                    let key =
                        self.open(&path, KEY_QUERY_VALUE | KEY_ENUMERATE_SUB_KEYS | DELETE)?;
                    verify_persistent_key(key.0)?;
                    if is_link_handle(key.0)? {
                        return Err(RegError::Unsupported(
                            "restore would replace a registry link".into(),
                        ));
                    }
                    for name in subkeys(key.0, &self.cancel)? {
                        pending.push(path.join(&name)?);
                    }
                }
            }
        }
        self.cancel.check()
    }
    fn restore(&self, state: &CapturedState) -> RegResult<()> {
        let _privileges = if !self.backup && self.remote.is_none() {
            privilege::BackupPrivileges::enter_if_admin()?
        } else {
            None
        };
        let active = Self {
            backup: self.backup || _privileges.is_some(),
            ..self.clone()
        };
        active.validate_restore(state)?;
        // Once deletion starts do not intentionally stop halfway through
        // reconstruction. Real OS failures still propagate to the journal.
        let commit = Self {
            cancel: CancellationToken::new(),
            ..active
        };
        for root in &state.roots {
            if commit.target_status(root)? == TargetStatus::Exists {
                commit.delete_key_tree(root)?;
            }
        }
        for key in &state.keys {
            commit.create_with_class(&key.path, &key.class_name)?;
            for value in &key.values {
                commit.set_value(&key.path, value)?;
            }
        }
        for key in state.keys.iter().rev() {
            if let Some(acl) = &key.acl {
                commit.write_acl(&key.path, acl)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    #[test]
    fn pure_restore_preflight_rejects_volatile_unknown_flags_and_malformed_values() {
        assert!(check_persistent_key_flags(&[0, 1, 0], 12).is_err());
        assert!(check_persistent_key_flags(&[0, 0, 0], 4).is_err());
        assert!(check_persistent_key_flags(&[0, 0, 0], 12).is_ok());
        assert!(is_predefined(HKEY_LOCAL_MACHINE));
        assert!(!is_predefined(std::ptr::null_mut()));
        let mut value = RawValue {
            name: vec![],
            data: RegValueData::Sz(vec![65]),
        };
        assert!(preflight_restore_value(&value, true).is_err());
        assert!(preflight_restore_value(&value, false).is_ok());
        value.data = RegValueData::string("A");
        assert!(preflight_restore_value(&value, true).is_ok());
        value.name.push(0);
        assert!(preflight_restore_value(&value, true).is_err());
        assert!(preflight_restore_value(&value, false).is_ok());
    }

    #[test]
    fn query_link_kind_retries_on_error_more_data_and_grows_buffer() {
        let mut observed_sizes = Vec::new();
        let kind = query_link_kind_with(|buf| match buf {
            None => {
                observed_sizes.push(0);
                (ERROR_MORE_DATA, 0, 512)
            }
            Some(slice) => {
                observed_sizes.push(slice.len());
                if slice.len() < 1024 {
                    (ERROR_MORE_DATA, 0, 1024)
                } else {
                    (ERROR_SUCCESS, REG_LINK, 1024)
                }
            }
        })
        .unwrap();
        assert_eq!(kind, Some(REG_LINK));
        assert_eq!(observed_sizes, vec![0, 512, 1024]);
    }

    #[test]
    fn query_link_kind_handles_zero_needed_on_more_data_and_non_link_values() {
        let mut calls = 0;
        let kind = query_link_kind_with(|buf| {
            calls += 1;
            match buf {
                None => (ERROR_MORE_DATA, 0, 0),
                Some(slice) if slice.len() < 512 => (ERROR_MORE_DATA, 0, 0),
                Some(_) => (ERROR_SUCCESS, REG_SZ, 64),
            }
        })
        .unwrap();
        assert_eq!(kind, Some(REG_SZ));
        assert_eq!(calls, 3);

        let missing = query_link_kind_with(|_| (ERROR_FILE_NOT_FOUND, 0, 0)).unwrap();
        assert_eq!(missing, None);
    }

    #[test]
    fn hkey_current_config_opens_and_lists_cleanly_without_intermediate_link_error() {
        let backend = Win32Backend::new();
        let hkcc = CanonicalPath::new(
            CanonicalRoot::Hklm,
            RegView::Bits64,
            r"SYSTEM\CurrentControlSet\Hardware Profiles\Current"
                .encode_utf16()
                .collect(),
        )
        .unwrap();

        let meta = backend.get_key_meta(&hkcc).expect("HKCC get_key_meta");
        let subkeys = backend.list_subkeys(&hkcc).expect("HKCC list_subkeys");
        let _values = backend.list_values(&hkcc).expect("HKCC list_values");
        assert_eq!(subkeys.len(), meta.subkey_count as usize);
        if let Some(first) = subkeys.first() {
            let _ = backend
                .list_values(&first.path)
                .expect("HKCC child list_values");
        }
    }

    #[test]
    fn hkey_local_machine_list_subkeys_succeeds_despite_restricted_children() {
        let backend = Win32Backend::new();
        let hklm = CanonicalPath::new(CanonicalRoot::Hklm, RegView::Bits64, vec![]).unwrap();
        let subkeys = backend.list_subkeys(&hklm).expect("HKLM list_subkeys");
        assert!(
            subkeys.iter().any(|k| {
                String::from_utf16_lossy(&k.path.subkey).eq_ignore_ascii_case("SOFTWARE")
            }),
            "expected HKLM\\SOFTWARE in subkeys"
        );
    }
}
