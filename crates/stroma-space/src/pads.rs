//! Scratchpads: rooms of their own, on no monitor's line, shown one at a
//! time over the room a monitor shows, never pushing it (questions.md,
//! round 2). A scratchpad comes in from the left edge, a third of the
//! screen (from the bottom on a screen taller than wide), and scrolls its
//! own windows; there are as many as hold windows, and one empty at the
//! end, as rooms are. They are not a monitor's: whichever monitor shows
//! one shows the same windows.

use crate::{Axis, MonitorId, Rect, Room, RoomId, Space, WindowId};

/// Of the screen, what a scratchpad covers: a third (Akusen, 2026-12-07,
/// was half), so beside two half-screen windows it leaves most of the
/// left one in view, and its windows, as wide as it, are a third too.
const SHARE: f64 = 1.0 / 3.0;
/// How far past the screen's edge a hidden scratchpad waits: its shadow
/// (Stroma draws Bioma's floating one) does not reach in.
const PAST: f64 = 260.0;
/// Drawn back while a window is moved, how much of a scratchpad stays on
/// the screen: a strip to bring it back by.
pub const STRIP: f64 = 56.0;

#[derive(Debug, Default)]
pub(crate) struct Pads {
    /// The scratchpads, in order; the last is empty.
    pub(crate) rooms: Vec<RoomId>,
    /// The one shown, or shown last.
    pub(crate) shown: usize,
    /// The monitor it is shown over; none while hidden.
    pub(crate) on: Option<MonitorId>,
    /// The monitor it was shown over last: where it hides.
    pub(crate) home: Option<MonitorId>,
    /// The window that had the focus before it was shown, given it back.
    back: Option<WindowId>,
    /// Drawn back to a strip at its edge while a window is moved, so the
    /// window can land anywhere under it (docs/plan.md, "Scratchpad").
    pub(crate) peek: bool,
    /// How far a finger has not brought it in yet: 0 whole, 1 past its
    /// edge (`set_pad_in`).
    out: f64,
}

impl Space {
    /// The scratchpad shown, or the one that would be.
    pub fn pad(&self) -> Option<RoomId> {
        self.pads.rooms.get(self.pads.shown).copied()
    }

    pub fn is_pad(&self, room: RoomId) -> bool {
        self.pads.rooms.contains(&room)
    }

    /// Whether a window lives in a scratchpad.
    pub fn in_pad(&self, w: WindowId) -> bool {
        self.room_of(w).is_some_and(|r| self.is_pad(r))
    }

    /// The monitor a scratchpad is shown over.
    pub fn pad_shown(&self) -> Option<MonitorId> {
        self.pads.on
    }

    /// The monitor a scratchpad's windows belong to: where it is shown, or
    /// was last, or the first.
    pub(crate) fn pad_monitor(&self) -> Option<MonitorId> {
        self.pads.on.or(self.pads.home).or_else(|| self.monitors.first().map(|m| m.id))
    }

    /// The monitor a scratchpad's windows are laid over.
    pub fn pad_home(&self) -> Option<MonitorId> {
        self.pad_monitor()
    }

    /// Hidden, the scratchpad moved to wait past another monitor's edge.
    pub fn set_pad_home(&mut self, monitor: MonitorId) {
        if self.pads.on.is_none() && self.monitor(monitor).is_some() {
            self.pads.home = Some(monitor);
        }
    }

    /// Where a scratchpad stands over a monitor's shown room, on the plane:
    /// shown, or hidden past the edge it comes from. Its edges are where a
    /// room's windows have theirs, a gap in from the room's, so its own
    /// windows, a gap in from it, are a little smaller than the room's.
    pub fn pad_area(&self, monitor: MonitorId, shown: bool) -> Option<Rect> {
        let at = self.pad_at(monitor, shown)?;
        if !shown || self.pads.out == 0.0 {
            return Some(at);
        }
        let past = self.pad_at(monitor, false)?;
        let k = self.pads.out;
        Some(Rect::new(at.x + (past.x - at.x) * k, at.y + (past.y - at.y) * k, at.w, at.h))
    }

    /// Where it stands once it is in, whatever a finger has brought of it.
    pub fn pad_whole(&self, monitor: MonitorId) -> Option<Rect> {
        self.pad_at(monitor, true)
    }

    /// How much of it a finger brings in (1: whole), while it is shown.
    pub fn set_pad_in(&mut self, share: f64) {
        self.pads.out = 1.0 - share;
    }

    /// How much of it is in when its inner edge is this far from the
    /// screen's edge it comes from: under the finger.
    pub fn pad_in_at(&self, monitor: MonitorId, inward: f64) -> f64 {
        let (Some(m), Some(whole), Some(past)) = (self.monitor(monitor), self.pad_at(monitor, true), self.pad_at(monitor, false)) else { return 1.0 };
        let Some(room) = m.shown().and_then(|r| self.room_rect(r)) else { return 1.0 };
        let edge = |a: Rect| if m.size.h > m.size.w { room.y + room.h - a.y } else { a.x + a.w - room.x };
        (inward - edge(past)) / (edge(whole) - edge(past)).max(1.0)
    }

