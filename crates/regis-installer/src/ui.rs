use crate::{
    cli::CliArgs,
    system::{
        APP_VERSION, InstallOptions, UninstallOptions, arch_label, default_install_dir,
        launch_installed_app, pick_folder_dialog, read_installed_location, run_install,
        run_uninstall,
    },
};
use std::{
    cell::RefCell,
    path::PathBuf,
    sync::{Arc, Mutex},
    thread,
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Dwm::{
                DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
                DwmSetWindowAttribute,
            },
            Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT},
        },
        System::{
            DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard},
            LibraryLoader::GetModuleHandleW,
            Memory::{GlobalLock, GlobalUnlock},
        },
        UI::{
            Controls::WM_MOUSELEAVE,
            HiDpi::{
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow,
                SetProcessDpiAwarenessContext,
            },
            Input::KeyboardAndMouse::{
                GetKeyState, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_BACK, VK_CONTROL,
                VK_ESCAPE, VK_RETURN, VK_V,
            },
            WindowsAndMessaging::*,
        },
    },
    core::{PCWSTR, w},
};
use windows_numerics::{Matrix3x2, Vector2};

const WIN_W: f32 = 560.0;
const WIN_H: f32 = 472.0;
const TITLE_H: f32 = 40.0;
const CAPTION_BTN_W: f32 = 46.0;
const WM_WORKER_UPDATE: u32 = WM_APP + 1;
const ANIM_TIMER_ID: usize = 1;

#[derive(Clone, Copy)]
struct Rgba(f32, f32, f32, f32);

impl Rgba {
    const fn hex(rgb: u32) -> Self {
        Self(
            ((rgb >> 16) & 255) as f32 / 255.0,
            ((rgb >> 8) & 255) as f32 / 255.0,
            (rgb & 255) as f32 / 255.0,
            1.0,
        )
    }
    const fn alpha(self, a: f32) -> Self {
        Self(self.0, self.1, self.2, a)
    }
    const fn d2d(self) -> D2D1_COLOR_F {
        D2D1_COLOR_F {
            r: self.0,
            g: self.1,
            b: self.2,
            a: self.3,
        }
    }
}

// Regis Fluent 2 A-Mica Pure-White Palette
const C_BG: Rgba = Rgba::hex(0xF3F5F9);
const C_CARD: Rgba = Rgba::hex(0xFFFFFF);
const C_BORDER: Rgba = Rgba::hex(0xE5E5E5);
const C_WIN_BORDER: Rgba = Rgba::hex(0xD4DAE3);
const C_TX: Rgba = Rgba::hex(0x1B1B1B);
const C_TX2: Rgba = Rgba::hex(0x5D5D5D);
const C_TX3: Rgba = Rgba::hex(0x6E6E6E);
const C_AC: Rgba = Rgba::hex(0x0067C0);
const C_AC_H: Rgba = Rgba::hex(0x1975C5);
const C_AC_P: Rgba = Rgba::hex(0x005A9E);
const C_ON_AC: Rgba = Rgba::hex(0xFFFFFF);
const C_CTRL: Rgba = Rgba::hex(0xFFFFFF);
const C_CTRL_H: Rgba = Rgba::hex(0xF9F9F9);
const C_CTRL_P: Rgba = Rgba::hex(0xF2F2F2);
const C_CTRL_BORDER: Rgba = Rgba::hex(0xD1D5DB);
const C_SUBTLE_H: Rgba = Rgba::hex(0x000000).alpha(0.05);
const C_SUBTLE_P: Rgba = Rgba::hex(0x000000).alpha(0.09);
const C_PILL_BG: Rgba = Rgba::hex(0xE6EEF7);
const C_PILL_TX: Rgba = Rgba::hex(0x005FB8);
const C_TRACK: Rgba = Rgba::hex(0xE4E8EF);
const C_OK: Rgba = Rgba::hex(0x0F7B0F);
const C_OK_BG: Rgba = Rgba::hex(0xDFF6DD);
const C_BAD: Rgba = Rgba::hex(0xC42B1C);
const C_BAD_BG: Rgba = Rgba::hex(0xFDE7E9);

