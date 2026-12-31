//! Where Stroma's windows are, and nothing about how they are drawn.
//!
//! One plane. Each monitor has a line of **rooms** on it (workspaces), laid
//! across the monitor's scrolling axis, and is a **camera** on the plane,
//! resting on its active room. A room holds **zones** (zones.rs), each with
//! a layout and an axis: one, unless it is divided. Every placement change is a
//! **transaction** in a log, so it can be undone; what an action applies to
//! is a **selection**, usually the focused window alone.
//!
//! The map, undo and tissues are all shown later; the
//! model has them from the start so that showing them changes nothing here.

mod dialogs;
pub mod dwindle;
mod geometry;
mod hold;
mod log;
mod pads;
mod pins;
pub mod scrolling;
mod selection;
mod slide;
mod tabs;
mod tissues;
mod undo;
mod unfold;
mod zones;

use std::collections::HashMap;

/// How far inside a scratchpad's outline its windows are cut, logical
/// units: the rim stays whole.
pub const PAD_INSET: f64 = 2.0;

pub use dwindle::Layout;
pub use geometry::{Axis, Point, Rect, Size};
pub use hold::{Beside, HOLDER};
pub use log::{Change, Log, Place};
pub use scrolling::Spot;
pub use slide::{Slide, Stop, give};
use scrolling::{Single, Strip};
pub use zones::{Border, Length, Plan, Preset, ZonePlan};

pub type WindowId = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RoomId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MonitorId(pub u64);

/// What the user sets, read from the config.
#[derive(Clone, Copy, Debug)]
pub struct Settings {
    /// Between windows, and between a window and its room's edge.
    pub gap: f64,
    /// A new column's width, as a share of its zone.
    pub column: f64,
    /// Between rooms on the plane: seen only when the camera draws back.
    pub room_gap: f64,
    /// A scrolling zone with one column shows it in its middle, as niri's
    /// `always-center-single-column` and Umbriel do.
    pub centre_single: bool,
    /// The layout a new room has, where its monitor says none.
    pub layout: Layout,
    /// A tissue's tray past its windows, and half the way between them
    /// (Bioma's tissue padding: its cells are that far from the tissue's
    /// edge and twice that from each other).
    pub tissue_margin: f64,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings { gap: 12.0, column: 0.5, room_gap: 64.0, centre_single: true, layout: Layout::Scrolling, tissue_margin: 2.0 }
    }
}

#[derive(Clone, Debug)]
pub struct Zone {
    pub axis: Axis,
    /// How its windows are laid out; the strip holds them either way.
    pub layout: Layout,
    /// What its preset says of it (zones.rs).
    column: Option<f64>,
    holds: Option<usize>,
    swaps: bool,
    main: bool,
    /// A rack: there while it has a window.
    rack: bool,
    strip: Strip,
}

impl Zone {
    fn new(axis: Axis, layout: Layout) -> Zone {
        Zone { axis, layout, column: None, holds: None, swaps: false, main: false, rack: false, strip: Strip::default() }
    }
}

#[derive(Clone, Debug)]
pub struct Room {
    pub id: RoomId,
    /// Declared rooms keep their name and stay when empty.
    pub name: Option<String>,
    /// The way "along" is in it: its monitor's when it was made.
    axis: Axis,
    /// How it is divided into its zones, and the preset that says so.
    part: zones::Part,
    preset: Option<String>,
    zones: Vec<Zone>,
    focused_zone: usize,
    /// Windows over the tiles, each with its rectangle from the room's
    /// corner; the last is on top.
    floating: Vec<(WindowId, Rect)>,
    /// The floating window last focused here, while the focus stayed on
    /// the floating ones.
    floating_focus: Option<WindowId>,
}

impl Room {
    /// No window in it.
    pub fn is_vacant(&self) -> bool {
        self.is_empty()
    }

    fn new(id: RoomId, axis: Axis, layout: Layout) -> Room {
        Room { id, name: None, axis, part: zones::Part::Zone(0), preset: None, zones: vec![Zone::new(axis, layout)], focused_zone: 0, floating: Vec::new(), floating_focus: None }
    }

    /// How its zone with the focus lays out its windows.
    pub fn layout(&self) -> Layout {
        self.zones[self.focused_zone].layout
    }

    fn is_empty(&self) -> bool {
        self.zones.iter().all(|z| z.strip.is_empty()) && self.floating.is_empty()
    }

    /// Its windows, the tiled ones first, then the floating ones from the
    /// bottom up.
    pub fn windows(&self) -> impl Iterator<Item = WindowId> + '_ {
        self.zones.iter().flat_map(|z| z.strip.windows()).chain(self.floating.iter().map(|(w, _)| *w))
    }

    /// The tiled window that has, or last had, the focus here.
    fn tile_focus(&self) -> Option<WindowId> {
        self.zones[self.focused_zone].strip.focused()
    }

    /// The window that has, or last had, the focus here.
    fn focus_here(&self) -> Option<WindowId> {
        self.floating_focus
            .or_else(|| self.tile_focus())
            // Its zone emptied: the main one's, or any.
            .or_else(|| self.zones[self.main_zone()].strip.focused())
            .or_else(|| self.zones.iter().find_map(|z| z.strip.focused()))
    }

    fn find(&self, w: WindowId) -> Option<(usize, scrolling::Spot)> {
        self.zones.iter().enumerate().find_map(|(i, z)| Some((i, z.strip.find(w)?)))
    }
}

#[derive(Clone, Debug)]
pub struct Monitor {
    pub id: MonitorId,
    pub name: String,
    /// Its size in logical units: every room on it has this size.
    pub size: Size,
    /// What windows are laid out in, inside each of its rooms: the whole
    /// room but what bars and docks keep for themselves (layer-shell's
    /// exclusive zones).
    pub usable: Rect,
    /// The axis its rooms scroll along; they line up across it.
    pub axis: Axis,
    /// The layout its new rooms have.
    pub layout: Layout,
    /// How many of its pixels a logical unit is.
    pub scale: f64,
    rooms: Vec<RoomId>,
    active: usize,
}

impl Monitor {
    /// Its rooms, in their line's order.
    pub fn rooms(&self) -> &[RoomId] {
        &self.rooms
    }

    /// The room it shows.
    pub fn shown(&self) -> Option<RoomId> {
        self.rooms.get(self.active).copied()
    }
}

/// Where a monitor looks on the plane.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub centre: Point,
    /// 1 shows a room as big as the monitor; less draws back towards the map.
    pub zoom: f64,
}

/// A window's place on the plane.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub window: WindowId,
    pub rect: Rect,
    pub room: RoomId,
    pub floating: bool,
    /// Over the rooms: a scratchpad's window.
    pub over: bool,
    /// Pinned: over everything, in every room (pins.rs).
    pub pinned: bool,
    /// The zone it is in, in a divided room: what it shows of itself past
    /// that is not seen.
    pub zone: Option<Rect>,
}

#[derive(Debug, Default)]
pub struct Space {
    pub settings: Settings,
    monitors: Vec<Monitor>,
    rooms: HashMap<RoomId, Room>,
    /// The monitor new windows open on: the one under the pointer.
    active: Option<MonitorId>,
    focused: Option<WindowId>,
    selection: Vec<WindowId>,
    /// Tissues of windows bound together (crate::tissues).
    tissues: Vec<Vec<WindowId>>,
    /// A room as it was when a change by hand began (crate::undo).
    marked: Option<Box<Room>>,
    /// The fullscreen windows, wherever they go: each strip is told again
    /// after a window moves (`tidy`).
    fullscreen: std::collections::HashSet<WindowId>,
    /// The rooms of monitors gone (unplugged, switched off, mirroring), each
    /// with the name of its own and whether it was the one shown there:
    /// where it returns when that comes back.
    away: HashMap<RoomId, (String, bool)>,
    log: Log,
    next: u64,
    pads: pads::Pads,
    /// The windows in every room (pins.rs).
    pins: pins::Pins,
    /// Windows in a rack, each with the one it is beside (zones.rs).
    racked: HashMap<WindowId, WindowId>,
    /// A window being moved by hand (hold.rs).
    lifted: Option<hold::Lifted>,
    /// The rest of its tissue, carried with it (hold.rs `Block`).
    block: Option<hold::Block>,
    /// The band over a window its group's tabs take (tabs.rs).
    bands: HashMap<WindowId, f64>,
    /// Dialogs, each with the window it belongs to (dialogs.rs).
    dialogs: HashMap<WindowId, WindowId>,
    /// Divided rooms laid out unfolded, as the overview shows them
    /// (unfold.rs).
    unfolded: bool,
}

