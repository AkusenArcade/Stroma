//! Swallowing: a window a terminal's program opens takes the terminal's
//! place, and the terminal is back there when it closes. A film started
//! from a shell is then where the shell was, not beside a prompt with
//! nothing to say until it ends.
//!
//! Only for the terminals a rule names (`swallow = true`), and never for a
//! program one refuses (`swallow = false`). The window's process must come
//! from the terminal's, however many shells are between; one that let go
//! of its terminal (`setsid`, a program already running that opens another
//! window) opens as any other. So does one that floats, or that a rule
//! gives a room.
//!
//! The terminal is kept out of the space meanwhile, as a group's hidden
//! tab is (stroma-space's `stand_in`): wherever the window that took its
//! place goes, that is where it comes back. `toggle-swallow` has it out
//! beside that window, or takes it back.

use stroma_space::WindowId;

use crate::App;

/// The process a process was started by.
fn parent(pid: i32) -> Option<i32> {
    // Past the name, in brackets and itself free to hold any.
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    stat.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()
}

/// Those a process comes from, the nearest first, up to init.
fn line_of(pid: i32) -> Vec<i32> {
    // A bound, should they change while they are read.
    std::iter::successors(parent(pid), |p| parent(*p)).take_while(|p| *p > 1).take(64).collect()
}

impl App {
    /// What the rules say of a window and swallowing.
    fn swallow_rule(&self, id: WindowId) -> Option<bool> {
        let t = &self.windows.get(&id)?.toplevel;
        let ((title, app_id), dialog) = (t.title_and_app(), t.is_dialog());
        self.config.config().rules.iter().rev().filter(|r| r.matches(&app_id, &title, dialog)).find_map(|r| r.swallow)
    }

    /// The terminal a window was opened from, tiled and there to give its
    /// place: the focused one, else the only one of its process, in a room
    /// shown (a terminal of many windows is one process: which of them it
    /// was cannot be told).
    pub(crate) fn terminal_of(&self, id: WindowId) -> Option<WindowId> {
        if !self.config.config().rules.iter().any(|r| r.swallow == Some(true)) || self.swallow_rule(id).is_some() {
            return None;
        }
        let line = line_of(self.pid_of(id)?);
        let of: Vec<WindowId> = self
            .windows
            .iter()
            .filter(|(w, win)| **w != id && win.mapped && !win.fullscreen && self.space.place(**w).is_some())
            .filter(|(w, _)| self.pid_of(**w).is_some_and(|p| line.contains(&p)) && self.swallow_rule(**w) == Some(true))
            .map(|(w, _)| *w)
            .collect();
        if let Some(f) = self.space.focused().filter(|f| of.contains(f)) {
            return Some(f);
        }
        let [only] = of.as_slice() else { return None };
        let room = self.space.room_of(*only)?;
        let shown = self.space.monitor_of_room(room).and_then(|m| self.space.active_room(m)) == Some(room);
        shown.then_some(*only)
    }

    /// The terminal whose place a window took.
    pub(crate) fn swallowed_by(&self, by: WindowId) -> Option<WindowId> {
        self.swallowed.iter().find(|(_, b)| **b == by).map(|(t, _)| *t)
    }

    /// The window to bring forward for `id`: the one in its place, where
    /// one took it.
    pub(crate) fn in_place_of(&self, id: WindowId) -> WindowId {
        self.swallowed.get(&id).copied().unwrap_or(id)
    }

    /// `id`, not in the space, put in a terminal's place. The terminal is
    /// drawn there until `id` has a picture (`swallow_shown`). Whether it
    /// was.
    pub(crate) fn swallow(&mut self, id: WindowId, terminal: WindowId) -> bool {
        if !self.space.stand_in(terminal, id) {
            return false;
        }
        self.tab_renamed(terminal, id);
        self.swallowed.insert(terminal, id);
        log::debug!("window {id}: in the place of the terminal {terminal}");
        true
    }

    /// A window with its first picture that took a terminal's place: drawn
    /// where that is, and that no more. Whether it took one.
    pub(crate) fn swallow_shown(&mut self, id: WindowId) -> bool {
        let Some(t) = self.swallowed_by(id) else { return false };
        self.drawn_where(t, id);
        self.present(t, false);
        self.present(id, true);
        true
    }

    /// A window closing or unmapped, before its group and the space let it
    /// go: the terminal whose place it took is back in it, wherever that
    /// is now. If it no longer has a tile's, in its room.
    pub(crate) fn swallow_gone(&mut self, id: WindowId) {
        // A terminal closed while out of sight.
        self.swallowed.remove(&id);
        let Some(t) = self.swallowed_by(id) else { return };
        self.swallowed.remove(&t);
        // In the group it was in, shown or not.
        let hidden = self.tab_hidden(id);
        self.tab_renamed(id, t);
        if hidden {
            return;
        }
        let focused = self.space.focused();
        let room = self.space.room_of(id).filter(|r| !self.space.is_pin_room(*r));
        self.drawn_where(id, t);
        self.space.set_fullscreen(id, false);
        if self.space.is_lifted(id) || self.space.place(id).is_none() || !self.space.stand_in(id, t) {
            self.space.close(id);
            match room.filter(|r| self.space.room(*r).is_some()) {
                Some(r) => self.space.open_in(t, r),
                None => self.space.open(t),
            };
            // It opens with the focus, which was another's.
            if let Some(f) = focused.filter(|f| *f != id) {
                self.space.focus(f);
            }
        }
        self.present(t, true);
    }

    /// `toggle-swallow`: the terminal the focused window took the place of
    /// out beside it, the focus where it was; or the one it was opened from
    /// taken in.
    pub(crate) fn toggle_swallow(&mut self) {
        let Some(id) = self.space.focused() else { return };
        if let Some(t) = self.swallowed_by(id) {
            self.swallowed.remove(&t);
            self.drawn_where(id, t);
            self.space.open(t);
            self.present(t, true);
            self.space.focus(id);
        } else if self.space.place(id).is_some()
            && !self.in_group(id)
            && !self.windows.get(&id).is_some_and(|w| w.fullscreen)
            && let Some(t) = self.terminal_of(id)
        {
            self.space.close(id);
            self.swallow(id, t);
            self.present(t, false);
            self.space.focus(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_comes_from_those_that_started_it() {
        let me = std::process::id() as i32;
        let mut child = std::process::Command::new("sleep").arg("10").spawn().unwrap();
        let line = line_of(child.id() as i32);
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(line.first(), Some(&me));
        assert_eq!(line[1..], line_of(me));
        assert!(line_of(i32::MAX).is_empty());
    }
}
