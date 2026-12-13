use super::{
    primitives::{ButtonStyle, FontStyle, Painter},
    *,
};
use crate::{IconKind, Rect, Result};

pub(crate) fn draw(p: &mut Painter<'_, '_>, r: Rect) -> Result<()> {
    p.ctx.fill_rect(r, p.palette.base);
    for (i, icon, target, enabled) in [
        (
            0,
            IconKind::ArrowLeft,
            HitTarget::Back,
            p.state.active().can_back,
        ),
        (
            1,
            IconKind::ArrowRight,
            HitTarget::Forward,
            p.state.active().can_forward,
        ),
        (
            2,
            IconKind::ArrowUp,
            HitTarget::Up,
            p.state.path().contains('\\'),
        ),
        (3, IconKind::Refresh, HitTarget::Refresh, true),
    ] {
        p.icon_button(
            Rect::new(r.x + 10.0 + i as f32 * 34.0, r.y + 8.0, 32.0, 32.0),
            icon,
            target,
            enabled,
        )?;
    }
    let actions_x = r.right() - 220.0;
    let linter_running = p.state.linter_slot.is_busy();
    let bloat_running = p.state.bloat_slot.is_busy();
    let snapshot_running = p.state.snapshot_slot.is_busy();
    let linter_open = p.state.active_modal == Some(ActiveModal::Toolbox(ToolboxTab::Linter));
    let bloat_open = p.state.active_modal == Some(ActiveModal::Toolbox(ToolboxTab::Bloat));
    let snapshot_open = matches!(
        p.state.active_modal,
        Some(ActiveModal::Toolbox(ToolboxTab::Snapshot) | ActiveModal::SnapshotDiff)
    );
    for (i, (icon, target, enabled)) in [
        (IconKind::Shield, HitTarget::Rehearsal, true),
        (IconKind::Missing, HitTarget::RunLinter, true),
        (IconKind::Layers, HitTarget::Snapshot, true),
        (IconKind::Bytes, HitTarget::RunBloat, true),
        (IconKind::Record, HitTarget::Record, true),
        (IconKind::History, HitTarget::History, true),
        (IconKind::Settings, HitTarget::Settings, true),
    ]
    .into_iter()
    .enumerate()
    {
        let active = (target == HitTarget::Rehearsal && p.state.rehearsing)
            || (target == HitTarget::Record && p.state.recording)
            || (target == HitTarget::RunLinter && (linter_running || linter_open))
            || (target == HitTarget::Snapshot && (snapshot_running || snapshot_open))
            || (target == HitTarget::RunBloat && (bloat_running || bloat_open));
        let btn_rect = Rect::new(actions_x + i as f32 * 30.0, r.y + 8.0, 28.0, 32.0);
        let style = if !enabled {
            ButtonStyle::Disabled
        } else if active {
            ButtonStyle::Active
        } else {
            ButtonStyle::Ghost
        };
        if target == HitTarget::Record {
            let ink = p.button_face(btn_rect, target, style);
            let center = btn_rect.center();
            let outer_r = 6.0;
            p.ctx.stroke_rounded_rect(
                Rect::new(
                    center.x - outer_r,
                    center.y - outer_r,
                    outer_r * 2.0,
                    outer_r * 2.0,
                ),
                outer_r,
                ink,
                1.25,
            );
            if p.state.recording {
                p.ctx.fill_circle(center.x, center.y, 2.8, p.palette.bad);
            } else {
                let inner_r = 2.2;
                p.ctx.stroke_rounded_rect(
                    Rect::new(
                        center.x - inner_r,
                        center.y - inner_r,
                        inner_r * 2.0,
                        inner_r * 2.0,
                    ),
                    inner_r,
                    ink,
                    1.15,
                );
            }
        } else {
            p.styled_icon_button(btn_rect, icon, target, style)?;
        }
    }
    if p.state.recording {
        p.ctx.fill_circle(
            actions_x + 4.0 * 30.0 + 23.0,
            r.y + 13.0,
            3.0,
            p.palette.bad,
        );
    }
    p.ctx
        .draw_vline(actions_x - 8.0, r.y + 14.0, r.y + 34.0, p.palette.div);
    let search_w = if r.width < 1100.0 { 184.0 } else { 240.0 };
    let search = Rect::new(actions_x - search_w - 20.0, r.y + 7.0, search_w, 34.0);
    let has_clear = !p.state.search.query.is_empty() || p.state.search_active;
    p.input(
        search,
        &p.state.search.query,
        "搜索注册表... (Ctrl+F)",
        TextFocus::Search,
    )?;
    if has_clear {
        p.icon_button(
            Rect::new(search.right() - 28.0, search.y + 5.0, 24.0, 24.0),
            IconKind::Close,
            if p.state.search.query.is_empty() {
                HitTarget::CloseSearch
            } else {
                HitTarget::ClearSearch
            },
            true,
        )?;
    }
    let addr = Rect::new(r.x + 154.0, r.y + 7.0, search.x - r.x - 162.0, 34.0);
    p.ctx
        .draw_pill(addr, p.palette.ctrl, p.palette.ctrl_st, 6.0);
    let crumbs = Rect::new(
        addr.x + 28.0,
        addr.y + 2.0,
        (addr.width - 242.0).max(0.0),
        30.0,
    );
    p.ctx.draw_icon(
        IconKind::Folder,
        Rect::new(addr.x + 10.0, addr.y + 10.0, 14.0, 14.0),
        p.palette.tx2,
    )?;
    if p.state.text_focus == Some(TextFocus::Address) {
        return p.input(
            addr,
            &p.state.address_input,
            "输入注册表路径",
            TextFocus::Address,
        );
    } else {
        p.hit(crumbs, HitTarget::Focus(TextFocus::Address));
        p.clipped(crumbs, |p| {
            let parts: Vec<_> = p.state.path().split('\\').collect();
            let widths: Vec<_> = parts
                .iter()
                .map(|part| p.width(part, FontStyle::Sans(12.5)).map(|w| w + 26.0))
                .collect::<Result<_>>()?;
            let total: f32 = widths.iter().sum();
            let mut x = crumbs.x;
            if total > crumbs.width && parts.len() > 1 {
                // Keep a complete root and final component instead of clipping
                // arbitrary characters. The ellipsis opens the full editable path.
                let root = super::presentation::hive_label(p.state.path());
                if crumbs.width >= 116.0 && !parts[0].is_empty() {
                    let w = (p.width(root, FontStyle::Sans(12.5))? + 16.0)
                        .min(crumbs.width - 62.0);
                    p.label_button(
                        Rect::new(x, crumbs.y + 2.0, w, 26.0),
                        root,
                        HitTarget::Breadcrumb(parts[0].to_owned()),
                        ButtonStyle::Ghost,
                        FontStyle::Sans(12.5),
                    )?;
                    x += w;
                }
                if crumbs.width > 52.0 {
                    p.label_button(
                        Rect::new(x, crumbs.y + 2.0, 26.0, 26.0),
                        "…",
                        HitTarget::Focus(TextFocus::Address),
                        ButtonStyle::Ghost,
                        FontStyle::Sans(12.5),
                    )?;
                    x += 26.0;
                }
                return p.label_button(
                    Rect::new(x, crumbs.y + 2.0, (crumbs.right() - x).max(0.0), 26.0),
                    parts.last().unwrap(),
                    HitTarget::Focus(TextFocus::Address),
                    ButtonStyle::Ghost,
                    FontStyle::Sans(12.5),
                );
            }
            for (i, part) in parts.iter().enumerate() {
                let path = parts[..=i].join("\\");
                let rect = Rect::new(x, crumbs.y + 2.0, widths[i] - 14.0, 26.0);
                p.label_button(
                    rect,
                    part,
                    HitTarget::Breadcrumb(path),
                    ButtonStyle::Ghost,
                    FontStyle::Sans(12.5),
                )?;
                if i + 1 < parts.len() {
                    p.ctx.draw_icon(
                        IconKind::ChevronRight,
                        Rect::new(rect.right() + 2.0, crumbs.y + 11.0, 8.0, 8.0),
                        p.palette.tx3,
                    )?;
                }
                x += widths[i];
            }
            Ok(())
        })?;
    }
    let segment = Rect::new(addr.right() - 206.0, addr.y + 3.0, 96.0, 28.0);
    p.segmented_tabs(
        segment,
        &["64 位", "32 位"],
        usize::from(p.state.view_32),
        true,
        |i| {
            if (i == 1) == p.state.view_32 {
                HitTarget::Disabled(Box::new(HitTarget::MirrorWow64))
            } else {
                HitTarget::MirrorWow64
            }
        },
    )?;
    p.label_button(
        Rect::new(addr.right() - 105.0, addr.y + 4.0, 74.0, 26.0),
        if super::presentation::hive_label(p.state.path()) == "HKCU" {
            "↔ HKLM"
        } else {
            "↔ HKCU"
        },
        HitTarget::MirrorHive,
        if p.state.can_mirror_hive() {
            ButtonStyle::Ghost
        } else {
            ButtonStyle::Disabled
        },
        FontStyle::Mono(11.0),
    )?;
    p.icon_button(
        Rect::new(addr.right() - 31.0, addr.y + 3.0, 28.0, 28.0),
        if p.state.bookmarks.iter().any(|b| b.path == p.state.path()) {
            IconKind::StarFilled
        } else {
            IconKind::Star
        },
        HitTarget::ToggleBookmark,
        true,
    )
}
