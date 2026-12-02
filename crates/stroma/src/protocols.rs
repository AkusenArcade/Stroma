//! The protocols Smithay carries whole, each given what it needs from
//! Stroma: the clipboard for clipboard managers (data-control, both
//! tongues) and the middle click (primary selection); idleness and what
//! holds it off; cursor shapes; fractional scale; keys a client may keep
//! from Stroma's binds; pointer gestures, relative motion and constraints
//! (games); text input, and input methods (an IME's candidate popup drawn
//! over the field it writes into); virtual keyboards; the list of windows
//! for docks; activation, with which a program started from Bioma comes to
//! the front; content types; windows of other clients named as parents
//! (xdg-foreign: a portal's dialog over its program); and buffers of one
//! colour.

use std::collections::{HashMap, HashSet};

use smithay::{
    delegate_cursor_shape, delegate_data_control, delegate_ext_data_control, delegate_foreign_toplevel_list, delegate_fractional_scale, delegate_idle_inhibit,
    delegate_idle_notify, delegate_keyboard_shortcuts_inhibit, delegate_pointer_constraints, delegate_pointer_gestures, delegate_primary_selection,
    delegate_input_method_manager, delegate_relative_pointer, delegate_text_input_manager, delegate_virtual_keyboard_manager, delegate_xdg_activation,
    input::pointer::PointerHandle,
    reexports::{
        calloop::LoopHandle,
        wayland_server::{DisplayHandle, Resource, backend::ObjectId, protocol::wl_surface::WlSurface},
    },
    desktop::{PopupKind, PopupManager},
    utils::{Logical, Point, Rectangle},
    wayland::{
        cursor_shape::CursorShapeManagerState,
        foreign_toplevel_list::{ForeignToplevelHandle, ForeignToplevelListHandler, ForeignToplevelListState},
        fractional_scale::{FractionalScaleHandler, FractionalScaleManagerState, with_fractional_scale},
        idle_inhibit::{IdleInhibitHandler, IdleInhibitManagerState},
        idle_notify::{IdleNotifierHandler, IdleNotifierState},
        input_method::{InputMethodHandler, InputMethodManagerState, PopupSurface as ImePopup},
        keyboard_shortcuts_inhibit::{KeyboardShortcutsInhibitHandler, KeyboardShortcutsInhibitState, KeyboardShortcutsInhibitor},
        pointer_constraints::{PointerConstraintsHandler, PointerConstraintsState},
        pointer_gestures::PointerGesturesState,
        relative_pointer::RelativePointerManagerState,
        selection::{
            ext_data_control::{DataControlHandler as ExtDataControlHandler, DataControlState as ExtDataControlState},
            primary_selection::{PrimarySelectionHandler, PrimarySelectionState},
            wlr_data_control::{DataControlHandler, DataControlState},
        },
        text_input::TextInputManagerState,
        virtual_keyboard::VirtualKeyboardManagerState,
        xdg_activation::{XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData},
    },
};

use crate::App;

pub struct Protocols {
    primary: PrimarySelectionState,
    ext_data_control: ExtDataControlState,
    data_control: DataControlState,
    pub idle: IdleNotifierState<App>,
    _idle_inhibit: IdleInhibitManagerState,
    /// The surfaces holding idleness off now.
    inhibiting: HashSet<ObjectId>,
    _cursor_shape: CursorShapeManagerState,
    _fractional: FractionalScaleManagerState,
    shortcuts: KeyboardShortcutsInhibitState,
    _gestures: PointerGesturesState,
    _relative: RelativePointerManagerState,
    _constraints: PointerConstraintsState,
    _text_input: TextInputManagerState,
    _input_method: InputMethodManagerState,
    _virtual_keyboard: VirtualKeyboardManagerState,
    toplevels: ForeignToplevelListState,
    /// Each window's entry in the list of windows, by its surface.
    pub listed: HashMap<ObjectId, ForeignToplevelHandle>,
    activation: XdgActivationState,
    _presentation: smithay::wayland::presentation::PresentationState,
    _fifo: smithay::wayland::fifo::FifoManagerState,
    _commit_timing: smithay::wayland::commit_timing::CommitTimingManagerState,
    /// What a surface shows (a game, a video), as its client says.
    _content_type: smithay::wayland::content_type::ContentTypeState,
    /// A window of one client named as the parent of another's: a portal's
    /// dialog over the program that asked for it.
    foreign: smithay::wayland::xdg_foreign::XdgForeignState,
    /// Buffers of one colour, drawn stretched to their viewport.
    _single_pixel: smithay::wayland::single_pixel_buffer::SinglePixelBufferState,
}

