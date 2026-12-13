use super::{
    DiagnosticKind, HitTarget,
    primitives::{FontStyle, Painter},
};
use crate::{IconKind, Rect, Result};
pub(crate) fn draw(p: &mut Painter<'_, '_>, r: Rect) -> Result<()> {
    p.ctx.fill_rect(r, p.palette.base);
    p.ctx.draw_hline(r.x, r.right(), r.y, p.palette.div);
    let segments = [
        format!(
            "{} · {} 位",
            if p.state.pro_mode {
                "Native NT"
            } else {
                "Win32"
            },
            if p.state.view_32 { 32 } else { 64 }
        ),
        if p.state.software_rendering {
            "CPU".into()
        } else {
            p.state.render_label.clone()
        },
        format!(
            "{} 个值 · {} 个子键",
            p.state.current_values.len(),
            p.state.subkey_count
        ),
        format!(
            "MCP stdio · {}",
            if p.state.mcp_connected {
                "已连接"
            } else {
                "未连接"
            }
        ),
        format!("撤销 {} 步", p.state.undo_depth),
    ];
    let memory = p
        .state
        .memory_bytes
        .map(|b| format!("{:.1} MB", b as f64 / 1_048_576.0));
    let memory_w = match &memory {
        Some(text) => p.width(text, FontStyle::Mono(12.0))? + 20.0,
        None => 0.0,
    };
    let diag_pills: Vec<(DiagnosticKind, String, f32)> = p
        .state
        .background_running_diagnostics()
        .into_iter()
        .map(|kind| {
            let progress = p.state.diagnostic_slot(kind).progress;
            let text = if progress > 0 {
                format!("{} {}…", kind.running_label(), progress)
            } else {
                format!("{}…", kind.running_label())
            };
            let w = p.width(&text, FontStyle::Mono(11.0))? + 24.0;
            Ok((kind, text, w))
        })
        .collect::<Result<_>>()?;
    let diag_pills_w: f32 = diag_pills.iter().map(|(_, _, w)| *w + 10.0).sum();
    let index_pill = if p.state.app_filter.index_in_progress {
        if p.state.app_filter.index_progress > 0.0 {
            let pct = (p.state.app_filter.index_progress.clamp(0.0, 1.0) * 100.0).round() as u32;
            Some(format!("索引中 {pct}%"))
        } else {
            Some("索引中…".into())
        }
    } else {
        None
    };
    let index_pill_w = match &index_pill {
        Some(text) => p.width(text, FontStyle::Mono(11.0))? + 24.0,
        None => 0.0,
    };
    let pills_w = diag_pills_w
        + if index_pill_w > 0.0 {
            index_pill_w + 10.0
        } else {
            0.0
        };
    let right_x = r.right() - memory_w - 112.0 - pills_w;
    p.clipped(
        Rect::new(r.x, r.y, (right_x - r.x - 8.0).max(0.0), r.height),
        |p| {
            let mut x = r.x + 6.0;
            for (i, text) in segments.iter().enumerate() {
                let font = if matches!(i, 0 | 2 | 4) {
                    FontStyle::Mono(12.0)
                } else {
                    FontStyle::Sans(12.0)
                };
                let w = p.width(text, font)? + 20.0;
                if i > 0 {
                    p.ctx
                        .draw_vline(x, r.y + 8.0, r.bottom() - 8.0, p.palette.div);
                }
                p.text(
                    text,
                    Rect::new(x + 10.0, r.y, w - 20.0, r.height),
                    font,
                    p.palette.tx2,
                )?;
                x += w;
            }
            Ok(())
        },
    )?;
    let mut status_x = right_x;
    for (kind, pill_text, pill_w) in &diag_pills {
        let pill = Rect::new(status_x, r.y + 5.0, *pill_w, 18.0);
        let target = HitTarget::ResumeDiagnostic(*kind);
        let hovered = p.state.hovered.as_ref() == Some(&target);
        let fill = if hovered {
            p.palette.sel_h
        } else {
            p.palette.sel
        };
        p.ctx
            .draw_pill(pill, fill, p.palette.ac.with_alpha(0.35), 9.0);
        p.spinner(Rect::new(pill.x + 6.0, pill.y + 4.0, 10.0, 10.0));
        p.text(
            pill_text,
            Rect::new(
                pill.x + 19.0,
                pill.y,
                (pill.width - 24.0).max(0.0),
                pill.height,
            ),
            FontStyle::Mono(11.0),
            p.selected_ink(p.palette.ac),
        )?;
        p.focus_ring(pill, &target);
        p.hit(pill, target);
        status_x += *pill_w + 10.0;
    }
    if let Some(pill_text) = &index_pill {
        let pill = Rect::new(status_x, r.y + 5.0, index_pill_w, 18.0);
        p.ctx.fill_rounded_rect(pill, 9.0, p.palette.sel);
        p.spinner(Rect::new(pill.x + 6.0, pill.y + 4.0, 10.0, 10.0));
        p.text(
            pill_text,
            Rect::new(
                pill.x + 19.0,
                pill.y,
                (pill.width - 24.0).max(0.0),
                pill.height,
            ),
            FontStyle::Mono(11.0),
            p.selected_ink(p.palette.ac),
        )?;
        status_x += index_pill_w + 10.0;
    }
    p.ctx.draw_icon(
        IconKind::Shield,
        Rect::new(status_x, r.y + 8.0, 12.0, 12.0),
        p.palette.ok,
    )?;
    p.text(
        "护盾已开启",
        Rect::new(status_x + 18.0, r.y, 82.0, r.height),
        FontStyle::Sans(12.0),
        p.palette.tx2,
    )?;
    if let Some(memory) = memory {
        p.text(
            &memory,
            Rect::new(r.right() - memory_w + 10.0, r.y, memory_w - 20.0, r.height),
            FontStyle::Mono(12.0),
            p.palette.tx2,
        )?;
    }
    Ok(())
}
