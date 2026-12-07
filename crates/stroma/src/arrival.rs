//! Arriving from the greeter (Akusen, 2026-12-02): Stroma and Bioma no
//! longer appear in one cut. A head starts black; once the shell's
//! wallpaper (a background layer) has drawn on it, the wallpaper fades in,
//! slowly and softly; the shell's other surfaces and the windows follow
//! it, softly too, as it settles. A head whose wallpaper does not come
//! (no shell) arrives all at once after a short wait. Only a session's
//! first heads arrive so (`stroma --session` on the screens, or
//! STROMA_ARRIVAL for a test); a monitor plugged in later is just there.
//!
//! Stroma's own figures: this is before any of the shell's motion, whose
//! timing Bioma tells for the windows only (open, close, move).

use std::time::{Duration, Instant};

use crate::App;

/// How long a head waits for its wallpaper before arriving without it.
const WAIT: Duration = Duration::from_secs(3);
/// The wallpaper's fade from black.
const WALLPAPER: Duration = Duration::from_millis(1400);
/// When the rest starts after the wallpaper, as a share of its fade…
const REST_FROM: f32 = 0.7;
/// …and how long the rest takes.
const REST: Duration = Duration::from_millis(600);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Arrival {
    /// Black, until its wallpaper has drawn or the wait ends.
    Waiting(Instant),
    /// Fading in since then.
    Since(Instant),
    /// Shown as it is.
    #[default]
    Done,
}

impl App {
    /// The session's heads start black and arrive (crate::arrival).
    pub(crate) fn begin_arrival(&mut self) {
        let until = Instant::now() + WAIT;
        for h in &mut self.heads {
            h.arrival = Arrival::Waiting(until);
        }
        log::info!("arriving: {} heads wait for their wallpaper", self.heads.len());
        // While they wait nothing is drawn but black: the wallpaper's
        // commit wakes its head, the end of the wait every head.
        let timer = smithay::reexports::calloop::timer::Timer::from_deadline(until);
        let r = self.server.events.insert_source(timer, |_, _, app: &mut App| {
            for h in &mut app.heads {
                h.pending = true;
            }
            app.backend.redraw();
            smithay::reexports::calloop::timer::TimeoutAction::Drop
        });
        if let Err(e) = r {
            log::warn!("arriving: the wait not timed: {e}");
        }
    }

    /// Whether a head is fading in: frames go on until it has arrived.
    pub(crate) fn fading_in(&self) -> bool {
        self.heads.iter().any(|h| matches!(h.arrival, Arrival::Since(_)))
    }

    /// How far a head has arrived now: (its wallpaper, the rest), 0 to 1;
    /// a waiting head starts once its wallpaper has drawn.
    pub(crate) fn arrival(&mut self, head: usize, now: Instant) -> (f32, f32) {
        let state = self.heads[head].arrival;
        let since = match state {
            Arrival::Done => return (1.0, 1.0),
            Arrival::Since(t) => t,
            Arrival::Waiting(until) => {
                let drawn = self.wallpaper_drawn(head);
                if !drawn && now < until {
                    return (0.0, 0.0);
                }
                if !drawn {
                    // No shell: nothing to fade in from black. Arrived, as
                    // after a fade already over: one more frame is wanted,
                    // in which what was held (a window opening) goes on.
                    log::info!("{}: no wallpaper came, shown as it is", self.heads[head].name);
                    self.heads[head].arrival = Arrival::Since(now.checked_sub(WALLPAPER + REST).unwrap_or(now));
                    return (1.0, 1.0);
                }
                log::info!("{}: wallpaper drawn, arriving", self.heads[head].name);
                self.heads[head].arrival = Arrival::Since(now);
                now
            }
        };
        let t = now.duration_since(since).as_secs_f32();
        let wall = (t / WALLPAPER.as_secs_f32()).clamp(0.0, 1.0);
        let rest = ((t - WALLPAPER.as_secs_f32() * REST_FROM) / REST.as_secs_f32()).clamp(0.0, 1.0);
        if wall >= 1.0 && rest >= 1.0 {
            self.heads[head].arrival = Arrival::Done;
        }
        // The wallpaper soft at both ends, the rest settling.
        (wall * wall * (3.0 - 2.0 * wall), 1.0 - (1.0 - rest).powi(3))
    }

    /// Whether a background layer on the head has drawn something.
    fn wallpaper_drawn(&self, head: usize) -> bool {
        use smithay::{desktop::layer_map_for_output, reexports::wayland_server::Resource, wayland::shell::wlr_layer::Layer};
        let map = layer_map_for_output(&self.heads[head].output);
        map.layers_on(Layer::Background).any(|l| {
            let id = l.wl_surface().id();
            self.scene_protocol.shown.contains_key(&id) || self.layer_parts.get(&id).is_some_and(|p| !p.is_empty())
        })
    }
}
