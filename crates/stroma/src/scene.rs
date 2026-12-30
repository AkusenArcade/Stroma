//! `stroma-scene-v1` (protocol/stroma-scene-v1.xml, docs/scene-protocol.md):
//! a surface's content arriving as a Genoma draw list, drawn by Stroma in
//! its own frame instead of the surface's buffer.

use std::{collections::HashMap, os::unix::fs::FileExt};

use genoma_render::{
    DrawList, Fonts,
    wire::{Decoder, Kind, Resource},
};
use smithay::reexports::wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource as _,
    backend::{ClientId, ObjectId},
    protocol::wl_surface::WlSurface,
};

use crate::App;

#[allow(non_upper_case_globals, non_camel_case_types, unused_imports, missing_docs, clippy::all)]
pub mod protocol {
    use smithay::reexports::wayland_server;
    use smithay::reexports::wayland_server::protocol::*;
    pub mod __interfaces {
        use smithay::reexports::wayland_server::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("../../protocol/stroma-scene-v1.xml");
    }
    use self::__interfaces::*;
    wayland_scanner::generate_server_code!("../../protocol/stroma-scene-v1.xml");
}

use protocol::{stroma_scene_manager_v1::StromaSceneManagerV1, stroma_scene_v1::StromaSceneV1};

/// A surface's list, as its last commit made it.
pub struct Shown {
    pub list: DrawList,
    /// What the list draws, as one number: the same is the same picture.
    pub fingerprint: u64,
    /// Frames drawn since it last changed: one that stays still is kept as
    /// a picture of its own instead of being drawn item by item.
    pub still: u32,
    /// Glass shapes, logical units from the surface's corner: x, y, w, h,
    /// radius.
    pub blurs: Vec<[f32; 5]>,
    /// The glass the shell asks for (`g.glass`): blur (logical, 0 for
    /// Stroma's own), saturation, contrast, brightness, grain.
    pub glass: [f32; 5],
}

pub struct SceneState {
    fonts: Fonts,
    /// Resources are a client's: one decoder each.
    decoders: HashMap<ClientId, Decoder>,
    /// Sent, waiting for the surface's commit, with the scale its list is
    /// at.
    pending: HashMap<ObjectId, (Vec<u8>, f64)>,
    pub shown: HashMap<ObjectId, Shown>,
}

impl SceneState {
    pub fn new(display: &DisplayHandle, fonts: Fonts) -> SceneState {
        display.create_global::<App, StromaSceneManagerV1, _>(6, ());
        SceneState { fonts, decoders: HashMap::new(), pending: HashMap::new(), shown: HashMap::new() }
    }

    /// A surface committed: its pending list, if any, is what it shows now.
    /// True when something changed.
    pub fn commit(&mut self, client: Option<ClientId>, surface: &WlSurface) -> bool {
        let Some((bytes, scale)) = self.pending.remove(&surface.id()) else { return false };
        let Some(client) = client else { return false };
        // The first list may come before any resource: one of shapes and
        // texts alone needs none.
        let decoder = self.decoders.entry(client).or_insert_with(|| Decoder::new(self.fonts.clone()));
        match parse(decoder, &bytes, scale) {
            Ok(shown) => {
                self.shown.insert(surface.id(), shown);
                true
            }
            Err(e) => {
                log::error!("scene: a list refused: {e}");
                false
            }
        }
    }

    pub fn forget_surface(&mut self, surface: &ObjectId) {
        self.pending.remove(surface);
        self.shown.remove(surface);
    }

    /// A client gone, and its resources with it: a shell started again is
    /// another client, and sends its own.
    pub fn forget_client(&mut self, client: &ClientId) {
        self.decoders.remove(client);
    }

    pub fn clients(&self) -> usize {
        self.decoders.len()
    }
}

/// A list sent at `scale` physical pixels a unit, taken in logical units
/// as everything else a frame is composed of: grown to the head's pixels
/// with the rest (`App::composed`).
fn parse(decoder: &mut Decoder, b: &[u8], scale: f64) -> Result<Shown, String> {
    let n = u32::from_le_bytes(b.get(0..4).ok_or("empty")?.try_into().expect("four bytes")) as usize;
    let list_at = 4 + n.checked_mul(20).ok_or("too many shapes")?;
    let shapes = b.get(4..list_at).ok_or("shapes cut short")?;
    let f = |i: usize| f32::from_le_bytes(shapes[i..i + 4].try_into().expect("four bytes"));
    let blurs = (0..n).map(|i| [0, 1, 2, 3, 4].map(|k| f(i * 20 + k * 4))).collect();
    let g = b.get(list_at..list_at + 20).ok_or("the glass cut short")?;
    let glass = [0, 1, 2, 3, 4].map(|k| f32::from_le_bytes(g[k * 4..k * 4 + 4].try_into().expect("four bytes")));
    let mut list = decoder.decode(&b[list_at + 20..])?;
    if scale.is_finite() && scale > 0.0 && (scale - 1.0).abs() > 1e-6 {
        list = list.scaled((1.0 / scale) as f32);
    }
    Ok(Shown { fingerprint: list.fingerprint(), list, blurs, glass, still: 0 })
}

