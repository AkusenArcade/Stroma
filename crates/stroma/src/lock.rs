//! The session lock (`ext-session-lock`): Bioma's lock screen, or hyprlock.
//! Locked, nothing of the session is drawn and no input reaches it: the
//! screen shows the lock surface over black, the keys and the pointer go to
//! it alone, and no bind runs. The client is told the session is locked
//! only once a frame showing nothing of it has been drawn. A lock whose
//! client dies without unlocking stays locked: black, untouchable, until
//! another lock client unlocks it.

use genoma_render::DrawList;
use smithay::{
    delegate_session_lock,
    reexports::wayland_server::{DisplayHandle, protocol::wl_output::WlOutput, protocol::wl_surface::WlSurface},
    utils::SERIAL_COUNTER,
    wayland::session_lock::{LockSurface, SessionLockHandler, SessionLockManagerState, SessionLocker},
};

use crate::{App, surfaces::Part};

#[derive(Default, PartialEq, Eq, Clone, Copy, Debug)]
pub enum State {
    #[default]
    Unlocked,
    /// Asked; locked as soon as a frame without the session is drawn.
    Locking,
    Locked,
}

pub struct Lock {
    manager: SessionLockManagerState,
    pub state: State,
    /// Told once the first locked frame is drawn.
    locker: Option<SessionLocker>,
    /// The lock surface (one output today) and what it shows.
    surface: Option<LockSurface>,
    parts: Vec<Part>,
}

impl Lock {
    pub fn new(dh: &DisplayHandle) -> Lock {
        Lock { manager: SessionLockManagerState::new::<App, _>(dh, |_| true), state: State::Unlocked, locker: None, surface: None, parts: Vec::new() }
    }

    pub fn is_locked(&self) -> bool {
        self.state != State::Unlocked
    }

    /// The lock surface, while there is one.
    pub fn surface(&self) -> Option<&WlSurface> {
        self.surface.as_ref().map(|s| s.wl_surface())
    }
}

impl App {
    /// A commit of the lock surface: its picture taken. False when it is
    /// not the lock surface's.
    pub fn lock_committed(&mut self, root: &WlSurface) -> bool {
        if self.lock.surface() != Some(root) {
            return false;
        }
        self.lock.parts = self.surfaces.committed(&self.renderer, root, (0.0, 0.0));
        self.layers_dirty = true;
        self.backend.redraw();
        true
    }

    /// Locked, the whole frame: black, and the lock surface over it.
    pub fn locked_frame(&mut self) -> DrawList {
        let mut list = self.black.draw_list(1.0);
        for p in &self.lock.parts {
            crate::popups::push_part(&mut list, p, (0.0, 0.0));
        }
        list
    }

    /// A locked frame was drawn: the lock client may now be told.
    pub fn lock_drawn(&mut self) {
        if self.lock.state == State::Locking
            && let Some(locker) = self.lock.locker.take()
        {
            locker.lock();
            self.lock.state = State::Locked;
            log::info!("session locked");
        }
    }

    /// The keyboard to the lock surface, if there is one; else nowhere.
    fn focus_lock(&mut self) {
        let surface = self.lock.surface().cloned();
        if let Some(k) = self.server.seat.get_keyboard() {
            k.set_focus(self, surface, SERIAL_COUNTER.next_serial());
        }
    }

    /// The lock surface's output size changed: told its new size.
    pub fn resize_lock(&mut self) {
        if let Some(s) = &self.lock.surface {
            s.with_pending_state(|st| st.size = Some((self.size.0, self.size.1).into()));
            s.send_configure();
        }
    }
}

impl SessionLockHandler for App {
    fn lock_state(&mut self) -> &mut SessionLockManagerState {
        &mut self.lock.manager
    }

    fn lock(&mut self, confirmation: SessionLocker) {
        log::info!("session locking");
        self.lock.locker = Some(confirmation);
        self.lock.state = State::Locking;
        // Nothing of the session keeps a grab or the focus.
        if let Some(p) = self.server.seat.get_pointer() {
            p.unset_grab(self, SERIAL_COUNTER.next_serial(), 0);
        }
        if let Some(k) = self.server.seat.get_keyboard() {
            k.unset_grab(self);
        }
        self.focus_lock();
        self.layers_dirty = true;
        self.backend.redraw();
    }

    fn unlock(&mut self) {
        log::info!("session unlocked");
        self.lock.state = State::Unlocked;
        self.lock.locker = None;
        if let Some(s) = self.lock.surface.take() {
            self.surfaces.forget_surface(&self.renderer, s.wl_surface());
        }
        self.lock.parts.clear();
        self.refocus();
        self.layers_dirty = true;
        self.backend.redraw();
    }

    fn new_surface(&mut self, surface: LockSurface, _: WlOutput) {
        surface.with_pending_state(|s| s.size = Some((self.size.0, self.size.1).into()));
        surface.send_configure();
        // Its program gone (killed, crashed), its last picture goes too: the
        // session stays locked, on black.
        smithay::wayland::compositor::add_destruction_hook::<App, _>(surface.wl_surface(), |app, gone| {
            if app.lock.surface() == Some(gone) {
                log::warn!("the lock surface is gone: the session stays locked");
                app.surfaces.forget_surface(&app.renderer, gone);
                app.lock.surface = None;
                app.lock.parts.clear();
                app.layers_dirty = true;
                app.backend.redraw();
            }
        });
        self.lock.surface = Some(surface);
        self.focus_lock();
    }
}

delegate_session_lock!(App);
