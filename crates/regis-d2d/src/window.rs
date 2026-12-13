use crate::{
    D2dError, D2dResources, DrawCtx, Point, RenderSurface, Result, Size,
    anim::{AnimClock, AnimFrame, FrameRequest, FrameScheduler},
    d2d::{RenderMode, callback_panic, wide},
    error::merge_results,
    theme::{SystemTheme, ThemeMode, ThemePalette},
};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::{
            BeginPaint, EndPaint, GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTONEAREST,
            MONITORINFO, MonitorFromWindow, PAINTSTRUCT, ScreenToClient,
        },
        System::{
            DataExchange::{AddClipboardFormatListener, RemoveClipboardFormatListener},
            LibraryLoader::GetModuleHandleW,
            RemoteDesktop::*,
            Threading::*,
        },
        UI::{
            Controls::WM_MOUSELEAVE, HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*,
        },
    },
    core::{Error, PCWSTR},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub windows: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum InputEvent {
    MouseMove {
        position: Point,
        modifiers: Modifiers,
    },
    MouseDown {
        position: Point,
        button: MouseButton,
        modifiers: Modifiers,
    },
    MouseUp {
        position: Point,
        button: MouseButton,
        modifiers: Modifiers,
    },
    DoubleClick {
        position: Point,
        button: MouseButton,
        modifiers: Modifiers,
    },
    MouseWheel {
        position: Point,
        delta: f32,
        horizontal: bool,
        modifiers: Modifiers,
    },
    KeyDown {
        key: u32,
        repeat: bool,
        modifiers: Modifiers,
    },
    Char(char),
    Resize {
        size: Size,
        dpi: f32,
    },
    MouseLeave,
    CancelPointer,
    Maximized(bool),
    Close,
    Tick,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorKind {
    #[default]
    Arrow,
    Hand,
    Text,
    ResizeHorizontal,
    ResizeVertical,
    Crosshair,
    Wait,
}

impl CursorKind {
    fn index(self) -> usize {
        self as usize
    }
}

pub trait WindowHandler {
    /// True requests repaint; for Close it also vetoes closing.
    fn on_event(&mut self, event: InputEvent) -> bool;
    fn paint(&mut self, ctx: &mut DrawCtx<'_>, size: Size);
    fn cursor(&self) -> CursorKind {
        CursorKind::Arrow
    }
    /// True while a pointer drag (splitter, scrollbar, etc.) is active and needs immediate repaints.
    fn is_dragging(&self) -> bool {
        false
    }
    fn connected(&mut self, _wake: WindowWake) {}
    fn on_frame(&mut self, _frame: AnimFrame) -> bool {
        false
    }
    /// Merge requests from live controllers; idle handlers must return IDLE.
    fn frame_request(&self, _frame: AnimFrame) -> FrameRequest {
        FrameRequest::IDLE
    }
    fn preferred_theme(&self) -> ThemeMode {
        ThemeMode::Light
    }
    fn theme_changed(&mut self, _mode: ThemeMode, _palette: ThemePalette) {}
    fn render_mode_changed(&mut self, _mode: RenderMode) {}
    fn accessibility_elements(&self) -> Vec<crate::accessibility::Element> {
        Vec::new()
    }
    fn titlebar_interactive_rects(&self) -> Vec<crate::Rect> {
        Vec::new()
    }
}

pub fn animations_enabled() -> Result<bool> {
    let mut enabled = windows::core::BOOL(0);
    unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&mut enabled as *mut windows::core::BOOL).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )?;
        Ok(enabled.as_bool() && GetSystemMetrics(SM_REMOTESESSION) == 0)
    }
}

const WM_BACKGROUND: u32 = WM_APP + 1;

struct WakeState {
    hwnd: Option<isize>,
    posted: bool,
}

#[derive(Clone)]
pub struct WindowWake(Arc<Mutex<WakeState>>);

impl WindowWake {
    fn new(hwnd: HWND) -> Self {
        Self(Arc::new(Mutex::new(WakeState {
            hwnd: Some(hwnd.0 as isize),
            posted: false,
        })))
    }

    pub fn wake(&self) -> Result<()> {
        let mut state = self.0.lock().expect("window wake lock");
        if let Some(hwnd) = state.hwnd
            && !state.posted
        {
            unsafe {
                PostMessageW(
                    Some(HWND(hwnd as *mut _)),
                    WM_BACKGROUND,
                    WPARAM(0),
                    LPARAM(0),
                )?;
            }
            state.posted = true;
        }
        Ok(())
    }

    fn received(&self) {
        self.0.lock().expect("window wake lock").posted = false;
    }

    fn disconnect(&self) {
        self.0.lock().expect("window wake lock").hwnd = None;
    }
}

struct WakeConnection(WindowWake);

impl Drop for WakeConnection {
    fn drop(&mut self) {
        self.0.disconnect();
    }
}

struct FrameTimer {
    handle: OwnedHandle,
    deadline: Option<Duration>,
}

impl FrameTimer {
    fn new() -> Result<Self> {
        let create =
            |flags| unsafe { CreateWaitableTimerExW(None, None, flags, TIMER_ALL_ACCESS.0) };
        let handle = match create(CREATE_WAITABLE_TIMER_HIGH_RESOLUTION) {
            Err(error) if error.code() == Error::from(ERROR_INVALID_PARAMETER).code() => create(0)?,
            result => result?,
        };
        Ok(Self {
            handle: unsafe { OwnedHandle::from_raw_handle(handle.0) },
            deadline: None,
        })
    }

    fn handle(&self) -> HANDLE {
        HANDLE(self.handle.as_raw_handle())
    }

    fn schedule(&mut self, now: Duration, deadline: Option<Duration>) -> Result<()> {
        if self.deadline == deadline {
            return Ok(());
        }
        unsafe {
            match deadline {
                Some(at) => {
                    let ticks = at.saturating_sub(now).as_nanos().div_ceil(100).max(1) as i64;
                    SetWaitableTimer(self.handle(), &-ticks, 0, None, None, false)?;
                }
                None => CancelWaitableTimer(self.handle())?,
            }
        }
        self.deadline = deadline;
        Ok(())
    }

    fn fired(&mut self) {
        self.deadline = None;
    }
}

