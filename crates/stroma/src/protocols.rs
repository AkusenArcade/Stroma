//! The protocols Smithay carries whole, each given what it needs from
//! Stroma: the clipboard for clipboard managers (data-control, both
//! tongues) and the middle click (primary selection); idleness and what
//! holds it off; cursor shapes; fractional scale; keys a client may keep
//! from Stroma's binds; pointer gestures, relative motion and constraints
//! (games); text input, and input methods (an IME's candidate popup drawn
//! over the field it writes into); virtual keyboards; the list of windows
//! for docks; activation, with which a program started from Bioma comes to
//! the front; content types; windows of other clients named as parents
//! (xdg-foreign: a portal's dialog over its program); windows that say
//! they are dialogs (xdg-dialog-v1); and buffers of one colour.

use std::collections::HashMap;

use smithay::{
    backend::input::InputEvent,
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
        virtual_keyboard::{VirtualKeyboardBackend, VirtualKeyboardDevice, VirtualKeyboardHandler, VirtualKeyboardManagerState, VirtualKeyboardSpecialEvent},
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
    inhibiting: HashMap<ObjectId, usize>,
    _cursor_shape: CursorShapeManagerState,
    _fractional: FractionalScaleManagerState,
    shortcuts: KeyboardShortcutsInhibitState,
    _gestures: PointerGesturesState,
    _relative: RelativePointerManagerState,
    _constraints: PointerConstraintsState,
    _text_input: TextInputManagerState,
    _input_method: InputMethodManagerState,
    _virtual_keyboard: VirtualKeyboardManagerState,
    /// The program's keyboard whose keymap the seat has while it types
    /// (crate::protocols, `VirtualKeyboardHandler`): Stroma's own comes back
    /// at the next key of a real keyboard.
    pub typing_with: Option<VirtualKeyboardDevice>,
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
    /// Windows that say they are dialogs, with a parent or without.
    _dialogs: smithay::wayland::shell::xdg::dialog::XdgDialogState,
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
            inhibiting: HashMap::new(),
            _cursor_shape: CursorShapeManagerState::new::<App>(dh),
            _fractional: FractionalScaleManagerState::new::<App>(dh),
            shortcuts: KeyboardShortcutsInhibitState::new::<App>(dh),
            _gestures: PointerGesturesState::new::<App>(dh),
            _relative: RelativePointerManagerState::new::<App>(dh),
            _constraints: PointerConstraintsState::new::<App>(dh),
            _text_input: TextInputManagerState::new::<App>(dh),
            _input_method: InputMethodManagerState::new::<App, _>(dh, |_| true),
            _virtual_keyboard: VirtualKeyboardManagerState::new::<App, _>(dh, |_| true),
            typing_with: None,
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
            _dialogs: smithay::wayland::shell::xdg::dialog::XdgDialogState::new::<App>(dh),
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
    fn primary_selection_state(&mut self) -> &mut PrimarySelectionState {
        &mut self.protocols.primary
    }
}
impl ExtDataControlHandler for App {
    fn data_control_state(&mut self) -> &mut ExtDataControlState {
        &mut self.protocols.ext_data_control
    }
}
impl DataControlHandler for App {
    fn data_control_state(&mut self) -> &mut DataControlState {
        &mut self.protocols.data_control
    }
}

impl IdleNotifierHandler for App {
    fn idle_notifier_state(&mut self) -> &mut IdleNotifierState<App> {
        &mut self.protocols.idle
    }
}

// A video playing, a game: no idleness while one asks. A surface may hold
// several inhibitors: the last one taken back frees it.
impl IdleInhibitHandler for App {
    fn inhibit(&mut self, surface: WlSurface) {
        *self.protocols.inhibiting.entry(surface.id()).or_default() += 1;
        self.protocols.tell_inhibited();
    }
    fn uninhibit(&mut self, surface: WlSurface) {
        if let Some(n) = self.protocols.inhibiting.get_mut(&surface.id()) {
            *n -= 1;
            if *n == 0 {
                self.protocols.inhibiting.remove(&surface.id());
            }
        }
        self.protocols.tell_inhibited();
    }
}

impl Protocols {
    /// A surface gone, its inhibitors with it: Smithay tells only of those
    /// a program takes back, not of one that was killed.
    pub fn surface_gone(&mut self, surface: &WlSurface) {
        if self.inhibiting.remove(&surface.id()).is_some() {
            self.tell_inhibited();
        }
    }

    fn tell_inhibited(&mut self) {
        self.idle.set_is_inhibited(!self.inhibiting.is_empty());
    }
}

