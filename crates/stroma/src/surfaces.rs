//! Clients' buffers, brought into the renderer where they lie on the GPU
//! (dmabuf) or copied once a commit (shared memory), and given back when
//! the GPU is done with them.

use std::collections::{HashMap, HashSet};

use genoma_render::{Renderer, external};
use smithay::{
    backend::allocator::{Buffer as _, dmabuf::Dmabuf},
    reexports::{
        calloop::channel,
        wayland_server::{
            Resource,
            backend::ObjectId,
            protocol::{wl_buffer::WlBuffer, wl_output::Transform, wl_surface::WlSurface},
        },
    },
    wayland::{
        compositor::{BufferAssignment, Damage, SubsurfaceCachedState, SurfaceAttributes, TraversalAction, with_states, with_surface_tree_upward},
        dmabuf::get_dmabuf,
        drm_syncobj::{DrmSyncPoint, DrmSyncobjCachedState},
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
    /// Its client's release point (explicit sync), signalled when it is
    /// given back.
    release: Option<DrmSyncPoint>,
    /// A shared-memory copy's own texture, dropped with it.
    copied: Option<u64>,
    /// A dmabuf's import, which its client may destroy while a leaving
    /// window still shows it.
    import: Option<u64>,
    /// When it was committed.
    at: std::time::Instant,
    /// Its buffer's pixels, and what they were said to be: a next picture
    /// that differs only here and there is one as large, decoded alike.
    pixels: [u32; 2],
    colour: Option<genoma_render::Colour>,
}

/// Where a commit changed its surface's picture, in the pixels of its
/// buffer (`pixels` large): what its client said, on the surface or on the
/// buffer. `None`: not said in a way that is certain, all of it.
fn changed(damage: &[Damage], pixels: [u32; 2], scale: i32, upright: bool, view: ([f32; 4], Option<(i32, i32)>)) -> Option<Vec<[u32; 4]>> {
    if damage.is_empty() || !upright {
        return None;
    }
    let scale = f64::from(scale.max(1));
    let ([sx, sy, sw, sh], dst) = view;
    // A surface's unit in the buffer's pixels, where a viewport stretches it.
    let (kx, ky) = dst.map_or((1.0, 1.0), |(w, h)| (f64::from(sw) / f64::from(w.max(1)), f64::from(sh) / f64::from(h.max(1))));
    let out = damage.iter().filter_map(|d| {
        let [x0, y0, x1, y1] = match d {
            Damage::Buffer(r) => [r.loc.x, r.loc.y, r.loc.x.saturating_add(r.size.w), r.loc.y.saturating_add(r.size.h)].map(f64::from),
            Damage::Surface(r) => {
                let [x0, y0, x1, y1] = [r.loc.x, r.loc.y, r.loc.x.saturating_add(r.size.w), r.loc.y.saturating_add(r.size.h)].map(f64::from);
                [(f64::from(sx) + x0 * kx) * scale, (f64::from(sy) + y0 * ky) * scale, (f64::from(sx) + x1 * kx) * scale, (f64::from(sy) + y1 * ky) * scale]
            }
        };
        let (w, h) = (f64::from(pixels[0]), f64::from(pixels[1]));
        let (x0, y0) = (x0.floor().clamp(0.0, w) as u32, y0.floor().clamp(0.0, h) as u32);
        let (x1, y1) = (x1.ceil().clamp(0.0, w) as u32, y1.ceil().clamp(0.0, h) as u32);
        (x1 > x0 && y1 > y0).then(|| [x0, y0, x1 - x0, y1 - y0])
    });
    Some(out.collect())
}

/// Pictures a leaving window keeps until it has left (`Surfaces::detach`),
/// and the ones it leaves with in place of those its program emptied:
/// (emptied, before).
pub struct Kept(Vec<Shown>, pub Vec<(u64, u64)>);

/// A surface of a window's tree, where it sits in the window, and what it
/// shows.
#[derive(Clone)]
pub struct Part {
    /// The surface it is the picture of.
    pub surface: ObjectId,
    pub at: (f32, f32),
    pub size: (f32, f32),
    pub key: u64,
    pub opaque: bool,
    /// The part of its buffer shown, of its whole 0 to 1: the viewport's
    /// source. Chromium and Electron draw into buffers larger than they
    /// are while they are resized, and show a part; drawn whole, a window
    /// was squeezed to one side with the buffer's empty rest, black, beside
    /// it (Akusen, 2026-12-15).
    pub uv: [f32; 4],
}

/// A buffer shown whole.
pub const WHOLE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

impl Part {
    /// What an image node shows it by.
    pub fn src(&self) -> String {
        let [u0, v0, u1, v1] = self.uv;
        match self.uv == WHOLE {
            true => format!("genoma:external/{}/{}", self.key, self.opaque as u8),
            false => format!("genoma:external/{}/{}/{u0},{v0},{u1},{v1}", self.key, self.opaque as u8),
        }
    }
}

/// The part of a buffer `whole` large (in its surface's units) a viewport's
/// source shows, 0 to 1.
fn shown_part(source: [f32; 4], whole: (f32, f32)) -> [f32; 4] {
    let [x, y, w, h] = source;
    let of = |v: f32, all: f32| if all > 0.0 { (v / all).clamp(0.0, 1.0) } else { 0.0 };
    let part = [of(x, whole.0), of(y, whole.1), of(x + w, whole.0), of(y + h, whole.1)];
    if part[2] > part[0] && part[3] > part[1] { part } else { WHOLE }
}

pub struct Surfaces {
    shown: HashMap<ObjectId, Shown>,
    /// The last picture of a surface whose client took its buffer away
    /// (unmapped): kept, in case the window it was is leaving, until the
    /// surface shows something again or is forgotten.
    left: HashMap<ObjectId, Shown>,
    /// The picture before the one shown, of an X11 surface with an alpha:
    /// kept one commit longer, so a window its program empties before
    /// closing it leaves with what it showed (`detach`).
    earlier: HashMap<ObjectId, Shown>,
    /// X11 surfaces whose picture went clear over an opaque one: shown
    /// with the picture before (`earlier`) until they paint again or
    /// leave. Steam empties a dialog up to half a second before closing
    /// it, and the frame stood empty that long, then the content came
    /// back to leave with it (Akusen, 2026-12-09).
    blank: HashSet<ObjectId>,
    /// Imported buffers a leaving window still shows, and those of them
    /// whose client has destroyed them meanwhile: dropped once let go.
    pinned: HashSet<u64>,
    doomed: HashSet<u64>,
    buffers: HashMap<Dmabuf, u64>,
    next: u64,
    /// Buffers the GPU is done with, given back on the loop.
    done: channel::Sender<Given>,
    /// Imports a monitor shows straight (direct scanout), by how many
    /// flips hold them, and the pictures replaced meanwhile: given back
    /// once their buffer is off screen.
    on_screen: HashMap<u64, usize>,
    /// Pictures a window going to another size still shows
    /// (crate::reshape), and those of them replaced meanwhile.
    held: HashSet<u64>,
    replaced: Vec<Shown>,
    after_screen: Vec<Shown>,
    /// Surfaces destroyed whose pictures are still kept (`surface_gone`).
    dead: Vec<ObjectId>,
}

/// A buffer given back: released, and its release point signalled.
pub type Given = (WlBuffer, Option<DrmSyncPoint>);

/// A buffer given back now: released, and its release point signalled.
pub fn give(buffer: &WlBuffer, release: Option<&DrmSyncPoint>) {
    buffer.release();
    if let Some(p) = release
        && let Err(e) = p.signal()
    {
        log::warn!("release point: {e}");
    }
}

impl Surfaces {
    pub fn new(done: channel::Sender<Given>) -> Surfaces {
        Surfaces {
            shown: HashMap::new(),
            left: HashMap::new(),
            earlier: HashMap::new(),
            blank: HashSet::new(),
            pinned: HashSet::new(),
            doomed: HashSet::new(),
            buffers: HashMap::new(),
            next: 0,
            done,
            on_screen: HashMap::new(),
            held: HashSet::new(),
            replaced: Vec::new(),
            after_screen: Vec::new(),
            dead: Vec::new(),
        }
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

    /// The last of a buffer: gone once nothing drawn needs it. One a
    /// surface still shows stays until it is replaced or the surface goes:
    /// Xwayland destroys an X11 window's buffers before its window manager
    /// hears the window unmapped, and the window's frost stood a moment
    /// with nothing in it (Akusen, 2026-12-09: Steam's windows closing).
    pub fn forget_buffer(&mut self, renderer: &Renderer, b: &WlBuffer) {
        if let Ok(d) = get_dmabuf(b)
            && let Some(id) = self.buffers.remove(d)
        {
            let shown = self.shown.values().chain(self.left.values()).chain(self.earlier.values()).chain(&self.replaced).any(|s| s.import == Some(id));
            if shown {
                log::info!("buffer {id} destroyed while shown: kept until its surface lets it go");
            }
            if shown || self.pinned.contains(&id) {
                self.doomed.insert(id);
            } else {
                renderer.drop_buffer(id);
            }
        }
    }

    /// The pictures of these surfaces taken over by a window leaving the
    /// screen: theirs until `release`, whatever the client does meanwhile.
    /// An X11 surface its program emptied before closing it leaves with
    /// the picture before: Steam paints its windows clear a moment before
    /// it closes them, and the window was gone at once, its frame leaving
    /// alone (Akusen, 2026-12-09).
    pub fn detach(&mut self, renderer: &Renderer, surfaces: &[ObjectId]) -> Kept {
        let (mut kept, mut instead) = (Vec::new(), Vec::new());
        for id in surfaces {
            let last = self.shown.remove(id).or_else(|| self.left.remove(id));
            let earlier = self.earlier.remove(id);
            let blank = self.blank.remove(id);
            if let (Some(s), Some(e)) = (&last, &earlier)
                && (blank || empty(renderer, s.key))
            {
                log::info!("surface {id:?} emptied {} ms before it left: it leaves with the picture before", s.at.elapsed().as_millis());
                instead.push((s.key, e.key));
            }
            for s in last.into_iter().chain(earlier) {
                if let Some(i) = s.import {
                    self.pinned.insert(i);
                }
                kept.push(s);
            }
        }
        Kept(kept, instead)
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
        self.forget(renderer, &s.id());
    }

    fn forget(&mut self, renderer: &Renderer, id: &ObjectId) {
        self.blank.remove(id);
        for gone in [self.shown.remove(id), self.left.remove(id), self.earlier.remove(id)].into_iter().flatten() {
            self.give_back(renderer, gone);
        }
    }

    /// A surface destroyed: its pictures go at the next `sweep_dead` that
    /// finds nothing showing them. Not here: Xwayland destroys an X11
    /// window's surface before its window is heard of as gone, and it
    /// leaves with what it showed (`detach`).
    pub fn surface_gone(&mut self, id: ObjectId) {
        if self.shown.contains_key(&id) || self.left.contains_key(&id) || self.earlier.contains_key(&id) {
            self.dead.push(id);
        }
    }

    /// Pictures kept, and buffers imported (`stroma msg stats`).
    pub fn counts(&self) -> (usize, usize) {
        (self.shown.len() + self.left.len() + self.earlier.len() + self.replaced.len() + self.after_screen.len(), self.buffers.len() + self.doomed.len())
    }

    pub fn any_dead(&self) -> bool {
        !self.dead.is_empty()
    }

    /// The pictures of destroyed surfaces nothing shows (`in_use`) let go.
    /// Forgotten only with their window, a subsurface taken away, a cursor,
    /// a dragged icon or a commit that came after the window had closed
    /// kept a buffer each for good: 19 MB of video memory for every mpv
    /// opened and closed (2026-12-28).
    pub fn sweep_dead(&mut self, renderer: &Renderer, in_use: impl Fn(&ObjectId) -> bool) {
        let (kept, gone): (Vec<_>, Vec<_>) = std::mem::take(&mut self.dead).into_iter().partition(|id| in_use(id));
        self.dead = kept;
        for id in gone {
            self.forget(renderer, &id);
        }
    }

    /// The client's buffer a picture shows, for a monitor to show it
    /// straight (direct scanout): its surface, the dmabuf, and its import.
    /// The size of the picture a surface shows now, if any.
    pub fn shown_size(&self, surface: &ObjectId) -> Option<(f32, f32)> {
        self.shown.get(surface).map(|s| s.size)
    }

    pub fn scanout_buffer(&self, key: u64) -> Result<(ObjectId, Dmabuf, u64), &'static str> {
        let (id, s) = self.shown.iter().find(|(_, s)| s.key == key).ok_or("not a client's picture")?;
        let (Some(held), Some(import)) = (&s.held, s.import) else { return Err("its buffer is not a dmabuf") };
        let d = get_dmabuf(held).map_err(|_| "its buffer is not a dmabuf")?;
        Ok((id.clone(), d.clone(), import))
    }

    /// A monitor's flip holds this import on screen.
    pub fn hold_on_screen(&mut self, import: u64) {
        *self.on_screen.entry(import).or_default() += 1;
    }

    /// A monitor no longer shows this import: the pictures that showed it
    /// and were replaced meanwhile given back when none holds it.
    pub fn off_screen(&mut self, renderer: &Renderer, import: u64) {
        let Some(n) = self.on_screen.get_mut(&import) else { return };
        *n -= 1;
        if *n > 0 {
            return;
        }
        self.on_screen.remove(&import);
        let (free, kept): (Vec<Shown>, Vec<Shown>) = std::mem::take(&mut self.after_screen).into_iter().partition(|s| s.import == Some(import));
        self.after_screen = kept;
        for s in free {
            self.give_back(renderer, s);
        }
    }

    /// The pictures of these keys kept as they are until `let_go`,
    /// whatever their surfaces show meanwhile.
    pub fn hold(&mut self, keys: impl Iterator<Item = u64>) {
        self.held.extend(keys);
    }

    pub fn let_go(&mut self, renderer: &Renderer, keys: impl Iterator<Item = u64>) {
        for k in keys {
            self.held.remove(&k);
        }
        let (kept, free): (Vec<Shown>, Vec<Shown>) = std::mem::take(&mut self.replaced).into_iter().partition(|s| self.held.contains(&s.key));
        self.replaced = kept;
        for s in free {
            self.give_back(renderer, s);
        }
    }

    fn give_back(&mut self, renderer: &Renderer, before: Shown) {
        // Still shown by a window on its way to another size.
        if self.held.contains(&before.key) {
            self.replaced.push(before);
            return;
        }
        // Shown straight on a monitor: given back once off it.
        if before.import.is_some_and(|i| self.on_screen.contains_key(&i)) {
            self.after_screen.push(before);
            return;
        }
        // Its buffer destroyed while it was shown: let go now.
        if let Some(i) = before.import
            && !self.pinned.contains(&i)
            && self.doomed.remove(&i)
        {
            renderer.drop_buffer(i);
        }
        if let Some(h) = before.held {
            let tx = self.done.clone();
            let release = before.release;
            renderer.when_done(move || {
                let _ = tx.send((h, release));
            });
        }
        if let Some(c) = before.copied {
            renderer.drop_buffer(c);
        }
    }

    /// A surface's colour description changed with no new buffer: the
    /// picture it shows decoded as it now says.
    pub fn describe_again(&self, renderer: &Renderer, surface: &WlSurface) {
        if let Some(s) = self.shown.get(&surface.id()) {
            renderer.describe(s.key, crate::colour::of_surface(surface));
        }
    }

    /// What a surface has attached, taken in.
    fn take(&mut self, renderer: &Renderer, surface: &WlSurface) {
        let (assigned, scale, release, damage, upright) = with_states(surface, |s| {
            let mut a = s.cached_state.get::<SurfaceAttributes>();
            let a = a.current();
            let release = s.cached_state.get::<DrmSyncobjCachedState>().current().release_point.take();
            // Taken at every commit: left there, they pile up for as long as
            // the surface lives.
            let damage = std::mem::take(&mut a.damage);
            (a.buffer.take(), a.buffer_scale, release, damage, a.buffer_transform == Transform::Normal)
        });
        let Some(assigned) = assigned else { return };
        // Destroyed while its commit waited for its buffer: nobody would
        // forget what it showed.
        if !surface.is_alive() {
            if let BufferAssignment::NewBuffer(buffer) = assigned {
                give(&buffer, release.as_ref());
            }
            return;
        }
        let id = surface.id();
        let before = self.shown.remove(&id);
        let was = before.as_ref().map(|b| (b.key, b.pixels, b.colour, b.opaque));
        let was_blank = self.blank.remove(&id);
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
        // An X11 surface keeps the picture it replaces a commit longer
        // (`earlier`) when either has an alpha; the one kept before that
        // goes. Steam's content is an opaque child window whose buffers
        // Xwayland shows straight; it takes the child away half a second
        // before closing, and its own window, clear, is what remains
        // (Akusen, 2026-12-09): opaque, then clear.
        // A blank surface (`blank`) keeps the picture before it went clear
        // whatever comes: the clear one it shows goes.
        let x11 = is_x11(surface);
        let now_opaque = opaque_buffer(&buffer);
        let before_opaque = before.as_ref().map(|b| b.opaque);
        let keep = x11 && !was_blank && keeps_before(before_opaque, now_opaque);
        let unnamed = if keep { self.earlier.get(&id).map(|e| e.key) } else { before.as_ref().map(|x| x.key) }.filter(|k| !self.held.contains(k));
        let key = self.id();
        // Xwayland's buffers are in its own space, its scale over the
        // layout's (crate::xwayland): its pictures are that much smaller.
        let s = scale.max(1) as f32 * client_scale(surface) as f32;
        let shown = if let Ok(d) = get_dmabuf(&buffer).cloned() {
            // Ready: its commit waited for its acquire point or its fence
            // (crate::sync).
            match self.import(renderer, &d) {
                Ok(b) => {
                    // Destroyed while its commit waited for it to be ready:
                    // `forget_buffer` has been and gone, so the import goes
                    // with this picture.
                    if !buffer.is_alive() {
                        self.buffers.remove(&d);
                        self.doomed.insert(b);
                    }
                    renderer.name(key, b, unnamed);
                    if let Some(c) = crate::colour::of_surface(surface) {
                        renderer.describe(key, Some(c));
                    }
                    Shown {
                        key,
                        size: (d.width() as f32 / s, d.height() as f32 / s),
                        opaque: external::opaque(d.format().code as u32),
                        held: Some(buffer),
                        release,
                        copied: None,
                        import: Some(b),
                        at: std::time::Instant::now(),
                        pixels: [d.width(), d.height()],
                        colour: crate::colour::of_surface(surface),
                    }
                }
                Err(e) => {
                    log::error!("import: {e}");
                    give(&buffer, release.as_ref());
                    return;
                }
            }
        } else if let Ok(px) = smithay::wayland::single_pixel_buffer::get_single_pixel_buffer(&buffer) {
            // One colour, premultiplied, its size the viewport's.
            let [r, g, b_, a] = px.rgba8888();
            let pre = |c: u8| ((u32::from(c) * u32::from(a) + 127) / 255) as u8;
            let data = vec![pre(b_), pre(g), pre(r), a];
            give(&buffer, release.as_ref());
            let b = self.id();
            if let Err(e) = renderer.bring(b, external::External::Pixels { width: 1, height: 1, data }) {
                log::error!("single pixel: {e}");
                return;
            }
            renderer.name(key, b, unnamed);
            if let Some(c) = crate::colour::of_surface(surface) {
                renderer.describe(key, Some(c));
            }
            Shown { key, size: (1.0, 1.0), opaque: a == 255, held: None, release: None, copied: Some(b), import: None, at: std::time::Instant::now(), pixels: [1, 1], colour: crate::colour::of_surface(surface) }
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
            give(&buffer, release.as_ref());
            let Ok((w, h, data, format)) = got else { return };
            let b = self.id();
            if let Err(e) = renderer.bring(b, external::External::Pixels { width: w, height: h, data }) {
                log::error!("shm: {e}");
                return;
            }
            renderer.name(key, b, unnamed);
            if let Some(c) = crate::colour::of_surface(surface) {
                renderer.describe(key, Some(c));
            }
            Shown {
                key,
                size: (w as f32 / s, h as f32 / s),
                opaque: matches!(format, smithay::reexports::wayland_server::protocol::wl_shm::Format::Xrgb8888),
                held: None,
                release: None,
                copied: Some(b),
                import: None,
                at: std::time::Instant::now(),
                pixels: [w, h],
                colour: crate::colour::of_surface(surface),
            }
        };
        // Only here and there another picture than the last: drawn again
        // there alone, with what lies over it.
        if let Some((last, pixels, colour, opaque)) = was
            && (pixels, colour, opaque) == (shown.pixels, shown.colour, shown.opaque)
        {
            let view = with_states(surface, |st| {
                let mut v = st.cached_state.get::<ViewportCachedState>();
                let v = v.current();
                let whole = [0.0, 0.0, pixels[0] as f32 / scale.max(1) as f32, pixels[1] as f32 / scale.max(1) as f32];
                (v.src.map_or(whole, |r| [r.loc.x as f32, r.loc.y as f32, r.size.w as f32, r.size.h as f32]), v.dst.map(|d| (d.w, d.h)))
            });
            // What an X11 program says is scaled on its way (`client_scale`):
            // trusted only where it says it of the buffer.
            let certain = client_scale(surface) == 1.0 || damage.iter().all(|d| matches!(d, Damage::Buffer(_)));
            if certain && let Some(parts) = changed(&damage, pixels, scale, upright, view) {
                renderer.changed(shown.key, last, pixels, &parts);
            }
        }
        if let Some(b) = before {
            if keep {
                if let Some(older) = self.earlier.insert(id.clone(), b) {
                    self.give_back(renderer, older);
                }
            } else {
                self.give_back(renderer, b);
            }
        }
        if !keep
            && !was_blank
            && let Some(older) = self.earlier.remove(&id)
        {
            self.give_back(renderer, older);
        }
        // Clear over opaque, or clear again while blank: read back (the
        // GPU waited for), so only then.
        if self.earlier.contains_key(&id) && x11 && may_be_blank(was_blank, before_opaque, now_opaque) && empty(renderer, shown.key) {
            if !was_blank {
                log::info!("surface {id:?} emptied while shown: it shows the picture before until it paints again or leaves");
            }
            self.blank.insert(id.clone());
        } else if was_blank {
            log::info!("surface {id:?} painted again after it emptied");
        }
        self.shown.insert(id, shown);
    }

    /// A window's surfaces after a commit: each taken in, and the parts it
    /// shows, back to front, placed from the window's own corner.
    pub fn committed(&mut self, renderer: &Renderer, root: &WlSurface, offset: (f32, f32)) -> Vec<Part> {
        let tree = surface_tree(root);
        for (s, _) in &tree {
            self.take(renderer, s);
        }
        tree.iter()
            .filter_map(|(s, at)| {
                let (b, uv, size) = self.shown_as(s)?;
                // Said opaque by its client (its opaque region covers it):
                // drawn so, whatever its alpha holds. OBS's preview has
                // an alpha it never meant, and says it is opaque.
                let c = client_scale(s) as f32;
                let opaque = b.opaque || with_states(s, |st| covers(st.cached_state.get::<SurfaceAttributes>().current().opaque_region.as_ref(), (size.0 * c, size.1 * c)));
                Some(Part { surface: s.id(), at: (at.0 - offset.0, at.1 - offset.1), size, key: b.key, opaque, uv })
            })
            .collect()
    }

    /// A surface's picture as shown (the one before, while it is blank),
    /// the part of its buffer shown, and its size: its viewport's.
    fn shown_as(&self, s: &WlSurface) -> Option<(&Shown, [f32; 4], (f32, f32))> {
        let b = self.shown.get(&s.id())?;
        let b = if self.blank.contains(&s.id()) { self.earlier.get(&s.id()).unwrap_or(b) } else { b };
        let (from, to) = with_states(s, |st| {
            let mut v = st.cached_state.get::<ViewportCachedState>();
            let v = v.current();
            (v.src.map(|r| [r.loc.x as f32, r.loc.y as f32, r.size.w as f32, r.size.h as f32]), v.dst)
        });
        let uv = from.map_or(WHOLE, |r| shown_part(r, b.size));
        let size = to.map(|d| (d.w as f32, d.h as f32)).or(from.map(|r| (r[2], r[3]))).unwrap_or(b.size);
        Some((b, uv, size))
    }

    /// The subsurface of `root`'s tree under a point of the root's own
    /// (from its corner), the topmost that takes input there, and its
    /// corner; None where none does (the root's, then). Chrome draws its
    /// download bubble in a subsurface of its window: given to the root,
    /// every press went to the page under it, and the bubble seemed dead
    /// (a user's report, 2026-12-17).
    pub fn subsurface_at(&self, root: &WlSurface, p: (f64, f64)) -> Option<(WlSurface, (f64, f64))> {
        surface_tree(root).into_iter().rev().filter(|(s, _)| s != root).find_map(|(s, at)| {
            let (_, _, size) = self.shown_as(&s)?;
            let local = (p.0 - f64::from(at.0), p.1 - f64::from(at.1));
            if local.0 < 0.0 || local.1 < 0.0 || local.0 >= f64::from(size.0) || local.1 >= f64::from(size.1) {
                return None;
            }
            // Its input region is in the client's own units.
            let c = f64::from(client_scale(&s));
            let takes = with_states(&s, |st| {
                st.cached_state
                    .get::<SurfaceAttributes>()
                    .current()
                    .input_region
                    .as_ref()
                    .is_none_or(|r| r.contains(((local.0 * c).floor() as i32, (local.1 * c).floor() as i32)))
            });
            takes.then_some((s, (f64::from(at.0), f64::from(at.1))))
        })
    }
}

/// A root surface and its subsurfaces, back to front, each with its corner
/// from the root's (logical).
fn surface_tree(root: &WlSurface) -> Vec<(WlSurface, (f32, f32))> {
    let mut tree: Vec<(WlSurface, (f32, f32))> = Vec::new();
    with_surface_tree_upward(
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
            let c = client_scale(surface) as f32;
            tree.push((surface.clone(), ((at.0 + l.x) as f32 / c, (at.1 + l.y) as f32 / c)));
        },
        |_, _, _| true,
    );
    tree
}