enum Message {
    Input(InputEvent),
    Resize(bool),
    Paint,
    Settings,
    Rebuild,
    Session(bool),
    Destroyed,
}

struct Bridge {
    messages: RefCell<VecDeque<Message>>,
    error: RefCell<Option<D2dError>>,
    cursor: Cell<HCURSOR>,
    high_surrogate: Cell<Option<u16>>,
    subscribed: Cell<bool>,
    releasing_capture: Cell<bool>,
    titlebar_rects: RefCell<Vec<crate::Rect>>,
    accessibility: crate::accessibility::Accessibility,
}

impl Bridge {
    fn subscribe(&self, hwnd: HWND) -> Result<()> {
        unsafe {
            AddClipboardFormatListener(hwnd)?;
            if let Err(error) = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) {
                return merge_results(
                    Err(error.into()),
                    RemoveClipboardFormatListener(hwnd).map_err(D2dError::from),
                );
            }
        }
        self.subscribed.set(true);
        Ok(())
    }

    fn unsubscribe(&self, hwnd: HWND) -> Result<()> {
        if !self.subscribed.replace(false) {
            return Ok(());
        }
        unsafe {
            merge_results(
                WTSUnRegisterSessionNotification(hwnd).map_err(D2dError::from),
                RemoveClipboardFormatListener(hwnd).map_err(D2dError::from),
            )
        }
    }

    fn push(&self, event: Message) {
        let mut messages = self.messages.borrow_mut();
        let replace = matches!(
            (messages.back(), &event),
            (Some(Message::Paint), Message::Paint)
                | (Some(Message::Resize(_)), Message::Resize(_))
                | (Some(Message::Settings), Message::Settings)
                | (Some(Message::Rebuild), Message::Rebuild)
                | (
                    Some(Message::Input(InputEvent::Tick)),
                    Message::Input(InputEvent::Tick)
                )
                | (
                    Some(Message::Input(InputEvent::MouseMove { .. })),
                    Message::Input(InputEvent::MouseMove { .. })
                )
        );
        if replace {
            *messages.back_mut().expect("coalesced message") = event;
        } else {
            messages.push_back(event);
        }
    }

    fn fail(&self, error: D2dError) {
        let mut slot = self.error.borrow_mut();
        *slot = Some(match slot.take() {
            Some(primary) => D2dError::Cleanup {
                primary: Box::new(primary),
                cleanup: Box::new(error),
            },
            None => error,
        });
    }

    fn character(&self, unit: u16) {
        for character in decode_utf16_unit(&self.high_surrogate, unit) {
            self.push(Message::Input(InputEvent::Char(character)));
        }
    }
}

fn decode_utf16_unit(pending: &Cell<Option<u16>>, unit: u16) -> Vec<char> {
    let mut characters = Vec::with_capacity(2);
    if let Some(high) = pending.take() {
        if (0xdc00..=0xdfff).contains(&unit) {
            let codepoint = 0x10000 + ((high as u32 - 0xd800) << 10) + unit as u32 - 0xdc00;
            characters.push(char::from_u32(codepoint).expect("valid UTF-16 surrogate pair"));
            return characters;
        }
        characters.push(char::REPLACEMENT_CHARACTER);
    }
    if (0xd800..=0xdbff).contains(&unit) {
        pending.set(Some(unit));
    } else {
        characters.push(char::from_u32(unit as u32).unwrap_or(char::REPLACEMENT_CHARACTER));
    }
    characters
}

fn modifiers() -> Modifiers {
    let pressed = |key: VIRTUAL_KEY| unsafe { GetKeyState(key.0 as i32) < 0 };
    Modifiers {
        shift: pressed(VK_SHIFT),
        control: pressed(VK_CONTROL),
        alt: pressed(VK_MENU),
        windows: pressed(VK_LWIN) || pressed(VK_RWIN),
    }
}

fn mouse_position(hwnd: HWND, lparam: LPARAM) -> Point {
    let scale = unsafe { GetDpiForWindow(hwnd) } as f32 / 96.0;
    Point::new(
        lparam.0 as i16 as f32 / scale,
        (lparam.0 >> 16) as i16 as f32 / scale,
    )
}

fn set_user_data(hwnd: HWND, data: isize) -> Result<()> {
    unsafe {
        SetLastError(ERROR_SUCCESS);
        if SetWindowLongPtrW(hwnd, GWLP_USERDATA, data) == 0 && GetLastError() != ERROR_SUCCESS {
            return Err(Error::from_win32().into());
        }
    }
    Ok(())
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCCREATE {
        let create = unsafe { &*(lparam.0 as *const CREATESTRUCTW) };
        let bridge = unsafe { &*(create.lpCreateParams as *const Bridge) };
        return match set_user_data(hwnd, create.lpCreateParams as isize) {
            Ok(()) => LRESULT(1),
            Err(error) => {
                bridge.fail(error);
                LRESULT(0)
            }
        };
    }
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const Bridge;
    // Non-client messages can arrive before WM_NCCREATE or after WM_NCDESTROY.
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    }
    let bridge = unsafe { &*ptr };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        handle_message(bridge, hwnd, message, wparam, lparam)
    }))
    .unwrap_or_else(|payload| Err(callback_panic(payload)));
    match result {
        Ok(result) => result,
        Err(error) => {
            bridge.fail(error);
            LRESULT(0)
        }
    }
}

pub fn chrome_hit_test(point: Point, size: Size, maximized: bool) -> u32 {
    chrome_hit_test_with_interactive(
        point,
        size,
        maximized,
        point.y < crate::chrome::CAPTION_HEIGHT && point.x >= 88.0 && point.y >= 8.0,
    )
}

pub fn chrome_hit_test_with_interactive(
    point: Point,
    size: Size,
    maximized: bool,
    titlebar_interactive: bool,
) -> u32 {
    if crate::chrome::CaptionButton::at(point, size).is_some() {
        return HTCLIENT;
    }
    if !maximized {
        let left = point.x < 5.0;
        let right = point.x >= size.width - 5.0;
        let top = point.y < 5.0;
        let bottom = point.y >= size.height - 5.0;
        match (left, right, top, bottom) {
            (true, _, true, _) => return HTTOPLEFT,
            (_, true, true, _) => return HTTOPRIGHT,
            (true, _, _, true) => return HTBOTTOMLEFT,
            (_, true, _, true) => return HTBOTTOMRIGHT,
            (true, _, _, _) => return HTLEFT,
            (_, true, _, _) => return HTRIGHT,
            (_, _, true, _) => return HTTOP,
            (_, _, _, true) => return HTBOTTOM,
            _ => {}
        }
    }
    if point.y < crate::chrome::CAPTION_HEIGHT && !titlebar_interactive {
        return HTCAPTION;
    }
    HTCLIENT
}

