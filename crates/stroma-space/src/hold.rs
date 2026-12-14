//! A tiled window moved by hand: lifted out of its strip, it follows the
//! pointer (Stroma draws it), and a placeholder, `HOLDER`, stands in a strip
//! where it would land. The placeholder is laid out as a window is, so the
//! others make room for it; let go, the window takes its place, and the move
//! is one change in the log. Put back, it goes where it was.

use crate::{Axis, Layout, Place, Point, Rect, RoomId, Space, WindowId, log::Change, scrolling::Spot};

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

impl Space {
    /// A tiled window lifted to be moved by hand: the placeholder where it
    /// was. False for a floating window or one already lifted.
    pub fn lift(&mut self, w: WindowId) -> bool {
        if self.lifted.is_some() || w == HOLDER {
            return false;
        }
        let Some(from) = self.place(w) else { return false };
        let Some(r) = self.rooms.get_mut(&from.room) else { return false };
        let strip = &mut r.zones[from.zone].strip;
        let width = strip.width_of(w).unwrap_or(self.settings.column);
        strip.replace(w, HOLDER);
        let selected = self.selection.contains(&w);
        self.selection.retain(|x| *x != w);
        self.lifted = Some(Lifted { window: w, from, width, held: None, floating: None, selected });
        true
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
            } else if one {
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
        let to = match (self.place(HOLDER), lifted.floating) {
            (Some(place), _) => {
                let r = self.rooms.get_mut(&place.room).expect("found");
                r.zones[place.zone].strip.replace(HOLDER, w);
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
                self.put_with(w, lifted.from, lifted.width);
                lifted.from
            }
        };
        let to = self.place(w).unwrap_or(to);
        if lifted.floating.is_some() {
            self.log.record(vec![Change::Moved { window: w, from: None, to: Some(to) }]);
        } else if to != lifted.from {
            self.log.record(vec![Change::Moved { window: w, from: Some(lifted.from), to: Some(to) }]);
        }
        self.focus(w);
        self.tidy();
        Some(to)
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
            None => self.put_with(lifted.window, lifted.from, lifted.width),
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
