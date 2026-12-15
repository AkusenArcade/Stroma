//! Layer surfaces (bars, cells, wallpapers, launchers): placed by their
//! anchors and margins on the output, drawn under the windows (background,
//! bottom) or over them (top, overlay). A surface that sends its content as
//! a list (`stroma-scene-v1`) is drawn from it, its glass over what is under
//! it in this same frame; any other from its buffer.

use genoma_render::{DrawList, Group, Image, Rect};
use smithay::{
    desktop::layer_map_for_output,
    output::Output,
    reexports::wayland_server::{Resource, protocol::wl_surface::WlSurface},
    wayland::{
        compositor::{SurfaceAttributes, with_states},
        shell::wlr_layer::{KeyboardInteractivity, Layer},
    },
};

use crate::App;

/// Every layer surface placed again (the output changed size).
pub fn arrange(output: &Output) {
    layer_map_for_output(output).arrange();
}

pub fn surfaces(output: &Output) -> Vec<WlSurface> {
    layer_map_for_output(output).layers().map(|l| l.wl_surface().clone()).collect()
}

/// The layer surfaces on a monitor in these layers.
pub fn surfaces_in(output: &Output, layers: &[Layer]) -> Vec<WlSurface> {
    layer_map_for_output(output).layers().filter(|l| layers.contains(&l.layer())).map(|l| l.wl_surface().clone()).collect()
}

/// The layer surface at a point of the screen in these layers, the first
/// listed first, the topmost of a layer first: the surface, its corner on
/// the screen, and whether it takes the keyboard.
///
/// Found by Stroma itself, from the place the layer map gave the surface,
/// the size Stroma configured, and the input region its client set (none:
/// the whole surface). Smithay's `surface_under` and the layer map's sizes
/// read what only Smithay's own commit handler records, and that handler
/// takes the buffer Stroma imports itself: every layer surface measured
/// 0×0, none was ever found, so the pointer went through Bioma to what was
/// under it (Akusen's first try on a terminal, 2026-12-01). A layer
/// surface's subsurfaces are not looked into; Bioma's have none.
pub fn under(output: &Output, x: f64, y: f64, layers: &[Layer]) -> Option<(WlSurface, (f64, f64), bool)> {
    let map = layer_map_for_output(output);
    for kind in layers {
        for layer in map.layers_on(*kind).rev() {
            let Some(geo) = map.layer_geometry(layer) else { continue };
            // The size Stroma configured it at: the layer map's own is the
            // buffer's as Smithay's renderer state records it, 0×0 here.
            let size = layer.layer_surface().with_committed_state(|s| s.and_then(|s| s.size)).unwrap_or(geo.size);
            let local = (x - f64::from(geo.loc.x), y - f64::from(geo.loc.y));
            if local.0 < 0.0 || local.1 < 0.0 || local.0 >= f64::from(size.w) || local.1 >= f64::from(size.h) {
                continue;
            }
            let surface = layer.wl_surface();
            let takes = with_states(surface, |st| {
                st.cached_state
                    .get::<SurfaceAttributes>()
                    .current()
                    .input_region
                    .as_ref()
                    .is_none_or(|r| r.contains((local.0.floor() as i32, local.1.floor() as i32)))
            });
            if takes {
                return Some((surface.clone(), (f64::from(geo.loc.x), f64::from(geo.loc.y)), layer.can_receive_keyboard_focus()));
            }
        }
    }
    None
}

/// The layer surface over the windows that keeps the keyboard while it
/// says so (`exclusive`): the topmost, overlay before top. Under a
/// fullscreen window (`covered`) only the overlay counts: a top surface is
/// drawn under it, and one hidden there held every key while a game ran,
/// its cell closed by no press (Akusen, 2026-12-09). niri does the same.
pub fn keeping_keys(output: &Output, covered: bool) -> Option<WlSurface> {
    let map = layer_map_for_output(output);
    let kinds: &[Layer] = if covered { &[Layer::Overlay] } else { &[Layer::Overlay, Layer::Top] };
    kinds.iter().copied().find_map(|kind| {
        map.layers_on(kind).rev().find(|l| l.cached_state().keyboard_interactivity == KeyboardInteractivity::Exclusive).map(|l| l.wl_surface().clone())
    })
}

