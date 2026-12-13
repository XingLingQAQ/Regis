use super::{HitTarget, InspectorPivot, SidebarMode, TextFocus, UiState};
use crate::theme::ThemeMode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CommandGroup {
    Edit,
    Navigate,
    View,
    Mode,
    Diagnostics,
    Tabs,
}
impl CommandGroup {
    const fn label(self) -> &'static str {
        match self {
            Self::Edit => "编辑",
            Self::Navigate => "导航",
            Self::View => "视图",
            Self::Mode => "模式",
            Self::Diagnostics => "诊断",
            Self::Tabs => "标签",
        }
    }
}

struct PaletteCommand {
    group: CommandGroup,
    label: &'static str,
    shortcut: &'static str,
    target: fn(&UiState) -> HitTarget,
}

const COMMANDS: &[PaletteCommand] = &[
    // 编辑
    PaletteCommand {
        group: CommandGroup::Edit,
        label: "新建子键",
        shortcut: "",
        target: |_| HitTarget::NewMenu,
    },
    PaletteCommand {
        group: CommandGroup::Edit,
        label: "新建值",
        shortcut: "",
        target: |_| HitTarget::NewValue,
    },
    PaletteCommand {
        group: CommandGroup::Edit,
        label: "重命名当前键",
        shortcut: "F2",
        target: |_| HitTarget::RenameKey,
    },
    PaletteCommand {
        group: CommandGroup::Edit,
        label: "撤销注册表变更",
        shortcut: "Ctrl+Z",
        target: |_| HitTarget::Undo,
    },
    PaletteCommand {
        group: CommandGroup::Edit,
        label: "重做注册表变更",
        shortcut: "Ctrl+Y",
        target: |_| HitTarget::Redo,
    },
    PaletteCommand {
        group: CommandGroup::Edit,
        label: "复制当前路径",
        shortcut: "Ctrl+C",
        target: |_| HitTarget::CopyPath,
    },
    // 导航
    PaletteCommand {
        group: CommandGroup::Navigate,
        label: "搜索注册表",
        shortcut: "Ctrl+F",
        target: |_| HitTarget::Search,
    },
    PaletteCommand {
        group: CommandGroup::Edit,
        label: "查找并替换",
        shortcut: "Ctrl+H",
        target: |_| HitTarget::OpenFindReplace,
    },
    PaletteCommand {
        group: CommandGroup::Navigate,
        label: "编辑地址栏",
        shortcut: "Ctrl+L",
        target: |_| HitTarget::Focus(TextFocus::Address),
    },
    PaletteCommand {
        group: CommandGroup::Navigate,
        label: "刷新当前键",
        shortcut: "F5",
        target: |_| HitTarget::Refresh,
    },
    PaletteCommand {
        group: CommandGroup::Navigate,
        label: "收藏 / 取消收藏当前键",
        shortcut: "Ctrl+D",
        target: |_| HitTarget::ToggleBookmark,
    },
    PaletteCommand {
        group: CommandGroup::Navigate,
        label: "切换按应用筛选视图",
        shortcut: "",
        target: |s| {
            HitTarget::SidebarMode(if s.sidebar_mode == SidebarMode::ByApp {
                SidebarMode::RegistryTree
            } else {
                SidebarMode::ByApp
            })
        },
    },
    // 视图
    PaletteCommand {
        group: CommandGroup::View,
        label: "切换左侧目录树",
        shortcut: "",
        target: |_| HitTarget::ToggleLeft,
    },
    PaletteCommand {
        group: CommandGroup::View,
        label: "打开检查器",
        shortcut: "",
        target: |_| HitTarget::InspectorPivot(InspectorPivot::Data),
    },
    PaletteCommand {
        group: CommandGroup::View,
        label: "切换浅色 / 深色主题",
        shortcut: "",
        target: |_| HitTarget::Theme,
    },
    PaletteCommand {
        group: CommandGroup::View,
        label: "切换 64 位 / 32 位注册表视图",
        shortcut: "",
        target: |_| HitTarget::MirrorWow64,
    },
    // 模式
    PaletteCommand {
        group: CommandGroup::Mode,
        label: "只读保护锁",
        shortcut: "",
        target: |_| HitTarget::ReadOnly,
    },
    PaletteCommand {
        group: CommandGroup::Mode,
        label: "专业模式",
        shortcut: "",
        target: |_| HitTarget::Pro,
    },
    PaletteCommand {
        group: CommandGroup::Mode,
        label: "演练模式",
        shortcut: "",
        target: |_| HitTarget::Rehearsal,
    },
    PaletteCommand {
        group: CommandGroup::Mode,
        label: "变更录制",
        shortcut: "",
        target: |_| HitTarget::Record,
    },
    // 诊断
    PaletteCommand {
        group: CommandGroup::Diagnostics,
        label: "死链扫描",
        shortcut: "",
        target: |_| HitTarget::RunLinter,
    },
    PaletteCommand {
        group: CommandGroup::Diagnostics,
        label: "快照对比",
        shortcut: "",
        target: |_| HitTarget::Snapshot,
    },
    PaletteCommand {
        group: CommandGroup::Diagnostics,
        label: "膨胀分析",
        shortcut: "",
        target: |_| HitTarget::RunBloat,
    },
    PaletteCommand {
        group: CommandGroup::Diagnostics,
        label: "微调配方",
        shortcut: "",
        target: |_| HitTarget::Toolbox,
    },
    PaletteCommand {
        group: CommandGroup::Diagnostics,
        label: "变更历史",
        shortcut: "",
        target: |_| HitTarget::History,
    },
    PaletteCommand {
        group: CommandGroup::Diagnostics,
        label: "导入注册表文件",
        shortcut: "",
        target: |_| HitTarget::Import,
    },
    PaletteCommand {
        group: CommandGroup::Diagnostics,
        label: "导出当前键",
        shortcut: "",
        target: |_| HitTarget::Export,
    },
    PaletteCommand {
        group: CommandGroup::Diagnostics,
        label: "设置",
        shortcut: "",
        target: |_| HitTarget::Settings,
    },
    // 标签
    PaletteCommand {
        group: CommandGroup::Tabs,
        label: "新建标签",
        shortcut: "Ctrl+T",
        target: |_| HitTarget::NewTab,
    },
    PaletteCommand {
        group: CommandGroup::Tabs,
        label: "关闭当前标签",
        shortcut: "Ctrl+W",
        target: |s| HitTarget::CloseTab(s.active().id),
    },
];

