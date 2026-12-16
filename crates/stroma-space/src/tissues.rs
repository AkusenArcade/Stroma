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
        for w in &chosen {
            self.leave_tissue(*w);
        }
        // Beside the first, in the order selected.
        self.selection = chosen.clone();
        self.gather(lead);
        self.selection.clear();
        self.tissues.push(chosen);
        true
    }

    /// The tiled windows `list` names bound into one tissue in that order,
    /// beside `anchor`, one of them, which stays where it is. Tissues any
    /// of them is in already become part of it, as they lie. Not the
    /// selection's doing: it stays, and so does the focus. Whether
    /// anything changed.
    pub fn bind_beside(&mut self, anchor: WindowId, list: &[WindowId]) -> bool {
        let mut whole: Vec<WindowId> = list.iter().copied().filter(|w| self.place(*w).is_some()).collect();
        if whole.len() < 2 || !whole.contains(&anchor) || self.tissue_of(anchor).is_some_and(|t| whole.iter().all(|w| t.contains(w))) {
            return false;
        }
        // The others of their tissues, each after the one it lies after.
        let theirs: Vec<Vec<WindowId>> = self.tissues.iter().filter(|t| t.iter().any(|w| whole.contains(w))).map(|t| self.tissues_in_order(t.clone())).collect();
        for t in theirs {
            let mut at = t.iter().find_map(|w| whole.iter().position(|x| x == w)).unwrap_or(0);
            for w in t {
                match whole.iter().position(|x| *x == w) {
                    Some(i) => at = i + 1,
                    None => {
                        whole.insert(at, w);
                        at += 1;
                    }
                }
            }
        }
        let room = self.place(anchor).expect("tiled, as all of them").room;
        let lit = self.focused;
        let mut lying = self.tissue_lying(anchor);
        if lying.is_empty() {
            lying.push(anchor);
        }
        let mut changes = Vec::new();
        for (i, w) in whole.iter().enumerate() {
            if lying.contains(w) {
                continue;
            }
            let width = self.place(*w).and_then(|p| self.rooms.get(&p.room)?.zones[p.zone].strip.width_of(*w)).unwrap_or(self.settings.column);
            let Some(from) = self.take(*w) else { continue };
            // After the nearest there already that comes before it, else
            // before the nearest that comes after.
            let before = whole[..i].iter().rev().find(|x| lying.contains(x)).map(|x| (*x, 1));
            let (next_to, step) = before.or_else(|| whole[i + 1..].iter().find(|x| lying.contains(x)).map(|x| (*x, 0))).expect("the anchor is there");
            let at = self.place(next_to).expect("tiled, as all of them");
            let spot = crate::Spot { column: at.spot.column + step, row: 0, alone: true };
            if let Some(r) = self.rooms.get_mut(&room) {
                r.zones[at.zone].strip.put(*w, spot, width);
            }
            lying.push(*w);
            let now = self.place(*w);
            if now != Some(from) {
                changes.push(Change::Moved { window: *w, from: Some(from), to: now });
            }
        }
        for w in &whole {
            self.leave_tissue(*w);
        }
        self.tissues.push(whole);
        if !changes.is_empty() {
            self.log.record(changes);
        }
        // In a room no monitor shows (the overview's focus), none goes to it.
        match lit {
            Some(f) if self.in_sight(f) => self.focus(f),
            Some(f) => self.focus_in_place(f),
            None => {}
        }
        self.tidy();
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

    /// `w`'s tissue in its columns' order when it lies whole side by side
    /// in `w`'s zone, each alone in its column; else nothing.
    pub(crate) fn tissue_lying(&self, w: WindowId) -> Vec<WindowId> {
        let Some(members) = self.tissue_of(w) else { return Vec::new() };
        let Some(at) = self.place(w) else { return Vec::new() };
        let Some(strip) = self.rooms.get(&at.room).map(|r| &r.zones[at.zone].strip) else { return Vec::new() };
        let mut cols: Vec<(usize, WindowId)> = Vec::new();
        for m in members {
            match self.place(*m) {
                Some(p) if p.room == at.room && p.zone == at.zone && strip.column_of(*m).len() == 1 => cols.push((p.spot.column, *m)),
                _ => return Vec::new(),
            }
        }
        cols.sort();
        let side_by_side = cols.windows(2).all(|x| x[0].0 + 1 == x[1].0);
        if side_by_side { cols.into_iter().map(|(_, m)| m).collect() } else { Vec::new() }
    }

    /// How many columns `w`, at `place`, moves `by` one: a tissue lying
    /// just there, not its own, is stepped over whole.
    pub(crate) fn tissue_ahead(&self, w: WindowId, place: crate::Place, by: isize) -> isize {
        let Some(strip) = self.rooms.get(&place.room).map(|r| &r.zones[place.zone].strip) else { return 1 };
        let next = place.spot.column as isize + by.signum();
        let Some(x) = strip.windows().find(|x| strip.find(*x).is_some_and(|s| s.column as isize == next)) else { return 1 };
        let t = self.tissue_lying(x);
        if t.len() > 1 && !t.contains(&w) { t.len() as isize } else { 1 }
    }

    /// Where a window held `beside` another would stand, a tissue lying
    /// there taken as one window: before its first, or after its last,
    /// never inside it or in one of its columns.
    pub(crate) fn beside_tissue(&self, beside: crate::hold::Beside) -> crate::hold::Beside {
        use crate::hold::Beside;
        let (Beside::Before(w) | Beside::After(w) | Beside::Above(w) | Beside::Below(w)) = beside else { return beside };
        let t = self.tissue_lying(w);
        let (Some(first), Some(last)) = (t.first(), t.last()) else { return beside };
        match beside {
            Beside::Before(_) | Beside::Above(_) => Beside::Before(*first),
            _ => Beside::After(*last),
        }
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
    fn windows_bound_beside_one_lie_in_the_order_given() {
        // 4 opened last, focused; 2 stays, the others come to it.
        let mut s = space(5);
        s.focus(4);
        s.select(5, true);
        assert!(s.bind_beside(2, &[4, 2]));
        assert_eq!(order(&s, 5), vec![1, 4, 2, 3, 5]);
        assert_eq!((s.tissue_of(2), s.focused()), (Some(&[4, 2][..]), Some(4)));
        assert_eq!(s.selection(), &[5], "the selection is the person's");
        // A third joins the two, at its place between them; bound already,
        // nothing more to do.
        assert!(s.bind_beside(2, &[4, 1, 2]));
        assert_eq!(order(&s, 5), vec![4, 1, 2, 3, 5]);
        assert!(!s.bind_beside(2, &[4, 2]));
        assert_eq!(s.tissues().len(), 1);
        s.undo();
        assert_eq!(order(&s, 5), vec![1, 4, 2, 3, 5]);
    }

    /// Bound in a room no monitor shows, the focus there too (the
    /// overview's): the monitor stays on the room it shows.
    #[test]
    fn windows_bound_out_of_sight_bring_no_room() {
        // 3 stays, so the first room does.
        let mut s = space(3);
        s.focus(2);
        s.send_to_room(1);
        s.send_window_to(1, s.room_of(2).unwrap());
        let m = s.monitors()[0].id;
        s.go_to_room(m, 0);
        let shown = s.active_room(m);
        s.focus_in_place(2);
        assert!(!s.in_sight(2) && s.active_room(m) == shown);
        assert!(s.bind_beside(1, &[1, 2]));
        assert_eq!((s.focused(), s.active_room(m)), (Some(2), shown));
    }

    #[test]
    fn a_tissue_made_by_hand_keeps_its_windows_when_one_is_bound_to_it() {
        let mut s = space(4);
        s.select(1, true);
        s.select(3, true);
        assert!(s.bind());
        assert_eq!(order(&s, 4), vec![1, 3, 2, 4]);
        // 4 goes with 1, after it in its list: 3 stays next to 1.
        assert!(s.bind_beside(1, &[1, 4]));
        assert_eq!(s.tissues().len(), 1);
        assert_eq!(s.tissue_lying(1).len(), 3);
        assert!(!s.bind_beside(9, &[9, 4]), "no such window");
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
    fn a_tissue_dragged_into_another_room_keeps_its_order() {
        for (lifted, other) in [(3u64, true), (3, false), (1, true)] {
            let mut s = space(4);
            s.select(1, true);
            s.select(3, true);
            assert!(s.bind());
            s.focus(4);
            s.send_to_room(1);
            let there = s.room_of(4).unwrap();
            let room = if other { there } else { s.room_of(2).unwrap() };
            assert!(s.lift(lifted));
            // Over the end of 4 (another room), or of 2 (its own).
            let w = if other { 4 } else { 2 };
            let r = s.arrange().into_iter().find(|p| p.window == w).unwrap().rect;
            s.hold_over(room, crate::Point { x: r.x + r.w * 0.9, y: r.y + r.h / 2.0 });
            s.drop_lifted();
            // As the overview and a drag by hand do after a drop.
            s.gather(lifted);
            let (a, b) = (s.place(1).unwrap(), s.place(3).unwrap());
            assert_eq!(a.room, b.room);
            assert!(a.spot.column < b.spot.column, "lifted {lifted}, other {other}: 1 before 3, as they lay ({} {})", a.spot.column, b.spot.column);
        }
    }

    #[test]
    fn a_tissue_is_one_window_to_the_others() {
        // Bound 1, 3: order 1 3 2 4.
        let bound = || {
            let mut s = space(4);
            s.select(1, true);
            s.select(3, true);
            assert!(s.bind());
            assert_eq!(order(&s, 4), vec![1, 3, 2, 4]);
            s
        };
        // A window opened with the tissue's first focused: after its last.
        let mut s = bound();
        s.focus(1);
        s.open(5);
        assert_eq!(order(&s, 5), vec![1, 3, 5, 2, 4]);
        assert_eq!(s.tissue_runs(), vec![vec![1, 3]]);
        // Moved by keys from beside it: over it whole.
        let mut s = bound();
        s.focus(2);
        s.move_column(-1);
        assert_eq!(order(&s, 4), vec![2, 1, 3, 4]);
        s.move_column(1);
        assert_eq!(order(&s, 4), vec![1, 3, 2, 4]);
        // Held over the middle of the tissue's first: before it, or after
        // its last; never inside it.
        let mut s = bound();
        assert!(s.lift(4));
        let r1 = s.arrange().into_iter().find(|p| p.window == 1).unwrap().rect;
        s.hold_over(s.room_of(1).unwrap(), crate::Point { x: r1.x + r1.w * 0.9, y: r1.y + r1.h / 2.0 });
        s.drop_lifted();
        assert_eq!(order(&s, 4), vec![1, 3, 4, 2]);
        assert_eq!(s.tissue_runs(), vec![vec![1, 3]]);
        let mut s = bound();
        assert!(s.lift(4));
        let r3 = s.arrange().into_iter().find(|p| p.window == 3).unwrap().rect;
        s.hold_over(s.room_of(3).unwrap(), crate::Point { x: r3.x + r3.w * 0.5, y: r3.y + r3.h * 0.1 });
        s.drop_lifted();
        assert_eq!(order(&s, 4), vec![4, 1, 3, 2]);
        assert_eq!(s.tissue_runs(), vec![vec![1, 3]]);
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
