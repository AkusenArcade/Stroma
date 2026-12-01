//! Clients' buffers, brought into the renderer where they lie on the GPU
//! (dmabuf) or copied once a commit (shared memory), and given back when
//! the GPU is done with them.

use std::collections::{HashMap, HashSet};

use genoma_render::{Renderer, external};
use smithay::{
    backend::allocator::{Buffer as _, dmabuf::Dmabuf},
    reexports::{
        calloop::channel,
        wayland_server::{Resource, backend::ObjectId, protocol::wl_buffer::WlBuffer, protocol::wl_surface::WlSurface},
    },
    wayland::{
        compositor::{BufferAssignment, SubsurfaceCachedState, SurfaceAttributes, TraversalAction, with_states, with_surface_tree_downward},
        dmabuf::get_dmabuf,
        shm::with_buffer_contents,
        viewporter::ViewportCachedState,
    },
};

/// What a surface shows now.
pub struct Shown {
    pub key: u64,
    pub size: (f32, f32),
    pub opaque: bool,
    /// A dmabuf, held until its successor is drawn.
    held: Option<WlBuffer>,
    /// A shared-memory copy's own texture, dropped with it.
    copied: Option<u64>,
    /// A dmabuf's import, which its client may destroy while a leaving
    /// window still shows it.
    import: Option<u64>,
}

/// Pictures a leaving window keeps until it has left (`Surfaces::detach`).
pub struct Kept(Vec<Shown>);

/// A surface of a window's tree, where it sits in the window, and what it
/// shows.
pub struct Part {
    /// The surface it is the picture of.
    pub surface: ObjectId,
    pub at: (f32, f32),
    pub size: (f32, f32),
    pub key: u64,
    pub opaque: bool,
}

pub struct Surfaces {
    shown: HashMap<ObjectId, Shown>,
    /// The last picture of a surface whose client took its buffer away
    /// (unmapped): kept, in case the window it was is leaving, until the
    /// surface shows something again or is forgotten.
    left: HashMap<ObjectId, Shown>,
    /// Imported buffers a leaving window still shows, and those of them
    /// whose client has destroyed them meanwhile: dropped once let go.
    pinned: HashSet<u64>,
    doomed: HashSet<u64>,
    buffers: HashMap<Dmabuf, u64>,
    next: u64,
    /// Buffers the GPU is done with, given back on the loop.
    done: channel::Sender<WlBuffer>,
}

impl Surfaces {
    pub fn new(done: channel::Sender<WlBuffer>) -> Surfaces {
        Surfaces { shown: HashMap::new(), left: HashMap::new(), pinned: HashSet::new(), doomed: HashSet::new(), buffers: HashMap::new(), next: 0, done }
    }

    fn id(&mut self) -> u64 {
        self.next += 1;
        // Out of the way of the scene's own keys, which are hashes.
        0x5354_524f_0000_0000 | self.next
    }

    /// A dmabuf already known, or brought in now.
    pub fn import(&mut self, renderer: &Renderer, b: &Dmabuf) -> Result<u64, String> {
        if let Some(id) = self.buffers.get(b) {
            return Ok(*id);
        }
        if b.num_planes() != 1 {
            return Err(format!("{} planes", b.num_planes()));
        }
        let id = self.id();
        let format = b.format();
        let fd = b.handles().next().ok_or("no plane")?.try_clone_to_owned().map_err(|e| e.to_string())?;
        renderer.bring(
            id,
            external::External::Dmabuf(external::Dmabuf {
                fd,
                width: b.width(),
                height: b.height(),
                fourcc: format.code as u32,
                modifier: format.modifier.into(),
                stride: b.strides().next().unwrap_or(0),
                offset: b.offsets().next().unwrap_or(0),
            }),
        )?;
        self.buffers.insert(b.clone(), id);
        Ok(id)
    }

    /// The last of a buffer: gone once nothing drawn needs it.
    pub fn forget_buffer(&mut self, renderer: &Renderer, b: &WlBuffer) {
        if let Ok(d) = get_dmabuf(b)
            && let Some(id) = self.buffers.remove(d)
        {
            if self.pinned.contains(&id) {
                self.doomed.insert(id);
            } else {
                renderer.drop_buffer(id);
            }
        }
    }

    /// The pictures of these surfaces taken over by a window leaving the
    /// screen: theirs until `release`, whatever the client does meanwhile.
    pub fn detach(&mut self, surfaces: &[ObjectId]) -> Kept {
        let mut kept = Vec::new();
        for id in surfaces {
            if let Some(s) = self.shown.remove(id).or_else(|| self.left.remove(id)) {
                if let Some(i) = s.import {
                    self.pinned.insert(i);
                }
                kept.push(s);
            }
        }
        Kept(kept)
    }

    /// Pictures a leaving window has done with.
    pub fn release(&mut self, renderer: &Renderer, kept: Kept) {
        for s in kept.0 {
            if let Some(i) = s.import {
                self.pinned.remove(&i);
                if self.doomed.remove(&i) {
                    renderer.drop_buffer(i);
                }
            }
            self.give_back(renderer, s);
        }
    }

    pub fn forget_surface(&mut self, renderer: &Renderer, s: &WlSurface) {
        for gone in [self.shown.remove(&s.id()), self.left.remove(&s.id())].into_iter().flatten() {
            self.give_back(renderer, gone);
        }
    }

