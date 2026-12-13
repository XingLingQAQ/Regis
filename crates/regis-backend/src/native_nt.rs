use std::{ffi::c_void, mem::size_of, ptr::null_mut};

use regis_core::{
    CanonicalPath, CanonicalRoot, Hive, RegError, RegPath, RegReadBackend, RegResult, RegType,
    RegValueData, RegView,
    backend::CanonicalKeyNode,
    model::{AclSummary, KeyMeta},
};
use windows_sys::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::READ_CONTROL,
    System::Registry::{KEY_ENUMERATE_SUB_KEYS, KEY_QUERY_VALUE},
};

use crate::{
    CancellationToken,
    windows::{self, UnicodeString, nt_check},
};
pub use regis_core::tx::RawValue;

const STATUS_BUFFER_OVERFLOW: i32 = 0x8000_0005_u32 as i32;
const STATUS_BUFFER_TOO_SMALL: i32 = 0xC000_0023_u32 as i32;
const STATUS_NO_MORE_ENTRIES: i32 = 0x8000_001A_u32 as i32;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NativePath(Vec<u16>);

impl NativePath {
    pub fn new(units: Vec<u16>) -> RegResult<Self> {
        let prefix: Vec<u16> = r"\REGISTRY".encode_utf16().collect();
        if units.len() < prefix.len()
            || !units[..prefix.len()]
                .iter()
                .zip(&prefix)
                .all(|(&a, &b)| a == b || (a <= 127 && (a as u8).to_ascii_uppercase() == b as u8))
            || (units.len() > prefix.len() && units[prefix.len()] != u16::from(b'\\'))
            || units.len() > u16::MAX as usize / 2
        {
            return Err(RegError::InvalidPath(
                "Native NT path must start with \\REGISTRY and fit UNICODE_STRING".into(),
            ));
        }
        Ok(Self(units))
    }

    pub fn from_path(path: &RegPath) -> RegResult<Self> {
        if path.hive() != Hive::NativeNt {
            return Err(RegError::InvalidPath(
                "Native NT requires a \\REGISTRY path".into(),
            ));
        }
        Self::new(path.to_string().encode_utf16().collect())
    }

    pub fn as_utf16(&self) -> &[u16] {
        &self.0
    }

    pub fn join(&self, name: &[u16]) -> RegResult<Self> {
        if name.is_empty() || name.contains(&u16::from(b'\\')) {
            return Err(RegError::InvalidPath(
                "expected one Native NT key name".into(),
            ));
        }
        let mut units = self.0.clone();
        units.push(u16::from(b'\\'));
        units.extend_from_slice(name);
        Self::new(units)
    }

