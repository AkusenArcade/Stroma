//! The scratchpad as Stroma shows it (the model is stroma-space's `pads`):
//! its windows over the room and over a fullscreen game, on a plate of
//! their own that slides in from the edge with them. Shown over a game
//! that holds the pointer, it takes the pointer away (as Mod+Escape does);
//! hidden again, the game has it back without a click.

use genoma_scene::{Kind, NodeId, Prop, Role, Scene, Value};
use smithay::wayland::pointer_constraints::with_pointer_constraint;

use crate::App;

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
    /// moving as its windows do.
    pub(crate) fn place_pad_plate(&mut self, timing: Option<genoma_core::timing::Timing>) {
        let Some(monitor) = self.space.pad_shown().or_else(|| self.heads.first().map(|h| h.monitor)) else { return };
        let Some(head) = self.heads.iter().position(|h| h.monitor == monitor) else { return };
        let shown = self.space.pad_shown().is_some();
        let Some(area) = self.space.pad_area(monitor, shown) else { return };
        let view = self.view(head);
        let o = self.heads[head].origin;
        let look = self.look;
        let gap = self.space.settings.gap as f32;
        let n = self.pad_plate;
        let s = &mut self.scene;
        let first = s.value(n, Prop::Width).is_none();
        let g = if first { None } else { timing };
        let mut fill = look.ring;
        fill[3] = 0.72;
        let _ = s.set(n, Prop::Fill, Value::Color(fill), None);
        let _ = s.set(n, Prop::Radius, Value::Number(look.radius + gap / 2.0), None);
        let _ = s.set(n, Prop::RimAngle, Value::Number(look.ring_angle), None);
        let _ = s.set(n, Prop::RimTop, Value::Color(look.ring_from), None);
        let _ = s.set(n, Prop::RimBottom, Value::Color(look.ring_to), None);
        // A gap's width wider than its windows all round.
        let (x, y) = (o.0 + (area.x - view.x) as f32 - gap / 2.0, o.1 + (area.y - view.y) as f32 - gap / 2.0);
        for (p, v) in [(Prop::OffsetX, x), (Prop::OffsetY, y), (Prop::Width, area.w as f32 + gap), (Prop::Height, area.h as f32 + gap)] {
            let _ = s.set(n, p, Value::Number(v), g);
        }
        let _ = s.set(n, Prop::Present, Value::Bool(true), None);
    }
}
