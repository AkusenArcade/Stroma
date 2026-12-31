//! A tiled window moved by hand: lifted out of its strip, it follows the
//! pointer (Stroma draws it), and a placeholder, `HOLDER`, stands in a strip
//! where it would land. The placeholder is laid out as a window is, so the
//! others make room for it; let go, the window takes its place, and the move
//! is one change in the log. Put back, it goes where it was.

use crate::{Room, Size, Axis, Layout, Place, Point, Rect, RoomId, Space, WindowId, log::Change, scrolling::Spot};

/// The window id the placeholder has in a strip: never a real window's.
pub const HOLDER: WindowId = WindowId::MAX;

/// Where the placeholder goes, said by the window it stands beside, so
/// taking it out first does not move the mark.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Beside {
    /// A column of its own before the window's column.
    Before(WindowId),
    /// A column of its own after it.
    After(WindowId),
    /// In the window's column, over it.
    Above(WindowId),
    /// In the window's column, under it.
    Below(WindowId),
    /// The first in an empty room.
    Alone,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Lifted {
    window: WindowId,
    from: Place,
    /// The width of the column it came from: the placeholder's.
    width: f64,
    /// Where the placeholder was last put.
    held: Option<(RoomId, usize, Beside)>,
    /// Lifted floating (Mod+Shift over the tiles): its room and place
    /// there, where it goes back unless the placeholder stands somewhere.
    floating: Option<(RoomId, Rect)>,
    /// It was selected: selected again once it lands or goes back.
    selected: bool,
}

/// The rest of a tissue lifted with one of its windows (Akusen
/// 2026-12-14: a tissue moves as one window): out of the strip while it is
/// carried, the placeholder as wide as all of them, and let go, set down
/// beside it in their order.
#[derive(Clone, Debug)]
pub(crate) struct Block {
    /// Each of the tissue's windows, the one lifted too, in their columns'
    /// order: its column's width and where it was.
    members: Vec<(WindowId, f64, Place)>,
    /// The column the first of them was in: where they go back.
    first: usize,
}

impl Space {
    /// A tiled window lifted to be moved by hand: the placeholder where it
    /// was. False for a floating window or one already lifted. In a
    /// tissue whose windows stand side by side, each alone in its column,
    /// the whole tissue is lifted with it.
    pub fn lift(&mut self, w: WindowId) -> bool {
        if self.lifted.is_some() || w == HOLDER {
            return false;
        }
        let Some(from) = self.place(w) else { return false };
        let block = self.block_of(w, from);
        // A tissue's move is one step to undo: its room as it was (several
        // moves walked back one by one would depend on their order).
        if block.is_some() {
            self.mark_room(from.room);
        }
        let Some(r) = self.rooms.get_mut(&from.room) else { return false };
        let strip = &mut r.zones[from.zone].strip;
        let mut width = strip.width_of(w).unwrap_or(self.settings.column);
        if let Some(b) = &block {
            for (m, _, _) in &b.members {
                if *m != w {
                    strip.take(*m);
                }
            }
            width = b.members.iter().map(|(_, wd, _)| *wd).sum();
        }
        strip.replace(w, HOLDER);
        if block.is_some() {
            strip.set_width(HOLDER, width);
        }
        let selected = self.selection.contains(&w);
        self.selection.retain(|x| *x != w);
        self.lifted = Some(Lifted { window: w, from, width, held: None, floating: None, selected });
        self.block = block;
        true
    }

