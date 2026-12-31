//! The compositor's side: what clients speak to.
use std::{
    os::fd::OwnedFd,
    sync::{Arc, Mutex},
};

use smithay::{
    backend::allocator::{Format, Fourcc, Modifier, dmabuf::Dmabuf},
    desktop::{LayerSurface as MappedLayer, WindowSurfaceType, layer_map_for_output},
    input::{
        Seat, SeatHandler, SeatState,
        dnd::{DnDGrab, DndGrabHandler, DndTarget, GrabType, Source},
        keyboard::XkbConfig,
        pointer::{self, Focus as PointerFocusKeep},
    },
    reexports::{
        calloop::{Interest, LoopHandle, Mode as Poll, PostAction, generic::Generic},
        wayland_protocols::xdg::{decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as Decoration, shell::server::xdg_toplevel},
        wayland_server::{
            Client, Display, DisplayHandle, Resource,
            backend::{ClientData, ClientId, DisconnectReason},
            protocol::{wl_buffer::WlBuffer, wl_output::WlOutput, wl_seat::WlSeat, wl_surface::WlSurface},
        },
    },
    utils::{Logical, Point, Serial},
    wayland::{
        buffer::BufferHandler,
        compositor::{CompositorClientState, CompositorHandler, CompositorState, get_parent, is_sync_subsurface},
        dmabuf::{DmabufFeedbackBuilder, DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier},
        output::{OutputHandler, OutputManagerState},
        selection::{
            SelectionHandler,
            data_device::{DataDeviceHandler, DataDeviceState, WaylandDndGrabHandler, set_data_device_focus},
        },
        shell::{
            wlr_layer::{Layer, LayerSurface, WlrLayerShellHandler, WlrLayerShellState},
            xdg::{
                PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState,
                decoration::{XdgDecorationHandler, XdgDecorationState},
            },
        },
        shm::{ShmHandler, ShmState},
        socket::ListeningSocketSource,
        viewporter::ViewporterState,
    },
};

use crate::App;

pub struct Server {
    pub handle: DisplayHandle,
    /// The loop: what waits for a client's buffer is put on it.
    pub events: LoopHandle<'static, App>,
    pub socket: String,
    compositor: CompositorState,
    pub xdg: XdgShellState,
    _decoration: XdgDecorationState,
    shm: ShmState,
    dmabuf: DmabufState,
    _global: Option<DmabufGlobal>,
    data: DataDeviceState,
    layers: WlrLayerShellState,
    _viewporter: ViewporterState,
    seats: SeatState<App>,
    pub seat: Seat<App>,
    _outputs: OutputManagerState,
}

/// The clients that left, until what is kept for them is let go.
type Gone = Arc<Mutex<Vec<ClientId>>>;

struct ClientState {
    compositor: CompositorClientState,
    gone: Gone,
}
impl ClientData for ClientState {
    fn initialized(&self, _: ClientId) {}
    fn disconnected(&self, client: ClientId, _: DisconnectReason) {
        self.gone.lock().unwrap_or_else(|e| e.into_inner()).push(client);
    }
}

pub fn xkb(k: &stroma_config::Keyboard) -> XkbConfig<'_> {
    XkbConfig { rules: "", model: &k.model, layout: &k.layout, variant: &k.variant, options: (!k.options.is_empty()).then(|| k.options.clone()) }
}

