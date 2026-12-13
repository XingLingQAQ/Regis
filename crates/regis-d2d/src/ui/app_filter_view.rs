use super::widgets::badge::BadgeTone;
use super::{
    primitives::{ButtonStyle, FontStyle, Painter, row_range},
    *,
};
use crate::{IconKind, Insets, Rect, Result};

const APP_ROW_H: f32 = 54.0;
const HIT_ROW_H: f32 = 58.0;
const HEADER_H: f32 = 74.0;
pub(crate) const INDEX_BANNER_H: f32 = 44.0;

pub(crate) fn index_banner_rect(main_rect: Rect, state: &AppFilterState) -> Option<Rect> {
    if !state.index_in_progress {
        return None;
    }
    let (_, rest) = main_rect.split_top(HEADER_H);
    let (banner, _) = rest.split_top(INDEX_BANNER_H);
    Some(banner)
}

pub(crate) fn draw_sidebar(p: &mut Painter<'_, '_>, r: Rect) -> Result<()> {
    let mut y = r.y + 4.0;
    let search_rect = Rect::new(r.x + 8.0, y, (r.width - 16.0).max(0.0), 30.0);
    p.input(
        search_rect,
        &p.state.app_filter.app_query,
        "搜索应用 / 扫描绿色软件",
        TextFocus::AppSearch,
    )?;
    y += 36.0;

    if !p.state.app_filter.app_query.trim().is_empty() {
        p.icon_label_button(
            Rect::new(r.x + 8.0, y, (r.width - 16.0).max(0.0), 28.0),
            IconKind::Search,
            "扫描绿色软件痕迹",
            HitTarget::AppScanPortable,
            ButtonStyle::Normal,
        )?;
        y += 34.0;
    }

    let list = Rect::new(
        r.x + 6.0,
        y,
        (r.width - 12.0).max(0.0),
        (r.bottom() - y - 6.0).max(0.0),
    );
    let visible = p.state.app_filter.visible_apps();
    let offset = p.scroll(
        list,
        ScrollArea::AppList,
        p.state.app_filter.apps_scroll,
        visible.len() as f32 * APP_ROW_H,
    );
    p.clipped(list, |p| {
        if p.state.app_filter.apps_state == LoadState::Loading {
            return widgets::empty_state::loading(
                p,
                list,
                "正在读取已安装应用…",
                "扫描卸载项与安装目录",
            );
        }
        if let LoadState::Error(error) = &p.state.app_filter.apps_state {
            return widgets::empty_state::draw(
                p,
                list,
                IconKind::Alert,
                "读取应用列表失败",
                error,
                Some(("重试", HitTarget::AppRefresh)),
            );
        }
        if visible.is_empty() {
            let has_query = !p.state.app_filter.app_query.trim().is_empty();
            return widgets::empty_state::draw(
                p,
                list,
                IconKind::Layers,
                if has_query {
                    "没有匹配的已安装应用"
                } else {
                    "暂无应用列表"
                },
                if has_query {
                    "可点击上方按钮按关键词扫描绿色软件。"
                } else {
                    "点击刷新读取系统已安装软件。"
                },
                if has_query {
                    Some(("扫描绿色软件", HitTarget::AppScanPortable))
                } else {
                    Some(("刷新列表", HitTarget::AppRefresh))
                },
            );
        }
        for pos in row_range(visible.len(), offset, list.height, APP_ROW_H) {
            let idx = visible[pos];
            let app = &p.state.app_filter.apps[idx];
            let row = Rect::new(
                list.x,
                list.y + pos as f32 * APP_ROW_H - offset,
                list.width,
                APP_ROW_H - 4.0,
            );
            let selected = p.state.app_filter.selected_app == Some(idx);
            let target = HitTarget::AppItem(idx);
            p.row_background(row, &target, selected, 5.0);
            p.focus_ring(row, &target);

            let icon_rect = Rect::new(row.x + 10.0, row.center().y - 10.0, 20.0, 20.0);
            if let Some(icon) = p.state.app_filter.app_icon(&app.id) {
                p.ctx
                    .draw_app_icon(&app.id, icon.width, icon.height, &icon.bgra, icon_rect)?;
            } else {
                p.ctx.fill_rounded_rect(
                    icon_rect,
                    4.0,
                    if selected {
                        p.palette.card
                    } else {
                        p.palette.ctrl
                    },
                );
                p.ctx.draw_icon(
                    IconKind::Layers,
                    icon_rect.inset(3.0),
                    if selected {
                        p.palette.ac
                    } else {
                        p.palette.tx2
                    },
                )?;
            }

            let text_x = row.x + 38.0;
            let arch_label = app.arch.label();
            let arch_w = (p.width(arch_label, FontStyle::Mono(10.5))? + 14.0).min(56.0);
            p.text(
                &app.name,
                Rect::new(
                    text_x,
                    row.y + 4.0,
                    (row.width - arch_w - 50.0).max(0.0),
                    22.0,
                ),
                FontStyle::Semibold(12.5),
                if selected {
                    p.selected_ink(p.palette.tx)
                } else {
                    p.palette.tx
                },
            )?;
            p.chip(
                Rect::new(row.right() - arch_w - 8.0, row.y + 6.0, arch_w, 18.0),
                arch_label,
            )?;

            let hits_text = format!("{} 项", app.hit_count);
            let hits_w = (p.width(&hits_text, FontStyle::Mono(11.0))? + 8.0).min(66.0);
            let sub = if app.publisher.is_empty() {
                "未知厂商"
            } else {
                &app.publisher
            };
            p.text(
                sub,
                Rect::new(
                    text_x,
                    row.y + 26.0,
                    (row.width - hits_w - 50.0).max(0.0),
                    18.0,
                ),
                FontStyle::Sans(11.5),
                if selected {
                    p.selected_ink(p.palette.tx2)
                } else {
                    p.palette.tx3
                },
            )?;
            p.text(
                &hits_text,
                Rect::new(row.right() - hits_w - 8.0, row.y + 26.0, hits_w, 18.0),
                FontStyle::Mono(11.0),
                if selected {
                    p.selected_ink(p.palette.tx2)
                } else {
                    p.palette.tx2
                },
            )?;
            p.hit(row, target);
        }
        Ok(())
    })
}

