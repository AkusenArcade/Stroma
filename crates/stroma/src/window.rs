//! A window as Stroma lays it out, whoever drew it: a Wayland program's
//! (xdg-shell) or an X11 program's (through Xwayland, crate::xwayland).
//! What the layout asks of a window is asked of either the same way; the
//! difference stays here.
//!
//! An X11 window is told its place in the layout as well as its size: X11
//! programs place their menus and tooltips in the root window's
//! coordinates, which are the layout's.

use smithay::{
    reexports::{wayland_protocols::xdg::shell::server::xdg_toplevel::State, wayland_server::protocol::wl_surface::WlSurface},
    utils::{Logical, Rectangle},
    wayland::{
        compositor::with_states,
        shell::xdg::{SurfaceCachedState, ToplevelSurface, XdgToplevelSurfaceData},
    },
    xwayland::X11Surface,
};

#[derive(Clone, Debug)]
pub enum Toplevel {
    Xdg(ToplevelSurface),
    /// An X11 window, and its Wayland surface (known once Xwayland has
    /// said which it is).
    X11(X11Surface, WlSurface),
}

/// A window another is a dialog of, as its own kind names it.
pub enum Parent {
    Surface(WlSurface),
    X11(u32),
}

impl Toplevel {
    pub fn wl_surface(&self) -> &WlSurface {
        match self {
            Toplevel::Xdg(t) => t.wl_surface(),
            Toplevel::X11(_, s) => s,
        }
    }

    pub fn x11(&self) -> Option<&X11Surface> {
        match self {
            Toplevel::X11(x, _) => Some(x),
            Toplevel::Xdg(_) => None,
        }
    }

    /// What holds the keyboard when the window does.
    pub fn focus(&self) -> crate::focus::Focus {
        match self {
            Toplevel::Xdg(t) => crate::focus::Focus::Surface(t.wl_surface().clone()),
            Toplevel::X11(x, s) => crate::focus::Focus::X11(Box::new(x.clone()), s.clone()),
        }
    }

    /// A dialog: a window with a parent (X11: transient for one), one that
    /// says it is modal (xdg-dialog-v1), or a portal's (`is_portal`) even
    /// without a parent. An xdg-dialog-v1 object alone says nothing: GTK
    /// makes one for a program's main window too, only to say it is not
    /// modal (Hylki floated over the layout: Akusen, 2026-12-15).
    pub fn is_dialog(&self) -> bool {
        match self {
            Toplevel::Xdg(t) => {
                t.parent().is_some()
                    || with_states(t.wl_surface(), |s| {
                        s.data_map.get::<XdgToplevelSurfaceData>().is_some_and(|d| d.lock().is_ok_and(|d| d.dialog_hint == smithay::wayland::shell::xdg::dialog::ToplevelDialogHint::Modal))
                    })
                    || is_portal(&self.title_and_app().1)
            }
            Toplevel::X11(x, _) => x.is_transient_for().is_some(),
        }
    }

    /// Whether the picture it last committed answers the configure of
    /// `serial` or a later one (an X11 window: always).
    pub fn acked(&self, serial: smithay::utils::Serial) -> bool {
        match self {
            Toplevel::Xdg(t) => t.with_cached_state(|c| c.last_acked.as_ref().is_some_and(|a| a.serial.is_no_older_than(&serial))),
            Toplevel::X11(..) => true,
        }
    }

    /// The window it is a dialog of.
    pub fn parent(&self) -> Option<Parent> {
        match self {
            Toplevel::Xdg(t) => t.parent().map(Parent::Surface),
            Toplevel::X11(x, _) => x.is_transient_for().map(Parent::X11),
        }
    }

    /// Its least and greatest sizes (0: none), as the program says.
    pub fn limits(&self) -> ((i32, i32), (i32, i32)) {
        match self {
            Toplevel::Xdg(t) => with_states(t.wl_surface(), |s| {
                let mut c = s.cached_state.get::<SurfaceCachedState>();
                let c = c.current();
                ((c.min_size.w, c.min_size.h), (c.max_size.w, c.max_size.h))
            }),
            Toplevel::X11(x, _) => (x.min_size().map_or((0, 0), |s| (s.w, s.h)), x.max_size().map_or((0, 0), |s| (s.w, s.h))),
        }
    }

    /// Its title and its program (X11: its class), "" for none.
    pub fn title_and_app(&self) -> (String, String) {
        match self {
            Toplevel::Xdg(t) => with_states(t.wl_surface(), |s| {
                s.data_map
                    .get::<XdgToplevelSurfaceData>()
                    .and_then(|d| d.lock().ok().map(|d| (d.title.clone().unwrap_or_default(), d.app_id.clone().unwrap_or_default())))
                    .unwrap_or_default()
            }),
            Toplevel::X11(x, _) => (x.title(), x.class()),
        }
    }

    /// Where its geometry starts inside its surface (an xdg window's
    /// shadow; an X11 window's, as its _GTK_FRAME_EXTENTS say).
    pub fn geometry_offset(&self) -> (i32, i32) {
        match self {
            Toplevel::Xdg(t) => with_states(t.wl_surface(), |s| s.cached_state.get::<SurfaceCachedState>().current().geometry).map_or((0, 0), |g| (g.loc.x, g.loc.y)),
            Toplevel::X11(x, _) => {
                let e = x11_frame(x);
                (e.0, e.2)
            }
        }
    }

