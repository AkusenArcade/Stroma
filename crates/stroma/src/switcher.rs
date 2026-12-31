//! The windows in the order they were last used, as niri's Alt+Tab
//! (`switch-window`, `[switcher]`).
//!
//! A window counts as used once it has kept the focus for `debounce-ms`
//! (one passed through on the way to another does not), or at once when a
//! key is typed into it or it is chosen here. The bind that opens the
//! switcher holds it open while its modifiers are held: each press of it
//! moves the choice on (back, with Shift), and letting them go focuses the
//! window chosen. A quick Alt+Tab, let go before `open-delay-ms`, goes back
//! to the last window with nothing drawn.
//!
//! Shown, on the monitor in focus: the windows live, side by side on the
//! shell's glass, the tallest `max-height` and none more than `max-scale`
//! of its size, the choice lit behind its window and sliding there on the
//! moving spring, its program's icon and title above. A row wider than the
//! screen scrolls with the choice. While open, as in niri: Escape leaves
//! with nothing focused, Enter focuses the choice, the arrows, Home and End
//! move it, A, W and O show every window, the room's or the monitor's (S
//! the next of them), and a key bound to `close-window` or `focus-column`
//! does that to the choice without its modifiers. The pointer chooses the
//! window it is over; a click focuses it, a click past the windows leaves.

use std::time::{Duration, Instant};

use genoma_render::DrawList;
use genoma_scene::{Kind, Prop, Role, Scene, Value};
use smithay::{
    input::keyboard::Keysym,
    reexports::calloop::timer::{TimeoutAction, Timer},
};
use stroma_config::{Action, mods};
use stroma_space::{MonitorId, WindowId};

use crate::App;

/// Between two windows, logical units.
const GAP: f32 = 28.0;
/// The glass around the row of windows.
const PAD: f32 = 32.0;
/// How far the light behind the choice reaches past its window.
const LIGHT: f32 = 14.0;
/// Kept free at the screen's edges.
const MARGIN: f32 = 48.0;
/// The line with the choice's icon and title, above the glass.
const TITLE: f32 = 44.0;
const TITLE_GAP: f32 = 18.0;
const TITLE_TEXT: f32 = 16.0;
const TITLE_WIDTH: f32 = 720.0;
const ICON: f32 = 22.0;
/// A window with no picture to show (a tab not shown): its icon on a tile
/// this big.
const TILE: f32 = 180.0;
const TILE_ICON: f32 = 64.0;
/// How much of the theme's primary lights the choice.
const LIT: f32 = 0.24;
/// How strong what says which windows are listed is written.
const QUIET: f32 = 0.6;
/// The face Bioma's launcher speaks in.
const EXPRESSIVE: &str = "IBM Plex Serif";
/// Bioma's `content_fade`, in seconds at the opening's whole time
/// (`Motion::open`): what is on the glass comes in after the glass has
/// begun to grow, half of it late, and leaves in half of it before the
/// glass draws back (Bioma's content-leaves-before-its-shape).
const CONTENT_FADE: f64 = 0.120;
/// Bioma's opening time, the measure the content's times are scaled by.
const OPEN: f64 = 0.250;
/// Bioma's closing time, the same for the leaving.
const CLOSE: f64 = 0.150;
/// The glass grows from a round this wide at its middle.
const SEED: f32 = 2.0 * PAD;

/// Which windows are shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Scope {
    #[default]
    All,
    Room,
    Monitor,
}

impl Scope {
    fn next(self) -> Scope {
        match self {
            Scope::All => Scope::Room,
            Scope::Room => Scope::Monitor,
            Scope::Monitor => Scope::All,
        }
    }

    fn says(self) -> Option<&'static str> {
        match self {
            Scope::All => None,
            Scope::Room => Some("This room"),
            Scope::Monitor => Some("This monitor"),
        }
    }
}

#[derive(Default)]
pub struct Switcher {
    /// The windows used, the last first.
    recent: Vec<WindowId>,
    /// The window in focus that does not count as used yet.
    pending: Option<WindowId>,
    open: Option<Open>,
    /// Each opening's number: a delay that ends after its opening has gone
    /// shows nothing.
    openings: u64,
    /// Where the light behind the choice is, by place in the row, on the
    /// moving spring, and its velocity.
    at: f64,
    at_velocity: f64,
    last: Option<Instant>,
    /// What is drawn over the windows (the title's line, the icons of
    /// windows with no picture), kept from one frame to the next: its
    /// pictures are decoded off the frame, and a scene made anew each
    /// frame never had one ready to draw (Akusen, 2026-12-18: no icon in
    /// the title's pill).
    over: Option<Scene>,
    /// A frame is asked for when an icon being decoded is ready.
    waking: bool,
    /// When it was shown, and how grown its glass was then (one coming
    /// back while the last still leaves grows on from there).
    shown_at: Option<(Instant, f32)>,
    /// The one gone, drawn while its content fades and its glass draws
    /// back: it, when it went, and how grown its glass and content were.
    leaving: Option<(Open, Instant, f32, f32)>,
}

