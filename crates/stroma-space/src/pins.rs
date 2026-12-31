//! Pinned windows (a video's picture-in-picture): in every room of their
//! monitor, over its windows, a fullscreen one and the scratchpad too
//! (Akusen, 2026-12-31). They live in a room of their own, one for each
//! monitor, on no line, laid over whichever room the monitor shows: the
//! rooms change under them, they stand still. They keep no room from being
//! empty and take no part in its layout.

use std::collections::HashMap;

use crate::{Axis, Layout, MonitorId, Point, Rect, Room, RoomId, Size, Space, WindowId};

/// Of its monitor's usable width, what a tiled window takes once pinned.
const SHARE: f64 = 0.3;
/// And its shape, a video's.
const SHAPE: f64 = 16.0 / 9.0;

#[derive(Debug, Default)]
pub(crate) struct Pins {
    /// The room of each monitor's pinned windows, by the monitor's name: a
    /// monitor gone lends them to the first one until it is back.
    rooms: Vec<(String, RoomId)>,
    /// The pinned windows that were tiled, tiled again once let go.
    tiled: HashMap<WindowId, bool>,
}

impl Space {
    /// Whether a room is one of the pinned windows'.
    pub fn is_pin_room(&self, room: RoomId) -> bool {
        self.pins.rooms.iter().any(|(_, r)| *r == room)
    }

    pub fn is_pinned(&self, w: WindowId) -> bool {
        self.pins.tiled.contains_key(&w)
    }

    /// Whether any window is pinned.
    pub fn any_pinned(&self) -> bool {
        !self.pins.tiled.is_empty()
    }