#[derive(Clone, Copy, PartialEq)]
struct Rect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Rect {
    const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    fn contains(self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }
    fn d2d(self) -> D2D_RECT_F {
        D2D_RECT_F {
            left: self.x,
            top: self.y,
            right: self.x + self.w,
            bottom: self.y + self.h,
        }
    }
    fn rounded(self, r: f32) -> D2D1_ROUNDED_RECT {
        D2D1_ROUNDED_RECT {
            rect: self.d2d(),
            radiusX: r,
            radiusY: r,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ControlId {
    Minimize,
    Close,
    DirInput,
    Browse,
    OptDesktop,
    OptStartMenu,
    OptPath,
    OptLaunch,
    OptRemoveData,
    Cancel,
    Primary,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Install,
    Uninstall,
}

#[derive(Clone, PartialEq, Eq)]
enum Page {
    Configure,
    Progress,
    Complete,
    Error(String),
}

struct WorkerProgress {
    status: String,
    percent: u32,
    finished: Option<Result<(), String>>,
}

struct D2dContext {
    factory: ID2D1Factory,
    target: Option<ID2D1HwndRenderTarget>,
    brand_geo: ID2D1PathGeometry,
    round_stroke: ID2D1StrokeStyle,
    fmt_caption: IDWriteTextFormat,
    fmt_title: IDWriteTextFormat,
    fmt_heading: IDWriteTextFormat,
    fmt_body: IDWriteTextFormat,
    fmt_body_bold: IDWriteTextFormat,
    fmt_small: IDWriteTextFormat,
    fmt_center: IDWriteTextFormat,
    fmt_btn: IDWriteTextFormat,
}

impl D2dContext {
    fn new() -> Result<Self, String> {
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                .map_err(|e| format!("D2D1CreateFactory failed: {e}"))?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
                .map_err(|e| format!("DWriteCreateFactory failed: {e}"))?;

            let brand_geo = factory
                .CreatePathGeometry()
                .map_err(|e| format!("CreatePathGeometry failed: {e}"))?;
            let sink = brand_geo
                .Open()
                .map_err(|e| format!("Open path sink failed: {e}"))?;
            sink.BeginFigure(Vector2::new(8.8, 6.0), D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddLine(Vector2::new(11.4, 6.0));
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            sink.BeginFigure(Vector2::new(6.0, 8.8), D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddLine(Vector2::new(6.0, 12.2));
            sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                point1: Vector2::new(6.0, 14.2),
                point2: Vector2::new(8.0, 14.2),
            });
            sink.AddLine(Vector2::new(11.75, 14.2));
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            sink.Close()
                .map_err(|e| format!("Close sink failed: {e}"))?;

            let stroke_props = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                ..Default::default()
            };
            let round_stroke = factory
                .CreateStrokeStyle(&stroke_props, None)
                .map_err(|e| format!("CreateStrokeStyle failed: {e}"))?;

            let make_fmt = |size: f32,
                            weight: DWRITE_FONT_WEIGHT,
                            align: DWRITE_TEXT_ALIGNMENT,
                            wrap: DWRITE_WORD_WRAPPING|
             -> Result<IDWriteTextFormat, String> {
                let fmt = dwrite
                    .CreateTextFormat(
                        w!("Segoe UI Variable Text"),
                        None,
                        weight,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        size,
                        w!("zh-CN"),
                    )
                    .map_err(|e| format!("CreateTextFormat failed: {e}"))?;
                let _ = fmt.SetTextAlignment(align);
                let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let _ = fmt.SetWordWrapping(wrap);
                Ok(fmt)
            };

            let fmt_caption = make_fmt(
                12.5,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_WORD_WRAPPING_NO_WRAP,
            )?;
            let fmt_title = make_fmt(
                22.0,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_WORD_WRAPPING_NO_WRAP,
            )?;
            let fmt_heading = make_fmt(
                16.0,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_WORD_WRAPPING_WRAP,
            )?;
            let fmt_body = make_fmt(
                13.0,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_WORD_WRAPPING_NO_WRAP,
            )?;
            let fmt_body_bold = make_fmt(
                13.0,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_WORD_WRAPPING_NO_WRAP,
            )?;
            let fmt_small = make_fmt(
                11.5,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_WORD_WRAPPING_WRAP,
            )?;
            let fmt_center = make_fmt(
                13.0,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_WORD_WRAPPING_WRAP,
            )?;
            let fmt_btn = make_fmt(
                13.0,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_WORD_WRAPPING_NO_WRAP,
            )?;

            Ok(Self {
                factory,
                target: None,
                brand_geo,
                round_stroke,
                fmt_caption,
                fmt_title,
                fmt_heading,
                fmt_body,
                fmt_body_bold,
                fmt_small,
                fmt_center,
                fmt_btn,
            })
        }
    }

    fn ensure_target(&mut self, hwnd: HWND, dpi: f32) -> Result<ID2D1HwndRenderTarget, String> {
        if let Some(target) = &self.target {
            return Ok(target.clone());
        }
        unsafe {
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let width = (rc.right - rc.left).max(1) as u32;
            let height = (rc.bottom - rc.top).max(1) as u32;
            let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
                dpiX: dpi,
                dpiY: dpi,
                ..Default::default()
            };
            let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd,
                pixelSize: D2D_SIZE_U { width, height },
                presentOptions: D2D1_PRESENT_OPTIONS_NONE,
            };
            let target = self
                .factory
                .CreateHwndRenderTarget(&rt_props, &hwnd_props)
                .map_err(|e| format!("CreateHwndRenderTarget failed: {e}"))?;
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE);
            self.target = Some(target.clone());
            Ok(target)
        }
    }

    fn resize(&mut self, width: u32, height: u32, dpi: f32) {
        if let Some(target) = &self.target {
            unsafe {
                target.SetDpi(dpi, dpi);
                let _ = target.Resize(&D2D_SIZE_U {
                    width: width.max(1),
                    height: height.max(1),
                });
            }
        }
    }
}

struct WizardState {
    hwnd: HWND,
    dpi: f32,
    mode: Mode,
    page: Page,
    install_dir: String,
    desktop_shortcut: bool,
    start_menu: bool,
    add_to_path: bool,
    launch_after: bool,
    remove_user_data: bool,
    dir_focused: bool,
    hover: Option<ControlId>,
    pressed: Option<ControlId>,
    tracking_mouse: bool,
    status_text: String,
    target_progress: f32,
    display_progress: f32,
    worker: Option<Arc<Mutex<WorkerProgress>>>,
    d2d: D2dContext,
}

impl WizardState {
    fn new(hwnd: HWND, dpi: f32, args: &CliArgs) -> Result<Self, String> {
        let mode = if args.uninstall {
            Mode::Uninstall
        } else {
            Mode::Install
        };
        let install_dir = match mode {
            Mode::Install => args
                .dir
                .clone()
                .unwrap_or_else(default_install_dir)
                .to_string_lossy()
                .into_owned(),
            Mode::Uninstall => args
                .dir
                .clone()
                .or_else(read_installed_location)
                .or_else(|| {
                    std::env::current_exe()
                        .ok()
                        .and_then(|p| p.parent().map(PathBuf::from))
                })
                .unwrap_or_else(default_install_dir)
                .to_string_lossy()
                .into_owned(),
        };

        Ok(Self {
            hwnd,
            dpi,
            mode,
            page: Page::Configure,
            install_dir,
            desktop_shortcut: args.desktop_shortcut,
            start_menu: args.start_menu,
            add_to_path: args.add_to_path,
            launch_after: args.launch_after,
            remove_user_data: args.remove_data,
            dir_focused: false,
            hover: None,
            pressed: None,
            tracking_mouse: false,
            status_text: String::new(),
            target_progress: 0.0,
            display_progress: 0.0,
            worker: None,
            d2d: D2dContext::new()?,
        })
    }

    fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn hit_controls(&self) -> Vec<(ControlId, Rect)> {
        let mut out = vec![
            (
                ControlId::Close,
                Rect::new(WIN_W - CAPTION_BTN_W, 0.0, CAPTION_BTN_W, TITLE_H),
            ),
            (
                ControlId::Minimize,
                Rect::new(WIN_W - CAPTION_BTN_W * 2.0, 0.0, CAPTION_BTN_W, TITLE_H),
            ),
        ];

        match (&self.mode, &self.page) {
            (Mode::Install, Page::Configure) => {
                out.push((ControlId::DirInput, Rect::new(36.0, 184.0, 392.0, 34.0)));
                out.push((ControlId::Browse, Rect::new(436.0, 184.0, 88.0, 34.0)));
                out.push((ControlId::OptDesktop, Rect::new(36.0, 260.0, 488.0, 28.0)));
                out.push((ControlId::OptStartMenu, Rect::new(36.0, 292.0, 488.0, 28.0)));
                out.push((ControlId::OptPath, Rect::new(36.0, 324.0, 488.0, 28.0)));
                out.push((ControlId::OptLaunch, Rect::new(36.0, 356.0, 488.0, 28.0)));
                out.push((ControlId::Cancel, Rect::new(324.0, 414.0, 96.0, 34.0)));
                out.push((ControlId::Primary, Rect::new(432.0, 414.0, 108.0, 34.0)));
            }
            (Mode::Uninstall, Page::Configure) => {
                out.push((
                    ControlId::OptRemoveData,
                    Rect::new(36.0, 272.0, 488.0, 32.0),
                ));
                out.push((ControlId::Cancel, Rect::new(324.0, 414.0, 96.0, 34.0)));
                out.push((ControlId::Primary, Rect::new(432.0, 414.0, 108.0, 34.0)));
            }
            (_, Page::Complete) | (_, Page::Error(_)) => {
                out.push((ControlId::Primary, Rect::new(432.0, 414.0, 108.0, 34.0)));
            }
            (_, Page::Progress) => {}
        }
        out
    }

    fn hit_test(&self, x: f32, y: f32) -> Option<ControlId> {
        self.hit_controls()
            .into_iter()
            .find(|(_, rect)| rect.contains(x, y))
            .map(|(id, _)| id)
    }

