#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use regis_d2d::{
        D2dResources, HitMap, IconKind, Rect, RenderSurface, Size,
        theme::{Color, ThemeMode, ThemePalette},
        ui::*,
    };
    let directory = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "artifacts/screenshots".into());
    std::fs::create_dir_all(&directory)?;
    let resources = D2dResources::new()?;
    for variant in ["light", "dark", "t0", "mcp"] {
        let mut state = sample::workspace();
        state.select_value(7);
        match variant {
            "dark" => {
                state.theme_mode = ThemeMode::Dark;
                state.palette = ThemePalette::DARK;
            }
            "mcp" => state.right_mode = RightMode::Mcp,
            "t0" => {
                state.show_danger_guard(DangerGuard {
                    request_id: 1,
                    path: "HKEY_LOCAL_MACHINE\\SAM".into(),
                    detail: "此操作将删除 SAM 键及其所有子键。".into(),
                    blocked: false,
                });
            }
            _ => {}
        }
        let mut surface = RenderSurface::offscreen(&resources, 1440, 900, 96.0)?;
        let mut hits = HitMap::new();
        surface.draw(|ctx| render(ctx, Size::new(1440.0, 900.0), &state, &mut hits))?;
        surface.save_png(std::path::Path::new(&directory).join(format!("{variant}.png")))?;
    }
    for dpi in [96.0, 144.0, 192.0] {
        let scale = dpi / 96.0;
        let mut surface = RenderSurface::offscreen(
            &resources,
            (640.0 * scale) as u32,
            (3072.0 * scale) as u32,
            dpi,
        )?;
        surface.draw(|ctx| {
            ctx.clear(Color::from_hex(0xffffff));
            for (index, &icon) in IconKind::ALL.iter().enumerate() {
                for (column, size) in [8.0, 10.0, 12.0, 14.0, 16.0, 20.0, 24.0, 32.0]
                    .iter()
                    .enumerate()
                {
                    let rect = Rect::new(
                        column as f32 * 80.0 + (80.0 - size) * 0.5,
                        index as f32 * 48.0 + (48.0 - size) * 0.5,
                        *size,
                        *size,
                    );
                    ctx.draw_icon(icon, rect, Color::from_hex(0))?;
                }
            }
            Ok(())
        })?;
        surface.save_png(std::path::Path::new(&directory).join(format!("icons-{dpi}.png")))?;
    }
    Ok(())
}

#[cfg(not(windows))]
fn main() {}
