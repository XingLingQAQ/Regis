use super::widgets::empty_state::draw as empty;
use super::{
    primitives::{FontStyle, Painter, row_range},
    *,
};
#[cfg(test)]
use crate::WorkspaceLayout;
use crate::{IconKind, Rect, Result};
use regis_core::RegType;
use std::cell::RefCell;

thread_local! {
    static VALUE_ROWS: RefCell<ValueRows> = RefCell::new(ValueRows::default());
}

#[derive(Default)]
struct ValueRows {
    keys: Vec<(String, String, RegType, usize)>,
    filter: String,
    sort: Option<ValueSort>,
    rows: Vec<usize>,
}
impl ValueRows {
    fn get(&mut self, state: &UiState) -> Option<&[usize]> {
        if state.value_filter.is_empty() && state.value_sort.is_none() {
            *self = Self::default();
            return None;
        }
        let filtered = !state.value_filter.is_empty();
        let sort_column = state.value_sort.map(|sort| sort.column);
        let compare_name = filtered || sort_column == Some(SortColumn::Name);
        let compare_preview = filtered || sort_column == Some(SortColumn::Data);
        let unchanged = self.filter == state.value_filter
            && self.sort == state.value_sort
            && self.keys.len() == state.current_values.len()
            && self.keys.iter().zip(&state.current_values).all(
                |((name, preview, kind, size), v)| {
                    (!compare_name || *name == v.value.name)
                        && (!compare_preview || *preview == v.preview)
                        && (sort_column != Some(SortColumn::Type) || *kind == v.value.reg_type())
                        && (sort_column != Some(SortColumn::Size) || *size == v.byte_size)
                },
            );
        if !unchanged {
            self.rows = state.visible_values();
            self.keys = state
                .current_values
                .iter()
                .map(|v| {
                    (
                        if compare_name {
                            v.value.name.clone()
                        } else {
                            String::new()
                        },
                        if compare_preview {
                            v.preview.clone()
                        } else {
                            String::new()
                        },
                        v.value.reg_type(),
                        v.byte_size,
                    )
                })
                .collect();
            self.filter.clone_from(&state.value_filter);
            self.sort = state.value_sort;
        }
        Some(&self.rows)
    }
}

#[cfg(test)]
fn column_widths(width: f32) -> [f32; 4] {
    UiState::default().table_column_widths(width)
}

