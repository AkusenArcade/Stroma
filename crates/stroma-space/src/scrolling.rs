//! The scrolling layout: columns side by side along the zone's axis, windows
//! stacked inside each column, the strip scrolled so the focused column is
//! seen whole.

use crate::{Axis, Rect, WindowId, slide::Stop};

/// How a strip lays out a column alone in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Single {
    /// At its width, where it was scrolled.
    AsIs,
    /// At its width, in the middle (`centre-single`).
    Centre,
    /// The whole zone: one of a divided room, whose window follows the
    /// line between it and the next as that is dragged (Akusen,
    /// 2026-12-11: centred at its width, it left a gap growing there).
    Fill,
}

/// Where a window sits in a strip; enough to put it back there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spot {
    pub column: usize,
    pub row: usize,
    /// It was alone in its column: it goes back as a column of its own.
    pub alone: bool,
}

#[derive(Clone, Debug)]
struct Column {
    windows: Vec<WindowId>,
    /// Its length along the axis, as a share of the zone's.
    width: f64,
    focused: usize,
    /// Maximized: the width it had before, which it goes back to.
    restore: Option<f64>,
}

/// The narrowest a column is made: a tenth of its zone.
pub const MIN_WIDTH: f64 = 0.1;

#[derive(Clone, Debug, Default)]
pub struct Strip {
    columns: Vec<Column>,
    focused: usize,
    /// How far along the axis the strip is scrolled, in logical units.
    scroll: f64,
    /// A window's weight among its column's, across the axis: 1 unless a
    /// hand resized it (its share is its weight over the column's sum).
    heights: std::collections::HashMap<WindowId, f64>,
    /// Fullscreen windows. Their column is as long as the zone, without
    /// gaps, as niri has it: shown whole when focused, scrolled away like
    /// any other when the focus goes to a column beside it.
    full: std::collections::HashSet<WindowId>,
    /// In dwindle, the share of what it cuts a window takes, where a hand
    /// moved the line (half otherwise).
    splits: std::collections::HashMap<WindowId, f64>,
}

impl Strip {
    pub fn is_empty(&self) -> bool {
        self.columns.is_empty()
    }

