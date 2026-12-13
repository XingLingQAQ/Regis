use super::{
    primitives::{FontStyle, Painter},
    *,
};
use crate::{IconKind, Rect, Result};
use regis_core::model::PrivilegeLevel;

pub(crate) fn draw(p: &mut Painter<'_, '_>, r: Rect) -> Result<()> {
    p.ctx.fill_rect(r, p.palette.mica);
    p.ctx.draw_icon(
        IconKind::BrandMark,
        Rect::new(12.0, 12.0, 16.0, 16.0),
        p.palette.ac,
    )?;
    p.text(
        "Regis",
        Rect::new(36.0, 0.0, 48.0, 40.0),
        FontStyle::Semibold(12.0),
        p.palette.tx,
    )?;
    let controls = crate::chrome::CaptionButton::Minimize.rect(r.size()).x;
    draw_controls(p, r.size())?;
    let theme_label = match p.state.theme_mode {
        crate::theme::ThemeMode::Dark => "深色",
        crate::theme::ThemeMode::HighContrast => "高对比",
        crate::theme::ThemeMode::Light => "浅色",
    };
    let theme_w = p.width(theme_label, FontStyle::Sans(12.0))? + 34.0;
    let theme_x = controls - theme_w - 10.0;
    capsule(
        p,
        Rect::new(theme_x, 8.0, theme_w, 24.0),
        theme_label,
        Some(IconKind::Theme),
        HitTarget::Theme,
    )?;
    let privilege = match p.state.privilege_level {
        PrivilegeLevel::Standard => "标准用户",
        PrivilegeLevel::Admin => "管理员",
    };
    let privilege_w = p.width(privilege, FontStyle::Sans(12.0))? + 34.0;
    let priv_x = theme_x - privilege_w - 6.0;
    capsule(
        p,
        Rect::new(priv_x, 8.0, privilege_w, 24.0),
        privilege,
        Some(IconKind::Administrator),
        HitTarget::Privilege,
    )?;
    let pending = (!p.state.pending_approvals.is_empty())
        .then(|| format!("{} 待审批", p.state.pending_approvals.len()));
    let badge_w = match &pending {
        Some(label) => p.width(label, FontStyle::MonoSemibold(11.0))? + 12.0,
        None => 0.0,
    };
    let label_w = p.width("MCP", FontStyle::Sans(12.0))?;
    let mcp_w = 22.0
        + label_w
        + 9.0
        + if pending.is_some() {
            badge_w + 6.0
        } else {
            0.0
        };
    let mcp_x = priv_x - mcp_w - 6.0;
    let mcp = Rect::new(mcp_x, 8.0, mcp_w, 24.0);
    let bg = p.interaction_color(
        &HitTarget::OpenMcp,
        p.palette.subtle_p,
        p.palette.subtle_h,
        p.palette.subtle_p,
    );
    p.ctx.draw_pill(mcp, bg, p.palette.ctrl_st, 12.0);
    p.ctx.fill_circle(
        mcp_x + 11.0,
        20.0,
        3.5,
        if !p.state.pending_approvals.is_empty() {
            p.palette.warn
        } else if p.state.mcp_connected {
            p.palette.ok
        } else {
            p.palette.tx3
        },
    );
    p.text(
        "MCP",
        Rect::new(mcp_x + 22.0, 8.0, label_w, 24.0),
        FontStyle::Sans(12.0),
        p.palette.tx2,
    )?;
    if let Some(label) = pending {
        let badge = Rect::new(mcp_x + 28.0 + label_w, 11.0, badge_w, 18.0);
        p.ctx.fill_rounded_rect(badge, 9.0, p.palette.warn_bg);
        p.centered(&label, badge, FontStyle::MonoSemibold(11.0), p.palette.warn)?;
    }
    p.focus_ring(mcp, &HitTarget::OpenMcp);
    p.hit(mcp, HitTarget::OpenMcp);
    let lock_label = if p.state.read_only_lock {
        "只读锁"
    } else {
        "可写"
    };
    let lock_w = p.width(lock_label, FontStyle::Sans(12.0))? + 34.0;
    let lock_x = mcp_x - lock_w - 6.0;
    capsule(
        p,
        Rect::new(lock_x, 8.0, lock_w, 24.0),
        lock_label,
        Some(if p.state.read_only_lock {
            IconKind::Lock
        } else {
            IconKind::Unlock
        }),
        HitTarget::ReadOnly,
    )?;
    // The add button has a fixed slot, separate from the scrolling strip.
    let tabs = Rect::new(88.0, 8.0, (lock_x - 126.0).max(0.0), 32.0);
    let widths: Vec<f32> = p
        .state
        .tabs
        .iter()
        .map(|t| {
            p.width(&t.title, FontStyle::Sans(12.5))
                .map(|w| (w.clamp(45.0, 160.0) + 88.0).min(tabs.width.max(100.0)))
        })
        .collect::<Result<_>>()?;
    let content = widths.iter().sum::<f32>();
    let (id, width, left, right, _) = p.state.tab_viewport.get();
    let active = p.state.active().id;
    let start = widths[..p.state.active_tab].iter().sum::<f32>();
    let end = start + widths[p.state.active_tab];
    let mut offset = p.horizontal_scroll(tabs, ScrollArea::Tabs, p.state.tab_scroll, content);
    if (id, width, left, right) != (active, tabs.width, start, end) {
        offset = offset.min(start).max(end - tabs.width);
    }
    p.state
        .tab_viewport
        .set((active, tabs.width, start, end, offset));
    p.clipped(tabs, |p| {
        let mut x = tabs.x - offset;
        for (index, tab) in p.state.tabs.iter().enumerate() {
            let rect = Rect::new(x, 8.0, widths[index] - 2.0, 32.0);
            let color = if index == p.state.active_tab {
                p.palette.base
            } else {
                p.interaction_color(
                    &HitTarget::Tab(tab.id),
                    p.palette.subtle_h.with_alpha(0.0),
                    p.palette.subtle_h,
                    p.palette.subtle_p,
                )
            };
            p.ctx.fill_rounded_rect(rect, 8.0, color);
            p.ctx.fill_rect(
                Rect::new(rect.x, rect.bottom() - 8.0, rect.width, 8.0),
                color,
            );
            p.focus_ring(rect, &HitTarget::Tab(tab.id));
            p.hit(rect, HitTarget::Tab(tab.id));
            let hive = super::presentation::hive_label(&tab.path);
            p.chip(Rect::new(x + 8.0, 15.0, 40.0, 18.0), hive)?;
            if tab.path.starts_with("\\\\") {
                p.ctx.draw_icon(
                    IconKind::Remote,
                    Rect::new(x + 54.0, 18.0, 12.0, 12.0),
                    p.palette.tx2,
                )?;
            }
            p.text(
                &tab.title,
                Rect::new(
                    x + 54.0
                        + if tab.path.starts_with("\\\\") {
                            16.0
                        } else {
                            0.0
                        },
                    8.0,
                    rect.width
                        - 80.0
                        - if tab.path.starts_with("\\\\") {
                            16.0
                        } else {
                            0.0
                        },
                    32.0,
                ),
                FontStyle::Sans(12.5),
                p.palette.tx,
            )?;
            p.icon_button(
                Rect::new(rect.right() - 25.0, 13.0, 22.0, 22.0),
                IconKind::Close,
                HitTarget::CloseTab(tab.id),
                p.state.tabs.len() > 1,
            )?;
            x += widths[index];
        }
        Ok(())
    })?;
    let plus_w = 28.0;
    let tab_strip_right = tabs.right() + 2.0 + plus_w;
    let last_tab_right = if content > 0.0 {
        tabs.x - offset + content - 2.0
    } else {
        tabs.x
    };
    let plus_x = (last_tab_right + 4.0)
        .max(tabs.x)
        .min((tab_strip_right - plus_w).max(tabs.x));
    p.icon_button(
        Rect::new(plus_x, 10.0, plus_w, 28.0),
        IconKind::Plus,
        HitTarget::NewTab,
        true,
    )
}
pub(crate) fn draw_controls(p: &mut Painter<'_, '_>, size: crate::Size) -> Result<()> {
    use crate::chrome::CaptionButton;
    for (button, icon, target) in [
        (
            CaptionButton::Minimize,
            IconKind::Minimize,
            HitTarget::Minimize,
        ),
        (
            CaptionButton::Maximize,
            if p.state.maximized {
                IconKind::Restore
            } else {
                IconKind::Maximize
            },
            HitTarget::Maximize,
        ),
        (
            CaptionButton::Close,
            IconKind::WindowClose,
            HitTarget::WindowClose,
        ),
    ] {
        let rect = button.rect(size);
        let close = target == HitTarget::WindowClose;
        let hover = if close {
            crate::theme::Color::from_hex(0xc42b1c)
        } else {
            p.palette.subtle_h
        };
        let bg = p.interaction_color(
            &target,
            hover.with_alpha(0.0),
            hover,
            if close {
                hover.with_alpha(0.8)
            } else {
                p.palette.subtle_p
            },
        );
        let ink = if close {
            p.interaction_color(
                &target,
                p.palette.tx,
                crate::theme::Color::from_hex(0xffffff),
                crate::theme::Color::from_hex(0xffffff),
            )
        } else {
            p.palette.tx
        };
        p.ctx.fill_rect(rect, bg);
        p.ctx.draw_icon(
            icon,
            Rect::new(rect.center().x - 5.0, rect.center().y - 5.0, 10.0, 10.0),
            ink,
        )?;
        p.focus_ring(rect, &target);
        p.hit(rect, target);
    }
    Ok(())
}

fn capsule(
    p: &mut Painter<'_, '_>,
    r: Rect,
    label: &str,
    icon: Option<IconKind>,
    target: HitTarget,
) -> Result<()> {
    let locked = target == HitTarget::ReadOnly && p.state.read_only_lock;
    let color = if locked {
        p.palette.warn_bg
    } else {
        p.palette.subtle_p
    };
    let color = p.interaction_color(&target, color, p.palette.subtle_h, p.palette.subtle_p);
    let ink = if locked {
        p.palette.warn
    } else {
        p.palette.tx2
    };
    p.ctx.draw_pill(
        r,
        color,
        if locked {
            p.palette.ctrl_st.with_alpha(0.0)
        } else {
            p.palette.ctrl_st
        },
        12.0,
    );
    if let Some(icon) = icon {
        p.ctx
            .draw_icon(icon, Rect::new(r.x + 9.0, r.y + 6.0, 12.0, 12.0), ink)?;
    }
    p.text(
        label,
        Rect::new(r.x + 25.0, r.y, r.width - 34.0, r.height),
        FontStyle::Sans(12.0),
        ink,
    )?;
    p.focus_ring(r, &target);
    p.hit(r, target);
    Ok(())
}