    pub fn to_reg_path(&self) -> RegResult<RegPath> {
        let subkey = if self.0.len() == 9 {
            &[][..]
        } else {
            &self.0[10..]
        };
        RegPath::new(Hive::NativeNt, windows::strict_name(subkey)?)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeKeyNode {
    pub path: NativePath,
    pub last_write_filetime: u64,
}

#[repr(C)]
struct ObjectAttributes {
    length: u32,
    root_directory: HANDLE,
    object_name: *mut UnicodeString,
    attributes: u32,
    security_descriptor: *mut c_void,
    security_quality_of_service: *mut c_void,
}

type OpenKey = unsafe extern "system" fn(*mut HANDLE, u32, *const ObjectAttributes, u32) -> i32;
type Enumerate = unsafe extern "system" fn(HANDLE, u32, u32, *mut c_void, u32, *mut u32) -> i32;
type QueryKey = unsafe extern "system" fn(HANDLE, u32, *mut c_void, u32, *mut u32) -> i32;
type QueryValue =
    unsafe extern "system" fn(HANDLE, *const UnicodeString, u32, *mut c_void, u32, *mut u32) -> i32;
type Close = unsafe extern "system" fn(HANDLE) -> i32;

#[derive(Clone, Copy)]
struct Api {
    open: OpenKey,
    enumerate_keys: Enumerate,
    query_key: QueryKey,
    enumerate_values: Enumerate,
    query_value: QueryValue,
    close: Close,
}

struct NtKey {
    handle: HANDLE,
    close: Close,
}

impl Drop for NtKey {
    fn drop(&mut self) {
        unsafe {
            (self.close)(self.handle);
        }
    }
}

#[derive(Clone)]
pub struct NativeNtBackend {
    api: Api,
    cancel: CancellationToken,
    view: RegView,
}

impl NativeNtBackend {
    pub fn new() -> RegResult<Self> {
        // ntdll remains loaded for the lifetime of the process.
        let api = unsafe {
            Api {
                open: std::mem::transmute::<unsafe extern "system" fn() -> isize, OpenKey>(
                    windows::procedure("ntdll.dll", c"NtOpenKeyEx")?,
                ),
                enumerate_keys: std::mem::transmute::<
                    unsafe extern "system" fn() -> isize,
                    Enumerate,
                >(windows::procedure(
                    "ntdll.dll",
                    c"NtEnumerateKey",
                )?),
                query_key: std::mem::transmute::<unsafe extern "system" fn() -> isize, QueryKey>(
                    windows::procedure("ntdll.dll", c"NtQueryKey")?,
                ),
                enumerate_values: std::mem::transmute::<
                    unsafe extern "system" fn() -> isize,
                    Enumerate,
                >(windows::procedure(
                    "ntdll.dll",
                    c"NtEnumerateValueKey",
                )?),
                query_value: std::mem::transmute::<unsafe extern "system" fn() -> isize, QueryValue>(
                    windows::procedure("ntdll.dll", c"NtQueryValueKey")?,
                ),
                close: std::mem::transmute::<unsafe extern "system" fn() -> isize, Close>(
                    windows::procedure("ntdll.dll", c"NtClose")?,
                ),
            }
        };
        Ok(Self {
            api,
            cancel: CancellationToken::new(),
            view: RegView::Bits64,
        })
    }

    pub fn with_cancellation(mut self, cancel: CancellationToken) -> Self {
        self.cancel = self.cancel.linked(&cancel);
        self
    }
    pub fn with_view(mut self, view: RegView) -> Self {
        self.view = view;
        self
    }

    fn open(&self, path: &NativePath, access: u32) -> RegResult<NtKey> {
        self.cancel.check()?;
        let mut key = self.open_at(
            null_mut(),
            &path.as_utf16()[..9],
            if path.as_utf16().len() == 9 {
                access
            } else {
                KEY_QUERY_VALUE | KEY_ENUMERATE_SUB_KEYS
            },
        )?;
        if path.as_utf16().len() == 9 {
            return Ok(key);
        }
        let parts: Vec<_> = path.as_utf16()[10..].split(|u| *u == 92).collect();
        for (i, part) in parts.iter().enumerate() {
            self.cancel.check()?;
            let name: Vec<_> = "SymbolicLinkValue".encode_utf16().collect();
            let name = UnicodeString::new(&name)?;
            let link = nt_buffer(
                "NtQueryValueKey(link)",
                &self.cancel,
                |buffer, size, needed| unsafe {
                    (self.api.query_value)(key.handle, &name, 1, buffer, size, needed)
                },
            );
            match link {
                Ok(buffer) if parse_value(&buffer)?.data.reg_type() == RegType::Link => {
                    return Err(RegError::Unsupported(
                        "intermediate native registry link".into(),
                    ));
                }
                Ok(_) | Err(RegError::NotFound(_)) => {}
                Err(error) => return Err(error),
            }
            let rights = if i + 1 == parts.len() {
                access
            } else {
                KEY_QUERY_VALUE | KEY_ENUMERATE_SUB_KEYS
            };
            key = self.open_at(key.handle, part, rights)?;
        }
        Ok(key)
    }

    fn open_at(&self, root: HANDLE, units: &[u16], access: u32) -> RegResult<NtKey> {
        let mut name = UnicodeString::new(units)?;
        let attributes = ObjectAttributes {
            length: size_of::<ObjectAttributes>() as u32,
            root_directory: root,
            object_name: &mut name,
            attributes: 0x40 | 0x100, // OBJ_CASE_INSENSITIVE | OBJ_OPENLINK
            security_descriptor: null_mut(),
            security_quality_of_service: null_mut(),
        };
        let mut handle = null_mut();
        nt_check(
            &format!("NtOpenKeyEx({})", regis_core::model::escape_utf16(units)),
            unsafe {
                (self.api.open)(
                    &mut handle,
                    access | self.view.access_flag(),
                    &attributes,
                    windows_sys::Win32::System::Registry::REG_OPTION_OPEN_LINK,
                )
            },
        )?;
        Ok(NtKey {
            handle,
            close: self.api.close,
        })
    }

    pub fn list_subkeys_raw(&self, path: &NativePath) -> RegResult<Vec<NativeKeyNode>> {
        let key = self.open(path, KEY_ENUMERATE_SUB_KEYS)?;
        let mut children = Vec::new();
        for index in 0.. {
            self.cancel.check()?;
            let buffer = nt_buffer(
                "NtEnumerateKey",
                &self.cancel,
                |buffer, size, needed| unsafe {
                    (self.api.enumerate_keys)(key.handle, index, 0, buffer, size, needed)
                },
            );
            let buffer = match buffer {
                Err(RegError::Backend { code, .. })
                    if code == i64::from(STATUS_NO_MORE_ENTRIES) =>
                {
                    break;
                }
                other => other?,
            };
            let name = utf16_at(&buffer, 16, number(&buffer, 12)? as usize)?;
            let path = path.join(&name)?;
            let last_write_filetime =
                u64::from_le_bytes(slice(&buffer, 0, 8)?.try_into().expect("eight bytes"));
            children.push(NativeKeyNode {
                path,
                last_write_filetime,
            });
        }
        Ok(children)
    }

    pub fn get_key_meta_raw(&self, path: &NativePath) -> RegResult<KeyMeta> {
        let key = self.open(path, KEY_QUERY_VALUE)?;
        let buffer = nt_buffer("NtQueryKey", &self.cancel, |buffer, size, needed| unsafe {
            (self.api.query_key)(key.handle, 2, buffer, size, needed)
        })?;
        let time = u64::from_le_bytes(slice(&buffer, 0, 8)?.try_into().expect("eight bytes"));
        let class_length = number(&buffer, 16)? as usize;
        let class_name = if class_length == 0 {
            Vec::new()
        } else {
            utf16_at(&buffer, number(&buffer, 12)? as usize, class_length)?
        };
        Ok(KeyMeta {
            subkey_count: number(&buffer, 20)?,
            value_count: number(&buffer, 32)?,
            last_write_filetime: time,
            class_name,
        })
    }

    pub fn list_values_raw(&self, path: &NativePath) -> RegResult<Vec<RawValue>> {
        let key = self.open(path, KEY_QUERY_VALUE)?;
        let mut values = Vec::new();
        for index in 0.. {
            self.cancel.check()?;
            let buffer = nt_buffer(
                "NtEnumerateValueKey",
                &self.cancel,
                |buffer, size, needed| unsafe {
                    (self.api.enumerate_values)(key.handle, index, 1, buffer, size, needed)
                },
            );
            let buffer = match buffer {
                Err(RegError::Backend { code, .. })
                    if code == i64::from(STATUS_NO_MORE_ENTRIES) =>
                {
                    break;
                }
                other => other?,
            };
            values.push(parse_value(&buffer)?);
        }
        Ok(values)
    }

    pub fn read_value_raw(&self, path: &NativePath, name: &[u16]) -> RegResult<RawValue> {
        let key = self.open(path, KEY_QUERY_VALUE)?;
        let name = UnicodeString::new(name)?;
        let buffer = nt_buffer(
            "NtQueryValueKey",
            &self.cancel,
            |buffer, size, needed| unsafe {
                (self.api.query_value)(key.handle, &name, 1, buffer, size, needed)
            },
        )?;
        parse_value(&buffer)
    }

    pub fn read_acl_raw(&self, path: &NativePath) -> RegResult<AclSummary> {
        type QuerySecurity =
            unsafe extern "system" fn(HANDLE, u32, *mut c_void, u32, *mut u32) -> i32;
        let query: QuerySecurity = unsafe {
            std::mem::transmute(windows::procedure("ntdll.dll", c"NtQuerySecurityObject")?)
        };
        let key = self.open(path, READ_CONTROL)?;
        let buffer = nt_buffer(
            "NtQuerySecurityObject",
            &self.cancel,
            |buffer, size, needed| unsafe { query(key.handle, 7, buffer, size, needed) },
        )?;
        windows::descriptor_acl(&buffer)
    }
}

fn parse_value(buffer: &[u8]) -> RegResult<RawValue> {
    let name = utf16_at(buffer, 20, number(buffer, 16)? as usize)?;
    let length = number(buffer, 12)? as usize;
    let data = if length == 0 {
        Vec::new()
    } else {
        slice(buffer, number(buffer, 8)? as usize, length)?.to_vec()
    };
    Ok(RawValue {
        name,
        data: RegValueData::from_raw(RegType::from_code(number(buffer, 4)?), data),
    })
}

fn nt_buffer(
    operation: &str,
    cancel: &CancellationToken,
    mut call: impl FnMut(*mut c_void, u32, *mut u32) -> i32,
) -> RegResult<Vec<u8>> {
    let mut buffer = vec![0_u64; 64];
    loop {
        cancel.check()?;
        let mut needed = 0;
        let size = u32::try_from(buffer.len() * 8)
            .map_err(|_| RegError::Unsupported("Native NT buffer exceeds u32 length".into()))?;
        let status = call(buffer.as_mut_ptr().cast(), size, &mut needed);
        if matches!(status, STATUS_BUFFER_OVERFLOW | STATUS_BUFFER_TOO_SMALL) {
            buffer.resize((needed as usize).div_ceil(8).max(buffer.len() * 2), 0);
            continue;
        }
        nt_check(operation, status)?;
        if needed > size {
            return Err(RegError::Backend {
                operation: operation.into(),
                code: 0,
                message: "invalid NT output length".into(),
            });
        }
        let bytes =
            unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), needed as usize) };
        return Ok(bytes.to_vec());
    }
}