pub(crate) fn draw_main(p: &mut Painter<'_, '_>, r: Rect) -> Result<()> {
    let (header, rest) = r.split_top(HEADER_H);
    draw_header(p, header)?;
    p.ctx
        .draw_hline(r.x, r.right(), header.bottom(), p.palette.div);

    let rest = if let Some(banner) = index_banner_rect(r, &p.state.app_filter) {
        draw_index_progress_banner(p, banner)?;
        p.ctx
            .draw_hline(r.x, r.right(), banner.bottom(), p.palette.div);
        rest.split_top(banner.height).1
    } else {
        rest
    };

    let pad = 16.0;
    let mut chip_rows = 1usize;
    let mut x = r.x + pad;
    for &cat in AppCategory::ALL {
        let w = p.width(cat.label(), FontStyle::Sans(12.0))? + 20.0;
        if x + w > r.right() - pad && x > r.x + pad {
            x = r.x + pad;
            chip_rows += 1;
        }
        x += w + 6.0;
    }
    let compact = r.width < 660.0;
    let filter_h = 8.0 + chip_rows as f32 * 30.0 + 38.0;
    let (filters, list) = rest.split_top(filter_h);
    draw_filters(p, filters, compact)?;
    p.ctx
        .draw_hline(r.x, r.right(), filters.bottom(), p.palette.div);

    draw_results(p, list)
}