struct Open {
    windows: Vec<WindowId>,
    chosen: usize,
    scope: Scope,
    /// Only this program's windows.
    app: Option<String>,
    /// The modifiers that hold it open.
    held: u8,
    /// The monitor it is shown on.
    monitor: Option<MonitorId>,
    /// Drawn: the delay has passed.
    shown: bool,
}

/// Where everything is drawn, on the head's screen.
struct Geometry {
    head: usize,
    /// Each window's rectangle and the scale it is drawn at (none: its
    /// icon on a tile).
    tiles: Vec<([f32; 4], Option<f32>)>,
    /// The glass around them.
    plate: [f32; 4],
    /// The light behind the choice.
    lit: [f32; 4],
    lit_radius: f32,
    /// The line of the choice's title.
    title: [f32; 4],
}

impl App {
    /// The switcher is open, shown or still waiting for its delay.
    pub(crate) fn switcher_open(&self) -> bool {
        self.switcher.open.is_some()
    }

    fn switcher_shown(&self) -> bool {
        self.switcher.open.as_ref().is_some_and(|o| o.shown)
    }

    /// The modifiers held now, as binds write them.
    fn mods_held(&self) -> u8 {
        let Some(k) = self.server.seat.get_keyboard() else { return 0 };
        let m = k.modifier_state();
        (m.shift as u8 * mods::SHIFT) | (m.ctrl as u8 * mods::CTRL) | (m.alt as u8 * mods::ALT) | (m.logo as u8 * mods::SUPER)
    }

    /// A window is used: the first of the order.
    fn switcher_used(&mut self, id: WindowId) {
        self.switcher.recent.retain(|w| *w != id);
        self.switcher.recent.insert(0, id);
        if self.switcher.pending == Some(id) {
            self.switcher.pending = None;
        }
    }

    /// The focus went where it is now (App::focus_keyboard): the window
    /// counts as used if it keeps it for the debounce.
    pub(crate) fn switcher_focus_seen(&mut self) {
        let Some(id) = self.space.focused() else { return };
        if self.switcher.recent.first() == Some(&id) {
            self.switcher.pending = None;
            return;
        }
        if self.switcher.pending == Some(id) {
            return;
        }
        self.switcher.pending = Some(id);
        let ms = self.config.config().switcher.debounce_ms;
        if ms == 0 {
            self.switcher_used(id);
            return;
        }
        let timer = Timer::from_duration(Duration::from_millis(ms));
        let _ = self.server.events.insert_source(timer, move |_, _, app: &mut App| {
            if app.switcher.pending == Some(id) && app.space.focused() == Some(id) {
                app.switcher_used(id);
            }
            TimeoutAction::Drop
        });
    }

    /// A key went to the window in focus: used, the debounce or not.
    pub(crate) fn switcher_typed(&mut self) {
        if let Some(id) = self.switcher.pending
            && self.space.focused() == Some(id)
        {
            self.switcher_used(id);
        }
    }

    /// The windows shown, in order: the focused one, those used, then the
    /// others as their monitors' rooms list them.
    fn switcher_list(&self, scope: Scope, app: Option<&str>) -> Vec<WindowId> {
        let active = self.space.active_monitor();
        let room = active.and_then(|m| self.space.active_room(m));
        let mut order: Vec<WindowId> = self.space.focused().into_iter().chain(self.switcher.recent.iter().copied()).collect();
        for m in self.space.monitors() {
            for r in m.rooms() {
                if let Some(room) = self.space.room(*r) {
                    order.extend(room.windows());
                }
            }
        }
        let mut rest: Vec<WindowId> = self.windows.keys().copied().collect();
        rest.sort_unstable();
        order.extend(rest);
        let mut seen = std::collections::HashSet::new();
        order
            .into_iter()
            .filter(|id| seen.insert(*id))
            .filter(|id| self.windows.get(id).is_some_and(|w| w.mapped))
            .filter(|id| {
                let Some(r) = self.space.room_of(*id) else { return false };
                match scope {
                    Scope::All => true,
                    Scope::Room => Some(r) == room || (self.space.is_pinned(*id) && self.space.monitor_of_room(r) == active),
                    Scope::Monitor => self.space.monitor_of_room(r) == active,
                }
            })
            .filter(|id| app.is_none_or(|a| self.windows[id].toplevel.title_and_app().1 == a))
            .collect()
    }

