//! Tearing: a fullscreen game's frame shown the moment it is ready, over
//! the one the monitor is still drawing, rather than at its next refresh
//! (`wp-tearing-control-v1`; Mesa asks it for a Vulkan or OpenGL program
//! with its vertical sync off, Xwayland for an X11 one). A frame sooner,
//! and a line where the two pictures meet.
//!
//! Off unless a monitor's config lets it (`[[monitor]] tearing`), and then
//! only for a window that asks, or as a rule's `tearing` says for it. It
//! is a flip of the monitor's own (`Tty::scan_out`), so only a client's
//! buffer shown straight tears (crate::scanout): a frame Stroma draws, the
//! desktop's or a game's with something over it, never does.

use std::sync::atomic::{AtomicBool, Ordering};

use smithay::{
    reexports::{
        wayland_protocols::wp::tearing_control::v1::server::{
            wp_tearing_control_manager_v1::{self, WpTearingControlManagerV1},
            wp_tearing_control_v1::{self, PresentationHint, WpTearingControlV1},
        },
        wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, WEnum, Weak, protocol::wl_surface::WlSurface},
    },
    wayland::compositor::{Cacheable, TraversalAction, with_states, with_surface_tree_downward},
};

use crate::App;

/// Whether a surface asks to tear, in force from its next commit.
#[derive(Clone, Copy, Default, Debug)]
struct Asks(bool);

impl Cacheable for Asks {
    fn commit(&mut self, _: &DisplayHandle) -> Asks {
        *self
    }
    fn merge_into(self, into: &mut Asks, _: &DisplayHandle) {
        *into = self;
    }
}

/// A surface has a tearing control: it can have but one.
#[derive(Default)]
struct Held(AtomicBool);

fn ask(surface: &Weak<WlSurface>, tear: bool) {
    if let Ok(s) = surface.upgrade() {
        with_states(&s, |s| s.cached_state.get::<Asks>().pending().0 = tear);
    }
}

/// Whether a window's surface, or one within it, asks to tear.
pub fn asks(root: &WlSurface) -> bool {
    let mut found = false;
    with_surface_tree_downward(
        root,
        (),
        |_, _, ()| TraversalAction::DoChildren(()),
        |_, s, ()| found |= s.cached_state.get::<Asks>().current().0,
        |_, _, ()| true,
    );
    found
}

pub fn global(dh: &DisplayHandle) {
    dh.create_global::<App, WpTearingControlManagerV1, _>(1, ());
}

impl App {
    /// Each head's fullscreen window let to tear, or not, by its monitor's
    /// config and the rules: read when what is fullscreen, or the config,
    /// changes.
    pub(crate) fn apply_tearing(&mut self) {
        for i in 0..self.heads.len() {
            let c = self.config.config();
            let allowed = c.monitors.iter().any(|m| m.name == self.heads[i].name && m.tearing);
            let ruled = allowed.then(|| self.fullscreen_window(i)).flatten().map(|id| {
                let toplevel = &self.windows[&id].toplevel;
                let (title, app_id) = toplevel.title_and_app();
                let dialog = toplevel.is_dialog();
                c.rules.iter().rev().filter(|r| r.matches(&app_id, &title, dialog)).find_map(|r| r.tearing)
            });
            self.heads[i].tearing = ruled.map_or(Tearing::Never, |r| match r {
                Some(true) => Tearing::Always,
                Some(false) => Tearing::Never,
                None => Tearing::Asked,
            });
        }
    }

    /// Whether a head's fullscreen window is to tear, where it is shown
    /// straight.
    pub(crate) fn tears(&self, head: usize) -> bool {
        match self.heads[head].tearing {
            Tearing::Never => false,
            Tearing::Always => self.fullscreen_on(head),
            Tearing::Asked => self.fullscreen_window(head).is_some_and(|id| asks(self.windows[&id].toplevel.wl_surface())),
        }
    }
}

/// When a head's fullscreen window tears.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum Tearing {
    #[default]
    Never,
    Asked,
    Always,
}

impl GlobalDispatch<WpTearingControlManagerV1, ()> for App {
    fn bind(_: &mut App, _: &DisplayHandle, _: &Client, resource: New<WpTearingControlManagerV1>, _: &(), data: &mut DataInit<'_, App>) {
        data.init(resource, ());
    }
}

impl Dispatch<WpTearingControlManagerV1, ()> for App {
    fn request(_: &mut App, _: &Client, manager: &WpTearingControlManagerV1, request: wp_tearing_control_manager_v1::Request, _: &(), _: &DisplayHandle, data: &mut DataInit<'_, App>) {
        if let wp_tearing_control_manager_v1::Request::GetTearingControl { id, surface } = request {
            let had = with_states(&surface, |s| {
                s.data_map.insert_if_missing_threadsafe(Held::default);
                s.data_map.get::<Held>().expect("put above").0.swap(true, Ordering::Relaxed)
            });
            data.init(id, surface.downgrade());
            if had {
                manager.post_error(wp_tearing_control_manager_v1::Error::TearingControlExists, "the surface has a tearing control already");
            }
        }
    }
}

impl Dispatch<WpTearingControlV1, Weak<WlSurface>> for App {
    fn request(_: &mut App, _: &Client, _: &WpTearingControlV1, request: wp_tearing_control_v1::Request, surface: &Weak<WlSurface>, _: &DisplayHandle, _: &mut DataInit<'_, App>) {
        match request {
            wp_tearing_control_v1::Request::SetPresentationHint { hint } => ask(surface, hint == WEnum::Value(PresentationHint::Async)),
            wp_tearing_control_v1::Request::Destroy => {
                ask(surface, false);
                if let Ok(s) = surface.upgrade() {
                    with_states(&s, |s| {
                        if let Some(h) = s.data_map.get::<Held>() {
                            h.0.store(false, Ordering::Relaxed);
                        }
                    });
                }
            }
            _ => {}
        }
    }
}
