//! What a window shows while Stroma changes its size (docs/questions.md,
//! 24): its client draws at the new size a frame or more after it is asked
//! to, and the frame around it takes the moving time to get there. The
//! trials of `[window] resize`, for Akusen to choose from side by side:
//!
//! - `clip`: the client's picture as it is, cut by the frame (as Stroma did
//!   until now). Growing, it is uncovered; shrinking, the picture is small
//!   at once and the frame empty around it until it gets there.
//! - `stretch`: the picture stretched to the frame, the whole way.
//! - `crossfade`: the old picture and the new both stretched to the frame,
//!   the old one fading out as it goes (niri's).
//! - `hold`: never stretched, never empty: the larger picture of the two,
//!   cut by the frame. Growing, the frame sets out once the client has
//!   drawn (a frame or two); shrinking, the old one, fading into the new
//!   as the frame comes to rest.
//! - `shape`: Bioma's rule, content leaves before its shape: the old
//!   picture fades, the frame goes alone as glass, the new one fades in.
//!
//! The old picture is the client's own buffer, held meanwhile
//! (`Surfaces::hold`); nothing is copied. Resized by hand, a window follows
//! its client, as before (crate::resize).

use std::time::{Duration, Instant};

use genoma_scene::{Kind, NodeId, Prop, Role, Value};
use stroma_config::Resize;
use stroma_space::WindowId;

use crate::{
    App,
    app::{num, overlay, text},
};

/// How long a client is waited for after its frame has got there.
const PATIENCE: Duration = Duration::from_millis(500);

/// How long a growing frame waits for its client to draw (`hold`).
const WAIT: Duration = Duration::from_millis(100);
/// How far a shrinking frame comes before the old picture fades (`hold`).
const HELD: f32 = 0.85;

/// A window on its way to another size.
pub struct Reshape {
    how: Resize,
    /// The old picture's parts, over the live ones, and what they are.
    past: NodeId,
    images: Vec<(NodeId, crate::surfaces::Part)>,
    /// The size the old picture was drawn at, and the frame's: where it
    /// started and where it goes.
    was: (f32, f32),
    from: (f32, f32),
    to: (f32, f32),
    since: Instant,
    /// How far the frame had come when its client drew at another size.
    drew: Option<f32>,
    /// When the new picture started to come in (`shape`).
    coming: Option<Instant>,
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

/// How the old picture and the live one are drawn at one moment: their
/// opacity, and their scale if they are stretched.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Look {
    past: f32,
    live: f32,
    stretched: bool,
}

/// `at`: how far the frame has come; `drew`: how far it had when the client
/// drew. `out` and `back`: how far the old content has left and the new has
/// come in (`shape`'s, by time).
fn look(how: Resize, grows: bool, at: f32, drew: Option<f32>, out: f32, back: f32) -> Look {
    match how {
        Resize::Clip => Look { past: 0.0, live: 1.0, stretched: false },
        Resize::Stretch => Look { past: 0.0, live: 1.0, stretched: true },
        Resize::Crossfade => {
            let past = match drew {
                None => 1.0,
                Some(d) if d >= 1.0 => 0.0,
                Some(d) => 1.0 - ((at - d) / (1.0 - d)).clamp(0.0, 1.0),
            };
            Look { past, live: 1.0, stretched: true }
        }
        Resize::Hold => {
            let past = match drew {
                None => 1.0,
                Some(_) if grows => 0.0,
                Some(_) => 1.0 - ((at - HELD) / (1.0 - HELD)).clamp(0.0, 1.0),
            };
            // Under a whole old picture the new one would show through,
            // the window see-through.
            Look { past, live: if past >= 1.0 { 0.0 } else { 1.0 }, stretched: false }
        }
        Resize::Shape => Look { past: 1.0 - out, live: back, stretched: false },
    }
}

impl App {
    /// How long the content takes to leave before its shape goes, and to
    /// come in after it (Bioma's `content_leave` and `content_enter`, 60
    /// and 120 ms, at the pace its windows close and open).
    fn content_times(&self) -> (Duration, Duration) {
        let s = |x: f64| Duration::from_secs_f64(x.max(0.0));
        (s(self.motion.close.duration * 0.4), s(self.motion.open.duration * 0.48))
    }

    /// Whether a window's ground is glass for now (`shape`: its frame goes
    /// empty).
    pub(crate) fn bared(&self, id: WindowId) -> bool {
        self.reshaping.get(&id).is_some_and(|r| r.how == Resize::Shape)
    }

