//! Clock-driven state only; the window owns frame requests and the view owns layout.

use std::time::{Duration, Instant};

use crate::theme::Color;

pub const FRAME_INTERVAL: Duration = Duration::from_nanos(16_666_667);
pub const HOVER_DURATION: Duration = Duration::from_millis(100);
pub const PRESS_DURATION: Duration = Duration::from_millis(120);
pub const ENTER_DURATION: Duration = Duration::from_millis(250);
pub const EXIT_DURATION: Duration = Duration::from_millis(150);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Easing {
    Linear,
    EaseOut,
    EaseIn,
    EaseInOut,
    FastOutSlowIn,
    CubicBezier(f32, f32, f32, f32),
}

impl Easing {
    /// Custom curves require x control points in 0..=1; y may overshoot.
    pub fn sample(self, progress: f32) -> f32 {
        let x = progress.clamp(0.0, 1.0);
        if x == 0.0 || x == 1.0 {
            return x;
        }
        let (x1, y1, x2, y2) = match self {
            Self::Linear => return x,
            Self::EaseOut => (0.0, 0.0, 0.0, 1.0),
            Self::EaseIn => (1.0, 0.0, 1.0, 1.0),
            Self::EaseInOut => (0.33, 0.0, 0.67, 1.0),
            Self::FastOutSlowIn => (0.4, 0.0, 0.2, 1.0),
            Self::CubicBezier(x1, y1, x2, y2) => (x1, y1, x2, y2),
        };
        let cubic = |t: f32, a: f32, b: f32| {
            let u = 1.0 - t;
            3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t
        };
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..24 {
            let t = (lo + hi) * 0.5;
            if cubic(t, x1, x2) < x {
                lo = t;
            } else {
                hi = t;
            }
        }
        cubic((lo + hi) * 0.5, y1, y2)
    }
}

pub trait Interpolate: Copy + PartialEq {
    fn interpolate(self, target: Self, progress: f32) -> Self;
}

impl Interpolate for f32 {
    fn interpolate(self, target: Self, progress: f32) -> Self {
        self + (target - self) * progress
    }
}

