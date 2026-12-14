//! The dwindle layout: the zone halved for its first window, the other half
//! halved again for the next, and so on, each cut across the longer side
//! (Hyprland's and bspwm's spiral). The windows are the strip's, in its
//! order, so a room changes layout without losing its windows' order, its
//! focus or its undo; moving and focusing go by direction on the screen.

use crate::{Rect, WindowId};

/// How a zone lays out its windows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Layout {
    #[default]
    Scrolling,
    Dwindle,
    /// One window at a time, the zone's whole size, the others beside it
    /// out of sight.
    Monocle,
    /// Live thumbnails, the one under the pointer grown (crate::reference).
    Reference,
}

impl Layout {
    pub const ALL: [Layout; 4] = [Layout::Scrolling, Layout::Dwindle, Layout::Monocle, Layout::Reference];
    /// What a room's layout key steps through: a whole room of thumbnails
    /// is no way to work, so Reference is a zone's, given by a preset.
    const CYCLE: [Layout; 3] = [Layout::Scrolling, Layout::Dwindle, Layout::Monocle];

    pub fn name(self) -> &'static str {
        match self {
            Layout::Scrolling => "scrolling",
            Layout::Dwindle => "dwindle",
            Layout::Monocle => "monocle",
            Layout::Reference => "reference",
        }
    }

    pub fn from_name(name: &str) -> Option<Layout> {
        Layout::ALL.into_iter().find(|l| l.name() == name)
    }

    /// The layout `by` places along the list, round.
    pub fn step(self, by: isize) -> Layout {
        let n = Layout::CYCLE.len() as isize;
        let at = Layout::CYCLE.iter().position(|l| *l == self).unwrap_or(0) as isize;
        Layout::CYCLE[(at + by).rem_euclid(n) as usize]
    }
}

/// The narrowest share a cut gives either side.
pub const LEAST_SHARE: f64 = 0.1;

/// A cut a window makes in what is left for it and those after it: across
/// `region` (a line up and down when `vertical`, the window on its left;
/// across, the window above), `share` of it the window's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cut {
    pub window: WindowId,
    pub vertical: bool,
    pub region: Rect,
    /// Where the line runs, in the middle of the gap it leaves.
    pub at: f64,
}

/// `windows` laid out in `area`, `gap` between them and round the edge,
/// each cut in halves.
pub fn arrange(windows: &[WindowId], area: Rect, gap: f64) -> Vec<(WindowId, Rect)> {
    arrange_shared(windows, area, gap, &|_| 0.5)
}

/// As `arrange`, each window taking `share` of what it cuts (a hand moved
/// the line; half otherwise).
pub fn arrange_shared(windows: &[WindowId], area: Rect, gap: f64, share: &dyn Fn(WindowId) -> f64) -> Vec<(WindowId, Rect)> {
    lay(windows, area, gap, share).0
}

/// Every cut, in order: the first window's, then the next's.
pub fn cuts(windows: &[WindowId], area: Rect, gap: f64, share: &dyn Fn(WindowId) -> f64) -> Vec<Cut> {
    lay(windows, area, gap, share).1
}

fn lay(windows: &[WindowId], area: Rect, gap: f64, share: &dyn Fn(WindowId) -> f64) -> (Vec<(WindowId, Rect)>, Vec<Cut>) {
    let mut out = Vec::with_capacity(windows.len());
    let mut cuts = Vec::new();
    let mut r = Rect::new(area.x + gap, area.y + gap, (area.w - 2.0 * gap).max(1.0), (area.h - 2.0 * gap).max(1.0));
    for (i, w) in windows.iter().enumerate() {
        if i == windows.len() - 1 {
            out.push((*w, r));
            break;
        }
        let k = share(*w).clamp(LEAST_SHARE, 1.0 - LEAST_SHARE);
        // Across the longer side: side by side on a wide part, one over
        // the other on a tall one.
        if r.w >= r.h {
            let part = ((r.w - gap) * k).max(1.0);
            out.push((*w, Rect::new(r.x, r.y, part, r.h)));
            cuts.push(Cut { window: *w, vertical: true, region: r, at: r.x + part + gap / 2.0 });
            r = Rect::new(r.x + part + gap, r.y, (r.w - part - gap).max(1.0), r.h);
        } else {
            let part = ((r.h - gap) * k).max(1.0);
            out.push((*w, Rect::new(r.x, r.y, r.w, part)));
            cuts.push(Cut { window: *w, vertical: false, region: r, at: r.y + part + gap / 2.0 });
            r = Rect::new(r.x, r.y + part + gap, r.w, (r.h - part - gap).max(1.0));
        }
    }
    (out, cuts)
}