    /// The rooms of the pinned windows, for `tidy` to keep.
    pub(crate) fn pin_rooms(&self) -> impl Iterator<Item = RoomId> + '_ {
        self.pins.rooms.iter().map(|(_, r)| *r)
    }

    /// The monitor a room of pinned windows is laid over.
    pub(crate) fn pin_monitor(&self, room: RoomId) -> Option<MonitorId> {
        let (name, _) = self.pins.rooms.iter().find(|(_, r)| *r == room)?;
        self.monitors.iter().find(|m| m.name == *name).or(self.monitors.first()).map(|m| m.id)
    }

    /// A monitor's room of pinned windows, made at the first.
    pub(crate) fn pin_room(&mut self, monitor: MonitorId) -> Option<RoomId> {
        let name = self.monitor(monitor)?.name.clone();
        if let Some((_, r)) = self.pins.rooms.iter().find(|(n, _)| *n == name) {
            return Some(*r);
        }
        let id = RoomId(self.id());
        self.rooms.insert(id, Room::new(id, Axis::Horizontal, Layout::Scrolling));
        self.pins.rooms.push((name, id));
        Some(id)
    }

    /// Where a pinned window opens: in the bottom right corner, a gap in
    /// from what windows may use, from the room's corner.
    pub(crate) fn corner(&self, monitor: MonitorId, size: Size) -> Rect {
        let Some(u) = self.monitor(monitor).map(|m| m.usable) else { return Rect::default() };
        let gap = self.settings.gap;
        let w = size.w.min(u.w - 2.0 * gap).max(1.0);
        let h = size.h.min(u.h - 2.0 * gap).max(1.0);
        Rect::new((u.x + u.w - gap - w).round(), (u.y + u.h - gap - h).round(), w, h)
    }

    /// A new window pinned over a monitor. The focus stays where it is: a
    /// video put aside is not what the keys are for.
    pub fn open_pinned(&mut self, w: WindowId, monitor: MonitorId, size: Size) -> Option<RoomId> {
        let room = self.pin_room(monitor)?;
        let rect = self.corner(monitor, size);
        self.rooms.get_mut(&room)?.floating.push((w, rect));
        self.pins.tiled.insert(w, false);
        self.tidy();
        Some(room)
    }

    /// A window pinned over the monitor it is on, or let go into the room
    /// shown there. Floating, it stays where it is; tiled, it is made
    /// small, in the corner, and tiled again once let go. The size it is
    /// to have, when that is not the one it had.
    pub fn toggle_pinned(&mut self, w: WindowId) -> Option<Size> {
        let from = self.room_of(w)?;
        let monitor = self.monitor_of_room(from)?;
        if let Some(tiled) = self.pins.tiled.remove(&w) {
            let room = self.active_room(monitor)?;
            let rect = self.take_floating(w)?;
            if tiled {
                let r = self.rooms.get_mut(&room)?;
                let zone = r.zone_for_new();
                let width = r.zones[zone].column.unwrap_or(self.settings.column);
                self.open_beside(room, zone, w, width);
            } else {
                self.rooms.get_mut(&room)?.floating.push((w, rect));
            }
            self.focus(w);
            self.tidy();
            return None;
        }
        // Out of its tissue: that is a run of tiles.
        self.leave_tissue(w);
        let (rect, asked) = match self.take_floating(w) {
            // The scratchpad's places are told from its own corner.
            Some(r) if self.is_pad(from) => (self.corner(monitor, Size { w: r.w, h: r.h }), None),
            Some(r) => (r, None),
            None => {
                self.take(w)?;
                let u = self.monitor(monitor)?.usable;
                let width = (u.w * SHARE).round();
                let size = Size { w: width, h: (width / SHAPE).round() };
                (self.corner(monitor, size), Some(size))
            }
        };
        let had = self.focused == Some(w);
        let room = self.pin_room(monitor)?;
        self.rooms.get_mut(&room)?.floating.push((w, rect));
        self.pins.tiled.insert(w, asked.is_some());
        if self.rooms.contains_key(&from) && self.room_home(from).is_some() {
            self.keep_in_view(from);
        }
        // The keys go back to the room's own windows.
        if had {
            self.focused = self.active_room(monitor).and_then(|r| self.room_focus(r)).or(Some(w));
        }
        self.tidy();
        asked
    }

    /// A floating window out of the room it is in, and where it was there.
    fn take_floating(&mut self, w: WindowId) -> Option<Rect> {
        let room = self.floating_room(w)?;
        let r = self.rooms.get_mut(&room)?;
        let i = r.floating.iter().position(|(x, _)| *x == w)?;
        if r.floating_focus == Some(w) {
            r.floating_focus = None;
        }
        Some(r.floating.remove(i).1)
    }

    /// A pinned window drawn by its client at another size: the edges
    /// nearest the screen's stay where they are, so one in a corner stays
    /// in it. Whether anything changed.
    pub fn resize_pinned(&mut self, w: WindowId, size: Size) -> bool {
        let Some(u) = self.floating_room(w).and_then(|r| self.floor(r)) else { return false };
        let size = self.fit_floating(w, size);
        let Some(old) = self.floating_rect(w) else { return false };
        if !self.resize_floating(w, size) {
            return false;
        }
        let far = |at: f64, length: f64, from: f64, whole: f64| at + length / 2.0 > from + whole / 2.0;
        let x = if far(old.x, old.w, u.x, u.w) { old.w - size.w } else { 0.0 };
        let y = if far(old.y, old.h, u.y, u.h) { old.h - size.h } else { 0.0 };
        self.move_floating(w, Point { x, y });
        true
    }

    fn floating_rect(&self, w: WindowId) -> Option<Rect> {
        self.rooms.get(&self.floating_room(w)?)?.floating.iter().find(|(x, _)| *x == w).map(|(_, r)| *r)
    }

    /// Where a pinned window of `room` stands in its monitor's room: its
    /// place; lent to another monitor, moved in where that is past what
    /// this one has.
    pub(crate) fn pinned_at(&self, room: RoomId, monitor: MonitorId, r: Rect) -> Rect {
        let Some(m) = self.monitor(monitor) else { return r };
        if self.pins.rooms.iter().any(|(name, x)| *x == room && *name == m.name) {
            return r;
        }
        // A strip of it always in reach.
        let reach = 48.0;
        let x = r.x.clamp((reach - r.w).min(0.0), (m.size.w - reach).max(0.0));
        let y = r.y.clamp((reach - r.h).min(0.0), (m.size.h - reach).max(0.0));
        Rect::new(x, y, r.w, r.h)
    }

    /// What says a window is pinned follows it: closed, sent to the
    /// scratchpad, brought back by an undo, it is no longer, or is.
    pub(crate) fn tidy_pins(&mut self) {
        let rooms: Vec<RoomId> = self.pin_rooms().collect();
        let here: Vec<WindowId> = rooms.iter().filter_map(|r| self.rooms.get(r)).flat_map(Room::windows).collect();
        self.pins.tiled.retain(|w, _| here.contains(w));
        for w in here {
            self.pins.tiled.entry(w).or_insert(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{Axis, MonitorId, Rect, Size, Space, WindowId};

    fn space(n: u64) -> (Space, MonitorId) {
        let mut s = Space::default();
        let m = s.add_monitor("A", Size { w: 1000.0, h: 600.0 }, Axis::Horizontal);
        for w in 1..=n {
            s.open(w);
        }
        (s, m)
    }

    /// Where a monitor's screen shows a window, from its corner.
    fn seen(s: &Space, m: MonitorId, w: WindowId) -> Rect {
        let room = s.room_rect(s.active_room(m).unwrap()).unwrap();
        let r = s.arrange().into_iter().find(|p| p.window == w).unwrap().rect;
        Rect::new(r.x - room.x, r.y - room.y, r.w, r.h)
    }

    #[test]
    fn a_pinned_window_stands_still_in_every_room() {
        let (mut s, m) = space(2);
        let was = s.focused();
        s.open_pinned(9, m, Size { w: 320.0, h: 180.0 });
        assert_eq!(s.focused(), was, "the focus stays");
        let at = seen(&s, m, 9);
        assert_eq!(at, Rect::new(1000.0 - 12.0 - 320.0, 600.0 - 12.0 - 180.0, 320.0, 180.0));
        s.switch_room(m, 1);
        assert_eq!(seen(&s, m, 9), at);
        assert!(s.in_sight(9) && s.focused().is_none(), "the empty room has no focus");
        let last = s.monitor(m).unwrap().rooms().len();
        assert_eq!(last, 2, "it makes no room full");
        s.switch_room(m, -1);
        assert_eq!(seen(&s, m, 9), at);
        assert_eq!(s.focused(), was);
    }

    #[test]
    fn it_is_over_every_window_and_the_scratchpad() {
        let (mut s, m) = space(1);
        s.open_pinned(9, m, Size { w: 320.0, h: 180.0 });
        s.set_fullscreen(1, true);
        s.open_floating(2, Size { w: 900.0, h: 500.0 });
        let room = s.room_rect(s.active_room(m).unwrap()).unwrap();
        let at = seen(&s, m, 9);
        let p = crate::Point { x: room.x + at.x + 100.0, y: room.y + at.y + 50.0 };
        assert_eq!(s.window_at_on(p, Some(m)), Some(9));
        assert_eq!(s.arrange().last().unwrap().window, 9);
    }

    #[test]
    fn a_tile_pinned_is_small_and_goes_back_to_the_tiles() {
        let (mut s, m) = space(2);
        assert_eq!(s.focused(), Some(2));
        assert!(s.toggle_pinned(2).is_some_and(|z| z.w == 300.0));
        assert!(s.is_pinned(2) && s.is_floating(2));
        assert_eq!(s.focused(), Some(1), "the keys go back to the room");
        s.switch_room(m, 1);
        assert!(s.toggle_pinned(2).is_none());
        assert!(!s.is_pinned(2) && !s.is_floating(2));
        assert_eq!(s.room_of(2), s.active_room(m), "in the room shown");
        assert_eq!(s.focused(), Some(2));
    }

    #[test]
    fn a_floating_one_keeps_its_place_both_ways() {
        let (mut s, m) = space(1);
        s.open_floating(2, Size { w: 400.0, h: 200.0 });
        let at = seen(&s, m, 2);
        assert!(s.toggle_pinned(2).is_none());
        assert_eq!(seen(&s, m, 2), at);
        s.toggle_pinned(2);
        assert!(s.is_floating(2) && !s.is_pinned(2));
        assert_eq!(seen(&s, m, 2), at);
    }

    #[test]
    fn its_client_resizing_it_keeps_the_corner() {
        let (mut s, m) = space(0);
        s.open_pinned(9, m, Size { w: 320.0, h: 180.0 });
        assert!(s.resize_pinned(9, Size { w: 200.0, h: 200.0 }));
        assert_eq!(seen(&s, m, 9), Rect::new(1000.0 - 12.0 - 200.0, 600.0 - 12.0 - 200.0, 200.0, 200.0));
        assert!(!s.resize_pinned(9, Size { w: 200.0, h: 200.0 }));
    }

    #[test]
    fn closed_or_sent_to_the_scratchpad_it_is_pinned_no_more() {
        let (mut s, m) = space(1);
        s.open_pinned(9, m, Size { w: 320.0, h: 180.0 });
        s.focus(9);
        s.close(9);
        assert!(!s.any_pinned());
        assert_eq!(s.focused(), Some(1), "the room's window has the keys again");
        s.open_pinned(8, m, Size { w: 320.0, h: 180.0 });
        s.focus(8);
        s.send_to_pad();
        assert!(s.in_pad(8) && !s.is_pinned(8));
    }

    #[test]
    fn it_goes_to_another_monitor_pinned_and_to_no_other_room() {
        let (mut s, a) = space(1);
        let b = s.add_monitor("B", Size { w: 800.0, h: 500.0 }, Axis::Horizontal);
        s.open_pinned(9, a, Size { w: 320.0, h: 180.0 });
        s.focus(9);
        let room = s.room_of(9);
        s.send_to_room(1);
        s.take_to_room(3);
        assert_eq!(s.room_of(9), room);
        s.send_to(s.active_room(b).unwrap());
        assert!(s.is_pinned(9));
        assert_eq!(s.monitor_of_room(s.room_of(9).unwrap()), Some(b));
        // Its monitor gone, over the one left; back, it is there again.
        s.move_floating(9, crate::Point { x: 0.0, y: 5000.0 });
        s.remove_monitor(b);
        assert!(seen(&s, a, 9).y < 600.0, "in reach there");
        assert_eq!(s.monitor_of_room(s.room_of(9).unwrap()), Some(a));
        assert!(s.in_sight(9));
        let b = s.add_monitor("B", Size { w: 800.0, h: 500.0 }, Axis::Horizontal);
        assert_eq!(s.monitor_of_room(s.room_of(9).unwrap()), Some(b));
    }

    #[test]
    fn what_acts_on_a_room_acts_on_the_one_shown() {
        let (mut s, m) = space(1);
        s.open_pinned(9, m, Size { w: 320.0, h: 180.0 });
        s.focus(9);
        assert_eq!(s.current_room(), s.active_room(m));
        s.toggle_floating(9, Size { w: 10.0, h: 10.0 });
        assert!(!s.is_pinned(9) && !s.is_floating(9), "tiled in the room shown");
        assert_eq!(s.room_of(9), s.active_room(m));
    }
}
