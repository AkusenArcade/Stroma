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
}

impl Layout {
    pub const ALL: [Layout; 2] = [Layout::Scrolling, Layout::Dwindle];

    pub fn name(self) -> &'static str {
        match self {
            Layout::Scrolling => "scrolling",
            Layout::Dwindle => "dwindle",
        }
    }

    pub fn from_name(name: &str) -> Option<Layout> {
        Layout::ALL.into_iter().find(|l| l.name() == name)
    }

    /// The layout `by` places along the list, round.
    pub fn step(self, by: isize) -> Layout {
        let n = Layout::ALL.len() as isize;
        let at = Layout::ALL.iter().position(|l| *l == self).unwrap_or(0) as isize;
        Layout::ALL[(at + by).rem_euclid(n) as usize]
    }
}

/// `windows` laid out in `area`, `gap` between them and round the edge.
pub fn arrange(windows: &[WindowId], area: Rect, gap: f64) -> Vec<(WindowId, Rect)> {
    let mut out = Vec::with_capacity(windows.len());
    let mut r = Rect::new(area.x + gap, area.y + gap, (area.w - 2.0 * gap).max(1.0), (area.h - 2.0 * gap).max(1.0));
    for (i, w) in windows.iter().enumerate() {
        if i == windows.len() - 1 {
            out.push((*w, r));
            break;
        }
        // Across the longer side: side by side on a wide part, one over
        // the other on a tall one.
        if r.w >= r.h {
            let half = ((r.w - gap) / 2.0).max(1.0);
            out.push((*w, Rect::new(r.x, r.y, half, r.h)));
            r = Rect::new(r.x + half + gap, r.y, (r.w - half - gap).max(1.0), r.h);
        } else {
            let half = ((r.h - gap) / 2.0).max(1.0);
            out.push((*w, Rect::new(r.x, r.y, r.w, half)));
            r = Rect::new(r.x, r.y + half + gap, r.w, (r.h - half - gap).max(1.0));
        }
    }
    out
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
        assert_eq!(Layout::Dwindle.step(1), Layout::Scrolling);
        assert_eq!(Layout::Scrolling.step(-1), Layout::Dwindle);
    }
}