fn slice(buffer: &[u8], offset: usize, length: usize) -> RegResult<&[u8]> {
    offset
        .checked_add(length)
        .and_then(|end| buffer.get(offset..end))
        .ok_or_else(|| RegError::Backend {
            operation: "decode NT buffer".into(),
            code: 0,
            message: "invalid field bounds".into(),
        })
}

fn number(buffer: &[u8], offset: usize) -> RegResult<u32> {
    Ok(u32::from_le_bytes(
        slice(buffer, offset, 4)?.try_into().expect("four bytes"),
    ))
}

fn utf16_at(buffer: &[u8], offset: usize, length: usize) -> RegResult<Vec<u16>> {
    if !length.is_multiple_of(2) {
        return Err(RegError::Backend {
            operation: "decode NT name".into(),
            code: 0,
            message: "odd UTF-16 byte length".into(),
        });
    }
    Ok(slice(buffer, offset, length)?
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect())
}

impl NativePath {
    pub fn from_canonical(path: &CanonicalPath) -> RegResult<Self> {
        path.validate()?;
        let mut units: Vec<u16> = match &path.root {
            CanonicalRoot::Hklm => r"\REGISTRY\MACHINE".encode_utf16().collect(),
            CanonicalRoot::Hku(sid) => format!(r"\REGISTRY\USER\{sid}").encode_utf16().collect(),
            _ => {
                return Err(RegError::Unsupported(
                    "Native NT accepts local machine/user paths only".into(),
                ));
            }
        };
        if !path.subkey.is_empty() {
            units.push(92);
            units.extend_from_slice(&path.subkey);
        }
        Self::new(units)
    }
}

