//! A room divided into zones (docs/plan.md, phase 7): a tree of splits
//! whose leaves are the room's zones, side by side or one over the other,
//! each a share of what it splits or an exact size. A division worth
//! keeping is a preset, by name, applied to a room: the windows there stay
//! in the zone they are in where it still is, and go to the main one where
//! it is not.

use crate::{Axis, Change, Layout, Place, Point, Rect, Room, RoomId, Space, WindowId, Zone, dwindle, scrolling::Spot, scrolling::Strip};

/// How long a part of a split is, along it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Length {
    /// Of what the exact ones leave, its weight over the others' sum.
    Share(f64),
    /// So many pixels of its monitor for a window alone in it, the gaps
    /// round it on top: what a game, or a stream, is drawn at.
    Exact(f64),
}

/// What a room, or a part of it, is.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Part {
    /// The room's zone of this place.
    Zone(usize),
    /// Parts along an axis: horizontal, side by side.
    Split { axis: Axis, parts: Vec<(Length, Part)> },
}

/// A division of a room.
#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    pub name: String,
    pub whole: Plan,
}

/// A preset's zone, or split of them.
#[derive(Clone, Debug, PartialEq)]
pub enum Plan {
    Zone(ZonePlan),
    Split { axis: Axis, parts: Vec<(Length, Plan)> },
}

/// What a preset says of a zone.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ZonePlan {
    /// The room's own (its monitor's), unless said.
    pub layout: Option<Layout>,
    pub axis: Option<Axis>,
    /// A new column's width in it, a share of it.
    pub column: Option<f64>,
    /// No more windows than this: the next go to another zone.
    pub holds: Option<usize>,
    /// A window of it that takes the focus swaps with the main zone's.
    pub swaps: bool,
    /// The main one: where the focus is when the preset is applied, and
    /// what `swaps` swaps with. The first, unless one says so.
    pub main: bool,
}

/// The line between two parts of a split.
#[derive(Clone, Debug, PartialEq)]
pub struct Border {
    pub room: RoomId,
    /// Which split of the room, from the whole down, and which of its
    /// parts it ends.
    path: Vec<usize>,
    part: usize,
    /// The way its parts run: a horizontal one's line stands up.
    pub axis: Axis,
    /// The line, on the plane: no thickness.
    pub line: Rect,
    /// Where its two parts begin and end along the axis.
    span: (f64, f64),
    /// Both sides are shares: a hand can move it.
    pub moves: bool,
}

/// The least a hand leaves of either side of a border, of the two.
const LEAST: f64 = 0.1;

/// Who hears of a line as a split is laid out: the split's path, the part
/// it ends, the axis, the line, its span, whether a hand can move it.
type Lines<'a> = &'a mut dyn FnMut(&[usize], usize, Axis, Rect, (f64, f64), bool);

impl Part {
    /// Each zone's area inside `area`, in order; the lines between, as
    /// they are met.
    fn lay(&self, area: Rect, gap: f64, scale: f64, path: &mut Vec<usize>, areas: &mut Vec<Rect>, lines: Lines) {
        let (axis, parts) = match self {
            Part::Zone(_) => {
                areas.push(area);
                return;
            }
            Part::Split { axis, parts } => (*axis, parts),
        };
        let (length, across) = axis.along(area);
        let lens = lengths(parts.iter().map(|(l, _)| *l), length, gap, scale);
        let mut at = 0.0;
        for (i, (_, part)) in parts.iter().enumerate() {
            path.push(i);
            part.lay(axis.rect(area, at, lens[i], 0.0, across), gap, scale, path, areas, lines);
            path.pop();
            if let Some((next, _)) = parts.get(i + 1) {
                let line = axis.rect(area, at + lens[i], 0.0, 0.0, across);
                let start = match axis {
                    Axis::Horizontal => area.x,
                    Axis::Vertical => area.y,
                };
                let moves = matches!((parts[i].0, next), (Length::Share(_), Length::Share(_)));
                lines(path, i, axis, line, (start + at, start + at + lens[i] + lens[i + 1]), moves);
            }
            at += lens[i];
        }
    }

