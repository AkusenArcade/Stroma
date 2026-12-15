//! The fingers' gestures, a touchpad's and a touch screen's alike (plan,
//! phase 6): three along the rooms' axis scroll the columns, across it the
//! rooms, as two scrolling do in the overview; four up draw the overview
//! back, down leave it; pinched, three
//! (or two with Mod, on a touchpad) zoom the screen, and any in the
//! overview draw it nearer or further. What moves follows the fingers, and
//! a flick completes it.
//!
//! The travel of a step is fixed (Akusen, round 4): a full-width column
//! changes with the same swipe as a narrow one.
//!
//! What follows does so on a stiff spring (`FOLLOW`): a frame or two
//! behind the fingers, whose events come slower than the frames do; let
//! go, it goes on at the speed it had, on the moving spring.

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use genoma_core::timing::{Curve, Spring, Timing};
use smithay::{
    backend::input::{ButtonState, InputTime},
    input::pointer::{ButtonEvent, GestureHoldBeginEvent, GestureHoldEndEvent, GesturePinchBeginEvent, GesturePinchEndEvent, GesturePinchUpdateEvent, GestureSwipeBeginEvent, GestureSwipeEndEvent, GestureSwipeUpdateEvent},
    utils::SERIAL_COUNTER,
};
use stroma_ipc::Action;
use stroma_space::{Axis, MonitorId, Slide, WindowId, give};

use crate::{App, app::Trigger};

/// The travel of a step: a touchpad's, in libinput's units (about 2.5 cm
/// of fingers; niri's between workspaces), and a touch screen's, logical
/// units.
const STEP: f64 = 300.0;
const STEP_TOUCH: f64 = 260.0;
/// How far the fingers move before which way they go is known.
const SURE: f64 = 16.0;
const SURE_TOUCH: f64 = 24.0;
/// Steps a second from which the fingers let go are a flick.
const FLICK: f64 = 1.5;
/// The movement a flick is measured over: the last moments.
const LATELY: Duration = Duration::from_millis(100);
/// How far in the overview is pinched nearer before letting go leaves it.
const LEAVES: f64 = 1.25;

/// What follows the fingers: critically damped, settled in a frame or two.
pub(crate) const FOLLOW: Timing = Timing { duration: 0.0, curve: Curve { x1: 0.0, y1: 0.0, x2: 1.0, y2: 1.0 }, delay: 0.0, spring: Some(Spring { stiffness: 6400.0, damping: 160.0, mass: 1.0 }) };

/// A gesture under way.
pub struct Gesture {
    monitor: MonitorId,
    pub(crate) touch: bool,
    /// Two fingers scrolling: told as a scroll, not as a swipe.
    scroll: bool,
    pub(crate) fingers: u32,
    /// How far the fingers have moved since the start.
    sum: (f64, f64),
    doing: Doing,
    trail: Trail,
}

enum Doing {
    /// Which way they go is not known yet.
    Waiting,
    Columns(Slide),
    Rooms,
    /// Open already when the fingers came.
    Overview { open: bool },
    /// Coming in under a finger (crate::touch).
    Scratchpad,
    /// The screen's zoom, from so many times.
    Zoom { from: f64 },
    /// The overview's distance, from so far; and how far in it was pinched.
    Far { from: f64, scale: f64 },
    /// Nothing, until they lift.
    Nothing,
}

/// Where a gesture has been lately, for its speed when let go.
#[derive(Default)]
struct Trail(VecDeque<(Instant, f64)>);

impl Trail {
    fn push(&mut self, now: Instant, p: f64) {
        self.0.push_back((now, p));
        while self.0.front().is_some_and(|(t, _)| now.duration_since(*t) > LATELY) {
            self.0.pop_front();
        }
    }

    /// Steps a second, at `now`: none when the fingers had stopped.
    fn speed(&self, now: Instant) -> f64 {
        let (Some((t0, p0)), Some((t1, p1))) = (self.0.front(), self.0.back()) else { return 0.0 };
        let dt = t1.duration_since(*t0).as_secs_f64();
        if now.duration_since(*t1) > LATELY || dt < 1e-3 { 0.0 } else { (p1 - p0) / dt }
    }
}