    /// `switch-window`: opened, or its choice moved on.
    pub(crate) fn switch_window(&mut self, step: i32, app: bool) {
        if self.config.config().switcher.off || self.lock.is_locked() {
            return;
        }
        if let Some(o) = self.switcher.open.as_mut() {
            if !o.windows.is_empty() {
                o.chosen = (o.chosen as i64 + i64::from(step)).rem_euclid(o.windows.len() as i64) as usize;
                self.switcher_redraw();
            }
            return;
        }
        let focused = self.space.focused();
        let app = if app {
            match focused.and_then(|id| self.windows.get(&id)).map(|w| w.toplevel.title_and_app().1) {
                Some(a) if !a.is_empty() => Some(a),
                _ => return,
            }
        } else {
            None
        };
        let windows = self.switcher_list(Scope::All, app.as_deref());
        if windows.is_empty() {
            return;
        }
        // From the focused window, the first; from none, before the first.
        let from = if focused.is_some() && windows.first() == focused.as_ref() { 0 } else if step > 0 { -1 } else { 0 };
        let chosen = (from + i64::from(step)).rem_euclid(windows.len() as i64) as usize;
        // Its modifiers hold it open; with none (from the socket, a bare
        // key) the window is chosen at once.
        let held = self.mods_held() & !mods::SHIFT;
        if held == 0 {
            self.switcher_focus(windows[chosen]);
            return;
        }
        let delay = self.config.config().switcher.open_delay_ms;
        self.switcher.openings += 1;
        let opening = self.switcher.openings;
        self.switcher.open = Some(Open { windows, chosen, scope: Scope::All, app, held, monitor: self.space.active_monitor(), shown: delay == 0 });
        self.switcher.at = chosen as f64;
        self.switcher.at_velocity = 0.0;
        if delay == 0 {
            self.switcher_grows();
            self.switcher_redraw();
            return;
        }
        let timer = Timer::from_duration(Duration::from_millis(delay));
        let _ = self.server.events.insert_source(timer, move |_, _, app: &mut App| {
            if app.switcher.openings == opening
                && let Some(o) = app.switcher.open.as_mut()
            {
                o.shown = true;
                app.switcher.at = o.chosen as f64;
                app.switcher.at_velocity = 0.0;
                app.switcher.last = None;
                app.switcher_grows();
                app.switcher_redraw();
            }
            TimeoutAction::Drop
        });
    }

    pub(crate) fn switcher_redraw(&mut self) {
        if self.switcher_shown() {
            self.layers_dirty = true;
            self.backend.redraw();
        }
    }

    /// Shown now: its glass begins to grow, from where the last one
    /// leaving has drawn back to.
    fn switcher_grows(&mut self) {
        let now = Instant::now();
        let from = match self.switcher.leaving.take() {
            Some(_) => self.switcher_amounts(now).0,
            None => 0.0,
        };
        self.switcher.shown_at = Some((now, from));
    }

    /// Gone: drawn while it leaves, if it was shown.
    fn switcher_leaves(&mut self, o: Open) {
        if !o.shown {
            return;
        }
        let now = Instant::now();
        let (shape, content) = self.switcher_amounts(now);
        self.switcher.shown_at = None;
        self.switcher.leaving = Some((o, now, shape, content));
        self.layers_dirty = true;
        self.backend.redraw();
    }

    /// While shown: the monitor whose windows it softens, and how far it
    /// would by itself (crate::soften).
    pub(crate) fn switcher_softens(&self) -> Option<(String, f64)> {
        let o = self.switcher.open.as_ref().filter(|o| o.shown)?;
        let by = self.config.config().switcher.soften;
        if by <= 0.0 {
            return None;
        }
        let head = self.heads.iter().position(|h| Some(h.monitor) == o.monitor).unwrap_or_else(|| self.pointer_head());
        Some((self.heads[head].name.clone(), by))
    }

    /// How grown the glass is and how seen what is on it, 0 to 1.
    fn switcher_amounts(&self, now: Instant) -> (f32, f32) {
        let m = &self.motion;
        if let Some((_, since, shape, content)) = &self.switcher.leaving {
            let t = now.duration_since(*since).as_secs_f64();
            let k = m.close.duration / CLOSE;
            let fade = CONTENT_FADE / 2.0 * k;
            let c = if fade > 0.0 { 1.0 - (t / fade).min(1.0) } else { 0.0 };
            let s = if m.close.duration > 0.0 { 1.0 - m.close.curve.eval(((t - fade) / m.close.duration).clamp(0.0, 1.0)) } else { 0.0 };
            return (shape * s as f32, content * c as f32);
        }
        let Some((since, from)) = self.switcher.shown_at else { return (1.0, 1.0) };
        let t = now.duration_since(since).as_secs_f64();
        let k = m.open.duration / OPEN;
        let s = if m.open.duration > 0.0 { m.open.curve.eval((t / m.open.duration).min(1.0)) } else { 1.0 };
        let (late, fade) = (CONTENT_FADE / 2.0 * k, CONTENT_FADE * k);
        let c = if fade > 0.0 { ((t - late) / fade).clamp(0.0, 1.0) } else { 1.0 };
        let shape = if s >= 1.0 { 1.0 } else { from + (1.0 - from) * s as f32 };
        (shape, c as f32)
    }