/// A shell's glass (`g.glass`) as the frost's blur and its image's filter,
/// its grain with it (against banding on an 8-bit screen, as niri's):
/// Stroma's own blur where it gives none.
fn glass_of(glass: [f32; 5]) -> (f32, [f32; 8]) {
    let [blur, saturation, contrast, brightness, grain] = glass;
    let sigma = if blur > 0.0 { blur } else { crate::app::GLASS };
    (sigma, [saturation, contrast, brightness, grain.max(0.0), 0.0, 0.0, 0.0, 0.0])
}

impl App {
    /// The glass the shell asked for, wherever it is drawn: from any
    /// surface's list that says one, else Stroma's own.
    pub fn shell_glass(&self) -> (f32, [f32; 8]) {
        self.scene_protocol.shown.values().map(|s| s.glass).find(|g| g[0] > 0.0).map_or((crate::app::GLASS, Image::NO_FILTER), glass_of)
    }

    /// Frost under a surface's blur region (`ext-background-effect`), its
    /// corner at `at`. True when any was laid: the caller splits the list
    /// before drawing the surface, so the frost reads what is under it.
    pub fn frost(&self, list: &mut DrawList, surface: &smithay::reexports::wayland_server::backend::ObjectId, at: (f32, f32), viewport: [f32; 2]) -> bool {
        let Some(shapes) = self.effects.shapes.get(surface) else { return false };
        if std::env::var_os("STROMA_NO_GLASS").is_some() {
            return false;
        }
        let (sigma, filter) = self.shell_glass();
        let base = (u64::from(surface.protocol_id()) << 16) | (1 << 62);
        for (n, b) in shapes.iter().enumerate() {
            crate::glass::backdrop(list, viewport, [b[0] + at.0, b[1] + at.1, b[2], b[3]], b[4], sigma, filter, base | n as u64);
        }
        true
    }
}

/// Frames a surface's list must stay the same before it is kept as a
/// picture: one that changes every frame is drawn straight.
const STILL: u32 = 2;

impl App {
    /// A layer surface drawing its own buffer committed.
    pub fn layer_committed(&mut self, root: &WlSurface) {
        let parts = self.surfaces.committed(&self.renderer, root, (0.0, 0.0));
        let shown = self.layer_parts.insert(root.id(), parts).is_some();
        self.layer_keys_committed(root);
        self.touch(root);
        self.work_area();
        // One already shown that takes input where the pointer stands is
        // told at once. A new one waits for the pointer to move, as before:
        // its client may not have its pointer yet, and an enter sent before
        // that is lost for good.
        if shown {
            self.repoint();
        }
        self.backend.redraw();
    }

    /// The keyboard moved when a layer surface changes what it asks for:
    /// `exclusive` takes it (over the windows), `on_demand` takes it when
    /// newly asked (Genoma asks when a field gets the keys, as a launcher
    /// opened from a key does), `none` gives it back. Only a change moves
    /// it, not every commit. Without this, a layer surface had the keys
    /// only when pressed: a launcher opened from the keyboard never got
    /// them (Akusen's sixth try on a terminal, 2026-12-01).
    fn layer_keys_committed(&mut self, root: &WlSurface) {
        let Some(head) = self.head_of_layer(root) else { return };
        let Some((wants, over)) = ({
            let map = layer_map_for_output(&self.heads[head].output);
            map.layer_for_surface(root, smithay::desktop::WindowSurfaceType::TOPLEVEL)
                .map(|l| (l.cached_state().keyboard_interactivity, matches!(l.layer(), Layer::Top | Layer::Overlay)))
        }) else {
            return;
        };
        if self.layer_wants.insert(root.id(), wants) == Some(wants) {
            return;
        }
        match wants {
            KeyboardInteractivity::OnDemand if over => self.layer_keys = Some(root.clone()),
            KeyboardInteractivity::None if self.layer_keys.as_ref() == Some(root) => self.layer_keys = None,
            _ => {}
        }
        self.focus_keyboard();
    }

