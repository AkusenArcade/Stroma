//! Protoma's first question, answered by running it: a Smithay compositor
//! whose every frame Genoma's renderer draws, with clients' buffers sampled
//! where they lie. Nested: its screen is a window of the compositor around.
//!
//!   protoma-prototype            PROTO_SPAWN="alacritty;mpv x.mkv"
//!                                PROTO_SLOW=8   everything 8 times slower
//!                                PROTO_PCI=0000:03:00.0   the GPU
mod host;
mod server;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use genoma_core::timing::{Curve, Spring, Timing};
use genoma_render::{Renderer, SurfaceId, cosmic_text::FontSystem, external};
use genoma_scene::{Kind, NodeId, Role, Scene, Value, schema::Prop};
use smithay::{
    backend::allocator::{Buffer as _, dmabuf::Dmabuf},
    desktop::utils::send_frames_surface_tree,
    reexports::{
        calloop::{EventLoop, channel},
        wayland_server::{Display, Resource, backend::ObjectId, protocol::wl_buffer::WlBuffer, protocol::wl_surface::WlSurface},
    },
    wayland::{
        compositor::{BufferAssignment, SubsurfaceCachedState, SurfaceAttributes, TraversalAction, with_states, with_surface_tree_downward},
        dmabuf::get_dmabuf,
        shell::xdg::{SurfaceCachedState, ToplevelSurface},
        shm::with_buffer_contents,
        viewporter::ViewportCachedState,
    },
};

pub const SCREEN: SurfaceId = 1;

/// What a surface shows now.
struct Shown {
    key: u64,
    size: (f32, f32),
    opaque: bool,
    /// A dmabuf held until its successor is drawn.
    held: Option<WlBuffer>,
    /// A shm copy's own texture, dropped with it.
    copied: Option<u64>,
}

struct Win {
    toplevel: ToplevelSurface,
    frame: NodeId,
    images: Vec<NodeId>,
    target: [f32; 4],
    mapped: bool,
}

#[derive(Default)]
struct Tally {
    frames: u32,
    commits: u32,
    copies: u32,
    waited: Duration,
    cpu: Duration,
    from: Option<Instant>,
}

pub struct App {
    pub server: server::Server,
    pub host: host::Host,
    pub renderer: Renderer,
    scene: Scene,
    shown: HashMap<ObjectId, Shown>,
    buffers: HashMap<Dmabuf, u64>,
    wins: Vec<Win>,
    cell: NodeId,
    back: NodeId,
    glass: NodeId,
    size: (u32, u32),
    next: u64,
    done: channel::Sender<(WlBuffer, Option<u64>)>,
    tally: Tally,
    start: Instant,
    pub exit: bool,
    grow: Timing,
    fade: Timing,
}

fn num(s: &mut Scene, n: NodeId, p: Prop, v: f32, t: Option<Timing>) {
    let _ = s.set(n, p, Value::Number(v), t);
}
fn col(s: &mut Scene, n: NodeId, p: Prop, c: [f32; 4]) {
    let _ = s.set(n, p, Value::Color(c), None);
}
fn text(s: &mut Scene, n: NodeId, p: Prop, t: &str) {
    let _ = s.set(n, p, Value::Text(t.to_owned()), None);
}
fn overlay(s: &mut Scene, n: NodeId) {
    let _ = s.set(n, Prop::Overlay, Value::Bool(true), None);
    text(s, n, Prop::Attach, "corner");
}

const RIM: [f32; 4] = [0.44, 0.49, 0.66, 1.0];
const LINE: [f32; 4] = [0.24, 0.27, 0.40, 1.0];
const CLEAR: [f32; 4] = [0.0; 4];

impl App {
    fn id(&mut self) -> u64 {
        self.next += 1;
        // Out of the way of the scene's own keys, which are hashes.
        0x5052_4f54_0000_0000 | self.next
    }

    fn cell_rect(&self) -> [f32; 4] {
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        [(w - 180.0) / 2.0, h - 52.0, 180.0, 40.0]
    }

