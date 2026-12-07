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
/// And how much of the shell's tint over that (`glass_tint`, the theme's
/// secondary): a hint that tells it from a room's glass (Akusen's wish).
const PAD_HINT: f32 = 0.08;
/// The plate's shadow: very diffuse, so it reads as a layer over the
/// rooms (Akusen's wish), deeper than Bioma's `--shadow-float`.
const PAD_SHADOW: [f32; 4] = [0.0, 0.0, 0.0, 0.8];
const PAD_SHADOW_Y: f32 = 16.0;
const PAD_SHADOW_BLUR: f32 = 220.0;
/// How far inside the plate's outline its windows are cut, so a window
/// scrolled past it leaves the rim whole (Bioma's rule for what fills a
/// glass).
pub const PAD_INSET: f32 = 2.0;

/// The lens's figures (`[scratchpad] glass = "lens"`, Genoma's glass):
/// how far its rim bends what is under it, how far the colours part there,
/// its frost, logical units; how much of the theme's background tints it;
/// its top edge's light.
const LENS_BEND: f32 = 28.0;
const LENS_PARTING: f32 = 2.5;
const LENS_FROST: f32 = 2.0;
const LENS_TINT: f32 = 0.35;
const LENS_RIM: f32 = 0.2;

/// `base` at `a` laid over what is under, then `hint` at `b` over that, as
/// one colour and its amount: what the glass takes in one tint.
fn hinted(base: [f32; 4], a: f32, hint: [f32; 4], b: f32) -> [f32; 4] {
    let amount = 1.0 - (1.0 - a) * (1.0 - b);
    if amount <= 0.0 {
        return [base[0], base[1], base[2], 0.0];
    }
    let mix = |i: usize| (base[i] * a * (1.0 - b) + hint[i] * b) / amount;
    [mix(0), mix(1), mix(2), amount]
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
        let monitor = self.heads[self.pointer_head()].monitor;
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
        let Some(area) = self.space.pad_area(self.heads[head].monitor, true) else { return 0.0 };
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
        let mut fill = hinted(look.ring, PAD_TINT, look.tint, PAD_HINT);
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
                let t = hinted(look.ring, LENS_TINT, look.tint, PAD_HINT);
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
