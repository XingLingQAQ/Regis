use super::{
    HitTarget,
    primitives::{ButtonStyle, FontStyle, Painter},
};
use crate::{DrawCtx, IconKind, Rect, Result};

impl Painter<'_, '_> {
    pub fn spinner(&mut self, rect: Rect) {
        let angle = self.state.motion.spinner.angle(self.state.motion.frame);
        for i in 0..12 {
            let a = angle + i as f32 * std::f32::consts::TAU / 12.0;
            self.ctx.fill_circle(
                rect.center().x + a.cos() * 5.0,
                rect.center().y + a.sin() * 5.0,
                1.0,
                self.palette.ac.with_alpha((i + 1) as f32 / 12.0),
            );
        }
    }
}

pub(crate) fn loading(
    p: &mut Painter<'_, '_>,
    bounds: Rect,
    title: &str,
    detail: &str,
) -> Result<()> {
    let layout = EmptyLayout::measure(p.ctx, bounds, title, detail, false)?;
    p.spinner(layout.icon);
    p.centered_wrapped(title, layout.title, layout.title_font, p.palette.tx)?;
    p.centered_wrapped(
        detail,
        layout.description,
        layout.description_font,
        p.palette.tx2,
    )?;
    let track = Rect::new(
        layout.description.x,
        layout.description.bottom() + 8.0,
        layout.description.width,
        3.0,
    );
    progress(p, track);
    Ok(())
}

pub(crate) fn progress(p: &mut Painter<'_, '_>, track: Rect) {
    p.ctx
        .fill_rounded_rect(track, track.height / 2.0, p.palette.div);
    let phase = (1.0 - p.state.motion.spinner.angle(p.state.motion.frame).cos()) * 0.5;
    p.ctx.fill_rounded_rect(
        Rect::new(
            track.x + phase * track.width * 0.7,
            track.y,
            track.width * 0.3,
            track.height,
        ),
        track.height / 2.0,
        p.palette.ac,
    );
}

struct EmptyLayout {
    icon: Rect,
    title: Rect,
    description: Rect,
    action: Rect,
    title_font: FontStyle,
    description_font: FontStyle,
}

impl EmptyLayout {
    fn measure(
        ctx: &DrawCtx<'_>,
        bounds: Rect,
        title: &str,
        description: &str,
        action: bool,
    ) -> Result<Self> {
        let compact = bounds.height < 214.0;
        let width = (bounds.width - 32.0).min(400.0);
        let x = bounds.center().x - width * 0.5;
        let title_font = FontStyle::Semibold(if compact { 14.0 } else { 15.0 });
        let description_font = FontStyle::Sans(if compact { 12.0 } else { 13.0 });
        let title_height = ctx
            .measure_wrapped_text(title, title_font.style(), width)?
            .height;
        let description_height = ctx
            .measure_wrapped_text(description, description_font.style(), width)?
            .height;
        let icon_size = if compact { 16.0 } else { 32.0 };
        let gap = if compact { 4.0 } else { 10.0 };
        let button_height = if compact { 28.0 } else { 32.0 };
        let height = icon_size
            + gap
            + title_height
            + gap
            + description_height
            + if action { gap + button_height } else { 0.0 };
        let top = bounds.y + ((bounds.height - height) * 0.5).max(4.0);
        let icon = Rect::new(
            bounds.center().x - icon_size * 0.5,
            top,
            icon_size,
            icon_size,
        );
        let title = Rect::new(x, icon.bottom() + gap, width, title_height);
        let description = Rect::new(x, title.bottom() + gap, width, description_height);
        let action = Rect::new(
            bounds.center().x - 56.0,
            description.bottom() + gap,
            112.0,
            button_height,
        );
        Ok(Self {
            icon,
            title,
            description,
            action,
            title_font,
            description_font,
        })
    }
}

pub(crate) fn draw(
    p: &mut Painter<'_, '_>,
    bounds: Rect,
    icon: IconKind,
    title: &str,
    description: &str,
    action: Option<(&str, HitTarget)>,
) -> Result<()> {
    let layout = EmptyLayout::measure(p.ctx, bounds, title, description, action.is_some())?;
    p.ctx.draw_icon(icon, layout.icon, p.palette.tx3)?;
    p.centered_wrapped(title, layout.title, layout.title_font, p.palette.tx)?;
    p.centered_wrapped(
        description,
        layout.description,
        layout.description_font,
        p.palette.tx2,
    )?;
    if let Some((label, target)) = action {
        p.button(layout.action, label, target, ButtonStyle::Normal)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{D2dResources, RenderSurface, Size, TextAlign, WorkspaceLayout, WorkspaceOptions};
    use windows::Win32::Graphics::DirectWrite::{
        DWRITE_LINE_METRICS, DWRITE_TEXT_ALIGNMENT_CENTER,
    };

    #[test]
    fn minimum_window_empty_states_share_center_and_measured_wrapped_height() -> Result<()> {
        let resources = D2dResources::new()?;
        let mut surface = RenderSurface::offscreen(&resources, 960, 600, 96.0)?;
        for left_width in [200.0, 260.0, 440.0] {
            let workspace = WorkspaceLayout::new(
                Size::new(960.0, 600.0),
                WorkspaceOptions {
                    left_width,
                    clipboard_banner_open: true,
                    dock_open: true,
                    dock_height: 300.0,
                    ..Default::default()
                },
            );
            for bounds in [
                workspace.table.split_top(96.0).1,
                Rect::new(
                    workspace.left.x + 6.0,
                    260.0,
                    workspace.left.width - 12.0,
                    240.0,
                ),
            ] {
                surface.draw(|ctx| {
                    let description =
                        "可以新建一个值，或在左侧展开子键。较长的说明仍然沿同一条中心轴自动换行。";
                    let l = EmptyLayout::measure(ctx, bounds, "这个键没有值", description, true)?;
                    for rect in [l.icon, l.title, l.description, l.action] {
                        assert!((rect.center().x - bounds.center().x).abs() < 0.01);
                        assert!(rect.x >= bounds.x && rect.right() <= bounds.right());
                    }
                    assert_eq!(l.title.width, l.description.width);
                    assert!(l.icon.bottom() < l.title.y);
                    assert!(l.title.bottom() < l.description.y);
                    assert!(l.description.bottom() < l.action.y);
                    let text = resources.text_layout(
                        description,
                        l.description_font.style().wrapped(),
                        l.description.size(),
                        TextAlign::Center,
                    )?;
                    assert_eq!(
                        unsafe { text.GetTextAlignment() },
                        DWRITE_TEXT_ALIGNMENT_CENTER
                    );
                    let mut lines = [DWRITE_LINE_METRICS::default(); 16];
                    let mut count = 0;
                    unsafe {
                        text.GetLineMetrics(Some(&mut lines), &mut count)?;
                    }
                    assert!(count >= 2);
                    assert!(
                        (lines[..count as usize]
                            .iter()
                            .map(|line| line.height)
                            .sum::<f32>()
                            - l.description.height)
                            .abs()
                            < 0.1
                    );
                    Ok(())
                })?;
            }
        }
        Ok(())
    }
}
