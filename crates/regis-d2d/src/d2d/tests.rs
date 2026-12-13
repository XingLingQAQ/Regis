use super::*;
use crate::icons::IconKind;
use std::sync::atomic::{AtomicU64, Ordering};
use windows::Win32::Foundation::GENERIC_READ;

static NEXT_PNG: AtomicU64 = AtomicU64::new(1);

#[test]
fn rehearsal_button_renders_accent_border_and_selected_fill() -> Result<()> {
    use crate::{
        HitMap,
        ui::{self, HitTarget},
    };
    let resources = D2dResources::new()?;
    let mut surface = RenderSurface::offscreen(&resources, 960, 600, 96.0)?;
    for mode in [
        theme::ThemeMode::Light,
        theme::ThemeMode::Dark,
        theme::ThemeMode::HighContrast,
    ] {
        let mut state = ui::sample::workspace();
        state.theme_mode = mode;
        state.palette = theme::ThemePalette::for_mode(mode);
        state.right_open = false;
        state.rehearsing = true;
        let mut hits = HitMap::new();
        surface.draw(|ctx| ui::render(ctx, Size::new(960.0, 600.0), &state, &mut hits))?;
        let button = hits
            .regions()
            .iter()
            .find(|h| h.target == HitTarget::Rehearsal)
            .unwrap()
            .rect;
        let SurfaceKind::Offscreen { bitmap, .. } = &surface.kind else {
            unreachable!()
        };
        let mut pixels = vec![0; 960 * 600 * 4];
        unsafe {
            bitmap.CopyPixels(std::ptr::null(), 960 * 4, &mut pixels)?;
        }
        let at = |x: f32, y: f32| {
            let offset = (y as usize * 960 + x as usize) * 4;
            [pixels[offset], pixels[offset + 1], pixels[offset + 2]]
        };
        let bg = state.palette.sel;
        assert_eq!(
            at(button.x + 3.0, button.center().y),
            [
                (bg.b * 255.0).round() as u8,
                (bg.g * 255.0).round() as u8,
                (bg.r * 255.0).round() as u8
            ]
        );
        assert_eq!(
            ui::tooltip::label(&HitTarget::Rehearsal, &state).as_deref(),
            Some("演练模式已开启，点击退出")
        );
        assert_eq!(
            state.activate(HitTarget::Rehearsal),
            [ui::UiCommand::ToggleRehearsal]
        );
    }
    Ok(())
}

fn test_canvas(ctx: &mut DrawCtx<'_>) -> Result<()> {
    ctx.clear(theme::BG_CANVAS);
    ctx.draw_shadow(Rect::new(20.0, 20.0, 90.0, 50.0), 10.0, Elevation::Sm);
    ctx.fill_rounded_rect(Rect::new(20.0, 20.0, 90.0, 50.0), 10.0, theme::INK);
    ctx.draw_hline(20.0, 300.0, 80.0, theme::INK);
    ctx.draw_vline(310.0, 20.0, 150.0, theme::INK);
    ctx.draw_text(
        "Regis 注册表 123",
        Rect::new(20.0, 92.0, 220.0, 25.0),
        TextStyle::sans(14.0, FontWeight::Medium),
        Color::from_hex(0),
        TextAlign::Left,
    )?;
    ctx.draw_text(
        "HKLM\\Software",
        Rect::new(20.0, 123.0, 220.0, 22.0),
        TextStyle::mono(11.5, FontWeight::Regular),
        theme::INK_2,
        TextAlign::Left,
    )?;
    ctx.draw_icon(
        IconKind::Search,
        Rect::new(260.0, 98.0, 24.0, 24.0),
        theme::INK,
    )?;
    ctx.draw_pill(
        Rect::new(160.0, 20.0, 120.0, 26.0),
        theme::BG_CHROME,
        theme::BORDER,
        13.0,
    );
    ctx.draw_selected_indicator(Rect::new(160.0, 52.0, 120.0, 18.0));
    Ok(())
}

