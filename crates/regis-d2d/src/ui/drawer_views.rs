use super::{
    primitives::{ButtonStyle, FontStyle, Painter, row_range},
    *,
};
use crate::{Rect, Result, theme};

pub(crate) fn draw(p: &mut Painter<'_, '_>, r: Rect, drawer: ActiveDrawer) -> Result<()> {
    let body = r.split_top(52.0).1;
    if drawer == ActiveDrawer::Mcp {
        return p.clipped(body, |p| super::mcp_pane::draw(p, body));
    }
    let (actions, body) = body.split_top(46.0);
    p.ctx.fill_rect(
        Rect::new(
            actions.x + 1.0,
            actions.y,
            (actions.width - 2.0).max(0.0),
            actions.height,
        ),
        p.palette.base,
    );
    p.ctx.draw_hline(
        actions.x + 1.0,
        actions.right() - 1.0,
        actions.bottom() - 1.0,
        p.palette.div,
    );

    let count_label = format!("{} 条事务", p.state.history.len());
    let chip_w = (p.width(&count_label, FontStyle::Mono(10.5))? + 18.0).max(66.0);
    p.chip(
        Rect::new(actions.x + 16.0, actions.y + 12.0, chip_w, 22.0),
        &count_label,
    )?;

    let rollback_w = 78.0;
    p.button(
        Rect::new(
            actions.right() - rollback_w - 16.0,
            actions.y + 9.0,
            rollback_w,
            28.0,
        ),
        "全部回滚",
        HitTarget::RollbackAll,
        if p.state.history.is_empty() || p.state.read_only_lock {
            ButtonStyle::Disabled
        } else {
            ButtonStyle::Danger
        },
    )?;
    let export_w = 108.0;
    p.button(
        Rect::new(
            actions.right() - rollback_w - export_w - 24.0,
            actions.y + 9.0,
            export_w,
            28.0,
        ),
        "导出反向 .reg",
        HitTarget::ExportUndo,
        ButtonStyle::Normal,
    )?;

    let card_h = 148.0;
    let stride = 158.0;
    let offset = p.scroll(
        body,
        ScrollArea::Overlay,
        p.state.overlay_scroll,
        p.state.history.len() as f32 * stride + 16.0,
    );
    p.clipped(body, |p| {
        if p.state.history.is_empty() {
            return super::widgets::empty_state::draw(
                p,
                body,
                crate::IconKind::History,
                "暂无变更记录",
                "完成注册表修改后，可在这里查看差异并回滚。",
                None,
            );
        }
        for i in row_range(p.state.history.len(), offset, body.height, stride) {
            let h = &p.state.history[i];
            let card = Rect::new(
                body.x + 16.0,
                body.y + 14.0 + i as f32 * stride - offset,
                body.width - 32.0,
                card_h,
            );
            p.card(card);
            p.hit(card, HitTarget::HistoryRow(h.id));

            let meta = format!("{} · {}", h.actor, h.time);
            let meta_w = (p.width(&meta, FontStyle::Mono(10.0))? + 16.0).min(150.0);
            p.text(
                &h.name,
                Rect::new(
                    card.x + 12.0,
                    card.y + 10.0,
                    (card.width - meta_w - 30.0).max(0.0),
                    20.0,
                ),
                FontStyle::MonoMedium(12.0),
                p.palette.tx,
            )?;
            p.chip(
                Rect::new(card.right() - meta_w - 12.0, card.y + 10.0, meta_w, 20.0),
                &meta,
            )?;
            p.text(
                &h.path,
                Rect::new(card.x + 12.0, card.y + 33.0, card.width - 24.0, 18.0),
                FontStyle::Mono(10.5),
                p.palette.tx3,
            )?;

            let mut diff_y = card.y + 56.0;
            if let Some(before) = &h.before {
                let strip = Rect::new(card.x + 12.0, diff_y, card.width - 24.0, 22.0);
                p.ctx
                    .draw_pill(strip, p.palette.bad_bg, p.palette.bad, theme::R_XS);
                p.text(
                    &format!("- {before}"),
                    Rect::new(strip.x + 8.0, strip.y, strip.width - 16.0, strip.height),
                    FontStyle::Mono(10.5),
                    p.palette.bad,
                )?;
                diff_y += 26.0;
            }
            if let Some(after) = &h.after {
                let strip = Rect::new(card.x + 12.0, diff_y, card.width - 24.0, 22.0);
                p.ctx
                    .draw_pill(strip, p.palette.ok_bg, p.palette.ok, theme::R_XS);
                p.text(
                    &format!("+ {after}"),
                    Rect::new(strip.x + 8.0, strip.y, strip.width - 16.0, strip.height),
                    FontStyle::Mono(10.5),
                    p.palette.ok,
                )?;
            }

            p.button(
                Rect::new(card.right() - 86.0, card.bottom() - 34.0, 74.0, 25.0),
                "回滚此项",
                HitTarget::Rollback(h.id),
                if p.state.read_only_lock {
                    ButtonStyle::Disabled
                } else {
                    ButtonStyle::Normal
                },
            )?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        D2dResources, RenderSurface, Size,
        anim::{AnimFrame, FrameRequest},
        window::WindowHandler,
    };
    use std::time::Duration;

    #[test]
    fn mcp_countdown_wakes_and_enables_approval_without_motion() -> Result<()> {
        let resources = D2dResources::new()?;
        let mut surface = RenderSurface::offscreen(&resources, 1440, 900, 96.0)?;
        let mut view = RegisView::new(sample::workspace());
        view.state.right_open = false;
        view.state.open_drawer(ActiveDrawer::Mcp);
        let frame = |ms| AnimFrame {
            elapsed: Duration::from_millis(ms),
            delta: Duration::ZERO,
            animations_enabled: false,
        };
        view.on_frame(frame(0));
        surface.draw(|ctx| {
            view.paint(ctx, Size::new(1440.0, 900.0));
            Ok(())
        })?;
        view.activate(HitTarget::VerifyApproval(1));
        assert_eq!(
            view.frame_request(frame(0)),
            FrameRequest::at(Duration::from_secs(1))
        );
        assert!(view.state.activate(HitTarget::Approve(1)).is_empty());
        view.on_frame(frame(999));
        assert!(view.state.activate(HitTarget::Approve(1)).is_empty());
        assert!(view.on_frame(frame(1000)));
        surface.draw(|ctx| {
            view.paint(ctx, Size::new(1440.0, 900.0));
            Ok(())
        })?;
        assert!(
            view.hit_map()
                .regions()
                .iter()
                .any(|hit| hit.target == HitTarget::Approve(1))
        );
        assert_eq!(view.frame_request(frame(1000)), FrameRequest::IDLE);
        assert_eq!(
            view.state.activate(HitTarget::Approve(1)),
            [UiCommand::ApproveMcp(1)]
        );
        Ok(())
    }
}
