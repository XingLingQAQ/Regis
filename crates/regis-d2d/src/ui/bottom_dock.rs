use super::{
    primitives::{ButtonStyle, FontStyle, Painter, row_range},
    *,
};
use crate::{IconKind, Rect, Result};
pub(crate) fn draw(p: &mut Painter<'_, '_>, r: Rect) -> Result<()> {
    let (header, body) = r.split_top(crate::theme::DOCK_HEAD_H);
    p.panel(header, p.palette.base);
    p.ctx.draw_hline(r.x, r.right(), r.y, p.palette.div);
    let mut tabs_right = r.x + 10.0;
    p.clipped(
        header.inset(crate::Insets::new(10.0, 0.0, 34.0, 0.0)),
        |p| {
            let mut x = r.x + 10.0;
            for (tab, title, count) in [
                (DockTab::Search, "搜索结果", p.state.search_results.len()),
                (DockTab::Watch, "变动监控", p.state.watch_events.len()),
                (DockTab::McpAudit, "MCP 审计", p.state.audit_logs.len()),
            ] {
                let label_width = p.width(title, FontStyle::Medium(11.5))?;
                let active = p.state.dock_tab == tab;
                let count = if count > 0 && (r.width >= 600.0 || active) {
                    count.to_string()
                } else {
                    String::new()
                };
                let badge_width = if count.is_empty() {
                    0.0
                } else {
                    p.width(&count, FontStyle::MonoSemibold(11.0))? + 6.0
                };
                let w = label_width + badge_width + 16.0;
                let rect = Rect::new(x, r.y + 5.0, w, 24.0);
                let label = if count.is_empty() {
                    title.into()
                } else {
                    format!("{title} {count}")
                };
                p.label_button(
                    rect,
                    &label,
                    HitTarget::DockTab(tab),
                    if active {
                        ButtonStyle::Active
                    } else {
                        ButtonStyle::Ghost
                    },
                    FontStyle::Medium(11.5),
                )?;
                x += w + 4.0;
            }
            tabs_right = x;
            Ok(())
        },
    )?;
    p.icon_button(
        Rect::new(r.right() - 30.0, r.y + 6.0, 22.0, 22.0),
        if p.state.dock_open {
            IconKind::ChevronDown
        } else {
            IconKind::ChevronUp
        },
        HitTarget::ToggleDock,
        true,
    )?;
    if !p.state.dock_open {
        let summary = match p.state.dock_tab {
            DockTab::Search => p
                .state
                .search_results
                .last()
                .map(|a| format!("{} · {}", a.name, a.path)),
            DockTab::Watch => p
                .state
                .watch_events
                .last()
                .map(|a| format!("{} · {}", a.time, a.detail)),
            DockTab::McpAudit => p
                .state
                .audit_logs
                .last()
                .map(|a| format!("{} · {} · {}", a.time, a.operation, a.status)),
        };
        if let Some(summary) = summary {
            p.text(
                &summary,
                Rect::new(
                    tabs_right + 8.0,
                    r.y,
                    (r.right() - tabs_right - 46.0).max(0.0),
                    36.0,
                ),
                FontStyle::Mono(11.5),
                p.palette.tx3,
            )?;
        }
        return Ok(());
    }
    let b = body.inset(crate::Insets::new(10.0, 6.0, 10.0, 6.0));
    let count = match p.state.dock_tab {
        DockTab::Search => p.state.search_results.len(),
        DockTab::McpAudit => p.state.audit_logs.len(),
        DockTab::Watch => p.state.watch_events.len(),
    };
    let offset = p.scroll(
        b,
        ScrollArea::Dock,
        p.state.dock_scroll,
        count as f32 * 29.0,
    );
    p.clipped(b, |p| {
        if count == 0 {
            return p.centered(
                match p.state.dock_tab {
                    DockTab::Search => "在 Ctrl+F 搜索中按 Ctrl+Enter 固定结果",
                    DockTab::Watch => "标记注册表键后，可在此查看实时变更",
                    DockTab::McpAudit => "暂无 MCP 审计记录",
                },
                b.split_top(60.0).0,
                FontStyle::Sans(12.0),
                p.palette.tx3,
            );
        }
        for i in row_range(count, offset, b.height, 29.0) {
            let row = Rect::new(b.x, b.y + i as f32 * 29.0 - offset, b.width, 29.0);
            let text = match p.state.dock_tab {
                DockTab::Search => {
                    let a = &p.state.search_results[i];
                    format!("{} · {}", a.name, a.path)
                }
                _ => {
                    let a = if p.state.dock_tab == DockTab::Watch {
                        &p.state.watch_events[i]
                    } else {
                        &p.state.audit_logs[i]
                    };
                    format!(
                        "[{}] {} → {} ({}) · {}",
                        a.time, a.source, a.operation, a.path, a.status
                    )
                }
            };
            p.row_background(row, &HitTarget::DockResult(i), false, 0.0);
            p.focus_ring(row, &HitTarget::DockResult(i));
            let badge_width = if p.state.dock_tab == DockTab::Search {
                let kind = p.state.search_results[i].reg_type;
                let width = p.badge_width(kind)?;
                p.badge(
                    Rect::new(row.right() - width - 6.0, row.y + 6.0, width, 17.0),
                    kind,
                )?;
                width + 12.0
            } else {
                0.0
            };
            p.text(
                &text,
                row.inset(crate::Insets::new(6.0, 0.0, 6.0 + badge_width, 0.0)),
                FontStyle::Mono(11.0),
                p.palette.tx2,
            )?;
            p.ctx
                .draw_hline(row.x, row.right(), row.bottom() - 1.0, p.palette.div_soft);
            p.hit(row, HitTarget::DockResult(i));
        }
        Ok(())
    })?;
    Ok(())
}