    pub fn layer_gone(&mut self, surface: &WlSurface) {
        self.layer_wants.remove(&surface.id());
        if self.layer_keys.as_ref() == Some(surface) {
            self.layer_keys = None;
        }
        self.layer_parts.remove(&surface.id());
        self.effects.shapes.remove(&surface.id());
        self.scene_protocol.forget_surface(&surface.id());
        self.surfaces.forget_surface(&self.renderer, surface);
        self.layers_dirty = true;
        self.work_area();
        self.repoint();
        self.backend.redraw();
    }

    /// What bars and docks keep for themselves (their exclusive zones)
    /// taken out of where windows are laid out; the windows placed again
    /// when it changed.
    pub fn work_area(&mut self) {
        let mut changed = false;
        for h in &self.heads {
            let zone = layer_map_for_output(&h.output).non_exclusive_zone();
            let usable = stroma_space::Rect::new(zone.loc.x as f64, zone.loc.y as f64, zone.size.w as f64, zone.size.h as f64);
            if self.space.monitors().iter().find(|m| m.id == h.monitor).is_some_and(|m| m.usable != usable) {
                self.space.set_monitor_usable(h.monitor, usable);
                changed = true;
            }
        }
        if changed {
            self.arrange();
        }
    }

    /// A head's layer surfaces of these layers drawn onto `list` (the
    /// head's own coordinates), in order.
    pub fn draw_layers(&self, list: &mut DrawList, head: usize, which: &[Layer]) {
        self.draw_layers_faded(list, head, which, 1.0);
    }

    /// The same, faded to `alpha`: each surface drawn whole into a picture
    /// of its own and laid at that alpha, its glass with it, so what
    /// overlaps inside it does not show through itself. Not at all at 0.
    pub fn draw_layers_faded(&self, list: &mut DrawList, head: usize, which: &[Layer], alpha: f32) {
        if alpha <= 0.0 {
            return;
        }
        let h = &self.heads[head];
        let viewport = [h.size.0 as f32, h.size.1 as f32];
        let map = layer_map_for_output(&h.output);
        for kind in which {
            for layer in map.layers_on(*kind) {
                let Some(geo) = map.layer_geometry(layer) else { continue };
                let (gx, gy) = (geo.loc.x as f32, geo.loc.y as f32);
                let id = layer.wl_surface().id();
                // The glass goes on `list` itself, where it reads what is
                // under it; the surface on `part` when it fades.
                let frosts = list.images.len();
                let mut part = DrawList::default();
                let fading = alpha < 1.0;
                if let Some(shown) = self.scene_protocol.shown.get(&id) {
                    // STROMA_NO_GLASS: for measuring what the frost costs.
                    let blurs = if std::env::var_os("STROMA_NO_GLASS").is_some() { &[][..] } else { &shown.blurs[..] };
                    // The shell's glass: its blur (Stroma's own when it says
                    // none) and its tone, laid on the frost as the image's
                    // filter. Its grain waits for Genoma's blur to have one.
                    let (sigma, filter) = glass_of(shown.glass);
                    for (n, b) in blurs.iter().enumerate() {
                        let name = (u64::from(id.protocol_id()) << 16) | n as u64;
                        crate::glass::backdrop(list, viewport, [b[0] + gx, b[1] + gy, b[2], b[3]], b[4], sigma, filter, name);
                    }
                    list.split();
                    let out = if fading { &mut part } else { &mut *list };
                    // `shifted` takes away: the list's corner goes to the surface's.
                    let mut own = shown.list.clone().shifted(-gx, -gy);
                    let bounds = [gx.max(0.0), gy.max(0.0), (gx + geo.size.w as f32).min(viewport[0]), (gy + geo.size.h as f32).min(viewport[1])];
                    if shown.still >= STILL && bounds[2] > bounds[0] && bounds[3] > bounds[1] {
                        // Still: drawn once into a picture of its own and shown as
                        // that, so a change under its glass redraws one image,
                        // not every item of the surface. Its groups stay at the
                        // top, where the renderer draws groups.
                        let key = {
                            use std::hash::{Hash, Hasher};
                            let mut h = std::collections::hash_map::DefaultHasher::new();
                            ("stroma still surface", shown.fingerprint, bounds.map(f32::to_bits)).hash(&mut h);
                            h.finish() | (1 << 63)
                        };
                        out.groups.append(&mut own.groups);
                        out.groups.push(Group { key, list: own, bounds, sigma: 0.0, passes: Vec::new(), live: false });
                        out.push_image(picture(key, bounds, 1.0));
                    } else {
                        out.append(own);
                    }
                } else if let Some(parts) = self.layer_parts.get(&id) {
                    if self.frost(list, &id, (gx, gy), viewport) {
                        list.split();
                    }
                    let out = if fading { &mut part } else { &mut *list };
                    for p in parts {
                        crate::popups::push_part(out, p, (gx, gy));
                    }
                }
                let out = if fading { &mut part } else { &mut *list };
                self.draw_popups(out, layer.wl_surface(), (gx as f64, gy as f64), head);
                if fading {
                    for frost in &mut list.images[frosts..] {
                        frost.alpha *= alpha;
                    }
                    faded(list, part, alpha, [0.0, 0.0, viewport[0], viewport[1]]);
                }
            }
        }
    }
}

