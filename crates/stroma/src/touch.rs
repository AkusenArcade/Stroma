//! Touch screens: each finger told to the surface under it as it lands
//! (`wl_touch`), and followed by it until it lifts, wherever it goes. A
//! finger on a window focuses it, as a press does. The screen a touch
//! device lies on is the config's (`[input.touch] map-to-output`).
//!
//! Some fingers are Stroma's (plan, phase 6), and the programs hear no
//! more of them: three or four landing together (crate::gestures), or
//! pinching; one swiping in from an edge; one held still on a window,
//! which is a right click; one in the overview, or with Mod held, which is
//! the pointer and its left button, as is one moving a window by its title
//! bar; two or more in the overview, which pinch it nearer or further.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use smithay::{
    backend::input::InputTime,
    input::touch::{DownEvent, MotionEvent, UpEvent},
    reexports::{
        calloop::timer::{TimeoutAction, Timer},
        wayland_server::protocol::wl_surface::WlSurface,
    },
    utils::SERIAL_COUNTER,
};
use stroma_config::{Action, Edge};

use crate::App;

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;

/// Within how long fingers land to be landing together: a third finger
/// later than that is the program's, as the two before it.
const TOGETHER: Duration = Duration::from_millis(250);
/// How long a tap of several fingers lasts at most, and how far they may
/// wander in it.
const TAP: Duration = Duration::from_millis(350);
const STILL: f64 = 12.0;
/// How much further from their middle the fingers are, or nearer, for a
/// pinch, logical units; and how much of what their middle has moved that
/// is at least, or they are swiping.
const SPREADS: f64 = 17.0;
const SPREADS_OF: f64 = 0.6;
/// How near an edge a finger lands to be coming in from it, and how far it
/// comes before it is, logical units.
const EDGE: f64 = 14.0;
const COMES: f64 = 18.0;
/// How far in from an edge a finger goes for the edge's action to run.
const FAR_IN: f64 = 90.0;
/// How long a finger is held still to be a right click: before the
/// programs' own long press (half a second in GTK, Qt and the browsers),
/// so theirs does not come up first and go again.
const LONG_PRESS: Duration = Duration::from_millis(450);

/// Where a finger landed: the surface and its corner, if any.
type Landed = Option<(WlSurface, (f64, f64))>;

struct Finger {
    landed: Landed,
    /// Where it landed and where it is, on the screens.
    from: (f64, f64),
    at: (f64, f64),
    since: Instant,
}

/// What Stroma makes of the fingers, when they are not the programs'.
#[derive(Default)]
enum Taken {
    #[default]
    Not,
    /// One landed at an edge: whether it comes in from it is not known
    /// yet, and nobody has been told of it.
    Edge { edge: Edge, action: Action },
    /// It comes in: the edge's action runs when it is far enough in.
    Coming { edge: Edge, action: Action },
    /// It brings what follows it: the scratchpad, or the overview.
    Brings { edge: Edge },
    /// Several, a gesture.
    Together(Several),
    /// One is the pointer, its left button held or (after a right click)
    /// not.
    Pointer { slot: u32, pressed: bool },
    /// Nothing, until they all lift.
    Nothing,
}

/// Fingers on the glass together.
#[derive(Clone, Copy)]
struct Several {
    since: Instant,
    /// The most there have been.
    most: u32,
    /// Their middle, where it began and as last seen, and how far from it
    /// they were at the start.
    begun: (f64, f64),
    middle: (f64, f64),
    spread: f64,
    /// They pinch.
    pinching: bool,
    /// They have moved, and are no tap.
    moved: bool,
}

/// The fingers down, by slot.
#[derive(Default)]
pub struct Fingers {
    down: HashMap<u32, Finger>,
    taken: Taken,
    /// Counts the fingers landed: a long press's timer knows its own.
    landings: u64,
    /// A program has been told of one since the last frame.
    told: bool,
}

impl Fingers {
    /// Whether any is on the glass.
    pub(crate) fn any(&self) -> bool {
        !self.down.is_empty()
    }

