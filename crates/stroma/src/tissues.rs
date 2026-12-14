//! Tissues of windows drawn (plan, phase 9; the model is stroma-space's
//! `tissues`): between two windows of a tissue side by side, a bridge of
//! glass in the gap, under them. Bound, it grows from a point in the
//! middle of the gap to the whole length the two share, as two cells fuse;
//! unbound, it pinches back to that point and is gone, as one divides.

use std::collections::HashMap;
use std::time::Instant;

use genoma_core::timing::Timing;
use genoma_scene::{Kind, NodeId, Prop, Role, Value};
use stroma_space::{Point, Rect, WindowId};

use crate::app::{App, col, lasting, num};

/// How far a selected-looking light the bridge's rim has, toward the
/// focused window's (as a selected window's ring).
const LIGHT: f32 = 0.55;

#[derive(Default)]
pub(crate) struct Tissues {
    /// Each bridge, between two windows side by side, and where it was
    /// last put on the screens: x, y, width, height.
    bridges: HashMap<(WindowId, WindowId), (NodeId, [f32; 4])>,
    /// Bridges pinching out, and when they are gone.
    dying: Vec<(NodeId, Instant)>,
}

impl App {
    /// The bridges' nodes, under the tiles.
    pub(crate) fn tissue_nodes(&self) -> Vec<NodeId> {
        self.tissues.bridges.values().map(|(n, _)| *n).chain(self.tissues.dying.iter().map(|(n, _)| *n)).collect()
    }

    /// The bridges where the tissues' windows now are: new ones fuse, gone
    /// ones divide.
    pub(crate) fn place_tissues(&mut self, views: &[(stroma_space::MonitorId, Point, (f32, f32))], timing: Option<Timing>) {
        if self.space.tissues().is_empty() && self.tissues.bridges.is_empty() {
            return;
        }
        let placed = self.space.arrange();
        let rect_of = |w: WindowId| placed.iter().find(|p| p.window == w && !p.floating);
        // Each pair of a tissue's windows in neighbouring columns of a zone.
        // Each with where it goes and, new, where the two are drawn now.
        let mut wanted: Vec<((WindowId, WindowId), [f32; 4], Option<[f32; 4]>)> = Vec::new();
        for t in self.space.tissues() {
            let mut at: Vec<(stroma_space::Place, WindowId)> = t.iter().filter_map(|w| Some((self.space.place(*w)?, *w))).collect();
            at.sort_by_key(|(p, _)| (p.room, p.zone, p.spot.column, p.spot.row));
            for pair in at.windows(2) {
                let ((pa, a), (pb, b)) = (pair[0], pair[1]);
                if pa.room != pb.room || pa.zone != pb.zone || pb.spot.column != pa.spot.column + 1 {
                    continue;
                }
                let (Some(ra), Some(rb)) = (rect_of(a), rect_of(b)) else { continue };
                if self.windows.get(&a).is_some_and(|w| w.fullscreen) || self.windows.get(&b).is_some_and(|w| w.fullscreen) {
                    continue;
                }
                let Some(&(_, view, origin)) = self.space.monitor_of_room(pa.room).and_then(|m| views.iter().find(|v| v.0 == m)) else { continue };
                if let Some(r) = bridge(ra.rect, rb.rect, f64::from(self.look.radius)) {
                    // Where the two are drawn now, on their way there.
                    let now = |w: WindowId| {
                        let e = self.scene.extent(self.windows.get(&w)?.frame.node)?;
                        Some(Rect::new(f64::from(e[0]), f64::from(e[1]), f64::from(e[2]), f64::from(e[3])))
                    };
                    let from = now(a).zip(now(b)).and_then(|(na, nb)| bridge(na, nb, f64::from(self.look.radius)));
                    let from = from.map(|f| [f.x as f32, f.y as f32, f.w as f32, f.h as f32]);
                    wanted.push(((a, b), [origin.0 + (r.x - view.x) as f32, origin.1 + (r.y - view.y) as f32, r.w as f32, r.h as f32], from));
                }
            }
        }
        let look = self.look;
        let light = |c: [f32; 4]| std::array::from_fn(|i| look.ring[i] + (c[i] - look.ring[i]) * LIGHT);
        let fuse = Some(self.motion.moving);
        for (key, [x, y, w, h], from) in &wanted {
            let s = &mut self.scene;
            let new = !self.tissues.bridges.contains_key(key);
            let n = match self.tissues.bridges.get_mut(key) {
                Some((n, at)) => {
                    num(s, *n, Prop::OffsetY, *y, timing);
                    num(s, *n, Prop::Height, *h, timing);
                    *at = [*x, *y, *w, *h];
                    *n
                }
                None => {
                    // A thread across the gap between the two as they are
                    // drawn now, at the middle of what they share, that
                    // shortens and thickens as they come together.
                    let n = s.create(Kind::Capsule, Role::None);
                    let _ = s.set(n, Prop::Overlay, Value::Bool(true), None);
                    let _ = s.set(n, Prop::Attach, Value::Text("corner".into()), None);
                    let [fx, fy, fw, fh] = from.unwrap_or([*x, *y, *w, *h]);
                    num(s, n, Prop::OffsetX, fx, None);
                    num(s, n, Prop::Width, fw, None);
                    num(s, n, Prop::OffsetY, fy + fh / 2.0, None);
                    num(s, n, Prop::Height, 0.0, None);
                    num(s, n, Prop::OffsetY, *y, fuse);
                    num(s, n, Prop::Height, *h, fuse);
                    num(s, n, Prop::OffsetX, *x, fuse);
                    num(s, n, Prop::Width, *w, fuse);
                    self.tissues.bridges.insert(*key, (n, [*x, *y, *w, *h]));
                    n
                }
            };
            if !new {
                num(s, n, Prop::OffsetX, *x, timing);
                num(s, n, Prop::Width, *w, timing);
            }
            num(s, n, Prop::Radius, look.radius, None);
            num(s, n, Prop::Stroke, look.ring_width.max(1.0), None);
            let mut fill = look.ring;
            fill[3] = 0.9;
            col(s, n, Prop::Fill, fill);
            col(s, n, Prop::RimTop, light(look.ring_from));
            col(s, n, Prop::RimBottom, light(look.ring_to));
            let _ = s.set(n, Prop::Present, Value::Bool(!self.overview.open), None);
        }
        // Gone: pinched back to the middle of the gap.
        let gone: Vec<(WindowId, WindowId)> = self.tissues.bridges.keys().copied().filter(|k| !wanted.iter().any(|(w, _, _)| w == k)).collect();
        let close = self.motion.close;
        let until = Instant::now() + lasting(&close);
        for key in gone {
            let (n, [_, top, _, h]) = self.tissues.bridges.remove(&key).expect("listed");
            let s = &mut self.scene;
            num(s, n, Prop::OffsetY, top + h / 2.0, Some(close));
            num(s, n, Prop::Height, 0.0, Some(close));
            self.tissues.dying.push((n, until));
        }
    }

