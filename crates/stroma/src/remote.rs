//! A remote desktop (`org.freedesktop.impl.portal.RemoteDesktop`, version
//! 2; plan, phase 3): a program that types and moves the pointer on this
//! desktop — a remote-control program, Deskflow, lan-mouse through the
//! portal — and, when it asks for a source too, shares a screen.
//!
//! Its Start asks first, as any program does (crate::permissions, `input`;
//! the shell's question, its app id for a name); allowed, and with sources
//! selected, the source is chosen in the overview as a cast's is
//! (crate::casting). Then its input comes in through the portal's Notify
//! calls or through a libei connection of its own (ConnectToEIS, Smithay's
//! `EiInput`: a seat with what it selected — a keyboard of Stroma's keymap,
//! a pointer, an absolute one and touch over the monitors), the way a
//! device's does, recordings included. Closed, its connection goes.

use std::os::{fd::OwnedFd, unix::net::UnixStream};

use futures_channel::oneshot;
use smithay::{
    backend::{
        input::{AbsolutePositionEvent, Axis, ButtonState, InputEvent, KeyState, KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent, PointerMotionEvent, TouchEvent},
        libei::{EiInput, EiInputEvent, EiRegion},
    },
    reexports::calloop::RegistrationToken,
    utils::Rectangle,
};
use stroma_ipc::{Input, Power};

use crate::{
    App,
    cast::Source,
    casting::Reply,
    permissions::{Held, May},
    portal::{self, Notify, RemoteStarted},
};

/// A remote desktop's session, beside its cast's.
#[derive(Default)]
pub struct Remote {
    /// What it may drive (portal::KEYBOARD, POINTER, TOUCHSCREEN).
    pub devices: u32,
    /// Its Start was allowed: its input goes in.
    pub allowed: bool,
    /// Its libei connection, while it has one.
    eis: Option<RegistrationToken>,
    /// A keysym pressed through Shift: let go with it.
    shifted: Vec<i32>,
}

/// evdev's left Shift.
const SHIFT: u32 = 42;

impl App {
    pub(crate) fn remote_start(&mut self, session: String, reply: oneshot::Sender<Result<RemoteStarted, u32>>) {
        let Some(app_id) = self.casting.sessions.get(&session).filter(|s| s.remote.is_some()).map(|s| s.app_id.clone()) else {
            let _ = reply.send(Err(portal::FAILED));
            return;
        };
        match self.may_portal(&session, &app_id, Power::Input) {
            May::Yes => self.remote_go(session, reply),
            May::No => {
                let _ = reply.send(Err(portal::CANCELLED));
            }
            May::Wait(id) => self.hold(
                id,
                Held::Then(Box::new(move |app: &mut App, yes: bool| {
                    if yes {
                        app.remote_go(session, reply);
                    } else {
                        let _ = reply.send(Err(portal::CANCELLED));
                    }
                })),
            ),
        }
    }

    /// Allowed: its input goes in from now on, and a source is chosen when
    /// it selected sources.
    fn remote_go(&mut self, session: String, reply: oneshot::Sender<Result<RemoteStarted, u32>>) {
        let Some(s) = self.casting.sessions.get_mut(&session) else {
            let _ = reply.send(Err(portal::CANCELLED));
            return;
        };
        let chosen = s.selection.chosen;
        let Some(r) = s.remote.as_mut() else { return };
        r.allowed = true;
        if r.devices == 0 {
            r.devices = portal::KEYBOARD | portal::POINTER;
        }
        let devices = r.devices;
        log::info!("remote desktop {session}: allowed, devices {devices}");
        if !chosen {
            let _ = reply.send(Ok(RemoteStarted { devices, stream: None }));
            return;
        }
        self.portal_start(session, Reply::new(move |r| reply.send(r.map(|s| RemoteStarted { devices, stream: Some(s) })).is_ok()));
    }

    pub(crate) fn remote_closed(&mut self, s: crate::casting::Session) {
        if let Some(token) = s.remote.and_then(|r| r.eis) {
            self.server.events.remove(token);
        }
    }

    /// May this session drive these devices now.
    fn remote_may(&self, session: &str, devices: u32) -> bool {
        self.casting.sessions.get(session).and_then(|s| s.remote.as_ref()).is_some_and(|r| r.allowed && r.devices & devices != 0)
    }

