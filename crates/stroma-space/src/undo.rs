//! Undo of what changes a room as a whole (plan, phase 9): its layout, its
//! preset, its borders and cuts moved by hand, its floating windows moved
//! or resized, a window floated or tiled. The room as it was is kept in
//! the log; undone, it comes back as it was, with what has opened since
//! still in it and what has closed since gone from it.

use crate::log::Change;
use crate::{Room, RoomId, Space, WindowId};

/// A room as it was, kept in the log.
#[derive(Clone, Debug)]
pub struct Snapshot(pub(crate) Box<Room>);

impl PartialEq for Snapshot {
    fn eq(&self, other: &Snapshot) -> bool {
        format!("{:?}", self.0) == format!("{:?}", other.0)
    }
}

impl Snapshot {
    pub(crate) fn rename(&mut self, old: WindowId, new: WindowId) {
        for z in &mut self.0.zones {
            z.strip.replace(old, new);
        }
        for (w, _) in &mut self.0.floating {
            if *w == old {
                *w = new;
            }
        }
    }
}

impl Room {
    /// Its windows, tiled and floating.
    fn every_window(&self) -> Vec<WindowId> {
        self.zones.iter().flat_map(|z| z.strip.windows()).chain(self.floating.iter().map(|(w, _)| *w)).collect()
    }
}

impl Space {
    /// A room as it is now, to record once a change made by hand ends
    /// (`commit_mark`).
    pub fn mark_room(&mut self, room: RoomId) {
        self.marked = self.rooms.get(&room).cloned().map(Box::new);
    }

    /// The room of `w` marked (`mark_room`).
    pub fn mark_room_of(&mut self, w: WindowId) {
        if let Some(room) = self.room_of(w) {
            self.mark_room(room);
        }
    }

    /// The room marked recorded as it was, if it has changed since: one
    /// step to undo.
    pub fn commit_mark(&mut self) {
        if let Some(before) = self.marked.take() {
            self.record_room(*before);
        }
    }

    /// `before` recorded, if the room is no longer so.
    pub(crate) fn record_room(&mut self, before: Room) {
        let Some(now) = self.rooms.get(&before.id) else { return };
        if format!("{now:?}") != format!("{before:?}") {
            self.log.record(vec![Change::Room(Snapshot(Box::new(before)))]);
        }
    }