    fn switcher_focus(&mut self, id: WindowId) {
        if self.windows.contains_key(&id) {
            self.run(Action::FocusWindow(id));
            self.switcher_used(id);
        }
    }

    /// The choice focused, the switcher gone.
    fn switcher_confirm(&mut self) {
        let Some(o) = self.switcher.open.take() else { return };
        if let Some(id) = o.windows.get(o.chosen) {
            self.switcher_focus(*id);
        }
        self.switcher_leaves(o);
    }

    /// Gone, nothing focused.
    fn switcher_cancel(&mut self) {
        if let Some(o) = self.switcher.open.take() {
            self.switcher_leaves(o);
        }
    }

    /// After a key: its modifiers let go, the choice is focused.
    pub(crate) fn switcher_keys_changed(&mut self) {
        if let Some(o) = &self.switcher.open
            && self.mods_held() & o.held == 0
        {
            self.switcher_confirm();
        }
    }

    /// Whether a key pressed while it is open is its own: every key but the
    /// modifiers, which go on to the window.
    pub(crate) fn switcher_takes(sym: Keysym) -> bool {
        !matches!(
            sym,
            Keysym::Shift_L
                | Keysym::Shift_R
                | Keysym::Control_L
                | Keysym::Control_R
                | Keysym::Alt_L
                | Keysym::Alt_R
                | Keysym::Super_L
                | Keysym::Super_R
                | Keysym::Meta_L
                | Keysym::Meta_R
                | Keysym::ISO_Level3_Shift
                | Keysym::ISO_Level5_Shift
                | Keysym::Caps_Lock
                | Keysym::Num_Lock
        )
    }

    /// A key pressed while it is open.
    pub(crate) fn switcher_key(&mut self, sym: Keysym) {
        let Some(o) = self.switcher.open.as_mut() else { return };
        let n = o.windows.len();
        match sym {
            Keysym::Escape => return self.switcher_cancel(),
            Keysym::Return | Keysym::KP_Enter => return self.switcher_confirm(),
            Keysym::Left | Keysym::KP_Left => return self.switch_window(-1, false),
            Keysym::Right | Keysym::KP_Right => return self.switch_window(1, false),
            Keysym::Home | Keysym::KP_Home => o.chosen = 0,
            Keysym::End | Keysym::KP_End => o.chosen = n.saturating_sub(1),
            Keysym::a | Keysym::A => return self.switcher_scope(Some(Scope::All)),
            Keysym::w | Keysym::W => return self.switcher_scope(Some(Scope::Room)),
            Keysym::o | Keysym::O => return self.switcher_scope(Some(Scope::Monitor)),
            Keysym::s | Keysym::S => return self.switcher_scope(None),
            _ => {
                // A key bound to closing a window or moving between
                // columns, without its modifiers, as niri has it.
                let bound: Vec<Action> = self.keys.iter().filter(|k| k.trigger == crate::app::Trigger::Key(sym)).map(|k| k.action.clone()).collect();
                for a in bound {
                    match a {
                        Action::CloseWindow(None) => {
                            if let Some(w) = o.windows.get(o.chosen).and_then(|id| self.windows.get(id)) {
                                w.toplevel.close();
                            }
                            return;
                        }
                        Action::FocusColumn(by) => return self.switch_window(by, false),
                        _ => {}
                    }
                }
                return;
            }
        }
        self.switcher_redraw();
    }

    /// Every window, the room's or the monitor's (none: the next of them),
    /// the choice kept if it is still there.
    fn switcher_scope(&mut self, to: Option<Scope>) {
        let Some(o) = self.switcher.open.as_ref() else { return };
        let scope = to.unwrap_or(o.scope.next());
        let was = o.windows.get(o.chosen).copied();
        let app = o.app.clone();
        let windows = self.switcher_list(scope, app.as_deref());
        let chosen = was.and_then(|w| windows.iter().position(|x| *x == w)).unwrap_or(0);
        let o = self.switcher.open.as_mut().expect("open above");
        o.scope = scope;
        o.windows = windows;
        o.chosen = chosen;
        self.switcher.at = chosen as f64;
        self.switcher.at_velocity = 0.0;
        self.switcher_redraw();
    }

    /// The pointer moved: the window it is over chosen.
    pub(crate) fn switcher_moved(&mut self, x: f64, y: f64) {
        let Some(i) = self.switcher_tile_at(x, y) else { return };
        if let Some(o) = self.switcher.open.as_mut()
            && o.chosen != i
        {
            o.chosen = i;
            self.switcher_redraw();
        }
    }

