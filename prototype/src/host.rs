//! The screen: a window of the compositor around, and its input.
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

use crate::{App, SCREEN};

pub struct Host {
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
    at: (f64, f64),
    configured: bool,
    waiting: bool,
    wanted: bool,
}

impl Host {
    pub fn open(events: LoopHandle<'static, App>, renderer: &genoma_render::Renderer) -> Host {
        let conn = Connection::connect_to_env().expect("a compositor around");
        let (globals, queue) = registry_queue_init(&conn).unwrap();
        let qh = queue.handle();
        WaylandSource::new(conn.clone(), queue).insert(events).unwrap();
        let compositor = CompositorState::bind(&globals, &qh).unwrap();
        let xdg = XdgShell::bind(&globals, &qh).unwrap();
        let window = xdg.create_window(compositor.create_surface(&qh), WindowDecorations::RequestServer, &qh);
        window.set_title("Protoma prototype");
        window.set_app_id("dev.akusen.protoma");
        window.commit();
        let display = NonNull::new(conn.backend().display_ptr().cast()).unwrap();
        let surface = NonNull::new(window.wl_surface().id().as_ptr().cast()).unwrap();
        unsafe { renderer.create_target(SCREEN, display, surface) };
        Host {
            registry: RegistryState::new(&globals),
            seats: SeatState::new(&globals, &qh),
            outputs: OutputState::new(&globals, &qh),
            window,
            _compositor: compositor,
            _xdg: xdg,
            keyboard: None,
            pointer: None,
            at: (0.0, 0.0),
            configured: false,
            waiting: false,
            wanted: true,
            conn,
            qh,
        }
    }

    pub fn redraw(&mut self) {
        self.wanted = true;
    }
    pub fn wanted(&self) -> bool {
        self.wanted
    }
    /// The last frame was shown and another is wanted.
    pub fn ready(&self) -> bool {
        self.configured && !self.waiting && self.wanted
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

impl CompositorHandler for App {
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<App>, _: &wl_surface::WlSurface, _: i32) {}
    fn transform_changed(&mut self, _: &Connection, _: &QueueHandle<App>, _: &wl_surface::WlSurface, _: wl_output::Transform) {}
    fn frame(&mut self, _: &Connection, _: &QueueHandle<App>, _: &wl_surface::WlSurface, _: u32) {
        self.host.waiting = false;
        // Transitions on their way, buffers to be given back.
        if self.scene_moving() {
            self.host.wanted = true;
        }
        self.renderer.when_done(|| {});
    }
    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<App>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<App>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
}

impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.host.outputs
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
        self.host.configured = true;
        self.host.wanted = true;
        let w = c.new_size.0.map_or(1200, |v| v.get());
        let h = c.new_size.1.map_or(700, |v| v.get());
        self.resize(w, h);
    }
}

impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.host.seats
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<App>, _: wl_seat::WlSeat) {}
    fn new_capability(&mut self, _: &Connection, qh: &QueueHandle<App>, seat: wl_seat::WlSeat, c: Capability) {
        if c == Capability::Keyboard && self.host.keyboard.is_none() {
            self.host.keyboard = self.host.seats.get_keyboard(qh, &seat, None).ok();
        }
        if c == Capability::Pointer && self.host.pointer.is_none() {
            self.host.pointer = self.host.seats.get_pointer(qh, &seat).ok();
        }
    }
    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<App>, _: wl_seat::WlSeat, _: Capability) {}
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<App>, _: wl_seat::WlSeat) {}
}

impl KeyboardHandler for App {
    fn enter(&mut self, _: &Connection, _: &QueueHandle<App>, _: &wl_keyboard::WlKeyboard, _: &wl_surface::WlSurface, _: u32, _: &[u32], _: &[Keysym]) {}
    fn leave(&mut self, _: &Connection, _: &QueueHandle<App>, _: &wl_keyboard::WlKeyboard, _: &wl_surface::WlSurface, _: u32) {}
    fn press_key(&mut self, _: &Connection, _: &QueueHandle<App>, _: &wl_keyboard::WlKeyboard, _: u32, e: KeyEvent) {
        self.key(e.raw_code, true, e.time);
    }
    fn repeat_key(&mut self, _: &Connection, _: &QueueHandle<App>, _: &wl_keyboard::WlKeyboard, _: u32, _: KeyEvent) {}
    fn release_key(&mut self, _: &Connection, _: &QueueHandle<App>, _: &wl_keyboard::WlKeyboard, _: u32, e: KeyEvent) {
        self.key(e.raw_code, false, e.time);
    }
    fn update_modifiers(&mut self, _: &Connection, _: &QueueHandle<App>, _: &wl_keyboard::WlKeyboard, _: u32, _: Modifiers, _: RawModifiers, _: u32) {}
}

impl PointerHandler for App {
    fn pointer_frame(&mut self, _: &Connection, _: &QueueHandle<App>, _: &wl_pointer::WlPointer, events: &[PointerEvent]) {
        for e in events {
            let (x, y) = e.position;
            match &e.kind {
                PointerEventKind::Motion { time } => {
                    self.host.at = (x, y);
                    self.pointer_moved(x, y, *time);
                }
                PointerEventKind::Press { time, button, .. } => self.pointer_button(x, y, *button, true, *time),
                PointerEventKind::Release { time, button, .. } => self.pointer_button(x, y, *button, false, *time),
                PointerEventKind::Axis { time, vertical, .. } => self.pointer_axis(vertical.absolute, vertical.value120, *time),
                _ => {}
            }
        }
    }
}

delegate_registry!(App);
impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.host.registry
    }
    registry_handlers![OutputState, SeatState];
}
smithay_client_toolkit::delegate_dispatch2!(App);
