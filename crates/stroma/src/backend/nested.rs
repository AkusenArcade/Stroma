//! A window of the compositor around: Stroma's screen while it is built.
use std::ptr::NonNull;

use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, FrameCallbackData},
    delegate_registry,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::LoopHandle,
        calloop_wayland_source::WaylandSource,
        client::{
            Connection, Proxy, QueueHandle,
            globals::registry_queue_init,
            protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_surface},
        },
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers},
        pointer::{PointerEvent, PointerEventKind, PointerHandler},
    },
    shell::{
        WaylandSurface,
        xdg::{
            XdgShell,
            window::{Window, WindowConfigure, WindowDecorations, WindowHandler},
        },
    },
};

use smithay_client_toolkit::reexports::protocols::wp::keyboard_shortcuts_inhibit::zv1::client::zwp_keyboard_shortcuts_inhibit_manager_v1::ZwpKeyboardShortcutsInhibitManagerV1;

use crate::{App, SCREEN, backend::Backend};

/// User data for host objects whose events Stroma does not need.
struct Quiet;

impl<I: Proxy> smithay_client_toolkit::dispatch2::Dispatch2<I, App> for Quiet {
    fn event(&self, _: &mut App, _: &I, _: I::Event, _: &Connection, _: &QueueHandle<App>) {}
}

pub struct Nested {
    conn: Connection,
    qh: QueueHandle<App>,
    registry: RegistryState,
    seats: SeatState,
    outputs: OutputState,
    window: Window,
    _compositor: CompositorState,
    _xdg: XdgShell,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    /// The host's keyboard-shortcuts-inhibit, if it has one: while Stroma's
    /// window has the keyboard, the host's own keys reach Stroma (Super+Alt
    /// is Bioma's in both, and would open the host's shell's cells).
    inhibit: Option<ZwpKeyboardShortcutsInhibitManagerV1>,
    configured: bool,
    waiting: bool,
    wanted: bool,
}

impl Nested {
    pub fn open(events: LoopHandle<'static, App>, renderer: &genoma_render::Renderer) -> Result<Nested, String> {
        let conn = Connection::connect_to_env().map_err(|e| format!("no compositor around to nest in: {e}"))?;
        let (globals, queue) = registry_queue_init(&conn).map_err(|e| e.to_string())?;
        let qh = queue.handle();
        WaylandSource::new(conn.clone(), queue).insert(events).map_err(|e| e.to_string())?;
        let compositor = CompositorState::bind(&globals, &qh).map_err(|e| e.to_string())?;
        let xdg = XdgShell::bind(&globals, &qh).map_err(|e| e.to_string())?;
        let window = xdg.create_window(compositor.create_surface(&qh), WindowDecorations::RequestServer, &qh);
        window.set_title("Stroma");
        window.set_app_id("dev.akusen.stroma");
        window.commit();
        let display = NonNull::new(conn.backend().display_ptr().cast()).ok_or("no display")?;
        let surface = NonNull::new(window.wl_surface().id().as_ptr().cast()).ok_or("no surface")?;
        unsafe { renderer.create_target(SCREEN, display, surface) };
        Ok(Nested {
            registry: RegistryState::new(&globals),
            seats: SeatState::new(&globals, &qh),
            outputs: OutputState::new(&globals, &qh),
            window,
            _compositor: compositor,
            _xdg: xdg,
            keyboard: None,
            pointer: None,
            inhibit: globals.bind(&qh, 1..=1, Quiet).ok(),
            configured: false,
            waiting: false,
            wanted: true,
            conn,
            qh,
        })
    }

    pub fn redraw(&mut self) {
        self.wanted = true;
    }

    /// Whether the compositor around can be asked to let its keys through
    /// while Stroma's window has the keyboard.
    pub fn host_keys_through(&self) -> bool {
        self.inhibit.is_some()
    }

    pub fn idle(&mut self) {
        self.wanted = false;
    }

    pub fn ready(&self) -> bool {
        self.free() && self.wanted
    }

    /// The window configured and its last frame shown.
    pub fn free(&self) -> bool {
        self.configured && !self.waiting
    }

    pub fn ask_frame(&mut self) {
        self.wanted = false;
        self.waiting = true;
        let s = self.window.wl_surface();
        s.frame(&self.qh, FrameCallbackData(s.clone()));
        let _ = self.conn.flush();
    }

    pub fn flush(&self) {
        let _ = self.conn.flush();
    }
}

impl App {
    fn nested(&mut self) -> &mut Nested {
        match &mut self.backend {
            Backend::Nested(n) => n,
            _ => unreachable!("only a nested Stroma hears from a compositor around"),
        }
    }
}

