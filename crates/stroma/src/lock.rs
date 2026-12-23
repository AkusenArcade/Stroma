//! The session lock (`ext-session-lock`): Bioma's lock screen, or hyprlock.
//! Locked, nothing of the session is drawn and no input reaches it: the
//! screen shows the lock surface over black, the keys and the pointer go to
//! it alone, and no bind runs. The client is told the session is locked
//! only once a frame showing nothing of it has been drawn, or at once while
//! the monitors are off. A lock whose
//! client dies without unlocking stays locked: black, untouchable, until
//! another lock client unlocks it.

use genoma_render::DrawList;
use smithay::{
    reexports::wayland_server::{DisplayHandle, protocol::wl_output::WlOutput, protocol::wl_surface::WlSurface},
    utils::SERIAL_COUNTER,
    wayland::session_lock::{LockSurface, SessionLockHandler, SessionLockManagerState, SessionLocker},
};

use smithay::output::Output;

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
    /// Told once every head has drawn a locked frame.
    locker: Option<SessionLocker>,
    /// The heads (by name) that have drawn a locked frame since locking.
    drawn: std::collections::HashSet<String>,
    /// The lock surfaces, one for each head the client covers: its output,
    /// the surface and what it shows.
    shown: Vec<(Output, LockSurface, Vec<Part>)>,
}

impl Lock {
    pub fn new(dh: &DisplayHandle) -> Lock {
        Lock { manager: SessionLockManagerState::new::<App, _>(dh, |_| true), state: State::Unlocked, locker: None, drawn: Default::default(), shown: Vec::new() }
    }

    pub fn is_locked(&self) -> bool {
        self.state != State::Unlocked
    }

    /// The lock surface on an output, while there is one.
    pub fn surface_on(&self, output: &Output) -> Option<&WlSurface> {
        self.shown.iter().find(|s| &s.0 == output).map(|s| s.1.wl_surface())
    }

    /// The first lock surface: the keyboard's, while the session is
    /// locked.
    pub fn surface(&self) -> Option<&WlSurface> {
        self.shown.first().map(|s| s.1.wl_surface())
    }

    /// Every lock surface and the output it is on.
    pub fn surfaces(&self) -> Vec<(Output, WlSurface)> {
        self.shown.iter().map(|s| (s.0.clone(), s.1.wl_surface().clone())).collect()
    }

    fn is_lock_surface(&self, surface: &WlSurface) -> bool {
        self.shown.iter().any(|s| s.1.wl_surface() == surface)
    }
}

impl App {
    /// A commit of the lock surface: its picture taken. False when it is
    /// not the lock surface's.
    pub fn lock_committed(&mut self, root: &WlSurface) -> bool {
        if !self.lock.is_lock_surface(root) {
            return false;
        }
        let parts = self.surfaces.committed(&self.renderer, root, (0.0, 0.0));
        if let Some(s) = self.lock.shown.iter_mut().find(|s| s.1.wl_surface() == root) {
            s.2 = parts;
        }
        self.layers_dirty = true;
        self.backend.redraw();
        true
    }

    /// Locked, a head's whole frame: black, and its lock surface over it.
    pub fn locked_frame(&mut self, head: usize) -> DrawList {
        let h = &mut self.heads[head];
        let mut list = h.black.draw_list(1.0);
        if let Some(s) = self.lock.shown.iter().find(|s| s.0 == h.output) {
            for p in &s.2 {
                crate::popups::push_part(&mut list, p, (0.0, 0.0));
            }
        }
        list
    }

    /// These heads drew a frame: once every head has drawn a locked one,
    /// the lock client may be told. Until then a head may still show the
    /// session, and so may a mirror of it (crate::mirror).
    pub fn lock_drawn(&mut self, heads: &[String]) {
        if self.lock.state != State::Locking {
            return;
        }
        self.lock.drawn.extend(heads.iter().cloned());
        if self.heads.iter().map(|h| &h.name).chain(self.mirrors.all.iter().map(|m| &m.spec.name)).all(|n| self.lock.drawn.contains(n)) {
            self.lock_taken();
        }
    }

    /// Asked while the monitors are off (the idle lock coming after the
    /// idle monitors, or a suspend then): they show nothing and draw
    /// nothing until they wake, and what they draw then is the lock's, so
    /// its client is told now. Waiting for a frame, it was never told:
    /// Bioma's guard took it for failed and ended it, and the monitors woke
    /// on black (Akusen, 2026-12-15).
    pub fn lock_unseen(&mut self) {
        if self.lock.state == State::Locking && self.backend.unseen() {
            self.lock_taken();
        }
    }

    fn lock_taken(&mut self) {
        if let Some(locker) = self.lock.locker.take() {
            locker.lock();
            self.lock.state = State::Locked;
            log::info!("session locked");
        }
    }

    /// The keyboard to the lock surface (the pointer's head's, else the
    /// first), if there is one; else nowhere.
    fn focus_lock(&mut self) {
        let output = self.heads[self.pointer_head()].output.clone();
        let surface = self.lock.surface_on(&output).or(self.lock.surface()).cloned();
        if let Some(k) = self.server.seat.get_keyboard() {
            k.set_focus(self, surface.map(crate::focus::Focus::from), SERIAL_COUNTER.next_serial());
        }
    }

    /// The heads changed: each lock surface told its head's size, those of
    /// a head gone dropped.
    pub fn resize_lock(&mut self) {
        let heads = &self.heads;
        self.lock.shown.retain(|(o, _, _)| heads.iter().any(|h| &h.output == o));
        for (o, s, _) in &self.lock.shown {
            if let Some(h) = heads.iter().find(|h| &h.output == o) {
                s.with_pending_state(|st| st.size = Some((h.size.0, h.size.1).into()));
                s.send_configure();
            }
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
        self.lock.drawn.clear();
        // Nothing of the session keeps a grab or the focus.
        if let Some(p) = self.server.seat.get_pointer() {
            p.unset_grab(self, SERIAL_COUNTER.next_serial(), smithay::backend::input::InputTime::now());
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
        for (_, s, _) in std::mem::take(&mut self.lock.shown) {
            self.surfaces.forget_surface(&self.renderer, s.wl_surface());
        }
        self.refocus();
        self.layers_dirty = true;
        self.backend.redraw();
    }

    fn new_surface(&mut self, surface: LockSurface, output: WlOutput) {
        let Some(head) = self.head_of_wl_output(&output) else {
            log::warn!("a lock surface for an output Stroma does not show");
            return;
        };
        let size = self.heads[head].size;
        surface.with_pending_state(|s| s.size = Some((size.0, size.1).into()));
        surface.send_configure();
        // Its program gone (killed, crashed), its last picture goes too: the
        // session stays locked, on black.
        smithay::wayland::compositor::add_destruction_hook::<App, _>(surface.wl_surface(), |app, gone| {
            if app.lock.is_lock_surface(gone) {
                log::warn!("a lock surface is gone: the session stays locked");
                app.surfaces.forget_surface(&app.renderer, gone);
                app.lock.shown.retain(|s| s.1.wl_surface() != gone);
                app.layers_dirty = true;
                app.backend.redraw();
            }
        });
        let output = self.heads[head].output.clone();
        self.lock.shown.retain(|s| s.0 != output);
        self.lock.shown.push((output, surface, Vec::new()));
        self.focus_lock();
    }
}

