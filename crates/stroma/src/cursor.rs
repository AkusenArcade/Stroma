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
    shapes: HashMap<&'static str, Option<Shape>>,
    /// What a client's cursor surface shows.
    pub parts: Vec<Part>,
}

impl Cursor {
    pub fn new(config: &stroma_config::Cursor) -> Cursor {
        let theme_name = if config.theme.is_empty() { std::env::var("XCURSOR_THEME").unwrap_or_else(|_| "default".into()) } else { config.theme.clone() };
        let size = if config.size > 0 { config.size } else { std::env::var("XCURSOR_SIZE").ok().and_then(|s| s.parse().ok()).unwrap_or(24) };
        Cursor { status: CursorImageStatus::default_named(), theme: xcursor::CursorTheme::load(&theme_name), theme_name, size, shapes: HashMap::new(), parts: Vec::new() }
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

    fn shape(&mut self, icon: CursorIcon) -> Option<Shape> {
        let name = icon.name();
        if let Some(s) = self.shapes.get(name) {
            return s.clone();
        }
        let names = std::iter::once(name).chain(icon.alt_names().iter().copied()).chain(["default", "left_ptr"]);
        let shape = names.into_iter().find_map(|n| self.load(n));
        if shape.is_none() {
            log::warn!("cursor: no {name} in {}", self.theme_name);
        }
        self.shapes.insert(name, shape.clone());
        shape
    }

    fn load(&self, name: &str) -> Option<Shape> {
        let path = self.theme.load_icon(name)?;
        let images = xcursor::parser::parse_xcursor(&std::fs::read(path).ok()?)?;
        // The nominal size nearest the one wanted, its first frame.
        let best = images.iter().min_by_key(|i| (i.size as i64 - self.size as i64).abs())?.size;
        let img = images.iter().find(|i| i.size == best)?;
        // XCursor's pixels come premultiplied; Genoma's pictures are straight.
        let mut pixels = img.pixels_rgba.clone();
        for p in pixels.chunks_exact_mut(4) {
            let a = u32::from(p[3]);
            if a > 0 && a < 255 {
                for c in &mut p[..3] {
                    *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
        // Drawn at the size asked, whatever size the theme had nearest.
        let scale = self.size as f32 / img.size.max(1) as f32;
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            ("stroma cursor", &self.theme_name, name, img.size).hash(&mut h);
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
}

impl App {
    /// The pointer drawn at its place on a head, over everything: on each
    /// head, so one crossing an edge shows on both sides of it.
    pub fn draw_cursor(&mut self, list: &mut DrawList, head: usize) {
        let (x, y) = self.pointer_position();
        let (x, y) = self.heads[head].local(x, y);
        let (x, y) = (x as f32, y as f32);
        match self.cursor.status.clone() {
            CursorImageStatus::Hidden => {}
            CursorImageStatus::Named(icon) => {
                let Some(s) = self.cursor.shape(icon) else { return };
                list.split();
                list.push_image(Image {
                    key: s.key,
                    pixels: s.pixels.clone(),
                    width: s.texture.0.max(1),
                    height: s.texture.1.max(1),
                    origin: [(x - s.hot.0).round(), (y - s.hot.1).round()],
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
                });
            }
            CursorImageStatus::Surface(surface) => {
                let hot = with_states(&surface, |st| st.data_map.get::<CursorImageSurfaceData>().map(|d| d.lock().unwrap().hotspot)).unwrap_or_default();
                list.split();
                for p in &self.cursor.parts {
                    crate::popups::push_part(list, p, (x - hot.x as f32, y - hot.y as f32));
                }
            }
        }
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
        self.layers_dirty = true;
        self.backend.redraw();
    }
}