/// Which of a window's parts, back to front, show nothing: all of one that
/// lies in the window (`size` large, where its client says) is under a
/// later one, opaque. A browser's own window under the surface it draws
/// its pages on is: it was blended under it at every frame.
pub fn hidden(parts: &[Part], size: Option<(f32, f32)>) -> Vec<bool> {
    let inside = |p: &Part| {
        let (x0, y0, x1, y1) = (p.at.0, p.at.1, p.at.0 + p.size.0, p.at.1 + p.size.1);
        size.map_or([x0, y0, x1, y1], |(w, h)| [x0.max(0.0), y0.max(0.0), x1.min(w), y1.min(h)])
    };
    let covers = |over: &Part, b: [f32; 4]| over.opaque && over.at.0 <= b[0] && over.at.1 <= b[1] && over.at.0 + over.size.0 >= b[2] && over.at.1 + over.size.1 >= b[3];
    parts.iter().enumerate().map(|(k, p)| parts[k + 1..].iter().any(|over| covers(over, inside(p)))).collect()
}

/// Whether an X11 surface keeps the picture a commit replaces: when there
/// is one and either it or the new one has an alpha. Two opaque pictures
/// (a game's) never hold a buffer longer.
fn keeps_before(before_opaque: Option<bool>, now_opaque: bool) -> bool {
    before_opaque.is_some_and(|b| !b || !now_opaque)
}

