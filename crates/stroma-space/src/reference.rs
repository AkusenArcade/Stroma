//! The reference layout (docs/plan.md, phase 7): a zone of live thumbnails.
//! Each window is told a size of its own, as large as a window beside the
//! work would be, and drawn small in its place in the zone; the one under
//! the pointer grows toward the room, over what is there, without taking
//! the focus. A press brings it to the main zone, as a zone that swaps
//! does.
//!
//! The thumbnails run the long way of the zone (one over the other in a
//! tall strip, side by side in a wide one), whatever axis the zone was
//! given: a strip of pictures has only one sensible way.

use crate::{Rect, WindowId};

/// Of the room's work area, how wide (in a tall zone; how high in a wide
/// one) a reference window is told to be.
pub const TOLD: f64 = 0.5;

/// A thumbnail is no longer along the strip than this times its breadth:
/// a few windows do not stretch into tall slivers.
const LONGEST: f64 = 0.75;

/// Of the room's work area, the most a grown thumbnail takes either way.
const GROWN: f64 = 0.8;

/// A window of a reference zone: the place its client is told (its size
/// the client's, its corner the slot's), where it is drawn at rest, and
/// where it is drawn grown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Thumb {
    pub window: WindowId,
    pub told: Rect,
    pub slot: Rect,
    pub grown: Rect,
}

/// `windows` as thumbnails inside `area`, `gap` between them and round
/// the edge; `work` is the room's, what a grown one stays inside.
pub fn arrange(windows: &[WindowId], area: Rect, work: Rect, gap: f64) -> Vec<Thumb> {
    let n = windows.len();
    if n == 0 {
        return Vec::new();
    }
    let inner = Rect::new(area.x + gap, area.y + gap, (area.w - 2.0 * gap).max(1.0), (area.h - 2.0 * gap).max(1.0));
    let tall = inner.h >= inner.w;
    let (length, breadth) = if tall { (inner.h, inner.w) } else { (inner.w, inner.h) };
    let each = ((length - gap * (n as f64 - 1.0)) / n as f64).min(breadth * LONGEST).max(1.0);
    // The client's breadth: half the room's, never less than the slot's.
    let told_breadth = (if tall { work.w } else { work.h } * TOLD).max(breadth);
    let k = breadth / told_breadth;
    windows
        .iter()
        .enumerate()
        .map(|(i, w)| {
            let at = i as f64 * (each + gap);
            let slot = if tall { Rect::new(inner.x, inner.y + at, breadth, each) } else { Rect::new(inner.x + at, inner.y, each, breadth) };
            let told = Rect::new(slot.x, slot.y, slot.w / k, slot.h / k);
            Thumb { window: *w, told, slot, grown: grown(slot, told, work, gap) }
        })
        .collect()
}

/// A slot grown: the client's size, at most `GROWN` of the room either
/// way, its shape kept; round the slot's middle, kept inside the room.
fn grown(slot: Rect, told: Rect, work: Rect, gap: f64) -> Rect {
    let k = (work.w * GROWN / told.w).min(work.h * GROWN / told.h).min(1.0);
    let (w, h) = (told.w * k, told.h * k).max_with(slot);
    let inside = Rect::new(work.x + gap, work.y + gap, (work.w - 2.0 * gap).max(w), (work.h - 2.0 * gap).max(h));
    let x = (slot.x + slot.w / 2.0 - w / 2.0).clamp(inside.x, inside.x + inside.w - w);
    let y = (slot.y + slot.h / 2.0 - h / 2.0).clamp(inside.y, inside.y + inside.h - h);
    Rect::new(x, y, w, h)
}

/// A size never smaller than a slot's: a grown thumbnail is not less
/// than the one at rest.
trait AtLeast {
    fn max_with(self, r: Rect) -> (f64, f64);
}

impl AtLeast for (f64, f64) {
    fn max_with(self, r: Rect) -> (f64, f64) {
        if self.0 < r.w { (r.w, r.w * self.1 / self.0.max(1e-3)) } else { self }
    }
}

/// A rectangle `t` of the way from `a` to `b`.
pub fn between(a: Rect, b: Rect, t: f64) -> Rect {
    let l = |x: f64, y: f64| x + (y - x) * t;
    Rect::new(l(a.x, b.x), l(a.y, b.y), l(a.w, b.w), l(a.h, b.h))
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Rect = Rect { x: 0.0, y: 0.0, w: 2000.0, h: 1000.0 };

    #[test]
    fn a_tall_zone_stacks_its_thumbnails_and_tells_them_half_the_room() {
        let area = Rect::new(1600.0, 0.0, 400.0, 1000.0);
        let t = arrange(&[1, 2, 3], area, WORK, 10.0);
        assert_eq!(t.len(), 3);
        // One over the other, the zone's breadth less its gaps.
        assert!((t[0].slot.w - 380.0).abs() < 1e-6);
        assert!(t[1].slot.y > t[0].slot.y + t[0].slot.h);
        // Each told half the room's width, its slot's shape kept.
        assert!((t[0].told.w - 1000.0).abs() < 1e-6);
        assert!((t[0].told.h / t[0].told.w - t[0].slot.h / t[0].slot.w).abs() < 1e-9);
    }

    #[test]
    fn a_few_thumbnails_are_not_slivers() {
        let area = Rect::new(1600.0, 0.0, 400.0, 1000.0);
        let t = arrange(&[1], area, WORK, 10.0);
        assert!(t[0].slot.h <= t[0].slot.w * LONGEST + 1e-6);
    }

    #[test]
    fn a_grown_thumbnail_stays_in_the_room_and_is_larger() {
        let area = Rect::new(1600.0, 0.0, 400.0, 1000.0);
        for t in arrange(&[1, 2, 3, 4], area, WORK, 10.0) {
            let g = t.grown;
            assert!(g.w > t.slot.w && g.h > t.slot.h);
            assert!(g.x >= WORK.x && g.y >= WORK.y && g.x + g.w <= WORK.x + WORK.w + 1e-6 && g.y + g.h <= WORK.y + WORK.h + 1e-6);
        }
    }

    #[test]
    fn a_wide_zone_lays_them_side_by_side() {
        let area = Rect::new(0.0, 800.0, 2000.0, 200.0);
        let t = arrange(&[1, 2], area, WORK, 10.0);
        assert!(t[1].slot.x > t[0].slot.x + t[0].slot.w);
        assert!((t[0].slot.h - 180.0).abs() < 1e-6);
    }
}
