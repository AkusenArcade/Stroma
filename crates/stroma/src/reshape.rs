//! What a window shows while Stroma changes its size (docs/questions.md,
//! 24; `hold`, Akusen's choice of five, 2026-12-10). Its client draws at the
//! new size a frame or more after it is asked to, and the frame around it
//! takes the moving time to get there. Meanwhile it is never stretched and
//! never empty: the larger picture of the two is shown, cut by the frame.
//!
//! - Growing, the frame sets out once the client has drawn (a frame or
//!   two), and uncovers the new picture.
//! - Shrinking, the old picture stays, and fades into the new one as the
//!   frame comes to rest.
//!
//! The old picture is the client's own buffer, held meanwhile
//! (`Surfaces::hold`); nothing is copied. Resized by hand, a window follows
//! its client (crate::resize).

use std::time::{Duration, Instant};

use genoma_scene::{Kind, NodeId, Prop, Role, Value};
use stroma_space::WindowId;

use crate::{
    App,
    app::{num, overlay, text},
};

/// How long a client is waited for after its frame was sent to another
/// size, before what it shows is taken as it is.
const PATIENCE: Duration = Duration::from_millis(500);
/// How long a growing frame waits for its client to draw.
const WAIT: Duration = Duration::from_millis(100);
/// How far a shrinking frame comes before the old picture fades.
const HELD: f32 = 0.85;

/// How much of the ground a picture with an alpha is taken to cover: most
/// are whole but at their corners, a terminal's is a little see-through.
const ALPHA: f32 = 0.9;

/// A window on its way to another size.
pub struct Reshape {
    /// The old picture's parts, over the live ones.
    past: NodeId,
    keys: Vec<u64>,
    /// How much of what is under it the old picture covers.
    cover: f32,
    /// The size the old picture was drawn at, and the one its client's was
    /// when the frame was sent to `to`.
    was: (f32, f32),
    drawn: (f32, f32),
    /// The frame's size where it started and where it goes.
    from: (f32, f32),
    to: (f32, f32),
    since: Instant,
    /// How far the frame has come: never back (a spring may overshoot).
    at: f32,
    /// Its client has drawn at another size.
    drew: bool,
}

impl Reshape {
    fn grows(&self) -> bool {
        self.to.0 * self.to.1 > self.from.0 * self.from.1
    }
}

/// How far the frame has come, 0 to 1.
fn progress(from: (f32, f32), to: (f32, f32), now: (f32, f32)) -> f32 {
    let whole = (to.0 - from.0).abs() + (to.1 - from.1).abs();
    let left = (to.0 - now.0).abs() + (to.1 - now.1).abs();
    if whole < 0.5 { 1.0 } else { (1.0 - left / whole).clamp(0.0, 1.0) }
}

/// The old picture's opacity, when the frame has come `at` of its way.
fn past(grows: bool, at: f32, drew: bool) -> f32 {
    match drew {
        false => 1.0,
        true if grows => 0.0,
        true => 1.0 - ((at - HELD) / (1.0 - HELD)).clamp(0.0, 1.0),
    }
}

/// The live picture's opacity under an old one of `past`, both covering
/// `whole` of the ground when alone: together they cover as much all the
/// way. The live one simply whole under a see-through old one, the two
/// would cover more than either, and the window darken as it comes to rest.
fn live(past: f32, whole: f32) -> f32 {
    if past >= 1.0 { 0.0 } else { (1.0 - past) / (1.0 - whole * past) }
}

impl App {
    /// The size a window's picture is drawn at.
    fn drawn_size(&self, id: WindowId) -> Option<(f32, f32)> {
        let w = self.windows.get(&id)?;
        // With its title bar over it, as its frame is measured.
        if let Some((gw, gh)) = w.toplevel.geometry_size().filter(|g| g.0 > 0 && g.1 > 0) {
            return Some((gw as f32, gh as f32 + w.bar));
        }
        let (x, y) = w.pictures.iter().fold((0.0f32, 0.0f32), |a, p| (a.0.max(p.at.0 + p.size.0), a.1.max(p.at.1 + p.size.1)));
        (x > 0.0 && y > 0.0).then_some((x, y + w.bar))
    }

