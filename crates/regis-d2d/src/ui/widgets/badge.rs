use super::painter::{FontStyle, Painter};
use crate::{Rect, Result};
use regis_core::{RegType, shield::RiskTier};

#[derive(Clone, Copy)]
pub enum BadgeTone {
    Neutral,
    Success,
    Warning,
    Danger,
}
impl Painter<'_, '_> {
    pub fn status_badge(&mut self, rect: Rect, label: &str, tone: BadgeTone) -> Result<()> {
        let (background, ink) = match tone {
            BadgeTone::Neutral => (self.palette.subtle_h, self.palette.tx2),
            BadgeTone::Success => (self.palette.ok_bg, self.palette.ok),
            BadgeTone::Warning => (self.palette.warn_bg, self.palette.warn),
            BadgeTone::Danger => (self.palette.bad_bg, self.palette.bad),
        };
        self.ctx.fill_rounded_rect(rect, 6.0, background);
        self.centered(label, rect, FontStyle::Medium(11.5), ink)
    }

    pub fn risk_badge(&mut self, rect: Rect, tier: RiskTier, compact: bool) -> Result<()> {
        let (label, tone) = match tier {
            RiskTier::T0 => (
                if compact { "T0" } else { "T0 系统关键" },
                BadgeTone::Danger,
            ),
            RiskTier::T1 => (
                if compact { "T1" } else { "T1 敏感位置" },
                BadgeTone::Warning,
            ),
            RiskTier::T2 => (
                if compact { "T2" } else { "T2 常规位置" },
                BadgeTone::Success,
            ),
        };
        self.status_badge(rect, label, tone)
    }

    pub fn kbd(&mut self, rect: Rect, label: &str) -> Result<()> {
        self.ctx
            .draw_pill(rect, self.palette.base, self.palette.div, 4.0);
        self.centered(label, rect, FontStyle::Mono(11.0), self.palette.tx3)
    }

    pub fn badge(&mut self, rect: Rect, kind: RegType) -> Result<()> {
        self.ctx
            .draw_pill(rect, self.palette.card, self.palette.div, 4.0);
        let dot = match kind {
            RegType::Dword | RegType::DwordBigEndian | RegType::Qword => self.palette.t_num,
            RegType::Binary => self.palette.t_bin,
            RegType::Sz | RegType::ExpandSz | RegType::MultiSz => self.palette.t_str,
            _ => self.palette.t_sp,
        };
        self.ctx
            .fill_circle(rect.x + 10.0, rect.center().y, 3.0, dot);
        self.text(
            &kind.to_string(),
            Rect::new(rect.x + 19.0, rect.y, rect.width - 25.0, rect.height),
            FontStyle::MonoMedium(11.5),
            self.palette.tx2,
        )
    }
    pub fn badge_width(&self, kind: RegType) -> Result<f32> {
        Ok(self.width(&kind.to_string(), FontStyle::MonoMedium(11.5))? + 27.0)
    }
}
