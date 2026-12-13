use crate::{AppResult, wake::Wake};
use std::{
    cell::RefCell,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::{
        Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent},
        WindowsAndMessaging::{
            EVENT_SYSTEM_FOREGROUND, GetForegroundWindow, GetWindowThreadProcessId,
            WINEVENT_OUTOFCONTEXT,
        },
    },
};

thread_local! {
    static SUBSCRIBER: RefCell<Option<(Arc<AtomicBool>, Wake)>> = const { RefCell::new(None) };
}
unsafe extern "system" fn foreground(
    _: HWINEVENTHOOK,
    _: u32,
    window: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(window, &mut process) };
    if process == std::process::id() {
        SUBSCRIBER.with_borrow(|subscription| {
            if let Some((activated, wake)) = subscription {
                activated.store(true, Ordering::Release);
                if let Err(error) = wake.wake() {
                    eprintln!("Activation wake: {error}");
                }
            }
        });
    }
}
pub struct Activation {
    hook: HWINEVENTHOOK,
    activated: Arc<AtomicBool>,
}
impl Activation {
    pub fn subscribe(wake: Wake) -> AppResult<Self> {
        let activated = Arc::new(AtomicBool::new(false));
        let hook = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                std::ptr::null_mut(),
                Some(foreground),
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            )
        };
        if hook.is_null() {
            return Err(std::io::Error::last_os_error().into());
        }
        SUBSCRIBER.with_borrow_mut(|subscription| *subscription = Some((activated.clone(), wake)));
        unsafe {
            foreground(
                hook,
                EVENT_SYSTEM_FOREGROUND,
                GetForegroundWindow(),
                0,
                0,
                0,
                0,
            )
        };
        Ok(Self { hook, activated })
    }
    pub fn take(&self) -> bool {
        self.activated.swap(false, Ordering::AcqRel)
    }
}
impl Drop for Activation {
    fn drop(&mut self) {
        if unsafe { UnhookWinEvent(self.hook) } == 0 {
            eprintln!(
                "Activation unsubscribe: {}",
                std::io::Error::last_os_error()
            );
        }
        SUBSCRIBER.with_borrow_mut(|subscription| *subscription = None);
    }
}