/// Whether an X11 surface's new picture is read back to see if it holds
/// nothing (`Surfaces::blank`): a clear one over an opaque one (Steam
/// taking its content away), or a clear one again while blank. Never a
/// clear one after a clear one: a window with an alpha would be read
/// back every frame, the GPU waited for each time.
fn may_be_blank(was_blank: bool, before_opaque: Option<bool>, now_opaque: bool) -> bool {
    !now_opaque && (was_blank || before_opaque == Some(true))
}

/// Whether a buffer has no alpha, from its format alone.
fn opaque_buffer(buffer: &smithay::reexports::wayland_server::protocol::wl_buffer::WlBuffer) -> bool {
    if let Ok(d) = get_dmabuf(buffer) {
        return external::opaque(d.format().code as u32);
    }
    if let Ok(px) = smithay::wayland::single_pixel_buffer::get_single_pixel_buffer(buffer) {
        return px.rgba8888()[3] == 255;
    }
    with_buffer_contents(buffer, |_, _, data| matches!(data.format, smithay::reexports::wayland_server::protocol::wl_shm::Format::Xrgb8888)).unwrap_or(true)
}

/// Whether a surface is Xwayland's: an X11 window's.
fn is_x11(surface: &WlSurface) -> bool {
    surface.client().is_some_and(|c| c.get_data::<smithay::xwayland::XWaylandClientData>().is_some())
}