    pub fn windows(&self) -> impl Iterator<Item = WindowId> + '_ {
        self.columns.iter().flat_map(|c| c.windows.iter().copied())
    }

    pub fn contains(&self, w: WindowId) -> bool {
        self.find(w).is_some()
    }

    pub fn find(&self, w: WindowId) -> Option<Spot> {
        self.columns.iter().enumerate().find_map(|(c, col)| {
            let row = col.windows.iter().position(|x| *x == w)?;
            Some(Spot { column: c, row, alone: col.windows.len() == 1 })
        })
    }

    /// The focused window and `other` swap places.
    pub fn swap(&mut self, other: WindowId) -> bool {
        let (Some(w), Some(b)) = (self.focused(), self.find(other)) else { return false };
        let Some(a) = self.find(w) else { return false };
        self.columns[a.column].windows[a.row] = other;
        self.columns[b.column].windows[b.row] = w;
        self.focused = b.column;
        self.columns[b.column].focused = b.row;
        true
    }

    pub fn focused(&self) -> Option<WindowId> {
        let c = self.columns.get(self.focused)?;
        c.windows.get(c.focused).copied()
    }

    pub fn focus(&mut self, w: WindowId) -> bool {
        let Some(s) = self.find(w) else { return false };
        self.focused = s.column;
        self.columns[s.column].focused = s.row;
        true
    }

    /// A new column right after the focused one, holding `w`, focused.
    pub fn open(&mut self, w: WindowId, width: f64) -> Spot {
        let column = if self.columns.is_empty() { 0 } else { self.focused + 1 };
        let spot = Spot { column, row: 0, alone: true };
        self.put(w, spot, width);
        spot
    }

    /// `w` put at `spot`, as it was; places that no longer exist are taken
    /// as the nearest that do.
    pub fn put(&mut self, w: WindowId, spot: Spot, width: f64) {
        // Never wider than the zone, whatever asked.
        let width = width.clamp(MIN_WIDTH, 1.0);
        if spot.alone || self.columns.is_empty() {
            let at = spot.column.min(self.columns.len());
            self.columns.insert(at, Column { windows: vec![w], width, focused: 0, restore: None });
            self.focused = at;
        } else {
            let at = spot.column.min(self.columns.len() - 1);
            let col = &mut self.columns[at];
            let row = spot.row.min(col.windows.len());
            col.windows.insert(row, w);
            col.focused = row;
            self.focused = at;
        }
    }

    /// `new` where `old` is, with its weight in the column.
    pub fn replace(&mut self, old: WindowId, new: WindowId) -> bool {
        let Some(s) = self.find(old) else { return false };
        self.columns[s.column].windows[s.row] = new;
        if let Some(h) = self.heights.remove(&old) {
            self.heights.insert(new, h);
        }
        if self.full.remove(&old) {
            self.full.insert(new);
        }
        if let Some(k) = self.splits.remove(&old) {
            self.splits.insert(new, k);
        }
        true
    }

    /// `w` fullscreen or not; false when it is not in this strip.
    pub fn set_full(&mut self, w: WindowId, on: bool) -> bool {
        if !self.contains(w) {
            return false;
        }
        if on {
            self.full.insert(w);
        } else {
            self.full.remove(&w);
        }
        true
    }

    pub fn is_full(&self, w: WindowId) -> bool {
        self.full.contains(&w)
    }

    /// The share of what it cuts `w` takes in dwindle: half unless moved.
    pub fn split_of(&self, w: WindowId) -> f64 {
        self.splits.get(&w).copied().unwrap_or(0.5)
    }

    /// The share a hand gave `w` in dwindle, if any.
    pub fn hand_split(&self, w: WindowId) -> Option<f64> {
        self.splits.get(&w).copied()
    }

    pub fn set_split(&mut self, w: WindowId, share: f64) {
        if self.contains(w) {
            self.splits.insert(w, share);
        }
    }

    /// `w` is in the focused column: a fullscreen window there is the one
    /// the zone shows.
    pub fn in_focused_column(&self, w: WindowId) -> bool {
        self.find(w).is_some_and(|s| s.column == self.focused)
    }

    fn column_full(&self, column: usize) -> bool {
        self.columns.get(column).is_some_and(|c| c.windows.iter().any(|w| self.full.contains(w)))
    }

    /// A column's share of the zone: its width, or for a fullscreen one
    /// whatever makes it the zone's whole length, its gaps given back.
    fn share(&self, column: usize, length: f64, gap: f64) -> f64 {
        if self.column_full(column) { length / (length - gap).max(1.0) } else { self.columns[column].width }
    }

    /// `w` taken out; its column goes with it when it was alone there.
    pub fn take(&mut self, w: WindowId) -> Option<Spot> {
        let spot = self.find(w)?;
        self.heights.remove(&w);
        self.full.remove(&w);
        self.splits.remove(&w);
        let col = &mut self.columns[spot.column];
        col.windows.remove(spot.row);
        if col.windows.is_empty() {
            self.columns.remove(spot.column);
            if self.focused > spot.column || self.focused >= self.columns.len() {
                self.focused = self.focused.saturating_sub(1);
            }
        } else {
            col.focused = col.focused.min(col.windows.len() - 1);
        }
        Some(spot)
    }

    /// The window `by` columns away from the focused one, focused.
    pub fn focus_column(&mut self, by: isize) -> Option<WindowId> {
        if self.columns.is_empty() {
            return None;
        }
        let to = (self.focused as isize + by).clamp(0, self.columns.len() as isize - 1) as usize;
        self.focused = to;
        self.focused()
    }

    /// The focused column moved `by` places; where it was, and where it is.
    pub fn move_column(&mut self, by: isize) -> Option<(usize, usize)> {
        if self.columns.is_empty() {
            return None;
        }
        let from = self.focused;
        let to = (from as isize + by).clamp(0, self.columns.len() as isize - 1) as usize;
        let c = self.columns.remove(from);
        self.columns.insert(to, c);
        self.focused = to;
        Some((from, to))
    }

    /// The window `by` rows away in the focused column, focused.
    pub fn focus_row(&mut self, by: isize) -> Option<WindowId> {
        let c = self.columns.get_mut(self.focused)?;
        c.focused = (c.focused as isize + by).clamp(0, c.windows.len() as isize - 1) as usize;
        self.focused()
    }

    /// The focused window moved `by` rows inside its column.
    pub fn move_row(&mut self, by: isize) -> bool {
        let Some(c) = self.columns.get_mut(self.focused) else { return false };
        let from = c.focused;
        let to = (from as isize + by).clamp(0, c.windows.len() as isize - 1) as usize;
        if to == from {
            return false;
        }
        let w = c.windows.remove(from);
        c.windows.insert(to, w);
        c.focused = to;
        true
    }

    /// The focused window into the column beside it on the `side` (−1
    /// before, 1 after), at that column's end; its own column goes when it
    /// was alone there.
    pub fn join_column(&mut self, side: isize) -> bool {
        let Some(w) = self.focused() else { return false };
        let to = self.focused as isize + side.signum();
        if side == 0 || to < 0 || to >= self.columns.len() as isize {
            return false;
        }
        let mut to = to as usize;
        let from = self.focused;
        let col = &mut self.columns[from];
        col.windows.remove(col.focused);
        if col.windows.is_empty() {
            self.columns.remove(from);
            if to > from {
                to -= 1;
            }
        } else {
            col.focused = col.focused.min(col.windows.len() - 1);
        }
        let into = &mut self.columns[to];
        into.windows.push(w);
        into.focused = into.windows.len() - 1;
        self.focused = to;
        true
    }

    /// The focused window out of its column, into a new column of its own
    /// on the `side` (−1 before, 1 after). Alone in its column, it stays.
    pub fn leave_column(&mut self, side: isize, width: f64) -> bool {
        let Some(w) = self.focused() else { return false };
        let from = self.focused;
        let col = &mut self.columns[from];
        if side == 0 || col.windows.len() < 2 {
            return false;
        }
        col.windows.remove(col.focused);
        col.focused = col.focused.min(col.windows.len() - 1);
        let at = if side > 0 { from + 1 } else { from };
        self.columns.insert(at, Column { windows: vec![w], width, focused: 0, restore: None });
        self.focused = at;
        true
    }

    /// The focused column's width, as a share of the zone.
    pub fn width(&self) -> Option<f64> {
        self.columns.get(self.focused).map(|c| c.width)
    }

    /// The width of the column holding `w`.
    pub fn width_of(&self, w: WindowId) -> Option<f64> {
        self.find(w).map(|s| self.columns[s.column].width)
    }

    /// The windows of the column holding `w`, in order.
    pub fn column_of(&self, w: WindowId) -> Vec<WindowId> {
        self.find(w).map(|s| self.columns[s.column].windows.clone()).unwrap_or_default()
    }

    /// The weight a hand gave `w` across the axis in its column, if any.
    pub fn height_of(&self, w: WindowId) -> Option<f64> {
        self.heights.get(&w).copied()
    }

    /// Windows' weights across the axis, in their column (any unit: each
    /// takes its weight over the column's sum).
    pub fn set_heights(&mut self, weights: &[(WindowId, f64)]) {
        for (w, h) in weights {
            self.heights.insert(*w, h.max(1.0));
        }
    }

    /// The column holding `w` made `width` wide (a share of the zone,
    /// kept between a tenth and the whole). Whatever it was before a
    /// maximize is forgotten.
    pub fn set_width(&mut self, w: WindowId, width: f64) {
        if let Some(s) = self.find(w) {
            let c = &mut self.columns[s.column];
            c.width = width.clamp(MIN_WIDTH, 1.0);
            c.restore = None;
        }
    }

    /// The focused column as wide as the zone, or back to the width it had.
    /// Its width before and after.
    pub fn toggle_maximized(&mut self) -> Option<(f64, f64)> {
        let c = self.columns.get_mut(self.focused)?;
        let before = c.width;
        match c.restore.take() {
            Some(w) => c.width = w,
            None => {
                c.restore = Some(c.width);
                c.width = 1.0;
            }
        }
        Some((before, c.width))
    }

    /// Its zone gone from one length to another: scrolled as far in
    /// proportion. Its columns are shares of the zone, the scroll is
    /// length: kept, it left the first column past the zone's start and a
    /// gap before its end as a line was dragged (Akusen, 2026-12-12).
    pub fn rescale(&mut self, from: f64, to: f64, gap: f64) {
        let (was, is) = (from - gap, to - gap);
        if was > 0.0 && is > 0.0 {
            self.scroll *= is / was;
        }
    }

    /// A column gone: the strip scrolled back as far as its end allows,
    /// so no room is left empty after its last column while one before is
    /// out of sight (two sent from beside's room left the third half
    /// hidden by the scroll four had had).
    pub fn pull_back(&mut self, length: f64, gap: f64) {
        let end = self.start_of(self.columns.len(), length, gap);
        self.scroll = self.scroll.min((end - length).max(0.0));
    }

    /// Scrolled the least that shows the focused column whole.
    pub fn keep_in_view(&mut self, length: f64, gap: f64) {
        self.scroll = if self.columns.get(self.focused).is_some() { self.shown_from(self.focused, self.scroll, length, gap) } else { 0.0 };
    }

    /// How far the strip is scrolled, from `scroll`, to show a column
    /// whole, the least that does.
    fn shown_from(&self, column: usize, scroll: f64, length: f64, gap: f64) -> f64 {
        let start = self.start_of(column, length, gap);
        // Fullscreen: edge to edge, exactly.
        if self.column_full(column) {
            return start - gap;
        }
        let len = self.columns[column].width * (length - gap) - gap;
        if start < scroll + gap {
            start - gap
        } else if start + len > scroll + length - gap {
            start + len - length + gap
        } else {
            scroll
        }
    }

    /// Where the strip comes to rest as it is moved a step at a time, from
    /// its start to its end, and which of them it is at: each step brings
    /// the next column into view and the focus to it, and with none left
    /// to bring, the focus to the column beside (crate::slide).
    pub fn stops(&self, length: f64, gap: f64) -> (Vec<Stop>, usize) {
        let next = |from: Stop, by: isize| -> Option<Stop> {
            let hidden = |c: usize| (self.shown_from(c, from.scroll, length, gap) - from.scroll) * by as f64 > 0.5;
            let n = self.columns.len();
            let column = if by > 0 { (0..n).find(|c| hidden(*c)) } else { (0..n).rev().find(|c| hidden(*c)) };
            if let Some(column) = column {
                return Some(Stop { scroll: self.shown_from(column, from.scroll, length, gap), column });
            }
            let column = from.column.checked_add_signed(by).filter(|c| *c < n)?;
            Some(Stop { scroll: self.shown_from(column, from.scroll, length, gap), column })
        };
        let here = Stop { scroll: self.scroll, column: self.focused };
        // A step a column at most, and a focus a column beside: never more.
        let most = 2 * self.columns.len();
        let walk = |by| std::iter::successors(next(here, by), move |s| next(*s, by)).take(most).collect::<Vec<_>>();
        let mut stops = walk(-1);
        stops.reverse();
        let at = stops.len();
        stops.push(here);
        stops.extend(walk(1));
        (stops, at)
    }

    /// How far along its axis it is scrolled.
    pub fn scrolled(&self) -> f64 {
        self.scroll
    }

    pub fn set_scroll(&mut self, scroll: f64) {
        self.scroll = scroll;
    }

    /// A column focused: its window that is.
    pub fn focus_at(&mut self, column: usize) -> Option<WindowId> {
        let c = self.columns.get(column)?;
        self.focused = column;
        c.windows.get(c.focused).copied()
    }

    /// Scrolled so the focused column sits in the middle (it may then show
    /// the strip's ends past its edges, as niri's centring does).
    pub fn center(&mut self, length: f64, gap: f64) {
        let Some(c) = self.columns.get(self.focused) else { return };
        let start = self.start_of(self.focused, length, gap);
        if self.column_full(self.focused) {
            self.scroll = start - gap;
            return;
        }
        let len = c.width * (length - gap) - gap;
        self.scroll = start + len / 2.0 - length / 2.0;
    }

    /// A column's widths share what is left of the zone after the leading
    /// gap; each ends in its own gap, so columns adding up to 1 fill it.
    fn start_of(&self, column: usize, length: f64, gap: f64) -> f64 {
        gap + (0..column).map(|i| self.share(i, length, gap) * (length - gap)).sum::<f64>()
    }

    /// The window `by` places from `w` in the strip's order, whatever
    /// columns they are in.
    pub fn in_turn(&self, w: WindowId, by: isize) -> Option<WindowId> {
        let all: Vec<WindowId> = self.windows().collect();
        let at = all.iter().position(|x| *x == w)?;
        all.get(at.checked_add_signed(by)?).copied()
    }

    /// Monocle: the focused window alone in `area`, the others one after
    /// another either side of it, out of sight.
    pub fn arrange_one(&self, area: Rect, axis: Axis, gap: f64) -> Vec<(WindowId, Rect)> {
        let (length, across) = axis.along(area);
        let all: Vec<WindowId> = self.windows().collect();
        let here = self.focused().and_then(|w| all.iter().position(|x| *x == w)).unwrap_or(0) as f64;
        all.into_iter()
            .enumerate()
            .map(|(i, w)| {
                let from = (i as f64 - here) * length;
                // Fullscreen: no gaps, as a fullscreen column.
                let g = if self.full.contains(&w) { 0.0 } else { gap };
                (w, axis.rect(area, from + g, (length - 2.0 * g).max(1.0), g, (across - 2.0 * g).max(1.0)))
            })
            .collect()
    }

    /// Every window's rectangle inside `area`, the strip scrolled.
    pub fn arrange(&self, area: Rect, axis: Axis, gap: f64) -> Vec<(WindowId, Rect)> {
        self.arrange_single(area, axis, gap, Single::AsIs)
    }

    /// As `arrange`, a lone column laid out as `single` says.
    pub fn arrange_single(&self, area: Rect, axis: Axis, gap: f64, single: Single) -> Vec<(WindowId, Rect)> {
        let (length, across) = axis.along(area);
        let mut out = Vec::new();
        let alone = if self.columns.len() == 1 { single } else { Single::AsIs };
        for (i, col) in self.columns.iter().enumerate() {
            let full = self.column_full(i);
            // A fullscreen column starts where its leading gap would and
            // takes the zone's whole length.
            let len = match alone {
                _ if full => length,
                Single::Fill => length - 2.0 * gap,
                _ => col.width * (length - gap) - gap,
            };
            let at = match alone {
                Single::Centre if !full => (length - len) / 2.0,
                Single::Fill if !full => gap,
                _ => self.start_of(i, length, gap) - self.scroll - if full { gap } else { 0.0 },
            };
            let n = col.windows.len() as f64;
            let room = across - gap * (n + 1.0);
            let weight = |w: &WindowId| self.heights.get(w).copied().unwrap_or(0.0);
            // Unweighted windows share alike; weighted ones as weighed
            // (a column with any weight is weighed whole, the others at
            // its average).
            let weighed: Vec<f64> = {
                let given: Vec<f64> = col.windows.iter().map(weight).collect();
                let set: Vec<f64> = given.iter().copied().filter(|h| *h > 0.0).collect();
                let mean = if set.is_empty() { 1.0 } else { set.iter().sum::<f64>() / set.len() as f64 };
                given.into_iter().map(|h| if h > 0.0 { h } else { mean }).collect()
            };
            let sum: f64 = weighed.iter().sum::<f64>().max(f64::EPSILON);
            let mut across_at = gap;
            for (w, h) in col.windows.iter().zip(&weighed) {
                let each = room * h / sum;
                if self.full.contains(w) {
                    out.push((*w, axis.rect(area, at, len, 0.0, across)));
                } else {
                    out.push((*w, axis.rect(area, at, len, across_at, each)));
                }
                across_at += each + gap;
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip(n: u64) -> Strip {
        let mut s = Strip::default();
        for w in 1..=n {
            s.open(w, 0.5);
        }
        s
    }

    #[test]
    fn a_window_opens_right_of_the_focused_one() {
        let mut s = strip(2);
        s.focus(1);
        s.open(3, 0.5);
        assert_eq!(s.windows().collect::<Vec<_>>(), [1, 3, 2]);
        assert_eq!(s.focused(), Some(3));
    }

    #[test]
    fn taken_and_put_back_it_is_where_it_was() {
        let mut s = strip(3);
        let spot = s.take(2).unwrap();
        assert_eq!(s.windows().collect::<Vec<_>>(), [1, 3]);
        s.put(2, spot, 0.5);
        assert_eq!(s.windows().collect::<Vec<_>>(), [1, 2, 3]);
    }

    #[test]
    fn a_lone_column_stands_in_the_middle_when_asked() {
        let s = strip(1);
        let area = Rect::new(0.0, 0.0, 1000.0, 600.0);
        assert_eq!(s.arrange(area, Axis::Horizontal, 10.0)[0].1.x, 10.0, "at the start, unasked");
        let r = s.arrange_single(area, Axis::Horizontal, 10.0, Single::Centre)[0].1;
        assert_eq!(r.x, (1000.0 - r.w) / 2.0);
        let r = s.arrange_single(area, Axis::Horizontal, 10.0, Single::Fill)[0].1;
        assert_eq!((r.x, r.w), (10.0, 980.0), "the whole zone");
        let two = strip(2);
        assert_eq!(two.arrange_single(area, Axis::Horizontal, 10.0, Single::Centre)[0].1.x, 10.0, "two columns as they are");
        assert_eq!(two.arrange_single(area, Axis::Horizontal, 10.0, Single::Fill)[0].1.x, 10.0);
    }

    #[test]
    fn the_focused_column_is_scrolled_into_view() {
        let mut s = strip(4);
        s.keep_in_view(1000.0, 10.0);
        let all = s.arrange(Rect::new(0.0, 0.0, 1000.0, 600.0), Axis::Horizontal, 10.0);
        let last = all.iter().find(|(w, _)| *w == 4).unwrap().1;
        assert!(last.x >= 0.0 && last.x + last.w <= 1000.0, "{last:?}");
        s.focus_column(-3);
        s.keep_in_view(1000.0, 10.0);
        let all = s.arrange(Rect::new(0.0, 0.0, 1000.0, 600.0), Axis::Horizontal, 10.0);
        assert_eq!(all[0].1.x, 10.0);
    }

    #[test]
    fn two_halves_fill_the_zone_without_scrolling() {
        let mut s = strip(2);
        s.keep_in_view(1920.0, 12.0);
        let all = s.arrange(Rect::new(0.0, 0.0, 1920.0, 1080.0), Axis::Horizontal, 12.0);
        assert_eq!(all[0].1.x, 12.0);
        assert_eq!(all[1].1.x + all[1].1.w, 1920.0 - 12.0);
        assert_eq!(all[1].1.x - (all[0].1.x + all[0].1.w), 12.0);
    }

    #[test]
    fn a_vertical_strip_runs_downwards() {
        let s = strip(2);
        let all = s.arrange(Rect::new(0.0, 0.0, 600.0, 1000.0), Axis::Vertical, 10.0);
        assert!(all[1].1.y > all[0].1.y && all[1].1.x == all[0].1.x);
    }
}
