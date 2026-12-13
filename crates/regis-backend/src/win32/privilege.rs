use crate::windows::{Handle, check_bool, error, wide};
use regis_core::{RegResult, model::PrivilegeLevel};
use std::{mem::size_of, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{
        ERROR_NO_TOKEN, ERROR_NOT_ALL_ASSIGNED, ERROR_SUCCESS, GetLastError, HANDLE, SetLastError,
    },
    Security::{
        AdjustTokenPrivileges, CheckTokenMembership, CreateWellKnownSid, DuplicateTokenEx,
        LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED, SecurityImpersonation,
        TOKEN_ADJUST_PRIVILEGES, TOKEN_DUPLICATE, TOKEN_IMPERSONATE, TOKEN_PRIVILEGES, TOKEN_QUERY,
        TokenImpersonation, WinBuiltinAdministratorsSid,
    },
    System::Threading::{
        GetCurrentProcess, GetCurrentThread, OpenProcessToken, OpenThreadToken, SetThreadToken,
    },
};

pub fn detect_privilege_level() -> PrivilegeLevel {
    try_detect_privilege_level().expect("cannot query token privileges")
}

pub fn try_detect_privilege_level() -> RegResult<PrivilegeLevel> {
    let mut sid = [0_u64; 9];
    let mut length = size_of::<[u64; 9]>() as u32;
    check_bool("CreateWellKnownSid", unsafe {
        CreateWellKnownSid(
            WinBuiltinAdministratorsSid,
            null_mut(),
            sid.as_mut_ptr().cast(),
            &mut length,
        )
    })?;
    let mut member = 0;
    check_bool("CheckTokenMembership", unsafe {
        CheckTokenMembership(null_mut(), sid.as_ptr().cast_mut().cast(), &mut member)
    })?;
    Ok(if member != 0 {
        PrivilegeLevel::Admin
    } else {
        PrivilegeLevel::Standard
    })
}

pub struct BackupPrivileges {
    previous: Option<Handle>,
    _token: Handle,
}
impl BackupPrivileges {
    pub fn enter_if_admin() -> RegResult<Option<Self>> {
        if try_detect_privilege_level()? == PrivilegeLevel::Admin {
            Self::enter().map(Some)
        } else {
            Ok(None)
        }
    }
    pub fn enter() -> RegResult<Self> {
        let mut old = null_mut();
        let previous = if unsafe {
            OpenThreadToken(
                GetCurrentThread(),
                TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_IMPERSONATE,
                1,
                &mut old,
            )
        } != 0
        {
            Some(Handle(old))
        } else {
            let code = unsafe { GetLastError() };
            if code != ERROR_NO_TOKEN {
                return Err(error("OpenThreadToken", code));
            }
            None
        };
        let process;
        let source = match &previous {
            Some(token) => token.0,
            None => {
                let mut token = null_mut();
                check_bool("OpenProcessToken", unsafe {
                    OpenProcessToken(
                        GetCurrentProcess(),
                        TOKEN_QUERY | TOKEN_DUPLICATE,
                        &mut token,
                    )
                })?;
                process = Handle(token);
                process.0
            }
        };
        let mut token = null_mut();
        check_bool("DuplicateTokenEx", unsafe {
            DuplicateTokenEx(
                source,
                TOKEN_QUERY | TOKEN_ADJUST_PRIVILEGES | TOKEN_IMPERSONATE,
                null_mut(),
                SecurityImpersonation,
                TokenImpersonation,
                &mut token,
            )
        })?;
        let token = Handle(token);
        for name in ["SeBackupPrivilege", "SeRestorePrivilege"] {
            enable(token.0, name)?;
        }
        check_bool("SetThreadToken", unsafe {
            SetThreadToken(null_mut(), token.0)
        })?;
        Ok(Self {
            previous,
            _token: token,
        })
    }
}
impl Drop for BackupPrivileges {
    fn drop(&mut self) {
        let previous = self.previous.as_ref().map_or(null_mut(), |t| t.0);
        if let Err(error) = check_bool("SetThreadToken(restore)", unsafe {
            SetThreadToken(null_mut(), previous)
        }) {
            // Continuing with an unintended security token is not safe.
            eprintln!("{error}");
            std::process::abort();
        }
    }
}
fn enable(token: HANDLE, name: &str) -> RegResult<()> {
    let name = wide(name)?;
    let mut privileges: TOKEN_PRIVILEGES = unsafe { std::mem::zeroed() };
    privileges.PrivilegeCount = 1;
    check_bool("LookupPrivilegeValueW", unsafe {
        LookupPrivilegeValueW(
            null_mut(),
            name.as_ptr(),
            &mut privileges.Privileges[0].Luid,
        )
    })?;
    privileges.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
    unsafe {
        SetLastError(ERROR_SUCCESS);
    }
    check_bool("AdjustTokenPrivileges", unsafe {
        AdjustTokenPrivileges(token, 0, &privileges, 0, null_mut(), null_mut())
    })?;
    let code = unsafe { GetLastError() };
    if code == ERROR_NOT_ALL_ASSIGNED {
        return Err(error("AdjustTokenPrivileges", code));
    }
    Ok(())
}