    /// `w`'s tissue, to be lifted with it: all in its zone of a scrolling
    /// room, side by side, each alone in its column and not fullscreen.
    fn block_of(&self, w: WindowId, from: Place) -> Option<Block> {
        let members = self.tissue_of(w)?;
        let r = self.rooms.get(&from.room)?;
        let zone = &r.zones[from.zone];
        if zone.layout != Layout::Scrolling || self.is_pad(from.room) {
            return None;
        }
        let strip = &zone.strip;
        let mut at: Vec<(WindowId, f64, Place)> = Vec::new();
        for m in members {
            let p = self.place(*m).filter(|p| p.room == from.room && p.zone == from.zone && p.spot.alone && strip.column_of(*m).len() == 1 && !strip.is_full(*m))?;
            at.push((*m, strip.width_of(*m)?, p));
        }
        at.sort_by_key(|(_, _, p)| p.spot.column);
        let first = at.first()?.2.spot.column;
        let side_by_side = at.iter().enumerate().all(|(i, (_, _, p))| p.spot.column == first + i);
        (side_by_side && at.len() > 1).then_some(Block { members: at, first })
    }

    /// The windows moved by hand: the one lifted first, then those carried
    /// with it, in their order.
    pub fn lifted_all(&self) -> Vec<WindowId> {
        let Some(l) = self.lifted else { return Vec::new() };
        let mut out = vec![l.window];
        if let Some(b) = &self.block {
            out.extend(b.members.iter().map(|(m, _, _)| *m).filter(|m| *m != l.window));
        }
        out
    }

    /// Whether `w` is being moved by hand, lifted or carried.
    pub fn is_lifted(&self, w: WindowId) -> bool {
        self.lifted.is_some_and(|l| l.window == w) || self.block.as_ref().is_some_and(|b| b.members.iter().any(|(m, _, _)| *m == w))
    }

    /// Where each of the windows moved by hand would stand in `holder`,
    /// the placeholder's rectangle (`axis` its strip's): shared as their
    /// columns' widths share it.
    pub fn lifted_in(&self, holder: Rect) -> Vec<(WindowId, Rect)> {
        let Some(l) = self.lifted else { return Vec::new() };
        let Some(b) = &self.block else { return vec![(l.window, holder)] };
        let gap = self.settings.gap;
        let axis = self.place(HOLDER).and_then(|p| Some(self.rooms.get(&p.room)?.zones.get(p.zone)?.axis)).unwrap_or(Axis::Horizontal);
        let sum: f64 = b.members.iter().map(|(_, w, _)| *w).sum::<f64>().max(f64::EPSILON);
        let (mut at, length) = match axis {
            Axis::Horizontal => (holder.x, holder.w),
            Axis::Vertical => (holder.y, holder.h),
        };
        b.members
            .iter()
            .map(|(m, w, _)| {
                let len = (w / sum) * (length + gap) - gap;
                let r = match axis {
                    Axis::Horizontal => Rect::new(at, holder.y, len, holder.h),
                    Axis::Vertical => Rect::new(holder.x, at, holder.w, len),
                };
                at += len + gap;
                (*m, r)
            })
            .collect()
    }

    /// `w` no longer carried (closed while it was): whether it was.
    pub(crate) fn uncarry(&mut self, w: WindowId) -> bool {
        let lifted = self.lifted.map(|l| l.window);
        let Some(b) = &mut self.block else { return false };
        if lifted == Some(w) {
            return false;
        }
        let before = b.members.len();
        b.members.retain(|(m, _, _)| *m != w);
        before != b.members.len()
    }

    /// The carried windows set down beside `w`, where it now is, in their
    /// order, each with its own width (a scratchpad's whole).
    fn set_down(&mut self, w: WindowId) {
        let Some(b) = self.block.take() else { return };
        let Some(place) = self.place(w) else { return };
        let pad = self.is_pad(place.room);
        let Some(r) = self.rooms.get_mut(&place.room) else { return };
        let strip = &mut r.zones[place.zone].strip;
        let own = |wd: f64| if pad { 1.0 } else { wd };
        let i = b.members.iter().position(|(m, _, _)| *m == w).unwrap_or(0);
        if let Some((_, wd, _)) = b.members.get(i) {
            strip.set_width(w, own(*wd));
        }
        // Those before it, each put where it stands, so it goes on; then
        // those after it, each after the last.
        for (m, wd, _) in &b.members[..i] {
            let Some(s) = strip.find(w) else { break };
            strip.put(*m, Spot { column: s.column, row: 0, alone: true }, own(*wd));
        }
        let mut last = w;
        for (m, wd, _) in &b.members[i + 1..] {
            let Some(s) = strip.find(last) else { break };
            strip.put(*m, Spot { column: s.column + 1, row: 0, alone: true }, own(*wd));
            last = *m;
        }
        strip.focus(w);
    }