    fn middle(&self) -> (f64, f64) {
        let n = self.down.len().max(1) as f64;
        let (x, y) = self.down.values().fold((0.0, 0.0), |(x, y), f| (x + f.at.0, y + f.at.1));
        (x / n, y / n)
    }

    /// How far from their middle they are.
    fn spread(&self) -> f64 {
        let (mx, my) = self.middle();
        let n = self.down.len().max(1) as f64;
        self.down.values().map(|f| (f.at.0 - mx).hypot(f.at.1 - my)).sum::<f64>() / n
    }
}

impl App {
    /// The head a touch screen lies on: the config's, else the first.
    pub(crate) fn touch_head(&self) -> usize {
        let wanted = self.config.config().input.touch.map_to_output.clone();
        wanted.and_then(|n| self.heads.iter().position(|h| h.name == n)).unwrap_or(0)
    }

    pub(crate) fn touch_down(&mut self, slot: u32, x: f64, y: f64, time: u32) {
        self.fingers.landings += 1;
        let first = self.fingers.down.is_empty();
        let spread = self.fingers.spread();
        if first {
            self.fingers.taken = Taken::Not;
        }
        self.fingers.down.insert(slot, Finger { landed: None, from: (x, y), at: (x, y), since: Instant::now() });
        if self.lock.is_locked() {
            self.tell_down(slot, time);
            return;
        }
        // A finger waiting at an edge was not coming in, if another comes.
        if matches!(self.fingers.taken, Taken::Edge { .. }) {
            self.fingers.taken = Taken::Not;
            let waited = self.fingers.down.keys().copied().find(|s| *s != slot);
            if let Some(s) = waited {
                self.tell_down(s, time);
            }
        }
        if self.overview_fingers() {
            self.fingers_together(x, y);
            return;
        }
        match &mut self.fingers.taken {
            Taken::Not => {}
            Taken::Together(t) => {
                t.most = t.most.max(self.fingers.down.len() as u32);
                let (mut t, most) = (*t, t.most);
                if self.gesture_waits() && let Some(g) = &mut self.gesture {
                    g.fingers = most;
                }
                if t.pinching {
                    // Another for the same pinch: it stays where it is.
                    t.spread *= self.fingers.spread() / spread.max(1.0);
                    t.middle = self.fingers.middle();
                    self.fingers.taken = Taken::Together(t);
                } else {
                    self.rebase(t);
                }
                return;
            }
            _ => return,
        }
        let together = self.fingers.down.len() == 3 && self.fingers.down.values().all(|f| f.since.elapsed() < TOGETHER);
        if together && !self.overview.dragging_data && self.moving.is_none() && self.resizing.is_none() && self.dragging.is_none() {
            // The programs' no more.
            self.programs_let_go();
            self.fingers_together(x, y);
            return;
        }
        if first && self.finger_taken(slot, x, y, time) {
            return;
        }
        self.tell_down(slot, time);
        if first {
            self.arm_long_press(slot);
        }
    }

    /// The fingers down are a gesture, the last of them landed at a point.
    fn fingers_together(&mut self, x: f64, y: f64) {
        let most = self.fingers.down.len() as u32;
        self.rebase(Several { since: Instant::now(), most, begun: (0.0, 0.0), middle: (0.0, 0.0), spread: 0.0, pinching: false, moved: false });
        let head = self.head_at(x, y);
        self.gesture_begin(head, most, true);
    }

    /// Whether a finger landing beside others in the overview makes them a
    /// gesture: they are on none of its bars, and the first is not
    /// dragging a window.
    fn overview_fingers(&mut self) -> bool {
        if !self.overview.open || self.overview.dragging_data || self.fingers.down.len() < 2 {
            return false;
        }
        match &self.fingers.taken {
            Taken::Not => self.fingers.down.values().all(|f| f.landed.is_none()),
            Taken::Pointer { .. } => {
                let lately = self.fingers.down.values().all(|f| f.since.elapsed() < TOGETHER);
                self.overview_let_go(lately)
            }
            _ => false,
        }
    }

