use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    os::windows::ffi::OsStrExt,
    path::Path,
    rc::Rc,
};
use windows::{
    Win32::{
        Foundation::{D2DERR_RECREATE_TARGET, GENERIC_WRITE, HMODULE, HWND},
        Graphics::{
            Direct2D::{Common::*, *},
            Direct3D::{
                D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN,
                D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_9_1, D3D_FEATURE_LEVEL_9_2,
                D3D_FEATURE_LEVEL_9_3, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1,
                D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
            },
            Direct3D11::*,
            DirectWrite::*,
            Dxgi::{Common::*, *},
            Imaging::*,
        },
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize,
        },
    },
    core::{BOOL, Interface, PCWSTR, w},
};
use windows_numerics::Vector2;

use crate::{
    D2dError, Result,
    layout::{Point, Rect, Size},
    theme::{self, Color, Elevation, ThemeShadow},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FontFamily {
    Sans,
    Display,
    Mono,
    Icons,
}

pub const TEXT_SIZES: &[f32] = &[
    7.0, 9.0, 9.5, 10.0, 10.5, 11.0, 11.5, 12.0, 12.5, 13.0, 14.0, 15.0, 16.0, 20.0, 22.0,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FontWeight {
    Regular,
    Medium,
    Semibold,
}

impl FontWeight {
    fn native(self) -> DWRITE_FONT_WEIGHT {
        match self {
            Self::Regular => DWRITE_FONT_WEIGHT_NORMAL,
            Self::Medium => DWRITE_FONT_WEIGHT_MEDIUM,
            Self::Semibold => DWRITE_FONT_WEIGHT_SEMI_BOLD,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextWrap {
    Ellipsis,
    Wrap,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub family: FontFamily,
    pub size: f32,
    pub weight: FontWeight,
    pub wrap: TextWrap,
}

impl TextStyle {
    pub const fn sans(size: f32, weight: FontWeight) -> Self {
        Self {
            family: FontFamily::Sans,
            size,
            weight,
            wrap: TextWrap::Ellipsis,
        }
    }
    pub const fn mono(size: f32, weight: FontWeight) -> Self {
        Self {
            family: FontFamily::Mono,
            size,
            weight,
            wrap: TextWrap::Ellipsis,
        }
    }
    pub const fn wrapped(self) -> Self {
        Self {
            wrap: TextWrap::Wrap,
            ..self
        }
    }
    fn key(self) -> (FontFamily, u32, FontWeight) {
        (self.family, self.size.to_bits(), self.weight)
    }
}

impl Default for TextStyle {
    fn default() -> Self {
        Self::sans(13.0, FontWeight::Regular)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
}

struct ComApartment;

impl ComApartment {
    fn new() -> Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok() }.map_err(|source| {
            D2dError::Initialization {
                stage: "COM apartment",
                source,
            }
        })?;
        Ok(Self)
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

struct CachedFormat {
    format: IDWriteTextFormat,
    ellipsis: IDWriteInlineObject,
}

const TEXT_LAYOUT_CAPACITY: usize = 256;
const TEXT_LAYOUT_BYTE_BUDGET: usize = 64 * 1024;
const MAX_CACHED_TEXT_BYTES: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct LayoutSpec {
    font: (FontFamily, u32, FontWeight),
    wrap: TextWrap,
    align: TextAlign,
    width: u32,
    height: u32,
}

#[derive(Default)]
struct TextLayouts {
    entries: HashMap<LayoutSpec, HashMap<Rc<str>, IDWriteTextLayout>>,
    order: VecDeque<(LayoutSpec, Rc<str>)>,
    text_bytes: usize,
}

impl TextLayouts {
    fn get(&self, spec: &LayoutSpec, text: &str) -> Option<IDWriteTextLayout> {
        self.entries.get(spec)?.get(text).cloned()
    }

    fn insert(&mut self, spec: LayoutSpec, text: &str, layout: IDWriteTextLayout) {
        while self.order.len() == TEXT_LAYOUT_CAPACITY
            || self.text_bytes + text.len() > TEXT_LAYOUT_BYTE_BUDGET
        {
            let (old_spec, old_text) = self.order.pop_front().expect("full layout cache");
            self.text_bytes -= old_text.len();
            let bucket = self
                .entries
                .get_mut(&old_spec)
                .expect("cached layout bucket");
            bucket.remove(old_text.as_ref());
            if bucket.is_empty() {
                self.entries.remove(&old_spec);
            }
        }
        self.text_bytes += text.len();
        let text: Rc<str> = Rc::from(text);
        self.entries
            .entry(spec)
            .or_default()
            .insert(text.clone(), layout);
        self.order.push_back((spec, text));
    }
}

#[derive(Clone)]
pub(crate) struct IconLayout {
    pub layout: IDWriteTextLayout,
    pub ink_center: Point,
}

struct ResourceInner {
    factory: ID2D1Factory1,
    dwrite: IDWriteFactory,
    wic: IWICImagingFactory,
    formats: HashMap<(FontFamily, u32, FontWeight), CachedFormat>,
    text_rendering: IDWriteRenderingParams,
    layouts: RefCell<TextLayouts>,
    icons: RefCell<HashMap<(char, u32), IconLayout>>,
    brand_geometry: ID2D1PathGeometry,
    pub(crate) round_stroke: ID2D1StrokeStyle,
    sans_family: &'static str,
    mono_family: &'static str,
    display_family: &'static str,
    icon_family: &'static str,
    tabular_figures: IDWriteTypography,
    // COM must outlive every interface and stay on its creating thread.
    _apartment: ComApartment,
}

#[derive(Clone)]
pub struct D2dResources(Rc<ResourceInner>);

impl D2dResources {
    pub fn new() -> Result<Self> {
        let apartment = ComApartment::new()?;
        unsafe {
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                .map_err(|source| D2dError::Initialization {
                    stage: "Direct2D factory",
                    source,
                })?;
            let dwrite: IDWriteFactory =
                DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).map_err(|source| {
                    D2dError::Initialization {
                        stage: "DirectWrite factory",
                        source,
                    }
                })?;
            let wic: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).map_err(
                    |source| D2dError::Initialization {
                        stage: "WIC factory",
                        source,
                    },
                )?;
            let mut collection = None;
            dwrite.GetSystemFontCollection(&mut collection, false)?;
            let collection = collection.ok_or(D2dError::MissingFontCollection)?;
            let sans_family = select_font(&collection, theme::FONT_SANS, "sans")?;
            let mono_family = select_font(&collection, theme::FONT_MONO, "mono")?;
            let display_family = select_font(&collection, theme::FONT_DISPLAY, "display")?;
            let icon_family = select_font(&collection, theme::FONT_ICONS, "icons")?;
            let tabular_figures = dwrite.CreateTypography()?;
            tabular_figures.AddFontFeature(DWRITE_FONT_FEATURE {
                nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
                parameter: 1,
            })?;
            let mut formats = HashMap::new();
            for (family, name, sizes, weights) in [
                (
                    FontFamily::Sans,
                    sans_family,
                    TEXT_SIZES,
                    &[
                        FontWeight::Regular,
                        FontWeight::Medium,
                        FontWeight::Semibold,
                    ][..],
                ),
                (
                    FontFamily::Display,
                    display_family,
                    TEXT_SIZES,
                    &[
                        FontWeight::Regular,
                        FontWeight::Medium,
                        FontWeight::Semibold,
                    ][..],
                ),
                (
                    FontFamily::Mono,
                    mono_family,
                    TEXT_SIZES,
                    &[
                        FontWeight::Regular,
                        FontWeight::Medium,
                        FontWeight::Semibold,
                    ][..],
                ),
                (
                    FontFamily::Icons,
                    icon_family,
                    &[16.0][..],
                    &[FontWeight::Regular][..],
                ),
            ] {
                let name = wide(name)?;
                for &size in sizes {
                    for &weight in weights {
                        let format = dwrite.CreateTextFormat(
                            PCWSTR(name.as_ptr()),
                            &collection,
                            weight.native(),
                            DWRITE_FONT_STYLE_NORMAL,
                            DWRITE_FONT_STRETCH_NORMAL,
                            size,
                            w!("zh-CN"),
                        )?;
                        let ellipsis = dwrite.CreateEllipsisTrimmingSign(&format)?;
                        formats.insert(
                            (family, size.to_bits(), weight),
                            CachedFormat { format, ellipsis },
                        );
                    }
                }
            }
            let defaults = dwrite.CreateRenderingParams()?;
            let text_rendering = dwrite.CreateCustomRenderingParams(
                defaults.GetGamma(),
                defaults.GetEnhancedContrast(),
                1.0,
                DWRITE_PIXEL_GEOMETRY_RGB,
                DWRITE_RENDERING_MODE_NATURAL,
            )?;
            let round_stroke = factory.cast::<ID2D1Factory>()?.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    dashCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    miterLimit: 10.0,
                    dashStyle: D2D1_DASH_STYLE_SOLID,
                    dashOffset: 0.0,
                },
                None,
            )?;
            let brand_geometry = factory.CreatePathGeometry()?;
            let sink = brand_geometry.Open()?;
            sink.BeginFigure(Vector2::new(8.8, 6.0), D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddLine(Vector2::new(11.4, 6.0));
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            sink.BeginFigure(Vector2::new(6.0, 8.8), D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddLine(Vector2::new(6.0, 12.2));
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: Vector2::new(8.0, 14.2),
                size: D2D_SIZE_F {
                    width: 2.0,
                    height: 2.0,
                },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
                arcSize: D2D1_ARC_SIZE_SMALL,
            });
            sink.AddLine(Vector2::new(11.75, 14.2));
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            sink.Close()?;
            Ok(Self(Rc::new(ResourceInner {
                factory,
                dwrite,
                wic,
                formats,
                text_rendering,
                layouts: RefCell::new(TextLayouts::default()),
                icons: RefCell::new(HashMap::new()),
                brand_geometry: brand_geometry.into(),
                round_stroke,
                sans_family,
                mono_family,
                display_family,
                icon_family,
                tabular_figures,
                _apartment: apartment,
            })))
        }
    }

    pub(crate) fn icon_layout(&self, glyph: char, size: f32) -> Result<IconLayout> {
        let key = (glyph, size.to_bits());
        if let Some(icon) = self.0.icons.borrow().get(&key) {
            return Ok(icon.clone());
        }
        let mut utf8 = [0; 4];
        let extent = size * 2.0;
        let layout = self.text_layout(
            glyph.encode_utf8(&mut utf8),
            TextStyle {
                family: FontFamily::Icons,
                size,
                weight: FontWeight::Regular,
                wrap: TextWrap::Ellipsis,
            },
            Size::new(extent, extent),
            TextAlign::Center,
        )?;
        let overhang = unsafe { layout.GetOverhangMetrics()? };
        // Overhangs are signed distances from the layout box, not the advance box.
        let icon = IconLayout {
            layout,
            ink_center: Point::new(
                (extent - overhang.left + overhang.right) * 0.5,
                (extent - overhang.top + overhang.bottom) * 0.5,
            ),
        };
        self.0.icons.borrow_mut().insert(key, icon.clone());
        Ok(icon)
    }

    pub fn font_family(&self, family: FontFamily) -> &'static str {
        match family {
            FontFamily::Sans => self.0.sans_family,
            FontFamily::Mono => self.0.mono_family,
            FontFamily::Display => self.0.display_family,
            FontFamily::Icons => self.0.icon_family,
        }
    }

    pub(crate) fn round_stroke(&self) -> &ID2D1StrokeStyle {
        &self.0.round_stroke
    }

    pub(crate) fn brand_geometry(&self) -> &ID2D1PathGeometry {
        &self.0.brand_geometry
    }

    // Cached layouts are read-only; editors use text_layout for mutable layouts.
    pub(crate) fn cached_text_layout(
        &self,
        text: &str,
        style: TextStyle,
        size: Size,
        align: TextAlign,
    ) -> Result<IDWriteTextLayout> {
        let spec = LayoutSpec {
            font: style.key(),
            wrap: style.wrap,
            align,
            width: size.width.to_bits(),
            height: size.height.to_bits(),
        };
        if let Some(layout) = self.0.layouts.borrow().get(&spec, text) {
            crate::diagnostics::layout_hit();
            return Ok(layout);
        }
        let _timing = crate::diagnostics::span("layout.miss");
        let layout = self.text_layout(text, style, size, align)?;
        if text.len() <= MAX_CACHED_TEXT_BYTES {
            self.0
                .layouts
                .borrow_mut()
                .insert(spec, text, layout.clone());
        }
        Ok(layout)
    }

    pub(crate) fn text_layout(
        &self,
        text: &str,
        style: TextStyle,
        size: Size,
        align: TextAlign,
    ) -> Result<IDWriteTextLayout> {
        let format_key = if style.family == FontFamily::Icons {
            (FontFamily::Icons, 16.0_f32.to_bits(), style.weight)
        } else {
            style.key()
        };
        let cached = self
            .0
            .formats
            .get(&format_key)
            .ok_or(D2dError::UnsupportedTextStyle)?;
        let text: Vec<_> = text.encode_utf16().collect();
        unsafe {
            let layout =
                self.0
                    .dwrite
                    .CreateTextLayout(&text, &cached.format, size.width, size.height)?;
            if style.family == FontFamily::Icons {
                layout.SetFontSize(
                    style.size,
                    DWRITE_TEXT_RANGE {
                        startPosition: 0,
                        length: text.len() as u32,
                    },
                )?;
            }
            if style.family == FontFamily::Mono {
                layout.SetTypography(
                    &self.0.tabular_figures,
                    DWRITE_TEXT_RANGE {
                        startPosition: 0,
                        length: text.len() as u32,
                    },
                )?;
            }
            layout.SetTextAlignment(match align {
                TextAlign::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                TextAlign::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                TextAlign::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            })?;
            match style.wrap {
                TextWrap::Ellipsis => {
                    layout.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                    layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                    if style.family != FontFamily::Icons {
                        layout.SetTrimming(
                            &DWRITE_TRIMMING {
                                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                                delimiter: 0,
                                delimiterCount: 0,
                            },
                            &cached.ellipsis,
                        )?;
                    }
                }
                TextWrap::Wrap => {
                    layout.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
                    layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
                }
            }
            Ok(layout)
        }
    }
}

fn select_font(
    collection: &IDWriteFontCollection,
    stack: &'static [&'static str],
    kind: &'static str,
) -> Result<&'static str> {
    for &name in stack {
        let utf16 = wide(name)?;
        let mut index = 0;
        let mut exists = BOOL(0);
        unsafe {
            collection.FindFamilyName(PCWSTR(utf16.as_ptr()), &mut index, &mut exists)?;
        }
        if exists.as_bool() {
            return Ok(name);
        }
    }
    Err(D2dError::MissingFont(kind))
}

