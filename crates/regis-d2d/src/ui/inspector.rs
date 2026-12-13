use super::{
    primitives::{ButtonStyle, FontStyle, Painter},
    *,
};
use crate::{IconKind, Rect, Result};
use regis_core::{
    RegType,
    decoder::{CursorType, CursorValue, TimeInterpretation},
};

pub fn content_height(s: &UiState) -> f32 {
    match s.inspector_pivot {
        InspectorPivot::Permissions => 100.0 + s.acl_summary.len() as f32 * 30.0,
        InspectorPivot::History => {
            s.history.iter().filter(|e| e.path == s.path()).count() as f32 * 72.0 + 28.0
        }
        InspectorPivot::Data => {
            let Some(d) = &s.inspector_draft else {
                if let Some(hit) = s.inspected_app_hit() {
                    if s.values_state == LoadState::Loading || s.key_load_error.is_some() {
                        return 250.0;
                    }
                    let reason_h = if hit.value_name.is_none() && !hit.preview.is_empty() {
                        52.0
                    } else {
                        0.0
                    };
                    let meta_rows = if s.last_write.is_empty() { 3.0 } else { 4.0 };
                    let values_h = if s.current_values.is_empty() {
                        36.0
                    } else {
                        28.0 + s.current_values.len() as f32 * 52.0
                    };
                    return 92.0 + reason_h + meta_rows * 28.0 + 48.0 + values_h + 16.0;
                }
                return 250.0;
            };
            let editor = match &d.editor {
                DraftEditor::Text(_) => 124.0 + if d.dirty { 84.0 } else { 0.0 },
                DraftEditor::Multi(lines) => 76.0 + lines.len() as f32 * 36.0,
                DraftEditor::Bytes(_) => {
                    164.0
                        + d.value.data.to_raw().len().div_ceil(16) as f32 * 42.0
                        + if s.hovered_byte.or(s.byte_cursor).is_some() {
                            294.0
                        } else {
                            0.0
                        }
                }
                DraftEditor::Number { .. } => {
                    let fields_and_bits = if d.value.reg_type() == RegType::Qword {
                        362.0
                    } else {
                        174.0
                    };
                    fields_and_bits
                        + if matches!(d.value.reg_type(), RegType::Dword | RegType::Qword) {
                            56.0
                        } else {
                            0.0
                        }
                }
            };
            28.0 + editor
                + if d.environment_preview.is_some() {
                    102.0
                } else {
                    0.0
                }
                + 126.0
                + decode_cards(s)
                    .map(|c| if c.jump.is_some() { 116.0 } else { 80.0 })
                    .sum::<f32>()
        }
    }
}
fn decode_cards(s: &UiState) -> impl Iterator<Item = &DecodeCard> {
    s.selected_value
        .into_iter()
        .flat_map(|i| &s.current_values[i].cards)
        .filter(|card| card.kind != SemanticKind::Environment)
}