fn inset_maximized_client(rect: &mut RECT, x: i32, y: i32) {
    rect.left += x;
    rect.right -= x;
    rect.top += y;
    rect.bottom -= y;
}

/// The tracking size is in physical pixels, not DIPs. Constrain each axis
/// independently and tolerate negative monitor origins.
fn minimum_tracking_size(dpi: u32, work: Option<RECT>) -> POINT {
    let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
    let mut size = POINT {
        x: (960.0 * scale).ceil() as i32,
        y: (600.0 * scale).ceil() as i32,
    };
    if let Some(work) = work {
        size.x = size.x.min(work.right.saturating_sub(work.left).max(1));
        size.y = size.y.min(work.bottom.saturating_sub(work.top).max(1));
    }
    size
}

fn handle_message(
    bridge: &Bridge,
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> Result<LRESULT> {
    match message {
        WM_GETOBJECT if lparam.0 as i32 == windows::Win32::UI::Accessibility::UiaRootObjectId => {
            bridge.push(Message::Paint);
            return Ok(bridge.accessibility.respond(hwnd, wparam, lparam));
        }
        WM_SETFOCUS => {
            bridge.push(Message::Paint);
            return Ok(unsafe { DefWindowProcW(hwnd, message, wparam, lparam) });
        }
        WM_NCCALCSIZE => {
            let rect = if wparam.0 != 0 {
                &mut unsafe { &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS) }.rgrc[0]
            } else {
                unsafe { &mut *(lparam.0 as *mut RECT) }
            };
            if unsafe { IsZoomed(hwnd) }.as_bool() {
                let dpi = unsafe { GetDpiForWindow(hwnd) };
                let x = unsafe {
                    GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi)
                        + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
                };
                let y = unsafe {
                    GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi)
                        + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
                };
                inset_maximized_client(rect, x, y);
            }
            return Ok(LRESULT(0));
        }
        WM_NCHITTEST => {
            let mut point = POINT {
                x: lparam.0 as i16 as i32,
                y: (lparam.0 >> 16) as i16 as i32,
            };
            unsafe {
                ScreenToClient(hwnd, &mut point).ok()?;
            }
            let mut bounds = RECT::default();
            unsafe {
                GetClientRect(hwnd, &mut bounds)?;
            }
            let (position, size) = crate::chrome::physical_to_dip(
                Point::new(point.x as f32, point.y as f32),
                Size::new(
                    (bounds.right - bounds.left) as f32,
                    (bounds.bottom - bounds.top) as f32,
                ),
                unsafe { GetDpiForWindow(hwnd) } as f32,
            );
            let maximized = unsafe { IsZoomed(hwnd) }.as_bool();
            let titlebar_interactive = position.y < crate::chrome::CAPTION_HEIGHT
                && bridge
                    .titlebar_rects
                    .borrow()
                    .iter()
                    .any(|rect| rect.contains(position));
            let code = chrome_hit_test_with_interactive(
                position,
                size,
                maximized,
                titlebar_interactive,
            );
            return Ok(LRESULT(code as isize));
        }
        WM_GETMINMAXINFO => {
            let info = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
            let dpi = unsafe { GetDpiForWindow(hwnd) };
            let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
            let mut mi = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let work = unsafe { GetMonitorInfoW(monitor, &mut mi) }.as_bool().then_some(mi.rcWork);
            info.ptMinTrackSize = minimum_tracking_size(dpi, work);
            return Ok(LRESULT(0));
        }
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            unsafe {
                if BeginPaint(hwnd, &mut paint).0.is_null() {
                    return Err(Error::from_win32().into());
                }
                EndPaint(hwnd, &paint).ok()?;
            }
            bridge.push(Message::Paint);
        }
        WM_ERASEBKGND => return Ok(LRESULT(1)),
        WM_SIZE => {
            bridge.push(Message::Input(InputEvent::Maximized(
                unsafe { IsZoomed(hwnd) }.as_bool(),
            )));
            bridge.push(Message::Resize(wparam.0 as u32 == SIZE_MINIMIZED));
        }
        WM_DPICHANGED => {
            let rect = unsafe { &*(lparam.0 as *const RECT) };
            unsafe {
                SetWindowPos(
                    hwnd,
                    None,
                    rect.left,
                    rect.top,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )?;
            }
            bridge.push(Message::Resize(unsafe { IsIconic(hwnd) }.as_bool()));
        }
        WM_MOUSEMOVE => {
            let mut tracking = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                ..Default::default()
            };
            unsafe {
                TrackMouseEvent(&mut tracking)?;
            }
            bridge.push(Message::Input(InputEvent::MouseMove {
                position: mouse_position(hwnd, lparam),
                modifiers: modifiers(),
            }));
        }
        WM_MOUSELEAVE => bridge.push(Message::Input(InputEvent::MouseLeave)),
        WM_CANCELMODE => {
            if unsafe { GetCapture() } == hwnd {
                bridge.releasing_capture.set(true);
                let _ = unsafe { ReleaseCapture() };
                bridge.releasing_capture.set(false);
            }
            bridge.push(Message::Input(InputEvent::CancelPointer));
        }
        WM_CAPTURECHANGED if lparam.0 != hwnd.0 as isize && !bridge.releasing_capture.get() => {
            bridge.push(Message::Input(InputEvent::CancelPointer));
        }
        WM_LBUTTONDOWN | WM_MBUTTONDOWN | WM_RBUTTONDOWN | WM_LBUTTONUP | WM_MBUTTONUP
        | WM_RBUTTONUP | WM_LBUTTONDBLCLK | WM_MBUTTONDBLCLK | WM_RBUTTONDBLCLK => {
            let button = match message {
                WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK => MouseButton::Left,
                WM_MBUTTONDOWN | WM_MBUTTONUP | WM_MBUTTONDBLCLK => MouseButton::Middle,
                _ => MouseButton::Right,
            };
            let position = mouse_position(hwnd, lparam);
            let modifiers = modifiers();
            let event = match message {
                WM_LBUTTONUP | WM_MBUTTONUP | WM_RBUTTONUP => {
                    if wparam.0 & 0x13 == 0 && unsafe { GetCapture() } == hwnd {
                        bridge.releasing_capture.set(true);
                        let released = unsafe { ReleaseCapture() };
                        bridge.releasing_capture.set(false);
                        released?;
                    }
                    InputEvent::MouseUp {
                        position,
                        button,
                        modifiers,
                    }
                }
                WM_LBUTTONDBLCLK | WM_MBUTTONDBLCLK | WM_RBUTTONDBLCLK => {
                    unsafe {
                        SetCapture(hwnd);
                    }
                    InputEvent::DoubleClick {
                        position,
                        button,
                        modifiers,
                    }
                }
                _ => {
                    unsafe {
                        SetCapture(hwnd);
                    }
                    InputEvent::MouseDown {
                        position,
                        button,
                        modifiers,
                    }
                }
            };
            bridge.push(Message::Input(event));
        }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            let mut point = POINT {
                x: lparam.0 as i16 as i32,
                y: (lparam.0 >> 16) as i16 as i32,
            };
            unsafe {
                ScreenToClient(hwnd, &mut point).ok()?;
            }
            let scale = unsafe { GetDpiForWindow(hwnd) } as f32 / 96.0;
            bridge.push(Message::Input(InputEvent::MouseWheel {
                position: Point::new(point.x as f32 / scale, point.y as f32 / scale),
                delta: (wparam.0 >> 16) as i16 as f32 / WHEEL_DELTA as f32,
                horizontal: message == WM_MOUSEHWHEEL,
                modifiers: modifiers(),
            }));
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            bridge.push(Message::Input(InputEvent::KeyDown {
                key: wparam.0 as u32,
                repeat: lparam.0 & (1 << 30) != 0,
                modifiers: modifiers(),
            }));
            if message == WM_SYSKEYDOWN {
                return Ok(unsafe { DefWindowProcW(hwnd, message, wparam, lparam) });
            }
        }
        WM_CHAR => bridge.character(wparam.0 as u16),
        WM_UNICHAR => {
            if wparam.0 as u32 == UNICODE_NOCHAR {
                return Ok(LRESULT(1));
            }
            bridge.push(Message::Input(InputEvent::Char(
                char::from_u32(wparam.0 as u32).unwrap_or(char::REPLACEMENT_CHARACTER),
            )));
        }
        WM_KILLFOCUS => {
            bridge.push(Message::Paint);
            bridge.push(Message::Input(InputEvent::CancelPointer));
            if bridge.high_surrogate.take().is_some() {
                bridge.push(Message::Input(InputEvent::Char(
                    char::REPLACEMENT_CHARACTER,
                )));
            }
        }
        WM_BACKGROUND | WM_CLIPBOARDUPDATE => bridge.push(Message::Input(InputEvent::Tick)),
        WM_ACTIVATEAPP if wparam.0 != 0 => bridge.push(Message::Input(InputEvent::Tick)),
        WM_SETTINGCHANGE | WM_SYSCOLORCHANGE | WM_THEMECHANGED => bridge.push(Message::Settings),
        WM_DISPLAYCHANGE => bridge.push(Message::Rebuild),
        WM_WTSSESSION_CHANGE => {
            match wparam.0 as u32 {
                WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT | WTS_SESSION_LOCK => {
                    bridge.push(Message::Session(false));
                }
                WTS_CONSOLE_CONNECT | WTS_REMOTE_CONNECT | WTS_SESSION_UNLOCK => {
                    bridge.push(Message::Session(true));
                }
                _ => {}
            }
            bridge.push(Message::Settings);
            bridge.push(Message::Rebuild);
        }
        WM_SETCURSOR
            if lparam.0 as u16 as u32 == HTCLIENT || unsafe { GetCapture() } == hwnd =>
        {
            unsafe {
                SetCursor(Some(bridge.cursor.get()));
            }
            return Ok(LRESULT(1));
        }
        WM_CLOSE => bridge.push(Message::Input(InputEvent::Close)),
        WM_DESTROY => {
            bridge.push(Message::Destroyed);
            bridge.unsubscribe(hwnd)?;
        }
        WM_NCDESTROY => {
            bridge.accessibility.disconnect();
            set_user_data(hwnd, 0)?;
            return Ok(unsafe { DefWindowProcW(hwnd, message, wparam, lparam) });
        }
        _ => return Ok(unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }),
    }
    Ok(LRESULT(0))
}

