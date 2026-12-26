//! The pointer lit for who is watching a screen shown (Akusen 2026-12-26: a
//! presenter's pointer, for his videos): a disc in the theme's primary under
//! it, and a wave where a button is pressed (`toggle-pointer-halo`).
//!
//! Drawn with the frame, not with the pointer: whatever takes the screen's
//! picture, with the pointer or without, has it. The pointer is the frame's
//! too meanwhile, so the two move as one. Gone where a client hides the
//! pointer (a game), and while locked.

use std::{sync::Arc, time::Instant};

use genoma_render::{DrawList, Image, Rect};
use smithay::input::pointer::CursorImageStatus;

use crate::{App, overview::spring};

/// The disc's radius, logical units, and held down, how much of it.
const RADIUS: f64 = 30.0;
const HELD: f64 = 0.8;
/// How far a wave goes, in radii, and how long it takes, in the opening of
/// windows.
const WAVE: f64 = 2.2;
const LASTS: f64 = 2.0;
/// The textures' side, in radii: the edge's line has room.
const SIDE: f64 = 2.2;

#[derive(Default)]
pub struct Halo {
    on: bool,
    /// How much of its size it is drawn at, on its way to `to`.
    now: f64,
    velocity: f64,
    last: Option<Instant>,
    held: bool,
    /// Where a button was pressed, and when.
    waves: Vec<((f64, f64), Instant)>,
    /// The disc and the wave as drawn last, and what for: the colour and
    /// the pixels a side.
    disc: Option<Drawn>,
    wave: Option<Drawn>,
}

struct Drawn {
    of: ([u8; 3], u32),
    pixels: Arc<Vec<u8>>,
}

impl Halo {
    /// Shown, or on its way there or back.
    pub fn is_on(&self) -> bool {
        self.on || self.now > 0.0 || !self.waves.is_empty()
    }

    fn to(&self) -> f64 {
        match (self.on, self.held) {
            (false, _) => 0.0,
            (true, true) => HELD,
            (true, false) => 1.0,
        }
    }
}

/// How far a wave has come, 0 to 1 and slowing, `lasts` seconds long: none
/// once it is over.
fn wave_at(since: Instant, now: Instant, lasts: f64) -> Option<f64> {
    let t = now.saturating_duration_since(since).as_secs_f64() / lasts.max(1e-6);
    (t < 1.0).then(|| 1.0 - (1.0 - t).powi(3))
}

/// A ring in a square, filled or not, premultiplied: a dark line outside the
/// light one, to be seen over anything.
fn ring([r, g, b]: [u8; 3], side: u32, filled: bool) -> Vec<u8> {
    use genoma_scene::resvg::{self, tiny_skia, usvg};
    let fill = if filled { 0.26 } else { 0.0 };
    // The radius is 100 here.
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="-{h} -{h} {s} {s}"><circle r="100" fill="rgb({r},{g},{b})" fill-opacity="{fill}"/><circle r="101" fill="none" stroke="#000" stroke-opacity="0.35" stroke-width="10"/><circle r="100" fill="none" stroke="rgb({r},{g},{b})" stroke-width="6"/></svg>"##,
        h = SIDE * 50.0,
        s = SIDE * 100.0,
    );
    let Some(mut map) = tiny_skia::Pixmap::new(side, side) else { return Vec::new() };
    match usvg::Tree::from_data(svg.as_bytes(), &usvg::Options::default()) {
        Ok(tree) => {
            let k = side as f32 / tree.size().width();
            resvg::render(&tree, tiny_skia::Transform::from_scale(k, k), &mut map.as_mut());
        }
        Err(e) => log::error!("the pointer's halo: {e}"),
    }
    map.take()
}

/// A drawing kept until its colour or size is another.
fn kept(slot: &mut Option<Drawn>, colour: [u8; 3], side: u32, filled: bool) -> (u64, Arc<Vec<u8>>) {
    if slot.as_ref().is_none_or(|d| d.of != (colour, side)) {
        *slot = Some(Drawn { of: (colour, side), pixels: Arc::new(ring(colour, side, filled)) });
    }
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    ("stroma halo", colour, side, filled).hash(&mut h);
    (h.finish() | (1 << 62), slot.as_ref().map(|d| d.pixels.clone()).unwrap_or_default())
}

impl App {
    pub(crate) fn toggle_halo(&mut self) {
        self.halo.on = !self.halo.on;
        self.halo.held = false;
        log::info!("the pointer's halo {}", if self.halo.on { "shown" } else { "no longer shown" });
        self.place_cursor();
        self.layers_dirty = true;
        self.backend.redraw();
    }

    /// Whether it is shown, for the event stream.
    pub(crate) fn halo_shown(&self) -> bool {
        self.halo.on
    }

