use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf, ptr};

use windows_sys::Win32::{
    Foundation::{CloseHandle, GetLastError, GlobalFree, HANDLE, SetLastError},
    System::{
        DataExchange::{
            CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
            IsClipboardFormatAvailable, OpenClipboard, SetClipboardData,
        },
        Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
    },
    UI::{
        Controls::Dialogs::{
            CommDlgExtendedError, GetSaveFileNameW, OFN_EXPLORER, OFN_NOCHANGEDIR,
            OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
        },
        WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
    },
};

use crate::{AppError, AppResult};

const UNICODE_TEXT: u32 = 13;

fn os_error(operation: &str) -> AppError {
    AppError::Operation(format!("{operation}: {}", std::io::Error::last_os_error()))
}

fn clipboard<T>(operation: impl FnOnce() -> AppResult<T>) -> AppResult<T> {
    if unsafe { OpenClipboard(windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow()) }
        == 0
    {
        return Err(os_error("OpenClipboard"));
    }
    let result = operation();
    if unsafe { CloseClipboard() } == 0 {
        let close = os_error("CloseClipboard");
        return Err(match result {
            Ok(_) => close,
            Err(error) => AppError::Operation(format!("{error}; {close}")),
        });
    }
    result
}

fn unlock(memory: *mut core::ffi::c_void) -> AppResult<()> {
    unsafe {
        SetLastError(0);
    }
    if unsafe { GlobalUnlock(memory) } == 0 && unsafe { GetLastError() } != 0 {
        return Err(os_error("GlobalUnlock"));
    }
    Ok(())
}

pub(super) fn paste() -> AppResult<Option<String>> {
    read_clipboard(None)
}

pub(super) fn preview_clipboard() -> AppResult<Option<String>> {
    use windows_sys::Win32::System::{
        DataExchange::GetClipboardOwner,
        Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW},
    };
    let owner = unsafe { GetClipboardOwner() };
    if owner.is_null() {
        return Ok(None);
    }
    let mut id = 0;
    if unsafe { GetWindowThreadProcessId(owner, &mut id) } == 0 {
        return Err(os_error("Get clipboard owner process"));
    }
    if id == std::process::id() {
        return Ok(None);
    }
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id) };
    if process.is_null() {
        return Err(os_error("Open clipboard owner"));
    }
    let mut path = [0u16; 32768];
    let mut length = path.len() as u32;
    let result =
        if unsafe { QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut length) } == 0 {
            Err(os_error("Query clipboard owner"))
        } else {
            Ok(())
        };
    close_handle(process, result)?;
    let path = OsString::from_wide(&path[..length as usize]);
    if PathBuf::from(path)
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("rdpclip.exe"))
    {
        return Ok(None);
    }
    read_clipboard(Some(512))
}

fn close_handle<T>(handle: HANDLE, result: AppResult<T>) -> AppResult<T> {
    if unsafe { CloseHandle(handle) } == 0 {
        let cleanup = os_error("CloseHandle");
        return Err(match result {
            Ok(_) => cleanup,
            Err(error) => AppError::Operation(format!("{error}; {cleanup}")),
        });
    }
    result
}