    /// A button while it is shown: a press on a window focuses it, one past
    /// them leaves. Whether it was the switcher's.
    pub(crate) fn switcher_button(&mut self, x: f64, y: f64, pressed: bool) -> bool {
        if !pressed || !self.switcher_shown() {
            return false;
        }
        match self.switcher_tile_at(x, y) {
            Some(i) => {
                if let Some(o) = self.switcher.open.as_mut() {
                    o.chosen = i;
                }
                self.switcher_confirm();
            }
            None => self.switcher_cancel(),
        }
        true
    }

    fn switcher_tile_at(&self, x: f64, y: f64) -> Option<usize> {
        let g = self.switcher_geometry()?;
        if self.head_at(x, y) != g.head {
            return None;
        }
        let (lx, ly) = self.heads[g.head].local(x, y);
        let (lx, ly) = (lx as f32, ly as f32);
        let p = g.plate;
        if lx < p[0] || lx > p[0] + p[2] {
            return None;
        }
        g.tiles.iter().position(|(r, _)| lx >= r[0] - GAP / 2.0 && lx < r[0] + r[2] + GAP / 2.0 && ly >= p[1] && ly < p[1] + p[3])
    }

    /// The light's spring stepped, windows gone taken out: whether it
    /// moves on.
    pub(crate) fn step_switcher(&mut self, now: Instant) -> bool {
        // The one leaving: drawn until its glass has drawn back.
        let mut leaving = false;
        if let Some((o, ..)) = self.switcher.leaving.as_mut() {
            let windows = &self.windows;
            o.windows.retain(|id| windows.get(id).is_some_and(|w| w.mapped));
            o.chosen = o.chosen.min(o.windows.len().saturating_sub(1));
            if o.windows.is_empty() || self.switcher_amounts(now).0 <= 0.0 {
                self.switcher.leaving = None;
                // The frame with it gone drawn on its head too.
                self.layers_dirty = true;
            } else {
                leaving = true;
            }
        }
        // A step from the last frame of this motion: one after a rest
        // stepped from then made the light jump most of its way at once.
        let dt = self.switcher.last.map_or(1.0 / 60.0, |t| now.duration_since(t).as_secs_f64()).min(1.0 / 30.0);
        self.switcher.last = Some(now);
        let Some(o) = self.switcher.open.as_mut() else {
            self.switcher.last = None;
            return leaving;
        };
        let was = o.windows.get(o.chosen).copied();
        let windows = &self.windows;
        o.windows.retain(|id| windows.get(id).is_some_and(|w| w.mapped));
        if o.windows.is_empty() {
            self.switcher_cancel();
            return false;
        }
        if o.windows.get(o.chosen).copied() != was {
            o.chosen = was.and_then(|w| o.windows.iter().position(|x| *x == w)).unwrap_or(o.chosen.min(o.windows.len() - 1));
        }
        if !o.shown {
            self.switcher.last = None;
            return false;
        }
        let target = o.chosen as f64;
        let timing = self.motion.moving;
        crate::overview::spring(&timing, dt, &mut self.switcher.at, &mut self.switcher.at_velocity, target);
        let growing = self.switcher_amounts(now) != (1.0, 1.0);
        if !growing && self.switcher.shown_at.is_some() {
            self.switcher.shown_at = None;
        }
        let moving = self.switcher.at != target || growing;
        if !moving {
            self.switcher.last = None;
        }
        moving
    }

    /// Where each part is, from the windows as they are and the light's
    /// place.
    fn switcher_geometry(&self) -> Option<Geometry> {
        self.geometry_of(self.switcher.open.as_ref().filter(|o| o.shown)?)
    }

    /// The one drawn: shown, or leaving.
    fn switcher_drawn(&self) -> Option<&Open> {
        self.switcher.open.as_ref().filter(|o| o.shown).or(self.switcher.leaving.as_ref().map(|l| &l.0))
    }

