//! Reference zones (docs/plan.md, phase 7; stroma-space's `reference`):
//! their windows drawn small in their slots, the one under the pointer
//! growing toward the room over what is there, without the focus and
//! without the pointer reaching its client. A press let go where it was
//! brings it into the main zone.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use genoma_scene::NodeId;
use stroma_space::{Point, Rect, WindowId, reference::Thumb};

use crate::app::{App, lasting};

/// How far a press may move and still choose the thumbnail.
const PRESS: f64 = 8.0;

#[derive(Default)]
pub(crate) struct References {
    /// The thumbnail under the pointer.
    hover: Option<WindowId>,
    /// Each thumbnail growing or shrinking: from how grown, to how grown,
    /// since when.
    grow: HashMap<WindowId, (f64, f64, Instant)>,
    /// A thumbnail pressed with the left button, and where.
    pressed: Option<(WindowId, (f64, f64))>,
}

impl App {
    /// The thumbnails of the reference zones a head's monitor shows.
    fn thumbs_on(&self, head: usize) -> Vec<Thumb> {
        let monitor = self.heads[head].monitor;
        self.space
            .arrange()
            .into_iter()
            .filter(|p| self.space.monitor_of_room(p.room) == Some(monitor))
            .filter_map(|p| p.thumb)
            .filter(|t| self.windows.get(&t.window).is_some_and(|w| w.mapped))
            .collect()
    }

    /// Every window shown as a thumbnail now.
    pub(crate) fn thumb_windows(&self) -> HashSet<WindowId> {
        self.space.arrange().into_iter().filter(|p| p.thumb.is_some()).map(|p| p.window).collect()
    }

    /// How grown a thumbnail is, 0 at rest, 1 grown.
    fn grown(&self, id: WindowId) -> f64 {
        let Some((from, to, since)) = self.references.grow.get(&id) else { return 0.0 };
        let lasts = lasting(if to > from { &self.motion.open } else { &self.motion.close }).as_secs_f64().max(1e-3);
        let t = (since.elapsed().as_secs_f64() / lasts).clamp(0.0, 1.0);
        let ease = 1.0 - (1.0 - t).powi(3);
        from + (to - from) * ease
    }

    /// Where a thumbnail is drawn now, on the plane.
    fn thumb_drawn(&self, t: &Thumb) -> Rect {
        stroma_space::reference::between(t.slot, t.grown, self.grown(t.window))
    }

    /// The thumbnail at a point of the screens: the grown one first, over
    /// the rest; then whichever slot holds it.
    pub(crate) fn thumb_at(&self, x: f64, y: f64) -> Option<WindowId> {
        let head = self.head_at(x, y);
        let view = self.drawn_view(head);
        let (lx, ly) = self.heads[head].local(x, y);
        let p = Point { x: lx + view.x, y: ly + view.y };
        let thumbs = self.thumbs_on(head);
        let mut by_growth: Vec<&Thumb> = thumbs.iter().collect();
        by_growth.sort_by(|a, b| self.grown(b.window).total_cmp(&self.grown(a.window)));
        by_growth.into_iter().find(|t| self.thumb_drawn(t).contains(p)).map(|t| t.window)
    }

    /// The pointer moved: the thumbnail under it grows, the one it left
    /// goes back.
    pub(crate) fn reference_hover(&mut self, x: f64, y: f64) {
        let now = self.thumb_at(x, y);
        if now == self.references.hover {
            return;
        }
        let at = Instant::now();
        for (id, to) in [(self.references.hover, 0.0), (now, 1.0)] {
            if let Some(id) = id {
                let from = self.grown(id);
                self.references.grow.insert(id, (from, to, at));
            }
        }
        self.references.hover = now;
        self.backend.redraw();
    }

    /// Whether a thumbnail still grows or shrinks (frames wanted). Those
    /// back at rest are forgotten.
    pub(crate) fn references_moving(&mut self) -> bool {
        let shown = self.thumb_windows();
        let motion = (lasting(&self.motion.open), lasting(&self.motion.close));
        self.references.grow.retain(|id, (from, to, since)| {
            let lasts = if *to > *from { motion.0 } else { motion.1 };
            shown.contains(id) && (*to > 0.0 || since.elapsed() < lasts)
        });
        if self.references.hover.is_some_and(|h| !shown.contains(&h)) {
            self.references.hover = None;
        }
        self.references.grow.iter().any(|(_, (from, to, since))| {
            let lasts = if *to > *from { motion.0 } else { motion.1 };
            since.elapsed() < lasts
        })
    }

    /// A left press on a thumbnail, kept to choose it if let go there.
    pub(crate) fn thumb_pressed(&mut self, x: f64, y: f64) -> bool {
        let Some(id) = self.thumb_at(x, y) else { return false };
        self.references.pressed = Some((id, (x, y)));
        true
    }

    /// The left button let go: a thumbnail pressed and let go where it was
    /// comes into the main zone.
    pub(crate) fn thumb_released(&mut self, x: f64, y: f64) {
        let Some((id, at)) = self.references.pressed.take() else { return };
        if (x - at.0).hypot(y - at.1) < PRESS && self.thumb_at(x, y) == Some(id) {
            self.references.hover = None;
            self.references.grow.remove(&id);
            self.space.focus(id);
            self.chosen(id);
        }
    }

    /// A head's thumbnails, each its frame drawn scaled into where it is
    /// now; the most grown last, over the rest and over the windows.
    pub(crate) fn draw_references(&mut self, list: &mut genoma_render::DrawList, head: usize) {
        let mut thumbs = self.thumbs_on(head);
        if thumbs.is_empty() {
            return;
        }
        thumbs.sort_by(|a, b| self.grown(a.window).total_cmp(&self.grown(b.window)));
        let view = self.drawn_view(head);
        for t in thumbs {
            let Some(node) = self.windows.get(&t.window).map(|w| w.frame.node) else { continue };
            let Some(e) = self.scene.extent(node) else { continue };
            if e[2] < 1.0 || e[3] < 1.0 {
                continue;
            }
            let d = self.thumb_drawn(&t);
            let (dx, dy) = ((d.x - view.x) as f32, (d.y - view.y) as f32);
            let z = (d.w as f32 / e[2]).min(d.h as f32 / e[3]);
            let others: HashSet<NodeId> = self.stacked.iter().copied().filter(|n| *n != node).collect();
            // The frame's corner, `z` times as far from the scene's, lands
            // on where the thumbnail is drawn.
            let part = self.scene.draw_list_without(z, &others).shifted(e[0] * z - dx, e[1] * z - dy);
            list.split();
            list.append(part);
        }
    }
}
