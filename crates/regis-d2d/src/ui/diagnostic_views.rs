use super::{
    primitives::{ButtonStyle, FontStyle, Painter, row_range},
    *,
};
use crate::{IconKind, Rect, Result};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DiagnosticView {
    Linter,
    Bloat,
    Snapshots,
    Differences,
}

impl DiagnosticView {
    pub(crate) fn from_modal(modal: ActiveModal) -> Option<Self> {
        match modal {
            ActiveModal::Toolbox(ToolboxTab::Linter) => Some(Self::Linter),
            ActiveModal::Toolbox(ToolboxTab::Bloat) => Some(Self::Bloat),
            ActiveModal::Toolbox(ToolboxTab::Snapshot) => Some(Self::Snapshots),
            ActiveModal::SnapshotDiff => Some(Self::Differences),
            _ => None,
        }
    }

    pub(crate) fn kind(self) -> DiagnosticKind {
        match self {
            Self::Linter => DiagnosticKind::Linter,
            Self::Bloat => DiagnosticKind::Bloat,
            Self::Snapshots => DiagnosticKind::Snapshot,
            Self::Differences => DiagnosticKind::SnapshotDiff,
        }
    }

    fn slot(self, state: &UiState) -> &DiagnosticTaskSlot {
        state.diagnostic_slot(self.kind())
    }

    pub(crate) fn count(self, state: &UiState) -> usize {
        match self {
            Self::Snapshots => state.snapshots.len(),
            Self::Differences => state.snapshot_diff.len(),
            Self::Linter | Self::Bloat => self.slot(state).results.len(),
        }
    }

    pub(crate) fn height(self, state: &UiState) -> f32 {
        let slot = self.slot(state);
        if slot.is_busy() {
            return 300.0;
        }
        if slot.cancelled || matches!(slot.state, LoadState::Error(_)) || self.count(state) == 0 {
            return 280.0;
        }
        let stride = if self == Self::Differences {
            134.0
        } else {
            74.0
        };
        (208.0 + self.count(state) as f32 * stride).min(580.0)
    }

    fn summary(self, state: &UiState) -> String {
        let slot = self.slot(state);
        match self {
            Self::Snapshots => format!(
                "{} 份基线快照 · 选择一份与当前子树对比",
                state.snapshots.len()
            ),
            Self::Differences => format!(
                "已扫描 {} 个键 · {} 处差异",
                slot.progress,
                state.snapshot_diff.len()
            ),
            Self::Linter => format!(
                "已扫描 {} 个键 · {} 条死链",
                slot.progress,
                slot.results.len()
            ),
            Self::Bloat => format!(
                "已扫描 {} 个键 · {} 项大小统计",
                slot.progress,
                slot.results.len()
            ),
        }
    }
}

