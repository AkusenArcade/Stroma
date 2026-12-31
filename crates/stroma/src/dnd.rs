//! What a drag of data carries: the picture its client gave (a file's
//! icon), held at the pointer until it is let go, over everything as the
//! pointer is. Where the client moves it (`wl_surface.offset`), it moves
//! from the pointer. Escape lets it go with nothing dropped.

use genoma_render::DrawList;
use smithay::{
    backend::input::InputTime,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::SERIAL_COUNTER,
    wayland::compositor::{SurfaceAttributes, with_states},
};

use crate::{App, surfaces::Part};

#[derive(Default)]
pub struct DragIcon {
    surface: Option<WlSurface>,
    pub parts: Vec<Part>,
    /// Where its corner is from the pointer, as its client moved it.
    offset: (f32, f32),
    /// Carried by a finger, not the pointer.
    touch: bool,
}

impl DragIcon {
    pub fn by_touch(&self) -> bool {
        self.touch
    }

    pub fn surface(&self) -> Option<&WlSurface> {
        self.surface.as_ref()
    }
}

impl App {
    /// A drag began, with this picture or none.
    pub fn drag_began(&mut self, icon: Option<WlSurface>, touch: bool) {
        self.drag_icon = DragIcon { surface: icon.clone(), parts: Vec::new(), offset: (0.0, 0.0), touch };
        if let Some(s) = icon {
            self.drag_icon_committed(&s);
        }
    }

    /// The drag let go (dropped or not): its picture gone.
    pub fn drag_ended(&mut self) {
        if self.drag_icon.surface.take().is_some() {
            self.drag_icon.parts.clear();
            self.layers_dirty = true;
            self.backend.redraw();
        }
    }

    /// Escape during a drag: it ends with nothing dropped, its source
    /// told it was cancelled, the window under it that it left. The
    /// button still held goes on to where the pointer is.
    pub(crate) fn cancel_drag(&mut self) {
        if !self.overview.dragging_data {
            return;
        }
        log::info!("drag cancelled");
        self.drag_let_go(false);
        if self.drag_icon.touch {
            if let Some(t) = self.server.seat.get_touch() {
                t.unset_grab(self);
            }
        } else if let Some(p) = self.server.seat.get_pointer() {
            let time = self.start.elapsed().as_millis() as u32;
            p.unset_grab(self, SERIAL_COUNTER.next_serial(), InputTime::from_millis(time));
        }
        // Whatever the grab said, it is over.
        self.overview.dragging_data = false;
        self.carry_end(false);
        self.drag_ended();
    }

    /// A commit of the drag's picture: taken, moved as its client asks.
    /// False when it is not the drag's.
    pub fn drag_icon_committed(&mut self, root: &WlSurface) -> bool {
        if self.drag_icon.surface.as_ref() != Some(root) {
            return false;
        }
        let delta = with_states(root, |s| s.cached_state.get::<SurfaceAttributes>().current().buffer_delta.take());
        if let Some(d) = delta {
            self.drag_icon.offset.0 += d.x as f32;
            self.drag_icon.offset.1 += d.y as f32;
        }
        self.drag_icon.parts = self.surfaces.committed(&self.renderer, root, (0.0, 0.0));
        self.layers_dirty = true;
        self.backend.redraw();
        true
    }

    /// The drag's picture at the pointer on a head, under the pointer.
    pub fn draw_drag_icon(&self, list: &mut DrawList, head: usize) {
        if self.drag_icon.surface.is_none() || self.drag_icon.parts.is_empty() {
            return;
        }
        let (x, y) = self.heads[head].local(self.pointer.0, self.pointer.1);
        let at = (x as f32 + self.drag_icon.offset.0, y as f32 + self.drag_icon.offset.1);
        list.split();
        for p in &self.drag_icon.parts {
            crate::popups::push_part(list, p, at);
        }
    }
}
