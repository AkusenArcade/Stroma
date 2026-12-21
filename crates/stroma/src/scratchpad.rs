//! The scratchpad as Stroma shows it (the model is stroma-space's `pads`):
//! its windows over the room and over a fullscreen game, on a plate of
//! their own that slides in from the edge with them. Shown over a game
//! that holds the pointer, it takes the pointer away (as Mod+Escape does);
//! hidden again, the game has it back without a click. Its plate goes on
//! past the screen's edge it comes from, and its windows are cut to it.
//! A press outside it hides it.

use genoma_scene::{Kind, NodeId, Prop, Role, Scene, Value};
use smithay::wayland::pointer_constraints::with_pointer_constraint;

use crate::App;

/// How much of the theme's background the scratchpad's glass holds.
const PAD_TINT: f32 = 0.6;
/// And the shell's tint in it (`glass_tint`, the theme's primary), a hint
/// that tells it from a room's glass (Akusen's wish): its hue only, the
/// background's lightness kept, so a pastel or bright tint colours the glass
/// instead of only lightening it. How far the glass's colour moves to that
/// hue, and at what chroma (OKLab), less wherever sRGB has no such colour
/// at the background's lightness.
const PAD_HINT: f32 = 0.7;
const PAD_HINT_CHROMA: f32 = 0.15;
/// The plate's shadow: very diffuse, so it reads as a layer over the
/// rooms (Akusen's wish), deeper than Bioma's `--shadow-float`.
const PAD_SHADOW: [f32; 4] = [0.0, 0.0, 0.0, 0.8];
const PAD_SHADOW_Y: f32 = 16.0;
const PAD_SHADOW_BLUR: f32 = 220.0;
/// How far inside the plate's outline its windows are cut, so a window
/// scrolled past it leaves the rim whole (Bioma's rule for what fills a
/// glass), and one fullscreen on it fills it to there.
pub const PAD_INSET: f32 = stroma_space::PAD_INSET as f32;

/// The lens's figures (`[scratchpad] glass = "lens"`, Genoma's glass):
/// how far its rim bends what is under it, how far the colours part there,
/// its frost, logical units; how much of the theme's background tints it;
/// its top edge's light.
const LENS_BEND: f32 = 28.0;
const LENS_PARTING: f32 = 2.5;
const LENS_FROST: f32 = 2.0;
const LENS_TINT: f32 = 0.35;
const LENS_RIM: f32 = 0.2;

/// `base` moved `k` of the way to `hint`'s hue at `PAD_HINT_CHROMA`, its
/// lightness and alpha kept: what the glass takes as its tint. A hint with
/// no hue (a grey) leaves it as it is.
fn hued(base: [f32; 4], hint: [f32; 4], k: f32) -> [f32; 4] {
    let [l, a, b] = oklab(base);
    let [_, ha, hb] = oklab(hint);
    let c = ha.hypot(hb);
    if c < 0.01 {
        return base;
    }
    let (a, b) = (a + (ha / c * PAD_HINT_CHROMA - a) * k, b + (hb / c * PAD_HINT_CHROMA - b) * k);
    // Less chroma until sRGB has the colour.
    let mut t = 1.0;
    let mut rgb = from_oklab([l, a, b]);
    for _ in 0..24 {
        if rgb.iter().all(|v| (-1e-4..=1.0 + 1e-4).contains(v)) {
            break;
        }
        t *= 0.9;
        rgb = from_oklab([l, a * t, b * t]);
    }
    let [r, g, b] = rgb.map(|v| v.clamp(0.0, 1.0));
    [r, g, b, base[3]]
}