    /// The size a window's picture is drawn at.
    fn drawn_size(&self, id: WindowId) -> Option<(f32, f32)> {
        let w = self.windows.get(&id)?;
        if let Some((gw, gh)) = w.toplevel.geometry_size().filter(|g| g.0 > 0 && g.1 > 0) {
            return Some((gw as f32, gh as f32));
        }
        let (x, y) = w.pictures.iter().fold((0.0f32, 0.0f32), |a, p| (a.0.max(p.at.0 + p.size.0), a.1.max(p.at.1 + p.size.1)));
        (x > 0.0 && y > 0.0).then_some((x, y))
    }

    /// A shown window's frame is about to go to size `to`: what it shows
    /// meanwhile made ready. True when its shape waits for its content to
    /// leave.
    pub(crate) fn reshape(&mut self, id: WindowId, to: (f32, f32)) -> bool {
        let how = self.config.config().window.resize;
        if how == Resize::Clip {
            return false;
        }
        let Some(was) = self.drawn_size(id) else { return false };
        let Some(w) = self.windows.get(&id) else { return false };
        let f = w.frame;
        let size = |p| match self.scene.value(f.node, p) {
            Some(Value::Number(n)) => Some(n),
            _ => None,
        };
        let (Some(fw), Some(fh)) = (size(Prop::Width), size(Prop::Height)) else { return false };
        if (fw - to.0).abs() < 1.0 && (fh - to.1).abs() < 1.0 {
            return false;
        }
        // Sent elsewhere before its client drew: still the same old
        // picture, its way starting here.
        if let Some(r) = self.reshaping.get_mut(&id)
            && r.drew.is_none()
            && r.how == how
        {
            (r.from, r.to, r.since) = ((fw, fh), to, Instant::now());
            return false;
        }
        self.reshaped(id);
        let parts = self.windows[&id].pictures.clone();
        let s = &mut self.scene;
        let past = s.create(Kind::Box, Role::None);
        overlay(s, past);
        num(s, past, Prop::OffsetX, 0.0, None);
        num(s, past, Prop::OffsetY, 0.0, None);
        s.append(f.content, past);
        let mut images = Vec::new();
        if how != Resize::Stretch {
            self.surfaces.hold(parts.iter().map(|p| p.key));
            for p in parts {
                let n = s.create(Kind::Image, Role::None);
                overlay(s, n);
                text(s, n, Prop::Src, &format!("genoma:external/{}/{}", p.key, p.opaque as u8));
                s.append(past, n);
                images.push((n, p));
            }
        }
        self.reshaping.insert(id, Reshape { how, past, images, was, from: (fw, fh), to, since: Instant::now(), drew: None, coming: None });
        if how == Resize::Shape {
            self.shade(id);
        }
        how == Resize::Shape
    }

    /// How long windows wait before they go, when one's content is leaving
    /// first: everything beside it goes with it.
    pub(crate) fn shape_waits(&self) -> f64 {
        let (leave, _) = self.content_times();
        self.reshaping
            .values()
            .map(|r| match r.how {
                Resize::Shape => leave,
                Resize::Hold if r.drew.is_none() && r.grows() => WAIT,
                _ => Duration::ZERO,
            }
            .saturating_sub(r.since.elapsed())
            .as_secs_f64())
            .fold(0.0, f64::max)
    }

    /// The window drew: whether at another size than its old picture's.
    pub(crate) fn reshape_drawn(&mut self, id: WindowId) {
        let Some(now) = self.reshaping.contains_key(&id).then(|| self.drawn_size(id)).flatten() else { return };
        let content = self.windows[&id].frame.content;
        let mut waited = false;
        let r = self.reshaping.get_mut(&id).expect("just seen");
        if r.drew.is_none() && ((now.0 - r.was.0).abs() > 0.5 || (now.1 - r.was.1).abs() > 0.5) {
            let f = self.windows[&id].frame.node;
            let size = |p| match self.scene.value(f, p) {
                Some(Value::Number(n)) => n,
                _ => 0.0,
            };
            r.drew = Some(progress(r.from, r.to, (size(Prop::Width), size(Prop::Height))));
            waited = r.how == Resize::Hold && r.grows();
            log::debug!("window {id}: drawn at {}x{} {} ms after its shape set out", now.0, now.1, r.since.elapsed().as_millis());
        }
        // Over the live pictures, one made by this commit too.
        let mut all = self.windows[&id].images.clone();
        all.push(r.past);
        self.scene.set_children(content, &all);
        // Placed as its frame is now: a capture may be drawn before the
        // next frame steps it.
        self.step_reshapes(Instant::now());
        if waited {
            self.arrange();
        }
    }