    fn start_worker(&mut self) {
        self.page = Page::Progress;
        self.dir_focused = false;
        self.target_progress = 6.0;
        self.display_progress = 0.0;
        self.status_text = match self.mode {
            Mode::Install => "正在准备安装…".to_string(),
            Mode::Uninstall => "正在准备卸载…".to_string(),
        };

        let shared = Arc::new(Mutex::new(WorkerProgress {
            status: self.status_text.clone(),
            percent: 6,
            finished: None,
        }));
        self.worker = Some(shared.clone());

        let hwnd_raw = self.hwnd.0 as isize;
        let mode = self.mode;
        let install_opts = InstallOptions {
            install_dir: PathBuf::from(self.install_dir.trim()),
            desktop_shortcut: self.desktop_shortcut,
            start_menu: self.start_menu,
            add_to_path: self.add_to_path,
        };
        let uninstall_opts = UninstallOptions {
            install_dir: PathBuf::from(self.install_dir.trim()),
            remove_user_data: self.remove_user_data,
        };

        unsafe {
            SetTimer(Some(self.hwnd), ANIM_TIMER_ID, 16, None);
        }

        thread::spawn(move || {
            let notify = |status: &str, pct: u32| {
                if let Ok(mut guard) = shared.lock() {
                    guard.status = status.to_string();
                    guard.percent = pct;
                }
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(hwnd_raw as *mut _)),
                        WM_WORKER_UPDATE,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            };

            let result = match mode {
                Mode::Install => run_install(&install_opts, notify),
                Mode::Uninstall => run_uninstall(&uninstall_opts, notify),
            };

            if let Ok(mut guard) = shared.lock() {
                if result.is_ok() {
                    guard.percent = 100;
                }
                guard.finished = Some(result);
            }
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(hwnd_raw as *mut _)),
                    WM_WORKER_UPDATE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        });

        self.invalidate();
    }

    fn poll_worker(&mut self) {
        let Some(shared) = &self.worker else {
            return;
        };
        let (status, percent, finished) = match shared.lock() {
            Ok(g) => (g.status.clone(), g.percent, g.finished.clone()),
            Err(_) => return,
        };
        self.status_text = status;
        self.target_progress = percent as f32;
        if let Some(res) = finished {
            self.display_progress = 100.0;
            self.worker = None;
            unsafe {
                let _ = KillTimer(Some(self.hwnd), ANIM_TIMER_ID);
            }
            self.page = match res {
                Ok(()) => Page::Complete,
                Err(msg) => Page::Error(msg),
            };
        }
        self.invalidate();
    }

    fn on_timer(&mut self) {
        if self.page == Page::Progress {
            let diff = self.target_progress - self.display_progress;
            if diff.abs() > 0.25 {
                self.display_progress += diff * 0.22;
                self.invalidate();
            }
        }
    }

    fn handle_click(&mut self, id: ControlId) {
        match id {
            ControlId::Minimize => unsafe {
                let _ = ShowWindow(self.hwnd, SW_MINIMIZE);
            },
            ControlId::Close | ControlId::Cancel => {
                if self.page != Page::Progress {
                    unsafe {
                        let _ = DestroyWindow(self.hwnd);
                    }
                }
            }
            ControlId::DirInput => {
                self.dir_focused = true;
                self.invalidate();
            }
            ControlId::Browse => {
                self.dir_focused = false;
                let initial = PathBuf::from(self.install_dir.trim());
                if let Ok(Some(chosen)) = pick_folder_dialog(self.hwnd, &initial) {
                    self.install_dir = chosen.to_string_lossy().into_owned();
                    self.invalidate();
                }
            }
            ControlId::OptDesktop => {
                self.desktop_shortcut = !self.desktop_shortcut;
                self.invalidate();
            }
            ControlId::OptStartMenu => {
                self.start_menu = !self.start_menu;
                self.invalidate();
            }
            ControlId::OptPath => {
                self.add_to_path = !self.add_to_path;
                self.invalidate();
            }
            ControlId::OptLaunch => {
                self.launch_after = !self.launch_after;
                self.invalidate();
            }
            ControlId::OptRemoveData => {
                self.remove_user_data = !self.remove_user_data;
                self.invalidate();
            }
            ControlId::Primary => match &self.page {
                Page::Configure => self.start_worker(),
                Page::Complete => {
                    if self.mode == Mode::Install && self.launch_after {
                        launch_installed_app(&PathBuf::from(self.install_dir.trim()));
                    }
                    unsafe {
                        let _ = DestroyWindow(self.hwnd);
                    }
                }
                Page::Error(_) => unsafe {
                    let _ = DestroyWindow(self.hwnd);
                },
                Page::Progress => {}
            },
        }
    }

    fn paste_clipboard_to_dir(&mut self) {
        unsafe {
            if OpenClipboard(Some(self.hwnd)).is_err() {
                return;
            }
            const CF_UNICODETEXT_U32: u32 = 13;
            if let Ok(handle) = GetClipboardData(CF_UNICODETEXT_U32) {
                let hmem = HGLOBAL(handle.0);
                let ptr = GlobalLock(hmem) as *const u16;
                if !ptr.is_null() {
                    let mut len = 0usize;
                    while *ptr.add(len) != 0 && len < 260 {
                        len += 1;
                    }
                    let slice = std::slice::from_raw_parts(ptr, len);
                    let text = String::from_utf16_lossy(slice);
                    let cleaned = text.trim().replace(['\r', '\n'], "");
                    if !cleaned.is_empty() {
                        self.install_dir = cleaned;
                        self.invalidate();
                    }
                    let _ = GlobalUnlock(hmem);
                }
            }
            let _ = CloseClipboard();
        }
    }

    fn paint(&mut self) {
        let Ok(target) = self.d2d.ensure_target(self.hwnd, self.dpi) else {
            return;
        };

        unsafe {
            target.BeginDraw();
            target.Clear(Some(&C_BG.d2d()));

            if let Ok(brush) = target.CreateSolidColorBrush(&C_TX.d2d(), None) {
                self.draw_content(&target, &brush);
            }

            let hr = target.EndDraw(None, None);
            if let Err(err) = hr
                && err.code() == D2DERR_RECREATE_TARGET
            {
                self.d2d.target = None;
                self.invalidate();
            }
        }
    }

    fn draw_content(&self, target: &ID2D1HwndRenderTarget, brush: &ID2D1SolidColorBrush) {
        // Outer subtle window border
        unsafe {
            brush.SetColor(&C_WIN_BORDER.d2d());
            target.DrawRectangle(
                &Rect::new(0.5, 0.5, WIN_W - 1.0, WIN_H - 1.0).d2d(),
                brush,
                1.0,
                None,
            );
        }

        // Custom frameless title bar
        self.draw_brand_mark(target, brush, Rect::new(14.0, 11.0, 18.0, 18.0));
        let title_str = match self.mode {
            Mode::Install => "Regis 安装程序",
            Mode::Uninstall => "Regis 卸载程序",
        };
        self.draw_text(
            target,
            brush,
            title_str,
            &self.d2d.fmt_caption,
            Rect::new(40.0, 0.0, 260.0, TITLE_H),
            C_TX,
        );

        self.draw_caption_button(
            target,
            brush,
            ControlId::Minimize,
            Rect::new(WIN_W - CAPTION_BTN_W * 2.0, 0.0, CAPTION_BTN_W, TITLE_H),
            false,
        );
        self.draw_caption_button(
            target,
            brush,
            ControlId::Close,
            Rect::new(WIN_W - CAPTION_BTN_W, 0.0, CAPTION_BTN_W, TITLE_H),
            true,
        );

        match (&self.mode, &self.page) {
            (Mode::Install, Page::Configure) => self.draw_install_config(target, brush),
            (Mode::Uninstall, Page::Configure) => self.draw_uninstall_config(target, brush),
            (_, Page::Progress) => self.draw_progress_page(target, brush),
            (_, Page::Complete) => self.draw_complete_page(target, brush),
            (_, Page::Error(msg)) => self.draw_error_page(target, brush, msg),
        }
    }

    fn draw_install_config(&self, target: &ID2D1HwndRenderTarget, brush: &ID2D1SolidColorBrush) {
        // Hero card
        self.draw_card(target, brush, Rect::new(20.0, 50.0, WIN_W - 40.0, 88.0));
        self.draw_brand_mark(target, brush, Rect::new(38.0, 72.0, 44.0, 44.0));
        self.draw_text(
            target,
            brush,
            "Regis",
            &self.d2d.fmt_title,
            Rect::new(96.0, 62.0, 100.0, 32.0),
            C_TX,
        );
        self.draw_pill(
            target,
            brush,
            &format!("v{APP_VERSION}"),
            Rect::new(164.0, 68.0, 58.0, 22.0),
        );
        self.draw_pill(
            target,
            brush,
            arch_label(),
            Rect::new(228.0, 68.0, 58.0, 22.0),
        );
        self.draw_text(
            target,
            brush,
            "轻量、安全、现代化的 Windows 注册表编辑器",
            &self.d2d.fmt_small,
            Rect::new(96.0, 96.0, 410.0, 24.0),
            C_TX2,
        );

        // Install directory card
        self.draw_card(target, brush, Rect::new(20.0, 150.0, WIN_W - 40.0, 82.0));
        self.draw_text(
            target,
            brush,
            "安装位置",
            &self.d2d.fmt_body_bold,
            Rect::new(36.0, 158.0, 200.0, 22.0),
            C_TX,
        );
        let dir_rect = Rect::new(36.0, 184.0, 392.0, 34.0);
        unsafe {
            brush.SetColor(&C_CTRL.d2d());
            target.FillRoundedRectangle(&dir_rect.rounded(5.0), brush);
            let border_color = if self.dir_focused {
                C_AC
            } else if self.hover == Some(ControlId::DirInput) {
                C_TX3
            } else {
                C_CTRL_BORDER
            };
            brush.SetColor(&border_color.d2d());
            target.DrawRoundedRectangle(
                &dir_rect.rounded(5.0),
                brush,
                if self.dir_focused { 1.6 } else { 1.0 },
                None,
            );
        }
        let display_dir = if self.dir_focused {
            format!("{}|", self.install_dir)
        } else {
            self.install_dir.clone()
        };
        self.draw_text(
            target,
            brush,
            &display_dir,
            &self.d2d.fmt_body,
            Rect::new(dir_rect.x + 10.0, dir_rect.y, dir_rect.w - 20.0, dir_rect.h),
            C_TX,
        );
        self.draw_button(
            target,
            brush,
            ControlId::Browse,
            Rect::new(436.0, 184.0, 88.0, 34.0),
            "浏览…",
            false,
        );

        // Options card
        self.draw_card(target, brush, Rect::new(20.0, 244.0, WIN_W - 40.0, 150.0));
        self.draw_checkbox(
            target,
            brush,
            ControlId::OptDesktop,
            Rect::new(36.0, 260.0, 488.0, 28.0),
            "创建桌面快捷方式",
            self.desktop_shortcut,
        );
        self.draw_checkbox(
            target,
            brush,
            ControlId::OptStartMenu,
            Rect::new(36.0, 292.0, 488.0, 28.0),
            "创建开始菜单快捷方式",
            self.start_menu,
        );
        self.draw_checkbox(
            target,
            brush,
            ControlId::OptPath,
            Rect::new(36.0, 324.0, 488.0, 28.0),
            "将安装目录添加到用户 PATH（便于终端直接运行 regis）",
            self.add_to_path,
        );
        self.draw_checkbox(
            target,
            brush,
            ControlId::OptLaunch,
            Rect::new(36.0, 356.0, 488.0, 28.0),
            "安装完成后启动 Regis",
            self.launch_after,
        );

        // Footer buttons
        self.draw_button(
            target,
            brush,
            ControlId::Cancel,
            Rect::new(324.0, 414.0, 96.0, 34.0),
            "取消",
            false,
        );
        self.draw_button(
            target,
            brush,
            ControlId::Primary,
            Rect::new(432.0, 414.0, 108.0, 34.0),
            "立即安装",
            true,
        );
    }

    fn draw_uninstall_config(&self, target: &ID2D1HwndRenderTarget, brush: &ID2D1SolidColorBrush) {
        self.draw_card(target, brush, Rect::new(20.0, 50.0, WIN_W - 40.0, 88.0));
        self.draw_brand_mark(target, brush, Rect::new(38.0, 72.0, 44.0, 44.0));
        self.draw_text(
            target,
            brush,
            "卸载 Regis",
            &self.d2d.fmt_title,
            Rect::new(96.0, 62.0, 160.0, 32.0),
            C_TX,
        );
        self.draw_pill(
            target,
            brush,
            &format!("v{APP_VERSION}"),
            Rect::new(224.0, 68.0, 58.0, 22.0),
        );
        self.draw_pill(
            target,
            brush,
            arch_label(),
            Rect::new(288.0, 68.0, 58.0, 22.0),
        );
        self.draw_text(
            target,
            brush,
            "将移除 Regis 程序文件、快捷方式、用户 PATH 与系统卸载项",
            &self.d2d.fmt_small,
            Rect::new(96.0, 96.0, 420.0, 24.0),
            C_TX2,
        );

        self.draw_card(target, brush, Rect::new(20.0, 150.0, WIN_W - 40.0, 88.0));
        self.draw_text(
            target,
            brush,
            "当前安装目录",
            &self.d2d.fmt_body_bold,
            Rect::new(36.0, 160.0, 200.0, 22.0),
            C_TX,
        );
        self.draw_text(
            target,
            brush,
            &self.install_dir,
            &self.d2d.fmt_body,
            Rect::new(36.0, 188.0, 488.0, 32.0),
            C_TX2,
        );

        self.draw_card(target, brush, Rect::new(20.0, 252.0, WIN_W - 40.0, 72.0));
        self.draw_checkbox(
            target,
            brush,
            ControlId::OptRemoveData,
            Rect::new(36.0, 272.0, 488.0, 32.0),
            "同时清理本地缓存与配置数据（%LOCALAPPDATA%\\Regis）",
            self.remove_user_data,
        );

        self.draw_button(
            target,
            brush,
            ControlId::Cancel,
            Rect::new(324.0, 414.0, 96.0, 34.0),
            "取消",
            false,
        );
        self.draw_button(
            target,
            brush,
            ControlId::Primary,
            Rect::new(432.0, 414.0, 108.0, 34.0),
            "确认卸载",
            true,
        );
    }

    fn draw_progress_page(&self, target: &ID2D1HwndRenderTarget, brush: &ID2D1SolidColorBrush) {
        self.draw_card(target, brush, Rect::new(20.0, 62.0, WIN_W - 40.0, 328.0));
        self.draw_brand_mark(
            target,
            brush,
            Rect::new((WIN_W - 52.0) * 0.5, 104.0, 52.0, 52.0),
        );
        let heading = match self.mode {
            Mode::Install => "正在安装 Regis…",
            Mode::Uninstall => "正在卸载 Regis…",
        };
        self.draw_text(
            target,
            brush,
            heading,
            &self.d2d.fmt_heading,
            Rect::new(40.0, 174.0, WIN_W - 80.0, 30.0),
            C_TX,
        );
        self.draw_text(
            target,
            brush,
            &self.status_text,
            &self.d2d.fmt_center,
            Rect::new(40.0, 208.0, WIN_W - 80.0, 24.0),
            C_TX2,
        );

        // Smooth Fluent progress bar
        let bar = Rect::new(72.0, 254.0, WIN_W - 144.0, 6.0);
        let pct = self.display_progress.clamp(0.0, 100.0);
        unsafe {
            brush.SetColor(&C_TRACK.d2d());
            target.FillRoundedRectangle(&bar.rounded(3.0), brush);
            if pct > 0.0 {
                let fill_w = (bar.w * (pct / 100.0)).max(8.0).min(bar.w);
                brush.SetColor(&C_AC.d2d());
                target.FillRoundedRectangle(
                    &Rect::new(bar.x, bar.y, fill_w, bar.h).rounded(3.0),
                    brush,
                );
            }
        }
        self.draw_text(
            target,
            brush,
            &format!("{}%", pct.round() as u32),
            &self.d2d.fmt_center,
            Rect::new(40.0, 272.0, WIN_W - 80.0, 22.0),
            C_TX3,
        );
    }

    fn draw_complete_page(&self, target: &ID2D1HwndRenderTarget, brush: &ID2D1SolidColorBrush) {
        self.draw_card(target, brush, Rect::new(20.0, 62.0, WIN_W - 40.0, 328.0));

        // Green Fluent checkmark badge
        let cx = WIN_W * 0.5;
        let cy = 136.0;
        unsafe {
            brush.SetColor(&C_OK_BG.d2d());
            target.FillEllipse(
                &D2D1_ELLIPSE {
                    point: Vector2::new(cx, cy),
                    radiusX: 28.0,
                    radiusY: 28.0,
                },
                brush,
            );
            brush.SetColor(&C_OK.d2d());
            target.DrawLine(
                Vector2::new(cx - 11.0, cy + 1.0),
                Vector2::new(cx - 3.0, cy + 9.0),
                brush,
                2.8,
                &self.d2d.round_stroke,
            );
            target.DrawLine(
                Vector2::new(cx - 3.0, cy + 9.0),
                Vector2::new(cx + 12.0, cy - 8.0),
                brush,
                2.8,
                &self.d2d.round_stroke,
            );
        }

        let (title, desc) = match self.mode {
            Mode::Install => (
                "安装完成",
                format!(
                    "Regis v{APP_VERSION} ({}) 已安装到\n{}",
                    arch_label(),
                    self.install_dir
                ),
            ),
            Mode::Uninstall => ("卸载完成", "Regis 已从当前计算机干净移除。".to_string()),
        };
        self.draw_text(
            target,
            brush,
            title,
            &self.d2d.fmt_heading,
            Rect::new(40.0, 182.0, WIN_W - 80.0, 30.0),
            C_TX,
        );
        self.draw_text(
            target,
            brush,
            &desc,
            &self.d2d.fmt_center,
            Rect::new(48.0, 220.0, WIN_W - 96.0, 64.0),
            C_TX2,
        );

        self.draw_button(
            target,
            brush,
            ControlId::Primary,
            Rect::new(432.0, 414.0, 108.0, 34.0),
            "完成",
            true,
        );
    }

    fn draw_error_page(
        &self,
        target: &ID2D1HwndRenderTarget,
        brush: &ID2D1SolidColorBrush,
        msg: &str,
    ) {
        self.draw_card(target, brush, Rect::new(20.0, 62.0, WIN_W - 40.0, 328.0));
        let cx = WIN_W * 0.5;
        let cy = 136.0;
        unsafe {
            brush.SetColor(&C_BAD_BG.d2d());
            target.FillEllipse(
                &D2D1_ELLIPSE {
                    point: Vector2::new(cx, cy),
                    radiusX: 28.0,
                    radiusY: 28.0,
                },
                brush,
            );
            brush.SetColor(&C_BAD.d2d());
            target.DrawLine(
                Vector2::new(cx - 9.0, cy - 9.0),
                Vector2::new(cx + 9.0, cy + 9.0),
                brush,
                2.6,
                &self.d2d.round_stroke,
            );
            target.DrawLine(
                Vector2::new(cx + 9.0, cy - 9.0),
                Vector2::new(cx - 9.0, cy + 9.0),
                brush,
                2.6,
                &self.d2d.round_stroke,
            );
        }

        let title = match self.mode {
            Mode::Install => "安装未能完成",
            Mode::Uninstall => "卸载未能完成",
        };
        self.draw_text(
            target,
            brush,
            title,
            &self.d2d.fmt_heading,
            Rect::new(40.0, 182.0, WIN_W - 80.0, 30.0),
            C_TX,
        );
        self.draw_text(
            target,
            brush,
            msg,
            &self.d2d.fmt_center,
            Rect::new(48.0, 220.0, WIN_W - 96.0, 110.0),
            C_BAD,
        );
        self.draw_button(
            target,
            brush,
            ControlId::Primary,
            Rect::new(432.0, 414.0, 108.0, 34.0),
            "关闭",
            true,
        );
    }

    fn draw_card(&self, target: &ID2D1HwndRenderTarget, brush: &ID2D1SolidColorBrush, rect: Rect) {
        unsafe {
            brush.SetColor(&C_CARD.d2d());
            target.FillRoundedRectangle(&rect.rounded(8.0), brush);
            brush.SetColor(&C_BORDER.d2d());
            target.DrawRoundedRectangle(&rect.rounded(8.0), brush, 1.0, None);
        }
    }

    fn draw_pill(
        &self,
        target: &ID2D1HwndRenderTarget,
        brush: &ID2D1SolidColorBrush,
        text: &str,
        rect: Rect,
    ) {
        unsafe {
            brush.SetColor(&C_PILL_BG.d2d());
            target.FillRoundedRectangle(&rect.rounded(11.0), brush);
        }
        self.draw_text(target, brush, text, &self.d2d.fmt_btn, rect, C_PILL_TX);
    }

    fn draw_button(
        &self,
        target: &ID2D1HwndRenderTarget,
        brush: &ID2D1SolidColorBrush,
        id: ControlId,
        rect: Rect,
        label: &str,
        primary: bool,
    ) {
        let is_hover = self.hover == Some(id);
        let is_pressed = self.pressed == Some(id);
        let (bg, fg, border) = if primary {
            let fill = if is_pressed {
                C_AC_P
            } else if is_hover {
                C_AC_H
            } else {
                C_AC
            };
            (fill, C_ON_AC, None)
        } else {
            let fill = if is_pressed {
                C_CTRL_P
            } else if is_hover {
                C_CTRL_H
            } else {
                C_CTRL
            };
            (fill, C_TX, Some(C_CTRL_BORDER))
        };

        unsafe {
            brush.SetColor(&bg.d2d());
            target.FillRoundedRectangle(&rect.rounded(6.0), brush);
            if let Some(b) = border {
                brush.SetColor(&b.d2d());
                target.DrawRoundedRectangle(&rect.rounded(6.0), brush, 1.0, None);
            }
        }
        self.draw_text(target, brush, label, &self.d2d.fmt_btn, rect, fg);
    }

    fn draw_checkbox(
        &self,
        target: &ID2D1HwndRenderTarget,
        brush: &ID2D1SolidColorBrush,
        id: ControlId,
        rect: Rect,
        label: &str,
        checked: bool,
    ) {
        let is_hover = self.hover == Some(id);
        let box_rect = Rect::new(rect.x, rect.y + (rect.h - 18.0) * 0.5, 18.0, 18.0);
        unsafe {
            if checked {
                brush.SetColor(&if is_hover { C_AC_H } else { C_AC }.d2d());
                target.FillRoundedRectangle(&box_rect.rounded(4.0), brush);
                brush.SetColor(&C_ON_AC.d2d());
                let x = box_rect.x;
                let y = box_rect.y;
                target.DrawLine(
                    Vector2::new(x + 4.5, y + 9.2),
                    Vector2::new(x + 7.6, y + 12.4),
                    brush,
                    1.8,
                    &self.d2d.round_stroke,
                );
                target.DrawLine(
                    Vector2::new(x + 7.6, y + 12.4),
                    Vector2::new(x + 13.8, y + 5.8),
                    brush,
                    1.8,
                    &self.d2d.round_stroke,
                );
            } else {
                brush.SetColor(&if is_hover { C_CTRL_H } else { C_CTRL }.d2d());
                target.FillRoundedRectangle(&box_rect.rounded(4.0), brush);
                brush.SetColor(&if is_hover { C_TX2 } else { C_TX3 }.d2d());
                target.DrawRoundedRectangle(&box_rect.rounded(4.0), brush, 1.2, None);
            }
        }
        self.draw_text(
            target,
            brush,
            label,
            &self.d2d.fmt_body,
            Rect::new(rect.x + 28.0, rect.y, rect.w - 28.0, rect.h),
            C_TX,
        );
    }

    fn draw_caption_button(
        &self,
        target: &ID2D1HwndRenderTarget,
        brush: &ID2D1SolidColorBrush,
        id: ControlId,
        rect: Rect,
        is_close: bool,
    ) {
        let is_hover = self.hover == Some(id);
        let is_pressed = self.pressed == Some(id);
        let (bg, fg) = if is_close && (is_hover || is_pressed) {
            (
                if is_pressed {
                    Rgba::hex(0xB32719)
                } else {
                    C_BAD
                },
                C_ON_AC,
            )
        } else if is_pressed {
            (C_SUBTLE_P, C_TX)
        } else if is_hover {
            (C_SUBTLE_H, C_TX)
        } else {
            (Rgba(0.0, 0.0, 0.0, 0.0), C_TX2)
        };

        unsafe {
            if bg.3 > 0.0 {
                brush.SetColor(&bg.d2d());
                target.FillRectangle(&rect.d2d(), brush);
            }
            brush.SetColor(&fg.d2d());
            let cx = rect.x + rect.w * 0.5;
            let cy = rect.y + rect.h * 0.5;
            if is_close {
                target.DrawLine(
                    Vector2::new(cx - 5.0, cy - 5.0),
                    Vector2::new(cx + 5.0, cy + 5.0),
                    brush,
                    1.2,
                    &self.d2d.round_stroke,
                );
                target.DrawLine(
                    Vector2::new(cx + 5.0, cy - 5.0),
                    Vector2::new(cx - 5.0, cy + 5.0),
                    brush,
                    1.2,
                    &self.d2d.round_stroke,
                );
            } else {
                target.DrawLine(
                    Vector2::new(cx - 5.0, cy),
                    Vector2::new(cx + 5.0, cy),
                    brush,
                    1.2,
                    &self.d2d.round_stroke,
                );
            }
        }
    }

    fn draw_text(
        &self,
        target: &ID2D1HwndRenderTarget,
        brush: &ID2D1SolidColorBrush,
        text: &str,
        format: &IDWriteTextFormat,
        rect: Rect,
        color: Rgba,
    ) {
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            brush.SetColor(&color.d2d());
            target.DrawText(
                &wide,
                format,
                &rect.d2d(),
                brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    fn draw_brand_mark(
        &self,
        target: &ID2D1HwndRenderTarget,
        brush: &ID2D1SolidColorBrush,
        rect: Rect,
    ) {
        let side = rect.w.min(rect.h);
        let scale = side / 20.0;
        let x = rect.x + (rect.w - side) * 0.5;
        let y = rect.y + (rect.h - side) * 0.5;

        let linear = |start: Vector2, end: Vector2, from: Rgba, to: Rgba| {
            let stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: from.d2d(),
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: to.d2d(),
                },
            ];
            unsafe {
                let col = target
                    .CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
                    .ok()?;
                target
                    .CreateLinearGradientBrush(
                        &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                            startPoint: start,
                            endPoint: end,
                        },
                        None,
                        &col,
                    )
                    .ok()
            }
        };

        let (Some(base_b), Some(root_b), Some(branch_b), Some(leaf_b)) = (
            linear(
                Vector2::new(0.5, 0.5),
                Vector2::new(19.5, 19.5),
                Rgba::hex(0xFFFFFF),
                Rgba::hex(0xE9EFF5),
            ),
            linear(
                Vector2::new(3.2, 3.2),
                Vector2::new(8.8, 8.8),
                Rgba::hex(0x2E3846),
                Rgba::hex(0x141A22),
            ),
            linear(
                Vector2::new(11.4, 4.0),
                Vector2::new(17.0, 8.0),
                Rgba::hex(0x2694F4),
                Rgba::hex(0x0055A4),
            ),
            linear(
                Vector2::new(11.75, 11.75),
                Vector2::new(16.65, 16.65),
                Rgba::hex(0x62D2FF),
                Rgba::hex(0x0B84E3),
            ),
        ) else {
            return;
        };

        unsafe {
            let mut prev = Matrix3x2::identity();
            target.GetTransform(&mut prev);
            let xf = Matrix3x2 {
                M11: scale,
                M22: scale,
                M31: x,
                M32: y,
                ..Matrix3x2::default()
            } * prev;
            target.SetTransform(&xf);

            let base_rect = Rect::new(0.5, 0.5, 19.0, 19.0).rounded(4.5);
            target.FillRoundedRectangle(&base_rect, &base_b);
            brush.SetColor(&Rgba::hex(0xCFD8E3).d2d());
            target.DrawRoundedRectangle(&base_rect, brush, 1.0, None);

            brush.SetColor(&Rgba::hex(0x8A9EB5).d2d());
            target.DrawGeometry(&self.d2d.brand_geo, brush, 1.45, &self.d2d.round_stroke);

            target.FillRoundedRectangle(&Rect::new(3.2, 3.2, 5.6, 5.6).rounded(1.5), &root_b);
            target.FillRoundedRectangle(&Rect::new(11.4, 4.0, 5.6, 4.0).rounded(2.0), &branch_b);
            target.FillEllipse(
                &D2D1_ELLIPSE {
                    point: Vector2::new(14.2, 14.2),
                    radiusX: 2.45,
                    radiusY: 2.45,
                },
                &leaf_b,
            );

            target.SetTransform(&prev);
        }
    }
}

