//! The scene protocol's second step (docs/scene-protocol.md): a program
//! sends a draw list over a socket, and Stroma draws it in its own frame,
//! its glass blurring Stroma's windows under it. Replaced by the
//! `stroma-scene-v1` Wayland protocol in the third step.
//!
//! A message: a tag byte, a length (u32, little-endian), then the body.
//!   1 resource  kind u8, key u64, bytes
//!   2 frame     x, y (f32, logical), blur count u32, each blur x, y, w, h,
//!               radius (f32, logical, from the list's corner), then the list

use std::{
    io::Read,
    os::unix::net::UnixListener,
    path::Path,
};

use genoma_render::{
    DrawList, Fonts, Image, Rect,
    wire::{Decoder, Kind, Resource},
};
use smithay::reexports::calloop::{Interest, LoopHandle, Mode, PostAction, generic::Generic};

use crate::App;

/// What the program last sent.
pub struct Feed {
    decoder: Decoder,
    pending: Vec<u8>,
    pub list: Option<DrawList>,
    pub at: [f32; 2],
    pub blurs: Vec<[f32; 5]>,
    /// A frame arrived since the last one drawn.
    pub changed: bool,
}

impl Feed {
    pub fn new(fonts: Fonts) -> Feed {
        Feed { decoder: Decoder::new(fonts), pending: Vec::new(), list: None, at: [0.0; 2], blurs: Vec::new(), changed: false }
    }

    /// Whole messages taken out of what was read; a part waits for the rest.
    fn read(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.pending.extend_from_slice(bytes);
        let mut at = 0;
        while self.pending.len() - at >= 5 {
            let tag = self.pending[at];
            let len = u32::from_le_bytes(self.pending[at + 1..at + 5].try_into().expect("four bytes")) as usize;
            if self.pending.len() - at - 5 < len {
                break;
            }
            let body = self.pending[at + 5..at + 5 + len].to_vec();
            at += 5 + len;
            self.message(tag, &body)?;
        }
        self.pending.drain(..at);
        Ok(())
    }

    fn message(&mut self, tag: u8, b: &[u8]) -> Result<(), String> {
        let f = |i: usize| f32::from_le_bytes(b[i..i + 4].try_into().expect("four bytes"));
        match tag {
            1 => {
                let kind = Kind::from_u8(*b.first().ok_or("empty")?).ok_or("a kind unknown")?;
                let key = u64::from_le_bytes(b.get(1..9).ok_or("short")?.try_into().expect("eight bytes"));
                self.decoder.take(Resource { kind, key, bytes: b[9..].to_vec() })
            }
            2 => {
                if b.len() < 12 {
                    return Err("a frame cut short".into());
                }
                self.at = [f(0), f(4)];
                let n = u32::from_le_bytes(b[8..12].try_into().expect("four bytes")) as usize;
                let list_at = 12 + n * 20;
                if b.len() < list_at {
                    return Err("a frame cut short".into());
                }
                self.blurs = (0..n).map(|i| [0, 1, 2, 3, 4].map(|k| f(12 + i * 20 + k * 4))).collect();
                self.list = Some(self.decoder.decode(&b[list_at..])?);
                self.changed = true;
                Ok(())
            }
            _ => Err(format!("no message {tag}")),
        }
    }
}

pub fn listen(events: &LoopHandle<'static, App>, path: &Path) -> Result<(), String> {
    let _ = std::fs::remove_file(path);
    let listener = UnixListener::bind(path).map_err(|e| format!("{}: {e}", path.display()))?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let handle = events.clone();
    events
        .insert_source(Generic::new(listener, Interest::READ, Mode::Level), move |_, listener, _| {
            while let Ok((stream, _)) = listener.accept() {
                let _ = stream.set_nonblocking(true);
                let _ = handle.insert_source(Generic::new(stream, Interest::READ, Mode::Level), |_, stream, app: &mut App| {
                    let mut buf = [0u8; 64 * 1024];
                    loop {
                        // SAFETY: reading does not close the stream calloop polls.
                        match unsafe { stream.get_mut() }.read(&mut buf) {
                            Ok(0) => {
                                app.feed.list = None;
                                app.backend.redraw();
                                return Ok(PostAction::Remove);
                            }
                            Ok(n) => {
                                if let Err(e) = app.feed.read(&buf[..n]) {
                                    log::error!("feed: {e}");
                                    return Ok(PostAction::Remove);
                                }
                            }
                            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                            Err(e) => {
                                log::error!("feed: {e}");
                                return Ok(PostAction::Remove);
                            }
                        }
                    }
                    if app.feed.changed {
                        app.backend.redraw();
                    }
                    Ok(PostAction::Continue)
                });
            }
            Ok(PostAction::Continue)
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Frosted glass on `rect` (physical pixels), of what `list` draws there:
/// what Genoma's scene does for a node's own backdrop (genoma-scene,
/// `backdrop`), done by the compositor with its windows under it. `name`
/// tells this glass from the others (its surface and its place there): the
/// renderer keeps its frost by it and makes it again only where what is
/// drawn under it changed.
pub fn backdrop(list: &mut DrawList, viewport: [f32; 2], rect: [f32; 4], radius: f32, sigma: f32, name: u64) {
    let margin = (sigma * 3.0).ceil();
    let area = [
        (rect[0] - margin).max(0.0).floor(),
        (rect[1] - margin).max(0.0).floor(),
        (rect[0] + rect[2] + margin).min(viewport[0]).ceil(),
        (rect[1] + rect[3] + margin).min(viewport[1]).ceil(),
    ];
    let size = [area[2] - area[0], area[3] - area[1]];
    if size[0] < 1.0 || size[1] < 1.0 || rect[2] <= 0.0 || rect[3] <= 0.0 {
        return;
    }
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        ("stroma glass", name, sigma.to_bits()).hash(&mut h);
        h.finish() | (1 << 63)
    };
    list.groups.push(genoma_render::Group { passes: Vec::new(), key, list: DrawList::default(), bounds: area, sigma, live: true });
    // Its own layer: read once what is under it is drawn.
    list.split();
    list.push_image(Image {
        key,
        pixels: Default::default(),
        width: size[0] as u32,
        height: size[1] as u32,
        origin: [rect[0], rect[1]],
        size: [rect[2], rect[3]],
        uv: [(rect[0] - area[0]) / size[0], (rect[1] - area[1]) / size[1], (rect[0] + rect[2] - area[0]) / size[0], (rect[1] + rect[3] - area[1]) / size[1]],
        radius,
        alpha: 1.0,
        clip: Rect::NO_CLIP,
        fade: [0.0; 4],
        transform: Rect::IDENTITY,
        filter: Image::NO_FILTER,
        mask: None,
        blend: 0,
    });
}
