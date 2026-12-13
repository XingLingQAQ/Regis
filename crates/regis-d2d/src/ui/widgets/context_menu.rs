use super::painter::{FontStyle, Painter};
use crate::ui::*;
use crate::{IconKind, Insets, Point, Rect, Result, Size, TextAlign, theme};

const ITEM_H: f32 = 28.0;
const SEP_H: f32 = 9.0;
const PAD_Y: f32 = 5.0;

pub fn place_menu(anchor: Point, size: Size, bounds: Rect) -> Rect {
    let margin = 6.0;
    let width = size.width.min((bounds.width - margin * 2.0).max(0.0));
    let height = size.height.min((bounds.height - margin * 2.0).max(0.0));
    let x = if anchor.x + width <= bounds.right() - margin {
        anchor.x
    } else if anchor.x - width >= bounds.x + margin {
        anchor.x - width
    } else {
        bounds.right() - margin - width
    }
    .clamp(
        bounds.x + margin,
        (bounds.right() - margin - width).max(bounds.x + margin),
    );
    let y = if anchor.y + height <= bounds.bottom() - margin {
        anchor.y
    } else if anchor.y - height >= bounds.y + margin {
        anchor.y - height
    } else {
        bounds.bottom() - margin - height
    }
    .clamp(
        bounds.y + margin,
        (bounds.bottom() - margin - height).max(bounds.y + margin),
    );
    Rect::new(x, y, width, height)
}

pub(crate) fn draw(p: &mut Painter<'_, '_>, bounds: Rect) -> Result<()> {
    let Some(menu) = p.state.context_menu.clone() else {
        return Ok(());
    };
    let entries = p.state.context_entries(&menu);
    if entries.is_empty() {
        return Ok(());
    }
    let opacity = if p.state.motion.live {
        p.state.motion.menu.opacity()
    } else {
        1.0
    };
    let mut max_w: f32 = 228.0;
    let mut menu_h = PAD_Y * 2.0;
    for entry in &entries {
        match entry {
            ContextMenuEntry::Separator => menu_h += SEP_H,
            ContextMenuEntry::Item {
                label, shortcut, ..
            } => {
                menu_h += ITEM_H;
                let lw = p.width(label, FontStyle::Sans(12.5))?;
                let sw = if shortcut.is_empty() {
                    0.0
                } else {
                    p.width(shortcut, FontStyle::Mono(11.0))? + 16.0
                };
                max_w = max_w.max((48.0 + lw + sw + 18.0).min(292.0));
            }
        }
    }
    let mut r = place_menu(menu.position, Size::new(max_w, menu_h), bounds);
    if p.state.motion.live {
        r.y += p.state.motion.menu.offset(8.0);
    }

    p.faded(bounds, opacity, |p| {
        p.hit(bounds, HitTarget::DismissOverlay);
        p.ctx
            .draw_theme_shadow(r, theme::R_MD, p.state.theme_mode.flyout_shadow());
        p.ctx
            .draw_pill(r, p.palette.card, p.palette.div, theme::R_MD);
        p.hit(r, HitTarget::ScrollBlock);
        let mut y = r.y + PAD_Y;
        for (index, entry) in entries.iter().enumerate() {
            match *entry {
                ContextMenuEntry::Separator => {
                    p.ctx.draw_hline(
                        r.x + 8.0,
                        r.right() - 8.0,
                        y + SEP_H * 0.5,
                        p.palette.div_soft,
                    );
                    y += SEP_H;
                }
                ContextMenuEntry::Item {
                    label,
                    action,
                    shortcut,
                    enabled,
                    danger,
                } => {
                    p.menu_entry(
                        Rect::new(r.x + 5.0, y, r.width - 10.0, ITEM_H),
                        label,
                        action,
                        shortcut,
                        enabled,
                        danger,
                        menu.selected == Some(index),
                    )?;
                    y += ITEM_H;
                }
            }
        }
        Ok(())
    })
}

