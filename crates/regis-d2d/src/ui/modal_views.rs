use super::{
    primitives::{ButtonStyle, FontStyle, Painter, row_range},
    *,
};
use crate::{IconKind, Rect, Result, theme};
use regis_core::RegType;

enum Footer {
    Done,
    Privilege,
    Import,
    Export,
    FindReplace,
    NewItem(NewItemKind),
}

pub(crate) fn draw(p: &mut Painter<'_, '_>, r: Rect, modal: ActiveModal) -> Result<()> {
    let slots = widgets::modal::Slots::new(r, 52.0, 52.0);
    let foot = slots.footer;
    let body = slots.body.inset(16.0);
    let footer = match modal {
        ActiveModal::Recordings => {
            super::recording_view::draw(p, body)?;
            Footer::Done
        }
        ActiveModal::Search => return super::search_view::draw(p, r),
        ActiveModal::FindReplace => {
            find_replace(p, body)?;
            Footer::FindReplace
        }
        ActiveModal::DangerGuard => return super::confirmation_view::draw(p, r),
        ActiveModal::Commands => {
            p.clipped(body, |p| super::command_palette::draw(p, body))?;
            Footer::Done
        }
        ActiveModal::Import => {
            p.clipped(body, |p| {
                super::preview_views::changes(
                    p,
                    body,
                    &p.state.import_preview,
                    &p.state.import_state,
                )
            })?;
            Footer::Import
        }
        ActiveModal::SnapshotDiff
        | ActiveModal::Toolbox(ToolboxTab::Linter | ToolboxTab::Bloat | ToolboxTab::Snapshot) => {
            return super::diagnostic_views::draw(
                p,
                r,
                super::diagnostic_views::DiagnosticView::from_modal(modal)
                    .expect("diagnostic modal"),
            );
        }
        ActiveModal::Export => {
            p.clipped(body, |p| export(p, body))?;
            Footer::Export
        }
        ActiveModal::Toolbox(ToolboxTab::Recipes) => {
            p.clipped(body, |p| recipes(p, body))?;
            Footer::Done
        }
        ActiveModal::NewItem(kind) => {
            let is_multi = p.state.new_type == RegType::MultiSz;
            let required = match kind {
                NewItemKind::Key => {
                    if is_multi {
                        472.0
                    } else {
                        436.0
                    }
                }
                NewItemKind::Value => {
                    if is_multi {
                        380.0
                    } else {
                        344.0
                    }
                }
                _ => 110.0,
            };
            let (notice, viewport) = body.split_bottom(if p.state.form_error.is_some() {
                42.0
            } else {
                0.0
            });
            let offset = p.scroll(
                viewport,
                ScrollArea::Overlay,
                p.state.overlay_scroll,
                required,
            );
            p.clipped(viewport, |p| {
                new_item(
                    p,
                    Rect::new(
                        viewport.x,
                        viewport.y - offset,
                        viewport.width - 10.0,
                        required,
                    ),
                    kind,
                )
            })?;
            if let Some(error) = &p.state.form_error {
                p.wrapped(error, notice, FontStyle::Sans(11.5), p.palette.bad)?;
            }
            Footer::NewItem(kind)
        }
        ActiveModal::Settings => {
            p.clipped(body, |p| settings(p, body))?;
            Footer::Done
        }
        ActiveModal::Privilege => {
            p.clipped(body, |p| privilege(p, body))?;
            Footer::Privilege
        }
    };
    draw_footer(p, foot, footer)
}