/// The step a gesture comes to rest at, let go at `p` at so many steps a
/// second: the nearest, or the next the way a flick goes.
fn landing(p: f64, speed: f64, lo: i32, hi: i32) -> i32 {
    let to = if speed > FLICK {
        p.floor() + 1.0
    } else if speed < -FLICK {
        p.ceil() - 1.0
    } else {
        p.round()
    };
    (to as i32).clamp(lo, hi)
}

impl Gesture {
    /// Whether it draws the overview.
    pub(crate) fn is_overview(&self) -> bool {
        matches!(self.doing, Doing::Overview { .. })
    }

    /// Whether it pinches the overview.
    pub(crate) fn is_pinching_overview(&self) -> bool {
        matches!(self.doing, Doing::Far { .. })
    }
}

impl App {
    /// How what the fingers move is moving: none while nothing is.
    pub(crate) fn following(&self) -> Option<Timing> {
        self.gesture.as_ref().filter(|g| matches!(g.doing, Doing::Columns(_) | Doing::Rooms | Doing::Scratchpad)).map(|_| FOLLOW)
    }

    fn gesture_head(&self) -> Option<usize> {
        let m = self.gesture.as_ref()?.monitor;
        self.heads.iter().position(|h| h.monitor == m)
    }

    /// Fingers come together for a gesture, on a head.
    pub(crate) fn gesture_begin(&mut self, head: usize, fingers: u32, touch: bool) {
        self.gesture_end(true);
        self.gesture = Some(Gesture { monitor: self.heads[head].monitor, touch, scroll: false, fingers, sum: (0.0, 0.0), doing: Doing::Waiting, trail: Trail::default() });
    }

    /// The scratchpad's, coming in under a finger from its edge.
    pub(crate) fn gesture_scratchpad(&mut self, head: usize) {
        self.gesture_begin(head, 1, true);
        self.show_scratchpad(head);
        self.space.set_pad_in(0.0);
        if let Some(g) = &mut self.gesture {
            g.doing = Doing::Scratchpad;
        }
        self.arrange();
    }

    /// The overview's, drawn in from an edge of a touch screen.
    pub(crate) fn gesture_overview(&mut self, head: usize) {
        self.gesture_begin(head, 1, true);
        if let Some(g) = &mut self.gesture {
            g.doing = Doing::Overview { open: false };
        }
    }

    /// Whether which way the fingers go is not known yet.
    pub(crate) fn gesture_waits(&self) -> bool {
        self.gesture.as_ref().is_some_and(|g| matches!(g.doing, Doing::Waiting))
    }

    /// The fingers moved by so much.
    pub(crate) fn gesture_moved(&mut self, dx: f64, dy: f64) {
        let Some(head) = self.gesture_head() else { return };
        let Some(g) = &mut self.gesture else { return };
        g.sum = (g.sum.0 + dx, g.sum.1 + dy);
        let sure = if g.touch { SURE_TOUCH } else { SURE };
        if matches!(g.doing, Doing::Waiting) && g.sum.0.hypot(g.sum.1) >= sure {
            let sideways = g.sum.0.abs() > g.sum.1.abs();
            let (fingers, monitor, scroll) = (g.fingers, g.monitor, g.scroll);
            let along = match self.space.monitor(monitor).map(|m| m.axis) {
                Some(Axis::Vertical) => !sideways,
                _ => sideways,
            };
            let doing = match fingers {
                3 if along => self.space.slide_begin(monitor).map_or(Doing::Nothing, Doing::Columns),
                3 => Doing::Rooms,
                2 if scroll && !along => Doing::Rooms,
                4 if !sideways => Doing::Overview { open: self.overview.open },
                _ => Doing::Nothing,
            };
            if let Some(g) = &mut self.gesture {
                g.doing = doing;
            }
        }
        self.gesture_follow(head);
    }