    /// The size a window's frame is now.
    fn frame_size(&self, id: WindowId) -> Option<(f32, f32)> {
        let f = self.windows.get(&id)?.frame.node;
        let size = |p| match self.scene.value(f, p) {
            Some(Value::Number(n)) => Some(n),
            _ => None,
        };
        Some((size(Prop::Width)?, size(Prop::Height)?))
    }

    /// A shown window's frame is about to go to size `to`: the picture it
    /// shows is kept for the way.
    pub(crate) fn reshape(&mut self, id: WindowId, to: (f32, f32)) {
        let (Some(now), Some(from)) = (self.drawn_size(id), self.frame_size(id)) else { return };
        if (from.0 - to.0).abs() < 1.0 && (from.1 - to.1).abs() < 1.0 {
            // Sent elsewhere and called back before it set out: there is no
            // way to go, and nothing would ever arrive (a monitor gone the
            // moment it came back: a frame at every refresh, for good).
            if self.reshaping.get(&id).is_some_and(|r| (r.to.0 - to.0).abs() >= 1.0 || (r.to.1 - to.1).abs() >= 1.0) {
                self.reshaped(id);
            }
            return;
        }
        // Sent elsewhere on its way, and the picture it keeps is still the
        // larger one (or its client has yet to draw): the same one, its way
        // starting here.
        if let Some(r) = self.reshaping.get_mut(&id)
            && (!r.drew || (r.was.0 >= now.0 && r.was.1 >= now.1))
        {
            (r.from, r.to, r.drawn, r.since, r.at, r.drew) = (from, to, now, Instant::now(), 0.0, false);
            return;
        }
        self.reshaped(id);
        let (parts, content) = (self.windows[&id].pictures.clone(), self.windows[&id].frame.content);
        let s = &mut self.scene;
        let past = s.create(Kind::Box, Role::None);
        overlay(s, past);
        num(s, past, Prop::OffsetX, 0.0, None);
        num(s, past, Prop::OffsetY, 0.0, None);
        s.append(content, past);
        for p in &parts {
            let n = s.create(Kind::Image, Role::None);
            overlay(s, n);
            text(s, n, Prop::Src, &p.src());
            num(s, n, Prop::OffsetX, p.at.0, None);
            num(s, n, Prop::OffsetY, p.at.1, None);
            num(s, n, Prop::Width, p.size.0, None);
            num(s, n, Prop::Height, p.size.1, None);
            s.append(past, n);
        }
        let keys: Vec<u64> = parts.iter().map(|p| p.key).collect();
        self.surfaces.hold(keys.iter().copied());
        let cover = if parts.first().is_some_and(|p| p.opaque) { 1.0 } else { ALPHA };
        self.reshaping.insert(id, Reshape { past, keys, cover, was: now, drawn: now, from, to, since: Instant::now(), at: 0.0, drew: false });
    }

    /// How long the frames wait before they go, when a growing one's client
    /// has yet to draw: everything beside it goes with it.
    pub(crate) fn shape_waits(&self) -> f64 {
        self.reshaping.values().filter(|r| !r.drew && r.grows()).map(|r| WAIT.saturating_sub(r.since.elapsed()).as_secs_f64()).fold(0.0, f64::max)
    }

