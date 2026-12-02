//! The overview (Mod+Tab, or the pointer in a screen's top left corner):
//! every room of each monitor seen at once, its windows in it, the far end
//! of the zoom the map will have (plan, phase 8).
//!
//! The windows are not moved for it: each head draws the scene of windows
//! through a lens (`screen = local · z + t`), drawn back on the moving
//! spring until its line of rooms fits, each room a plate with Bioma's
//! corners, its windows cut to it. The bars stay where they are, and
//! answer.
//!
//! In it the pointer reaches no window: the window under it is lit; a
//! click focuses it and leaves; a window dragged to another room is sent
//! there; a click on a room shows it and leaves. Each window has a number,
//! and its key focuses it; letters typed find a window by its title or
//! program, the others dimmed. Leaving by a key focuses the window under
//! the pointer and brings the pointer onto it where it was, so a file
//! dragged in from a window lands where it is let go — released over a
//! window in the overview, it is dropped there.

use std::time::Instant;

use genoma_render::DrawList;
use genoma_scene::{Kind, Prop, Role, Scene, Value};
use smithay::input::keyboard::Keysym;
use stroma_space::{RoomId, WindowId};

use crate::App;

/// How far a press on a window moves before it drags it, logical units.
const DRAG: f64 = 6.0;
/// The nearest the overview stays: niri's.
const ZOOM: f32 = 0.5;
/// Of a screen, what the line of rooms may cover.
const FIT: f32 = 0.9;

#[derive(Default)]
pub struct Overview {
    /// Asked for: open, or leaving.
    pub open: bool,
    /// 0 at rest, 1 drawn all the way back, on the moving spring.
    pub amount: f64,
    velocity: f64,
    last: Option<Instant>,
    /// The window under the pointer, lit.
    pub hovered: Option<WindowId>,
    press: Option<Press>,
    /// What has been typed to find a window.
    pub query: String,
    /// A client's drag of data under way (crate::server).
    pub dragging_data: bool,
    /// The pointer is in a hot corner: staying there does nothing more.
    cornered: bool,
}

struct Press {
    window: Option<WindowId>,
    at: (f64, f64),
    /// The pointer's place in the window's frame, scene units.
    grab: (f32, f32),
    dragged: bool,
}

/// How a head's windows are drawn: a point of the head's own coordinates,
/// as the camera shows it at rest, is drawn at `local · z + t`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lens {
    pub z: f32,
    pub t: (f32, f32),
}

impl Lens {
    pub const NONE: Lens = Lens { z: 1.0, t: (0.0, 0.0) };

    pub fn is_none(&self) -> bool {
        *self == Lens::NONE
    }

    fn screen(&self, r: [f32; 4]) -> [f32; 4] {
        [r[0] * self.z + self.t.0, r[1] * self.z + self.t.1, r[2] * self.z, r[3] * self.z]
    }

    fn local(&self, x: f32, y: f32) -> (f32, f32) {
        ((x - self.t.0) / self.z, (y - self.t.1) / self.z)
    }
}

fn inside(r: [f32; 4], x: f32, y: f32) -> bool {
    x >= r[0] && y >= r[1] && x < r[0] + r[2] && y < r[1] + r[3]
}

impl App {
    /// A head's rooms, in its own coordinates as its camera shows them at
    /// rest: x, y, width, height.
    fn rooms_on(&self, head: usize) -> Vec<(RoomId, [f32; 4])> {
        let view = self.view(head);
        let Some(m) = self.space.monitor(self.heads[head].monitor) else { return Vec::new() };
        m.rooms()
            .iter()
            .filter_map(|r| {
                let rect = self.space.room_rect(*r)?;
                Some((*r, [(rect.x - view.x) as f32, (rect.y - view.y) as f32, rect.w as f32, rect.h as f32]))
            })
            .collect()
    }