    /// What the gesture moves, where the fingers have it.
    fn gesture_follow(&mut self, head: usize) {
        let Some(g) = &mut self.gesture else { return };
        let step = if g.touch { STEP_TOUCH } else { STEP };
        let vertical = matches!(self.space.monitor(g.monitor).map(|m| m.axis), Some(Axis::Vertical));
        let (along, across) = if vertical { (g.sum.1, g.sum.0) } else { (g.sum.0, g.sum.1) };
        let now = Instant::now();
        match &mut g.doing {
            Doing::Columns(slide) => {
                let p = -along / step;
                g.trail.push(now, p);
                if self.space.slide_to(slide, p) {
                    self.layer_keys = None;
                    self.focus_keyboard();
                }
                self.arrange();
            }
            Doing::Rooms => {
                let p = -across / step;
                g.trail.push(now, p);
                // Under the scratchpad shown, which stays still, they step
                // when let go: meanwhile they only give a little.
                let under = self.space.pad_shown() == Some(self.heads[head].monitor);
                let (lo, hi) = if under { (0, 0) } else { self.rooms_reach(head) };
                self.heads[head].drift = give(p, f64::from(lo), f64::from(hi));
                self.arrange();
            }
            Doing::Overview { open } => {
                let p = -g.sum.1 / step + if *open { 1.0 } else { 0.0 };
                g.trail.push(now, p);
                if !self.overview.open && p > 0.0 {
                    self.open_overview();
                }
                self.overview.held = Some(give(p, 0.0, 1.0).max(0.0));
                self.backend.redraw();
            }
            Doing::Waiting | Doing::Scratchpad | Doing::Zoom { .. } | Doing::Far { .. } | Doing::Nothing => {}
        }
    }

    /// A finger in from an edge has drawn the overview so far.
    pub(crate) fn gesture_overview_at(&mut self, inward: f64) {
        let Some(head) = self.gesture_head() else { return };
        if let Some(g) = self.gesture.as_mut().filter(|g| g.is_overview()) {
            g.sum = (0.0, -inward);
        }
        self.gesture_follow(head);
    }

    /// How far back and on a head's rooms go from the one shown.
    fn rooms_reach(&self, head: usize) -> (i32, i32) {
        let m = self.heads[head].monitor;
        let place = self.space.active_room(m).and_then(|r| self.space.room_index(r));
        place.map_or((0, 0), |(i, n)| (-(i as i32), n as i32 - 1 - i as i32))
    }

    /// A finger brings the scratchpad in so far (1 is whole), at a point of
    /// the layout.
    pub(crate) fn gesture_pad_at(&mut self, inward: f64) {
        let Some(head) = self.gesture_head() else { return };
        let Some(g) = self.gesture.as_mut().filter(|g| matches!(g.doing, Doing::Scratchpad)) else { return };
        let p = self.space.pad_in_at(self.heads[head].monitor, inward);
        g.trail.push(Instant::now(), p);
        self.space.set_pad_in(p.clamp(0.0, 1.0));
        self.arrange();
    }

