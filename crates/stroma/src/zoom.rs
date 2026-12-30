//! The screen zoomed (KWin's zoom is the measure): the frame composed as
//! ever, at its own size, and only a part of it shown, grown to fill the
//! screen (Genoma's `DrawList::part`). The part goes with the pointer in
//! proportion: with it in a corner the corner is seen, and it is drawn
//! where it would be without the zoom, so what it points at is what is
//! under it and nothing about input changes. Each monitor has its own, the
//! pointer's is the one the actions change; one the pointer leaves stays
//! where it was left.
//!
//! What the monitor shows is zoomed, and so is its cast (OBS); a
//! screenshot is of the desktop, not of the zoom.

use std::time::Instant;

use genoma_render::DrawList;

use crate::{App, overview::spring};

/// How much a notch of the wheel, or a key, zooms: KWin's.
const NOTCH: f64 = 1.2;
/// As far as it goes: a pixel is a square of twenty.
const MOST: f64 = 20.0;
/// What `toggle-zoom` zooms to before anything else has been chosen.
const FIRST: f64 = 2.0;

/// A monitor's zoom. Held as its logarithm, which is how a zoom looks even:
/// from 1 to 2 as from 2 to 4.
pub struct Zoom {
    to: f64,
    now: f64,
    velocity: f64,
    last: Option<Instant>,
    /// How far it was zoomed the last time, for the toggle.
    before: f64,
    /// Where the pointer was on the monitor, last it was, in parts of its
    /// size.
    at: (f64, f64),
    /// Under fingers pinching (crate::gestures): it keeps up with them.
    pub(crate) held: bool,
}

impl Default for Zoom {
    fn default() -> Zoom {
        Zoom { to: 0.0, now: 0.0, velocity: 0.0, last: None, before: FIRST.ln(), at: (0.5, 0.5), held: false }
    }
}

impl Zoom {
    /// How many times larger it is going to be shown.
    pub fn target(&self) -> f64 {
        self.to.exp()
    }

    /// Zoomed, or on its way in or out.
    pub fn is_on(&self) -> bool {
        self.now > 0.0 || self.to > 0.0
    }

    fn aim(&mut self, times: f64) {
        // Back down to within a hair of the whole is the whole.
        let times = if times < 1.01 { 1.0 } else { times.min(MOST) };
        self.to = times.ln();
        if self.to > 0.0 {
            self.before = self.to;
        }
    }

    /// The part of the monitor shown: x0, y0, x1, y1, in parts of its size.
    /// None when that is all of it.
    fn part(&self) -> Option<[f64; 4]> {
        if self.now <= 0.0 {
            return None;
        }
        let side = (-self.now).exp();
        let (x, y) = (self.at.0 * (1.0 - side), self.at.1 * (1.0 - side));
        Some([x, y, x + side, y + side])
    }
}

impl App {
    /// The pointer's monitor zoomed by so many notches (negative: out).
    pub(crate) fn zoom_by(&mut self, notches: i32) {
        let head = self.pointer_head();
        let to = self.heads[head].zoom.target() * NOTCH.powi(notches);
        self.zoom_to(head, to);
    }

    /// A monitor shown so many times larger; 1 is out.
    pub(crate) fn zoom_to(&mut self, head: usize, times: f64) {
        self.heads[head].zoom.aim(times);
        // The pointer is the frame's to draw while zoomed, grown with it.
        self.place_cursor();
        self.backend.redraw();
    }

    /// Out when zoomed, else as far in as the last time.
    pub(crate) fn toggle_zoom(&mut self) {
        let head = self.pointer_head();
        let z = &self.heads[head].zoom;
        let to = if z.to > 0.0 { 1.0 } else { z.before.exp() };
        self.zoom_to(head, to);
    }

    /// The zooms a frame further on their way; whether any still moves.
    pub(crate) fn step_zoom(&mut self, now: Instant) -> bool {
        let timing = self.motion.moving;
        let mut moving = false;
        let mut out = false;
        for h in &mut self.heads {
            let z = &mut h.zoom;
            if z.now == z.to && z.velocity == 0.0 {
                z.last = None;
                continue;
            }
            let dt = z.last.map_or(1.0 / 60.0, |l| now.duration_since(l).as_secs_f64()).min(1.0 / 30.0);
            z.last = Some(now);
            let timing = if z.held { crate::gestures::FOLLOW } else { timing };
            spring(&timing, dt, &mut z.now, &mut z.velocity, z.to);
            moving = true;
            out |= !z.is_on();
        }
        // Out: the pointer back on its plane.
        if out {
            self.cursor_small();
        }
        moving
    }