    /// How a head's windows are drawn now: at rest as they are; in the
    /// overview drawn back until its line of rooms fits, centred.
    pub fn lens(&self, head: usize) -> Lens {
        let s = self.overview.amount as f32;
        if s <= 0.0 {
            return Lens::NONE;
        }
        let rooms = self.rooms_on(head);
        if rooms.is_empty() {
            return Lens::NONE;
        }
        let (w, h) = (self.heads[head].size.0 as f32, self.heads[head].size.1 as f32);
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for (_, r) in &rooms {
            (x0, y0) = (x0.min(r[0]), y0.min(r[1]));
            (x1, y1) = (x1.max(r[0] + r[2]), y1.max(r[1] + r[3]));
        }
        let z = ZOOM.min(FIT * w / (x1 - x0).max(1.0)).min(FIT * h / (y1 - y0).max(1.0));
        let t = (w / 2.0 - (x0 + x1) / 2.0 * z, h / 2.0 - (y0 + y1) / 2.0 * z);
        Lens { z: 1.0 + (z - 1.0) * s, t: (t.0 * s, t.1 * s) }
    }

    /// A head's rooms as the overview draws them, on its screen.
    fn plates(&self, head: usize) -> Vec<(RoomId, [f32; 4])> {
        let lens = self.lens(head);
        self.rooms_on(head).into_iter().map(|(r, rect)| (r, lens.screen(rect))).collect()
    }

    /// The room drawn at a point of a head's screen.
    fn room_at(&self, head: usize, x: f64, y: f64) -> Option<RoomId> {
        self.plates(head).into_iter().find(|(_, r)| inside(*r, x as f32, y as f32)).map(|(id, _)| id)
    }

    /// The window drawn at a point of a head's screen: the topmost whose
    /// frame is there, inside its room's plate.
    fn window_at(&self, head: usize, x: f64, y: f64) -> Option<WindowId> {
        let room = self.room_at(head, x, y)?;
        let lens = self.lens(head);
        let o = self.heads[head].origin;
        let (lx, ly) = lens.local(x as f32, y as f32);
        let (px, py) = (lx + o.0, ly + o.1);
        let mut best: Option<(usize, WindowId)> = None;
        for (id, w) in &self.windows {
            if !w.mapped || self.space.room_of(*id) != Some(room) {
                continue;
            }
            let Some(e) = self.scene.extent(w.frame.node) else { continue };
            if !inside(e, px, py) {
                continue;
            }
            let rank = self.stacked.iter().position(|n| *n == w.frame.node).unwrap_or(0);
            if best.is_none_or(|(r, _)| rank >= r) {
                best = Some((rank, *id));
            }
        }
        best.map(|(_, id)| id)
    }

    /// The windows with a number, in order: monitor by monitor, room by
    /// room, as each room lists them; only those the query finds.
    fn numbered(&self) -> Vec<WindowId> {
        let mut out = Vec::new();
        for h in &self.heads {
            let Some(m) = self.space.monitor(h.monitor) else { continue };
            for r in m.rooms() {
                let Some(room) = self.space.room(*r) else { continue };
                out.extend(room.windows().filter(|id| self.windows.get(id).is_some_and(|w| w.mapped) && self.found(*id)));
            }
        }
        out
    }

    /// Whether the query finds a window: in its title or its program's id,
    /// whatever the case. Everything, with no query.
    fn found(&self, id: WindowId) -> bool {
        if self.overview.query.is_empty() {
            return true;
        }
        let Some(w) = self.windows.get(&id) else { return false };
        let (title, app_id) = self.title_of(w.toplevel.wl_surface());
        let q = self.overview.query.to_lowercase();
        title.to_lowercase().contains(&q) || app_id.to_lowercase().contains(&q)
    }