fn draw_footer(p: &mut Painter<'_, '_>, foot: Rect, footer: Footer) -> Result<()> {
    widgets::modal::footer(p, foot);

    p.kbd(Rect::new(foot.x + 16.0, foot.y + 17.0, 32.0, 18.0), "ESC")?;
    p.text(
        "关闭",
        Rect::new(foot.x + 54.0, foot.y + 16.0, 36.0, 20.0),
        FontStyle::Sans(11.0),
        p.palette.tx3,
    )?;
    let (primary_label, primary_target, primary_style, secondary) = match footer {
        Footer::Import => (
            "确认导入",
            HitTarget::ImportSubmit,
            if p.state.import_state == LoadState::Ready
                && !p.state.import_preview.is_empty()
                && !p.state.read_only_lock
            {
                ButtonStyle::Primary
            } else {
                ButtonStyle::Disabled
            },
            Some(("取消", HitTarget::CloseOverlay)),
        ),
        Footer::Export => (
            "导出文件",
            HitTarget::ExportSubmit,
            if p.state.export_preview.is_empty() {
                ButtonStyle::Disabled
            } else {
                ButtonStyle::Primary
            },
            Some(("复制内容", HitTarget::ExportCopy)),
        ),
        Footer::FindReplace => (
            "应用替换",
            HitTarget::ApplyFindReplace,
            if p.state.read_only_lock || p.state.find_replace.preview.is_empty() {
                ButtonStyle::Disabled
            } else {
                ButtonStyle::Primary
            },
            Some(("取消", HitTarget::CloseOverlay)),
        ),
        Footer::NewItem(kind @ (NewItemKind::RenameKey | NewItemKind::RenameValue)) => (
            "保存重命名",
            HitTarget::SubmitNew,
            if p.state.read_only_lock
                || p.state.form_submitting
                || (kind == NewItemKind::RenameKey && p.state.new_name.trim().is_empty())
            {
                ButtonStyle::Disabled
            } else {
                ButtonStyle::Primary
            },
            Some(("取消", HitTarget::CloseOverlay)),
        ),
        Footer::NewItem(_) => (
            "创建",
            HitTarget::SubmitNew,
            if p.state.read_only_lock
                || p.state.form_submitting
                || p.state.new_name.trim().is_empty()
            {
                ButtonStyle::Disabled
            } else {
                ButtonStyle::Primary
            },
            Some(("取消", HitTarget::CloseOverlay)),
        ),
        Footer::Done => ("完成", HitTarget::CloseOverlay, ButtonStyle::Primary, None),
        Footer::Privilege => (
            "完成",
            HitTarget::ConfirmPrivilege,
            ButtonStyle::Primary,
            None,
        ),
    };

    let btn_y = foot.y + 11.0;
    let btn_h = 30.0;
    let mut right = foot.right() - 16.0;

    let primary_w = (p.width(primary_label, FontStyle::Medium(11.5))? + 28.0).max(76.0);
    right -= primary_w;
    p.button(
        Rect::new(right, btn_y, primary_w, btn_h),
        primary_label,
        primary_target,
        primary_style,
    )?;

    if let Some((sec_label, sec_target)) = secondary {
        let sec_w = (p.width(sec_label, FontStyle::Medium(11.5))? + 24.0).max(68.0);
        right -= sec_w + 8.0;
        p.button(
            Rect::new(right, btn_y, sec_w, btn_h),
            sec_label,
            sec_target,
            if matches!(footer, Footer::Export) && p.state.export_preview.is_empty() {
                ButtonStyle::Disabled
            } else {
                ButtonStyle::Normal
            },
        )?;
    }
    if matches!(footer, Footer::Export) {
        let cancel_w = 68.0;
        right -= cancel_w + 8.0;
        p.button(
            Rect::new(right, btn_y, cancel_w, btn_h),
            "取消",
            HitTarget::CloseOverlay,
            ButtonStyle::Ghost,
        )?;
    }
    Ok(())
}