    /// A head's frame as its monitor shows it: the part its zoom shows,
    /// the pointer and the ramps over it, at the screen's own pixels.
    pub(crate) fn seen(&mut self, head: usize, cursor: bool) -> DrawList {
        if !self.heads[head].zoom.is_on() {
            return self.composed(head, cursor);
        }
        let mut list = self.seen_bare(head, cursor);
        self.ramps_above(&mut list, head);
        list
    }

    /// `seen` without the ramps: what a cast of the monitor shows.
    pub(crate) fn seen_bare(&mut self, head: usize, cursor: bool) -> DrawList {
        let scale = self.heads[head].scale as f32;
        let Some(part) = self.zoom_part(head) else { return self.composed_logical(head, cursor, false).scaled(scale) };
        let mut list = self.composed_logical(head, false, false).scaled(scale);
        list.part = Some(part);
        if cursor {
            list.above = self.cursor_above(head, part);
        }
        list
    }

    /// The ramps over a frame rather than in it: over what a zoom has
    /// grown, and what casts copy is without them.
    pub(crate) fn ramps_above(&mut self, list: &mut DrawList, head: usize) {
        let mut ramps = DrawList::default();
        self.draw_gamma(&mut ramps, head);
        if ramps.images.is_empty() {
            return;
        }
        list.above.append(&mut ramps.scaled(self.heads[head].scale as f32).images);
        list.part.get_or_insert([0.0, 0.0, 1.0, 1.0]);
    }

    /// The part of a monitor its frame shows, the pointer's place on it
    /// taken first.
    pub(crate) fn zoom_part(&mut self, head: usize) -> Option<[f32; 4]> {
        if !self.heads[head].zoom.is_on() {
            return None;
        }
        if self.pointer_head() == head {
            let (x, y) = self.pointer_position();
            let h = &mut self.heads[head];
            let (x, y) = h.local(x, y);
            h.zoom.at = ((x / f64::from(h.size.0)).clamp(0.0, 1.0), (y / f64::from(h.size.1)).clamp(0.0, 1.0));
        }
        self.heads[head].zoom.part().map(|p| p.map(|v| v as f32))
    }

    /// A finger's place on the screen, as the place in the layout it
    /// touches: what the zoom shows there.
    pub(crate) fn touched_at(&self, x: f64, y: f64) -> (f64, f64) {
        let h = &self.heads[self.head_at(x, y)];
        let Some([x0, y0, x1, y1]) = h.zoom.part() else { return (x, y) };
        let (w, ht) = (f64::from(h.size.0), f64::from(h.size.1));
        let (lx, ly) = h.local(x, y);
        (f64::from(h.at.0) + (x0 + lx / w * (x1 - x0)) * w, f64::from(h.at.1) + (y0 + ly / ht * (y1 - y0)) * ht)
    }

    /// The monitors zoomed, for the event stream.
    pub(crate) fn zoom_records(&self) -> Vec<stroma_ipc::Zoomed> {
        self.heads.iter().filter(|h| h.zoom.to > 0.0).map(|h| stroma_ipc::Zoomed { monitor: h.name.clone(), percent: (h.zoom.target() * 100.0).round() as u32 }).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pointer_is_drawn_where_it_is() {
        for at in [(0.0, 0.0), (0.3, 0.8), (1.0, 1.0)] {
            let mut z = Zoom { at, ..Zoom::default() };
            assert_eq!(z.part(), None);
            z.aim(4.0);
            z.now = z.to;
            let [x0, y0, x1, y1] = z.part().unwrap();
            assert!(x0 >= 0.0 && y0 >= 0.0 && x1 <= 1.0 + 1e-9 && y1 <= 1.0 + 1e-9);
            assert!(((x1 - x0) - 0.25).abs() < 1e-9 && ((y1 - y0) - 0.25).abs() < 1e-9);
            assert!(((at.0 - x0) / (x1 - x0) - at.0).abs() < 1e-9 && ((at.1 - y0) / (y1 - y0) - at.1).abs() < 1e-9);
        }
    }

    #[test]
    fn it_stays_between_the_whole_and_the_most() {
        let mut z = Zoom::default();
        z.aim(1000.0);
        assert!((z.target() - MOST).abs() < 1e-9);
        z.aim(0.2);
        assert_eq!(z.target(), 1.0);
        assert!((z.before.exp() - MOST).abs() < 1e-9);
    }
}
