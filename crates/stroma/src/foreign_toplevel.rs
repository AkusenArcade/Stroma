//! `wlr-foreign-toplevel-management`: the windows as docks, task bars and
//! switchers of other programs see and drive them (Bioma itself reads
//! Stroma's socket). Each window a handle, told its title, program, output
//! and whether it is focused; asked to activate, it is focused and its room
//! shown; asked to close, it is asked to close. Stroma neither minimizes
//! nor maximizes (its layout does not), and says neither.

use std::collections::HashMap;

use smithay::reexports::{
    wayland_protocols_wlr::foreign_toplevel::v1::server::{
        zwlr_foreign_toplevel_handle_v1::{self, State, ZwlrForeignToplevelHandleV1},
        zwlr_foreign_toplevel_manager_v1::{self, ZwlrForeignToplevelManagerV1},
    },
    wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource},
};
use stroma_ipc::Action;

use crate::App;

/// A window as last told to one handle.
#[derive(PartialEq, Clone, Default)]
struct Told {
    title: String,
    app_id: String,
    focused: bool,
}

#[derive(Default)]
pub struct ForeignToplevels {
    managers: Vec<ZwlrForeignToplevelManagerV1>,
    /// By window: each manager's handle, and what it was told.
    handles: HashMap<u64, Vec<(ZwlrForeignToplevelHandleV1, Told)>>,
}

pub fn global(dh: &DisplayHandle) {
    dh.create_global::<App, ZwlrForeignToplevelManagerV1, _>(3, ());
}

impl App {
    /// Every handle brought up to date with the windows: new ones made,
    /// changes told, closed windows' handles closed. Nothing without a
    /// manager listening.
    pub fn tell_toplevels(&mut self) {
        let ft = &mut self.foreign_toplevels;
        ft.managers.retain(|m| m.is_alive());
        if ft.managers.is_empty() && ft.handles.is_empty() {
            return;
        }
        let windows = self.window_records();
        let dh = self.server.handle.clone();
        // Each window's head's output, by its id.
        let outputs: std::collections::HashMap<u64, smithay::output::Output> = windows
            .iter()
            .map(|w| (w.id, self.heads[self.head_of_window(w.id)].output.clone()))
            .collect();
        let ft = &mut self.foreign_toplevels;
        ft.handles.retain(|id, handles| {
            let open = windows.iter().any(|w| w.id == *id);
            if !open {
                for (h, _) in handles.iter() {
                    h.closed();
                }
            }
            open
        });
        for w in &windows {
            let now = Told { title: w.title.clone().unwrap_or_default(), app_id: w.app_id.clone().unwrap_or_default(), focused: w.focused };
            let handles = ft.handles.entry(w.id).or_default();
            handles.retain(|(h, _)| h.is_alive());
            for m in &ft.managers {
                if handles.iter().any(|(h, _)| h.id().same_client_as(&m.id())) {
                    continue;
                }
                let Ok(client) = dh.get_client(m.id()) else { continue };
                let Ok(h) = client.create_resource::<ZwlrForeignToplevelHandleV1, _, App>(&dh, m.version(), w.id) else { continue };
                m.toplevel(&h);
                for o in outputs.get(&w.id).into_iter().flat_map(|o| o.client_outputs(&client)) {
                    h.output_enter(&o);
                }
                handles.push((h, Told { title: "\u{0}".into(), ..Told::default() }));
            }
            for (h, told) in handles.iter_mut() {
                if *told == now {
                    continue;
                }
                if told.title != now.title {
                    h.title(now.title.clone());
                }
                if told.app_id != now.app_id {
                    h.app_id(now.app_id.clone());
                }
                let state: Vec<u8> = if now.focused { (State::Activated as u32).to_ne_bytes().to_vec() } else { Vec::new() };
                h.state(state);
                h.done();
                *told = now.clone();
            }
        }
    }
}

impl GlobalDispatch<ZwlrForeignToplevelManagerV1, ()> for App {
    fn bind(app: &mut App, _: &DisplayHandle, _: &Client, resource: New<ZwlrForeignToplevelManagerV1>, _: &(), data: &mut DataInit<'_, App>) {
        let m = data.init(resource, ());
        app.foreign_toplevels.managers.push(m);
        app.tell_toplevels();
    }
}

impl Dispatch<ZwlrForeignToplevelManagerV1, ()> for App {
    fn request(app: &mut App, _: &Client, m: &ZwlrForeignToplevelManagerV1, request: zwlr_foreign_toplevel_manager_v1::Request, _: &(), _: &DisplayHandle, _: &mut DataInit<'_, App>) {
        if let zwlr_foreign_toplevel_manager_v1::Request::Stop = request {
            app.foreign_toplevels.managers.retain(|x| x != m);
            m.finished();
        }
    }
}

impl Dispatch<ZwlrForeignToplevelHandleV1, u64> for App {
    fn request(app: &mut App, _: &Client, _: &ZwlrForeignToplevelHandleV1, request: zwlr_foreign_toplevel_handle_v1::Request, id: &u64, _: &DisplayHandle, _: &mut DataInit<'_, App>) {
        use zwlr_foreign_toplevel_handle_v1::Request;
        match request {
            Request::Activate { .. } => app.run(Action::FocusWindow(*id)),
            Request::Close => app.run(Action::CloseWindow(Some(*id))),
            _ => {}
        }
    }
}
