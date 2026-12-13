use super::{
    primitives::{ButtonStyle, FontStyle, Painter},
    *,
};
use crate::{IconKind, Rect, Result};
use regis_core::shield::RiskTier;
pub(crate) fn draw(p: &mut Painter<'_, '_>, h: Rect) -> Result<()> {
    let title = p.state.path().rsplit('\\').next().expect("key name");
    p.ctx.draw_icon(
        IconKind::FolderOpen,
        Rect::new(h.x + 20.0, h.y + 22.0, 20.0, 20.0),
        p.palette.ac,
    )?;
    let compact = h.width < 600.0;
    let actions_x = h.right() - if compact { 124.0 } else { 220.0 };
    let risk = p
        .state
        .key_risk
        .as_ref()
        .map(|risk| risk.tier)
        .filter(|tier| *tier != RiskTier::T2);
    let risk_w = if compact { 32.0 } else { 86.0 };
    let risk_space = if risk.is_some() { risk_w + 10.0 } else { 0.0 };
    let title_w = p
        .width(title, FontStyle::Display(22.0))?
        .min((actions_x - 80.0 - h.x - 60.0 - risk_space).max(0.0));
    p.text(
        title,
        Rect::new(h.x + 50.0, h.y + 16.0, title_w, 32.0),
        FontStyle::Display(22.0),
        p.palette.tx,
    )?;
    if let Some(tier) = risk {
        p.risk_badge(
            Rect::new(h.x + 60.0 + title_w, h.y + 21.0, risk_w, 22.0),
            tier,
            compact,
        )?;
    }
    for (offset, icon, target, depth) in [
        (80.0, IconKind::Undo, HitTarget::Undo, p.state.undo_depth),
        (46.0, IconKind::Redo, HitTarget::Redo, p.state.redo_depth),
    ] {
        p.icon_button(
            Rect::new(actions_x - offset, h.y + 16.0, 28.0, 32.0),
            icon,
            target,
            depth > 0 && !p.state.read_only_lock,
        )?;
    }
    p.ctx
        .draw_vline(actions_x - 10.0, h.y + 22.0, h.y + 42.0, p.palette.div);
    p.icon_label_button(
        Rect::new(
            actions_x,
            h.y + 16.0,
            if compact { 32.0 } else { 92.0 },
            32.0,
        ),
        IconKind::Plus,
        if compact { "" } else { "新建 ▾" },
        HitTarget::NewMenu,
        if p.state.read_only_lock {
            ButtonStyle::Disabled
        } else {
            ButtonStyle::Primary
        },
    )?;
    p.icon_label_button(
        Rect::new(
            h.right() - if compact { 84.0 } else { 120.0 },
            h.y + 16.0,
            if compact { 32.0 } else { 60.0 },
            32.0,
        ),
        IconKind::Export,
        if compact { "" } else { "导出" },
        HitTarget::Export,
        ButtonStyle::Normal,
    )?;
    p.icon_button(
        Rect::new(
            h.right() - if compact { 44.0 } else { 52.0 },
            h.y + 16.0,
            32.0,
            32.0,
        ),
        IconKind::More,
        HitTarget::MoreKey,
        true,
    )?;
    p.text(
        p.state.path(),
        Rect::new(h.x + 20.0, h.y + 54.0, h.width - 68.0, 24.0),
        FontStyle::Mono(12.0),
        p.palette.tx2,
    )?;
    p.icon_button(
        Rect::new(h.right() - 96.0, h.y + 80.0, 24.0, 24.0),
        IconKind::Copy,
        HitTarget::CopyPath,
        true,
    )?;
    let modified = if p.state.last_write.is_empty() {
        String::new()
    } else {
        format!(" · 修改于 {}", p.state.last_write)
    };
    let filtering =
        p.state.text_focus == Some(TextFocus::ValueFilter) || !p.state.value_filter.is_empty();
    if filtering {
        p.input(
            Rect::new(h.x + 20.0, h.y + 80.0, h.width - 124.0, 28.0),
            &p.state.value_filter,
            "筛选当前键的值名或数据",
            TextFocus::ValueFilter,
        )?;
        p.icon_button(
            Rect::new(h.right() - 68.0, h.y + 80.0, 24.0, 24.0),
            IconKind::Close,
            HitTarget::ClearValueFilter,
            true,
        )?;
    } else {
        p.text(
            &format!(
                "{} 个值 · {} 个子键{} · {} 位视图",
                p.state.current_values.len(),
                p.state.subkey_count,
                modified,
                if p.state.view_32 { 32 } else { 64 }
            ),
            Rect::new(h.x + 20.0, h.y + 82.0, h.width - 124.0, 18.0),
            FontStyle::Mono(12.0),
            p.palette.tx2,
        )?;
        p.icon_button(
            Rect::new(h.right() - 68.0, h.y + 80.0, 24.0, 24.0),
            IconKind::Search,
            HitTarget::Focus(TextFocus::ValueFilter),
            true,
        )?;
    }
    p.icon_button(
        Rect::new(h.right() - 40.0, h.y + 80.0, 24.0, 24.0),
        IconKind::PanelRight,
        HitTarget::ToggleRight,
        true,
    )?;
    Ok(())
}