/// Whether the picture of `key` holds nothing: drawn small and read back,
/// no pixel with more than a trace of alpha. Asked once, as a window
/// leaves; it waits for the GPU.
fn empty(renderer: &Renderer, key: u64) -> bool {
    const SIDE: u32 = 64;
    let mut list = genoma_render::DrawList::default();
    list.push_image(genoma_render::Image {
        key,
        pixels: Default::default(),
        width: SIDE,
        height: SIDE,
        origin: [0.0, 0.0],
        size: [SIDE as f32, SIDE as f32],
        uv: [0.0, 0.0, 1.0, 1.0],
        radius: 0.0,
        alpha: 1.0,
        clip: genoma_render::Rect::NO_CLIP,
        fade: [0.0; 4],
        transform: genoma_render::Rect::IDENTITY,
        filter: genoma_render::Image::NO_FILTER,
        mask: None,
        blend: 0,
    });
    match renderer.snapshot(SIDE, SIDE, list) {
        Ok(px) => px.chunks_exact(4).all(|p| p[3] < 4),
        Err(e) => {
            log::warn!("whether a picture is empty: {e}");
            false
        }
    }
}

/// A surface's client's own scale over the layout: Xwayland's (set by
/// crate::xwayland to the largest head's), 1 for every other client.
pub fn client_scale(surface: &WlSurface) -> f64 {
    use smithay::reexports::wayland_server::Resource;
    surface.client().and_then(|c| c.get_data::<smithay::xwayland::XWaylandClientData>().map(|x| x.compositor_state.client_scale())).filter(|s| *s > 0.0).unwrap_or(1.0)
}

