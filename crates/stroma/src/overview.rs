//! The overview (Mod+Tab, or the pointer in a screen's top left corner):
//! every room of each monitor seen at once, its windows in it, the far end
//! of the zoom the map will have (plan, phase 8).
//!
//! The windows are not moved for it: each head draws the scene of windows
//! through a lens (`screen = local · z + t`), drawn back on the moving
//! spring to niri's distance (the wheel draws it further back, until its
//! line of rooms fits), each room a plate with Bioma's corners, its
//! windows whole over it, as niri draws them. The bars stay where they
//! are, and answer.
//!
//! In it the pointer reaches no window: the window under it is lit; a
//! click focuses it and leaves; a window dragged to another room is sent
//! there; a click on a room shows it and leaves. The scratchpad that holds
//! windows comes in beside the rooms at their size, a quarter of the
//! screen; a click on its window shows it there. The wallpaper frosts as
//! the overview comes, and what stands on it (Bioma's organisms) leaves.
//! Each window has a number,
//! and its key focuses it; letters typed find a window by its title or
//! program, the others dimmed. Leaving by a key focuses the window under
//! the pointer and brings the pointer onto it where it was, so a file
//! dragged in from a window lands where it is let go — released over a
//! window in the overview, it is dropped there. A file held still over a
//! window for a second leaves the overview onto it, the drag still going,
//! and held near a screen's edge it moves the map's camera as a window
//! dragged does, so the window it is for can be reached.
//!
//! Zoomed on it is the map (plan, phase 8): from a room the whole screen to
//! every room, its camera moved only when asked (a drag on nothing, the
//! arrows, a window dragged to the edge, the focus out of view), the rooms'
//! borders lit by a window dragged as it nears them.

use std::time::Instant;

use genoma_render::DrawList;
use genoma_scene::{Kind, Prop, Role, Scene, Value};
use smithay::input::keyboard::Keysym;
use stroma_config::Corner;
use stroma_space::{Axis, RoomId, WindowId};

use crate::App;

/// How far a press on a window moves before it drags it, logical units.
const DRAG: f64 = 6.0;
/// How near the overview opens: niri's.
pub(crate) const ZOOM: f32 = 0.5;
/// Of a screen, what the line of rooms may cover; drawn back no further
/// than it does.
const FIT: f32 = 0.9;
/// How much further back a notch of the wheel draws the overview.
const NOTCH: f64 = 1.3;
/// A window dragged this near a screen's edge, logical units, moves the
/// camera that way, this fast at the edge (units of the screen a second).
const EDGE: f64 = 56.0;
const EDGE_SPEED: f64 = 1400.0;
/// A drag of data held this long over a window leaves the overview onto
/// it (Akusen 2026-12-17), moving no further than `STILL`, logical units.
const DWELL: std::time::Duration = std::time::Duration::from_secs(1);
const STILL: f64 = 10.0;
/// How deep the theme's primary washes a window a file is held over: the
/// window still shows through (Akusen 2026-12-17: a fill, not a ring).
const DWELL_WASH: f32 = 0.3;
/// A room's border lights as a dragged window comes within this of it,
/// screen units: the nearer, the brighter.
const REACH: f32 = 320.0;
/// The arrows move the map's camera by this much of the screen.
const ARROW: f64 = 0.25;
/// How steeply the organisms come back as the overview leaves: they are
/// `1 - amount^RETURN` there.
const RETURN: i32 = 3;
/// How much of the theme's background a room's plate holds, and the
/// plate of the room its monitor shows.
const PLATE: f32 = 0.4;
const PLATE_SHOWN: f32 = 0.7;
/// The bare line between two zones of a room unfolded: how thick, logical
/// units, and how much of the theme's primary it holds.
const ZONE_LINE: f32 = 1.5;
const ZONE_LINE_ALPHA: f32 = 0.6;
/// The wallpaper's frost in the overview, physical pixels.
pub const FROST: f32 = 28.0;
/// The field of what is typed: its size and its text's, logical units.
const FIELD: (f32, f32) = (460.0, 56.0);
const FIELD_TEXT: f32 = 16.0;
const FIELD_ICON: f32 = 17.0;
/// What the field says while a source to share is chosen.
const PICK: &str = "Share a window, a room, or the screen around them";
/// The face Bioma's launcher speaks in.
const EXPRESSIVE: &str = "IBM Plex Serif";

#[derive(Default)]
pub struct Overview {
    /// Asked for: open, or leaving.
    pub open: bool,
    /// 0 at rest, 1 drawn all the way back, on the moving spring.
    pub amount: f64,
    /// How far it is drawn back by the fingers (crate::gestures).
    pub(crate) held: Option<f64>,
    velocity: f64,
    last: Option<Instant>,
    /// The window under the pointer, lit.
    pub hovered: Option<WindowId>,
    press: Option<Press>,
    /// What has been typed to find a window.
    pub query: String,
    /// A client's drag of data under way (crate::server).
    pub dragging_data: bool,
    /// A drag of data held over a window: which, where the pointer was,
    /// since when; and whether a timer is waiting on it.
    dwell: Option<(WindowId, (f64, f64), Instant)>,
    dwell_timer: bool,
    /// A drag of data has been away from the screen's edges since the
    /// overview opened: only then do the edges move the camera for it (a
    /// hot corner opened it with the pointer on two of them).
    edge_armed: bool,
    /// Where the pointer was as the overview opened, until it has moved
    /// from there: a file held over a window counts only from a pointer
    /// moved in the overview, not one that happened to be over a window
    /// as it opened.
    opened_at: Option<(f64, f64)>,
    /// The pointer is in a hot corner: staying there does nothing more.
    cornered: bool,
    /// 0 without a query, 1 with its field whole, on the moving spring.
    field: f64,
    field_velocity: f64,
    /// How far what stands on the wallpaper (Bioma's organisms) has left:
    /// gone quickly as the overview comes, back as it leaves.
    pub bare: f64,
    bare_velocity: f64,
    /// How much further back than niri's the overview is drawn (1 is
    /// niri's), asked for by the wheel; and where it is, on the moving
    /// spring.
    far: f64,
    far_now: f64,
    far_velocity: f64,
    /// Each room's plate as drawn, on the moving spring: rooms that come
    /// grow into their place, rooms that go shrink out of theirs, and the
    /// others slide where the line puts them, as the windows do.
    plates: std::collections::HashMap<RoomId, Plate>,
    /// The map's camera moved by hand, each monitor's: how far, on the
    /// plane, from where the overview would look. Only when asked: a drag
    /// on nothing, the arrows, a window dragged to the screen's edge.
    pan: std::collections::HashMap<stroma_space::MonitorId, (f64, f64)>,
    /// Where the camera is drawn, on the moving spring toward `pan`: x, y
    /// and their velocities. A drag and a window at the edge move both.
    pan_drawn: std::collections::HashMap<stroma_space::MonitorId, [f64; 4]>,
    /// A drag on nothing moving the camera: where the pointer was.
    panning: Option<(f64, f64)>,
    /// The camera drawn somewhere new at once since the last frame: the
    /// next is wanted on every head of it, as a spring's step is (a drag
    /// on nothing moved it, and no frame came until something else asked:
    /// Akusen 2026-12-14, "very jerky").
    snapped: bool,
    /// When a window held at a screen's edge last moved the camera.
    edge_last: Option<Instant>,
    /// The window in focus the camera last saw: when the focus goes to
    /// another out of view, the camera brings it in.
    seen_focus: Option<WindowId>,
    /// The room each monitor showed when the camera last looked: another
    /// one shown is in the middle, wherever the map had been moved.
    seen_rooms: std::collections::HashMap<stroma_space::MonitorId, RoomId>,
}

impl Overview {
    /// How many times further back than niri's it is drawn.
    pub(crate) fn far(&self) -> f64 {
        self.far
    }
}

/// A room's plate in motion: its rectangle on the plane (x, y, w, h) and
/// how present it is (0 to 1), each with its velocity.
struct Plate {
    monitor: stroma_space::MonitorId,
    rect: [f64; 4],
    rect_velocity: [f64; 4],
    present: f64,
    present_velocity: f64,
    /// The room is gone: drawn while it shrinks out, then forgotten.
    gone: bool,
}