    /// The columns: every mapped window a share of the width.
    pub fn arrange(&mut self) {
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        let gap = 12.0;
        let n = self.wins.len().max(1) as f32;
        let each = (w - gap * (n + 1.0)) / n;
        for i in 0..self.wins.len() {
            let t = [(gap + i as f32 * (each + gap)).round(), gap, each.floor(), (h - gap * 2.0 - 52.0).floor()];
            self.wins[i].target = t;
            let win = &self.wins[i];
            win.toplevel.with_pending_state(|s| {
                s.size = Some((t[2] as i32, t[3] as i32).into());
            });
            if win.mapped {
                win.toplevel.send_pending_configure();
                let f = win.frame;
                let g = Some(self.grow);
                num(&mut self.scene, f, Prop::OffsetX, t[0], g);
                num(&mut self.scene, f, Prop::OffsetY, t[1], g);
                num(&mut self.scene, f, Prop::Width, t[2], g);
                num(&mut self.scene, f, Prop::Height, t[3], g);
            }
        }
        let c = self.cell_rect();
        num(&mut self.scene, self.cell, Prop::OffsetX, c[0], None);
        num(&mut self.scene, self.cell, Prop::OffsetY, c[1], None);
        num(&mut self.scene, self.back, Prop::Width, w, None);
        num(&mut self.scene, self.back, Prop::Height, h, None);
        num(&mut self.scene, self.glass, Prop::OffsetX, w * 0.5 - 170.0, None);
        num(&mut self.scene, self.glass, Prop::OffsetY, h * 0.32, None);
        self.host.redraw();
    }

    pub fn resize(&mut self, w: u32, h: u32) {
        if (w, h) != self.size {
            self.size = (w, h);
            self.arrange();
        }
    }

    pub fn add_window(&mut self, toplevel: ToplevelSurface) {
        let s = &mut self.scene;
        let frame = s.create(Kind::Capsule, Role::None);
        overlay(s, frame);
        col(s, frame, Prop::Fill, [0.07, 0.075, 0.10, 1.0]);
        col(s, frame, Prop::RimTop, RIM);
        col(s, frame, Prop::RimBottom, LINE);
        num(s, frame, Prop::Radius, 18.0, None);
        let _ = s.set(frame, Prop::Clip, Value::Bool(true), None);
        let _ = s.set(frame, Prop::Present, Value::Bool(false), None);
        self.wins.push(Win { toplevel, frame, images: Vec::new(), target: [0.0; 4], mapped: false });
        self.order();
        self.arrange();
    }

    fn order(&mut self) {
        let root = self.scene.root();
        let mut all = vec![self.back];
        all.extend(self.wins.iter().map(|w| w.frame));
        all.push(self.cell);
        all.push(self.glass);
        self.scene.set_children(root, &all);
    }

    pub fn remove_window(&mut self, surface: &WlSurface) {
        if let Some(i) = self.wins.iter().position(|w| w.toplevel.wl_surface() == surface) {
            let w = self.wins.remove(i);
            self.order();
            self.scene.remove(w.frame);
            self.arrange();
        }
    }

    /// A buffer already known, or brought in now.
    pub fn import(&mut self, b: &Dmabuf) -> Result<u64, String> {
        if let Some(id) = self.buffers.get(b) {
            return Ok(*id);
        }
        if b.num_planes() != 1 {
            return Err(format!("{} planes", b.num_planes()));
        }
        let id = self.id();
        let format = b.format();
        let fd = b.handles().next().unwrap().try_clone_to_owned().map_err(|e| e.to_string())?;
        self.renderer.bring(
            id,
            external::External::Dmabuf(external::Dmabuf {
                fd,
                width: b.width(),
                height: b.height(),
                fourcc: format.code as u32,
                modifier: format.modifier.into(),
                stride: b.strides().next().unwrap(),
                offset: b.offsets().next().unwrap(),
            }),
        )?;
        self.buffers.insert(b.clone(), id);
        Ok(id)
    }

    /// The last of a buffer: gone once nothing drawn needs it.
    pub fn forget_buffer(&mut self, b: &WlBuffer) {
        if let Ok(d) = get_dmabuf(b)
            && let Some(id) = self.buffers.remove(d)
        {
            self.renderer.drop_buffer(id);
        }
    }