pub(crate) fn wide(text: &str) -> Result<Vec<u16>> {
    wide_units(text.encode_utf16())
}

fn wide_units(units: impl Iterator<Item = u16>) -> Result<Vec<u16>> {
    let mut result: Vec<_> = units.collect();
    if result.contains(&0) {
        return Err(D2dError::InteriorNul);
    }
    result.push(0);
    Ok(result)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderMode {
    Hardware,
    Warp,
    Cpu,
}

impl RenderMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Hardware => "硬件渲染",
            Self::Warp => "WARP 软渲染",
            Self::Cpu => "CPU 渲染",
        }
    }

    fn preferred() -> Self {
        Self::Hardware
    }

    fn fallback(self) -> Self {
        match self {
            Self::Hardware => Self::Warp,
            Self::Warp | Self::Cpu => Self::Cpu,
        }
    }

    fn candidates(self) -> &'static [Self] {
        match self {
            Self::Hardware => &[Self::Hardware, Self::Warp, Self::Cpu],
            Self::Warp => &[Self::Warp, Self::Cpu],
            Self::Cpu => &[Self::Cpu],
        }
    }
}

enum SurfaceKind {
    Window {
        hwnd: HWND,
        width: u32,
        height: u32,
    },
    Offscreen {
        bitmap: IWICBitmap,
        width: u32,
        height: u32,
    },
}