// A surface's scale is its head's: told as it is drawn (`tell_screen`);
// until then, the head the pointer is on, where a new window opens.
impl FractionalScaleHandler for App {
    fn new_fractional_scale(&mut self, surface: WlSurface) {
        let scale = self.heads.get(self.pointer_head()).map_or(1.0, |h| h.scale);
        smithay::wayland::compositor::with_states(&surface, |s| with_fractional_scale(s, |f| f.set_preferred_scale(scale)));
    }
}

/// A surface and those under it, drawn on `output`: told they are on that
/// screen alone (wl_surface's enter and leave) and the scale to draw at
/// (wp-fractional-scale's, and wl_surface's preferred buffer scale, its
/// whole number above). Each is sent only when it changed.
///
/// No transform is suggested for buffers (`transform` is not told on): a
/// buffer drawn turned (`buffer_transform`) would be shown as it is, as
/// Stroma does not turn pictures back. The panel's turn is Stroma's, on
/// the whole frame.
pub fn tell_screen(root: &WlSurface, output: &smithay::output::Output, all: &[smithay::output::Output], scale: f64, transform: smithay::utils::Transform) {
    let _ = transform;
    let transform = smithay::utils::Transform::Normal;
    use smithay::wayland::compositor::{TraversalAction, send_surface_state, with_surface_tree_downward};
    with_surface_tree_downward(
        root,
        (),
        |_, _, _| TraversalAction::DoChildren(()),
        |s, states, _| {
            for o in all.iter().filter(|o| *o != output) {
                o.leave(s);
            }
            output.enter(s);
            with_fractional_scale(states, |f| f.set_preferred_scale(scale));
            send_surface_state(s, states, scale.ceil() as i32, transform);
        },
        |_, _, _| true,
    );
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
        if pointer.current_focus().and_then(|f| f.surface()).as_ref() == Some(surface) {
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

/// A token made from what the person did: asked with an input event's
/// serial no older than the keyboard's last move, by the program the keys
/// go to or by the shell (a program with a layer surface: Bioma's
/// launcher, its dock, a notification clicked).
struct Earned(bool);

// A program started with a token (Bioma's launcher asks one) comes to the
// front: its window focused, its room shown. A token the person did not
// earn (a program unfocused asking for itself: Telegram at a message,
// Akusen 2026-12-09) brings nothing forward: the window is marked urgent,
// for the shell to say so, as niri has it.
impl XdgActivationHandler for App {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.protocols.activation
    }

    fn token_created(&mut self, _token: XdgActivationToken, data: XdgActivationTokenData) -> bool {
        let earned = self.earned(&data);
        data.user_data.insert_if_missing(|| Earned(earned));
        true
    }

    fn request_activation(&mut self, token: XdgActivationToken, data: XdgActivationTokenData, surface: WlSurface) {
        // A token older than ten seconds is a stale one.
        let earned = data.user_data.get::<Earned>().is_some_and(|e| e.0);
        if earned && data.timestamp.elapsed().as_secs() < 10 {
            self.activate(&surface);
        } else {
            log::info!("activation of {} not earned: marked urgent", data.app_id.as_deref().unwrap_or("a window"));
            self.mark_urgent(&surface);
        }
        self.protocols.activation.remove_token(&token);
    }
}

impl App {
    fn earned(&self, data: &XdgActivationTokenData) -> bool {
        let Some((serial, seat)) = &data.serial else { return false };
        let Some(seat) = smithay::input::Seat::<App>::from_resource(seat) else { return false };
        let Some(keyboard) = seat.get_keyboard() else { return false };
        if !keyboard.last_enter().is_some_and(|enter| serial.is_no_older_than(&enter)) {
            return false;
        }
        let Some(client) = data.client_id.clone() else { return false };
        let of = |s: &WlSurface| s.client().map(|c| c.id());
        let focused = keyboard.current_focus().and_then(|f| f.surface()).is_some_and(|s| of(&s) == Some(client.clone()));
        let shell = self.heads.iter().any(|h| smithay::desktop::layer_map_for_output(&h.output).layers().any(|l| of(l.wl_surface()) == Some(client.clone())));
        focused || shell
    }
}

// Cursor shapes reach tablets too; Stroma has none to set a cursor on yet.
impl smithay::input::tablet::TabletSeatHandler for App {
    type ToolFocus = WlSurface;
}


impl smithay::wayland::shell::xdg::dialog::XdgDialogHandler for App {
    fn dialog_hint_changed(&mut self, toplevel: smithay::wayland::shell::xdg::ToplevelSurface, _: smithay::wayland::shell::xdg::dialog::ToplevelDialogHint) {
        self.dialog_named(&toplevel);
    }
}

impl smithay::wayland::xdg_foreign::XdgForeignHandler for App {
    fn xdg_foreign_state(&mut self) -> &mut smithay::wayland::xdg_foreign::XdgForeignState {
        &mut self.protocols.foreign
    }
}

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

// Fields that ask for text: nothing more to do as they come and go.
impl smithay::wayland::text_input::TextInputActivation for App {}

/// A program's keyboard (wtype, an on-screen keyboard) types as it always
/// did: its keymap the seat's while it types, its keys straight to the
/// focused window and never Stroma's binds. Stroma's own keymap comes back
/// at the next key of a real keyboard (`App::key`).
impl VirtualKeyboardHandler for App {
    /// A program's keyboard asks first (crate::permissions, `input`): its
    /// keys are kept until it is answered, and dropped when it is denied.
    fn process_virtual_keyboard_event(&mut self, event: InputEvent<VirtualKeyboardBackend>) {
        let client = match &event {
            InputEvent::Keyboard { event } => smithay::backend::input::Event::device(event).client(),
            InputEvent::Special(VirtualKeyboardSpecialEvent::Modifiers { device, .. } | VirtualKeyboardSpecialEvent::KeymapChanged { device }) => device.client(),
            _ => None,
        };
        let Some(client) = client else { return };
        match self.may(&client, stroma_ipc::Power::Input) {
            crate::permissions::May::Yes => self.virtual_key(event),
            crate::permissions::May::No => {}
            crate::permissions::May::Wait(id) => self.hold(id, crate::permissions::Held::Key(event)),
        }
    }
}

impl App {
    /// A program's key, allowed.
    pub fn virtual_key(&mut self, event: InputEvent<VirtualKeyboardBackend>) {
        use smithay::backend::input::{Event, KeyboardKeyEvent};
        let Some(k) = self.server.seat.get_keyboard() else { return };
        match event {
            InputEvent::Special(VirtualKeyboardSpecialEvent::KeymapChanged { device }) if self.protocols.typing_with.as_ref() == Some(&device) => {
                // Taken again at its next key.
                self.protocols.typing_with = None;
            }
            InputEvent::Keyboard { event } => {
                let device = event.device();
                if !self.type_with(&device) {
                    return;
                }
                let serial = smithay::utils::SERIAL_COUNTER.next_serial();
                k.input_from_source::<(), _>(device.source(), self, event.key_code(), event.state(), serial, event.time(), |_, _, _| {
                    smithay::input::keyboard::FilterResult::Forward
                });
            }
            // The Shift of a first capital comes before its key: it takes the
            // keymap as a key does. Letting go of nothing takes nothing.
            InputEvent::Special(VirtualKeyboardSpecialEvent::Modifiers { device, mods_depressed, mods_latched, mods_locked, group })
                if self.protocols.typing_with.as_ref() == Some(&device) || (mods_depressed | mods_latched | mods_locked | group) != 0 =>
            {
                if !self.type_with(&device) {
                    return;
                }
                k.with_xkb_state(self, |mut c| c.set_modifier_mask(mods_depressed, mods_latched, mods_locked, group));
            }
            _ => {}
        }
    }
}

impl App {
    /// The seat's keymap a program's keyboard's, if it is not already.
    fn type_with(&mut self, device: &VirtualKeyboardDevice) -> bool {
        if self.protocols.typing_with.as_ref() == Some(device) {
            return true;
        }
        let Some(k) = self.server.seat.get_keyboard() else { return false };
        if let Some(keymap) = device.keymap()
            && let Err(e) = k.set_keymap_from_keymap_file(self, keymap)
        {
            log::warn!("a program's keyboard: its keymap refused: {e:?}");
            return false;
        }
        self.protocols.typing_with = Some(device.clone());
        true
    }

    /// A real keyboard's key: Stroma's keymap back if a program's typed last.
    pub fn keymap_back(&mut self) {
        if self.protocols.typing_with.take().is_none() {
            return;
        }
        let Some(k) = self.server.seat.get_keyboard() else { return };
        let keyboard = self.config.config().input.keyboard.clone();
        if let Err(e) = k.set_xkb_config(self, crate::server::xkb(&keyboard)) {
            log::warn!("the keymap not given back: {e:?}");
        }
    }
}
