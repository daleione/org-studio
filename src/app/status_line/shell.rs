use super::FLOATING_STATUS_HEIGHT;
use crate::app::{PaneSide, WorkspaceWindow};
use crate::motion::{Easing, MotionSpec, Tween};
use crate::typography::ui_size;
use gpui::{Context, Window};
use std::time::{Duration, Instant};
#[cfg(test)]
#[path = "shell_tests.rs"]
mod tests;
pub(crate) const SHELL_MOTION: MotionSpec =
    MotionSpec::new(Duration::from_millis(360), Easing::EaseOutCubic);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShellKind {
    Command,
    Prefix,
    Buffers,
    Search,
}

#[derive(Clone, Copy)]
pub(crate) enum ResizePolicy {
    Animated,
    Immediate,
}

#[derive(Clone, Copy)]
pub(crate) struct ShellRequest {
    pub kind: ShellKind,
    pub pane: PaneSide,
    pub target: ShellShape,
    pub available: f32,
    pub returning: bool,
    pub resize: ResizePolicy,
}

/// The statusline owns the animation; features only describe the content they need.
#[derive(Default)]
pub(super) struct ShellHost {
    pub(super) motion: ShellMotion,
    owner: Option<ShellKind>,
    pane: Option<PaneSide>,
}

impl ShellHost {
    pub fn owns(&self, kind: ShellKind, pane: PaneSide) -> bool {
        self.owner == Some(kind) && self.pane == Some(pane)
    }

    pub fn update(&mut self, requests: &[ShellRequest], now: Instant) -> bool {
        // Active content replaces a closing presentation. Only the previous owner may
        // continue drawing its outgoing snapshot while the shell returns to the statusline.
        let request = requests
            .iter()
            .find(|r| !r.returning)
            .or_else(|| requests.iter().find(|r| self.owns(r.kind, r.pane)));
        let Some(request) = request else {
            *self = Self::default();
            return false;
        };
        let immediate_resize = matches!(request.resize, ResizePolicy::Immediate)
            && !request.returning
            && self.owns(request.kind, request.pane)
            && self.motion.target.is_some_and(|target| {
                target != request.target && target.content_opacity == request.target.content_opacity
            });
        if self.pane.is_some_and(|pane| pane != request.pane) {
            self.motion = ShellMotion::default();
        }
        self.pane = Some(request.pane);
        self.owner = Some(request.kind);
        self.motion
            .update(request.target, request.available, now, !immediate_resize);
        let active = self.motion.sample(request.available, now).1;
        if request.returning && !active {
            self.owner = None;
        }
        active
    }
}

#[cfg(test)]
pub(crate) fn finish_shell_animation(view: &mut gpui::VisualTestContext) {
    view.run_until_parked();
    view.executor().advance_clock(SHELL_MOTION.duration());
    view.update(|window, cx| window.simulate_next_frame(cx));
    view.run_until_parked();
}

impl WorkspaceWindow {
    pub(crate) fn status_shell_tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let requests = [
            self.command_shell_request(window, cx),
            self.prefix_shell_request(window, cx),
            self.buffer_shell_request(window, cx),
            self.search_shell_request(window, cx),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
        if self
            .status
            .shell
            .update(&requests, cx.background_executor().now())
        {
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }
        self.finish_prefix_return(self.status.shell.owner == Some(ShellKind::Prefix));
        self.finish_search_return(self.status.shell.owner == Some(ShellKind::Search));
        self.finish_command_return(self.status.shell.owner == Some(ShellKind::Command));
        if self.status.shell.owner != Some(ShellKind::Buffers) {
            self.buffers.finish_return();
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ShellShape {
    pub width: f32,
    pub height: f32,
    pub expansion_height: f32,
    pub content_opacity: f32,
}
impl ShellShape {
    pub fn status(width: f32) -> Self {
        Self {
            width,
            height: ui_size(FLOATING_STATUS_HEIGHT),
            expansion_height: 0.,
            content_opacity: 0.,
        }
    }
    fn interpolate(self, to: Self, p: f32) -> Self {
        Self {
            width: self.width + (to.width - self.width) * p,
            height: self.height + (to.height - self.height) * p,
            expansion_height: self.expansion_height
                + (to.expansion_height - self.expansion_height) * p,
            content_opacity: self.content_opacity + (to.content_opacity - self.content_opacity) * p,
        }
    }
}
#[derive(Default)]
pub(crate) struct ShellMotion {
    target: Option<ShellShape>,
    from: Option<ShellShape>,
    progress: Option<Tween>,
}
impl ShellMotion {
    pub fn update(&mut self, target: ShellShape, available: f32, now: Instant, animate: bool) {
        if self.target == Some(target) && animate {
            return;
        }
        let from = self.sample(available, now).0;
        self.target = Some(target);
        self.from = Some(from);
        self.progress = (animate && from != target).then(|| Tween::new(now, 0., 1., SHELL_MOTION));
    }
    pub fn sample(&self, available: f32, now: Instant) -> (ShellShape, bool) {
        let target = self.target.unwrap_or_else(|| ShellShape::status(available));
        let (mut shape, active) = self.progress.map_or((target, false), |motion| {
            let sample = motion.sample(now);
            (
                self.from
                    .unwrap_or(target)
                    .interpolate(target, sample.value),
                sample.active,
            )
        });
        shape.width = shape.width.clamp(1., available.max(1.));
        (shape, active)
    }
}