struct RenderBackend {
    brush: ID2D1SolidColorBrush,
    target: ID2D1RenderTarget,
    swap_chain: Option<IDXGISwapChain1>,
    dxgi_device3: Option<IDXGIDevice3>,
    app_icons: RefCell<HashMap<String, ID2D1Bitmap>>,
}

impl RenderBackend {
    fn new(
        resources: &D2dResources,
        target: ID2D1RenderTarget,
        swap_chain: Option<IDXGISwapChain1>,
        dxgi_device3: Option<IDXGIDevice3>,
    ) -> Result<Self> {
        let brush = prepare_target(resources, &target)?;
        Ok(Self {
            brush,
            target,
            swap_chain,
            dxgi_device3,
            app_icons: RefCell::new(HashMap::new()),
        })
    }

    fn trim(&self) {
        if let Some(dxgi) = &self.dxgi_device3 {
            unsafe {
                dxgi.Trim();
            }
        }
    }

    fn resize(&self, width: u32, height: u32, dpi: f32) -> windows::core::Result<()> {
        unsafe {
            if let Some(swap_chain) = &self.swap_chain {
                let context: ID2D1DeviceContext = self.target.cast()?;
                context.SetTarget(None);
                swap_chain.ResizeBuffers(
                    0,
                    width,
                    height,
                    DXGI_FORMAT_UNKNOWN,
                    DXGI_SWAP_CHAIN_FLAG(0),
                )?;
                bind_swap_chain(&context, swap_chain, dpi)?;
            } else {
                let target: ID2D1HwndRenderTarget = self.target.cast()?;
                target.Resize(&D2D_SIZE_U { width, height })?;
            }
            self.target.SetDpi(dpi, dpi);
        }
        Ok(())
    }

    fn present(&self) -> windows::core::Result<()> {
        let _timing = crate::diagnostics::span("render.present");
        if let Some(swap_chain) = &self.swap_chain {
            unsafe {
                swap_chain.Present(0, DXGI_PRESENT(0)).ok()?;
            }
        }
        Ok(())
    }
}

pub struct RenderSurface {
    backend: RenderBackend,
    kind: SurfaceKind,
    mode: RenderMode,
    dpi: f32,
    fallback_reason: Option<windows::core::Error>,
    draw_stack: Vec<DrawStackEntry>,
    resources: D2dResources,
}

impl RenderSurface {
    /// # Safety
    /// The HWND must belong to this thread and outlive the surface.
    pub unsafe fn for_window(
        resources: &D2dResources,
        hwnd: HWND,
        width: u32,
        height: u32,
        dpi: f32,
    ) -> Result<Self> {
        validate_surface(width, height, dpi)?;
        let (backend, mode, fallback_reason) =
            window_backend(resources, hwnd, width, height, dpi, RenderMode::preferred())?;
        Ok(Self {
            backend,
            kind: SurfaceKind::Window {
                hwnd,
                width,
                height,
            },
            mode,
            dpi,
            fallback_reason,
            draw_stack: Vec::new(),
            resources: resources.clone(),
        })
    }

    /// Width and height are physical pixels; drawing coordinates are DIPs.
    pub fn offscreen(resources: &D2dResources, width: u32, height: u32, dpi: f32) -> Result<Self> {
        validate_surface(width, height, dpi)?;
        unsafe {
            let bitmap = resources.0.wic.CreateBitmap(
                width,
                height,
                &GUID_WICPixelFormat32bppBGR,
                WICBitmapCacheOnLoad,
            )?;
            bitmap.SetResolution(dpi as f64, dpi as f64)?;
            let target = resources
                .0
                .factory
                .CreateWicBitmapRenderTarget(&bitmap, &target_properties(dpi, RenderMode::Cpu))?;
            let backend = RenderBackend::new(resources, target, None, None)?;
            Ok(Self {
                backend,
                kind: SurfaceKind::Offscreen {
                    bitmap,
                    width,
                    height,
                },
                mode: RenderMode::Cpu,
                dpi,
                fallback_reason: None,
                draw_stack: Vec::new(),
                resources: resources.clone(),
            })
        }
    }

    pub fn mode(&self) -> RenderMode {
        self.mode
    }
    pub fn fallback_reason(&self) -> Option<&windows::core::Error> {
        self.fallback_reason.as_ref()
    }
    pub fn size(&self) -> Size {
        let size = unsafe { self.backend.target.GetSize() };
        Size::new(size.width, size.height)
    }

    pub fn trim(&self) {
        self.backend.trim();
    }

    pub fn resize(&mut self, width: u32, height: u32, dpi: f32) -> Result<()> {
        validate_surface(width, height, dpi)?;
        if let SurfaceKind::Window {
            width: w,
            height: h,
            ..
        } = self.kind
            && width == w
            && height == h
        {
            if self.dpi != dpi {
                unsafe {
                    self.backend.target.SetDpi(dpi, dpi);
                }
                self.dpi = dpi;
            }
            return Ok(());
        }
        match &mut self.kind {
            SurfaceKind::Window {
                width: w,
                height: h,
                ..
            } => {
                self.dpi = dpi;
                *w = width;
                *h = height;
                match self.backend.resize(width, height, dpi) {
                    Ok(()) => {}
                    Err(error) if device_lost(&error) => {
                        let first = if error.code() == D2DERR_RECREATE_TARGET {
                            self.mode
                        } else {
                            self.mode.fallback()
                        };
                        self.rebuild_from(first, Some(error))?
                    }
                    Err(error) => return Err(error.into()),
                }
            }
            SurfaceKind::Offscreen { .. } => {
                *self = Self::offscreen(&self.resources, width, height, dpi)?
            }
        }
        Ok(())
    }

    /// Explicit recovery probe; never polls the GPU while the window is idle.
    pub fn rebuild(&mut self) -> Result<()> {
        self.rebuild_from(RenderMode::preferred(), None)
    }

    fn rebuild_from(
        &mut self,
        first: RenderMode,
        reason: Option<windows::core::Error>,
    ) -> Result<()> {
        let (backend, mode, fallback) = match &self.kind {
            SurfaceKind::Window {
                hwnd,
                width,
                height,
            } => window_backend(&self.resources, *hwnd, *width, *height, self.dpi, first)?,
            SurfaceKind::Offscreen { bitmap, .. } => {
                let target = unsafe {
                    self.resources.0.factory.CreateWicBitmapRenderTarget(
                        bitmap,
                        &target_properties(self.dpi, RenderMode::Cpu),
                    )?
                };
                (
                    RenderBackend::new(&self.resources, target, None, None)?,
                    RenderMode::Cpu,
                    None,
                )
            }
        };
        self.backend = backend;
        self.mode = mode;
        self.fallback_reason = reason.or(fallback);
        Ok(())
    }