pub(crate) fn draw(p: &mut Painter<'_, '_>, r: Rect, drawer: bool) -> Result<()> {
    if p.state.right_mode == RightMode::Mcp {
        return super::mcp_pane::draw(p, r);
    }
    let (head, rest) = r.split_top(82.0);
    let (pivot, body) = rest.split_top(38.0);
    let close_space = if drawer { 32.0 } else { 0.0 };
    if drawer {
        p.icon_button(
            Rect::new(head.right() - 40.0, head.y + 16.0, 28.0, 28.0),
            IconKind::Close,
            HitTarget::CloseRight,
            true,
        )?;
    }
    p.ctx.draw_vline(r.x, r.y, r.bottom(), p.palette.div);
    let inspected_hit = p.state.inspected_app_hit().cloned();
    let name = if let Some(i) = p.state.selected_value {
        p.state.current_values[i].name()
    } else if let Some(hit) = inspected_hit.as_ref() {
        hit.path
            .rsplit('\\')
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("键概览")
    } else {
        "键检查器"
    };
    p.text(
        name,
        Rect::new(
            head.x + 16.0,
            head.y + 16.0,
            head.width - 92.0 - close_space,
            28.0,
        ),
        FontStyle::Semibold(15.0),
        p.palette.tx,
    )?;
    let is_pinned = p.state.selected_value.is_some_and(|i| {
        let value_name = &p.state.current_values[i].value.name;
        p.state
            .pinned_cards
            .iter()
            .any(|pin| pin.path == p.state.path() && pin.value.value.name == *value_name)
    });
    let pin_style = if p.state.selected_value.is_none() {
        ButtonStyle::Disabled
    } else if is_pinned {
        ButtonStyle::Active
    } else {
        ButtonStyle::Ghost
    };
    p.styled_icon_button(
        Rect::new(head.right() - 72.0 - close_space, head.y + 16.0, 28.0, 28.0),
        IconKind::Pin,
        HitTarget::Pin,
        pin_style,
    )?;
    p.icon_button(
        Rect::new(head.right() - 40.0 - close_space, head.y + 16.0, 28.0, 28.0),
        IconKind::More,
        HitTarget::MoreValue,
        true,
    )?;
    if let Some(index) = p.state.selected_value {
        let kind = p.state.current_values[index].value.reg_type();
        p.badge(
            Rect::new(head.x + 16.0, head.y + 50.0, p.badge_width(kind)?, 20.0),
            kind,
        )?;
    } else if let Some(hit) = inspected_hit.as_ref() {
        let mut bx = head.x + 16.0;
        let max_x = head.right() - 16.0;
        let kind_label = "键概览";
        let kw = p.width(kind_label, FontStyle::Mono(10.5))? + 14.0;
        if bx + kw <= max_x {
            p.chip(Rect::new(bx, head.y + 50.0, kw, 20.0), kind_label)?;
            bx += kw + 6.0;
        }
        let cat_label = hit.category.label();
        let cw = p.width(cat_label, FontStyle::Mono(10.5))? + 14.0;
        if bx + cw <= max_x {
            p.chip(Rect::new(bx, head.y + 50.0, cw, 20.0), cat_label)?;
            bx += cw + 6.0;
        }
        let conf_w = 40.0;
        if bx + conf_w <= max_x {
            p.status_badge(
                Rect::new(bx, head.y + 51.0, conf_w, 18.0),
                hit.confidence.label(),
                if hit.confidence == AppConfidence::Exact {
                    widgets::badge::BadgeTone::Success
                } else {
                    widgets::badge::BadgeTone::Warning
                },
            )?;
        }
    }
    let active = match p.state.inspector_pivot {
        InspectorPivot::Data => 0,
        InspectorPivot::Permissions => 1,
        InspectorPivot::History => 2,
    };
    let position = if p.state.motion.live {
        p.state.motion.pivot.value()
    } else {
        active as f32
    };
    p.pivot_tabs(
        pivot,
        &[
            ("数据", HitTarget::InspectorPivot(InspectorPivot::Data)),
            (
                "权限",
                HitTarget::InspectorPivot(InspectorPivot::Permissions),
            ),
            ("历史", HitTarget::InspectorPivot(InspectorPivot::History)),
        ],
        active,
        position,
    )?;
    let (foot, body) = body.split_bottom(
        if p.state.inspector_draft.is_some() && p.state.inspector_pivot == InspectorPivot::Data {
            57.0
        } else {
            0.0
        },
    );
    let content_h = content_height(p.state);
    let offset = p.scroll(
        body,
        ScrollArea::Inspector,
        p.state.inspector_scroll,
        content_h,
    );
    p.clipped(body, |p| {
        let content = Rect::new(
            body.x + 16.0,
            body.y + 14.0 - offset,
            body.width - 32.0,
            content_h,
        );
        match p.state.inspector_pivot {
            InspectorPivot::Data => data(p, content),
            InspectorPivot::Permissions => permissions(p, content),
            InspectorPivot::History => history(p, content),
        }
    })?;
    if foot.height > 0.0 {
        let d = p.state.inspector_draft.as_ref().expect("editor footer");
        p.ctx.fill_rect(foot, p.palette.layer2);
        p.ctx
            .draw_hline(foot.x, foot.right(), foot.y, p.palette.div);
        p.button(
            Rect::new(foot.x + 16.0, foot.y + 12.0, foot.width - 96.0, 32.0),
            "应用更改  Ctrl+Enter",
            HitTarget::ApplyEdit,
            if p.state.read_only_lock || !d.dirty || d.submitting || d.error.is_some() {
                ButtonStyle::Disabled
            } else {
                ButtonStyle::Primary
            },
        )?;
        p.button(
            Rect::new(foot.right() - 72.0, foot.y + 12.0, 56.0, 32.0),
            "放弃",
            HitTarget::ResetEdit,
            if !d.dirty || d.submitting {
                ButtonStyle::Disabled
            } else {
                ButtonStyle::Normal
            },
        )?;
    }
    Ok(())
}
fn data(p: &mut Painter<'_, '_>, r: Rect) -> Result<()> {
    let Some(d) = &p.state.inspector_draft else {
        if let Some(hit) = p.state.inspected_app_hit().cloned() {
            return draw_key_summary(p, r, &hit);
        }
        return widgets::empty_state::draw(
            p,
            r.split_top(250.0).0,
            IconKind::Info,
            "选择一个值",
            "选择值后可查看数据、权限和历史。",
            None,
        );
    };
    let mut y = r.y;
    match &d.editor {
        DraftEditor::Text(text) => {
            field(
                p,
                Rect::new(r.x, y, r.width, 110.0),
                "数据",
                text,
                InspectorField::Text,
            )?;
            y += 124.0;
            if d.dirty {
                p.text(
                    "原值",
                    Rect::new(r.x, y, r.width, 20.0),
                    FontStyle::Sans(12.0),
                    p.palette.tx3,
                )?;
                let original = super::presentation::value_preview(&d.original.data);
                p.wrapped(
                    &original,
                    Rect::new(r.x, y + 24.0, r.width, 48.0),
                    FontStyle::Mono(12.0),
                    p.palette.tx3,
                )?;
                p.ctx.draw_hline(r.x, r.right(), y + 46.0, p.palette.tx3);
                y += 84.0;
            }
        }
        DraftEditor::Number {
            hex,
            unsigned,
            signed,
        } => {
            let stacked = d.value.reg_type() == RegType::Qword;
            let width = if stacked {
                r.width
            } else {
                (r.width - 16.0) / 3.0
            };
            for (i, label, value, focus) in [
                (0, "十六进制", hex, InspectorField::Hex),
                (1, "无符号", unsigned, InspectorField::Unsigned),
                (2, "有符号", signed, InspectorField::Signed),
            ] {
                field(
                    p,
                    Rect::new(
                        if stacked {
                            r.x
                        } else {
                            r.x + i as f32 * (width + 8.0)
                        },
                        if stacked { y + i as f32 * 64.0 } else { y },
                        width,
                        56.0,
                    ),
                    label,
                    value,
                    focus,
                )?;
            }
            y += if stacked { 200.0 } else { 72.0 };
            let bits = if d.value.reg_type() == RegType::Qword {
                64
            } else {
                32
            };
            p.text(
                &format!("{bits} 位 · 点击切换"),
                Rect::new(r.x, y, r.width, 22.0),
                FontStyle::Sans(12.0),
                p.palette.tx2,
            )?;
            y += 28.0;
            bit_matrix(
                p,
                Rect::new(r.x, y, r.width, 0.0),
                d.number().expect("number editor"),
                bits,
            )?;
            y += (bits / 16) as f32 * 30.0 + 14.0;
            if let Some(time) = regis_core::decoder::interpret_time(&d.value.data) {
                let text = match time {
                    TimeInterpretation::UnixTimestamp(t) => format!("Unix 时间：{t}"),
                    TimeInterpretation::Filetime(t) => format!("FILETIME：{t}"),
                };
                p.wrapped(
                    &text,
                    Rect::new(r.x, y, r.width, 42.0),
                    FontStyle::Mono(12.0),
                    p.palette.tx2,
                )?;
                y += 56.0;
            }
        }
        DraftEditor::Multi(lines) => {
            p.text(
                "多字符串",
                Rect::new(r.x, y, r.width, 22.0),
                FontStyle::Sans(12.0),
                p.palette.tx2,
            )?;
            y += 28.0;
            for (i, line) in lines.iter().enumerate() {
                p.text(
                    &(i + 1).to_string(),
                    Rect::new(r.x, y, 22.0, 30.0),
                    FontStyle::Mono(12.0),
                    p.palette.tx3,
                )?;
                p.input(
                    Rect::new(r.x + 28.0, y, r.width - 62.0, 30.0),
                    line,
                    "",
                    TextFocus::Inspector(InspectorField::MultiLine(i)),
                )?;
                p.icon_button(
                    Rect::new(r.right() - 28.0, y, 28.0, 30.0),
                    IconKind::Close,
                    HitTarget::RemoveMultiLine(i),
                    !p.state.read_only_lock && !d.submitting,
                )?;
                y += 36.0;
            }
            p.button(
                Rect::new(r.x, y + 4.0, 110.0, 28.0),
                "+ 添加一行",
                HitTarget::AddMultiLine,
                if p.state.read_only_lock || d.submitting {
                    ButtonStyle::Disabled
                } else {
                    ButtonStyle::Ghost
                },
            )?;
            y += 48.0;
        }
        DraftEditor::Bytes(text) => {
            field(
                p,
                Rect::new(r.x, y, r.width, 84.0),
                "原始字节 · 十六进制",
                text,
                InspectorField::Binary,
            )?;
            y += 98.0;
            let bytes = d.value.data.to_raw();
            y += hex_grid(p, Rect::new(r.x, y, r.width, 0.0), &bytes)?;
            let cursor = p.state.hovered_byte.or(p.state.byte_cursor);
            p.text(
                &cursor.map_or("悬停字节查看解码".into(), |i| {
                    format!("偏移 0x{i:04X}")
                }),
                Rect::new(r.x, y, r.width, 24.0),
                FontStyle::Semibold(12.0),
                p.palette.tx,
            )?;
            y += 28.0;
            if let Some(offset) = cursor {
                for (label, kind) in [
                    ("u8", CursorType::U8),
                    ("u16", CursorType::U16),
                    ("u32", CursorType::U32),
                    ("FILETIME", CursorType::Filetime),
                    ("GUID", CursorType::Guid),
                    ("SID", CursorType::Sid),
                    ("UTF-16", CursorType::Utf16 { units: 1 }),
                ] {
                    let value = match regis_core::decoder::decode_cursor(&bytes, offset, kind) {
                        Ok(CursorValue::Integer { value, .. }) => value.to_string(),
                        Ok(CursorValue::Filetime(s) | CursorValue::Guid(s)) => s,
                        Ok(CursorValue::Sid(s)) => s.sid,
                        Ok(CursorValue::Utf16(s)) => {
                            super::presentation::value_preview(&regis_core::RegValueData::Sz(s))
                        }
                        Err(error) => error.to_string(),
                    };
                    p.wrapped(
                        &format!("{label}  {value}"),
                        Rect::new(r.x, y, r.width, 38.0),
                        FontStyle::Mono(11.5),
                        p.palette.tx2,
                    )?;
                    y += 42.0;
                }
            }
        }
    }
    if let Some(preview) = &d.environment_preview {
        p.text(
            "展开后 · 当前进程环境",
            Rect::new(r.x, y, r.width, 20.0),
            FontStyle::Sans(12.0),
            p.palette.tx2,
        )?;
        p.ctx.fill_rounded_rect(
            Rect::new(r.x, y + 26.0, r.width, 62.0),
            4.0,
            p.palette.subtle_h,
        );
        p.wrapped(
            preview,
            Rect::new(r.x + 10.0, y + 32.0, r.width - 20.0, 50.0),
            FontStyle::Mono(12.0),
            p.palette.tx2,
        )?;
        y += 102.0;
    }
    let status = d
        .error
        .as_deref()
        .or(d.submit_error.as_deref())
        .unwrap_or(if d.submitting {
            "正在写入…"
        } else if d.dirty {
            "有未应用的修改"
        } else {
            "和注册表一致"
        });
    for (label, value) in [
        ("状态", status.to_owned()),
        ("大小", format!("{} 字节", d.value.data.to_raw().len())),
        (
            "视图",
            format!("{} 位", if p.state.view_32 { 32 } else { 64 }),
        ),
    ] {
        p.text(
            label,
            Rect::new(r.x, y, 46.0, 24.0),
            FontStyle::Sans(12.5),
            p.palette.tx3,
        )?;
        p.wrapped(
            &value,
            Rect::new(r.x + 54.0, y, r.width - 54.0, 36.0),
            FontStyle::Sans(12.5),
            if label == "状态" && (d.error.is_some() || d.submit_error.is_some()) {
                p.palette.bad
            } else {
                p.palette.tx
            },
        )?;
        y += 42.0;
    }
    for (idx, card) in decode_cards(p.state).enumerate() {
        let card_h = if card.jump.is_some() { 116.0 } else { 80.0 };
        p.hit(
            Rect::new(r.x, y, r.width, card_h),
            HitTarget::DecodeCardRow(idx),
        );
        p.text(
            &card.title,
            Rect::new(r.x, y, r.width, 22.0),
            FontStyle::Semibold(13.0),
            p.palette.tx,
        )?;
        p.wrapped(
            &card.text,
            Rect::new(r.x, y + 26.0, r.width, 50.0),
            FontStyle::Mono(12.0),
            p.palette.tx2,
        )?;
        y += 80.0;
        if let Some(path) = &card.jump {
            let (label, target) = match card.kind {
                SemanticKind::FilePath => (
                    "在资源管理器中定位文件",
                    HitTarget::LocateFile(path.clone()),
                ),
                SemanticKind::Clsid => ("跳转到 CLSID 键", HitTarget::JumpClsid(path.clone())),
                SemanticKind::RegistryPath => {
                    ("跳转到注册表键", HitTarget::DecodeJump(path.clone()))
                }
                _ => ("转到注册位置", HitTarget::DecodeJump(path.clone())),
            };
            p.button(
                Rect::new(r.x, y, r.width, 28.0),
                label,
                target,
                ButtonStyle::Ghost,
            )?;
            y += 36.0;
        }
    }
    Ok(())
}
fn draw_key_summary(p: &mut Painter<'_, '_>, r: Rect, hit: &AppRegistryHit) -> Result<()> {
    if p.state.values_state == LoadState::Loading {
        return widgets::empty_state::loading(
            p,
            r.split_top(250.0).0,
            "正在读取键信息…",
            &hit.path,
        );
    }
    if let Some(err) = &p.state.key_load_error {
        return widgets::empty_state::draw(
            p,
            r.split_top(250.0).0,
            IconKind::Alert,
            "无法读取该键",
            err.message(),
            Some(("在注册表树中打开", HitTarget::InspectorOpenInTree)),
        );
    }

    let mut y = r.y;
    p.text(
        "键路径",
        Rect::new(r.x, y, r.width, 20.0),
        FontStyle::Sans(12.0),
        p.palette.tx3,
    )?;
    y += 22.0;
    p.ctx
        .fill_rounded_rect(Rect::new(r.x, y, r.width, 58.0), 5.0, p.palette.subtle_h);
    p.wrapped(
        &hit.path,
        Rect::new(r.x + 10.0, y + 8.0, (r.width - 20.0).max(0.0), 42.0),
        FontStyle::Mono(11.5),
        p.palette.tx,
    )?;
    y += 68.0;

    if hit.value_name.is_none() && !hit.preview.is_empty() {
        p.text(
            "匹配依据",
            Rect::new(r.x, y, r.width, 18.0),
            FontStyle::Sans(12.0),
            p.palette.tx3,
        )?;
        p.wrapped(
            &hit.preview,
            Rect::new(r.x, y + 20.0, r.width, 28.0),
            FontStyle::Sans(12.0),
            p.palette.tx2,
        )?;
        y += 52.0;
    }

    let mut meta_rows = vec![
        ("子键数", p.state.subkey_count.to_string()),
        ("值数量", p.state.current_values.len().to_string()),
        (
            "视图",
            format!("{} 位", if p.state.view_32 { 32 } else { 64 }),
        ),
    ];
    if !p.state.last_write.is_empty() {
        meta_rows.insert(2, ("最后写入", p.state.last_write.clone()));
    }
    for (label, value) in meta_rows {
        p.text(
            label,
            Rect::new(r.x, y, 64.0, 22.0),
            FontStyle::Sans(12.0),
            p.palette.tx3,
        )?;
        p.text(
            &value,
            Rect::new(r.x + 70.0, y, (r.width - 70.0).max(0.0), 22.0),
            FontStyle::Mono(12.0),
            p.palette.tx,
        )?;
        y += 28.0;
    }

    y += 4.0;
    p.button(
        Rect::new(r.x, y, r.width, 32.0),
        "在注册表树中打开",
        HitTarget::InspectorOpenInTree,
        ButtonStyle::Primary,
    )?;
    y += 44.0;

    if p.state.current_values.is_empty() {
        p.text(
            "此键下暂无值",
            Rect::new(r.x, y, r.width, 24.0),
            FontStyle::Sans(12.5),
            p.palette.tx3,
        )?;
        return Ok(());
    }

    p.text(
        &format!("包含的值 ({})", p.state.current_values.len()),
        Rect::new(r.x, y, r.width, 22.0),
        FontStyle::Semibold(12.5),
        p.palette.tx,
    )?;
    y += 28.0;

    for (i, val) in p.state.current_values.iter().enumerate() {
        let row = Rect::new(r.x, y, r.width, 46.0);
        let target = HitTarget::Value(i);
        p.row_background(row, &target, false, 4.0);
        p.focus_ring(row, &target);
        let kind = val.value.reg_type();
        let bw = p.badge_width(kind)?.min(92.0);
        p.text(
            val.name(),
            Rect::new(
                row.x + 8.0,
                row.y + 4.0,
                (row.width - bw - 22.0).max(0.0),
                18.0,
            ),
            FontStyle::MonoMedium(12.0),
            p.palette.tx,
        )?;
        p.badge(
            Rect::new(row.right() - bw - 8.0, row.y + 4.0, bw, 18.0),
            kind,
        )?;
        p.text(
            &val.preview,
            Rect::new(row.x + 8.0, row.y + 24.0, (row.width - 16.0).max(0.0), 18.0),
            FontStyle::Mono(11.0),
            p.palette.tx2,
        )?;
        p.ctx.draw_hline(
            row.x + 4.0,
            row.right() - 4.0,
            row.bottom() + 2.0,
            p.palette.div_soft,
        );
        p.hit(row, target);
        y += 52.0;
    }
    Ok(())
}

