use std::{
    ptr::null,
    sync::{
        Arc,
        mpsc::{self, Sender},
    },
    thread::{self, JoinHandle},
};

use regis_core::{CanonicalPath, RegError, RegResult};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchChange {
    KeyDeleted,
    SubtreeInvalidated,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchEvent {
    pub path: CanonicalPath,
    pub timestamp_filetime: u64,
    pub change: WatchChange,
}
use windows_sys::Win32::{
    Foundation::{WAIT_FAILED, WAIT_OBJECT_0},
    System::{
        Registry::{
            KEY_NOTIFY, REG_NOTIFY_CHANGE_ATTRIBUTES, REG_NOTIFY_CHANGE_LAST_SET,
            REG_NOTIFY_CHANGE_NAME, REG_NOTIFY_CHANGE_SECURITY, RegNotifyChangeKeyValue,
        },
        Threading::{CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects},
    },
};

use crate::{
    util::now_filetime,
    win32::{KeyHandle, Win32Backend},
    windows::{Handle, check, check_bool, error},
};

pub struct KeyWatcher {
    cancel: Arc<Handle>,
    worker: Option<JoinHandle<RegResult<()>>>,
}

impl KeyWatcher {
    /// Returns only after notification is armed. Events invalidate the subtree, not individual values.
    pub fn start(path: CanonicalPath, sender: Sender<WatchEvent>) -> RegResult<Self> {
        let key = Win32Backend::new().open(&path, KEY_NOTIFY)?;
        let cancel = Arc::new(event(true)?);
        let worker_cancel = Arc::clone(&cancel);
        let (ready_tx, ready_rx) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("regis-key-watcher".into())
            .spawn(move || watch(key, path, sender, &worker_cancel, ready_tx))?;
        let mut watcher = Self {
            cancel,
            worker: Some(worker),
        };
        if ready_rx.recv().is_err() {
            watcher.join()?;
            return Err(RegError::Backend {
                operation: "KeyWatcher::start".into(),
                code: 0,
                message: "worker exited before arming notifications".into(),
            });
        }
        Ok(watcher)
    }

    pub fn request_stop(&self) -> RegResult<()> {
        check_bool("SetEvent(cancel)", unsafe { SetEvent(self.cancel.0) })
    }

    /// Joins the worker and surfaces notification, channel, and wait errors.
    pub fn stop(mut self) -> RegResult<()> {
        self.request_stop()?;
        self.join()
    }

    pub fn check(&mut self) -> RegResult<()> {
        if self.worker.as_ref().is_some_and(JoinHandle::is_finished) {
            self.join()?;
        }
        Ok(())
    }

    fn join(&mut self) -> RegResult<()> {
        if let Some(worker) = self.worker.take() {
            worker.join().map_err(|_| RegError::Backend {
                operation: "KeyWatcher::join".into(),
                code: 0,
                message: "watcher worker panicked".into(),
            })??;
        }
        Ok(())
    }
}

impl Drop for KeyWatcher {
    fn drop(&mut self) {
        if self.worker.is_some()
            && let Err(error) = self.request_stop().and_then(|()| self.join())
        {
            eprintln!("Regis watcher shutdown failed: {error}");
        }
    }
}

fn event(manual_reset: bool) -> RegResult<Handle> {
    let handle = unsafe { CreateEventW(null(), i32::from(manual_reset), 0, null()) };
    if handle.is_null() {
        return Err(error("CreateEventW", unsafe {
            windows_sys::Win32::Foundation::GetLastError()
        }));
    }
    Ok(Handle(handle))
}

fn arm(key: &KeyHandle, changed: &Handle) -> RegResult<()> {
    check("RegNotifyChangeKeyValue", unsafe {
        RegNotifyChangeKeyValue(
            key.0,
            1,
            REG_NOTIFY_CHANGE_NAME
                | REG_NOTIFY_CHANGE_LAST_SET
                | REG_NOTIFY_CHANGE_ATTRIBUTES
                | REG_NOTIFY_CHANGE_SECURITY,
            changed.0,
            1,
        )
    })
}

fn watch(
    key: KeyHandle,
    path: CanonicalPath,
    sender: Sender<WatchEvent>,
    cancel: &Handle,
    ready: Sender<()>,
) -> RegResult<()> {
    let changed = event(false)?;
    arm(&key, &changed)?;
    ready.send(()).map_err(|_| RegError::Backend {
        operation: "KeyWatcher::start".into(),
        code: 0,
        message: "watcher startup receiver disconnected".into(),
    })?;
    let handles = [cancel.0, changed.0];
    loop {
        let status =
            unsafe { WaitForMultipleObjects(handles.len() as u32, handles.as_ptr(), 0, INFINITE) };
        if status == WAIT_OBJECT_0 {
            return Ok(());
        }
        if status == WAIT_OBJECT_0 + 1 {
            let rearmed = arm(&key, &changed);
            let change = if matches!(&rearmed, Err(RegError::NotFound(_))) {
                WatchChange::KeyDeleted
            } else {
                WatchChange::SubtreeInvalidated
            };
            sender
                .send(WatchEvent {
                    path: path.clone(),
                    timestamp_filetime: now_filetime(),
                    change,
                })
                .map_err(|_| RegError::Backend {
                    operation: "KeyWatcher::send".into(),
                    code: 0,
                    message: "watch event receiver disconnected".into(),
                })?;
            if matches!(rearmed, Err(RegError::NotFound(_))) {
                // The final deletion is an event, not a failed shutdown.
                return Ok(());
            }
            rearmed?;
        } else if status == WAIT_FAILED {
            return Err(error("WaitForMultipleObjects", unsafe {
                windows_sys::Win32::Foundation::GetLastError()
            }));
        } else {
            return Err(RegError::Backend {
                operation: "WaitForMultipleObjects".into(),
                code: i64::from(status),
                message: "unexpected wait result".into(),
            });
        }
    }
}
