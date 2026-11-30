//! No screen: frames are paced as a 60 Hz display would, built and counted
//! but drawn nowhere. What tests run on.

use std::time::{Duration, Instant};

pub struct Headless {
    pub size: (u32, u32),
    interval: Duration,
    wanted: bool,
    next: Option<Instant>,
    /// Frames built since the start.
    pub frames: u64,
}

impl Headless {
    pub fn new(size: (u32, u32)) -> Headless {
        Headless { size, interval: Duration::from_micros(16_667), wanted: true, next: None, frames: 0 }
    }

    pub fn redraw(&mut self) {
        self.wanted = true;
    }

    pub fn idle(&mut self) {
        self.wanted = false;
    }

    pub fn ready(&self, now: Instant) -> bool {
        self.wanted && self.next.is_none_or(|n| now >= n)
    }

    pub fn presented(&mut self, now: Instant) {
        self.wanted = false;
        self.frames += 1;
        self.next = Some(now + self.interval);
    }

    /// Asleep until the next frame is due, and only when one is wanted.
    pub fn timeout(&self, now: Instant) -> Option<Duration> {
        self.wanted.then(|| self.next.map_or(Duration::ZERO, |n| n.saturating_duration_since(now)))
    }
}