    /// A floating window lifted to be tiled by hand (Mod+Shift while it
    /// is dragged): out of its room's floating ones, the placeholder
    /// nowhere until it is held over the tiles. False for a tiled window
    /// or one already lifted.
    pub fn lift_floating(&mut self, w: WindowId) -> bool {
        if self.lifted.is_some() || w == HOLDER {
            return false;
        }
        let Some(room) = self.floating_room(w) else { return false };
        let r = self.rooms.get_mut(&room).expect("found above");
        let Some(at) = r.floating.iter().position(|(x, _)| *x == w) else { return false };
        let (_, rect) = r.floating.remove(at);
        if r.floating_focus == Some(w) {
            r.floating_focus = None;
        }
        let from = Place { room, zone: r.focused_zone, spot: Spot { column: 0, row: 0, alone: true } };
        let selected = self.selection.contains(&w);
        self.selection.retain(|x| *x != w);
        self.lifted = Some(Lifted { window: w, from, width: self.settings.column, held: None, floating: Some((room, rect)), selected });
        true
    }

    /// A window just opened as a tile that is to be floating after all (a
    /// browser's tab, carried by a drag): its room as `before`, scrolled as
    /// it was, or if other windows came or went since, closed up behind it.
    pub fn untile_new(&mut self, w: WindowId, before: Option<Room>, size: Size) -> bool {
        let Some(from) = self.take(w) else { return false };
        let all = |r: &Room| {
            let mut all: Vec<WindowId> = r.zones.iter().flat_map(|z| z.strip.windows()).chain(r.floating.iter().map(|(x, _)| *x)).collect();
            all.sort_unstable();
            all
        };
        match before.filter(|b| b.id == from.room && self.rooms.get(&b.id).is_some_and(|r| all(r) == all(b))) {
            Some(b) => {
                self.rooms.insert(b.id, b);
            }
            None => self.pull_back_zone(from.room, from.zone),
        }
        let rect = self.centred(from.room, size);
        self.rooms.get_mut(&from.room).expect("its room").floating.push((w, rect));
        self.focus(w);
        self.tidy();
        true
    }

    /// Whether the window being moved was floating before it was lifted.
    pub fn lifted_floating(&self) -> bool {
        self.lifted.is_some_and(|l| l.floating.is_some())
    }

    /// The window being moved by hand.
    pub fn lifted(&self) -> Option<WindowId> {
        self.lifted.map(|l| l.window)
    }

    /// Where the placeholder stands now, on the plane.
    pub fn holder_rect(&self) -> Option<Rect> {
        self.lifted?;
        self.arrange().into_iter().find(|p| p.window == HOLDER).map(|p| p.rect)
    }

