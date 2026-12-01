//! `wlr-output-management`: the monitors as Bioma's display settings (and
//! wlr-randr, kanshi) read and change them. Nested or headless there is one
//! virtual monitor, the size of Stroma's window: it is described as it is,
//! and a configuration is applied only if it leaves it as it is. Anything
//! else fails, said so, until Stroma drives screens of its own (phase 2).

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

const REFRESH: i32 = 60_000;

/// One client's view: its manager, the head, the head's current mode.
struct Managed {
    manager: ZwlrOutputManagerV1,
    head: ZwlrOutputHeadV1,
    mode: ZwlrOutputModeV1,
}

#[derive(Default)]
pub struct OutputManagement {
    serial: u32,
    managed: Vec<Managed>,
    /// The size last told.
    size: (u32, u32),
}

/// What a configuration asks of the head.
#[derive(Default, Clone, Debug)]
struct Asked {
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
    /// The monitor's size changed: every manager told its new mode.
    pub fn outputs_changed(&mut self) {
        let size = self.size;
        let dh = self.server.handle.clone();
        let m = &mut self.output_management;
        if m.size == size {
            return;
        }
        m.size = size;
        m.serial += 1;
        let serial = m.serial;
        m.managed.retain(|x| x.manager.is_alive());
        for x in &mut m.managed {
            let Ok(client) = dh.get_client(x.manager.id()) else { continue };
            let Ok(mode) = client.create_resource::<ZwlrOutputModeV1, _, App>(&dh, x.manager.version(), size) else { continue };
            x.head.mode(&mode);
            mode.size(size.0 as i32, size.1 as i32);
            mode.refresh(REFRESH);
            mode.preferred();
            x.head.current_mode(&mode);
            x.mode.finished();
            x.mode = mode;
            x.manager.done(serial);
        }
    }
}

impl GlobalDispatch<ZwlrOutputManagerV1, ()> for App {
    fn bind(app: &mut App, dh: &DisplayHandle, client: &Client, resource: New<ZwlrOutputManagerV1>, _: &(), data: &mut DataInit<'_, App>) {
        let manager = data.init(resource, ());
        let v = manager.version();
        let (Ok(head), Ok(mode)) = (
            client.create_resource::<ZwlrOutputHeadV1, _, App>(dh, v, ()),
            client.create_resource::<ZwlrOutputModeV1, _, App>(dh, v, app.size),
        ) else {
            return;
        };
        let (w, h) = app.size;
        manager.head(&head);
        head.name(app.server.output.name());
        head.description("Stroma's virtual monitor".into());
        head.physical_size(0, 0);
        head.mode(&mode);
        mode.size(w as i32, h as i32);
        mode.refresh(REFRESH);
        mode.preferred();
        head.enabled(1);
        head.current_mode(&mode);
        head.position(0, 0);
        head.transform(Transform::Normal);
        head.scale(1.0);
        if v >= 2 {
            head.make("Stroma".into());
            head.model("virtual".into());
        }
        if v >= 4 {
            head.adaptive_sync(zwlr_output_head_v1::AdaptiveSyncState::Disabled);
        }
        let m = &mut app.output_management;
        m.size = app.size;
        manager.done(m.serial);
        m.managed.push(Managed { manager, head, mode });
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

impl Dispatch<ZwlrOutputHeadV1, ()> for App {
    fn request(_: &mut App, _: &Client, _: &ZwlrOutputHeadV1, _: zwlr_output_head_v1::Request, _: &(), _: &DisplayHandle, _: &mut DataInit<'_, App>) {}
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
            Request::EnableHead { id, .. } => {
                let asked = Arc::new(Mutex::new(Asked { enabled: true, ..Asked::default() }));
                data.heads.lock().unwrap().push(asked.clone());
                init.init(id, asked);
            }
            Request::DisableHead { .. } => data.heads.lock().unwrap().push(Arc::new(Mutex::new(Asked::default()))),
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
                let (w, h) = (app.size.0 as i32, app.size.1 as i32);
                let heads = data.heads.lock().unwrap();
                let unchanged = heads.len() == 1 && {
                    let a = heads[0].lock().unwrap();
                    a.enabled
                        && a.mode.is_none_or(|(mw, mh, r)| (mw, mh) == (w, h) && (r == 0 || r == REFRESH))
                        && a.position.is_none_or(|p| p == (0, 0))
                        && a.transform.is_none_or(|t| t == Transform::Normal)
                        && a.scale.is_none_or(|s| (s - 1.0).abs() < 1e-6)
                };
                if unchanged {
                    config.succeeded();
                } else {
                    log::info!("output configuration refused: the virtual monitor cannot change yet ({:?})", heads.iter().map(|a| a.lock().unwrap().clone()).collect::<Vec<_>>());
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
                    a.mode = Some((w as i32, h as i32, REFRESH));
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
