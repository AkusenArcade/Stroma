//! Mirroring: a monitor that shows what another shows (a projector, a
//! television, a talk). It is no part of the layout while it does: its
//! windows go to the monitors left, as when it is switched off, programs
//! no longer see it, and the pointer does not cross to it; but it stays
//! lit, at its own mode, and draws the other's frame.
//!
//! The frame is drawn again for it rather than copied: at its own pixels,
//! so text stays sharp on a larger panel, in SDR whatever the other is in,
//! at its own refresh, turned as it stands. Whole, never cropped: where
//! the two have other proportions, black fills the rest.
//!
//! Which monitor mirrors which is the config's (`[[monitor]] mirror`), or
//! asked now (`mirror-monitors on`: every other monitor shows the one in
//! use), until asked otherwise, in the config too, or the monitor shown is
//! unplugged. Where the config mirrors, off and on are of its mirrors.

use std::sync::Arc;

use genoma_render::{DrawList, Image, Rect, SurfaceId};

use crate::{
    App,
    backend::Backend,
    heads::{HeadSpec, transform_of, turn_of, turned, upright_point},
};

/// What `mirror-monitors` asked, over the config.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Now {
    /// Every other monitor shows this one.
    All(String),
    /// None mirrors.
    None,
}

pub struct Mirror {
    pub spec: HeadSpec,
    /// The monitor it shows.
    pub of: String,
    target: SurfaceId,
    /// What it shows changed and it has not drawn it yet.
    pub pending: bool,
    mode_asked: Option<Option<stroma_config::ModeAsked>>,
}

#[derive(Default)]
pub struct Mirrors {
    pub now: Option<Now>,
    pub all: Vec<Mirror>,
}

/// A picture of `of` pixels, whole and as large as it goes, in the middle
/// of `on`: its corner, and how much larger it is.
fn fitted(of: (u32, u32), on: (u32, u32)) -> ([f64; 2], f64) {
    let of = (f64::from(of.0.max(1)), f64::from(of.1.max(1)));
    let on = (f64::from(on.0), f64::from(on.1));
    let times = (on.0 / of.0).min(on.1 / of.1);
    ([((on.0 - of.0 * times) / 2.0).round(), ((on.1 - of.1 * times) / 2.0).round()], times)
}

/// One axis of a zoomed screen mirrored: the part of the mirror to show
/// (from, how much), so the middle of what the screen shows is in the
/// middle of the mirror, or as near as its edges let it. `from`..`to`: the
/// part the screen shows; `at`, `size`: where the picture lies on the
/// mirror, as fractions of it.
fn zoomed(from: f64, to: f64, at: f64, size: f64) -> (f64, f64) {
    let much = (to - from).clamp(1e-3, 1.0);
    let middle = at + (from + to) / 2.0 * size;
    ((middle - much / 2.0).clamp(0.0, 1.0 - much), much)
}

/// One colour over `[x, y, w, h]`.
fn flat(rgb: [u8; 3], [x, y, w, h]: [f32; 4], blend: u8) -> Image {
    Image {
        key: 0x004d_4952_0000_0000 | (u64::from(rgb[0]) << 16) | (u64::from(rgb[1]) << 8) | u64::from(rgb[2]),
        pixels: Arc::new(vec![rgb[0], rgb[1], rgb[2], 255]),
        width: 1,
        height: 1,
        origin: [x, y],
        size: [w, h],
        uv: [0.0, 0.0, 1.0, 1.0],
        radius: 0.0,
        alpha: 1.0,
        clip: Rect::NO_CLIP,
        fade: [0.0; 4],
        transform: Rect::IDENTITY,
        filter: Image::NO_FILTER,
        mask: None,
        blend,
    }
}

impl App {
    /// Plugged in and on. A head alone does not say so: the last one is kept
    /// while no monitor is there, and a projector plugged in then would show
    /// a monitor that draws nothing.
    fn is_connected(&self, name: &str) -> bool {
        if let Backend::Tty(t) = &self.backend
            && !t.screens().iter().any(|s| s.name == name)
        {
            return false;
        }
        self.heads.iter().any(|h| h.name == name) || self.mirrors.all.iter().any(|m| m.spec.name == name)
    }

    /// The monitor `name` is asked to show, whether it can or not.
    fn mirror_asked(&self, name: &str) -> Option<String> {
        let of = match &self.mirrors.now {
            Some(Now::None) => None,
            Some(Now::All(of)) => Some(of.clone()),
            None => self.config.config().monitors.iter().find(|m| m.name == name).and_then(|m| m.mirror.clone()),
        };
        of.filter(|of| of != name && !of.is_empty())
    }