impl CompositorHandler for App {
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<App>, _: &wl_surface::WlSurface, _: i32) {}
    fn transform_changed(&mut self, _: &Connection, _: &QueueHandle<App>, _: &wl_surface::WlSurface, _: wl_output::Transform) {}
    fn frame(&mut self, _: &Connection, _: &QueueHandle<App>, _: &wl_surface::WlSurface, _: u32) {
        self.nested().waiting = false;
        if self.scene.transitioning() {
            self.nested().wanted = true;
        }
    }
    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<App>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<App>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
}

impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.nested().outputs
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<App>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<App>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<App>, _: wl_output::WlOutput) {}
}

impl WindowHandler for App {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<App>, _: &Window) {
        self.exit = true;
    }
    fn configure(&mut self, _: &Connection, _: &QueueHandle<App>, _: &Window, c: WindowConfigure, _: u32) {
        let n = self.nested();
        n.configured = true;
        n.wanted = true;
        let w = c.new_size.0.map_or(1280, |v| v.get());
        let h = c.new_size.1.map_or(720, |v| v.get());
        self.resize(w, h);
    }
}

impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.nested().seats
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<App>, _: wl_seat::WlSeat) {}
    fn new_capability(&mut self, _: &Connection, qh: &QueueHandle<App>, seat: wl_seat::WlSeat, c: Capability) {
        let n = self.nested();
        if c == Capability::Keyboard && n.keyboard.is_none() {
            n.keyboard = n.seats.get_keyboard(qh, &seat, None).ok();
            if let Some(m) = &n.inhibit {
                // Kept as long as the window: the host drops it with it.
                let _ = m.inhibit_shortcuts(n.window.wl_surface(), &seat, qh, Quiet);
            }
        }
        if c == Capability::Pointer && n.pointer.is_none() {
            n.pointer = n.seats.get_pointer(qh, &seat).ok();
        }
    }
    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<App>, _: wl_seat::WlSeat, _: Capability) {}
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<App>, _: wl_seat::WlSeat) {}
}

impl KeyboardHandler for App {
    fn enter(&mut self, _: &Connection, _: &QueueHandle<App>, _: &wl_keyboard::WlKeyboard, _: &wl_surface::WlSurface, _: u32, _: &[u32], _: &[Keysym]) {}
    fn leave(&mut self, _: &Connection, _: &QueueHandle<App>, _: &wl_keyboard::WlKeyboard, _: &wl_surface::WlSurface, _: u32) {}
    fn press_key(&mut self, _: &Connection, _: &QueueHandle<App>, _: &wl_keyboard::WlKeyboard, _: u32, e: KeyEvent) {
        self.input(stroma_ipc::Input::Key { code: e.raw_code, pressed: true });
    }
    fn repeat_key(&mut self, _: &Connection, _: &QueueHandle<App>, _: &wl_keyboard::WlKeyboard, _: u32, _: KeyEvent) {}
    fn release_key(&mut self, _: &Connection, _: &QueueHandle<App>, _: &wl_keyboard::WlKeyboard, _: u32, e: KeyEvent) {
        self.input(stroma_ipc::Input::Key { code: e.raw_code, pressed: false });
    }
    fn update_modifiers(&mut self, _: &Connection, _: &QueueHandle<App>, _: &wl_keyboard::WlKeyboard, _: u32, _: Modifiers, _: RawModifiers, _: u32) {}
}

impl PointerHandler for App {
    fn pointer_frame(&mut self, _: &Connection, _: &QueueHandle<App>, _: &wl_pointer::WlPointer, events: &[PointerEvent]) {
        use stroma_ipc::Input;
        for e in events {
            let (x, y) = e.position;
            match &e.kind {
                // Only Stroma's own cursor shows over its window.
                PointerEventKind::Enter { serial } => {
                    if let Some(p) = &self.nested().pointer {
                        p.set_cursor(*serial, None, 0, 0);
                    }
                    self.input(Input::Motion { x, y });
                }
                PointerEventKind::Motion { .. } => self.input(Input::Motion { x, y }),
                PointerEventKind::Press { button, .. } => self.input(Input::Button { button: *button, pressed: true }),
                PointerEventKind::Release { button, .. } => self.input(Input::Button { button: *button, pressed: false }),
                PointerEventKind::Axis { horizontal, vertical, .. } => {
                    if horizontal.absolute != 0.0 || horizontal.value120 != 0 {
                        self.input(Input::HAxis { dx: horizontal.absolute, steps: horizontal.value120 });
                    }
                    if vertical.absolute != 0.0 || vertical.value120 != 0 {
                        self.input(Input::Axis { dy: vertical.absolute, steps: vertical.value120 });
                    }
                }
                _ => {}
            }
        }
    }
}

delegate_registry!(App);
impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.nested().registry
    }
    registry_handlers![OutputState, SeatState];
}
smithay_client_toolkit::delegate_dispatch2!(App);
