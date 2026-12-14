//! Tissues of windows (plan, phase 9): the selected windows bound into
//! one, side by side in their room, moved, sent and resized as one until
//! they are unbound. A window closed leaves its tissue; a tissue of one is
//! none.

use crate::log::Change;
use crate::scrolling::Strip;
use crate::{Axis, Layout, Rect, Space, WindowId};

impl Space {
    /// The selected tiled windows bound into a tissue, beside the first
    /// selected: whether one was made. Windows already in a tissue leave
    /// it for this one. The selection is spent.
    pub fn bind(&mut self) -> bool {
        let chosen: Vec<WindowId> = self.chosen().into_iter().filter(|w| self.place(*w).is_some()).collect();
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

    /// Each run of a tissue's windows side by side in `strip`, each alone
    /// in its column and not fullscreen, in their columns' order: what a
    /// tray holds.
    fn runs_in(&self, strip: &Strip) -> Vec<Vec<WindowId>> {
        let mut out = Vec::new();
        for t in &self.tissues {
            let mut at: Vec<(usize, WindowId)> = t.iter().filter(|w| strip.column_of(**w).len() == 1 && !strip.is_full(**w)).filter_map(|w| Some((strip.find(*w)?.column, *w))).collect();
            at.sort();
            let mut run: Vec<WindowId> = Vec::new();
            let mut last: Option<usize> = None;
            for (c, w) in at {
                if last.is_some_and(|l| l + 1 != c) {
                    if run.len() > 1 {
                        out.push(std::mem::take(&mut run));
                    }
                    run.clear();
                }
                run.push(w);
                last = Some(c);
            }
            if run.len() > 1 {
                out.push(run);
            }
        }
        out
    }

    /// Every tray: the runs of tissues side by side in each scrolling zone.
    pub fn tissue_runs(&self) -> Vec<Vec<WindowId>> {
        self.rooms.values().flat_map(|r| r.zones.iter()).filter(|z| z.layout == Layout::Scrolling).flat_map(|z| self.runs_in(&z.strip)).collect()
    }

    /// A strip's windows as laid out, those in a tray drawn in from their
    /// places to make room for it (Akusen 2026-12-14: the tray holds them
    /// whole, as a Bioma tissue holds its cells): the margin from its edge,
    /// twice that between them. The tray is where their places were.
    pub(crate) fn in_tissues(&self, strip: &Strip, axis: Axis, mut placed: Vec<(WindowId, Rect)>) -> Vec<(WindowId, Rect)> {
        if self.tissues.is_empty() {
            return placed;
        }
        let p = self.settings.tissue_margin;
        let inner = self.settings.gap / 2.0 - p;
        for run in self.runs_in(strip) {
            let last = run.len() - 1;
            for (i, w) in run.iter().enumerate() {
                let Some((_, r)) = placed.iter_mut().find(|(x, _)| x == w) else { continue };
                let lead = if i == 0 { p } else { -inner };
                let trail = if i == last { p } else { -inner };
                *r = match axis {
                    Axis::Horizontal => Rect::new(r.x + lead, r.y + p, r.w - lead - trail, r.h - 2.0 * p),
                    Axis::Vertical => Rect::new(r.x + p, r.y + lead, r.w - 2.0 * p, r.h - lead - trail),
                };
            }
        }
        placed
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

    /// `list` with each tissue's windows in the order they lie side by
    /// side, in the places they held in `list`: sent one after the other,
    /// a tissue lands as it lay.
    pub(crate) fn tissues_in_order(&self, mut list: Vec<WindowId>) -> Vec<WindowId> {
        for t in &self.tissues {
            let slots: Vec<usize> = list.iter().enumerate().filter(|(_, w)| t.contains(w)).map(|(i, _)| i).collect();
            if slots.len() < 2 {
                continue;
            }
            let mut members: Vec<WindowId> = slots.iter().map(|i| list[*i]).collect();
            members.sort_by_key(|w| self.place(*w).map_or((usize::MAX, 0, 0), |p| (p.zone, p.spot.column, p.spot.row)));
            for (i, w) in slots.into_iter().zip(members) {
                list[i] = w;
            }
        }
        list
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
    fn a_tissue_lifted_by_hand_is_carried_whole_and_undone_in_one_step() {
        let mut s = space(4);
        s.select(1, true);
        s.select(3, true);
        assert!(s.bind());
        assert_eq!(order(&s, 4), vec![1, 3, 2, 4]);
        assert!(s.lift(1));
        assert_eq!(s.lifted_all(), vec![1, 3]);
        assert!(s.is_lifted(3) && s.place(3).is_none(), "3 carried, out of the strip");
        // Held after 4, let go: both there, in their order.
        let r4 = s.arrange().into_iter().find(|p| p.window == 4).unwrap().rect;
        s.hold_over(s.room_of(4).unwrap(), crate::Point { x: r4.x + r4.w * 0.9, y: r4.y + r4.h / 2.0 });
        s.drop_lifted();
        s.gather(1);
        assert_eq!(order(&s, 4), vec![2, 4, 1, 3]);
        assert!(!s.is_lifted(3));
        s.undo();
        assert_eq!(order(&s, 4), vec![1, 3, 2, 4]);
        // Put back: where it was.
        assert!(s.lift(3));
        s.cancel_lifted();
        assert_eq!(order(&s, 4), vec![1, 3, 2, 4]);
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
    fn a_tissue_sent_to_another_room_lands_in_its_order_and_widths() {
        let mut s = space(4);
        s.select(1, true);
        s.select(3, true);
        assert!(s.bind());
        assert_eq!(order(&s, 4), vec![1, 3, 2, 4]);
        let width = |s: &Space, x| {
            let p = s.place(x).unwrap();
            s.room(p.room).unwrap().zones[p.zone].strip.width_of(x).unwrap()
        };
        s.focus(1);
        s.resize_column(0.1);
        let wide = width(&s, 3);
        // Sent from its second window: still 1 then 3, the focus on 3.
        s.focus(3);
        s.send_to_room(1);
        let (a, b) = (s.place(1).unwrap(), s.place(3).unwrap());
        assert_eq!(a.room, b.room);
        assert_ne!(Some(a.room), s.room_of(2));
        assert!(a.spot.column < b.spot.column, "1 before 3, as they lay");
        assert_eq!(s.focused(), Some(3));
        assert!((width(&s, 3) - wide).abs() < 1e-9 && (width(&s, 1) - wide).abs() < 1e-9, "widths kept");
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