impl Space {
    pub fn new(settings: Settings) -> Space {
        Space { settings, ..Space::default() }
    }

    fn id(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    // Monitors.

    pub fn add_monitor(&mut self, name: &str, size: Size, axis: Axis) -> MonitorId {
        let id = MonitorId(self.id());
        let room = RoomId(self.id());
        let layout = self.settings.layout;
        self.rooms.insert(room, Room::new(room, axis, layout));
        self.monitors.push(Monitor { id, name: name.to_owned(), size, usable: Rect::new(0.0, 0.0, size.w, size.h), axis, layout, scale: 1.0, rooms: vec![room], active: 0 });
        self.active.get_or_insert(id);
        self.bring_back(name);
        id
    }

    /// The rooms that waited elsewhere for the monitor just added, on it
    /// again in their order, with the windows they have now.
    fn bring_back(&mut self, name: &str) {
        let (mut home, mut shown) = (Vec::new(), None);
        for m in &mut self.monitors {
            let seen = m.rooms.get(m.active).copied();
            let away = &self.away;
            m.rooms.retain(|r| {
                let Some((_, was_shown)) = away.get(r).filter(|(n, _)| n == name) else { return true };
                if *was_shown {
                    shown = Some(*r);
                }
                home.push(*r);
                false
            });
            // The room in view stays in view, or the one that took its place.
            m.active = seen.and_then(|s| m.rooms.iter().position(|r| *r == s)).unwrap_or(m.active.min(m.rooms.len().saturating_sub(1)));
        }
        self.away.retain(|_, (n, _)| n != name);
        if home.is_empty() {
            return;
        }
        if let Some(m) = self.monitors.last_mut() {
            m.rooms.splice(0..0, home);
            m.active = shown.and_then(|s| m.rooms.iter().position(|r| *r == s)).unwrap_or(0);
        }
        // The focus stays with its window, wherever that went.
        if let Some(m) = self.focused.and_then(|w| self.room_of(w)).and_then(|r| self.monitor_of_room(r)) {
            self.active = Some(m);
        }
        self.tidy();
    }

    /// A monitor gone: its rooms join the first one left, where they wait
    /// for it to come back.
    pub fn remove_monitor(&mut self, id: MonitorId) {
        let Some(i) = self.monitors.iter().position(|m| m.id == id) else { return };
        let gone = self.monitors.remove(i);
        let shown = gone.rooms.get(gone.active).copied();
        for r in &gone.rooms {
            // One already away waits for its own, not for this.
            self.away.entry(*r).or_insert_with(|| (gone.name.clone(), Some(*r) == shown));
        }
        if let Some(first) = self.monitors.first_mut() {
            let keep: Vec<RoomId> = gone.rooms.into_iter().filter(|r| !self.rooms[r].is_empty() || self.rooms[r].name.is_some()).collect();
            let at = first.rooms.len().saturating_sub(1);
            first.rooms.splice(at..at, keep);
        }
        if self.active == Some(id) {
            self.active = self.monitors.first().map(|m| m.id);
        }
        self.tidy();
    }

    /// A monitor's new size (a mode, a scale, a nested window resized).
    pub fn set_monitor_size(&mut self, id: MonitorId, size: Size) {
        if let Some(m) = self.monitor_mut(id) {
            m.size = size;
            m.usable = Rect::new(0.0, 0.0, size.w, size.h);
        }
        self.focus_again();
    }

    /// What windows may use of a monitor's rooms (layer-shell's exclusive
    /// zones taken away), from the room's corner. Set after its size.
    pub fn set_monitor_usable(&mut self, id: MonitorId, usable: Rect) {
        if let Some(m) = self.monitor_mut(id) {
            m.usable = usable;
        }
        self.focus_again();
    }

    pub fn monitors(&self) -> &[Monitor] {
        &self.monitors
    }

    /// A room's place in its monitor's line, and the line's length.
    pub fn room_index(&self, room: RoomId) -> Option<(usize, usize)> {
        let (m, i) = self.room_home(room)?;
        Some((i, self.monitors[m].rooms.len()))
    }

    pub fn monitor(&self, id: MonitorId) -> Option<&Monitor> {
        self.monitors.iter().find(|m| m.id == id)
    }

    fn monitor_mut(&mut self, id: MonitorId) -> Option<&mut Monitor> {
        self.monitors.iter_mut().find(|m| m.id == id)
    }

    pub fn set_active_monitor(&mut self, id: MonitorId) {
        if self.monitor(id).is_some() {
            self.active = Some(id);
        }
    }

    pub fn active_monitor(&self) -> Option<MonitorId> {
        self.active
    }

    pub fn active_room(&self, monitor: MonitorId) -> Option<RoomId> {
        let m = self.monitor(monitor)?;
        m.rooms.get(m.active).copied()
    }

    /// Which monitor a room is on, and its place in that monitor's line.
    fn room_home(&self, room: RoomId) -> Option<(usize, usize)> {
        self.monitors.iter().enumerate().find_map(|(m, mon)| Some((m, mon.rooms.iter().position(|r| *r == room)?)))
    }

    /// The monitor whose line of rooms a room is in.
    pub fn monitor_of_room(&self, room: RoomId) -> Option<MonitorId> {
        if self.is_pad(room) {
            return self.pad_monitor();
        }
        if self.is_pin_room(room) {
            return self.pin_monitor(room);
        }
        self.room_home(room).map(|(m, _)| self.monitors[m].id)
    }

    // The plane.

    /// A room's rectangle on the plane. Monitors' lines sit side by side,
    /// left to right; a line runs down when its rooms scroll sideways, and
    /// sideways when they scroll down.
    pub fn room_rect(&self, room: RoomId) -> Option<Rect> {
        // The pinned windows' is laid over the one shown.
        if self.is_pin_room(room) {
            return self.active_room(self.pin_monitor(room)?).and_then(|r| self.room_rect(r));
        }
        let (m, i) = self.room_home(room)?;
        let g = self.settings.room_gap;
        let mut x = 0.0;
        for mon in &self.monitors[..m] {
            x += self.line_width(mon) + g;
        }
        let mon = &self.monitors[m];
        let (w, h) = (mon.size.w, mon.size.h);
        Some(match mon.axis.across() {
            Axis::Vertical => Rect::new(x, i as f64 * (h + g), w, h),
            Axis::Horizontal => Rect::new(x + i as f64 * (w + g), 0.0, w, h),
        })
    }

    fn line_width(&self, m: &Monitor) -> f64 {
        match m.axis.across() {
            Axis::Vertical => m.size.w,
            Axis::Horizontal => m.rooms.len() as f64 * (m.size.w + self.settings.room_gap) - self.settings.room_gap,
        }
    }

    /// Where a monitor's camera rests: on its active room, whole.
    pub fn camera(&self, monitor: MonitorId) -> Option<Camera> {
        let rect = self.room_rect(self.active_room(monitor)?)?;
        Some(Camera { centre: rect.centre(), zoom: 1.0 })
    }

    /// Every window's place on the plane.
    pub fn arrange(&self) -> Vec<Placed> {
        let gap = self.settings.gap;
        let mut out = Vec::new();
        for m in &self.monitors {
            for id in &m.rooms {
                let (Some(room), Some(rect)) = (self.rooms.get(id), self.room_rect(*id)) else { continue };
                let u = m.usable;
                let work = Rect::new(rect.x + u.x, rect.y + u.y, u.w, u.h);
                let divided = room.zones.len() > 1;
                let focus = if divided { room.tile_focus() } else { None };
                let single = match (divided, self.settings.centre_single) {
                    (true, _) => Single::Fill,
                    (false, true) => Single::Centre,
                    (false, false) => Single::AsIs,
                };
                // Unfolded, in the overview: each zone's windows in a row,
                // none cut (unfold.rs).
                let unfolded = if divided { self.unfolded_room(*id) } else { None };
                for (i, (zone, area)) in room.zones.iter().zip(room.zone_areas(work, gap, m.scale)).enumerate() {
                    let laid = unfolded.as_ref().and_then(|u| u.iter().find(|z| z.zone == i));
                    let placed = match laid {
                        Some(z) => z.windows.clone(),
                        None => self.zone_placed(zone, area, single),
                    };
                    // A fullscreen window is the whole room, exclusive zones
                    // and all, where its column is along the strip; in
                    // dwindle, or in one zone of several, the whole room
                    // while it has the focus.
                    let whole = |window: WindowId, r: Rect| -> Rect {
                        if !zone.strip.is_full(window) {
                            return r;
                        }
                        if divided {
                            return if focus == Some(window) { rect } else { r };
                        }
                        match (zone.layout, zone.axis) {
                            (Layout::Scrolling | Layout::Monocle, Axis::Horizontal) => Rect::new(rect.x + (r.x - area.x), rect.y, rect.w, rect.h),
                            (Layout::Scrolling | Layout::Monocle, Axis::Vertical) => Rect::new(rect.x, rect.y + (r.y - area.y), rect.w, rect.h),
                            (Layout::Dwindle, _) if zone.strip.focused() == Some(window) => rect,
                            (Layout::Dwindle, _) => r,
                        }
                    };
                    out.extend(placed.into_iter().map(|(window, r)| {
                        let rect = whole(window, r);
                        let zone = (divided && laid.is_none() && rect == r).then_some(area);
                        Placed { window, rect, room: *id, floating: false, over: false, pinned: false, zone }
                    }));
                }
                out.extend(room.floating.iter().map(|(window, r)| Placed { window: *window, rect: r.moved(Point { x: rect.x, y: rect.y }), room: *id, floating: true, over: false, pinned: false, zone: None }));
            }
        }
        // The scratchpad over the room its monitor shows, in its place;
        // hidden, past its edge.
        if let Some(m) = self.pad_monitor()
            && let Some(id) = self.pad()
            && let (Some(room), Some(area)) = (self.rooms.get(&id), self.pad_area(m, self.pads.on.is_some()))
        {
            let single = if self.settings.centre_single { Single::Centre } else { Single::AsIs };
            for zone in &room.zones {
                out.extend(zone.strip.arrange_single(area, Axis::Horizontal, gap, single).into_iter().map(|(window, rect)| {
                    let rect = if self.fullscreen.contains(&window) { Self::pad_filled(rect) } else { rect };
                    Placed { window, rect, room: id, floating: false, over: true, pinned: false, zone: None }
                }));
            }
            // Its dialogs over them; one fullscreen is all of it.
            out.extend(room.floating.iter().map(|(window, r)| {
                let rect = if self.fullscreen.contains(window) { Self::pad_filled(area) } else { r.moved(Point { x: area.x, y: area.y }) };
                Placed { window: *window, rect, room: id, floating: true, over: true, pinned: false, zone: None }
            }));
        }
        // The pinned windows last: over everything.
        for id in self.pin_rooms() {
            let (Some(room), Some(m), Some(rect)) = (self.rooms.get(&id), self.pin_monitor(id), self.room_rect(id)) else { continue };
            out.extend(room.floating.iter().map(|(window, r)| {
                let rect = if self.fullscreen.contains(window) { rect } else { self.pinned_at(id, m, *r).moved(Point { x: rect.x, y: rect.y }) };
                Placed { window: *window, rect, room: id, floating: true, over: false, pinned: true, zone: None }
            }));
        }
        // A group's window under its tabs' band, unless fullscreen.
        if !self.bands.is_empty() {
            for p in &mut out {
                if let Some(b) = self.bands.get(&p.window).filter(|_| !self.fullscreen.contains(&p.window)) {
                    let b = b.min(p.rect.h - 1.0).max(0.0);
                    p.rect.y += b;
                    p.rect.h -= b;
                }
            }
        }
        out
    }

    /// A zone's windows laid out in `area`, as its layout lays them.
    pub(crate) fn zone_placed(&self, zone: &Zone, area: Rect, single: Single) -> Vec<(WindowId, Rect)> {
        let gap = self.settings.gap;
        match zone.layout {
            Layout::Scrolling => self.in_tissues(&zone.strip, zone.axis, zone.strip.arrange_single(area, zone.axis, gap, single)),
            Layout::Dwindle => dwindle::arrange_shared(&zone.strip.windows().collect::<Vec<_>>(), area, gap, &|w| zone.strip.split_of(w)),
            Layout::Monocle => zone.strip.arrange_one(area, zone.axis, gap),
        }
    }

    /// The window at a point of the plane: a floating one over the tiles,
    /// the topmost first.
    pub fn window_at(&self, p: Point) -> Option<WindowId> {
        self.window_at_on(p, None)
    }

    /// The window at a point of what one monitor shows (`window_at` for
    /// its rooms alone). On the map's plane a room runs on past its
    /// monitor's edge, so another monitor's camera can stand over its
    /// columns out of sight: those are not under that monitor's pointer.
    pub fn window_at_on(&self, p: Point, monitor: Option<MonitorId>) -> Option<WindowId> {
        let mut placed = self.arrange();
        if let Some(m) = monitor {
            placed.retain(|w| self.monitor_of_room(w.room) == Some(m));
        }
        let shown = self.pads.on.is_some().then(|| self.pad()).flatten();
        // A scratchpad's window only on its plate: scrolled past it, it is
        // cut there.
        let pad = self.pads.on.and_then(|m| self.pad_area(m, true));
        let on_pad = |w: &&Placed| w.over && Some(w.room) == shown && w.rect.contains(p) && pad.is_some_and(|a| a.contains(p));
        placed
            .iter()
            .rev()
            .find(|w| w.pinned && w.rect.contains(p))
            .or_else(|| placed.iter().rev().filter(|w| w.floating).find(on_pad))
            .or_else(|| placed.iter().find(on_pad))
            .or_else(|| placed.iter().rev().find(|w| !w.over && w.floating && w.rect.contains(p))).or_else(|| placed.iter().find(|w| !w.over && !w.floating && w.rect.contains(p) && w.zone.is_none_or(|z| z.contains(p))))
            .map(|w| w.window)
    }

    // Windows.

    pub fn focused(&self) -> Option<WindowId> {
        self.focused
    }

    /// What an action applies to: the selection, or else the focused window.
    /// What a command acts on: the windows selected that are in sight, or
    /// else the focused one. A selection out of sight (in the hidden
    /// scratchpad, in a room no monitor shows) is kept for when it is seen
    /// again, but steers nothing meanwhile: its faint rings cannot say it
    /// is there (Akusen, 2026-12-14: a window selected and sent into the
    /// hidden scratchpad came out, and was closed, at keys meant for the
    /// window lit).
    pub fn targets(&self) -> Vec<WindowId> {
        let chosen = self.chosen();
        if chosen.is_empty() { self.focused.into_iter().collect() } else { chosen }
    }

    /// The windows selected that are in sight, in the order selected.
    pub fn chosen(&self) -> Vec<WindowId> {
        self.selection.iter().copied().filter(|w| self.in_sight(*w)).collect()
    }

    /// Whether a window is in a room a monitor shows, or in the scratchpad
    /// shown.
    pub fn in_sight(&self, w: WindowId) -> bool {
        let Some(room) = self.room_of(w) else { return false };
        if self.is_pin_room(room) {
            return true;
        }
        if self.is_pad(room) {
            return self.pads.on.is_some() && self.pad() == Some(room);
        }
        self.monitors.iter().any(|m| m.shown() == Some(room))
    }

    pub fn select(&mut self, w: WindowId, on: bool) {
        self.selection.retain(|x| *x != w);
        if on && self.place(w).is_some() {
            self.selection.push(w);
        }
    }

    pub fn clear_selection(&mut self) {
        self.selection.clear();
    }

    pub fn selection(&self) -> &[WindowId] {
        &self.selection
    }

    /// Where a window is.
    pub fn place(&self, w: WindowId) -> Option<Place> {
        self.rooms.values().find_map(|r| {
            let (zone, spot) = r.find(w)?;
            Some(Place { room: r.id, zone, spot })
        })
    }

    pub fn room_of(&self, w: WindowId) -> Option<RoomId> {
        self.place(w).map(|p| p.room).or_else(|| self.floating_room(w))
    }

    fn floating_room(&self, w: WindowId) -> Option<RoomId> {
        self.rooms.values().find(|r| r.floating.iter().any(|(x, _)| *x == w)).map(|r| r.id)
    }

    pub fn is_floating(&self, w: WindowId) -> bool {
        self.floating_room(w).is_some()
    }

    // Floating windows.

    /// A rectangle of `size` in the middle of a room's usable area, from
    /// the room's corner.
    fn centred(&self, room: RoomId, size: Size) -> Rect {
        let u = self.floor(room).unwrap_or_default();
        let (w, h) = (size.w.min(u.w).max(1.0), size.h.min(u.h).max(1.0));
        Rect::new((u.x + (u.w - w) / 2.0).round(), (u.y + (u.h - h) / 2.0).round(), w, h)
    }

    /// A new window, floating in the middle of the active room, focused.
    pub fn open_floating(&mut self, w: WindowId, size: Size) -> Option<RoomId> {
        let room = self.active_room(self.active?)?;
        self.open_floating_in(w, room, size)
    }

    /// A new window floating in the middle of `room`, focused.
    pub fn open_floating_in(&mut self, w: WindowId, room: RoomId, size: Size) -> Option<RoomId> {
        let rect = self.centred(room, size);
        self.rooms.get_mut(&room)?.floating.push((w, rect));
        self.focus(w);
        self.tidy();
        Some(room)
    }

    /// A tiled window made floating in its room, in the middle, at `size`;
    /// a floating one tiled again where the room's focus is.
    pub fn toggle_floating(&mut self, w: WindowId, size: Size) {
        // Pinned, it is let go first: tiled in the room shown.
        if self.is_pinned(w) {
            self.toggle_pinned(w);
            if !self.is_floating(w) {
                return;
            }
        }
        let before = self.room_of(w).and_then(|r| self.rooms.get(&r)).cloned();
        if let Some(room) = self.floating_room(w) {
            let r = self.rooms.get_mut(&room).expect("found above");
            r.floating.retain(|(x, _)| *x != w);
            r.floating_focus = None;
            let zone = r.zone_for_new();
            let width = r.zones[zone].column.unwrap_or(self.settings.column);
            self.open_beside(room, zone, w, width);
        } else if let Some(from) = self.take(w) {
            let rect = self.centred(from.room, size);
            self.rooms.get_mut(&from.room).expect("its room").floating.push((w, rect));
        }
        if let Some(before) = before {
            self.record_room(before);
        }
        self.focus(w);
        self.tidy();
    }

    /// A floating window at a new size, put back in the middle of its
    /// room: what its first picture does, the size being its client's.
    pub fn recentre_floating(&mut self, w: WindowId, size: Size) {
        let Some(room) = self.floating_room(w) else { return };
        let rect = match self.pin_monitor(room) {
            Some(m) => self.corner(m, size),
            None => self.centred(room, size),
        };
        if let Some((_, r)) = self.rooms.get_mut(&room).and_then(|r| r.floating.iter_mut().find(|(x, _)| *x == w)) {
            *r = rect;
        }
    }

    /// A floating window moved by hand.
    pub fn move_floating(&mut self, w: WindowId, by: Point) {
        let Some(room) = self.floating_room(w) else { return };
        if let Some((_, r)) = self.rooms.get_mut(&room).and_then(|r| r.floating.iter_mut().find(|(x, _)| *x == w)) {
            *r = r.moved(by);
        }
    }

    /// A floating window's size, as its client chose it.
    /// `size` no larger than the screen a floating window is on (its
    /// usable part): no window is wider or taller than its screen.
    pub fn fit_floating(&self, w: WindowId, size: Size) -> Size {
        let Some(u) = self.floating_room(w).and_then(|r| self.floor(r)) else { return size };
        Size { w: size.w.min(u.w).max(1.0), h: size.h.min(u.h).max(1.0) }
    }

    /// A floating window at another size, its corner kept. Whether it was
    /// one: the same size again moves nothing.
    pub fn resize_floating(&mut self, w: WindowId, size: Size) -> bool {
        let size = self.fit_floating(w, size);
        let Some(room) = self.floating_room(w) else { return false };
        let Some((_, r)) = self.rooms.get_mut(&room).and_then(|r| r.floating.iter_mut().find(|(x, _)| *x == w)) else { return false };
        let changed = (r.w, r.h) != (size.w, size.h);
        r.w = size.w;
        r.h = size.h;
        changed
    }

    // Named rooms.

    /// A room the config declares, by name, on a monitor: kept when empty,
    /// at the head of its line after the other declared ones. Declared
    /// again, the same room.
    pub fn declare_room(&mut self, monitor: MonitorId, name: &str) -> Option<RoomId> {
        if let Some(r) = self.room_named(name) {
            return Some(r);
        }
        let (axis, layout) = self.monitor(monitor).map(|m| (m.axis, m.layout))?;
        let id = RoomId(self.id());
        let mut room = Room::new(id, axis, layout);
        room.name = Some(name.to_owned());
        self.rooms.insert(id, room);
        let named = self.monitor(monitor)?.rooms.iter().take_while(|r| self.rooms[r].name.is_some()).count();
        let active = self.active_room(monitor);
        let m = self.monitor_mut(monitor)?;
        m.rooms.insert(named, id);
        m.active = active.and_then(|a| m.rooms.iter().position(|r| *r == a)).unwrap_or(0);
        self.tidy();
        Some(id)
    }

    /// A monitor just come (the session's start, a screen plugged in)
    /// shows the first room of its line, the topmost declared one, rather
    /// than the empty room it was given before the config's were declared
    /// below it (Akusen, 2026-12-09). Only while that empty room is what it
    /// shows: a room with windows, or a named one, stays. The focus is left
    /// where it is.
    pub fn show_first_room(&mut self, monitor: MonitorId) {
        let Some(m) = self.monitor(monitor) else { return };
        let (Some(&first), Some(&shown)) = (m.rooms.first(), m.rooms.get(m.active)) else { return };
        let blank = self.rooms.get(&shown).is_some_and(|r| r.name.is_none() && r.is_empty());
        let named = self.rooms.get(&first).is_some_and(|r| r.name.is_some());
        if first == shown || !blank || !named {
            return;
        }
        if let Some(m) = self.monitor_mut(monitor) {
            m.active = 0;
        }
        self.tidy();
    }

    pub fn room_named(&self, name: &str) -> Option<RoomId> {
        self.rooms.values().find(|r| r.name.as_deref() == Some(name)).map(|r| r.id)
    }

    /// A new tiled window in a given room, focused.
    pub fn open_in(&mut self, w: WindowId, room: RoomId) -> Option<Place> {
        // A scratchpad's windows take its whole width, and scroll.
        let width = if self.is_pad(room) { 1.0 } else { self.settings.column };
        let r = self.rooms.get_mut(&room)?;
        let zone = r.zone_for_new();
        let width = r.zones[zone].column.unwrap_or(width);
        let spot = self.open_beside(room, zone, w, width);
        let place = Place { room, zone, spot };
        self.log.record(vec![Change::Moved { window: w, from: None, to: Some(place) }]);
        self.focus(w);
        self.swap_in(w);
        self.tidy();
        self.place(w)
    }

    /// A new tiled window at a given spot of a room's zone, focused: a
    /// column of its own there, or a row of a column that is there (the
    /// nearest place that exists, as [`Strip::put`] takes it).
    pub fn open_at(&mut self, w: WindowId, room: RoomId, zone: usize, spot: Spot) -> Option<Place> {
        let width = if self.is_pad(room) { 1.0 } else { self.settings.column };
        let r = self.rooms.get_mut(&room)?;
        let zone = zone.min(r.zones.len() - 1);
        let width = r.zones[zone].column.unwrap_or(width);
        r.zones[zone].strip.put(w, spot, width);
        let place = Place { room, zone, spot: r.zones[zone].strip.find(w)? };
        self.log.record(vec![Change::Moved { window: w, from: None, to: Some(place) }]);
        self.focus(w);
        self.tidy();
        Some(place)
    }

    /// A new window, on the active monitor's active room, focused.
    pub fn open(&mut self, w: WindowId) -> Option<Place> {
        let room = self.active_room(self.active?)?;
        let width = self.settings.column;
        let r = self.rooms.get_mut(&room)?;
        let zone = r.zone_for_new();
        let width = r.zones[zone].column.unwrap_or(width);
        let spot = self.open_beside(room, zone, w, width);
        let place = Place { room, zone, spot };
        self.log.record(vec![Change::Moved { window: w, from: None, to: Some(place) }]);
        self.focus(w);
        self.swap_in(w);
        self.tidy();
        self.place(w)
    }

    /// A new window's spot in a zone's strip, put there: after the focused
    /// column, or after the last window of the focused window's tissue
    /// when it lies side by side there (Akusen 2026-12-14: a tissue is
    /// one window, nothing opens inside it).
    pub(crate) fn open_beside(&mut self, room: RoomId, zone: usize, w: WindowId, width: f64) -> Spot {
        let focused = self.rooms.get(&room).and_then(|r| r.zones[zone].strip.focused());
        let after = focused.and_then(|f| self.tissue_lying(f).last().copied());
        let strip = &mut self.rooms.get_mut(&room).expect("the room asked").zones[zone].strip;
        match after.and_then(|a| strip.find(a)) {
            Some(s) => {
                let spot = Spot { column: s.column + 1, row: 0, alone: true };
                strip.put(w, spot, width);
                spot
            }
            None => strip.open(w, width),
        }
    }

    /// A window gone; the one beside it takes the focus.
    pub fn close(&mut self, w: WindowId) {
        self.dialogs.remove(&w);
        // Carried with a window moved by hand: it lands nowhere.
        if self.uncarry(w) {
            self.selection.retain(|x| *x != w);
            self.leave_tissue(w);
            return;
        }
        if let Some(room) = self.floating_room(w) {
            let r = self.rooms.get_mut(&room).expect("found above");
            r.floating.retain(|(x, _)| *x != w);
            if r.floating_focus == Some(w) {
                r.floating_focus = r.floating.last().map(|(x, _)| *x);
            }
            self.selection.retain(|x| *x != w);
            self.leave_tissue(w);
            if self.focused == Some(w) {
                // A pinned one's: the room under it.
                let room = if self.is_pin_room(room) { self.pin_monitor(room).and_then(|m| self.active_room(m)) } else { Some(room) };
                self.focused = room.and_then(|r| self.rooms.get(&r)).and_then(Room::focus_here);
            }
            self.tidy();
            return;
        }
        let Some(from) = self.take(w) else { return };
        self.selection.retain(|x| *x != w);
        self.leave_tissue(w);
        self.log.record(vec![Change::Moved { window: w, from: Some(from), to: None }]);
        if self.focused == Some(w) {
            self.focused = self.rooms.get(&from.room).and_then(Room::focus_here);
        }
        // The column that takes its place seen whole: a fullscreen one
        // closed had scrolled the strip to itself, and left it showing
        // nothing (Akusen, 2026-12-09: Telegram's picture viewer).
        self.pull_back_zone(from.room, from.zone);
        self.keep_in_view(from.room);
        // Where the windows beside swap with the main zone's, and it was
        // the last there, the one that takes the focus takes its place.
        if let Some(f) = self.focused.filter(|f| self.room_of(*f) == Some(from.room))
            && self.rooms.get(&from.room).is_some_and(|r| r.zones[r.main_zone()].strip.is_empty())
        {
            self.swap_in(f);
        }
        self.tidy();
    }

    fn take(&mut self, w: WindowId) -> Option<Place> {
        let place = self.place(w)?;
        self.rooms.get_mut(&place.room)?.zones[place.zone].strip.take(w);
        Some(place)
    }

    fn put(&mut self, w: WindowId, place: Place) {
        let width = self.settings.column;
        if let Some(r) = self.rooms.get_mut(&place.room) {
            let zone = place.zone.min(r.zones.len() - 1);
            r.zones[zone].strip.put(w, place.spot, width);
        }
    }

    /// The area a tiled window's zone lays its windows out in, on the plane.
    fn zone_area(&self, place: Place) -> Option<Rect> {
        self.zone_areas(place.room).into_iter().nth(place.zone)
    }

    /// In a dwindle zone, the cut under one edge of `w` (`vertical`: its
    /// left or right edge; else its top or bottom, `far` the right or the
    /// bottom one): its own or one made before it. None where the edge is
    /// the zone's.
    pub fn dwindle_cut(&self, w: WindowId, vertical: bool, far: bool) -> Option<dwindle::Cut> {
        let place = self.place(w)?;
        let zone = &self.rooms.get(&place.room)?.zones[place.zone];
        if zone.layout != Layout::Dwindle {
            return None;
        }
        let gap = self.settings.gap;
        let area = self.zone_area(place)?;
        let windows: Vec<WindowId> = zone.strip.windows().collect();
        let share = |x: WindowId| zone.strip.split_of(x);
        let r = dwindle::arrange_shared(&windows, area, gap, &share).into_iter().find(|(x, _)| *x == w)?.1;
        let (line, from, to) = match (vertical, far) {
            (true, true) => (r.x + r.w + gap / 2.0, r.y, r.y + r.h),
            (true, false) => (r.x - gap / 2.0, r.y, r.y + r.h),
            (false, true) => (r.y + r.h + gap / 2.0, r.x, r.x + r.w),
            (false, false) => (r.y - gap / 2.0, r.x, r.x + r.w),
        };
        dwindle::cuts(&windows, area, gap, &share).into_iter().find(|c| {
            let (a, b) = if c.vertical { (c.region.y, c.region.y + c.region.h) } else { (c.region.x, c.region.x + c.region.w) };
            c.vertical == vertical && (c.at - line).abs() < 1.0 && a < to - 0.5 && b > from + 0.5
        })
    }

    /// A dwindle cut's line moved to `at` (along the plane's x for a
    /// vertical one, y otherwise): what its window takes of it changes.
    pub fn move_dwindle_cut(&mut self, cut: &dwindle::Cut, at: f64) {
        let share = dwindle::share_at(cut, at, self.settings.gap);
        let Some(place) = self.place(cut.window) else { return };
        if let Some(r) = self.rooms.get_mut(&place.room) {
            r.zones[place.zone].strip.set_split(cut.window, share);
        }
    }

    /// A tiled window fullscreen or not: its column takes the zone's whole
    /// length (scrolling) and it the whole room; shown again if focused.
    pub fn set_fullscreen(&mut self, w: WindowId, on: bool) {
        if on {
            self.fullscreen.insert(w);
        } else {
            self.fullscreen.remove(&w);
        }
        let Some(place) = self.place(w) else { return };
        if let Some(r) = self.rooms.get_mut(&place.room) {
            r.zones[place.zone].strip.set_full(w, on);
        }
        if self.focused == Some(w) {
            self.focus_again();
        }
    }

    /// Whether a fullscreen window covers its screen: a floating one
    /// always; a tiled one while its column is the one its zone shows
    /// (in dwindle, while it is focused), as niri does.
    pub fn covers(&self, w: WindowId) -> bool {
        let Some(place) = self.place(w) else { return true };
        let Some(r) = self.rooms.get(&place.room) else { return true };
        if r.zones.len() > 1 {
            return r.tile_focus() == Some(w);
        }
        let zone = &r.zones[place.zone];
        match zone.layout {
            Layout::Scrolling => zone.strip.in_focused_column(w),
            Layout::Dwindle | Layout::Monocle => zone.strip.focused() == Some(w),
        }
    }

    pub fn focus(&mut self, w: WindowId) {
        if let Some(room) = self.floating_room(w) {
            self.focused = Some(w);
            let r = self.rooms.get_mut(&room).expect("found above");
            // Raised: the focused floating window is on top.
            if let Some(i) = r.floating.iter().position(|(x, _)| *x == w) {
                let f = r.floating.remove(i);
                r.floating.push(f);
            }
            r.floating_focus = Some(w);
            if let Some((m, i)) = self.room_home(room) {
                self.monitors[m].active = i;
            }
            self.bring_pad(room);
            // Its dialogs raised with it, over it.
            self.dialogs_over();
            return;
        }
        let Some(place) = self.place(w) else { return };
        self.focused = Some(w);
        if let Some(r) = self.rooms.get_mut(&place.room) {
            r.floating_focus = None;
        }
        // A scratchpad's window brings its scratchpad.
        self.bring_pad(place.room);
        let Some(r) = self.rooms.get_mut(&place.room) else { return };
        r.focused_zone = place.zone;
        r.zones[place.zone].strip.focus(w);
        self.keep_in_view(place.room);
        // The room it is in becomes its monitor's active one.
        if let Some((m, i)) = self.room_home(place.room) {
            self.monitors[m].active = i;
        }
    }

    /// `w` focused where it stands, for a map of every room (the
    /// overview): no monitor shows another room, nothing scrolls, the
    /// scratchpad does not come. Its room remembers it as its last.
    pub fn focus_in_place(&mut self, w: WindowId) {
        if let Some(room) = self.floating_room(w) {
            self.rooms.get_mut(&room).expect("found above").floating_focus = Some(w);
            self.focused = Some(w);
            return;
        }
        let Some(place) = self.place(w) else { return };
        let Some(r) = self.rooms.get_mut(&place.room) else { return };
        r.floating_focus = None;
        r.focused_zone = place.zone;
        r.zones[place.zone].strip.focus(w);
        self.focused = Some(w);
    }

    /// The focus where a monitor shows it, after `focus_in_place`: seen
    /// whole in its room, or, in a room not shown, given to `monitor`'s.
    pub fn focus_seen(&mut self, monitor: MonitorId) {
        match self.focused.filter(|w| self.in_sight(*w)) {
            Some(w) => self.focus(w),
            None => {
                if let Some(room) = self.active_room(monitor) {
                    self.show_room(room);
                }
            }
        }
    }

    /// The focused window scrolled into view again, its place or its
    /// screen changed: not one in a room no monitor shows, which stays so.
    fn focus_again(&mut self) {
        if let Some(w) = self.focused.filter(|w| self.in_sight(*w)) {
            self.focus(w);
        }
    }

    /// A zone that lost a column scrolled back as far as its end allows,
    /// then so its focused column is seen whole.
    pub(crate) fn pull_back_zone(&mut self, room: RoomId, zone: usize) {
        let gap = self.settings.gap;
        let Some(length) = self.zone_length(room, zone) else { return };
        if let Some(z) = self.rooms.get_mut(&room).and_then(|r| r.zones.get_mut(zone)) {
            z.strip.pull_back(length, gap);
        }
        self.keep_zone_in_view(room, zone);
    }

    /// A room's focused zone scrolled so its focused column is seen whole.
    pub(crate) fn keep_in_view(&mut self, room: RoomId) {
        if let Some(zone) = self.rooms.get(&room).map(|r| r.focused_zone) {
            self.keep_zone_in_view(room, zone);
        }
    }

    /// One of its zones, as `keep_in_view`.
    fn keep_zone_in_view(&mut self, room: RoomId, zone: usize) {
        let gap = self.settings.gap;
        let Some(length) = self.zone_length(room, zone) else { return };
        if let Some(z) = self.rooms.get_mut(&room).and_then(|r| r.zones.get_mut(zone)) {
            z.strip.keep_in_view(length, gap);
        }
    }

    /// The focused column in the middle of its zone.
    pub fn center_column(&mut self) {
        let Some(place) = self.focused.and_then(|w| self.place(w)) else { return };
        let Some(length) = self.zone_length(place.room, place.zone) else { return };
        let gap = self.settings.gap;
        let Some(r) = self.rooms.get_mut(&place.room) else { return };
        r.zones[place.zone].strip.center(length, gap);
    }

    /// The window beside the focused one in its zone, `by` places along its
    /// room's axis (`across`: across it); none past the zone's edge. The
    /// strip's own focus goes with it in a scrolling zone.
    fn beside(&mut self, by: isize, across: bool) -> Option<WindowId> {
        let w = self.focused?;
        let place = self.place(w)?;
        let (dx, dy) = self.way(place.room, by, across);
        let placed: Vec<(WindowId, Rect)> = if self.rooms[&place.room].zones[place.zone].layout == Layout::Dwindle {
            let strip = &self.rooms[&place.room].zones[place.zone].strip;
            self.arrange().into_iter().filter(|p| p.room == place.room && strip.contains(p.window)).map(|p| (p.window, p.rect)).collect()
        } else {
            Vec::new()
        };
        let zone = &mut self.rooms.get_mut(&place.room)?.zones[place.zone];
        // Along the zone's own axis: its columns, or its windows in turn.
        let along = (zone.axis == Axis::Horizontal) == (dx != 0);
        let found = match zone.layout {
            Layout::Dwindle => dwindle::neighbour(&placed, w, dx, dy),
            Layout::Scrolling if along => zone.strip.focus_column(by),
            Layout::Scrolling => zone.strip.focus_row(by),
            Layout::Monocle if along => zone.strip.in_turn(w, by),
            Layout::Monocle => None,
        };
        found.filter(|x| *x != w)
    }

    /// The focus `by` places along its room's axis, or across it: in its
    /// zone, or past its edge in the one beside.
    fn step(&mut self, by: isize, across: bool) {
        let Some(w) = self.focused else { return };
        let Some(place) = self.place(w) else { return };
        // Unfolded, by where the windows lie.
        if let Some(found) = self.unfolded_beside(w, place.room, self.way(place.room, by, across)) {
            if let Some(x) = found {
                self.focus(x);
            }
            return;
        }
        match self.beside(by, across) {
            Some(w) => self.focus(w),
            None => {
                let way = self.way(place.room, by, across);
                self.focus_beside_zone(way);
            }
        }
    }

    /// The focused window (with its column, along a scrolling zone) moved
    /// `by` places along its room's axis, or across it: in its zone, or
    /// past its edge into the one beside.
    fn shift(&mut self, by: isize, across: bool) {
        let Some(w) = self.focused else { return };
        let Some(place) = self.place(w) else { return };
        let way = self.way(place.room, by, across);
        if let Some(found) = self.unfolded_beside(w, place.room, way) {
            self.shift_unfolded(place, way, found);
            return;
        }
        let zone = &self.rooms[&place.room].zones[place.zone];
        let along = (zone.axis == Axis::Horizontal) == (way.0 != 0);
        match zone.layout {
            // A tissue on the way is stepped over whole, as one window.
            Layout::Scrolling if along => {
                let steps = self.tissue_ahead(w, place, by);
                self.reshape(|strip, _| strip.move_column(by * steps).is_some());
            }
            Layout::Scrolling => self.reshape(|strip, _| strip.move_row(by)),
            Layout::Dwindle | Layout::Monocle => {
                if let Some(other) = self.beside(by, across) {
                    self.reshape(|strip, _| strip.swap(other));
                }
            }
        }
        if self.place(w) == Some(place) && self.rooms[&place.room].zones.len() > 1 {
            self.move_beside_zone(way);
        }
    }

    /// `shift` in a divided room unfolded: toward `next`, the window that
    /// lies the way given there. In its zone: its column's other window
    /// changes places with it, another column's swaps with its column (a
    /// strip's), else the two swap; with none there, or another zone's,
    /// the window goes to the zone beside that way, as it lies unfolded.
    fn shift_unfolded(&mut self, place: Place, way: (i32, i32), next: Option<WindowId>) {
        let to = next.and_then(|n| Some((n, self.place(n)?))).filter(|(_, p)| p.room == place.room && p.zone == place.zone);
        let Some((n, there)) = to else {
            self.move_beside_zone(way);
            return;
        };
        let sign = |a: usize, b: usize| if b > a { 1 } else { -1 };
        match self.rooms[&place.room].zones[place.zone].layout {
            Layout::Scrolling if there.spot.column == place.spot.column => {
                let by = sign(place.spot.row, there.spot.row);
                self.reshape(|strip, _| strip.move_row(by));
            }
            Layout::Scrolling => {
                let by = sign(place.spot.column, there.spot.column);
                self.reshape(|strip, _| strip.move_column(by).is_some());
            }
            Layout::Dwindle | Layout::Monocle => self.reshape(|strip, _| strip.swap(n)),
        }
    }

    /// The room the focused window is in (or the active monitor's shown
    /// one) laid out as `layout`; the room `by` layouts along when None.
    pub fn set_room_layout(&mut self, room: RoomId, layout: Layout) {
        // A divided room's zones have the layouts its preset says.
        if let Some(r) = self.rooms.get_mut(&room).filter(|r| r.zones.len() == 1) {
            r.zones[0].layout = layout;
        }
        if let Some(w) = self.focused {
            self.focus(w);
        }
    }

    /// The room the focus is in, or the active monitor shows.
    pub fn current_room(&self) -> Option<RoomId> {
        {
            let own = self.focused.and_then(|w| self.room_of(w));
            match own.filter(|r| self.is_pin_room(*r)) {
                Some(pins) => self.pin_monitor(pins).and_then(|m| self.active_room(m)),
                None => own,
            }
        }
        .or_else(|| self.active.and_then(|m| self.active_room(m)))
    }

    /// A monitor's rooms laid out as `layout`, its new ones too. Only when
    /// it changes: a reload that leaves it as it was keeps the layout a
    /// room was given by hand (`set_room_layout`).
    pub fn set_monitor_layout(&mut self, monitor: MonitorId, layout: Layout) {
        let Some(m) = self.monitor_mut(monitor) else { return };
        if m.layout == layout {
            return;
        }
        m.layout = layout;
        let rooms = m.rooms.clone();
        for r in rooms {
            if let Some(room) = self.rooms.get_mut(&r).filter(|r| r.zones.len() == 1) {
                room.zones[0].layout = layout;
            }
        }
        self.tidy();
    }

    /// The column `by` places away, focused; past the zone's last, the zone
    /// beside.
    pub fn focus_column(&mut self, by: isize) {
        self.step(by, false);
    }

    /// The focused column moved `by` places, its tissue with it.
    pub fn move_column(&mut self, by: isize) {
        if self.move_tissue(by) {
            return;
        }
        self.shift(by, false);
    }

    /// The window `by` rows away in the focused window's column, focused.
    pub fn focus_row(&mut self, by: isize) {
        self.step(by, true);
    }

    /// The focused window moved `by` rows inside its column.
    pub fn move_row(&mut self, by: isize) {
        self.shift(by, true);
    }

    /// The focused window into the column on its `side` (−1 before, 1
    /// after).
    pub fn join_column(&mut self, side: isize) {
        self.reshape(|strip, _| strip.join_column(side));
    }

    /// The focused window out of its column, into one of its own on its
    /// `side`.
    pub fn leave_column(&mut self, side: isize) {
        self.reshape(|strip, width| strip.leave_column(side, width));
    }

    /// A change to the focused window's strip, recorded as the windows it
    /// moved; the focused window keeps the focus (and is kept in view).
    fn reshape(&mut self, change: impl FnOnce(&mut Strip, f64) -> bool) {
        let Some(w) = self.focused else { return };
        let Some(place) = self.place(w) else { return };
        let width = self.settings.column;
        let Some(r) = self.rooms.get_mut(&place.room) else { return };
        let strip = &mut r.zones[place.zone].strip;
        let before: Vec<_> = strip.windows().filter_map(|x| Some((x, strip.find(x)?))).collect();
        if !change(strip, width) {
            return;
        }
        let changes = before
            .into_iter()
            .filter_map(|(x, spot)| {
                let now = strip.find(x)?;
                (now != spot).then_some(Change::Moved {
                    window: x,
                    from: Some(Place { spot, ..place }),
                    to: Some(Place { spot: now, ..place }),
                })
            })
            .collect();
        self.log.record(changes);
        self.focus(w);
    }

    /// A tiled window's zone: its axis, its length along it (on its
    /// monitor), and its layout.
    pub fn zone_of(&self, w: WindowId) -> Option<(Axis, f64, Layout)> {
        let place = self.place(w)?;
        let zone = &self.rooms.get(&place.room)?.zones[place.zone];
        Some((zone.axis, self.zone_length(place.room, place.zone)?, zone.layout))
    }

    /// The windows of a tiled window's column, in order.
    pub fn column_of(&self, w: WindowId) -> Vec<WindowId> {
        let Some(place) = self.place(w) else { return Vec::new() };
        self.rooms.get(&place.room).map(|r| r.zones[place.zone].strip.column_of(w)).unwrap_or_default()
    }

    /// The weight a hand gave a tiled window across its zone's axis, in
    /// its column (logical units, as `set_column_heights` takes them).
    pub fn window_height(&self, w: WindowId) -> Option<f64> {
        let place = self.place(w)?;
        self.rooms.get(&place.room)?.zones[place.zone].strip.height_of(w)
    }

    /// The share of what it cuts a hand gave a tiled window in dwindle.
    pub fn window_split(&self, w: WindowId) -> Option<f64> {
        let place = self.place(w)?;
        self.rooms.get(&place.room)?.zones[place.zone].strip.hand_split(w)
    }

    /// A tiled window's share of what it cuts in dwindle, as a hand left it.
    pub fn set_window_split(&mut self, w: WindowId, share: f64) {
        let Some(place) = self.place(w) else { return };
        if let Some(r) = self.rooms.get_mut(&place.room) {
            r.zones[place.zone].strip.set_split(w, share);
        }
    }

    /// The windows of a tiled window's column weighed across its zone's
    /// axis (each takes its weight over their sum).
    pub fn set_column_heights(&mut self, w: WindowId, weights: &[(WindowId, f64)]) {
        let Some(place) = self.place(w) else { return };
        if let Some(r) = self.rooms.get_mut(&place.room) {
            r.zones[place.zone].strip.set_heights(weights);
        }
    }

    /// How wide a tiled window's column is, a share of its zone.
    pub fn column_width(&self, w: WindowId) -> Option<f64> {
        let place = self.place(w)?;
        self.rooms.get(&place.room)?.zones[place.zone].strip.width_of(w)
    }

    /// A window's column `width` wide (a share of its zone), as a rule
    /// opens it: not a change to undo.
    pub fn set_window_width(&mut self, w: WindowId, width: f64) {
        let Some(place) = self.place(w) else { return };
        if let Some(r) = self.rooms.get_mut(&place.room) {
            r.zones[place.zone].strip.set_width(w, width);
        }
        if self.focused == Some(w) {
            self.focus_again();
        }
    }

    /// The focused column as wide as its zone, or back to its width.
    pub fn toggle_maximized(&mut self) {
        let Some(w) = self.focused else { return };
        let Some(place) = self.place(w) else { return };
        let Some(r) = self.rooms.get_mut(&place.room) else { return };
        if let Some((from, to)) = r.zones[place.zone].strip.toggle_maximized() {
            self.log.record(vec![Change::Resized { window: w, from, to }]);
        }
        self.focus(w);
    }

    /// The focused column to the next of these widths (shares of its zone,
    /// narrowest first), from the narrowest again after the widest.
    pub fn cycle_width(&mut self, widths: &[f64]) {
        self.resize(|now| widths.iter().copied().find(|w| *w > now + 0.01).or(widths.first().copied()).unwrap_or(now));
    }

    /// The focused column `by` (a share of its zone) wider, or narrower.
    pub fn resize_column(&mut self, by: f64) {
        self.resize(|now| now + by);
    }

    fn resize(&mut self, to: impl FnOnce(f64) -> f64) {
        let Some(w) = self.focused else { return };
        let Some(place) = self.place(w) else { return };
        let Some(r) = self.rooms.get_mut(&place.room) else { return };
        let strip = &mut r.zones[place.zone].strip;
        let Some(from) = strip.width_of(w) else { return };
        strip.set_width(w, to(from));
        let now = strip.width_of(w).unwrap_or(from);
        let mut changes = Vec::new();
        if (now - from).abs() > f64::EPSILON {
            changes.push(Change::Resized { window: w, from, to: now });
            // Its tissue's other columns by as much.
            self.resize_tissue(w, now - from, &mut changes);
        }
        if !changes.is_empty() {
            self.log.record(changes);
        }
        self.focus(w);
    }

    /// The targets sent to the room `by` places along their monitor's line,
    /// and the focus with them.
    pub fn send_to_room(&mut self, by: isize) {
        let Some(first) = self.targets().first().and_then(|w| self.room_of(*w)) else { return };
        let Some((m, i)) = self.room_home(first) else { return };
        let line = &self.monitors[m].rooms;
        let to = (i as isize + by).clamp(0, line.len() as isize - 1) as usize;
        self.send_to(line[to]);
    }

    /// The targets taken to the room at this place of their monitor's line
    /// (0 the first; past the end, the empty room that ends it).
    pub fn take_to_room(&mut self, index: usize) {
        let Some(first) = self.targets().first().and_then(|w| self.room_of(*w)) else { return };
        let Some((m, _)) = self.room_home(first) else { return };
        let line = &self.monitors[m].rooms;
        self.send_to(line[index.min(line.len() - 1)]);
    }

    /// The targets sent to a room (another monitor's too), and the focus
    /// with them.
    pub fn send_to(&mut self, room: RoomId) {
        let targets = self.with_tissues(self.targets());
        self.send_these(targets, room);
    }

    /// One window sent to a room, whatever is selected: a window dragged
    /// there in the overview. The focus goes with it.
    pub fn send_window_to(&mut self, w: WindowId, room: RoomId) {
        // Selected, the others selected go with it.
        let mut these = vec![w];
        these.extend(self.companions(w));
        let these = self.with_tissues(these);
        self.send_these(these, room);
    }

    fn send_these(&mut self, targets: Vec<WindowId>, room: RoomId) {
        let Some(first) = targets.first().and_then(|w| self.room_of(*w)) else { return };
        if room == first || !self.rooms.contains_key(&room) {
            return;
        }
        // A tissue lands as it lay, in its order and its widths (Akusen
        // 2026-12-14: sent, its windows came in another order).
        let targets = self.tissues_in_order(targets);
        let lit = self.focused.filter(|f| targets.contains(f));
        let pad = self.is_pad(room);
        let mut changes = Vec::new();
        for w in &targets {
            // A floating window keeps its rectangle in the new room; into
            // a scratchpad or out of it, its size, in the middle.
            if let Some(from) = self.floating_room(*w) {
                // Pinned, it is in every room of a monitor already: sent to
                // another's, it is pinned there.
                let room = if self.is_pin_room(from) && !pad {
                    match self.monitor_of_room(room).and_then(|m| self.pin_room(m)) {
                        Some(r) if r != from => r,
                        _ => continue,
                    }
                } else {
                    room
                };
                let r = self.rooms.get_mut(&from).expect("found above");
                let Some(i) = r.floating.iter().position(|(x, _)| x == w) else { continue };
                let mut f = r.floating.remove(i);
                if r.floating_focus == Some(*w) {
                    r.floating_focus = None;
                }
                if pad || self.is_pad(from) {
                    f.1 = self.centred(room, Size { w: f.1.w, h: f.1.h });
                }
                self.rooms.get_mut(&room).expect("in the line").floating.push(f);
                continue;
            }
            // Its width goes with it (Akusen: sent to the room beside, a
            // column widened by hand came back to half), unless it was its
            // zone's, one that sets its columns' width.
            let own = self.place(*w).and_then(|p| {
                let z = &self.rooms.get(&p.room)?.zones[p.zone];
                (z.column.is_none() || self.tissue_of(*w).is_some()).then(|| z.strip.width_of(*w)).flatten()
            });
            let Some(from) = self.take(*w) else { continue };
            let r = self.rooms.get_mut(&room).unwrap();
            let zone = r.zone_for_new();
            let width = if pad { 1.0 } else { r.zones[zone].column.or(own).unwrap_or(self.settings.column) };
            let spot = self.open_beside(room, zone, *w, width);
            changes.push(Change::Moved { window: *w, from: Some(from), to: Some(Place { room, zone, spot }) });
        }
        self.log.record(changes);
        // What is racked beside one of them goes along.
        for w in &targets {
            self.bring_rack(*w, room);
        }
        if let Some(w) = lit.or(targets.last().copied()) {
            self.focus(w);
        }
        self.tidy();
    }

    /// A room shown on its monitor, its remembered window focused: what a
    /// click on a workspace does.
    pub fn show_room(&mut self, room: RoomId) {
        let Some((m, i)) = self.room_home(room) else { return };
        self.monitors[m].active = i;
        self.active = Some(self.monitors[m].id);
        self.focused = self.rooms.get(&room).and_then(Room::focus_here);
        self.keep_in_view(room);
        self.tidy();
    }

    /// The room's window that has, or last had, the focus.
    pub fn room_focus(&self, room: RoomId) -> Option<WindowId> {
        self.rooms.get(&room).and_then(Room::focus_here)
    }

    pub fn room(&self, id: RoomId) -> Option<&Room> {
        self.rooms.get(&id)
    }

    /// The monitor's camera moved to the room `by` places along its line.
    pub fn switch_room(&mut self, monitor: MonitorId, by: isize) {
        let Some(m) = self.monitor_mut(monitor) else { return };
        let to = (m.active as isize + by).clamp(0, m.rooms.len() as isize - 1) as usize;
        m.active = to;
        let room = m.rooms[to];
        self.focus_shown(monitor, room);
        self.tidy();
    }

    /// The monitor's camera moved to the room at this place of its line (0
    /// the first; past the end, the empty room that ends it).
    pub fn go_to_room(&mut self, monitor: MonitorId, index: usize) {
        let Some(m) = self.monitor_mut(monitor) else { return };
        m.active = index.min(m.rooms.len() - 1);
        let room = m.rooms[m.active];
        self.focus_shown(monitor, room);
        self.tidy();
    }

    /// The last change that can be undone, undone. Windows opened or closed
    /// are never undone (that would close or need an application); they are
    /// passed over.
    pub fn undo(&mut self) -> bool {
        while let Some(changes) = self.log.pop() {
            let mut any = false;
            // What `redo` does again, in the order it does it.
            let mut again = Vec::new();
            for c in changes.into_iter().rev() {
                match c {
                    Change::Moved { window, from: Some(from), to: Some(to) } => {
                        if self.take(window).is_some() {
                            self.put(window, from);
                            any = true;
                            again.push(Change::Moved { window, from: Some(from), to: Some(to) });
                        }
                    }
                    Change::Resized { window, from, to } => {
                        let Some(place) = self.place(window) else { continue };
                        let Some(r) = self.rooms.get_mut(&place.room) else { continue };
                        r.zones[place.zone].strip.set_width(window, from);
                        any = true;
                        again.push(Change::Resized { window, from, to });
                    }
                    Change::Room(snapshot) => {
                        let now = self.rooms.get(&snapshot.0.id).cloned();
                        if self.restore_room(snapshot)
                            && let Some(now) = now
                        {
                            any = true;
                            again.push(Change::Room(undo::Snapshot(Box::new(now))));
                        }
                    }
                    Change::Moved { .. } => {}
                }
            }
            if any {
                again.reverse();
                self.log.undid(again);
                if let Some(w) = self.focused {
                    self.focus(w);
                }
                self.tidy();
                return true;
            }
        }
        false
    }

    pub fn log(&self) -> &Log {
        &self.log
    }

    /// These rooms first on their monitor's line, in this order, the others
    /// after them as they were: the session restored puts its rooms back in
    /// their places whatever order their windows came in.
    pub fn order_rooms(&mut self, monitor: MonitorId, first: &[RoomId]) {
        let Some(m) = self.monitors.iter().position(|x| x.id == monitor) else { return };
        let active = self.monitors[m].rooms.get(self.monitors[m].active).copied();
        let line = &self.monitors[m].rooms;
        let mut ordered: Vec<RoomId> = first.iter().copied().filter(|r| line.contains(r)).collect();
        ordered.extend(line.iter().copied().filter(|r| !first.contains(r)));
        let mon = &mut self.monitors[m];
        mon.rooms = ordered;
        mon.active = active.and_then(|a| mon.rooms.iter().position(|r| *r == a)).unwrap_or(0);
        self.tidy();
    }

    /// Rooms as niri keeps them: every line ends in one empty room, and an
    /// empty room nobody named and nobody is looking at goes.
    fn tidy(&mut self) {
        // A fullscreen window moved to another strip is fullscreen there.
        self.fullscreen.retain(|w| self.rooms.values().any(|r| r.find(*w).is_some() || r.floating.iter().any(|(x, _)| x == w)));
        for r in self.rooms.values_mut() {
            for zone in &mut r.zones {
                let here: Vec<WindowId> = zone.strip.windows().filter(|w| self.fullscreen.contains(w)).collect();
                for w in here {
                    zone.strip.set_full(w, true);
                }
            }
        }
        self.tidy_racks();
        // No zone holding more than it takes, however it came to (a
        // window dropped, a tissue set down). Not while one is lifted: the
        // placeholder is no window.
        if self.lifted.is_none() {
            let (keep, column) = (self.focused, self.settings.column);
            for r in self.rooms.values_mut() {
                r.overflow(keep, column);
            }
        }
        // Focused before its new strip knew: scrolled onto it again.
        if self.focused.is_some_and(|f| self.fullscreen.contains(&f)) {
            self.focus_again();
        }
        // A window lifted holds the lines still: the placeholder filling the
        // empty room at the end, or leaving one, would add and take rooms
        // under the pointer while it moves. Let go, they settle at once.
        let held = self.lifted.is_some();
        for m in 0..self.monitors.len() {
            let (axis, layout) = (self.monitors[m].axis, self.monitors[m].layout);
            let active = self.monitors[m].rooms.get(self.monitors[m].active).copied();
            let rooms = &self.rooms;
            let line = &mut self.monitors[m].rooms;
            let last = line.len().saturating_sub(1);
            let mut i = 0;
            line.retain(|r| {
                let keep = held || i == last || Some(*r) == active || !rooms[r].is_empty() || rooms[r].name.is_some();
                i += 1;
                keep
            });
            if line.last().is_none_or(|r| !held && (!rooms[r].is_empty() || rooms[r].name.is_some())) {
                let id = RoomId({
                    self.next += 1;
                    self.next
                });
                self.rooms.insert(id, Room::new(id, axis, layout));
                self.monitors[m].rooms.push(id);
            }
            let mon = &mut self.monitors[m];
            mon.active = active.and_then(|a| mon.rooms.iter().position(|r| *r == a)).unwrap_or(0);
        }
        self.tidy_pads();
        self.tidy_pins();
        self.dialogs_over();
        let mut used: Vec<RoomId> = self.monitors.iter().flat_map(|m| m.rooms.iter().copied()).collect();
        used.extend(self.pads.room);
        used.extend(self.pin_rooms());
        self.rooms.retain(|id, _| used.contains(id));
        self.away.retain(|id, _| used.contains(id));
    }
}

#[cfg(test)]
mod tests;