/// Whether an opaque region covers a surface of `size` whole: one of its
/// rectangles takes it all, none is taken away.
fn covers(region: Option<&smithay::wayland::compositor::RegionAttributes>, size: (f32, f32)) -> bool {
    use smithay::wayland::compositor::RectangleKind;
    let Some(r) = region else { return false };
    let (w, h) = (size.0.ceil() as i32, size.1.ceil() as i32);
    r.rects.iter().all(|(k, _)| matches!(k, RectangleKind::Add))
        && r.rects.iter().any(|(_, x)| x.loc.x <= 0 && x.loc.y <= 0 && x.loc.x + x.size.w >= w && x.loc.y + x.size.h >= h)
}

#[cfg(test)]
mod tests {
    use smithay::{utils::Rectangle, wayland::compositor::Damage};

    use super::{Part, WHOLE, changed, hidden, keeps_before, may_be_blank};

    /// A part under an opaque one over all of it, or over all of it the
    /// window shows, is not drawn; under one see-through or smaller, it is.
    #[test]
    fn a_part_under_an_opaque_one_is_not_drawn() {
        let surface = smithay::reexports::wayland_server::backend::ObjectId::null();
        let part = |at, size, opaque| Part { surface: surface.clone(), at, size, key: 1, opaque, uv: WHOLE };
        let page = |opaque| part((0.0, 0.0), (100.0, 80.0), opaque);
        assert_eq!(hidden(&[page(true), page(true)], None), [true, false]);
        assert_eq!(hidden(&[page(true), page(false)], None), [false, false]);
        assert_eq!(hidden(&[page(true), part((0.0, 10.0), (100.0, 70.0), true)], None), [false, false]);
        // Its shadow is past the window's edges, where nothing is shown.
        let shadowed = part((-20.0, -20.0), (140.0, 120.0), false);
        assert_eq!(hidden(&[shadowed.clone(), page(true)], Some((100.0, 80.0))), [true, false]);
        assert_eq!(hidden(&[shadowed, page(true)], None), [false, false]);
    }