    fn give_back(&self, renderer: &Renderer, before: Shown) {
        if let Some(h) = before.held {
            let tx = self.done.clone();
            renderer.when_done(move || {
                let _ = tx.send(h);
            });
        }
        if let Some(c) = before.copied {
            renderer.drop_buffer(c);
        }
    }

    /// What a surface has attached, taken in.
    fn take(&mut self, renderer: &Renderer, surface: &WlSurface) {
        let (assigned, scale) = with_states(surface, |s| {
            let mut a = s.cached_state.get::<SurfaceAttributes>();
            let a = a.current();
            (a.buffer.take(), a.buffer_scale)
        });
        let Some(assigned) = assigned else { return };
        let id = surface.id();
        let before = self.shown.remove(&id);
        let BufferAssignment::NewBuffer(buffer) = assigned else {
            // Taken away: kept aside, for the window's leaving.
            if let Some(b) = before
                && let Some(older) = self.left.insert(id, b)
            {
                self.give_back(renderer, older);
            }
            return;
        };
        if let Some(older) = self.left.remove(&id) {
            self.give_back(renderer, older);
        }
        let key = self.id();
        let s = scale.max(1) as f32;
        let shown = if let Ok(d) = get_dmabuf(&buffer).cloned() {
            // Drawn by the client, perhaps not yet by its GPU: the kernel's
            // fence says (implicit sync). Explicit sync replaces this wait
            // in phase 2.
            for fd in d.handles() {
                let mut p = [rustix::event::PollFd::new(&fd, rustix::event::PollFlags::IN)];
                let _ = rustix::event::poll(&mut p, Some(&rustix::time::Timespec { tv_sec: 0, tv_nsec: 50_000_000 }));
            }
            match self.import(renderer, &d) {
                Ok(b) => {
                    renderer.name(key, b, before.as_ref().map(|x| x.key));
                    Shown {
                        key,
                        size: (d.width() as f32 / s, d.height() as f32 / s),
                        opaque: external::opaque(d.format().code as u32),
                        held: Some(buffer),
                        copied: None,
                        import: Some(b),
                    }
                }
                Err(e) => {
                    log::error!("import: {e}");
                    buffer.release();
                    return;
                }
            }
        } else {
            let got = with_buffer_contents(&buffer, |ptr, len, data| {
                let (w, h) = (data.width as usize, data.height as usize);
                let mut out = Vec::with_capacity(w * h * 4);
                for y in 0..h {
                    let at = data.offset as usize + y * data.stride as usize;
                    if at + w * 4 > len {
                        break;
                    }
                    // SAFETY: `at + w * 4` is within the pool's `len` bytes.
                    out.extend_from_slice(unsafe { std::slice::from_raw_parts(ptr.add(at), w * 4) });
                }
                out.resize(w * h * 4, 0);
                (w as u32, h as u32, out, data.format)
            });
            buffer.release();
            let Ok((w, h, data, format)) = got else { return };
            let b = self.id();
            if let Err(e) = renderer.bring(b, external::External::Pixels { width: w, height: h, data }) {
                log::error!("shm: {e}");
                return;
            }
            renderer.name(key, b, before.as_ref().map(|x| x.key));
            Shown {
                key,
                size: (w as f32 / s, h as f32 / s),
                opaque: matches!(format, smithay::reexports::wayland_server::protocol::wl_shm::Format::Xrgb8888),
                held: None,
                copied: Some(b),
                import: None,
            }
        };
        if let Some(b) = before {
            self.give_back(renderer, b);
        }
        self.shown.insert(id, shown);
    }

    /// A window's surfaces after a commit: each taken in, and the parts it
    /// shows, back to front, placed from the window's own corner.
    pub fn committed(&mut self, renderer: &Renderer, root: &WlSurface, offset: (f32, f32)) -> Vec<Part> {
        let mut tree: Vec<(WlSurface, (f32, f32))> = Vec::new();
        with_surface_tree_downward(
            root,
            (0, 0),
            |_, states, at: &(i32, i32)| {
                let mut s = states.cached_state.get::<SubsurfaceCachedState>();
                let l = if states.role == Some("subsurface") { s.current().location } else { (0, 0).into() };
                TraversalAction::DoChildren((at.0 + l.x, at.1 + l.y))
            },
            |surface, states, at| {
                let mut s = states.cached_state.get::<SubsurfaceCachedState>();
                let l = if states.role == Some("subsurface") { s.current().location } else { (0, 0).into() };
                tree.push((surface.clone(), ((at.0 + l.x) as f32, (at.1 + l.y) as f32)));
            },
            |_, _, _| true,
        );
        for (s, _) in &tree {
            self.take(renderer, s);
        }
        tree.iter()
            .filter_map(|(s, at)| {
                let b = self.shown.get(&s.id())?;
                let to = with_states(s, |st| st.cached_state.get::<ViewportCachedState>().current().dst);
                let size = to.map_or(b.size, |d| (d.w as f32, d.h as f32));
                Some(Part { surface: s.id(), at: (at.0 - offset.0, at.1 - offset.1), size, key: b.key, opaque: b.opaque })
            })
            .collect()
    }
}