    fn split_at(&mut self, path: &[usize]) -> Option<&mut Vec<(Length, Part)>> {
        let Part::Split { parts, .. } = self else { return None };
        match path.split_first() {
            None => Some(parts),
            Some((i, rest)) => parts.get_mut(*i)?.1.split_at(rest),
        }
    }
}

/// Parts' lengths inside `length`: the exact ones' first (all of them less,
/// when they are more than it), the rest shared.
fn lengths(parts: impl Iterator<Item = Length>, length: f64, gap: f64, scale: f64) -> Vec<f64> {
    let parts: Vec<Length> = parts.collect();
    let exact = |l: &Length| match l {
        Length::Exact(px) => Some(px / scale.max(0.1) + 2.0 * gap),
        Length::Share(_) => None,
    };
    let share = |l: &Length| match l {
        Length::Share(s) => s.max(0.0),
        Length::Exact(_) => 0.0,
    };
    let shares: f64 = parts.iter().map(share).sum();
    let asked: f64 = parts.iter().filter_map(exact).sum();
    // What is shared keeps a tenth, whatever is asked of it.
    let most = if shares > 0.0 { length * 0.9 } else { length };
    let k = if asked > most { most / asked } else { 1.0 };
    let left = (length - asked * k).max(0.0);
    parts
        .iter()
        .map(|l| match exact(l) {
            Some(e) => e * k,
            None if shares > 0.0 => left * share(l) / shares,
            None => 0.0,
        })
        .collect()
}

impl Plan {
    fn zones(&self, axis: Axis, layout: Layout, out: &mut Vec<Zone>) -> Part {
        match self {
            Plan::Zone(z) => {
                out.push(Zone {
                    axis: z.axis.unwrap_or(axis),
                    layout: z.layout.unwrap_or(layout),
                    column: z.column,
                    holds: z.holds,
                    swaps: z.swaps,
                    main: z.main,
                    strip: Strip::default(),
                });
                Part::Zone(out.len() - 1)
            }
            Plan::Split { axis: along, parts } => Part::Split { axis: *along, parts: parts.iter().map(|(l, p)| (*l, p.zones(axis, layout, out))).collect() },
        }
    }
}

impl Room {
    /// The zones' areas inside `area`.
    pub(crate) fn zone_areas(&self, area: Rect, gap: f64, scale: f64) -> Vec<Rect> {
        let mut out = Vec::with_capacity(self.zones.len());
        self.part.lay(area, gap, scale, &mut Vec::new(), &mut out, &mut |_, _, _, _, _, _| {});
        out
    }

    /// The zone the focus is for, and `swaps` swaps with.
    pub(crate) fn main_zone(&self) -> usize {
        self.zones.iter().position(|z| z.main).unwrap_or(0)
    }

    /// Where a new window goes: the zone with the focus, or, when it holds
    /// no more, the one with room for it and the fewest windows.
    pub(crate) fn zone_for_new(&self) -> usize {
        let takes = |z: &Zone| z.holds.is_none_or(|n| z.strip.windows().count() < n);
        if takes(&self.zones[self.focused_zone]) {
            return self.focused_zone;
        }
        (0..self.zones.len()).filter(|i| takes(&self.zones[*i])).min_by_key(|i| self.zones[*i].strip.windows().count()).unwrap_or(self.focused_zone)
    }

    /// The preset it is divided by.
    pub fn preset(&self) -> Option<&str> {
        self.preset.as_deref()
    }

    /// How many zones it has.
    pub fn zone_count(&self) -> usize {
        self.zones.len()
    }
}

impl Space {
    /// How many of its pixels a monitor's logical unit is: what exact zones
    /// are measured in.
    pub fn set_monitor_scale(&mut self, id: crate::MonitorId, scale: f64) {
        if let Some(m) = self.monitor_mut(id) {
            m.scale = scale;
        }
    }

    /// What a room lays its windows out in, on the plane: all of it but
    /// what bars keep. A scratchpad's, its plate.
    pub(crate) fn work_area(&self, room: RoomId) -> Option<Rect> {
        if self.is_pad(room) {
            return self.pad_monitor().and_then(|m| self.pad_area(m, true));
        }
        let rect = self.room_rect(room)?;
        let (m, _) = self.room_home(room)?;
        let u = self.monitors[m].usable;
        Some(Rect::new(rect.x + u.x, rect.y + u.y, u.w, u.h))
    }