    /// A point of a stream's picture (pixels), on the layout: a monitor's
    /// or a room's from its head's corner, a window's from where it is.
    fn stream_point(&self, session: &str, x: f64, y: f64) -> Option<(f64, f64)> {
        let cast = self.casting.casts.iter().find(|c| c.session == session)?;
        let head = match &cast.source {
            Source::Monitor(name) => self.heads.iter().position(|h| &h.name == name)?,
            Source::Room(room) => {
                let m = self.space.monitor_of_room(*room)?;
                self.heads.iter().position(|h| h.monitor == m)?
            }
            Source::Window(id) => {
                let w = self.window_records().into_iter().find(|w| w.id == *id)?;
                let room = stroma_space::RoomId(w.room);
                let m = self.space.monitor_of_room(room)?;
                let h = self.heads.iter().find(|h| h.monitor == m)?;
                return Some((f64::from(h.at.0) + w.place[0] + x / h.scale, f64::from(h.at.1) + w.place[1] + y / h.scale));
            }
        };
        let h = &self.heads[head];
        Some((f64::from(h.at.0) + x / h.scale, f64::from(h.at.1) + y / h.scale))
    }

    pub(crate) fn remote_notify(&mut self, session: &str, notify: Notify) {
        let need = match notify {
            Notify::Key { .. } | Notify::Keysym { .. } => portal::KEYBOARD,
            Notify::TouchDown { .. } | Notify::TouchMotion { .. } | Notify::TouchUp { .. } => portal::TOUCHSCREEN,
            _ => portal::POINTER,
        };
        if !self.remote_may(session, need) {
            return;
        }
        let input = match notify {
            Notify::Motion { dx, dy } => Input::Relative { dx, dy, ux: dx, uy: dy },
            Notify::Absolute { x, y, .. } => {
                let Some((x, y)) = self.stream_point(session, x, y) else { return };
                Input::Motion { x, y }
            }
            Notify::Button { button, pressed } => Input::Button { button: button.max(0) as u32, pressed },
            Notify::Axis { dx, dy } => {
                if dx != 0.0 {
                    self.input(Input::HAxis { dx, steps: 0 });
                }
                if dy == 0.0 {
                    return;
                }
                Input::Axis { dy, steps: 0 }
            }
            // A notch as a wheel's: 15 units of distance.
            Notify::AxisDiscrete { axis: 1, steps } => Input::HAxis { dx: f64::from(steps) * 15.0, steps: steps * 120 },
            Notify::AxisDiscrete { steps, .. } => Input::Axis { dy: f64::from(steps) * 15.0, steps: steps * 120 },
            Notify::Key { code, pressed } => Input::Key { code: code.max(0) as u32, pressed },
            Notify::Keysym { sym, pressed } => return self.remote_keysym(session, sym, pressed),
            Notify::TouchDown { slot, x, y, .. } => {
                let Some((x, y)) = self.stream_point(session, x, y) else { return };
                self.input(Input::TouchDown { slot, x, y });
                Input::TouchFrame
            }
            Notify::TouchMotion { slot, x, y, .. } => {
                let Some((x, y)) = self.stream_point(session, x, y) else { return };
                self.input(Input::TouchMotion { slot, x, y });
                Input::TouchFrame
            }
            Notify::TouchUp { slot } => {
                self.input(Input::TouchUp { slot });
                Input::TouchFrame
            }
        };
        self.input(input);
    }

    /// A keysym as the key of Stroma's keymap that gives it: on its first
    /// level as it is, on the second with Shift held around it.
    fn remote_keysym(&mut self, session: &str, sym: i32, pressed: bool) {
        let Some(k) = self.server.seat.get_keyboard() else { return };
        let found = k.with_xkb_state(self, |ctx| {
            let xkb = ctx.xkb().lock().ok()?;
            // SAFETY: only read, never changed.
            let keymap = unsafe { xkb.keymap() };
            let layout = unsafe { xkb.state() }.serialize_layout(smithay::input::keyboard::xkb::STATE_LAYOUT_EFFECTIVE);
            let mut found = None;
            keymap.key_for_each(|map, code| {
                if found.is_some() {
                    return;
                }
                for level in 0..map.num_levels_for_key(code, layout).min(2) {
                    if map.key_get_syms_by_level(code, layout, level).iter().any(|s| s.raw() == sym as u32) {
                        found = Some((code.raw().saturating_sub(8), level == 1));
                        return;
                    }
                }
            });
            found
        });
        let Some((code, shifted)) = found else {
            log::debug!("remote desktop: keysym {sym:#x} is on no key");
            return;
        };
        if pressed {
            if shifted {
                self.input(Input::Key { code: SHIFT, pressed: true });
                if let Some(r) = self.casting.sessions.get_mut(session).and_then(|s| s.remote.as_mut()) {
                    r.shifted.push(sym);
                }
            }
            self.input(Input::Key { code, pressed: true });
        } else {
            self.input(Input::Key { code, pressed: false });
            let was = self.casting.sessions.get_mut(session).and_then(|s| s.remote.as_mut()).and_then(|r| {
                let i = r.shifted.iter().position(|s| *s == sym)?;
                Some(r.shifted.remove(i))
            });
            if was.is_some() {
                self.input(Input::Key { code: SHIFT, pressed: false });
            }
        }
    }

