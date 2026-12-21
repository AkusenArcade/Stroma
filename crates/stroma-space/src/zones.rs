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
    /// A window of it pressed swaps with the main zone's; one moved there
    /// does too, as into any zone that holds no more. The focus keys only
    /// move the focus (Akusen, 2026-12-11).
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
}

/// Of its room, how wide a rack is.
const RACK: f64 = 0.28;

/// The least a hand leaves of either side of a border, of the two.
const LEAST: f64 = 0.1;

/// Who hears of a line as a split is laid out: the split's path, the part
/// it ends, the axis, the line, its span.
type Lines<'a> = &'a mut dyn FnMut(&[usize], usize, Axis, Rect, (f64, f64));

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
            if i + 1 < parts.len() {
                let line = axis.rect(area, at + lens[i], 0.0, 0.0, across);
                let start = match axis {
                    Axis::Horizontal => area.x,
                    Axis::Vertical => area.y,
                };
                lines(path, i, axis, line, (start + at, start + at + lens[i] + lens[i + 1]));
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
                    rack: false,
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
        self.part.lay(area, gap, scale, &mut Vec::new(), &mut out, &mut |_, _, _, _, _| {});
        out
    }

    /// A zone that holds so many keeps no more: the rest go to the zones
    /// with room, the emptiest first, `keep` the last to go. Where none has
    /// room they stay. One more than a zone holds is laid out past its edge
    /// and cut away there: a window lost from sight for good.
    pub(crate) fn overflow(&mut self, keep: Option<WindowId>, column: f64) {
        for i in 0..self.zones.len() {
            while self.zones[i].holds.is_some_and(|n| self.zones[i].strip.windows().count() > n.max(1)) {
                let Some(w) = self.zones[i].strip.windows().find(|w| Some(*w) != keep) else { break };
                // Never into a rack: that is its program's.
                let Some(to) = (0..self.zones.len())
                    .filter(|k| *k != i && !self.zones[*k].rack && self.zones[*k].holds.is_none_or(|n| self.zones[*k].strip.windows().count() < n))
                    .min_by_key(|k| self.zones[*k].strip.windows().count())
                else {
                    break;
                };
                self.zones[i].strip.take(w);
                let z = &mut self.zones[to];
                z.strip.open(w, z.column.unwrap_or(column));
            }
        }
    }

    /// The zone the focus is for, and `swaps` swaps with.
    pub(crate) fn main_zone(&self) -> usize {
        self.zones.iter().position(|z| z.main).unwrap_or(0)
    }

    /// Where a new window goes: the zone with the focus, or, when it holds
    /// no more, the one with room for it and the fewest windows.
    pub(crate) fn zone_for_new(&self) -> usize {
        let takes = |z: &Zone| z.holds.is_none_or(|n| z.strip.windows().count() < n);
        // From a rack, the main one: a rack is its program's.
        let here = if self.zones[self.focused_zone].rack { self.main_zone() } else { self.focused_zone };
        if takes(&self.zones[here]) {
            return here;
        }
        (0..self.zones.len()).filter(|i| !self.zones[*i].rack && takes(&self.zones[*i])).min_by_key(|i| self.zones[*i].strip.windows().count()).unwrap_or(here)
    }

    /// A rack beside what it has, at the end of its zones.
    fn add_rack(&mut self, zone: Zone, axis: Axis) {
        self.zones.push(zone);
        let whole = std::mem::replace(&mut self.part, Part::Zone(0));
        self.part = Part::Split { axis, parts: vec![(Length::Share(1.0 - RACK), whole), (Length::Share(RACK), Part::Zone(self.zones.len() - 1))] };
    }

    /// Its rack taken away, what it was beside whole again.
    fn take_rack(&mut self) -> Option<Zone> {
        let last = self.zones.len() - 1;
        if !self.zones[last].rack {
            return None;
        }
        let zone = self.zones.pop()?;
        if let Part::Split { parts, .. } = &mut self.part {
            let whole = parts.swap_remove(0).1;
            self.part = whole;
        }
        self.focused_zone = self.focused_zone.min(self.zones.len() - 1);
        Some(zone)
    }

    /// How it is divided, to be kept as a preset: its zones as they are
    /// laid out now, a rack left out.
    fn plan(&self) -> Plan {
        fn plan(part: &Part, zones: &[Zone]) -> Plan {
            match part {
                Part::Zone(i) => {
                    let z = &zones[*i];
                    Plan::Zone(ZonePlan { layout: Some(z.layout), axis: Some(z.axis), column: z.column, holds: z.holds, swaps: z.swaps, main: z.main })
                }
                Part::Split { axis, parts } => Plan::Split { axis: *axis, parts: parts.iter().map(|(l, p)| (*l, plan(p, zones))).collect() },
            }
        }
        match &self.part {
            Part::Split { parts, .. } if self.zones.last().is_some_and(|z| z.rack) => plan(&parts[0].1, &self.zones),
            p => plan(p, &self.zones),
        }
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
        let areas = self.laid_zone_areas(room);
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
        let rack = match r.part {
            Part::Split { axis, .. } => r.take_rack().map(|z| (z, axis)),
            Part::Zone(_) => None,
        };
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
        r.overflow(focus, column);
        if let Some((zone, axis)) = rack {
            r.add_rack(zone, axis);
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

    /// How a room is divided now, as a preset of this name: what dragging
    /// its lines and laying out its zones anew have made of it. It is the
    /// room's from here.
    pub fn name_preset(&mut self, room: RoomId, name: &str) -> Option<Preset> {
        let r = self.rooms.get_mut(&room)?;
        r.preset = Some(name.to_owned());
        Some(Preset { name: name.to_owned(), whole: r.plan() })
    }

    /// A new window in the rack beside `parent`'s zones, `length` of it (a
    /// share) long, focused: the rack is made if there is none, and goes
    /// with its last window. None where there can be none (a scratchpad).
    pub fn open_in_rack(&mut self, w: WindowId, parent: WindowId, length: Option<f64>) -> Option<Place> {
        let room = self.room_of(parent).filter(|r| !self.is_pad(*r))?;
        let place = self.rack(w, room, length.unwrap_or(self.settings.column))?;
        self.racked.insert(w, parent);
        self.log.record(vec![Change::Moved { window: w, from: None, to: Some(place) }]);
        self.focus(w);
        self.tidy();
        self.place(w)
    }

    /// How much of the rack beside `parent` a window of this size is long.
    pub fn rack_length(&self, parent: WindowId, size: crate::Size) -> Option<f64> {
        let room = self.room_of(parent)?;
        let area = self.work_area(room)?;
        let (m, _) = self.room_home(room)?;
        let s = self.monitors[m].size;
        let (len, whole) = if s.h > s.w { (size.w, area.w) } else { (size.h, area.h) };
        let gap = self.settings.gap;
        Some((len + gap) / (whole - gap).max(1.0))
    }

    fn rack(&mut self, w: WindowId, room: RoomId, length: f64) -> Option<Place> {
        let tall = self.room_home(room).is_some_and(|(m, _)| self.monitors[m].size.h > self.monitors[m].size.w);
        let r = self.rooms.get_mut(&room)?;
        if !r.zones.last().is_some_and(|z| z.rack) {
            // Beside, its windows one under the other; on a tall screen
            // under, side by side.
            let (split, along) = if tall { (Axis::Vertical, Axis::Horizontal) } else { (Axis::Horizontal, Axis::Vertical) };
            r.add_rack(Zone { rack: true, ..Zone::new(along, Layout::Scrolling) }, split);
        }
        let zone = r.zones.len() - 1;
        // After those there.
        let spot = Spot { column: usize::MAX, row: 0, alone: true };
        r.zones[zone].strip.put(w, spot, length);
        for z in 0..zone {
            self.keep_zone_in_view(room, z);
        }
        self.place(w)
    }

    /// What is racked beside `parent` brought to the room it has gone to.
    pub(crate) fn bring_rack(&mut self, parent: WindowId, room: RoomId) {
        if self.is_pad(room) {
            return;
        }
        let racked = |s: &Space, w: WindowId| s.place(w).is_some_and(|p| p.room != room && s.rooms[&p.room].zones[p.zone].rack);
        let mut going: Vec<WindowId> = self.racked.iter().filter(|(c, p)| **p == parent && racked(self, **c)).map(|(c, _)| *c).collect();
        going.sort_unstable();
        for w in going {
            let Some(from) = self.place(w) else { continue };
            let length = self.column_width(w).unwrap_or(self.settings.column);
            self.take(w);
            let to = self.rack(w, room, length);
            self.log.record(vec![Change::Moved { window: w, from: Some(from), to }]);
        }
    }

    /// Racks with no window left go.
    pub(crate) fn tidy_racks(&mut self) {
        let mut gone = Vec::new();
        for (id, r) in &mut self.rooms {
            if r.zones.last().is_some_and(|z| z.rack && z.strip.is_empty()) {
                r.take_rack();
                gone.push(*id);
            }
        }
        for room in gone {
            for zone in 0..self.rooms[&room].zones.len() {
                self.keep_zone_in_view(room, zone);
            }
        }
        let rooms = &self.rooms;
        self.racked.retain(|c, _| rooms.values().any(|r| r.find(*c).is_some()));
    }

    /// The lines between a room's zones, on the plane.
    pub fn borders(&self, room: RoomId) -> Vec<Border> {
        let (Some(area), Some(r)) = (self.work_area(room), self.rooms.get(&room)) else { return Vec::new() };
        let mut out = Vec::new();
        r.part.lay(area, self.settings.gap, self.scale_of(room), &mut Vec::new(), &mut Vec::new(), &mut |path, part, axis, line, span| {
            out.push(Border { room, path: path.to_vec(), part, axis, line, span });
        });
        out
    }

    /// A border moved to `at` along its axis, on the plane: its two sides
    /// share what they had. An exact side stays exact, at the whole pixels
    /// it is now (Akusen, 2026-12-11: Stage's lines could not be moved).
    pub fn move_border(&mut self, border: &Border, at: f64) {
        let (start, end) = border.span;
        let span = (end - start).max(1.0);
        let k = ((at - start) / span).clamp(LEAST, 1.0 - LEAST);
        let (gap, scale) = (self.settings.gap, self.scale_of(border.room).max(0.1));
        // A zone this long, as `lengths` measures an exact one.
        let pixels = |len: f64| ((len - 2.0 * gap) * scale).round().max(1.0);
        let count = self.rooms.get(&border.room).map_or(0, |r| r.zones.len());
        let before: Vec<Option<f64>> = (0..count).map(|z| self.zone_length(border.room, z)).collect();
        let Some(r) = self.rooms.get_mut(&border.room) else { return };
        let Some(parts) = r.part.split_at(&border.path) else { return };
        let i = border.part;
        let (Some(a), Some(b)) = (parts.get(i).map(|p| p.0), parts.get(i + 1).map(|p| p.0)) else { return };
        match (a, b) {
            (Length::Share(a), Length::Share(b)) => {
                parts[i].0 = Length::Share((a + b) * k);
                parts[i + 1].0 = Length::Share((a + b) * (1.0 - k));
            }
            (Length::Exact(_), Length::Share(_)) => parts[i].0 = Length::Exact(pixels(span * k)),
            (Length::Share(_), Length::Exact(_)) => parts[i + 1].0 = Length::Exact(pixels(span * (1.0 - k))),
            (Length::Exact(a), Length::Exact(b)) => {
                let first = pixels(span * k);
                parts[i].0 = Length::Exact(first);
                parts[i + 1].0 = Length::Exact((a + b - first).max(1.0));
            }
        }
        // Each zone's strip scrolled as far, in proportion, as before.
        for (zone, was) in before.into_iter().enumerate() {
            if let (Some(was), Some(is)) = (was, self.zone_length(border.room, zone))
                && let Some(z) = self.rooms.get_mut(&border.room).and_then(|r| r.zones.get_mut(zone))
            {
                z.strip.rescale(was, is, self.settings.gap);
            }
            self.keep_zone_in_view(border.room, zone);
        }
    }

    /// The zone beside another in a direction, one of (±1, 0) and (0, ±1),
    /// as they lie now (unfolded in the overview); `full`: only those with
    /// a window.
    fn zone_beside(&self, room: RoomId, zone: usize, (dx, dy): (i32, i32), full: bool) -> Option<usize> {
        let r = self.rooms.get(&room)?;
        let areas: Vec<(WindowId, Rect)> = self.laid_zone_areas(room).into_iter().enumerate().filter(|(i, _)| *i == zone || !full || !r.zones[*i].strip.is_empty()).map(|(i, a)| (i as WindowId, a)).collect();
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
        // Unfolded, every zone's windows lie in a row along the room's axis.
        let row = self.unfolded_room(place.room).is_some();
        let r = self.rooms.get_mut(&place.room).expect("its room");
        let row = row.then_some(r.axis);
        let z = &r.zones[to];
        if z.holds.is_some_and(|n| z.strip.windows().count() >= n)
            && let Some(other) = z.strip.focused()
        {
            return self.swap_windows(w, other);
        }
        r.zones[place.zone].strip.take(w);
        let z = &mut r.zones[to];
        let width = z.column.unwrap_or(width);
        let along = way.map(|(dx, dy)| if row.unwrap_or(z.axis) == Axis::Horizontal { dx } else { dy }).unwrap_or(0);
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
        self.pull_back_zone(place.room, place.zone);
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

    /// A window chosen in a zone that swaps: it goes to the main zone, the
    /// one there to its place. By a press, never by the pointer passing
    /// over it nor by the focus keys. Whether it did.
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

    /// Alone in a zone of a divided room, a window is the zone's whole,
    /// and follows the line beside it (Akusen, 2026-12-11: centred at its
    /// width, it left a gap growing by the line).
    #[test]
    fn a_window_alone_in_a_zone_fills_it() {
        let (mut s, _, room) = space(1);
        let strip = Preset { name: "strip".into(), whole: Plan::Split { axis: Axis::Horizontal, parts: vec![(Length::Share(2.0), plan(Layout::Scrolling, Axis::Horizontal)), (Length::Share(1.0), plan(Layout::Scrolling, Axis::Vertical))] } };
        s.set_room_preset(room, Some(&strip));
        assert_eq!(rect(&s, 1), Rect::new(10.0, 10.0, 780.0, 580.0));
        let line = s.borders(room).remove(0);
        s.move_border(&line, 500.0);
        assert_eq!(rect(&s, 1), Rect::new(10.0, 10.0, 480.0, 580.0));
        s.set_room_preset(room, None);
        assert_eq!(rect(&s, 1).w, 585.0, "whole again: at its width");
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
        // Its lines moved, it stays exact at the pixels it is moved to.
        let lines = s.borders(room);
        assert_eq!(lines.len(), 2);
        let under = lines.iter().find(|b| b.axis == Axis::Vertical).unwrap().clone();
        s.move_border(&under, 400.0);
        assert_eq!(rect(&s, 1), Rect::new(10.0, 10.0, 960.0, 380.0));
        let beside = s.borders(room).into_iter().find(|b| b.axis == Axis::Horizontal).unwrap();
        s.move_border(&beside, 880.0);
        assert_eq!(rect(&s, 1), Rect::new(10.0, 10.0, 860.0, 380.0));
        assert!(matches!(s.name_preset(room, "kept").unwrap().whole, Plan::Split { ref parts, .. } if parts[0].0 == Length::Exact(860.0)));
        s.set_room_preset(room, Some(&stage));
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

    /// Every window inside its zone's area, the room's whole shown.
    fn each_in_its_zone(s: &Space, room: RoomId) {
        let areas = s.zone_areas(room);
        for p in s.arrange().into_iter().filter(|p| p.room == room && !p.floating) {
            let a = areas[zone(s, p.window)];
            let r = p.rect;
            assert!(r.x >= a.x - 1e-6 && r.x + r.w <= a.x + a.w + 1e-6, "window {} at {r:?} outside its zone {a:?}", p.window);
        }
    }

    /// Dropped by hand into a zone that holds no more, a window changes
    /// places with the one there: the middle of center-focus ended with two,
    /// one laid out past the zone's edge and cut away for good (Akusen,
    /// 2026-12-20: windows moved in the overview vanished).
    #[test]
    fn a_window_dropped_in_a_full_zone_changes_places_with_its_own() {
        let (mut s, _, room) = space(3);
        s.focus(2);
        s.set_room_preset(room, Some(&center_focus()));
        let side = zone(&s, 1);
        let middle = s.zone_areas(room)[1];
        assert!(s.lift(1));
        s.hold_over(room, Point { x: middle.x + middle.w * 0.3, y: middle.y + middle.h / 2.0 });
        s.drop_lifted();
        assert_eq!((zone(&s, 1), zone(&s, 2)), (1, side), "they changed places");
        assert_eq!(s.focused(), Some(1));
        each_in_its_zone(&s, room);
        // Undone: each back where it was.
        s.undo();
        assert_eq!((zone(&s, 1), zone(&s, 2)), (side, 1));
        each_in_its_zone(&s, room);
    }

    /// A floating window tiled by hand into a zone that holds no more has
    /// no place to give: it stays, and the one there goes where there is
    /// room.
    #[test]
    fn a_floating_window_dropped_in_a_full_zone_moves_the_one_there() {
        let (mut s, _, room) = space(3);
        s.focus(2);
        s.set_room_preset(room, Some(&center_focus()));
        s.open(4);
        s.focus(4);
        s.toggle_floating(4, Size { w: 300.0, h: 200.0 });
        // 2 in the middle again, which 4 had taken.
        s.focus(2);
        s.swap_in(2);
        let held = 1;
        assert_eq!(zone(&s, 2), held);
        let middle = s.zone_areas(room)[held];
        assert!(s.lift_floating(4));
        s.hold_over(room, Point { x: middle.x + middle.w * 0.3, y: middle.y + middle.h / 2.0 });
        s.drop_lifted();
        assert_eq!(zone(&s, 4), held);
        assert_ne!(zone(&s, 2), held, "two in a zone that holds one");
        each_in_its_zone(&s, room);
    }

    #[test]
    fn a_rack_comes_and_goes_with_its_windows() {
        let (mut s, m, room) = space(2);
        s.focus(1);
        s.open_in_rack(10, 1, None);
        s.open_in_rack(11, 1, Some(0.25));
        assert_eq!((zone(&s, 10), zone(&s, 11), s.focused()), (1, 1, Some(11)));
        assert!((s.zone_areas(room)[1].w - 1200.0 * RACK).abs() < 1e-6);
        assert!(rect(&s, 11).y > rect(&s, 10).y, "one under the other");
        // A window of another program does not go in it.
        s.open(3);
        assert_eq!(zone(&s, 3), 0);
        // Divided by a preset, it stays; left out of one saved.
        s.set_room_preset(room, Some(&beside()));
        assert_eq!((s.room(room).unwrap().zone_count(), zone(&s, 10)), (3, 2));
        s.move_border(&s.borders(room)[0].clone(), 400.0);
        let saved = s.name_preset(room, "mine").unwrap();
        assert_eq!(s.room(room).unwrap().preset(), Some("mine"));
        let Plan::Split { parts, .. } = &saved.whole else { panic!("{saved:?}") };
        assert_eq!(parts.len(), 2);
        assert!(matches!(parts[0].0, Length::Share(v) if v < 2.0), "as it was dragged: {parts:?}");
        s.set_room_preset(room, None);
        // Its program sent to another room: it goes along.
        s.focus(1);
        s.send_to_room(1);
        let there = s.active_room(m).unwrap();
        assert_ne!(there, room);
        assert_eq!((s.room_of(1), s.room_of(10), s.room_of(11)), (Some(there), Some(there), Some(there)));
        assert_eq!((s.room(room).unwrap().zone_count(), s.room(there).unwrap().zone_count()), (1, 2));
        s.close(10);
        s.close(11);
        assert_eq!(s.room(there).unwrap().zone_count(), 1);
        assert_eq!(s.focused(), Some(1));
    }

    #[test]
    fn a_border_is_moved() {
        let (mut s, _, room) = space(1);
        s.set_room_preset(room, Some(&beside()));
        let b = s.borders(room);
        assert_eq!((b.len(), b[0].line), (1, Rect::new(800.0, 0.0, 0.0, 600.0)));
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

    /// A strip's scroll follows its zone's line, as its columns do, and
    /// comes back when the windows that made it are sent away (Akusen,
    /// 2026-12-12: the line dragged left the first column past the zone's
    /// start and a gap before the line).
    #[test]
    fn a_strip_scrolls_with_its_zones_line() {
        let (mut s, _, room) = space(5);
        let wide = Preset { name: "wide".into(), whole: Plan::Split { axis: Axis::Horizontal, parts: vec![(Length::Share(0.7), Plan::Zone(ZonePlan { main: true, ..ZonePlan::default() })), (Length::Share(0.3), plan(Layout::Scrolling, Axis::Vertical))] } };
        s.set_room_preset(room, Some(&wide));
        for w in [4, 5] {
            s.focus(w);
            s.send_to_zone(1);
        }
        // Three columns of half the zone: the scroll five had came back.
        s.focus(3);
        assert_eq!((rect(&s, 2).x, rect(&s, 3).x), (10.0, 425.0));
        for at in [600.0, 1000.0, 840.0] {
            let line = s.borders(room).remove(0);
            s.move_border(&line, at);
            let (two, three) = (rect(&s, 2), rect(&s, 3));
            assert_eq!(two.x, 10.0, "at {at}");
            assert_eq!(three.x + three.w, at - 10.0, "at {at}: no gap before the line");
        }
        assert_eq!(rect(&s, 1).x + rect(&s, 1).w, 0.0, "the first out of sight, its gap at the edge");
    }

    fn placed(s: &Space, w: WindowId) -> crate::Placed {
        s.arrange().into_iter().find(|p| p.window == w).unwrap()
    }

    /// In the overview a zone shows every window it has, in a row along
    /// the monitor from its divider, none cut; a zone whose windows fit
    /// stays as it is (Akusen, 2026-12-20: windows scrolled out of a zone
    /// vanished in the overview, a drag scrolled the others out too).
    #[test]
    fn a_zone_unfolds_in_a_row_from_its_divider() {
        let (mut s, _, room) = space(4);
        s.set_room_preset(room, Some(&beside()));
        for w in 2..=4 {
            s.focus(w);
            s.send_to_zone(1);
        }
        assert_eq!((zone(&s, 1), zone(&s, 2), zone(&s, 3), zone(&s, 4)), (0, 1, 1, 1));
        let rest: Vec<Rect> = (1..=4).map(|w| rect(&s, w)).collect();
        let cut = (2..=4).filter(|w| placed(&s, *w).zone.is_some_and(|z| !z.contains(Point { x: rect(&s, *w).x + 1.0, y: rect(&s, *w).y + 1.0 }))).count();
        assert!(cut > 0, "at rest a window of the strip is past its zone's edge");
        s.set_unfolded(true);
        assert_eq!(rect(&s, 1), rest[0], "the main zone's window where it was");
        let row: Vec<Rect> = (2..=4).map(|w| rect(&s, w)).collect();
        // The strip's windows side by side from the divider, at their size.
        assert_eq!(row[0].x, 810.0);
        for (r, was) in row.iter().zip(&rest[1..]) {
            assert_eq!((r.y, r.w, r.h), (10.0, was.w, was.h));
        }
        assert_eq!(row[1].x, row[0].x + row[0].w + 10.0);
        assert_eq!(row[2].x, row[1].x + row[1].w + 10.0);
        assert!((1..=4).all(|w| placed(&s, w).zone.is_none()), "nothing cut");
        let areas = s.laid_zone_areas(room);
        assert_eq!(areas[0], s.zone_areas(room)[0]);
        assert_eq!((areas[1].x, areas[1].x + areas[1].w), (800.0, row[2].x + row[2].w + 10.0));
        assert!(s.room_extent(room).unwrap().w > 1200.0, "past the plate");
        // Back at rest, as before.
        s.set_unfolded(false);
        assert_eq!((1..=4).map(|w| rect(&s, w)).collect::<Vec<_>>(), rest);
    }

    /// Where the main zone has zones on both sides, each unfolds away from
    /// it from its own divider, the main one in its place.
    #[test]
    fn the_wings_unfold_away_from_the_middle() {
        let (mut s, _, room) = space(5);
        s.focus(3);
        s.set_room_preset(room, Some(&center_focus()));
        let areas = s.zone_areas(room);
        let middle: Vec<WindowId> = (1..=5).filter(|w| zone(&s, *w) == 1).collect();
        let rest: Vec<Rect> = middle.iter().map(|w| rect(&s, *w)).collect();
        s.set_unfolded(true);
        assert_eq!(middle.iter().map(|w| rect(&s, *w)).collect::<Vec<_>>(), rest);
        for side in [0, 2] {
            let mut row: Vec<Rect> = (1..=5).filter(|w| zone(&s, *w) == side).map(|w| rect(&s, w)).collect();
            assert!(row.len() >= 2, "a wing with {} windows", row.len());
            row.sort_by(|a, b| a.x.total_cmp(&b.x));
            for pair in row.windows(2) {
                assert!(pair[0].x + pair[0].w <= pair[1].x, "overlapping in a row: {row:?}");
            }
            if side == 0 {
                assert_eq!(row.last().map(|r| r.x + r.w + 10.0), Some(areas[0].x + areas[0].w), "the last at the divider");
            } else {
                assert_eq!(row[0].x, areas[2].x + 10.0, "the first at the divider");
            }
        }
    }

    /// Unfolded, the keys go by where the windows lie: a vertical zone's
    /// windows in a row are stepped through and moved left and right, and
    /// past the row's end the zone beside it is reached (Akusen,
    /// 2026-12-21: up and down there went against what is seen).
    #[test]
    fn the_keys_follow_a_zone_unfolded() {
        let (mut s, _, room) = space(4);
        s.set_room_preset(room, Some(&beside()));
        for w in 2..=4 {
            s.focus(w);
            s.send_to_zone(1);
        }
        s.set_unfolded(true);
        let in_row = |s: &Space| {
            let mut row: Vec<WindowId> = (2..=4).filter(|w| zone(s, *w) == 1).collect();
            row.sort_by(|a, b| rect(s, *a).x.total_cmp(&rect(s, *b).x));
            row
        };
        let row = in_row(&s);
        assert_eq!(row.len(), 3);
        s.focus(row[1]);
        s.focus_column(1);
        assert_eq!(s.focused, Some(row[2]), "right goes along the row");
        s.focus_column(-1);
        s.focus_column(-1);
        assert_eq!(s.focused, Some(row[0]), "left goes back along it");
        s.focus_row(1);
        assert_eq!(s.focused, Some(row[0]), "nothing lies below in the row");
        s.focus_column(-1);
        assert_eq!(s.focused, Some(1), "past the row's end, the zone beside");
        // Moved: along the row, then out of it past its end.
        s.focus(row[0]);
        s.move_column(1);
        assert_eq!(in_row(&s), vec![row[1], row[0], row[2]]);
        s.move_column(-1);
        s.move_column(-1);
        assert_eq!(zone(&s, row[0]), 0, "out of the row into the zone beside");
        // At rest the zone's own axis again: down steps through its strip.
        s.set_unfolded(false);
        s.focus(row[1]);
        let below = (2..=4).filter(|w| zone(&s, *w) == 1 && *w != row[1]).find(|w| rect(&s, *w).y > rect(&s, row[1]).y);
        s.focus_row(1);
        assert_eq!(s.focused, below.or(Some(row[1])));
    }

    /// Held over a zone's window past the plate, a window dropped lands in
    /// that zone.
    #[test]
    fn a_window_lands_in_a_zone_past_the_plate() {
        let (mut s, _, room) = space(4);
        s.set_room_preset(room, Some(&beside()));
        for w in 2..=4 {
            s.focus(w);
            s.send_to_zone(1);
        }
        let p = Point { x: 1650.0, y: 150.0 };
        assert_eq!(s.zone_at(room, p), None, "nothing there at rest");
        s.set_unfolded(true);
        assert_eq!(s.zone_at(room, p), Some(1));
        s.focus(1);
        s.open(5);
        assert!(s.lift(5));
        s.hold_over(room, p);
        s.drop_lifted();
        assert_eq!(zone(&s, 5), 1);
        assert_eq!(rect(&s, 5).w, rect(&s, 2).w, "a row of its own, not half of another's");
        assert!((1..=5).all(|w| placed(&s, w).zone.is_none()), "nothing cut");
    }
}