/// A sealed memfd's bytes, read from its start whatever its offset.
fn read(fd: std::os::fd::OwnedFd, size: u32) -> Result<Vec<u8>, String> {
    // A list is tens of kilobytes; a wallpaper's pixels some tens of MB.
    if size > 256 << 20 {
        return Err(format!("{size} bytes is too many"));
    }
    let file = std::fs::File::from(fd);
    let mut buf = vec![0u8; size as usize];
    file.read_exact_at(&mut buf, 0).map_err(|e| e.to_string())?;
    Ok(buf)
}

impl GlobalDispatch<StromaSceneManagerV1, ()> for App {
    /// Any client draws its own surfaces by lists; only the shell's say
    /// what is the whole desktop's (the timing, the windows' look, the
    /// glass's tint, the softening, the tissues' look): a program's would
    /// restyle every window (true: the shell's).
    fn bind(app: &mut App, dh: &DisplayHandle, client: &Client, resource: New<StromaSceneManagerV1>, _: &(), data: &mut DataInit<'_, App>) {
        let free = matches!(app.backend, crate::backend::Backend::Headless(_));
        let named = &app.config.config().permissions.shell;
        let shell = free || client.get_credentials(dh).is_ok_and(|c| crate::permissions::under_shell(c.pid, named));
        data.init(resource, shell);
    }
}

impl Dispatch<StromaSceneManagerV1, bool> for App {
    fn request(
        app: &mut App,
        client: &Client,
        _: &StromaSceneManagerV1,
        request: protocol::stroma_scene_manager_v1::Request,
        shell: &bool,
        _: &DisplayHandle,
        data: &mut DataInit<'_, App>,
    ) {
        use protocol::stroma_scene_manager_v1::Request;
        let desktop = matches!(
            request,
            Request::Timing { .. } | Request::WindowLook { .. } | Request::GlassTint { .. } | Request::Soften { .. } | Request::TissueLook { .. }
        );
        if desktop && !*shell {
            log::debug!("scene: the desktop's look asked by a program that is not the shell: refused");
            return;
        }
        let scene = &mut app.scene_protocol;
        match request {
            Request::GetScene { id, surface } => {
                data.init(id, surface);
            }
            Request::Resource { kind, key_hi, key_lo, fd, size } => {
                let key = (u64::from(key_hi) << 32) | u64::from(key_lo);
                let Some(kind) = Kind::from_u8(kind as u8) else {
                    log::error!("scene: no resource kind {kind}");
                    return;
                };
                let decoder = scene.decoders.entry(client.id()).or_insert_with(|| Decoder::new(scene.fonts.clone()));
                match read(fd, size).and_then(|bytes| decoder.take(Resource { kind, key, bytes })) {
                    Ok(()) => {}
                    Err(e) => log::error!("scene: resource {key:#x}: {e}"),
                }
            }
            Request::Forget { kind, key_hi, key_lo } => {
                if let (Some(kind), Some(d)) = (Kind::from_u8(kind as u8), scene.decoders.get_mut(&client.id())) {
                    d.forget(kind, (u64::from(key_hi) << 32) | u64::from(key_lo));
                }
            }
            Request::Timing { name, duration, x1, y1, x2, y2, stiffness, damping, mass } => {
                app.motion.told(&name, duration, [x1, y1, x2, y2], [stiffness, damping, mass]);
            }
            Request::WindowLook { ring_from, ring_to, ring, ring_width, ring_angle, radius } => {
                use crate::app::{Look, srgb};
                app.window_look(Look {
                    ring_from: srgb(ring_from),
                    ring_to: srgb(ring_to),
                    ring: srgb(ring),
                    ring_width: ring_width.max(0.0) as f32,
                    ring_angle: ring_angle as f32,
                    radius: radius.max(0.0) as f32,
                    tint: app.look.tint,
                });
            }
            Request::GlassTint { colour } => app.glass_tint(crate::app::srgb(colour)),
            Request::Soften { output, blur } => app.soften_told(output, blur),
            Request::TissueLook { opacity, padding } => app.tissue_look(opacity, padding),
            Request::Destroy => {}
        }
    }
}

impl Dispatch<StromaSceneV1, WlSurface> for App {
    fn request(
        app: &mut App,
        _: &Client,
        _: &StromaSceneV1,
        request: protocol::stroma_scene_v1::Request,
        surface: &WlSurface,
        _: &DisplayHandle,
        _: &mut DataInit<'_, App>,
    ) {
        use protocol::stroma_scene_v1::Request;
        match request {
            Request::SetList { fd, size, scale } => match read(fd, size) {
                Ok(b) => {
                    app.scene_protocol.pending.insert(surface.id(), (b, scale));
                }
                Err(e) => log::error!("scene: a list unread: {e}"),
            },
            Request::Destroy => app.scene_protocol.forget_surface(&surface.id()),
        }
    }

    fn destroyed(app: &mut App, _: ClientId, _: &StromaSceneV1, surface: &WlSurface) {
        app.scene_protocol.forget_surface(&surface.id());
        app.backend.redraw();
    }
}
