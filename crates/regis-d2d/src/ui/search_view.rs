use super::{
    primitives::{ButtonStyle, FontStyle, Painter, row_range},
    *,
};
use crate::{IconKind, Rect, Result};
use regis_core::shield::{RiskTier, Shield};
use std::sync::OnceLock;

fn search_result_tier(path: &str, view_32: bool) -> RiskTier {
    static SHIELD: OnceLock<Shield> = OnceLock::new();
    let Ok(reg_path) = path.parse::<regis_core::RegPath>() else {
        return RiskTier::T2;
    };
    let root = match reg_path.hive() {
        regis_core::Hive::Hklm => regis_core::CanonicalRoot::Hklm,
        regis_core::Hive::Hkcu => regis_core::CanonicalRoot::Hku("CURRENT".into()),
        regis_core::Hive::Hku => regis_core::CanonicalRoot::Hku("USERS".into()),
        _ => return RiskTier::T2,
    };
    let subkey: Vec<u16> = reg_path.subkey().encode_utf16().collect();
    let view = if view_32 {
        regis_core::RegView::Bits32
    } else {
        regis_core::RegView::Bits64
    };
    let Ok(canonical) = regis_core::CanonicalPath::new(root, view, subkey) else {
        return RiskTier::T2;
    };
    SHIELD.get_or_init(Shield::new).assess(&canonical).tier
}

pub(crate) fn draw(p: &mut Painter<'_, '_>, r: Rect) -> Result<()> {
    draw_inline(p, r)
}