fn fuzzy_match(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    if haystack.contains(needle) {
        return true;
    }
    let mut chars = needle.chars();
    let mut cur = chars.next();
    for ch in haystack.chars() {
        if Some(ch) == cur {
            cur = chars.next();
            if cur.is_none() {
                return true;
            }
        }
    }
    false
}

impl UiState {
    pub(crate) fn palette_commands(&self) -> Vec<usize> {
        let query = self.command_query.trim().to_lowercase();
        COMMANDS
            .iter()
            .enumerate()
            .filter(|(_, cmd)| {
                fuzzy_match(&cmd.label.to_lowercase(), &query)
                    || fuzzy_match(&cmd.group.label().to_lowercase(), &query)
                    || fuzzy_match(&cmd.shortcut.to_lowercase(), &query)
            })
            .map(|(i, _)| i)
            .collect()
    }

    pub(crate) fn palette_tooltip(&self, index: usize) -> String {
        let cmd = &COMMANDS[index];
        if cmd.shortcut.is_empty() {
            cmd.label.into()
        } else {
            format!("{} ({})", cmd.label, cmd.shortcut)
        }
    }

    pub(crate) fn palette_target(&self, index: usize) -> Option<HitTarget> {
        let cmd = COMMANDS.get(index)?;
        let target = (cmd.target)(self);
        let enabled = match &target {
            HitTarget::Undo => self.undo_depth > 0 && !self.read_only_lock,
            HitTarget::Redo => self.redo_depth > 0 && !self.read_only_lock,
            HitTarget::NewValue | HitTarget::NewMenu => !self.read_only_lock,
            HitTarget::RenameKey => !self.read_only_lock && self.path().contains('\\'),
            HitTarget::CloseTab(_) => self.tabs.len() > 1,
            _ => true,
        };
        enabled.then_some(target)
    }

    fn palette_status(&self, index: usize) -> Option<(&'static str, bool)> {
        match (COMMANDS[index].target)(self) {
            HitTarget::ReadOnly => Some((
                if self.read_only_lock {
                    "已锁定"
                } else {
                    "可写"
                },
                self.read_only_lock,
            )),
            HitTarget::Pro => Some((
                if self.pro_mode {
                    "已开启"
                } else {
                    "已关闭"
                },
                self.pro_mode,
            )),
            HitTarget::Rehearsal => Some((
                if self.rehearsing {
                    "演练中"
                } else {
                    "已关闭"
                },
                self.rehearsing,
            )),
            HitTarget::Record => Some((
                if self.recording {
                    "录制中"
                } else {
                    "已关闭"
                },
                self.recording,
            )),
            HitTarget::ToggleLeft => {
                Some((if self.left_open { "显示" } else { "隐藏" }, self.left_open))
            }
            HitTarget::Theme => Some((
                match self.theme_mode {
                    ThemeMode::Dark => "深色",
                    ThemeMode::Light => "浅色",
                    ThemeMode::HighContrast => "高对比度",
                },
                self.theme_mode == ThemeMode::Dark,
            )),
            HitTarget::MirrorWow64 => {
                Some((if self.view_32 { "32 位" } else { "64 位" }, self.view_32))
            }
            HitTarget::SidebarMode(_) => Some((
                if self.sidebar_mode == SidebarMode::ByApp {
                    "按应用"
                } else {
                    "注册表树"
                },
                self.sidebar_mode == SidebarMode::ByApp,
            )),
            _ => None,
        }
    }
}