    /// Device loss can replay the callback. Keep application mutations outside paint.
    pub fn draw(&mut self, mut draw_fn: impl FnMut(&mut DrawCtx<'_>) -> Result<()>) -> Result<()> {
        let _timing = crate::diagnostics::span("render.frame");
        let mut recreated = None;
        loop {
            match self.draw_once(&mut draw_fn) {
                Err(error) => {
                    let Some(loss) = frame_device_loss(&error).cloned() else {
                        return Err(error);
                    };
                    if self.mode == RenderMode::Cpu && recreated == Some(RenderMode::Cpu) {
                        return Err(error);
                    }
                    let first = if recreated != Some(self.mode)
                        && (loss.code() == D2DERR_RECREATE_TARGET || self.mode == RenderMode::Cpu)
                    {
                        recreated = Some(self.mode);
                        self.mode
                    } else {
                        self.mode.fallback()
                    };
                    self.rebuild_from(first, Some(loss))?;
                }
                result => return result,
            }
        }
    }

    fn draw_once(
        &mut self,
        draw_fn: &mut impl FnMut(&mut DrawCtx<'_>) -> Result<()>,
    ) -> Result<()> {
        unsafe {
            self.backend.target.BeginDraw();
        }
        let mut ctx = DrawCtx {
            target: &self.backend.target,
            brush: &self.backend.brush,
            resources: &self.resources,
            app_icons: &self.backend.app_icons,
            dpi: self.dpi,
            draw_stack: std::mem::take(&mut self.draw_stack),
            error: None,
        };
        let drawing = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| draw_fn(&mut ctx)))
            .unwrap_or_else(|payload| Err(callback_panic(payload)));
        let finished = ctx.finish(drawing.is_err());
        self.draw_stack = std::mem::take(&mut ctx.draw_stack);
        let drawing = crate::error::merge_results(drawing, finished);
        let timing = crate::diagnostics::span("render.end_draw");
        let ended = unsafe { self.backend.target.EndDraw(None, None) };
        drop(timing);
        match (drawing, ended) {
            (Ok(()), Ok(())) => self.backend.present().map_err(D2dError::from),
            (Err(error), Ok(())) => Err(error),
            (Ok(()), Err(error)) => Err(error.into()),
            (Err(drawing), Err(end_draw)) => Err(D2dError::Frame {
                drawing: Box::new(drawing),
                end_draw,
            }),
        }
    }

    pub fn save_png(&self, path: impl AsRef<Path>) -> Result<()> {
        let SurfaceKind::Offscreen {
            bitmap,
            width,
            height,
        } = &self.kind
        else {
            return Err(D2dError::NotOffscreen);
        };
        let path = wide_units(path.as_ref().as_os_str().encode_wide())?;
        unsafe {
            let stream = self.resources.0.wic.CreateStream()?;
            stream.InitializeFromFilename(PCWSTR(path.as_ptr()), GENERIC_WRITE.0)?;
            let encoder = self
                .resources
                .0
                .wic
                .CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
            encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
            let mut frame = None;
            let mut options = None;
            encoder.CreateNewFrame(&mut frame, &mut options)?;
            let frame = frame.ok_or(D2dError::MissingEncoderFrame)?;
            frame.Initialize(options.as_ref())?;
            frame.SetSize(*width, *height)?;
            frame.SetResolution(self.dpi as f64, self.dpi as f64)?;
            let mut format = GUID_WICPixelFormat24bppBGR;
            frame.SetPixelFormat(&mut format)?;
            let converted = WICConvertBitmapSource(&format, bitmap)?;
            frame.WriteSource(&converted, std::ptr::null())?;
            frame.Commit()?;
            encoder.Commit()?;
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn read_pixel(&self, x: u32, y: u32) -> Result<[u8; 4]> {
        let SurfaceKind::Offscreen { bitmap, .. } = &self.kind else {
            return Err(D2dError::NotOffscreen);
        };
        let mut px = [0u8; 4];
        let rect = WICRect {
            X: x as i32,
            Y: y as i32,
            Width: 1,
            Height: 1,
        };
        unsafe {
            bitmap.CopyPixels(&rect, 4, &mut px)?;
        }
        Ok(px)
    }
}

pub fn render_offscreen_png(
    width: u32,
    height: u32,
    dpi: f32,
    path: impl AsRef<Path>,
    draw_fn: impl FnMut(&mut DrawCtx<'_>) -> Result<()>,
) -> Result<()> {
    let resources = D2dResources::new()?;
    let mut surface = RenderSurface::offscreen(&resources, width, height, dpi)?;
    surface.draw(draw_fn)?;
    surface.save_png(path)
}

fn validate_surface(width: u32, height: u32, dpi: f32) -> Result<()> {
    if width == 0 || height == 0 || !dpi.is_finite() || dpi <= 0.0 {
        return Err(D2dError::InvalidSurfaceSize);
    }
    Ok(())
}

fn target_properties(dpi: f32, mode: RenderMode) -> D2D1_RENDER_TARGET_PROPERTIES {
    D2D1_RENDER_TARGET_PROPERTIES {
        r#type: match mode {
            RenderMode::Hardware | RenderMode::Warp => D2D1_RENDER_TARGET_TYPE_HARDWARE,
            RenderMode::Cpu => D2D1_RENDER_TARGET_TYPE_SOFTWARE,
        },
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_IGNORE,
        },
        dpiX: dpi,
        dpiY: dpi,
        usage: D2D1_RENDER_TARGET_USAGE_NONE,
        minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
    }
}

fn hwnd_target(
    resources: &D2dResources,
    hwnd: HWND,
    width: u32,
    height: u32,
    dpi: f32,
    mode: RenderMode,
) -> windows::core::Result<ID2D1RenderTarget> {
    unsafe {
        resources
            .0
            .factory
            .CreateHwndRenderTarget(
                &target_properties(dpi, mode),
                &D2D1_HWND_RENDER_TARGET_PROPERTIES {
                    hwnd,
                    pixelSize: D2D_SIZE_U { width, height },
                    presentOptions: D2D1_PRESENT_OPTIONS_IMMEDIATELY,
                },
            )?
            .cast()
    }
}

fn device_lost(error: &windows::core::Error) -> bool {
    matches!(
        error.code(),
        D2DERR_RECREATE_TARGET
            | DXGI_ERROR_DEVICE_REMOVED
            | DXGI_ERROR_DEVICE_RESET
            | DXGI_ERROR_DEVICE_HUNG
    )
}

fn frame_device_loss(error: &D2dError) -> Option<&windows::core::Error> {
    match error {
        D2dError::Windows(error) if device_lost(error) => Some(error),
        D2dError::Frame { drawing, end_draw } if device_lost(end_draw) => {
            frame_device_loss(drawing)?;
            Some(end_draw)
        }
        D2dError::Cleanup { primary, cleanup } => {
            frame_device_loss(primary)?;
            frame_device_loss(cleanup)
        }
        _ => None,
    }
}

fn window_backend(
    resources: &D2dResources,
    hwnd: HWND,
    width: u32,
    height: u32,
    dpi: f32,
    first: RenderMode,
) -> Result<(RenderBackend, RenderMode, Option<windows::core::Error>)> {
    select_backend(first, |mode| match mode {
        RenderMode::Hardware | RenderMode::Warp => gpu_backend(
            resources,
            hwnd,
            width,
            height,
            dpi,
            match mode {
                RenderMode::Hardware => D3D_DRIVER_TYPE_HARDWARE,
                RenderMode::Warp => D3D_DRIVER_TYPE_WARP,
                RenderMode::Cpu => unreachable!(),
            },
        ),
        RenderMode::Cpu => {
            let target = hwnd_target(resources, hwnd, width, height, dpi, mode)?;
            Ok((RenderBackend::new(resources, target, None, None)?, mode))
        }
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DxgiAdapterInfo {
    pub name: String,
    pub software: bool,
    pub dedicated_video_memory: usize,
}

pub fn enumerate_dxgi_adapters() -> Vec<DxgiAdapterInfo> {
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return Vec::new();
    };
    let mut adapters = Vec::new();
    let mut index = 0;
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(index) } {
        if let Ok(desc) = unsafe { adapter.GetDesc1() } {
            let end = desc
                .Description
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(desc.Description.len());
            let name = String::from_utf16_lossy(&desc.Description[..end]);
            let software = desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0;
            adapters.push(DxgiAdapterInfo {
                name,
                software,
                dedicated_video_memory: desc.DedicatedVideoMemory,
            });
        }
        index += 1;
    }
    adapters
}

fn gpu_unavailable(error: &windows::core::Error) -> bool {
    device_lost(error)
        || matches!(
            error.code(),
            DXGI_ERROR_UNSUPPORTED
                | DXGI_ERROR_NOT_CURRENTLY_AVAILABLE
                | DXGI_ERROR_NOT_FOUND
                | windows::Win32::Foundation::E_NOINTERFACE
        )
}

fn select_backend<T>(
    first: RenderMode,
    mut create: impl FnMut(RenderMode) -> Result<(T, RenderMode)>,
) -> Result<(T, RenderMode, Option<windows::core::Error>)> {
    let mut reason = None;
    for &mode in first.candidates() {
        match create(mode) {
            Ok((backend, actual_mode)) => return Ok((backend, actual_mode, reason)),
            Err(D2dError::Windows(software)) if mode == RenderMode::Cpu => {
                return Err(match reason {
                    Some(default) => D2dError::RenderTarget { default, software },
                    None => D2dError::Windows(software),
                });
            }
            Err(D2dError::Windows(error)) if gpu_unavailable(&error) => reason = Some(error),
            Err(error) => return Err(error),
        }
    }
    unreachable!("every backend sequence ends with CPU")
}

unsafe fn create_d3d11_device(
    adapter: Option<&IDXGIAdapter>,
    driver: D3D_DRIVER_TYPE,
) -> windows::core::Result<ID3D11Device> {
    const LEVELS_11_1: [windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL; 7] = [
        D3D_FEATURE_LEVEL_11_1,
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_10_0,
        D3D_FEATURE_LEVEL_9_3,
        D3D_FEATURE_LEVEL_9_2,
        D3D_FEATURE_LEVEL_9_1,
    ];
    let try_create = |levels: &[windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL]| -> windows::core::Result<ID3D11Device> {
        unsafe {
            let mut device = None;
            D3D11CreateDevice(
                adapter,
                driver,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )?;
            Ok(device.expect("D3D11CreateDevice succeeded"))
        }
    };
    match try_create(&LEVELS_11_1) {
        Ok(device) => Ok(device),
        Err(error) if error.code() == windows::Win32::Foundation::E_INVALIDARG => {
            try_create(&LEVELS_11_1[1..])
        }
        Err(error) => Err(error),
    }
}

unsafe fn hardware_d3d11_device() -> windows::core::Result<ID3D11Device> {
    let mut last_error = None;
    if let Ok(factory) = unsafe { CreateDXGIFactory1::<IDXGIFactory1>() } {
        let mut candidates: Vec<(usize, IDXGIAdapter1)> = Vec::new();
        let mut index = 0;
        while let Ok(adapter) = unsafe { factory.EnumAdapters1(index) } {
            if let Ok(desc) = unsafe { adapter.GetDesc1() }
                && desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0
            {
                candidates.push((desc.DedicatedVideoMemory, adapter));
            }
            index += 1;
        }
        candidates.sort_by_key(|b| std::cmp::Reverse(b.0));
        for (_, adapter) in candidates {
            let base: IDXGIAdapter = adapter.cast()?;
            match unsafe { create_d3d11_device(Some(&base), D3D_DRIVER_TYPE_UNKNOWN) } {
                Ok(device) => return Ok(device),
                Err(error) => last_error = Some(error),
            }
        }
    }
    match unsafe { create_d3d11_device(None, D3D_DRIVER_TYPE_HARDWARE) } {
        Ok(device) => Ok(device),
        Err(error) => Err(last_error.unwrap_or(error)),
    }
}

fn gpu_backend(
    resources: &D2dResources,
    hwnd: HWND,
    width: u32,
    height: u32,
    dpi: f32,
    driver: D3D_DRIVER_TYPE,
) -> Result<(RenderBackend, RenderMode)> {
    unsafe {
        let device = if driver == D3D_DRIVER_TYPE_HARDWARE {
            hardware_d3d11_device()?
        } else {
            create_d3d11_device(None, driver)?
        };
        let dxgi: IDXGIDevice = device.cast()?;
        dxgi.cast::<IDXGIDevice1>()?.SetMaximumFrameLatency(1)?;
        let dxgi_device3 = dxgi.cast::<IDXGIDevice3>().ok();
        let adapter = dxgi.GetAdapter()?;
        let description = adapter.cast::<IDXGIAdapter1>()?.GetDesc1()?;
        let actual_mode = if description.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
            RenderMode::Warp
        } else {
            RenderMode::Hardware
        };
        let factory: IDXGIFactory2 = adapter.GetParent()?;
        // Blit chains permit transactional replacement on the same HWND.
        let swap_chain = factory.CreateSwapChainForHwnd(
            &device,
            hwnd,
            &DXGI_SWAP_CHAIN_DESC1 {
                Width: width,
                Height: height,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                SwapEffect: DXGI_SWAP_EFFECT_DISCARD,
                ..Default::default()
            },
            None,
            None,
        )?;
        factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER)?;
        let d2d_device = resources.0.factory.CreateDevice(&dxgi)?;
        let context = d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
        bind_swap_chain(&context, &swap_chain, dpi)?;
        context.SetDpi(dpi, dpi);
        Ok((
            RenderBackend::new(resources, context.cast()?, Some(swap_chain), dxgi_device3)?,
            actual_mode,
        ))
    }
}

