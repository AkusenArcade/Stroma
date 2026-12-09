//! `wlr-output-management`: the monitors as Bioma's display settings (and
//! wlr-randr, kanshi) read and change them. Every head is described as it
//! is (name, every mode it has and the one it runs at, place in the
//! layout). A configuration may change a monitor's mode, among those it
//! has, on a terminal; anything else it asks must leave the heads as they
//! are, or it fails, said so. The mode a configuration chose stays until
//! the monitor's config asks another (`[[monitor]] mode`, which Bioma's
//! MONITORS page writes). A monitor's place is its config's
//! `position`, which Bioma's MONITORS page writes (bioma-monitors.toml), as
//! it does on Umbriel: read here as the heads then stand.

use std::sync::{Arc, Mutex};

use smithay::reexports::{
    wayland_protocols_wlr::output_management::v1::server::{
        zwlr_output_configuration_head_v1::{self, ZwlrOutputConfigurationHeadV1},
        zwlr_output_configuration_v1::{self, ZwlrOutputConfigurationV1},
        zwlr_output_head_v1::{self, ZwlrOutputHeadV1},
        zwlr_output_manager_v1::{self, ZwlrOutputManagerV1},
        zwlr_output_mode_v1::{self, ZwlrOutputModeV1},
    },
    wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, protocol::wl_output::Transform},
};

use crate::{App, heads::ModeSpec};

/// What a client was told of a head.
#[derive(Clone, PartialEq, Debug)]
struct Told {
    name: String,
    size: (u32, u32),
    refresh: i32,
    at: (i32, i32),
    /// Its modes: those its monitor has, or the one it runs at alone.
    modes: Vec<ModeSpec>,
    scale: f64,
    transform: Transform,
}

/// One client's view: its manager, and each head as told, with its
/// resources (the head, a mode resource for each of its modes).
struct Managed {
    manager: ZwlrOutputManagerV1,
    heads: Vec<(Told, ZwlrOutputHeadV1, Vec<(ModeSpec, ZwlrOutputModeV1)>)>,
}

#[derive(Default)]
pub struct OutputManagement {
    serial: u32,
    managed: Vec<Managed>,
    /// The heads last told.
    told: Vec<Told>,
}

/// What a configuration asks of a head.
#[derive(Default, Clone, Debug)]
struct Asked {
    /// The head's name.
    name: String,
    enabled: bool,
    mode: Option<(i32, i32, i32)>,
    position: Option<(i32, i32)>,
    transform: Option<Transform>,
    scale: Option<f64>,
}

pub struct Configuration {
    serial: u32,
    heads: Mutex<Vec<Arc<Mutex<Asked>>>>,
    used: Mutex<bool>,
}

pub fn global(dh: &DisplayHandle) {
    dh.create_global::<App, ZwlrOutputManagerV1, _>(4, ());
}

impl App {
    fn told_heads(&self) -> Vec<(Told, String, String, (i32, i32))> {
        self.heads
            .iter()
            .map(|h| {
                let modes = if h.modes.is_empty() { vec![ModeSpec { size: h.mode, refresh: h.refresh, preferred: true }] } else { h.modes.clone() };
                (Told { name: h.name.clone(), size: h.mode, refresh: h.refresh, at: h.at, modes, scale: h.scale, transform: h.transform.into() }, h.make.clone(), h.model.clone(), h.physical)
            })
            .collect()
    }

    /// Heads came, went, or changed size or place: every manager told.
    pub fn outputs_changed(&mut self) {
        self.colour_changed();
        let now = self.told_heads();
        let dh = self.server.handle.clone();
        let m = &mut self.output_management;
        let told: Vec<Told> = now.iter().map(|(t, ..)| t.clone()).collect();
        if m.told == told {
            return;
        }
        m.told = told;
        m.serial += 1;
        let serial = m.serial;
        m.managed.retain(|x| x.manager.is_alive());
        for x in &mut m.managed {
            let Ok(client) = dh.get_client(x.manager.id()) else { continue };
            // Gone.
            x.heads.retain(|(t, head, _)| {
                let keep = now.iter().any(|(n, ..)| n.name == t.name);
                if !keep {
                    head.finished();
                }
                keep
            });
            for (n, make, model, physical) in &now {
                match x.heads.iter_mut().find(|(t, ..)| t.name == n.name) {
                    Some((t, head, modes)) => {
                        if t.modes != n.modes {
                            modes.retain(|(spec, mode)| {
                                let keep = n.modes.contains(spec);
                                if !keep {
                                    mode.finished();
                                }
                                keep
                            });
                            for spec in &n.modes {
                                if !modes.iter().any(|(s, _)| s == spec)
                                    && let Some(mode) = mode_for(&dh, &client, &x.manager, head, spec)
                                {
                                    modes.push((*spec, mode));
                                }
                            }
                        }
                        if ((t.size, t.refresh) != (n.size, n.refresh) || t.modes != n.modes)
                            && let Some(current) = current_of(modes, n)
                        {
                            head.current_mode(current);
                        }
                        if t.at != n.at {
                            head.position(n.at.0, n.at.1);
                        }
                        if t.scale != n.scale {
                            head.scale(n.scale);
                        }
                        if t.transform != n.transform {
                            head.transform(n.transform);
                        }
                        *t = n.clone();
                    }
                    None => {
                        if let Some(h) = announce(&dh, &client, &x.manager, n, make, model, *physical) {
                            x.heads.push(h);
                        }
                    }
                }
            }
            x.manager.done(serial);
        }
    }
}

