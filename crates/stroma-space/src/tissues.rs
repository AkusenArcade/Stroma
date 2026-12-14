//! Tissues of windows (plan, phase 9): the selected windows bound into
//! one, side by side in their room, moved, sent and resized as one until
//! they are unbound. A window closed leaves its tissue; a tissue of one is
//! none.

use crate::log::Change;
use crate::{Layout, Space, WindowId};

impl Space {
    /// The selected tiled windows bound into a tissue, beside the first
    /// selected: whether one was made. Windows already in a tissue leave
    /// it for this one. The selection is spent.
    pub fn bind(&mut self) -> bool {
        let chosen: Vec<WindowId> = self.selection.iter().copied().filter(|w| self.place(*w).is_some()).collect();
        if chosen.len() < 2 {
            return false;
        }
        let lead = chosen[0];
        // Beside the first, in the order selected.
        self.selection = chosen.clone();
        self.gather(lead);
        self.selection.clear();
        for w in &chosen {
            self.leave_tissue(*w);
        }
        self.tissues.push(chosen);
        true
    }

    /// The tissue `w` is in unbound: its windows, if it was in one.
    pub fn unbind(&mut self, w: WindowId) -> Option<Vec<WindowId>> {
        let i = self.tissues.iter().position(|t| t.contains(&w))?;
        Some(self.tissues.remove(i))
    }

    /// The windows of `w`'s tissue, `w` among them, in the order bound.
    pub fn tissue_of(&self, w: WindowId) -> Option<&[WindowId]> {
        self.tissues.iter().find(|t| t.contains(&w)).map(Vec::as_slice)
    }

    pub fn tissues(&self) -> &[Vec<WindowId>] {
        &self.tissues
    }

    /// `w` out of its tissue, the tissue gone when one is left.
    pub(crate) fn leave_tissue(&mut self, w: WindowId) {
        for t in &mut self.tissues {
            t.retain(|x| *x != w);
        }
        self.tissues.retain(|t| t.len() > 1);
    }

    /// The windows `list` names and those bound with them.
    pub(crate) fn with_tissues(&self, list: Vec<WindowId>) -> Vec<WindowId> {
        let mut out = list.clone();
        for w in list {
            for x in self.tissue_of(w).unwrap_or(&[]) {
                if !out.contains(x) {
                    out.push(*x);
                }
            }
        }
        out
    }

    /// The focused window's tissue moved `by` columns as a block, in a
    /// scrolling zone, when all of it is there: whether it was.
    pub(crate) fn move_tissue(&mut self, by: isize) -> bool {
        let Some(w) = self.focused else { return false };
        let Some(members) = self.tissue_of(w).map(<[WindowId]>::to_vec) else { return false };
        let Some(place) = self.place(w) else { return false };
        let Some(r) = self.rooms.get(&place.room) else { return false };
        let zone = &r.zones[place.zone];
        if zone.layout != Layout::Scrolling || members.iter().any(|m| self.place(*m).is_none_or(|p| p.room != place.room || p.zone != place.zone)) {
            return false;
        }
        let strip = &zone.strip;
        let mut columns: Vec<(usize, WindowId)> = members.iter().filter_map(|m| Some((strip.find(*m)?.column, *m))).collect();
        columns.sort();
        columns.dedup_by_key(|(c, _)| *c);
        let count = strip.windows().filter_map(|x| strip.find(x)).map(|s| s.column).max().map_or(0, |c| c + 1);
        let (first, last) = (columns[0].0, columns[columns.len() - 1].0);
        // At the end it goes no further: nothing moves.
        if (by < 0 && first == 0) || (by > 0 && last + 1 >= count) || by == 0 {
            return true;
        }
        if by > 0 {
            columns.reverse();
        }
        let before: Vec<_> = strip.windows().filter_map(|x| Some((x, strip.find(x)?))).collect();
        let strip = &mut self.rooms.get_mut(&place.room).expect("found").zones[place.zone].strip;
        for _ in 0..by.unsigned_abs() {
            for (_, m) in &columns {
                strip.focus(*m);
                strip.move_column(by.signum());
            }
        }
        strip.focus(w);
        let changes = before
            .into_iter()
            .filter_map(|(x, spot)| {
                let now = strip.find(x)?;
                (now != spot).then_some(Change::Moved { window: x, from: Some(crate::Place { spot, ..place }), to: Some(crate::Place { spot: now, ..place }) })
            })
            .collect();
        self.log.record(changes);
        self.focus(w);
        true
    }

