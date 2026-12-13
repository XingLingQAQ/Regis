use super::super::painter::Painter;
use crate::ui::*;
use crate::{IconKind, Rect, Result};
impl Painter<'_, '_> {
    pub fn input(
        &mut self,
        rect: Rect,
        value: &str,
        placeholder: &str,
        focus: TextFocus,
    ) -> Result<()> {
        let focused = self.state.text_focus == Some(focus);
        let mini = matches!(focus, TextFocus::TreeFilter | TextFocus::ValueFilter);
        let search_box = focus == TextFocus::Search;
        let bg = if focused {
            self.palette.card
        } else {
            self.interaction_color(
                &HitTarget::Focus(focus),
                self.palette.ctrl,
                self.palette.ctrl_h,
                self.palette.ctrl_p,
            )
        };
        if focused {
            self.ctx.fill_rounded_rect(rect, 8.0, bg);
            self.ctx
                .stroke_rounded_rect(rect.inset(0.75), 8.0, self.palette.ac, 1.5);
        } else {
            self.ctx.draw_pill(rect, bg, self.palette.ctrl_st, 8.0);
        }
        let font = super::font(focus);
        if mini || search_box {
            let side = if search_box { 14.0 } else { 12.0 };
            let ix = if search_box { 11.0 } else { 8.0 };
            self.ctx.draw_icon(
                IconKind::Search,
                Rect::new(rect.x + ix, rect.center().y - side / 2.0, side, side),
                if focused {
                    self.palette.tx
                } else {
                    self.palette.tx_d
                },
            )?;
        }
        let text_rect = super::text_rect(rect, focus);
        if value.is_empty() {
            self.text(placeholder, text_rect, font, self.palette.tx3)?;
        }
        let selection = focused.then(|| {
            (
                self.state.text_selection.range(),
                self.state.text_selection.caret,
            )
        });
        let multiline = super::multiline(focus);
        self.ctx.draw_themed_text_editor(
            value,
            text_rect,
            font.style(),
            selection,
            multiline,
            crate::d2d::TextEditorAppearance {
                scroll: focused.then(|| self.state.text_viewport.for_focus(focus)),
                palette: self.palette,
                selection_ink: self.selected_ink(self.palette.tx),
                caret_visible: !self.state.motion.live
                    || self.state.motion.caret.visible(self.state.motion.frame),
            },
        )?;
        self.hit(rect, HitTarget::Focus(focus));
        Ok(())
    }
}
