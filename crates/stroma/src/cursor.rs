//! The pointer, drawn by Stroma: a shape by name from the XCursor theme
//! (what cursor-shape clients and Stroma itself ask for), or the client's
//! own cursor surface with its hotspot, or nothing when the client hides
//! it. Drawn last, over everything, the lock screen included. Nested, the
//! window around hides its own cursor so only this one shows.
//!
//! An animated cursor (a wait cursor) shows its first frame: an animation
//! with no live value behind it is decoration, and Stroma has none.

use std::{collections::HashMap, sync::Arc};

use genoma_render::{DrawList, Image, Rect};
use smithay::{
    input::pointer::{CursorIcon, CursorImageStatus, CursorImageSurfaceData},
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    wayland::compositor::with_states,
};

use crate::{App, surfaces::Part};

/// A shape of the theme, ready to draw.
#[derive(Clone)]
struct Shape {
    key: u64,
    /// Premultiplied RGBA, as Genoma draws pictures.
    pixels: Arc<Vec<u8>>,
    /// The picture's own size, and the size it is drawn at.
    texture: (u32, u32),
    drawn: (f32, f32),
    hot: (f32, f32),
}

pub struct Cursor {
    pub status: CursorImageStatus,
    theme: xcursor::CursorTheme,
    theme_name: String,
    size: u32,
    /// By name and the scale it is drawn at (its bits).
    shapes: HashMap<(&'static str, u64), Option<Shape>>,
    /// What a client's cursor surface shows.
    pub parts: Vec<Part>,
    /// Over a client whose pointer was let go (Mod+Escape): Stroma's own
    /// arrow shown, not the client's (a game hides it).
    pub own: bool,
    /// A shape of Stroma's own over everything a client asks: a window's
    /// edge, to resize it (crate::resize).
    pub forced: Option<CursorIcon>,
    /// A client's cursor read back for casts' metadata, by the pictures
    /// it was read from.
    meta: Option<(Vec<u64>, CursorPicture)>,
}

/// The pointer's picture as a cast's metadata: its size, its hotspot,
/// straight RGBA.
pub type CursorPicture = ((u32, u32), (i32, i32), Arc<Vec<u8>>);

impl Cursor {
    /// What the pointer looks like now: the client's wish, or Stroma's
    /// arrow over a client let go.
    pub fn shown(&self) -> CursorImageStatus {
        if let Some(icon) = self.forced {
            CursorImageStatus::Named(icon)
        } else if self.own {
            CursorImageStatus::default_named()
        } else {
            self.status.clone()
        }
    }

    /// The theme's name and its size in logical units.
    pub fn theme(&self) -> (&str, u32) {
        (&self.theme_name, self.size)
    }

    pub fn new(config: &stroma_config::Cursor) -> Cursor {
        let theme_name = if config.theme.is_empty() { std::env::var("XCURSOR_THEME").unwrap_or_else(|_| "default".into()) } else { config.theme.clone() };
        let size = if config.size > 0 { config.size } else { std::env::var("XCURSOR_SIZE").ok().and_then(|s| s.parse().ok()).unwrap_or(24) };
        Cursor { status: CursorImageStatus::default_named(), theme: xcursor::CursorTheme::load(&theme_name), theme_name, size, shapes: HashMap::new(), parts: Vec::new(), own: false, forced: None, meta: None }
    }

    /// The theme or size changed in the config: shapes read again.
    pub fn configure(&mut self, config: &stroma_config::Cursor) {
        let fresh = Cursor::new(config);
        if (fresh.theme_name.as_str(), fresh.size) != (self.theme_name.as_str(), self.size) {
            log::info!("cursor: {} at {}", fresh.theme_name, fresh.size);
            self.theme = fresh.theme;
            self.theme_name = fresh.theme_name;
            self.size = fresh.size;
            self.shapes.clear();
        }
    }