    /// The placeholder moved to where the window would land with the
    /// pointer at `p` (the plane) over `room`. True when it moved.
    pub fn hold_over(&mut self, room: RoomId, p: Point) -> bool {
        let Some(lifted) = self.lifted else { return false };
        if !self.rooms.contains_key(&room) {
            return false;
        }
        // Alone in the last room with windows, it has nowhere new to go in
        // the empty one after it: that room would only take its place, and
        // another come and the old one go. Over it, it stays where it was.
        let room = if self.only_trades_places(lifted.from.room, room) { lifted.from.room } else { room };
        // The zone it is over, and the windows there.
        let zone = self.zone_at(room, p).unwrap_or(self.rooms[&room].focused_zone);
        let strip = &self.rooms[&room].zones[zone].strip;
        let placed: Vec<(WindowId, Rect)> = self.arrange().into_iter().filter(|x| x.room == room && !x.floating && strip.contains(x.window)).map(|x| (x.window, x.rect)).collect();
        // Over the placeholder itself: it stays.
        if placed.iter().any(|(w, r)| *w == HOLDER && r.contains(p)) {
            return false;
        }
        let axis = self.rooms[&room].zones[zone].axis;
        // Unfolded in the overview, a zone across the monitor lies in a
        // row along it (unfold.rs): before and after are along the row,
        // and nothing goes into another's column, which would be beside it
        // too, a window halved.
        let monitor = self.room_home(room).map(|(m, _)| self.monitors[m].axis);
        let unfolded_across = self.unfolded && self.rooms[&room].zones.len() > 1 && monitor.is_some_and(|a| a != axis);
        let axis = if unfolded_across { monitor.unwrap_or(axis) } else { axis };
        let layout = self.rooms[&room].zones[zone].layout;
        let (dwindle, one) = (layout == Layout::Dwindle, layout == Layout::Monocle);
        let others: Vec<&(WindowId, Rect)> = placed.iter().filter(|(w, _)| *w != HOLDER).collect();
        // A rectangle along the strip's axis and across it: start, length.
        let along = |r: &Rect| -> (f64, f64, f64, f64) {
            match axis {
                Axis::Horizontal => (r.x, r.w, r.y, r.h),
                Axis::Vertical => (r.y, r.h, r.x, r.w),
            }
        };
        let (pa, pc) = match axis {
            Axis::Horizontal => (p.x, p.y),
            Axis::Vertical => (p.y, p.x),
        };
        let beside = if let Some((w, r)) = others.iter().find(|(_, r)| r.contains(p)) {
            let (a, len, c, wide) = along(r);
            let (fa, fc) = ((pa - a) / len.max(1.0), (pc - c) / wide.max(1.0));
            // Dwindle splits the window it is over: across the split as
            // the layout would cut it, in halves.
            if dwindle {
                if len >= wide {
                    if fa < 0.5 { Beside::Before(*w) } else { Beside::After(*w) }
                } else if fc < 0.5 {
                    Beside::Above(*w)
                } else {
                    Beside::Below(*w)
                }
            } else if one || unfolded_across {
                if fa < 0.5 { Beside::Before(*w) } else { Beside::After(*w) }
            } else if fc < 0.25 {
                Beside::Above(*w)
            } else if fc > 0.75 {
                Beside::Below(*w)
            } else if fa < 0.5 {
                Beside::Before(*w)
            } else {
                Beside::After(*w)
            }
        } else {
            // In a gap or past the ends: beside the nearest column.
            let nearest = others.iter().min_by(|x, y| {
                let d = |r: &Rect| {
                    let (a, len, ..) = along(r);
                    if pa < a { a - pa } else if pa > a + len { pa - a - len } else { 0.0 }
                };
                d(&x.1).total_cmp(&d(&y.1))
            });
            match nearest {
                Some((w, r)) => {
                    let (a, len, ..) = along(r);
                    if pa < a + len / 2.0 { Beside::Before(*w) } else { Beside::After(*w) }
                }
                None => Beside::Alone,
            }
        };
        // A tissue carried goes in as columns of their own, never into
        // another's column.
        let beside = match beside {
            Beside::Above(w) if self.block.is_some() => Beside::Before(w),
            Beside::Below(w) if self.block.is_some() => Beside::After(w),
            b => b,
        };
        // A tissue lying there is one window: nothing goes inside it.
        let beside = self.beside_tissue(beside);
        if lifted.held == Some((room, zone, beside)) {
            return false;
        }
        // Standing alone where it would go as a column of its own: it is
        // there already.
        if let Some(place) = self.place(HOLDER)
            && place.room == room
            && place.zone == zone
            && place.spot.alone
            && let Some(r) = self.rooms.get(&room)
        {
            let strip = &r.zones[place.zone].strip;
            let next_to = |w: WindowId, by: isize| strip.find(w).is_some_and(|s| s.column as isize + by == place.spot.column as isize);
            let there = match beside {
                Beside::Before(w) => next_to(w, -1),
                Beside::After(w) => next_to(w, 1),
                // The only one there.
                Beside::Alone => true,
                _ => false,
            };
            if there {
                if let Some(l) = &mut self.lifted {
                    l.held = Some((room, zone, beside));
                }
                return false;
            }
        }
        self.take_holder();
        // A scratchpad's windows take its whole width; one leaving it takes
        // a new column's.
        let width = if self.is_pad(room) {
            1.0
        } else if self.is_pad(lifted.from.room) {
            self.settings.column
        } else {
            lifted.width
        };
        let gap = self.settings.gap;
        let length = self.zone_length(room, zone);
        let r = self.rooms.get_mut(&room).expect("checked above");
        let strip = &mut r.zones[zone].strip;
        let spot = match beside {
            Beside::Alone => Spot { column: 0, row: 0, alone: true },
            Beside::Before(w) | Beside::After(w) | Beside::Above(w) | Beside::Below(w) => {
                let Some(s) = strip.find(w) else { return false };
                match beside {
                    Beside::Before(_) => Spot { column: s.column, row: 0, alone: true },
                    Beside::After(_) => Spot { column: s.column + 1, row: 0, alone: true },
                    Beside::Above(_) => Spot { column: s.column, row: s.row, alone: false },
                    _ => Spot { column: s.column, row: s.row + 1, alone: false },
                }
            }
        };
        let focused = strip.focused();
        strip.put(HOLDER, spot, width);
        // The strip scrolled the least that shows the placeholder whole:
        // held past a screen's edge, the strip comes along. Its focus
        // stays where it was: the placeholder is not a window to look at.
        if let Some(length) = length {
            strip.keep_in_view(length, gap);
        }
        if let Some(f) = focused {
            strip.focus(f);
        }
        if let Some(l) = &mut self.lifted {
            l.held = Some((room, zone, beside));
        }
        self.tidy();
        true
    }

