//! Independent edge and list reveals share one transition and can reverse mid-flight.
use crate::motion::{Easing, MotionSpec, Tween};
use std::time::{Duration, Instant};

pub(super) struct Transition {
    field: Tween,
    panel: Tween,
    pub(super) closing: bool,
}

impl Transition {
    pub(super) fn new(now: Instant, from: (f32, f32), closing: bool) -> Self {
        let target = if closing { 0. } else { 1. };
        let track = |start: f32, duration_ms, delay_ms| {
            let duration = Duration::from_millis(duration_ms).mul_f32((target - start).abs());
            Tween::new(
                now + Duration::from_millis(delay_ms),
                start,
                target,
                MotionSpec::new(duration, Easing::EaseOutCubic),
            )
        };
        Self {
            field: track(from.0, if closing { 120 } else { 160 }, 0),
            panel: track(
                from.1,
                if closing { 120 } else { 140 },
                if !closing && from == (0., 0.) { 30 } else { 0 },
            ),
            closing,
        }
    }

    pub(super) fn sample(&self, now: Instant) -> ((f32, f32), bool) {
        let field = self.field.sample(now);
        let panel = self.panel.sample(now);
        ((field.value, panel.value), field.active || panel.active)
    }
}
