use crate::{DrawCtx, Rect, Result, theme::Color};
use windows::Win32::Graphics::Direct2D::*;
use windows_numerics::{Matrix3x2, Vector2};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IconKind {
    BrandMark,
    Search,
    ChevronRight,
    ChevronDown,
    ChevronUp,
    Folder,
    FolderOpen,
    Key,
    Star,
    StarFilled,
    Copy,
    Lock,
    Unlock,
    Administrator,
    Shield,
    Cpu,
    History,
    Settings,
    Plus,
    Close,
    More,
    Pin,
    Refresh,
    Undo,
    Redo,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    Terminal,
    Record,
    PanelLeft,
    PanelRight,
    PanelBottom,
    Export,
    Import,
    Trash,
    Edit,
    Rename,
    Check,
    Missing,
    Unknown,
    Alert,
    Split,
    Swap,
    Filter,
    Layers,
    Wrench,
    Clipboard,
    SymbolicLink,
    Regex,
    Bytes,
    LocateFile,
    Mcp,
    Permissions,
    Remote,
    Minimize,
    Maximize,
    WindowClose,
    Restore,
    Checkbox,
    Info,
    Theme,
}

impl IconKind {
    pub const ALL: &[Self] = &[
        Self::BrandMark,
        Self::Search,
        Self::ChevronRight,
        Self::ChevronDown,
        Self::ChevronUp,
        Self::Folder,
        Self::FolderOpen,
        Self::Key,
        Self::Star,
        Self::StarFilled,
        Self::Copy,
        Self::Lock,
        Self::Unlock,
        Self::Administrator,
        Self::Shield,
        Self::Cpu,
        Self::History,
        Self::Settings,
        Self::Plus,
        Self::Close,
        Self::More,
        Self::Pin,
        Self::Refresh,
        Self::Undo,
        Self::Redo,
        Self::ArrowLeft,
        Self::ArrowRight,
        Self::ArrowUp,
        Self::Terminal,
        Self::Record,
        Self::PanelLeft,
        Self::PanelRight,
        Self::PanelBottom,
        Self::Export,
        Self::Import,
        Self::Trash,
        Self::Edit,
        Self::Rename,
        Self::Check,
        Self::Missing,
        Self::Unknown,
        Self::Alert,
        Self::Split,
        Self::Swap,
        Self::Filter,
        Self::Layers,
        Self::Wrench,
        Self::Clipboard,
        Self::SymbolicLink,
        Self::Regex,
        Self::Bytes,
        Self::LocateFile,
        Self::Mcp,
        Self::Permissions,
        Self::Remote,
        Self::Minimize,
        Self::Maximize,
        Self::WindowClose,
        Self::Restore,
        Self::Checkbox,
        Self::Info,
        Self::Theme,
    ];