    /// Whether the first finger down is Stroma's.
    fn finger_taken(&mut self, slot: u32, x: f64, y: f64, time: u32) -> bool {
        let head = self.head_at(x, y);
        let (lx, ly) = self.heads[head].local(x, y);
        // In from an edge.
        let (w, h) = (f64::from(self.heads[head].size.0), f64::from(self.heads[head].size.1));
        let near = [(Edge::Left, lx), (Edge::Right, w - lx), (Edge::Top, ly), (Edge::Bottom, h - ly)];
        if let Some((edge, _)) = near.into_iter().find(|(_, d)| *d < EDGE)
            && let Some(action) = self.edge_action(head, edge)
        {
            self.fingers.taken = Taken::Edge { edge, action };
            return true;
        }
        // Stroma's own question, the overview (but its bars), and Mod: the
        // pointer's.
        let overview = self.overview.open && self.layer_over(x, y).is_none();
        if self.own_question_at(x, y) || overview || (self.mod_held() && !self.overview.open) {
            self.finger_points(slot, x, y, time);
            return true;
        }
        // Outside the scratchpad shown it hides it, and on its glass
        // reaches nothing under it, as a press.
        if self.space.pad_shown().is_some() && self.layer_over(x, y).is_none() {
            let pinned = self.under(x, y).is_some_and(|(id, _)| self.space.is_pinned(id));
            if !pinned && !self.on_pad_plate(head, lx, ly) {
                self.fingers.taken = Taken::Nothing;
                self.hide_scratchpad();
                self.focus_keyboard();
                self.arrange();
                return true;
            }
            if !pinned && !self.under(x, y).is_some_and(|(id, _)| self.space.in_pad(id)) {
                self.fingers.taken = Taken::Nothing;
                return true;
            }
        }
        false
    }

    /// What a swipe in from an edge of a head does, if anything.
    fn edge_action(&self, head: usize, edge: Edge) -> Option<Action> {
        if let Some(does) = self.config.config().gestures.edges.get(&edge) {
            return does.0.clone();
        }
        // The scratchpad from its own edge.
        (edge == self.pad_edge(head)).then_some(Action::ToggleScratchpad)
    }

    /// The edge the scratchpad comes from on a head.
    fn pad_edge(&self, head: usize) -> Edge {
        if self.pad_from_bottom(head) { Edge::Bottom } else { Edge::Left }
    }

    /// A finger as the pointer, its left button pressed.
    fn finger_points(&mut self, slot: u32, x: f64, y: f64, time: u32) {
        self.fingers.taken = Taken::Pointer { slot, pressed: true };
        self.pointer_moved(x, y, time);
        self.pointer_button(x, y, BTN_LEFT, true, time);
    }

    /// The finger moving a window by its title bar (xdg_toplevel.move, as
    /// the client hears its press): the pointer's from here on. Whether
    /// there is one.
    pub(crate) fn finger_moves_window(&mut self) -> bool {
        let Some((&slot, f)) = self.fingers.down.iter().next() else { return false };
        if self.fingers.down.len() != 1 || !matches!(self.fingers.taken, Taken::Not) {
            return false;
        }
        let (x, y) = f.at;
        let time = self.start.elapsed().as_millis() as u32;
        self.programs_let_go();
        self.fingers.taken = Taken::Pointer { slot, pressed: true };
        self.pointer_moved(x, y, time);
        true
    }

    /// The surface under a finger told it landed there.
    fn tell_down(&mut self, slot: u32, time: u32) {
        let Some(touch) = self.server.seat.get_touch() else { return };
        let Some((x, y)) = self.fingers.down.get(&slot).map(|f| f.from) else { return };
        let (x, y) = self.touched_at(x, y);
        let target = if self.lock.is_locked() {
            let head = self.head_at(x, y);
            let corner = (f64::from(self.heads[head].at.0), f64::from(self.heads[head].at.1));
            self.lock.surface_on(&self.heads[head].output).cloned().map(|s| (s, corner))
        } else {
            let (target, window) = self.pointer_target(x, y);
            // A finger on a window focuses it, as a press does.
            if let Some(id) = window {
                self.space.focus(id);
                self.layer_keys = None;
                self.focus_keyboard();
                self.arrange();
            }
            target
        };
        if let Some(f) = self.fingers.down.get_mut(&slot) {
            f.landed = target.clone();
        }
        let event = DownEvent { slot: Some(slot).into(), location: (x, y).into(), serial: SERIAL_COUNTER.next_serial(), time: InputTime::from_millis(time) };
        let target = target.map(|(s, at)| (self.pointed(s), at.into()));
        self.fingers.told = true;
        touch.down(self, target, &event);
    }

