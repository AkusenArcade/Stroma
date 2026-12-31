//! wp-presentation: a client told when its picture reached the monitor,
//! at the vertical blank's own time and sequence, and the monitor's
//! refresh. Xwayland times X11's Present with it, Mesa's Vulkan answers
//! present-wait with it (DXVK and vkd3d pace their frames on that), video
//! players keep their clock to it. Without it they guess from frame
//! callbacks.
//!
//! A head's frame takes the feedback of every surface it drew; the
//! feedback is told when that frame is on screen: at its flip's vertical
//! blank on a terminal, at once nested and headless. A picture superseded
//! before it was drawn is told discarded (Smithay, at the next commit).

use std::time::Duration;

use smithay::{
    desktop::utils::{OutputPresentationFeedback, take_presentation_feedback_surface_tree},
    reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Clock, Monotonic, Time},
    wayland::{fifo::FifoBarrierCachedState, presentation::Refresh},
};

use crate::App;

impl App {
    /// The feedback of the surfaces a head just drew, kept until its frame
    /// is on screen. A frame not yet told (none should be) is discarded.
    pub fn take_feedback(&mut self, head: usize, roots: &[WlSurface]) {
        self.frames_drawn(head, roots);
        let output = self.heads[head].output.clone();
        let mut feedback = OutputPresentationFeedback::new(&output);
        // A frame that tore was in no vertical blank.
        let kind = if self.heads[head].torn { Kind::empty() } else { Kind::Vsync };
        for root in roots {
            take_presentation_feedback_surface_tree(root, &mut feedback, |_, _| Some(output.clone()), |_, _| kind);
        }
        if let Some(mut old) = self.heads[head].feedback.replace(feedback) {
            old.discarded();
        }
        self.heads[head].shown = roots.to_vec();
    }

    /// A head's frame on screen: at `time` (monotonic) and the monitor's
    /// vertical blank `seq`, `refresh` long (None: variable, at most as
    /// fast as `fastest`). `hardware`: the time and completion are the
    /// display's own.
    pub fn head_presented(&mut self, name: &str, time: Option<Duration>, seq: u64, refresh: Duration, variable: bool, hardware: bool) {
        if let Some(i) = self.heads.iter().position(|h| h.name == name) {
            self.frames_presented(i, time);
        }
        let render = self.heads.iter().find(|h| h.name == name).and_then(|h| self.renderer.stats().surfaces.get(&h.target).map(|s| s.render_ms)).unwrap_or(0.0);
        let Some(head) = self.heads.iter_mut().find(|h| h.name == name) else { return };
        if let Some(t) = time {
            head.pace.shown(name, t, refresh, render);
        }
        let shown = std::mem::take(&mut head.shown);
        let Some(mut feedback) = head.feedback.take() else { return };
        let time: Time<Monotonic> = time.map_or_else(|| Clock::<Monotonic>::new().now(), Time::from);
        let refresh = if variable { Refresh::variable(refresh) } else { Refresh::fixed(refresh) };
        let flags = if hardware { Kind::HwClock | Kind::HwCompletion } else { Kind::empty() };
        let flags = if head.torn { flags } else { flags | Kind::Vsync };
        feedback.presented(time, refresh, seq, flags);
        self.fifo_presented(&shown);
    }

    /// The FIFO barriers of surfaces whose picture is on screen let go:
    /// a commit that waits on one goes on (Mesa's FIFO present mode).
    fn fifo_presented(&mut self, shown: &[WlSurface]) {
        use smithay::reexports::wayland_server::Resource;
        let mut clients = Vec::new();
        for surface in shown {
            let barrier = smithay::wayland::compositor::with_states(surface, |s| s.cached_state.get::<FifoBarrierCachedState>().current().barrier.take());
            if let Some(barrier) = barrier {
                barrier.signal();
                if let Some(c) = surface.client()
                    && !clients.contains(&c)
                {
                    clients.push(c);
                }
            }
        }
        let dh = self.server.handle.clone();
        for c in clients {
            smithay::wayland::compositor::CompositorHandler::client_compositor_state(self, &c).blocker_cleared(self, &dh);
        }
    }
}

/// How a head keeps its pace while Stroma's own motion moves (a room
/// switched, the overview): the vertical blanks its frames missed, told in
/// the journal with what the frames cost, so a stutter seen in a session
/// says where it came from.
#[derive(Default)]
pub struct Pace {
    /// The vertical blank of its last frame on screen.
    last: Option<Duration>,
    /// Its frames are Stroma's motion's: one each refresh is due.
    pub moving: bool,
    /// Its frame before was one too: only then is a long gap a miss, not
    /// the rest before the motion began.
    was_moving: bool,
    missed: u32,
    /// The longest between two of its frames, and the most a frame took to
    /// compose (on the loop) and to render (on the GPU's thread), while
    /// some were missed.
    worst: Duration,
    pub compose: Duration,
    render: f32,
    since: Option<std::time::Instant>,
}

impl Pace {
    fn shown(&mut self, name: &str, at: Duration, refresh: Duration, render_ms: f32) {
        let gap = self.last.map(|l| at.saturating_sub(l));
        self.last = Some(at);
        self.render = self.render.max(render_ms);
        let before = std::mem::replace(&mut self.was_moving, self.moving);
        let in_motion = self.moving && before;
        if let Some(gap) = gap
            && in_motion
            && gap > refresh.mul_f32(1.5)
        {
            self.missed += (gap.as_secs_f32() / refresh.as_secs_f32()).round() as u32 - 1;
            self.worst = self.worst.max(gap);
            self.since.get_or_insert_with(std::time::Instant::now);
        }
        // Told once the motion rests, or each second while it goes on.
        if self.missed > 0 && (!self.moving || self.since.is_some_and(|s| s.elapsed() > Duration::from_secs(1))) {
            log::info!(
                "{name}: {} frames missed in motion (worst gap {:.1} ms at {:.1} ms a refresh; compose up to {:.1} ms, render up to {:.1} ms)",
                self.missed,
                self.worst.as_secs_f64() * 1e3,
                refresh.as_secs_f64() * 1e3,
                self.compose.as_secs_f64() * 1e3,
                self.render
            );
            self.missed = 0;
            self.worst = Duration::ZERO;
            self.since = None;
        }
        if self.missed == 0 {
            self.compose = Duration::ZERO;
            self.render = 0.0;
        }
    }
}