    pub const fn glyph(self) -> Option<char> {
        match self {
            Self::BrandMark => None,
            Self::Search => Some('\u{E721}'),
            Self::ChevronRight => Some('\u{E76C}'),
            Self::ChevronDown => Some('\u{E70D}'),
            Self::ChevronUp => Some('\u{E70E}'),
            Self::Folder => Some('\u{E8B7}'),
            Self::FolderOpen => Some('\u{E838}'),
            Self::Key => Some('\u{E8D7}'),
            Self::Star => Some('\u{E734}'),
            Self::StarFilled => Some('\u{E735}'),
            Self::Copy => Some('\u{E8C8}'),
            Self::Lock => Some('\u{E72E}'),
            Self::Unlock => Some('\u{E785}'),
            Self::Administrator => Some('\u{E7EF}'),
            Self::Shield => Some('\u{EA18}'),
            Self::Cpu => Some('\u{E950}'),
            Self::History => Some('\u{E81C}'),
            Self::Settings => Some('\u{E713}'),
            Self::Plus => Some('\u{E710}'),
            Self::Close => Some('\u{E711}'),
            Self::More => Some('\u{E712}'),
            Self::Pin => Some('\u{E718}'),
            Self::Refresh => Some('\u{E72C}'),
            Self::Undo => Some('\u{E7A7}'),
            Self::Redo => Some('\u{E7A6}'),
            Self::ArrowLeft => Some('\u{E72B}'),
            Self::ArrowRight => Some('\u{E72A}'),
            Self::ArrowUp => Some('\u{E74A}'),
            Self::Terminal => Some('\u{E756}'),
            Self::Record => Some('\u{E7C8}'),
            Self::PanelLeft => Some('\u{E8A5}'),
            Self::PanelRight => Some('\u{E8A6}'),
            Self::PanelBottom => Some('\u{E90F}'),
            Self::Export => Some('\u{EDE1}'),
            Self::Import => Some('\u{E8B5}'),
            Self::Trash => Some('\u{E74D}'),
            Self::Edit => Some('\u{E70F}'),
            Self::Rename => Some('\u{E8AC}'),
            Self::Check => Some('\u{E73E}'),
            Self::Missing => Some('\u{E783}'),
            Self::Unknown => Some('\u{E9CE}'),
            Self::Alert => Some('\u{E7BA}'),
            Self::Split => Some('\u{E8AB}'),
            Self::Swap => Some('\u{E8AB}'),
            Self::Filter => Some('\u{E71C}'),
            Self::Layers => Some('\u{E81E}'),
            Self::Wrench => Some('\u{E90F}'),
            Self::Clipboard => Some('\u{E77F}'),
            Self::SymbolicLink => Some('\u{E71B}'),
            Self::Regex => Some('\u{E943}'),
            Self::Bytes => Some('\u{E943}'),
            Self::LocateFile => Some('\u{E8DA}'),
            Self::Mcp => Some('\u{E99A}'),
            Self::Permissions => Some('\u{E8D7}'),
            Self::Remote => Some('\u{E968}'),
            Self::Minimize => Some('\u{E921}'),
            Self::Maximize => Some('\u{E922}'),
            Self::WindowClose => Some('\u{E8BB}'),
            Self::Restore => Some('\u{E923}'),
            Self::Checkbox => Some('\u{E738}'),
            Self::Info => Some('\u{E930}'),
            Self::Theme => Some('\u{E790}'),
        }
    }

    pub fn draw(self, ctx: &mut DrawCtx<'_>, rect: Rect, color: Color) -> Result<()> {
        ctx.draw_icon(self, rect, color)
    }
}