    /// Each monitor's mirror as the config has it.
    pub(crate) fn mirrors_asked(&self) -> Vec<(String, String)> {
        self.config.config().monitors.iter().filter_map(|m| Some((m.name.clone(), m.mirror.clone().filter(|of| !of.is_empty())?))).collect()
    }

    /// The monitor `name` is to show now: plugged in, on, and showing its
    /// own picture itself.
    pub(crate) fn mirror_wanted(&self, name: &str) -> Option<String> {
        self.mirror_asked(name).filter(|of| self.is_connected(of) && self.mirror_asked(of).is_none_or(|o| !self.is_connected(&o)))
    }

    pub(crate) fn is_mirror(&self, name: &str) -> bool {
        self.mirrors.all.iter().any(|m| m.spec.name == name)
    }

    /// The names of the monitors that show `name`'s picture.
    pub(crate) fn mirrored_on(&self, name: &str) -> Vec<String> {
        self.mirrors.all.iter().filter(|m| m.of == name).map(|m| m.spec.name.clone()).collect()
    }

    /// `mirror-monitors`: on, off, or the other way (None).
    pub(crate) fn mirror_monitors(&mut self, on: Option<bool>) {
        let on = on.unwrap_or(self.mirrors.all.is_empty());
        let config_has = !self.mirrors_asked().is_empty();
        // The config's own mirrors, switched off before, come back first.
        if on && self.mirrors.now == Some(Now::None) {
            self.mirrors.now = None;
            self.apply_mirrors();
            if !self.mirrors.all.is_empty() {
                return;
            }
        }
        self.mirrors.now = if on {
            let used = self.space.active_monitor();
            let Some(h) = self.heads.iter().find(|h| Some(h.monitor) == used).or(self.heads.first()) else { return };
            Some(Now::All(h.name.clone()))
        } else {
            config_has.then_some(Now::None)
        };
        self.apply_mirrors();
    }

    /// A monitor starts to mirror: it is no head (any more).
    pub(crate) fn begin_mirror(&mut self, spec: HeadSpec, of: String) {
        log::info!("{} mirrors {of}", spec.name);
        let target = self.next_target;
        self.next_target += 1;
        self.renderer.offscreen(target);
        // SDR, at its own fixed refresh, no pointer of its own.
        self.backend.want_hdr(&spec.name, None);
        if let Backend::Tty(t) = &mut self.backend {
            t.want_vrr(&spec.name, false);
            t.hide_cursor(&spec.name);
        }
        self.mirrors.all.push(Mirror { spec, of, target, pending: true, mode_asked: None });
        self.backend.redraw();
    }

    /// A mirror let go: what it is, for the caller to make a head of or not.
    pub(crate) fn end_mirror(&mut self, name: &str) -> Option<HeadSpec> {
        let i = self.mirrors.all.iter().position(|m| m.spec.name == name)?;
        let m = self.mirrors.all.remove(i);
        self.renderer.destroy_target(m.target);
        log::info!("{name} no longer mirrors {}", m.of);
        Some(m.spec)
    }

    /// Before `name` goes: the monitors that show it are their own again.
    pub(crate) fn mirrors_lose(&mut self, name: &str) {
        for n in self.mirrored_on(name) {
            if let Some(spec) = self.end_mirror(&n) {
                self.add_head(spec);
            }
        }
        // Plugged in again, it starts from the config.
        if self.mirrors.now == Some(Now::All(name.to_owned())) {
            self.mirrors.now = None;
        }
    }

    /// Every monitor mirroring, or not, as is asked now.
    pub(crate) fn apply_mirrors(&mut self) {
        // Those that end first: one of them may be what another shows next.
        let names: Vec<String> = self.mirrors.all.iter().map(|m| m.spec.name.clone()).collect();
        for name in names {
            match self.mirror_wanted(&name) {
                None => {
                    if let Some(spec) = self.end_mirror(&name) {
                        self.add_head(spec);
                    }
                }
                Some(of) => {
                    if let Some(m) = self.mirrors.all.iter_mut().find(|m| m.spec.name == name)
                        && m.of != of
                    {
                        log::info!("{name} mirrors {of}");
                        m.of = of;
                        m.pending = true;
                    }
                }
            }
        }
        let names: Vec<String> = self.heads.iter().map(|h| h.name.clone()).collect();
        for name in names {
            let Some(of) = self.mirror_wanted(&name) else { continue };
            let Some(h) = self.heads.iter().find(|h| h.name == name) else { continue };
            let spec = h.spec();
            self.begin_mirror(spec, of);
            self.remove_head(&name);
        }
        self.apply_mirror_modes();
        // Turned otherwise by the config, maybe.
        for m in &mut self.mirrors.all {
            m.pending = true;
        }
        if !self.mirrors.all.is_empty() {
            self.backend.redraw();
        }
        self.outputs_changed();
    }