/// The share a cut gives its window with its line moved to `at`.
pub fn share_at(cut: &Cut, at: f64, gap: f64) -> f64 {
    let (start, len) = if cut.vertical { (cut.region.x, cut.region.w) } else { (cut.region.y, cut.region.h) };
    ((at - start - gap / 2.0) / (len - gap).max(1.0)).clamp(LEAST_SHARE, 1.0 - LEAST_SHARE)
}

/// Of `placed`, the window nearest `from` in the direction (`dx`, `dy`),
/// one of (±1, 0) or (0, ±1): among those wholly past its edge that way,
/// those overlapping it across first, then the nearest, then the one
/// overlapping most.
pub fn neighbour(placed: &[(WindowId, Rect)], from: WindowId, dx: i32, dy: i32) -> Option<WindowId> {
    let (_, a) = placed.iter().find(|(w, _)| *w == from)?;
    let eps = 0.5;
    placed
        .iter()
        .filter(|(w, _)| *w != from)
        .filter(|(_, b)| match (dx, dy) {
            (1, _) => b.x >= a.x + a.w - eps,
            (-1, _) => b.x + b.w <= a.x + eps,
            (_, 1) => b.y >= a.y + a.h - eps,
            _ => b.y + b.h <= a.y + eps,
        })
        .map(|(w, b)| {
            let (overlap, distance) = if dx != 0 {
                ((a.y + a.h).min(b.y + b.h) - a.y.max(b.y), if dx > 0 { b.x - (a.x + a.w) } else { a.x - (b.x + b.w) })
            } else {
                ((a.x + a.w).min(b.x + b.w) - a.x.max(b.x), if dy > 0 { b.y - (a.y + a.h) } else { a.y - (b.y + b.h) })
            };
            (*w, overlap.max(0.0), distance)
        })
        // Overlapping first, then nearest, then most overlapping; on a tie
        // the first in the strip's order.
        .min_by(|x, y| (y.1 > 0.0).cmp(&(x.1 > 0.0)).then(x.2.total_cmp(&y.2)).then(y.1.total_cmp(&x.1)))
        .map(|(w, _, _)| w)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_window_halves_what_the_one_before_left() {
        let placed = arrange(&[1, 2, 3], Rect::new(0.0, 0.0, 1000.0, 600.0), 0.0);
        assert_eq!(placed[0].1, Rect::new(0.0, 0.0, 500.0, 600.0));
        assert_eq!(placed[1].1, Rect::new(500.0, 0.0, 500.0, 300.0));
        assert_eq!(placed[2].1, Rect::new(500.0, 300.0, 500.0, 300.0));
    }

    #[test]
    fn a_lone_window_takes_the_zone_but_its_gaps() {
        let placed = arrange(&[7], Rect::new(0.0, 0.0, 100.0, 100.0), 10.0);
        assert_eq!(placed[0].1, Rect::new(10.0, 10.0, 80.0, 80.0));
    }

    #[test]
    fn the_neighbour_is_found_by_direction() {
        let placed = arrange(&[1, 2, 3], Rect::new(0.0, 0.0, 1000.0, 600.0), 0.0);
        assert_eq!(neighbour(&placed, 1, 1, 0), Some(2));
        assert_eq!(neighbour(&placed, 3, -1, 0), Some(1));
        assert_eq!(neighbour(&placed, 2, 0, 1), Some(3));
        assert_eq!(neighbour(&placed, 3, 0, -1), Some(2));
        assert_eq!(neighbour(&placed, 1, -1, 0), None);
    }

    #[test]
    fn layouts_step_round() {
        assert_eq!(Layout::Scrolling.step(1), Layout::Dwindle);
        assert_eq!(Layout::Monocle.step(1), Layout::Scrolling);
        assert_eq!(Layout::Scrolling.step(-1), Layout::Monocle);
    }
}
