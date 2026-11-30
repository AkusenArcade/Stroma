//! `ext-background-effect`: a surface asks for what is under part of it to
//! be blurred. Stroma frosts it in the same frame, with the glass Bioma
//! asked for when Bioma is there. A surface that sends its content as a
//! list (`stroma-scene-v1`) brings its own glass shapes, rounded as drawn,
//! and its region is not used; the others' regions (popups, layer surfaces
//! drawing buffers) are. Windows wait for phase 5: their frame is opaque.
//!
//! A region comes as rectangles; Genoma approximates a rounded corner with
//! narrower strips. Touching rectangles are joined back into one rounded
//! rectangle each, its radius read from how far its first strip is set in.

use std::collections::HashMap;

use smithay::{
    reexports::{
        wayland_protocols::ext::background_effect::v1::server::{
            ext_background_effect_manager_v1::{self, Capability, ExtBackgroundEffectManagerV1},
            ext_background_effect_surface_v1::{self, ExtBackgroundEffectSurfaceV1},
        },
        wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, backend::ObjectId, protocol::wl_surface::WlSurface},
    },
    wayland::compositor::{RectangleKind, get_region_attributes},
};

use crate::App;

#[derive(Default)]
pub struct Effects {
    /// Surfaces with an effect object: whether a new region waits for the
    /// surface's commit, and what it is.
    pending: HashMap<ObjectId, Option<Vec<[i32; 4]>>>,
    /// The regions in force, as rounded rectangles (x, y, w, h, radius) from
    /// the surface's corner.
    pub shapes: HashMap<ObjectId, Vec<[f32; 5]>>,
    taken: std::collections::HashSet<ObjectId>,
}

impl Effects {
    pub fn new(dh: &DisplayHandle) -> Effects {
        dh.create_global::<App, ExtBackgroundEffectManagerV1, _>(1, ());
        Effects::default()
    }

    /// The surface committed: a region set since is in force now. True when
    /// it changed.
    pub fn commit(&mut self, surface: &WlSurface) -> bool {
        let Some(Some(rects)) = self.pending.get_mut(&surface.id()).map(Option::take) else { return false };
        let shapes = rounded(&rects);
        if shapes.is_empty() {
            self.shapes.remove(&surface.id());
        } else {
            self.shapes.insert(surface.id(), shapes);
        }
        true
    }

    fn forget(&mut self, surface: &ObjectId) {
        self.pending.remove(surface);
        self.shapes.remove(surface);
        self.taken.remove(surface);
    }
}

/// Touching rectangles joined into rounded rectangles.
pub fn rounded(rects: &[[i32; 4]]) -> Vec<[f32; 5]> {
    let n = rects.len();
    let mut group: Vec<usize> = (0..n).collect();
    fn root(g: &mut [usize], mut i: usize) -> usize {
        while g[i] != i {
            g[i] = g[g[i]];
            i = g[i];
        }
        i
    }
    let touch = |a: &[i32; 4], b: &[i32; 4]| a[0] <= b[0] + b[2] && b[0] <= a[0] + a[2] && a[1] <= b[1] + b[3] && b[1] <= a[1] + a[3];
    for i in 0..n {
        for j in i + 1..n {
            if touch(&rects[i], &rects[j]) {
                let (a, b) = (root(&mut group, i), root(&mut group, j));
                group[a] = b;
            }
        }
    }
    let mut out: HashMap<usize, ([i32; 4], Vec<[i32; 4]>)> = HashMap::new();
    for (i, r) in rects.iter().enumerate() {
        let g = root(&mut group, i);
        let e = out.entry(g).or_insert(([i32::MAX, i32::MAX, i32::MIN, i32::MIN], Vec::new()));
        e.0 = [e.0[0].min(r[0]), e.0[1].min(r[1]), e.0[2].max(r[0] + r[2]), e.0[3].max(r[1] + r[3])];
        e.1.push(*r);
    }
    let mut shapes: Vec<[f32; 5]> = out
        .into_values()
        .map(|(b, members)| {
            let (w, h) = (b[2] - b[0], b[3] - b[1]);
            // The topmost strip's inset from the left edge is the corner's.
            let inset = members.iter().filter(|r| r[1] == b[1]).map(|r| r[0] - b[0]).min().unwrap_or(0);
            let radius = (inset as f32).min(w.min(h) as f32 / 2.0).max(0.0);
            [b[0] as f32, b[1] as f32, w as f32, h as f32, radius]
        })
        .collect();
    shapes.sort_by(|a, b| a[1].total_cmp(&b[1]).then(a[0].total_cmp(&b[0])));
    shapes
}

impl GlobalDispatch<ExtBackgroundEffectManagerV1, ()> for App {
    fn bind(_: &mut App, _: &DisplayHandle, _: &Client, resource: New<ExtBackgroundEffectManagerV1>, _: &(), data: &mut DataInit<'_, App>) {
        let manager = data.init(resource, ());
        manager.capabilities(Capability::Blur);
    }
}

impl Dispatch<ExtBackgroundEffectManagerV1, ()> for App {
    fn request(
        app: &mut App,
        _: &Client,
        manager: &ExtBackgroundEffectManagerV1,
        request: ext_background_effect_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data: &mut DataInit<'_, App>,
    ) {
        if let ext_background_effect_manager_v1::Request::GetBackgroundEffect { id, surface } = request {
            if !app.effects.taken.insert(surface.id()) {
                manager.post_error(ext_background_effect_manager_v1::Error::BackgroundEffectExists, "the surface has a background effect already");
                return;
            }
            data.init(id, surface);
        }
    }
}

impl Dispatch<ExtBackgroundEffectSurfaceV1, WlSurface> for App {
    fn request(
        app: &mut App,
        _: &Client,
        effect: &ExtBackgroundEffectSurfaceV1,
        request: ext_background_effect_surface_v1::Request,
        surface: &WlSurface,
        _: &DisplayHandle,
        _: &mut DataInit<'_, App>,
    ) {
        match request {
            ext_background_effect_surface_v1::Request::SetBlurRegion { region } => {
                if !surface.is_alive() {
                    effect.post_error(ext_background_effect_surface_v1::Error::SurfaceDestroyed, "the surface is gone");
                    return;
                }
                let rects = region
                    .map(|r| {
                        get_region_attributes(&r)
                            .rects
                            .into_iter()
                            .filter(|(kind, _)| matches!(kind, RectangleKind::Add))
                            .map(|(_, r)| [r.loc.x, r.loc.y, r.size.w, r.size.h])
                            .collect()
                    })
                    .unwrap_or_default();
                app.effects.pending.insert(surface.id(), Some(rects));
            }
            ext_background_effect_surface_v1::Request::Destroy => {
                app.effects.forget(&surface.id());
                app.layers_dirty = true;
                app.backend.redraw();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::rounded;

    /// A rounded rectangle as Genoma sends it: strips set in at the corners.
    #[test]
    fn strips_join_back_into_a_rounded_rectangle() {
        let rects = [[18, 10, 164, 2], [14, 12, 172, 2], [12, 14, 176, 4], [10, 18, 180, 64], [12, 82, 176, 4], [14, 86, 172, 2], [18, 88, 164, 2]];
        assert_eq!(rounded(&rects), vec![[10.0, 10.0, 180.0, 80.0, 8.0]]);
    }

    #[test]
    fn apart_they_stay_apart() {
        let s = rounded(&[[0, 0, 10, 10], [50, 0, 10, 10]]);
        assert_eq!(s.len(), 2);
        assert_eq!(s[0][4], 0.0);
    }
}
