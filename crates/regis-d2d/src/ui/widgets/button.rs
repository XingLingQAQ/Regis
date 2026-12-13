use super::painter::{FontStyle, Painter};
use crate::ui::HitTarget;
use crate::{IconKind, Rect, Result, theme::Color};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonStyle {
    Ghost,
    Normal,
    Primary,
    Active,
    Danger,
    Disabled,
}

impl Painter<'_, '_> {
    pub fn button(
        &mut self,
        rect: Rect,
        label: &str,
        target: HitTarget,
        style: ButtonStyle,
    ) -> Result<()> {
        self.label_button(rect, label, target, style, FontStyle::Sans(13.0))
    }

    pub fn label_button(
        &mut self,
        rect: Rect,
        label: &str,
        target: HitTarget,
        style: ButtonStyle,
        font: FontStyle,
    ) -> Result<()> {
        let ink = self.button_face(rect, target, style);
        self.centered(
            label,
            rect.inset(crate::Insets::new(6.0, 0.0, 6.0, 0.0)),
            font,
            ink,
        )
    }

    pub fn icon_label_button(
        &mut self,
        rect: Rect,
        icon: IconKind,
        label: &str,
        target: HitTarget,
        style: ButtonStyle,
    ) -> Result<()> {
        let ink = self.button_face(rect, target, style);
        let label_width = self.width(label, FontStyle::Sans(13.0))?;
        let content_width = 15.0
            + if label.is_empty() {
                0.0
            } else {
                label_width + 7.0
            };
        let x = rect.center().x - content_width / 2.0;
        self.ctx
            .draw_icon(icon, Rect::new(x, rect.center().y - 7.5, 15.0, 15.0), ink)?;
        self.text(
            label,
            Rect::new(x + 22.0, rect.y, label_width, rect.height),
            FontStyle::Sans(13.0),
            ink,
        )
    }

    pub fn icon_button(
        &mut self,
        rect: Rect,
        icon: IconKind,
        target: HitTarget,
        enabled: bool,
    ) -> Result<()> {
        self.styled_icon_button(
            rect,
            icon,
            target,
            if enabled {
                ButtonStyle::Ghost
            } else {
                ButtonStyle::Disabled
            },
        )
    }

    pub fn styled_icon_button(
        &mut self,
        rect: Rect,
        icon: IconKind,
        target: HitTarget,
        style: ButtonStyle,
    ) -> Result<()> {
        let ink = self.button_face(rect, target, style);
        self.ctx.draw_icon(
            icon,
            Rect::new(rect.center().x - 7.5, rect.center().y - 7.5, 15.0, 15.0),
            ink,
        )
    }

    pub(crate) fn button_face(
        &mut self,
        rect: Rect,
        target: HitTarget,
        style: ButtonStyle,
    ) -> Color {
        let c = self.palette;
        if style == ButtonStyle::Disabled {
            self.hit(rect, HitTarget::Disabled(Box::new(target)));
            return c.tx_d;
        }
        let (base, hover, press, border, ink) = match style {
            ButtonStyle::Primary => (c.ac, c.ac_h, c.ac_p, c.ac, c.on_ac),
            ButtonStyle::Active => (c.sel, c.sel_h, c.subtle_p, c.ac, self.selected_ink(c.ac)),
            ButtonStyle::Normal => (c.ctrl, c.ctrl_h, c.ctrl_p, c.ctrl_st, c.tx),
            ButtonStyle::Danger => (c.ctrl, c.bad_bg, c.ctrl_p, c.ctrl_st, c.bad),
            ButtonStyle::Disabled => unreachable!(),
            ButtonStyle::Ghost => (
                c.ctrl.with_alpha(0.0),
                c.subtle_h,
                c.subtle_p,
                c.ctrl_st.with_alpha(0.0),
                c.tx2,
            ),
        };
        let bg = self.interaction_color(&target, base, hover, press);
        self.ctx.draw_pill(rect, bg, border, 6.0);
        if !self.state.suppress_focus_ring && self.state.keyboard_focus.as_ref() == Some(&target) {
            if style == ButtonStyle::Primary {
                self.ctx
                    .stroke_rounded_rect(rect.inset(2.0), 3.0, c.on_ac, 2.0);
            } else {
                self.focus_ring(rect, &target);
            }
        }
        self.hit(rect, target);
        ink
    }

    pub fn focus_ring(&mut self, rect: Rect, target: &HitTarget) {
        if !self.state.suppress_focus_ring && self.state.keyboard_focus.as_ref() == Some(target) {
            self.ctx
                .stroke_rounded_rect(rect.inset(2.0), 3.0, self.palette.focus, 2.0);
        }
    }
}