fn bind_swap_chain(
    context: &ID2D1DeviceContext,
    swap_chain: &IDXGISwapChain1,
    dpi: f32,
) -> windows::core::Result<()> {
    unsafe {
        let surface: IDXGISurface = swap_chain.GetBuffer(0)?;
        let bitmap = context.CreateBitmapFromDxgiSurface(
            &surface,
            Some(&D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_IGNORE,
                },
                dpiX: dpi,
                dpiY: dpi,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                ..Default::default()
            }),
        )?;
        context.SetTarget(&bitmap);
    }
    Ok(())
}

fn prepare_target(
    resources: &D2dResources,
    target: &ID2D1RenderTarget,
) -> Result<ID2D1SolidColorBrush> {
    unsafe {
        target.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE);
        target.SetTextRenderingParams(&resources.0.text_rendering);
        Ok(target.CreateSolidColorBrush(&theme::INK.to_d2d(), None)?)
    }
}

pub(crate) fn callback_panic(payload: Box<dyn std::any::Any + Send>) -> D2dError {
    let message = if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_owned()
    } else {
        "non-string panic payload".to_owned()
    };
    D2dError::CallbackPanic(message)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DrawStackEntry {
    Clip,
    Opacity,
}

pub struct DrawCtx<'a> {
    pub(crate) target: &'a ID2D1RenderTarget,
    pub(crate) brush: &'a ID2D1SolidColorBrush,
    pub(crate) resources: &'a D2dResources,
    app_icons: &'a RefCell<HashMap<String, ID2D1Bitmap>>,
    dpi: f32,
    draw_stack: Vec<DrawStackEntry>,
    error: Option<D2dError>,
}

