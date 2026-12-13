use std::{ffi::c_void, ptr::null_mut};

use regis_core::{RegError, RegResult, RegValueData, decoder::summarize_sddl, model::AclSummary};
use windows_sys::Win32::{
    Foundation::*,
    Security::{
        Authorization::ConvertSecurityDescriptorToStringSecurityDescriptorW,
        DACL_SECURITY_INFORMATION, GROUP_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
    },
    System::{
        LibraryLoader::{GetModuleHandleW, GetProcAddress},
        Registry::{HKEY, RegGetKeySecurity},
    },
};

pub(crate) fn error(operation: &str, code: u32) -> RegError {
    let message = format!(
        "{operation}: {}",
        std::io::Error::from_raw_os_error(code as i32)
    );
    match code {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND | ERROR_KEY_DELETED => {
            RegError::NotFound(message)
        }
        ERROR_ACCESS_DENIED | ERROR_PRIVILEGE_NOT_HELD => RegError::AccessDenied(message),
        ERROR_INVALID_NAME | ERROR_BAD_PATHNAME | ERROR_FILENAME_EXCED_RANGE => {
            RegError::InvalidPath(message)
        }
        ERROR_ALREADY_EXISTS => RegError::Conflict(message),
        _ => RegError::Backend {
            operation: operation.into(),
            code: i64::from(code),
            message,
        },
    }
}

#[repr(C)]
pub(crate) struct UnicodeString {
    pub(crate) length: u16,
    pub(crate) maximum_length: u16,
    pub(crate) buffer: *mut u16,
}

impl UnicodeString {
    pub(crate) fn new(units: &[u16]) -> RegResult<Self> {
        let length = units
            .len()
            .checked_mul(2)
            .and_then(|size| u16::try_from(size).ok())
            .ok_or_else(|| RegError::InvalidPath("name exceeds UNICODE_STRING length".into()))?;
        Ok(Self {
            length,
            maximum_length: length,
            buffer: units.as_ptr().cast_mut(),
        })
    }
}

pub(crate) fn nt_error(operation: &str, status: i32) -> RegError {
    let message = format!("{operation}: NTSTATUS 0x{:08X}", status as u32);
    match status as u32 {
        0xC000_000F | 0xC000_0034 | 0xC000_003A | 0xC000_017C => RegError::NotFound(message),
        0xC000_0022 | 0xC000_0061 => RegError::AccessDenied(message),
        _ => RegError::Backend {
            operation: operation.into(),
            code: i64::from(status),
            message,
        },
    }
}

pub(crate) fn nt_check(operation: &str, status: i32) -> RegResult<()> {
    if status >= 0 {
        Ok(())
    } else {
        Err(nt_error(operation, status))
    }
}

pub(crate) fn query_value_exact(
    handle: HKEY,
    name: &[u16],
    cancel: &crate::CancellationToken,
) -> RegResult<RegValueData> {
    type Query = unsafe extern "system" fn(
        HKEY,
        *const UnicodeString,
        u32,
        *mut c_void,
        u32,
        *mut u32,
    ) -> i32;
    let query: Query = unsafe { std::mem::transmute(procedure("ntdll.dll", c"NtQueryValueKey")?) };
    let name = UnicodeString::new(name)?;
    let mut buffer = vec![0_u64; 64];
    loop {
        cancel.check()?;
        let size = u32::try_from(buffer.len() * 8)
            .map_err(|_| RegError::Unsupported("Native NT value exceeds u32 length".into()))?;
        let mut needed = 0;
        let status = unsafe {
            query(
                handle,
                &name,
                2,
                buffer.as_mut_ptr().cast(),
                size,
                &mut needed,
            )
        };
        if matches!(status as u32, 0x8000_0005 | 0xC000_0023) {
            buffer.resize((needed as usize).div_ceil(8).max(buffer.len() * 2), 0);
            continue;
        }
        nt_check("NtQueryValueKey", status)?;
        if needed < 12 || needed > size {
            return Err(RegError::Backend {
                operation: "NtQueryValueKey".into(),
                code: 0,
                message: "invalid value header length".into(),
            });
        }
        let bytes =
            unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), needed as usize) };
        let kind = u32::from_le_bytes(bytes[4..8].try_into().expect("four bytes"));
        let length = u32::from_le_bytes(bytes[8..12].try_into().expect("four bytes")) as usize;
        let payload = bytes
            .get(12..)
            .and_then(|data| data.get(..length))
            .ok_or_else(|| RegError::Backend {
                operation: "NtQueryValueKey".into(),
                code: 0,
                message: "invalid value payload length".into(),
            })?;
        return Ok(RegValueData::from_raw(
            regis_core::RegType::from_code(kind),
            payload.to_vec(),
        ));
    }
}

pub(crate) fn check(operation: &str, status: u32) -> RegResult<()> {
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(error(operation, status))
    }
}