    /// A room's zones' areas on the plane, in order.
    pub fn zone_areas(&self, room: RoomId) -> Vec<Rect> {
        let (Some(area), Some(r)) = (self.work_area(room), self.rooms.get(&room)) else { return Vec::new() };
        r.zone_areas(area, self.settings.gap, self.scale_of(room))
    }

    pub(crate) fn scale_of(&self, room: RoomId) -> f64 {
        self.room_home(room).map_or(1.0, |(m, _)| self.monitors[m].scale)
    }

    /// The zone at a point of the plane, of a room.
    pub fn zone_at(&self, room: RoomId, p: Point) -> Option<usize> {
        let areas = self.zone_areas(room);
        if areas.len() == 1 {
            return Some(0);
        }
        areas.iter().position(|a| a.contains(p))
    }

    /// The zone a room's focus is in, and its layout.
    pub fn focused_zone(&self, room: RoomId) -> Option<(usize, Layout)> {
        let r = self.rooms.get(&room)?;
        Some((r.focused_zone, r.zones[r.focused_zone].layout))
    }

    /// One zone of a room laid out as `layout`.
    pub fn set_zone_layout(&mut self, room: RoomId, zone: usize, layout: Layout) {
        if let Some(z) = self.rooms.get_mut(&room).and_then(|r| r.zones.get_mut(zone)) {
            z.layout = layout;
        }
        if let Some(w) = self.focused {
            self.focus(w);
        }
    }

    /// A room divided as a preset says; with none, whole again.
    pub fn set_room_preset(&mut self, room: RoomId, preset: Option<&Preset>) {
        if self.is_pad(room) {
            return;
        }
        let layout = self.room_home(room).map_or(self.settings.layout, |(m, _)| self.monitors[m].layout);
        let column = self.settings.column;
        let Some(r) = self.rooms.get_mut(&room) else { return };
        let focus = r.zones[r.focused_zone].strip.focused();
        let before = std::mem::take(&mut r.zones);
        let mut zones = Vec::new();
        r.part = match preset {
            Some(p) => p.whole.zones(r.axis, layout, &mut zones),
            None => Part::Zone(0),
        };
        if zones.is_empty() {
            zones.push(Zone::new(r.axis, layout));
            r.part = Part::Zone(0);
        }
        r.preset = preset.map(|p| p.name.clone());
        r.zones = zones;
        let main = r.main_zone();
        // Whole before, or whole now: all of them in the main zone, as
        // they were laid out. Else each in its zone, while there is one.
        let alone = before.len() == 1 || r.zones.len() == 1;
        let mut left: Vec<WindowId> = Vec::new();
        for (i, z) in before.into_iter().enumerate() {
            let to = if alone || i >= r.zones.len() { main } else { i };
            if r.zones[to].strip.is_empty() {
                r.zones[to].strip = z.strip;
            } else {
                left.extend(z.strip.windows());
            }
        }
        for w in left {
            let z = &mut r.zones[main];
            z.strip.open(w, z.column.unwrap_or(column));
        }
        // A zone that holds so many: the rest go where there is room, the
        // one with the focus the last to go.
        for i in 0..r.zones.len() {
            while r.zones[i].holds.is_some_and(|n| r.zones[i].strip.windows().count() > n.max(1)) {
                let Some(w) = r.zones[i].strip.windows().find(|w| Some(*w) != focus) else { break };
                let Some(to) = (0..r.zones.len())
                    .filter(|k| *k != i && r.zones[*k].holds.is_none_or(|n| r.zones[*k].strip.windows().count() < n))
                    .min_by_key(|k| r.zones[*k].strip.windows().count())
                else {
                    break;
                };
                r.zones[i].strip.take(w);
                let z = &mut r.zones[to];
                z.strip.open(w, z.column.unwrap_or(column));
            }
        }
        r.focused_zone = main;
        if let Some(w) = focus
            && let Some((zone, _)) = r.find(w)
        {
            r.focused_zone = zone;
            r.zones[zone].strip.focus(w);
        }
        for zone in 0..self.rooms[&room].zones.len() {
            self.keep_zone_in_view(room, zone);
        }
        if let Some(w) = self.focused {
            self.focus(w);
        }
        self.tidy();
    }