    /// What a client says changed, in its buffer's pixels: said of the
    /// buffer, of the surface at its scale or stretched by a viewport, past
    /// the edges; unsaid, or of a turned buffer, not known.
    #[test]
    fn what_changed_is_told_in_the_buffers_pixels() {
        let surface = |x, y, w, h| Damage::Surface(Rectangle::new((x, y).into(), (w, h).into()));
        let buffer = |x, y, w, h| Damage::Buffer(Rectangle::new((x, y).into(), (w, h).into()));
        let whole = ([0.0, 0.0, 100.0, 50.0], None);
        assert_eq!(changed(&[buffer(10, 5, 20, 8)], [200, 100], 2, true, whole), Some(vec![[10, 5, 20, 8]]));
        assert_eq!(changed(&[surface(10, 5, 20, 8)], [200, 100], 2, true, whole), Some(vec![[20, 10, 40, 16]]));
        // Shown at two thirds of its pixels, as a fractional scale does.
        let stretched = ([0.0, 0.0, 300.0, 150.0], Some((200, 100)));
        assert_eq!(changed(&[surface(1, 1, 3, 2)], [300, 150], 1, true, stretched), Some(vec![[1, 1, 5, 4]]));
        // The half on the right of it alone.
        let cut = ([150.0, 0.0, 150.0, 150.0], Some((150, 150)));
        assert_eq!(changed(&[surface(0, 0, 10, 10)], [300, 150], 1, true, cut), Some(vec![[150, 0, 10, 10]]));
        // EGL and Vulkan say "all" with the largest number there is.
        assert_eq!(changed(&[surface(0, 0, i32::MAX, i32::MAX)], [200, 100], 1, true, whole), Some(vec![[0, 0, 200, 100]]));
        assert_eq!(changed(&[buffer(500, 0, 10, 10)], [200, 100], 1, true, whole), Some(Vec::new()));
        assert_eq!(changed(&[], [200, 100], 1, true, whole), None);
        assert_eq!(changed(&[buffer(10, 5, 20, 8)], [200, 100], 1, false, whole), None);
    }