fn decode_png(resources: &D2dResources, path: &Path) -> Result<(u32, u32, Vec<u8>)> {
    let path = wide_units(path.as_os_str().encode_wide())?;
    unsafe {
        let decoder = resources.0.wic.CreateDecoderFromFilename(
            PCWSTR(path.as_ptr()),
            None,
            GENERIC_READ,
            WICDecodeMetadataCacheOnLoad,
        )?;
        let frame = decoder.GetFrame(0)?;
        let (mut width, mut height) = (0, 0);
        frame.GetSize(&mut width, &mut height)?;
        let source = WICConvertBitmapSource(&GUID_WICPixelFormat32bppBGRA, &frame)?;
        let mut bytes = vec![0; (width * height * 4) as usize];
        source.CopyPixels(std::ptr::null(), width * 4, &mut bytes)?;
        Ok((width, height, bytes))
    }
}

#[test]
fn real_wic_png_has_rounded_corners_crisp_lines_text_and_vectors()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let resources = D2dResources::new()?;
    for dpi in [96.0, 144.0, 192.0] {
        let scale = dpi / 96.0;
        let (width, height) = ((320.0 * scale) as u32, (180.0 * scale) as u32);
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(".validation/png");
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(format!(
            "regis-d2d-{}-{}.png",
            std::process::id(),
            NEXT_PNG.fetch_add(1, Ordering::Relaxed)
        ));
        render_offscreen_png(width, height, dpi, &path, test_canvas)?;
        let decoded = decode_png(&resources, &path);
        let encoded = std::fs::read(&path);
        std::fs::remove_file(&path)?;
        let (actual_width, actual_height, pixels) = decoded?;
        let encoded = encoded?;
        assert_eq!((actual_width, actual_height), (width, height));
        assert_eq!(&encoded[..8], b"\x89PNG\r\n\x1a\n");
        assert!(encoded.len() > 1024);
        let pixel = |x: u32, y: u32| {
            let offset = ((y * width + x) * 4) as usize;
            &pixels[offset..offset + 3]
        };
        let at = |x: f32, y: f32| pixel((x * scale) as u32, (y * scale) as u32);
        assert_eq!(at(50.0, 40.0), [27, 27, 27]);
        assert!(at(20.0, 20.0).iter().all(|&v| v > 200), "rounded corner");
        let y = (80.0 * scale) as u32;
        assert_eq!(pixel((140.0 * scale) as u32, y), [27, 27, 27]);
        assert_eq!(pixel((140.0 * scale) as u32, y - 1), [255; 3]);
        assert_eq!(pixel((140.0 * scale) as u32, y + 1), [255; 3]);
        let x = (310.0 * scale) as u32;
        assert_eq!(pixel(x, (45.0 * scale) as u32), [27, 27, 27]);
        assert_eq!(pixel(x - 1, (45.0 * scale) as u32), [255; 3]);
        assert_eq!(pixel(x + 1, (45.0 * scale) as u32), [255; 3]);
        let count_ink = |left: u32, top: u32, right: u32, bottom: u32| {
            (top..bottom)
                .flat_map(|y| (left..right).map(move |x| (x, y)))
                .filter(|&(x, y)| at(x as f32, y as f32).iter().any(|&v| v < 160))
                .count()
        };
        assert!(count_ink(20, 92, 240, 117) > 80, "DirectWrite text");
        assert!(count_ink(260, 98, 284, 122) > 20, "vector search icon");
        let cleartype_pixels = (92..117)
            .flat_map(|y| (20..240).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let c = at(x as f32, y as f32);
                c[0].abs_diff(c[2]) > 15
            })
            .count();
        assert!(
            cleartype_pixels > 10,
            "ClearType must produce subpixel coverage"
        );
    }
    Ok(())
}

