//! No screen: frames are paced as a 60 Hz display would and drawn by
//! Genoma into a texture nobody shows, so what is measured is real drawing.
//! What tests run on.
//!
//! As a screen would, it takes one frame at a time: the next waits until
//! the render thread has finished the last. A frame that takes longer than
//! one refresh to draw is late.

use std::time::{Duration, Instant};

pub struct Headless {
    pub size: (u32, u32),
    pub interval: Duration,
    wanted: bool,
    next: Option<Instant>,
    /// A frame sent to the render thread and not finished yet.
    in_flight: bool,
    /// Frames built since the start.
    pub frames: u64,
}

impl Headless {
    /// At `hz` refreshes a second (60 unless `STROMA_HEADLESS_HZ` says).
    pub fn new(size: (u32, u32), hz: f64) -> Headless {
        Headless { size, interval: Duration::from_secs_f64(1.0 / hz.max(1.0)), wanted: true, next: None, in_flight: false, frames: 0 }
    }

    pub fn redraw(&mut self) {
        self.wanted = true;
    }

    pub fn idle(&mut self) {
        self.wanted = false;
    }

    pub fn ready(&self, now: Instant) -> bool {
        self.wanted && !self.in_flight && self.next.is_none_or(|n| now >= n)
    }

    pub fn presented(&mut self, now: Instant) {
        self.wanted = false;
        self.in_flight = true;
        self.frames += 1;
        self.next = Some(now + self.interval);
    }

    /// The render thread finished the frame started at `started`: whether
    /// it took longer than a refresh.
    pub fn rendered(&mut self, started: Instant) -> bool {
        self.in_flight = false;
        started.elapsed() > self.interval
    }

    /// Asleep until the next frame is due, and only when one is wanted and
    /// the last is finished (its end wakes the loop by itself).
    pub fn timeout(&self, now: Instant) -> Option<Duration> {
        (self.wanted && !self.in_flight).then(|| self.next.map_or(Duration::ZERO, |n| n.saturating_duration_since(now)))
    }
}