pub(super) fn wait_for_process(pid: u32) -> AppResult<()> {
    use windows_sys::Win32::{
        Foundation::ERROR_INVALID_PARAMETER,
        System::Threading::{INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
    };
    let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if process.is_null() {
        return if unsafe { GetLastError() } == ERROR_INVALID_PARAMETER {
            Ok(())
        } else {
            Err(os_error("Open original process"))
        };
    }
    let result = if unsafe { WaitForSingleObject(process, INFINITE) } == 0 {
        Ok(())
    } else {
        Err(os_error("Wait for original process"))
    };
    close_handle(process, result)
}

fn read_clipboard(limit: Option<usize>) -> AppResult<Option<String>> {
    if unsafe { IsClipboardFormatAvailable(UNICODE_TEXT) } == 0 {
        return Ok(None);
    }
    clipboard(|| {
        let memory = unsafe { GetClipboardData(UNICODE_TEXT) };
        if memory.is_null() {
            return Err(os_error("GetClipboardData"));
        }
        let available = unsafe { GlobalSize(memory) } / 2;
        let length = limit.map_or(available, |limit| available.min(limit));
        let data = unsafe { GlobalLock(memory) }.cast::<u16>();
        if data.is_null() {
            return Err(os_error("GlobalLock"));
        }
        let units = unsafe { std::slice::from_raw_parts(data, length) };
        let text = clipboard_text(units);
        let released = unlock(memory);
        match (text, released) {
            (Ok(text), Ok(())) => Ok(text),
            (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(error),
            (Err(error), Err(release)) => Err(AppError::Operation(format!("{error}; {release}"))),
        }
    })
}

fn clipboard_text(units: &[u16]) -> AppResult<Option<String>> {
    units
        .iter()
        .position(|&u| u == 0)
        .map(|end| {
            String::from_utf16(&units[..end])
                .map_err(|e| AppError::Operation(format!("Clipboard text: {e}")))
        })
        .transpose()
}

pub(super) fn copy(text: &str) -> AppResult<()> {
    if text.contains('\0') {
        return Err(AppError::Operation(
            "Clipboard text cannot contain NUL".into(),
        ));
    }
    let units: Vec<_> = text.encode_utf16().chain([0]).collect();
    clipboard(|| {
        let memory = unsafe { GlobalAlloc(GMEM_MOVEABLE, units.len() * 2) };
        if memory.is_null() {
            return Err(os_error("GlobalAlloc"));
        }
        let result = (|| {
            let data = unsafe { GlobalLock(memory) }.cast::<u16>();
            if data.is_null() {
                return Err(os_error("GlobalLock"));
            }
            unsafe {
                ptr::copy_nonoverlapping(units.as_ptr(), data, units.len());
            }
            unlock(memory)?;
            if unsafe { EmptyClipboard() } == 0 {
                return Err(os_error("EmptyClipboard"));
            }
            if unsafe { SetClipboardData(UNICODE_TEXT, memory) }.is_null() {
                return Err(os_error("SetClipboardData"));
            }
            Ok(())
        })();
        if let Err(error) = result {
            if !unsafe { GlobalFree(memory) }.is_null() {
                return Err(AppError::Operation(format!(
                    "{error}; {}",
                    os_error("GlobalFree")
                )));
            }
            return Err(error);
        }
        Ok(())
    })
}

pub(super) fn clipboard_sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

pub(super) fn is_foreground_process() -> bool {
    let mut process = 0;
    unsafe {
        GetWindowThreadProcessId(GetForegroundWindow(), &mut process);
    }
    process == std::process::id()
}

pub(super) fn open_path() -> AppResult<Option<PathBuf>> {
    file_dialog("", false)
}
pub(super) fn save_path(suggested: &str) -> AppResult<Option<PathBuf>> {
    file_dialog(suggested, true)
}

pub(super) fn offer_recovery_backup(preview: &str) -> AppResult<bool> {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let text: Vec<u16> = format!("恢复前是否另存原状态、拟恢复状态及当前状态？文件可能包含敏感值，请保存在本机受保护的位置。\n\n{}",
        preview.split("是：完成原操作。").next().unwrap_or(preview)).encode_utf16().chain([0]).collect();
    let title: Vec<u16> = "Regis · 恢复前备份".encode_utf16().chain([0]).collect();
    match unsafe {
        MessageBoxW(
            windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow(),
            text.as_ptr(),
            title.as_ptr(),
            MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING,
        )
    } {
        IDYES => Ok(true),
        IDNO => Ok(false),
        _ => Err(os_error("Recovery backup dialog")),
    }
}

pub(super) fn draft_prompt(text: &str) -> AppResult<Option<bool>> {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
    let title: Vec<u16> = "Regis · 合并草案，未应用"
        .encode_utf16()
        .chain([0])
        .collect();
    // SAFETY: The strings are owned, NUL terminated and live until this modal dialog returns.
    match unsafe {
        MessageBoxW(
            windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow(),
            text.as_ptr(),
            title.as_ptr(),
            MB_YESNOCANCEL | MB_DEFBUTTON3 | MB_ICONQUESTION,
        )
    } {
        IDYES => Ok(Some(true)),
        IDNO => Ok(Some(false)),
        IDCANCEL => Ok(None),
        _ => Err(os_error("Recovery draft dialog")),
    }
}

pub(super) fn recovery_choice(
    preview: &str,
) -> AppResult<Option<regis_core::journal::RecoveryChoice>> {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let text: Vec<u16> = preview.encode_utf16().chain([0]).collect();
    let title: Vec<u16> = "Regis recovery".encode_utf16().chain([0]).collect();
    match unsafe {
        MessageBoxW(
            windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow(),
            text.as_ptr(),
            title.as_ptr(),
            MB_YESNOCANCEL | MB_DEFBUTTON3 | MB_ICONWARNING,
        )
    } {
        IDYES => Ok(Some(regis_core::journal::RecoveryChoice::Complete)),
        IDNO => Ok(Some(regis_core::journal::RecoveryChoice::Rollback)),
        IDCANCEL => Ok(None),
        _ => Err(os_error("Recovery dialog")),
    }
}
pub(super) fn confirm_loss(detail: &str) -> AppResult<bool> {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let text: Vec<u16> = format!(
        "Undo may be incomplete. Continue with these explicitly reported losses?\n\n{detail}"
    )
    .encode_utf16()
    .chain([0])
    .collect();
    let title: Vec<u16> = "Regis — lossy undo confirmation"
        .encode_utf16()
        .chain([0])
        .collect();
    match unsafe {
        MessageBoxW(
            windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow(),
            text.as_ptr(),
            title.as_ptr(),
            MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING,
        )
    } {
        IDYES => Ok(true),
        IDNO => Ok(false),
        _ => Err(os_error("Loss confirmation")),
    }
}
pub(super) fn close_window() -> AppResult<()> {
    if unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(
            windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow(),
            0x0010,
            0,
            0,
        )
    } == 0
    {
        return Err(os_error("Close window"));
    }
    Ok(())
}
pub(super) fn minimize_window() {
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::ShowWindow(
            windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow(),
            6,
        );
    }
}
pub(super) fn maximize_window() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IsZoomed, SW_MAXIMIZE, SW_RESTORE, ShowWindow,
    };
    unsafe {
        let window = windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow();
        ShowWindow(
            window,
            if IsZoomed(window) == 0 {
                SW_MAXIMIZE
            } else {
                SW_RESTORE
            },
        );
    }
}
fn file_dialog(suggested: &str, save: bool) -> AppResult<Option<PathBuf>> {
    let mut file = vec![0u16; 32768];
    let suggested: Vec<_> = suggested.encode_utf16().collect();
    file[..suggested.len()].copy_from_slice(&suggested);
    let filter: Vec<_> = "All files\0*.*\0\0".encode_utf16().collect();
    let mut options = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow() },
        lpstrFilter: filter.as_ptr(),
        lpstrFile: file.as_mut_ptr(),
        nMaxFile: file.len() as u32,
        Flags: OFN_EXPLORER | OFN_NOCHANGEDIR | OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST,
        ..unsafe { std::mem::zeroed() }
    };
    let result = if save {
        unsafe { GetSaveFileNameW(&mut options) }
    } else {
        unsafe { windows_sys::Win32::UI::Controls::Dialogs::GetOpenFileNameW(&mut options) }
    };
    if result == 0 {
        let code = unsafe { CommDlgExtendedError() };
        if code == 0 {
            return Ok(None);
        }
        return Err(AppError::Operation(format!(
            "Save dialog failed (0x{code:08X})"
        )));
    }
    let end = file
        .iter()
        .position(|&u| u == 0)
        .expect("save dialog terminates the filename");
    Ok(Some(PathBuf::from(OsString::from_wide(&file[..end]))))
}

pub(super) fn reveal_in_explorer(path: &str, select: bool) -> AppResult<()> {
    use std::os::windows::process::CommandExt;
    let mut command = std::process::Command::new("explorer.exe");
    if select {
        command.raw_arg(format!("/select,\"{path}\""));
    } else {
        command.raw_arg(format!("\"{path}\""));
    }
    command
        .spawn()
        .map_err(|e| AppError::Operation(format!("启动资源管理器失败：{e}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_preview_requires_a_complete_path_in_the_first_kib() {
        let text = "HKCU\\Software";
        let mut units: Vec<u16> = text.encode_utf16().chain([0]).collect();
        units.resize(1024, 65);
        assert_eq!(clipboard_text(&units[..512]).unwrap(), Some(text.into()));
        let mut long = vec![65; 1024];
        long[512] = 0;
        assert_eq!(clipboard_text(&long[..512]).unwrap(), None);
        long[511] = 0;
        assert_eq!(clipboard_text(&long[..512]).unwrap().unwrap().len(), 511);
    }
}