fn find_replace(p: &mut Painter<'_, '_>, r: Rect) -> Result<()> {
    let fr = &p.state.find_replace;
    let half_w = ((r.width - 12.0) * 0.5).max(120.0);
    p.text(
        "查找文本",
        Rect::new(r.x, r.y, half_w, 18.0),
        FontStyle::Sans(11.5),
        p.palette.tx2,
    )?;
    p.text(
        "替换为",
        Rect::new(r.x + half_w + 12.0, r.y, half_w, 18.0),
        FontStyle::Sans(11.5),
        p.palette.tx2,
    )?;
    p.input(
        Rect::new(r.x, r.y + 22.0, half_w, 32.0),
        &fr.find,
        "输入要查找的字符串",
        TextFocus::ReplaceFind,
    )?;
    p.input(
        Rect::new(r.x + half_w + 12.0, r.y + 22.0, half_w, 32.0),
        &fr.replace,
        "输入替换后的字符串（可留空）",
        TextFocus::ReplaceWith,
    )?;

    let chip_y = r.y + 62.0;
    let mut chip_x = r.x;
    let case_label = "Aa 区分大小写";
    let case_w = p.width(case_label, FontStyle::Sans(12.0))? + 18.0;
    p.filter_chip(
        Rect::new(chip_x, chip_y, case_w, 24.0),
        case_label,
        HitTarget::ReplaceCaseToggle,
        fr.case_sensitive,
    )?;
    chip_x += case_w + 8.0;

    if !p.state.search_checked.is_empty() {
        let scope_label = format!("仅选中项 ({})", p.state.search_checked.len());
        let scope_w = p.width(&scope_label, FontStyle::Sans(12.0))? + 18.0;
        p.filter_chip(
            Rect::new(chip_x, chip_y, scope_w, 24.0),
            &scope_label,
            HitTarget::ReplaceScopeToggle,
            fr.selected_only,
        )?;
        chip_x += scope_w + 10.0;
    }

    let summary = if let Some(err) = &fr.error {
        err.clone()
    } else if fr.find.is_empty() {
        "输入查找文本以实时预览差异".into()
    } else if fr.preview.is_empty() {
        "当前搜索命中中没有可替换的字符串值".into()
    } else {
        format!(
            "将替换 {} 条字符串值{}",
            fr.preview.len(),
            if p.state.rehearsing {
                "（演练模式：仅写入预览）"
            } else {
                "（单事务提交，支持 Ctrl+Z 撤销）"
            }
        )
    };
    p.text(
        &summary,
        Rect::new(chip_x, chip_y, (r.right() - chip_x).max(0.0), 24.0),
        FontStyle::Sans(11.5),
        if fr.error.is_some() {
            p.palette.bad
        } else {
            p.palette.tx2
        },
    )?;

    let list_top = chip_y + 34.0;
    p.ctx
        .draw_hline(r.x, r.right(), list_top - 4.0, p.palette.div_soft);
    let list = Rect::new(r.x, list_top, r.width, (r.bottom() - list_top).max(0.0));
    let item_h = 74.0;
    let offset = p.scroll(
        list,
        ScrollArea::Overlay,
        p.state.overlay_scroll,
        fr.preview.len() as f32 * item_h,
    );
    p.clipped(list, |p| {
        if fr.preview.is_empty() {
            return widgets::empty_state::draw(
                p,
                list,
                IconKind::Search,
                if fr.find.is_empty() {
                    "等待输入查找内容"
                } else {
                    "无匹配的字符串值"
                },
                "仅针对当前搜索结果中的 REG_SZ / REG_EXPAND_SZ / REG_MULTI_SZ 值生效。",
                None,
            );
        }
        for i in row_range(fr.preview.len(), offset, list.height, item_h) {
            let item = &fr.preview[i];
            let card = Rect::new(
                list.x,
                list.y + i as f32 * item_h - offset,
                (list.width - 10.0).max(0.0),
                item_h - 6.0,
            );
            p.ctx
                .draw_pill(card, p.palette.base, p.palette.div_soft, theme::R_SM);
            let bw = p.badge_width(item.reg_type)?;
            p.badge(
                Rect::new(card.right() - bw - 8.0, card.y + 6.0, bw, 17.0),
                item.reg_type,
            )?;
            let name = if item.value_name.is_empty() {
                "(默认)"
            } else {
                &item.value_name
            };
            let header = format!("{}  ·  {}", name, item.path);
            p.text(
                &header,
                Rect::new(
                    card.x + 10.0,
                    card.y + 5.0,
                    (card.width - bw - 26.0).max(0.0),
                    19.0,
                ),
                FontStyle::Semibold(11.5),
                p.palette.tx,
            )?;
            p.text(
                &format!("- {}", item.before),
                Rect::new(card.x + 10.0, card.y + 26.0, card.width - 20.0, 18.0),
                FontStyle::Mono(11.0),
                p.palette.bad,
            )?;
            p.text(
                &format!("+ {}", item.after),
                Rect::new(card.x + 10.0, card.y + 45.0, card.width - 20.0, 18.0),
                FontStyle::Mono(11.0),
                p.palette.ok,
            )?;
        }
        Ok(())
    })
}