impl Protocols {
    pub fn new(dh: &DisplayHandle, events: LoopHandle<'static, App>) -> Protocols {
        let primary = PrimarySelectionState::new::<App>(dh);
        Protocols {
            ext_data_control: ExtDataControlState::new::<App, _>(dh, Some(&primary), |_| true),
            data_control: DataControlState::new::<App, _>(dh, Some(&primary), |_| true),
            primary,
            idle: IdleNotifierState::new(dh, events),
            _idle_inhibit: IdleInhibitManagerState::new::<App>(dh),
            inhibiting: HashSet::new(),
            _cursor_shape: CursorShapeManagerState::new::<App>(dh),
            _fractional: FractionalScaleManagerState::new::<App>(dh),
            shortcuts: KeyboardShortcutsInhibitState::new::<App>(dh),
            _gestures: PointerGesturesState::new::<App>(dh),
            _relative: RelativePointerManagerState::new::<App>(dh),
            _constraints: PointerConstraintsState::new::<App>(dh),
            _text_input: TextInputManagerState::new::<App>(dh),
            _input_method: InputMethodManagerState::new::<App, _>(dh, |_| true),
            _virtual_keyboard: VirtualKeyboardManagerState::new::<App, _>(dh, |_| true),
            toplevels: ForeignToplevelListState::new::<App>(dh),
            // CLOCK_MONOTONIC: the clock the vertical blanks are told in.
            _presentation: smithay::wayland::presentation::PresentationState::new::<App>(dh, 1),
            // FIFO: a commit waiting on its barrier is held until the
            // picture that set it is on screen (crate::presentation).
            _fifo: smithay::wayland::fifo::FifoManagerState::new::<App>(dh),
            // Commit timers: held by Stroma until their time (crate::sync).
            _commit_timing: smithay::wayland::commit_timing::CommitTimingManagerState::unmanaged::<App>(dh),
            _content_type: smithay::wayland::content_type::ContentTypeState::new::<App>(dh),
            foreign: smithay::wayland::xdg_foreign::XdgForeignState::new::<App>(dh),
            _single_pixel: smithay::wayland::single_pixel_buffer::SinglePixelBufferState::new::<App>(dh),
            listed: HashMap::new(),
            activation: XdgActivationState::new::<App>(dh),
        }
    }
}

impl App {
    /// A window into the list docks read, or its title or program again.
    pub fn list_window(&mut self, surface: &WlSurface, title: &str, app_id: &str) {
        let p = &mut self.protocols;
        match p.listed.get(&surface.id()) {
            Some(h) => {
                h.send_title(title);
                h.send_app_id(app_id);
                h.send_done();
            }
            None => {
                let h = p.toplevels.new_toplevel::<App>(title, app_id);
                p.listed.insert(surface.id(), h);
            }
        }
    }

    pub fn unlist_window(&mut self, surface: &WlSurface) {
        if let Some(h) = self.protocols.listed.remove(&surface.id()) {
            self.protocols.toplevels.remove_toplevel(&h);
        }
    }

    /// Whether the keyboard's surface keeps Stroma's binds from it now (a
    /// remote desktop, a virtual machine): Escape-like keys still reach
    /// the client, and nothing of Stroma's runs.
    pub fn shortcuts_inhibited(&self) -> bool {
        use smithay::wayland::keyboard_shortcuts_inhibit::KeyboardShortcutsInhibitorSeat;
        let Some(surface) = self.server.seat.get_keyboard().and_then(|k| k.current_focus()).and_then(|f| f.surface()) else { return false };
        self.server.seat.keyboard_shortcuts_inhibitor_for_surface(&surface).is_some_and(|i| i.is_active())
    }

    /// Input happened: idleness starts over.
    pub fn active(&mut self) {
        let seat = self.server.seat.clone();
        self.protocols.idle.notify_activity(&seat);
    }
}

impl PrimarySelectionHandler for App {
    fn primary_selection_state(&self) -> &PrimarySelectionState {
        &self.protocols.primary
    }
}
impl ExtDataControlHandler for App {
    fn data_control_state(&self) -> &ExtDataControlState {
        &self.protocols.ext_data_control
    }
}
impl DataControlHandler for App {
    fn data_control_state(&self) -> &DataControlState {
        &self.protocols.data_control
    }
}

impl IdleNotifierHandler for App {
    fn idle_notifier_state(&mut self) -> &mut IdleNotifierState<App> {
        &mut self.protocols.idle
    }
}