    /// A button pressed or let go: a wave from where it was pressed, the
    /// disc smaller while it is held.
    pub(crate) fn halo_button(&mut self, pressed: bool) {
        // Let go, even locked meanwhile: never held for good.
        if !self.halo.on || (pressed && self.lock.is_locked()) {
            return;
        }
        self.halo.held = pressed;
        if pressed && self.motion.open.duration > 0.0 {
            self.halo.waves.push((self.pointer, Instant::now()));
        }
        self.layers_dirty = true;
        self.backend.redraw();
    }

    /// A frame further on its way; whether anything of it still moves.
    pub(crate) fn step_halo(&mut self, now: Instant) -> bool {
        if !self.halo.is_on() {
            return false;
        }
        let (timing, lasts) = (self.motion.moving, self.motion.open.duration * LASTS);
        let h = &mut self.halo;
        let waves = h.waves.len();
        h.waves.retain(|(_, since)| wave_at(*since, now, lasts).is_some());
        let mut moving = waves > 0;
        let to = h.to();
        if h.now == to && h.velocity == 0.0 {
            h.last = None;
        } else {
            let dt = h.last.map_or(1.0 / 60.0, |l| now.duration_since(l).as_secs_f64()).min(1.0 / 30.0);
            h.last = Some(now);
            spring(&timing, dt, &mut h.now, &mut h.velocity, to);
            moving = true;
        }
        if moving {
            self.layers_dirty = true;
        }
        if !self.halo.is_on() {
            self.halo.disc = None;
            self.halo.wave = None;
            // The pointer back on its plane.
            self.place_cursor();
        }
        moving
    }

    /// Under the pointer, over all the rest, in a head's logical units.
    pub(crate) fn draw_halo(&mut self, list: &mut DrawList, head: usize) {
        if !self.halo.is_on() || matches!(self.cursor.shown(), CursorImageStatus::Hidden) {
            return;
        }
        let (now, lasts) = (Instant::now(), self.motion.open.duration * LASTS);
        let at = self.pointer_position();
        let h = &self.heads[head];
        let (scale, size) = (h.scale, h.size);
        let place = |(x, y): (f64, f64)| h.local(x, y);
        // What is drawn: where, how large a radius, how much of it.
        let mut rings: Vec<((f64, f64), f64, f32, bool)> =
            self.halo.waves.iter().filter_map(|(p, since)| wave_at(*since, now, lasts).map(|t| (place(*p), RADIUS * (HELD + (WAVE - HELD) * t), 1.0 - t as f32, false))).collect();
        rings.push((place(at), RADIUS * self.halo.now, self.halo.now.clamp(0.0, 1.0) as f32, true));
        let colour = [0, 1, 2].map(|i| (self.look.tint[i].clamp(0.0, 1.0) * 255.0).round() as u8);
        let mut split = false;
        for ((x, y), radius, alpha, filled) in rings {
            let half = radius * SIDE / 2.0;
            // On another head, or nothing left of it.
            if alpha <= 0.0 || half < 0.5 || x + half < 0.0 || y + half < 0.0 || x - half > f64::from(size.0) || y - half > f64::from(size.1) {
                continue;
            }
            let most = RADIUS * if filled { 1.0 } else { WAVE };
            let side = ((most * SIDE * scale).ceil() as u32).max(1);
            let slot = if filled { &mut self.halo.disc } else { &mut self.halo.wave };
            let (key, pixels) = kept(slot, colour, side, filled);
            if !std::mem::replace(&mut split, true) {
                list.split();
            }
            list.push_image(Image {
                key,
                pixels,
                width: side,
                height: side,
                origin: [(x - half) as f32, (y - half) as f32],
                size: [(half * 2.0) as f32; 2],
                uv: [0.0, 0.0, 1.0, 1.0],
                radius: 0.0,
                alpha,
                clip: Rect::NO_CLIP,
                fade: [0.0; 4],
                transform: Rect::IDENTITY,
                filter: Image::NO_FILTER,
                mask: None,
                blend: 0,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_wave_slows_and_ends() {
        let t = Instant::now();
        let at = |ms: u64| wave_at(t, t + Duration::from_millis(ms), 0.5);
        assert_eq!(at(0), Some(0.0));
        assert!(at(250).unwrap() > 0.8);
        assert_eq!(at(500), None);
        assert_eq!(wave_at(t, t, 0.0).map(|_| ()), Some(()), "no time at all: gone at the next look");
    }

    #[test]
    fn the_disc_is_the_colour_and_lets_what_is_under_through() {
        let side = 132;
        let at = |p: &[u8], x: u32, y: u32| -> [u8; 4] { p[((y * side + x) * 4) as usize..][..4].try_into().unwrap() };
        let disc = ring([200, 100, 50], side, true);
        let middle = at(&disc, side / 2, side / 2);
        assert!(middle[3] > 50 && middle[3] < 80, "{middle:?}");
        // Its line, 60 from the middle, whole.
        assert!(at(&disc, side / 2 + 60, side / 2)[3] > 200);
        assert_eq!(at(&disc, 1, 1)[3], 0);
        assert_eq!(at(&ring([200, 100, 50], side, false), side / 2, side / 2)[3], 0, "a wave is empty");
    }
}
