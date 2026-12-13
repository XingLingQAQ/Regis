use super::{HitTarget, InspectorPivot, TextFocus};
use crate::anim::{
    AnimFrame, AnimValue, CaretBlink, Easing, FrameRequest, HOVER_DURATION, PresenceAnim,
    SpinnerAnim,
};
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct UiMotion {
    pub frame: AnimFrame,
    pub live: bool,
    pub overlay: PresenceAnim,
    pub menu: PresenceAnim,
    pub pivot: AnimValue,
    pub spinner: SpinnerAnim,
    pub caret: CaretBlink,
    focus: Option<TextFocus>,
    pub pressed: Option<HitTarget>,
    transitions: Vec<(HitTarget, AnimValue)>,
    switches: [AnimValue; 3],
    pub toast_started: std::collections::BTreeMap<u64, Duration>,
}
impl Default for UiMotion {
    fn default() -> Self {
        Self {
            frame: AnimFrame {
                elapsed: Duration::ZERO,
                delta: Duration::ZERO,
                animations_enabled: false,
            },
            live: false,
            overlay: PresenceAnim::new(false),
            menu: PresenceAnim::new(false),
            pivot: AnimValue::new(0.0),
            spinner: SpinnerAnim::default(),
            caret: CaretBlink::default(),
            focus: None,
            pressed: None,
            transitions: Vec::new(),
            switches: std::array::from_fn(|_| AnimValue::new(0.0)),
            toast_started: Default::default(),
        }
    }
}
impl UiMotion {
    pub fn advance(
        &mut self,
        frame: AnimFrame,
        hover: Option<&HitTarget>,
        pivot: InspectorPivot,
        overlay: bool,
        loading: bool,
    ) {
        self.frame = frame;
        self.live = true;
        for target in [hover, self.pressed.as_ref()].into_iter().flatten() {
            if !self.transitions.iter().any(|(id, _)| id == target) {
                self.transitions.push((target.clone(), AnimValue::new(0.0)));
            }
        }
        for (target, value) in &mut self.transitions {
            let pressed = self.pressed.as_ref() == Some(target);
            value.set_target(
                if pressed {
                    2.0
                } else if hover == Some(target) {
                    1.0
                } else {
                    0.0
                },
                if pressed {
                    Duration::ZERO
                } else {
                    HOVER_DURATION
                },
                Easing::EaseOut,
                frame,
            );
        }
        self.transitions
            .retain(|(_, v)| v.is_active() || v.value() != 0.0);
        self.pivot.set_target(
            match pivot {
                InspectorPivot::Data => 0.0,
                InspectorPivot::Permissions => 1.0,
                InspectorPivot::History => 2.0,
            },
            Duration::from_millis(180),
            Easing::FastOutSlowIn,
            frame,
        );
        self.overlay.set_visible(overlay, frame);
        self.spinner.set_running(loading, frame);
    }
    pub fn sync_focus(&mut self, focus: Option<TextFocus>) {
        if self.focus != focus {
            self.focus = focus;
            self.caret.reset(focus.is_some(), self.frame);
        }
    }
    pub fn interaction(&self, target: &HitTarget, hovered: bool) -> f32 {
        if self.pressed.as_ref() == Some(target) {
            return 2.0;
        }
        if !self.live {
            return if hovered { 1.0 } else { 0.0 };
        }
        self.transitions
            .iter()
            .find(|(id, _)| id == target)
            .map_or(0.0, |(_, v)| v.value())
    }
    pub fn opacity(&self) -> f32 {
        if self.live {
            self.overlay.opacity()
        } else {
            1.0
        }
    }
    pub fn offset(&self, distance: f32) -> f32 {
        if self.live {
            self.overlay.offset(distance)
        } else {
            0.0
        }
    }
    pub fn switches(&mut self, states: [bool; 3]) {
        for (value, state) in self.switches.iter_mut().zip(states) {
            value.set_target(
                if state { 1.0 } else { 0.0 },
                Duration::from_millis(180),
                Easing::FastOutSlowIn,
                self.frame,
            );
        }
    }
    pub fn switch_position(&self, target: &HitTarget, on: bool) -> f32 {
        let index = match target {
            HitTarget::ReadOnly => 0,
            HitTarget::Pro => 1,
            HitTarget::ToggleMcp => 2,
            _ => return f32::from(on),
        };
        if self.live {
            self.switches[index].value()
        } else {
            f32::from(on)
        }
    }
    pub fn toast_opacity(&self, id: u64) -> f32 {
        self.toast_started.get(&id).map_or(1.0, |start| {
            if self.frame.animations_enabled {
                Easing::EaseOut.sample((self.frame.elapsed - *start).as_secs_f32() / 0.25)
            } else {
                1.0
            }
        })
    }
    pub fn request(&self) -> FrameRequest {
        let extra = self.switches.iter().fold(FrameRequest::IDLE, |r, v| {
            r.merge(v.frame_request(self.frame))
        });
        let extra = self.toast_started.values().fold(extra, |r, start| {
            let expires = *start + Duration::from_secs(5);
            let enter = self.frame.animations_enabled
                && self.frame.elapsed - *start < Duration::from_millis(250);
            r.merge(if enter {
                FrameRequest::NEXT_FRAME
            } else {
                FrameRequest::at(expires)
            })
        });
        self.transitions.iter().fold(
            extra
                .merge(self.overlay.frame_request(self.frame))
                .merge(self.menu.frame_request(self.frame))
                .merge(self.pivot.frame_request(self.frame))
                .merge(self.spinner.frame_request(self.frame))
                .merge(self.caret.frame_request(self.frame)),
            |request, (_, v)| request.merge(v.frame_request(self.frame)),
        )
    }
}
