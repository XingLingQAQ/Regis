use super::{
    HitTarget,
    primitives::{ButtonStyle, FontStyle, Painter},
};
use crate::{IconKind, Rect, Result};
pub(crate) fn draw(p: &mut Painter<'_, '_>, r: Rect) -> Result<()> {
    let Some(path) = &p.state.clipboard_hint else {
        return Ok(());
    };
    p.panel(r, p.palette.base);
    p.ctx.draw_icon(
        IconKind::Clipboard,
        Rect::new(12.0, r.y + 11.0, 14.0, 14.0),
        p.palette.tx,
    )?;
    p.text(
        "检测到剪贴板中的注册表路径：",
        Rect::new(34.0, r.y, 192.0, r.height),
        FontStyle::Sans(12.0),
        p.palette.tx,
    )?;
    p.text(
        path,
        Rect::new(230.0, r.y, (r.width - 390.0).max(0.0), r.height),
        FontStyle::MonoMedium(12.0),
        p.palette.tx,
    )?;
    p.button(
        Rect::new(r.right() - 146.0, r.y + 5.5, 82.0, 25.0),
        "立即跳转",
        HitTarget::JumpClipboard,
        ButtonStyle::Primary,
    )?;
    p.button(
        Rect::new(r.right() - 58.0, r.y + 5.5, 46.0, 25.0),
        "忽略",
        HitTarget::DismissClipboard,
        ButtonStyle::Normal,
    )
}