    /// The fingers lifted: what they moved comes to rest, where the last
    /// moments send it. `cancelled`: where it began.
    pub(crate) fn gesture_end(&mut self, cancelled: bool) {
        let head = self.gesture_head();
        let Some(g) = self.gesture.take() else { return };
        let Some(head) = head else {
            self.overview.held = None;
            self.space.set_pad_in(1.0);
            return;
        };
        let now = Instant::now();
        let (p, speed) = (g.trail.0.back().map_or(0.0, |(_, p)| *p), g.trail.speed(now));
        let before = self.space.focused();
        match g.doing {
            Doing::Waiting | Doing::Nothing => {}
            Doing::Columns(slide) => {
                let (lo, hi) = slide.reach();
                let to = if cancelled { 0 } else { landing(p, speed, lo, hi) };
                let focused = self.space.slide_end(&slide, to);
                self.gesture_focus(before, focused, g.touch);
            }
            Doing::Rooms => {
                self.heads[head].drift = 0.0;
                let (lo, hi) = self.rooms_reach(head);
                let to = if cancelled { 0 } else { landing(p, speed, lo, hi) };
                if to != 0 {
                    self.space.switch_room(g.monitor, to as isize);
                }
                let focused = self.space.focused();
                self.gesture_focus(before, focused, g.touch);
            }
            Doing::Overview { open } => {
                self.overview.held = None;
                let to = if cancelled { i32::from(open) } else { landing(p, speed, 0, 1) };
                if to == 0 && self.overview.open {
                    let hovered = self.overview.hovered.filter(|_| open && !g.touch);
                    let follow = hovered.is_some();
                    self.leave_overview(hovered, follow);
                } else if to == 1 && !self.overview.open {
                    self.open_overview();
                }
                self.backend.redraw();
            }
            Doing::Scratchpad => {
                self.space.set_pad_in(1.0);
                let stays = !cancelled && (speed > FLICK || (p > 0.5 && speed > -FLICK));
                if !stays {
                    self.hide_scratchpad();
                    self.focus_keyboard();
                }
                self.arrange();
            }
            Doing::Zoom { from } => {
                self.heads[head].zoom.held = false;
                if cancelled {
                    self.zoom_to(head, from);
                }
            }
            Doing::Far { from, scale } => {
                self.overview.held = None;
                self.backend.redraw();
                if cancelled {
                    self.overview_far(from);
                } else if from <= 1.0 && scale > LEAVES {
                    let hovered = self.overview.hovered.filter(|_| !g.touch);
                    let follow = hovered.is_some();
                    self.leave_overview(hovered, follow);
                }
            }
        }
    }

    /// The focus where a gesture took it: the keyboard there, and from a
    /// touchpad the pointer, as from the keyboard.
    fn gesture_focus(&mut self, before: Option<WindowId>, focused: Option<WindowId>, touch: bool) {
        if focused.is_some() && focused != before {
            self.layer_keys = None;
        }
        self.focus_keyboard();
        self.arrange();
        if !touch && focused.is_some() && focused != before && self.config.config().input.warp && !self.overview.open {
            self.warp_to_focus();
        }
    }

    // Pinches.

    /// The fingers on a head begin to pinch: the overview when it is open,
    /// else the screen.
    pub(crate) fn pinch_begin(&mut self, head: usize, fingers: u32, touch: bool) {
        self.gesture_begin(head, fingers, touch);
        let doing = if self.overview.open {
            Doing::Far { from: self.overview.far(), scale: 1.0 }
        } else {
            let z = &mut self.heads[head].zoom;
            z.held = true;
            Doing::Zoom { from: z.target() }
        };
        if let Some(g) = &mut self.gesture {
            g.doing = doing;
        }
    }

    /// Spread `scale` times as far as they began.
    pub(crate) fn pinch_to(&mut self, scale: f64) {
        let Some(head) = self.gesture_head() else { return };
        let scale = if scale.is_finite() { scale.clamp(0.01, 100.0) } else { 1.0 };
        match self.gesture.as_mut().map(|g| &mut g.doing) {
            Some(Doing::Zoom { from }) => {
                let to = *from * scale;
                self.zoom_to(head, to);
            }
            Some(Doing::Far { from, scale: said }) => {
                *said = scale;
                let from = *from;
                // Nearer than the overview goes, its rooms come to the size
                // they leave it at, under the fingers.
                let z = f64::from(crate::overview::ZOOM);
                let nearer = self.overview.open && from <= 1.0 && scale > 1.0;
                self.overview.held = nearer.then(|| ((1.0 - z * scale) / (1.0 - z)).max(0.0));
                // That nearness is the overview's amount, not its distance.
                // Spread from further back, the fingers stop at its own distance,
                // as they did; nearer is the wheel's (the map).
                self.overview_far(if nearer { from } else { (from / scale).max(from.min(1.0)) });
            }
            _ => {}
        }
    }

    // A touchpad.