impl Server {
    pub fn start(
        display: Display<App>,
        events: LoopHandle<'static, App>,
        renderer: &genoma_render::Renderer,
        keyboard: &stroma_config::Keyboard,
    ) -> Result<Server, String> {
        let handle = display.handle();
        let mut seats = SeatState::new();
        let mut seat = seats.new_wl_seat(&handle, "stroma");
        seat.add_keyboard(xkb(keyboard), 400, 30).or_else(|e| {
            log::error!("keyboard {}: {e}; us instead", keyboard.layout);
            seat.add_keyboard(XkbConfig::default(), 400, 30)
        })
        .map_err(|e| e.to_string())?;
        seat.add_pointer();
        seat.add_touch();

        // Clients' GPU buffers are offered only when the renderer can sample
        // them; shared memory always works.
        let mut dmabuf = DmabufState::new();
        let global = dmabuf_global(&mut dmabuf, &handle, renderer);

        // The outputs are the heads' (crate::heads).

        let source = ListeningSocketSource::new_auto().map_err(|e| e.to_string())?;
        let socket = source.socket_name().to_string_lossy().into_owned();
        let gone = Gone::default();
        let leaving = gone.clone();
        events
            .insert_source(source, move |stream, _, app: &mut App| {
                let _ = app.server.handle.insert_client(stream, Arc::new(ClientState { compositor: CompositorClientState::default(), gone: gone.clone() }));
            })
            .map_err(|e| e.to_string())?;
        let server = Server {
            compositor: CompositorState::new::<App>(&handle),
            xdg: XdgShellState::new::<App>(&handle),
            _decoration: XdgDecorationState::new::<App>(&handle),
            shm: ShmState::new::<App>(&handle, vec![]),
            dmabuf,
            _global: global,
            data: DataDeviceState::new::<App>(&handle),
            layers: WlrLayerShellState::new::<App>(&handle),
            _viewporter: ViewporterState::new::<App>(&handle),
            seats,
            seat,
            _outputs: OutputManagerState::new_with_xdg_output::<App>(&handle),
            events: events.clone(),
            handle,
            socket,
        };
        events
            .insert_source(Generic::new(display, Interest::READ, Poll::Level), move |_, display, app| {
                // SAFETY: the display is not dropped while the loop runs.
                unsafe { display.get_mut().dispatch_clients(app).map_err(std::io::Error::other)? };
                for client in std::mem::take(&mut *leaving.lock().unwrap_or_else(|e| e.into_inner())) {
                    app.scene_protocol.forget_client(&client);
                }
                app.sweep_dead();
                Ok(PostAction::Continue)
            })
            .map_err(|e| e.to_string())?;
        Ok(server)
    }

}

fn dmabuf_global(state: &mut DmabufState, handle: &DisplayHandle, renderer: &genoma_render::Renderer) -> Option<DmabufGlobal> {
    let formats: Vec<Format> = renderer
        .formats()
        .into_iter()
        .filter_map(|(f, m)| Some(Format { code: Fourcc::try_from(f).ok()?, modifier: Modifier::from(m) }))
        .collect();
    let pci = renderer.adapter_info().device_pci_bus_id.to_lowercase();
    let node = std::fs::metadata(format!("/dev/dri/by-path/pci-{pci}-render"));
    let (Ok(node), false) = (node, formats.is_empty()) else {
        log::warn!("no dmabuf: clients draw in shared memory");
        return None;
    };
    let device = std::os::unix::fs::MetadataExt::rdev(&node);
    log::info!("dmabuf: {} format and modifier pairs", formats.len());
    let feedback = DmabufFeedbackBuilder::new(device, formats).build().ok()?;
    Some(state.create_global_with_default_feedback::<App>(handle, &feedback))
}

impl BufferHandler for App {
    fn buffer_destroyed(&mut self, b: &WlBuffer) {
        self.surfaces.forget_buffer(&self.renderer, b);
    }
}