    /// Bridges that have pinched out let go: whether any is still pinching.
    pub(crate) fn tissues_dying(&mut self) -> bool {
        let now = Instant::now();
        let (gone, left): (Vec<_>, Vec<_>) = self.tissues.dying.drain(..).partition(|(_, t)| *t <= now);
        self.tissues.dying = left;
        for (n, _) in gone {
            self.scene.remove(n);
        }
        !self.tissues.dying.is_empty()
    }

    /// The selection bound into a tissue (`bind`).
    pub(crate) fn bind(&mut self) {
        let was = self.space.selection().to_vec();
        if self.space.bind() {
            for w in was {
                self.ring_of(w);
            }
        }
    }

    /// The focused window's tissue unbound (`unbind`).
    pub(crate) fn unbind(&mut self) {
        if let Some(f) = self.space.focused() {
            self.space.unbind(f);
        }
    }
}

/// The bridge between two windows side by side, on the plane: the gap
/// between them and a radius into each (hidden under them, filling their
/// rounded corners), as long as the two share. None when they share none.
fn bridge(a: Rect, b: Rect, radius: f64) -> Option<Rect> {
    let (a, b) = if a.x <= b.x { (a, b) } else { (b, a) };
    let (top, bottom) = (a.y.max(b.y), (a.y + a.h).min(b.y + b.h));
    if bottom - top > 1.0 && a.x + a.w <= b.x + 0.5 {
        let x = a.x + a.w - radius;
        return Some(Rect::new(x, top, b.x + radius - x, bottom - top));
    }
    // Stacked (a room along the other axis).
    let (a, b) = if a.y <= b.y { (a, b) } else { (b, a) };
    let (left, right) = (a.x.max(b.x), (a.x + a.w).min(b.x + b.w));
    if right - left > 1.0 && a.y + a.h <= b.y + 0.5 {
        let y = a.y + a.h - radius;
        return Some(Rect::new(left, y, right - left, b.y + radius - y));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bridge_spans_the_gap_and_what_the_two_share() {
        let a = Rect::new(0.0, 10.0, 100.0, 200.0);
        let b = Rect::new(112.0, 0.0, 100.0, 180.0);
        assert_eq!(bridge(a, b, 8.0), Some(Rect::new(92.0, 10.0, 28.0, 170.0)));
        assert_eq!(bridge(b, a, 8.0), Some(Rect::new(92.0, 10.0, 28.0, 170.0)));
        let c = Rect::new(0.0, 222.0, 100.0, 50.0);
        assert_eq!(bridge(a, c, 8.0), Some(Rect::new(0.0, 202.0, 100.0, 28.0)));
        assert_eq!(bridge(a, Rect::new(300.0, 400.0, 10.0, 10.0), 8.0), None);
    }
}