impl RegReadBackend for NativeNtBackend {
    fn list_subkeys(&self, path: &CanonicalPath) -> RegResult<Vec<CanonicalKeyNode>> {
        let backend = self.clone().with_view(path.view);
        let root = NativePath::from_canonical(path)?;
        let children = backend.list_subkeys_raw(&root)?;
        children
            .into_iter()
            .map(|node| {
                backend.cancel.check()?;
                let name = &node.path.as_utf16()[root.as_utf16().len() + 1..];
                let child = path.join(name)?;
                Ok(CanonicalKeyNode {
                    path: child,
                    meta: backend.get_key_meta_raw(&node.path)?,
                })
            })
            .collect()
    }
    fn list_values(&self, path: &CanonicalPath) -> RegResult<Vec<RawValue>> {
        self.clone()
            .with_view(path.view)
            .list_values_raw(&NativePath::from_canonical(path)?)
    }
    fn get_key_meta(&self, path: &CanonicalPath) -> RegResult<KeyMeta> {
        self.clone()
            .with_view(path.view)
            .get_key_meta_raw(&NativePath::from_canonical(path)?)
    }
    fn read_value(&self, path: &CanonicalPath, name: &[u16]) -> RegResult<RawValue> {
        self.clone()
            .with_view(path.view)
            .read_value_raw(&NativePath::from_canonical(path)?, name)
    }
    fn read_acl(&self, path: &CanonicalPath) -> RegResult<AclSummary> {
        self.clone()
            .with_view(path.view)
            .read_acl_raw(&NativePath::from_canonical(path)?)
    }
}