impl CompositorHandler for App {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.server.compositor
    }
    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        // Xwayland's own connection carries Smithay's state, not Stroma's.
        if let Some(x) = client.get_data::<smithay::xwayland::XWaylandClientData>() {
            return &x.compositor_state;
        }
        &client.get_data::<ClientState>().expect("every client is inserted with its state").compositor
    }
    fn new_surface(&mut self, surface: &WlSurface) {
        crate::sync::watch(surface);
    }
    fn destroyed(&mut self, surface: &WlSurface) {
        self.protocols.surface_gone(surface);
        self.surfaces.surface_gone(surface.id());
    }

    fn commit(&mut self, surface: &WlSurface) {
        let mut root = surface.clone();
        while let Some(p) = get_parent(&root) {
            root = p;
        }
        // A colour description set or unset: in force with its buffers.
        if self.colour.commit(surface) {
            self.surfaces.describe_again(&self.renderer, surface);
            self.touch(&root);
            self.backend.redraw();
            // HDR content shown fullscreen, or gone: `hdr = "auto"` follows.
            self.apply_hdr();
        }
        // What a surface shows changed: the head showing it drawn again.
        if self.effects.commit(surface) {
            self.touch(&root);
            self.backend.redraw();
        }
        let client = self.server.handle.get_client(surface.id()).ok().map(|c| c.id());
        if self.scene_protocol.commit(client, surface) {
            self.touch(&root);
            self.backend.redraw();
        }
        if is_sync_subsurface(surface) {
            return;
        }
        if self.lock_committed(&root) || self.cursor_committed(&root) || self.drag_icon_committed(&root) || self.popup_committed(&root) || self.x11_overlay_committed(&root) {
            return;
        }
        // A layer surface: placed again by its anchors, margins and size,
        // and configured the first time.
        if let Some(head) = self.head_of_layer(&root) {
            let output = self.heads[head].output.clone();
            let mut map = layer_map_for_output(&output);
            let Some(layer) = map.layer_for_surface(&root, WindowSurfaceType::TOPLEVEL).cloned() else { return };
            map.arrange();
            let first = !initial_sent(&layer);
            if first {
                layer.layer_surface().send_configure();
            }
            drop(map);
            self.layer_committed(&root);
            return;
        }
        if let Some(t) = self.server.xdg.toplevel_surfaces().iter().find(|t| t.wl_surface() == &root).cloned()
            && !t.is_initial_configure_sent()
        {
            // A shown window whose picture this commit takes away is reset
            // by Smithay in the same commit: unmapped first (out of its
            // room), then placed again as a new one. The other way round
            // the placing found it still in its room and did nothing, and
            // the unmap then took it out for good: gamescope's window, its
            // game replacing its launcher, stayed a 40 × 28 frame.
            self.committed(&root);
            // A portal's dialog with no parent yet waits for one (App::hold_for_parent).
            if self.hold_for_parent(&t) {
                return;
            }
            self.place_new(&root);
            t.send_configure();
            return;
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
        self.window_opened(crate::window::Toplevel::Xdg(surface));
    }
    fn move_request(&mut self, surface: ToplevelSurface, _: WlSeat, _: smithay::utils::Serial) {
        self.move_asked(surface.wl_surface());
    }
    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        self.window_closed(surface.wl_surface());
    }
    fn parent_changed(&mut self, surface: ToplevelSurface) {
        self.dialog_named(&surface);
    }
    fn new_popup(&mut self, surface: PopupSurface, positioner: PositionerState) {
        App::new_popup(self, surface, positioner);
    }
    fn grab(&mut self, surface: PopupSurface, seat: WlSeat, serial: Serial) {
        if let Some(seat) = Seat::<App>::from_resource(&seat) {
            self.grab_popup(surface, &seat, serial);
        }
    }
    fn reposition_request(&mut self, surface: PopupSurface, positioner: PositionerState, token: u32) {
        self.reposition_popup(surface, positioner, token);
    }
    fn popup_destroyed(&mut self, surface: PopupSurface) {
        self.popup_gone(surface.wl_surface());
    }
    // Stroma maximizes nothing (its layout does not): the request is
    // answered with the window as it is. Only once its first configure
    // has gone: asked before its first commit (GTK 4, a window remembered
    // maximized), Smithay's own answer made it look configured, so that
    // commit never placed it and it was never shown.
    fn maximize_request(&mut self, surface: ToplevelSurface) {
        if surface.is_initial_configure_sent() {
            surface.send_configure();
        }
    }
    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        if surface.is_initial_configure_sent() {
            surface.send_configure();
        }
    }
    fn fullscreen_request(&mut self, surface: ToplevelSurface, _: Option<WlOutput>) {
        // On the monitor it is on: a monitor of its choice waits for
        // moving windows between monitors.
        self.client_fullscreen(surface.wl_surface());
    }
    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        self.set_fullscreen(surface.wl_surface(), false);
    }
    fn title_changed(&mut self, surface: ToplevelSurface) {
        self.retitled(surface.wl_surface());
    }
    fn app_id_changed(&mut self, surface: ToplevelSurface) {
        self.retitled(surface.wl_surface());
    }
}