    /// The lines between a room's zones, on the plane.
    pub fn borders(&self, room: RoomId) -> Vec<Border> {
        let (Some(area), Some(r)) = (self.work_area(room), self.rooms.get(&room)) else { return Vec::new() };
        let mut out = Vec::new();
        r.part.lay(area, self.settings.gap, self.scale_of(room), &mut Vec::new(), &mut Vec::new(), &mut |path, part, axis, line, span, moves| {
            out.push(Border { room, path: path.to_vec(), part, axis, line, span, moves });
        });
        out
    }

    /// A border moved to `at` along its axis, on the plane: its two sides
    /// share what they had.
    pub fn move_border(&mut self, border: &Border, at: f64) {
        let (start, end) = border.span;
        let k = ((at - start) / (end - start).max(1.0)).clamp(LEAST, 1.0 - LEAST);
        let Some(r) = self.rooms.get_mut(&border.room) else { return };
        let Some(parts) = r.part.split_at(&border.path) else { return };
        let i = border.part;
        if let (Some((Length::Share(a), _)), Some((Length::Share(b), _))) = (parts.get(i).cloned(), parts.get(i + 1).cloned()) {
            let sum = a + b;
            parts[i].0 = Length::Share(sum * k);
            parts[i + 1].0 = Length::Share(sum * (1.0 - k));
        }
        for zone in 0..self.rooms[&border.room].zones.len() {
            self.keep_zone_in_view(border.room, zone);
        }
    }

    /// The zone beside another in a direction, one of (±1, 0) and (0, ±1);
    /// `full`: only those with a window.
    fn zone_beside(&self, room: RoomId, zone: usize, (dx, dy): (i32, i32), full: bool) -> Option<usize> {
        let r = self.rooms.get(&room)?;
        let areas: Vec<(WindowId, Rect)> = self.zone_areas(room).into_iter().enumerate().filter(|(i, _)| *i == zone || !full || !r.zones[*i].strip.is_empty()).map(|(i, a)| (i as WindowId, a)).collect();
        dwindle::neighbour(&areas, zone as WindowId, dx, dy).map(|i| i as usize)
    }

    /// The direction `by` is along a room's axis, or across it.
    pub(crate) fn way(&self, room: RoomId, by: isize, across: bool) -> (i32, i32) {
        let step = by.signum() as i32;
        let axis = self.rooms.get(&room).map_or(Axis::Horizontal, |r| r.axis);
        if (axis == Axis::Horizontal) != across { (step, 0) } else { (0, step) }
    }

    /// The focus to the zone beside, the way given. Whether there is one.
    pub(crate) fn focus_beside_zone(&mut self, way: (i32, i32)) -> bool {
        let Some(place) = self.focused.and_then(|w| self.place(w)) else { return false };
        let Some(to) = self.zone_beside(place.room, place.zone, way, true) else { return false };
        let Some(w) = self.rooms[&place.room].zones[to].strip.focused() else { return false };
        self.focus(w);
        true
    }

    /// The focused window to the zone beside, the way given. Whether there
    /// is one.
    pub(crate) fn move_beside_zone(&mut self, way: (i32, i32)) -> bool {
        let Some(place) = self.focused.and_then(|w| self.place(w)) else { return false };
        match self.zone_beside(place.room, place.zone, way, false) {
            Some(to) => self.send_to_zone_of(place, to, Some(way)),
            None => false,
        }
    }

    /// The focus to the zone `by` places along the room's, those with no
    /// window passed over.
    pub fn focus_zone(&mut self, by: isize) {
        let Some(room) = self.current_room() else { return };
        let Some(r) = self.rooms.get(&room) else { return };
        let mut at = r.focused_zone;
        while let Some(next) = at.checked_add_signed(by.signum()).filter(|i| *i < r.zones.len()) {
            at = next;
            if let Some(w) = r.zones[at].strip.focused() {
                self.focus(w);
                return;
            }
        }
    }