fn export(p: &mut Painter<'_, '_>, r: Rect) -> Result<()> {
    let fmts = [
        ExportFormat::Reg,
        ExportFormat::Cmd,
        ExportFormat::PowerShell,
    ];
    let active = match p.state.export_format {
        ExportFormat::Reg => 0,
        ExportFormat::Cmd => 1,
        ExportFormat::PowerShell => 2,
    };
    p.segmented_tabs(
        Rect::new(r.x, r.y, 356.0, 30.0),
        &[".reg (v5.00)", "reg.exe CLI", "PowerShell"],
        active,
        true,
        |i| HitTarget::ExportChoice(fmts[i]),
    )?;

    let hint = match p.state.export_format {
        ExportFormat::Reg => "UTF-16 LE · 标准导出",
        ExportFormat::Cmd => "Windows 命令行脚本",
        ExportFormat::PowerShell => "PowerShell 5.1+",
    };
    let hint_w = (p.width(hint, FontStyle::Mono(10.5))? + 18.0).min((r.width - 368.0).max(0.0));
    if hint_w >= 60.0 {
        p.chip(Rect::new(r.right() - hint_w, r.y + 4.0, hint_w, 22.0), hint)?;
    }

    let code = r.split_top(42.0).1;
    p.ctx
        .draw_pill(code, p.palette.base, p.palette.div, theme::R_MD);
    let (head, content) = code.split_top(28.0);
    p.text(
        "导出内容预览",
        Rect::new(head.x + 12.0, head.y, 160.0, head.height),
        FontStyle::Medium(11.0),
        p.palette.tx3,
    )?;
    p.ctx.draw_hline(
        code.x + 1.0,
        code.right() - 1.0,
        head.bottom(),
        p.palette.div_soft,
    );
    let preview = if p.state.export_preview.is_empty() {
        "还没有可导出的内容，请等待预览生成。"
    } else {
        &p.state.export_preview
    };
    super::preview_views::review(p, content.inset(12.0), preview, &[])
}

fn recipes(p: &mut Painter<'_, '_>, r: Rect) -> Result<()> {
    p.button(
        Rect::new(r.right() - 100.0, r.bottom() - 32.0, 100.0, 32.0),
        "导入预演…",
        HitTarget::Import,
        ButtonStyle::Normal,
    )?;
    let list = r.split_bottom(40.0).1;
    let count = p.state.recipes.len();
    let offset = p.scroll(
        list,
        ScrollArea::Overlay,
        p.state.overlay_scroll,
        count as f32 * 74.0,
    );
    p.clipped(list, |p| {
        for i in row_range(count, offset, list.height, 74.0) {
            let recipe = &p.state.recipes[i];
            let card = Rect::new(list.x, list.y + i as f32 * 74.0 - offset, list.width, 64.0);
            p.card(card);
            p.text(
                &recipe.title,
                Rect::new(card.x + 12.0, card.y + 9.0, card.width - 120.0, 22.0),
                FontStyle::Semibold(12.0),
                p.palette.tx,
            )?;
            p.text(
                &recipe.description,
                Rect::new(card.x + 12.0, card.y + 33.0, card.width - 120.0, 20.0),
                FontStyle::Sans(12.0),
                p.palette.tx3,
            )?;
            p.button(
                Rect::new(card.right() - 96.0, card.y + 18.0, 84.0, 28.0),
                "应用配方",
                HitTarget::Recipe(recipe.id.clone()),
                if p.state.read_only_lock {
                    ButtonStyle::Disabled
                } else {
                    ButtonStyle::Normal
                },
            )?;
        }
        Ok(())
    })
}