// The client is told the server draws its decorations, so it draws none:
// the frame is Bioma's glass, and a title bar of Stroma's where the config
// asks for them (crate::bars). A client that never asks draws its own.
impl XdgDecorationHandler for App {
    fn new_decoration(&mut self, t: ToplevelSurface) {
        t.with_pending_state(|s| s.decoration_mode = Some(Decoration::ServerSide));
        self.server_side.insert(t.wl_surface().clone());
    }
    fn request_mode(&mut self, t: ToplevelSurface, _: Decoration) {
        t.with_pending_state(|s| s.decoration_mode = Some(Decoration::ServerSide));
        if t.is_initial_configure_sent() {
            t.send_pending_configure();
        }
    }
    fn unset_mode(&mut self, _: ToplevelSurface) {}
    // Stroma's frame stays Bioma's glass whatever the client says; its
    // title bar goes, the client drawing its own from now on.
    fn decoration_destroyed(&mut self, t: ToplevelSurface) {
        if self.server_side.remove(t.wl_surface()) {
            self.arrange();
        }
    }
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
        match self.surfaces.import(&self.renderer, &buffer) {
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
    type KeyboardFocus = crate::focus::Focus;
    type PointerFocus = crate::focus::Focus;
    type TouchFocus = crate::focus::Focus;
    fn seat_state(&mut self) -> &mut SeatState<App> {
        &mut self.server.seats
    }
    fn focus_changed(&mut self, seat: &Seat<App>, focused: Option<&crate::focus::Focus>) {
        let client = focused.and_then(|f| f.surface()).and_then(|s| self.server.handle.get_client(s.id()).ok());
        set_data_device_focus(&self.server.handle, seat, client.clone());
        smithay::wayland::selection::primary_selection::set_primary_focus(&self.server.handle, seat, client);
        let x11 = match focused {
            Some(crate::focus::Focus::X11(x, _)) => x.window_id(),
            _ => 0,
        };
        self.x11_keys_to(x11);
    }
    fn cursor_image(&mut self, _: &Seat<App>, image: pointer::CursorImageStatus) {
        self.set_cursor(image);
    }
    // Caps, Num and Scroll Lock changed: the keyboards' lights with them.
    fn led_state_changed(&mut self, _: &Seat<App>, leds: smithay::input::keyboard::LedState) {
        if let crate::backend::Backend::Tty(t) = &mut self.backend {
            t.set_leds(leds);
        }
    }
}

// A Wayland client's clipboard or primary selection offered to X11 too,
// and read for an X11 client that pastes it (crate::xwayland for the other
// way).
impl SelectionHandler for App {
    type SelectionUserData = ();

    fn new_selection(&mut self, ty: smithay::wayland::selection::SelectionTarget, source: Option<smithay::wayland::selection::SelectionSource>, _: Seat<App>) {
        if let Some(xwm) = self.xwm.as_mut()
            && let Err(e) = xwm.new_selection(ty, source.map(|s| s.mime_types()))
        {
            log::warn!("selection not offered to X11: {e}");
        }
    }

