//! X11 programs, through an Xwayland of Stroma's own (no
//! xwayland-satellite: decided 2026-11-25). Stroma runs Xwayland rootless,
//! is its window manager (Smithay's X11Wm), and tells the programs it
//! starts its DISPLAY.
//!
//! A window X11 maps becomes one of Stroma's windows once Xwayland has said
//! which Wayland surface shows it (xwayland-shell): laid out, focused,
//! fullscreen and closed as any other (crate::window). Override-redirect
//! windows (menus, tooltips, drop-downs) are not laid out: they are drawn
//! where X11 puts them, in the root window's coordinates, which are the
//! layout's, over the windows.

use smithay::{
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Rectangle},
    wayland::{
        selection::SelectionTarget,
        xwayland_shell::{XWaylandShellHandler, XWaylandShellState},
    },
    xwayland::{
        X11Surface, X11Wm, XWayland, XWaylandEvent, XwmHandler,
        xwm::{Reorder, ResizeEdge, XwmId},
    },
};

use crate::{App, surfaces::Part};

#[derive(Default)]
pub struct X11 {
    /// Its display, once Xwayland is ready (`:N`).
    pub display: Option<u32>,
    /// Windows asked to be mapped whose surface is not known yet.
    waiting: Vec<X11Surface>,
    /// Override-redirect windows shown, and what each shows.
    pub overlays: Vec<(X11Surface, Vec<Part>)>,
    /// Xwayland on the loop: taken off at the end, which removes its
    /// display's lock and sockets (the loop itself is never dropped).
    source: Option<smithay::reexports::calloop::RegistrationToken>,
    /// A connection of Stroma's own to its Xwayland, for what Smithay's
    /// window manager does not read (a state a window set on itself).
    reader: Option<x11rb::rust_connection::RustConnection>,
}

impl App {
    /// Xwayland started, Stroma its window manager once it is ready.
    pub fn start_xwayland(&mut self) {
        if std::env::var_os("STROMA_NO_XWAYLAND").is_some() {
            return;
        }
        let spawned = XWayland::spawn(&self.server.handle, None, std::iter::empty::<(String, String)>(), true, std::process::Stdio::null(), std::process::Stdio::null(), |_| ());
        let (xwayland, client) = match spawned {
            Ok(x) => x,
            Err(e) => {
                log::warn!("Xwayland not started ({e}): no X11 programs");
                return;
            }
        };
        // Its display is chosen and listened on from now: a program started
        // before Xwayland is ready waits for it in the socket's queue. So
        // Stroma's startup programs (Bioma) get DISPLAY, and what they
        // start with it.
        self.x11.display = Some(xwayland.display_number());
        log::info!("Xwayland starting: DISPLAY=:{}", xwayland.display_number());
        let events = self.server.events.clone();
        let started = events.insert_source(xwayland, move |event, _, app: &mut App| match event {
            XWaylandEvent::Ready { x11_socket, display_number } => match X11Wm::start_wm(app.server.events.clone(), x11_socket, client.clone()) {
                Ok(wm) => {
                    app.xwm = Some(wm);
                    app.x11.display = Some(display_number);
                    log::info!("Xwayland ready: DISPLAY=:{display_number}");
                }
                Err(e) => log::error!("X11 window manager: {e}"),
            },
            XWaylandEvent::Error => log::error!("Xwayland ended before it was ready"),
        });
        match started {
            Ok(token) => self.x11.source = Some(token),
            Err(e) => log::error!("Xwayland: {e}"),
        }
    }

    /// Stroma ending: Xwayland let go, its display's lock and sockets
    /// removed (left behind, the next X server would skip that display).
    pub fn stop_xwayland(&mut self) {
        self.x11.reader = None;
        self.xwm = None;
        if let Some(token) = self.x11.source.take() {
            self.server.events.remove(token);
        }
    }

    /// The window of Stroma's an X11 window is, if it is one yet.
    fn window_of_x11(&self, x: &X11Surface) -> Option<WlSurface> {
        self.windows_x11().into_iter().find(|(w, _)| w == x).map(|(_, s)| s)
    }