impl Interpolate for Color {
    fn interpolate(self, target: Self, progress: f32) -> Self {
        Self {
            r: self.r.interpolate(target.r, progress),
            g: self.g.interpolate(target.g, progress),
            b: self.b.interpolate(target.b, progress),
            a: self.a.interpolate(target.a, progress),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct AnimFrame {
    pub elapsed: Duration,
    pub delta: Duration,
    pub animations_enabled: bool,
}

pub struct AnimClock {
    origin: Instant,
    previous: Duration,
}

impl Default for AnimClock {
    fn default() -> Self {
        Self::new()
    }
}

impl AnimClock {
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
            previous: Duration::ZERO,
        }
    }

    pub fn elapsed(&self) -> Duration {
        self.origin.elapsed()
    }

    pub fn tick(&mut self, animations_enabled: bool) -> AnimFrame {
        let elapsed = self.elapsed();
        let delta = elapsed - self.previous;
        self.previous = elapsed;
        AnimFrame {
            elapsed,
            delta,
            animations_enabled,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameRequest {
    continuous: bool,
    deadline: Option<Duration>,
}

impl FrameRequest {
    pub const IDLE: Self = Self {
        continuous: false,
        deadline: None,
    };
    pub const NEXT_FRAME: Self = Self {
        continuous: true,
        deadline: None,
    };

    /// Absolute deadline in the owning AnimClock's time domain.
    pub const fn at(deadline: Duration) -> Self {
        Self {
            continuous: false,
            deadline: Some(deadline),
        }
    }

    pub fn merge(self, other: Self) -> Self {
        Self {
            continuous: self.continuous || other.continuous,
            deadline: match (self.deadline, other.deadline) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            },
        }
    }
}

pub struct FrameScheduler {
    interval: Duration,
    last_frame: Duration,
}

impl Default for FrameScheduler {
    fn default() -> Self {
        Self::new(FRAME_INTERVAL)
    }
}

impl FrameScheduler {
    pub fn new(interval: Duration) -> Self {
        Self {
            interval,
            last_frame: Duration::ZERO,
        }
    }

    pub fn begin_frame(&mut self, now: Duration) {
        let next = self.last_frame + self.interval;
        self.last_frame = if now >= next && now < next + self.interval {
            next
        } else {
            now
        };
    }

    pub(crate) fn is_due(&self, now: Duration) -> bool {
        now >= self.last_frame + self.interval
    }

    pub(crate) fn next_frame(&self, now: Duration) -> Duration {
        (self.last_frame + self.interval).max(now)
    }

    pub fn deadline(&self, now: Duration, request: FrameRequest) -> Option<Duration> {
        let frame = request.continuous.then_some(self.next_frame(now));
        match (frame, request.deadline) {
            (Some(a), Some(b)) => Some(a.min(b).max(now)),
            (a, b) => a.or(b).map(|deadline| deadline.max(now)),
        }
    }
}

/// Timeline for hover/press colors, Pivot underline position and switch thumb offsets.
#[derive(Clone, Debug)]
pub struct AnimValue<T: Interpolate = f32> {
    value: T,
    from: T,
    target: T,
    started: Duration,
    duration: Duration,
    easing: Easing,
    active: bool,
}

/// Straight RGBA component interpolation, including alpha.
pub type ColorAnim = AnimValue<Color>;

impl<T: Interpolate> AnimValue<T> {
    pub fn new(value: T) -> Self {
        Self {
            value,
            from: value,
            target: value,
            started: Duration::ZERO,
            duration: Duration::ZERO,
            easing: Easing::Linear,
            active: false,
        }
    }

    pub fn value(&self) -> T {
        self.value
    }
    pub fn target(&self) -> T {
        self.target
    }
    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn set_target(&mut self, target: T, duration: Duration, easing: Easing, frame: AnimFrame) {
        self.advance(frame);
        if self.target == target {
            return;
        }
        self.from = self.value;
        self.target = target;
        self.started = frame.elapsed;
        self.duration = duration;
        self.easing = easing;
        self.active = self.value != target;
        self.advance(frame);
    }

    pub fn advance(&mut self, frame: AnimFrame) -> bool {
        let old = self.value;
        if self.active {
            let elapsed = frame.elapsed - self.started;
            if !frame.animations_enabled || elapsed >= self.duration {
                self.value = self.target;
                self.active = false;
            } else {
                self.value = self.from.interpolate(
                    self.target,
                    self.easing
                        .sample(elapsed.as_secs_f32() / self.duration.as_secs_f32()),
                );
            }
        }
        old != self.value
    }

    pub fn frame_request(&self, frame: AnimFrame) -> FrameRequest {
        if self.active && frame.animations_enabled {
            FrameRequest::NEXT_FRAME
        } else {
            FrameRequest::IDLE
        }
    }
}

/// Fade + translation progress for panels, drawers and Toast entrance/exit.
#[derive(Clone, Debug)]
pub struct PresenceAnim {
    progress: AnimValue,
    visible: bool,
}

impl PresenceAnim {
    pub fn new(visible: bool) -> Self {
        Self {
            progress: AnimValue::new(if visible { 1.0 } else { 0.0 }),
            visible,
        }
    }

    pub fn set_visible(&mut self, visible: bool, frame: AnimFrame) {
        self.visible = visible;
        self.progress.set_target(
            if visible { 1.0 } else { 0.0 },
            if visible {
                ENTER_DURATION
            } else {
                EXIT_DURATION
            },
            if visible {
                Easing::EaseOut
            } else {
                Easing::EaseIn
            },
            frame,
        );
    }

    pub fn advance(&mut self, frame: AnimFrame) -> bool {
        self.progress.advance(frame)
    }
    pub fn opacity(&self) -> f32 {
        self.progress.value()
    }
    pub fn offset(&self, distance: f32) -> f32 {
        (1.0 - self.opacity()) * distance
    }
    pub fn is_present(&self) -> bool {
        self.visible || self.progress.is_active()
    }
    pub fn frame_request(&self, frame: AnimFrame) -> FrameRequest {
        self.progress.frame_request(frame)
    }
}

#[derive(Clone, Debug)]
pub struct SpinnerAnim {
    started: Duration,
    running: bool,
}

impl Default for SpinnerAnim {
    fn default() -> Self {
        Self {
            started: Duration::ZERO,
            running: false,
        }
    }
}

impl SpinnerAnim {
    pub fn set_running(&mut self, running: bool, frame: AnimFrame) {
        if running && !self.running {
            self.started = frame.elapsed;
        }
        self.running = running;
    }

    pub fn angle(&self, frame: AnimFrame) -> f32 {
        if !self.running || !frame.animations_enabled {
            return 0.0;
        }
        ((frame.elapsed - self.started).as_secs_f64() / 0.8).fract() as f32 * std::f32::consts::TAU
    }

    pub fn frame_request(&self, frame: AnimFrame) -> FrameRequest {
        if self.running && frame.animations_enabled {
            FrameRequest::NEXT_FRAME
        } else {
            FrameRequest::IDLE
        }
    }
}

#[derive(Clone, Debug)]
pub struct CaretBlink {
    started: Duration,
    focused: bool,
    half_period: Duration,
}

impl Default for CaretBlink {
    fn default() -> Self {
        Self::new(Duration::from_millis(500))
    }
}

impl CaretBlink {
    /// half_period must be nonzero.
    pub fn new(half_period: Duration) -> Self {
        Self {
            started: Duration::ZERO,
            focused: false,
            half_period,
        }
    }

    pub fn reset(&mut self, focused: bool, frame: AnimFrame) {
        self.started = frame.elapsed;
        self.focused = focused;
    }

    pub fn visible(&self, frame: AnimFrame) -> bool {
        self.focused
            && (!frame.animations_enabled
                || frame.elapsed - self.started >= Duration::from_secs(10)
                || ((frame.elapsed - self.started).as_nanos() / self.half_period.as_nanos())
                    .is_multiple_of(2))
    }

    pub fn frame_request(&self, frame: AnimFrame) -> FrameRequest {
        if !self.focused
            || !frame.animations_enabled
            || frame.elapsed - self.started >= Duration::from_secs(10)
        {
            return FrameRequest::IDLE;
        }
        let elapsed = frame.elapsed - self.started;
        let remainder =
            Duration::from_nanos((elapsed.as_nanos() % self.half_period.as_nanos()) as u64);
        FrameRequest::at(frame.elapsed + self.half_period - remainder)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(ms: u64, enabled: bool) -> AnimFrame {
        AnimFrame {
            elapsed: Duration::from_millis(ms),
            delta: Duration::ZERO,
            animations_enabled: enabled,
        }
    }

    #[test]
    fn fluent_curves_invert_time_and_preserve_endpoints() {
        for easing in [
            Easing::Linear,
            Easing::EaseOut,
            Easing::EaseIn,
            Easing::EaseInOut,
            Easing::FastOutSlowIn,
            Easing::CubicBezier(0.2, 0.0, 0.0, 1.0),
        ] {
            assert_eq!(easing.sample(0.0), 0.0);
            assert_eq!(easing.sample(1.0), 1.0);
            let mut previous = 0.0;
            for step in 1..=100 {
                let value = easing.sample(step as f32 / 100.0);
                assert!(value >= previous);
                previous = value;
            }
        }
        assert!((Easing::EaseInOut.sample(0.5) - 0.5).abs() < 0.00001);
        assert!(Easing::EaseOut.sample(0.5) > 0.8);
        assert!(Easing::EaseIn.sample(0.5) < 0.2);
    }

    #[test]
    fn retargeting_is_continuous_and_disabled_motion_settles_immediately() {
        let mut value = AnimValue::new(0.0);
        value.set_target(
            10.0,
            Duration::from_millis(100),
            Easing::Linear,
            frame(0, true),
        );
        assert!(value.advance(frame(50, true)));
        assert_eq!(value.value(), 5.0);
        value.set_target(
            20.0,
            Duration::from_millis(100),
            Easing::Linear,
            frame(50, true),
        );
        assert_eq!(value.value(), 5.0);
        value.advance(frame(100, true));
        assert_eq!(value.value(), 12.5);
        value.advance(frame(100, false));
        assert_eq!(value.value(), 20.0);
        assert!(!value.is_active());
        assert_eq!(value.frame_request(frame(100, false)), FrameRequest::IDLE);
        value.set_target(
            8.0,
            Duration::from_millis(200),
            Easing::EaseOut,
            frame(100, false),
        );
        assert_eq!(value.value(), 8.0);
        value.set_target(9.0, Duration::ZERO, Easing::EaseOut, frame(100, true));
        assert_eq!(value.value(), 9.0);
    }

    #[test]
    fn color_interpolation_includes_alpha() {
        let mut color = ColorAnim::new(Color::from_hex(0).with_alpha(0.0));
        color.set_target(
            Color::from_hex(0xffffff),
            Duration::from_millis(100),
            Easing::Linear,
            frame(0, true),
        );
        color.advance(frame(50, true));
        assert_eq!(
            color.value(),
            Color {
                r: 0.5,
                g: 0.5,
                b: 0.5,
                a: 0.5
            }
        );
    }

    #[test]
    fn popup_drawer_and_toast_presence_survives_exit_then_unmounts() {
        let mut presence = PresenceAnim::new(false);
        presence.set_visible(true, frame(0, true));
        assert!(presence.is_present());
        assert_eq!(presence.offset(24.0), 24.0);
        presence.advance(frame(250, true));
        assert_eq!(presence.opacity(), 1.0);
        presence.set_visible(false, frame(250, true));
        assert!(presence.is_present());
        presence.advance(frame(400, true));
        assert!(!presence.is_present());
        assert_eq!(presence.frame_request(frame(400, true)), FrameRequest::IDLE);
        presence.set_visible(true, frame(400, false));
        assert_eq!(presence.offset(300.0), 0.0);
        presence.set_visible(false, frame(400, false));
        assert!(!presence.is_present());
    }

    #[test]
    fn spinner_and_caret_only_schedule_when_needed() {
        let mut spinner = SpinnerAnim::default();
        spinner.set_running(true, frame(0, true));
        assert!((spinner.angle(frame(400, true)) - std::f32::consts::PI).abs() < 0.0001);
        assert_eq!(spinner.frame_request(frame(400, false)), FrameRequest::IDLE);
        let mut caret = CaretBlink::default();
        caret.reset(true, frame(0, true));
        assert!(caret.visible(frame(499, true)));
        assert!(!caret.visible(frame(500, true)));
        assert!(caret.visible(frame(500, false)));
        assert_eq!(caret.frame_request(frame(500, false)), FrameRequest::IDLE);
        assert_eq!(
            caret.frame_request(frame(550, true)),
            FrameRequest::at(Duration::from_millis(1000))
        );
    }

    #[test]
    fn scheduler_stops_at_rest_and_combines_deadlines_without_drift() {
        let mut scheduler = FrameScheduler::default();
        assert_eq!(scheduler.deadline(Duration::ZERO, FrameRequest::IDLE), None);
        scheduler.begin_frame(Duration::from_secs(1));
        assert_eq!(
            scheduler.deadline(Duration::from_secs(1), FrameRequest::NEXT_FRAME),
            Some(Duration::from_secs(1) + FRAME_INTERVAL)
        );
        let early = Duration::from_millis(1005);
        assert_eq!(
            scheduler.deadline(
                Duration::from_secs(1),
                FrameRequest::NEXT_FRAME.merge(FrameRequest::at(early))
            ),
            Some(early)
        );
        assert_eq!(
            scheduler.deadline(Duration::from_secs(2), FrameRequest::NEXT_FRAME),
            Some(Duration::from_secs(2))
        );
        assert_eq!(
            scheduler.deadline(Duration::from_secs(2), FrameRequest::IDLE),
            None
        );
    }

    #[test]
    fn input_wakes_do_not_postpone_frames_or_accumulate_timer_lateness() {
        let mut scheduler = FrameScheduler::default();
        let start = Duration::from_secs(1);
        scheduler.begin_frame(start);
        for ms in 1..16 {
            let now = start + Duration::from_millis(ms);
            assert!(!scheduler.is_due(now));
            assert_eq!(
                scheduler.deadline(now, FrameRequest::NEXT_FRAME),
                Some(start + FRAME_INTERVAL)
            );
        }
        for n in 1..100 {
            let late = start + FRAME_INTERVAL * n + Duration::from_micros(300);
            assert!(scheduler.is_due(late));
            scheduler.begin_frame(late);
            assert_eq!(
                scheduler.deadline(late, FrameRequest::NEXT_FRAME),
                Some(start + FRAME_INTERVAL * (n + 1))
            );
        }
        let resumed = Duration::from_secs(30);
        scheduler.begin_frame(resumed);
        assert_eq!(
            scheduler.deadline(resumed, FrameRequest::NEXT_FRAME),
            Some(resumed + FRAME_INTERVAL)
        );
        assert_eq!(scheduler.deadline(resumed, FrameRequest::IDLE), None);
    }

    #[test]
    fn clock_is_monotonic() {
        let mut clock = AnimClock::new();
        let a = clock.tick(true);
        let b = clock.tick(false);
        assert!(b.elapsed >= a.elapsed);
        assert_eq!(b.delta, b.elapsed - a.elapsed);
        assert!(!b.animations_enabled);
    }
}
