//! `wlr-output-management`: the monitors as Bioma's display settings (and
//! wlr-randr, kanshi) read and change them. Every head is described as it
//! is (name, mode, place in the layout); a configuration is applied only
//! if it leaves them as they are. Anything else fails, said so, until
//! Stroma changes modes itself (phase 2). A monitor's place is its config's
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

use crate::App;

/// What a client was told of a head.
#[derive(Clone, PartialEq, Debug)]
struct Told {
    name: String,
    size: (u32, u32),
    refresh: i32,
    at: (i32, i32),
}

/// One client's view: its manager, and each head as told, with its
/// resources (the head, its current mode).
struct Managed {
    manager: ZwlrOutputManagerV1,
    heads: Vec<(Told, ZwlrOutputHeadV1, ZwlrOutputModeV1)>,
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
        self.heads.iter().map(|h| (Told { name: h.name.clone(), size: h.size, refresh: h.refresh, at: h.at }, h.make.clone(), h.model.clone(), h.physical)).collect()
    }

    /// Heads came, went, or changed size or place: every manager told.
    pub fn outputs_changed(&mut self) {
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
                    Some((t, head, mode)) => {
                        if (t.size, t.refresh) != (n.size, n.refresh) {
                            let Ok(new) = client.create_resource::<ZwlrOutputModeV1, _, App>(&dh, x.manager.version(), n.size) else { continue };
                            head.mode(&new);
                            describe_mode(&new, n);
                            head.current_mode(&new);
                            mode.finished();
                            *mode = new;
                        }
                        if t.at != n.at {
                            head.position(n.at.0, n.at.1);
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

fn describe_mode(mode: &ZwlrOutputModeV1, t: &Told) {
    mode.size(t.size.0 as i32, t.size.1 as i32);
    mode.refresh(t.refresh);
    mode.preferred();
}

/// A head described to one manager: its head and its mode.
fn announce(dh: &DisplayHandle, client: &Client, manager: &ZwlrOutputManagerV1, t: &Told, make: &str, model: &str, physical: (i32, i32)) -> Option<(Told, ZwlrOutputHeadV1, ZwlrOutputModeV1)> {
    let v = manager.version();
    let head = client.create_resource::<ZwlrOutputHeadV1, _, App>(dh, v, t.name.clone()).ok()?;
    let mode = client.create_resource::<ZwlrOutputModeV1, _, App>(dh, v, t.size).ok()?;
    manager.head(&head);
    head.name(t.name.clone());
    head.description(format!("{make} {model} ({})", t.name));
    head.physical_size(physical.0, physical.1);
    head.mode(&mode);
    describe_mode(&mode, t);
    head.enabled(1);
    head.current_mode(&mode);
    head.position(t.at.0, t.at.1);
    head.transform(Transform::Normal);
    head.scale(1.0);
    if v >= 2 {
        head.make(make.to_owned());
        head.model(model.to_owned());
    }
    if v >= 4 {
        head.adaptive_sync(zwlr_output_head_v1::AdaptiveSyncState::Disabled);
    }
    Some((t.clone(), head, mode))
}

impl GlobalDispatch<ZwlrOutputManagerV1, ()> for App {
    fn bind(app: &mut App, dh: &DisplayHandle, client: &Client, resource: New<ZwlrOutputManagerV1>, _: &(), data: &mut DataInit<'_, App>) {
        let manager = data.init(resource, ());
        let heads = app.told_heads().iter().filter_map(|(t, make, model, physical)| announce(dh, client, &manager, t, make, model, *physical)).collect();
        let m = &mut app.output_management;
        m.told = app.heads.iter().map(|h| Told { name: h.name.clone(), size: h.size, refresh: h.refresh, at: h.at }).collect();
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

impl Dispatch<ZwlrOutputModeV1, (u32, u32)> for App {
    fn request(_: &mut App, _: &Client, _: &ZwlrOutputModeV1, _: zwlr_output_mode_v1::Request, _: &(u32, u32), _: &DisplayHandle, _: &mut DataInit<'_, App>) {}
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
                // Every head named, each left as it is.
                let unchanged = heads.len() == app.heads.len()
                    && heads.iter().all(|a| {
                        let a = a.lock().unwrap();
                        app.heads.iter().find(|h| h.name == a.name).is_some_and(|h| {
                            let (w, h_, at) = (h.size.0 as i32, h.size.1 as i32, h.at);
                            a.enabled
                                && a.mode.is_none_or(|(mw, mh, r)| (mw, mh) == (w, h_) && (r == 0 || r == h.refresh))
                                && a.position.is_none_or(|p| p == at)
                                && a.transform.is_none_or(|t| t == Transform::Normal)
                                && a.scale.is_none_or(|s| (s - 1.0).abs() < 1e-6)
                        })
                    });
                if unchanged {
                    config.succeeded();
                } else {
                    log::info!("output configuration refused: Stroma cannot change its monitors yet ({:?})", heads.iter().map(|a| a.lock().unwrap().clone()).collect::<Vec<_>>());
                    config.failed();
                }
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
                if let Some(&(w, h)) = mode.data::<(u32, u32)>() {
                    a.mode = Some((w as i32, h as i32, 0));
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