    /// An X11 window shown: one of Stroma's windows, placed by its rules.
    fn x11_open(&mut self, window: X11Surface, surface: WlSurface) {
        if window.is_override_redirect() {
            if !self.x11.overlays.iter().any(|(w, _)| *w == window) {
                self.x11.overlays.push((window, Vec::new()));
            }
            return;
        }
        if self.window_of_x11(&window).is_some() {
            return;
        }
        log::debug!("X11 window {:?} ({}) opened", window.window_id(), window.class());
        // Fullscreen from the start: asked before it was mapped (the state
        // set on the window, no request; Wine's way, Chrono CCG's), or a
        // window with no decorations the size of a monitor (X11's older
        // fullscreen, as Mutter takes it too).
        let g = window.geometry();
        let monitor_sized = self.heads.iter().any(|h| (g.size.w, g.size.h) == (h.size.0 as i32, h.size.1 as i32));
        // Smithay's `is_decorated`: the window asked (Motif hints) for no
        // decorations of the window manager's.
        let fullscreen = self.asked_fullscreen(&window) || (window.is_decorated() && monitor_sized && window.is_transient_for().is_none());
        self.window_opened(crate::window::Toplevel::X11(window.clone(), surface.clone()));
        self.place_new(&surface);
        if fullscreen {
            log::info!("X11 window {:?} ({}) fullscreen from the start", window.window_id(), window.class());
            self.set_fullscreen(&surface, true);
        }
    }

    /// Whether an X11 window set itself fullscreen before it was mapped
    /// (its own _NET_WM_STATE: Smithay keeps only the states it sets).
    fn asked_fullscreen(&mut self, window: &X11Surface) -> bool {
        use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _};
        let Some(d) = self.x11.display else { return false };
        if self.x11.reader.is_none() {
            match x11rb::rust_connection::RustConnection::connect(Some(&format!(":{d}"))) {
                Ok((c, _)) => self.x11.reader = Some(c),
                Err(e) => {
                    log::warn!("X11 states unread: {e}");
                    return false;
                }
            }
        }
        let Some(c) = &self.x11.reader else { return false };
        let atom = |name: &[u8]| c.intern_atom(false, name).ok()?.reply().ok().map(|r| r.atom);
        let (Some(state), Some(full)) = (atom(b"_NET_WM_STATE"), atom(b"_NET_WM_STATE_FULLSCREEN")) else { return false };
        c.get_property(false, window.window_id(), state, AtomEnum::ATOM, 0, 32)
            .ok()
            .and_then(|r| r.reply().ok())
            .and_then(|r| r.value32().map(|mut v| v.any(|a| a == full)))
            .unwrap_or(false)
    }

    /// An X11 window gone or unmapped: as a closed window.
    fn x11_close(&mut self, window: &X11Surface) {
        self.x11.waiting.retain(|w| w != window);
        if let Some(i) = self.x11.overlays.iter().position(|(w, _)| w == window) {
            let (w, _) = self.x11.overlays.remove(i);
            if let Some(s) = w.wl_surface() {
                self.surfaces.forget_surface(&self.renderer, &s);
            }
            self.layers_dirty = true;
            self.backend.redraw();
            return;
        }
        if let Some(surface) = self.window_of_x11(window) {
            self.window_closed(&surface);
        }
    }

    /// A commit of an override-redirect window's surface: its picture taken.
    /// False when it is not one's.
    pub fn x11_overlay_committed(&mut self, root: &WlSurface) -> bool {
        let Some(i) = self.x11.overlays.iter().position(|(w, _)| w.wl_surface().as_ref() == Some(root)) else { return false };
        self.x11.overlays[i].1 = self.surfaces.committed(&self.renderer, root, (0.0, 0.0));
        self.layers_dirty = true;
        self.backend.redraw();
        true
    }

    /// The override-redirect windows on a head, drawn where X11 puts them.
    pub fn draw_x11_overlays(&self, list: &mut genoma_render::DrawList, head: usize) {
        let h = &self.heads[head];
        for (w, parts) in &self.x11.overlays {
            let g = w.geometry();
            let at = ((g.loc.x - h.at.0) as f32, (g.loc.y - h.at.1) as f32);
            if at.0 >= h.size.0 as f32 || at.1 >= h.size.1 as f32 || at.0 + g.size.w as f32 <= 0.0 || at.1 + g.size.h as f32 <= 0.0 {
                continue;
            }
            for p in parts {
                crate::popups::push_part(list, p, at);
            }
        }
    }

    /// The override-redirect windows' surfaces shown on a head.
    pub fn x11_overlays_on(&self, head: usize) -> Vec<WlSurface> {
        let h = &self.heads[head];
        self.x11
            .overlays
            .iter()
            .filter(|(w, _)| {
                let g = w.geometry();
                let at = (g.loc.x - h.at.0, g.loc.y - h.at.1);
                at.0 < h.size.0 as i32 && at.1 < h.size.1 as i32 && at.0 + g.size.w > 0 && at.1 + g.size.h > 0
            })
            .filter_map(|(w, _)| w.wl_surface())
            .collect()
    }

    /// The override-redirect window under a point of the layout, the
    /// topmost, and its corner.
    pub fn x11_overlay_under(&self, x: f64, y: f64) -> Option<(WlSurface, (f64, f64))> {
        self.x11.overlays.iter().rev().find_map(|(w, _)| {
            let g = w.geometry();
            let inside = x >= f64::from(g.loc.x) && y >= f64::from(g.loc.y) && x < f64::from(g.loc.x + g.size.w) && y < f64::from(g.loc.y + g.size.h);
            inside.then(|| w.wl_surface().map(|s| (s, (f64::from(g.loc.x), f64::from(g.loc.y)))))?
        })
    }
}

