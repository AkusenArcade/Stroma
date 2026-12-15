//! No screen: frames are paced as a 60 Hz display would and drawn by
//! Genoma into a texture nobody shows, so what is measured is real drawing.
//! What tests run on.
//!
//! As a screen would, it takes one frame at a time: the next waits until
//! the render thread has finished the last (every head's). A frame that
//! takes longer than one refresh to draw is late. Several heads are paced
//! together, as one refresh.

use std::time::{Duration, Instant};

pub struct Headless {
    /// Its screens, side by side.
    pub sizes: Vec<(u32, u32)>,
    pub interval: Duration,
    wanted: bool,
    next: Option<Instant>,
    /// Heads' frames sent to the render thread and not finished yet.
    in_flight: usize,
    /// Frames built since the start.
    pub frames: u64,
    /// `STROMA_HEADLESS_HDR`: what its screens say of HDR (a panel of
    /// 1000 cd/m² that takes PQ over BT.2020), and the ones in HDR now,
    /// with their SDR white. Only told: frames are drawn as in SDR.
    able: Option<super::edid::Hdr>,
    hdr: std::collections::HashMap<String, f32>,
    /// Its screens are on: powered off they take no frame, as a monitor's.
    powered: bool,
}

impl Headless {
    /// At `hz` refreshes a second (60 unless `STROMA_HEADLESS_HZ` says).
    pub fn new(sizes: Vec<(u32, u32)>, hz: f64) -> Headless {
        let able = std::env::var_os("STROMA_HEADLESS_HDR").map(|_| super::edid::Hdr {
            pq: true,
            bt2020: true,
            max: 1000.0,
            max_average: 400.0,
            min: 0.05,
            primaries: [[0.68, 0.32], [0.265, 0.69], [0.15, 0.06], [0.3127, 0.329]],
        });
        Headless { sizes, interval: Duration::from_secs_f64(1.0 / hz.max(1.0)), wanted: true, next: None, in_flight: 0, frames: 0, able, hdr: std::collections::HashMap::new(), powered: true }
    }

    pub fn hdr_able(&self) -> Option<super::edid::Hdr> {
        self.able
    }

    pub fn want_hdr(&mut self, name: &str, asked: Option<stroma_config::HdrAsked>) {
        match (asked, self.able) {
            (Some(a), Some(_)) => {
                if self.hdr.insert(name.to_owned(), a.sdr_white) != Some(a.sdr_white) {
                    log::info!("{name}: HDR, SDR white at {} cd/m² (headless)", a.sdr_white);
                }
            }
            _ => {
                if self.hdr.remove(name).is_some() {
                    log::info!("{name}: SDR (headless)");
                }
            }
        }
    }

    pub fn hdr_of(&self, name: &str) -> Option<(f32, super::edid::Hdr)> {
        Some((*self.hdr.get(name)?, self.able?))
    }

    pub fn powered(&self) -> bool {
        self.powered
    }

    pub fn power(&mut self, on: bool) {
        if on == self.powered {
            return;
        }
        self.powered = on;
        self.wanted |= on;
        log::info!("monitors powered {} (headless)", if on { "on" } else { "off" });
    }

    /// Nothing is on its screens: off, the last frame done.
    pub fn unseen(&self) -> bool {
        !self.powered && self.in_flight == 0
    }

    pub fn redraw(&mut self) {
        self.wanted = true;
    }

    pub fn idle(&mut self) {
        self.wanted = false;
    }

    pub fn ready(&self, now: Instant) -> bool {
        self.wanted && self.free(now)
    }

    /// The last frame finished and the next due.
    pub fn free(&self, now: Instant) -> bool {
        self.powered && self.in_flight == 0 && self.next.is_none_or(|n| now >= n)
    }

    /// A frame of `heads` heads sent to be drawn.
    pub fn presented(&mut self, now: Instant, heads: usize) {
        self.wanted = false;
        self.in_flight = heads;
        self.frames += 1;
        self.next = Some(now + self.interval);
    }

    /// The render thread finished a head's frame started at `started`:
    /// whether, the last of them, the frame took longer than a refresh.
    pub fn rendered(&mut self, started: Instant) -> bool {
        self.in_flight = self.in_flight.saturating_sub(1);
        self.in_flight == 0 && started.elapsed() > self.interval
    }

    /// Asleep until the next frame is due, and only when one is wanted and
    /// the last is finished (its end wakes the loop by itself).
    pub fn timeout(&self, now: Instant) -> Option<Duration> {
        (self.powered && self.wanted && self.in_flight == 0).then(|| self.next.map_or(Duration::ZERO, |n| n.saturating_duration_since(now)))
    }
}