    /// Each mirror's mode as its config asks it (`App::apply_modes`).
    fn apply_mirror_modes(&mut self) {
        let config = self.config.config();
        let Backend::Tty(t) = &mut self.backend else { return };
        for m in &mut self.mirrors.all {
            let asked = config.monitors.iter().find(|c| c.name == m.spec.name).and_then(stroma_config::MonitorConfig::mode_asked);
            if m.mode_asked != Some(asked) {
                m.mode_asked = Some(asked);
                t.want_mode(&m.spec.name, asked);
            }
        }
    }

    /// The frame of `head` as a mirror of `size` pixels (upright) shows it,
    /// the pointer in it: on the other monitor it may be on a plane.
    pub(crate) fn mirrored(&mut self, head: usize, size: (u32, u32)) -> DrawList {
        let (w, h) = (f64::from(size.0), f64::from(size.1));
        let of = self.heads[head].pixels();
        let (at, times) = fitted(of, size);
        let (cw, ch) = (f64::from(of.0) * times, f64::from(of.1) * times);
        let part = self.zoom_part(head);
        let scale = (self.heads[head].scale * times) as f32;
        let mut list = self.composed_logical(head, part.is_none(), false).scaled(scale).shifted(-at[0] as f32, -at[1] as f32);
        // What reaches past the other monitor's edges is not on it.
        let black = |r: [f64; 4]| flat([0, 0, 0], r.map(|v| v as f32), 0);
        list.split();
        if at[0] > 0.0 {
            list.push_image(black([0.0, 0.0, at[0], h]));
            list.push_image(black([at[0] + cw, 0.0, w - at[0] - cw, h]));
        }
        if at[1] > 0.0 {
            list.push_image(black([0.0, 0.0, w, at[1]]));
            list.push_image(black([0.0, at[1] + ch, w, h - at[1] - ch]));
        }
        if let Some(p) = part {
            let q = p.map(f64::from);
            let (x, much) = zoomed(q[0], q[2], at[0] / w, cw / w);
            let (y, _) = zoomed(q[1], q[3], at[1] / h, ch / h);
            list.part = Some([x, y, x + much, y + much].map(|v| v as f32));
            // The pointer, from the other monitor's pixels to this one's.
            let corner = [((at[0] + q[0] * cw) / w - x) / much * w, ((at[1] + q[1] * ch) / h - y) / much * h];
            list.above = self.cursor_above(head, p);
            for i in &mut list.above {
                i.origin = [0, 1].map(|a| (corner[a] + f64::from(i.origin[a]) * times) as f32);
                i.size = i.size.map(|v| v * times as f32);
            }
        }
        if let Some(rgb) = self.gamma.multiplier(&self.heads[head].name) {
            let ramp = flat(rgb, [0.0, 0.0, w as f32, h as f32], 1);
            if part.is_some() {
                list.above.push(ramp);
            } else {
                list.split();
                list.push_image(ramp);
            }
        }
        list.recolour = crate::access::recolour(self.config.config().accessibility.colour_filter);
        list
    }

    /// A mirror's picture, for a screenshot: its size and what it shows.
    pub(crate) fn mirror_shot(&mut self, name: &str) -> Option<((u32, u32), DrawList)> {
        let m = self.mirrors.all.iter().find(|m| m.spec.name == name)?;
        let of = m.of.clone();
        let size = turned(m.spec.size, transform_of(self.config.config(), name));
        let head = self.heads.iter().position(|h| h.name == of)?;
        Some((size, self.mirrored(head, size)))
    }

    /// The heads drawn: their mirrors have news.
    pub(crate) fn mirrors_follow(&mut self, drawn: &[usize]) {
        for m in &mut self.mirrors.all {
            if drawn.iter().any(|&i| self.heads[i].name == m.of) {
                m.pending = true;
            }
        }
    }

    /// The pointer moved on a plane, which asks for no frame: the mirrors
    /// of the monitors it was on and is on draw it.
    pub(crate) fn mirrors_follow_pointer(&mut self, from: (f64, f64)) {
        if self.mirrors.all.is_empty() || !self.cursor_on_planes {
            return;
        }
        self.mirrors_follow(&[self.head_at(from.0, from.1), self.pointer_head()]);
        if self.mirrors.all.iter().any(|m| m.pending) {
            self.backend.redraw();
        }
    }