impl XWaylandShellHandler for App {
    fn xwayland_shell_state(&mut self) -> &mut XWaylandShellState {
        &mut self.xwayland_shell
    }

    fn surface_associated(&mut self, _: XwmId, surface: WlSurface, window: X11Surface) {
        // Its map asked for already: shown now.
        if let Some(i) = self.x11.waiting.iter().position(|w| *w == window) {
            self.x11.waiting.remove(i);
            self.x11_open(window, surface);
        } else if window.is_override_redirect() && window.is_mapped() {
            self.x11_open(window, surface);
        }
    }
}

impl XwmHandler for App {
    fn xwm_state(&mut self, _: XwmId) -> &mut X11Wm {
        self.xwm.as_mut().expect("the X11 window manager runs")
    }

    fn new_window(&mut self, _: XwmId, _: X11Surface) {}
    fn new_override_redirect_window(&mut self, _: XwmId, _: X11Surface) {}

    fn map_window_request(&mut self, _: XwmId, window: X11Surface) {
        if let Err(e) = window.set_mapped(true) {
            log::warn!("X11 window not mapped: {e}");
            return;
        }
        match window.wl_surface() {
            Some(surface) => self.x11_open(window, surface),
            None => self.x11.waiting.push(window),
        }
    }

    fn mapped_override_redirect_window(&mut self, _: XwmId, window: X11Surface) {
        match window.wl_surface() {
            Some(surface) => self.x11_open(window, surface),
            None => self.x11.waiting.push(window),
        }
    }

    fn unmapped_window(&mut self, _: XwmId, window: X11Surface) {
        self.x11_close(&window);
        if !window.is_override_redirect() {
            let _ = window.set_mapped(false);
        }
    }

    fn destroyed_window(&mut self, _: XwmId, window: X11Surface) {
        self.x11_close(&window);
    }

    fn configure_request(&mut self, _: XwmId, window: X11Surface, x: Option<i32>, y: Option<i32>, w: Option<u32>, h: Option<u32>, _: Option<Reorder>) {
        let g = window.geometry();
        let asked: Rectangle<i32, Logical> = Rectangle::new(
            (x.unwrap_or(g.loc.x), y.unwrap_or(g.loc.y)).into(),
            (w.map_or(g.size.w, |v| v as i32), h.map_or(g.size.h, |v| v as i32)).into(),
        );
        // Not laid out yet, or floating: as it asks (a floating window's
        // size is its own). Tiled, the layout's place and size stand, and
        // it is told them again.
        match self.window_of_x11(&window) {
            Some(surface) => self.x11_resize_request(&surface, (asked.size.w, asked.size.h)),
            None => {
                let _ = window.configure(asked);
            }
        }
    }

