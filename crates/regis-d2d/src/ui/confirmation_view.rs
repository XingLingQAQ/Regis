use super::{
    primitives::{ButtonStyle, FontStyle, Painter},
    *,
};
use crate::{Rect, Result};
use regis_core::shield::RiskTier;

pub(crate) fn draw(p: &mut Painter<'_, '_>, r: Rect) -> Result<()> {
    let (foot, body) = r.split_bottom(72.0);
    let body = body.inset(24.0);
    p.clipped(body, |p| content(p, body))?;
    p.ctx.fill_rect(
        foot.inset(crate::Insets::new(1.0, 0.0, 1.0, 1.0)),
        p.palette.layer2,
    );
    p.ctx
        .draw_hline(foot.x, foot.right(), foot.y, p.palette.div);
    let width = (foot.width - 56.0) / 2.0;
    p.button(
        Rect::new(foot.x + 24.0, foot.y + 20.0, width, 32.0),
        "取消",
        HitTarget::CloseOverlay,
        ButtonStyle::Normal,
    )?;
    p.button(
        Rect::new(foot.x + 32.0 + width, foot.y + 20.0, width, 32.0),
        "确认变更",
        HitTarget::ConfirmDanger,
        if p.state.can_confirm() {
            ButtonStyle::Primary
        } else {
            ButtonStyle::Disabled
        },
    )
}

fn content(p: &mut Painter<'_, '_>, r: Rect) -> Result<()> {
    let Some(guard) = &p.state.danger_guard else {
        return p.text(
            "没有待确认的操作",
            r.split_top(28.0).0,
            FontStyle::Sans(13.0),
            p.palette.tx2,
        );
    };
    let tier = p.state.confirmation_tier;
    let title = if guard.blocked {
        "此操作已被拦截"
    } else if tier == RiskTier::T0 {
        "修改系统关键位置？"
    } else {
        "确认注册表变更？"
    };
    p.text(
        title,
        r.split_top(28.0).0,
        FontStyle::Display(20.0),
        p.palette.tx,
    )?;
    let critical = tier == RiskTier::T0;
    let controls = if critical {
        100.0
    } else if tier == RiskTier::T1 {
        36.0
    } else {
        0.0
    };
    let list = Rect::new(
        r.x,
        r.y + 36.0,
        r.width,
        (r.height - 36.0 - controls).max(1.0),
    );
    let name = guard.path.rsplit('\\').next().unwrap_or_default();
    let mut intro = format!("目标：{}\n{}", guard.path, guard.detail);
    if critical {
        intro.push_str(&format!("\n需复输的键名：{name}"));
        if !p.state.rehearsing && guard.request_id != 0 {
            intro.push_str(
                "\n快照含敏感值，仅保存到受保护位置。不生成系统 hive；取消或核验失败将中止操作。",
            );
        }
    }
    for loss in &p.state.confirmation_losses {
        intro.push_str(&format!("\n不可还原：{loss}"));
    }
    super::preview_views::review(p, list, &intro, &p.state.confirmation_changes)?;
    if critical {
        if !p.state.rehearsing && guard.request_id != 0 && !guard.blocked {
            p.checkbox(
                Rect::new(r.x, list.bottom() + 1.0, r.width, 26.0),
                "先另存操作前快照（JSON，非 hive）",
                p.state.snapshot_before_confirmation == Some(guard.request_id),
                HitTarget::ConfirmBackup,
            )?;
        } else {
            p.text(
                "本版本不生成系统 hive 备份。",
                Rect::new(r.x, list.bottom() + 4.0, r.width, 24.0),
                FontStyle::Semibold(12.0),
                p.palette.bad,
            )?;
        }
        p.text(
            &format!("输入键名 {name} 继续（完整名称见上方）"),
            Rect::new(r.x, list.bottom() + 29.0, r.width, 24.0),
            FontStyle::Sans(12.0),
            p.palette.tx,
        )?;
        p.input(
            Rect::new(r.x, list.bottom() + 57.0, r.width, 34.0),
            &p.state.confirm_name,
            "键名必须完全匹配",
            TextFocus::ConfirmName,
        )?;
    } else if tier == RiskTier::T1 {
        p.checkbox(
            Rect::new(r.x, list.bottom() + 6.0, r.width, 30.0),
            "本次运行不再提示 T1 修改",
            p.state.confirmation_skip_t1,
            HitTarget::SkipT1,
        )?;
    }
    Ok(())
}