impl DrawCtx<'_> {
    /// Bridges fallible drawing into the unit-returning WindowHandler::paint.
    /// Errors are returned by the enclosing frame / run_window.
    pub fn try_draw(&mut self, draw: impl FnOnce(&mut Self) -> Result<()>) {
        if self.error.is_none() {
            self.error = draw(self).err();
        }
    }

    fn finish(&mut self, drawing_failed: bool) -> Result<()> {
        // Failed draws can return before their matching pops.
        let unbalanced = !drawing_failed && !self.draw_stack.is_empty();
        while let Some(entry) = self.draw_stack.pop() {
            unsafe {
                match entry {
                    DrawStackEntry::Clip => self.target.PopAxisAlignedClip(),
                    DrawStackEntry::Opacity => self.target.PopLayer(),
                }
            }
        }
        match self.error.take() {
            Some(error) => Err(error),
            None if unbalanced => Err(D2dError::UnbalancedClips),
            None => Ok(()),
        }
    }

    pub(crate) fn set_color(&self, color: Color) {
        unsafe {
            self.brush.SetColor(&color.to_d2d());
        }
    }

    pub fn clear(&mut self, color: Color) {
        unsafe {
            self.target.Clear(Some(&color.to_d2d()));
        }
    }

    pub fn fill_rect(&mut self, rect: Rect, color: Color) {
        self.set_color(color);
        unsafe {
            self.target.FillRectangle(&native_rect(rect), self.brush);
        }
    }

    pub fn draw_app_icon(
        &mut self,
        key: &str,
        width: u32,
        height: u32,
        bgra: &[u8],
        rect: Rect,
    ) -> Result<()> {
        const MAX_APP_ICON_CACHE: usize = 256;
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
            .unwrap_or(0);
        if width == 0
            || height == 0
            || bgra.len() != expected
            || rect.width <= 0.0
            || rect.height <= 0.0
        {
            return Ok(());
        }
        let bitmap = {
            let cache = self.app_icons.borrow();
            cache.get(key).cloned()
        };
        let bitmap = match bitmap {
            Some(existing) => existing,
            None => {
                let props = D2D1_BITMAP_PROPERTIES {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                };
                let created = unsafe {
                    self.target.CreateBitmap(
                        D2D_SIZE_U { width, height },
                        Some(bgra.as_ptr().cast()),
                        width * 4,
                        &props,
                    )?
                };
                let mut cache = self.app_icons.borrow_mut();
                if cache.len() >= MAX_APP_ICON_CACHE {
                    cache.clear();
                }
                cache.insert(key.to_owned(), created.clone());
                created
            }
        };
        let scale = (rect.width / width as f32).min(rect.height / height as f32);
        let draw_w = width as f32 * scale;
        let draw_h = height as f32 * scale;
        let dest = Rect::new(
            rect.x + (rect.width - draw_w) * 0.5,
            rect.y + (rect.height - draw_h) * 0.5,
            draw_w,
            draw_h,
        );
        let brush_props = D2D1_BITMAP_BRUSH_PROPERTIES {
            extendModeX: D2D1_EXTEND_MODE_CLAMP,
            extendModeY: D2D1_EXTEND_MODE_CLAMP,
            interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
        };
        let brush = unsafe {
            self.target
                .CreateBitmapBrush(&bitmap, Some(&brush_props), None)?
        };
        let transform = windows_numerics::Matrix3x2 {
            M11: scale,
            M22: scale,
            M31: dest.x,
            M32: dest.y,
            ..windows_numerics::Matrix3x2::default()
        };
        unsafe {
            brush.SetTransform(&transform);
            let radius = (draw_w.min(draw_h) * 0.2).clamp(2.0, 5.0);
            self.target.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: native_rect(dest),
                    radiusX: radius,
                    radiusY: radius,
                },
                &brush,
            );
        }
        Ok(())
    }
    pub fn stroke_rect(&mut self, rect: Rect, color: Color, width: f32) {
        self.set_color(color);
        unsafe {
            self.target
                .DrawRectangle(&native_rect(rect), self.brush, width, None);
        }
    }
    pub fn fill_rounded_rect(&mut self, rect: Rect, radius: f32, color: Color) {
        self.set_color(color);
        unsafe {
            self.target
                .FillRoundedRectangle(&rounded(rect, radius), self.brush);
        }
    }
    pub fn stroke_rounded_rect(&mut self, rect: Rect, radius: f32, color: Color, width: f32) {
        self.set_color(color);
        unsafe {
            self.target
                .DrawRoundedRectangle(&rounded(rect, radius), self.brush, width, None);
        }
    }

    /// One physical pixel, even at fractional monitor scaling.
    pub fn draw_hline(&mut self, x1: f32, x2: f32, y: f32, color: Color) {
        let scale = self.dpi / 96.0;
        let y = ((y * scale).floor() + 0.5) / scale;
        self.line(
            Point::new((x1 * scale).round() / scale, y),
            Point::new((x2 * scale).round() / scale, y),
            color,
            1.0 / scale,
        );
    }
    pub fn draw_vline(&mut self, x: f32, y1: f32, y2: f32, color: Color) {
        let scale = self.dpi / 96.0;
        let x = ((x * scale).floor() + 0.5) / scale;
        self.line(
            Point::new(x, (y1 * scale).round() / scale),
            Point::new(x, (y2 * scale).round() / scale),
            color,
            1.0 / scale,
        );
    }

    pub fn line(&mut self, from: Point, to: Point, color: Color, width: f32) {
        self.set_color(color);
        unsafe {
            self.target
                .DrawLine(vector(from), vector(to), self.brush, width, None);
        }
    }

    pub fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32, color: Color) {
        self.set_color(color);
        unsafe {
            self.target.FillEllipse(
                &D2D1_ELLIPSE {
                    point: Vector2::new(cx, cy),
                    radiusX: radius,
                    radiusY: radius,
                },
                self.brush,
            );
        }
    }

    pub fn draw_text(
        &mut self,
        text: &str,
        rect: Rect,
        style: TextStyle,
        color: Color,
        align: TextAlign,
    ) -> Result<()> {
        let layout = self
            .resources
            .cached_text_layout(text, style, rect.size(), align)?;
        self.set_color(color);
        unsafe {
            self.target.DrawTextLayout(
                Vector2::new(rect.x, rect.y),
                &layout,
                self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
            );
        }
        Ok(())
    }

    /// Intrinsic, unwrapped width including trailing whitespace.
    pub fn measure_text(&self, text: &str, style: TextStyle) -> Result<(f32, f32)> {
        let style = TextStyle {
            wrap: TextWrap::Ellipsis,
            ..style
        };
        let layout = self.resources.cached_text_layout(
            text,
            style,
            Size::new(f32::MAX, f32::MAX),
            TextAlign::Left,
        )?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe {
            layout.GetMetrics(&mut metrics)?;
        }
        Ok((metrics.widthIncludingTrailingWhitespace, metrics.height))
    }

    pub fn measure_wrapped_text(&self, text: &str, style: TextStyle, width: f32) -> Result<Size> {
        let layout = self.resources.cached_text_layout(
            text,
            style.wrapped(),
            Size::new(width, f32::MAX),
            TextAlign::Center,
        )?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe {
            layout.GetMetrics(&mut metrics)?;
        }
        Ok(Size::new(
            metrics.widthIncludingTrailingWhitespace,
            metrics.height,
        ))
    }

    pub fn push_clip(&mut self, rect: Rect) {
        unsafe {
            self.target
                .PushAxisAlignedClip(&native_rect(rect), D2D1_ANTIALIAS_MODE_ALIASED);
        }
        self.draw_stack.push(DrawStackEntry::Clip);
    }
    pub fn pop_clip(&mut self) -> Result<()> {
        if self.draw_stack.last() != Some(&DrawStackEntry::Clip) {
            return Err(D2dError::UnbalancedClips);
        }
        unsafe {
            self.target.PopAxisAlignedClip();
        }
        self.draw_stack.pop();
        Ok(())
    }

    pub(crate) fn push_opacity(&mut self, bounds: Rect, opacity: f32) {
        let parameters = D2D1_LAYER_PARAMETERS {
            contentBounds: native_rect(bounds),
            maskTransform: windows_numerics::Matrix3x2::identity(),
            opacity,
            ..Default::default()
        };
        unsafe {
            self.target.PushLayer(&parameters, None);
        }
        self.draw_stack.push(DrawStackEntry::Opacity);
    }
    pub(crate) fn pop_opacity(&mut self) -> Result<()> {
        if self.draw_stack.last() != Some(&DrawStackEntry::Opacity) {
            return Err(D2dError::UnbalancedClips);
        }
        unsafe {
            self.target.PopLayer();
        }
        self.draw_stack.pop();
        Ok(())
    }
    pub fn draw_pill(&mut self, rect: Rect, bg: Color, border: Color, radius: f32) {
        self.fill_rounded_rect(rect, radius, bg);
        self.stroke_rounded_rect(rect.inset(0.5), (radius - 0.5).max(0.0), border, 1.0);
    }
    pub fn draw_selected_indicator(&mut self, rect: Rect) {
        self.fill_rect(rect.split_left(2.0).0, theme::INK);
    }
    pub fn draw_shadow(&mut self, rect: Rect, radius: f32, elevation: Elevation) {
        for layer in elevation.layers().iter().rev() {
            self.draw_shadow_layer(
                rect,
                radius,
                ThemeShadow {
                    offset_y: layer.offset_y,
                    blur: layer.blur,
                    spread: 0.0,
                    color: theme::SHADOW_COLOR.with_alpha(layer.alpha),
                },
            );
        }
    }

    pub fn draw_theme_shadow(&mut self, rect: Rect, radius: f32, layers: &[ThemeShadow]) {
        for &layer in layers.iter().rev() {
            self.draw_shadow_layer(rect, radius, layer);
        }
    }

    fn draw_shadow_layer(&mut self, rect: Rect, radius: f32, layer: ThemeShadow) {
        let silhouette = |spread| {
            Rect::new(
                rect.x - spread,
                rect.y + layer.offset_y - spread,
                rect.width + spread * 2.0,
                rect.height + spread * 2.0,
            )
        };
        if layer.blur == 0.0 {
            self.fill_rounded_rect(silhouette(layer.spread), radius + layer.spread, layer.color);
            return;
        }
        const STEPS: u32 = 16;
        // Nested silhouettes approximate a Gaussian; paint the surface over its shadow.
        for step in (0..STEPS).rev() {
            let t = (step as f32 + 0.5) / STEPS as f32;
            let spread = layer.spread + layer.blur * t * 0.5;
            let weight = (-4.5 * t * t).exp();
            let alpha = 1.0 - (1.0 - layer.color.a).powf(weight / (STEPS as f32 * 0.4166));
            self.fill_rounded_rect(
                silhouette(spread),
                radius + spread,
                layer.color.with_alpha(alpha),
            );
        }
    }
}