fn new_item(p: &mut Painter<'_, '_>, r: Rect, kind: NewItemKind) -> Result<()> {
    let path_pill = Rect::new(r.x, r.y, r.width, 32.0);
    p.ctx
        .draw_pill(path_pill, p.palette.base, p.palette.div_soft, theme::R_SM);
    p.ctx.draw_icon(
        IconKind::Folder,
        Rect::new(path_pill.x + 10.0, path_pill.center().y - 6.5, 13.0, 13.0),
        p.palette.tx3,
    )?;
    p.text(
        &p.state.new_item_path,
        Rect::new(
            path_pill.x + 30.0,
            path_pill.y,
            (path_pill.width - 40.0).max(0.0),
            32.0,
        ),
        FontStyle::Mono(11.0),
        p.palette.tx2,
    )?;

    p.text(
        match kind {
            NewItemKind::Key => "新子键名称",
            NewItemKind::Value => "新值名称",
            NewItemKind::RenameKey => "新键名",
            NewItemKind::RenameValue => "新值名（留空表示默认值）",
        },
        Rect::new(r.x, r.y + 44.0, r.width, 20.0),
        FontStyle::Medium(11.5),
        p.palette.tx2,
    )?;
    p.input(
        Rect::new(r.x, r.y + 68.0, r.width, 34.0),
        &p.state.new_name,
        "输入名称…",
        TextFocus::NewName,
    )?;

    let data_height = if p.state.new_type == RegType::MultiSz {
        70.0
    } else {
        34.0
    };
    match kind {
        NewItemKind::Value => {
            p.text(
                "数据类型",
                Rect::new(r.x, r.y + 114.0, r.width, 20.0),
                FontStyle::Medium(11.5),
                p.palette.tx2,
            )?;
            draw_type_cards(p, r.x, r.y + 138.0, r.width)?;
            p.text(
                "值数据 / 内容",
                Rect::new(r.x, r.y + 276.0, r.width, 20.0),
                FontStyle::Medium(11.5),
                p.palette.tx2,
            )?;
            p.input(
                Rect::new(r.x, r.y + 300.0, r.width, data_height),
                &p.state.new_value_data,
                value_data_placeholder(p.state.new_type),
                TextFocus::NewValueData,
            )?;
        }
        NewItemKind::Key => {
            p.ctx
                .draw_hline(r.x, r.right(), r.y + 114.0, p.palette.div_soft);
            p.text(
                "初始值（名称和数据都留空则不创建）",
                Rect::new(r.x, r.y + 124.0, r.width, 20.0),
                FontStyle::Semibold(11.5),
                p.palette.tx,
            )?;
            p.text(
                "初始值名称（留空为默认值，保留首尾空格）",
                Rect::new(r.x, r.y + 148.0, r.width, 18.0),
                FontStyle::Medium(11.0),
                p.palette.tx2,
            )?;
            p.input(
                Rect::new(r.x, r.y + 170.0, r.width, 34.0),
                &p.state.new_value_name,
                "(默认)",
                TextFocus::NewValueName,
            )?;
            p.text(
                "数据类型",
                Rect::new(r.x, r.y + 214.0, r.width, 18.0),
                FontStyle::Medium(11.0),
                p.palette.tx2,
            )?;
            draw_type_cards(p, r.x, r.y + 236.0, r.width)?;
            p.text(
                "初始内容 / 数据",
                Rect::new(r.x, r.y + 372.0, r.width, 18.0),
                FontStyle::Medium(11.0),
                p.palette.tx2,
            )?;
            p.input(
                Rect::new(r.x, r.y + 394.0, r.width, data_height),
                &p.state.new_value_data,
                value_data_placeholder(p.state.new_type),
                TextFocus::NewValueData,
            )?;
        }
        NewItemKind::RenameKey | NewItemKind::RenameValue => {}
    }
    Ok(())
}

fn value_data_placeholder(reg_type: RegType) -> &'static str {
    match reg_type {
        RegType::Sz => "输入字符串内容…",
        RegType::ExpandSz => "例如 %SystemRoot%\\System32",
        RegType::Dword | RegType::DwordBigEndian => "十进制或 0x 十六进制（如 1 或 0x1）",
        RegType::Qword => "64 位整数或 0x 十六进制（如 0 或 0xFF）",
        RegType::MultiSz => "多行字符串（Shift+Enter 换行）",
        RegType::Binary => "十六进制字节（如 01 02 FF）",
        _ => "输入数据内容…",
    }
}

