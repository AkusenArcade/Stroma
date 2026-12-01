//! `ext-workspace-v1`: the rooms as bars and panels of other programs see
//! and drive them (Bioma itself reads Stroma's socket). Each monitor a
//! group, each room on its line a workspace: told its name (a declared
//! room's, else its place), its place on the line as its one coordinate,
//! and whether it is shown; a declared room's name is also its stable id.
//! Asked to activate, a room is shown on its monitor, once the client
//! commits. Rooms come and go with their windows, so a client neither makes,
//! removes nor moves them (its capabilities say only `activate`).

use std::collections::HashMap;

use smithay::reexports::{
    wayland_protocols::ext::workspace::v1::server::{
        ext_workspace_group_handle_v1::{self, ExtWorkspaceGroupHandleV1, GroupCapabilities},
        ext_workspace_handle_v1::{self, ExtWorkspaceHandleV1, State, WorkspaceCapabilities},
        ext_workspace_manager_v1::{self, ExtWorkspaceManagerV1},
    },
    wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, backend::ClientId},
};
use stroma_ipc::Action;

use crate::App;

/// A room as last told to one client.
#[derive(PartialEq, Clone)]
struct Told {
    name: String,
    index: u32,
    shown: bool,
    monitor: String,
}

struct Manager {
    manager: ExtWorkspaceManagerV1,
    /// By monitor name.
    groups: Vec<(String, ExtWorkspaceGroupHandleV1)>,
    /// By room id.
    rooms: Vec<(u64, ExtWorkspaceHandleV1, Told)>,
}

#[derive(Default)]
pub struct Workspaces {
    managers: Vec<Manager>,
    /// Asked for and not yet committed, by client.
    pending: HashMap<ClientId, Vec<Action>>,
}

pub fn global(dh: &DisplayHandle) {
    dh.create_global::<App, ExtWorkspaceManagerV1, _>(1, ());
}

impl App {
    /// Every client's groups and workspaces brought up to date with the
    /// monitors and rooms, and `done` said where anything changed. Nothing
    /// without a client listening.
    pub fn tell_workspaces(&mut self) {
        self.workspaces.managers.retain(|m| m.manager.is_alive());
        if self.workspaces.managers.is_empty() {
            return;
        }
        let rooms = self.room_records();
        let dh = self.server.handle.clone();
        let outputs: Vec<smithay::output::Output> = self.heads.iter().map(|h| h.output.clone()).collect();
        for m in &mut self.workspaces.managers {
            let Ok(client) = dh.get_client(m.manager.id()) else { continue };
            let mut changed = false;
            // Groups: one for each monitor with a room.
            let mut monitors: Vec<&str> = Vec::new();
            for r in &rooms {
                if !monitors.contains(&r.monitor.as_str()) {
                    monitors.push(&r.monitor);
                }
            }
            m.groups.retain(|(name, g)| {
                let keep = monitors.contains(&name.as_str());
                if !keep {
                    g.removed();
                    changed = true;
                }
                keep
            });
            for name in &monitors {
                if m.groups.iter().any(|(n, _)| n == name) {
                    continue;
                }
                let Ok(g) = client.create_resource::<ExtWorkspaceGroupHandleV1, _, App>(&dh, 1, ()) else { continue };
                m.manager.workspace_group(&g);
                g.capabilities(GroupCapabilities::empty());
                if let Some(output) = outputs.iter().find(|o| o.name() == *name) {
                    for o in output.client_outputs(&client) {
                        g.output_enter(&o);
                    }
                }
                m.groups.push(((*name).to_owned(), g));
                changed = true;
            }
            let group = |groups: &[(String, ExtWorkspaceGroupHandleV1)], monitor: &str| groups.iter().find(|(n, _)| n == monitor).map(|(_, g)| g.clone());
            // Rooms gone.
            let groups = m.groups.clone();
            m.rooms.retain(|(id, ws, told)| {
                let keep = rooms.iter().any(|r| r.id == *id);
                if !keep {
                    if let Some(g) = group(&groups, &told.monitor) {
                        g.workspace_leave(ws);
                    }
                    ws.removed();
                    changed = true;
                }
                keep
            });
            for r in &rooms {
                let now = Told {
                    name: r.name.clone().unwrap_or_else(|| r.index.to_string()),
                    index: r.index as u32,
                    shown: r.shown,
                    monitor: r.monitor.clone(),
                };
                let at = m.rooms.iter().position(|(id, _, _)| *id == r.id);
                let at = match at {
                    Some(i) => i,
                    None => {
                        let Ok(ws) = client.create_resource::<ExtWorkspaceHandleV1, _, App>(&dh, 1, r.id) else { continue };
                        m.manager.workspace(&ws);
                        if let Some(name) = &r.name {
                            ws.id(name.clone());
                        }
                        ws.capabilities(WorkspaceCapabilities::Activate);
                        // Told everything below, as a change from nothing.
                        let nothing = Told { name: "\u{0}".into(), index: 0, shown: !now.shown, monitor: String::new() };
                        m.rooms.push((r.id, ws, nothing));
                        m.rooms.len() - 1
                    }
                };
                let (_, ws, told) = &mut m.rooms[at];
                if *told == now {
                    continue;
                }
                if told.name != now.name {
                    ws.name(now.name.clone());
                }
                if told.index != now.index {
                    ws.coordinates(now.index.to_ne_bytes().to_vec());
                }
                if told.shown != now.shown {
                    ws.state(if now.shown { State::Active } else { State::empty() });
                }
                if told.monitor != now.monitor {
                    if let Some(g) = group(&groups, &told.monitor) {
                        g.workspace_leave(ws);
                    }
                    if let Some(g) = group(&groups, &now.monitor) {
                        g.workspace_enter(ws);
                    }
                }
                *told = now;
                changed = true;
            }
            if changed {
                m.manager.done();
            }
        }
    }
}

