use super::{
    primitives::{FontStyle, Painter},
    *,
};
use crate::{Rect, Result};

// The scroll range must use the same layout as the actual DirectWrite draw.
// Give long Unicode values their measured height instead of a one-line sample.
pub(crate) fn review(
    p: &mut Painter<'_, '_>,
    viewport: Rect,
    intro: &str,
    changes: &[PreviewChange],
) -> Result<()> {
    let width = (viewport.width - 16.0).max(1.0);
    let font = FontStyle::Mono(11.5);
    let measure = |text: &str| -> Result<f32> {
        Ok(p.ctx
            .measure_wrapped_text(text, font.style(), width)?
            .height
            .ceil()
            .max(18.0)
            + 6.0)
    };
    let initial = if intro.is_empty() {
        0.0
    } else {
        measure(intro)?
    };
    let mut height = initial;
    let mut rows = Vec::with_capacity(changes.len());
    for (i, c) in changes.iter().enumerate() {
        let view = c.target.as_ref().map_or_else(
            || {
                if p.state.view_32 {
                    "32 位".to_string()
                } else {
                    "64 位".to_string()
                }
            },
            |target| format!("{:?}", target.path.view),
        );
        let name = if c.name.is_empty() {
            "（默认）"
        } else {
            &c.name
        };
        let title = format!("{} · {:?} · {view}\n{}\n{name}", i + 1, c.tier, c.path);
        let before = format!("− 原值：{}", c.before.as_deref().unwrap_or("（不存在）"));
        let after = format!("+ 新值：{}", c.after.as_deref().unwrap_or("（删除）"));
        let a = measure(&title)?;
        let b = measure(&before)?;
        let d = measure(&after)?;
        rows.push((height, title, before, after, a, b, d));
        height += a + b + d + 10.0;
    }
    let offset = p.scroll(
        viewport,
        ScrollArea::Overlay,
        p.state.overlay_scroll,
        height,
    );
    p.clipped(viewport, |p| {
        let origin = viewport.y - offset;
        if initial > offset {
            p.wrapped(
                intro,
                Rect::new(viewport.x, origin, width, initial),
                font,
                p.palette.tx,
            )?;
        }
        for (index, (top, title, before, after, a, b, d)) in rows.iter().enumerate() {
            let y = origin + top;
            if y > viewport.bottom() {
                break;
            }
            if y + a + b + d < viewport.y {
                continue;
            }
            if p.state.active_modal != Some(ActiveModal::DangerGuard) {
                p.hit(
                    Rect::new(viewport.x, y, width, a + b + d),
                    HitTarget::RecordingChangeRow(index),
                );
            }
            p.wrapped(
                title,
                Rect::new(viewport.x, y, width, *a),
                font,
                p.palette.tx,
            )?;
            p.wrapped(
                before,
                Rect::new(viewport.x, y + a, width, *b),
                font,
                p.palette.bad,
            )?;
            p.wrapped(
                after,
                Rect::new(viewport.x, y + a + b, width, *d),
                font,
                p.palette.ok,
            )?;
            p.ctx.draw_hline(
                viewport.x,
                viewport.x + width,
                y + a + b + d,
                p.palette.div_soft,
            );
        }
        Ok(())
    })
}

pub(crate) fn changes(
    p: &mut Painter<'_, '_>,
    r: Rect,
    changes: &[PreviewChange],
    state: &LoadState,
) -> Result<()> {
    match state {
        LoadState::Loading => {
            p.spinner(Rect::new(r.x, r.y + 10.0, 12.0, 12.0));
            p.text(
                "正在读取变更…",
                Rect::new(r.x + 24.0, r.y, r.width - 24.0, 32.0),
                FontStyle::Sans(13.0),
                p.palette.tx2,
            )
        }
        LoadState::Error(error) => p.wrapped(error, r, FontStyle::Sans(13.0), p.palette.bad),
        _ if changes.is_empty() => p.text(
            "没有可展示的变更",
            r.split_top(32.0).0,
            FontStyle::Sans(13.0),
            p.palette.tx3,
        ),
        _ => review(p, r, "", changes),
    }
}
