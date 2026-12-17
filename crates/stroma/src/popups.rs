//! Popups: the menus, tooltips and pickers of windows and of layer surfaces
//! (Bioma's cells open theirs from a layer surface). Kept on screen by their
//! positioner's rules, drawn just over their parent, taking the pointer
//! first, and holding the keyboard and pointer while their client grabs.

use std::cell::RefCell;

use genoma_render::{DrawList, Image, Rect};
use smithay::{
    desktop::{PopupKind, PopupKeyboardGrab, PopupManager, PopupPointerGrab, PopupUngrabStrategy, WindowSurfaceType, find_popup_root_surface, get_popup_toplevel_coords, layer_map_for_output},
    input::{Seat, pointer::Focus},
    reexports::wayland_server::{Resource, backend::ObjectId, protocol::wl_surface::WlSurface},
    utils::{IsAlive, Logical, Rectangle, Serial},
    wayland::shell::xdg::{PopupSurface, PositionerState},
};

use crate::{App, surfaces::Part};

/// A popup as last drawn: its surface, its corner in the layout, its size,
/// and the head it was drawn on.
type Hit = (WlSurface, (f64, f64), (f64, f64), usize);

/// What the popups need between frames.
#[derive(Default)]
pub struct Popups {
    pub manager: PopupManager,
    /// What each shows, by its surface.
    pub parts: std::collections::HashMap<ObjectId, Vec<Part>>,
    /// Where each was drawn in the last frame, the topmost last: corner and
    /// size, for the pointer.
    hits: RefCell<Vec<Hit>>,
}

impl App {
    /// The head a root surface is on, and where its geometry has its
    /// corner there: a window's frame as drawn (`home`: where the layout
    /// puts it, the frame perhaps still on its way), a layer surface where
    /// its anchors put it.
    pub fn root_origin(&self, root: &WlSurface, home: bool) -> Option<(usize, (f64, f64))> {
        if let Some((sx, sy)) = if home { self.window_home(root) } else { self.window_origin(root) } {
            let head = self.window_head(root)?;
            let o = self.heads[head].origin;
            return Some((head, (sx - f64::from(o.0), sy - f64::from(o.1))));
        }
        let head = self.head_of_layer(root)?;
        let map = layer_map_for_output(&self.heads[head].output);
        let layer = map.layer_for_surface(root, WindowSurfaceType::TOPLEVEL)?;
        let g = map.layer_geometry(layer)?;
        Some((head, (g.loc.x as f64, g.loc.y as f64)))
    }

    /// A popup's place, its positioner's rules kept inside the screen:
    /// flipped, slid or resized as it allows.
    pub fn place_popup(&self, popup: &PopupSurface, positioner: &PositionerState) -> Rectangle<i32, Logical> {
        let kind = PopupKind::Xdg(popup.clone());
        let (head, origin) = find_popup_root_surface(&kind).ok().and_then(|r| self.root_origin(&r, true)).unwrap_or_default();
        let size = self.heads.get(head).map_or((1, 1), |h| h.size);
        let mut screen = Rectangle::from_size((size.0 as i32, size.1 as i32).into());
        screen.loc -= (origin.0.round() as i32, origin.1.round() as i32).into();
        screen.loc -= get_popup_toplevel_coords(&kind);
        positioner.get_unconstrained_geometry(screen)
    }

    pub fn new_popup(&mut self, surface: PopupSurface, positioner: PositionerState) {
        let geometry = self.place_popup(&surface, &positioner);
        surface.with_pending_state(|s| {
            s.geometry = geometry;
            s.positioner = positioner;
        });
        if let Err(e) = self.popups.manager.track_popup(PopupKind::Xdg(surface)) {
            log::warn!("popup: {e:?}");
        }
    }

    pub fn reposition_popup(&mut self, surface: PopupSurface, positioner: PositionerState, token: u32) {
        let geometry = self.place_popup(&surface, &positioner);
        surface.with_pending_state(|s| {
            s.geometry = geometry;
            s.positioner = positioner;
        });
        surface.send_repositioned(token);
    }

    /// A commit of a popup's surface: configured the first time, its
    /// picture taken. False when it is not a popup's.
    pub fn popup_committed(&mut self, surface: &WlSurface) -> bool {
        self.popups.manager.commit(surface);
        let Some(kind) = self.popups.manager.find_popup(surface) else { return false };
        if let PopupKind::Xdg(p) = &kind
            && !p.is_initial_configure_sent()
        {
            let _ = p.send_configure();
        }
        let parts = self.surfaces.committed(&self.renderer, surface, (0.0, 0.0));
        self.popups.parts.insert(surface.id(), parts);
        self.layers_dirty = true;
        self.backend.redraw();
        // Its window's casts show it too.
        if let Some(id) = find_popup_root_surface(&kind).ok().and_then(|r| self.window_of(&r)) {
            self.window_drew(id);
        }
        true
    }

    pub fn popup_gone(&mut self, surface: &WlSurface) {
        let window = self.popups.manager.find_popup(surface).and_then(|k| find_popup_root_surface(&k).ok()).and_then(|r| self.window_of(&r));
        self.popups.parts.remove(&surface.id());
        self.effects.shapes.remove(&surface.id());
        // Its window's casts drawn again without it (before, with it: the
        // menu stayed in the cast until the window drew again).
        if let Some(id) = window {
            self.window_drew(id);
        }
        self.surfaces.forget_surface(&self.renderer, surface);
        self.popups.manager.cleanup();
        self.layers_dirty = true;
        self.backend.redraw();
    }