pub(crate) fn native_rect(rect: Rect) -> D2D_RECT_F {
    D2D_RECT_F {
        left: rect.x,
        top: rect.y,
        right: rect.right(),
        bottom: rect.bottom(),
    }
}
fn rounded(rect: Rect, radius: f32) -> D2D1_ROUNDED_RECT {
    let radius = radius.min(rect.width.min(rect.height) / 2.0).max(0.0);
    D2D1_ROUNDED_RECT {
        rect: native_rect(rect),
        radiusX: radius,
        radiusY: radius,
    }
}
pub(crate) fn vector(point: Point) -> Vector2 {
    Vector2::new(point.x, point.y)
}

mod text_editor;
pub use text_editor::{TextEditorAppearance, TextEditorLayout};

#[cfg(test)]
mod tests;

#[cfg(test)]
mod mica_tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::*;

    #[test]
    fn layouts_are_reused_without_sharing_editor_mutations() -> Result<()> {
        let resources = D2dResources::new()?;
        let style = TextStyle::default();
        let size = Size::new(180.0, 24.0);
        let a = resources.cached_text_layout("cache", style, size, TextAlign::Left)?;
        let b = resources.cached_text_layout("cache", style, size, TextAlign::Left)?;
        assert_eq!(a.as_raw(), b.as_raw());
        let fresh = resources.text_layout("cache", style, size, TextAlign::Left)?;
        assert_ne!(a.as_raw(), fresh.as_raw());
        unsafe {
            fresh.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
        }
        assert_eq!(unsafe { a.GetWordWrapping() }, DWRITE_WORD_WRAPPING_NO_WRAP);
        for (style, size, align) in [
            (style.wrapped(), size, TextAlign::Left),
            (style, Size::new(181.0, 24.0), TextAlign::Left),
            (style, Size::new(180.0, 25.0), TextAlign::Left),
            (style, size, TextAlign::Right),
            (
                TextStyle::mono(13.0, FontWeight::Regular),
                size,
                TextAlign::Left,
            ),
        ] {
            let other = resources.cached_text_layout("cache", style, size, align)?;
            assert_ne!(a.as_raw(), other.as_raw());
        }
        let icon = TextStyle {
            family: FontFamily::Icons,
            size: 12.0,
            ..style
        };
        let small = resources.cached_text_layout("\u{e721}", icon, size, TextAlign::Center)?;
        let large = resources.cached_text_layout(
            "\u{e721}",
            TextStyle { size: 20.0, ..icon },
            size,
            TextAlign::Center,
        )?;
        assert_ne!(small.as_raw(), large.as_raw());
        let mut font_size = 0.0;
        unsafe {
            small.GetFontSize(0, &mut font_size, None)?;
        }
        assert_eq!(font_size, 12.0);
        Ok(())
    }

    #[test]
    fn layout_cache_is_bounded_and_skips_large_documents() -> Result<()> {
        let resources = D2dResources::new()?;
        let style = TextStyle::default();
        let size = Size::new(160.0, 24.0);
        let first = resources.cached_text_layout("0", style, size, TextAlign::Left)?;
        for i in 1..=TEXT_LAYOUT_CAPACITY {
            resources.cached_text_layout(&i.to_string(), style, size, TextAlign::Left)?;
        }
        assert_eq!(
            resources.0.layouts.borrow().order.len(),
            TEXT_LAYOUT_CAPACITY
        );
        let evicted = resources.cached_text_layout("0", style, size, TextAlign::Left)?;
        assert_ne!(first.as_raw(), evicted.as_raw());
        let text = "x".repeat(MAX_CACHED_TEXT_BYTES + 1);
        let a = resources.cached_text_layout(&text, style, size, TextAlign::Left)?;
        let b = resources.cached_text_layout(&text, style, size, TextAlign::Left)?;
        assert_ne!(a.as_raw(), b.as_raw());
        assert_eq!(
            resources.0.layouts.borrow().order.len(),
            TEXT_LAYOUT_CAPACITY
        );
        Ok(())
    }

    #[test]
    fn layout_cache_evicts_by_total_text_bytes_and_removes_empty_buckets() -> Result<()> {
        let resources = D2dResources::new()?;
        for i in 0..100 {
            let text = format!("{i:04}{}", "界".repeat(1000));
            resources.cached_text_layout(
                &text,
                TextStyle::default(),
                Size::new(160.0 + i as f32, 24.0),
                TextAlign::Left,
            )?;
            let cache = resources.0.layouts.borrow();
            assert!(cache.text_bytes <= TEXT_LAYOUT_BYTE_BUDGET);
            assert_eq!(
                cache.text_bytes,
                cache.order.iter().map(|(_, s)| s.len()).sum::<usize>()
            );
            assert_eq!(cache.entries.len(), cache.order.len());
        }
        assert!(resources.0.layouts.borrow().order.len() < TEXT_LAYOUT_CAPACITY);
        Ok(())
    }

    #[test]
    fn startup_fallback_only_handles_unavailable_devices() -> Result<()> {
        for start in [RenderMode::Hardware, RenderMode::Warp, RenderMode::Cpu] {
            let mut attempts = Vec::new();
            let (_, mode, reason) = select_backend(start, |mode| {
                attempts.push(mode);
                if mode == RenderMode::Cpu {
                    Ok(((), mode))
                } else {
                    Err(windows::core::Error::from_hresult(DXGI_ERROR_UNSUPPORTED).into())
                }
            })?;
            assert_eq!(attempts, start.candidates());
            assert_eq!(mode, RenderMode::Cpu);
            assert_eq!(reason.is_some(), start != RenderMode::Cpu);
        }
        for code in [
            windows::Win32::Foundation::E_INVALIDARG,
            windows::Win32::Foundation::E_OUTOFMEMORY,
            windows::Win32::Foundation::E_ACCESSDENIED,
        ] {
            let mut attempts = 0;
            let result = select_backend::<()>(RenderMode::Hardware, |_| {
                attempts += 1;
                Err(windows::core::Error::from_hresult(code).into())
            });
            assert_eq!(attempts, 1);
            assert!(matches!(result, Err(D2dError::Windows(error)) if error.code() == code));
        }
        Ok(())
    }

    #[test]
    fn failed_cpu_startup_reports_both_backend_errors() {
        let result = select_backend::<()>(RenderMode::Warp, |mode| {
            Err(
                windows::core::Error::from_hresult(if mode == RenderMode::Warp {
                    DXGI_ERROR_UNSUPPORTED
                } else {
                    windows::Win32::Foundation::E_OUTOFMEMORY
                })
                .into(),
            )
        });
        assert!(
            matches!(result, Err(D2dError::RenderTarget { default, software })
            if default.code() == DXGI_ERROR_UNSUPPORTED
                && software.code() == windows::Win32::Foundation::E_OUTOFMEMORY)
        );
    }

    #[test]
    fn compound_device_errors_do_not_mask_application_errors() {
        let loss = || windows::core::Error::from_hresult(DXGI_ERROR_DEVICE_REMOVED);
        let error = D2dError::Frame {
            drawing: Box::new(D2dError::Windows(loss())),
            end_draw: loss(),
        };
        assert!(frame_device_loss(&error).is_some());
        let error = D2dError::Frame {
            drawing: Box::new(D2dError::InteriorNul),
            end_draw: loss(),
        };
        assert!(frame_device_loss(&error).is_none());
    }

    #[test]
    fn independent_callback_errors_are_both_reported() -> Result<()> {
        let resources = D2dResources::new()?;
        let mut surface = RenderSurface::offscreen(&resources, 16, 16, 96.0)?;
        let result = surface.draw(|ctx| {
            ctx.try_draw(|_| Err(D2dError::UnsupportedTextStyle));
            Err(D2dError::InteriorNul)
        });
        assert!(matches!(result, Err(D2dError::Cleanup { primary, cleanup })
            if matches!(*primary, D2dError::InteriorNul)
                && matches!(*cleanup, D2dError::UnsupportedTextStyle)));
        Ok(())
    }

    #[test]
    fn mono_layouts_have_tabular_figures_at_every_design_size() -> Result<()> {
        let resources = D2dResources::new()?;
        for &size in TEXT_SIZES {
            let layout = resources.text_layout(
                "0123456789",
                TextStyle::mono(size, FontWeight::Regular),
                Size::new(300.0, 40.0),
                TextAlign::Left,
            )?;
            let mut typography = None;
            unsafe {
                layout.GetTypography(0, &mut typography, None)?;
                let typography = typography.expect("tnum on the entire layout");
                assert_eq!(typography.GetFontFeatureCount(), 1);
                let feature = typography.GetFontFeature(0)?;
                assert_eq!(feature.nameTag, DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES);
                assert_eq!(feature.parameter, 1);
            }
        }
        Ok(())
    }

    #[test]
    fn fallback_order_and_device_loss_classification_are_explicit() {
        assert_eq!(
            RenderMode::Hardware.candidates(),
            &[RenderMode::Hardware, RenderMode::Warp, RenderMode::Cpu]
        );
        assert_eq!(
            RenderMode::Warp.candidates(),
            &[RenderMode::Warp, RenderMode::Cpu]
        );
        assert_eq!(RenderMode::Cpu.candidates(), &[RenderMode::Cpu]);
        for code in [
            D2DERR_RECREATE_TARGET,
            DXGI_ERROR_DEVICE_REMOVED,
            DXGI_ERROR_DEVICE_RESET,
            DXGI_ERROR_DEVICE_HUNG,
        ] {
            assert!(device_lost(&windows::core::Error::from_hresult(code)));
        }
        assert!(!device_lost(&windows::core::Error::from_hresult(
            windows::Win32::Foundation::E_INVALIDARG
        )));
    }

    #[test]
    fn real_warp_resizes_degrades_to_cpu_and_can_recover() -> Result<()> {
        let resources = D2dResources::new()?;
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!("Regis render test"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                320,
                180,
                None,
                None,
                None,
                None,
            )?
        };
        let result = (|| {
            let mut surface =
                unsafe { RenderSurface::for_window(&resources, hwnd, 320, 180, 96.0)? };
            println!("automatic backend: {:?}", surface.mode());
            let losses = match surface.mode() {
                RenderMode::Hardware => 2,
                RenderMode::Warp | RenderMode::Cpu => 1,
            };
            let mut attempts = 0;
            surface.draw(|ctx| {
                attempts += 1;
                if attempts <= losses {
                    return Err(
                        windows::core::Error::from_hresult(DXGI_ERROR_DEVICE_REMOVED).into(),
                    );
                }
                ctx.clear(theme::BG_CANVAS);
                Ok(())
            })?;
            assert_eq!(attempts, losses + 1);
            assert_eq!(surface.mode(), RenderMode::Cpu);
            surface.rebuild_from(RenderMode::Warp, None)?;
            assert_eq!(surface.mode(), RenderMode::Warp);
            let mut target_losses = 0;
            surface.draw(|ctx| {
                target_losses += 1;
                if target_losses == 1 {
                    return Err(windows::core::Error::from_hresult(D2DERR_RECREATE_TARGET).into());
                }
                ctx.clear(theme::BG_CANVAS);
                Ok(())
            })?;
            assert_eq!(target_losses, 2);
            assert_eq!(surface.mode(), RenderMode::Warp);
            let original_target = surface.backend.target.clone();
            surface.resize(320, 180, 144.0)?;
            assert_eq!(surface.backend.target.as_raw(), original_target.as_raw());
            surface.draw(|ctx| {
                ctx.clear(theme::BG_CANVAS);
                Ok(())
            })?;
            surface.resize(480, 270, 144.0)?;
            assert_eq!(surface.size(), Size::new(320.0, 180.0));
            let mut calls = 0;
            surface.draw(|ctx| {
                calls += 1;
                if calls == 1 {
                    return Err(
                        windows::core::Error::from_hresult(DXGI_ERROR_DEVICE_REMOVED).into(),
                    );
                }
                ctx.clear(theme::BG_CANVAS);
                Ok(())
            })?;
            assert_eq!(calls, 2);
            assert_eq!(surface.mode(), RenderMode::Cpu);
            assert_eq!(
                surface.fallback_reason().unwrap().code(),
                DXGI_ERROR_DEVICE_REMOVED
            );
            surface.resize(640, 360, 192.0)?;
            assert_eq!(surface.size(), Size::new(320.0, 180.0));
            surface.rebuild_from(RenderMode::Warp, None)?;
            assert_eq!(surface.mode(), RenderMode::Warp);
            assert!(surface.fallback_reason().is_none());
            surface.draw(|ctx| {
                ctx.clear(theme::BG_CANVAS);
                Ok(())
            })?;
            surface.rebuild()?;
            assert_ne!(surface.mode(), RenderMode::Cpu);
            assert!(surface.fallback_reason().is_none());
            Ok(())
        })();
        unsafe {
            DestroyWindow(hwnd)?;
        }
        result
    }

    #[test]
    fn persistent_cpu_loss_is_reported_without_an_unbounded_retry() -> Result<()> {
        let resources = D2dResources::new()?;
        let mut surface = RenderSurface::offscreen(&resources, 16, 16, 96.0)?;
        let mut calls = 0;
        let result = surface.draw(|_| {
            calls += 1;
            Err(windows::core::Error::from_hresult(D2DERR_RECREATE_TARGET).into())
        });
        assert!(result.is_err());
        assert_eq!(calls, 2);
        Ok(())
    }
}