fn action_icon(action: ContextAction) -> IconKind {
    match action {
        ContextAction::ToggleExpand => IconKind::ChevronDown,
        ContextAction::NewKey
        | ContextAction::NewValue
        | ContextAction::NewTypedValue(_)
        | ContextAction::NewTab => IconKind::Plus,
        ContextAction::Rename | ContextAction::RenameValue => IconKind::Rename,
        ContextAction::EditValue => IconKind::Edit,
        ContextAction::Delete | ContextAction::TextClear => IconKind::Trash,
        ContextAction::Pin => IconKind::Pin,
        ContextAction::Export | ContextAction::ExportKeyReg => IconKind::Export,
        ContextAction::MirrorHive | ContextAction::MirrorWow64 => IconKind::Swap,
        ContextAction::ToggleBookmark => IconKind::Star,
        ContextAction::ScanKeyLinter => IconKind::Wrench,
        ContextAction::AnalyzeKeyBloat => IconKind::Layers,
        ContextAction::Refresh => IconKind::Refresh,
        ContextAction::CloseTab
        | ContextAction::CloseOtherTabs
        | ContextAction::CloseTabsToRight
        | ContextAction::CloseInspector => IconKind::Close,
        ContextAction::Watch => IconKind::Record,
        ContextAction::OpenTab | ContextAction::DuplicateTab => IconKind::Split,
        ContextAction::LocateInTree
        | ContextAction::LocateFile
        | ContextAction::JumpClsid
        | ContextAction::JumpRegistryPath => IconKind::LocateFile,
        ContextAction::RollbackHistory | ContextAction::TextUndo => IconKind::Undo,
        ContextAction::TextRedo => IconKind::Redo,
        ContextAction::TextPaste | ContextAction::PasteHere => IconKind::Clipboard,
        ContextAction::CopyHex => IconKind::Bytes,
        ContextAction::CopyPath
        | ContextAction::CopyKeyName
        | ContextAction::CopyName
        | ContextAction::CopyData
        | ContextAction::CopyValueOrDecode
        | ContextAction::CopySubkey
        | ContextAction::CopyValueItem
        | ContextAction::TextCut
        | ContextAction::TextCopy
        | ContextAction::TextSelectAll => IconKind::Copy,
    }
}

impl Painter<'_, '_> {
    #[allow(clippy::too_many_arguments)]
    fn menu_entry(
        &mut self,
        rect: Rect,
        label: &str,
        action: ContextAction,
        shortcut: &str,
        enabled: bool,
        danger: bool,
        selected: bool,
    ) -> Result<()> {
        let target = HitTarget::Context(action);
        let hover = if danger {
            self.palette.bad_bg
        } else {
            self.palette.subtle_h
        };
        if enabled {
            let base = if selected {
                hover
            } else {
                hover.with_alpha(0.0)
            };
            let bg = self.interaction_color(&target, base, hover, self.palette.subtle_p);
            self.ctx.fill_rounded_rect(rect, theme::R_XS, bg);
        }
        let shortcut_w = if shortcut.is_empty() {
            0.0
        } else {
            self.width(shortcut, FontStyle::Mono(11.0))? + 12.0
        };
        let ink = if !enabled {
            self.palette.tx_d
        } else if danger {
            self.palette.bad
        } else {
            self.palette.tx
        };
        let icon_ink = if !enabled {
            self.palette.tx_d
        } else if danger {
            self.palette.bad
        } else {
            self.palette.tx2
        };
        self.text(
            label,
            rect.inset(Insets::new(34.0, 0.0, shortcut_w + 10.0, 0.0)),
            FontStyle::Sans(12.5),
            ink,
        )?;
        self.ctx.draw_icon(
            action_icon(action),
            Rect::new(rect.x + 10.0, rect.center().y - 7.0, 14.0, 14.0),
            icon_ink,
        )?;
        if !shortcut.is_empty() {
            self.ctx.draw_text(
                shortcut,
                Rect::new(
                    rect.right() - shortcut_w - 8.0,
                    rect.y,
                    shortcut_w,
                    rect.height,
                ),
                FontStyle::Mono(11.0).style(),
                if enabled {
                    self.palette.tx3
                } else {
                    self.palette.tx_d
                },
                TextAlign::Right,
            )?;
        }
        if enabled {
            if selected {
                self.ctx
                    .stroke_rounded_rect(rect.inset(1.0), theme::R_XS, self.palette.focus, 1.5);
            } else {
                self.focus_ring(rect, &target);
            }
            self.hit(rect, target);
        } else {
            self.hit(rect, HitTarget::Disabled(Box::new(target)));
        }
        Ok(())
    }
}