    /// Let go: the window where the placeholder stands, or where it was
    /// if the placeholder stands nowhere. Its place.
    pub fn drop_lifted(&mut self) -> Option<Place> {
        let lifted = self.lifted.take()?;
        let w = lifted.window;
        if lifted.selected {
            self.selection.push(w);
        }
        // Into a zone that holds no more: the one there takes its place.
        let swapped = self.place(HOLDER).and_then(|place| self.occupant(&lifted, place));
        let to = match (self.place(HOLDER), lifted.floating) {
            (Some(place), _) => {
                let r = self.rooms.get_mut(&place.room).expect("found");
                r.zones[place.zone].strip.replace(HOLDER, w);
                if let Some((o, _)) = swapped {
                    r.zones[place.zone].strip.take(o);
                    self.put_with(o, lifted.from, lifted.width);
                }
                place
            }
            // Floating and held over no tile: floating again, where it was.
            (None, Some((room, rect))) => {
                if let Some(r) = self.rooms.get_mut(&room) {
                    r.floating.push((w, rect));
                }
                self.focus(w);
                self.tidy();
                return None;
            }
            (None, None) => {
                let back = self.block.as_ref().map_or(lifted.from, |b| Place { spot: Spot { column: b.first, row: 0, alone: true }, ..lifted.from });
                self.put_with(w, back, lifted.width);
                back
            }
        };
        if self.block.is_some() {
            self.set_down(w);
            self.focus(w);
            self.tidy();
            self.commit_mark();
            return self.place(w);
        }
        let to = self.place(w).unwrap_or(to);
        if lifted.floating.is_some() {
            self.log.record(vec![Change::Moved { window: w, from: None, to: Some(to) }]);
        } else if to != lifted.from {
            let mut changes = vec![Change::Moved { window: w, from: Some(lifted.from), to: Some(to) }];
            if let Some((o, was)) = swapped {
                changes.push(Change::Moved { window: o, from: Some(was), to: self.place(o) });
            }
            self.log.record(changes);
        }
        self.focus(w);
        self.tidy();
        Some(to)
    }