    /// The mirrors that have something to draw and can take a frame.
    pub(crate) fn mirrors_due(&self, now: std::time::Instant) -> bool {
        self.mirrors.all.iter().any(|m| m.pending && self.backend.head_free(now, &m.spec.name))
    }

    /// Each mirror's frame drawn, where it is due: their names. Between
    /// `begin_parts` and `end_parts` of the scene.
    pub(crate) fn draw_mirrors(&mut self, now: std::time::Instant) -> Vec<String> {
        let mut drawn = Vec::new();
        for i in 0..self.mirrors.all.len() {
            let m = &self.mirrors.all[i];
            if !m.pending || !self.backend.head_free(now, &m.spec.name) {
                continue;
            }
            let Some(head) = self.heads.iter().position(|h| h.name == m.of) else { continue };
            let (name, mode, target) = (m.spec.name.clone(), m.spec.size, m.target);
            let transform = transform_of(self.config.config(), &name);
            // The popups' places are the monitor's own: drawn again, told
            // again, not twice.
            self.forget_popup_places_of(head);
            let mut list = self.mirrored(head, turned(mode, transform));
            list.turn = turn_of(transform);
            self.mirrors.all[i].pending = false;
            let told = self.rendered_tx.clone();
            match &mut self.backend {
                Backend::Tty(t) => {
                    if let Err(e) = t.draw(&name, &self.renderer, list) {
                        log::error!("mirror on {name}: {e}");
                    }
                }
                _ => self.renderer.draw(
                    target,
                    mode.0,
                    mode.1,
                    list,
                    Box::new(move |_| {
                        if let Some(t) = told {
                            let _ = t.send(now);
                        }
                    }),
                ),
            }
            drawn.push(name);
        }
        drawn
    }

    /// A touch on a mirror's panel (fractions of it, as it reports them),
    /// in the layout: on what is seen there. None when `name` is no mirror.
    pub(crate) fn on_mirror(&self, name: &str, at: (f64, f64)) -> Option<(f64, f64)> {
        let m = self.mirrors.all.iter().find(|m| m.spec.name == name)?;
        let h = self.heads.iter().find(|h| h.name == m.of)?;
        let transform = transform_of(self.config.config(), name);
        let size = turned(m.spec.size, transform);
        let (u, v) = upright_point(turn_of(transform), at);
        Some(on_fitted(h, size, (u, v)))
    }
}

/// A point of a panel of `size` pixels (upright, fractions of it) in the
/// layout, on what is seen of a head there: whole, in the middle.
pub(crate) fn on_fitted(h: &crate::heads::Head, size: (u32, u32), (u, v): (f64, f64)) -> (f64, f64) {
    let ([x, y], times) = fitted(h.pixels(), size);
    let on = |p: f64, whole: u32, from: f64, of: u32| ((p * f64::from(whole) - from) / (f64::from(of) * times)).clamp(0.0, 1.0);
    let (u, v) = (on(u, size.0, x, h.pixels().0), on(v, size.1, y, h.pixels().1));
    // Inside, at the far edges too: past them is another monitor.
    let inside = |v: f64, of: u32| (v * f64::from(of)).min(f64::from(of) - 1.0 / 64.0);
    (f64::from(h.at.0) + inside(u, h.size.0), f64::from(h.at.1) + inside(v, h.size.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_whole_and_in_the_middle() {
        assert_eq!(fitted((3440, 1440), (3440, 1440)), ([0.0, 0.0], 1.0));
        // Wider than the mirror: black above and below.
        let ([x, y], times) = fitted((3440, 1440), (1920, 1080));
        assert_eq!((x, y), (0.0, 138.0));
        assert!((times - 1920.0 / 3440.0).abs() < 1e-9);
        // Taller: at the sides.
        assert_eq!(fitted((1080, 1920), (1920, 1080)).0, [656.0, 0.0]);
        // Smaller: grown.
        assert_eq!(fitted((1280, 720), (1920, 1080)), ([0.0, 0.0], 1.5));
    }

    #[test]
    fn a_zoom_is_seen_on_the_mirror() {
        // The same proportions: the same part.
        let (x, much) = zoomed(0.25, 0.5, 0.0, 1.0);
        assert!((x - 0.25).abs() < 1e-9 && (much - 0.25).abs() < 1e-9);
        // Black above and below: the middle of what is shown stays there.
        let (y, much) = zoomed(0.0, 0.1, 0.125, 0.75);
        assert!((y + much / 2.0 - (0.125 + 0.05 * 0.75)).abs() < 1e-9);
    }
}