#[test]
fn icon_ink_is_centered_and_unclipped_at_all_supported_dpis()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let resources = D2dResources::new()?;
    let sizes = [8.0, 10.0, 12.0, 14.0, 16.0, 20.0, 24.0, 32.0];
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join(".validation/png");
    std::fs::create_dir_all(&directory)?;
    for dpi in [96.0, 144.0, 192.0] {
        let scale = dpi / 96.0;
        let width = (640.0 * scale) as u32;
        let height = (IconKind::ALL.len() as f32 * 48.0 * scale) as u32;
        let path = directory.join(format!("icon-alignment-{}-{dpi}.png", std::process::id()));
        let mut surface = RenderSurface::offscreen(&resources, width, height, dpi)?;
        surface.draw(|ctx| {
            ctx.clear(Color::from_hex(0xffffff));
            for (row, &icon) in IconKind::ALL.iter().enumerate() {
                for (column, &size) in sizes.iter().enumerate() {
                    ctx.draw_icon(
                        icon,
                        Rect::new(
                            column as f32 * 80.0 + (80.0 - size) / 2.0,
                            row as f32 * 48.0 + (40.0 - size) / 2.0,
                            size,
                            size + 8.0,
                        ),
                        Color::from_hex(0),
                    )?;
                }
            }
            Ok(())
        })?;
        surface.save_png(&path)?;
        let (_, _, pixels) = decode_png(&resources, &path)?;
        std::fs::remove_file(path)?;
        for (row, icon) in IconKind::ALL.iter().enumerate() {
            for (column, size) in sizes.iter().enumerate() {
                let cx = (column as f32 * 80.0 + 40.0) * scale;
                let cy = (row as f32 * 48.0 + 24.0) * scale;
                let mut bounds = (width, height, 0, 0);
                for y in
                    (row as f32 * 48.0 * scale) as u32..((row + 1) as f32 * 48.0 * scale) as u32
                {
                    for x in (column as f32 * 80.0 * scale) as u32
                        ..((column + 1) as f32 * 80.0 * scale) as u32
                    {
                        let offset = ((y * width + x) * 4) as usize;
                        let luminance = (u32::from(pixels[offset]) * 114
                            + u32::from(pixels[offset + 1]) * 587
                            + u32::from(pixels[offset + 2]) * 299)
                            / 1000;
                        if luminance < 192 {
                            bounds.0 = bounds.0.min(x);
                            bounds.1 = bounds.1.min(y);
                            bounds.2 = bounds.2.max(x + 1);
                            bounds.3 = bounds.3.max(y + 1);
                        }
                    }
                }
                assert!(
                    bounds.0 < bounds.2 && bounds.1 < bounds.3,
                    "{icon:?} at {size}/{dpi}: empty"
                );
                let dx = ((bounds.0 + bounds.2) as f32 / 2.0 - cx).abs();
                let dy = ((bounds.1 + bounds.3) as f32 / 2.0 - cy).abs();
                assert!(
                    dx <= 0.5 && dy <= 0.5,
                    "{icon:?} at {size}/{dpi}: {dx}, {dy}"
                );
                let half = size * scale / 2.0 + 0.5;
                assert!(bounds.0 as f32 >= cx - half && bounds.2 as f32 <= cx + half);
                assert!(bounds.1 as f32 >= cy - half && bounds.3 as f32 <= cy + half);
            }
        }
    }
    Ok(())
}

#[test]
fn font_cache_measurement_wrapping_alignment_and_trimming() -> Result<()> {
    let resources = D2dResources::new()?;
    assert_eq!(resources.0.formats.len(), TEXT_SIZES.len() * 9 + 1);
    let mut surface = RenderSurface::offscreen(&resources, 320, 180, 96.0)?;
    surface.draw(|ctx| {
        ctx.clear(theme::BG_CANVAS);
        for (family, size, weight) in resources.0.formats.keys() {
            let style = TextStyle {
                family: *family,
                size: f32::from_bits(*size),
                weight: *weight,
                wrap: TextWrap::Ellipsis,
            };
            let (width, height) = ctx.measure_text("Regis 注册表", style)?;
            assert!(width > 15.0 && height > 8.0);
        }
        let mono = TextStyle::mono(11.5, FontWeight::Regular);
        assert!(
            (ctx.measure_text("111111", mono)?.0 - ctx.measure_text("888888", mono)?.0).abs()
                < 0.01
        );
        assert!(ctx.measure_text("a ", mono)?.0 > ctx.measure_text("a", mono)?.0);
        for (index, align) in [TextAlign::Left, TextAlign::Center, TextAlign::Right]
            .into_iter()
            .enumerate()
        {
            let layout = resources.text_layout(
                "A long line that must be trimmed",
                TextStyle::default(),
                Size::new(80.0, 30.0),
                align,
            )?;
            let mut metrics = DWRITE_TEXT_METRICS::default();
            unsafe {
                layout.GetMetrics(&mut metrics)?;
            }
            assert_eq!(metrics.lineCount, 1);
            ctx.draw_text(
                "A long line that must be trimmed",
                Rect::new(index as f32 * 100.0, 0.0, 80.0, 30.0),
                TextStyle::default(),
                theme::INK,
                align,
            )?;
        }
        let layout = resources.text_layout(
            "Regis wraps words onto multiple lines",
            TextStyle::default().wrapped(),
            Size::new(70.0, 140.0),
            TextAlign::Left,
        )?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe {
            layout.GetMetrics(&mut metrics)?;
        }
        assert!(metrics.lineCount > 1);
        ctx.draw_text(
            "Regis wraps words onto multiple lines",
            Rect::new(0.0, 35.0, 70.0, 140.0),
            TextStyle::default().wrapped(),
            theme::INK,
            TextAlign::Left,
        )?;
        Ok(())
    })
}