/// One mode of a head, made for one manager and described.
fn mode_for(dh: &DisplayHandle, client: &Client, manager: &ZwlrOutputManagerV1, head: &ZwlrOutputHeadV1, spec: &ModeSpec) -> Option<ZwlrOutputModeV1> {
    let mode = client.create_resource::<ZwlrOutputModeV1, _, App>(dh, manager.version(), *spec).ok()?;
    head.mode(&mode);
    mode.size(spec.size.0 as i32, spec.size.1 as i32);
    mode.refresh(spec.refresh);
    if spec.preferred {
        mode.preferred();
    }
    Some(mode)
}

/// The mode a head runs at, among those told.
fn current_of<'a>(modes: &'a [(ModeSpec, ZwlrOutputModeV1)], t: &Told) -> Option<&'a ZwlrOutputModeV1> {
    modes.iter().filter(|(s, _)| s.size == t.size).min_by_key(|(s, _)| (s.refresh - t.refresh).abs()).map(|(_, m)| m)
}

/// A head described to one manager: its head and its modes.
fn announce(dh: &DisplayHandle, client: &Client, manager: &ZwlrOutputManagerV1, t: &Told, make: &str, model: &str, physical: (i32, i32)) -> Option<(Told, ZwlrOutputHeadV1, Vec<(ModeSpec, ZwlrOutputModeV1)>)> {
    let v = manager.version();
    let head = client.create_resource::<ZwlrOutputHeadV1, _, App>(dh, v, t.name.clone()).ok()?;
    manager.head(&head);
    head.name(t.name.clone());
    head.description(format!("{make} {model} ({})", t.name));
    head.physical_size(physical.0, physical.1);
    let modes: Vec<(ModeSpec, ZwlrOutputModeV1)> = t.modes.iter().filter_map(|spec| Some((*spec, mode_for(dh, client, manager, &head, spec)?))).collect();
    head.enabled(1);
    if let Some(current) = current_of(&modes, t) {
        head.current_mode(current);
    }
    head.position(t.at.0, t.at.1);
    head.transform(t.transform);
    head.scale(t.scale);
    if v >= 2 {
        head.make(make.to_owned());
        head.model(model.to_owned());
    }
    if v >= 4 {
        head.adaptive_sync(zwlr_output_head_v1::AdaptiveSyncState::Disabled);
    }
    Some((t.clone(), head, modes))
}

impl GlobalDispatch<ZwlrOutputManagerV1, ()> for App {
    fn bind(app: &mut App, dh: &DisplayHandle, client: &Client, resource: New<ZwlrOutputManagerV1>, _: &(), data: &mut DataInit<'_, App>) {
        let manager = data.init(resource, ());
        let now = app.told_heads();
        let heads = now.iter().filter_map(|(t, make, model, physical)| announce(dh, client, &manager, t, make, model, *physical)).collect();
        let m = &mut app.output_management;
        m.told = now.into_iter().map(|(t, ..)| t).collect();
        manager.done(m.serial);
        m.managed.push(Managed { manager, heads });
    }
}

