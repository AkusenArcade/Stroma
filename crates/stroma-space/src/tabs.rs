//! What the space knows of tabs (docs/plan.md, phase 7): a group of windows
//! holds one place, the one shown standing in it. The others are not in the
//! space at all (the compositor keeps them); switching tab puts another in
//! the same place (`stand_in`), so every layout, zone and move treats a
//! group as the one window it shows. Over that window the group's strip of
//! tabs takes a band (`set_band`), which the window is laid out under.

use crate::{Space, WindowId};

impl Space {
    /// `new`, a window the space does not hold, put where `old` is (tiled
    /// or floating), with its fullscreen, selection, focus and band; `old`
    /// leaves the space. Whether `old` was there.
    pub fn stand_in(&mut self, old: WindowId, new: WindowId) -> bool {
        if old == new || self.place(new).is_some() || self.floating_room(new).is_some() {
            return false;
        }
        let mut found = false;
        for r in self.rooms.values_mut() {
            for z in &mut r.zones {
                found |= z.strip.replace(old, new);
            }
            for (w, _) in &mut r.floating {
                if *w == old {
                    *w = new;
                    found = true;
                }
            }
            if r.floating_focus == Some(old) {
                r.floating_focus = Some(new);
            }
        }
        if !found {
            return false;
        }
        if self.fullscreen.remove(&old) {
            self.fullscreen.insert(new);
        }
        for w in self.selection.iter_mut().chain(self.tissues.iter_mut().flatten()) {
            if *w == old {
                *w = new;
            }
        }
        if let Some(b) = self.bands.remove(&old) {
            self.bands.insert(new, b);
        }
        if let Some(beside) = self.racked.remove(&old) {
            self.racked.insert(new, beside);
        }
        for beside in self.racked.values_mut() {
            if *beside == old {
                *beside = new;
            }
        }
        if self.focused == Some(old) {
            self.focused = Some(new);
        }
        // Undo knows windows by id: what it said of `old` is said of `new`.
        self.log.rename(old, new);
        true
    }

    /// The band over a window its group's tabs take, logical units (0:
    /// none). It is laid out under it, unless fullscreen.
    pub fn set_band(&mut self, w: WindowId, height: f64) {
        if height > 0.0 {
            self.bands.insert(w, height);
        } else {
            self.bands.remove(&w);
        }
    }

    pub fn band(&self, w: WindowId) -> f64 {
        self.bands.get(&w).copied().unwrap_or(0.0)
    }
}

#[cfg(test)]
mod tests {
    use crate::{Axis, Settings, Size, Space};

    fn space() -> Space {
        let mut s = Space::new(Settings::default());
        s.add_monitor("DP-1", Size { w: 1920.0, h: 1080.0 }, Axis::Horizontal);
        s
    }

    #[test]
    fn a_tab_stands_in_the_place_of_the_one_shown() {
        let mut s = space();
        let (a, b) = (1, 2);
        s.open(a);
        s.open(b);
        let before = s.arrange().into_iter().find(|p| p.window == a).unwrap().rect;
        let c = 99;
        assert!(s.stand_in(a, c));
        assert!(s.place(a).is_none());
        let now = s.arrange().into_iter().find(|p| p.window == c).unwrap().rect;
        assert_eq!(before, now);
        assert!(s.place(b).is_some());
        // Not twice.
        assert!(!s.stand_in(b, c));
    }

    #[test]
    fn the_focus_goes_with_the_place() {
        let mut s = space();
        let a = 1;
        s.open(a);
        s.focus(a);
        assert!(s.stand_in(a, 50));
        assert_eq!(s.focused(), Some(50));
    }

    #[test]
    fn a_band_is_taken_from_the_top_of_its_window() {
        let mut s = space();
        let a = 1;
        s.open(a);
        let r = s.arrange().into_iter().find(|p| p.window == a).unwrap().rect;
        s.set_band(a, 30.0);
        let b = s.arrange().into_iter().find(|p| p.window == a).unwrap().rect;
        assert_eq!((b.y, b.h), (r.y + 30.0, r.h - 30.0));
        // It goes with the place.
        s.stand_in(a, 7);
        assert_eq!(s.band(7), 30.0);
    }
}