    /// A shape for a head at `scale`: its picture from the theme's size
    /// nearest the pixels it covers there, drawn at the size asked in
    /// logical units, so grown with the frame it is sampled 1:1.
    fn shape(&mut self, icon: CursorIcon, scale: f64) -> Option<Shape> {
        let name = icon.name();
        if let Some(s) = self.shapes.get(&(name, scale.to_bits())) {
            return s.clone();
        }
        let names: Vec<&str> = std::iter::once(name).chain(icon.alt_names().iter().copied()).chain(["default", "left_ptr"]).collect();
        let from = |theme: &xcursor::CursorTheme, theme_name: &str| names.iter().find_map(|n| self.load(theme, theme_name, n, scale));
        // A theme that is not there, or is broken, must not leave the
        // desktop without a pointer: the login screen had none when its
        // copy of the theme was missing (2026-12-16).
        let shape = from(&self.theme, &self.theme_name).or_else(|| {
            let other = FALLBACKS
                .into_iter()
                .filter(|t| *t != self.theme_name)
                .find_map(|t| Some((t, from(&xcursor::CursorTheme::load(t), t)?)));
            log::warn!("cursor: no {name} in {}, {} instead", self.theme_name, other.as_ref().map_or("Stroma's own arrow", |(t, _)| t));
            other.map(|(_, s)| s).or_else(|| self.own_arrow(scale))
        });
        self.shapes.insert((name, scale.to_bits()), shape.clone());
        shape
    }

    /// The shapes made for a zoom let go, once it is out.
    pub(crate) fn let_go_grown(&mut self, scales: &[f64]) {
        self.shapes.retain(|(_, s), _| scales.iter().any(|k| k.to_bits() == *s));
    }

    fn load(&self, theme: &xcursor::CursorTheme, theme_name: &str, name: &str, scale: f64) -> Option<Shape> {
        let path = theme.load_icon(name)?;
        let images = xcursor::parser::parse_xcursor(&std::fs::read(&path).ok()?)?;
        // The nominal size nearest the pixels wanted, its first frame.
        let wanted = (f64::from(self.size) * scale).round() as i64;
        let best = images.iter().min_by_key(|i| (i.size as i64 - wanted).abs())?.size;
        let img = images.iter().find(|i| i.size == best)?;
        // None of that size: drawn for it, when the theme has the drawing.
        if i64::from(best) != wanted
            && let Some(s) = self.drawn(&path, theme_name, name, scale)
        {
            return Some(s);
        }
        log::info!("cursor: {name} from its {best} px picture, for {wanted} px");
        // XCursor's pixels come premultiplied, and in the file's order:
        // ARGB words, little-endian, so B, G, R, A bytes (the crate's
        // `pixels_rgba` is that order, whatever its name). Read as they
        // came, red and blue swapped, a grey theme looked right and Bioma's
        // coloured one did not (2026-12-07). Genoma's pictures are
        // premultiplied too: made straight here, as they were, the edges
        // lost their antialiasing (2026-12-11).
        let mut pixels = img.pixels_rgba.clone();
        for p in pixels.chunks_exact_mut(4) {
            p.swap(0, 2);
        }
        // Drawn at the size asked, whatever size the theme had nearest.
        let scale = self.size as f32 / img.size.max(1) as f32;
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            ("stroma cursor", theme_name, name, img.size).hash(&mut h);
            h.finish() | (1 << 62)
        };
        Some(Shape {
            key,
            pixels: Arc::new(pixels),
            texture: (img.width, img.height),
            drawn: ((img.width as f32 * scale).round(), (img.height as f32 * scale).round()),
            hot: (img.xhot as f32 * scale, img.yhot as f32 * scale),
        })
    }