    /// The old picture let go, the live one as its client draws it.
    pub(crate) fn reshaped(&mut self, id: WindowId) {
        let Some(r) = self.reshaping.remove(&id) else { return };
        self.scene.remove(r.past);
        if !r.images.is_empty() {
            self.surfaces.let_go(&self.renderer, r.images.iter().map(|(_, p)| p.key));
        }
        if let Some(w) = self.windows.get(&id) {
            for (n, p) in w.images.iter().zip(&w.pictures) {
                place(&mut self.scene, *n, p, (1.0, 1.0));
            }
            for n in &w.images {
                num(&mut self.scene, *n, Prop::Opacity, 1.0, None);
            }
        }
        if r.how == Resize::Shape {
            self.shade(id);
        }
    }

    /// Every window on its way to another size as it is now, after the
    /// scene's own step. True while there are any.
    pub(crate) fn step_reshapes(&mut self, now: Instant) -> bool {
        let (leave, enter) = self.content_times();
        let mut done = Vec::new();
        for (id, r) in &mut self.reshaping {
            let Some(w) = self.windows.get(id) else {
                done.push(*id);
                continue;
            };
            let f = w.frame.node;
            let size = |p| match self.scene.value(f, p) {
                Some(Value::Number(n)) => n,
                _ => 0.0,
            };
            let (fw, fh) = (size(Prop::Width), size(Prop::Height));
            let at = progress(r.from, r.to, (fw, fh));
            let there = (fw - r.to.0).abs() < 0.5 && (fh - r.to.1).abs() < 0.5;
            let ready = r.drew.is_some() || now.saturating_duration_since(r.since) > lasting_patience(leave);
            if r.how == Resize::Shape && at > 0.9 && ready && r.coming.is_none() {
                r.coming = Some(now);
            }
            let part = |since: Instant, d: Duration| if d.is_zero() { 1.0 } else { (now.saturating_duration_since(since).as_secs_f32() / d.as_secs_f32()).clamp(0.0, 1.0) };
            let back = r.coming.map_or(0.0, |c| part(c, enter));
            if there && ready && (r.how != Resize::Shape || back >= 1.0) {
                done.push(*id);
                continue;
            }
            let l = look(r.how, r.grows(), at, r.drew, part(r.since, leave), back);
            let s = &mut self.scene;
            num(s, r.past, Prop::Opacity, l.past, None);
            for (n, p) in &r.images {
                place(s, *n, p, if l.stretched { (fw / r.was.0, fh / r.was.1) } else { (1.0, 1.0) });
            }
            // Drawn at its new size, it is its own size where the frame
            // stops: no jump at the end, whatever size the client took.
            let base = if r.drew.is_some() { r.to } else { r.was };
            for (n, p) in w.images.iter().zip(&w.pictures) {
                place(s, *n, p, if l.stretched { (fw / base.0, fh / base.1) } else { (1.0, 1.0) });
                num(s, *n, Prop::Opacity, l.live, None);
            }
        }
        for id in done {
            self.reshaped(id);
        }
        !self.reshaping.is_empty()
    }
}

fn lasting_patience(leave: Duration) -> Duration {
    PATIENCE + leave
}

/// A part of a picture where it sits, stretched by `k`.
fn place(s: &mut genoma_scene::Scene, n: NodeId, p: &crate::surfaces::Part, k: (f32, f32)) {
    num(s, n, Prop::OffsetX, p.at.0 * k.0, None);
    num(s, n, Prop::OffsetY, p.at.1 * k.1, None);
    num(s, n, Prop::Width, p.size.0 * k.0, None);
    num(s, n, Prop::Height, p.size.1 * k.1, None);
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

    /// Held, a window never shows a picture smaller than its frame: the old
    /// one to the end as it shrinks, the new one as soon as it grows.
    #[test]
    fn held_the_larger_picture_is_shown() {
        let l = |grows, at, drew| look(Resize::Hold, grows, at, drew, 0.0, 0.0).past;
        assert_eq!(l(false, 0.8, Some(0.1)), 1.0);
        assert!(l(false, 0.95, Some(0.1)) < 0.5);
        assert_eq!(l(false, 1.0, Some(0.1)), 0.0);
        assert_eq!(l(true, 0.2, Some(0.1)), 0.0);
        assert_eq!(l(true, 0.05, None), 1.0, "not drawn yet");
    }

    #[test]
    fn crossfading_the_old_picture_goes_once_the_new_is_there() {
        let l = |at, drew| look(Resize::Crossfade, true, at, drew, 0.0, 0.0).past;
        assert_eq!(l(0.5, None), 1.0);
        assert_eq!(l(0.5, Some(0.5)), 1.0);
        assert_eq!(l(0.75, Some(0.5)), 0.5);
        assert_eq!(l(1.0, Some(0.5)), 0.0);
    }
}