pub fn enable_per_monitor_dpi() -> Result<()> {
    unsafe {
        let set = |context| SetProcessDpiAwarenessContext(context);
        let result = match set(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) {
            Err(error) if error.code() == Error::from(ERROR_INVALID_PARAMETER).code() => {
                set(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE)
            }
            result => result,
        };
        match result {
            Ok(()) => Ok(()),
            Err(error)
                if error.code() == Error::from(ERROR_ACCESS_DENIED).code()
                    && GetAwarenessFromDpiAwarenessContext(GetThreadDpiAwarenessContext())
                        == DPI_AWARENESS_PER_MONITOR_AWARE =>
            {
                Ok(())
            }
            Err(source) => Err(D2dError::Initialization {
                stage: "per-monitor DPI awareness",
                source,
            }),
        }
    }
}

static NEXT_WINDOW: AtomicU64 = AtomicU64::new(1);

const APP_ICON_RESOURCE_ID: usize = 1;

fn load_app_icon(
    instance: HINSTANCE,
    cx_metric: SYSTEM_METRICS_INDEX,
    cy_metric: SYSTEM_METRICS_INDEX,
) -> HICON {
    unsafe {
        let cx = GetSystemMetrics(cx_metric);
        let cy = GetSystemMetrics(cy_metric);
        LoadImageW(
            Some(instance),
            PCWSTR(APP_ICON_RESOURCE_ID as *const u16),
            IMAGE_ICON,
            cx,
            cy,
            LR_DEFAULTCOLOR | LR_SHARED,
        )
        .map(|handle| HICON(handle.0))
        .unwrap_or_default()
    }
}

