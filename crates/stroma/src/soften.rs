//! The windows out of focus behind the shell (Akusen, 2026-12-12; plan.md
//! phase 5): while a cell of the shell's stands open over a monitor, its
//! windows blur a little, as Bioma's organisms do behind it, without
//! stepping back. The shell says how far for each monitor (`soften` in
//! stroma-scene-v1) and Stroma goes there on the shell's `soften` timing,
//! so the blur comes and goes with the cell. Each window on the monitor is
//! frosted over itself, its own corners kept; what is not a window (the
//! wallpaper, the organisms, the shell) stays as it is. A monitor showing a
//! fullscreen window is left as it is: the shell's cells are under it
//! there, and a game is not softened.

use std::collections::HashMap;
use std::time::Instant;

use genoma_render::{DrawList, Image};

use crate::{App, overview::spring};

/// As far as a shell may take them: past it, a window is only a colour.
const MOST: f64 = 32.0;
/// Less is not seen, and not drawn.
const LEAST: f64 = 0.05;

/// Every monitor's, by its name.
#[derive(Default)]
pub struct Soften {
    by_output: HashMap<String, Blur>,
    last: Option<Instant>,
    /// How far the shell softens them behind its cells, the last time it
    /// said some: the switcher softens them as far (crate::switcher).
    chosen: Option<f64>,
}

/// One monitor's: where the shell would have it, where it is, how fast it
/// goes. Logical units.
#[derive(Clone, Copy, Default)]
struct Blur {
    to: f64,
    now: f64,
    velocity: f64,
}

impl App {
    /// What the shell said for a monitor.
    pub fn soften_told(&mut self, output: String, blur: f64) {
        let to = if blur.is_finite() { blur.clamp(0.0, MOST) } else { 0.0 };
        if to > 0.0 {
            self.soften.chosen = Some(to);
        }
        let b = self.soften.by_output.entry(output).or_default();
        if b.to != to {
            log::debug!("soften: {to:.1}");
            b.to = to;
            self.backend.redraw();
        }
    }

    /// The monitors' blurs a step on: whether any still moves.
    pub(crate) fn step_soften(&mut self, now: Instant) -> bool {
        let timing = self.motion.soften;
        // The switcher shown over a monitor softens its windows as a
        // shell's cell does (Akusen, 2026-12-18), as far as the shell
        // chose for its cells.
        let switcher = self.switcher_softens().map(|(name, own)| (name, self.soften.chosen.unwrap_or(own)));
        let s = &mut self.soften;
        if let Some((name, _)) = &switcher {
            s.by_output.entry(name.clone()).or_default();
        }
        let aim = |name: &String, b: &Blur| match &switcher {
            Some((n, by)) if n == name => b.to.max(by.clamp(0.0, MOST)),
            _ => b.to,
        };
        if s.by_output.iter().all(|(n, b)| b.now == aim(n, b) && b.velocity == 0.0) {
            s.last = None;
            return false;
        }
        let dt = s.last.map_or(1.0 / 60.0, |l| now.duration_since(l).as_secs_f64()).min(1.0 / 30.0);
        s.last = Some(now);
        for (n, b) in s.by_output.iter_mut() {
            let to = aim(n, b);
            spring(&timing, dt, &mut b.now, &mut b.velocity, to);
            // A spring carried past none would ask for a blur below it.
            if b.now < 0.0 && to == 0.0 {
                (b.now, b.velocity) = (0.0, 0.0);
            }
        }
        true
    }

    /// How far out of focus a head's windows are now, logical units.
    pub(crate) fn softened(&self, head: usize) -> f32 {
        let b = self.soften.by_output.get(&self.heads[head].name).map_or(0.0, |b| b.now);
        if b < LEAST { 0.0 } else { b as f32 }
    }

    /// Each window on a head frosted over itself, after the windows and
    /// before the shell's layers over them.
    pub(crate) fn draw_soften(&self, list: &mut DrawList, head: usize) {
        let sigma = self.softened(head);
        if sigma <= 0.0 || std::env::var_os("STROMA_NO_GLASS").is_some() {
            return;
        }
        let (w, h) = (self.heads[head].size.0 as f32, self.heads[head].size.1 as f32);
        let o = self.heads[head].origin;
        let mut any = false;
        for (id, win) in &self.windows {
            if !win.mapped || self.head_of_window(*id) != head {
                continue;
            }
            let Some(e) = self.scene.extent(win.frame.node) else { continue };
            let r = [e[0] - o.0, e[1] - o.1, e[2], e[3]];
            if r[0] >= w || r[1] >= h || r[0] + r[2] <= 0.0 || r[1] + r[3] <= 0.0 {
                continue;
            }
            if !any {
                list.split();
                any = true;
            }
            crate::glass::backdrop(list, [w, h], r, self.look.radius, sigma, Image::NO_FILTER, 0x0505_0000_0000 | id);
        }
        if any {
            list.split();
        }
    }
}