    fn pad_at(&self, monitor: MonitorId, shown: bool) -> Option<Rect> {
        let m = self.monitor(monitor)?;
        let room = self.room_rect(m.shown()?)?;
        let u = m.usable;
        let gap = self.settings.gap;
        let work = Rect::new(room.x + u.x + gap, room.y + u.y + gap, u.w - 2.0 * gap, u.h - 2.0 * gap);
        let peek = shown && self.pads.peek;
        Some(if m.size.h > m.size.w {
            let h = (u.h - gap) * SHARE - gap;
            let y = if peek { work.y + work.h - STRIP } else { work.y + work.h - h };
            Rect::new(work.x, if shown { y } else { work.y + work.h + 2.0 * gap + PAST }, work.w, h)
        } else {
            let w = (u.w - gap) * SHARE - gap;
            let x = if peek { work.x - w + STRIP } else { work.x };
            Rect::new(if shown { x } else { work.x - w - 2.0 * gap - PAST }, work.y, w, work.h)
        })
    }

    /// Where a pointer counts as over the scratchpad shown over a monitor,
    /// as it stands now (whole, or drawn back to its strip): its area
    /// reaching out to the screen's edges on every side but the inner one.
    /// The gap between the screen's edge and the scratchpad is the
    /// scratchpad's: the strip covers it, so if the whole did not, a
    /// pointer held at the very edge would bring the scratchpad back and
    /// draw it away again at every motion (Akusen, 2026-12-07).
    pub fn pad_reach(&self, monitor: MonitorId) -> Option<Rect> {
        let m = self.monitor(monitor)?;
        let room = self.room_rect(m.shown()?)?;
        let area = self.pad_area(monitor, true)?;
        Some(if m.size.h > m.size.w {
            Rect::new(room.x, area.y, room.w, room.y + room.h - area.y)
        } else {
            Rect::new(room.x, room.y, area.x + area.w - room.x, room.h)
        })
    }

    /// The scratchpad shown drawn back to a strip at its edge, or whole
    /// again. Whether that changed anything.
    pub fn set_pad_peek(&mut self, on: bool) -> bool {
        let on = on && self.pads.on.is_some();
        if self.pads.peek == on {
            return false;
        }
        self.pads.peek = on;
        true
    }

    pub fn pad_peeking(&self) -> bool {
        self.pads.peek
    }

    /// The scratchpad shown over a monitor, or hidden. Shown, it has the
    /// focus (its window that had it); hidden, the window that had it
    /// before has it again.
    pub fn toggle_pad(&mut self, monitor: MonitorId) {
        self.tidy_pads();
        if self.pads.on == Some(monitor) {
            self.hide_pad();
            return;
        }
        if !self.focused.is_some_and(|w| self.in_pad(w)) {
            self.pads.back = self.focused;
        }
        self.pads.on = Some(monitor);
        self.pads.home = Some(monitor);
        if let Some(w) = self.pad().and_then(|r| self.room_focus(r)) {
            self.focus(w);
        }
    }

    fn hide_pad(&mut self) {
        self.pads.on = None;
        self.pads.peek = false;
        self.pads.out = 0.0;
        if self.focused.is_none_or(|w| self.in_pad(w)) {
            // Not one gone into a scratchpad since: focused, it would
            // bring the scratchpad back.
            let back = self.pads.back.take().filter(|w| (self.place(*w).is_some() || self.is_floating(*w)) && !self.in_pad(*w));
            let fallback = self.pad_monitor().and_then(|m| self.active_room(m)).and_then(|r| self.room_focus(r));
            self.focused = None;
            if let Some(w) = back.or(fallback) {
                self.focus(w);
            }
        }
    }

    /// The targets into the shown scratchpad (hidden, they go with it), or
    /// from a scratchpad back to the room its monitor shows.
    pub fn send_to_pad(&mut self) {
        self.tidy_pads();
        let targets = self.targets();
        let Some(first) = targets.first().copied() else { return };
        if self.in_pad(first) {
            let Some(room) = self.pad_monitor().and_then(|m| self.active_room(m)) else { return };
            self.send_these(targets, room);
            return;
        }
        let Some(pad) = self.pad() else { return };
        let shown = self.pads.on.is_some();
        self.send_these(targets, pad);
        if !shown {
            self.hide_pad();
        }
    }

    /// While a scratchpad is shown, the one `by` places along instead (the
    /// keys and wheel that switch rooms); false when none is shown.
    pub fn switch_pad(&mut self, by: isize) -> bool {
        if self.pads.on.is_none() {
            return false;
        }
        self.tidy_pads();
        let last = self.pads.rooms.len() as isize - 1;
        self.pads.shown = (self.pads.shown as isize + by).clamp(0, last) as usize;
        self.focused = None;
        if let Some(w) = self.pad().and_then(|r| self.room_focus(r)) {
            self.focus(w);
        }
        self.tidy_pads();
        true
    }

    /// As many scratchpads as hold windows, the one shown, and one empty
    /// at the end.
    pub(crate) fn tidy_pads(&mut self) {
        let shown = self.pad();
        let rooms = &self.rooms;
        self.pads.rooms.retain(|r| Some(*r) == shown || rooms.get(r).is_some_and(|room| !room.is_empty()));
        if self.pads.rooms.last().is_none_or(|r| !self.rooms[r].is_empty()) {
            self.next += 1;
            let id = RoomId(self.next);
            self.rooms.insert(id, Room::new(id, Axis::Horizontal, crate::Layout::Scrolling));
            self.pads.rooms.push(id);
        }
        self.pads.shown = shown.and_then(|s| self.pads.rooms.iter().position(|r| *r == s)).unwrap_or(0);
    }
}