    fn send_selection(&mut self, ty: smithay::wayland::selection::SelectionTarget, mime_type: String, fd: OwnedFd, _: Seat<App>, _: &()) {
        if let Some(xwm) = self.xwm.as_mut()
            && let Err(e) = xwm.send_selection(ty, mime_type, fd)
        {
            log::warn!("selection not read from X11: {e}");
        }
    }
}
impl DataDeviceHandler for App {
    fn data_device_state(&mut self) -> &mut DataDeviceState {
        &mut self.server.data
    }
}
impl WaylandDndGrabHandler for App {
    // A drag of data under way: the overview lets it drop where it is
    // released (crate::overview); its picture at the pointer (crate::dnd).
    // Smithay's grab carries it to Wayland surfaces and X11 windows alike.
    fn dnd_requested<S: Source>(&mut self, source: S, icon: Option<WlSurface>, seat: Seat<App>, serial: Serial, type_: GrabType) {
        let dh = self.server.handle.clone();
        match type_ {
            GrabType::Pointer => {
                let Some(pointer) = seat.get_pointer() else { return source.cancel() };
                let Some(start) = pointer.grab_start_data() else { return source.cancel() };
                self.overview.dragging_data = true;
                self.drag_began(icon, false);
                // One that may carry a window (crate::tearoff).
                if self.may_carry(&source) {
                    let source = self.carrying(source);
                    pointer.set_grab(self, DnDGrab::new_pointer(&dh, start, source, seat.clone()), serial, PointerFocusKeep::Keep);
                    self.carry_attached();
                    return;
                }
                pointer.set_grab(self, DnDGrab::new_pointer(&dh, start, source, seat.clone()), serial, PointerFocusKeep::Keep);
            }
            GrabType::Touch => {
                let Some(touch) = seat.get_touch() else { return source.cancel() };
                let Some(start) = touch.grab_start_data() else { return source.cancel() };
                self.overview.dragging_data = true;
                self.drag_began(icon, true);
                if self.may_carry(&source) {
                    let source = self.carrying(source);
                    touch.set_grab(self, DnDGrab::new_touch(&dh, start, source, seat.clone()), serial);
                    return;
                }
                touch.set_grab(self, DnDGrab::new_touch(&dh, start, source, seat.clone()), serial);
            }
        }
    }
}
impl DndGrabHandler for App {
    fn dropped(&mut self, _: Option<DndTarget<'_, App>>, _: bool, _: Seat<App>, _: Point<f64, Logical>) {
        self.overview.dragging_data = false;
        self.carry_end(true);
        self.drag_ended();
    }
    fn cancelled(&mut self, _: Seat<App>, _: Point<f64, Logical>) {
        self.overview.dragging_data = false;
        self.carry_end(false);
        self.drag_ended();
    }
}
impl OutputHandler for App {}

// Bars, cells and wallpapers: placed by anchors and margins, drawn under or
// over the windows by their layer.
impl WlrLayerShellHandler for App {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.server.layers
    }
    fn new_layer_surface(&mut self, surface: LayerSurface, output: Option<WlOutput>, _: Layer, namespace: String) {
        // On the output it asks for; asking for none, on the head the
        // pointer is on. Configured on its first commit, once its size and
        // anchors are known.
        let head = output.and_then(|o| self.head_of_wl_output(&o)).unwrap_or_else(|| self.pointer_head());
        let layer = MappedLayer::new(surface, namespace);
        if let Err(e) = layer_map_for_output(&self.heads[head].output).map_layer(&layer) {
            log::error!("layer surface: {e}");
        }
    }

    fn layer_destroyed(&mut self, surface: LayerSurface) {
        for h in &self.heads {
            let mut map = layer_map_for_output(&h.output);
            let layer = map.layers().find(|l| l.layer_surface() == &surface).cloned();
            if let Some(layer) = layer {
                map.unmap_layer(&layer);
            }
        }
        self.layer_gone(surface.wl_surface());
    }
}

/// Whether a layer surface has had its first configure.
fn initial_sent(layer: &MappedLayer) -> bool {
    smithay::wayland::compositor::with_states(layer.wl_surface(), |s| {
        s.data_map
            .get::<smithay::wayland::shell::wlr_layer::LayerSurfaceData>()
            .is_some_and(|d| d.lock().is_ok_and(|d| d.initial_configure_sent))
    })
}

smithay::delegate_dispatch2!(App);