    /// The size of its geometry, where an xdg window says one; an X11
    /// window's is its surface's whole picture, less its frame where it
    /// says it draws one.
    pub fn geometry_size(&self) -> Option<(i32, i32)> {
        match self {
            Toplevel::Xdg(t) => with_states(t.wl_surface(), |s| s.cached_state.get::<SurfaceCachedState>().current().geometry).map(|g| (g.size.w, g.size.h)),
            Toplevel::X11(x, _) => {
                let (l, r, t, b) = x11_frame(x);
                let size = x.last_configure().size;
                (l + r + t + b > 0).then_some((size.w - l - r, size.h - t - b))
            }
        }
    }

    /// An X11 window told a size and place again if its frame changed
    /// since (a program drops its shadow when it is maximized): what it was
    /// told no longer its geometry's. False when it needed nothing.
    pub fn x11_frame_changed(&self, asked: (i32, i32), at: (i32, i32)) -> bool {
        let Toplevel::X11(x, _) = self else { return false };
        let (l, r, t, b) = x11_frame(x);
        let g = x.last_configure();
        let now = ((g.loc.x, g.loc.y), (g.size.w, g.size.h));
        let want = ((at.0 - l, at.1 - t), (asked.0 + l + r, asked.1 + t + b));
        if asked.0 <= 0 || asked.1 <= 0 || now == want {
            return false;
        }
        self.ask(asked, at);
        true
    }

    /// The size asked of it, at this place of the layout (told to an X11
    /// window, which places its menus by it). Sent with `send`.
    pub fn ask(&self, size: (i32, i32), at: (i32, i32)) {
        match self {
            Toplevel::Xdg(t) => t.with_pending_state(|s| s.size = Some(size.into())),
            Toplevel::X11(x, _) => {
                // Its frame (a shadow it draws, _GTK_FRAME_EXTENTS) around
                // the size and place: its geometry where the layout puts
                // it, as Mutter and KWin do. OnlyOffice drew its shadow
                // inside its tile (a user's report, 2026-12-17).
                let (l, r, t, b) = x11_frame(x);
                let (at, size) = if size.0 > 0 && size.1 > 0 { ((at.0 - l, at.1 - t), (size.0 + l + r, size.1 + t + b)) } else { (at, size) };
                let r: Rectangle<i32, Logical> = Rectangle::new(at.into(), size.into());
                if let Err(e) = x.configure(r) {
                    log::debug!("X11 window: {e}");
                }
            }
        }
    }

    /// Its place told without a new size (an X11 window moved).
    pub fn moved(&self, at: (i32, i32)) {
        if let Toplevel::X11(x, _) = self {
            let (l, _, t, _) = x11_frame(x);
            let at = (at.0 - l, at.1 - t);
            let mut g = x.last_configure();
            if (g.loc.x, g.loc.y) != at {
                g.loc = at.into();
                if let Err(e) = x.configure(g) {
                    log::debug!("X11 window: {e}");
                }
            }
        }
    }

    pub fn set_fullscreen(&self, on: bool) {
        match self {
            Toplevel::Xdg(t) => t.with_pending_state(|s| {
                if on {
                    s.states.set(State::Fullscreen);
                } else {
                    s.states.unset(State::Fullscreen);
                }
            }),
            Toplevel::X11(x, _) => {
                let _ = x.set_fullscreen(on);
            }
        }
    }

    pub fn set_activated(&self, on: bool) {
        match self {
            Toplevel::Xdg(t) => {
                t.with_pending_state(|s| {
                    if on {
                        s.states.set(State::Activated);
                    } else {
                        s.states.unset(State::Activated);
                    }
                });
                self.send();
            }
            Toplevel::X11(x, _) => {
                let _ = x.set_activated(on);
            }
        }
    }

    /// What was asked sent (an xdg window's configure; an X11 window was
    /// told already).
    pub fn send(&self) {
        if let Toplevel::Xdg(t) = self
            && t.is_initial_configure_sent()
        {
            t.send_pending_configure();
        }
    }

    /// Told again, even unchanged.
    pub fn resend(&self) {
        if let Toplevel::Xdg(t) = self
            && t.is_initial_configure_sent()
        {
            t.send_configure();
        }
    }

    pub fn close(&self) {
        match self {
            Toplevel::Xdg(t) => t.send_close(),
            Toplevel::X11(x, _) => {
                let _ = x.close();
            }
        }
    }
}

/// A window of a portal's backend (xdg-desktop-portal-gtk, -gnome, KDE's):
/// a file chooser or another question asked for a program, a dialog even
/// when the program named no window of its own as its parent.
pub fn is_portal(app_id: &str) -> bool {
    app_id.starts_with("xdg-desktop-portal") || app_id == "org.freedesktop.impl.portal.desktop.kde"
}

/// An X11 window's frame, as it says it draws one (_GTK_FRAME_EXTENTS):
/// left, right, top, bottom, logical; none taken larger than a shadow is.
fn x11_frame(x: &X11Surface) -> (i32, i32, i32, i32) {
    let e = x.frame_extents();
    let ok = |v: i32| v.clamp(0, 256);
    (ok(e.left), ok(e.right), ok(e.top), ok(e.bottom))
}