/// Creates a native window with a client area measured in DIPs.
/// Fallible paint operations should be grouped in DrawCtx::try_draw.
pub fn run_window(
    title: &str,
    width: f32,
    height: f32,
    mut handler: impl WindowHandler,
) -> Result<()> {
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return Err(D2dError::InvalidSurfaceSize);
    }
    enable_per_monitor_dpi()?;
    let title = wide(title)?;
    let class_name = wide(&format!(
        "RegisD2d.{}",
        NEXT_WINDOW.fetch_add(1, Ordering::Relaxed)
    ))?;
    let instance: HINSTANCE = unsafe { GetModuleHandleW(None)? }.into();
    let cursors = [
        IDC_ARROW, IDC_HAND, IDC_IBEAM, IDC_SIZEWE, IDC_SIZENS, IDC_CROSS, IDC_WAIT,
    ]
    .into_iter()
    .map(|id| unsafe { LoadCursorW(None, id) })
    .collect::<windows::core::Result<Vec<_>>>()?;
    let bridge = Box::new(Bridge {
        messages: RefCell::new(VecDeque::new()),
        error: RefCell::new(None),
        cursor: Cell::new(cursors[0]),
        high_surrogate: Cell::new(None),
        subscribed: Cell::new(false),
        releasing_capture: Cell::new(false),
        titlebar_rects: RefCell::new(Vec::new()),
        accessibility: crate::accessibility::Accessibility::default(),
    });
    let icon_big = load_app_icon(instance, SM_CXICON, SM_CYICON);
    let icon_small = load_app_icon(instance, SM_CXSMICON, SM_CYSMICON);
    let class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: CS_DBLCLKS,
        lpfnWndProc: Some(window_proc),
        hInstance: instance,
        hIcon: icon_big,
        hIconSm: icon_small,
        hCursor: cursors[0],
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    if unsafe { RegisterClassExW(&class) } == 0 {
        return Err(D2dError::Initialization {
            stage: "window class",
            source: Error::from_win32(),
        });
    }

    let result = (|| -> Result<()> {
        let dpi = unsafe { GetDpiForSystem() };
        let scale = dpi as f32 / 96.0;
        let outer_w = (width * scale).round() as i32;
        let outer_h = (height * scale).round() as i32;
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                PCWSTR(class_name.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_OVERLAPPEDWINDOW,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                outer_w,
                outer_h,
                None,
                None,
                Some(instance),
                Some((&*bridge as *const Bridge).cast()),
            )?
        };
        let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetMonitorInfoW(monitor, &mut mi) }.as_bool() {
            let mut rect = RECT::default();
            if unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok() {
                let work = mi.rcWork;
                let w = (rect.right - rect.left).min(work.right - work.left);
                let h = (rect.bottom - rect.top).min(work.bottom - work.top);
                let x = rect.left.clamp(work.left, (work.right - w).max(work.left));
                let y = rect.top.clamp(work.top, (work.bottom - h).max(work.top));
                if x != rect.left || y != rect.top || w != rect.right - rect.left || h != rect.bottom - rect.top {
                    unsafe {
                        SetWindowPos(
                            hwnd,
                            None,
                            x,
                            y,
                            w,
                            h,
                            SWP_NOZORDER | SWP_NOACTIVATE,
                        )?;
                    }
                }
            }
        }
        if !icon_big.is_invalid() {
            unsafe {
                SendMessageW(
                    hwnd,
                    WM_SETICON,
                    Some(WPARAM(ICON_BIG as usize)),
                    Some(LPARAM(icon_big.0 as isize)),
                );
            }
        }
        if !icon_small.is_invalid() {
            unsafe {
                SendMessageW(
                    hwnd,
                    WM_SETICON,
                    Some(WPARAM(ICON_SMALL as usize)),
                    Some(LPARAM(icon_small.0 as isize)),
                );
            }
        }
        let mut destroyed = false;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run_loop(hwnd, &bridge, &cursors, &mut handler, &mut destroyed)
        }))
        .unwrap_or_else(|payload| Err(callback_panic(payload)));
        let result = if destroyed {
            result
        } else {
            merge_results(
                result,
                unsafe { DestroyWindow(hwnd) }.map_err(D2dError::from),
            )
        };
        match bridge.error.borrow_mut().take() {
            Some(error) => merge_results(result, Err(error)),
            None => result,
        }
    })();
    if let Err(error) = crate::diagnostics::flush() {
        eprintln!("Timing trace: {error}");
    }
    merge_results(
        result,
        unsafe { UnregisterClassW(PCWSTR(class_name.as_ptr()), Some(instance)) }
            .map_err(D2dError::from),
    )
}