    /// The window drew: whether at another size than when its frame was
    /// sent off.
    pub(crate) fn reshape_drawn(&mut self, id: WindowId) {
        let Some(now) = self.reshaping.contains_key(&id).then(|| self.drawn_size(id)).flatten() else { return };
        let r = self.reshaping.get_mut(&id).expect("just seen");
        let mut waited = false;
        if !r.drew && ((now.0 - r.drawn.0).abs() > 0.5 || (now.1 - r.drawn.1).abs() > 0.5) {
            r.drew = true;
            waited = r.grows();
            log::debug!("window {id}: drawn at {}x{} {} ms after its frame was sent off", now.0, now.1, r.since.elapsed().as_millis());
        }
        // Over the live pictures, one made by this commit too.
        let w = &self.windows[&id];
        let mut all = w.images.clone();
        all.push(r.past);
        self.scene.set_children(w.frame.content, &all);
        // As its frame is now: a capture may be drawn before the next frame
        // steps it.
        self.step_reshapes(Instant::now());
        if waited {
            self.arrange();
        }
    }

    /// The old picture let go, the live one whole.
    pub(crate) fn reshaped(&mut self, id: WindowId) {
        let Some(r) = self.reshaping.remove(&id) else { return };
        self.scene.remove(r.past);
        self.surfaces.let_go(&self.renderer, r.keys.into_iter());
        if let Some(w) = self.windows.get(&id) {
            for n in &w.images {
                num(&mut self.scene, *n, Prop::Opacity, 1.0, None);
            }
        }
    }

    /// Every window on its way to another size as it is now, after the
    /// scene's own step. True while there are any.
    pub(crate) fn step_reshapes(&mut self, now: Instant) -> bool {
        let ids: Vec<WindowId> = self.reshaping.keys().copied().collect();
        for id in ids {
            let Some((fw, fh)) = self.frame_size(id) else {
                self.reshaped(id);
                continue;
            };
            let w = &self.windows[&id];
            let whole = match self.scene.value(w.frame.content, Prop::Opacity) {
                Some(Value::Number(n)) => n,
                _ => 1.0,
            };
            let r = self.reshaping.get_mut(&id).expect("listed above");
            r.at = r.at.max(progress(r.from, r.to, (fw, fh)));
            let there = (fw - r.to.0).abs() < 0.5 && (fh - r.to.1).abs() < 0.5;
            if there && (r.drew || now.saturating_duration_since(r.since) > PATIENCE) {
                self.reshaped(id);
                continue;
            }
            let past = past(r.grows(), r.at, r.drew);
            num(&mut self.scene, r.past, Prop::Opacity, past, None);
            for n in &w.images {
                num(&mut self.scene, *n, Prop::Opacity, live(past, whole * r.cover), None);
            }
        }
        !self.reshaping.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frames_progress_is_the_way_it_has_come() {
        assert_eq!(progress((100.0, 50.0), (200.0, 50.0), (100.0, 50.0)), 0.0);
        assert_eq!(progress((100.0, 50.0), (200.0, 50.0), (150.0, 50.0)), 0.5);
        assert_eq!(progress((100.0, 50.0), (100.0, 50.0), (100.0, 50.0)), 1.0);
    }

    /// A window never shows a picture smaller than its frame: the old one
    /// to the end as it shrinks, the new one as soon as it grows.
    #[test]
    fn the_larger_picture_is_shown() {
        assert_eq!(past(false, 0.8, true), 1.0);
        assert!(past(false, 0.95, true) < 0.5);
        assert_eq!(past(false, 1.0, true), 0.0);
        assert_eq!(past(true, 0.2, true), 0.0);
        assert_eq!(past(true, 0.05, false), 1.0, "not drawn yet");
    }

    /// One fading into the other, the two cover as much as either alone.
    #[test]
    fn a_fading_pair_covers_as_one() {
        for whole in [0.5f32, 0.75, 0.95, 1.0] {
            for p in [0.0f32, 0.3, 0.6, 0.9] {
                let covered = 1.0 - (1.0 - whole * p) * (1.0 - whole * live(p, whole));
                assert!((covered - whole).abs() < 1e-4, "{whole} at {p}: {covered}");
            }
        }
        assert_eq!(live(1.0, 1.0), 0.0, "under a whole old picture, nothing");
    }
}