impl Dispatch<ZwlrOutputManagerV1, ()> for App {
    fn request(app: &mut App, _: &Client, manager: &ZwlrOutputManagerV1, request: zwlr_output_manager_v1::Request, _: &(), _: &DisplayHandle, data: &mut DataInit<'_, App>) {
        match request {
            zwlr_output_manager_v1::Request::CreateConfiguration { id, serial } => {
                data.init(id, Configuration { serial, heads: Mutex::new(Vec::new()), used: Mutex::new(false) });
            }
            zwlr_output_manager_v1::Request::Stop => {
                app.output_management.managed.retain(|x| &x.manager != manager);
                manager.finished();
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrOutputHeadV1, String> for App {
    fn request(_: &mut App, _: &Client, _: &ZwlrOutputHeadV1, _: zwlr_output_head_v1::Request, _: &String, _: &DisplayHandle, _: &mut DataInit<'_, App>) {}
}

impl Dispatch<ZwlrOutputModeV1, ModeSpec> for App {
    fn request(_: &mut App, _: &Client, _: &ZwlrOutputModeV1, _: zwlr_output_mode_v1::Request, _: &ModeSpec, _: &DisplayHandle, _: &mut DataInit<'_, App>) {}
}

impl Dispatch<ZwlrOutputConfigurationV1, Configuration> for App {
    fn request(
        app: &mut App,
        _: &Client,
        config: &ZwlrOutputConfigurationV1,
        request: zwlr_output_configuration_v1::Request,
        data: &Configuration,
        _: &DisplayHandle,
        init: &mut DataInit<'_, App>,
    ) {
        use zwlr_output_configuration_v1::Request;
        match request {
            Request::EnableHead { id, head } => {
                let name = head.data::<String>().cloned().unwrap_or_default();
                let asked = Arc::new(Mutex::new(Asked { name, enabled: true, ..Asked::default() }));
                data.heads.lock().unwrap().push(asked.clone());
                init.init(id, asked);
            }
            Request::DisableHead { head } => {
                let name = head.data::<String>().cloned().unwrap_or_default();
                data.heads.lock().unwrap().push(Arc::new(Mutex::new(Asked { name, ..Asked::default() })));
            }
            Request::Apply | Request::Test => {
                let applying = matches!(request, Request::Apply);
                let mut used = data.used.lock().unwrap();
                if *used {
                    config.post_error(zwlr_output_configuration_v1::Error::AlreadyUsed, "this configuration was used already");
                    return;
                }
                *used = true;
                if data.serial != app.output_management.serial {
                    config.cancelled();
                    return;
                }
                let heads = data.heads.lock().unwrap();
                // Every head named, each left as it is but for its mode,
                // which may be any it has on a terminal.
                let terminal = matches!(app.backend, crate::backend::Backend::Tty(_));
                let mut switches: Vec<(String, stroma_config::ModeAsked)> = Vec::new();
                let fits = heads.len() == app.heads.len()
                    && heads.iter().all(|a| {
                        let a = a.lock().unwrap();
                        app.heads.iter().find(|h| h.name == a.name).is_some_and(|h| {
                            let mode = match a.mode {
                                None => true,
                                Some((mw, mh, r)) if (mw as u32, mh as u32) == h.mode && (r == 0 || (r - h.refresh).abs() <= 500) => true,
                                Some((mw, mh, r)) => {
                                    let size = (mw as u32, mh as u32);
                                    let has = terminal && h.modes.iter().any(|m| m.size == size && (r == 0 || (m.refresh - r).abs() <= 500));
                                    if has {
                                        switches.push((h.name.clone(), stroma_config::ModeAsked { size, refresh: (r != 0).then_some(r) }));
                                    }
                                    has
                                }
                            };
                            a.enabled
                                && mode
                                && a.position.is_none_or(|p| p == h.at)
                                && a.transform.is_none_or(|t| t == Transform::from(h.transform))
                                && a.scale.is_none_or(|s| (s - h.scale).abs() < 1e-6)
                        })
                    });
                if !fits {
                    log::info!("output configuration refused: Stroma changes a monitor's mode alone ({:?})", heads.iter().map(|a| a.lock().unwrap().clone()).collect::<Vec<_>>());
                    config.failed();
                    return;
                }
                if applying
                    && let crate::backend::Backend::Tty(t) = &mut app.backend
                {
                    for (name, asked) in switches {
                        log::info!("{name}: mode {}x{} asked by a client", asked.size.0, asked.size.1);
                        t.want_mode(&name, Some(asked));
                    }
                }
                config.succeeded();
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrOutputConfigurationHeadV1, Arc<Mutex<Asked>>> for App {
    fn request(
        _: &mut App,
        _: &Client,
        _: &ZwlrOutputConfigurationHeadV1,
        request: zwlr_output_configuration_head_v1::Request,
        asked: &Arc<Mutex<Asked>>,
        _: &DisplayHandle,
        _: &mut DataInit<'_, App>,
    ) {
        use zwlr_output_configuration_head_v1::Request;
        let mut a = asked.lock().unwrap();
        match request {
            Request::SetMode { mode } => {
                if let Some(spec) = mode.data::<ModeSpec>() {
                    a.mode = Some((spec.size.0 as i32, spec.size.1 as i32, spec.refresh));
                }
            }
            Request::SetCustomMode { width, height, refresh } => a.mode = Some((width, height, refresh)),
            Request::SetPosition { x, y } => a.position = Some((x, y)),
            Request::SetTransform { transform } => a.transform = transform.into_result().ok(),
            Request::SetScale { scale } => a.scale = Some(scale),
            _ => {}
        }
    }
}