pub(crate) fn draw_inline(p: &mut Painter<'_, '_>, r: Rect) -> Result<()> {
    let pattern = search_pattern(
        &p.state.search.query,
        p.state.search.regex,
        p.state.search_filters.case_sensitive,
    );
    let filters = &p.state.search_filters;
    let is_global = filters.range != SearchRange::CurrentKey;
    let loading = p.state.search_state == LoadState::Loading;

    // Row 1: Scope segmented toggle + status + Stop/Search + Close ("× 返回值表")
    let top_y = r.y + 10.0;
    let close_w = if r.width < 520.0 { 32.0 } else { 96.0 };
    let close_rect = Rect::new(r.right() - 14.0 - close_w, top_y, close_w, 28.0);
    p.icon_label_button(
        close_rect,
        IconKind::Close,
        if r.width < 520.0 { "" } else { "返回值表" },
        HitTarget::CloseSearch,
        ButtonStyle::Normal,
    )?;

    let action_w = 56.0;
    let action_rect = Rect::new(close_rect.x - 8.0 - action_w, top_y, action_w, 28.0);
    p.button(
        action_rect,
        if loading { "停止" } else { "搜索" },
        if loading {
            HitTarget::StopSearch
        } else {
            HitTarget::RunSearch
        },
        if loading {
            ButtonStyle::Danger
        } else if p.state.search.query.trim().is_empty() {
            ButtonStyle::Disabled
        } else {
            ButtonStyle::Primary
        },
    )?;

    let replace_w = 56.0;
    let replace_rect = Rect::new(action_rect.x - 6.0 - replace_w, top_y, replace_w, 28.0);
    p.button(
        replace_rect,
        "替换",
        HitTarget::OpenFindReplace,
        if p.state.search_results.is_empty() {
            ButtonStyle::Disabled
        } else {
            ButtonStyle::Normal
        },
    )?;

    let seg_w = if r.width < 540.0 { 152.0 } else { 184.0 };
    let seg_rect = Rect::new(r.x + 16.0, top_y, seg_w, 28.0);
    p.segmented_tabs(
        seg_rect,
        &["全局注册表", "仅当前键"],
        usize::from(!is_global),
        false,
        |i| HitTarget::SearchScope(i == 0),
    )?;

    let status = match &p.state.search_state {
        LoadState::Loading => p
            .state
            .search_scanned
            .map_or("正在搜索…".into(), |n| format!("已扫描 {n} 个键")),
        LoadState::Ready => format!("{} 项匹配", p.state.search_results.len()),
        LoadState::Error(e) => e.clone(),
        LoadState::Idle => match &pattern {
            Ok(_) => {
                if p.state.search.query.trim().is_empty() {
                    "输入关键词按 Enter 搜索".into()
                } else {
                    "按 Enter 开始搜索".into()
                }
            }
            Err(_) => "正则表达式语法未完成".into(),
        },
    };
    let status_x = seg_rect.right() + 12.0;
    let status_w = (replace_rect.x - status_x - 8.0).max(0.0);
    if status_w > 48.0 {
        p.text(
            &status,
            Rect::new(status_x, top_y, status_w, 28.0),
            FontStyle::Mono(11.5),
            if matches!(p.state.search_state, LoadState::Error(_)) || pattern.is_err() {
                p.palette.bad
            } else {
                p.palette.tx2
            },
        )?;
    }

    // Row 2: Match chips
    let chips = [
        (
            "键名",
            HitTarget::SearchMatch(SearchField::Keys),
            filters.keys,
        ),
        (
            "值名",
            HitTarget::SearchMatch(SearchField::Names),
            filters.names,
        ),
        (
            "值数据",
            HitTarget::SearchMatch(SearchField::Data),
            filters.data,
        ),
        (".* 正则", HitTarget::SearchRegex, p.state.search.regex),
        ("Aa 大小写", HitTarget::SearchCase, filters.case_sensitive),
    ];
    let mut x = r.x + 16.0;
    let mut y = top_y + 36.0;
    for (label, target, active) in chips {
        let width = p.width(label, FontStyle::Sans(12.0))? + 18.0;
        if x + width > r.right() - 16.0 {
            x = r.x + 16.0;
            y += 30.0;
        }
        p.filter_chip(Rect::new(x, y, width, 24.0), label, target, active)?;
        x += width + 6.0;
    }

    let header_bottom = y + 32.0;
    p.ctx
        .draw_hline(r.x, r.right(), header_bottom, p.palette.div);
    if loading {
        let track = Rect::new(r.x, header_bottom - 2.0, r.width, 2.0);
        widgets::empty_state::progress(p, track);
    }

    // Virtualized results list
    let list = Rect::new(
        r.x + 8.0,
        header_bottom + 4.0,
        (r.width - 16.0).max(0.0),
        (r.bottom() - header_bottom - 8.0).max(0.0),
    );
    let mut entries = Vec::new();
    let mut group = None;
    for i in p.state.search_order() {
        let key = p.state.search_key_results.contains(&i);
        if group != Some(key) {
            entries.push((None, if key { "键" } else { "值" }));
            group = Some(key);
        }
        entries.push((Some(i), ""));
    }
    let row_h = 44.0;
    let offset = p.scroll(
        list,
        ScrollArea::SearchResults,
        p.state.search_scroll,
        entries.len() as f32 * row_h,
    );
    p.clipped(list, |p| {
        if entries.is_empty() {
            let (title, help) = match &p.state.search_state {
                LoadState::Ready => (
                    "没有匹配的注册表项",
                    "可以切换为“全局注册表”，或勾选更多匹配字段。",
                ),
                LoadState::Loading => (
                    "正在扫描注册表…",
                    "匹配结果会实时出现，可随时点击“停止”保留已找到的项。",
                ),
                LoadState::Error(error) => ("搜索失败", error.as_str()),
                LoadState::Idle => (
                    "内联搜索注册表",
                    "在顶部搜索框输入关键词，按 Enter 开始；按 Esc 返回值表。",
                ),
            };
            return widgets::empty_state::draw(
                p,
                list,
                IconKind::Search,
                title,
                help,
                Some(("返回值表", HitTarget::CloseSearch)),
            );
        }
        for pos in row_range(entries.len(), offset, list.height, row_h) {
            let row = Rect::new(
                list.x,
                list.y + pos as f32 * row_h - offset,
                list.width,
                row_h,
            );
            let (index, group) = entries[pos];
            let Some(i) = index else {
                p.text(
                    group,
                    Rect::new(row.x + 8.0, row.y + 14.0, row.width - 16.0, 20.0),
                    FontStyle::Semibold(11.5),
                    p.palette.tx3,
                )?;
                continue;
            };
            let v = &p.state.search_results[i];
            let selected = p.state.search_selected == Some(i);
            p.row_background(row, &HitTarget::SearchResult(i), selected, 4.0);
            p.focus_ring(row, &HitTarget::SearchResult(i));
            let key = p.state.search_key_results.contains(&i);
            p.ctx.draw_icon(
                if key {
                    IconKind::Folder
                } else {
                    IconKind::PanelLeft
                },
                Rect::new(row.x + 10.0, row.center().y - 7.5, 15.0, 15.0),
                if selected {
                    p.selected_ink(p.palette.ac)
                } else {
                    p.palette.ac
                },
            )?;
            let mut right_edge = row.right() - 10.0;
            let tier = search_result_tier(&v.path, p.state.view_32);
            if tier != RiskTier::T2 {
                let risk_w = 34.0;
                p.risk_badge(
                    Rect::new(right_edge - risk_w, row.y + 11.0, risk_w, 20.0),
                    tier,
                    true,
                )?;
                right_edge -= risk_w + 6.0;
            }
            if !key {
                let bw = p.badge_width(v.reg_type)?;
                p.badge(
                    Rect::new(right_edge - bw, row.y + 11.0, bw, 20.0),
                    v.reg_type,
                )?;
                right_edge -= bw + 8.0;
            }
            let text_w = (right_edge - (row.x + 36.0)).max(24.0);
            highlight(
                p,
                &v.name,
                Rect::new(row.x + 36.0, row.y + 3.0, text_w, 20.0),
                &pattern,
                selected,
            )?;
            let preview_w = if v.preview.is_empty() {
                0.0
            } else {
                text_w * 0.42
            };
            let ink = if selected {
                p.selected_ink(p.palette.tx2)
            } else {
                p.palette.tx3
            };
            let font = FontStyle::Mono(11.5);
            let path_w = text_w - preview_w;
            // Keep the last whole key visible instead of spending the available
            // width on a repeated hive and common prefix. The model stays intact.
            let compact;
            let path = if p.width(&v.path, font)? > path_w
                && let Some((_, last)) = v.path.rsplit_once('\\')
            {
                compact = format!("…\\{last}");
                &compact
            } else {
                &v.path
            };
            p.text(
                path,
                Rect::new(row.x + 36.0, row.y + 23.0, path_w, 18.0),
                font,
                ink,
            )?;
            if preview_w > 10.0 {
                p.text(
                    &v.preview,
                    Rect::new(
                        right_edge - preview_w + 8.0,
                        row.y + 23.0,
                        preview_w - 8.0,
                        18.0,
                    ),
                    FontStyle::Mono(11.5),
                    ink,
                )?;
            }
            p.hit(row, HitTarget::SearchResult(i));
        }
        Ok(())
    })
}