    /// The focused window sent to the zone `by` places along the room's.
    pub fn send_to_zone(&mut self, by: isize) {
        let Some(place) = self.focused.and_then(|w| self.place(w)) else { return };
        let last = self.rooms[&place.room].zones.len() as isize - 1;
        let to = (place.zone as isize + by).clamp(0, last) as usize;
        if to != place.zone {
            self.send_to_zone_of(place, to, None);
        }
    }

    /// The focused window, at `place`, to another zone of its room: at the
    /// near end of its strip when it comes that way, else after its focus.
    /// A zone that holds no more gives its own for it.
    fn send_to_zone_of(&mut self, place: Place, to: usize, way: Option<(i32, i32)>) -> bool {
        let Some(w) = self.focused else { return false };
        let width = self.settings.column;
        let r = self.rooms.get_mut(&place.room).expect("its room");
        let z = &r.zones[to];
        if z.holds.is_some_and(|n| z.strip.windows().count() >= n)
            && let Some(other) = z.strip.focused()
        {
            return self.swap_windows(w, other);
        }
        r.zones[place.zone].strip.take(w);
        let z = &mut r.zones[to];
        let width = z.column.unwrap_or(width);
        let along = way.map(|(dx, dy)| if z.axis == Axis::Horizontal { dx } else { dy }).unwrap_or(0);
        let spot = match along {
            1 => Some(0),
            -1 => Some(usize::MAX),
            _ => None,
        };
        match spot {
            Some(column) => z.strip.put(w, Spot { column, row: 0, alone: true }, width),
            None => {
                z.strip.open(w, width);
            }
        }
        let now = self.place(w);
        self.log.record(vec![Change::Moved { window: w, from: Some(place), to: now }]);
        self.focus(w);
        self.keep_zone_in_view(place.room, place.zone);
        self.tidy();
        true
    }

    /// Two tiled windows in each other's place, whatever zones they are in;
    /// the focus stays with the window that has it.
    fn swap_windows(&mut self, a: WindowId, b: WindowId) -> bool {
        // Neither is ever a window's.
        const BETWEEN: WindowId = WindowId::MAX - 1;
        let (Some(pa), Some(pb)) = (self.place(a), self.place(b)) else { return false };
        if a == b {
            return false;
        }
        for (place, old, new) in [(pa, a, BETWEEN), (pb, b, a), (pa, BETWEEN, b)] {
            if let Some(r) = self.rooms.get_mut(&place.room) {
                let strip = &mut r.zones[place.zone].strip;
                // Fullscreen goes with the window (`tidy`), not the place.
                strip.set_full(old, false);
                strip.replace(old, new);
            }
        }
        self.log.record(vec![Change::Moved { window: a, from: Some(pa), to: Some(pb) }, Change::Moved { window: b, from: Some(pb), to: Some(pa) }]);
        if let Some(w) = self.focused {
            self.focus(w);
        }
        self.tidy();
        true
    }