fn permissions(p: &mut Painter<'_, '_>, r: Rect) -> Result<()> {
    p.text(
        "所有者",
        Rect::new(r.x, r.y, 64.0, 24.0),
        FontStyle::Sans(12.5),
        p.palette.tx3,
    )?;
    p.text(
        if p.state.owner.is_empty() {
            "尚未读取"
        } else {
            &p.state.owner
        },
        Rect::new(r.x + 72.0, r.y, r.width - 72.0, 24.0),
        FontStyle::Sans(12.5),
        p.palette.tx,
    )?;
    let mut y = r.y + 40.0;
    for entry in &p.state.acl_summary {
        p.text(
            entry,
            Rect::new(r.x, y, r.width, 30.0),
            FontStyle::Sans(12.5),
            p.palette.tx2,
        )?;
        y += 30.0;
    }
    if p.state.pro_mode {
        p.button(
            Rect::new(r.x, y + 16.0, r.width, 32.0),
            "获取所有权",
            HitTarget::TakeOwnership,
            if p.state.read_only_lock {
                ButtonStyle::Disabled
            } else {
                ButtonStyle::Normal
            },
        )?;
    }
    Ok(())
}
fn history(p: &mut Painter<'_, '_>, r: Rect) -> Result<()> {
    let entries: Vec<_> = p
        .state
        .history
        .iter()
        .filter(|e| e.path == p.state.path())
        .collect();
    if entries.is_empty() {
        return p.text(
            "这个键尚无变更记录",
            r.split_top(32.0).0,
            FontStyle::Sans(13.0),
            p.palette.tx3,
        );
    }
    for (i, e) in entries.iter().enumerate() {
        let y = r.y + i as f32 * 72.0;
        p.hit(
            Rect::new(r.x, y, r.width, 64.0),
            HitTarget::InspectorHistoryRow(e.id),
        );
        p.text(
            &e.name,
            Rect::new(r.x, y, r.width, 24.0),
            FontStyle::Semibold(13.0),
            p.palette.tx,
        )?;
        p.text(
            &format!("{} · {}", e.time, e.actor),
            Rect::new(r.x, y + 28.0, r.width, 24.0),
            FontStyle::Sans(12.0),
            p.palette.tx3,
        )?;
    }
    Ok(())
}
fn field(
    p: &mut Painter<'_, '_>,
    r: Rect,
    label: &str,
    value: &str,
    field: InspectorField,
) -> Result<()> {
    p.text(
        label,
        r.split_top(20.0).0,
        FontStyle::Sans(12.0),
        p.palette.tx2,
    )?;
    p.input(r.split_top(26.0).1, value, "", TextFocus::Inspector(field))
}
fn bit_matrix(p: &mut Painter<'_, '_>, r: Rect, number: u64, bits: u8) -> Result<()> {
    let width = (r.width - 45.0) / 16.0;
    let editable = !p.state.read_only_lock
        && !p
            .state
            .inspector_draft
            .as_ref()
            .expect("number draft")
            .submitting;
    for i in 0..bits {
        let bit = bits - 1 - i;
        let rect = Rect::new(
            r.x + (i % 16) as f32 * (width + 3.0),
            r.y + (i / 16) as f32 * 30.0,
            width,
            26.0,
        );
        let on = number & (1_u64 << bit) != 0;
        p.ctx.draw_pill(
            rect,
            if on { p.palette.ac } else { p.palette.ctrl },
            p.palette.div,
            3.0,
        );
        p.centered(
            &bit.to_string(),
            rect,
            FontStyle::Mono(9.0),
            if on { p.palette.on_ac } else { p.palette.tx3 },
        )?;
        if editable {
            p.hit(rect, HitTarget::ToggleBit(bit));
        }
        p.focus_ring(rect, &HitTarget::ToggleBit(bit));
    }
    Ok(())
}
fn hex_grid(p: &mut Painter<'_, '_>, r: Rect, bytes: &[u8]) -> Result<f32> {
    let width = (r.width - 40.0) / 16.0;
    p.text(
        "偏移   00 01 02 03 04 05 06 07 08 09 0A 0B 0C 0D 0E 0F",
        Rect::new(r.x, r.y, r.width, 20.0),
        FontStyle::Mono(9.0),
        p.palette.tx3,
    )?;
    let visible = p.visible_bounds();
    let rows = bytes.len().div_ceil(16);
    for row in super::primitives::row_range(
        rows,
        (visible.y - r.y - 24.0).max(0.0),
        visible.height + 42.0,
        42.0,
    ) {
        let chunk = &bytes[row * 16..((row + 1) * 16).min(bytes.len())];
        let y = r.y + 24.0 + row as f32 * 42.0;
        p.text(
            &format!("{:04X}", row * 16),
            Rect::new(r.x, y, 36.0, 18.0),
            FontStyle::Mono(10.0),
            p.palette.tx3,
        )?;
        for (col, byte) in chunk.iter().enumerate() {
            let index = row * 16 + col;
            let rect = Rect::new(r.x + 40.0 + col as f32 * width, y, width, 18.0);
            let asc = Rect::new(rect.x, y + 18.0, width, 18.0);
            if p.state.hovered_byte.or(p.state.byte_cursor) == Some(index) {
                p.ctx.fill_rect(rect, p.palette.mark);
                p.ctx.fill_rect(asc, p.palette.mark);
            }
            p.centered(
                &format!("{byte:02X}"),
                rect,
                FontStyle::Mono(9.0),
                if *byte == 0 {
                    p.palette.tx_d
                } else {
                    p.palette.tx
                },
            )?;
            p.centered(
                &if byte.is_ascii_graphic() || *byte == b' ' {
                    (*byte as char).to_string()
                } else {
                    ".".into()
                },
                asc,
                FontStyle::Mono(10.0),
                p.palette.tx2,
            )?;
            p.hit(rect, HitTarget::Byte(index));
            p.hit(asc, HitTarget::Byte(index));
        }
    }
    Ok(38.0 + bytes.len().div_ceil(16) as f32 * 42.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round1b_environment_preview_is_not_repeated_in_decode_cards() {
        let mut s = sample::workspace();
        s.selected_value = Some(7);
        let mut draft = InspectorDraft::new(s.path().into(), s.current_values[7].value.clone());
        draft.update_environment(&s.environment);
        assert!(draft.environment_preview.is_some());
        s.inspector_draft = Some(draft);
        assert!(decode_cards(&s).all(|card| card.kind != SemanticKind::Environment));
        let height = content_height(&s);
        s.current_values[7].cards.push(DecodeCard {
            kind: SemanticKind::Environment,
            title: "环境变量展开预览".into(),
            text: "duplicate".into(),
            jump: None,
        });
        assert_eq!(content_height(&s), height);
        s.current_values[7].cards.push(DecodeCard {
            kind: SemanticKind::Clsid,
            title: "CLSID".into(),
            text: "retained".into(),
            jump: Some("HKCR".into()),
        });
        assert_eq!(decode_cards(&s).count(), 1);
        assert_eq!(content_height(&s), height + 116.0);
    }
}