#[test]
fn capsule_radius_matches_css_instead_of_stretching_into_an_ellipse() {
    let rect = rounded(Rect::new(0.0, 0.0, 120.0, 20.0), 999.0);
    assert_eq!(rect.radiusX, 10.0);
    assert_eq!(rect.radiusY, 10.0);
}

#[test]
fn device_loss_replays_frame_on_software_target() -> Result<()> {
    let resources = D2dResources::new()?;
    let mut surface = RenderSurface::offscreen(&resources, 100, 100, 96.0)?;
    let mut calls = 0;
    surface.draw(|ctx| {
        calls += 1;
        if calls == 1 {
            return Err(windows::core::Error::from_hresult(D2DERR_RECREATE_TARGET).into());
        }
        ctx.clear(theme::BG_CANVAS);
        ctx.fill_circle(50.0, 50.0, 20.0, theme::INK);
        Ok(())
    })?;
    assert_eq!(calls, 2);
    assert_eq!(surface.mode(), RenderMode::Cpu);
    assert_eq!(
        surface.fallback_reason().unwrap().code(),
        D2DERR_RECREATE_TARGET
    );
    surface.resize(200, 100, 192.0)?;
    assert_eq!(surface.size(), Size::new(100.0, 50.0));
    Ok(())
}

#[test]
fn frame_errors_are_returned_and_clip_stack_is_recovered() -> Result<()> {
    let resources = D2dResources::new()?;
    let mut surface = RenderSurface::offscreen(&resources, 100, 100, 96.0)?;
    assert!(matches!(
        surface.draw(|ctx| {
            ctx.push_clip(Rect::new(0.0, 0.0, 10.0, 10.0));
            Ok(())
        }),
        Err(D2dError::UnbalancedClips)
    ));
    assert!(matches!(
        surface.draw(|ctx| ctx.pop_clip()),
        Err(D2dError::UnbalancedClips)
    ));
    assert!(matches!(
        surface.draw(|ctx| {
            ctx.try_draw(|ctx| {
                ctx.draw_text(
                    "invalid scale",
                    Rect::new(0.0, 0.0, 100.0, 20.0),
                    TextStyle::sans(99.0, FontWeight::Regular),
                    theme::INK,
                    TextAlign::Left,
                )
            });
            Ok(())
        }),
        Err(D2dError::UnsupportedTextStyle)
    ));
    surface.draw(|ctx| {
        ctx.clear(theme::BG_CANVAS);
        ctx.push_clip(Rect::new(0.0, 0.0, 10.0, 10.0));
        ctx.fill_rect(Rect::new(0.0, 0.0, 100.0, 100.0), theme::INK);
        ctx.pop_clip()
    })?;
    assert!(matches!(
        RenderSurface::offscreen(&resources, 0, 10, 96.0),
        Err(D2dError::InvalidSurfaceSize)
    ));
    assert!(matches!(
        RenderSurface::offscreen(&resources, 10, 10, f32::NAN),
        Err(D2dError::InvalidSurfaceSize)
    ));
    Ok(())
}
