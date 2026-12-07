//! The pointer as a game wants it: every movement told as it came from
//! the mouse (zwp-relative-pointer), and the pointer locked in place or
//! confined to a surface while the surface asks (zwp-pointer-constraints).
//!
//! A game's camera turns by the movement, not by where the pointer is; an
//! X11 game through Xwayland gets its raw motion from the relative events
//! and has Xwayland lock the pointer when it hides it and warps it. Without
//! them the pointer ran into the monitor's edge and the camera stopped
//! (Akusen's first game in a Stroma session, 2026-12-01: "non riceveva
//! correttamente gli input da mouse").

use smithay::{
    input::pointer::RelativeMotionEvent,
    reexports::wayland_server::{Resource, protocol::wl_surface::WlSurface},
    utils::{Logical, Point},
    wayland::pointer_constraints::{PointerConstraint, with_pointer_constraint},
};

use crate::App;

/// The constraint a surface holds on the pointer, while active: locked,
/// and the region it holds to (None: the whole surface).
fn active(app: &App, surface: &WlSurface) -> Option<(bool, Option<smithay::wayland::compositor::RegionAttributes>)> {
    let pointer = app.server.seat.get_pointer()?;
    with_pointer_constraint(surface, &pointer, |c| {
        c.filter(|c| c.is_active()).map(|c| (matches!(&*c, PointerConstraint::Locked(_)), c.region().cloned()))
    })
}

impl App {
    /// A movement of the mouse: told as it is to the surface under the
    /// pointer, then where the pointer goes, if it goes at all (None: it
    /// is locked, or confined and at its edge).
    pub fn pointer_relative(&mut self, delta: (f64, f64), unaccel: (f64, f64), utime: u64) -> Option<(f64, f64)> {
        let from = self.pointer;
        let to = self.onto_heads(from.0 + delta.0, from.1 + delta.1);
        let Some(pointer) = self.server.seat.get_pointer() else { return Some(to) };
        // A client let go hears nothing of the mouse: a game's camera
        // stops turning while the pointer is somewhere else.
        let focus = self.pointer_focus.clone().filter(|(s, _)| !self.is_released(s));
        let event = RelativeMotionEvent { delta: delta.into(), delta_unaccel: unaccel.into(), time: smithay::backend::input::InputTime::from_micros(utime) };
        let pointed = focus.clone().map(|(s, at)| (self.pointed(s), Point::<f64, Logical>::from(at)));
        pointer.relative_motion(self, pointed, &event);
        let Some((surface, at)) = focus else { return Some(to) };
        let held = match active(self, &surface) {
            None => return Some(to),
            Some((true, _)) => None,
            Some((false, region)) => {
                let extent = self.surface_extent(&surface);
                let inside = |p: (f64, f64)| {
                    let (x, y) = (p.0 - at.0, p.1 - at.1);
                    let within = extent.is_none_or(|(w, h)| x >= 0.0 && y >= 0.0 && x < w && y < h);
                    within && region.as_ref().is_none_or(|r| r.contains((x.floor() as i32, y.floor() as i32)))
                };
                // Along the edge it is held at, the other way still goes.
                [to, (to.0, from.1), (from.0, to.1)].into_iter().find(|&p| inside(p))
            }
        };
        if held.is_none() {
            // The relative event's frame: no motion follows it.
            pointer.frame(self);
        }
        held
    }

    /// The pointer over a surface that asked for a constraint: it takes
    /// hold once the pointer is inside its region.
    pub fn constrain_pointer(&mut self) {
        self.own_cursor();
        let Some((surface, at)) = self.pointer_focus.clone() else { return };
        // Let go by hand: not taken again until the client is pressed.
        if self.is_released(&surface) {
            return;
        }
        let Some(pointer) = self.server.seat.get_pointer() else { return };
        let local = (self.pointer.0 - at.0, self.pointer.1 - at.1);
        with_pointer_constraint(&surface, &pointer, |c| {
            if let Some(c) = c
                && !c.is_active()
                && c.region().is_none_or(|r| r.contains((local.0.floor() as i32, local.1.floor() as i32)))
            {
                c.activate();
            }
        });
    }

