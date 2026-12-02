//! What a drag of data carries: the picture its client gave (a file's
//! icon), held at the pointer until it is let go, over everything as the
//! pointer is. Where the client moves it (`wl_surface.offset`), it moves
//! from the pointer.

use genoma_render::DrawList;
use smithay::{
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    wayland::compositor::{SurfaceAttributes, with_states},
};

use crate::{App, surfaces::Part};

#[derive(Default)]
pub struct DragIcon {
    surface: Option<WlSurface>,
    parts: Vec<Part>,
    /// Where its corner is from the pointer, as its client moved it.
    offset: (f32, f32),
}

impl DragIcon {
    pub fn surface(&self) -> Option<&WlSurface> {
        self.surface.as_ref()
    }
}

impl App {
    /// A drag began, with this picture or none.
    pub fn drag_began(&mut self, icon: Option<WlSurface>) {
        self.drag_icon = DragIcon { surface: icon.clone(), parts: Vec::new(), offset: (0.0, 0.0) };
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