/// A picture of a group's, laid where the group was drawn.
fn picture(key: u64, bounds: [f32; 4], alpha: f32) -> Image {
    Image {
        key,
        pixels: Default::default(),
        width: (bounds[2] - bounds[0]) as u32,
        height: (bounds[3] - bounds[1]) as u32,
        origin: [bounds[0], bounds[1]],
        size: [bounds[2] - bounds[0], bounds[3] - bounds[1]],
        uv: [0.0, 0.0, 1.0, 1.0],
        radius: 0.0,
        alpha,
        clip: Rect::NO_CLIP,
        fade: [0.0; 4],
        transform: Rect::IDENTITY,
        filter: Image::NO_FILTER,
        mask: None,
        blend: 0,
    }
}

/// `part` drawn into a picture over `bounds` and laid on `list` at `alpha`;
/// named by what it draws, so one at rest is drawn once.
pub fn faded(list: &mut DrawList, mut part: DrawList, alpha: f32, bounds: [f32; 4]) {
    if part.is_empty() || bounds[2] <= bounds[0] || bounds[3] <= bounds[1] {
        return;
    }
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        ("stroma faded", part.fingerprint(), bounds.map(f32::to_bits)).hash(&mut h);
        h.finish() | (1 << 63)
    };
    // Its own groups are drawn before it, which shows them.
    list.groups.append(&mut part.groups);
    list.groups.push(Group { key, list: part, bounds, sigma: 0.0, passes: Vec::new(), live: false });
    list.split();
    list.push_image(picture(key, bounds, alpha));
}

#[cfg(test)]
mod glass_tests {
    /// The shell's grain reaches the frost's filter, where Genoma lays it
    /// (`Image::filter`'s fourth); none asked, none laid.
    #[test]
    fn the_shells_grain_is_laid_on_the_frost() {
        assert_eq!(super::glass_of([12.0, 1.4, 1.0, 1.0, 0.02]), (12.0, [1.4, 1.0, 1.0, 0.02, 0.0, 0.0, 0.0, 0.0]));
        assert_eq!(super::glass_of([0.0, 1.0, 1.0, 1.0, 0.0]).1[3], 0.0);
    }
}
