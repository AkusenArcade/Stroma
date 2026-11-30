//! The compositor's side: what clients speak to.
use std::{os::fd::OwnedFd, sync::Arc};

use smithay::{
    backend::allocator::{Format, Fourcc, Modifier, dmabuf::Dmabuf},
    delegate_compositor, delegate_data_device, delegate_dmabuf, delegate_layer_shell, delegate_viewporter, delegate_output, delegate_seat, delegate_shm, delegate_xdg_decoration, delegate_xdg_shell,
    input::{Seat, SeatHandler, SeatState, keyboard::FilterResult, pointer},
    output::{Mode, Output, PhysicalProperties, Subpixel},
    reexports::{
        calloop::{Interest, LoopHandle, Mode as Poll, PostAction, generic::Generic},
        wayland_protocols::xdg::{decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as Decoration, shell::server::xdg_toplevel},
        wayland_server::{
            Client, Display, DisplayHandle, Resource,
            backend::{ClientData, ClientId, DisconnectReason},
            protocol::{wl_buffer::WlBuffer, wl_seat::WlSeat, wl_surface::WlSurface},
        },
    },
    utils::{SERIAL_COUNTER, Serial, Transform},
    wayland::{
        buffer::BufferHandler,
        compositor::{CompositorClientState, CompositorHandler, CompositorState, get_parent, is_sync_subsurface},
        dmabuf::{DmabufFeedbackBuilder, DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier},
        output::{OutputHandler, OutputManagerState},
        selection::{
            SelectionHandler,
            data_device::{ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler, set_data_device_focus},
        },
        shell::wlr_layer::{Layer, LayerSurface, WlrLayerShellHandler, WlrLayerShellState},
        viewporter::ViewporterState,
        shell::xdg::{
            PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState,
            decoration::{XdgDecorationHandler, XdgDecorationState},
        },
        shm::{ShmHandler, ShmState},
        socket::ListeningSocketSource,
    },
};

use crate::App;

pub struct Server {
    pub handle: DisplayHandle,
    pub socket: String,
    compositor: CompositorState,
    xdg: XdgShellState,
    _decoration: XdgDecorationState,
    shm: ShmState,
    dmabuf: DmabufState,
    _global: DmabufGlobal,
    data: DataDeviceState,
    layers: WlrLayerShellState,
    _viewporter: ViewporterState,
    seats: SeatState<App>,
    pub seat: Seat<App>,
    _outputs: OutputManagerState,
    pub output: Output,
}

#[derive(Default)]
struct State {
    compositor: CompositorClientState,
}
impl ClientData for State {
    fn initialized(&self, _: ClientId) {}
    fn disconnected(&self, _: ClientId, _: DisconnectReason) {}
}

