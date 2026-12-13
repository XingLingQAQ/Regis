use super::painter::{FontStyle, Painter};
use crate::{Rect, Result};
impl Painter<'_, '_> {
    pub fn filter_chip(
        &mut self,
        rect: Rect,
        label: &str,
        target: crate::ui::HitTarget,
        active: bool,
    ) -> Result<()> {
        use super::button::ButtonStyle;
        self.label_button(
            rect,
            label,
            target,
            if active {
                ButtonStyle::Active
            } else {
                ButtonStyle::Normal
            },
            FontStyle::Sans(12.0),
        )
    }

    pub fn chip(&mut self, rect: Rect, label: &str) -> Result<()> {
        self.ctx
            .draw_pill(rect, self.palette.card, self.palette.div, 999.0);
        self.centered(label, rect, FontStyle::Mono(10.5), self.palette.tx3)
    }
}