    /// The windows the query does not find dimmed, the others whole.
    fn dim_unfound(&mut self) {
        let ids: Vec<WindowId> = self.windows.keys().copied().collect();
        for id in ids {
            let on = !self.overview.open || self.found(id);
            let node = self.windows[&id].frame.node;
            let _ = self.scene.set(node, Prop::Opacity, Value::Number(if on { 1.0 } else { 0.3 }), None);
        }
        self.backend.redraw();
    }

    // Opening and leaving.

    pub(crate) fn toggle_overview(&mut self) {
        if self.overview.open {
            let hovered = self.overview.hovered;
            self.leave_overview(hovered, true);
        } else {
            self.open_overview();
        }
    }

    fn open_overview(&mut self) {
        if self.lock.is_locked() || self.overview.open {
            return;
        }
        self.overview.open = true;
        self.overview.query.clear();
        self.overview.press = None;
        log::info!("overview");
        // The pointer leaves the window it was over: the overview is not
        // the windows'.
        let (x, y) = self.pointer;
        let time = self.start.elapsed().as_millis() as u32;
        self.pointer_moved(x, y, time);
        self.backend.redraw();
    }

    /// Back from the overview, `to` focused if a window is chosen. When the
    /// pointer is over it (`follow`), it is brought onto the window where
    /// it was on it, once the window is back in its place.
    fn leave_overview(&mut self, to: Option<WindowId>, follow: bool) {
        if !self.overview.open {
            return;
        }
        // Where the pointer is on the chosen window, as a share of it.
        let share = to.filter(|id| follow && self.overview.hovered == Some(*id)).and_then(|id| {
            let head = self.pointer_head();
            let lens = self.lens(head);
            let o = self.heads[head].origin;
            let e = self.scene.extent(self.windows.get(&id)?.frame.node)?;
            let (lx, ly) = self.heads[head].local(self.pointer.0, self.pointer.1);
            let (px, py) = lens.local(lx as f32, ly as f32);
            Some((((px + o.0 - e[0]) / e[2].max(1.0)).clamp(0.0, 1.0), ((py + o.1 - e[1]) / e[3].max(1.0)).clamp(0.0, 1.0)))
        });
        self.overview.open = false;
        self.overview.press = None;
        self.overview.hovered = None;
        self.overview.query.clear();
        self.dim_unfound();
        if let Some(id) = to {
            self.space.focus(id);
            self.layer_keys = None;
            self.focus_keyboard();
        }
        self.arrange();
        if let (Some(id), Some((sx, sy))) = (to, share)
            && let Some(r) = self.space.arrange().into_iter().find(|p| p.window == id).map(|p| p.rect)
        {
            let head = self.head_of_window(id);
            let (view, at) = (self.view(head), self.heads[head].at);
            let x = r.x - view.x + r.w * f64::from(sx) + f64::from(at.0);
            let y = r.y - view.y + r.h * f64::from(sy) + f64::from(at.1);
            let time = self.start.elapsed().as_millis() as u32;
            self.pointer_moved(x.round(), y.round(), time);
        } else if to.is_some() && self.config.config().input.warp {
            // Chosen by a key: the pointer comes along, as it does when a
            // key moves the focus.
            self.warp_to_focus();
        } else {
            let (x, y) = self.pointer;
            let time = self.start.elapsed().as_millis() as u32;
            self.pointer_moved(x, y, time);
        }
        log::info!("overview left");
        self.backend.redraw();
    }

