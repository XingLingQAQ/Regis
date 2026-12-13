use crate::ui::{HitTarget, UiState};
use crate::{
    DrawCtx, HitMap, Rect, Result, TextAlign, TextStyle,
    d2d::FontWeight,
    theme::{self, Color},
};

#[derive(Clone, Copy, Debug)]
pub enum FontStyle {
    Sans(f32),
    Medium(f32),
    Semibold(f32),
    Display(f32),
    Mono(f32),
    MonoMedium(f32),
    MonoSemibold(f32),
}
impl FontStyle {
    pub fn style(self) -> TextStyle {
        match self {
            Self::Sans(n) => TextStyle::sans(n, FontWeight::Regular),
            Self::Medium(n) => TextStyle::sans(n, FontWeight::Medium),
            Self::Semibold(n) => TextStyle::sans(n, FontWeight::Semibold),
            Self::Display(n) => TextStyle {
                family: crate::d2d::FontFamily::Display,
                ..TextStyle::sans(n, FontWeight::Semibold)
            },
            Self::Mono(n) => TextStyle::mono(n, FontWeight::Regular),
            Self::MonoMedium(n) => TextStyle::mono(n, FontWeight::Medium),
            Self::MonoSemibold(n) => TextStyle::mono(n, FontWeight::Semibold),
        }
    }
}
pub use super::button::ButtonStyle;
pub use super::virtual_list::row_range;
pub struct Painter<'a, 'b> {
    pub ctx: &'a mut DrawCtx<'b>,
    pub hits: &'a mut HitMap<HitTarget>,
    pub state: &'a UiState,
    pub palette: theme::ThemePalette,
    pub(super) clip: Rect,
    pub(super) scrollbars: Vec<super::scroll::Scrollbar>,
}
impl<'a, 'b> Painter<'a, 'b> {
    pub fn new(
        ctx: &'a mut DrawCtx<'b>,
        hits: &'a mut HitMap<HitTarget>,
        state: &'a UiState,
        bounds: Rect,
    ) -> Self {
        Self {
            ctx,
            hits,
            state,
            palette: state.palette,
            clip: bounds,
            scrollbars: Vec::new(),
        }
    }
    pub fn visible_bounds(&self) -> Rect {
        self.clip
    }
    pub fn selected_ink(&self, normal: Color) -> Color {
        if self.state.theme_mode == theme::ThemeMode::HighContrast {
            self.palette.on_ac
        } else {
            normal
        }
    }
    pub fn hit(&mut self, rect: Rect, target: HitTarget) {
        let rect = intersection(rect, self.clip);
        if rect.width > 0.0 && rect.height > 0.0 {
            self.hits.register(rect, target);
        }
    }
    pub fn clipped(
        &mut self,
        rect: Rect,
        draw: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        let old = self.clip;
        self.clip = intersection(old, rect);
        self.ctx.push_clip(self.clip);
        let result = draw(self);
        self.clip = old;
        crate::error::merge_results(result, self.ctx.pop_clip())
    }
    pub fn faded(
        &mut self,
        bounds: Rect,
        opacity: f32,
        draw: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        self.ctx.push_opacity(bounds, opacity);
        let result = draw(self);
        crate::error::merge_results(result, self.ctx.pop_opacity())
    }
    pub fn text(&mut self, text: &str, rect: Rect, font: FontStyle, color: Color) -> Result<()> {
        self.ctx
            .draw_text(text, rect, font.style(), color, TextAlign::Left)
    }
    pub fn centered(
        &mut self,
        text: &str,
        rect: Rect,
        font: FontStyle,
        color: Color,
    ) -> Result<()> {
        self.ctx
            .draw_text(text, rect, font.style(), color, TextAlign::Center)
    }
    pub fn wrapped(&mut self, text: &str, rect: Rect, font: FontStyle, color: Color) -> Result<()> {
        self.ctx
            .draw_text(text, rect, font.style().wrapped(), color, TextAlign::Left)
    }
    pub fn centered_wrapped(
        &mut self,
        text: &str,
        rect: Rect,
        font: FontStyle,
        color: Color,
    ) -> Result<()> {
        self.ctx
            .draw_text(text, rect, font.style().wrapped(), color, TextAlign::Center)
    }
    pub fn width(&self, text: &str, font: FontStyle) -> Result<f32> {
        Ok(self.ctx.measure_text(text, font.style())?.0)
    }
    pub fn panel(&mut self, rect: Rect, color: Color) {
        self.ctx.fill_rect(rect, color);
        self.ctx
            .draw_hline(rect.x, rect.right(), rect.bottom() - 1.0, self.palette.div);
    }
    pub fn card(&mut self, rect: Rect) {
        self.ctx
            .draw_pill(rect, self.palette.card, self.palette.stroke_card, 8.0);
    }
    pub fn hovered(&self, target: &HitTarget) -> bool {
        self.state.hovered.as_ref() == Some(target)
    }
    pub fn interaction_color(
        &self,
        target: &HitTarget,
        base: Color,
        hover: Color,
        press: Color,
    ) -> Color {
        use crate::anim::Interpolate;
        let t = self.state.motion.interaction(target, self.hovered(target));
        if t <= 1.0 {
            base.interpolate(hover, t)
        } else {
            hover.interpolate(press, t - 1.0)
        }
    }
    pub fn row_background(&mut self, rect: Rect, target: &HitTarget, selected: bool, radius: f32) {
        let (base, hover, press) = if selected {
            (self.palette.sel, self.palette.sel_h, self.palette.sel)
        } else {
            (
                self.palette.subtle_h.with_alpha(0.0),
                self.palette.subtle_h,
                self.palette.subtle_p,
            )
        };
        let bg = self.interaction_color(target, base, hover, press);
        self.ctx.fill_rounded_rect(rect, radius, bg);
    }
}
pub fn intersection(a: Rect, b: Rect) -> Rect {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    Rect::new(
        x,
        y,
        (a.right().min(b.right()) - x).max(0.0),
        (a.bottom().min(b.bottom()) - y).max(0.0),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{self, McpTab, RightMode};
    use crate::{D2dResources, RenderSurface, Size};

    #[test]
    fn round1b_workspace_renders_at_minimum_and_narrow_sizes() -> Result<()> {
        let resources = D2dResources::new()?;
        for (width, height) in [(960, 600), (1180, 640), (1440, 900)] {
            let mut surface = RenderSurface::offscreen(&resources, width, height, 96.0)?;
            let size = Size::new(width as f32, height as f32);
            for mode in [
                theme::ThemeMode::Light,
                theme::ThemeMode::Dark,
                theme::ThemeMode::HighContrast,
            ] {
                let mut s = ui::sample::workspace();
                s.theme_mode = mode;
                s.palette = theme::ThemePalette::for_mode(mode);
                s.read_only_lock = false;
                s.memory_bytes = Some(50_000 * 1_048_576);
                let mut hits = HitMap::new();
                surface.draw(|ctx| ui::render(ctx, size, &s, &mut hits))?;
                let rect = |target: HitTarget| {
                    hits.regions()
                        .iter()
                        .find(|h| h.target == target)
                        .unwrap()
                        .rect
                };
                let theme = rect(HitTarget::Theme);
                assert_eq!(theme.height, 24.0);
                assert!(rect(HitTarget::Privilege).right() <= theme.x);
                assert!(rect(HitTarget::OpenMcp).right() <= rect(HitTarget::Privilege).x);
                assert!(rect(HitTarget::ReadOnly).right() <= rect(HitTarget::OpenMcp).x);
                assert!(rect(HitTarget::NewMenu).right() <= rect(HitTarget::Export).x);
                assert!(rect(HitTarget::Export).right() <= rect(HitTarget::MoreKey).x);
                assert!(rect(HitTarget::Sort(ui::SortColumn::Data)).width > 24.0);
                for tab in [McpTab::Conversation, McpTab::Config, McpTab::Security] {
                    s.right_mode = RightMode::Mcp;
                    s.mcp_tab = tab;
                    surface.draw(|ctx| ui::render(ctx, size, &s, &mut hits))?;
                    assert_eq!(
                        hits.regions()
                            .iter()
                            .filter(|h| matches!(h.target, HitTarget::McpTab(_)))
                            .count(),
                        3
                    );
                    for h in hits.regions() {
                        assert!(h.rect.x >= 0.0 && h.rect.y >= 0.0);
                        assert!(
                            h.rect.right() <= size.width + 0.01
                                && h.rect.bottom() <= size.height + 0.01
                        );
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn round1b_large_lists_only_register_visible_rows() -> Result<()> {
        use regis_core::{RegValue, RegValueData};
        let resources = D2dResources::new()?;
        let mut surface = RenderSurface::offscreen(&resources, 1440, 900, 96.0)?;
        let mut s = ui::sample::workspace();
        s.selected_value = None;
        s.inspector_draft = None;
        s.tree_nodes = (0..50_000)
            .map(|i| ui::TreeNode::new(format!("Key{i:05}"), 0, 0))
            .collect();
        s.current_values = (0..50_000)
            .map(|i| {
                ui::ValueState::new(RegValue::new(
                    format!("Value{i:05}"),
                    RegValueData::Dword(i),
                ))
            })
            .collect();
        s.value_sort = Some(ui::ValueSort {
            column: ui::SortColumn::Name,
            descending: false,
        });
        let mut hits = HitMap::new();
        surface.draw(|ctx| ui::render(ctx, Size::new(1440.0, 900.0), &s, &mut hits))?;
        let start = std::time::Instant::now();
        for i in 0..24 {
            s.tree_scroll = i as f32 * 3000.0;
            s.values_scroll = i as f32 * 3200.0;
            surface.draw(|ctx| ui::render(ctx, Size::new(1440.0, 900.0), &s, &mut hits))?;
            assert!(
                hits.regions()
                    .iter()
                    .filter(|h| matches!(h.target, HitTarget::Tree(_)))
                    .count()
                    <= 26
            );
            assert!(
                hits.regions()
                    .iter()
                    .filter(|h| matches!(h.target, HitTarget::Value(_)))
                    .count()
                    <= 26
            );
        }
        eprintln!(
            "50k tree + sorted values: 24 offscreen CPU frames {:?}",
            start.elapsed()
        );
        Ok(())
    }
}
