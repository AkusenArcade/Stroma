//! The lines between rooms (Akusen, 2026-12-07): a short linear glow in the
//! theme's primary (the outline's light was too faint to see), in the middle of the gap between one room of a monitor
//! and the next. At rest it is off the screen, as the gap is; switching
//! rooms, it crosses the screen on the windows' spring, so even between
//! empty rooms, over a wallpaper that does not move, the switch is seen.
//! A room's zones are divided by the same line, there at rest.

use genoma_core::timing::Timing;
use genoma_scene::{Kind, NodeId, Prop, Role, Value};
use stroma_space::{Axis, MonitorId, Point, Rect};

use crate::{App, app::num};

/// Of a room's width (or height), how long the line is.
const LENGTH: f32 = 0.4;
/// How thick, logical units; its glow, the same line this much thicker
/// and blurred this much.
const THICK: f32 = 2.0;
const HALO: f32 = 10.0;
const GLOW: f32 = 6.0;

/// The theme's primary, fading out at both ends; under it the same line
/// thicker and blurred, its glow, fading out with it.
fn stops(look: &crate::app::Look) -> Value {
    let p = look.tint;
    let clear = [p[0], p[1], p[2], 0.0];
    Value::Stops(vec![(0.0, clear), (0.3, p), (0.7, p), (1.0, clear)])
}

impl App {
    /// A line for each gap between two rooms of a head's monitor, where its
    /// camera shows it, and for each between two zones of a room, moving as
    /// the windows do. None in the overview,
    /// where the rooms' plates part them.
    pub(crate) fn place_dividers(&mut self, views: &[(MonitorId, Point, (f32, f32))], timing: Option<Timing>) {
        let shown = !self.overview.open && self.overview.amount <= 0.0;
        let mut wanted: Vec<(MonitorId, usize, [f32; 4])> = Vec::new();
        for &(monitor, view, origin) in views {
            let Some(m) = self.space.monitor(monitor) else { continue };
            let rects: Vec<Rect> = m.rooms().iter().filter_map(|r| self.space.room_rect(*r)).collect();
            for (i, pair) in rects.windows(2).enumerate() {
                let (a, b) = (pair[0], pair[1]);
                let at = |x: f64, y: f64| (origin.0 + (x - view.x) as f32, origin.1 + (y - view.y) as f32);
                // One under the other: a line across; side by side: down.
                let r = if b.y >= a.y + a.h - 0.5 {
                    let len = a.w as f32 * LENGTH;
                    let (x, y) = at(a.x + a.w / 2.0, (a.y + a.h + b.y) / 2.0);
                    [x - len / 2.0, y - THICK / 2.0, len, THICK]
                } else {
                    let len = a.h as f32 * LENGTH;
                    let (x, y) = at((a.x + a.w + b.x) / 2.0, a.y + a.h / 2.0);
                    [x - THICK / 2.0, y - len / 2.0, THICK, len]
                };
                wanted.push((monitor, i, r));
            }
            for room in m.rooms() {
                for (i, b) in self.space.borders(*room).iter().enumerate() {
                    let l = b.line;
                    let (x, y) = (origin.0 + (l.x - view.x) as f32, origin.1 + (l.y - view.y) as f32);
                    let (w, h) = (l.w as f32, l.h as f32);
                    let r = match b.axis {
                        Axis::Horizontal => [x - THICK / 2.0, y + h * (1.0 - LENGTH) / 2.0, THICK, h * LENGTH],
                        Axis::Vertical => [x + w * (1.0 - LENGTH) / 2.0, y - THICK / 2.0, w * LENGTH, THICK],
                    };
                    // A number no gap between rooms has.
                    wanted.push((monitor, (1 << 40) | (room.0 as usize) << 8 | i, r));
                }
            }
        }
        // Lines no gap needs any more go; new ones are where they belong at
        // once (they come with their room, off the screen).
        let keep: Vec<(MonitorId, usize)> = wanted.iter().map(|(m, i, _)| (*m, *i)).collect();
        for (key, nodes) in std::mem::take(&mut self.dividers) {
            if keep.contains(&key) {
                self.dividers.push((key, nodes));
            } else {
                self.scene.remove(nodes[0]);
                self.scene.remove(nodes[1]);
            }
        }
        let look = self.look;
        for (monitor, i, [x, y, w, h]) in wanted {
            let existing = self.dividers.iter().find(|(k, _)| *k == (monitor, i)).map(|(_, n)| *n);
            let (nodes, t) = match existing {
                Some(n) => (n, timing),
                None => {
                    let mut make = || {
                        let n = self.scene.create(Kind::Capsule, Role::None);
                        let _ = self.scene.set(n, Prop::Overlay, Value::Bool(true), None);
                        let _ = self.scene.set(n, Prop::Attach, Value::Text("corner".into()), None);
                        n
                    };
                    let nodes = [make(), make()];
                    self.dividers.push(((monitor, i), nodes));
                    (nodes, None)
                }
            };
            let s = &mut self.scene;
            let stops = stops(&look);
            let across = w >= h;
            let grow = HALO - THICK;
            for (k, node) in nodes.into_iter().enumerate() {
                let halo = k == 0;
                let (nx, ny, nw, nh) = match (halo, across) {
                    (true, true) => (x, y - grow / 2.0, w, h + grow),
                    (true, false) => (x - grow / 2.0, y, w + grow, h),
                    _ => (x, y, w, h),
                };
                let _ = s.set(node, Prop::FillStops, stops.clone(), None);
                num(s, node, Prop::FillAngle, if across { 90.0 } else { 180.0 }, None);
                num(s, node, Prop::Radius, nw.min(nh) / 2.0, None);
                num(s, node, Prop::BlurRadius, if halo { GLOW } else { 0.0 }, None);
                num(s, node, Prop::Opacity, if halo { 0.7 } else { 1.0 }, None);
                let _ = s.set(node, Prop::Present, Value::Bool(shown), None);
                num(s, node, Prop::OffsetX, nx, t);
                num(s, node, Prop::OffsetY, ny, t);
                num(s, node, Prop::Width, nw, None);
                num(s, node, Prop::Height, nh, None);
            }
        }
    }

    /// The lines drawn again in the theme's colours (retinted).
    pub(crate) fn recolour_dividers(&mut self) {
        let stops = stops(&self.look);
        for (_, nodes) in &self.dividers {
            for n in nodes {
                let _ = self.scene.set(*n, Prop::FillStops, stops.clone(), None);
            }
        }
    }

    /// The lines' nodes, for the scene's order: under the windows.
    pub(crate) fn divider_nodes(&self) -> Vec<NodeId> {
        self.dividers.iter().flat_map(|(_, n)| n.iter().copied()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Look, srgb};

    #[test]
    fn the_line_is_the_primary_fading_at_both_ends() {
        let look = Look { tint: srgb(0xe7c3_61ff), ..Look::default() };
        let Value::Stops(s) = stops(&look) else { panic!("stops") };
        assert_eq!(s[1].1, look.tint);
        assert_eq!(s[2].1, look.tint);
        assert_eq!((s[0].1[3], s[3].1[3]), (0.0, 0.0));
    }
}