    fn tell_motion(&mut self, slot: u32, time: u32) {
        let Some(touch) = self.server.seat.get_touch() else { return };
        let Some((x, y)) = self.fingers.down.get(&slot).map(|f| f.at) else { return };
        let (x, y) = self.touched_at(x, y);
        let focus = self.fingers.down.get(&slot).and_then(|f| f.landed.clone());
        let focus = focus.map(|(s, at)| (self.pointed(s), at.into()));
        self.fingers.told = true;
        touch.motion(self, focus, &MotionEvent { slot: Some(slot).into(), location: (x, y).into(), time: InputTime::from_millis(time) });
    }

    pub(crate) fn touch_motion(&mut self, slot: u32, x: f64, y: f64, time: u32) {
        let Some(f) = self.fingers.down.get_mut(&slot) else { return };
        f.at = (x, y);
        let from = f.from;
        match &self.fingers.taken {
            Taken::Not => self.tell_motion(slot, time),
            Taken::Edge { edge, action } => {
                let (edge, action) = (*edge, action.clone());
                let (inward, across) = self.inward(edge, from, (x, y));
                if inward >= COMES && inward > across.abs() {
                    let head = self.head_at(from.0, from.1);
                    let over = self.space.pad_shown() == Some(self.heads[head].monitor);
                    self.fingers.taken = match action {
                        Action::ToggleScratchpad if !over && edge == self.pad_edge(head) => {
                            self.gesture_scratchpad(head);
                            Taken::Brings { edge }
                        }
                        Action::ToggleOverview if !self.overview.open => {
                            self.gesture_overview(head);
                            Taken::Brings { edge }
                        }
                        action => Taken::Coming { edge, action },
                    };
                    self.touch_motion(slot, x, y, time);
                } else if across.abs() >= COMES {
                    // Along the edge: the program's.
                    self.fingers.taken = Taken::Not;
                    self.tell_down(slot, time);
                    self.tell_motion(slot, time);
                }
            }
            Taken::Coming { edge, action } => {
                let (edge, action) = (*edge, action.clone());
                if self.inward(edge, from, (x, y)).0 >= FAR_IN {
                    self.fingers.taken = Taken::Nothing;
                    let head = self.head_at(from.0, from.1);
                    self.run_on(head, action);
                }
            }
            Taken::Brings { edge } => {
                let edge = *edge;
                let head = self.head_at(from.0, from.1);
                if self.gesture.as_ref().is_some_and(|g| g.is_overview()) {
                    let (inward, _) = self.inward(edge, from, (x, y));
                    self.gesture_overview_at(inward);
                } else {
                    // Its edge under the finger.
                    let (lx, ly) = self.heads[head].local(x, y);
                    let inward = if edge == Edge::Bottom { f64::from(self.heads[head].size.1) - ly } else { lx };
                    self.gesture_pad_at(inward);
                }
            }
            Taken::Pointer { slot: s, .. } => {
                if *s == slot {
                    self.pointer_moved(x, y, time);
                }
            }
            // Looked at once they have all moved (`touch_frame`).
            Taken::Together(_) | Taken::Nothing => {}
        }
    }

    /// How far a finger has come in from an edge, and along it.
    fn inward(&self, edge: Edge, from: (f64, f64), at: (f64, f64)) -> (f64, f64) {
        let (dx, dy) = (at.0 - from.0, at.1 - from.1);
        match edge {
            Edge::Left => (dx, dy),
            Edge::Right => (-dx, dy),
            Edge::Top => (dy, dx),
            Edge::Bottom => (-dy, dx),
        }
    }