fn draw_index_progress_banner(p: &mut Painter<'_, '_>, banner: Rect) -> Result<()> {
    let pad = 16.0;
    p.ctx.fill_rect(banner, p.palette.ctrl);

    let summary = p.state.app_filter.indexing_summary_text();
    let spinner_rect = Rect::new(banner.x + pad, banner.y + 10.0, 12.0, 12.0);
    p.spinner(spinner_rect);

    let pct_label = if p.state.app_filter.index_progress > 0.0 {
        format!(
            "{}%",
            (p.state.app_filter.index_progress.clamp(0.0, 1.0) * 100.0).round() as u32
        )
    } else {
        "扫描中".into()
    };
    let pct_w = p.width(&pct_label, FontStyle::MonoSemibold(11.0))? + 4.0;
    let text_x = spinner_rect.right() + 8.0;
    let text_w = (banner.right() - pad - pct_w - 8.0 - text_x).max(0.0);
    p.text(
        &summary,
        Rect::new(text_x, banner.y + 6.0, text_w, 18.0),
        FontStyle::Sans(12.0),
        p.palette.tx,
    )?;
    p.text(
        &pct_label,
        Rect::new(banner.right() - pad - pct_w, banner.y + 6.0, pct_w, 18.0),
        FontStyle::MonoSemibold(11.0),
        p.palette.ac,
    )?;

    // Fluent 2 3px rounded progress bar (determinate or smooth indeterminate sweep)
    let track = Rect::new(
        banner.x + pad,
        banner.y + 30.0,
        (banner.width - pad * 2.0).max(0.0),
        3.0,
    );
    p.ctx.fill_rounded_rect(track, 1.5, p.palette.div);
    if track.width > 0.0 {
        let progress = p.state.app_filter.index_progress;
        if progress > 0.0 {
            let fill_w = (track.width * progress.clamp(0.0, 1.0))
                .max(6.0)
                .min(track.width);
            p.ctx.fill_rounded_rect(
                Rect::new(track.x, track.y, fill_w, track.height),
                1.5,
                p.palette.ac,
            );
        } else {
            let cycle = (p.state.motion.frame.elapsed.as_secs_f32() * 0.75).fract();
            let bar_w = (track.width * 0.28).clamp(48.0, 160.0).min(track.width);
            let travel = track.width + bar_w;
            let raw_x = track.x - bar_w + travel * cycle;
            let start_x = raw_x.max(track.x);
            let end_x = (raw_x + bar_w).min(track.right());
            if end_x > start_x {
                p.ctx.fill_rounded_rect(
                    Rect::new(start_x, track.y, end_x - start_x, track.height),
                    1.5,
                    p.palette.ac,
                );
            }
        }
    }
    Ok(())
}

fn draw_header(p: &mut Painter<'_, '_>, header: Rect) -> Result<()> {
    let pad = 16.0;
    let refresh_w = 72.0;
    let export_w = 112.0;
    let can_export = p.state.app_filter.can_export_hits();

    let refresh_rect = Rect::new(
        header.right() - pad - refresh_w,
        header.y + 12.0,
        refresh_w,
        30.0,
    );
    p.icon_label_button(
        refresh_rect,
        IconKind::Refresh,
        "刷新",
        HitTarget::AppRefresh,
        ButtonStyle::Normal,
    )?;

    let export_rect = Rect::new(
        refresh_rect.x - 8.0 - export_w,
        header.y + 12.0,
        export_w,
        30.0,
    );
    p.icon_label_button(
        export_rect,
        IconKind::Export,
        "导出筛选项",
        HitTarget::AppExport,
        if can_export {
            ButtonStyle::Normal
        } else {
            ButtonStyle::Disabled
        },
    )?;

    if !p.state.app_filter.index_in_progress {
        let freshness = p.state.app_filter.freshness_label();
        let fw = p
            .width(&freshness, FontStyle::Sans(11.0))?
            .min(export_w + refresh_w + 8.0);
        p.text(
            &freshness,
            Rect::new(header.right() - pad - fw, header.y + 46.0, fw, 18.0),
            FontStyle::Sans(11.0),
            p.palette.tx3,
        )?;
    }

    let text_w = (export_rect.x - header.x - pad - 12.0).max(0.0);
    if let Some(app) = p.state.app_filter.selected_app_entry() {
        let icon_rect = Rect::new(header.x + pad, header.y + 20.0, 24.0, 24.0);
        if let Some(icon) = p.state.app_filter.app_icon(&app.id) {
            p.ctx
                .draw_app_icon(&app.id, icon.width, icon.height, &icon.bgra, icon_rect)?;
        } else {
            p.ctx.fill_rounded_rect(icon_rect, 5.0, p.palette.ctrl);
            p.ctx
                .draw_icon(IconKind::Layers, icon_rect.inset(4.0), p.palette.ac)?;
        }
        let title_x = header.x + pad + 34.0;
        let header_text_w = (export_rect.x - title_x - 12.0).max(0.0);
        let name_w = p
            .width(&app.name, FontStyle::Semibold(15.0))?
            .min(header_text_w);
        p.text(
            &app.name,
            Rect::new(title_x, header.y + 12.0, name_w, 26.0),
            FontStyle::Semibold(15.0),
            p.palette.tx,
        )?;
        let mut badge_x = title_x + name_w + 8.0;
        if !app.version.is_empty() {
            let ver = format!("v{}", app.version);
            let vw = p.width(&ver, FontStyle::Mono(10.5))? + 14.0;
            if badge_x + vw <= export_rect.x - 8.0 {
                p.chip(Rect::new(badge_x, header.y + 16.0, vw, 19.0), &ver)?;
                badge_x += vw + 6.0;
            }
        }
        let arch = app.arch.label();
        let aw = p.width(arch, FontStyle::Mono(10.5))? + 14.0;
        if badge_x + aw <= export_rect.x - 8.0 {
            p.chip(Rect::new(badge_x, header.y + 16.0, aw, 19.0), arch)?;
        }
        let install = if app.install_path.is_empty() {
            "安装路径未登记"
        } else {
            &app.install_path
        };
        p.text(
            install,
            Rect::new(title_x, header.y + 42.0, header_text_w, 20.0),
            FontStyle::Mono(11.5),
            p.palette.tx3,
        )?;
    } else {
        p.text(
            "按应用筛选查看",
            Rect::new(header.x + pad, header.y + 12.0, text_w, 26.0),
            FontStyle::Semibold(15.0),
            p.palette.tx,
        )?;
        p.text(
            "在左侧选择已安装软件，或输入关键词扫描绿色软件关联项",
            Rect::new(header.x + pad, header.y + 42.0, text_w, 20.0),
            FontStyle::Sans(12.0),
            p.palette.tx3,
        )?;
    }
    Ok(())
}