    /// The overview's spring a step on: whether it still moves.
    pub(crate) fn step_overview(&mut self, now: Instant) -> bool {
        let target = if self.overview.open { 1.0 } else { 0.0 };
        let timing = self.motion.moving;
        let ov = &mut self.overview;
        if ov.amount == target && ov.velocity == 0.0 {
            ov.last = None;
            return false;
        }
        let dt = ov.last.map_or(1.0 / 60.0, |l| now.duration_since(l).as_secs_f64()).min(1.0 / 30.0);
        ov.last = Some(now);
        match timing.spring {
            Some(sp) => {
                let steps = ((dt * 480.0).ceil() as usize).clamp(1, 64);
                let h = dt / steps as f64;
                for _ in 0..steps {
                    let force = -sp.stiffness * (ov.amount - target) - sp.damping * ov.velocity;
                    ov.velocity += force / sp.mass.max(1e-3) * h;
                    ov.amount += ov.velocity * h;
                }
            }
            None => {
                let step = if timing.duration > 0.0 { dt / timing.duration } else { 1.0 };
                ov.amount = if target > ov.amount { (ov.amount + step).min(target) } else { (ov.amount - step).max(target) };
                ov.velocity = 0.0;
            }
        }
        if (ov.amount - target).abs() < 1e-3 && ov.velocity.abs() < 1e-2 {
            ov.amount = target;
            ov.velocity = 0.0;
        }
        true
    }

    // Input.

    /// The pointer in the top left corner of a screen opens the overview,
    /// once for each time it gets there.
    /// Not over a fullscreen window: a game holding the pointer in its
    /// corner would open it.
    pub(crate) fn hot_corner(&mut self, lx: f64, ly: f64) {
        let there = lx < 1.0 && ly < 1.0 && !self.fullscreen_on(self.pointer_head());
        if there && !self.overview.cornered && !self.lock.is_locked() {
            self.overview.cornered = true;
            self.open_overview();
        } else if !there {
            self.overview.cornered = false;
        }
    }

    /// The pointer moved in the overview: the window under it lit, the one
    /// pressed dragged along.
    pub(crate) fn overview_moved(&mut self, x: f64, y: f64) {
        let head = self.head_at(x, y);
        let (lx, ly) = self.heads[head].local(x, y);
        if let Some(p) = self.overview.press.as_mut()
            && !p.dragged
            && ((x - p.at.0).powi(2) + (y - p.at.1).powi(2)).sqrt() > DRAG
        {
            p.dragged = true;
        }
        if let Some(Press { window: Some(id), grab, dragged: true, .. }) = self.overview.press {
            // It follows the pointer, on the head the pointer is on.
            let lens = self.lens(head);
            let o = self.heads[head].origin;
            let (px, py) = lens.local(lx as f32, ly as f32);
            if let Some(w) = self.windows.get_mut(&id) {
                w.origin = Some(o);
                let n = w.frame.node;
                let _ = self.scene.set(n, Prop::OffsetX, Value::Number(px + o.0 - grab.0), None);
                let _ = self.scene.set(n, Prop::OffsetY, Value::Number(py + o.1 - grab.1), None);
            }
            self.backend.redraw();
            return;
        }
        let hovered = self.window_at(head, lx, ly);
        if hovered != self.overview.hovered {
            self.overview.hovered = hovered;
            self.relight();
        }
    }

    /// A press or a release in the overview, not on a bar: whether it was
    /// the overview's.
    pub(crate) fn overview_button(&mut self, x: f64, y: f64, pressed: bool) -> bool {
        let head = self.head_at(x, y);
        let (lx, ly) = self.heads[head].local(x, y);
        if pressed {
            let window = self.window_at(head, lx, ly);
            let grab = window
                .and_then(|id| {
                    let lens = self.lens(head);
                    let o = self.heads[head].origin;
                    let e = self.scene.extent(self.windows.get(&id)?.frame.node)?;
                    let (px, py) = lens.local(lx as f32, ly as f32);
                    Some((px + o.0 - e[0], py + o.1 - e[1]))
                })
                .unwrap_or((0.0, 0.0));
            self.overview.press = Some(Press { window, at: (x, y), grab, dragged: false });
            return true;
        }
        let Some(press) = self.overview.press.take() else { return false };
        match press {
            // Dragged to a room: sent there, the overview kept.
            Press { window: Some(id), dragged: true, .. } => {
                if let Some(room) = self.room_at(head, lx, ly) {
                    self.space.send_window_to(id, room);
                    self.focus_keyboard();
                }
                self.arrange();
                self.overview.hovered = self.window_at(head, lx, ly);
                self.relight();
            }
            Press { window: Some(id), .. } => self.leave_overview(Some(id), true),
            Press { window: None, .. } => {
                if let Some(room) = self.room_at(head, lx, ly) {
                    self.space.show_room(room);
                    self.focus_keyboard();
                }
                self.leave_overview(None, false);
            }
        }
        true
    }