    /// Where the fingers together are, taken as where they were: one has
    /// come or gone.
    fn rebase(&mut self, mut t: Several) {
        t.middle = self.fingers.middle();
        t.begun = t.middle;
        t.spread = self.fingers.spread();
        self.fingers.taken = Taken::Together(t);
    }

    fn together_moved(&mut self, mut t: Several) {
        let middle = self.fingers.middle();
        let (dx, dy) = (middle.0 - t.middle.0, middle.1 - t.middle.1);
        let spread = self.fingers.spread();
        t.moved |= self.fingers.down.values().any(|f| (f.at.0 - f.from.0).hypot(f.at.1 - f.from.1) > STILL);
        if t.pinching {
            self.fingers.taken = Taken::Together(t);
            // The zoom goes with the pointer: under the fingers.
            if !self.overview.open {
                let time = self.start.elapsed().as_millis() as u32;
                self.pointer_moved(middle.0, middle.1, time);
            }
            self.pinch_to(spread / t.spread.max(1.0));
            return;
        }
        let (spreads, moved) = ((spread - t.spread).abs(), (middle.0 - t.begun.0).hypot(middle.1 - t.begun.1));
        if self.gesture_waits() && spreads >= SPREADS && spreads > moved * SPREADS_OF {
            t.pinching = true;
            t.spread = spread;
            self.fingers.taken = Taken::Together(t);
            let head = self.head_at(middle.0, middle.1);
            self.pinch_begin(head, t.most, true);
            return;
        }
        t.middle = middle;
        self.fingers.taken = Taken::Together(t);
        self.gesture_moved(dx, dy);
    }

    pub(crate) fn touch_up(&mut self, slot: u32, time: u32) {
        let Some(f) = self.fingers.down.get(&slot) else { return };
        let from = f.from;
        match std::mem::take(&mut self.fingers.taken) {
            Taken::Not => {
                self.fingers.down.remove(&slot);
                self.tell_up(slot, time);
            }
            // A tap at an edge: the program's, whole.
            Taken::Edge { .. } => {
                self.tell_down(slot, time);
                self.fingers.down.remove(&slot);
                self.tell_up(slot, time);
            }
            Taken::Coming { .. } => {
                self.fingers.down.remove(&slot);
                self.fingers.taken = Taken::Nothing;
            }
            Taken::Brings { .. } => {
                self.fingers.down.remove(&slot);
                self.fingers.taken = Taken::Nothing;
                self.gesture_end(false);
            }
            Taken::Pointer { slot: s, pressed } => {
                self.fingers.down.remove(&slot);
                if s != slot {
                    self.fingers.taken = Taken::Pointer { slot: s, pressed };
                    return;
                }
                self.fingers.taken = Taken::Nothing;
                if pressed {
                    let (x, y) = self.pointer;
                    self.pointer_button(x, y, BTN_LEFT, false, time);
                }
            }
            Taken::Together(t) => {
                let waits = self.gesture_waits();
                self.fingers.down.remove(&slot);
                if !waits {
                    // The first to lift ends it.
                    self.fingers.taken = Taken::Nothing;
                    self.gesture_end(false);
                } else if self.fingers.down.is_empty() {
                    self.gesture_end(true);
                    self.fingers.taken = Taken::Nothing;
                    if !t.moved && t.since.elapsed() < TAP {
                        let g = &self.config.config().gestures;
                        let action = match t.most {
                            3 => g.three_finger_tap.0.clone(),
                            4 => g.four_finger_tap.0.clone(),
                            _ => None,
                        };
                        let head = self.head_at(from.0, from.1);
                        if let Some(a) = action {
                            self.run_on(head, a);
                        }
                    }
                } else {
                    // Lifting one after the other, as a tap does.
                    self.rebase(t);
                }
            }
            Taken::Nothing => {
                self.fingers.down.remove(&slot);
                self.fingers.taken = Taken::Nothing;
            }
        }
    }

