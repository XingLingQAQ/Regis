use super::painter::{ButtonStyle, FontStyle, Painter};
use crate::ui::*;
use crate::{IconKind, Rect, Result};

pub(crate) const SINGLE_LINE_HEIGHT: f32 = 36.0;
pub(crate) const WRAPPED_HEIGHT: f32 = 52.0;
pub(crate) const BOTTOM_GAP: f32 = 10.0;

#[derive(Clone, Copy, Debug)]
pub(crate) struct InfoBarMetrics {
    pub(crate) rect: Rect,
    pub(crate) icon: Rect,
    pub(crate) text: Rect,
    pub(crate) action: Option<Rect>,
    pub(crate) close: Rect,
    pub(crate) wrapped: bool,
}

fn content(state: &UiState) -> (String, InfoKind, Option<String>) {
    if let Some(info) = &state.info_bar {
        (
            info.message.clone(),
            info.kind,
            info.action.as_ref().map(|a| a.0.clone()),
        )
    } else {
        (
            format!(
                "这是合并视图 · 实际写入 {}",
                state.hkcr_target.as_ref().expect("merged target")
            ),
            InfoKind::Warning,
            Some("转到实际位置".into()),
        )
    }
}

pub(crate) fn measure(p: &Painter<'_, '_>, x: f32, y: f32, width: f32) -> Result<InfoBarMetrics> {
    let (text, _, action) = content(p.state);
    let action_w = match &action {
        Some(label) => p.width(label, FontStyle::Sans(12.0))? + 20.0,
        None => 0.0,
    };
    let close_x = x + width - 30.0;
    let text_x = x + 36.0;
    let right_edge = if action.is_some() {
        close_x - 8.0 - action_w
    } else {
        close_x
    };
    let text_w = (right_edge - text_x - 8.0).max(0.0);
    let single_w = p.width(&text, FontStyle::Sans(13.0))?;
    let wrapped = single_w > text_w;
    let height = if wrapped {
        WRAPPED_HEIGHT
    } else {
        SINGLE_LINE_HEIGHT
    };
    let rect = Rect::new(x, y, width, height);
    let cy = rect.y + rect.height * 0.5;
    let icon = Rect::new(rect.x + 12.0, cy - 8.0, 16.0, 16.0);
    let close = Rect::new(close_x, cy - 12.0, 24.0, 24.0);
    let action_rect =
        action.map(|_| Rect::new(close_x - 8.0 - action_w, cy - 12.0, action_w, 24.0));
    let text_rect = if wrapped {
        Rect::new(text_x, rect.y + 8.0, text_w, (rect.height - 16.0).max(0.0))
    } else {
        Rect::new(text_x, rect.y, text_w, rect.height)
    };
    Ok(InfoBarMetrics {
        rect,
        icon,
        text: text_rect,
        action: action_rect,
        close,
        wrapped,
    })
}

pub(crate) fn draw(p: &mut Painter<'_, '_>, x: f32, y: f32, width: f32) -> Result<f32> {
    let (text, kind, action) = content(p.state);
    let metrics = measure(p, x, y, width)?;
    let (bg, ink) = match kind {
        InfoKind::Info => (p.palette.info_bg, p.palette.ac),
        InfoKind::Success => (p.palette.ok_bg, p.palette.ok),
        InfoKind::Warning => (p.palette.warn_bg, p.palette.warn),
        InfoKind::Error => (p.palette.bad_bg, p.palette.bad),
    };
    p.ctx.draw_pill(metrics.rect, bg, p.palette.ctrl_st, 6.0);
    p.ctx.draw_icon(IconKind::Info, metrics.icon, ink)?;
    if metrics.wrapped {
        p.wrapped(&text, metrics.text, FontStyle::Sans(13.0), p.palette.tx)?;
    } else {
        p.text(&text, metrics.text, FontStyle::Sans(13.0), p.palette.tx)?;
    }
    if let (Some(label), Some(action_rect)) = (action, metrics.action) {
        p.button(
            action_rect,
            &label,
            HitTarget::InfoAction,
            ButtonStyle::Normal,
        )?;
    }
    p.icon_button(metrics.close, IconKind::Close, HitTarget::DismissInfo, true)?;
    Ok(metrics.rect.height + BOTTOM_GAP)
}