fn draw_filters(p: &mut Painter<'_, '_>, area: Rect, compact: bool) -> Result<()> {
    let pad = 16.0;
    let mut x = area.x + pad;
    let mut y = area.y + 8.0;
    for &cat in AppCategory::ALL {
        let label = cat.label();
        let w = p.width(label, FontStyle::Sans(12.0))? + 20.0;
        if x + w > area.right() - pad && x > area.x + pad {
            x = area.x + pad;
            y += 30.0;
        }
        p.filter_chip(
            Rect::new(x, y, w, 26.0),
            label,
            HitTarget::AppCategory(cat),
            p.state.app_filter.category == cat,
        )?;
        x += w + 6.0;
    }

    let row2_y = y + 32.0;
    let seg_w = if compact { 188.0 } else { 206.0 };
    p.segmented_tabs(
        Rect::new(area.x + pad, row2_y, seg_w, 28.0),
        &["仅精确匹配", "含推测关联"],
        usize::from(p.state.app_filter.include_inferred),
        false,
        |i| HitTarget::AppConfidence(i == 1),
    )?;

    let input_x = area.x + pad + seg_w + 10.0;
    let input_w = (area.right() - pad - input_x).max(96.0);
    p.input(
        Rect::new(input_x, row2_y, input_w, 28.0),
        &p.state.app_filter.result_query,
        "筛选结果关键词",
        TextFocus::AppResultFilter,
    )
}