    /// Where a locked pointer's client draws its cursor: the pointer is
    /// there when the lock lets go (Xwayland's warps), with no motion told.
    pub fn pointer_hint(&mut self, surface: &WlSurface, hint: Point<f64, Logical>) {
        let Some((focus, at)) = self.pointer_focus.clone() else { return };
        if &focus != surface || !matches!(active(self, surface), Some((true, _))) {
            return;
        }
        self.pointer = self.onto_heads(at.0 + hint.x, at.1 + hint.y);
        if let Some(pointer) = self.server.seat.get_pointer() {
            // Smithay's own idea of where the pointer is, kept the same.
            pointer.set_location(self.pointer.into());
        }
        self.place_cursor();
    }

    /// Whether a surface's client was let go (Mod+Escape).
    pub(crate) fn is_released(&self, surface: &WlSurface) -> bool {
        self.released.is_some() && surface.client().map(|c| c.id()) == self.released
    }

    /// Stroma's arrow over a client let go, the client's own cursor
    /// otherwise: a game hides the pointer, and one let go must be seen.
    fn own_cursor(&mut self) {
        let own = self.pointer_focus.as_ref().is_some_and(|(s, _)| self.is_released(s));
        if self.cursor.own != own {
            self.cursor.own = own;
            if !self.place_cursor() {
                self.layers_dirty = true;
                self.backend.redraw();
            }
        }
    }

    /// Mod+Escape (or `release-pointer`): whatever the client under the
    /// pointer or holding the keys has taken is let go: its pointer locks
    /// and confinements, its shortcuts inhibited, on any of its surfaces
    /// (a game's windows, Xwayland's for X11 games). A game that holds the
    /// pointer can always be left, the pointer shown over it: the client
    /// is told the pointer left and hears no motion, relative motion,
    /// button or wheel until one of its surfaces is pressed, which gives
    /// them back. Letting go of the constraint alone was not enough: an
    /// X11 game through Xwayland kept turning its camera by every movement
    /// (Akusen, Crimson Desert, 2026-12-02: "mod+esc non libera il mouse
    /// dal gioco").
    pub fn release_pointer(&mut self) {
        use smithay::wayland::keyboard_shortcuts_inhibit::KeyboardShortcutsInhibitorSeat;
        let keys = self.server.seat.get_keyboard().and_then(|k| k.current_focus()).and_then(|f| f.surface());
        let pointed = self.pointer_focus.clone().map(|(s, _)| s);
        let Some(client) = pointed.as_ref().or(keys.as_ref()).and_then(|s| s.client()) else { return };
        let Some(pointer) = self.server.seat.get_pointer() else { return };
        if let Some(surface) = &pointed
            && surface.client().as_ref() == Some(&client)
        {
            with_pointer_constraint(surface, &pointer, |c| {
                if let Some(c) = c
                    && c.is_active()
                {
                    c.deactivate();
                }
            });
        }
        if let Some(surface) = &keys
            && surface.client().as_ref() == Some(&client)
            && let Some(i) = self.server.seat.keyboard_shortcuts_inhibitor_for_surface(surface)
        {
            i.inactivate();
        }
        self.released = Some(client.id());
        // The pointer leaves the client where it is.
        let (x, y) = self.pointer;
        self.pointer_moved(x, y, self.start.elapsed().as_millis() as u32);
        log::info!("pointer and keys released from {:?}", pointed.or(keys).map(|s| s.id()));
    }

    /// A press: on the client let go, what was released is its again.
    pub fn press_takes_back(&mut self) {
        use smithay::wayland::keyboard_shortcuts_inhibit::KeyboardShortcutsInhibitorSeat;
        let Some((surface, _)) = self.pointer_focus.clone() else { return };
        if !self.is_released(&surface) {
            return;
        }
        self.released = None;
        log::info!("pointer and keys taken back by {:?}", surface.id());
        let keys = self.server.seat.get_keyboard().and_then(|k| k.current_focus()).and_then(|f| f.surface());
        if let Some(keys) = keys
            && keys.client() == surface.client()
            && let Some(i) = self.server.seat.keyboard_shortcuts_inhibitor_for_surface(&keys)
        {
            i.activate();
        }
        // The pointer enters it again, and takes its constraint.
        let (x, y) = self.pointer;
        self.pointer_moved(x, y, self.start.elapsed().as_millis() as u32);
    }
}