    fn tell_up(&mut self, slot: u32, time: u32) {
        if let Some(touch) = self.server.seat.get_touch() {
            self.fingers.told = true;
            self.drag_let_go(true);
            touch.up(self, &UpEvent { slot: Some(slot).into(), serial: SERIAL_COUNTER.next_serial(), time: InputTime::from_millis(time) });
        }
    }

    pub(crate) fn touch_frame(&mut self) {
        if let Taken::Together(t) = &self.fingers.taken {
            let t = *t;
            self.together_moved(t);
        }
        if std::mem::take(&mut self.fingers.told)
            && let Some(touch) = self.server.seat.get_touch()
        {
            touch.frame(self);
        }
    }

    pub(crate) fn touch_cancel(&mut self) {
        let taken = std::mem::take(&mut self.fingers.taken);
        if matches!(taken, Taken::Not) {
            self.programs_let_go();
        }
        self.fingers.down.clear();
        match taken {
            Taken::Pointer { pressed: true, .. } => {
                let (x, y) = self.pointer;
                let time = self.start.elapsed().as_millis() as u32;
                self.pointer_button(x, y, BTN_LEFT, false, time);
            }
            Taken::Brings { .. } | Taken::Together(_) => self.gesture_end(true),
            _ => {}
        }
    }

    /// The programs told the fingers they hear are theirs no more.
    fn programs_let_go(&mut self) {
        // Smithay cancels only the fingers something has been told of
        // since the last frame: each is told where it is, first.
        let time = self.start.elapsed().as_millis() as u32;
        let heard: Vec<u32> = self.fingers.down.iter().filter(|(_, f)| f.landed.is_some()).map(|(s, _)| *s).collect();
        for slot in heard {
            self.tell_motion(slot, time);
        }
        if std::mem::take(&mut self.fingers.told)
            && let Some(touch) = self.server.seat.get_touch()
        {
            touch.cancel(self);
        }
        for f in self.fingers.down.values_mut() {
            f.landed = None;
        }
    }

    // The long press.

    /// A finger landed on a window: held still there, it is a right click.
    fn arm_long_press(&mut self, slot: u32) {
        let Some(f) = self.fingers.down.get(&slot) else { return };
        let (x, y) = f.from;
        let (x, y) = self.touched_at(x, y);
        let (_, window) = self.pointer_target(x, y);
        let Some(id) = window else { return };
        if !self.long_presses(id) {
            return;
        }
        let landing = self.fingers.landings;
        let timer = Timer::from_duration(LONG_PRESS);
        let _ = self.server.events.insert_source(timer, move |_, _, app: &mut App| {
            app.long_press(slot, landing);
            TimeoutAction::Drop
        });
    }

    /// Whether a finger held still on a window is a right click: not on a
    /// fullscreen one (a game), nor where a rule says the program answers
    /// a long press of its own.
    fn long_presses(&self, id: stroma_space::WindowId) -> bool {
        let Some(win) = self.windows.get(&id) else { return false };
        if win.fullscreen {
            return false;
        }
        let c = self.config.config();
        let (title, app_id) = win.toplevel.title_and_app();
        let dialog = win.toplevel.is_dialog();
        c.rules.iter().rev().filter(|r| r.matches(&app_id, &title, dialog)).find_map(|r| r.long_press).unwrap_or(c.gestures.long_press)
    }

    fn long_press(&mut self, slot: u32, landing: u64) {
        // The same finger, alone and still, its touch the program's.
        if self.fingers.landings != landing || self.fingers.down.len() != 1 || !matches!(self.fingers.taken, Taken::Not) || self.overview.dragging_data || self.lock.is_locked() {
            return;
        }
        let Some(f) = self.fingers.down.get(&slot) else { return };
        let (x, y) = f.at;
        if (x - f.from.0).hypot(y - f.from.1) > STILL {
            return;
        }
        self.programs_let_go();
        let time = self.start.elapsed().as_millis() as u32;
        self.fingers.taken = Taken::Pointer { slot, pressed: false };
        self.pointer_moved(x, y, time);
        self.click_under(BTN_RIGHT);
    }
}
