use super::wide;
use crate::{AppError, AppResult, wake::Wake};
use std::{
    ffi::OsStr,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::Path,
    ptr,
    sync::Arc,
    thread::JoinHandle,
};
use windows_sys::Win32::{
    Foundation::{ERROR_IO_PENDING, INVALID_HANDLE_VALUE, WAIT_OBJECT_0},
    Storage::FileSystem::{
        CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY,
        FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, OPEN_EXISTING, ReadDirectoryChangesW,
    },
    System::{
        IO::{GetOverlappedResult, OVERLAPPED},
        Threading::{CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects},
    },
};

fn event() -> AppResult<OwnedHandle> {
    let handle = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
    if handle.is_null() {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}
pub struct DirectoryWake {
    stop: Arc<OwnedHandle>,
    worker: Option<JoinHandle<AppResult<()>>>,
}
impl DirectoryWake {
    pub fn start(path: &Path, wake: Wake) -> AppResult<Self> {
        let raw = unsafe {
            CreateFileW(
                wide(OsStr::new(path)).as_ptr(),
                FILE_LIST_DIRECTORY,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                ptr::null_mut(),
            )
        };
        if raw == INVALID_HANDLE_VALUE {
            return Err(std::io::Error::last_os_error().into());
        }
        let directory = unsafe { OwnedHandle::from_raw_handle(raw) };
        let stop = Arc::new(event()?);
        let stopping = stop.clone();
        let (armed, ready_rx) = std::sync::mpsc::sync_channel(1);
        let worker = std::thread::Builder::new()
            .name("regis-audit-wake".into())
            .spawn(move || {
                let result = (|| {
                    let ready = event()?;
                    let mut buffer = [0u32; 1024];
                    let mut armed = Some(armed);
                    loop {
                        let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
                        overlapped.hEvent = ready.as_raw_handle();
                        let started = unsafe {
                            ReadDirectoryChangesW(
                                directory.as_raw_handle(),
                                buffer.as_mut_ptr().cast(),
                                std::mem::size_of_val(&buffer) as u32,
                                0,
                                FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_SIZE,
                                ptr::null_mut(),
                                &mut overlapped,
                                None,
                            )
                        };
                        if started == 0
                            && unsafe { windows_sys::Win32::Foundation::GetLastError() }
                                != ERROR_IO_PENDING
                        {
                            return Err(std::io::Error::last_os_error().into());
                        }
                        let cancel = || crate::platform::io::cancel(&directory, &overlapped);
                        if let Some(armed) = armed.take()
                            && let Err(error) = armed.send(())
                        {
                            return Err(AppError::Operation(match cancel() {
                                Ok(()) => error.to_string(),
                                Err(cleanup) => format!("{error}; cancellation: {cleanup}"),
                            }));
                        }
                        let handles = [stopping.as_raw_handle(), ready.as_raw_handle()];
                        let signaled =
                            unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
                        let mut transferred = 0;
                        if signaled == WAIT_OBJECT_0 {
                            return cancel().map_err(AppError::from);
                        }
                        if signaled != WAIT_OBJECT_0 + 1 {
                            let error = std::io::Error::last_os_error();
                            return Err(match cancel() {
                                Ok(()) => error.into(),
                                Err(cleanup) => {
                                    AppError::Operation(format!("{error}; cancellation: {cleanup}"))
                                }
                            });
                        }
                        if unsafe {
                            GetOverlappedResult(
                                directory.as_raw_handle(),
                                &overlapped,
                                &mut transferred,
                                0,
                            )
                        } == 0
                        {
                            return Err(std::io::Error::last_os_error().into());
                        }
                        wake.wake()?;
                    }
                })();
                wake.wake()?;
                result
            })?;
        if ready_rx.recv().is_err() {
            worker
                .join()
                .map_err(|_| AppError::Operation("Audit notification worker panicked".into()))??;
            return Err(AppError::Operation(
                "Audit notification worker stopped before subscribing".into(),
            ));
        }
        Ok(Self {
            stop,
            worker: Some(worker),
        })
    }
    pub fn is_finished(&self) -> bool {
        self.worker.as_ref().is_none_or(JoinHandle::is_finished)
    }
    pub fn stop(&mut self) -> AppResult<()> {
        if unsafe { SetEvent(self.stop.as_raw_handle()) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        if let Some(worker) = self.worker.take() {
            worker
                .join()
                .map_err(|_| AppError::Operation("Audit notification worker panicked".into()))??;
        }
        Ok(())
    }
}
impl Drop for DirectoryWake {
    fn drop(&mut self) {
        if let Err(e) = self.stop() {
            eprintln!("Audit watcher: {e}");
        }
    }
}