    /// A room put back as it was: whether it changed.
    pub(crate) fn restore_room(&mut self, Snapshot(before): Snapshot) -> bool {
        let mut before = *before;
        let id = before.id;
        let Some(now) = self.rooms.get(&id) else { return false };
        let now_windows = now.every_window();
        // What has closed since leaves it; what is elsewhere now comes back.
        for w in before.every_window() {
            if now_windows.contains(&w) {
                continue;
            }
            let elsewhere = self.place(w).is_some() || self.floating_room(w).is_some();
            if elsewhere {
                if self.take(w).is_none()
                    && let Some(r) = self.floating_room(w).and_then(|r| self.rooms.get_mut(&r))
                {
                    r.floating.retain(|(x, _)| *x != w);
                }
            } else {
                for z in &mut before.zones {
                    z.strip.take(w);
                }
                before.floating.retain(|(x, _)| *x != w);
            }
        }
        let was = before.every_window();
        let width = self.settings.column;
        let Some(r) = self.rooms.get_mut(&id) else { return false };
        let new_since: Vec<(WindowId, Option<crate::Rect>)> =
            now_windows.into_iter().filter(|w| !was.contains(w)).map(|w| (w, r.floating.iter().find(|(x, _)| *x == w).map(|(_, rect)| *rect))).collect();
        let changed = format!("{:?}", *r) != format!("{before:?}");
        before.name = r.name.clone();
        *r = before;
        // What has opened since stays, where a new window goes.
        for (w, floating) in new_since {
            match floating {
                Some(rect) => r.floating.push((w, rect)),
                None => {
                    let zone = r.zone_for_new();
                    let width = r.zones[zone].column.unwrap_or(width);
                    r.zones[zone].strip.open(w, width);
                }
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use crate::{Axis, Layout, Size, Space};

    fn space(n: u64) -> Space {
        let mut s = Space::default();
        s.add_monitor("A", Size { w: 1000.0, h: 600.0 }, Axis::Vertical);
        for w in 1..=n {
            s.open(w);
        }
        s
    }

    #[test]
    fn a_layout_changed_is_undone() {
        let mut s = space(2);
        let room = s.room_of(1).unwrap();
        s.mark_room(room);
        s.set_room_layout(room, Layout::Dwindle);
        s.commit_mark();
        assert_eq!(s.room(room).unwrap().layout(), Layout::Dwindle);
        assert!(s.undo());
        assert_eq!(s.room(room).unwrap().layout(), Layout::Scrolling);
    }

    #[test]
    fn floated_then_undone_it_is_tiled_where_it_was() {
        let mut s = space(3);
        let before = s.place(2).unwrap();
        s.toggle_floating(2, Size { w: 300.0, h: 200.0 });
        assert!(s.is_floating(2));
        assert!(s.undo());
        assert!(!s.is_floating(2));
        assert_eq!(s.place(2).unwrap().spot.column, before.spot.column);
    }

    #[test]
    fn what_opened_since_stays_and_what_closed_since_is_gone() {
        let mut s = space(2);
        let room = s.room_of(1).unwrap();
        s.mark_room(room);
        s.set_room_layout(room, Layout::Dwindle);
        s.commit_mark();
        s.open(3);
        s.close(2);
        assert!(s.undo());
        assert_eq!(s.room(room).unwrap().layout(), Layout::Scrolling);
        assert!(s.place(3).is_some(), "opened since: kept");
        assert!(s.place(2).is_none(), "closed since: not brought back");
        assert!(s.place(1).is_some());
    }

    #[test]
    fn a_change_by_hand_is_one_step() {
        let mut s = space(2);
        s.toggle_floating(1, Size { w: 300.0, h: 200.0 });
        let steps = s.log().len();
        s.mark_room_of(1);
        for _ in 0..10 {
            s.move_floating(1, crate::Point { x: 5.0, y: 0.0 });
        }
        s.commit_mark();
        assert_eq!(s.log().len(), steps + 1);
        let at = |s: &Space| s.arrange().into_iter().find(|p| p.window == 1).unwrap().rect.x;
        let moved = at(&s);
        assert!(s.undo());
        assert!((at(&s) - (moved - 50.0)).abs() < 1e-9);
    }
}

impl Space {
    /// The last change undone done again: whether there was one.
    pub fn redo(&mut self) -> bool {
        let Some(changes) = self.log.pop_undone() else { return false };
        let mut done = Vec::new();
        for c in changes {
            match c {
                Change::Moved { window, from, to: Some(to) } => {
                    if self.take(window).is_some() {
                        self.put(window, to);
                        done.push(Change::Moved { window, from, to: Some(to) });
                    }
                }
                Change::Resized { window, from, to } => {
                    let Some(place) = self.place(window) else { continue };
                    let Some(r) = self.rooms.get_mut(&place.room) else { continue };
                    r.zones[place.zone].strip.set_width(window, to);
                    done.push(Change::Resized { window, from, to });
                }
                Change::Room(snapshot) => {
                    let now = self.rooms.get(&snapshot.0.id).cloned();
                    if self.restore_room(snapshot)
                        && let Some(now) = now
                    {
                        done.push(Change::Room(Snapshot(Box::new(now))));
                    }
                }
                Change::Moved { .. } => {}
            }
        }
        let any = !done.is_empty();
        if any {
            self.log.redid(done);
            if let Some(w) = self.focused {
                self.focus(w);
            }
            self.tidy();
        }
        any
    }
}

#[cfg(test)]
mod redo_tests {
    use crate::{Axis, Layout, Size, Space};

    #[test]
    fn undone_then_done_again_then_undone_again() {
        let mut s = Space::default();
        s.add_monitor("A", Size { w: 1000.0, h: 600.0 }, Axis::Vertical);
        for w in 1..=3 {
            s.open(w);
        }
        let room = s.room_of(1).unwrap();
        s.focus(1);
        s.move_column(1);
        s.mark_room(room);
        s.set_room_layout(room, Layout::Dwindle);
        s.commit_mark();
        let column = |s: &Space| s.place(1).unwrap().spot.column;
        assert_eq!(column(&s), 1);
        assert!(s.undo());
        assert!(s.undo());
        assert_eq!((column(&s), s.room(room).unwrap().layout()), (0, Layout::Scrolling));
        assert!(s.redo());
        assert_eq!(column(&s), 1);
        assert!(s.redo());
        assert_eq!(s.room(room).unwrap().layout(), Layout::Dwindle);
        assert!(!s.redo());
        assert!(s.undo());
        assert_eq!(s.room(room).unwrap().layout(), Layout::Scrolling);
        // A new change forgets what was undone.
        s.move_column(-1);
        assert!(!s.redo());
    }
}