// A video playing, a game: no idleness while one asks.
impl IdleInhibitHandler for App {
    fn inhibit(&mut self, surface: WlSurface) {
        self.protocols.inhibiting.insert(surface.id());
        let on = !self.protocols.inhibiting.is_empty();
        self.protocols.idle.set_is_inhibited(on);
    }
    fn uninhibit(&mut self, surface: WlSurface) {
        self.protocols.inhibiting.remove(&surface.id());
        let on = !self.protocols.inhibiting.is_empty();
        self.protocols.idle.set_is_inhibited(on);
    }
}

// Stroma's scale is 1 until outputs have their own (phase 2).
impl FractionalScaleHandler for App {
    fn new_fractional_scale(&mut self, surface: WlSurface) {
        with_states_scale(&surface, 1.0);
    }
}

fn with_states_scale(surface: &WlSurface, scale: f64) {
    smithay::wayland::compositor::with_states(surface, |s| with_fractional_scale(s, |f| f.set_preferred_scale(scale)));
}

impl KeyboardShortcutsInhibitHandler for App {
    fn keyboard_shortcuts_inhibit_state(&mut self) -> &mut KeyboardShortcutsInhibitState {
        &mut self.protocols.shortcuts
    }
    fn new_inhibitor(&mut self, inhibitor: KeyboardShortcutsInhibitor) {
        inhibitor.activate();
    }
}

// Locked or confined, the pointer is the client's: a game's camera.
impl PointerConstraintsHandler for App {
    fn new_constraint(&mut self, surface: &WlSurface, pointer: &PointerHandle<App>) {
        if pointer.current_focus().as_ref() == Some(surface) {
            self.constrain_pointer();
        }
    }
    fn cursor_position_hint(&mut self, surface: &WlSurface, _: &PointerHandle<App>, at: Point<f64, Logical>) {
        self.pointer_hint(surface, at);
    }
}

impl ForeignToplevelListHandler for App {
    fn foreign_toplevel_list_state(&mut self) -> &mut ForeignToplevelListState {
        &mut self.protocols.toplevels
    }
}

// A program started with a token (Bioma's launcher asks one) comes to the
// front: its window focused, its room shown.
impl XdgActivationHandler for App {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.protocols.activation
    }
    fn request_activation(&mut self, token: XdgActivationToken, data: XdgActivationTokenData, surface: WlSurface) {
        // A token older than ten seconds is a stale one.
        if data.timestamp.elapsed().as_secs() < 10 {
            self.activate(&surface);
        }
        self.protocols.activation.remove_token(&token);
    }
}

// Cursor shapes reach tablets too; Stroma has none to set a cursor on yet.
impl smithay::wayland::tablet_manager::TabletSeatHandler for App {}

delegate_primary_selection!(App);
smithay::delegate_presentation!(App);
smithay::delegate_fifo!(App);
smithay::delegate_commit_timing!(App);
smithay::delegate_content_type!(App);
smithay::delegate_xdg_foreign!(App);
smithay::delegate_single_pixel_buffer!(App);

impl smithay::wayland::xdg_foreign::XdgForeignHandler for App {
    fn xdg_foreign_state(&mut self) -> &mut smithay::wayland::xdg_foreign::XdgForeignState {
        &mut self.protocols.foreign
    }
}
delegate_ext_data_control!(App);
delegate_data_control!(App);
delegate_idle_notify!(App);
delegate_idle_inhibit!(App);
delegate_cursor_shape!(App);
delegate_fractional_scale!(App);
delegate_keyboard_shortcuts_inhibit!(App);
delegate_pointer_gestures!(App);
delegate_relative_pointer!(App);
delegate_pointer_constraints!(App);
delegate_text_input_manager!(App);
delegate_input_method_manager!(App);

impl InputMethodHandler for App {
    fn new_popup(&mut self, surface: ImePopup) {
        if let Err(e) = self.popups.manager.track_popup(PopupKind::from(surface)) {
            log::warn!("input method popup: {e}");
        }
    }

    fn popup_repositioned(&mut self, _: ImePopup) {
        self.layers_dirty = true;
        self.backend.redraw();
    }

    fn dismiss_popup(&mut self, surface: ImePopup) {
        if let Some(parent) = surface.get_parent().map(|p| p.surface.clone()) {
            let _ = PopupManager::dismiss_popup(&parent, &PopupKind::from(surface));
        }
    }

    /// The field's surface's own frame, which the candidates are placed by.
    fn parent_geometry(&self, parent: &WlSurface) -> Rectangle<i32, Logical> {
        smithay::wayland::compositor::with_states(parent, |s| {
            s.cached_state.get::<smithay::wayland::shell::xdg::SurfaceCachedState>().current().geometry
        })
        .unwrap_or_default()
    }
}
delegate_virtual_keyboard_manager!(App);
delegate_foreign_toplevel_list!(App);
delegate_xdg_activation!(App);