    /// A data drag let go in the overview: the overview leaves onto the
    /// window under the pointer, so the drop lands there.
    pub(crate) fn overview_drop(&mut self) {
        let hovered = self.overview.hovered;
        self.leave_overview(hovered, true);
    }

    /// A key in the overview, when no bind took it: Escape and Return
    /// leave, a number focuses its window, letters find one.
    pub(crate) fn overview_key(&mut self, sym: Keysym) {
        let hovered = self.overview.hovered;
        match sym {
            Keysym::Escape => self.leave_overview(hovered, true),
            Keysym::Return | Keysym::KP_Enter => {
                let first = if self.overview.query.is_empty() { None } else { self.numbered().first().copied() };
                match first {
                    Some(id) => self.leave_overview(Some(id), false),
                    None => self.leave_overview(hovered, true),
                }
            }
            Keysym::BackSpace => {
                self.overview.query.pop();
                self.dim_unfound();
            }
            _ => {
                let Some(c) = sym.key_char() else { return };
                if let Some(n) = c.to_digit(10).filter(|n| *n > 0) {
                    if let Some(id) = self.numbered().get(n as usize - 1).copied() {
                        self.leave_overview(Some(id), false);
                    }
                } else if !c.is_control() {
                    self.overview.query.push(c);
                    self.dim_unfound();
                }
            }
        }
    }

    // Drawing.

    /// A head through the overview's lens: its rooms' plates, the scene of
    /// windows drawn back and cut to each room, the windows' numbers and
    /// what is typed over them.
    pub(crate) fn draw_overview(&mut self, list: &mut DrawList, head: usize, scene: &DrawList, lens: Lens) {
        let (w, h) = (self.heads[head].size.0 as f32, self.heads[head].size.1 as f32);
        let o = self.heads[head].origin;
        let plates = self.plates(head);
        let shown = self.space.active_room(self.heads[head].monitor);
        let look = self.look;
        // The plates, under the windows.
        let mut under = Scene::new(self.fonts.clone());
        let root = under.root();
        let mut nodes = Vec::new();
        for (room, r) in &plates {
            let n = under.create(Kind::Capsule, Role::None);
            set_box(&mut under, n, *r);
            let _ = under.set(n, Prop::Radius, Value::Number(look.radius), None);
            let mut fill = look.ring;
            fill[3] = 0.55;
            let _ = under.set(n, Prop::Fill, Value::Color(fill), None);
            let lit = Some(*room) == shown;
            let _ = under.set(n, Prop::RimAngle, Value::Number(look.ring_angle), None);
            let _ = under.set(n, Prop::RimTop, Value::Color(if lit { look.ring_from } else { look.ring_to }), None);
            let _ = under.set(n, Prop::RimBottom, Value::Color(look.ring_to), None);
            nodes.push(n);
        }
        under.set_children(root, &nodes);
        under.layout(Some(w), Some(h));
        list.split();
        list.append(under.draw_list(1.0));
        // Each room's windows, cut to it.
        let shift = (o.0 * lens.z - lens.t.0, o.1 * lens.z - lens.t.1);
        for (_, r) in &plates {
            let cut = [r[0].max(0.0), r[1].max(0.0), (r[0] + r[2]).min(w), (r[1] + r[3]).min(h)];
            if cut[0] >= cut[2] || cut[1] >= cut[3] {
                continue;
            }
            let mut part = scene.clone().shifted(shift.0, shift.1);
            crate::app::cut_to(&mut part, cut);
            list.split();
            list.append(part);
        }
        // The numbers, and what is typed.
        let mut over = Scene::new(self.fonts.clone());
        let root = over.root();
        let mut nodes = Vec::new();
        if self.overview.open {
            for (i, id) in self.numbered().into_iter().enumerate().take(9) {
                if self.head_of_window(id) != head {
                    continue;
                }
                let Some(e) = self.windows.get(&id).and_then(|w| self.scene.extent(w.frame.node)) else { continue };
                let corner = lens.screen([e[0] - o.0, e[1] - o.1, e[2], e[3]]);
                if !plates.iter().any(|(_, p)| inside(*p, corner[0] + 1.0, corner[1] + 1.0)) {
                    continue;
                }
                nodes.push(badge(&mut over, &(i + 1).to_string(), [corner[0] + 10.0, corner[1] + 10.0], look));
            }
            if !self.overview.query.is_empty() {
                let text = format!("find  {}", self.overview.query);
                let n = badge(&mut over, &text, [0.0, 0.0], look);
                let _ = over.set(n, Prop::Attach, Value::Text("center".into()), None);
                let _ = over.set(n, Prop::OffsetX, Value::Number(0.0), None);
                let _ = over.set(n, Prop::OffsetY, Value::Number(-(h / 2.0 - 48.0)), None);
                nodes.push(n);
            }
        }
        over.set_children(root, &nodes);
        over.layout(Some(w), Some(h));
        list.split();
        list.append(over.draw_list(1.0));
    }
}

