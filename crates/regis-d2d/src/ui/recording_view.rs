use super::{
    primitives::{ButtonStyle, FontStyle, Painter, row_range},
    *,
};
use crate::{IconKind, Rect, Result};

pub(crate) fn draw(p: &mut Painter<'_, '_>, bounds: Rect) -> Result<()> {
    let (toolbar, list) = bounds.split_top(52.0);
    p.button(
        Rect::new(toolbar.right() - 128.0, toolbar.y + 8.0, 128.0, 32.0),
        "开始新录制",
        HitTarget::StartRecording,
        if p.state.recording {
            ButtonStyle::Disabled
        } else {
            ButtonStyle::Primary
        },
    )?;
    if let Some(index) = p.state.recording_selected {
        let recording = &p.state.recordings[index];
        p.button(
            Rect::new(toolbar.x, toolbar.y + 8.0, 110.0, 32.0),
            "返回录制历史",
            HitTarget::RecordingList,
            ButtonStyle::Ghost,
        )?;
        if recording.changes.is_empty() {
            return super::widgets::empty_state::draw(
                p,
                list,
                IconKind::Record,
                "本次录制未检测到任何注册表修改",
                &format!(
                    "{} · 录制时长 {:.1} 秒",
                    recording.time,
                    recording.duration_ms as f64 / 1000.0
                ),
                None,
            );
        }
        let (summary, list) = list.split_top(28.0);
        p.text(
            &format!(
                "{} · {:.1} 秒 · {} 处变更",
                recording.time,
                recording.duration_ms as f64 / 1000.0,
                recording.changes.len()
            ),
            summary,
            FontStyle::Sans(12.0),
            p.palette.tx2,
        )?;
        return super::preview_views::changes(p, list, &recording.changes, &LoadState::Ready);
    }
    p.text(
        "自动保存到配置目录 / recordings",
        Rect::new(toolbar.x, toolbar.y, toolbar.width - 150.0, 48.0),
        FontStyle::Sans(12.0),
        p.palette.tx2,
    )?;
    if p.state.recordings.is_empty() {
        return super::widgets::empty_state::draw(
            p,
            list,
            IconKind::Record,
            "暂无录制历史",
            "开始新录制，记录当前键及子键的修改；停止后自动保存并展示差异。",
            None,
        );
    }
    let offset = p.scroll(
        list,
        ScrollArea::Overlay,
        p.state.overlay_scroll,
        p.state.recordings.len() as f32 * 64.0,
    );
    p.clipped(list, |p| {
        for i in row_range(p.state.recordings.len(), offset, list.height, 64.0) {
            let recording = &p.state.recordings[i];
            let row = Rect::new(list.x, list.y + i as f32 * 64.0 - offset, list.width, 58.0);
            p.row_background(row, &HitTarget::Recording(i), false, 6.0);
            p.text(
                &recording.time,
                Rect::new(row.x + 12.0, row.y + 4.0, row.width - 24.0, 24.0),
                FontStyle::Medium(13.0),
                p.palette.tx,
            )?;
            p.text(
                &format!(
                    "{:.1} 秒 · {} 处变更",
                    recording.duration_ms as f64 / 1000.0,
                    recording.changes.len()
                ),
                Rect::new(row.x + 12.0, row.y + 28.0, row.width - 24.0, 22.0),
                FontStyle::Sans(12.0),
                p.palette.tx2,
            )?;
            p.hit(row, HitTarget::Recording(i));
        }
        Ok(())
    })
}