thread_local! {
    static STATE: RefCell<Option<WizardState>> = const { RefCell::new(None) };
}

fn dip_point(hwnd: HWND, lparam: LPARAM) -> (f32, f32) {
    let scale = unsafe { GetDpiForWindow(hwnd) } as f32 / 96.0;
    let x = (lparam.0 & 0xFFFF) as i16 as f32 / scale;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / scale;
    (x, y)
}

pub fn run_wizard(args: &CliArgs) -> Result<(), String> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hinstance = GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let class_name = w!("RegisSetupWizardWindow");

        let icon = LoadIconW(
            Some(hinstance.into()),
            PCWSTR(std::ptr::without_provenance::<u16>(1)),
        )
        .ok();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance.into(),
            hIcon: icon.unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: class_name,
            hIconSm: icon.unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassExW(&wc);

        let screen_w = GetSystemMetrics(SM_CXSCREEN);
        let screen_h = GetSystemMetrics(SM_CYSCREEN);
        let init_dpi = GetDpiForWindow(GetDesktopWindow()).max(96) as f32;
        let scale = init_dpi / 96.0;
        let phys_w = (WIN_W * scale).round() as i32;
        let phys_h = (WIN_H * scale).round() as i32;
        let x = ((screen_w - phys_w) / 2).max(0);
        let y = ((screen_h - phys_h) / 2).max(0);

        let title = if args.uninstall {
            w!("Regis 卸载程序")
        } else {
            w!("Regis 安装程序")
        };

        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW,
            class_name,
            title,
            WS_POPUP | WS_MINIMIZEBOX | WS_SYSMENU,
            x,
            y,
            phys_w,
            phys_h,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .map_err(|e| format!("CreateWindowExW failed: {e}"))?;

        let round = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&round as *const _) as *const _,
            std::mem::size_of_val(&round) as u32,
        );
        let dark = 0i32;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&dark as *const _) as *const _,
            std::mem::size_of_val(&dark) as u32,
        );

        let actual_dpi = GetDpiForWindow(hwnd).max(96) as f32;
        let state = WizardState::new(hwnd, actual_dpi, args)?;
        STATE.with(|slot| *slot.borrow_mut() = Some(state));

        let _ = ShowWindow(hwnd, SW_SHOW);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        STATE.with(|slot| *slot.borrow_mut() = None);
        Ok(())
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_PAINT => {
            unsafe {
                let mut ps = PAINTSTRUCT::default();
                let _ = BeginPaint(hwnd, &mut ps);
                STATE.with(|slot| {
                    if let Some(state) = slot.borrow_mut().as_mut() {
                        state.paint();
                    }
                });
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_NCHITTEST => {
            let mut pt = POINT {
                x: (lparam.0 & 0xFFFF) as i16 as i32,
                y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
            };
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut pt);
            }
            let scale = unsafe { GetDpiForWindow(hwnd) } as f32 / 96.0;
            let dx = pt.x as f32 / scale;
            let dy = pt.y as f32 / scale;
            if (0.0..TITLE_H).contains(&dy) && dx < WIN_W - CAPTION_BTN_W * 2.0 {
                return LRESULT(HTCAPTION as isize);
            }
            LRESULT(HTCLIENT as isize)
        }
        WM_MOUSEMOVE => {
            let (x, y) = dip_point(hwnd, lparam);
            STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    if !state.tracking_mouse {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        unsafe {
                            let _ = TrackMouseEvent(&mut tme);
                        }
                        state.tracking_mouse = true;
                    }
                    let hit = state.hit_test(x, y);
                    if state.hover != hit {
                        state.hover = hit;
                        state.invalidate();
                    }
                }
            });
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.tracking_mouse = false;
                    if state.hover.is_some() || state.pressed.is_some() {
                        state.hover = None;
                        state.pressed = None;
                        state.invalidate();
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = dip_point(hwnd, lparam);
            STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    let hit = state.hit_test(x, y);
                    state.pressed = hit;
                    if hit != Some(ControlId::DirInput) && state.dir_focused {
                        state.dir_focused = false;
                    }
                    state.invalidate();
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = dip_point(hwnd, lparam);
            STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    let hit = state.hit_test(x, y);
                    let was_pressed = state.pressed.take();
                    state.invalidate();
                    if let Some(id) = hit
                        && was_pressed == Some(id)
                    {
                        state.handle_click(id);
                    }
                }
            });
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    if vk == VK_ESCAPE.0 && state.dir_focused {
                        state.dir_focused = false;
                        state.invalidate();
                    } else if vk == VK_RETURN.0 && state.page == Page::Configure {
                        state.handle_click(ControlId::Primary);
                    } else if state.dir_focused {
                        let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) < 0 };
                        if vk == VK_BACK.0 {
                            state.install_dir.pop();
                            state.invalidate();
                        } else if ctrl && vk == VK_V.0 {
                            state.paste_clipboard_to_dir();
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_CHAR => {
            let ch = char::from_u32(wparam.0 as u32);
            STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut()
                    && state.dir_focused
                    && let Some(c) = ch
                    && !c.is_control()
                    && state.install_dir.len() < 240
                {
                    state.install_dir.push(c);
                    state.invalidate();
                }
            });
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let new_dpi = (wparam.0 & 0xFFFF) as f32;
            let suggested = unsafe { &*(lparam.0 as *const RECT) };
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    suggested.left,
                    suggested.top,
                    suggested.right - suggested.left,
                    suggested.bottom - suggested.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.dpi = new_dpi;
                    let w = (suggested.right - suggested.left).max(1) as u32;
                    let h = (suggested.bottom - suggested.top).max(1) as u32;
                    state.d2d.resize(w, h, new_dpi);
                    state.invalidate();
                }
            });
            LRESULT(0)
        }
        WM_SIZE => {
            let w = (lparam.0 & 0xFFFF) as u32;
            let h = ((lparam.0 >> 16) & 0xFFFF) as u32;
            STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.d2d.resize(w, h, state.dpi);
                }
            });
            LRESULT(0)
        }
        WM_TIMER => {
            STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.on_timer();
                }
            });
            LRESULT(0)
        }
        WM_WORKER_UPDATE => {
            STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.poll_worker();
                }
            });
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