    /// A window that took the focus in a zone that swaps: it goes to the
    /// main zone, the one there to its place. By a key or a press, never by
    /// the pointer passing over it. Whether it did.
    pub fn swap_in(&mut self, w: WindowId) -> bool {
        let Some(place) = self.place(w) else { return false };
        let Some(r) = self.rooms.get(&place.room) else { return false };
        let main = r.main_zone();
        if !r.zones[place.zone].swaps || place.zone == main {
            return false;
        }
        match r.zones[main].strip.focused() {
            Some(other) => self.swap_windows(w, other),
            None => self.focused == Some(w) && self.send_to_zone_of(place, main, None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MonitorId, Settings, Size};

    fn plan(layout: Layout, axis: Axis) -> Plan {
        Plan::Zone(ZonePlan { layout: Some(layout), axis: Some(axis), ..ZonePlan::default() })
    }

    /// Two thirds and a third, side by side: a dwindle and a vertical strip.
    fn beside() -> Preset {
        Preset {
            name: "beside".into(),
            whole: Plan::Split { axis: Axis::Horizontal, parts: vec![(Length::Share(2.0), plan(Layout::Dwindle, Axis::Horizontal)), (Length::Share(1.0), plan(Layout::Scrolling, Axis::Vertical))] },
        }
    }

    fn center_focus() -> Preset {
        let wing = || Plan::Zone(ZonePlan { axis: Some(Axis::Vertical), swaps: true, ..ZonePlan::default() });
        let main = Plan::Zone(ZonePlan { layout: Some(Layout::Monocle), holds: Some(1), main: true, ..ZonePlan::default() });
        Preset { name: "center-focus".into(), whole: Plan::Split { axis: Axis::Horizontal, parts: vec![(Length::Share(1.0), wing()), (Length::Share(2.0), main), (Length::Share(1.0), wing())] } }
    }

    fn space(n: u64) -> (Space, MonitorId, RoomId) {
        let mut s = Space::new(Settings { gap: 10.0, ..Settings::default() });
        let m = s.add_monitor("A", Size { w: 1200.0, h: 600.0 }, Axis::Horizontal);
        for w in 1..=n {
            s.open(w);
        }
        let room = s.active_room(m).unwrap();
        (s, m, room)
    }

    fn rect(s: &Space, w: WindowId) -> Rect {
        s.arrange().into_iter().find(|p| p.window == w).unwrap().rect
    }

    fn zone(s: &Space, w: WindowId) -> usize {
        s.place(w).unwrap().zone
    }

    #[test]
    fn a_room_is_divided_and_whole_again() {
        let (mut s, _, room) = space(2);
        let whole = s.arrange();
        s.set_room_preset(room, Some(&beside()));
        assert_eq!(s.room(room).unwrap().preset(), Some("beside"));
        assert_eq!(s.zone_areas(room), vec![Rect::new(0.0, 0.0, 800.0, 600.0), Rect::new(800.0, 0.0, 400.0, 600.0)]);
        // Both in the main zone, the first, in its layout.
        assert_eq!((zone(&s, 1), zone(&s, 2)), (0, 0));
        assert_eq!(rect(&s, 1), Rect::new(10.0, 10.0, 385.0, 580.0));
        // One sent beside: a strip that scrolls down.
        s.focus(2);
        s.send_to_zone(1);
        assert_eq!((zone(&s, 2), s.focused()), (1, Some(2)));
        assert_eq!(rect(&s, 2).x, 810.0);
        s.open(3);
        assert_eq!(zone(&s, 3), 1, "a new one where the focus is");
        assert!(rect(&s, 3).y > rect(&s, 2).y);
        s.set_room_preset(room, None);
        assert_eq!(s.room(room).unwrap().zone_count(), 1);
        s.close(3);
        s.focus(2);
        assert_eq!(s.arrange().len(), whole.len());
    }

    #[test]
    fn the_focus_and_a_window_go_past_a_zones_edge() {
        let (mut s, _, room) = space(2);
        s.set_room_preset(room, Some(&beside()));
        s.focus(2);
        s.focus_column(1);
        assert_eq!(s.focused(), Some(2), "nothing there");
        s.move_column(1);
        assert_eq!((zone(&s, 2), s.focused()), (1, Some(2)));
        s.focus_column(-1);
        assert_eq!(s.focused(), Some(1));
        s.focus_column(1);
        assert_eq!(s.focused(), Some(2));
        // In the vertical strip, up and down are its own.
        s.open(3);
        assert_eq!((zone(&s, 3), s.focused()), (1, Some(3)));
        s.focus_row(-1);
        assert_eq!(s.focused(), Some(2));
        s.focus_zone(-1);
        assert_eq!(s.focused(), Some(1));
        s.focus(2);
        assert!(s.undo());
        assert_eq!(zone(&s, 2), 0, "back where it was sent from");
    }

    #[test]
    fn monocle_shows_one_at_a_time() {
        let (mut s, _, room) = space(3);
        s.set_room_layout(room, Layout::Monocle);
        s.focus(2);
        let shown = Rect::new(10.0, 10.0, 1180.0, 580.0);
        assert_eq!(rect(&s, 2), shown);
        assert!(rect(&s, 1).x < 0.0 && rect(&s, 3).x >= 1200.0);
        s.focus_column(1);
        assert_eq!((s.focused(), rect(&s, 3)), (Some(3), shown));
        s.focus_column(1);
        assert_eq!(s.focused(), Some(3));
        s.move_column(-1);
        s.focus_column(1);
        assert_eq!(s.focused(), Some(2), "they changed places");
    }

    #[test]
    fn an_exact_zone_is_its_windows_size() {
        let (mut s, m, room) = space(1);
        let stage = Preset {
            name: "stage".into(),
            whole: Plan::Split {
                axis: Axis::Horizontal,
                parts: vec![
                    (Length::Exact(960.0), Plan::Split { axis: Axis::Vertical, parts: vec![(Length::Exact(480.0), Plan::Zone(ZonePlan { main: true, layout: Some(Layout::Monocle), ..ZonePlan::default() })), (Length::Share(1.0), plan(Layout::Scrolling, Axis::Horizontal))] }),
                    (Length::Share(1.0), plan(Layout::Scrolling, Axis::Vertical)),
                ],
            },
        };
        s.set_room_preset(room, Some(&stage));
        assert_eq!(rect(&s, 1), Rect::new(10.0, 10.0, 960.0, 480.0));
        // Its pixels, not the logical units.
        s.set_monitor_scale(m, 1.5);
        assert_eq!((rect(&s, 1).w, rect(&s, 1).h), (640.0, 320.0));
        // More than there is: the others keep a tenth.
        s.set_monitor_scale(m, 0.5);
        assert!((s.zone_areas(room)[2].w - 120.0).abs() < 1e-6);
    }

    #[test]
    fn a_wing_takes_the_middle() {
        let (mut s, _, room) = space(3);
        s.focus(2);
        s.set_room_preset(room, Some(&center_focus()));
        // The one with the focus in the middle, the others in the wings.
        assert_eq!(zone(&s, 2), 1);
        let mut wings = [zone(&s, 1), zone(&s, 3)];
        wings.sort_unstable();
        assert_eq!(wings, [0, 2]);
        let side = zone(&s, 1);
        // Passed over, it stays; pressed, they change places.
        s.focus(1);
        assert_eq!(zone(&s, 1), side);
        assert!(s.swap_in(1));
        assert_eq!((zone(&s, 1), zone(&s, 2), s.focused()), (1, side, Some(1)));
        // A new one takes the middle too.
        s.open(4);
        assert_eq!((zone(&s, 4), s.focused()), (1, Some(4)));
        assert_ne!(zone(&s, 1), 1);
        // The middle one closed: the one that takes the focus takes it.
        s.close(4);
        assert_eq!(s.focused().map(|w| zone(&s, w)), Some(1));
        assert_eq!(s.arrange().len(), 3);
    }

    #[test]
    fn a_border_is_moved() {
        let (mut s, _, room) = space(1);
        s.set_room_preset(room, Some(&beside()));
        let b = s.borders(room);
        assert_eq!((b.len(), b[0].line, b[0].moves), (1, Rect::new(800.0, 0.0, 0.0, 600.0), true));
        s.move_border(&b[0], 600.0);
        assert_eq!(s.zone_areas(room)[0].w, 600.0);
        s.move_border(&b[0], -50.0);
        assert!((s.zone_areas(room)[0].w - 120.0).abs() < 1e-6, "a tenth of the two is left");
    }

    #[test]
    fn a_window_is_held_over_a_zone() {
        let (mut s, _, room) = space(2);
        s.set_room_preset(room, Some(&beside()));
        assert!(s.lift(2));
        assert!(s.hold_over(room, Point { x: 1000.0, y: 300.0 }));
        assert!(!s.hold_over(room, Point { x: 1100.0, y: 300.0 }), "there already");
        s.drop_lifted();
        assert_eq!(zone(&s, 2), 1);
        assert_eq!(s.window_at(Point { x: 1000.0, y: 300.0 }), Some(2));
    }

    #[test]
    fn a_fullscreen_window_covers_the_room_while_focused() {
        let (mut s, _, room) = space(2);
        s.set_room_preset(room, Some(&beside()));
        s.focus(2);
        s.send_to_zone(1);
        s.set_fullscreen(2, true);
        assert_eq!(rect(&s, 2), Rect::new(0.0, 0.0, 1200.0, 600.0));
        assert!(s.covers(2));
        s.focus(1);
        assert!(!s.covers(2));
        assert!(rect(&s, 2).x >= 800.0);
    }
}