    /// A shape drawn from the theme's own drawing of it, at the pixels it
    /// covers: what a theme made for KWin carries beside `cursors`
    /// (`cursors_scalable/<name>`: SVGs, and a metadata.json of each one's
    /// hotspot and the nominal size they are told in). None when it has
    /// none.
    fn drawn(&self, path: &std::path::Path, theme_name: &str, name: &str, scale: f64) -> Option<Shape> {
        use genoma_scene::resvg::{self, tiny_skia, usvg};
        let dir = path.parent()?.parent()?.join("cursors_scalable").join(path.file_name()?);
        let told: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("metadata.json")).ok()?).ok()?;
        // Its first frame.
        let frame = told.get(0)?;
        let number = |key: &str| frame.get(key).and_then(serde_json::Value::as_f64);
        let nominal = number("nominal_size").filter(|n| *n > 0.0)?;
        // A file beside it, and nothing else.
        let file = std::path::Path::new(frame.get("filename")?.as_str()?).file_name()?;
        let tree = usvg::Tree::from_data(&std::fs::read(dir.join(file)).ok()?, &usvg::Options::default())
            .map_err(|e| log::warn!("cursor: {name}'s drawing: {e}"))
            .ok()?;
        let grow = f64::from(self.size) / nominal;
        let size = (f64::from(tree.size().width()) * grow, f64::from(tree.size().height()) * grow);
        let (w, h) = ((size.0 * scale).ceil() as u32, (size.1 * scale).ceil() as u32);
        if w == 0 || h == 0 || w.max(h) > GREATEST {
            return None;
        }
        let mut map = tiny_skia::Pixmap::new(w, h)?;
        let k = (grow * scale) as f32;
        resvg::render(&tree, tiny_skia::Transform::from_scale(k, k), &mut map.as_mut());
        log::info!("cursor: {name} drawn at {w}x{h}");
        let key = {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            ("stroma cursor, drawn", theme_name, name, w, h).hash(&mut hasher);
            hasher.finish() | (1 << 62)
        };
        let hot = |key: &str| (number(key).unwrap_or(0.0) * grow) as f32;
        Some(Shape {
            key,
            pixels: Arc::new(map.take()),
            texture: (w, h),
            drawn: ((f64::from(w) / scale) as f32, (f64::from(h) / scale) as f32),
            hot: (hot("hotspot_x"), hot("hotspot_y")),
        })
    }

    /// Stroma's own arrow, for every shape, where no theme has any: in the
    /// binary, so it is always there.
    fn own_arrow(&self, scale: f64) -> Option<Shape> {
        use genoma_scene::resvg::{self, tiny_skia, usvg};
        let tree = usvg::Tree::from_data(OWN_ARROW.as_bytes(), &usvg::Options::default())
            .map_err(|e| log::error!("cursor: Stroma's own arrow: {e}"))
            .ok()?;
        // Drawn in a square of 24, the nominal size, its tip at 4, 3.
        let size = self.size.max(1) as f32;
        let side = ((f64::from(size) * scale).ceil() as u32).clamp(1, GREATEST);
        let mut map = tiny_skia::Pixmap::new(side, side)?;
        let k = side as f32 / 24.0;
        resvg::render(&tree, tiny_skia::Transform::from_scale(k, k), &mut map.as_mut());
        let key = {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            ("stroma cursor, own arrow", side).hash(&mut hasher);
            hasher.finish() | (1 << 62)
        };
        Some(Shape { key, pixels: Arc::new(map.take()), texture: (side, side), drawn: (size, size), hot: (4.0 * size / 24.0, 3.0 * size / 24.0) })
    }

    /// The pointer's pictures, in logical units around the point it points
    /// at, made for a head at `scale` whose frame they are drawn over
    /// `times` larger.
    fn pictures(&mut self, scale: f64, times: f64) -> Vec<Image> {
        match self.shown() {
            CursorImageStatus::Hidden => Vec::new(),
            CursorImageStatus::Named(icon) => {
                // By half doublings: a zoom on its way draws a few, not one
                // a frame.
                let times = if times > 1.0 { 2f64.powf((times.log2() * 2.0 - 1e-6).ceil() / 2.0) } else { 1.0 };
                let Some(s) = self.shape(icon, scale * times) else { return Vec::new() };
                vec![Image {
                    key: s.key,
                    pixels: s.pixels.clone(),
                    width: s.texture.0.max(1),
                    height: s.texture.1.max(1),
                    origin: [-s.hot.0, -s.hot.1],
                    size: [s.drawn.0, s.drawn.1],
                    uv: [0.0, 0.0, 1.0, 1.0],
                    radius: 0.0,
                    alpha: 1.0,
                    clip: Rect::NO_CLIP,
                    fade: [0.0; 4],
                    transform: Rect::IDENTITY,
                    filter: Image::NO_FILTER,
                    mask: None,
                    blend: 0,
                }]
            }
            CursorImageStatus::Surface(surface) => {
                let hot = with_states(&surface, |st| st.data_map.get::<CursorImageSurfaceData>().map(|d| d.lock().unwrap().hotspot)).unwrap_or_default();
                let mut list = DrawList::default();
                for p in &self.parts {
                    crate::popups::push_part(&mut list, p, (-hot.x as f32, -hot.y as f32));
                }
                list.images
            }
        }
    }
}

/// The themes asked after the configured one: the system's, and the one most
/// systems have.
const FALLBACKS: [&str; 2] = ["default", "Adwaita"];