    fn geometry_of(&self, o: &Open) -> Option<Geometry> {
        if o.windows.is_empty() {
            return None;
        }
        let head = self.heads.iter().position(|h| Some(h.monitor) == o.monitor).unwrap_or_else(|| self.pointer_head());
        let (w, h) = (self.heads[head].size.0 as f32, self.heads[head].size.1 as f32);
        let c = &self.config.config().switcher;
        // Not taller than the screen leaves room for, with the title.
        let tallest = (c.max_height as f32).min(h - 2.0 * (MARGIN + PAD) - TITLE - TITLE_GAP).max(40.0);
        let sizes: Vec<(f32, f32, Option<f32>)> = o
            .windows
            .iter()
            .map(|id| {
                let win = self.windows.get(id)?;
                if matches!(self.scene.value(win.frame.node, Prop::Present), Some(Value::Bool(false))) {
                    return None;
                }
                let e = self.scene.extent(win.frame.node).filter(|e| e[2] > 1.0 && e[3] > 1.0)?;
                let s = (c.max_scale as f32).min(tallest / e[3]).min((w - 2.0 * (MARGIN + PAD)) / e[2]);
                Some((e[2] * s, e[3] * s, Some(s)))
            })
            .map(|s| s.unwrap_or((TILE.min(tallest), TILE.min(tallest), None)))
            .collect();
        let row_h = sizes.iter().map(|s| s.1).fold(0.0, f32::max);
        let mut xs = Vec::with_capacity(sizes.len());
        let mut x = 0.0;
        for s in &sizes {
            xs.push(x);
            x += s.0 + GAP;
        }
        let total = x - GAP;
        // In the middle; a row too wide follows the light.
        let room = w - 2.0 * (MARGIN + PAD);
        let offset = if total <= room {
            (w - total) / 2.0
        } else {
            let centre = |i: usize| xs[i] + sizes[i].0 / 2.0;
            let at = self.switcher.at.clamp(0.0, (sizes.len() - 1) as f64);
            let (i, f) = (at.floor() as usize, (at - at.floor()) as f32);
            let j = (i + 1).min(sizes.len() - 1);
            let c = centre(i) + (centre(j) - centre(i)) * f;
            (w / 2.0 - c).clamp(w - MARGIN - PAD - total, MARGIN + PAD)
        };
        let top = ((h - row_h) / 2.0 + (TITLE + TITLE_GAP) / 2.0).round();
        let tiles: Vec<([f32; 4], Option<f32>)> = sizes.iter().zip(&xs).map(|((tw, th, s), x)| ([(offset + x).round(), (top + (row_h - th) / 2.0).round(), *tw, *th], *s)).collect();
        let plate_w = total.min(room) + 2.0 * PAD;
        let plate = [((w - plate_w) / 2.0).round(), top - PAD, plate_w, row_h + 2.0 * PAD];
        // The light between the two windows the spring is between.
        let at = self.switcher.at.clamp(0.0, (tiles.len() - 1) as f64);
        let (i, f) = (at.floor() as usize, (at - at.floor()) as f32);
        let j = (i + 1).min(tiles.len() - 1);
        let (a, b) = (tiles[i].0, tiles[j].0);
        let r: [f32; 4] = std::array::from_fn(|k| a[k] + (b[k] - a[k]) * f);
        let lit = [r[0] - LIGHT, r[1] - LIGHT, r[2] + 2.0 * LIGHT, r[3] + 2.0 * LIGHT];
        let scale = tiles[o.chosen.min(tiles.len() - 1)].1.unwrap_or(1.0);
        let lit_radius = self.look.radius * scale + LIGHT;
        let title = [0.0, plate[1] - TITLE_GAP - TITLE, w, TITLE];
        Some(Geometry { head, tiles, plate, lit, lit_radius, title })
    }

