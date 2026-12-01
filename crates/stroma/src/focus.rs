//! What holds the keyboard: a Wayland surface, or an X11 window. An X11
//! window is not given the keys by its surface alone: Xwayland leaves X's
//! own input focus to the window manager, so the window is told by X
//! (SetInputFocus, or WM_TAKE_FOCUS for one that takes it itself), which
//! Smithay's X11 surface does as it enters.

use std::borrow::Cow;

use smithay::{
    backend::input::KeyState,
    desktop::PopupKind,
    input::{
        Seat,
        keyboard::{KeyboardTarget, KeysymHandle, ModifiersState},
    },
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{IsAlive, Serial},
    wayland::seat::WaylandFocus,
    xwayland::X11Surface,
};

use crate::App;

/// An X11 window holds the keyboard only once its surface is known
/// (crate::xwayland): it is kept beside it.
#[derive(Clone, Debug, PartialEq)]
pub enum Focus {
    Surface(WlSurface),
    X11(Box<X11Surface>, WlSurface),
}

impl Focus {
    /// The Wayland surface the keys reach.
    pub fn surface(&self) -> Option<WlSurface> {
        match self {
            Focus::Surface(s) | Focus::X11(_, s) => Some(s.clone()),
        }
    }
}

impl From<WlSurface> for Focus {
    fn from(s: WlSurface) -> Focus {
        Focus::Surface(s)
    }
}

impl From<PopupKind> for Focus {
    fn from(p: PopupKind) -> Focus {
        Focus::Surface(p.wl_surface().clone())
    }
}

/// What Smithay's popup grabs give the pointer: the keyboard's surface.
impl From<Focus> for WlSurface {
    fn from(f: Focus) -> WlSurface {
        match f {
            Focus::Surface(s) | Focus::X11(_, s) => s,
        }
    }
}

impl IsAlive for Focus {
    fn alive(&self) -> bool {
        match self {
            Focus::Surface(s) => s.alive(),
            Focus::X11(x, _) => x.alive(),
        }
    }
}

impl WaylandFocus for Focus {
    fn wl_surface(&self) -> Option<Cow<'_, WlSurface>> {
        match self {
            Focus::Surface(s) => Some(Cow::Borrowed(s)),
            Focus::X11(_, s) => Some(Cow::Borrowed(s)),
        }
    }
}

impl KeyboardTarget<App> for Focus {
    fn enter(&self, seat: &Seat<App>, data: &mut App, keys: Vec<KeysymHandle<'_>>, serial: Serial) {
        match self {
            Focus::Surface(s) => KeyboardTarget::enter(s, seat, data, keys, serial),
            Focus::X11(x, _) => KeyboardTarget::enter(x.as_ref(), seat, data, keys, serial),
        }
    }
    fn leave(&self, seat: &Seat<App>, data: &mut App, serial: Serial) {
        match self {
            Focus::Surface(s) => KeyboardTarget::leave(s, seat, data, serial),
            Focus::X11(x, _) => KeyboardTarget::leave(x.as_ref(), seat, data, serial),
        }
    }
    fn key(&self, seat: &Seat<App>, data: &mut App, key: KeysymHandle<'_>, state: KeyState, serial: Serial, time: u32) {
        match self {
            Focus::Surface(s) => KeyboardTarget::key(s, seat, data, key, state, serial, time),
            Focus::X11(x, _) => KeyboardTarget::key(x.as_ref(), seat, data, key, state, serial, time),
        }
    }
    fn modifiers(&self, seat: &Seat<App>, data: &mut App, modifiers: ModifiersState, serial: Serial) {
        match self {
            Focus::Surface(s) => KeyboardTarget::modifiers(s, seat, data, modifiers, serial),
            Focus::X11(x, _) => KeyboardTarget::modifiers(x.as_ref(), seat, data, modifiers, serial),
        }
    }
}