/// A node placed at a rectangle of its parent's corner.
fn set_box(s: &mut Scene, n: genoma_scene::NodeId, r: [f32; 4]) {
    let _ = s.set(n, Prop::Overlay, Value::Bool(true), None);
    let _ = s.set(n, Prop::Attach, Value::Text("corner".into()), None);
    for (p, v) in [(Prop::OffsetX, r[0]), (Prop::OffsetY, r[1]), (Prop::Width, r[2]), (Prop::Height, r[3])] {
        let _ = s.set(n, p, Value::Number(v), None);
    }
}

/// A capsule holding a line of text, its corner at `at`: a window's number,
/// what is typed.
fn badge(s: &mut Scene, text: &str, at: [f32; 2], look: crate::app::Look) -> genoma_scene::NodeId {
    let n = s.create(Kind::Capsule, Role::None);
    let _ = s.set(n, Prop::Overlay, Value::Bool(true), None);
    let _ = s.set(n, Prop::Attach, Value::Text("corner".into()), None);
    let _ = s.set(n, Prop::OffsetX, Value::Number(at[0]), None);
    let _ = s.set(n, Prop::OffsetY, Value::Number(at[1]), None);
    let _ = s.set(n, Prop::Height, Value::Number(30.0), None);
    let _ = s.set(n, Prop::PaddingX, Value::Number(11.0), None);
    let _ = s.set(n, Prop::Align, Value::Text("center".into()), None);
    let _ = s.set(n, Prop::Justify, Value::Text("center".into()), None);
    let mut fill = look.ring;
    fill[3] = 0.9;
    let _ = s.set(n, Prop::Fill, Value::Color(fill), None);
    let _ = s.set(n, Prop::RimAngle, Value::Number(look.ring_angle), None);
    let _ = s.set(n, Prop::RimTop, Value::Color(look.ring_from), None);
    let _ = s.set(n, Prop::RimBottom, Value::Color(look.ring_to), None);
    let t = s.create(Kind::Text, Role::None);
    let _ = s.set(t, Prop::Text, Value::Text(text.to_owned()), None);
    let _ = s.set(t, Prop::FontSize, Value::Number(15.0), None);
    let _ = s.set(t, Prop::Color, Value::Color([0.92, 0.95, 0.90, 1.0]), None);
    s.append(n, t);
    n
}