    /// The window to change places with one let go at `place`, the
    /// placeholder's, and where it is: there when its zone holds no more
    /// and the one let go comes from another zone. The one it was held
    /// beside, else the zone's focus, else its first. A tissue carried, or
    /// a window that was floating, has no place of its own to give: the
    /// zone's overflow takes the one too many (`Room::overflow`).
    fn occupant(&self, lifted: &Lifted, place: Place) -> Option<(WindowId, Place)> {
        if self.block.is_some() || lifted.floating.is_some() || (place.room, place.zone) == (lifted.from.room, lifted.from.zone) {
            return None;
        }
        let zone = self.rooms.get(&place.room)?.zones.get(place.zone)?;
        let n = zone.holds?;
        let there: Vec<WindowId> = zone.strip.windows().filter(|x| *x != HOLDER).collect();
        if there.len() < n.max(1) {
            return None;
        }
        let beside = match lifted.held {
            Some((room, z, Beside::Before(x) | Beside::After(x) | Beside::Above(x) | Beside::Below(x))) if (room, z) == (place.room, place.zone) => Some(x),
            _ => None,
        };
        let o = beside.filter(|x| there.contains(x)).or(zone.strip.focused().filter(|x| there.contains(x))).or(there.first().copied())?;
        Some((o, self.place(o)?))
    }

    /// Put back where it was, as if never lifted.
    pub fn cancel_lifted(&mut self) {
        let Some(lifted) = self.lifted.take() else { return };
        if lifted.selected {
            self.selection.push(lifted.window);
        }
        self.take_holder();
        match lifted.floating {
            Some((room, rect)) => {
                if let Some(r) = self.rooms.get_mut(&room) {
                    r.floating.push((lifted.window, rect));
                }
            }
            None => match &self.block {
                // Its tissue where it was, as it was.
                Some(b) => {
                    let back = Place { spot: Spot { column: b.first, row: 0, alone: true }, ..lifted.from };
                    self.put_with(lifted.window, back, lifted.width);
                    self.set_down(lifted.window);
                    self.marked = None;
                }
                None => self.put_with(lifted.window, lifted.from, lifted.width),
            },
        }
        self.focus(lifted.window);
        self.tidy();
    }

    /// Whether a window lifted alone out of `from` would only trade places
    /// with `to`: `to` the empty room ending the line, just after `from`,
    /// and nothing else in `from`.
    fn only_trades_places(&self, from: RoomId, to: RoomId) -> bool {
        let (Some((m, i)), Some((n, j))) = (self.room_home(from), self.room_home(to)) else { return false };
        let line = &self.monitors[m].rooms;
        let (a, b) = (&self.rooms[&from], &self.rooms[&to]);
        m == n
            && j == i + 1
            && j + 1 == line.len()
            && b.is_empty()
            && b.name.is_none()
            && a.name.is_none()
            && a.floating.is_empty()
            && a.zones.iter().all(|z| z.strip.windows().all(|w| w == HOLDER))
    }

    /// The placeholder out of whatever strip holds it.
    fn take_holder(&mut self) {
        if let Some(place) = self.place(HOLDER)
            && let Some(r) = self.rooms.get_mut(&place.room)
        {
            r.zones[place.zone].strip.take(HOLDER);
        }
    }

    /// `w` at `place` with its column's width; its room gone, in the room
    /// its monitor shows.
    fn put_with(&mut self, w: WindowId, place: Place, width: f64) {
        let room = if self.rooms.contains_key(&place.room) {
            place.room
        } else {
            match self.active.and_then(|m| self.active_room(m)) {
                Some(r) => r,
                None => return,
            }
        };
        if let Some(r) = self.rooms.get_mut(&room) {
            let zone = place.zone.min(r.zones.len() - 1);
            r.zones[zone].strip.put(w, place.spot, width);
        }
    }
}