    /// What a surface has attached, taken in.
    fn take(&mut self, surface: &WlSurface) {
        let (assigned, scale) = with_states(surface, |s| {
            let mut a = s.cached_state.get::<SurfaceAttributes>();
            let a = a.current();
            (a.buffer.take(), a.buffer_scale)
        });
        let Some(assigned) = assigned else { return };
        let id = surface.id();
        self.tally.commits += 1;
        match assigned {
            BufferAssignment::Removed => {
                self.shown.remove(&id);
            }
            BufferAssignment::NewBuffer(buffer) => {
                let before = self.shown.remove(&id);
                let key = self.id();
                let s = scale.max(1) as f32;
                let shown = if let Ok(d) = get_dmabuf(&buffer).cloned() {
                    // Drawn by the client, perhaps not yet by its GPU: the
                    // kernel's own fence says (implicit sync).
                    let from = Instant::now();
                    for fd in d.handles() {
                        let mut p = [rustix::event::PollFd::new(&fd, rustix::event::PollFlags::IN)];
                        let _ = rustix::event::poll(&mut p, Some(&Duration::from_millis(50).try_into().unwrap()));
                    }
                    self.tally.waited += from.elapsed();
                    match self.import(&d) {
                        Ok(b) => {
                            self.renderer.name(key, b, before.as_ref().map(|x| x.key));
                            Shown {
                                key,
                                size: (d.width() as f32 / s, d.height() as f32 / s),
                                opaque: external::opaque(d.format().code as u32),
                                held: Some(buffer),
                                copied: None,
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
                            out.extend_from_slice(unsafe { std::slice::from_raw_parts(ptr.add(at), w * 4) });
                        }
                        out.resize(w * h * 4, 0);
                        (w as u32, h as u32, out, data.format)
                    });
                    buffer.release();
                    let Ok((w, h, data, format)) = got else { return };
                    self.tally.copies += 1;
                    let b = self.id();
                    if let Err(e) = self.renderer.bring(b, external::External::Pixels { width: w, height: h, data }) {
                        log::error!("shm: {e}");
                        return;
                    }
                    self.renderer.name(key, b, before.as_ref().map(|x| x.key));
                    Shown {
                        key,
                        size: (w as f32 / s, h as f32 / s),
                        opaque: matches!(format, smithay::reexports::wayland_server::protocol::wl_shm::Format::Xrgb8888),
                        held: None,
                        copied: Some(b),
                    }
                };
                // The one before: given back when the GPU is done with every
                // frame sent until now.
                if let Some(Shown { held, copied, .. }) = before {
                    if let Some(h) = held {
                        let tx = self.done.clone();
                        self.renderer.when_done(move || {
                            let _ = tx.send((h, None));
                        });
                    }
                    if let Some(c) = copied {
                        self.renderer.drop_buffer(c);
                    }
                }
                self.shown.insert(id, shown);
            }
        }
    }