    /// The other columns of the focused window's tissue made wider or
    /// narrower by as much as its own was, in the same step: `changes`
    /// holds its own.
    pub(crate) fn resize_tissue(&mut self, w: WindowId, by: f64, changes: &mut Vec<Change>) {
        let members: Vec<WindowId> = self.tissue_of(w).map(<[WindowId]>::to_vec).unwrap_or_default();
        let column = self.place(w).and_then(|p| self.rooms.get(&p.room)?.zones[p.zone].strip.column_of(w).into_iter().next());
        let mut done = vec![column];
        for m in members.into_iter().filter(|m| *m != w) {
            let Some(p) = self.place(m) else { continue };
            let Some(r) = self.rooms.get_mut(&p.room) else { continue };
            let strip = &mut r.zones[p.zone].strip;
            let head = strip.column_of(m).into_iter().next();
            if done.contains(&head) {
                continue;
            }
            done.push(head);
            let Some(from) = strip.width_of(m) else { continue };
            strip.set_width(m, from + by);
            let now = strip.width_of(m).unwrap_or(from);
            if (now - from).abs() > f64::EPSILON {
                changes.push(Change::Resized { window: m, from, to: now });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{Axis, Size, Space};

    fn space(n: u64) -> Space {
        let mut s = Space::default();
        s.add_monitor("A", Size { w: 1000.0, h: 600.0 }, Axis::Vertical);
        for w in 1..=n {
            s.open(w);
        }
        s
    }

    fn order(s: &Space, n: u64) -> Vec<u64> {
        let mut v: Vec<(usize, u64)> = (1..=n).map(|w| (s.place(w).unwrap().spot.column, w)).collect();
        v.sort();
        v.into_iter().map(|(_, w)| w).collect()
    }

    #[test]
    fn bound_windows_come_together_and_move_as_one() {
        let mut s = space(4);
        s.select(1, true);
        s.select(3, true);
        assert!(s.bind());
        assert!(s.selection().is_empty());
        assert_eq!(order(&s, 4), vec![1, 3, 2, 4]);
        s.focus(3);
        s.move_column(1);
        assert_eq!(order(&s, 4), vec![2, 1, 3, 4]);
        s.move_column(1);
        assert_eq!(order(&s, 4), vec![2, 4, 1, 3]);
        // At the end: nowhere further.
        s.move_column(1);
        assert_eq!(order(&s, 4), vec![2, 4, 1, 3]);
        assert_eq!(s.focused(), Some(3));
        s.undo();
        assert_eq!(order(&s, 4), vec![2, 1, 3, 4]);
    }

    #[test]
    fn bound_windows_resize_and_travel_as_one() {
        let mut s = space(3);
        s.select(1, true);
        s.select(2, true);
        assert!(s.bind());
        s.focus(1);
        let w = |s: &Space, x| {
            let p = s.place(x).unwrap();
            s.room(p.room).unwrap().zones[p.zone].strip.width_of(x).unwrap()
        };
        let (a, b) = (w(&s, 1), w(&s, 2));
        s.resize_column(0.1);
        assert!((w(&s, 1) - a - 0.1).abs() < 1e-9 && (w(&s, 2) - b - 0.1).abs() < 1e-9);
        s.send_to_room(1);
        assert_eq!(s.room_of(1), s.room_of(2));
        assert_ne!(s.room_of(1), s.room_of(3));
    }

    #[test]
    fn a_tissue_of_one_is_none() {
        let mut s = space(3);
        s.select(1, true);
        s.select(2, true);
        assert!(s.bind());
        s.close(2);
        assert!(s.tissue_of(1).is_none());
        s.select(1, true);
        s.select(3, true);
        assert!(s.bind());
        assert_eq!(s.unbind(3), Some(vec![1, 3]));
        assert!(s.tissues().is_empty());
    }
}