    /// Only Steam's turn (opaque content, then its window clear) and the
    /// commits of a window already blank are read back.
    #[test]
    fn only_a_clear_picture_over_an_opaque_one_is_read_back() {
        assert!(may_be_blank(false, Some(true), false), "opaque, then clear: Steam's closing");
        assert!(may_be_blank(true, Some(false), false), "blank, then clear again");
        assert!(!may_be_blank(true, Some(false), true), "blank, then opaque: painted again");
        assert!(!may_be_blank(false, Some(false), false), "clear after clear: every frame of a window with an alpha");
        assert!(!may_be_blank(false, Some(true), true), "a game's opaque frames");
        assert!(!may_be_blank(false, None, false), "nothing before");
    }

    /// Steam's dialogs: opaque pictures (its content, an opaque child
    /// window's buffers shown straight), then its own window, clear.
    #[test]
    fn an_x11_picture_is_kept_when_either_it_or_the_next_has_an_alpha() {
        assert!(keeps_before(Some(true), false), "opaque, then clear: Steam's closing");
        assert!(keeps_before(Some(false), false), "clear, then clear");
        assert!(keeps_before(Some(false), true), "with an alpha, then opaque");
        assert!(!keeps_before(Some(true), true), "a game's opaque frames hold no buffer longer");
        assert!(!keeps_before(None, false), "nothing before");
    }
}
