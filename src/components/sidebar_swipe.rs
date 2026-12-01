//! Shared trackpad swipe recognition; hosts own sidebar visibility and motion.
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    Axis, Div, HitboxBehavior, InputEvent, Modifiers, ParentElement, Pixels, Point, ScrollDelta,
    ScrollWheelEvent, Styled, TouchPhase, canvas, div, px,
};

const AXIS_LOCK_PX: f32 = 8.;
const THRESHOLD_PX: f32 = 48.;

#[derive(Default)]
pub(crate) struct SidebarSwipe {
    filter: Rc<RefCell<AxisFilter>>,
    forwarding: Rc<Cell<bool>>,
}

#[derive(Default)]
struct AxisFilter {
    pending: Point<Pixels>,
    axis: Option<Axis>,
    tracking: bool,
    travel: Option<f32>,
    momentum: Option<Instant>,
}

// GPUI reports macOS momentum as unphased Moved samples. Expire the lock
// across an idle gap so a later precision wheel can scroll independently.
const MOMENTUM_GAP: Duration = Duration::from_millis(150);

#[derive(Debug, PartialEq)]
enum Filtered {
    Pass,
    Hold,
    Project(Point<Pixels>, TouchPhase),
}

impl AxisFilter {
    fn filter(&mut self, event: &ScrollWheelEvent, now: Instant) -> Filtered {
        let ScrollDelta::Pixels(delta) = event.delta else {
            *self = Self::default();
            return Filtered::Pass;
        };
        if event.modifiers != Modifiers::default()
            || !f32::from(delta.x).is_finite()
            || !f32::from(delta.y).is_finite()
            || event.touch_phase == TouchPhase::Cancelled
        {
            *self = Self::default();
            return Filtered::Pass;
        }
        if event.touch_phase == TouchPhase::Started {
            *self = Self {
                tracking: true,
                ..Self::default()
            };
        }
        if !self.tracking {
            if event.touch_phase != TouchPhase::Moved
                || !self.momentum.is_some_and(|last| now - last <= MOMENTUM_GAP)
            {
                *self = Self::default();
                return Filtered::Pass;
            }
            self.momentum = Some(now);
        }

        let mut phase = event.touch_phase;
        let mut projected = delta;
        if self.axis.is_none() {
            self.pending += delta;
            if self.pending.x.abs().max(self.pending.y.abs()) < px(AXIS_LOCK_PX)
                && phase != TouchPhase::Ended
            {
                return Filtered::Hold;
            }
            projected = self.pending;
            self.axis = Some(if projected.x.abs() > projected.y.abs() * 1.2 {
                Axis::Horizontal
            } else {
                Axis::Vertical
            });
            if phase != TouchPhase::Ended {
                phase = TouchPhase::Started;
            }
        }
        if self.axis == Some(Axis::Horizontal) {
            projected.y = px(0.);
        }
        if phase == TouchPhase::Ended {
            self.tracking = false;
            self.momentum = (self.axis == Some(Axis::Horizontal)).then_some(now);
        }
        if projected == delta && phase == event.touch_phase {
            Filtered::Pass
        } else {
            Filtered::Project(projected, phase)
        }
    }
}

#[derive(Default, Debug, PartialEq)]
pub(crate) struct SwipeOutcome {
    pub consumed: bool,
    pub visibility: Option<bool>,
}

impl SidebarSwipe {
    pub(crate) fn reset(&self) {
        *self.filter.borrow_mut() = AxisFilter::default();
    }