    fn configure_notify(&mut self, _: XwmId, window: X11Surface, _: Rectangle<i32, Logical>, _: Option<u32>) {
        // An override-redirect window moved itself.
        if window.is_override_redirect() {
            self.layers_dirty = true;
            self.backend.redraw();
        }
    }

    // The clipboard and the primary selection, X11 to Wayland: an X11
    // window holding the keys may read what Wayland's clients offer; what
    // an X11 client offers becomes the seat's selection (Stroma's own,
    // read back through Xwayland when a Wayland client pastes).
    fn allow_selection_access(&mut self, xwm: XwmId, _: SelectionTarget) -> bool {
        let focus = self.server.seat.get_keyboard().and_then(|k| k.current_focus());
        matches!(focus, Some(crate::focus::Focus::X11(x, _)) if x.xwm_id() == Some(xwm))
    }

    fn send_selection(&mut self, _: XwmId, selection: SelectionTarget, mime_type: String, fd: std::os::fd::OwnedFd) {
        use smithay::wayland::selection::{data_device::request_data_device_client_selection, primary_selection::request_primary_client_selection};
        let seat = &self.server.seat;
        let sent = match selection {
            SelectionTarget::Clipboard => request_data_device_client_selection(seat, mime_type, fd).map_err(|e| e.to_string()),
            SelectionTarget::Primary => request_primary_client_selection(seat, mime_type, fd).map_err(|e| e.to_string()),
        };
        if let Err(e) = sent {
            log::warn!("selection not sent to X11: {e}");
        }
    }

    fn new_selection(&mut self, _: XwmId, selection: SelectionTarget, mime_types: Vec<String>) {
        use smithay::wayland::selection::{data_device::set_data_device_selection, primary_selection::set_primary_selection};
        let (dh, seat) = (&self.server.handle, &self.server.seat);
        match selection {
            SelectionTarget::Clipboard => set_data_device_selection(dh, seat, mime_types, ()),
            SelectionTarget::Primary => set_primary_selection(dh, seat, mime_types, ()),
        }
    }

    fn cleared_selection(&mut self, _: XwmId, selection: SelectionTarget) {
        use smithay::wayland::selection::{
            data_device::{clear_data_device_selection, current_data_device_selection_userdata},
            primary_selection::{clear_primary_selection, current_primary_selection_userdata},
        };
        let (dh, seat) = (&self.server.handle, &self.server.seat);
        match selection {
            SelectionTarget::Clipboard if current_data_device_selection_userdata(seat).is_some() => clear_data_device_selection(dh, seat),
            SelectionTarget::Primary if current_primary_selection_userdata(seat).is_some() => clear_primary_selection(dh, seat),
            _ => {}
        }
    }

    fn resize_request(&mut self, _: XwmId, _: X11Surface, _: u32, _: ResizeEdge) {}
    fn move_request(&mut self, _: XwmId, _: X11Surface, _: u32) {}

    fn fullscreen_request(&mut self, _: XwmId, window: X11Surface) {
        if let Some(surface) = self.window_of_x11(&window) {
            self.set_fullscreen(&surface, true);
        } else {
            let _ = window.set_fullscreen(true);
        }
    }

    fn unfullscreen_request(&mut self, _: XwmId, window: X11Surface) {
        if let Some(surface) = self.window_of_x11(&window) {
            self.set_fullscreen(&surface, false);
        }
    }

    fn disconnected(&mut self, _: XwmId) {
        log::warn!("Xwayland gone: X11 programs with it");
        self.xwm = None;
        self.x11.reader = None;
        self.x11.display = None;
        let gone: Vec<WlSurface> = self.windows_x11().into_iter().map(|(_, s)| s).collect();
        for s in gone {
            self.window_closed(&s);
        }
        self.x11.overlays.clear();
        self.x11.waiting.clear();
    }
}