fn draw_type_cards(p: &mut Painter<'_, '_>, x: f32, y: f32, width: f32) -> Result<()> {
    let types = [
        (RegType::Sz, "字符串", p.palette.tx_d),
        (RegType::ExpandSz, "可扩展字符串", p.palette.ok),
        (RegType::Dword, "32 位整数", p.palette.tx),
        (RegType::Qword, "64 位整数", p.palette.tx2),
        (RegType::MultiSz, "多字符串", p.palette.tx3),
        (RegType::Binary, "二进制数据", p.palette.warn),
    ];
    let col_w = (width - 8.0) / 2.0;
    for (i, (reg_type, subtitle, dot)) in types.into_iter().enumerate() {
        let card = Rect::new(
            x + (i % 2) as f32 * (col_w + 8.0),
            y + (i / 2) as f32 * 44.0,
            col_w,
            38.0,
        );
        let target = HitTarget::NewType(reg_type);
        let selected = p.state.new_type == reg_type;
        let hover = p.hovered(&target);
        if selected {
            p.ctx
                .draw_theme_shadow(card, theme::R_SM, p.state.theme_mode.flyout_shadow());
        }
        p.ctx.draw_pill(
            card,
            if selected {
                p.palette.sel
            } else if hover {
                p.palette.base
            } else {
                p.palette.card
            },
            if selected {
                p.palette.tx
            } else if hover {
                p.palette.field_b
            } else {
                p.palette.div
            },
            theme::R_SM,
        );
        p.ctx.fill_circle(card.x + 12.0, card.y + 13.0, 2.5, dot);
        p.text(
            &reg_type.to_string(),
            Rect::new(card.x + 21.0, card.y + 4.0, card.width - 28.0, 17.0),
            FontStyle::MonoMedium(11.0),
            p.palette.tx,
        )?;
        p.text(
            subtitle,
            Rect::new(card.x + 21.0, card.y + 20.0, card.width - 28.0, 15.0),
            FontStyle::Sans(10.0),
            p.palette.tx3,
        )?;
        p.hit(
            card,
            if p.state.form_submitting {
                HitTarget::Disabled(Box::new(target))
            } else {
                target
            },
        );
    }
    Ok(())
}

fn settings(p: &mut Painter<'_, '_>, r: Rect) -> Result<()> {
    p.text(
        "显示与安全",
        Rect::new(r.x + 2.0, r.y, r.width, 18.0),
        FontStyle::Semibold(11.0),
        p.palette.tx3,
    )?;
    let sec_card = Rect::new(r.x, r.y + 24.0, r.width, 114.0);
    p.card(sec_card);

    let row1 = Rect::new(sec_card.x, sec_card.y, sec_card.width, 57.0);
    setting_row_copy(
        p,
        row1,
        "全局只读安全锁",
        "锁定全部写入、删除与回滚操作，防止误改注册表",
    )?;
    p.toggle_switch(
        Rect::new(row1.right() - 46.0, row1.y, 32.0, row1.height),
        p.state.read_only_lock,
        HitTarget::ReadOnly,
        true,
    );

    p.ctx.draw_hline(
        sec_card.x + 14.0,
        sec_card.right() - 14.0,
        sec_card.y + 57.0,
        p.palette.div_soft,
    );

    let row2 = Rect::new(sec_card.x, sec_card.y + 57.0, sec_card.width, 57.0);
    setting_row_copy(
        p,
        row2,
        "ExpertMode 专家模式",
        "允许发起 T0 人类操作；核心仍校验权限与确认",
    )?;
    p.toggle_switch(
        Rect::new(row2.right() - 46.0, row2.y, 32.0, row2.height),
        p.state.pro_mode,
        HitTarget::Pro,
        true,
    );

    let group2_y = sec_card.bottom() + 18.0;
    p.text(
        "集成与权限",
        Rect::new(r.x + 2.0, group2_y, r.width, 18.0),
        FontStyle::Semibold(11.0),
        p.palette.tx3,
    )?;
    let int_card = Rect::new(r.x, group2_y + 24.0, r.width, 114.0);
    p.card(int_card);

    let row3 = Rect::new(int_card.x, int_card.y, int_card.width, 57.0);
    setting_row_copy(
        p,
        row3,
        "AI MCP Server 与安全策略",
        "管理 stdio 连接、审批与脱敏审计记录",
    )?;
    p.button(
        Rect::new(row3.right() - 104.0, row3.y + 14.5, 90.0, 28.0),
        "打开配置 →",
        HitTarget::OpenMcpDrawer,
        ButtonStyle::Normal,
    )?;

    p.ctx.draw_hline(
        int_card.x + 14.0,
        int_card.right() - 14.0,
        int_card.y + 57.0,
        p.palette.div_soft,
    );

    let row4 = Rect::new(int_card.x, int_card.y + 57.0, int_card.width, 57.0);
    let priv_desc = format!(
        "当前级别：{} · 切换时自动保留当前标签页",
        privilege_name(p.state.privilege_level)
    );
    setting_row_copy(p, row4, "进程权限令牌", &priv_desc)?;
    p.button(
        Rect::new(row4.right() - 104.0, row4.y + 14.5, 90.0, 28.0),
        "切换令牌 →",
        HitTarget::Privilege,
        ButtonStyle::Normal,
    )
}