    /// Two fingers scrolled by so much, or lifted (nothing either way): in
    /// the overview off the bars they move the rooms as three do, with the
    /// fingers and to the nearest when they lift, unless a bind has the
    /// wheel with what is held (Mod, the map's distance). A scroll begun so
    /// is the overview's until they lift. Whether it was.
    pub(crate) fn overview_scrolled(&mut self, dx: f64, dy: f64) -> bool {
        let lifted = dx == 0.0 && dy == 0.0;
        if !self.gesture.as_ref().is_some_and(|g| g.scroll) {
            let bound = self.pointer_bound(Trigger::Wheel(-1)).is_some() || self.pointer_bound(Trigger::Wheel(1)).is_some();
            if lifted || bound || !self.overview.open || self.pointer_focus.is_some() || self.gesture.is_some() || self.lock.is_locked() {
                return false;
            }
            self.gesture_begin(self.pointer_head(), 2, false);
            if let Some(g) = &mut self.gesture {
                g.scroll = true;
            }
        }
        if lifted {
            self.gesture_end(false);
        } else {
            // A scroll goes where the content does not: on is down.
            self.gesture_moved(-dx, -dy);
        }
        // What is under the pointer now, or goes with it.
        if self.overview.open {
            let (x, y) = self.pointer;
            self.overview_moved(x, y);
        }
        true
    }

    fn gesture_time(&self) -> InputTime {
        InputTime::from_millis(self.start.elapsed().as_millis() as u32)
    }

    /// Whether a gesture of so many fingers is Stroma's.
    fn takes_fingers(&self, fingers: u32) -> bool {
        matches!(fingers, 3 | 4) && !self.lock.is_locked()
    }

    pub(crate) fn swipe_begin(&mut self, fingers: u32) {
        if self.takes_fingers(fingers) {
            // Something moved by hand meanwhile: nothing else is.
            if self.moving.is_none() && self.resizing.is_none() && self.dragging.is_none() {
                self.gesture_begin(self.pointer_head(), fingers, false);
            }
            return;
        }
        let time = self.gesture_time();
        if let Some(p) = self.server.seat.get_pointer() {
            self.swiping = true;
            p.gesture_swipe_begin(self, &GestureSwipeBeginEvent { serial: SERIAL_COUNTER.next_serial(), time, fingers });
        }
    }

    pub(crate) fn swipe_update(&mut self, d: (f64, f64), raw: (f64, f64)) {
        if self.swiping {
            let time = self.gesture_time();
            if let Some(p) = self.server.seat.get_pointer() {
                p.gesture_swipe_update(self, &GestureSwipeUpdateEvent { time, delta: d.into() });
            }
        } else {
            self.gesture_moved(raw.0, raw.1);
        }
    }

    pub(crate) fn swipe_end(&mut self, cancelled: bool) {
        if std::mem::take(&mut self.swiping) {
            let time = self.gesture_time();
            if let Some(p) = self.server.seat.get_pointer() {
                p.gesture_swipe_end(self, &GestureSwipeEndEvent { serial: SERIAL_COUNTER.next_serial(), time, cancelled });
            }
        } else {
            self.gesture_end(cancelled);
        }
    }

    pub(crate) fn pad_pinch_begin(&mut self, fingers: u32) {
        // Two are the program's, but with Mod or in the overview.
        if self.takes_fingers(fingers) || (!self.lock.is_locked() && (self.mod_held() || (self.overview.open && self.pointer_focus.is_none()))) {
            self.pinch_begin(self.pointer_head(), fingers, false);
            return;
        }
        let time = self.gesture_time();
        if let Some(p) = self.server.seat.get_pointer() {
            self.pinching = true;
            p.gesture_pinch_begin(self, &GesturePinchBeginEvent { serial: SERIAL_COUNTER.next_serial(), time, fingers });
        }
    }

    pub(crate) fn pad_pinch_update(&mut self, d: (f64, f64), scale: f64, rotation: f64) {
        if self.pinching {
            let time = self.gesture_time();
            if let Some(p) = self.server.seat.get_pointer() {
                p.gesture_pinch_update(self, &GesturePinchUpdateEvent { time, delta: d.into(), scale, rotation });
            }
        } else {
            self.pinch_to(scale);
        }
    }

