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
    /// window manager does not read (a state a window set on itself) and
    /// the active window it does not keep (crate::xwayland::Reader).
    reader: Option<Reader>,
    /// The X11 window holding the keys (0: none, a Wayland surface has
    /// them): what the root's _NET_ACTIVE_WINDOW says.
    active: u32,
    /// Xwayland's own connection, whose scale is X11's.
    client: Option<smithay::reexports::wayland_server::Client>,
}

/// Stroma's own connection to its Xwayland, watching the root's
/// _NET_ACTIVE_WINDOW.
///
/// Smithay's window manager hears focus changes on the root only and
/// writes the window an event came to, the root itself, as the active
/// window. Wine takes _NET_ACTIVE_WINDOW as the foreground (Wine 10 and
/// later): the root is its desktop, so the game was never in the
/// foreground, and raw input (the mouse turning the camera, WASD) and the
/// controller, which reach the foreground window only, never came; keys
/// sent as messages (Escape) did (Akusen's Crimson Desert in a Stroma
/// session, 2026-12-02). Stroma writes the window holding the keys, and
/// writes it again each time Smithay's write undoes it.
struct Reader {
    c: x11rb::rust_connection::RustConnection,
    root: u32,
    net_active: u32,
    watch: Option<smithay::reexports::calloop::RegistrationToken>,
}