fn setting_row_copy(p: &mut Painter<'_, '_>, row: Rect, title: &str, desc: &str) -> Result<()> {
    p.text(
        title,
        Rect::new(
            row.x + 14.0,
            row.y + 10.0,
            (row.width - 134.0).max(0.0),
            19.0,
        ),
        FontStyle::Medium(12.0),
        p.palette.tx,
    )?;
    p.text(
        desc,
        Rect::new(
            row.x + 14.0,
            row.y + 30.0,
            (row.width - 134.0).max(0.0),
            18.0,
        ),
        FontStyle::Sans(11.0),
        p.palette.tx3,
    )
}

fn privilege(p: &mut Painter<'_, '_>, r: Rect) -> Result<()> {
    p.wrapped(
        "选择目标运行权限级别，切换时将自动保留当前标签页与浏览上下文。",
        r.split_top(34.0).0,
        FontStyle::Sans(12.0),
        p.palette.tx2,
    )?;
    let levels = [
        (
            regis_core::model::PrivilegeLevel::Standard,
            "标准用户",
            "标准用户令牌 · 安全浏览并编辑当前用户 (HKCU) 配置",
        ),
        (
            regis_core::model::PrivilegeLevel::Admin,
            "管理员",
            "管理员令牌 · 允许写入 HKLM 系统配置及按需执行备份还原",
        ),
    ];
    for (i, (level, title, desc)) in levels.into_iter().enumerate() {
        let card = Rect::new(r.x, r.y + 42.0 + i as f32 * 70.0, r.width, 60.0);
        let target = HitTarget::SetPrivilege(level);
        let current = p.state.privilege_level == level;
        let selected = p.state.pending_privilege == level;
        let hover = p.hovered(&target);
        let (bg, border) = if selected {
            (p.palette.sel, p.palette.ac)
        } else if hover {
            (p.palette.ctrl_h, p.palette.ctrl_st_b)
        } else {
            (p.palette.card, p.palette.stroke_card)
        };
        p.ctx.draw_pill(card, bg, border, theme::R_MD);

        let icon_tile = Rect::new(card.x + 12.0, card.y + 16.0, 28.0, 28.0);
        let (tile_bg, tile_border, icon_color) = if selected {
            (p.palette.card, p.palette.ac.with_alpha(0.32), p.palette.ac)
        } else {
            (p.palette.layer2, p.palette.div_soft, p.palette.tx2)
        };
        p.ctx
            .draw_pill(icon_tile, tile_bg, tile_border, theme::R_SM);
        p.ctx
            .draw_icon(IconKind::Shield, icon_tile.inset(7.0), icon_color)?;

        p.text(
            title,
            Rect::new(card.x + 50.0, card.y + 11.0, card.width - 122.0, 20.0),
            FontStyle::Semibold(12.0),
            p.palette.tx,
        )?;
        p.text(
            desc,
            Rect::new(card.x + 50.0, card.y + 32.0, card.width - 122.0, 18.0),
            FontStyle::Sans(11.0),
            p.palette.tx3,
        )?;

        if current {
            let tag = Rect::new(card.right() - 56.0, card.y + 19.0, 44.0, 22.0);
            p.ctx.draw_pill(
                tag,
                p.palette.ac.with_alpha(0.14),
                p.palette.ac.with_alpha(0.35),
                999.0,
            );
            p.centered("当前", tag, FontStyle::Semibold(10.5), p.palette.ac)?;
        }
        p.hit(card, target);
    }
    Ok(())
}

fn privilege_name(level: regis_core::model::PrivilegeLevel) -> &'static str {
    match level {
        regis_core::model::PrivilegeLevel::Standard => "标准用户",
        regis_core::model::PrivilegeLevel::Admin => "管理员",
    }
}
