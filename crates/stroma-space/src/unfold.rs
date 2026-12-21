//! A divided room unfolded, as the overview shows it (Akusen, 2026-12-20).
//! At rest a zone shows only what its area holds: a strip scrolled past its
//! edge, a monocle's other windows, are cut away there. In the overview
//! every zone lays all its windows out in a row along the monitor's axis,
//! none scrolled away, so each can be seen and taken, and dropped beside.
//! The plate stays the monitor's size: what unfolds past it runs on past
//! it, as an undivided strip's windows already do.
//!
//! Where each zone goes (his rule, 2026-12-20): the main zone keeps its
//! place; every other zone unfolds away from it, from its divider on the
//! main zone's side, pushing the zones beyond it further out; a zone stacked
//! with the main one (in rows) goes to the main zone's free side. A zone
//! whose windows fit stays where it is at rest. A vertical zone's windows go
//! in a row too. The row runs along the monitor's axis, never across it:
//! across lie the other rooms.

use crate::{Axis, Layout, Rect, Room, RoomId, Space, WindowId, Zone};

/// A zone unfolded: its index, its area on the plane (at least its area at
/// rest), and its windows' rectangles.
pub(crate) struct Unfolded {
    pub zone: usize,
    pub area: Rect,
    pub windows: Vec<(WindowId, Rect)>,
}

/// The edge of a rectangle along `a`, its length along it, and its edge
/// across it.
fn start(a: Axis, r: &Rect) -> f64 {
    if a == Axis::Horizontal { r.x } else { r.y }
}
fn length(a: Axis, r: &Rect) -> f64 {
    if a == Axis::Horizontal { r.w } else { r.h }
}
fn across(a: Axis, r: &Rect) -> f64 {
    if a == Axis::Horizontal { r.y } else { r.x }
}
fn moved(a: Axis, r: Rect, along: f64, over: f64) -> Rect {
    match a {
        Axis::Horizontal => Rect::new(r.x + along, r.y + over, r.w, r.h),
        Axis::Vertical => Rect::new(r.x + over, r.y + along, r.w, r.h),
    }
}
fn spanning(a: Axis, area: Rect, from: f64, len: f64) -> Rect {
    match a {
        Axis::Horizontal => Rect::new(from, area.y, len, area.h),
        Axis::Vertical => Rect::new(area.x, from, area.w, len),
    }
}

/// A zone's windows in a row along `a` from its area's start, each block
/// (a strip's column, a monocle's window, a dwindle's whole) at its size at
/// rest: the rectangles, and how long the row is with its gaps.
fn row(a: Axis, zone: &Zone, area: Rect, placed: &[(WindowId, Rect)], gap: f64) -> (Vec<(WindowId, Rect)>, f64) {
    if placed.is_empty() {
        return (Vec::new(), 0.0);
    }
    let key = |i: usize, w: WindowId| -> usize {
        match zone.layout {
            Layout::Scrolling => zone.strip.find(w).map_or(i, |s| s.column),
            Layout::Monocle => i,
            Layout::Dwindle => 0,
        }
    };
    let mut blocks: Vec<(usize, Vec<(WindowId, Rect)>)> = Vec::new();
    for (i, (w, r)) in placed.iter().enumerate() {
        let k = key(i, *w);
        match blocks.iter_mut().find(|(b, _)| *b == k) {
            Some((_, list)) => list.push((*w, *r)),
            None => blocks.push((k, vec![(*w, *r)])),
        }
    }
    blocks.sort_by_key(|(k, _)| *k);
    // A strip across the row scrolled its blocks across: each brought back
    // to the zone's top (or left).
    let realign = zone.layout == Layout::Scrolling && zone.axis != a;
    let mut at = start(a, &area) + gap;
    let mut out = Vec::with_capacity(placed.len());
    for (_, list) in blocks {
        let from = list.iter().map(|(_, r)| start(a, r)).fold(f64::INFINITY, f64::min);
        let to = list.iter().map(|(_, r)| start(a, r) + length(a, r)).fold(f64::NEG_INFINITY, f64::max);
        let top = list.iter().map(|(_, r)| across(a, r)).fold(f64::INFINITY, f64::min);
        let over = if realign { across(a, &area) + gap - top } else { 0.0 };
        out.extend(list.into_iter().map(|(w, r)| (w, moved(a, r, at - from, over))));
        at += (to - from) + gap;
    }
    (out, at - start(a, &area))
}

impl Space {
    /// Whether divided rooms are laid out unfolded: while the overview is
    /// open.
    pub fn set_unfolded(&mut self, on: bool) {
        self.unfolded = on;
    }

    pub fn unfolded(&self) -> bool {
        self.unfolded
    }

    /// A divided room's zones' areas as they are laid out now: unfolded in
    /// the overview, else as at rest.
    pub fn laid_zone_areas(&self, room: RoomId) -> Vec<Rect> {
        match self.unfolded_room(room) {
            Some(u) => {
                let mut areas = self.zone_areas(room);
                for z in u {
                    if let Some(a) = areas.get_mut(z.zone) {
                        *a = z.area;
                    }
                }
                areas
            }
            None => self.zone_areas(room),
        }
    }