    /// The switcher drawn over a head, if it is shown there.
    pub(crate) fn draw_switcher(&mut self, list: &mut DrawList, head: usize) {
        let Some(o) = self.switcher_drawn() else { return };
        let Some(g) = self.geometry_of(o) else { return };
        if g.head != head {
            return;
        }
        let windows = o.windows.clone();
        let chosen = o.chosen;
        let scope = o.scope;
        let app = o.app.is_some();
        let (grown, seen) = self.switcher_amounts(Instant::now());
        let look = self.look;
        let (w, h) = (self.heads[head].size.0 as f32, self.heads[head].size.1 as f32);
        let whole = self.look.radius * self.config.config().switcher.max_scale as f32 + PAD;
        // The glass grows from a round at its middle, in width and height
        // (never scaled: the rim and the radius stay true).
        let full = g.plate;
        let lerp = |a: f32, b: f32| a + (b - a) * grown;
        let (pw, ph) = (lerp(SEED.min(full[2]), full[2]), lerp(SEED.min(full[3]), full[3]));
        let p = [(full[0] + (full[2] - pw) / 2.0).round(), (full[1] + (full[3] - ph) / 2.0).round(), pw.round(), ph.round()];
        let plate_radius = whole.min(p[2] / 2.0).min(p[3] / 2.0);
        if p[2] < 1.0 || p[3] < 1.0 {
            return;
        }
        // The glass, frosted as the shell's.
        let (sigma, filter) = self.shell_glass();
        list.split();
        crate::glass::backdrop(list, [w, h], p, plate_radius, sigma, filter, 0x5717_c400 | head as u64);
        // Its tint and lit rim.
        let mut under = Scene::new(self.fonts.clone());
        let root = under.root();
        let plate = under.create(Kind::Capsule, Role::None);
        set_box(&mut under, plate, p);
        let mut fill = look.ring;
        fill[3] = 0.6;
        let _ = under.set(plate, Prop::Fill, Value::Color(fill), None);
        let _ = under.set(plate, Prop::Radius, Value::Number(plate_radius), None);
        let _ = under.set(plate, Prop::RimAngle, Value::Number(look.ring_angle), None);
        let _ = under.set(plate, Prop::RimTop, Value::Color(look.ring_from), None);
        let _ = under.set(plate, Prop::RimBottom, Value::Color(look.ring_to), None);
        under.set_children(root, &[plate]);
        under.layout(Some(w), Some(h));
        list.split();
        list.append(under.draw_list(1.0));
        if seen <= 0.0 {
            return;
        }
        // What is on the glass, faded in after it begins to grow and out
        // before it draws back; drawn straight once whole.
        let mut on = DrawList::default();
        let list_whole: &mut DrawList = list;
        let list: &mut DrawList = if seen < 1.0 { &mut on } else { &mut *list_whole };
        // The light behind the choice.
        let mut light = Scene::new(self.fonts.clone());
        let root = light.root();
        let lit = light.create(Kind::Capsule, Role::None);
        set_box(&mut light, lit, g.lit);
        let _ = light.set(lit, Prop::Radius, Value::Number(g.lit_radius), None);
        let _ = light.set(lit, Prop::Fill, Value::Color([look.tint[0], look.tint[1], look.tint[2], LIT]), None);
        let _ = light.set(lit, Prop::RimAngle, Value::Number(look.ring_angle), None);
        let _ = light.set(lit, Prop::RimTop, Value::Color(look.ring_from), None);
        let _ = light.set(lit, Prop::RimBottom, Value::Color(look.ring_to), None);
        light.set_children(root, &[lit]);
        light.layout(Some(w), Some(h));
        let mut lit_part = light.draw_list(1.0);
        crate::app::cut_to(&mut lit_part, [p[0], p[1], p[0] + p[2], p[1] + p[3]]);
        list.split();
        list.append(lit_part);
        // The windows, live, cut inside the glass as it is now: a row too
        // wide leaves half its padding free at each end, clear of the
        // round corners.
        let cut = [p[0] + PAD / 2.0, p[1], p[0] + p[2] - PAD / 2.0, p[1] + p[3]];
        let mut icons = Vec::new();
        for (id, (r, scale)) in windows.iter().zip(&g.tiles) {
            let Some(win) = self.windows.get(id) else { continue };
            let node = win.frame.node;
            let Some(s) = scale else {
                icons.push((*id, *r));
                continue;
            };
            let Some(e) = self.scene.extent(node) else { continue };
            let others: std::collections::HashSet<_> = self.stacked.iter().copied().filter(|n| *n != node).collect();
            let mut part = self.scene.draw_list_without(*s, &others).shifted(e[0] * s - r[0], e[1] * s - r[1]);
            crate::app::cut_to(&mut part, cut);
            list.split();
            list.append(part);
        }
        // Over them: the icons of windows with no picture, the choice's
        // icon and title, what is shown if not every window.
        let titled = windows.get(chosen).and_then(|id| self.windows.get(id)).map(|w| w.toplevel.title_and_app());
        let mut files = Vec::new();
        for (id, _) in &icons {
            let app_id = self.windows.get(id).map(|w| w.toplevel.title_and_app().1).unwrap_or_default();
            files.push(self.tab_icon(&app_id));
        }
        let chosen_icon = titled.as_ref().and_then(|(_, a)| self.tab_icon(a));
        let mut over = self.switcher.over.take().unwrap_or_else(|| Scene::new(self.fonts.clone()));
        over.clear();
        let root = over.root();
        let mut nodes = Vec::new();
        for ((_, r), file) in icons.iter().zip(files) {
            let tile = over.create(Kind::Capsule, Role::None);
            set_box(&mut over, tile, *r);
            let _ = over.set(tile, Prop::Radius, Value::Number(look.radius), None);
            let mut fill = look.ring;
            fill[3] = 0.8;
            let _ = over.set(tile, Prop::Fill, Value::Color(fill), None);
            let _ = over.set(tile, Prop::Align, Value::Text("center".into()), None);
            let _ = over.set(tile, Prop::Justify, Value::Text("center".into()), None);
            if let Some(file) = file {
                let icon = over.create(Kind::Image, Role::None);
                let _ = over.set(icon, Prop::Src, Value::Text(file.display().to_string()), None);
                let _ = over.set(icon, Prop::Width, Value::Number(TILE_ICON), None);
                let _ = over.set(icon, Prop::Height, Value::Number(TILE_ICON), None);
                over.append(tile, icon);
            }
            nodes.push(tile);
        }
        if let Some((title, app_id)) = titled {
            let line = over.create(Kind::Box, Role::None);
            set_box(&mut over, line, g.title);
            let _ = over.set(line, Prop::Direction, Value::Text("row".into()), None);
            let _ = over.set(line, Prop::Align, Value::Text("center".into()), None);
            let _ = over.set(line, Prop::Justify, Value::Text("center".into()), None);
            let _ = over.set(line, Prop::Gap, Value::Number(10.0), None);
            if let Some(said) = scope.says().map(str::to_owned).or_else(|| app.then(|| "This program".to_owned())) {
                line_pill(&mut over, line, None, &said, look.ink(QUIET), look);
            }
            // A working window's spinner glyph left out, as its bar does.
            let words = crate::bars::settled(&title).1;
            let words = if words.is_empty() { app_id } else { words.to_owned() };
            line_pill(&mut over, line, chosen_icon.as_deref(), &words, look.ink(1.0), look);
            nodes.push(line);
        }
        over.set_children(root, &nodes);
        // What the decoding threads finished, taken in.
        over.advance(Instant::now(), 1.0);
        over.layout(Some(w), Some(h));
        list.split();
        list.append(over.draw_list(1.0));
        let pending = over.images_pending();
        self.switcher.over = Some(over);
        if seen < 1.0 {
            crate::layers::faded(list_whole, on, seen, [0.0, 0.0, w, h]);
        }
        // An icon still decoding: looked at again on its beat, until shown.
        if let Some(after) = pending
            && !self.switcher.waking
        {
            self.switcher.waking = true;
            let timer = Timer::from_duration(after);
            let _ = self.server.events.insert_source(timer, |_, _, app: &mut App| {
                app.switcher.waking = false;
                app.switcher_redraw();
                TimeoutAction::Drop
            });
        }
    }
}