pub(crate) fn draw(p: &mut Painter<'_, '_>, bounds: Rect, view: DiagnosticView) -> Result<()> {
    let (footer, body) = bounds.split_top(52.0).1.split_bottom(52.0);
    let mut body = body.inset(16.0);
    if matches!(view, DiagnosticView::Linter | DiagnosticView::Bloat) {
        let (scope, content) = body.split_top(38.0);
        p.segmented_tabs(
            Rect::new(scope.x, scope.y, 260.0, 30.0),
            &["全局扫描", "仅当前键"],
            usize::from(!p.state.diagnostic_global),
            false,
            |i| HitTarget::DiagnosticScope(i == 0),
        )?;
        body = content;
    }
    let is_busy = view.slot(p.state).is_busy();
    p.clipped(body, |p| {
        let slot = view.slot(p.state);
        if slot.is_busy() {
            return loading(p, body, view);
        }
        if slot.cancelled {
            let progress = slot.progress;
            return super::empty_state::draw(
                p,
                body,
                IconKind::Close,
                "任务已取消",
                &format!("已扫描 {progress} 个键。可以重新执行，注册表未被修改。"),
                None,
            );
        }
        if let LoadState::Error(error) = &slot.state {
            return super::empty_state::draw(p, body, IconKind::Missing, "任务未完成", error, None);
        }
        let summary = view.summary(p.state);
        if view.count(p.state) == 0 {
            return super::empty_state::draw(
                p,
                body,
                IconKind::Check,
                if view == DiagnosticView::Differences {
                    "对比完成，没有差异"
                } else {
                    "扫描完成"
                },
                &summary,
                None,
            );
        }
        p.text(
            &summary,
            Rect::new(body.x, body.y, body.width, 24.0),
            FontStyle::Sans(12.0),
            p.palette.tx2,
        )?;
        let list = body.split_top(36.0).1;
        if view == DiagnosticView::Differences {
            super::preview_views::changes(
                p,
                list,
                &p.state.snapshot_diff,
                &p.state.snapshot_diff_state,
            )
        } else {
            results(p, list, view)
        }
    })?;
    p.ctx.draw_hline(
        footer.x + 1.0,
        footer.right() - 1.0,
        footer.y,
        p.palette.div,
    );
    let (label, target) = if is_busy {
        ("取消扫描", HitTarget::CancelTool(view.kind()))
    } else {
        match view {
            DiagnosticView::Linter => ("重新扫描", HitTarget::RunLinter),
            DiagnosticView::Bloat => ("重新分析", HitTarget::RunBloat),
            DiagnosticView::Snapshots => ("捕获新快照", HitTarget::TakeSnapshot),
            DiagnosticView::Differences => ("返回快照", HitTarget::Snapshot),
        }
    };
    p.button(
        Rect::new(footer.x + 16.0, footer.y + 10.0, 112.0, 32.0),
        label,
        target,
        ButtonStyle::Normal,
    )?;
    p.button(
        Rect::new(footer.right() - 100.0, footer.y + 10.0, 84.0, 32.0),
        "关闭",
        HitTarget::CloseOverlay,
        ButtonStyle::Normal,
    )
}

fn loading(p: &mut Painter<'_, '_>, body: Rect, view: DiagnosticView) -> Result<()> {
    let title = match view {
        DiagnosticView::Snapshots => "正在捕获基线快照…",
        DiagnosticView::Differences => "正在捕获当前子树并对比…",
        DiagnosticView::Linter => "正在检查失效引用…",
        DiagnosticView::Bloat => "正在统计子树大小…",
    };
    let slot = view.slot(p.state);
    widgets::empty_state::loading(
        p,
        body,
        title,
        &format!("已扫描 {} 个键 · {}", slot.progress, slot.path),
    )
}

fn results(p: &mut Painter<'_, '_>, list: Rect, view: DiagnosticView) -> Result<()> {
    let count = view.count(p.state);
    let offset = p.scroll(
        list,
        ScrollArea::Overlay,
        p.state.overlay_scroll,
        count as f32 * 74.0,
    );
    p.clipped(list, |p| {
        for i in row_range(count, offset, list.height, 74.0) {
            let row = Rect::new(list.x, list.y + i as f32 * 74.0 - offset, list.width, 64.0);
            p.card(row);
            if view != DiagnosticView::Snapshots {
                p.hit(row, HitTarget::DiagnosticRow(i));
            }
            let (title, detail, label, target) = if view == DiagnosticView::Snapshots {
                let snapshot = &p.state.snapshots[i];
                (
                    snapshot.title.clone(),
                    snapshot.detail.clone(),
                    "对比差异",
                    HitTarget::CompareSnapshot(snapshot.id),
                )
            } else {
                let result = &view.slot(p.state).results[i];
                let detail = if view == DiagnosticView::Bloat {
                    format!(
                        "{} · {}",
                        super::presentation::byte_size(result.bytes),
                        result.detail
                    )
                } else {
                    format!("{} · {}", result.title, result.detail)
                };
                (result.path.clone(), detail, "定位", HitTarget::ToolJump(i))
            };
            p.text(
                &title,
                Rect::new(row.x + 12.0, row.y + 8.0, row.width - 124.0, 22.0),
                FontStyle::Mono(11.5),
                p.palette.tx,
            )?;
            p.text(
                &detail,
                Rect::new(row.x + 12.0, row.y + 34.0, row.width - 124.0, 20.0),
                FontStyle::Sans(12.0),
                p.palette.tx2,
            )?;
            p.button(
                Rect::new(row.right() - 96.0, row.y + 18.0, 84.0, 28.0),
                label,
                target,
                ButtonStyle::Normal,
            )?;
        }
        Ok(())
    })
}