impl App {
    /// Xwayland started, Stroma its window manager once it is ready.
    pub fn start_xwayland(&mut self) {
        if std::env::var_os("STROMA_NO_XWAYLAND").is_some() {
            return;
        }
        let spawned = XWayland::spawn(&self.server.handle, None, std::iter::empty::<(String, String)>(), std::iter::empty::<String>(), true, std::process::Stdio::null(), std::process::Stdio::null(), |_| ());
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
            XWaylandEvent::Ready { x11_socket, display_number } => match X11Wm::start_wm(app.server.events.clone(), &app.server.handle.clone(), x11_socket, client.clone()) {
                Ok(wm) => {
                    app.xwm = Some(wm);
                    app.x11.client = Some(client.clone());
                    app.apply_xwayland_scale();
                    app.announce_xsettings();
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
        self.drop_reader();
        self.xwm = None;
        if let Some(token) = self.x11.source.take() {
            self.server.events.remove(token);
        }
    }

    /// The window of Stroma's an X11 window is, if it is one yet.
    fn window_of_x11(&self, x: &X11Surface) -> Option<WlSurface> {
        self.windows_x11().into_iter().find(|(w, _)| w == x).map(|(_, s)| s)
    }

    /// X11's scale: the largest head's. Xwayland then works in pixels of
    /// that scale (Smithay's window manager turns X11's coordinates into
    /// the layout's and back), so X11 programs told the DPI to match are
    /// sharp on that head; on a head of a smaller scale their pictures are
    /// drawn smaller (KWin's way). A change has every X11 window told its
    /// size again, in the new pixels, and the programs the new DPI.
    pub fn apply_xwayland_scale(&mut self) {
        let Some(client) = self.x11.client.clone() else { return };
        let scale = self.x11_scale();
        let state = smithay::wayland::compositor::CompositorHandler::client_compositor_state(self, &client);
        if state.client_scale() == scale {
            return;
        }
        state.set_client_scale(scale);
        log::info!("Xwayland: scale {scale}");
        for w in self.windows.values_mut().filter(|w| w.toplevel.x11().is_some()) {
            w.asked = None;
            w.asked_place = None;
        }
        self.announce_xsettings();
        self.arrange();
    }

    /// The scale X11 works at: the largest head's.
    pub fn x11_scale(&self) -> f64 {
        self.heads.iter().map(|h| h.scale).fold(1.0f64, f64::max)
    }

    /// What X11 programs that read XSETTINGS (GTK, Chromium and Electron,
    /// Steam) draw by, as Umbriel tells them: the DPI of X11's scale (96 at
    /// 1), and the cursor's theme and size at it, so their cursor is the
    /// session's.
    pub fn announce_xsettings(&mut self) {
        use smithay::xwayland::xwm::settings::Value;
        let scale = self.x11_scale();
        let dpi = (96.0 * scale * 1024.0).round() as i32;
        let (theme, size) = self.cursor.theme();
        let (theme, size) = (theme.to_owned(), (f64::from(size) * scale).round() as i32);
        let Some(xwm) = self.xwm.as_mut() else { return };
        let settings = [
            ("Xft/DPI", Value::Integer(dpi)),
            ("Gdk/WindowScalingFactor", Value::Integer(1)),
            ("Gdk/UnscaledDPI", Value::Integer(dpi)),
            ("Gtk/CursorThemeSize", Value::Integer(size)),
            ("Gtk/CursorThemeName", Value::String(theme)),
            ("Gtk/EnableAnimations", Value::Integer(i32::from(!self.config.config().accessibility.reduced_motion))),
        ];
        if let Err(e) = xwm.set_xsettings(settings.into_iter().map(|(k, v)| (k.to_owned(), v))) {
            log::warn!("XSETTINGS not told: {e:?}");
        }
    }

    /// An X11 window shown: one of Stroma's windows, placed by its rules.
    fn x11_open(&mut self, window: X11Surface, surface: WlSurface) {
        if window.is_override_redirect() {
            if !self.x11.overlays.iter().any(|(w, _)| *w == window) {
                // Its picture, if it came before its surface was known as
                // its (Xwayland commits, then associates): else it stayed
                // unseen until it drew again — a menu that never repaints.
                let parts = self.surfaces.committed(&self.renderer, &surface, (0.0, 0.0));
                self.x11.overlays.push((window.clone(), parts));
                self.layers_dirty = true;
                self.backend.redraw();
                for id in self.windows_under_overlay(&window) {
                    self.window_drew(id);
                }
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
        let g = window.last_configure();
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
        // Its picture, if it came before its surface was known as its, as
        // for the menus above. A window with none is not mapped, so never
        // told to draw, and Xwayland waits for that to send the next: it
        // held its place and was never seen (Spotify, 2026-12-15).
        self.committed(&surface);
    }

    /// Whether an X11 window set itself fullscreen before it was mapped
    /// (its own _NET_WM_STATE: Smithay keeps only the states it sets).
    fn asked_fullscreen(&mut self, window: &X11Surface) -> bool {
        use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _};
        if !self.open_reader() {
            return false;
        }
        let Some(r) = &self.x11.reader else { return false };
        let c = &r.c;
        let atom = |name: &[u8]| c.intern_atom(false, name).ok()?.reply().ok().map(|r| r.atom);
        let asked = match (atom(b"_NET_WM_STATE"), atom(b"_NET_WM_STATE_FULLSCREEN")) {
            (Some(state), Some(full)) => c
                .get_property(false, window.window_id(), state, AtomEnum::ATOM, 0, 32)
                .ok()
                .and_then(|r| r.reply().ok())
                .and_then(|r| r.value32().map(|mut v| v.any(|a| a == full)))
                .unwrap_or(false),
            _ => false,
        };
        // Events read while waiting for the replies: the fd will not wake
        // for them.
        self.keep_x11_active();
        asked
    }

    /// Stroma's connection to its Xwayland, opened once: false when there
    /// is none.
    fn open_reader(&mut self) -> bool {
        use smithay::reexports::calloop::{Interest, Mode, PostAction, generic::Generic};
        use std::os::fd::AsFd;
        use x11rb::{
            connection::Connection as _,
            protocol::xproto::{ChangeWindowAttributesAux, ConnectionExt as _, EventMask},
        };
        if self.x11.reader.is_some() {
            return true;
        }
        let Some(d) = self.x11.display else { return false };
        let (c, screen) = match x11rb::rust_connection::RustConnection::connect(Some(&format!(":{d}"))) {
            Ok(x) => x,
            Err(e) => {
                log::warn!("X11 states unread: {e}");
                return false;
            }
        };
        let root = c.setup().roots[screen].root;
        let Some(net_active) = c.intern_atom(false, b"_NET_ACTIVE_WINDOW").ok().and_then(|r| r.reply().ok()).map(|r| r.atom) else {
            log::warn!("X11: no _NET_ACTIVE_WINDOW atom");
            return false;
        };
        let _ = c.change_window_attributes(root, &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE));
        let _ = c.flush();
        let watch = match c.stream().as_fd().try_clone_to_owned() {
            Ok(fd) => self
                .server
                .events
                .insert_source(Generic::new(fd, Interest::READ, Mode::Level), |_, _, app: &mut App| {
                    app.keep_x11_active();
                    Ok(PostAction::Continue)
                })
                .map_err(|e| log::warn!("X11 active window unwatched: {e}"))
                .ok(),
            Err(e) => {
                log::warn!("X11 active window unwatched: {e}");
                None
            }
        };
        self.x11.reader = Some(Reader { c, root, net_active, watch });
        true
    }

    fn drop_reader(&mut self) {
        if let Some(token) = self.x11.reader.take().and_then(|r| r.watch) {
            self.server.events.remove(token);
        }
    }

    /// The keys gone to an X11 window (its id), or away from X11 (0): the
    /// root's _NET_ACTIVE_WINDOW says so.
    pub fn x11_keys_to(&mut self, window: u32) {
        if self.x11.active == window && self.x11.reader.is_some() {
            return;
        }
        self.x11.active = window;
        if self.x11.display.is_some() && self.xwm.is_some() && self.open_reader() {
            self.keep_x11_active();
        }
    }

    /// The root's _NET_ACTIVE_WINDOW made the window holding the keys
    /// again, whoever wrote it last (Smithay writes the root).
    fn keep_x11_active(&mut self) {
        use x11rb::{
            connection::Connection as _,
            protocol::{
                Event,
                xproto::{AtomEnum, ConnectionExt as _, PropMode},
            },
            wrapper::ConnectionExt as _,
        };
        let Some(r) = &self.x11.reader else { return };
        let want = self.x11.active;
        // Our own write wakes this again: it is then found as wanted.
        for _ in 0..8 {
            let mut touched = false;
            loop {
                match r.c.poll_for_event() {
                    Ok(Some(Event::PropertyNotify(p))) if p.window == r.root && p.atom == r.net_active => touched = true,
                    Ok(Some(_)) => {}
                    Ok(None) => break,
                    Err(e) => {
                        log::warn!("X11 connection: {e}");
                        return;
                    }
                }
            }
            let now = r
                .c
                .get_property(false, r.root, r.net_active, AtomEnum::WINDOW, 0, 1)
                .ok()
                .and_then(|c| c.reply().ok())
                .and_then(|p| p.value32().and_then(|mut v| v.next()));
            if now != Some(want) {
                log::debug!("X11 active window {now:?} made {want}");
                let _ = r.c.change_property32(PropMode::REPLACE, r.root, r.net_active, AtomEnum::WINDOW, &[want]);
                let _ = r.c.flush();
            } else if !touched {
                return;
            }
        }
    }

    /// An X11 window gone or unmapped: as a closed window.
    fn x11_close(&mut self, window: &X11Surface) {
        self.x11.waiting.retain(|w| w != window);
        if let Some(i) = self.x11.overlays.iter().position(|(w, _)| w == window) {
            let over = self.windows_under_overlay(window);
            let (w, _) = self.x11.overlays.remove(i);
            // The windows it was a menu of: cast again without it.
            for id in over {
                self.window_drew(id);
            }
            if let Some(s) = w.wl_surface() {
                self.surfaces.forget_surface(&self.renderer, &s);
            }
            self.layers_dirty = true;
            self.backend.redraw();
            return;
        }
        if let Some(surface) = self.window_of_x11(window) {
            // Told, for a window whose frost was seen alone as it closed
            // (Steam's, 2026-12-09): which came first, this or its buffers
            // destroyed (crate::surfaces, forget_buffer).
            log::info!("X11 window {:?} ({}) closed", window.window_id(), window.class());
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
        // A program's drop-down over its own window: in that window's casts.
        let overlay = self.x11.overlays[i].0.clone();
        for id in self.windows_under_overlay(&overlay) {
            self.window_drew(id);
        }
        true
    }

    /// The X11 windows an override-redirect window is a menu of: the same
    /// program's (by its pid), where it is over them.
    fn windows_under_overlay(&self, overlay: &X11Surface) -> Vec<stroma_space::WindowId> {
        let o = overlay.last_configure();
        self.windows
            .iter()
            .filter(|(_, w)| w.mapped)
            .filter_map(|(id, w)| w.toplevel.x11().map(|x| (*id, x)))
            .filter(|(_, x)| same_program(x, overlay) && x.last_configure().overlaps(o))
            .map(|(id, _)| id)
            .collect()
    }

    /// An X11 window's drop-downs and menus (the same program's
    /// override-redirect windows over it) on its cast's list, where they
    /// are over it, as a person sees them.
    pub fn cast_x11_overlays(&self, list: &mut genoma_render::DrawList, window: &X11Surface) {
        let g = window.last_configure();
        for (w, parts) in &self.x11.overlays {
            let o = w.last_configure();
            if !same_program(window, w) || !o.overlaps(g) {
                continue;
            }
            let at = ((o.loc.x - g.loc.x) as f32, (o.loc.y - g.loc.y) as f32);
            for p in parts {
                crate::popups::push_part(list, p, at);
            }
        }
    }

    /// The override-redirect windows on a head, drawn where X11 puts them.
    pub fn draw_x11_overlays(&self, list: &mut genoma_render::DrawList, head: usize) {
        let h = &self.heads[head];
        for (w, parts) in &self.x11.overlays {
            let g = w.last_configure();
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
                let g = w.last_configure();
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
            let g = w.last_configure();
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
        let g = window.last_configure();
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
    fn move_request(&mut self, _: XwmId, window: X11Surface, _: u32) {
        if let Some(surface) = self.window_of_x11(&window) {
            self.move_asked(&surface);
        }
    }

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
        self.drop_reader();
        self.x11.active = 0;
        self.x11.display = None;
        let gone: Vec<WlSurface> = self.windows_x11().into_iter().map(|(_, s)| s).collect();
        for s in gone {
            self.window_closed(&s);
        }
        self.x11.overlays.clear();
        self.x11.waiting.clear();
    }
}

/// The bits of an X11 window's id that name the client that made it: an X
/// server gives each connection its own base under this mask (Xwayland's,
/// as Xorg's, is 0x1fffff).
const X_CLIENT_BITS: u32 = !0x001f_ffff;

/// Whether two X11 windows are one program's: made by one connection, or
/// saying one pid. A menu (Steam's drop-downs) seldom says its pid.
fn same_program(a: &X11Surface, b: &X11Surface) -> bool {
    a.window_id() & X_CLIENT_BITS == b.window_id() & X_CLIENT_BITS || a.pid().is_some_and(|p| b.pid() == Some(p))
}