impl Server {
    pub fn start(display: Display<App>, events: LoopHandle<'static, App>, renderer: &genoma_render::Renderer) -> Server {
        let handle = display.handle();
        let mut seats = SeatState::new();
        let mut seat = seats.new_wl_seat(&handle, "protoma");
        seat.add_keyboard(Default::default(), 400, 30).expect("keyboard");
        seat.add_pointer();

        let formats: Vec<Format> = renderer
            .formats()
            .into_iter()
            .filter_map(|(f, m)| Some(Format { code: Fourcc::try_from(f).ok()?, modifier: Modifier::from(m) }))
            .collect();
        log::info!("dmabuf: {} format and modifier pairs", formats.len());
        let pci = &renderer.adapter_info().device_pci_bus_id;
        let node = std::fs::metadata(format!("/dev/dri/by-path/pci-{}-render", pci.to_lowercase())).expect("render node");
        let device = std::os::unix::fs::MetadataExt::rdev(&node);
        let feedback = DmabufFeedbackBuilder::new(device, formats).build().expect("feedback");
        let mut dmabuf = DmabufState::new();
        let global = dmabuf.create_global_with_default_feedback::<App>(&handle, &feedback);

        let output = Output::new(
            "PROTO-1".into(),
            PhysicalProperties { size: (600, 340).into(), subpixel: Subpixel::Unknown, make: "Protoma".into(), model: "nested".into() },
        );
        output.create_global::<App>(&handle);
        let mode = Mode { size: (1200, 700).into(), refresh: 165_000 };
        output.change_current_state(Some(mode), Some(Transform::Normal), None, Some((0, 0).into()));
        output.set_preferred(mode);

        let source = ListeningSocketSource::new_auto().expect("socket");
        let socket = source.socket_name().to_string_lossy().into_owned();
        events
            .insert_source(source, |stream, _, app: &mut App| {
                let _ = app.server.handle.insert_client(stream, Arc::new(State::default()));
            })
            .unwrap();
        let server = Server {
            compositor: CompositorState::new::<App>(&handle),
            xdg: XdgShellState::new::<App>(&handle),
            _decoration: XdgDecorationState::new::<App>(&handle),
            shm: ShmState::new::<App>(&handle, vec![]),
            dmabuf,
            _global: global,
            data: DataDeviceState::new::<App>(&handle),
            layers: WlrLayerShellState::new_with_filter::<App, _>(&handle, |_| std::env::var_os("PROTO_NO_LAYER").is_none()),
            _viewporter: ViewporterState::new::<App>(&handle),
            seats,
            seat,
            _outputs: OutputManagerState::new_with_xdg_output::<App>(&handle),
            output,
            handle,
            socket,
        };
        events
            .insert_source(Generic::new(display, Interest::READ, Poll::Level), |_, display, app| {
                unsafe { display.get_mut().dispatch_clients(app).unwrap() };
                Ok(PostAction::Continue)
            })
            .unwrap();
        server
    }
}

impl App {
    pub fn focus(&mut self, surface: Option<WlSurface>) {
        if let Some(k) = self.server.seat.get_keyboard() {
            k.set_focus(self, surface, SERIAL_COUNTER.next_serial());
        }
    }

    pub fn key(&mut self, code: u32, pressed: bool, time: u32) {
        use smithay::backend::input::KeyState;
        if let Some(k) = self.server.seat.get_keyboard() {
            let state = if pressed { KeyState::Pressed } else { KeyState::Released };
            k.input::<(), _>(self, (code + 8).into(), state, SERIAL_COUNTER.next_serial(), time, |_, _, _| FilterResult::Forward);
        }
    }

    pub fn pointer_moved(&mut self, x: f64, y: f64, time: u32) {
        let under = self.under(x, y).map(|(s, at)| (s, at.into()));
        if let Some(p) = self.server.seat.get_pointer() {
            p.motion(self, under, &pointer::MotionEvent { location: (x, y).into(), serial: SERIAL_COUNTER.next_serial(), time });
            p.frame(self);
        }
    }

    pub fn pointer_button(&mut self, x: f64, y: f64, button: u32, pressed: bool, time: u32) {
        use smithay::backend::input::ButtonState;
        if pressed && let Some((s, _)) = self.under(x, y) {
            self.focus(Some(s));
        }
        if let Some(p) = self.server.seat.get_pointer() {
            let state = if pressed { ButtonState::Pressed } else { ButtonState::Released };
            p.button(self, &pointer::ButtonEvent { serial: SERIAL_COUNTER.next_serial(), time, button, state });
            p.frame(self);
        }
    }

    pub fn pointer_axis(&mut self, dy: f64, steps: i32, time: u32) {
        use smithay::backend::input::{Axis, AxisSource};
        if let Some(p) = self.server.seat.get_pointer() {
            let mut f = pointer::AxisFrame::new(time).source(AxisSource::Wheel).value(Axis::Vertical, dy);
            if steps != 0 {
                f = f.v120(Axis::Vertical, steps);
            }
            p.axis(self, f);
            p.frame(self);
        }
    }
}

impl BufferHandler for App {
    fn buffer_destroyed(&mut self, b: &WlBuffer) {
        self.forget_buffer(b);
    }
}