pub(crate) fn draw(p: &mut Painter<'_, '_>, r: Rect) -> Result<()> {
    let compact = r.width < 600.0;
    let info_h = if p.state.has_info_bar() {
        super::widgets::info_bar::draw(p, r.x + 20.0, r.y, (r.width - 40.0).max(0.0))?
    } else {
        0.0
    };
    let table = r.split_top(info_h).1;
    let (header, body) = table.split_top(32.0);
    let columns = p.state.table_column_widths(table.width);
    let mut x = header.x;
    p.ctx
        .draw_hline(header.x, header.right(), header.y, p.palette.div);
    for (i, (label, sort)) in [
        ("名称", SortColumn::Name),
        ("类型", SortColumn::Type),
        ("数据", SortColumn::Data),
        ("目标", SortColumn::Size),
    ]
    .iter()
    .enumerate()
    {
        let rect = Rect::new(x, header.y, columns[i], 32.0);
        if i < 3 {
            p.row_background(rect, &HitTarget::Sort(*sort), false, 0.0);
            p.focus_ring(rect, &HitTarget::Sort(*sort));
            if let Some(order) = p.state.value_sort.filter(|order| order.column == *sort) {
                p.ctx.draw_icon(
                    if order.descending {
                        IconKind::ChevronDown
                    } else {
                        IconKind::ChevronUp
                    },
                    Rect::new(rect.x + 42.0, rect.y + 12.0, 8.0, 8.0),
                    p.palette.tx3,
                )?;
            }
        }
        p.text(
            if i == 3 && compact { "" } else { label },
            rect.inset(crate::Insets::new(12.0, 0.0, 12.0, 0.0)),
            FontStyle::Sans(12.0),
            p.palette.tx2,
        )?;
        if i < 3 {
            p.hit(rect, HitTarget::Sort(*sort));
        }
        x += columns[i];
    }
    // Draw subtle column dividers and register generous 10 DIP hit targets for resizing.
    let divider_count = if compact { 2 } else { 3 };
    let mut div_x = header.x;
    for (col_idx, &col_w) in columns.iter().enumerate().take(divider_count) {
        div_x += col_w;
        let target = HitTarget::Splitter(Splitter::TableCol(col_idx));
        let active = p.state.hovered == Some(target.clone())
            || p.state.motion.pressed == Some(target.clone());
        if active {
            p.ctx.fill_rect(
                Rect::new(div_x - 1.0, header.y + 3.0, 2.0, header.height - 6.0),
                p.palette.ac,
            );
        } else {
            p.ctx.draw_vline(
                div_x,
                header.y + 7.0,
                header.bottom() - 7.0,
                p.palette.div_soft,
            );
        }
        p.hit(
            Rect::new(
                div_x - crate::theme::SPLITTER_HIT_W * 0.5,
                header.y,
                crate::theme::SPLITTER_HIT_W,
                header.height,
            ),
            target,
        );
    }
    p.ctx
        .draw_hline(header.x, header.right(), header.bottom(), p.palette.div);
    VALUE_ROWS.with_borrow_mut(|cache| {
        let rows = cache.get(p.state);
        let count = rows.map_or(p.state.current_values.len(), <[usize]>::len);
        let offset = p.scroll(
            body,
            ScrollArea::Values,
            p.state.values_scroll,
            count as f32 * 32.0,
        );
        p.clipped(body, |p| {
            if let Some(error) = p.state.effective_key_load_error() {
                return match error {
                    KeyLoadError::NotFound(detail) => {
                        let back_target = if p.state.active().can_back {
                            Some(("返回上一键", HitTarget::Back))
                        } else if p.state.path().contains('\\') {
                            Some(("返回上一键", HitTarget::Up))
                        } else {
                            None
                        };
                        empty(
                            p,
                            body,
                            IconKind::Search,
                            "此键不存在",
                            &detail,
                            back_target,
                        )
                    }
                    KeyLoadError::AccessDenied(detail) => empty(
                        p,
                        body,
                        IconKind::Lock,
                        "无访问权限",
                        &detail,
                        Some((
                            "查看权限",
                            HitTarget::InspectorPivot(InspectorPivot::Permissions),
                        )),
                    ),
                    KeyLoadError::Other(detail) => empty(
                        p,
                        body,
                        IconKind::Alert,
                        "无法读取这个键",
                        &detail,
                        Some(("重试", HitTarget::Refresh)),
                    ),
                };
            }
            if p.state.values_state == LoadState::Loading {
                p.spinner(Rect::new(body.center().x - 6.0, body.y + 40.0, 12.0, 12.0));
                return p.centered(
                    "正在读取注册表…",
                    Rect::new(body.x, body.y + 60.0, body.width, 24.0),
                    FontStyle::Sans(13.0),
                    p.palette.tx2,
                );
            }
            if p.state.values_state == LoadState::Idle {
                return empty(
                    p,
                    body,
                    IconKind::FolderOpen,
                    "选择一个注册表键",
                    "从左侧目录树开始浏览，或输入注册表路径。",
                    Some(("输入路径", HitTarget::Focus(TextFocus::Address))),
                );
            }
            if count == 0 {
                return empty(
                    p,
                    body,
                    if p.state.value_filter.is_empty() {
                        IconKind::FolderOpen
                    } else {
                        IconKind::Search
                    },
                    if p.state.value_filter.is_empty() {
                        "这个键没有值"
                    } else {
                        "没有匹配的值"
                    },
                    if !p.state.value_filter.is_empty() {
                        "清除筛选后可查看这个键的全部值。"
                    } else if p.state.read_only_lock {
                        "当前为只读模式。可在左侧展开子键，或解锁后新建值。"
                    } else {
                        "可以新建一个值，或在左侧展开子键。"
                    },
                    if !p.state.value_filter.is_empty() {
                        Some(("清除筛选", HitTarget::ClearValueFilter))
                    } else if p.state.read_only_lock {
                        None
                    } else {
                        Some(("新建值", HitTarget::NewValue))
                    },
                );
            }
            for pos in row_range(count, offset, body.height, 32.0) {
                let i = rows.map_or(pos, |rows| rows[pos]);
                let v = &p.state.current_values[i];
                let row = Rect::new(
                    body.x,
                    body.y + pos as f32 * 32.0 - offset,
                    body.width,
                    32.0,
                );
                let selected = p.state.selected_value == Some(i)
                    || p.state.checked_values.contains(&i);
                let contrast_selected = selected
                    && !p.state.conflicts.contains(&v.value.name)
                    && p.state.theme_mode == crate::theme::ThemeMode::HighContrast;
                if p.state.conflicts.contains(&v.value.name) {
                    p.ctx.fill_rect(row, p.palette.warn_bg);
                } else {
                    p.row_background(row, &HitTarget::Value(i), selected, 0.0);
                }
                p.text(
                    v.name(),
                    Rect::new(row.x + 12.0, row.y, columns[0] - 28.0, 32.0),
                    FontStyle::Sans(13.0),
                    if contrast_selected {
                        p.palette.on_ac
                    } else {
                        p.palette.tx
                    },
                )?;
                if p.state.inspector_draft.as_ref().is_some_and(|d| {
                    d.path == p.state.path() && d.value.name == v.value.name && d.dirty
                }) || p
                    .state
                    .drafts
                    .get(&(p.state.path().to_owned(), v.value.name.clone()))
                    .is_some_and(|d| d.dirty)
                {
                    p.ctx
                        .fill_circle(row.x + columns[0] - 12.0, row.y + 16.0, 3.0, p.palette.warn);
                }
                p.badge(
                    Rect::new(
                        row.x + columns[0] + 12.0,
                        row.y + 6.0,
                        p.badge_width(v.value.reg_type())?.min(128.0),
                        20.0,
                    ),
                    v.value.reg_type(),
                )?;
                syntax(
                    p,
                    &v.preview,
                    Rect::new(
                        row.x + columns[0] + columns[1] + 12.0,
                        row.y,
                        (columns[2] - 24.0).max(0.0),
                        32.0,
                    ),
                    contrast_selected,
                )?;
                let status = p
                    .state
                    .targets
                    .get(&v.value.name)
                    .copied()
                    .unwrap_or(TargetStatus::Unknown);
                let (icon, label, color) = match status {
                    TargetStatus::Exists => (IconKind::Check, "存在", p.palette.ok),
                    TargetStatus::Missing => (IconKind::Missing, "缺失", p.palette.bad),
                    TargetStatus::Unknown => (IconKind::Unknown, "无法判定", p.palette.tx3),
                };
                let color = if contrast_selected {
                    p.palette.on_ac
                } else {
                    color
                };
                p.ctx.draw_icon(
                    icon,
                    Rect::new(row.right() - columns[3] + 8.0, row.y + 10.0, 12.0, 12.0),
                    color,
                )?;
                if !compact {
                    p.text(
                        label,
                        Rect::new(row.right() - 62.0, row.y, 58.0, 32.0),
                        FontStyle::Sans(12.0),
                        color,
                    )?;
                }
                p.ctx
                    .draw_hline(row.x, row.right(), row.bottom(), p.palette.div_soft);
                p.hit(row, HitTarget::Value(i));
                p.focus_ring(row, &HitTarget::Value(i));
            }
            Ok(())
        })
    })
}
pub(crate) fn syntax(
    p: &mut Painter<'_, '_>,
    text: &str,
    r: Rect,
    contrast_selected: bool,
) -> Result<()> {
    p.clipped(r, |p| {
        let mut x = r.x;
        let mut env = false;
        let mut arg = false;
        for part in text.split_inclusive(['%', '"', ' ']) {
            let color = if env || part.starts_with('%') {
                p.palette.tok_env
            } else if part.trim() == "\"" {
                p.palette.tok_q
            } else if arg || part.starts_with(['-', '/']) {
                p.palette.tok_arg
            } else {
                p.palette.tx
            };
            let color = if contrast_selected {
                p.palette.on_ac
            } else {
                color
            };
            let width = p.width(part, FontStyle::Mono(12.0))?;
            p.text(
                part,
                Rect::new(x, r.y, width + 1.0, r.height),
                FontStyle::Mono(12.0),
                color,
            )?;
            if part.ends_with('%') {
                env = !env;
            }
            if part.ends_with(' ') {
                arg = true;
            }
            x += width;
            if x >= r.right() {
                break;
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use regis_core::{RegValue, RegValueData};

    #[test]
    fn round1b_value_cache_tracks_filter_sort_and_in_place_changes() {
        let mut s = UiState {
            current_values: ["Beta", "alpha", "ALPHA"]
                .into_iter()
                .map(|name| {
                    ValueState::new(RegValue {
                        name: name.into(),
                        data: RegValueData::Dword(1),
                    })
                })
                .collect(),
            ..UiState::default()
        };
        let mut cache = ValueRows::default();
        assert!(cache.get(&s).is_none());
        for column in [
            SortColumn::Name,
            SortColumn::Type,
            SortColumn::Data,
            SortColumn::Size,
        ] {
            for descending in [false, true] {
                s.value_sort = Some(ValueSort { column, descending });
                assert_eq!(cache.get(&s).unwrap(), s.visible_values());
            }
        }
        s.value_filter = "ALPHA".into();
        assert_eq!(cache.get(&s).unwrap(), s.visible_values());
        s.current_values[0].value.name = "alpha-0".into();
        s.current_values[1].preview = "changed".into();
        s.current_values[2] = ValueState::new(RegValue {
            name: "alpha-2".into(),
            data: RegValueData::Qword(10),
        });
        assert_eq!(cache.get(&s).unwrap(), s.visible_values());
        s.current_values.swap(0, 2);
        assert_eq!(cache.get(&s).unwrap(), s.visible_values());
        s.value_filter = "no match".into();
        assert!(cache.get(&s).unwrap().is_empty());
    }

    #[test]
    fn round1b_large_value_list_reuses_sorted_rows() {
        let mut s = UiState {
            current_values: (0..50_000)
                .map(|i| {
                    ValueState::new(RegValue {
                        name: format!("Value{i:05}"),
                        data: RegValueData::Dword(i),
                    })
                })
                .collect(),
            ..UiState::default()
        };
        let mut cache = ValueRows::default();
        assert!(cache.get(&s).is_none());
        assert!(cache.keys.is_empty());
        s.value_sort = Some(ValueSort {
            column: SortColumn::Name,
            descending: true,
        });
        let ptr = cache.get(&s).unwrap().as_ptr();
        let start = std::time::Instant::now();
        for i in 0..100 {
            s.values_scroll = i as f32 * 3200.0;
            let rows = cache.get(&s).unwrap();
            assert_eq!(rows.as_ptr(), ptr);
            assert_eq!(rows[0], 49_999);
            assert!(row_range(rows.len(), s.values_scroll, 600.0, 32.0).len() <= 20);
        }
        eprintln!(
            "50k sorted values: 100 warm index validations {:?}",
            start.elapsed()
        );
    }

    #[test]
    fn value_cache_keeps_only_sort_inputs_and_releases_inactive_storage() {
        let mut state = UiState {
            current_values: vec![ValueState::new(RegValue::new(
                "large",
                RegValueData::Binary(vec![0xab; 64 * 1024]),
            ))],
            value_sort: Some(ValueSort {
                column: SortColumn::Size,
                descending: false,
            }),
            ..UiState::default()
        };
        let mut cache = ValueRows::default();
        assert_eq!(cache.get(&state).unwrap(), [0]);
        assert_eq!(cache.keys[0].0.capacity(), 0);
        assert_eq!(cache.keys[0].1.capacity(), 0);
        state.value_sort.as_mut().unwrap().column = SortColumn::Name;
        cache.get(&state);
        assert_eq!(cache.keys[0].0, "large");
        assert_eq!(cache.keys[0].1.capacity(), 0);
        state.value_filter = "ab".into();
        assert_eq!(cache.get(&state).unwrap(), [0]);
        assert_eq!(cache.keys[0].1, state.current_values[0].preview);
        state.value_filter.clear();
        state.value_sort = None;
        assert!(cache.get(&state).is_none());
        assert_eq!(cache.keys.capacity(), 0);
        assert_eq!(cache.rows.capacity(), 0);
        assert_eq!(cache.filter.capacity(), 0);
    }

    #[test]
    fn round1b_columns_fit_minimum_and_narrow_workspaces() {
        for width in [960.0, 1180.0, 1199.0, 1200.0, 1440.0] {
            for (left_width, right_width) in [(260.0, 320.0), (440.0, 560.0)] {
                let l = WorkspaceLayout::new(
                    crate::Size::new(width, 600.0),
                    crate::WorkspaceOptions {
                        left_width,
                        right_width,
                        ..Default::default()
                    },
                );
                let columns = column_widths(l.table.width);
                assert!(columns.iter().all(|w| *w > 0.0));
                assert!(columns[2] >= 68.0);
                assert!((columns.iter().sum::<f32>() - l.table.width).abs() < 0.01);
            }
        }
    }
}