    /// What a room covers on the plane: its whole, and its zones unfolded
    /// past it.
    pub fn room_extent(&self, room: RoomId) -> Option<Rect> {
        let mut r = self.room_rect(room)?;
        for a in self.unfolded_room(room).into_iter().flatten().map(|z| z.area) {
            let (x0, y0) = (r.x.min(a.x), r.y.min(a.y));
            let (x1, y1) = ((r.x + r.w).max(a.x + a.w), (r.y + r.h).max(a.y + a.h));
            r = Rect::new(x0, y0, x1 - x0, y1 - y0);
        }
        Some(r)
    }

    /// A divided room unfolded, when the rooms are: each zone's area and
    /// windows.
    pub(crate) fn unfolded_room(&self, id: RoomId) -> Option<Vec<Unfolded>> {
        if !self.unfolded || self.is_pad(id) {
            return None;
        }
        let (m, _) = self.room_home(id)?;
        let room = self.rooms.get(&id)?;
        if room.zones.len() < 2 {
            return None;
        }
        let mon = &self.monitors[m];
        let gap = self.settings.gap;
        let work = self.work_area(id)?;
        let areas = room.zone_areas(work, gap, mon.scale);
        let zones: Vec<(Rect, Vec<(WindowId, Rect)>)> = room.zones.iter().zip(areas).map(|(z, area)| (area, self.zone_placed(z, area, crate::scrolling::Single::Fill))).collect();
        Some(unfold(mon.axis, gap, room, zones))
    }

    /// The window beside `w` the way given, one of (±1, 0) and (0, ±1),
    /// where the windows of its divided room lie unfolded, whatever their
    /// zones: there the keys go by what is seen (Akusen, 2026-12-21), not
    /// by each zone's axis at rest. None when the room is not unfolded;
    /// Some(None) when nothing lies that way.
    pub(crate) fn unfolded_beside(&self, w: WindowId, room: RoomId, (dx, dy): (i32, i32)) -> Option<Option<WindowId>> {
        let all: Vec<(WindowId, Rect)> = self.unfolded_room(room)?.into_iter().flat_map(|z| z.windows).collect();
        Some(crate::dwindle::neighbour(&all, w, dx, dy))
    }
}

/// Each zone's area and windows unfolded along `a`, by the rule above.
fn unfold(a: Axis, gap: f64, room: &Room, zones: Vec<(Rect, Vec<(WindowId, Rect)>)>) -> Vec<Unfolded> {
    let main = room.main_zone();
    let rows: Vec<(Vec<(WindowId, Rect)>, f64)> = room.zones.iter().zip(&zones).map(|(z, (area, placed))| row(a, z, *area, placed, gap)).collect();
    let span = |i: usize| (start(a, &zones[i].0), start(a, &zones[i].0) + length(a, &zones[i].0));
    // How long each is unfolded: its row, never shorter than at rest.
    let long = |i: usize| rows[i].1.max(length(a, &zones[i].0));
    let (ma, mb) = span(main);
    const EPS: f64 = 1.0;
    let mut left: Vec<usize> = (0..zones.len()).filter(|i| *i != main && span(*i).1 <= ma + EPS).collect();
    let mut right: Vec<usize> = (0..zones.len()).filter(|i| *i != main && span(*i).0 >= mb - EPS).collect();
    let stacked: Vec<usize> = (0..zones.len()).filter(|i| *i != main && !left.contains(i) && !right.contains(i)).collect();
    // Nearest the main zone first.
    left.sort_by(|x, y| span(*y).1.total_cmp(&span(*x).1));
    right.sort_by(|x, y| span(*x).0.total_cmp(&span(*y).0));

    let mut from = vec![0.0; zones.len()];
    // The main zone grows to its free side; with zones on both, both ways.
    let grow = long(main) - (mb - ma);
    let (mut push_left, mut push_right) = match (left.is_empty(), right.is_empty()) {
        (true, false) => (grow, 0.0),
        (false, false) => (grow / 2.0, grow / 2.0),
        _ => (0.0, grow),
    };
    from[main] = ma - push_left;
    let free_left = left.is_empty() && !right.is_empty();
    // Those stacked with it beside it on that side, one after another.
    for &i in &stacked {
        let e = long(i);
        if free_left {
            from[i] = ma - push_left - gap - e;
            push_left += e + gap;
        } else {
            from[i] = mb + push_right + gap;
            push_right += e + gap;
        }
    }
    // The others away from it, each from its divider on its side, a
    // stack of them as far as its longest.
    let mut place = |list: &[usize], toward_left: bool, mut push: f64| {
        let mut k = 0;
        while k < list.len() {
            let (ga, gb) = span(list[k]);
            let group: Vec<usize> = list[k..].iter().copied().take_while(|i| span(*i).0 < gb - EPS && span(*i).1 > ga + EPS).collect();
            let group = if group.is_empty() { vec![list[k]] } else { group };
            let mut most: f64 = 0.0;
            for &i in &group {
                let (za, zb) = span(i);
                let e = long(i);
                from[i] = if toward_left { zb - push - e } else { za + push };
                most = most.max(e - (zb - za));
            }
            push += most;
            k += group.len();
        }
    };
    place(&left, true, push_left);
    place(&right, false, push_right);

    let longs: Vec<f64> = (0..zones.len()).map(long).collect();
    rows.into_iter()
        .enumerate()
        .map(|(i, (windows, _))| {
            let area = zones[i].0;
            let by = from[i] - start(a, &area);
            Unfolded { zone: i, area: spanning(a, area, from[i], longs[i]), windows: windows.into_iter().map(|(w, r)| (w, moved(a, r, by, 0.0))).collect() }
        })
        .collect()
}