struct Press {
    window: Option<WindowId>,
    at: (f64, f64),
    /// The pointer's place in the window's frame, scene units.
    grab: (f32, f32),
    /// A floating window's: the pointer's place in its rectangle, layout
    /// units, so it is let go with that point under the pointer.
    held: Option<stroma_space::Point>,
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
        // Where the windows are drawn now: the plates move with them.
        self.rooms_seen_from(head, self.drawn_view(head))
    }

    fn rooms_seen_from(&self, head: usize, view: stroma_space::Point) -> Vec<(RoomId, [f32; 4])> {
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
        let Some(full) = self.drawn_back(head) else { return Lens::NONE };
        Lens { z: 1.0 + (full.z - 1.0) * s, t: (full.t.0 * s, full.t.1 * s) }
    }

    /// A head's lens with the overview all the way open: niri's distance,
    /// or further back as the wheel asked, never past where its whole line
    /// of rooms fits. The room it shows in the middle, the line kept from
    /// leaving more of the screen empty than a fitted line would.
    pub(crate) fn drawn_back(&self, head: usize) -> Option<Lens> {
        let pan = self.overview.pan_drawn.get(&self.heads[head].monitor).copied().unwrap_or_default();
        self.drawn_back_to(head, &self.rooms_on(head), self.overview.far_now, (pan[0], pan[1]))
    }

    /// The same, where everything on its way comes to rest.
    fn drawn_back_at_rest(&self, head: usize) -> Option<Lens> {
        let pan = self.overview.pan.get(&self.heads[head].monitor).copied().unwrap_or_default();
        self.drawn_back_to(head, &self.rooms_seen_from(head, self.view(head)), self.overview.far, pan)
    }

    fn drawn_back_to(&self, head: usize, rooms: &[(RoomId, [f32; 4])], far: f64, pan: (f64, f64)) -> Option<Lens> {
        if rooms.is_empty() {
            return None;
        }
        let (w, h) = (self.heads[head].size.0 as f32, self.heads[head].size.1 as f32);
        let (x0, y0, x1, y1) = line_of(rooms);
        let fit = fit_zoom(w, h, (x0, y0, x1, y1));
        // Never nearer than niri's: nearer is the way out, the overview's
        // own leaving (Akusen 2026-12-14).
        let z = (ZOOM / far.max(1.0) as f32).max(fit).min(1.0);
        // The room shown is at the head's own corner, its whole screen: in
        // the middle at niri's distance, as niri has it (the wheel brings
        // each room there). Drawn further back, the line comes to the
        // middle instead, kept from leaving more of the screen empty than
        // a fitted line would, as far as the wheel has drawn it back.
        let back = if fit < ZOOM { ((ZOOM - z) / (ZOOM - fit)).clamp(0.0, 1.0) } else { 0.0 };
        let along = |length: f32, lo: f32, hi: f32| {
            let half = length * FIT / 2.0 / z;
            let line = if hi - lo <= 2.0 * half { (lo + hi) / 2.0 } else { (length / 2.0).clamp(lo + half, hi - half) };
            length / 2.0 + (line - length / 2.0) * back
        };
        let (cx, cy) = (along(w, x0, x1), along(h, y0, y1));
        let (cx, cy) = (cx + pan.0 as f32, cy + pan.1 as f32);
        Some(Lens { z, t: (w / 2.0 - cx * z, h / 2.0 - cy * z) })
    }

    /// The furthest back a head's overview is ever drawn: where its line
    /// of rooms fits (never nearer than niri's).
    pub(crate) fn farthest_zoom(&self, head: usize) -> Option<f32> {
        let rooms = self.rooms_on(head);
        (!rooms.is_empty()).then(|| {
            let (w, h) = (self.heads[head].size.0 as f32, self.heads[head].size.1 as f32);
            fit_zoom(w, h, line_of(&rooms))
        })
    }

    /// How many notches of the wheel's factor draw a head's line back
    /// until it fits: the furthest the overview goes.
    fn farthest(&self) -> f64 {
        (0..self.heads.len())
            .filter_map(|head| {
                let rooms = self.rooms_on(head);
                (!rooms.is_empty()).then(|| {
                    let (w, h) = (self.heads[head].size.0 as f32, self.heads[head].size.1 as f32);
                    f64::from(ZOOM / fit_zoom(w, h, line_of(&rooms)))
                })
            })
            .fold(1.0, f64::max)
    }

    /// The wheel, unmodified, in the overview off the bars: the room
    /// before or after on the line of the monitor under the pointer
    /// shown, and so brought to the middle, a notch at a time (a scroll
    /// with no notches every `finger` of travel; a touchpad's is
    /// crate::gestures'). Whether it took it.
    pub(crate) fn overview_wheel(&mut self, dy: f64, steps: i32, finger: f64) -> bool {
        if !self.overview.open || self.pointer_focus.is_some() {
            return false;
        }
        self.wheel += if steps != 0 { f64::from(steps) / 120.0 } else { dy / finger };
        let mut by = 0;
        while self.wheel >= 1.0 {
            self.wheel -= 1.0;
            by += 1;
        }
        while self.wheel <= -1.0 {
            self.wheel += 1.0;
            by -= 1;
        }
        if by != 0 {
            let monitor = self.heads[self.pointer_head()].monitor;
            self.space.switch_room(monitor, by);
            self.focus_keyboard();
            self.arrange();
            let (x, y) = self.pointer;
            self.overview_moved(x, y);
        }
        true
    }

    /// The wheel's notch: the overview drawn further back (`by` > 0) or
    /// nearer. Closed, a notch back opens it; at niri's distance, a notch
    /// nearer leaves it, as the pinch does: the way from a room the whole
    /// screen to niri's distance is the overview's opening and leaving,
    /// both ways (Akusen 2026-12-14: leaving from a room already the whole
    /// screen was only a fade).
    pub(crate) fn zoom_overview(&mut self, by: i32) {
        if !self.overview.open {
            if by > 0 {
                self.open_overview();
            }
            return;
        }
        let ov = &self.overview;
        if by < 0 && ov.far <= 1.0 + 1e-3 {
            let hovered = ov.hovered;
            self.leave_overview(hovered, true);
            return;
        }
        self.overview_far(self.overview.far * NOTCH.powi(by));
    }

    /// The overview drawn so many times further back than niri's, as far
    /// as it goes.
    pub(crate) fn overview_far(&mut self, far: f64) {
        let far = far.clamp(1.0, self.farthest());
        self.overview.far = if (far - 1.0).abs() < 1e-3 { 1.0 } else { far };
        self.backend.redraw();
    }

    /// The scratchpad in the overview, on the head its windows are laid
    /// over, when it holds any: the lens it is drawn through and its
    /// plate's place on the screen. It goes from where it stands (shown,
    /// or past its edge) to the rooms' size, in the middle of the strip
    /// they leave by the edge it comes from.
    pub(crate) fn pad_lens(&self, head: usize) -> Option<(Lens, [f32; 4])> {
        let s = (self.overview.amount as f32).clamp(0.0, 1.0);
        if s <= 0.0 || self.space.pad_home() != Some(self.heads[head].monitor) || !self.pad_holds() {
            return None;
        }
        let e = self.scene.extent(self.pad_plate)?;
        let o = self.heads[head].origin;
        let from = [e[0] - o.0, e[1] - o.1, e[2], e[3]];
        let full = self.drawn_back(head)?;
        let (w, h) = (self.heads[head].size.0 as f32, self.heads[head].size.1 as f32);
        let (pw, ph) = (from[2] * full.z, from[3] * full.z);
        // Its windows' area in the middle of the strip, the plate going on
        // past the screen's edge from there, as it does at rest.
        let reach = self.pad_reach(head) * full.z;
        let to = if self.pad_from_bottom(head) {
            // From the bottom: under the rooms.
            let top = h - pad_far_edge(h, (ph - reach) / full.z, full.z);
            [(w - pw) / 2.0, top, pw, ph]
        } else {
            let right = pad_far_edge(w, (pw - reach) / full.z, full.z);
            [right - pw, (h - ph) / 2.0, pw, ph]
        };
        let z = 1.0 + (full.z - 1.0) * s;
        let at = (from[0] + (to[0] - from[0]) * s, from[1] + (to[1] - from[1]) * s);
        let lens = Lens { z, t: (at.0 - from[0] * z, at.1 - from[1] * z) };
        Some((lens, [at.0, at.1, from[2] * z, from[3] * z]))
    }

    /// The lens a window is drawn through in the overview: the
    /// scratchpad's for its windows, else its head's.
    fn lens_of(&self, head: usize, id: WindowId) -> Lens {
        match self.pad_lens(head) {
            Some((lens, _)) if self.space.room_of(id) == self.space.pad() => lens,
            _ => self.lens(head),
        }
    }

    /// Each room's plate told where it is going: a new room's starts there,
    /// not present yet; a room gone is marked to shrink out. Unseen (the
    /// overview closed), they are where they belong at once. Whether any
    /// still moves.
    fn aim_plates(plates: &mut std::collections::HashMap<RoomId, Plate>, wanted: &[(RoomId, stroma_space::MonitorId, [f64; 4])], seen: bool) -> bool {
        for p in plates.values_mut() {
            p.gone = true;
        }
        for (room, monitor, rect) in wanted {
            match plates.get_mut(room) {
                Some(p) => {
                    p.gone = false;
                    p.monitor = *monitor;
                }
                None => {
                    let present = if seen { 0.0 } else { 1.0 };
                    plates.insert(*room, Plate { monitor: *monitor, rect: *rect, rect_velocity: [0.0; 4], present, present_velocity: 0.0, gone: false });
                }
            }
        }
        if !seen {
            plates.retain(|_, p| !p.gone);
            for (room, _, rect) in wanted {
                if let Some(p) = plates.get_mut(room) {
                    (p.rect, p.rect_velocity, p.present, p.present_velocity) = (*rect, [0.0; 4], 1.0, 0.0);
                }
            }
            return false;
        }
        plates.iter().any(|(room, p)| {
            let target = wanted.iter().find(|(r, _, _)| r == room).map(|w| w.2);
            p.gone || p.present != 1.0 || p.present_velocity != 0.0 || p.rect_velocity != [0.0; 4] || target.is_some_and(|t| t != p.rect)
        })
    }

    /// A head's plates as they are drawn now, on its screen: each room's
    /// moving to its place, those coming and going grown from and into
    /// their middle; with how present each is.
    fn plates_drawn(&self, head: usize) -> Vec<(RoomId, [f32; 4], f32)> {
        let lens = self.lens(head);
        let view = self.drawn_view(head);
        let monitor = self.heads[head].monitor;
        let mut out: Vec<(RoomId, [f32; 4], f32)> = self
            .overview
            .plates
            .iter()
            .filter(|(_, p)| p.monitor == monitor)
            .map(|(room, p)| {
                let k = p.present.clamp(0.0, 1.0);
                let [x, y, w, h] = p.rect;
                let (gw, gh) = (w * k, h * k);
                let r = [(x + (w - gw) / 2.0 - view.x) as f32, (y + (h - gh) / 2.0 - view.y) as f32, gw as f32, gh as f32];
                (*room, lens.screen(r), k as f32)
            })
            .collect();
        out.sort_by_key(|(r, _, _)| *r);
        out
    }

    /// A head's rooms as the overview draws them, on its screen.
    fn plates(&self, head: usize) -> Vec<(RoomId, [f32; 4])> {
        let lens = self.lens(head);
        self.rooms_on(head).into_iter().map(|(r, rect)| (r, lens.screen(rect))).collect()
    }

    /// The room drawn at a point of a head's screen: on its plate, or
    /// past it over its zones unfolded there.
    pub(crate) fn room_at(&self, head: usize, x: f64, y: f64) -> Option<RoomId> {
        if let Some((id, _)) = self.plates(head).into_iter().find(|(_, r)| inside(*r, x as f32, y as f32)) {
            return Some(id);
        }
        let lens = self.lens(head);
        let view = self.drawn_view(head);
        let m = self.space.monitor(self.heads[head].monitor)?;
        m.rooms().iter().copied().find(|room| {
            self.space.room_extent(*room).is_some_and(|e| {
                let r = lens.screen([(e.x - view.x) as f32, (e.y - view.y) as f32, e.w as f32, e.h as f32]);
                inside(r, x as f32, y as f32)
            })
        })
    }

    /// The bare lines between a head's rooms' zones unfolded, on its
    /// screen: one where a zone ends and the next begins along the
    /// monitor's axis, across the room's whole (Akusen 2026-12-20: lines,
    /// whatever the preset).
    fn zone_lines(&self, head: usize) -> Vec<(RoomId, [f32; 4])> {
        let lens = self.lens(head);
        let view = self.drawn_view(head);
        let Some(m) = self.space.monitor(self.heads[head].monitor) else { return Vec::new() };
        let horizontal = m.axis == Axis::Horizontal;
        let gap = self.space.settings.gap;
        let mut out = Vec::new();
        for room in m.rooms() {
            let areas = self.space.laid_zone_areas(*room);
            let Some(plate) = self.space.room_rect(*room).filter(|_| areas.len() > 1) else { continue };
            let span = |a: &stroma_space::Rect| if horizontal { (a.x, a.x + a.w) } else { (a.y, a.y + a.h) };
            let mut at: Vec<f64> = Vec::new();
            for a in &areas {
                let end = span(a).1;
                // Another zone begins there, or a gap after.
                let next = areas.iter().filter(|b| *b != a).map(|b| span(b).0).filter(|s| *s >= end - 1.0 && *s <= end + gap + 1.0).fold(f64::INFINITY, f64::min);
                if next.is_finite() && !at.iter().any(|x| (x - (end + next) / 2.0).abs() < 1.0) {
                    at.push((end + next) / 2.0);
                }
            }
            for x in at {
                let r = if horizontal {
                    [(x - view.x) as f32 - ZONE_LINE / 2.0, (plate.y - view.y) as f32, ZONE_LINE, plate.h as f32]
                } else {
                    [(plate.x - view.x) as f32, (x - view.y) as f32 - ZONE_LINE / 2.0, plate.w as f32, ZONE_LINE]
                };
                let mut r = lens.screen(r);
                // As thin at every distance.
                if horizontal {
                    r[2] = ZONE_LINE;
                } else {
                    r[3] = ZONE_LINE;
                }
                out.push((*room, r));
            }
        }
        out
    }

    /// The window drawn at a point of a head's screen: the topmost whose
    /// frame is there, past its room's plate too.
    fn window_at(&self, head: usize, x: f64, y: f64) -> Option<WindowId> {
        if let Some((lens, plate)) = self.pad_lens(head)
            && inside(plate, x as f32, y as f32)
        {
            return self.pad_window_at(head, lens, x, y);
        }
        let lens = self.lens(head);
        let o = self.heads[head].origin;
        let (lx, ly) = lens.local(x as f32, y as f32);
        let (px, py) = (lx + o.0, ly + o.1);
        let mut best: Option<(usize, WindowId)> = None;
        for (id, w) in &self.windows {
            if !w.mapped || self.space.in_pad(*id) || self.space.is_pinned(*id) || self.head_of_window(*id) != head {
                continue;
            }
            let Some(e) = self.scene.extent(w.frame.node) else { continue };
            if !inside(e, px, py) || !self.zone_shows(*id, head, f64::from(lx), f64::from(ly)) {
                continue;
            }
            let rank = self.stacked.iter().position(|n| *n == w.frame.node).unwrap_or(0);
            if best.is_none_or(|(r, _)| rank >= r) {
                best = Some((rank, *id));
            }
        }
        // A group's strip, over its window: the group's.
        best.map(|(_, id)| id).or_else(|| self.tab_drawn_at(px, py).map(|(shown, _)| shown).filter(|w| self.head_of_window(*w) == head))
    }

    /// The tab drawn at a point of a head's screen, in a group's strip:
    /// the window it shows.
    fn tab_in_overview(&self, head: usize, x: f64, y: f64) -> Option<WindowId> {
        let lens = self.lens(head);
        let o = self.heads[head].origin;
        let (lx, ly) = lens.local(x as f32, y as f32);
        self.tab_drawn_at(lx + o.0, ly + o.1).filter(|(shown, _)| self.head_of_window(*shown) == head).map(|(_, tab)| tab)
    }

    /// The scratchpad's window drawn at a point of its plate.
    fn pad_window_at(&self, head: usize, lens: Lens, x: f64, y: f64) -> Option<WindowId> {
        let o = self.heads[head].origin;
        let (lx, ly) = lens.local(x as f32, y as f32);
        let pad = self.space.pad()?;
        self.windows
            .iter()
            .filter(|(id, w)| w.mapped && self.space.room_of(**id) == Some(pad))
            .find(|(_, w)| self.scene.extent(w.frame.node).is_some_and(|e| inside(e, lx + o.0, ly + o.1)))
            .map(|(id, _)| *id)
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

    pub(crate) fn open_overview(&mut self) {
        if self.lock.is_locked() || self.overview.open {
            return;
        }
        self.overview.open = true;
        // Its divided rooms unfolded: every zone's windows in a row, none
        // cut (stroma_space::unfold), coming there on the windows' spring.
        self.space.set_unfolded(true);
        self.arrange();
        self.overview.far = 1.0;
        self.overview.far_now = 1.0;
        self.overview.far_velocity = 0.0;
        self.overview.query.clear();
        self.overview.press = None;
        self.overview.pan.clear();
        self.overview.pan_drawn.clear();
        self.overview.panning = None;
        self.overview.dwell = None;
        self.overview.edge_armed = false;
        self.overview.opened_at = Some(self.pointer);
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
    pub(crate) fn leave_overview(&mut self, to: Option<WindowId>, follow: bool) {
        if !self.overview.open {
            return;
        }
        // Left while choosing what to share: nothing is.
        self.cancel_pick();
        // Left while a window is dragged: it goes back where it was.
        self.overview_put_back();
        // Where the pointer is on the chosen window, as a share of it.
        let share = to.filter(|id| follow && self.overview.hovered == Some(*id)).and_then(|id| {
            let head = self.pointer_head();
            let lens = self.lens_of(head, id);
            let o = self.heads[head].origin;
            let e = self.scene.extent(self.windows.get(&id)?.frame.node)?;
            let (lx, ly) = self.heads[head].local(self.pointer.0, self.pointer.1);
            let (px, py) = lens.local(lx as f32, ly as f32);
            Some((((px + o.0 - e[0]) / e[2].max(1.0)).clamp(0.0, 1.0), ((py + o.1 - e[1]) / e[3].max(1.0)).clamp(0.0, 1.0)))
        });
        self.overview.open = false;
        // The zones folded back, each window to its place at rest.
        self.space.set_unfolded(false);
        self.overview.press = None;
        self.overview.panning = None;
        self.overview.dwell = None;
        self.overview.hovered = None;
        self.overview.query.clear();
        self.dim_unfound();
        if let Some(id) = to {
            self.space.focus(id);
            self.layer_keys = None;
            self.focus_keyboard();
        } else {
            // The pointer may have left it in a room not shown.
            self.space.focus_seen(self.heads[self.pointer_head()].monitor);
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

    /// The overview's springs a step on, its own and its field's:
    /// whether they still move.
    pub(crate) fn step_overview(&mut self, now: Instant) -> bool {
        let edge = self.edge_pan(now);
        self.centre_rooms();
        let focus = self.focus_pan();
        let snapped = std::mem::take(&mut self.overview.snapped);
        // A file held over a window: its ring grows each frame.
        let dwell = self.overview.open && self.overview.dragging_data && self.overview.dwell.is_some();
        self.step_overview_springs(now) | edge | focus | snapped | dwell
    }

    /// A monitor showing another room has it in the middle: how far the
    /// map had been moved by hand was from the room before. Not while a
    /// window is dragged, which the camera goes along with.
    fn centre_rooms(&mut self) {
        if !self.overview.open {
            self.overview.seen_rooms.clear();
            return;
        }
        if matches!(self.overview.press, Some(Press { dragged: true, .. })) {
            return;
        }
        for m in self.space.monitors().iter().map(|m| m.id).collect::<Vec<_>>() {
            let Some(room) = self.space.active_room(m) else { continue };
            if self.overview.seen_rooms.insert(m, room).is_some_and(|before| before != room)
                && let Some(pan) = self.overview.pan.get_mut(&m)
            {
                *pan = (0.0, 0.0);
            }
        }
    }

    /// The focus gone to a window the map does not show whole: the camera
    /// moves, as little as brings it in (all of it, if it fits). Measured
    /// where the window and the camera will be, not where they are passing:
    /// a room on its way to the middle is not out of view.
    fn focus_pan(&mut self) -> bool {
        let focused = self.space.focused();
        if !self.overview.open || self.overview.amount < 1.0 || focused == self.overview.seen_focus {
            if !self.overview.open {
                self.overview.seen_focus = None;
            }
            return false;
        }
        let first = self.overview.seen_focus.is_none();
        self.overview.seen_focus = focused;
        let Some(id) = focused.filter(|_| !first) else { return false };
        let head = self.head_of_window(id);
        // The scratchpad's stand beside the rooms, always in sight.
        if self.space.place(id).is_some_and(|p| self.space.pad() == Some(p.room)) {
            return false;
        }
        let Some(lens) = self.drawn_back_at_rest(head) else { return false };
        let view = self.view(head);
        let Some(e) = self.space.arrange().into_iter().find(|p| p.window == id).map(|p| p.rect) else { return false };
        let r = lens.screen([(e.x - view.x) as f32, (e.y - view.y) as f32, e.w as f32, e.h as f32]);
        let (w, h) = (self.heads[head].size.0 as f32, self.heads[head].size.1 as f32);
        let margin = EDGE as f32;
        let shift = |lo: f32, length: f32, screen: f32| {
            if length + 2.0 * margin > screen {
                lo + length / 2.0 - screen / 2.0
            } else if lo < margin {
                lo - margin
            } else if lo + length > screen - margin {
                lo + length - (screen - margin)
            } else {
                0.0
            }
        };
        let (dx, dy) = (shift(r[0], r[2], w), shift(r[1], r[3], h));
        if dx == 0.0 && dy == 0.0 {
            return false;
        }
        let z = f64::from(lens.z).max(1e-3);
        let pan = self.overview.pan.entry(self.heads[head].monitor).or_default();
        pan.0 += f64::from(dx) / z;
        pan.1 += f64::from(dy) / z;
        true
    }

    /// A window dragged in the map held near a screen's edge: the camera
    /// goes that way, faster the nearer the edge, the window and its
    /// placeholder with the pointer. A drag of data (a file) too, once it
    /// has been away from the edges. Whether it moves.
    fn edge_pan(&mut self, now: Instant) -> bool {
        let window = matches!(self.overview.press, Some(Press { window: Some(_), dragged: true, .. }));
        let data = self.overview.dragging_data && self.overview.edge_armed;
        let dragging = self.overview.open && (window || data);
        if !dragging {
            self.overview.edge_last = None;
            return false;
        }
        let (x, y) = self.pointer;
        let head = self.head_at(x, y);
        let (lx, ly) = self.heads[head].local(x, y);
        let (w, h) = (f64::from(self.heads[head].size.0), f64::from(self.heads[head].size.1));
        let push = |at: f64, length: f64| if at < EDGE { -(1.0 - at / EDGE) } else if at > length - EDGE { 1.0 - (length - at) / EDGE } else { 0.0 };
        let (dx, dy) = (push(lx, w), push(ly, h));
        if dx == 0.0 && dy == 0.0 {
            self.overview.edge_last = None;
            return false;
        }
        let dt = self.overview.edge_last.map_or(1.0 / 60.0, |l| now.duration_since(l).as_secs_f64()).min(1.0 / 30.0);
        self.overview.edge_last = Some(now);
        let z = f64::from(self.lens(head).z).max(1e-3);
        let pan = self.overview.pan.entry(self.heads[head].monitor).or_default();
        pan.0 += dx * EDGE_SPEED * dt / z;
        pan.1 += dy * EDGE_SPEED * dt / z;
        self.snap_pan(head);
        self.overview_moved(x, y);
        true
    }

    /// The camera drawn where it is asked to be at once: moved by hand.
    fn snap_pan(&mut self, head: usize) {
        let m = self.heads[head].monitor;
        let pan = self.overview.pan.get(&m).copied().unwrap_or_default();
        let now = [pan.0, pan.1, 0.0, 0.0];
        if self.overview.pan_drawn.insert(m, now) != Some(now) {
            self.overview.snapped = true;
        }
    }

    fn step_overview_springs(&mut self, now: Instant) -> bool {
        let held = self.overview.held;
        let target = held.unwrap_or(if self.overview.open { 1.0 } else { 0.0 });
        let field = if self.overview.open && !self.overview.query.is_empty() { 1.0 } else { 0.0 };
        let timing = self.motion.moving;
        let pinched = self.gesture.as_ref().is_some_and(|g| g.is_pinching_overview());
        let ov = &mut self.overview;
        // The organisms leave over the closing time, as soon as the
        // overview is asked for; they come back as it leaves, most of the
        // way in its first moments (a steep ease out), whole as it is gone.
        let bare = if ov.open { 1.0 } else { 0.0 };
        let bare_timing = self.motion.close;
        let far = ov.far;
        // Where each room's plate is going.
        let mut wanted: Vec<(RoomId, stroma_space::MonitorId, [f64; 4])> = Vec::new();
        for m in self.space.monitors() {
            for r in m.rooms() {
                if let Some(rect) = self.space.room_rect(*r) {
                    wanted.push((*r, m.id, [rect.x, rect.y, rect.w, rect.h]));
                }
            }
        }
        let ov = &mut self.overview;
        let seen = ov.open || ov.amount > 0.0;
        let plates_moving = Self::aim_plates(&mut ov.plates, &wanted, seen);
        let pan_moving = ov.pan.iter().any(|(m, p)| ov.pan_drawn.get(m).is_none_or(|d| d[0] != p.0 || d[1] != p.1 || d[2] != 0.0 || d[3] != 0.0));
        if !plates_moving && !pan_moving && ov.amount == target && ov.velocity == 0.0 && ov.field == field && ov.field_velocity == 0.0 && ov.bare == bare && ov.bare_velocity == 0.0 && ov.far_now == far && ov.far_velocity == 0.0 {
            ov.last = None;
            return false;
        }
        let dt = ov.last.map_or(1.0 / 60.0, |l| now.duration_since(l).as_secs_f64()).min(1.0 / 30.0);
        ov.last = Some(now);
        let drawn = if held.is_some() { crate::gestures::FOLLOW } else { timing };
        spring(&drawn, dt, &mut ov.amount, &mut ov.velocity, target);
        spring(&timing, dt, &mut ov.field, &mut ov.field_velocity, field);
        spring(if pinched { &crate::gestures::FOLLOW } else { &timing }, dt, &mut ov.far_now, &mut ov.far_velocity, far);
        for (m, p) in &ov.pan {
            let d = ov.pan_drawn.entry(*m).or_default();
            let [mut x, mut y, mut vx, mut vy] = *d;
            spring(&timing, dt, &mut x, &mut vx, p.0);
            spring(&timing, dt, &mut y, &mut vy, p.1);
            *d = [x, y, vx, vy];
        }
        for p in ov.plates.values_mut() {
            let present = if p.gone { 0.0 } else { 1.0 };
            spring(&timing, dt, &mut p.present, &mut p.present_velocity, present);
        }
        for (room, _, rect) in &wanted {
            if let Some(p) = ov.plates.get_mut(room) {
                for i in 0..4 {
                    spring(&timing, dt, &mut p.rect[i], &mut p.rect_velocity[i], rect[i]);
                }
            }
        }
        ov.plates.retain(|_, p| !(p.gone && p.present <= 0.0));
        if ov.open {
            spring(&bare_timing, dt, &mut ov.bare, &mut ov.bare_velocity, bare);
        } else {
            ov.bare = ov.bare.min(ov.amount.clamp(0.0, 1.0).powi(RETURN));
            ov.bare_velocity = 0.0;
        }
        true
    }

    // Input.

    /// The pointer in a hot corner of a screen (`[hot-corners]`, the top
    /// left one unless said otherwise, each monitor its own) opens the
    /// overview, or closes it, once for each time it gets there.
    /// Not over a fullscreen window: a game holding the pointer in its
    /// corner would open it.
    pub(crate) fn hot_corner(&mut self, lx: f64, ly: f64) {
        let head = &self.heads[self.pointer_head()];
        let (w, h) = (f64::from(head.size.0), f64::from(head.size.1));
        let (left, top, right, bottom) = (lx < 1.0, ly < 1.0, lx >= w - 1.0, ly >= h - 1.0);
        let cornered = self.config.config().hot_corners.on(&head.name).iter().any(|c| match c {
            Corner::TopLeft => top && left,
            Corner::TopRight => top && right,
            Corner::BottomLeft => bottom && left,
            Corner::BottomRight => bottom && right,
        });
        let there = cornered && (self.overview.open || !self.fullscreen_on(self.pointer_head()));
        if there && !self.overview.cornered && !self.lock.is_locked() {
            self.overview.cornered = true;
            if self.overview.open {
                self.leave_overview(None, false);
            } else {
                self.open_overview();
            }
        } else if !there {
            self.overview.cornered = false;
        }
    }

    /// The pointer moved in the overview: the window under it lit, the one
    /// pressed dragged along.
    pub(crate) fn overview_moved(&mut self, x: f64, y: f64) {
        let head = self.head_at(x, y);
        let (lx, ly) = self.heads[head].local(x, y);
        let pad = self.space.pad();
        let picking = self.picking().is_some();
        let _ = pad;
        if let Some(p) = self.overview.press.as_mut()
            && !picking
            && !p.dragged
            && ((x - p.at.0).powi(2) + (y - p.at.1).powi(2)).sqrt() > DRAG
        {
            p.dragged = true;
            // A tiled window, the scratchpad's too, lifted: a placeholder
            // stands where it would land (crate::moving).
            if let Some(id) = p.window
                && self.lift(id)
            {
                self.faint = Some(id);
                self.ring_of(id);
            }
        }
        // A drag on nothing moves the map's camera, the plane under the
        // pointer staying under it.
        if let Some(Press { window: None, dragged: true, at, .. }) = self.overview.press {
            let last = self.overview.panning.replace((x, y)).unwrap_or(at);
            let z = f64::from(self.lens(head).z).max(1e-3);
            let pan = self.overview.pan.entry(self.heads[head].monitor).or_default();
            pan.0 -= (x - last.0) / z;
            pan.1 -= (y - last.1) / z;
            self.snap_pan(head);
            self.backend.redraw();
            return;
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
            // Its tissue with it, as one window.
            if self.space.lifted() == Some(id) {
                self.place_carried(id, o);
            }
            // The placeholder where it would land: on the scratchpad's
            // plate, in it; on a room's, there.
            if self.space.lifted() == Some(id) {
                let view = self.drawn_view(head);
                let target = match self.pad_lens(head) {
                    Some((pad, plate)) if inside(plate, lx as f32, ly as f32) => self.space.pad().map(|r| (r, pad.local(lx as f32, ly as f32))),
                    _ => self.room_at(head, lx, ly).map(|r| (r, (px, py))),
                };
                if let Some((room, (qx, qy))) = target
                    && self.space.hold_over(room, stroma_space::Point { x: f64::from(qx) + view.x, y: f64::from(qy) + view.y })
                {
                    self.arrange();
                }
            }
            self.backend.redraw();
            return;
        }
        let hovered = self.window_at(head, lx, ly);
        if hovered != self.overview.hovered {
            self.overview.hovered = hovered;
            self.relight();
        }
        if self.overview.dragging_data {
            self.drag_dwell(x, y);
        }
    }

    /// A drag of data in the overview moved, or the camera under it: held
    /// still over a window, a second from now the overview leaves onto it;
    /// moved, over another window or nothing, or moving the camera at an
    /// edge, it waits again.
    fn drag_dwell(&mut self, x: f64, y: f64) {
        let head = self.head_at(x, y);
        let (lx, ly) = self.heads[head].local(x, y);
        let (w, h) = (f64::from(self.heads[head].size.0), f64::from(self.heads[head].size.1));
        let at_edge = lx < EDGE || ly < EDGE || lx > w - EDGE || ly > h - EDGE;
        if !at_edge {
            self.overview.edge_armed = true;
        }
        if let Some(o) = self.overview.opened_at {
            if (x - o.0).hypot(y - o.1) <= STILL {
                return;
            }
            self.overview.opened_at = None;
        }
        let panning = at_edge && self.overview.edge_armed;
        let hovered = self.overview.hovered.filter(|_| !panning);
        let still = match (self.overview.dwell, hovered) {
            (Some((id, at, _)), Some(now)) => id == now && (x - at.0).hypot(y - at.1) <= STILL,
            _ => false,
        };
        if still {
            return;
        }
        self.overview.dwell = hovered.map(|id| (id, (x, y), Instant::now()));
        if self.overview.dwell.is_some() && !self.overview.dwell_timer {
            self.overview.dwell_timer = true;
            let timer = smithay::reexports::calloop::timer::Timer::from_duration(DWELL);
            let _ = self.server.events.insert_source(timer, |_, _, app: &mut App| app.dwell_ended());
        }
    }

    /// The timer of a drag held over a window: the overview left onto it
    /// if it has been there a second, else waiting the rest of it.
    fn dwell_ended(&mut self) -> smithay::reexports::calloop::timer::TimeoutAction {
        use smithay::reexports::calloop::timer::TimeoutAction;
        let held = self.overview.dwell.filter(|_| self.overview.open && self.overview.dragging_data);
        let Some((id, _, since)) = held else {
            self.overview.dwell_timer = false;
            return TimeoutAction::Drop;
        };
        let left = DWELL.saturating_sub(since.elapsed());
        if !left.is_zero() {
            return TimeoutAction::ToDuration(left);
        }
        self.overview.dwell_timer = false;
        log::info!("a drag held over a window: the overview left onto it");
        self.overview.hovered = Some(id);
        self.leave_overview(Some(id), true);
        // The window has just been told the drag entered it; a client
        // decides what it takes as the drag moves (GTK accepts nothing on
        // entering): a motion where the pointer is, so a drop let go
        // without moving again is taken.
        let (x, y) = self.pointer;
        let time = self.start.elapsed().as_millis() as u32;
        self.pointer_moved(x, y, time);
        TimeoutAction::Drop
    }

    /// Whether the focus follows the pointer in the overview now.
    pub(crate) fn overview_focuses(&self) -> bool {
        self.overview.open && self.config.config().input.focus_follows_mouse && self.picking().is_none()
    }

    /// The pointer moved by hand in the overview: the window under it has
    /// the focus, whatever room it is in. The rooms shown and the map stay
    /// as they are (Akusen 2026-12-16: Mod+Q closed a window of the room
    /// shown, not the one lit). Not a pointer Stroma brought somewhere,
    /// nor a finger, nor with a button held.
    pub(crate) fn overview_focus(&mut self) {
        if !self.overview_focuses() || self.lock.is_locked() || self.overview.press.is_some() {
            return;
        }
        let focused = self.space.focused();
        if focused.is_some() && self.overview.hovered == focused {
            return;
        }
        let (x, y) = self.pointer;
        if self.layer_over(x, y).is_some() {
            return;
        }
        let head = self.head_at(x, y);
        let (lx, ly) = self.heads[head].local(x, y);
        let Some(id) = self.window_at(head, lx, ly) else { return };
        // Nor from its own dialog, as out of the overview.
        if focused.is_some_and(|f| self.space.is_dialog_of(f, id)) {
            return;
        }
        self.overview.hovered = Some(id);
        // In sight, being under the pointer: the camera has nothing to do.
        self.overview.seen_focus = Some(id);
        if focused != Some(id) {
            self.space.focus_in_place(id);
            self.focus_keyboard();
            self.arrange();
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
                    let lens = self.lens_of(head, id);
                    let o = self.heads[head].origin;
                    let e = self.scene.extent(self.windows.get(&id)?.frame.node)?;
                    let (px, py) = lens.local(lx as f32, ly as f32);
                    Some((px + o.0 - e[0], py + o.1 - e[1]))
                })
                .unwrap_or((0.0, 0.0));
            let held = window.and_then(|id| self.held_floating(head, id, lx, ly));
            self.overview.press = Some(Press { window, at: (x, y), grab, held, dragged: false });
            return true;
        }
        let Some(press) = self.overview.press.take() else { return false };
        // Choosing what to share: the window pressed, or the monitor.
        if self.picking().is_some() {
            let room = self.room_at(head, lx, ly);
            if self.pick_at(head, press.window, room) {
                self.leave_overview(None, false);
            }
            return true;
        }
        match press {
            // Dragged to a room: sent there, the overview kept.
            // Lifted: where the placeholder stands, the overview kept.
            Press { window: Some(id), dragged: true, .. } if self.space.lifted() == Some(id) => {
                self.space.drop_lifted();
                self.space.gather(id);
                self.tissue_landed();
                self.faint = None;
                self.let_carried_go();
                self.ring_of(id);
                self.focus_keyboard();
                self.arrange();
                self.overview.hovered = self.window_at(head, lx, ly);
                self.relight();
            }
            Press { window: Some(id), dragged: true, held, .. } => {
                if let Some(room) = self.room_at(head, lx, ly) {
                    let before = self.rooms_now();
                    self.space.send_window_to(id, room);
                    self.tissue_sent(&before);
                    // Floating, it lands where it was let go, in its own
                    // room too (Akusen 2026-12-22: dragged onto another
                    // monitor in the overview it kept the place it had on
                    // its own, cut at the edge).
                    if let Some(held) = held
                        && self.space.room_of(id) == Some(room)
                    {
                        self.floating_let_go(head, id, held, lx, ly);
                    }
                    self.focus_keyboard();
                }
                self.arrange();
                self.overview.hovered = self.window_at(head, lx, ly);
                self.relight();
            }
            // Mod, Shift and a click: the window selected, or no longer,
            // the overview kept (Akusen 2026-12-14: it left, onto it).
            Press { window: Some(id), .. } if self.mod_held() && self.shift_held() => {
                self.toggle_selected(id);
                self.relight();
            }
            // A tab of a group's strip: that tab shown, and onto it.
            Press { window: Some(id), .. } => match self.tab_in_overview(head, lx, ly).filter(|tab| *tab != id) {
                Some(tab) => {
                    self.tab_choose(tab);
                    self.leave_overview(Some(tab), false);
                }
                None => self.leave_overview(Some(id), true),
            },
            // The camera moved by hand: the map stays.
            Press { window: None, dragged: true, .. } => self.overview.panning = None,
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

    /// A floating window pressed in the overview at `lx, ly` on `head`:
    /// that point in its rectangle, layout units. None for any other
    /// window, and for the scratchpad's, which is drawn through its own
    /// lens and lands in the middle of a room.
    fn held_floating(&self, head: usize, id: WindowId, lx: f64, ly: f64) -> Option<stroma_space::Point> {
        if !self.space.is_floating(id) || self.space.room_of(id) == self.space.pad() {
            return None;
        }
        let rect = self.space.arrange().into_iter().find(|p| p.window == id)?.rect;
        let (px, py) = self.lens(head).local(lx as f32, ly as f32);
        let view = self.drawn_view(head);
        Some(stroma_space::Point { x: f64::from(px) + view.x - rect.x, y: f64::from(py) + view.y - rect.y })
    }

    /// A floating window let go in the overview at `lx, ly` on `head`: the
    /// point it was held by (`held`, from `held_floating`) put under the
    /// pointer, those selected with it moved as far.
    fn floating_let_go(&mut self, head: usize, id: WindowId, held: stroma_space::Point, lx: f64, ly: f64) {
        if !self.space.is_floating(id) || self.space.room_of(id) == self.space.pad() {
            return;
        }
        let Some(rect) = self.space.arrange().into_iter().find(|p| p.window == id).map(|p| p.rect) else { return };
        let (px, py) = self.lens(head).local(lx as f32, ly as f32);
        let view = self.drawn_view(head);
        let by = stroma_space::Point { x: f64::from(px) + view.x - held.x - rect.x, y: f64::from(py) + view.y - held.y - rect.y };
        self.space.move_floating_with(id, by);
    }

    /// The press in the overview is nothing more: other fingers have come
    /// (crate::touch). Not one dragging a window, unless it has only just
    /// begun (`lately`). Whether there was one.
    pub(crate) fn overview_let_go(&mut self, lately: bool) -> bool {
        let Some(dragged) = self.overview.press.as_ref().map(|p| p.dragged) else { return false };
        if dragged && !lately {
            return false;
        }
        self.overview.press = None;
        if dragged {
            self.overview_put_back();
            self.arrange();
        }
        if self.overview.hovered.take().is_some() {
            self.relight();
        }
        true
    }

    /// The window a hand drags in the overview: the one lifted, or a
    /// floating one pressed and moved.
    fn carried_in_overview(&self) -> Option<WindowId> {
        self.space.lifted().or(match self.overview.press {
            Some(Press { window: Some(id), dragged: true, .. }) => Some(id),
            _ => None,
        })
    }

    /// A window dragged in the overview put back where it was.
    fn overview_put_back(&mut self) {
        if self.moving.is_some() {
            return;
        }
        let Some(id) = self.space.lifted() else { return };
        self.space.cancel_lifted();
        self.faint = None;
        self.let_carried_go();
        self.ring_of(id);
        self.arrange();
    }

    /// A data drag let go in the overview: the overview leaves onto the
    /// window under the pointer, so the drop lands there.
    pub(crate) fn overview_drop(&mut self) {
        let (x, y) = self.pointer;
        let head = self.head_at(x, y);
        let (lx, ly) = self.heads[head].local(x, y);
        let under = self.window_at(head, lx, ly);
        self.overview.hovered = under;
        self.leave_overview(under, true);
    }

    /// A key in the overview, when no bind took it: Escape and Return
    /// leave, a number focuses its window, letters find one.
    pub(crate) fn overview_key(&mut self, sym: Keysym) {
        let hovered = self.overview.hovered;
        // A window dragged: Escape puts it back, the overview kept.
        if sym == Keysym::Escape && self.overview.press.as_ref().is_some_and(|p| p.dragged) && self.space.lifted().is_some() {
            self.overview.press = None;
            self.overview_put_back();
            return;
        }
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
            // The arrows move the map's camera, a quarter of the screen.
            Keysym::Left | Keysym::Right | Keysym::Up | Keysym::Down => {
                let head = self.pointer_head();
                let (w, h) = (f64::from(self.heads[head].size.0), f64::from(self.heads[head].size.1));
                let z = f64::from(self.lens(head).z).max(1e-3);
                let (dx, dy) = match sym {
                    Keysym::Left => (-w * ARROW, 0.0),
                    Keysym::Right => (w * ARROW, 0.0),
                    Keysym::Up => (0.0, -h * ARROW),
                    _ => (0.0, h * ARROW),
                };
                let pan = self.overview.pan.entry(self.heads[head].monitor).or_default();
                pan.0 += dx / z;
                pan.1 += dy / z;
                self.backend.redraw();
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

    /// A head through the overview's lens: its rooms' plates, its windows
    /// drawn back over them, the scratchpad beside them,
    /// the windows' numbers and the field of what is typed.
    pub(crate) fn draw_overview(&mut self, list: &mut DrawList, head: usize, lens: Lens) {
        let (w, h) = (self.heads[head].size.0 as f32, self.heads[head].size.1 as f32);
        let o = self.heads[head].origin;
        let plates = self.plates_drawn(head);
        let shown = self.space.active_room(self.heads[head].monitor);
        let look = self.look;
        // The plates come and go with the overview.
        let s = (self.overview.amount as f32).clamp(0.0, 1.0);
        // Choosing what to share: what a press there would share is lit as
        // the focused window is: the window under the pointer (lit
        // already), else the room whose plate it is on, else its screen.
        let picked = self.picked_here(head);
        // Where a window dragged is, on this head's screen.
        let dragged_at = matches!(self.overview.press, Some(Press { window: Some(_), dragged: true, .. }))
            .then_some(self.pointer)
            .filter(|(x, y)| self.head_at(*x, *y) == head)
            .map(|(x, y)| {
                let (lx, ly) = self.heads[head].local(x, y);
                (lx as f32, ly as f32)
            });
        // The plates, under the windows.
        let mut under = Scene::new(self.fonts.clone());
        let root = under.root();
        let mut nodes = Vec::new();
        for (room, r, present) in &plates {
            let n = under.create(Kind::Capsule, Role::None);
            set_box(&mut under, n, *r);
            let _ = under.set(n, Prop::Radius, Value::Number(look.radius * present), None);
            // No outline: the room shown says so by a deeper glass.
            let mut fill = look.ring;
            fill[3] = if Some(*room) == shown { PLATE_SHOWN } else { PLATE };
            let _ = under.set(n, Prop::Fill, Value::Color(fill), None);
            let _ = under.set(n, Prop::Opacity, Value::Number(s * present), None);
            nodes.push(n);
            if picked == Some(Picked::Room(*room)) {
                nodes.push(lit_ring(&mut under, *r, look.radius, look));
            } else if let Some((px, py)) = dragged_at {
                // Lit by the window dragged as it nears: the light says
                // how close.
                let dx = (r[0] - px).max(px - (r[0] + r[2])).max(0.0);
                let dy = (r[1] - py).max(py - (r[1] + r[3])).max(0.0);
                let near = 1.0 - dx.hypot(dy) / REACH;
                if near > 0.0 {
                    let ring = lit_ring(&mut under, *r, look.radius * present, look);
                    let _ = under.set(ring, Prop::Opacity, Value::Number(near * s * present), None);
                    nodes.push(ring);
                }
            }
        }
        // The lines between zones unfolded, with their room's plate.
        for (room, r) in self.zone_lines(head) {
            let present = plates.iter().find(|(p, _, _)| *p == room).map_or(0.0, |(_, _, k)| *k);
            let n = under.create(Kind::Capsule, Role::None);
            set_box(&mut under, n, r);
            let _ = under.set(n, Prop::Radius, Value::Number(ZONE_LINE / 2.0), None);
            let mut fill = look.tint;
            fill[3] = ZONE_LINE_ALPHA;
            let _ = under.set(n, Prop::Fill, Value::Color(fill), None);
            let _ = under.set(n, Prop::Opacity, Value::Number(s * present), None);
            nodes.push(n);
        }
        under.set_children(root, &nodes);
        under.layout(Some(w), Some(h));
        list.split();
        list.append(under.draw_list(1.0));
        // The head's windows whole, past their room's plate as niri draws
        // them; the scratchpads drawn apart, the other heads' windows left
        // to them.
        let mut apart = self.all_pad_nodes();
        // The pinned windows go as the map comes: it is of the rooms, and
        // they would stand over it.
        let pinned = self.pinned_nodes();
        apart.extend(pinned.iter().copied());
        apart.extend(self.windows.iter().filter(|(id, _)| self.head_of_window(**id) != head).map(|(_, w)| w.frame.node));
        // A window dragged goes over all, the scratchpad too: drawn last,
        // on the head the pointer is on. Its tissue's windows and tray with
        // it. A tiled one is lifted; a floating one is not, and stays its
        // room's until let go (Akusen 2026-12-22: dragged onto another
        // monitor it vanished there, and came back only when let go).
        let carried = self.carried_in_overview();
        let lifted: Vec<genoma_scene::NodeId> = carried.filter(|_| self.moving.is_none()).map(|id| self.lifted_nodes(id).into_iter().chain(self.tray_of(id)).collect()).unwrap_or_default();
        apart.extend(lifted.iter().copied());
        // Those past their zone's edge cut there (crate::zones).
        let mut cuts = self.zone_cuts(head);
        for (_, nodes) in &mut cuts.parts {
            nodes.retain(|n| !lifted.contains(n));
        }
        apart.extend(cuts.all());
        let shift = (o.0 * lens.z - lens.t.0, o.1 * lens.z - lens.t.1);
        // What is behind a see-through window frosted here too, through the
        // lens, as at rest (App::draw_windows): without it, as the
        // overview left and its frost on the wallpaper faded, the windows
        // showed the wallpaper sharp, then were frosted at once when it
        // had gone (Akusen, 2026-12-14).
        if std::env::var_os("STROMA_NO_GLASS").is_none() {
            let (sigma, filter) = self.shell_glass();
            let mut any = false;
            for id in &self.see_through {
                // Those drawn with the scene here, a window cut at its
                // zone's edge too; not the scratchpad's nor one lifted.
                let cut = |n: &genoma_scene::NodeId| cuts.parts.iter().find(|(_, nodes)| nodes.contains(n)).map(|(c, _)| *c);
                let Some(win) = self.windows.get(id).filter(|w| w.mapped && (!apart.contains(&w.frame.node) || cut(&w.frame.node).is_some())) else { continue };
                let Some(e) = self.scene.extent(win.frame.node) else { continue };
                let at = [e[0] - o.0, e[1] - o.1, e[2], e[3]];
                let r = lens.screen(at);
                if r[0] >= w || r[1] >= h || r[0] + r[2] <= 0.0 || r[1] + r[3] <= 0.0 {
                    continue;
                }
                let before = list.images.len();
                crate::glass::backdrop(list, [w, h], r, look.radius * lens.z, sigma, filter, 0x0f40_0000_0000 | id);
                if list.images.len() > before
                    && let Some(frost) = list.images.last_mut()
                {
                    // Where its picture is, as at rest: the lens moves and
                    // scales the frost and the picture alike.
                    frost.mask = self.frost_mask(*id, at, o);
                    if let Some(c) = cut(&win.frame.node) {
                        let [x, y, cw, ch] = lens.screen([c[0], c[1], c[2] - c[0], c[3] - c[1]]);
                        frost.clip = [x, y, x + cw, y + ch];
                    }
                    any = true;
                }
            }
            if any {
                list.split();
            }
        }
        list.split();
        list.append(self.scene.draw_list_without(lens.z, &apart).shifted(shift.0, shift.1));
        for ([x0, y0, x1, y1], nodes) in &cuts.parts {
            let [x, y, w, h] = lens.screen([*x0, *y0, x1 - x0, y1 - y0]);
            let others: std::collections::HashSet<_> = self.stacked.iter().copied().filter(|n| !nodes.contains(n)).collect();
            let mut part = self.scene.draw_list_without(lens.z, &others).shifted(shift.0, shift.1);
            crate::app::cut_to(&mut part, [x, y, x + w, y + h]);
            list.split();
            list.append(part);
        }
        // Their popups with them, through the same lens (Akusen 2026-12-22:
        // Meristema's keypad, a popup under its window, was gone in the
        // overview).
        let pads = self.all_pad_nodes();
        for (id, win) in &self.windows {
            if !win.mapped || self.head_of_window(*id) != head || self.out_of_sight(*id) || pads.contains(&win.frame.node) || pinned.contains(&win.frame.node) || lifted.contains(&win.frame.node) {
                continue;
            }
            let root = win.toplevel.wl_surface();
            if smithay::desktop::PopupManager::popups_for_surface(root).next().is_none() {
                continue;
            }
            let Some(e) = self.scene.extent(win.frame.node) else { continue };
            let of = self.lens_of(head, *id);
            let at = of.screen([e[0] - o.0, e[1] - o.1, e[2], e[3]]);
            let mut popups = DrawList::default();
            self.cast_popups(&mut popups, root);
            list.split();
            // `shifted` takes the view's corner: the window's, negated.
            list.append(popups.scaled(of.z).shifted(-at[0], -at[1]));
        }
        // The scratchpad, through a lens of its own, on frost of its own:
        // drawn alone, its glass has nothing of the scene under it.
        if let Some((pad, plate)) = self.pad_lens(head) {
            let cut = [plate[0].max(0.0), plate[1].max(0.0), (plate[0] + plate[2]).min(w), (plate[1] + plate[3]).min(h)];
            if cut[0] < cut[2] && cut[1] < cut[3] {
                let (sigma, filter) = self.shell_glass();
                let radius = look.radius * pad.z;
                list.split();
                crate::glass::backdrop(list, [w, h], plate, radius, sigma, filter, 0x0bad_1000 | head as u64);
                let shift = (o.0 * pad.z - pad.t.0, o.1 * pad.z - pad.t.1);
                // The plate whole, its shadow past it; its windows cut to it.
                let plate_only: std::collections::HashSet<_> = self.stacked.iter().copied().filter(|n| *n != self.pad_plate).collect();
                list.split();
                list.append(self.scene.draw_list_without(pad.z, &plate_only).shifted(shift.0, shift.1));
                let shown: std::collections::HashSet<_> = self.pad_nodes();
                let mut others: std::collections::HashSet<_> = self.stacked.iter().copied().filter(|n| !shown.contains(n)).collect();
                others.insert(self.pad_plate);
                let mut part = self.scene.draw_list_without(pad.z, &others).shifted(shift.0, shift.1);
                crate::app::cut_to(&mut part, cut);
                list.split();
                list.append(part);
            }
        }
        if !lifted.is_empty() && self.pointer_head() == head {
            let others: std::collections::HashSet<_> = self.stacked.iter().copied().filter(|n| !lifted.contains(n)).collect();
            list.split();
            list.append(self.scene.draw_list_without(lens.z, &others).shifted(shift.0, shift.1));
        }
        self.draw_pinned(list, head, 1.0 - s);
        // The numbers, and the field of what is typed.
        let mut over = Scene::new(self.fonts.clone());
        let root = over.root();
        let mut nodes = Vec::new();
        if self.overview.open {
            for (i, id) in self.numbered().into_iter().enumerate().take(9) {
                let on = if Some(id) == carried { self.pointer_head() } else { self.head_of_window(id) };
                if on != head {
                    continue;
                }
                let Some(e) = self.windows.get(&id).and_then(|w| self.scene.extent(w.frame.node)) else { continue };
                let corner = lens.screen([e[0] - o.0, e[1] - o.1, e[2], e[3]]);
                nodes.push(badge(&mut over, &(i + 1).to_string(), [corner[0] + 10.0, corner[1] + 10.0], look));
            }
        }
        // A file held over a window: a wash of the theme's primary grows
        // from where the pointer stopped to the window's outline, filling
        // it as the second is up and the overview leaves onto it. How far
        // it has grown is how long it has been held.
        if self.overview.open
            && self.overview.dragging_data
            && let Some((id, at, since)) = self.overview.dwell
            && self.head_at(at.0, at.1) == head
            && let Some(e) = self.windows.get(&id).and_then(|w| self.scene.extent(w.frame.node))
        {
            let t = (since.elapsed().as_secs_f32() / DWELL.as_secs_f32()).clamp(0.0, 1.0);
            let of = self.lens_of(head, id);
            let win = of.screen([e[0] - o.0, e[1] - o.1, e[2], e[3]]);
            let (px, py) = self.heads[head].local(at.0, at.1);
            let from = [px as f32, py as f32, 0.0, 0.0];
            let r: [f32; 4] = std::array::from_fn(|i| from[i] + (win[i] - from[i]) * t);
            // Round while small, the window's corners once it is near them.
            let radius = (r[2].min(r[3]) / 2.0).min(look.radius * of.z);
            let n = over.create(Kind::Capsule, Role::None);
            set_box(&mut over, n, r);
            let _ = over.set(n, Prop::Radius, Value::Number(radius), None);
            let mut fill = look.tint;
            fill[3] = DWELL_WASH;
            let _ = over.set(n, Prop::Fill, Value::Color(fill), None);
            let _ = over.set(n, Prop::Opacity, Value::Number((t * 4.0).min(1.0)), None);
            nodes.push(n);
        }
        if picked == Some(Picked::Screen) {
            let i = look.ring_width.max(2.0);
            nodes.push(lit_ring(&mut over, [i, i, w - 2.0 * i, h - 2.0 * i], look.radius, look));
        }
        // On the screen in focus, in its middle, growing from there.
        // Choosing what to share, the field says so, unless the shell does.
        let picking = self.picking().is_some() && !self.casting.pick_shown;
        let f = if picking { 1.0 } else { (self.overview.field as f32).clamp(0.0, 1.0) };
        let focused = self.space.active_monitor().is_none_or(|m| m == self.heads[head].monitor);
        if f > 0.0 && focused {
            let (fw, fh) = (FIELD.1 + (FIELD.0 - FIELD.1) * f, FIELD.1);
            let rect = [(w - fw) / 2.0, (h - fh) / 2.0, fw, fh];
            let (sigma, filter) = self.shell_glass();
            list.split();
            crate::glass::backdrop(list, [w, h], rect, look.radius, sigma, filter, 0x0f1e_1d00 | head as u64);
            if let Some(frost) = list.images.last_mut() {
                frost.alpha = f;
            }
            let text = if picking { PICK } else { self.overview.query.as_str() };
            nodes.push(field(&mut over, rect, text, f, look));
        }
        over.set_children(root, &nodes);
        over.layout(Some(w), Some(h));
        list.split();
        list.append(over.draw_list(1.0));
    }
}

/// What a press would share, on the head it would be on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Picked {
    Room(RoomId),
    Screen,
}

impl App {
    /// While a source to share is chosen, what a press under the pointer
    /// would share if it is on `head` and is no window: the room whose
    /// plate it is on, else the screen.
    fn picked_here(&self, head: usize) -> Option<Picked> {
        let types = self.picking()?;
        let (x, y) = self.pointer;
        if self.head_at(x, y) != head {
            return None;
        }
        let (lx, ly) = self.heads[head].local(x, y);
        if types & crate::portal::WINDOW != 0 && self.window_at(head, lx, ly).is_some() {
            return None;
        }
        if types & crate::portal::MONITOR == 0 {
            return None;
        }
        Some(self.room_at(head, lx, ly).map_or(Picked::Screen, Picked::Room))
    }
}

/// A ring lit as the focused window's, round `r`.
fn lit_ring(s: &mut Scene, r: [f32; 4], radius: f32, look: crate::app::Look) -> genoma_scene::NodeId {
    let n = s.create(Kind::Capsule, Role::None);
    set_box(s, n, r);
    let _ = s.set(n, Prop::Radius, Value::Number(radius), None);
    let _ = s.set(n, Prop::Stroke, Value::Number(look.ring_width.max(2.0)), None);
    let _ = s.set(n, Prop::RimAngle, Value::Number(look.ring_angle), None);
    let _ = s.set(n, Prop::RimTop, Value::Color(look.ring_from), None);
    let _ = s.set(n, Prop::RimBottom, Value::Color(look.ring_to), None);
    n
}

/// The extent of a line of rooms: x0, y0, x1, y1.
fn line_of(rooms: &[(RoomId, [f32; 4])]) -> (f32, f32, f32, f32) {
    rooms.iter().fold((f32::MAX, f32::MAX, f32::MIN, f32::MIN), |(x0, y0, x1, y1), (_, r)| (x0.min(r[0]), y0.min(r[1]), x1.max(r[0] + r[2]), y1.max(r[1] + r[3])))
}

/// The zoom at which a line of rooms fits a screen, no nearer than niri's.
fn fit_zoom(w: f32, h: f32, (x0, y0, x1, y1): (f32, f32, f32, f32)) -> f32 {
    ZOOM.min(FIT * w / (x1 - x0).max(1.0)).min(FIT * h / (y1 - y0).max(1.0))
}

/// How far from the screen's edge the scratchpad's windows' area ends in
/// the overview, `across` long at rest: in the middle of the strip the
/// rooms leave by that edge, of a screen `length` long, drawn back to `z`.
pub(crate) fn pad_far_edge(length: f32, across: f32, z: f32) -> f32 {
    let free = (length - length * z) / 2.0;
    ((free - across * z) / 2.0).max(0.0) + across * z
}

/// A spring's value a step on toward `target` (or the timing's curve's,
/// without a spring), settled when close.
pub(crate) fn spring(timing: &genoma_core::timing::Timing, dt: f64, value: &mut f64, velocity: &mut f64, target: f64) {
    if *value == target && *velocity == 0.0 {
        return;
    }
    match timing.spring {
        Some(sp) => {
            let steps = ((dt * 480.0).ceil() as usize).clamp(1, 64);
            let h = dt / steps as f64;
            for _ in 0..steps {
                let force = -sp.stiffness * (*value - target) - sp.damping * *velocity;
                *velocity += force / sp.mass.max(1e-3) * h;
                *value += *velocity * h;
            }
        }
        None => {
            let step = if timing.duration > 0.0 { dt / timing.duration } else { 1.0 };
            *value = if target > *value { (*value + step).min(target) } else { (*value - step).max(target) };
            *velocity = 0.0;
        }
    }
    if (*value - target).abs() < 1e-3 && velocity.abs() < 1e-2 {
        *value = target;
        *velocity = 0.0;
    }
}

/// The field of what is typed, as Bioma's launcher draws its own: glass
/// with the lit rim, the lens in the theme's light, the words in the
/// expressive face. `f` how far it has grown; the words only once it has.
fn field(s: &mut Scene, r: [f32; 4], query: &str, f: f32, look: crate::app::Look) -> genoma_scene::NodeId {
    let n = s.create(Kind::Capsule, Role::None);
    set_box(s, n, r);
    let _ = s.set(n, Prop::Radius, Value::Number(look.radius), None);
    let mut fill = look.ring;
    fill[3] = 0.6;
    let _ = s.set(n, Prop::Fill, Value::Color(fill), None);
    let _ = s.set(n, Prop::RimTop, Value::Color(look.ring_from), None);
    let _ = s.set(n, Prop::RimBottom, Value::Color(look.ring_to), None);
    let _ = s.set(n, Prop::Opacity, Value::Number(f), None);
    let _ = s.set(n, Prop::Clip, Value::Bool(true), None);
    let _ = s.set(n, Prop::Direction, Value::Text("row".into()), None);
    let _ = s.set(n, Prop::Align, Value::Text("center".into()), None);
    let _ = s.set(n, Prop::Justify, Value::Text("start".into()), None);
    let pad = (r[3] - FIELD_ICON) / 2.0;
    let _ = s.set(n, Prop::PaddingX, Value::Number(pad), None);
    let _ = s.set(n, Prop::Gap, Value::Number(12.0), None);
    s.set_icon_dirs(icon_dirs());
    let icon = s.create(Kind::Icon, Role::None);
    let _ = s.set(icon, Prop::Icon, Value::Text("search".into()), None);
    let _ = s.set(icon, Prop::Width, Value::Number(FIELD_ICON), None);
    let _ = s.set(icon, Prop::Height, Value::Number(FIELD_ICON), None);
    // Lit as the rim is at its top, a little less below.
    let below = std::array::from_fn(|i| look.ring_from[i] + (look.ring_to[i] - look.ring_from[i]) * 0.35);
    let _ = s.set(icon, Prop::GradientTop, Value::Color(look.ring_from), None);
    let _ = s.set(icon, Prop::GradientBottom, Value::Color(below), None);
    s.append(n, icon);
    if f >= 0.98 {
        let t = s.create(Kind::Text, Role::None);
        let _ = s.set(t, Prop::Text, Value::Text(query.to_owned()), None);
        let _ = s.set(t, Prop::Font, Value::Text(EXPRESSIVE.into()), None);
        let _ = s.set(t, Prop::FontSize, Value::Number(FIELD_TEXT), None);
        let _ = s.set(t, Prop::Color, Value::Color(look.ink(1.0)), None);
        s.append(n, t);
    }
    n
}

/// Where Stroma's own icons are found: Bioma's drawings it carries
/// (`icons/`), written out once where a scene can read them.
pub(crate) fn icon_dirs() -> Vec<std::path::PathBuf> {
    static DIR: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir).join("stroma-icons");
        std::fs::create_dir_all(&dir).ok()?;
        std::fs::write(dir.join("search.svg"), include_str!("../icons/search.svg")).ok()?;
        // The title bars' buttons (crate::bars).
        std::fs::write(dir.join("close.svg"), include_str!("../icons/close.svg")).ok()?;
        std::fs::write(dir.join("app-fallback.svg"), include_str!("../icons/app-fallback.svg")).ok()?;
        std::fs::write(dir.join("fullscreen.svg"), include_str!("../icons/fullscreen.svg")).ok()?;
        std::fs::write(dir.join("scratchpad.svg"), include_str!("../icons/scratchpad.svg")).ok()?;
        Some(dir)
    })
    .clone()
    .into_iter()
    .collect()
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
    let _ = s.set(t, Prop::Color, Value::Color(look.ink(1.0)), None);
    s.append(n, t);
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use stroma_space::MonitorId;

    const A: RoomId = RoomId(1);
    const B: RoomId = RoomId(2);
    const M: MonitorId = MonitorId(1);

    fn plate(present: f64) -> Plate {
        Plate { monitor: M, rect: [0.0, 0.0, 100.0, 50.0], rect_velocity: [0.0; 4], present, present_velocity: 0.0, gone: false }
    }

    /// Akusen, 2026-12-07: rooms came and went in the overview at once.
    #[test]
    fn a_room_that_comes_grows_in_and_one_that_goes_shrinks_out() {
        let mut plates = std::collections::HashMap::new();
        plates.insert(A, plate(1.0));
        let line = [(A, M, [0.0, 0.0, 100.0, 50.0]), (B, M, [0.0, 60.0, 100.0, 50.0])];
        assert!(App::aim_plates(&mut plates, &line, true), "something to move");
        assert_eq!(plates[&B].present, 0.0, "the new room starts unseen, in its place");
        assert_eq!(plates[&B].rect, [0.0, 60.0, 100.0, 50.0]);
        assert!(!plates[&A].gone);
        // The first room goes: kept, to shrink out.
        App::aim_plates(&mut plates, &line[1..], true);
        assert!(plates[&A].gone);
    }

    #[test]
    fn with_the_overview_closed_plates_are_where_they_belong_at_once() {
        let mut plates = std::collections::HashMap::new();
        plates.insert(A, plate(1.0));
        let line = [(B, M, [0.0, 60.0, 100.0, 50.0])];
        assert!(!App::aim_plates(&mut plates, &line, false));
        assert!(!plates.contains_key(&A), "the room gone, forgotten");
        assert_eq!(plates[&B].present, 1.0);
    }
}