    /// The client grabs with its popup: keys and pointer stay with its
    /// popups until it closes them or the pointer presses elsewhere, which
    /// closes them all.
    pub fn grab_popup(&mut self, surface: PopupSurface, seat: &Seat<App>, serial: Serial) {
        let kind = PopupKind::Xdg(surface);
        let Ok(root) = find_popup_root_surface(&kind) else { return };
        let Ok(mut grab) = self.popups.manager.grab_popup(crate::focus::Focus::from(root), kind, seat, serial) else { return };
        if let Some(k) = seat.get_keyboard() {
            if k.is_grabbed() && !(k.has_grab(serial) || k.has_grab(grab.previous_serial().unwrap_or(serial))) {
                grab.ungrab(PopupUngrabStrategy::All);
                return;
            }
            k.set_focus(self, grab.current_grab(), serial);
            k.set_grab(self, PopupKeyboardGrab::new(&grab), serial);
        }
        if let Some(p) = seat.get_pointer() {
            if p.is_grabbed() && !(p.has_grab(serial) || p.has_grab(grab.previous_serial().unwrap_or_else(|| grab.serial()))) {
                grab.ungrab(PopupUngrabStrategy::All);
                return;
            }
            p.set_grab(self, PopupPointerGrab::new(&grab), serial, Focus::Keep);
        }
    }

    /// The popups of `root` drawn onto `list` (`head`'s own coordinates),
    /// each where its parent puts it, `origin` the root's there, and
    /// remembered for the pointer.
    pub fn draw_popups(&self, list: &mut DrawList, root: &WlSurface, origin: (f64, f64), head: usize) {
        let viewport = [self.heads[head].size.0 as f32, self.heads[head].size.1 as f32];
        let corner = self.heads[head].at;
        for (popup, offset) in PopupManager::popups_for_surface(root) {
            let geo = popup.geometry();
            let at = (origin.0 + (offset.x - geo.loc.x) as f64, origin.1 + (offset.y - geo.loc.y) as f64);
            let Some(parts) = self.popups.parts.get(&popup.wl_surface().id()) else { continue };
            if self.frost(list, &popup.wl_surface().id(), (at.0 as f32, at.1 as f32), viewport) {
                list.split();
            }
            let mut far = (0.0f64, 0.0f64);
            for p in parts {
                push_part(list, p, (at.0 as f32, at.1 as f32));
                far = (far.0.max((p.at.0 + p.size.0) as f64), far.1.max((p.at.1 + p.size.1) as f64));
            }
            // Remembered where it is in the layout.
            let on = (at.0 + f64::from(corner.0), at.1 + f64::from(corner.1));
            self.popups.hits.borrow_mut().push((popup.wl_surface().clone(), on, far, head));
        }
    }

    /// A window's popups (its menus) into a cast of it, where they are from
    /// its corner, as the screen draws them.
    pub fn cast_popups(&self, list: &mut DrawList, root: &WlSurface) {
        for (popup, offset) in PopupManager::popups_for_surface(root) {
            let geo = popup.geometry();
            let at = ((offset.x - geo.loc.x) as f32, (offset.y - geo.loc.y) as f32);
            let Some(parts) = self.popups.parts.get(&popup.wl_surface().id()) else { continue };
            for p in parts {
                push_part(list, p, at);
            }
        }
    }

    /// A head's new frame: its popups are about to be drawn again.
    pub fn forget_popup_places_of(&self, head: usize) {
        self.popups.hits.borrow_mut().retain(|h| h.3 != head);
    }

    /// The popup under a point of the layout, the topmost, and its corner.
    pub fn popup_under(&self, x: f64, y: f64) -> Option<(WlSurface, (f64, f64))> {
        self.popups
            .hits
            .borrow()
            .iter()
            .rev()
            .find(|(s, at, size, _)| s.alive() && x >= at.0 && y >= at.1 && x < at.0 + size.0 && y < at.1 + size.1)
            .map(|(s, at, _, _)| match self.surfaces.subsurface_at(s, (x - at.0, y - at.1)) {
                Some((sub, o)) => (sub, (at.0 + o.0, at.1 + o.1)),
                None => (s.clone(), *at),
            })
    }
}

/// A surface's picture drawn with its corner at `at`.
pub fn push_part(list: &mut DrawList, p: &Part, at: (f32, f32)) {
    list.push_image(Image {
        key: p.key,
        pixels: Default::default(),
        width: p.size.0 as u32,
        height: p.size.1 as u32,
        origin: [at.0 + p.at.0, at.1 + p.at.1],
        size: [p.size.0, p.size.1],
        uv: p.uv,
        radius: 0.0,
        alpha: 1.0,
        clip: Rect::NO_CLIP,
        fade: [0.0; 4],
        transform: Rect::IDENTITY,
        filter: Image::NO_FILTER,
        mask: None,
        blend: if p.opaque { Image::OPAQUE } else { 0 },
    });
}