    /// Normalize the contact before nested scroll handlers run. Dispatch
    /// projected samples after GPUI finishes walking the current listeners,
    /// so hit testing and nested horizontal scroll priority stay native.
    pub(crate) fn surface(&self) -> Div {
        let filter = self.filter.clone();
        let forwarding = self.forwarding.clone();
        div().relative().size_full().child(
            canvas(
                |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                move |_, hitbox, window, _| {
                    window.on_mouse_event(move |event: &ScrollWheelEvent, phase, window, cx| {
                        if !phase.capture()
                            || forwarding.get()
                            || !hitbox.should_handle_scroll(window)
                        {
                            return;
                        }
                        match filter
                            .borrow_mut()
                            .filter(event, cx.background_executor().now())
                        {
                            Filtered::Pass => return,
                            Filtered::Hold => {}
                            Filtered::Project(delta, phase) => {
                                let event = ScrollWheelEvent {
                                    delta: ScrollDelta::Pixels(delta),
                                    touch_phase: phase,
                                    ..event.clone()
                                };
                                let forwarding = forwarding.clone();
                                window.defer(cx, move |window, cx| {
                                    forwarding.set(true);
                                    window.dispatch_event(event.to_platform_input(), cx);
                                    forwarding.set(false);
                                });
                            }
                        }
                        cx.stop_propagation();
                    });
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
    }

    // Only a normalized horizontal start that bubbles past the content can
    // own a sidebar swipe. Nested horizontal scrollers consume their start.
    pub(crate) fn update(&self, event: &ScrollWheelEvent, visible: bool) -> SwipeOutcome {
        let mut contact = self.filter.borrow_mut();
        let ScrollDelta::Pixels(delta) = event.delta else {
            contact.travel = None;
            return SwipeOutcome::default();
        };
        let x = f32::from(delta.x);
        if event.modifiers != Modifiers::default()
            || !x.is_finite()
            || delta.y != px(0.)
            || event.touch_phase == TouchPhase::Cancelled
        {
            contact.travel = None;
            return SwipeOutcome::default();
        }
        if event.touch_phase == TouchPhase::Started {
            contact.travel = Some(0.);
        }
        let Some(travel) = contact.travel.as_mut() else {
            return SwipeOutcome::default();
        };
        *travel += x;
        let target = (*travel >= THRESHOLD_PX)
            .then_some(true)
            .or_else(|| (*travel <= -THRESHOLD_PX).then_some(false))
            .filter(|target| *target != visible);
        if target.is_some() || event.touch_phase == TouchPhase::Ended {
            contact.travel = None;
        }
        SwipeOutcome {
            consumed: true,
            visibility: target,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px};

    fn event(x: f32, y: f32, phase: TouchPhase) -> ScrollWheelEvent {
        ScrollWheelEvent {
            delta: ScrollDelta::Pixels(point(px(x), px(y))),
            touch_phase: phase,
            ..Default::default()
        }
    }

    #[test]
    fn slow_vertical_contacts_deliver_the_full_distance() {
        let now = Instant::now();
        for (y, phase, forwarded) in [
            (-8., TouchPhase::Moved, TouchPhase::Started),
            (-1., TouchPhase::Ended, TouchPhase::Ended),
        ] {
            let mut filter = AxisFilter::default();
            assert_eq!(
                filter.filter(&event(0., -2., TouchPhase::Started), now),
                Filtered::Hold
            );
            assert_eq!(
                filter.filter(&event(0., y, phase), now),
                Filtered::Project(point(px(0.), px(y - 2.)), forwarded)
            );
        }
    }

    #[test]
    fn horizontal_momentum_expires_before_an_independent_precision_wheel() {
        let now = Instant::now();
        let mut filter = AxisFilter::default();
        filter.filter(&event(12., 0., TouchPhase::Started), now);
        filter.filter(&event(0., 0., TouchPhase::Ended), now);
        let moved = event(1., 4., TouchPhase::Moved);
        assert_eq!(
            filter.filter(&moved, now),
            Filtered::Project(point(px(1.), px(0.)), TouchPhase::Moved)
        );
        assert_eq!(
            filter.filter(&moved, now + Duration::from_secs(1)),
            Filtered::Pass
        );
    }

    #[test]
    fn horizontal_contacts_change_visibility_once_and_ignore_momentum() {
        let swipe = SidebarSwipe::default();
        for (visible, sign) in [(false, 1.), (true, -1.)] {
            let started = swipe.update(&event(sign * 10., 0., TouchPhase::Started), visible);
            assert!(started.consumed);
            assert_eq!(started.visibility, None);
            assert_eq!(
                swipe
                    .update(&event(sign * 40., 0., TouchPhase::Moved), visible)
                    .visibility,
                Some(!visible)
            );
            for phase in [TouchPhase::Moved, TouchPhase::Ended, TouchPhase::Moved] {
                assert_eq!(
                    swipe
                        .update(&event(-sign * 200., 0., phase), !visible)
                        .visibility,
                    None
                );
            }
        }
    }

    #[test]
    fn vertical_contacts_stay_vertical_and_short_or_cancelled_swipes_do_nothing() {
        let swipe = SidebarSwipe::default();
        for event in [
            event(2., 10., TouchPhase::Started),
            event(200., 0., TouchPhase::Moved),
            event(0., 0., TouchPhase::Ended),
            event(7., 0., TouchPhase::Started),
            event(0., 0., TouchPhase::Ended),
            event(10., 0., TouchPhase::Started),
            event(100., 0., TouchPhase::Cancelled),
            event(100., 0., TouchPhase::Moved),
        ] {
            assert_eq!(swipe.update(&event, false).visibility, None);
        }
    }

    #[test]
    fn mouse_wheels_modifiers_and_invalid_deltas_do_not_claim_a_swipe() {
        let swipe = SidebarSwipe::default();
        for mut event in [
            ScrollWheelEvent {
                delta: ScrollDelta::Lines(point(100., 0.)),
                touch_phase: TouchPhase::Started,
                ..Default::default()
            },
            ScrollWheelEvent {
                modifiers: Modifiers {
                    shift: true,
                    ..Default::default()
                },
                ..event(100., 0., TouchPhase::Started)
            },
            event(f32::NAN, 0., TouchPhase::Started),
            event(0., f32::INFINITY, TouchPhase::Started),
        ] {
            assert_eq!(swipe.update(&event, false), SwipeOutcome::default());
            event.touch_phase = TouchPhase::Moved;
            assert_eq!(swipe.update(&event, false), SwipeOutcome::default());
        }
    }
}