impl GlobalDispatch<ExtWorkspaceManagerV1, ()> for App {
    fn bind(app: &mut App, _: &DisplayHandle, _: &Client, resource: New<ExtWorkspaceManagerV1>, _: &(), data: &mut DataInit<'_, App>) {
        let manager = data.init(resource, ());
        app.workspaces.managers.push(Manager { manager, groups: Vec::new(), rooms: Vec::new() });
        app.tell_workspaces();
    }
}

impl Dispatch<ExtWorkspaceManagerV1, ()> for App {
    fn request(app: &mut App, client: &Client, m: &ExtWorkspaceManagerV1, request: ext_workspace_manager_v1::Request, _: &(), _: &DisplayHandle, _: &mut DataInit<'_, App>) {
        match request {
            ext_workspace_manager_v1::Request::Commit => {
                for action in app.workspaces.pending.remove(&client.id()).unwrap_or_default() {
                    app.run(action);
                }
            }
            ext_workspace_manager_v1::Request::Stop => {
                app.workspaces.managers.retain(|x| x.manager != *m);
                app.workspaces.pending.remove(&client.id());
                m.finished();
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtWorkspaceGroupHandleV1, ()> for App {
    fn request(_: &mut App, _: &Client, _: &ExtWorkspaceGroupHandleV1, _: ext_workspace_group_handle_v1::Request, _: &(), _: &DisplayHandle, _: &mut DataInit<'_, App>) {
        // create_workspace is not among its capabilities; destroy needs nothing.
    }
}

impl Dispatch<ExtWorkspaceHandleV1, u64> for App {
    fn request(app: &mut App, client: &Client, _: &ExtWorkspaceHandleV1, request: ext_workspace_handle_v1::Request, id: &u64, _: &DisplayHandle, _: &mut DataInit<'_, App>) {
        if let ext_workspace_handle_v1::Request::Activate = request {
            app.workspaces.pending.entry(client.id()).or_default().push(Action::ShowRoom(*id));
        }
    }
}
