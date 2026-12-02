//! The scratchpad as Stroma shows it (the model is stroma-space's `pads`):
//! its windows over the room and over a fullscreen game, on a plate of
//! their own that slides in from the edge with them. Shown over a game
//! that holds the pointer, it takes the pointer away (as Mod+Escape does);
//! hidden again, the game has it back without a click.

use genoma_scene::{Kind, NodeId, Prop, Role, Scene, Value};
use smithay::wayland::pointer_constraints::with_pointer_constraint;

use crate::App;

/// How much of the theme's background the scratchpad's glass holds.
const PAD_TINT: f32 = 0.6;

/// The plate under the scratchpad's windows, in the scene of windows.
pub fn new_plate(s: &mut Scene) -> NodeId {
    let n = s.create(Kind::Capsule, Role::None);
    let _ = s.set(n, Prop::Overlay, Value::Bool(true), None);
    let _ = s.set(n, Prop::Attach, Value::Text("corner".into()), None);
    let _ = s.set(n, Prop::Present, Value::Bool(false), None);
    n
}

impl App {
    /// Shown over the monitor the pointer is on, or hidden.
    pub(crate) fn toggle_scratchpad(&mut self) {
        let monitor = self.heads[self.pointer_head()].monitor;
        let showing = self.space.pad_shown() != Some(monitor);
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

    /// The plate where the scratchpad stands: shown, or past its edge,
    /// moving as its windows do. Frosted glass, its edges where a room's
    /// windows have theirs, its corners round its windows' a gap inside.
    pub(crate) fn place_pad_plate(&mut self, timing: Option<genoma_core::timing::Timing>) {
        let Some(monitor) = self.space.pad_home() else { return };
        let Some(head) = self.heads.iter().position(|h| h.monitor == monitor) else { return };
        let shown = self.space.pad_shown().is_some();
        let Some(area) = self.space.pad_area(monitor, shown) else { return };
        let view = self.view(head);
        let o = self.heads[head].origin;
        let look = self.look;
        let gap = self.space.settings.gap as f32;
        // STROMA_NO_GLASS: for measuring what the frost costs.
        let sigma = if std::env::var_os("STROMA_NO_GLASS").is_some() { 0.0 } else { self.shell_glass().0 };
        let n = self.pad_plate;
        let s = &mut self.scene;
        let first = s.value(n, Prop::Width).is_none();
        let g = if first { None } else { timing };
        let mut fill = look.ring;
        fill[3] = PAD_TINT;
        let _ = s.set(n, Prop::Fill, Value::Color(fill), None);
        let _ = s.set(n, Prop::Radius, Value::Number(look.radius + gap), None);
        let _ = s.set(n, Prop::BackdropBlur, Value::Number(sigma), None);
        let _ = s.set(n, Prop::RimTop, Value::Color(look.ring_from), None);
        let _ = s.set(n, Prop::RimBottom, Value::Color(look.ring_to), None);
        let (x, y) = (o.0 + (area.x - view.x) as f32, o.1 + (area.y - view.y) as f32);
        for (p, v) in [(Prop::OffsetX, x), (Prop::OffsetY, y), (Prop::Width, area.w as f32), (Prop::Height, area.h as f32)] {
            let _ = s.set(n, p, Value::Number(v), g);
        }
        let _ = s.set(n, Prop::Present, Value::Bool(true), None);
    }

    /// The scratchpad's plate drawn on a head, where it is on its screen,
    /// if it is there.
    pub(crate) fn pad_plate_on(&self, head: usize) -> Option<[f32; 4]> {
        let e = self.scene.extent(self.pad_plate)?;
        let o = self.heads[head].origin;
        let (w, h) = (self.heads[head].size.0 as f32, self.heads[head].size.1 as f32);
        let r = [e[0] - o.0, e[1] - o.1, e[2], e[3]];
        (r[0] < w && r[1] < h && r[0] + r[2] > 0.0 && r[1] + r[3] > 0.0 && e[2] > 0.0).then_some(r)
    }

    /// The scene's nodes that are the scratchpad shown (or that would be):
    /// its plate and its windows.
    pub(crate) fn pad_nodes(&self) -> std::collections::HashSet<NodeId> {
        let pad = self.space.pad();
        let mut out: std::collections::HashSet<NodeId> =
            self.windows.iter().filter(|(id, _)| pad.is_some() && self.space.room_of(**id) == pad).map(|(_, w)| w.frame.node).collect();
        out.insert(self.pad_plate);
        out
    }

    /// The scene's nodes of every scratchpad: the plate, and their windows.
    pub(crate) fn all_pad_nodes(&self) -> std::collections::HashSet<NodeId> {
        let mut out: std::collections::HashSet<NodeId> = self.windows.iter().filter(|(id, _)| self.space.in_pad(**id)).map(|(_, w)| w.frame.node).collect();
        out.insert(self.pad_plate);
        out
    }

    /// Whether the scratchpad shown (or that would be) holds a window.
    pub(crate) fn pad_holds(&self) -> bool {
        let pad = self.space.pad();
        pad.is_some() && self.windows.iter().any(|(id, w)| w.mapped && self.space.room_of(*id) == pad)
    }
}
