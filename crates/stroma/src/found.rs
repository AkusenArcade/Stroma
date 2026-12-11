//! The pointer found: shaken, or asked for (`find-pointer`), it grows where
//! it is, as far as it is shaken, and goes back to its size a moment after
//! (KWin's shake-cursor is the measure). Drawn at the size it is seen, as
//! the zoom's pointer is (crate::cursor).

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use smithay::reexports::calloop::timer::{TimeoutAction, Timer};

use crate::{App, overview::spring};

/// The movement a shake is seen in.
const LATELY: Duration = Duration::from_secs(1);
/// How many times further than across it the pointer has gone over a
/// stretch of the screen for that to be a shake, and the least stretch,
/// logical units: KWin's.
const SHAKEN: f64 = 4.0;
const STRETCH: f64 = 100.0;
/// How many times its size it grows to at the least shake, and at most.
const GROWS: f64 = 3.0;
const MOST: f64 = 7.0;
/// How long it stays grown once it is shaken no more, or asked for.
const STAYS: Duration = Duration::from_millis(700);
const ASKED: Duration = Duration::from_millis(1500);

/// Held as the size's logarithm, as the zoom is.
#[derive(Default)]
pub struct Found {
    trail: Trail,
    to: f64,
    now: f64,
    velocity: f64,
    last: Option<Instant>,
    /// When it goes back, its timer set.
    until: Option<Instant>,
}

impl Found {
    /// Grown, or on its way there or back.
    pub fn is_on(&self) -> bool {
        self.now > 0.0 || self.to > 0.0
    }

    /// How many times its size it is drawn at.
    pub fn times(&self) -> f64 {
        if self.now > 0.0 { self.now.exp() } else { 1.0 }
    }
}

/// Where the pointer has turned lately, and where it is.
#[derive(Default)]
struct Trail(VecDeque<(Instant, (f64, f64))>);

impl Trail {
    /// The pointer is there: how many times what makes a shake it has been
    /// shaken by, if it has.
    fn moved(&mut self, now: Instant, at: (f64, f64)) -> Option<f64> {
        while self.0.front().is_some_and(|(t, _)| now.duration_since(*t) > LATELY) {
            self.0.pop_front();
        }
        // Going on the way it was: only where it turns is kept.
        let n = self.0.len();
        let goes_on = n >= 2 && {
            let (a, b) = (self.0[n - 2].1, self.0[n - 1].1);
            let same = |before: f64, then: f64| before.abs() <= 1.0 || then.abs() <= 1.0 || before.signum() == then.signum();
            same(b.0 - a.0, at.0 - b.0) && same(b.1 - a.1, at.1 - b.1)
        };
        if goes_on {
            self.0.pop_back();
        }
        self.0.push_back((now, at));
        let (mut lo, mut hi, mut gone) = (at, at, 0.0);
        for (i, (_, p)) in self.0.iter().enumerate() {
            lo = (lo.0.min(p.0), lo.1.min(p.1));
            hi = (hi.0.max(p.0), hi.1.max(p.1));
            if i > 0 {
                let q = self.0[i - 1].1;
                gone += (p.0 - q.0).hypot(p.1 - q.1);
            }
        }
        let across = (hi.0 - lo.0).hypot(hi.1 - lo.1);
        (across >= STRETCH && gone > across * SHAKEN).then(|| gone / across / SHAKEN)
    }
}

impl App {
    /// The pointer moved by hand: grown while it is shaken. Not while it
    /// drags something, nor over a fullscreen window (a game).
    pub(crate) fn pointer_shaken(&mut self, x: f64, y: f64) {
        let busy = self.dragging.is_some() || self.moving.is_some() || self.resizing.is_some() || self.fullscreen_on(self.pointer_head());
        if busy || !self.config.config().accessibility.find_pointer {
            self.found.trail.0.clear();
            return;
        }
        if let Some(by) = self.found.trail.moved(Instant::now(), (x, y)) {
            self.pointer_grown((GROWS * by).min(MOST), STAYS);
        }
    }

    /// Asked for.
    pub(crate) fn find_pointer(&mut self) {
        self.pointer_grown(MOST, ASKED);
    }

    fn pointer_grown(&mut self, times: f64, stays: Duration) {
        let f = &mut self.found;
        if f.to == 0.0 {
            log::debug!("the pointer grown");
        }
        // As far as the hardest shake of them.
        f.to = f.to.max(times.ln());
        let until = Instant::now() + stays;
        // One timer, gone on with while it is shaken.
        if let Some(u) = &mut f.until {
            *u = until.max(*u);
        } else {
            f.until = Some(until);
            let _ = self.server.events.insert_source(Timer::from_deadline(until), |_, _, app: &mut App| {
                match app.found.until {
                    Some(u) if u > Instant::now() => return TimeoutAction::ToInstant(u),
                    _ => app.found.until = None,
                }
                app.found.to = 0.0;
                app.backend.redraw();
                TimeoutAction::Drop
            });
        }
        // The pointer is the frame's to draw meanwhile.
        self.place_cursor();
        self.backend.redraw();
    }

    /// A frame further on its way; whether it still moves.
    pub(crate) fn step_found(&mut self, now: Instant) -> bool {
        let timing = self.motion.moving;
        let f = &mut self.found;
        if f.now == f.to && f.velocity == 0.0 {
            f.last = None;
            return false;
        }
        let dt = f.last.map_or(1.0 / 60.0, |l| now.duration_since(l).as_secs_f64()).min(1.0 / 30.0);
        f.last = Some(now);
        spring(&timing, dt, &mut f.now, &mut f.velocity, f.to);
        if !self.found.is_on() {
            self.cursor_small();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn over(path: impl Iterator<Item = (f64, f64)>, every: Duration) -> Option<f64> {
        let (mut t, mut now) = (Trail::default(), Instant::now());
        let mut most = None;
        for p in path {
            now += every;
            most = t.moved(now, p).or(most);
        }
        most
    }

    /// Back and forth, quickly, is a shake; slowly, or only a little, or
    /// across the screen, is not.
    #[test]
    fn a_shake_is_seen() {
        let shake = |wide: f64| (0..80).map(move |i| (500.0 + wide * ((i as f64 * 0.5).sin()), 300.0));
        assert!(over(shake(150.0), Duration::from_millis(8)).is_some());
        assert!(over(shake(150.0), Duration::from_millis(80)).is_none(), "slowly");
        assert!(over(shake(20.0), Duration::from_millis(8)).is_none(), "a tremor");
        assert!(over((0..80).map(|i| (f64::from(i) * 20.0, 300.0)), Duration::from_millis(8)).is_none(), "across");
    }
}
