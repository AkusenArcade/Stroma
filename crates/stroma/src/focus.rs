//! What holds the keyboard: a Wayland surface, or an X11 window. An X11
//! window is not given the keys by its surface alone: Xwayland leaves X's
//! own input focus to the window manager, so the window is told by X
//! (SetInputFocus, or WM_TAKE_FOCUS for one that takes it itself), which
//! Smithay's X11 surface does as it enters.

use std::{borrow::Cow, sync::Arc};

use smithay::{
    backend::input::{InputTime, KeyState},
    desktop::PopupKind,
    input::{
        Seat,
        dnd::{DndFocus, OfferData, Source},
        keyboard::{KeyboardTarget, KeysymHandle, ModifiersState},
        pointer::{
            AxisFrame, ButtonEvent, GestureHoldBeginEvent, GestureHoldEndEvent, GesturePinchBeginEvent, GesturePinchEndEvent, GesturePinchUpdateEvent,
            GestureSwipeBeginEvent, GestureSwipeEndEvent, GestureSwipeUpdateEvent, MotionEvent, PointerTarget, RelativeMotionEvent,
        },
        touch::{DownEvent, FrameMarker, MotionEvent as TouchMotionEvent, OrientationEvent, ShapeEvent, TouchTarget, UpEvent},
    },
    reexports::wayland_server::{DisplayHandle, protocol::wl_surface::WlSurface},
    utils::{IsAlive, Logical, Point, Serial},
    wayland::{seat::WaylandFocus, selection::data_device::WlOfferData},
    xwayland::{X11Surface, xwm::XwmOfferData},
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
    fn key(&self, seat: &Seat<App>, data: &mut App, key: KeysymHandle<'_>, state: KeyState, serial: Serial, time: InputTime) {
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

// ---- The pointer's and the fingers' focus ------------------------------
//
// The same two kinds: an X11 window is pointed at as one (Smithay's
// X11Surface), so a drag of data over it speaks XDND to it, and one that
// starts in X11 reaches Wayland windows (crate::xwayland). Everything else
// reaches its Wayland surface as before.

/// Each event to the surface or to the X11 window.
macro_rules! both {
    ($self:ident, $trait:ident :: $f:ident ( $($arg:expr),* )) => {
        match $self {
            Focus::Surface(s) => $trait::$f(s, $($arg),*),
            Focus::X11(x, _) => $trait::$f(x.as_ref(), $($arg),*),
        }
    };
}

impl PointerTarget<App> for Focus {
    fn enter(&self, seat: &Seat<App>, data: &mut App, event: &MotionEvent) {
        both!(self, PointerTarget::enter(seat, data, event))
    }
    fn motion(&self, seat: &Seat<App>, data: &mut App, event: &MotionEvent) {
        both!(self, PointerTarget::motion(seat, data, event))
    }
    fn relative_motion(&self, seat: &Seat<App>, data: &mut App, event: &RelativeMotionEvent) {
        both!(self, PointerTarget::relative_motion(seat, data, event))
    }
    fn button(&self, seat: &Seat<App>, data: &mut App, event: &ButtonEvent) {
        both!(self, PointerTarget::button(seat, data, event))
    }
    fn axis(&self, seat: &Seat<App>, data: &mut App, frame: AxisFrame) {
        both!(self, PointerTarget::axis(seat, data, frame))
    }
    fn frame(&self, seat: &Seat<App>, data: &mut App) {
        both!(self, PointerTarget::frame(seat, data))
    }
    fn gesture_swipe_begin(&self, seat: &Seat<App>, data: &mut App, event: &GestureSwipeBeginEvent) {
        both!(self, PointerTarget::gesture_swipe_begin(seat, data, event))
    }
    fn gesture_swipe_update(&self, seat: &Seat<App>, data: &mut App, event: &GestureSwipeUpdateEvent) {
        both!(self, PointerTarget::gesture_swipe_update(seat, data, event))
    }
    fn gesture_swipe_end(&self, seat: &Seat<App>, data: &mut App, event: &GestureSwipeEndEvent) {
        both!(self, PointerTarget::gesture_swipe_end(seat, data, event))
    }
    fn gesture_pinch_begin(&self, seat: &Seat<App>, data: &mut App, event: &GesturePinchBeginEvent) {
        both!(self, PointerTarget::gesture_pinch_begin(seat, data, event))
    }
    fn gesture_pinch_update(&self, seat: &Seat<App>, data: &mut App, event: &GesturePinchUpdateEvent) {
        both!(self, PointerTarget::gesture_pinch_update(seat, data, event))
    }
    fn gesture_pinch_end(&self, seat: &Seat<App>, data: &mut App, event: &GesturePinchEndEvent) {
        both!(self, PointerTarget::gesture_pinch_end(seat, data, event))
    }
    fn gesture_hold_begin(&self, seat: &Seat<App>, data: &mut App, event: &GestureHoldBeginEvent) {
        both!(self, PointerTarget::gesture_hold_begin(seat, data, event))
    }
    fn gesture_hold_end(&self, seat: &Seat<App>, data: &mut App, event: &GestureHoldEndEvent) {
        both!(self, PointerTarget::gesture_hold_end(seat, data, event))
    }
    fn leave(&self, seat: &Seat<App>, data: &mut App, serial: Serial, time: InputTime) {
        both!(self, PointerTarget::leave(seat, data, serial, time))
    }
}

impl TouchTarget<App> for Focus {
    fn down(&self, seat: &Seat<App>, data: &mut App, event: &DownEvent) {
        both!(self, TouchTarget::down(seat, data, event))
    }
    fn up(&self, seat: &Seat<App>, data: &mut App, event: &UpEvent) {
        both!(self, TouchTarget::up(seat, data, event))
    }
    fn motion(&self, seat: &Seat<App>, data: &mut App, event: &TouchMotionEvent) {
        both!(self, TouchTarget::motion(seat, data, event))
    }
    fn frame(&self, seat: &Seat<App>, data: &mut App, marker: FrameMarker) {
        both!(self, TouchTarget::frame(seat, data, marker))
    }
    fn cancel(&self, seat: &Seat<App>, data: &mut App, marker: FrameMarker) {
        both!(self, TouchTarget::cancel(seat, data, marker))
    }
    fn shape(&self, seat: &Seat<App>, data: &mut App, event: &ShapeEvent) {
        both!(self, TouchTarget::shape(seat, data, event))
    }
    fn orientation(&self, seat: &Seat<App>, data: &mut App, event: &OrientationEvent) {
        both!(self, TouchTarget::orientation(seat, data, event))
    }
    fn last_frame(&self, seat: &Seat<App>, data: &mut App) -> Option<FrameMarker> {
        both!(self, TouchTarget::last_frame(seat, data))
    }
}

/// What a drag offers the one it is over: a Wayland offer or XDND's.
pub enum Offer<S: Source> {
    Wayland(WlOfferData<S>),
    X11(XwmOfferData<S>),
}

impl<S: Source> OfferData for Offer<S> {
    fn disable(&self) {
        match self {
            Offer::Wayland(o) => o.disable(),
            Offer::X11(o) => o.disable(),
        }
    }
    fn drop(&self) {
        match self {
            Offer::Wayland(o) => o.drop(),
            Offer::X11(o) => o.drop(),
        }
    }
    fn validated(&self) -> bool {
        match self {
            Offer::Wayland(o) => o.validated(),
            Offer::X11(o) => o.validated(),
        }
    }
}

impl DndFocus<App> for Focus {
    type OfferData<S>
        = Offer<S>
    where
        S: Source;

    fn enter<S: Source>(&self, data: &mut App, dh: &DisplayHandle, source: Arc<S>, seat: &Seat<App>, at: Point<f64, Logical>, serial: &Serial) -> Option<Offer<S>> {
        match self {
            Focus::Surface(s) => DndFocus::enter(s, data, dh, source, seat, at, serial).map(Offer::Wayland),
            Focus::X11(x, _) => DndFocus::enter(x.as_ref(), data, dh, source, seat, at, serial).map(Offer::X11),
        }
    }
    fn motion<S: Source>(&self, data: &mut App, offer: Option<&mut Offer<S>>, seat: &Seat<App>, at: Point<f64, Logical>, time: InputTime) {
        match self {
            Focus::Surface(s) => DndFocus::motion(s, data, wayland_offer(offer), seat, at, time),
            Focus::X11(x, _) => DndFocus::motion(x.as_ref(), data, x11_offer(offer), seat, at, time),
        }
    }
    fn leave<S: Source>(&self, data: &mut App, offer: Option<&mut Offer<S>>, seat: &Seat<App>) {
        match self {
            Focus::Surface(s) => DndFocus::leave(s, data, wayland_offer(offer), seat),
            Focus::X11(x, _) => DndFocus::leave(x.as_ref(), data, x11_offer(offer), seat),
        }
    }
    fn drop<S: Source>(&self, data: &mut App, offer: Option<&mut Offer<S>>, seat: &Seat<App>) {
        match self {
            Focus::Surface(s) => DndFocus::drop(s, data, wayland_offer(offer), seat),
            Focus::X11(x, _) => DndFocus::drop(x.as_ref(), data, x11_offer(offer), seat),
        }
    }
}

/// The offer of the kind the target speaks: none for the other kind.
fn wayland_offer<S: Source>(offer: Option<&mut Offer<S>>) -> Option<&mut WlOfferData<S>> {
    match offer {
        Some(Offer::Wayland(o)) => Some(o),
        _ => None,
    }
}
fn x11_offer<S: Source>(offer: Option<&mut Offer<S>>) -> Option<&mut XwmOfferData<S>> {
    match offer {
        Some(Offer::X11(o)) => Some(o),
        _ => None,
    }
}

impl App {
    /// What the pointer or a finger is on, as the seat is told it: an X11
    /// window (a laid-out one or an override-redirect one) as itself.
    pub fn pointed(&self, surface: WlSurface) -> Focus {
        let x11 = self
            .windows
            .values()
            .filter_map(|w| w.toplevel.x11())
            .chain(self.x11.overlays.iter().map(|(w, _)| w))
            .find(|x| x.wl_surface().as_ref() == Some(&surface))
            .cloned();
        match x11 {
            Some(x) => Focus::X11(Box::new(x), surface),
            None => Focus::Surface(surface),
        }
    }
}