impl DrawCtx<'_> {
    pub fn draw_icon(&mut self, icon: IconKind, rect: Rect, color: Color) -> Result<()> {
        let Some(glyph) = icon.glyph() else {
            return self.draw_brand_mark(rect, color);
        };
        let icon = self
            .resources
            .icon_layout(glyph, rect.width.min(rect.height))?;
        let center = rect.center();
        self.set_color(color);
        unsafe {
            self.target.DrawTextLayout(
                Vector2::new(center.x - icon.ink_center.x, center.y - icon.ink_center.y),
                &icon.layout,
                self.brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
        }
        Ok(())
    }

    fn linear_brush(
        &self,
        start: Vector2,
        end: Vector2,
        from: Color,
        to: Color,
    ) -> Result<ID2D1LinearGradientBrush> {
        let stops = [
            Common::D2D1_GRADIENT_STOP {
                position: 0.0,
                color: from.to_d2d(),
            },
            Common::D2D1_GRADIENT_STOP {
                position: 1.0,
                color: to.to_d2d(),
            },
        ];
        unsafe {
            let collection = self.target.CreateGradientStopCollection(
                &stops,
                D2D1_GAMMA_2_2,
                D2D1_EXTEND_MODE_CLAMP,
            )?;
            Ok(self.target.CreateLinearGradientBrush(
                &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: start,
                    endPoint: end,
                },
                None,
                &collection,
            )?)
        }
    }

    fn draw_brand_mark(&mut self, rect: Rect, _color: Color) -> Result<()> {
        let side = rect.width.min(rect.height);
        let scale = side / 20.0;
        let x = rect.x + (rect.width - side) * 0.5;
        let y = rect.y + (rect.height - side) * 0.5;

        let base_brush = self.linear_brush(
            Vector2::new(0.5, 0.5),
            Vector2::new(19.5, 19.5),
            Color::from_hex(0xFFFFFF),
            Color::from_hex(0xE9EFF5),
        )?;
        let root_brush = self.linear_brush(
            Vector2::new(3.2, 3.2),
            Vector2::new(8.8, 8.8),
            Color::from_hex(0x2E3846),
            Color::from_hex(0x141A22),
        )?;
        let branch_brush = self.linear_brush(
            Vector2::new(11.4, 4.0),
            Vector2::new(17.0, 8.0),
            Color::from_hex(0x2694F4),
            Color::from_hex(0x0055A4),
        )?;
        let leaf_brush = self.linear_brush(
            Vector2::new(11.75, 11.75),
            Vector2::new(16.65, 16.65),
            Color::from_hex(0x62D2FF),
            Color::from_hex(0x0B84E3),
        )?;

        let rounded = |l: f32, t: f32, w: f32, h: f32, r: f32| D2D1_ROUNDED_RECT {
            rect: Common::D2D_RECT_F {
                left: l,
                top: t,
                right: l + w,
                bottom: t + h,
            },
            radiusX: r,
            radiusY: r,
        };

        unsafe {
            let mut previous = Matrix3x2::identity();
            self.target.GetTransform(&mut previous);
            let transform = Matrix3x2 {
                M11: scale,
                M22: scale,
                M31: x,
                M32: y,
                ..Matrix3x2::default()
            } * previous;
            self.target.SetTransform(&transform);

            let base_rect = rounded(0.5, 0.5, 19.0, 19.0, 4.5);
            self.target.FillRoundedRectangle(&base_rect, &base_brush);
            self.set_color(Color::from_hex(0xCFD8E3));
            self.target
                .DrawRoundedRectangle(&base_rect, self.brush, 1.0, None);

            self.set_color(Color::from_hex(0x8A9EB5));
            self.target.DrawGeometry(
                self.resources.brand_geometry(),
                self.brush,
                1.45,
                self.resources.round_stroke(),
            );

            self.target
                .FillRoundedRectangle(&rounded(3.2, 3.2, 5.6, 5.6, 1.5), &root_brush);
            self.target
                .FillRoundedRectangle(&rounded(11.4, 4.0, 5.6, 4.0, 2.0), &branch_brush);
            self.target.FillEllipse(
                &D2D1_ELLIPSE {
                    point: Vector2::new(14.2, 14.2),
                    radiusX: 2.45,
                    radiusY: 2.45,
                },
                &leaf_brush,
            );

            self.target.SetTransform(&previous);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{D2dResources, RenderSurface, d2d::FontFamily, theme};

    #[test]
    fn all_design_font_glyphs_have_a_mapping() {
        const DESIGN_GLYPHS: &[u32] = &[
            0xE70D, 0xE70E, 0xE70F, 0xE710, 0xE711, 0xE712, 0xE713, 0xE718, 0xE71B, 0xE71C, 0xE721,
            0xE72A, 0xE72B, 0xE72C, 0xE72E, 0xE734, 0xE735, 0xE738, 0xE73E, 0xE74A, 0xE74D, 0xE76C,
            0xE783, 0xE785, 0xE7C8, 0xE7EF, 0xE81C, 0xE838, 0xE8A5, 0xE8AB, 0xE8AC, 0xE8B7, 0xE8BB,
            0xE8C8, 0xE8D7, 0xE8DA, 0xE90F, 0xE921, 0xE922, 0xE930, 0xE943, 0xE968, 0xE99A, 0xE9CE,
            0xEA18, 0xEDE1,
        ];
        for &code in DESIGN_GLYPHS {
            let glyph = char::from_u32(code).unwrap();
            assert!(
                IconKind::ALL.iter().any(|i| i.glyph() == Some(glyph)),
                "{code:04X}"
            );
        }
        assert_eq!(IconKind::BrandMark.glyph(), None);
    }

    #[test]
    fn every_icon_draws_with_the_system_font_and_scaled_brand_geometry() -> Result<()> {
        let resources = D2dResources::new()?;
        assert!(theme::FONT_ICONS.contains(&resources.font_family(FontFamily::Icons)));
        let mut surface = RenderSurface::offscreen(&resources, 1400, 120, 144.0)?;
        surface.draw(|ctx| {
            ctx.clear(theme::BG_CANVAS);
            for (index, &icon) in IconKind::ALL.iter().enumerate() {
                icon.draw(
                    ctx,
                    Rect::new(index as f32 * 15.0, 8.0, 13.0, 20.0),
                    theme::INK,
                )?;
            }
            IconKind::BrandMark.draw(ctx, Rect::new(8.0, 40.0, 40.0, 40.0), theme::INK)
        })
    }
}
