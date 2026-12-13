use super::painter::{FontStyle, Painter};
use crate::ui::*;
use crate::{IconKind, Rect, Result, theme};
impl Painter<'_, '_> {
    pub fn pivot_tabs(
        &mut self,
        rect: Rect,
        tabs: &[(&str, HitTarget)],
        active: usize,
        position: f32,
    ) -> Result<()> {
        for (i, (label, target)) in tabs.iter().enumerate() {
            let tab = Rect::new(rect.x + 12.0 + i as f32 * 48.0, rect.y, 40.0, 36.0);
            self.label_button(
                tab,
                label,
                target.clone(),
                super::button::ButtonStyle::Ghost,
                if i == active {
                    FontStyle::Semibold(13.0)
                } else {
                    FontStyle::Sans(13.0)
                },
            )?;
        }
        self.ctx
            .draw_hline(rect.x, rect.right(), rect.bottom(), self.palette.div);
        self.ctx.fill_rounded_rect(
            Rect::new(
                rect.x + 24.0 + position * 48.0,
                rect.bottom() - 2.0,
                16.0,
                3.0,
            ),
            1.5,
            self.palette.ac,
        );
        Ok(())
    }

    pub fn checkbox(&mut self, rect: Rect, label: &str, on: bool, target: HitTarget) -> Result<()> {
        let box_rect = Rect::new(rect.x, rect.center().y - 9.0, 18.0, 18.0);
        let bg = if on {
            self.interaction_color(
                &target,
                self.palette.ac,
                self.palette.ac_h,
                self.palette.ac_p,
            )
        } else {
            self.interaction_color(
                &target,
                self.palette.ctrl,
                self.palette.ctrl_h,
                self.palette.ctrl_p,
            )
        };
        self.ctx.draw_pill(
            box_rect,
            bg,
            if on {
                self.palette.ac
            } else {
                self.palette.field_b
            },
            4.0,
        );
        if on {
            self.ctx
                .draw_icon(IconKind::Check, box_rect.inset(3.0), self.palette.on_ac)?;
        }
        self.text(
            label,
            Rect::new(rect.x + 26.0, rect.y, rect.width - 26.0, rect.height),
            FontStyle::Sans(12.0),
            self.palette.tx,
        )?;
        self.focus_ring(rect, &target);
        self.hit(rect, target);
        Ok(())
    }

    pub fn toggle_switch(&mut self, rect: Rect, on: bool, target: HitTarget, enabled: bool) {
        let track = Rect::new(rect.x, rect.center().y - 10.0, 40.0, 20.0);
        let bg = if !enabled {
            self.palette.ctrl_d
        } else if on {
            self.interaction_color(
                &target,
                self.palette.ac,
                self.palette.ac_h,
                self.palette.ac_p,
            )
        } else {
            self.interaction_color(
                &target,
                self.palette.ctrl,
                self.palette.ctrl_h,
                self.palette.ctrl_p,
            )
        };
        self.ctx.draw_pill(
            track,
            bg,
            if on {
                self.palette.ac
            } else {
                self.palette.field_b
            },
            10.0,
        );
        let progress = self.state.motion.switch_position(&target, on);
        self.ctx.fill_circle(
            track.x + 9.0 + progress * 20.0,
            track.center().y,
            5.0,
            if on {
                self.palette.on_ac
            } else {
                self.palette.tx2
            },
        );
        self.focus_ring(track, &target);
        self.hit(
            track.inset(-4.0),
            if enabled {
                target
            } else {
                HitTarget::Disabled(Box::new(target))
            },
        );
    }
    pub fn segmented_tabs<F>(
        &mut self,
        rect: Rect,
        labels: &[&str],
        active: usize,
        mono: bool,
        mut target_for: F,
    ) -> Result<()>
    where
        F: FnMut(usize) -> HitTarget,
    {
        self.ctx.fill_rounded_rect(rect, 4.0, self.palette.subtle_h);
        let inner = rect.inset(2.0);
        let seg_w = inner.width / labels.len() as f32;
        let font = if mono {
            FontStyle::MonoMedium(11.0)
        } else {
            FontStyle::Medium(11.5)
        };
        for (i, label) in labels.iter().enumerate() {
            let seg = Rect::new(inner.x + i as f32 * seg_w, inner.y, seg_w, inner.height);
            let target = target_for(i);
            let is_active = i == active;
            if is_active {
                if self.state.theme_mode != theme::ThemeMode::HighContrast {
                    self.ctx.draw_shadow(seg, 3.0, theme::Elevation::Xs);
                }
                let bg = if target == HitTarget::Block {
                    self.palette.ctrl
                } else {
                    self.interaction_color(
                        &target,
                        self.palette.ctrl,
                        self.palette.ctrl_h,
                        self.palette.ctrl_p,
                    )
                };
                self.ctx.draw_pill(seg, bg, self.palette.ctrl_st, 3.0);
            } else {
                self.row_background(seg, &target, false, 3.0);
            }
            self.centered(
                label,
                seg.inset(crate::Insets::new(4.0, 0.0, 4.0, 0.0)),
                font,
                if is_active {
                    self.palette.tx
                } else {
                    self.palette.tx2
                },
            )?;
            self.focus_ring(seg, &target);
            self.hit(seg, target);
        }
        Ok(())
    }
}