/// Dark with a light edge, to be seen over anything.
const OWN_ARROW: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path d="M4 3 L4 18.5 L8 14.8 L10.6 20.8 L13.4 19.6 L10.8 13.7 L16.2 13.5 Z" fill="#1c1c1e" stroke="#ffffff" stroke-width="1.5" stroke-linejoin="round"/></svg>"##;

/// As large as a pointer is drawn, pixels a side.
const GREATEST: u32 = 2048;

/// Premultiplied RGBA as straight RGBA.
fn straight(pixels: &[u8]) -> Vec<u8> {
    let mut out = pixels.to_vec();
    for p in out.chunks_exact_mut(4) {
        let a = u32::from(p[3]);
        if a > 0 && a < 255 {
            for c in &mut p[..3] {
                *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    out
}

/// The pointer as a monitor's cursor plane shows it: premultiplied ARGB
/// (B, G, R, A bytes), at the size it is drawn, its hotspot in it.
pub struct Plane {
    pub key: u64,
    pub size: (u32, u32),
    pub hot: (i32, i32),
    pub bgra: Vec<u8>,
}

/// What the cursor planes are to show.
pub enum OnPlane {
    Hidden,
    Shape(Plane),
    /// A client's own cursor surface: drawn with the frame instead.
    Drawn,
}

impl Cursor {
    /// The pointer for a cursor plane on a head at `scale`: a theme's
    /// shape at the pixels it covers there (nearest pixel).
    pub fn on_plane(&mut self, scale: f64) -> OnPlane {
        match self.shown() {
            CursorImageStatus::Hidden => OnPlane::Hidden,
            CursorImageStatus::Surface(_) => OnPlane::Drawn,
            CursorImageStatus::Named(icon) => {
                let Some(s) = self.shape(icon, scale) else { return OnPlane::Hidden };
                let k = scale as f32;
                let (w, h) = (((s.drawn.0 * k).round() as u32).max(1), ((s.drawn.1 * k).round() as u32).max(1));
                let (tw, th) = (s.texture.0.max(1), s.texture.1.max(1));
                let mut bgra = vec![0u8; (w * h * 4) as usize];
                for y in 0..h {
                    for x in 0..w {
                        let (sx, sy) = ((x * tw / w).min(tw - 1), (y * th / h).min(th - 1));
                        let i = ((sy * tw + sx) * 4) as usize;
                        let Some(p) = s.pixels.get(i..i + 4) else { continue };
                        let o = ((y * w + x) * 4) as usize;
                        bgra[o..o + 4].copy_from_slice(&[p[2], p[1], p[0], p[3]]);
                    }
                }
                OnPlane::Shape(Plane { key: s.key, size: (w, h), hot: ((s.hot.0 * k).round() as i32, (s.hot.1 * k).round() as i32), bgra })
            }
        }
    }
}

impl App {
    /// The pointer on the monitors' cursor planes, where the backend has
    /// them: each head's shows it where the pointer is on it, the others
    /// hide theirs. True when the planes show it (the frame then leaves it
    /// out, and a pointer's motion needs no frame).
    pub fn place_cursor(&mut self) -> bool {
        if !self.backend.has_cursor_planes() {
            // None (any more): the frames draw it again.
            if std::mem::take(&mut self.cursor_on_planes) {
                self.layers_dirty = true;
                self.backend.redraw();
            }
            return false;
        }
        let head = self.pointer_head();
        // On a panel standing turned, drawn with the frame: the plane's
        // picture and place would have to be turned too. On one zoomed too:
        // it grows with what it points at, past what a plane may be; and
        // while it is grown to be found (crate::found), or lit (crate::halo:
        // the two move as one), or its colours are filtered with the frame's.
        let h = &self.heads[head];
        // So is one smaller than its panel, for a stream.
        let plain = h.transform == smithay::utils::Transform::Normal && h.matched.is_none() && !h.zoom.is_on() && !self.found.is_on() && !self.halo.is_on() && self.config.config().accessibility.colour_filter == stroma_config::ColourFilter::None;
        let shape = if plain { self.cursor.on_plane(self.heads[head].scale) } else { OnPlane::Drawn };
        let names: Vec<(String, (i32, i32))> = self
            .heads
            .iter()
            .enumerate()
            .map(|(i, h)| {
                // On the plane, in the screen's pixels.
                let (x, y) = h.local(self.pointer.0, self.pointer.1);
                let (x, y) = (x * h.scale, y * h.scale);
                (if i == head { h.name.clone() } else { String::new() }, (x.floor() as i32, y.floor() as i32))
            })
            .collect();
        let all: Vec<String> = self.heads.iter().map(|h| h.name.clone()).collect();
        let crate::backend::Backend::Tty(t) = &mut self.backend else { return false };
        let shown = match &shape {
            OnPlane::Drawn => false,
            OnPlane::Hidden => true,
            OnPlane::Shape(p) => {
                let at = names[head].1;
                t.show_cursor(&all[head], p, (at.0 - p.hot.0, at.1 - p.hot.1))
            }
        };
        for (i, name) in all.iter().enumerate() {
            if i != head || !shown || matches!(shape, OnPlane::Hidden) {
                t.hide_cursor(name);
            }
        }
        let was = self.cursor_on_planes;
        self.cursor_on_planes = shown;
        // From planes to drawn or back: the frames show it, or stop to.
        if was != shown {
            self.layers_dirty = true;
            self.backend.redraw();
        }
        shown
    }

    /// The pointer its own size again: the shapes drawn grown let go, and
    /// it back on its plane.
    pub(crate) fn cursor_small(&mut self) {
        if !self.heads.iter().any(|h| h.zoom.is_on()) && !self.found.is_on() {
            let scales: Vec<f64> = self.heads.iter().map(|h| h.scale).collect();
            self.cursor.let_go_grown(&scales);
        }
        self.place_cursor();
    }

    /// The pointer drawn at its place on a head, over everything: on each
    /// head, so one crossing an edge shows on both sides of it.
    pub fn draw_cursor(&mut self, list: &mut DrawList, head: usize) {
        let (x, y) = self.pointer_position();
        let (x, y) = self.heads[head].local(x, y);
        let named = matches!(self.cursor.shown(), CursorImageStatus::Named(_));
        let times = self.found.times();
        let pictures = self.cursor.pictures(self.heads[head].scale, times);
        let times = times as f32;
        if !pictures.is_empty() {
            list.split();
        }
        for mut p in pictures {
            p.origin = [x as f32 + p.origin[0] * times, y as f32 + p.origin[1] * times];
            p.size = p.size.map(|v| v * times);
            if named && times == 1.0 {
                p.origin = p.origin.map(f32::round);
            }
            list.push_image(p);
        }
    }

    /// The pointer over a zoomed head (`part` of it shown), in its pixels:
    /// grown with what it points at, but made at the size it is seen, not
    /// its picture's pixels grown.
    pub(crate) fn cursor_above(&mut self, head: usize, part: [f32; 4]) -> Vec<Image> {
        let (x, y) = self.pointer_position();
        let h = &self.heads[head];
        let (x, y) = h.local(x, y);
        let [x0, y0, x1, _] = part.map(f64::from);
        let (w, ht) = (f64::from(h.size.0), f64::from(h.size.1));
        let scale = h.scale;
        let times = 1.0 / (x1 - x0).max(1e-3);
        let at = ((x / w - x0) * times * w * scale, (y / ht - y0) * times * ht * scale);
        let found = self.found.times();
        let k = (times * found * scale) as f32;
        let mut pictures = self.cursor.pictures(scale, times * found);
        for p in &mut pictures {
            p.origin = [(at.0 as f32 + p.origin[0] * k).round(), (at.1 as f32 + p.origin[1] * k).round()];
            p.size = p.size.map(|v| v * k);
        }
        pictures
    }

    /// A commit of the client's cursor surface: its picture taken. False
    /// when it is not the cursor's.
    pub fn cursor_committed(&mut self, root: &WlSurface) -> bool {
        let CursorImageStatus::Surface(s) = &self.cursor.status else { return false };
        if s != root {
            return false;
        }
        self.cursor.parts = self.surfaces.committed(&self.renderer, root, (0.0, 0.0));
        self.layers_dirty = true;
        self.backend.redraw();
        true
    }

    /// What the client wants the pointer to look like.
    pub fn set_cursor(&mut self, status: CursorImageStatus) {
        if let CursorImageStatus::Surface(s) = &status {
            self.cursor.parts = self.surfaces.committed(&self.renderer, s, (0.0, 0.0));
        } else {
            self.cursor.parts.clear();
        }
        self.cursor.status = status;
        if !self.place_cursor() {
            self.layers_dirty = true;
            self.backend.redraw();
        }
    }
}

impl App {
    /// The pointer's picture for casts that send it as metadata: a theme's
    /// shape as it is, a client's cursor surface read back once each time
    /// it changes. None when it is hidden or too big to send.
    pub(crate) fn cursor_picture(&mut self) -> Option<CursorPicture> {
        match self.cursor.shown() {
            CursorImageStatus::Hidden => None,
            CursorImageStatus::Named(icon) => {
                let scale = self.heads.get(self.pointer_head()).map_or(1.0, |h| h.scale);
                let s = self.cursor.shape(icon, scale)?;
                // The hotspot in the picture's own pixels.
                let k = (s.texture.0 as f32 / s.drawn.0.max(1.0), s.texture.1 as f32 / s.drawn.1.max(1.0));
                Some((s.texture, ((s.hot.0 * k.0).round() as i32, (s.hot.1 * k.1).round() as i32), Arc::new(straight(&s.pixels))))
            }
            CursorImageStatus::Surface(surface) => {
                let keys: Vec<u64> = self.cursor.parts.iter().map(|p| p.key).collect();
                if let Some((k, pic)) = &self.cursor.meta
                    && *k == keys
                {
                    return Some(pic.clone());
                }
                let hot = with_states(&surface, |st| st.data_map.get::<CursorImageSurfaceData>().map(|d| d.lock().unwrap().hotspot)).unwrap_or_default();
                let (w, h) = self.cursor.parts.iter().fold((0.0f32, 0.0f32), |a, p| (a.0.max(p.at.0 + p.size.0), a.1.max(p.at.1 + p.size.1)));
                let (w, h) = (w.ceil() as u32, h.ceil() as u32);
                if w == 0 || h == 0 || w > crate::cast::CURSOR_MAX || h > crate::cast::CURSOR_MAX {
                    return None;
                }
                let mut list = DrawList::default();
                for p in &self.cursor.parts {
                    crate::popups::push_part(&mut list, p, (0.0, 0.0));
                }
                let pixels = self.renderer.snapshot(w, h, list).map_err(|e| log::warn!("cursor for a cast: {e}")).ok()?;
                let pic = ((w, h), (hot.x, hot.y), Arc::new(pixels));
                self.cursor.meta = Some((keys, pic.clone()));
                Some(pic)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cursor(theme: &str, size: u32) -> Cursor {
        Cursor::new(&stroma_config::Cursor { theme: theme.into(), size })
    }

    /// Whatever the machine has installed, a theme that is not there still
    /// gives a pointer, on the frames and on the planes.
    #[test]
    fn a_missing_theme_leaves_a_pointer() {
        let mut c = cursor("no-such-theme-anywhere", 32);
        for icon in [CursorIcon::Default, CursorIcon::Text, CursorIcon::EwResize] {
            assert!(c.shape(icon, 1.0).is_some(), "{}", icon.name());
        }
        assert!(matches!(c.on_plane(1.5), OnPlane::Shape(_)));
        assert_eq!(c.pictures(1.0, 1.0).len(), 1);
    }

    #[test]
    fn the_own_arrow_is_drawn_at_every_size() {
        let c = cursor("no-such-theme-anywhere", 24);
        for scale in [1.0, 1.25, 2.0, 1000.0] {
            let s = c.own_arrow(scale).unwrap();
            let side = ((24.0 * scale).ceil() as u32).min(GREATEST);
            assert_eq!(s.texture, (side, side));
            assert_eq!(s.drawn, (24.0, 24.0));
            assert_eq!(s.pixels.len(), (side * side * 4) as usize);
            // Opaque and dark inside, a little below its tip; nothing in the
            // far corner.
            let at = |x: f32, y: f32| {
                let k = side as f32 / 24.0;
                let i = (((y * k) as u32 * side + (x * k) as u32) * 4) as usize;
                [s.pixels[i], s.pixels[i + 1], s.pixels[i + 2], s.pixels[i + 3]]
            };
            let inside = at(s.hot.0 + 3.0, s.hot.1 + 7.5);
            assert!(inside[3] == 255 && inside[0] < 64, "{scale}: {inside:?}");
            assert_eq!(at(23.0, 1.0)[3], 0);
        }
    }
}