/// A capsule in the title's line: an icon if there is one, and words.
fn line_pill(s: &mut Scene, line: genoma_scene::NodeId, icon: Option<&std::path::Path>, words: &str, colour: [f32; 4], look: crate::app::Look) {
    let n = s.create(Kind::Capsule, Role::None);
    let _ = s.set(n, Prop::Height, Value::Number(TITLE), None);
    let _ = s.set(n, Prop::MaxWidth, Value::Number(TITLE_WIDTH), None);
    let _ = s.set(n, Prop::PaddingX, Value::Number(18.0), None);
    let _ = s.set(n, Prop::Gap, Value::Number(10.0), None);
    let _ = s.set(n, Prop::Direction, Value::Text("row".into()), None);
    let _ = s.set(n, Prop::Align, Value::Text("center".into()), None);
    let _ = s.set(n, Prop::Justify, Value::Text("center".into()), None);
    let _ = s.set(n, Prop::Radius, Value::Number(TITLE / 2.0), None);
    let mut fill = look.ring;
    fill[3] = 0.9;
    let _ = s.set(n, Prop::Fill, Value::Color(fill), None);
    let _ = s.set(n, Prop::RimAngle, Value::Number(look.ring_angle), None);
    let _ = s.set(n, Prop::RimTop, Value::Color(look.ring_from), None);
    let _ = s.set(n, Prop::RimBottom, Value::Color(look.ring_to), None);
    if let Some(file) = icon {
        let i = s.create(Kind::Image, Role::None);
        let _ = s.set(i, Prop::Src, Value::Text(file.display().to_string()), None);
        let _ = s.set(i, Prop::Width, Value::Number(ICON), None);
        let _ = s.set(i, Prop::Height, Value::Number(ICON), None);
        s.append(n, i);
    }
    let t = s.create(Kind::Text, Role::None);
    let _ = s.set(t, Prop::Text, Value::Text(words.to_owned()), None);
    let _ = s.set(t, Prop::Font, Value::Text(EXPRESSIVE.into()), None);
    let _ = s.set(t, Prop::FontSize, Value::Number(TITLE_TEXT), None);
    let _ = s.set(t, Prop::Color, Value::Color(colour), None);
    let _ = s.set(t, Prop::Ellipsize, Value::Text("end".into()), None);
    s.append(n, t);
    s.append(line, n);
}

/// A node placed at a rectangle of its parent's corner.
fn set_box(s: &mut Scene, n: genoma_scene::NodeId, r: [f32; 4]) {
    let _ = s.set(n, Prop::Overlay, Value::Bool(true), None);
    let _ = s.set(n, Prop::Attach, Value::Text("corner".into()), None);
    for (p, v) in [(Prop::OffsetX, r[0]), (Prop::OffsetY, r[1]), (Prop::Width, r[2]), (Prop::Height, r[3])] {
        let _ = s.set(n, p, Value::Number(v), None);
    }
}

#[cfg(test)]
mod tests {
    use super::Scope;

    #[test]
    fn s_goes_through_every_scope_and_back() {
        let mut s = Scope::All;
        let mut seen = vec![s];
        for _ in 0..3 {
            s = s.next();
            seen.push(s);
        }
        assert_eq!(seen, vec![Scope::All, Scope::Room, Scope::Monitor, Scope::All]);
        assert_eq!(Scope::All.says(), None);
    }
}
