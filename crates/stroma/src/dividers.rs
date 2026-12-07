//! The lines between rooms (Akusen, 2026-12-07): a short linear glow in the
//! theme's light, in the middle of the gap between one room of a monitor
//! and the next. At rest it is off the screen, as the gap is; switching
//! rooms, it crosses the screen on the windows' spring, so even between
//! empty rooms, over a wallpaper that does not move, the switch is seen.
//! Phase 7's zones are divided by the same line (docs/plan.md).

use genoma_core::timing::Timing;
use genoma_scene::{Kind, NodeId, Prop, Role, Value};
use stroma_space::{MonitorId, Point, Rect};

use crate::{App, app::num};

/// Of a room's width (or height), how long the line is.
const LENGTH: f32 = 0.4;
/// How thick, logical units; its glow, the same line this much thicker
/// and blurred this much.
const THICK: f32 = 2.0;
const HALO: f32 = 10.0;
const GLOW: f32 = 6.0;

impl App {
    /// A line for each gap between two rooms of a head's monitor, where its
    /// camera shows it, moving as the windows do. None in the overview,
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
            // The theme's light, fading out at both ends; under it the same
            // line thicker and blurred, its glow, fading out with it.
            let clear = [look.ring_from[0], look.ring_from[1], look.ring_from[2], 0.0];
            let clear_to = [look.ring_to[0], look.ring_to[1], look.ring_to[2], 0.0];
            let stops = Value::Stops(vec![(0.0, clear), (0.3, look.ring_from), (0.7, look.ring_to), (1.0, clear_to)]);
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

    /// The lines' nodes, for the scene's order: under the windows.
    pub(crate) fn divider_nodes(&self) -> Vec<NodeId> {
        self.dividers.iter().flat_map(|(_, n)| n.iter().copied()).collect()
    }
}
