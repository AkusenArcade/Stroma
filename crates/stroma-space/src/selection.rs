//! Several windows selected move together (plan, phase 9): one of them
//! moved by hand brings the others beside it, in its room; floating ones
//! move by as much as it does; sent to a room, they all go.

use crate::log::Change;
use crate::scrolling::Spot;
use crate::{Place, Point, Space, WindowId};

impl Space {
    /// The other windows selected with `w`, in the order they were
    /// selected; none when `w` is not selected.
    /// Those of its tissue too.
    pub fn companions(&self, w: WindowId) -> Vec<WindowId> {
        let selected = if self.selection.contains(&w) { self.selection.clone() } else { Vec::new() };
        let mut out: Vec<WindowId> = selected.into_iter().filter(|x| *x != w).collect();
        for x in self.tissue_of(w).unwrap_or(&[]) {
            if *x != w && !out.contains(x) {
                out.push(*x);
            }
        }
        out
    }

    /// A floating window moved by hand, and the floating windows selected
    /// with it by as much.
    pub fn move_floating_with(&mut self, w: WindowId, by: Point) {
        self.move_floating(w, by);
        for other in self.companions(w) {
            self.move_floating(other, by);
        }
    }

    /// `lead` landed where it was moved by hand: the tiled windows selected
    /// with it come into its room as columns of their own right after it,
    /// in the order they were selected; floating ones come into its room
    /// as they are. One step to undo.
    pub fn gather(&mut self, lead: WindowId) {
        // Its tissue lying side by side already (carried with it) stays as
        // it lies, and the others come after its last window (Akusen
        // 2026-12-14: dragged to another room, the window taken first
        // was put first).
        let lying = self.tissue_lying(lead);
        let after = lying.last().copied().unwrap_or(lead);
        let others: Vec<WindowId> = self.companions(lead).into_iter().filter(|w| !lying.contains(w)).collect();
        if others.is_empty() {
            return;
        }
        let Some(room) = self.room_of(lead) else { return };
        let mut changes = Vec::new();
        let mut placed = 0;
        for w in others {
            if self.floating_room(w).is_some() {
                if self.room_of(w) != Some(room) {
                    self.send_these(vec![w], room);
                }
                continue;
            }
            let width = self.place(w).and_then(|p| self.rooms.get(&p.room)?.zones[p.zone].strip.width_of(w)).unwrap_or(self.settings.column);
            let Some(from) = self.take(w) else { continue };
            // Its lead tiled: beside it, in its zone; floating: a new
            // column of the room's.
            let to = match self.place(lead).and(self.place(after)) {
                Some(at) => Place { room, zone: at.zone, spot: Spot { column: at.spot.column + 1 + placed, row: 0, alone: true } },
                None => {
                    let zone = self.rooms.get(&room).expect("its room").zone_for_new();
                    let spot = self.open_beside(room, zone, w, width);
                    changes.push(Change::Moved { window: w, from: Some(from), to: Some(Place { room, zone, spot }) });
                    continue;
                }
            };
            if let Some(r) = self.rooms.get_mut(&room) {
                r.zones[to.zone].strip.put(w, to.spot, width);
            }
            placed += 1;
            // Beside it already (a tissue carried with it): no step.
            let now = self.place(w);
            if now != Some(from) {
                changes.push(Change::Moved { window: w, from: Some(from), to: now });
            }
        }
        if !changes.is_empty() {
            self.log.record(changes);
        }
        self.focus(lead);
        self.tidy();
    }
}

#[cfg(test)]
mod tests {
    use crate::{Axis, Size, Space};

    fn space() -> Space {
        let mut s = Space::default();
        s.add_monitor("A", Size { w: 1000.0, h: 600.0 }, Axis::Vertical);
        s
    }

    #[test]
    fn the_selected_come_beside_the_one_moved() {
        let mut s = space();
        for w in 1..=4 {
            s.open(w);
        }
        s.select(1, true);
        s.select(3, true);
        // 3 moved to the end (as a hand would land it): 1 follows it.
        s.gather(3);
        let columns: Vec<u64> = (1..=4).map(|w| s.place(w).unwrap().spot.column as u64).collect();
        let order: Vec<u64> = {
            let mut v: Vec<(u64, u64)> = (1..=4).map(|w| (columns[w as usize - 1], w)).collect();
            v.sort();
            v.into_iter().map(|(_, w)| w).collect()
        };
        assert_eq!(order, vec![2, 3, 1, 4]);
        assert_eq!(s.focused(), Some(3));
        // One step back.
        s.undo();
        let order: Vec<u64> = {
            let mut v: Vec<(usize, u64)> = (1..=4).map(|w| (s.place(w).unwrap().spot.column, w)).collect();
            v.sort();
            v.into_iter().map(|(_, w)| w).collect()
        };
        assert_eq!(order, vec![1, 2, 3, 4]);
    }

    #[test]
    fn an_unselected_window_moves_alone() {
        let mut s = space();
        for w in 1..=3 {
            s.open(w);
        }
        s.select(1, true);
        s.select(2, true);
        assert!(s.companions(3).is_empty());
        s.gather(3);
        assert_eq!(s.place(1).unwrap().spot.column, 0);
    }
}
