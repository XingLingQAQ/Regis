use super::painter::{FontStyle, Painter};
use crate::ui::*;
use crate::{IconKind, Rect, Result, theme};
pub(crate) fn focus_targets(hits: &crate::HitMap<HitTarget>) -> Vec<HitTarget> {
    let start = hits
        .regions()
        .iter()
        .rposition(|hit| {
            matches!(
                hit.target,
                HitTarget::DismissOverlay | HitTarget::DismissRight
            )
        })
        .unwrap_or(0);
    let mut targets = Vec::new();
    for hit in &hits.regions()[start..] {
        let target = &hit.target;
        if start > 0
            && matches!(
                target,
                HitTarget::Minimize | HitTarget::Maximize | HitTarget::WindowClose
            )
        {
            continue;
        }
        if !matches!(
            target,
            HitTarget::Block
                | HitTarget::Disabled(_)
                | HitTarget::ScrollBlock
                | HitTarget::Scroll(_)
                | HitTarget::ScrollThumb { .. }
                | HitTarget::DismissOverlay
                | HitTarget::DismissRight
                | HitTarget::Splitter(_)
                | HitTarget::PinDrag(_)
                | HitTarget::HistoryRow(_)
                | HitTarget::DiagnosticRow(_)
                | HitTarget::RecordingChangeRow(_)
                | HitTarget::InspectorHistoryRow(_)
                | HitTarget::DecodeCardRow(_)
        ) && !targets.contains(target)
        {
            targets.push(target.clone());
        }
    }
    targets
}

pub struct Slots {
    pub header: Rect,
    pub body: Rect,
    pub footer: Rect,
}
impl Slots {
    pub fn new(rect: Rect, header_height: f32, footer_height: f32) -> Self {
        let (header, rest) = rect.split_top(header_height);
        let (footer, body) = rest.split_bottom(footer_height);
        Self {
            header,
            body,
            footer,
        }
    }
}

pub(crate) fn frame(p: &mut Painter<'_, '_>, r: Rect) {
    p.ctx
        .draw_theme_shadow(r, 12.0, p.state.theme_mode.dialog_shadow());
    p.ctx
        .draw_pill(r, p.palette.card, p.palette.stroke_card, 12.0);
    p.hit(r, HitTarget::ScrollBlock);
}

pub(crate) fn footer(p: &mut Painter<'_, '_>, r: Rect) {
    let fill = r.inset(crate::Insets::new(1.0, 0.0, 1.0, 1.0));
    p.ctx.fill_rounded_rect(fill, 11.0, p.palette.base);
    p.ctx
        .fill_rect(fill.split_top(fill.height * 0.5).0, p.palette.base);
    p.ctx
        .draw_hline(fill.x, fill.right(), fill.y, p.palette.div);
}

pub fn centered(bounds: Rect, width: f32, height: f32) -> Rect {
    let width = width.min(bounds.width - 48.0);
    let height = height.min(bounds.height - 48.0);
    Rect::new(
        bounds.center().x - width / 2.0,
        bounds.center().y - height / 2.0,
        width,
        height,
    )
}
pub(crate) fn focus_custom_control(p: &mut Painter<'_, '_>) {
    if p.state.suppress_focus_ring {
        return;
    }
    let focus = p
        .state
        .text_focus
        .map(HitTarget::Focus)
        .or_else(|| p.state.keyboard_focus.clone());
    let Some(target) = focus else { return };
    if matches!(
        target,
        HitTarget::Focus(_)
            | HitTarget::SearchRange
            | HitTarget::SearchType
            | HitTarget::SearchModified
            | HitTarget::SearchMatch(_)
            | HitTarget::SearchResult(_)
            | HitTarget::ToolJump(_)
            | HitTarget::NewType(_)
            | HitTarget::SetPrivilege(_)
    ) {
        let rect = p
            .hits
            .regions()
            .iter()
            .rev()
            .take_while(|hit| hit.target != HitTarget::DismissOverlay)
            .find(|hit| hit.target == target)
            .map(|hit| hit.rect);
        if let Some(rect) = rect {
            p.ctx
                .stroke_rounded_rect(rect.inset(2.0), 3.0, p.palette.focus, 2.0);
        }
    }
}

pub(crate) fn backdrop(p: &mut Painter<'_, '_>, bounds: Rect) {
    p.ctx.fill_rect(bounds, p.palette.smoke);
    p.hit(bounds, HitTarget::DismissOverlay);
}
pub(crate) fn shell(
    p: &mut Painter<'_, '_>,
    r: Rect,
    title: &str,
    icon: IconKind,
    danger: bool,
) -> Result<()> {
    frame(p, r);
    let badge = Rect::new(r.x + 16.0, r.y + 13.0, 26.0, 26.0);
    p.ctx.draw_pill(
        badge,
        if danger {
            p.palette.bad_bg
        } else {
            p.palette.layer2
        },
        if danger {
            p.palette.bad
        } else {
            p.palette.div_soft
        },
        theme::R_SM,
    );
    p.ctx.draw_icon(
        icon,
        badge.inset(6.5),
        if danger { p.palette.bad } else { p.palette.tx },
    )?;
    p.text(
        title,
        Rect::new(r.x + 50.0, r.y + 10.0, r.width - 102.0, 32.0),
        FontStyle::Semibold(13.0),
        p.palette.tx,
    )?;
    let close_rect = Rect::new(r.right() - 40.0, r.y + 12.0, 28.0, 28.0);
    let close_bg = p.interaction_color(
        &HitTarget::CloseOverlay,
        p.palette.ctrl.with_alpha(0.0),
        p.palette.subtle_h,
        p.palette.subtle_p,
    );
    if close_bg.a > 0.0 {
        p.ctx.fill_rounded_rect(close_rect, 6.0, close_bg);
    }
    p.ctx.draw_icon(
        IconKind::Close,
        Rect::new(
            close_rect.center().x - 7.5,
            close_rect.center().y - 7.5,
            15.0,
            15.0,
        ),
        p.palette.tx2,
    )?;
    p.hit(close_rect, HitTarget::CloseOverlay);
    p.ctx.draw_hline(r.x, r.right(), r.y + 52.0, p.palette.div);
    Ok(())
}