pub(crate) fn check_bool(operation: &str, success: i32) -> RegResult<()> {
    if success != 0 {
        Ok(())
    } else {
        Err(error(operation, unsafe { GetLastError() }))
    }
}

pub(crate) fn wide(text: &str) -> RegResult<Vec<u16>> {
    terminated(&text.encode_utf16().collect::<Vec<_>>())
}

pub(crate) fn terminated(units: &[u16]) -> RegResult<Vec<u16>> {
    if units.contains(&0) {
        return Err(RegError::InvalidPath(
            "Win32 names cannot contain NUL; use Native NT".into(),
        ));
    }
    Ok(units.iter().copied().chain([0]).collect())
}

pub(crate) fn strict_name(units: &[u16]) -> RegResult<String> {
    if units.contains(&0) {
        return Err(RegError::Unsupported(
            "core names cannot represent NUL; use the raw interface".into(),
        ));
    }
    String::from_utf16(units).map_err(|_| {
        RegError::Unsupported(
            "core names cannot represent isolated UTF-16 surrogates; use the raw interface".into(),
        )
    })
}

pub(crate) struct Handle(pub HANDLE);

// Owned kernel handles may be used and closed on another thread.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

pub(crate) struct LocalAllocation(pub *mut c_void);

impl Drop for LocalAllocation {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0);
        }
    }
}

pub(crate) fn procedure(
    module: &str,
    name: &std::ffi::CStr,
) -> RegResult<unsafe extern "system" fn() -> isize> {
    let module = wide(module)?;
    let handle = unsafe { GetModuleHandleW(module.as_ptr()) };
    if handle.is_null() {
        return Err(error("GetModuleHandleW", unsafe { GetLastError() }));
    }
    unsafe { GetProcAddress(handle, name.as_ptr().cast()) }.ok_or_else(|| {
        error(
            &format!("GetProcAddress({})", name.to_string_lossy()),
            unsafe { GetLastError() },
        )
    })
}

pub(crate) fn read_acl(handle: HKEY, cancel: &crate::CancellationToken) -> RegResult<AclSummary> {
    let information =
        OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
    let mut size = 0;
    let status = unsafe { RegGetKeySecurity(handle, information, null_mut(), &mut size) };
    if status != ERROR_INSUFFICIENT_BUFFER {
        check("RegGetKeySecurity(size)", status)?;
    }
    let mut descriptor = vec![0_u64; (size as usize).div_ceil(8)];
    loop {
        cancel.check()?;
        let status = unsafe {
            RegGetKeySecurity(
                handle,
                information,
                descriptor.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if status == ERROR_INSUFFICIENT_BUFFER {
            descriptor.resize((size as usize).div_ceil(8), 0);
            continue;
        }
        check("RegGetKeySecurity", status)?;
        break;
    }
    let bytes =
        unsafe { std::slice::from_raw_parts(descriptor.as_ptr().cast::<u8>(), size as usize) };
    descriptor_acl(bytes)
}

pub(crate) fn descriptor_acl(descriptor: &[u8]) -> RegResult<AclSummary> {
    crate::security::validate_descriptor(descriptor)?;
    // Windows requires an aligned, self-relative security descriptor.
    let mut aligned = vec![0_u64; descriptor.len().div_ceil(8)];
    unsafe {
        std::ptr::copy_nonoverlapping(
            descriptor.as_ptr(),
            aligned.as_mut_ptr().cast::<u8>(),
            descriptor.len(),
        );
    }
    if descriptor.len() < 20
        || unsafe {
            windows_sys::Win32::Security::IsValidSecurityDescriptor(
                aligned.as_ptr().cast_mut().cast(),
            )
        } == 0
    {
        return Err(RegError::Unsupported("invalid security descriptor".into()));
    }
    let information =
        OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
    let mut sddl = null_mut();
    let mut length = 0;
    check_bool(
        "ConvertSecurityDescriptorToStringSecurityDescriptorW",
        unsafe {
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                aligned.as_mut_ptr().cast(),
                1,
                information,
                &mut sddl,
                &mut length,
            )
        },
    )?;
    let allocation = LocalAllocation(sddl.cast());
    let units = unsafe { std::slice::from_raw_parts(allocation.0.cast::<u16>(), length as usize) };
    // The returned allocation size can exceed the NUL-terminated SDDL length.
    let sddl_units = units
        .split(|unit| *unit == 0)
        .next()
        .expect("split has a first segment");
    let sddl = String::from_utf16(sddl_units)
        .map_err(|error| RegError::Unsupported(format!("invalid SDDL UTF-16: {error}")))?;
    // A presentation parser does not determine whether the descriptor was read.
    // Preserve the authoritative SDDL for inspection and lossless capture.
    let summary =
        summarize_sddl(&sddl).unwrap_or_else(|_| vec!["无法生成权限摘要，请检查原始 SDDL".into()]);
    Ok(AclSummary { summary, sddl })
}
