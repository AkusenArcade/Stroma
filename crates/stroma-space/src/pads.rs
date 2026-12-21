//! The scratchpad: a room of its own, on no monitor's line, shown over the
//! room a monitor shows, never pushing it (questions.md, round 2). It comes
//! in from the left edge, a third of the screen (from the bottom on a
//! screen taller than wide), and scrolls its own windows. There is one
//! (Akusen, 2026-12-15: several, with rooms' own steps between them, were
//! too much to keep in mind); it stays where it is while the rooms under it
//! are switched. It is not a monitor's: whichever monitor shows it shows
//! the same windows.

use crate::{Axis, MonitorId, Rect, Room, RoomId, Space, WindowId};

/// Of the screen, what a scratchpad covers at first: a third (Akusen,
/// 2026-12-07, was half), so beside two half-screen windows it leaves most
/// of the left one in view, and its windows, as wide as it, are a third
/// too.
const SHARE: f64 = 1.0 / 3.0;
/// The shares `cycle_pad_size` steps through, and back to the first
/// (Akusen, 2026-12-21).
pub const PAD_SHARES: [f64; 4] = [1.0 / 3.0, 1.0 / 2.0, 2.0 / 3.0, 1.0];
/// How far past the screen's edge a hidden scratchpad waits: its shadow
/// (Stroma draws Bioma's floating one) does not reach in.
const PAST: f64 = 260.0;
/// Drawn back while a window is moved, how much of a scratchpad stays on
/// the screen: a strip to bring it back by.
pub const STRIP: f64 = 56.0;

#[derive(Debug, Default)]
pub(crate) struct Pads {
    /// Its room, there from the space's first change on.
    pub(crate) room: Option<RoomId>,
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
    /// Of the screen, what it covers across (its height on a screen taller
    /// than wide); 0 until changed, a third.
    share: f64,
}

impl Space {
    /// Of the screen, what the scratchpad covers.
    pub fn pad_share(&self) -> f64 {
        if self.pads.share > 0.0 { self.pads.share } else { SHARE }
    }

    /// The scratchpad's next size of `PAD_SHARES` (after the last, the
    /// first): its windows, as wide as it, follow. The share it has now.
    pub fn cycle_pad_size(&mut self) -> f64 {
        let now = self.pad_share();
        let at = PAD_SHARES.iter().position(|s| (s - now).abs() < 1e-6);
        let next = at.map_or(PAD_SHARES[0], |i| PAD_SHARES[(i + 1) % PAD_SHARES.len()]);
        self.pads.share = next;
        next
    }

    /// The scratchpad's room, shown or not.
    pub fn pad(&self) -> Option<RoomId> {
        self.pads.room
    }

    pub fn is_pad(&self, room: RoomId) -> bool {
        self.pads.room == Some(room)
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

    /// A window fullscreen on a scratchpad that stands at `area`: all of it
    /// inside its outline, where its windows are cut.
    pub(crate) fn pad_filled(area: Rect) -> Rect {
        let i = crate::PAD_INSET;
        Rect::new(area.x + i, area.y + i, (area.w - 2.0 * i).max(1.0), (area.h - 2.0 * i).max(1.0))
    }

    /// Where a room's floating windows have room, from the corner their
    /// places are told from: its usable area, or a scratchpad's whole, a
    /// gap in from its edges.
    pub(crate) fn floor(&self, room: RoomId) -> Option<Rect> {
        if self.is_pad(room) {
            let gap = self.settings.gap;
            let a = self.pad_whole(self.pad_monitor()?)?;
            return Some(Rect::new(gap, gap, (a.w - 2.0 * gap).max(1.0), (a.h - 2.0 * gap).max(1.0)));
        }
        self.monitor_of_room(room).and_then(|m| self.monitor(m)).map(|m| m.usable)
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
            let h = (u.h - gap) * self.pad_share() - gap;
            let y = if peek { work.y + work.h - STRIP } else { work.y + work.h - h };
            Rect::new(work.x, if shown { y } else { work.y + work.h + 2.0 * gap + PAST }, work.w, h)
        } else {
            let w = (u.w - gap) * self.pad_share() - gap;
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

    /// A monitor shows another room: the focus goes there, unless a window
    /// of the scratchpad shown over it has it, which keeps it. Hidden
    /// later, the scratchpad gives it to the room shown then.
    pub(crate) fn focus_shown(&mut self, monitor: MonitorId, room: RoomId) {
        // The window it remembers may have been focused in place, unseen.
        self.keep_in_view(room);
        if self.pads.on == Some(monitor) && self.focused.is_some_and(|w| self.in_pad(w)) {
            self.pads.back = None;
            return;
        }
        self.focused = self.rooms.get(&room).and_then(Room::focus_here);
    }

    /// A window of the scratchpad's focused brings it.
    pub(crate) fn bring_pad(&mut self, room: RoomId) {
        if !self.is_pad(room) {
            return;
        }
        if self.pads.on.is_none() {
            self.pads.on = self.pad_monitor();
        }
        self.pads.home = self.pads.on;
    }

    /// The scratchpad's room, made once.
    pub(crate) fn tidy_pads(&mut self) {
        if self.pads.room.is_none() {
            self.next += 1;
            let id = RoomId(self.next);
            self.rooms.insert(id, Room::new(id, Axis::Horizontal, crate::Layout::Scrolling));
            self.pads.room = Some(id);
        }
    }
}