fn to_linear(v: f32) -> f32 {
    if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn from_linear(v: f32) -> f32 {
    if v <= 0.003_130_8 { 12.92 * v } else { 1.055 * v.max(0.0).powf(1.0 / 2.4) - 0.055 }
}

/// An sRGB colour in OKLab (Björn Ottosson's).
fn oklab(c: [f32; 4]) -> [f32; 3] {
    let [r, g, b] = [to_linear(c[0]), to_linear(c[1]), to_linear(c[2])];
    let l = (0.412_221_47 * r + 0.536_332_55 * g + 0.051_445_99 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

/// An OKLab colour back in sRGB, unclamped: outside 0–1 where sRGB has
/// no such colour.
fn from_oklab([l, a, b]: [f32; 3]) -> [f32; 3] {
    let l_ = (l + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let m_ = (l - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let s_ = (l - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    [
        from_linear(4.076_741_7 * l_ - 3.307_711_6 * m_ + 0.230_969_94 * s_),
        from_linear(-1.268_438 * l_ + 2.609_757_4 * m_ - 0.341_319_38 * s_),
        from_linear(-0.004_196_086_3 * l_ - 0.703_418_6 * m_ + 1.707_614_7 * s_),
    ]
}

/// The plate under the scratchpad's windows, in the scene of windows, with
/// the lens inside it, shown when the config asks for it.
pub fn new_plate(s: &mut Scene) -> (NodeId, NodeId) {
    let n = s.create(Kind::Capsule, Role::None);
    let _ = s.set(n, Prop::Overlay, Value::Bool(true), None);
    let _ = s.set(n, Prop::Attach, Value::Text("corner".into()), None);
    let _ = s.set(n, Prop::Present, Value::Bool(false), None);
    let lens = s.create(Kind::Shader, Role::None);
    let _ = s.set(lens, Prop::Overlay, Value::Bool(true), None);
    let _ = s.set(lens, Prop::Attach, Value::Text("corner".into()), None);
    let _ = s.set(lens, Prop::Src, Value::Text("genoma:glass".into()), None);
    let _ = s.set(lens, Prop::Backdrop, Value::Bool(true), None);
    let _ = s.set(lens, Prop::Present, Value::Bool(false), None);
    s.set_children(n, &[lens]);
    (n, lens)
}

impl App {
    /// Shown over the monitor the pointer is on, or hidden.
    pub(crate) fn toggle_scratchpad(&mut self) {
        let head = self.pointer_head();
        if self.space.pad_shown() == Some(self.heads[head].monitor) {
            self.hide_scratchpad();
        } else {
            self.show_scratchpad(head);
        }
    }

    /// The scratchpad's next size, shown; hidden, it is shown as it is
    /// (under the pointer), so the key never acts unseen.
    pub(crate) fn cycle_scratchpad_size(&mut self) {
        if self.space.pad_shown().is_none() {
            let head = self.pointer_head();
            self.show_scratchpad(head);
            return;
        }
        let share = self.space.cycle_pad_size();
        log::info!("scratchpad {:.0}% of the screen", share * 100.0);
        self.arrange();
    }

    /// Shown over a head's monitor, unless it is.
    pub(crate) fn show_scratchpad(&mut self, head: usize) {
        let monitor = self.heads[head].monitor;
        if self.space.pad_shown() == Some(monitor) {
            return;
        }
        // Shown over another monitor: it leaves that one at once, and
        // comes in from this one's edge, not across the screens.
        if let Some(other) = self.space.pad_shown().filter(|m| *m != monitor) {
            self.space.toggle_pad(other);
        }
        self.toggle_scratchpad_on(monitor);
    }

    /// The scratchpad hidden, wherever it is shown: a press outside it.
    pub(crate) fn hide_scratchpad(&mut self) {
        if let Some(monitor) = self.space.pad_shown() {
            self.toggle_scratchpad_on(monitor);
        }
    }

    fn toggle_scratchpad_on(&mut self, monitor: stroma_space::MonitorId) {
        let showing = self.space.pad_shown() != Some(monitor);
        if showing && self.space.pad_shown().is_none() && self.space.pad_home() != Some(monitor) {
            // Hidden past another monitor's edge: it goes past this one's
            // at once, and comes in from there, not across the screens.
            self.space.set_pad_home(monitor);
            self.pad_jumps = true;
            self.arrange();
        }
        if showing && self.pointer_held() {
            self.release_pointer();
            self.pad_took_pointer = true;
        }
        self.space.toggle_pad(monitor);
        self.layer_keys = None;
        log::info!("scratchpad {}", if showing { "shown" } else { "hidden" });
        if !showing && std::mem::take(&mut self.pad_took_pointer) {
            // Back where it was: the game under the pointer takes it again.
            self.focus_keyboard();
            self.arrange();
            let (x, y) = self.pointer;
            self.pointer_moved(x, y, self.start.elapsed().as_millis() as u32);
            self.press_takes_back();
        }
    }

    /// Whether the surface under the pointer holds it (a game's lock or
    /// confinement).
    fn pointer_held(&self) -> bool {
        let (Some((surface, _)), Some(pointer)) = (self.pointer_focus.clone(), self.server.seat.get_pointer()) else { return false };
        with_pointer_constraint(&surface, &pointer, |c| c.is_some_and(|c| c.is_active()))
    }

    /// Whether the scratchpad comes from the bottom of a head (a screen
    /// taller than wide), not from its left.
    pub(crate) fn pad_from_bottom(&self, head: usize) -> bool {
        self.heads[head].size.1 > self.heads[head].size.0
    }

    /// How far the plate goes on past the edge of the screen it comes
    /// from, beyond its windows' area: that edge and its corners are never
    /// seen, at rest nor drawn back in the overview.
    pub(crate) fn pad_reach(&self, head: usize) -> f32 {
        let Some(area) = self.space.pad_whole(self.heads[head].monitor) else { return 0.0 };
        let view = self.view(head);
        let corners = 2.0 * self.look.radius;
        let (w, h) = (self.heads[head].size.0 as f32, self.heads[head].size.1 as f32);
        let (edge, length, across) = if self.pad_from_bottom(head) {
            (h - (area.y + area.h - view.y) as f32, h, area.h as f32)
        } else {
            ((area.x - view.x) as f32, w, area.w as f32)
        };
        let at_rest = edge + corners;
        // As far back as the wheel may draw the overview: the further
        // back, the further the plate must go on to reach the edge.
        match self.farthest_zoom(head) {
            Some(z) => at_rest.max(crate::overview::pad_far_edge(length, across, z) / z - across + corners),
            None => at_rest,
        }
    }

    /// The plate where the scratchpad stands: shown, or past its edge,
    /// moving as its windows do. Frosted glass, its edges where a room's
    /// windows have theirs but the one it comes from, which goes on past
    /// the screen's; its corners the windows'.
    pub(crate) fn place_pad_plate(&mut self, timing: Option<genoma_core::timing::Timing>) {
        let Some(monitor) = self.space.pad_home() else { return };
        let Some(head) = self.heads.iter().position(|h| h.monitor == monitor) else { return };
        let shown = self.space.pad_shown().is_some();
        let Some(area) = self.space.pad_area(monitor, shown) else { return };
        let view = self.view(head);
        let o = self.heads[head].origin;
        let look = self.look;
        let reach = self.pad_reach(head);
        let from_bottom = self.pad_from_bottom(head);
        // STROMA_NO_GLASS: for measuring what the frost costs.
        let sigma = if std::env::var_os("STROMA_NO_GLASS").is_some() { 0.0 } else { self.shell_glass().0 };
        let lensed = self.config.config().scratchpad.glass == stroma_config::PadGlass::Lens;
        let n = self.pad_plate;
        let s = &mut self.scene;
        let first = s.value(n, Prop::Width).is_none();
        let g = if first { None } else { timing };
        let mut fill = hued(look.ring, look.tint, PAD_HINT);
        fill[3] = PAD_TINT;
        // The lens tints and frosts what it bends itself.
        if lensed {
            fill[3] = 0.0;
        }
        let _ = s.set(n, Prop::Fill, Value::Color(fill), None);
        let _ = s.set(n, Prop::Radius, Value::Number(look.radius), None);
        let _ = s.set(n, Prop::BackdropBlur, Value::Number(if lensed { 0.0 } else { sigma }), None);
        // No outline (there are enough of them): a layer over the rooms by
        // its shadow, Bioma's floating one.
        let _ = s.set(n, Prop::Shadow, Value::Color(PAD_SHADOW), None);
        let _ = s.set(n, Prop::ShadowY, Value::Number(PAD_SHADOW_Y), None);
        let _ = s.set(n, Prop::ShadowBlur, Value::Number(PAD_SHADOW_BLUR), None);
        let (x, y) = (o.0 + (area.x - view.x) as f32, o.1 + (area.y - view.y) as f32);
        let (x, w, h) = if from_bottom { (x, area.w as f32, area.h as f32 + reach) } else { (x - reach, area.w as f32 + reach, area.h as f32) };
        for (p, v) in [(Prop::OffsetX, x), (Prop::OffsetY, y), (Prop::Width, w), (Prop::Height, h)] {
            let _ = s.set(n, p, Value::Number(v), g);
        }
        let _ = s.set(n, Prop::Present, Value::Bool(true), None);
        {
            let lens = self.pad_lens;
            let _ = s.set(lens, Prop::Present, Value::Bool(lensed), None);
            if lensed {
                let mut t = hued(look.ring, look.tint, PAD_HINT);
                t[3] = LENS_TINT;
                let values = vec![look.radius, LENS_BEND, LENS_PARTING, LENS_FROST, t[0], t[1], t[2], t[3], LENS_RIM];
                let _ = s.set(lens, Prop::Values, Value::Numbers(values), None);
                let _ = s.set(lens, Prop::Width, Value::Number(w), g);
                let _ = s.set(lens, Prop::Height, Value::Number(h), g);
            }
        }
    }

    /// The scratchpad's plate drawn on a head, where it is on its screen,
    /// if it is there.
    pub(crate) fn pad_plate_on(&self, head: usize) -> Option<[f32; 4]> {
        // Only its own head's: coming in from that head's edge it crosses
        // where the next head's scene is, and must not show there.
        if self.space.pad_home() != Some(self.heads[head].monitor) {
            return None;
        }
        let e = self.scene.extent(self.pad_plate)?;
        let o = self.heads[head].origin;
        let (w, h) = (self.heads[head].size.0 as f32, self.heads[head].size.1 as f32);
        let r = [e[0] - o.0, e[1] - o.1, e[2], e[3]];
        (r[0] < w && r[1] < h && r[0] + r[2] > 0.0 && r[1] + r[3] > 0.0 && e[2] > 0.0).then_some(r)
    }

    /// Whether a point of a head's screen is on the scratchpad's plate.
    pub(crate) fn on_pad_plate(&self, head: usize, x: f64, y: f64) -> bool {
        self.pad_plate_on(head).is_some_and(|r| (x as f32) >= r[0] && (y as f32) >= r[1] && (x as f32) < r[0] + r[2] && (y as f32) < r[1] + r[3])
    }

    /// The scene's nodes that are the scratchpad shown (or that would be):
    /// its plate and its windows.
    pub(crate) fn pad_nodes(&self) -> std::collections::HashSet<NodeId> {
        let pad = self.space.pad();
        let mut out: std::collections::HashSet<NodeId> =
            self.windows.iter().filter(|(id, _)| pad.is_some() && self.space.room_of(**id) == pad).map(|(_, w)| w.frame.node).collect();
        out.insert(self.pad_plate);
        // The placeholder of a window dragged into a scratchpad is its.
        if self.space.in_pad(stroma_space::HOLDER)
            && let Some(f) = self.holder
        {
            out.insert(f.node);
        }
        out
    }

    /// The scene's nodes of every scratchpad: the plate, and their windows.
    pub(crate) fn all_pad_nodes(&self) -> std::collections::HashSet<NodeId> {
        let mut out: std::collections::HashSet<NodeId> = self.windows.iter().filter(|(id, _)| self.space.in_pad(**id)).map(|(_, w)| w.frame.node).collect();
        out.insert(self.pad_plate);
        if self.space.in_pad(stroma_space::HOLDER)
            && let Some(f) = self.holder
        {
            out.insert(f.node);
        }
        out
    }

    /// Whether the scratchpad shown (or that would be) holds a window.
    pub(crate) fn pad_holds(&self) -> bool {
        let pad = self.space.pad();
        pad.is_some() && (self.windows.iter().any(|(id, w)| w.mapped && self.space.room_of(*id) == pad) || self.space.room_of(stroma_space::HOLDER) == pad)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::srgb;

    #[test]
    fn a_pastel_hint_colours_the_glass_at_its_lightness() {
        // Akusen's matugen palette, 2026-12-07: a dark background, a pastel
        // lilac secondary.
        let (bg, lilac) = (srgb(0x0d14_18ff), srgb(0xcec0_e8ff));
        let t = hued(bg, lilac, PAD_HINT);
        assert!((oklab(t)[0] - oklab(bg)[0]).abs() < 0.005, "lightness kept");
        // Bluer and redder than the teal-dark background: towards lilac.
        assert!(t[2] > bg[2] && t[0] > bg[0], "{t:?}");
        assert!(t.iter().all(|v| (0.0..=1.0).contains(v)));
    }

    #[test]
    fn a_gold_primary_warms_the_glass() {
        // The same palette's primary.
        let (bg, gold) = (srgb(0x0d14_18ff), srgb(0xe7c3_61ff));
        let t = hued(bg, gold, PAD_HINT);
        assert!((oklab(t)[0] - oklab(bg)[0]).abs() < 0.005, "lightness kept");
        assert!(t[0] > bg[0] && t[2] < bg[2], "{t:?}");
    }

    #[test]
    fn a_grey_hint_leaves_the_glass_alone() {
        let bg = srgb(0x0d14_18ff);
        assert_eq!(hued(bg, srgb(0x8080_80ff), PAD_HINT), bg);
    }
}