impl CompositorHandler for App {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.server.compositor
    }
    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client.get_data::<State>().unwrap().compositor
    }
    fn commit(&mut self, surface: &WlSurface) {
        if is_sync_subsurface(surface) {
            return;
        }
        let mut root = surface.clone();
        while let Some(p) = get_parent(&root) {
            root = p;
        }
        if let Some(t) = self.server.xdg.toplevel_surfaces().iter().find(|t| t.wl_surface() == &root).cloned()
            && !t.is_initial_configure_sent()
        {
            t.send_configure();
        }
        self.committed(&root);
    }
}

impl XdgShellHandler for App {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.server.xdg
    }
    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        surface.with_pending_state(|s| {
            s.states.set(xdg_toplevel::State::Activated);
            for edge in [xdg_toplevel::State::TiledLeft, xdg_toplevel::State::TiledRight, xdg_toplevel::State::TiledTop, xdg_toplevel::State::TiledBottom] {
                s.states.set(edge);
            }
        });
        self.add_window(surface);
    }
    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        self.remove_window(surface.wl_surface());
    }
    fn new_popup(&mut self, surface: PopupSurface, positioner: PositionerState) {
        surface.with_pending_state(|s| s.geometry = positioner.get_geometry());
        let _ = surface.send_configure();
    }
    fn grab(&mut self, _: PopupSurface, _: WlSeat, _: Serial) {}
    fn reposition_request(&mut self, _: PopupSurface, _: PositionerState, _: u32) {}
}

impl XdgDecorationHandler for App {
    fn new_decoration(&mut self, t: ToplevelSurface) {
        t.with_pending_state(|s| s.decoration_mode = Some(Decoration::ServerSide));
    }
    fn request_mode(&mut self, t: ToplevelSurface, _: Decoration) {
        t.with_pending_state(|s| s.decoration_mode = Some(Decoration::ServerSide));
        if t.is_initial_configure_sent() {
            t.send_pending_configure();
        }
    }
    fn unset_mode(&mut self, _: ToplevelSurface) {}
}

impl ShmHandler for App {
    fn shm_state(&self) -> &ShmState {
        &self.server.shm
    }
}

impl DmabufHandler for App {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.server.dmabuf
    }
    fn dmabuf_imported(&mut self, _: &DmabufGlobal, buffer: Dmabuf, notifier: ImportNotifier) {
        match self.import(&buffer) {
            Ok(_) => {
                let _ = notifier.successful::<App>();
            }
            Err(e) => {
                log::error!("a client's buffer refused: {e}");
                notifier.failed();
            }
        }
    }
}

impl SeatHandler for App {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;
    fn seat_state(&mut self) -> &mut SeatState<App> {
        &mut self.server.seats
    }
    fn focus_changed(&mut self, seat: &Seat<App>, focused: Option<&WlSurface>) {
        let client = focused.and_then(|s| self.server.handle.get_client(s.id()).ok());
        set_data_device_focus(&self.server.handle, seat, client);
    }
    fn cursor_image(&mut self, _: &Seat<App>, _: pointer::CursorImageStatus) {}
}

impl SelectionHandler for App {
    type SelectionUserData = ();
}
impl DataDeviceHandler for App {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.server.data
    }
}
impl ClientDndGrabHandler for App {}
impl ServerDndGrabHandler for App {
    fn send(&mut self, _: String, _: OwnedFd, _: Seat<App>) {}
}
impl OutputHandler for App {}

// There for Genoma's programs, which ask for it before anything; nothing is
// shown on it.
impl WlrLayerShellHandler for App {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.server.layers
    }
    fn new_layer_surface(&mut self, surface: LayerSurface, _: Option<smithay::reexports::wayland_server::protocol::wl_output::WlOutput>, _: Layer, _: String) {
        surface.send_configure();
    }
}

delegate_layer_shell!(App);
delegate_viewporter!(App);
delegate_compositor!(App);
delegate_data_device!(App);
delegate_dmabuf!(App);
delegate_output!(App);
delegate_seat!(App);
delegate_shm!(App);
delegate_xdg_decoration!(App);
delegate_xdg_shell!(App);
