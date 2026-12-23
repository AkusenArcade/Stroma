//! `wlr-output-management`: the monitors as Bioma's display settings (and
//! wlr-randr, kanshi) read and change them. Every head is described as it
//! is (name, every mode it has and the one it runs at, place in the
//! layout, whether it is on). A configuration may switch a monitor off or on
//! (`switch_head`), never the last one on, and change its mode, among those
//! it has, on a terminal; anything else it asks must leave the heads as they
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

use crate::{
    App,
    heads::{HeadSpec, ModeSpec},
};

/// What a client was told of a head.
#[derive(Clone, PartialEq, Debug)]
struct Told {
    name: String,
    /// Off: switched off by a configuration, the rest as it was then.
    on: bool,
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
    /// The monitors switched off, still plugged in.
    off: Vec<Off>,
}

/// A monitor switched off: what it is and how it stood, told with the heads
/// so that it can be switched on again.
struct Off {
    spec: HeadSpec,
    at: (i32, i32),
    scale: f64,
    transform: Transform,
}

impl OutputManagement {
    /// The monitors switched off.
    pub fn off_names(&self) -> impl Iterator<Item = &str> {
        self.off.iter().map(|o| o.spec.name.as_str())
    }
}

/// What is told of a head: how it stands, its make, model and millimetres.
type Described = (Told, String, String, (i32, i32));