enum PaletteRow {
    Header(&'static str),
    Item { pos: usize, index: usize },
}

fn build_rows(commands: &[usize]) -> Vec<PaletteRow> {
    let mut rows = Vec::new();
    let mut current_group = None;
    for (pos, &index) in commands.iter().enumerate() {
        let group = COMMANDS[index].group;
        if current_group != Some(group) {
            rows.push(PaletteRow::Header(group.label()));
            current_group = Some(group);
        }
        rows.push(PaletteRow::Item { pos, index });
    }
    rows
}

pub(crate) fn selected_y(state: &UiState, selected_pos: usize) -> f32 {
    let rows = build_rows(&state.palette_commands());
    let mut y = 0.0;
    for row in rows {
        match row {
            PaletteRow::Header(_) => y += 24.0,
            PaletteRow::Item { pos, .. } => {
                if pos == selected_pos {
                    return y;
                }
                y += 34.0;
            }
        }
    }
    y
}

#[cfg(windows)]
pub(crate) fn modal_height(state: &UiState) -> f32 {
    let rows = build_rows(&state.palette_commands());
    let content_h = if rows.is_empty() {
        160.0
    } else {
        rows.iter()
            .map(|r| match r {
                PaletteRow::Header(_) => 24.0,
                PaletteRow::Item { .. } => 34.0,
            })
            .sum::<f32>()
    };
    (184.0 + content_h).clamp(240.0, 500.0)
}

#[cfg(windows)]
pub(crate) fn draw(
    p: &mut super::primitives::Painter<'_, '_>,
    r: crate::Rect,
) -> crate::Result<()> {
    use super::primitives::{ButtonStyle, FontStyle};
    use crate::Rect;
    p.input(
        Rect::new(r.x, r.y, r.width, 34.0),
        &p.state.command_query,
        "输入命令、分组或快捷键…",
        TextFocus::Command,
    )?;
    let body = r.split_top(44.0).1;
    let commands = p.state.palette_commands();
    let rows = build_rows(&commands);
    let total_h: f32 = rows
        .iter()
        .map(|row| match row {
            PaletteRow::Header(_) => 24.0,
            PaletteRow::Item { .. } => 34.0,
        })
        .sum();
    let offset = p.scroll(
        body,
        super::ScrollArea::Overlay,
        p.state.overlay_scroll,
        total_h,
    );
    p.clipped(body, |p| {
        if rows.is_empty() {
            return super::widgets::empty_state::draw(
                p,
                body,
                crate::IconKind::Search,
                "没有匹配的命令",
                "修改上方关键词，或清空输入查看全部命令。",
                None,
            );
        }
        let mut y = body.y - offset;
        for row in rows {
            match row {
                PaletteRow::Header(group_label) => {
                    let h = 24.0;
                    if y + h >= body.y && y <= body.bottom() {
                        p.text(
                            group_label,
                            Rect::new(body.x + 8.0, y + 4.0, body.width - 16.0, 18.0),
                            FontStyle::Semibold(11.0),
                            p.palette.tx3,
                        )?;
                    }
                    y += h;
                }
                PaletteRow::Item { pos, index } => {
                    let h = 34.0;
                    if y + h >= body.y && y <= body.bottom() {
                        let cmd = &COMMANDS[index];
                        let rect = Rect::new(body.x, y + 1.0, body.width, 32.0);
                        let enabled = p.state.palette_target(index).is_some();
                        p.label_button(
                            rect,
                            "",
                            HitTarget::RunCommand(index),
                            if !enabled {
                                ButtonStyle::Disabled
                            } else if pos == p.state.command_selected {
                                ButtonStyle::Normal
                            } else {
                                ButtonStyle::Ghost
                            },
                            FontStyle::Sans(13.0),
                        )?;
                        let mut right_edge = rect.right() - 10.0;
                        if !cmd.shortcut.is_empty() {
                            let kbd_w = p.width(cmd.shortcut, FontStyle::Mono(11.0))? + 12.0;
                            p.kbd(
                                Rect::new(right_edge - kbd_w, rect.y + 7.0, kbd_w, 18.0),
                                cmd.shortcut,
                            )?;
                            right_edge -= kbd_w + 8.0;
                        }
                        if let Some((status_label, active)) = p.state.palette_status(index) {
                            let sw = p.width(status_label, FontStyle::Sans(11.0))? + 14.0;
                            let pill = Rect::new(right_edge - sw, rect.y + 6.0, sw, 20.0);
                            p.ctx.fill_rounded_rect(
                                pill,
                                10.0,
                                if active {
                                    p.palette.sel
                                } else {
                                    p.palette.subtle_h
                                },
                            );
                            p.centered(
                                status_label,
                                pill,
                                FontStyle::Semibold(10.5),
                                if active { p.palette.ac } else { p.palette.tx3 },
                            )?;
                            right_edge -= sw + 8.0;
                        }
                        p.text(
                            cmd.label,
                            Rect::new(
                                rect.x + 12.0,
                                rect.y,
                                (right_edge - rect.x - 16.0).max(20.0),
                                rect.height,
                            ),
                            FontStyle::Sans(13.0),
                            if enabled {
                                p.palette.tx
                            } else {
                                p.palette.tx_d
                            },
                        )?;
                    }
                    y += h;
                }
            }
        }
        Ok(())
    })
}
