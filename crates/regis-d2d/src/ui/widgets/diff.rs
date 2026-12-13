use super::painter::{FontStyle, Painter};
use crate::{Rect, Result};

pub(crate) fn draw(
    p: &mut Painter<'_, '_>,
    r: Rect,
    label: &str,
    text: &str,
    added: bool,
) -> Result<()> {
    p.ctx.fill_rect(
        r,
        if added {
            p.palette.ok_bg
        } else {
            p.palette.bad_bg
        },
    );
    let color = if added { p.palette.ok } else { p.palette.bad };
    p.text(
        label,
        Rect::new(r.x + 8.0, r.y + 2.0, r.width - 16.0, 18.0),
        FontStyle::Mono(11.0),
        color,
    )?;
    p.text(
        text,
        Rect::new(r.x + 8.0, r.y + 22.0, r.width - 16.0, r.height - 24.0),
        FontStyle::Mono(12.0),
        color,
    )
}
