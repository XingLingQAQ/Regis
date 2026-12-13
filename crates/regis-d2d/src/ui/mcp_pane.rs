use super::widgets::{badge::BadgeTone, diff::draw as diff};
use super::{
    primitives::{ButtonStyle, FontStyle, Painter, row_range},
    *,
};
use crate::{IconKind, Rect, Result, theme};

pub fn approval_height() -> f32 {
    420.0
}
pub fn queue_height(state: &UiState, body: Rect) -> f32 {
    (state.pending_approvals.len() as f32 * approval_height()).min(body.height)
}
pub(crate) fn draw(p: &mut Painter<'_, '_>, r: Rect) -> Result<()> {
    p.ctx.draw_vline(r.x, r.y, r.bottom(), p.palette.div);
    p.text(
        "MCP · 人工审批",
        Rect::new(r.x + 16.0, r.y + 12.0, r.width - 62.0, 28.0),
        FontStyle::Semibold(15.0),
        p.palette.tx,
    )?;
    p.icon_button(
        Rect::new(r.right() - 40.0, r.y + 12.0, 28.0, 28.0),
        IconKind::Close,
        if p.state.active_drawer == Some(ActiveDrawer::Mcp) {
            HitTarget::CloseOverlay
        } else {
            HitTarget::CloseRight
        },
        true,
    )?;
    let tabs = Rect::new(r.x + 12.0, r.y + 48.0, r.width - 24.0, 32.0);
    p.segmented_tabs(
        tabs,
        &["审批 / 审计", "配置", "安全"],
        match p.state.mcp_tab {
            McpTab::Conversation => 0,
            McpTab::Config => 1,
            McpTab::Security => 2,
        },
        false,
        |i| HitTarget::McpTab([McpTab::Conversation, McpTab::Config, McpTab::Security][i]),
    )?;
    let body = r.split_top(90.0).1;
    match p.state.mcp_tab {
        McpTab::Conversation => approvals(p, body),
        McpTab::Config => {
            let offset = p.scroll(body, ScrollArea::Mcp, p.state.mcp_scroll, 389.0);
            p.clipped(body, |p| {
                config(p, Rect::new(body.x, body.y - offset, body.width, 389.0))
            })
        }
        McpTab::Security => {
            let height = 266.0 + p.state.mcp_tools.len() as f32 * 33.0;
            let offset = p.scroll(body, ScrollArea::Mcp, p.state.mcp_scroll, height);
            p.clipped(body, |p| {
                security(p, Rect::new(body.x, body.y - offset, body.width, height))
            })
        }
    }
}
fn approvals(p: &mut Painter<'_, '_>, r: Rect) -> Result<()> {
    let count = p.state.pending_approvals.len();
    let content_h = count as f32 * approval_height() + p.state.audit_logs.len() as f32 * 180.0;
    let offset = p.scroll(
        r,
        ScrollArea::Approvals,
        p.state.approvals_scroll,
        content_h,
    );
    p.clipped(r, |p| {
        if content_h == 0.0 {
            return widgets::empty_state::draw(
                p,
                r,
                IconKind::Shield,
                "没有待审批提案",
                "AI 的写入请求将在这里展示；不会自动批准。",
                None,
            );
        }
        for i in row_range(count, offset, r.height, approval_height()) {
            approval(
                p,
                Rect::new(
                    r.x + 12.0,
                    r.y + i as f32 * approval_height() - offset,
                    r.width - 24.0,
                    approval_height() - 12.0,
                ),
                &p.state.pending_approvals[i],
            )?;
        }
        let logs_y = r.y + count as f32 * approval_height() - offset;
        for i in row_range(p.state.audit_logs.len(), r.y - logs_y, r.height, 180.0) {
            let log = &p.state.audit_logs[i];
            let card = Rect::new(r.x + 12.0, logs_y + i as f32 * 180.0, r.width - 24.0, 168.0);
            p.card(card);
            let blocked = matches!(log.status.as_str(), "blocked" | "denied" | "已拦截");
            let redacted = matches!(log.status.as_str(), "redacted" | "已脱敏");
            let (label, tone) = if blocked {
                ("已拦截", BadgeTone::Danger)
            } else if matches!(
                log.status.as_str(),
                "Error" | "Rejected" | "Expired" | "Stale"
            ) {
                (log.status.as_str(), BadgeTone::Danger)
            } else if matches!(log.status.as_str(), "Started" | "Queued" | "Approved") {
                (log.status.as_str(), BadgeTone::Warning)
            } else if redacted {
                ("已脱敏", BadgeTone::Neutral)
            } else {
                (log.status.as_str(), BadgeTone::Success)
            };
            p.text(
                &log.source,
                Rect::new(card.x + 14.0, card.y + 8.0, card.width - 94.0, 26.0),
                FontStyle::Semibold(13.0),
                p.palette.tx,
            )?;
            let pill = Rect::new(card.right() - 76.0, card.y + 12.0, 62.0, 20.0);
            p.status_badge(pill, label, tone)?;
            p.wrapped(
                &format!("{}\n{}", log.operation, log.path),
                Rect::new(card.x + 14.0, card.y + 42.0, card.width - 28.0, 48.0),
                FontStyle::Mono(11.5),
                p.palette.tx2,
            )?;
            p.wrapped(
                &log.detail,
                Rect::new(card.x + 14.0, card.y + 96.0, card.width - 28.0, 42.0),
                FontStyle::Sans(12.0),
                p.palette.tx,
            )?;
            p.text(
                &log.time,
                Rect::new(card.x + 14.0, card.y + 140.0, card.width - 28.0, 20.0),
                FontStyle::Mono(11.0),
                p.palette.tx3,
            )?;
        }
        Ok(())
    })
}
pub(crate) fn approval(p: &mut Painter<'_, '_>, r: Rect, a: &Approval) -> Result<()> {
    p.card(r);
    p.ctx.draw_icon(
        IconKind::Mcp,
        Rect::new(r.x + 14.0, r.y + 14.5, 15.0, 15.0),
        p.palette.tx2,
    )?;
    p.text(
        "变更提案",
        Rect::new(r.x + 37.0, r.y + 8.0, r.width - 120.0, 28.0),
        FontStyle::Semibold(13.0),
        p.palette.tx,
    )?;
    let tag = Rect::new(r.right() - 72.0, r.y + 12.0, 58.0, 20.0);
    p.status_badge(tag, "待审批", BadgeTone::Warning)?;
    p.ctx.draw_hline(r.x, r.right(), r.y + 44.0, p.palette.div);
    p.text(
        "客户端自报名称（未验证）· 宿主风险评估",
        Rect::new(r.x + 14.0, r.y + 52.0, r.width - 28.0, 22.0),
        FontStyle::Sans(12.0),
        p.palette.tx3,
    )?;
    p.wrapped(
        p.state
            .approval_reasons
            .get(&a.id)
            .map_or("来源未提供。请独立核对路径和数据。", String::as_str),
        Rect::new(r.x + 14.0, r.y + 78.0, r.width - 28.0, 48.0),
        FontStyle::Sans(13.0),
        p.palette.tx,
    )?;
    p.text(
        &a.path,
        Rect::new(r.x + 14.0, r.y + 132.0, r.width - 28.0, 20.0),
        FontStyle::Mono(11.0),
        p.palette.tx2,
    )?;
    diff(
        p,
        Rect::new(r.x + 14.0, r.y + 156.0, r.width - 28.0, 44.0),
        &format!("- {} · {}", a.name, a.reg_type),
        a.before.as_deref().unwrap_or("（不存在）"),
        false,
    )?;
    if let Some(after) = &a.after {
        diff(
            p,
            Rect::new(r.x + 14.0, r.y + 200.0, r.width - 28.0, 44.0),
            "+ 新值",
            after,
            true,
        )?;
    }
    p.ctx.fill_rounded_rect(
        Rect::new(r.x + 14.0, r.y + 252.0, r.width - 28.0, 40.0),
        4.0,
        p.palette.warn_bg,
    );
    p.wrapped(
        "逐条人工审批。批准前会重新读取旧值，发现冲突则停止写入。",
        Rect::new(r.x + 22.0, r.y + 256.0, r.width - 44.0, 32.0),
        FontStyle::Sans(12.0),
        p.palette.warn,
    )?;
    p.checkbox(
        Rect::new(r.x + 14.0, r.y + 300.0, r.width - 28.0, 26.0),
        "我已核对路径和数据",
        p.state.approval_verified.contains(&a.id),
        HitTarget::VerifyApproval(a.id),
    )?;
    let button_w = (r.width - 36.0) / 2.0;
    let reject = Rect::new(r.x + 14.0, r.y + 336.0, button_w, 32.0);
    p.button(
        reject,
        "拒绝",
        HitTarget::Reject(a.id),
        if a.submitting {
            ButtonStyle::Disabled
        } else {
            ButtonStyle::Normal
        },
    )?;
    if p.state.keyboard_focus.is_none() {
        p.ctx
            .stroke_rounded_rect(reject.inset(2.0), 3.0, p.palette.focus, 2.0);
    }
    let wait = p.state.approval_wait_remaining(a.id);
    let enabled = wait.is_zero()
        && p.state.approval_verified.contains(&a.id)
        && !a.submitting
        && !p.state.read_only_lock;
    p.button(
        Rect::new(reject.right() + 8.0, reject.y, button_w, 32.0),
        if !wait.is_zero() {
            "批准 · 1 秒"
        } else {
            "批准并写入"
        },
        HitTarget::Approve(a.id),
        if enabled {
            ButtonStyle::Primary
        } else {
            ButtonStyle::Disabled
        },
    )?;
    p.text(
        a.error.as_deref().unwrap_or(if a.submitting {
            "正在提交审批…"
        } else {
            "T0 请求由核心硬拦截；不进入审批。"
        }),
        Rect::new(r.x + 14.0, r.y + 376.0, r.width - 28.0, 24.0),
        FontStyle::Sans(11.5),
        if a.error.is_some() {
            p.palette.bad
        } else {
            p.palette.tx3
        },
    )
}
fn config(p: &mut Painter<'_, '_>, r: Rect) -> Result<()> {
    let r = r.inset(12.0);
    p.card(r.split_top(112.0).0);
    p.text(
        if p.state.mcp_enabled {
            "MCP · 已启用"
        } else {
            "MCP · 已停用"
        },
        Rect::new(r.x + 11.0, r.y + 8.0, r.width - 100.0, 25.0),
        FontStyle::Semibold(12.0),
        p.palette.tx,
    )?;
    p.text(
        if p.state.mcp_pipe_running {
            "stdio 管道 · 运行中"
        } else {
            "stdio 管道 · 未运行"
        },
        Rect::new(r.x + 11.0, r.y + 37.0, r.width - 22.0, 24.0),
        FontStyle::Mono(11.0),
        p.palette.tx3,
    )?;
    p.button(
        Rect::new(r.right() - 72.0, r.y + 10.0, 60.0, 25.0),
        if p.state.mcp_enabled {
            "停止"
        } else {
            "启动"
        },
        HitTarget::ToggleMcp,
        ButtonStyle::Normal,
    )?;
    if p.state.mcp_connected {
        p.text(
            &format!("http://127.0.0.1:{}/mcp", p.state.mcp_port),
            Rect::new(r.x + 11.0, r.y + 61.0, r.width - 22.0, 22.0),
            FontStyle::Mono(11.0),
            p.palette.tx,
        )?;
        p.button(
            Rect::new(r.x + 11.0, r.y + 84.0, r.width - 22.0, 23.0),
            "复制 HTTP 令牌至剪贴板（敏感）",
            HitTarget::CopyMcpToken,
            ButtonStyle::Normal,
        )?;
    } else {
        p.text(
            "HTTP · 未运行",
            Rect::new(r.x + 11.0, r.y + 65.0, r.width - 22.0, 25.0),
            FontStyle::Mono(11.0),
            p.palette.tx3,
        )?;
    }
    p.text(
        "客户端接入 JSON",
        Rect::new(r.x, r.y + 120.0, r.width - 90.0, 25.0),
        FontStyle::Semibold(11.0),
        p.palette.tx3,
    )?;
    p.button(
        Rect::new(r.right() - 80.0, r.y + 120.0, 80.0, 25.0),
        "复制 JSON",
        HitTarget::CopyMcpConfig,
        ButtonStyle::Normal,
    )?;
    p.card(Rect::new(r.x, r.y + 155.0, r.width, 210.0));
    p.wrapped(
        &p.state.mcp_config,
        Rect::new(r.x + 12.0, r.y + 167.0, r.width - 24.0, 186.0),
        FontStyle::Mono(11.5),
        p.palette.tx,
    )
}
fn security(p: &mut Painter<'_, '_>, r: Rect) -> Result<()> {
    let r = r.inset(12.0);
    p.text(
        "写入审批策略",
        r.split_top(24.0).0,
        FontStyle::Semibold(11.0),
        p.palette.tx3,
    )?;
    let mut y = r.y + 29.0;
    for (policy, label) in [
        (McpPolicy::ReadOnly, "Read-Only · 仅允许读取与搜索"),
        (
            McpPolicy::HumanInTheLoop,
            "Human-in-the-Loop · 写入需人工审批",
        ),
        (McpPolicy::SafePaths, "Auto-Approve · 仅放行安全路径"),
    ] {
        if policy == McpPolicy::SafePaths && !p.state.mcp_allowlist_ready {
            p.text(
                "自动审批不可用 · 暂无有效人工白名单",
                Rect::new(r.x, y, r.width, 28.0),
                FontStyle::Sans(11.0),
                p.palette.tx3,
            )?;
            y += 35.0;
            continue;
        }
        p.button(
            Rect::new(r.x, y, r.width, 28.0),
            label,
            HitTarget::McpPolicy(policy),
            if policy == p.state.mcp_policy {
                ButtonStyle::Primary
            } else {
                ButtonStyle::Normal
            },
        )?;
        y += 35.0;
    }
    y += 12.0;
    for (i, (name, enabled)) in p.state.mcp_tools.iter().enumerate() {
        p.text(
            name,
            Rect::new(r.x, y, r.width - 62.0, 28.0),
            FontStyle::Mono(11.5),
            p.palette.tx,
        )?;
        p.button(
            Rect::new(r.right() - 52.0, y, 52.0, 25.0),
            if *enabled { "已启用" } else { "已关闭" },
            HitTarget::McpTool(i),
            ButtonStyle::Normal,
        )?;
        y += 33.0;
    }
    p.ctx.draw_pill(
        Rect::new(r.x, y + 16.0, r.width, 80.0),
        p.palette.bad_bg,
        p.palette.bad,
        theme::R_MD,
    );
    p.wrapped(
        "硬拦截保护路径\nWinlogon · Services · IFEO · SAM\nAI 永不可直接覆写",
        Rect::new(r.x + 11.0, y + 26.0, r.width - 22.0, 60.0),
        FontStyle::Mono(11.0),
        p.palette.bad,
    )
}
