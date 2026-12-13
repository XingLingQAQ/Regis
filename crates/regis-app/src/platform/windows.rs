use crate::{AppError, AppResult};
use regis_core::{CanonicalRoot, RegView};
use std::{
    ffi::{OsStr, OsString},
    os::windows::ffi::{OsStrExt, OsStringExt},
    ptr,
};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::{Authorization::ConvertStringSidToSidW, LookupAccountSidW},
    UI::{
        Shell::{SHELLEXECUTEINFOW, ShellExecuteExW},
        WindowsAndMessaging::SW_SHOWNORMAL,
    },
};
#[path = "notify.rs"]
mod notify;
pub use notify::DirectoryWake;
#[path = "activation.rs"]
mod activation;
pub use activation::Activation;

pub fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}
pub fn current_sid() -> AppResult<String> {
    match regis_backend::Win32Backend::current_user_root(RegView::Bits64)?.root {
        CanonicalRoot::Hku(sid) => Ok(sid),
        root => Err(AppError::Operation(format!(
            "Expected a current-user SID, got {root:?}"
        ))),
    }
}
pub fn resolve_sid(text: &str) -> AppResult<String> {
    let mut sid = ptr::null_mut();
    if unsafe { ConvertStringSidToSidW(wide(OsStr::new(text)).as_ptr(), &mut sid) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let result = (|| {
        let mut name_len = 0;
        let mut domain_len = 0;
        let mut use_type = 0;
        unsafe {
            LookupAccountSidW(
                ptr::null(),
                sid,
                ptr::null_mut(),
                &mut name_len,
                ptr::null_mut(),
                &mut domain_len,
                &mut use_type,
            )
        };
        if unsafe { windows_sys::Win32::Foundation::GetLastError() } != 122 {
            return Err(std::io::Error::last_os_error().into());
        }
        let mut name = vec![0; name_len as usize];
        let mut domain = vec![0; domain_len as usize];
        if unsafe {
            LookupAccountSidW(
                ptr::null(),
                sid,
                name.as_mut_ptr(),
                &mut name_len,
                domain.as_mut_ptr(),
                &mut domain_len,
                &mut use_type,
            )
        } == 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(format!(
            "{}\\{}",
            String::from_utf16(&domain[..domain_len as usize])
                .map_err(|e| AppError::Operation(e.to_string()))?,
            String::from_utf16(&name[..name_len as usize])
                .map_err(|e| AppError::Operation(e.to_string()))?
        ))
    })();
    if !unsafe { LocalFree(sid) }.is_null() {
        let cleanup = std::io::Error::last_os_error();
        return Err(match result {
            Ok(_) => cleanup.into(),
            Err(error) => AppError::Operation(format!("{error}; LocalFree: {cleanup}")),
        });
    }
    result
}
pub fn quote(argument: &OsStr) -> OsString {
    let mut out = vec![34];
    let mut slashes = 0;
    for c in argument.encode_wide() {
        if c == 92 {
            slashes += 1;
            continue;
        }
        out.extend(std::iter::repeat_n(
            92,
            if c == 34 { slashes * 2 + 1 } else { slashes },
        ));
        out.push(c);
        slashes = 0;
    }
    out.extend(std::iter::repeat_n(92, slashes * 2));
    out.push(34);
    OsString::from_wide(&out)
}
pub fn elevate(
    tabs: &[(String, RegView)],
    active_tab: usize,
    selected: Option<&str>,
    sid: &str,
    read_only: bool,
    directory: &std::path::Path,
) -> AppResult<()> {
    let executable = std::env::current_exe()?;
    let mut args = vec![OsString::from("--original-sid"), OsString::from(sid)];
    args.extend([
        OsString::from("--data-directory"),
        directory.as_os_str().to_owned(),
        OsString::from("--wait-pid"),
        std::process::id().to_string().into(),
    ]);
    if read_only {
        args.push("--read-only".into());
    }
    for (tab, view) in tabs {
        args.push("--tab".into());
        args.push(tab.into());
        args.push("--tab-view".into());
        args.push(if *view == RegView::Bits32 { "32" } else { "64" }.into());
    }
    args.push("--active-tab".into());
    args.push(active_tab.to_string().into());
    if let Some(name) = selected {
        args.push("--selected-name".into());
        args.push(name.into());
    }
    let mut parameters = OsString::new();
    for arg in args {
        parameters.push(quote(&arg));
        parameters.push(" ");
    }
    let verb = wide(OsStr::new("runas"));
    let file = wide(executable.as_os_str());
    let parameters = wide(&parameters);
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = parameters.as_ptr();
    info.nShow = SW_SHOWNORMAL;
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}