#[cfg(test)]
mod sandbox_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows::nt_error;

    #[test]
    fn hidden_names_preserve_nuls_and_surrogates() {
        let root = NativePath::new(r"\REGISTRY\MACHINE".encode_utf16().collect()).unwrap();
        let name = [b'A' as u16, 0, 0xD800, b'B' as u16];
        let child = root.join(&name).unwrap();
        assert_eq!(&child.as_utf16()[root.as_utf16().len() + 1..], &name);
        assert!(child.to_reg_path().is_err());
        let unicode = UnicodeString::new(child.as_utf16()).unwrap();
        assert_eq!(unicode.length as usize, child.as_utf16().len() * 2);
        assert_eq!(unicode.maximum_length, unicode.length);
    }

    #[test]
    fn query_buffer_does_not_treat_enumeration_end_as_success() {
        let result = nt_buffer(
            "NtQueryValueKey(link)",
            &CancellationToken::new(),
            |_, _, _| STATUS_NO_MORE_ENTRIES,
        );
        assert!(matches!(
            result,
            Err(RegError::Backend { code, .. }) if code == i64::from(STATUS_NO_MORE_ENTRIES)
        ));
    }

    #[test]
    fn native_status_mapping_preserves_failure() {
        assert!(matches!(
            nt_error("open", 0xC000_0022_u32 as i32),
            RegError::AccessDenied(_)
        ));
        assert!(matches!(
            nt_error("open", 0xC000_0034_u32 as i32),
            RegError::NotFound(_)
        ));
        assert!(matches!(
            nt_error("open", -123),
            RegError::Backend { code: -123, .. }
        ));
    }

    #[test]
    fn value_buffers_preserve_hidden_names_and_malformed_data() {
        let mut bytes = vec![0; 28];
        bytes[4..8].copy_from_slice(&1_u32.to_le_bytes());
        bytes[8..12].copy_from_slice(&26_u32.to_le_bytes());
        bytes[12..16].copy_from_slice(&2_u32.to_le_bytes());
        bytes[16..20].copy_from_slice(&6_u32.to_le_bytes());
        bytes[20..26].copy_from_slice(&[65, 0, 0, 0, 0, 0xD8]);
        bytes[26..].copy_from_slice(&[0, 0xD8]);
        let value = parse_value(&bytes).unwrap();
        assert_eq!(value.name, [65, 0, 0xD800]);
        assert_eq!(value.data.to_raw(), [0, 0xD8]);
        assert!(parse_value(&bytes[..21]).is_err());
    }
}
