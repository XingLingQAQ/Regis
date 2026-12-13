use crate::windows::{Handle, LocalAllocation, check_bool, error};
use regis_core::{RegError, RegResult};
use std::{mem::size_of, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{ERROR_INSUFFICIENT_BUFFER, GetLastError},
    Security::{
        Authorization::ConvertSidToStringSidW, GetTokenInformation, TOKEN_QUERY, TOKEN_USER,
        TokenUser,
    },
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};
pub(super) fn current_sid() -> RegResult<String> {
    let mut token = null_mut();
    check_bool("OpenProcessToken", unsafe {
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)
    })?;
    let token = Handle(token);
    let mut length = 0;
    let success = unsafe { GetTokenInformation(token.0, TokenUser, null_mut(), 0, &mut length) };
    if success == 0 && unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER {
        return Err(error("GetTokenInformation", unsafe { GetLastError() }));
    }
    let mut buffer = vec![0_usize; (length as usize).div_ceil(size_of::<usize>())];
    check_bool("GetTokenInformation", unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            length,
            &mut length,
        )
    })?;
    let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
    let mut text = null_mut();
    check_bool("ConvertSidToStringSidW", unsafe {
        ConvertSidToStringSidW(user.User.Sid, &mut text)
    })?;
    let _text = LocalAllocation(text.cast());
    let mut len = 0;
    while unsafe { *text.add(len) } != 0 {
        len += 1;
    }
    String::from_utf16(unsafe { std::slice::from_raw_parts(text, len) })
        .map_err(|e| RegError::Unsupported(e.to_string()))
}