fn modes_told(modes: &[ModeSpec], size: (u32, u32), refresh: i32) -> Vec<ModeSpec> {
    if modes.is_empty() { vec![ModeSpec { size, refresh, preferred: true }] } else { modes.to_vec() }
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
    fn told_heads(&self) -> Vec<Described> {
        let on = self.heads.iter().map(|h| {
            let modes = modes_told(&h.modes, h.mode, h.refresh);
            (Told { name: h.name.clone(), on: true, size: h.mode, refresh: h.refresh, at: h.at, modes, scale: h.scale, transform: h.transform.into() }, h.make.clone(), h.model.clone(), h.physical)
        });
        let off = self.output_management.off.iter().map(|o| {
            let s = &o.spec;
            let modes = modes_told(&s.modes, s.size, s.refresh);
            (Told { name: s.name.clone(), on: false, size: s.size, refresh: s.refresh, at: o.at, modes, scale: o.scale, transform: o.transform }, s.make.clone(), s.model.clone(), s.physical)
        });
        // A mirror (crate::mirror) is lit, where what it shows is.
        let mirrors = self.mirrors.all.iter().map(|m| {
            let s = &m.spec;
            let (at, scale) = self.heads.iter().find(|h| h.name == m.of).map_or(((0, 0), 1.0), |h| (h.at, h.scale));
            let transform = crate::heads::transform_of(self.config.config(), &s.name);
            (Told { name: s.name.clone(), on: true, size: s.size, refresh: s.refresh, at, modes: modes_told(&s.modes, s.size, s.refresh), scale, transform: transform.into() }, s.make.clone(), s.model.clone(), s.physical)
        });
        on.chain(mirrors).chain(off).collect()
    }

    /// A monitor switched off or on, as a client asks. Off, it is to the
    /// session as one unplugged (its rooms go to the first left, its CRTC
    /// is disabled), only told still, as off, until it is switched on,
    /// unplugged, or left the only one. Whether it now is as asked; the
    /// last one on stays on.
    fn switch_head(&mut self, name: &str, on: bool) -> bool {
        if on {
            let Some(i) = self.output_management.off.iter().position(|o| o.spec.name == name) else { return true };
            let off = self.output_management.off.remove(i);
            match &mut self.backend {
                crate::backend::Backend::Tty(t) => {
                    t.switch(name, true);
                    self.monitors_changed();
                }
                _ => {
                    self.add_head(off.spec.clone());
                    self.apply_mirrors();
                }
            }
            if !self.heads.iter().any(|h| h.name == name) && !self.is_mirror(name) {
                log::warn!("{name}: not switched on");
                if let crate::backend::Backend::Tty(t) = &mut self.backend {
                    t.switch(name, false);
                }
                self.output_management.off.push(off);
                return false;
            }
            log::info!("{name}: switched on");
            return true;
        }
        // A mirror goes dark; one that others show leaves them their own
        // picture first.
        if let Some(spec) = self.end_mirror(name) {
            let transform = crate::heads::transform_of(self.config.config(), name);
            self.output_management.off.push(Off { spec, at: (0, 0), scale: 1.0, transform: transform.into() });
            if let crate::backend::Backend::Tty(t) = &mut self.backend {
                t.switch(name, false);
                self.monitors_changed();
            }
            self.outputs_changed();
            log::info!("{name}: switched off");
            return true;
        }
        self.mirrors_lose(name);
        if self.heads.len() < 2 {
            return false;
        }
        let Some(h) = self.heads.iter().find(|h| h.name == name) else { return true };
        let spec = h.spec();
        // Known off before its head goes: told as off, never as gone.
        self.output_management.off.push(Off { spec, at: h.at, scale: h.scale, transform: h.transform.into() });
        match &mut self.backend {
            crate::backend::Backend::Tty(t) => {
                t.switch(name, false);
                self.monitors_changed();
            }
            _ => self.remove_head(name),
        }
        log::info!("{name}: switched off");
        true
    }

    /// Monitors switched off that are no longer so (unplugged, or lit
    /// because no other was left): not told as off any more.
    pub fn no_longer_off(&mut self, names: &[String]) {
        self.output_management.off.retain(|o| !names.contains(&o.spec.name));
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
                        if t.on != n.on {
                            head.enabled(i32::from(n.on));
                        }
                        // On again, a client knows nothing of how it stands.
                        let again = n.on && !t.on;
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
                        if n.on
                            && (again || (t.size, t.refresh) != (n.size, n.refresh) || t.modes != n.modes)
                            && let Some(current) = current_of(modes, n)
                        {
                            head.current_mode(current);
                        }
                        if again || t.at != n.at {
                            head.position(n.at.0, n.at.1);
                        }
                        if again || t.scale != n.scale {
                            head.scale(n.scale);
                        }
                        if again || t.transform != n.transform {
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
    head.enabled(i32::from(t.on));
    if t.on
        && let Some(current) = current_of(&modes, t)
    {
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
                // which may be any it has on a terminal, and for being on.
                // One switched on stands as its config says, whatever is
                // asked of it.
                let terminal = matches!(app.backend, crate::backend::Backend::Tty(_));
                let mut switches: Vec<(String, stroma_config::ModeAsked)> = Vec::new();
                let mut power: Vec<(String, bool)> = Vec::new();
                let off: Vec<String> = app.output_management.off.iter().map(|o| o.spec.name.clone()).collect();
                let fits = heads.len() == app.heads.len() + app.mirrors.all.len() + off.len()
                    && heads.iter().any(|a| a.lock().unwrap().enabled)
                    && heads.iter().all(|a| {
                        let a = a.lock().unwrap();
                        let is_off = off.contains(&a.name);
                        if is_off == a.enabled {
                            power.push((a.name.clone(), a.enabled));
                        }
                        if is_off || !a.enabled {
                            return is_off || app.is_mirror(&a.name) || app.heads.iter().any(|h| h.name == a.name);
                        }
                        // A mirror stays as it is: only its power is a client's.
                        if app.is_mirror(&a.name) {
                            return true;
                        }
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
                            mode
                                && a.position.is_none_or(|p| p == h.at)
                                && a.transform.is_none_or(|t| t == Transform::from(h.transform))
                                && a.scale.is_none_or(|s| (s - h.scale).abs() < 1e-6)
                        })
                    });
                if !fits {
                    log::info!("output configuration refused: Stroma changes a monitor's mode, and switches it off and on ({:?})", heads.iter().map(|a| a.lock().unwrap().clone()).collect::<Vec<_>>());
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
                drop(heads);
                // On first, so that one is always left on.
                power.sort_by_key(|(_, on)| !on);
                if applying && !power.iter().all(|(name, on)| app.switch_head(name, *on)) {
                    config.failed();
                    return;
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