    /// A surface and all its subsurfaces, committed.
    pub fn committed(&mut self, root: &WlSurface) {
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
            self.take(s);
        }
        let Some(i) = self.wins.iter().position(|w| w.toplevel.wl_surface() == root) else { return };
        let geometry = with_states(root, |s| s.cached_state.get::<SurfaceCachedState>().current().geometry);
        let off = geometry.map_or((0.0, 0.0), |g| (g.loc.x as f32, g.loc.y as f32));
        let frame = self.wins[i].frame;
        let parts: Vec<(f32, f32, f32, f32, u64, bool)> = tree
            .iter()
            .filter_map(|(s, at)| {
                let b = self.shown.get(&s.id())?;
                let to = with_states(s, |st| st.cached_state.get::<ViewportCachedState>().current().dst);
                let size = to.map_or(b.size, |d| (d.w as f32, d.h as f32));
                Some((at.0 - off.0, at.1 - off.1, size.0, size.1, b.key, b.opaque))
            })
            .collect();
        while self.wins[i].images.len() < parts.len() {
            let n = self.scene.create(Kind::Image, Role::None);
            overlay(&mut self.scene, n);
            self.scene.append(frame, n);
            self.wins[i].images.push(n);
        }
        for k in 0..self.wins[i].images.len() {
            let n = self.wins[i].images[k];
            match parts.get(k) {
                Some((x, y, w, h, key, opaque)) => {
                    let s = &mut self.scene;
                    num(s, n, Prop::OffsetX, *x, None);
                    num(s, n, Prop::OffsetY, *y, None);
                    num(s, n, Prop::Width, *w, None);
                    num(s, n, Prop::Height, *h, None);
                    text(s, n, Prop::Src, &format!("genoma:external/{key}/{}", *opaque as u8));
                    let _ = s.set(n, Prop::Present, Value::Bool(true), None);
                }
                None => {
                    let _ = self.scene.set(n, Prop::Present, Value::Bool(false), None);
                }
            }
        }
        if !self.wins[i].mapped && !parts.is_empty() {
            self.wins[i].mapped = true;
            // Born from the cell: its rectangle first, its own on the spring.
            let c = self.cell_rect();
            let s = &mut self.scene;
            num(s, frame, Prop::OffsetX, c[0], None);
            num(s, frame, Prop::OffsetY, c[1], None);
            num(s, frame, Prop::Width, c[2], None);
            num(s, frame, Prop::Height, c[3], None);
            let _ = s.set(frame, Prop::Present, Value::Bool(true), None);
            let surface = root.clone();
            self.arrange();
            self.focus(Some(surface));
            log::info!("mapped, {} parts, {}", parts.len(), if parts[0].5 { "opaque" } else { "with alpha" });
        }
        self.host.redraw();
    }

    /// The window under a point of the screen, and where its surface starts.
    pub fn under(&self, x: f64, y: f64) -> Option<(WlSurface, (f64, f64))> {
        self.wins.iter().rev().filter(|w| w.mapped).find_map(|w| {
            let [wx, wy, ww, wh] = w.target.map(f64::from);
            (x >= wx && y >= wy && x < wx + ww && y < wy + wh).then(|| {
                let root = w.toplevel.wl_surface();
                let g = with_states(root, |s| s.cached_state.get::<SurfaceCachedState>().current().geometry);
                let o = g.map_or((0, 0), |g| (g.loc.x, g.loc.y));
                (root.clone(), (wx - o.0 as f64, wy - o.1 as f64))
            })
        })
    }

    pub fn scene_moving(&self) -> bool {
        self.scene.transitioning()
    }

    /// A frame: the transitions stepped, the one scene drawn, the clients
    /// told they may draw again.
    pub fn frame(&mut self) {
        let from = Instant::now();
        let motion = self.scene.advance(from, 1.0);
        let dirty = self.scene.take_dirty();
        if !dirty && !motion.moving && !self.host.wanted() {
            return;
        }
        let (w, h) = self.size;
        self.scene.layout(Some(w as f32), Some(h as f32));
        let list = self.scene.draw_list(1.0);
        self.host.ask_frame();
        self.renderer.draw(SCREEN, w, h, list, Box::new(|_| {}));
        // Buffers the GPU is done with are heard of between frames too.
        self.renderer.when_done(|| {});
        let time = self.start.elapsed();
        for win in &self.wins {
            let output = self.server.output.clone();
            send_frames_surface_tree(win.toplevel.wl_surface(), &output, time, None, |_, _| Some(output.clone()));
        }
        self.tally.frames += 1;
        self.tally.cpu += from.elapsed();
        if motion.moving {
            self.host.redraw();
        }
        let since = *self.tally.from.get_or_insert(from);
        if from.duration_since(since) > Duration::from_secs(2) {
            let t = std::mem::take(&mut self.tally);
            let s = self.renderer.stats();
            let d = from.duration_since(since).as_secs_f32();
            log::info!(
                "{:.0} frames/s, {:.0} commits/s ({:.0} copied), main thread {:.2} ms a frame, client fence waits {:.2} ms a commit, render thread {:.2} ms, textures {}",
                t.frames as f32 / d,
                t.commits as f32 / d,
                t.copies as f32 / d,
                t.cpu.as_secs_f32() * 1000.0 / t.frames.max(1) as f32,
                t.waited.as_secs_f32() * 1000.0 / t.commits.max(1) as f32,
                s.surfaces.get(&SCREEN).map_or(0.0, |x| x.render_ms),
                self.buffers.len(),
            );
        }
    }
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::new().default_filter_or("info,wgpu_core=warn,wgpu_hal=warn")).init();
    let slow: f64 = std::env::var("PROTO_SLOW").ok().and_then(|s| s.parse().ok()).unwrap_or(1.0);
    let fonts = Arc::new(Mutex::new(FontSystem::new()));
    let renderer = Renderer::spawn(std::env::var("PROTO_PCI").ok(), fonts.clone()).expect("renderer");
    log::info!("{} ({})", renderer.adapter_info().name, renderer.adapter_info().device_pci_bus_id);

    let mut events: EventLoop<'static, App> = EventLoop::try_new().unwrap();
    let display: Display<App> = Display::new().unwrap();
    let host = host::Host::open(events.handle(), &renderer);
    let server = server::Server::start(display, events.handle(), &renderer);

    let mut scene = Scene::new(fonts);
    let s = &mut scene;
    let back = s.create(Kind::Capsule, Role::None);
    overlay(s, back);
    num(s, back, Prop::Radius, 0.0, None);
    col(s, back, Prop::Fill, [0.11, 0.13, 0.20, 1.0]);
    col(s, back, Prop::FillBottom, [0.05, 0.055, 0.08, 1.0]);
    col(s, back, Prop::RimTop, CLEAR);
    col(s, back, Prop::RimBottom, CLEAR);
    let pill = |s: &mut Scene, w: f32, h: f32, words: &str| {
        let n = s.create(Kind::Capsule, Role::None);
        overlay(s, n);
        num(s, n, Prop::Width, w, None);
        num(s, n, Prop::Height, h, None);
        num(s, n, Prop::Radius, h / 2.0, None);
        col(s, n, Prop::RimTop, RIM);
        col(s, n, Prop::RimBottom, LINE);
        text(s, n, Prop::Align, "center");
        text(s, n, Prop::Justify, "center");
        let t = s.create(Kind::Text, Role::None);
        text(s, t, Prop::Text, words);
        text(s, t, Prop::Font, "Spectral");
        num(s, t, Prop::FontSize, 15.0, None);
        col(s, t, Prop::Color, [0.89, 0.89, 0.93, 1.0]);
        s.append(n, t);
        n
    };
    let cell = pill(s, 180.0, 40.0, "a Genoma cell");
    col(s, cell, Prop::Fill, [0.13, 0.145, 0.19, 1.0]);
    let glass = pill(s, 340.0, 110.0, "glass over live windows");
    col(s, glass, Prop::Fill, [0.13, 0.145, 0.19, 0.45]);
    num(s, glass, Prop::BackdropBlur, 22.0, None);

    let (done, finished) = channel::channel::<(WlBuffer, Option<u64>)>();
    events
        .handle()
        .insert_source(finished, |e, _, _| {
            if let channel::Event::Msg((b, _)) = e {
                b.release();
            }
        })
        .unwrap();
    let curve = Curve { x1: 0.2, y1: 0.9, x2: 0.3, y2: 1.0 };
    let mut app = App {
        server,
        host,
        renderer,
        scene,
        shown: HashMap::new(),
        buffers: HashMap::new(),
        wins: Vec::new(),
        cell,
        back,
        glass,
        size: (0, 0),
        next: 0,
        done,
        tally: Tally::default(),
        start: Instant::now(),
        exit: false,
        grow: Timing { duration: 0.0, curve: Curve::LINEAR, delay: 0.0, spring: Some(Spring { stiffness: 180.0 / (slow * slow), damping: 22.0 / slow, mass: 1.0 }) },
        fade: Timing { duration: 0.2 * slow, curve, delay: 0.0, spring: None },
    };
    let _ = app.fade;
    app.order();
    app.resize(1200, 700);

    let mut spawned = Vec::new();
    if let Ok(cmds) = std::env::var("PROTO_SPAWN") {
        for c in cmds.split(';').filter(|c| !c.trim().is_empty()) {
            spawned.extend(std::process::Command::new("sh").arg("-c").arg(format!("exec {c}")).env("WAYLAND_DISPLAY", &app.server.socket).env_remove("DISPLAY").spawn());
        }
    }
    log::info!("clients: WAYLAND_DISPLAY={}", app.server.socket);
    while !app.exit {
        if events.dispatch(Some(Duration::from_millis(100)), &mut app).is_err() {
            break;
        }
        if app.host.ready() {
            app.frame();
        }
        let _ = app.server.handle.flush_clients();
        app.host.flush();
    }
    // Not every client goes by itself when its compositor does.
    for mut c in spawned {
        let _ = c.kill();
        let _ = c.wait();
    }
}