fn run_loop(
    hwnd: HWND,
    bridge: &Bridge,
    cursors: &[HCURSOR],
    handler: &mut impl WindowHandler,
    destroyed: &mut bool,
) -> Result<()> {
    let resources = D2dResources::new()?;
    let (width, height, dpi) = client_size(hwnd)?;
    let mut surface = unsafe { RenderSurface::for_window(&resources, hwnd, width, height, dpi)? };
    let mut timer = FrameTimer::new()?;
    let wake = WindowWake::new(hwnd);
    let _connection = WakeConnection(wake.clone());
    handler.connected(wake.clone());
    handler.render_mode_changed(surface.mode());
    drop(crate::diagnostics::span(match surface.mode() {
        RenderMode::Hardware => "mode.hardware",
        RenderMode::Warp => "mode.warp",
        RenderMode::Cpu => "mode.cpu",
    }));
    let mut reported_mode = surface.mode();
    let mut clock = AnimClock::new();
    let mut scheduler = FrameScheduler::default();
    let mut enabled = animations_enabled()?;
    let mut frame = AnimFrame {
        elapsed: Duration::ZERO,
        delta: Duration::ZERO,
        animations_enabled: enabled,
    };
    let mut theme = SystemTheme::new(handler.preferred_theme())?;
    handler.theme_changed(theme.current.0, theme.current.1);
    handler.on_event(InputEvent::Resize {
        size: surface.size(),
        dpi,
    });
    bridge.subscribe(hwnd)?;
    let _previously_visible = unsafe { ShowWindow(hwnd, SW_SHOW) };
    let mut minimized = false;
    let mut session_active = true;
    let mut rebuild_pending = false;
    let mut resize_pending = false;
    let mut repaint = true;
    let mut first_frame = true;
    let mut messages = VecDeque::new();
    let mut input_timing = None;
    loop {
        if !dispatch_pending_messages() {
            return Ok(());
        }
        if let Some(error) = bridge.error.borrow_mut().take() {
            return Err(error);
        }
        let mut input_changed = false;
        std::mem::swap(&mut messages, &mut bridge.messages.borrow_mut());
        while let Some(message) = messages.pop_front() {
            match message {
                Message::Input(event) => {
                    if event == InputEvent::Tick {
                        wake.received();
                    }
                    if matches!(
                        event,
                        InputEvent::MouseDown { .. }
                            | InputEvent::MouseUp { .. }
                            | InputEvent::KeyDown { .. }
                    ) && input_timing.is_none()
                    {
                        input_timing = Some(crate::diagnostics::span("input.to_present"));
                    }
                    let closing = event == InputEvent::Close;
                    let moved = matches!(event, InputEvent::MouseMove { .. });
                    let changed = handler.on_event(event);
                    if closing && !changed {
                        return Ok(());
                    }
                    let dragging = handler.is_dragging();
                    repaint |= changed;
                    input_changed |= changed && (!moved || dragging);
                    let next_cursor = cursors[handler.cursor().index()];
                    let cursor_changed = bridge.cursor.replace(next_cursor) != next_cursor;
                    if moved || cursor_changed {
                        unsafe {
                            SetCursor(Some(next_cursor));
                        }
                    }
                }
                Message::Resize(is_minimized) => {
                    if is_minimized && !minimized {
                        surface.trim();
                    }
                    minimized = is_minimized;
                    resize_pending = true;
                    repaint = true;
                }
                Message::Settings => {
                    let next_enabled = animations_enabled()?;
                    repaint |= next_enabled != enabled;
                    enabled = next_enabled;
                    if theme.refresh(handler.preferred_theme())? {
                        handler.theme_changed(theme.current.0, theme.current.1);
                        repaint = true;
                    }
                }
                Message::Rebuild => {
                    enabled = animations_enabled()?;
                    rebuild_pending = true;
                    repaint = true;
                }
                Message::Session(active) => {
                    session_active = active;
                    repaint |= active;
                }
                Message::Paint => repaint = true,
                Message::Destroyed => {
                    *destroyed = true;
                    return Ok(());
                }
            }
        }
        let iconic = unsafe { IsIconic(hwnd) }.as_bool();
        let resize = if resize_pending && !minimized && !iconic {
            Some(client_size(hwnd)?)
        } else {
            None
        };
        let drawable = !minimized && !iconic && session_active;
        if theme.preference_changed(handler.preferred_theme())
            && theme.refresh(handler.preferred_theme())?
        {
            handler.theme_changed(theme.current.0, theme.current.1);
            repaint = true;
        }
        let frame_due = first_frame || input_changed || scheduler.is_due(clock.elapsed());
        if drawable && frame_due {
            if let Some((width, height, dpi)) = resize {
                surface.resize(width, height, dpi)?;
                handler.on_event(InputEvent::Resize {
                    size: surface.size(),
                    dpi,
                });
                resize_pending = false;
            }
            if rebuild_pending {
                surface.rebuild()?;
                rebuild_pending = false;
            }
            frame = clock.tick(enabled);
            scheduler.begin_frame(frame.elapsed);
            repaint |= handler.on_frame(frame);
        }
        if surface.mode() != reported_mode {
            reported_mode = surface.mode();
            handler.render_mode_changed(reported_mode);
            repaint = true;
        }
        if repaint && drawable && frame_due {
            // Queued clicks precede an animation-only frame.
            if !input_changed && queued_interaction() {
                continue;
            }
            first_frame = false;
            let size = surface.size();
            surface.draw(|ctx| {
                handler.paint(ctx, size);
                Ok(())
            })?;
            let next_cursor = cursors[handler.cursor().index()];
            if bridge.cursor.replace(next_cursor) != next_cursor {
                unsafe {
                    SetCursor(Some(next_cursor));
                }
            }
            *bridge.titlebar_rects.borrow_mut() = handler.titlebar_interactive_rects();
            if bridge.accessibility.requested()
                || unsafe { windows::Win32::UI::Accessibility::UiaClientsAreListening() }.as_bool()
            {
                bridge.accessibility.update(hwnd, handler.accessibility_elements());
            }
            repaint = false;
            drop(input_timing.take());
            if surface.mode() != reported_mode {
                reported_mode = surface.mode();
                handler.render_mode_changed(reported_mode);
                repaint = true;
            }
        }
        let request = if drawable {
            let request = handler.frame_request(frame);
            if repaint {
                request.merge(FrameRequest::NEXT_FRAME)
            } else {
                request
            }
        } else {
            FrameRequest::IDLE
        };
        let now = clock.elapsed();
        let deadline = scheduler
            .deadline(now, request)
            .map(|at| at.max(scheduler.next_frame(now)));
        timer.schedule(now, deadline)?;
        if !bridge.messages.borrow().is_empty() || bridge.error.borrow().is_some() {
            continue;
        }
        let handles = [timer.handle()];
        let result = unsafe {
            MsgWaitForMultipleObjectsEx(Some(&handles), INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
        };
        if result == WAIT_FAILED {
            return Err(Error::from_win32().into());
        }
        if result == WAIT_OBJECT_0 {
            timer.fired();
        }
    }
}

fn dispatch_pending_messages() -> bool {
    let mut message = MSG::default();
    for _ in 0..256 {
        if !unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
            break;
        }
        if message.message == WM_QUIT {
            return false;
        }
        unsafe {
            let _translated_character = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    true
}

fn queued_interaction() -> bool {
    let mut message = MSG::default();
    [(WM_KEYFIRST, WM_KEYLAST), (WM_LBUTTONDOWN, WM_MOUSELAST)]
        .into_iter()
        .any(|(first, last)| unsafe {
            PeekMessageW(&mut message, None, first, last, PM_NOREMOVE).as_bool()
        })
}

fn client_size(hwnd: HWND) -> Result<(u32, u32, f32)> {
    let mut rect = RECT::default();
    unsafe {
        GetClientRect(hwnd, &mut rect)?;
    }
    Ok((
        (rect.right - rect.left) as u32,
        (rect.bottom - rect.top) as u32,
        unsafe { GetDpiForWindow(hwnd) } as f32,
    ))
}

pub fn request_repaint(hwnd: HWND) -> Result<()> {
    unsafe {
        InvalidateRect(Some(hwnd), None, false).ok()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_minimize_restore_never_layouts_the_iconic_window_size() -> Result<()> {
        struct Handler(std::sync::mpsc::Sender<isize>);
        impl WindowHandler for Handler {
            fn connected(&mut self, wake: WindowWake) {
                let hwnd = wake.0.lock().unwrap().hwnd.unwrap();
                self.0.send(hwnd).unwrap();
            }
            fn on_event(&mut self, event: InputEvent) -> bool {
                if let InputEvent::Resize { size, .. } = event {
                    assert!(size.width >= 960.0 && size.height >= 600.0, "{size:?}");
                }
                event != InputEvent::Close
            }
            fn paint(&mut self, ctx: &mut DrawCtx<'_>, size: Size) {
                assert!(size.width >= 960.0 && size.height >= 600.0, "{size:?}");
                ctx.clear(ThemePalette::LIGHT.base);
            }
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || -> Result<()> {
            let hwnd = HWND(receiver.recv_timeout(Duration::from_secs(10)).unwrap() as *mut _);
            for _ in 0..8 {
                std::thread::sleep(Duration::from_millis(50));
                let _previous = unsafe { ShowWindow(hwnd, SW_MINIMIZE) };
                std::thread::sleep(Duration::from_millis(50));
                let _previous = unsafe { ShowWindow(hwnd, SW_RESTORE) };
            }
            unsafe {
                PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0))?;
            }
            Ok(())
        });
        let result = run_window("Regis restore regression", 960.0, 600.0, Handler(sender));
        worker.join().unwrap()?;
        result
    }

    #[test]
    fn maximized_client_removes_only_the_invisible_resize_frame() {
        for (dpi, border) in [(96.0, 8), (144.0, 12), (192.0, 16)] {
            let width = (1920.0 * dpi / 96.0) as i32;
            let height = (1040.0 * dpi / 96.0) as i32;
            let mut rect = RECT {
                left: -border,
                top: -border,
                right: width + border,
                bottom: height + border,
            };
            inset_maximized_client(&mut rect, border, border);
            assert_eq!(
                (rect.left, rect.top, rect.right, rect.bottom),
                (0, 0, width, height)
            );
            let (point, size) = crate::chrome::physical_to_dip(
                Point::new((width - 1) as f32, 0.0),
                Size::new(width as f32, height as f32),
                dpi,
            );
            assert_eq!(chrome_hit_test(point, size, true), HTCLIENT);
            assert_eq!(
                crate::chrome::CaptionButton::at(point, size),
                Some(crate::chrome::CaptionButton::Close)
            );
        }
    }

    #[test]
    fn minimum_tracking_size_stays_inside_each_work_area_at_high_dpi() {
        let small = RECT { left: -1366, right: 0, top: 20, bottom: 748 };
        let wide = RECT { left: 10, right: 2210, top: 0, bottom: 1020 };
        for (dpi, work, expected) in [
            (96, Some(small), (960, 600)),
            (144, Some(small), (1366, 728)),
            (192, Some(small), (1366, 728)),
            (192, Some(wide), (1920, 1020)),
            (144, None, (1440, 900)),
            (0, None, (960, 600)),
        ] {
            let min = minimum_tracking_size(dpi, work);
            assert_eq!((min.x, min.y), expected, "dpi={dpi}");
        }
    }

    #[test]
    fn minimum_tracking_size_uses_960_by_600_dip() -> Result<()> {
        let bridge = Bridge {
            messages: RefCell::new(VecDeque::new()),
            error: RefCell::new(None),
            cursor: Cell::new(HCURSOR::default()),
            high_surrogate: Cell::new(None),
            subscribed: Cell::new(false),
            releasing_capture: Cell::new(false),
            titlebar_rects: RefCell::new(Vec::new()),
            accessibility: crate::accessibility::Accessibility::default(),
        };
        let hwnd = unsafe { GetDesktopWindow() };
        let scale = unsafe { GetDpiForWindow(hwnd) } as f32 / 96.0;
        assert!(scale > 0.0);
        let mut info = MINMAXINFO::default();
        handle_message(
            &bridge,
            hwnd,
            WM_GETMINMAXINFO,
            WPARAM(0),
            LPARAM((&mut info as *mut MINMAXINFO) as isize),
        )?;
        let mut monitor_info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        let (mut x, mut y) = ((960.0 * scale).ceil() as i32, (600.0 * scale).ceil() as i32);
        if unsafe { GetMonitorInfoW(monitor, &mut monitor_info) }.as_bool() {
            let work = monitor_info.rcWork;
            x = x.min((work.right - work.left).max(1));
            y = y.min((work.bottom - work.top).max(1));
        }
        assert_eq!((info.ptMinTrackSize.x, info.ptMinTrackSize.y), (x, y));
        Ok(())
    }

    #[test]
    fn queued_clicks_preempt_animation_without_consuming_the_event() -> Result<()> {
        let mut message = MSG::default();
        unsafe {
            let _queued = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
            PostThreadMessageW(GetCurrentThreadId(), WM_MOUSEMOVE, WPARAM(0), LPARAM(0))?;
        }
        assert!(!queued_interaction());
        unsafe {
            PostThreadMessageW(GetCurrentThreadId(), WM_LBUTTONUP, WPARAM(0), LPARAM(0))?;
        }
        assert!(queued_interaction());
        assert!(queued_interaction());
        assert!(dispatch_pending_messages());
        assert!(!queued_interaction());
        Ok(())
    }

    #[test]
    fn frame_timer_is_one_shot_and_cancels_at_rest() -> Result<()> {
        let mut timer = FrameTimer::new()?;
        timer.schedule(Duration::ZERO, None)?;
        assert_eq!(
            unsafe { WaitForSingleObject(timer.handle(), 0) },
            WAIT_TIMEOUT
        );
        timer.schedule(Duration::ZERO, Some(Duration::from_millis(100)))?;
        timer.schedule(Duration::ZERO, None)?;
        assert_eq!(
            unsafe { WaitForSingleObject(timer.handle(), 150) },
            WAIT_TIMEOUT
        );
        timer.schedule(Duration::ZERO, Some(Duration::from_millis(1)))?;
        assert_eq!(
            unsafe { WaitForSingleObject(timer.handle(), 1000) },
            WAIT_OBJECT_0
        );
        timer.fired();
        assert_eq!(timer.deadline, None);
        assert_eq!(
            unsafe { WaitForSingleObject(timer.handle(), 30) },
            WAIT_TIMEOUT
        );
        Ok(())
    }

    #[test]
    fn background_wake_posts_immediately_and_detaches_before_destroy() -> Result<()> {
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                windows::core::w!("STATIC"),
                None,
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                None,
                None,
            )?
        };
        let wake = WindowWake::new(hwnd);
        let sender = wake.clone();
        std::thread::spawn(move || {
            for _ in 0..100 {
                sender.wake().unwrap();
            }
        })
        .join()
        .unwrap();
        let mut message = MSG::default();
        assert!(
            unsafe {
                PeekMessageW(
                    &mut message,
                    Some(hwnd),
                    WM_BACKGROUND,
                    WM_BACKGROUND,
                    PM_REMOVE,
                )
            }
            .as_bool()
        );
        assert_eq!(message.message, WM_BACKGROUND);
        assert!(
            !unsafe {
                PeekMessageW(
                    &mut message,
                    Some(hwnd),
                    WM_BACKGROUND,
                    WM_BACKGROUND,
                    PM_REMOVE,
                )
            }
            .as_bool()
        );
        wake.received();
        wake.wake()?;
        assert!(
            unsafe {
                PeekMessageW(
                    &mut message,
                    Some(hwnd),
                    WM_BACKGROUND,
                    WM_BACKGROUND,
                    PM_REMOVE,
                )
            }
            .as_bool()
        );
        wake.disconnect();
        unsafe {
            DestroyWindow(hwnd)?;
        }
        wake.wake()?;
        Ok(())
    }

    #[test]
    fn messages_coalesce_without_crossing_input_boundaries() {
        let bridge = Bridge {
            messages: RefCell::new(VecDeque::new()),
            error: RefCell::new(None),
            cursor: Cell::new(HCURSOR::default()),
            high_surrogate: Cell::new(None),
            subscribed: Cell::new(false),
            releasing_capture: Cell::new(false),
            titlebar_rects: RefCell::new(Vec::new()),
            accessibility: crate::accessibility::Accessibility::default(),
        };
        bridge.push(Message::Resize(true));
        bridge.push(Message::Resize(false));
        bridge.push(Message::Paint);
        bridge.push(Message::Paint);
        for x in 0..100 {
            bridge.push(Message::Input(InputEvent::MouseMove {
                position: Point::new(x as f32, 0.0),
                modifiers: Modifiers::default(),
            }));
        }
        bridge.push(Message::Input(InputEvent::MouseDown {
            position: Point::new(99.0, 0.0),
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
        }));
        bridge.push(Message::Input(InputEvent::MouseMove {
            position: Point::new(110.0, 0.0),
            modifiers: Modifiers::default(),
        }));
        let messages = bridge.messages.borrow();
        assert_eq!(messages.len(), 5);
        assert!(matches!(messages[0], Message::Resize(false)));
        assert!(matches!(messages[1], Message::Paint));
        assert!(
            matches!(messages[2], Message::Input(InputEvent::MouseMove { position, .. }) if position.x == 99.0)
        );
        assert!(matches!(
            messages[3],
            Message::Input(InputEvent::MouseDown { .. })
        ));
        assert!(
            matches!(messages[4], Message::Input(InputEvent::MouseMove { position, .. }) if position.x == 110.0)
        );
    }

    #[test]
    fn display_and_session_changes_request_event_driven_recovery() -> Result<()> {
        let bridge = Bridge {
            messages: RefCell::new(VecDeque::new()),
            error: RefCell::new(None),
            cursor: Cell::new(HCURSOR::default()),
            high_surrogate: Cell::new(None),
            subscribed: Cell::new(false),
            releasing_capture: Cell::new(false),
            titlebar_rects: RefCell::new(Vec::new()),
            accessibility: crate::accessibility::Accessibility::default(),
        };
        handle_message(
            &bridge,
            HWND::default(),
            WM_DISPLAYCHANGE,
            WPARAM(0),
            LPARAM(0),
        )?;
        assert!(matches!(
            bridge.messages.borrow_mut().pop_front(),
            Some(Message::Rebuild)
        ));
        for (event, active) in [
            (WTS_SESSION_LOCK, false),
            (WTS_REMOTE_DISCONNECT, false),
            (WTS_CONSOLE_CONNECT, true),
            (WTS_REMOTE_CONNECT, true),
            (WTS_SESSION_UNLOCK, true),
        ] {
            handle_message(
                &bridge,
                HWND::default(),
                WM_WTSSESSION_CHANGE,
                WPARAM(event as usize),
                LPARAM(0),
            )?;
            let mut messages = bridge.messages.borrow_mut();
            assert!(
                matches!(messages.pop_front(), Some(Message::Session(value)) if value == active)
            );
            assert!(matches!(messages.pop_front(), Some(Message::Settings)));
            assert!(matches!(messages.pop_front(), Some(Message::Rebuild)));
            assert!(messages.is_empty());
        }
        Ok(())
    }

    #[test]
    fn utf16_combines_surrogates_without_losing_following_text() {
        let pending = Cell::new(None);
        assert!(decode_utf16_unit(&pending, 0xd83d).is_empty());
        assert_eq!(decode_utf16_unit(&pending, 0xde80), vec!['🚀']);
        assert_eq!(decode_utf16_unit(&pending, '注' as u16), vec!['注']);
        assert!(decode_utf16_unit(&pending, 0xd83d).is_empty());
        assert_eq!(
            decode_utf16_unit(&pending, 65),
            vec![char::REPLACEMENT_CHARACTER, 'A']
        );
    }
}
