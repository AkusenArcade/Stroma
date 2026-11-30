//! A window for Stroma's tests: one colour in shared memory, still or
//! redrawn at each frame callback, so what Stroma does with a client is
//! measured without depending on any program installed.
//!
//!   stroma-test-client [--app-id ID] [--colour RRGGBB] [--animate SECONDS]
//!
//! It says on stdout what happened, a line each: `configured W H` at each
//! configure, `animated N` when its animation ends (frames drawn in it),
//! `closed` when asked to close, after which it ends.

use std::time::{Duration, Instant};

use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, FrameCallbackData},
    delegate_registry,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    shell::{
        WaylandSurface,
        xdg::{
            XdgShell,
            window::{Window, WindowConfigure, WindowDecorations, WindowHandler},
        },
    },
    shm::{Shm, ShmHandler, slot::SlotPool},
};
use smithay_client_toolkit::reexports::client::{
    Connection, QueueHandle,
    globals::registry_queue_init,
    protocol::{wl_output, wl_shm, wl_surface},
};

struct Client {
    registry: RegistryState,
    outputs: OutputState,
    shm: Shm,
    pool: SlotPool,
    window: Window,
    size: (u32, u32),
    colour: [u8; 3],
    /// How long to animate, from the first picture; then until when, and
    /// the frames drawn in it.
    animate_for: Option<Duration>,
    animate: Option<Instant>,
    animated: u64,
    configured: bool,
    exit: bool,
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let app_id = value("--app-id").unwrap_or_else(|| "stroma.test".into());
    let colour = value("--colour")
        .and_then(|c| u32::from_str_radix(&c, 16).ok())
        .map_or([0x40, 0x80, 0xc0], |c| [(c >> 16) as u8, (c >> 8) as u8, c as u8]);
    let animate = value("--animate").and_then(|s| s.parse::<f64>().ok()).map(Duration::from_secs_f64);

    let conn = Connection::connect_to_env().expect("a Wayland compositor (WAYLAND_DISPLAY)");
    let (globals, mut queue) = registry_queue_init(&conn).expect("a registry");
    let qh = queue.handle();
    let compositor = CompositorState::bind(&globals, &qh).expect("wl_compositor");
    let xdg = XdgShell::bind(&globals, &qh).expect("xdg_wm_base");
    let shm = Shm::bind(&globals, &qh).expect("wl_shm");
    let window = xdg.create_window(compositor.create_surface(&qh), WindowDecorations::None, &qh);
    window.set_title("Stroma test client");
    window.set_app_id(app_id);
    window.commit();
    let pool = SlotPool::new(256 * 256 * 4, &shm).expect("a shm pool");
    let mut client = Client {
        registry: RegistryState::new(&globals),
        outputs: OutputState::new(&globals, &qh),
        shm,
        pool,
        window,
        size: (256, 256),
        colour,
        animate_for: animate,
        animate: None,
        animated: 0,
        configured: false,
        exit: false,
    };
    while !client.exit {
        if queue.blocking_dispatch(&mut client).is_err() {
            break;
        }
    }
}

impl Client {
    fn draw(&mut self, qh: &QueueHandle<Client>) {
        let (w, h) = self.size;
        let stride = w as i32 * 4;
        let (buffer, canvas) = self.pool.create_buffer(w as i32, h as i32, stride, wl_shm::Format::Argb8888).expect("a buffer");
        // Animating, the colour's brightness steps each frame: every frame
        // is a different picture.
        let step = (self.animated % 64) as u8;
        let [r, g, b] = self.colour.map(|c| c.saturating_add(step));
        // One pixel, then copied onto twice as many each time: a few
        // copies, fast even unoptimised, so the client never paces the test.
        canvas[..4].copy_from_slice(&[b, g, r, 0xff]);
        let mut filled = 4;
        while filled < canvas.len() {
            let n = filled.min(canvas.len() - filled);
            canvas.copy_within(..n, filled);
            filled += n;
        }
        let surface = self.window.wl_surface();
        surface.damage_buffer(0, 0, w as i32, h as i32);
        // Animating, the next callback is asked for even past the end: its
        // coming is what says the animation is over.
        if self.animate.is_some() {
            surface.frame(qh, FrameCallbackData(surface.clone()));
        }
        buffer.attach_to(surface).expect("attached");
        self.window.commit();
    }
}

impl CompositorHandler for Client {
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: i32) {}
    fn transform_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: wl_output::Transform) {}
    fn frame(&mut self, _: &Connection, qh: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {
        let Some(until) = self.animate else { return };
        if Instant::now() >= until {
            self.animate = None;
            println!("animated {}", self.animated);
            return;
        }
        self.animated += 1;
        self.draw(qh);
    }
    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
}

impl OutputHandler for Client {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl WindowHandler for Client {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window) {
        println!("closed");
        self.exit = true;
    }

    fn configure(&mut self, _: &Connection, qh: &QueueHandle<Self>, _: &Window, configure: WindowConfigure, _: u32) {
        let w = configure.new_size.0.map_or(256, |v| v.get());
        let h = configure.new_size.1.map_or(256, |v| v.get());
        println!("configured {w} {h}");
        let first = !self.configured;
        self.configured = true;
        if first || (w, h) != self.size {
            self.size = (w, h);
            if first {
                self.animate = self.animate_for.map(|d| Instant::now() + d);
            }
            self.draw(qh);
        }
    }
}

impl ShmHandler for Client {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

delegate_registry!(Client);
impl ProvidesRegistryState for Client {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState];
}
smithay_client_toolkit::delegate_dispatch2!(Client);