fn search_pattern(
    query: &str,
    regex: bool,
    case_sensitive: bool,
) -> std::result::Result<regex::Regex, regex::Error> {
    let source = if regex {
        query.to_owned()
    } else {
        regex::escape(query)
    };
    regex::RegexBuilder::new(&source)
        .case_insensitive(!case_sensitive)
        .build()
}

fn highlight(
    p: &mut Painter<'_, '_>,
    text: &str,
    r: Rect,
    pattern: &std::result::Result<regex::Regex, regex::Error>,
    selected: bool,
) -> Result<()> {
    let ink = if selected {
        p.selected_ink(p.palette.tx)
    } else {
        p.palette.tx
    };
    p.clipped(r, |p| {
        if let Ok(pattern) = pattern {
            for found in pattern.find_iter(text).filter(|found| !found.is_empty()) {
                let x = p.width(&text[..found.start()], FontStyle::Sans(13.0))?;
                let width = p.width(found.as_str(), FontStyle::Sans(13.0))?;
                if p.state.theme_mode == crate::theme::ThemeMode::HighContrast {
                    // A solid COLOR_HIGHLIGHT block can hide COLOR_WINDOWTEXT.
                    // Underline instead so the background/foreground pair stays intact.
                    p.ctx
                        .draw_hline(r.x + x, r.x + x + width, r.bottom() - 2.0, ink);
                } else {
                    p.ctx.fill_rounded_rect(
                        Rect::new(r.x + x, r.y + 2.0, width, r.height - 4.0),
                        2.0,
                        p.palette.mark,
                    );
                }
            }
        }
        p.text(text, r, FontStyle::Sans(13.0), ink)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unicode_and_regex_highlights_use_original_text_boundaries() {
        let text = "İ before K and K 中文";
        for (query, regex, expected) in [
            ("k", false, vec!["K", "K"]),
            ("中.", true, vec!["中文"]),
            ("[", false, vec![]),
        ] {
            let pattern = search_pattern(query, regex, false).unwrap();
            assert_eq!(
                pattern
                    .find_iter(text)
                    .map(|found| found.as_str())
                    .collect::<Vec<_>>(),
                expected
            );
        }
        assert!(search_pattern("[", true, false).is_err());
    }
}