fn draw_results(p: &mut Painter<'_, '_>, list: Rect) -> Result<()> {
    const HINT_BAR_H: f32 = 38.0;
    let visible = p.state.app_filter.visible_hits();
    let hidden_inferred = p.state.app_filter.hidden_inferred_count();
    let extra_h = if !visible.is_empty() && hidden_inferred > 0 {
        HINT_BAR_H + 10.0
    } else {
        0.0
    };
    let offset = p.scroll(
        list,
        ScrollArea::AppResults,
        p.state.app_filter.results_scroll,
        visible.len() as f32 * HIT_ROW_H + 12.0 + extra_h,
    );
    p.clipped(list, |p| {
        if p.state.app_filter.hits_state == LoadState::Loading {
            return widgets::empty_state::loading(
                p,
                list,
                "正在聚合应用关联注册表项…",
                "按软件配置、卸载项、自启与文件关联分类整理",
            );
        }
        if let LoadState::Error(error) = &p.state.app_filter.hits_state {
            return widgets::empty_state::draw(
                p,
                list,
                IconKind::Alert,
                "扫描应用关联项失败",
                error,
                Some(("重试", HitTarget::AppRefresh)),
            );
        }
        if visible.is_empty() {
            let has_selection = p.state.app_filter.selected_app_entry().is_some()
                || !p.state.app_filter.hits.is_empty();
            let detail = if hidden_inferred > 0 {
                format!("已隐藏 {hidden_inferred} 项推测关联（点击「含推测关联」查看）")
            } else if has_selection {
                "尝试切换分类、勾选“含推测关联”或清空关键词筛选。".to_owned()
            } else {
                "从左侧列表点选已安装应用，或在左侧搜索框输入绿色软件名进行扫描。".to_owned()
            };
            return widgets::empty_state::draw(
                p,
                list,
                IconKind::Search,
                if has_selection {
                    "当前筛选条件下没有匹配项"
                } else {
                    "选择一个应用开始查看"
                },
                &detail,
                if hidden_inferred > 0 {
                    Some(("查看推测关联", HitTarget::AppConfidence(true)))
                } else {
                    None
                },
            );
        }

        for pos in row_range(visible.len(), offset, list.height, HIT_ROW_H) {
            let idx = visible[pos];
            let hit = &p.state.app_filter.hits[idx];
            let row = Rect::new(
                list.x + 12.0,
                list.y + 6.0 + pos as f32 * HIT_ROW_H - offset,
                (list.width - 24.0).max(0.0),
                HIT_ROW_H - 6.0,
            );
            let selected = p.state.app_filter.selected_hit == Some(idx);
            let target = HitTarget::AppResult(idx);
            p.row_background(row, &target, selected, 5.0);
            p.focus_ring(row, &target);

            let conf_w = 40.0;
            let risk_w = 34.0;
            let badges_w = conf_w + risk_w + 18.0;
            let title = match &hit.value_name {
                Some(name) if !name.is_empty() => format!("{}\\{name}", hit.path),
                _ => hit.path.clone(),
            };
            p.text(
                &title,
                Rect::new(
                    row.x + 10.0,
                    row.y + 4.0,
                    (row.width - badges_w - 16.0).max(0.0),
                    22.0,
                ),
                FontStyle::MonoMedium(12.0),
                if selected {
                    p.selected_ink(p.palette.tx)
                } else {
                    p.palette.tx
                },
            )?;
            p.risk_badge(
                Rect::new(row.right() - badges_w + 2.0, row.y + 6.0, risk_w, 18.0),
                hit.tier,
                true,
            )?;
            p.status_badge(
                Rect::new(row.right() - conf_w - 8.0, row.y + 6.0, conf_w, 18.0),
                hit.confidence.label(),
                if hit.confidence == AppConfidence::Exact {
                    BadgeTone::Success
                } else {
                    BadgeTone::Warning
                },
            )?;

            let mut meta_x = row.x + 10.0;
            let cat_label = hit.category.label();
            let cat_w = p.width(cat_label, FontStyle::Mono(10.5))? + 12.0;
            p.chip(Rect::new(meta_x, row.y + 28.0, cat_w, 18.0), cat_label)?;
            meta_x += cat_w + 6.0;
            if let Some(reg_type) = hit.reg_type {
                let bw = p.badge_width(reg_type)?.min(110.0);
                p.badge(Rect::new(meta_x, row.y + 27.0, bw, 19.0), reg_type)?;
                meta_x += bw + 8.0;
            }
            p.text(
                &hit.preview,
                Rect::new(
                    meta_x,
                    row.y + 27.0,
                    (row.right() - meta_x - 10.0).max(0.0),
                    20.0,
                ),
                FontStyle::Mono(11.5),
                if selected {
                    p.selected_ink(p.palette.tx2)
                } else {
                    p.palette.tx2
                },
            )?;
            p.ctx.draw_hline(
                row.x + 8.0,
                row.right() - 8.0,
                row.bottom() + 2.0,
                p.palette.div_soft,
            );
            p.hit(row.inset(Insets::uniform(0.0)), target);
        }

        if hidden_inferred > 0 {
            let hint_y = list.y + 6.0 + visible.len() as f32 * HIT_ROW_H + 4.0 - offset;
            let hint_rect = Rect::new(
                list.x + 12.0,
                hint_y,
                (list.width - 24.0).max(0.0),
                HINT_BAR_H - 4.0,
            );
            let target = HitTarget::AppConfidence(true);
            let hovered = p.state.hovered.as_ref() == Some(&target);
            p.ctx.draw_pill(
                hint_rect,
                if hovered {
                    p.palette.subtle_h
                } else {
                    p.palette.ctrl
                },
                p.palette.div,
                5.0,
            );
            let icon_rect = Rect::new(hint_rect.x + 10.0, hint_rect.center().y - 7.0, 14.0, 14.0);
            p.ctx.draw_icon(IconKind::Info, icon_rect, p.palette.ac)?;
            let hint_text =
                format!("已隐藏 {hidden_inferred} 项推测关联（点击「含推测关联」查看）");
            p.text(
                &hint_text,
                Rect::new(
                    icon_rect.right() + 8.0,
                    hint_rect.y + 7.0,
                    (hint_rect.width - 36.0).max(0.0),
                    20.0,
                ),
                FontStyle::Sans(12.0),
                if hovered { p.palette.ac } else { p.palette.tx2 },
            )?;
            p.hit(hint_rect, target);
        }
        Ok(())
    })
}