    /// A libei connection of the session's own: its end for the program.
    pub(crate) fn connect_eis(&mut self, session: &str) -> Result<OwnedFd, String> {
        if !self.remote_may(session, portal::KEYBOARD | portal::POINTER | portal::TOUCHSCREEN) {
            return Err("the session has not been allowed to drive anything".into());
        }
        let (ours, theirs) = UnixStream::pair().map_err(|e| e.to_string())?;
        let context = smithay::reexports::reis::eis::Context::new(ours).map_err(|e| e.to_string())?;
        let name = session.to_owned();
        let token = self
            .server
            .events
            .insert_source(EiInput::new(context), move |event, connection, app: &mut App| match event {
                EiInputEvent::Connected => {
                    let devices = app.casting.sessions.get(&name).and_then(|s| s.remote.as_ref()).map_or(0, |r| r.devices);
                    let seat = connection.add_seat("stroma");
                    if devices & portal::KEYBOARD != 0 {
                        let keyboard = app.config.config().input.keyboard.clone();
                        if let Err(e) = seat.add_keyboard("Stroma keyboard", crate::server::xkb(&keyboard)) {
                            log::warn!("remote desktop: the keyboard not given: {e:?}");
                        }
                    }
                    let regions = app.eis_regions();
                    if devices & portal::POINTER != 0 {
                        seat.add_pointer("Stroma pointer");
                        seat.add_pointer_absolute("Stroma absolute pointer", &regions);
                    }
                    if devices & portal::TOUCHSCREEN != 0 {
                        seat.add_touch("Stroma touch", &regions);
                    }
                    let _ = connection.flush();
                    log::info!("remote desktop {name}: libei connected ({:?})", connection.name());
                }
                EiInputEvent::Disconnected => log::info!("remote desktop {name}: libei gone"),
                EiInputEvent::Event(e) => {
                    if app.remote_may(&name, portal::KEYBOARD | portal::POINTER | portal::TOUCHSCREEN) {
                        app.ei_input(e);
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        if let Some(r) = self.casting.sessions.get_mut(session).and_then(|s| s.remote.as_mut())
            && let Some(old) = r.eis.replace(token)
        {
            self.server.events.remove(old);
        }
        Ok(theirs.into())
    }

    /// The monitors, as an absolute pointer and touch reach them.
    fn eis_regions(&self) -> Vec<EiRegion> {
        self.heads
            .iter()
            .map(|h| EiRegion {
                rect: Rectangle::new((h.at.0, h.at.1).into(), (h.size.0 as i32, h.size.1 as i32).into()),
                scale: h.scale as f32,
                mapping_id: Some(h.name.clone()),
            })
            .collect()
    }

    /// A libei event, as Stroma's own input: points are the layout's.
    fn ei_input(&mut self, event: InputEvent<EiInput>) {
        let slot = |s: smithay::backend::input::TouchSlot| i32::from(s).max(0) as u32;
        let input = match event {
            InputEvent::Keyboard { event } => Input::Key { code: event.key_code().raw().saturating_sub(8), pressed: event.state() == KeyState::Pressed },
            InputEvent::PointerMotion { event } => Input::Relative { dx: event.delta_x(), dy: event.delta_y(), ux: event.delta_x_unaccel(), uy: event.delta_y_unaccel() },
            InputEvent::PointerMotionAbsolute { event } => {
                let (x, y) = self.onto_heads(event.x(), event.y());
                Input::Motion { x, y }
            }
            InputEvent::PointerButton { event } => Input::Button { button: event.button_code(), pressed: event.state() == ButtonState::Pressed },
            InputEvent::PointerAxis { event } => {
                let dx = event.amount(Axis::Horizontal).unwrap_or(0.0);
                let hsteps = event.amount_v120(Axis::Horizontal).unwrap_or(0.0) as i32;
                if dx != 0.0 || hsteps != 0 {
                    self.input(Input::HAxis { dx, steps: hsteps });
                }
                let dy = event.amount(Axis::Vertical).unwrap_or(0.0);
                let steps = event.amount_v120(Axis::Vertical).unwrap_or(0.0) as i32;
                if dy == 0.0 && steps == 0 {
                    return;
                }
                Input::Axis { dy, steps }
            }
            InputEvent::TouchDown { event } => {
                let (x, y) = self.onto_heads(event.x(), event.y());
                Input::TouchDown { slot: slot(event.slot()), x, y }
            }
            InputEvent::TouchMotion { event } => {
                let (x, y) = self.onto_heads(event.x(), event.y());
                Input::TouchMotion { slot: slot(event.slot()), x, y }
            }
            InputEvent::TouchUp { event } => Input::TouchUp { slot: slot(event.slot()) },
            InputEvent::TouchFrame { .. } => Input::TouchFrame,
            InputEvent::TouchCancel { .. } => Input::TouchCancel,
            _ => return,
        };
        self.input(input);
    }
}