    pub(crate) fn pad_pinch_end(&mut self, cancelled: bool) {
        if std::mem::take(&mut self.pinching) {
            let time = self.gesture_time();
            if let Some(p) = self.server.seat.get_pointer() {
                p.gesture_pinch_end(self, &GesturePinchEndEvent { serial: SERIAL_COUNTER.next_serial(), time, cancelled });
            }
        } else {
            // libinput cancels a pinch whose fingers do not lift at once:
            // it is left where it is.
            self.gesture_end(false);
        }
    }

    pub(crate) fn hold_begin(&mut self, fingers: u32) {
        let time = self.gesture_time();
        if let Some(p) = self.server.seat.get_pointer() {
            p.gesture_hold_begin(self, &GestureHoldBeginEvent { serial: SERIAL_COUNTER.next_serial(), time, fingers });
        }
    }

    pub(crate) fn hold_end(&mut self, cancelled: bool) {
        let time = self.gesture_time();
        if let Some(p) = self.server.seat.get_pointer() {
            p.gesture_hold_end(self, &GestureHoldEndEvent { serial: SERIAL_COUNTER.next_serial(), time, cancelled });
        }
    }

    /// A touchpad tapped with three fingers: what the config says, else
    /// the middle button, which is what libinput makes of it.
    pub(crate) fn pad_tap(&mut self, fingers: u32) {
        const BTN_MIDDLE: u32 = 0x112;
        let action = match fingers {
            3 => self.config.config().gestures.three_finger_tap.0.clone(),
            4 => self.config.config().gestures.four_finger_tap.0.clone(),
            _ => None,
        };
        match action {
            Some(a) if !self.lock.is_locked() => self.run(a),
            _ if fingers == 3 => {
                let time = self.start.elapsed().as_millis() as u32;
                let (x, y) = self.pointer;
                self.pointer_button(x, y, BTN_MIDDLE, true, time);
                self.pointer_button(x, y, BTN_MIDDLE, false, time);
            }
            _ => {}
        }
    }

    /// An action of the fingers' on a head: the scratchpad there, not
    /// where the pointer is.
    pub(crate) fn run_on(&mut self, head: usize, action: Action) {
        if action == Action::ToggleScratchpad {
            if self.space.pad_shown() == Some(self.heads[head].monitor) {
                self.hide_scratchpad();
            } else {
                self.show_scratchpad(head);
            }
            self.focus_keyboard();
            self.arrange();
        } else {
            self.run(action);
        }
    }

    /// A button's click where the pointer is, told to what is under it.
    pub(crate) fn click_under(&mut self, button: u32) {
        let time = self.gesture_time();
        if let Some(p) = self.server.seat.get_pointer() {
            for state in [ButtonState::Pressed, ButtonState::Released] {
                p.button(self, &ButtonEvent { serial: SERIAL_COUNTER.next_serial(), time, button, state });
                p.frame(self);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn let_go_it_goes_to_the_nearest_step() {
        assert_eq!(landing(0.4, 0.0, -2, 2), 0);
        assert_eq!(landing(0.6, 0.0, -2, 2), 1);
        assert_eq!(landing(-1.4, 0.5, -2, 2), -1);
        assert_eq!(landing(5.0, 0.0, -2, 2), 2, "never past the last");
    }

    #[test]
    fn a_flick_goes_on_to_the_next() {
        assert_eq!(landing(0.1, 4.0, -2, 2), 1);
        assert_eq!(landing(-0.1, -4.0, -2, 2), -1);
        assert_eq!(landing(0.9, -4.0, -2, 2), 0, "back, though nearly there");
        assert_eq!(landing(0.3, 4.0, -2, 0), 0);
    }

    #[test]
    fn the_speed_is_of_the_last_moments() {
        let t0 = Instant::now();
        let mut t = Trail::default();
        for i in 0..20 {
            t.push(t0 + Duration::from_millis(i * 10), i as f64 * 0.02);
        }
        let end = t0 + Duration::from_millis(190);
        assert!((t.speed(end) - 2.0).abs() < 0.01);
        assert_eq!(t.speed(end + Duration::from_millis(200)), 0.0, "the fingers had stopped");
    }
}
