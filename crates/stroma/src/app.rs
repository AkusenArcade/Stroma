//! The compositor's state, and what it does: windows into the space, the
//! space onto the screen through the monitor's camera, keys into actions.

use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use genoma_core::timing::{Curve, Spring, Timing};
use genoma_render::{Fonts, Renderer};
use genoma_scene::{Kind, NodeId, Role, Scene, Value, schema::Prop};
use smithay::{
    backend::input::{Axis as InputAxis, AxisSource, ButtonState, KeyState},
    desktop::utils::send_frames_surface_tree,
    input::{
        keyboard::{FilterResult, Keysym, ModifiersState, xkb},
        pointer::{AxisFrame, ButtonEvent, MotionEvent},
    },
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::SERIAL_COUNTER,
    wayland::{
        compositor::with_states,
        shell::xdg::{SurfaceCachedState, ToplevelSurface, XdgToplevelSurfaceData},
    },
};
use stroma_config::{Action, Bind, Keeper, mods};
use stroma_ipc::{Answer, Input, Recorded, Reply, Request};
use stroma_space::{MonitorId, Point, Rect, Size, Space, WindowId};

use crate::{SCREEN, backend::Backend, feed::Feed, scene::SceneState, server::Server, surfaces::Surfaces};

struct Win {
    toplevel: ToplevelSurface,
    frame: NodeId,
    images: Vec<NodeId>,
    mapped: bool,
    /// The size last asked of the client.
    asked: Option<(i32, i32)>,
    /// The surfaces its last picture was made of (the root and its
    /// subsurfaces): what it takes with it when it leaves.
    parts: Vec<smithay::reexports::wayland_server::backend::ObjectId>,
}

/// A bind with its key resolved to a keysym for this keymap.
struct Key {
    mods: u8,
    sym: Keysym,
    action: Action,
    when_locked: bool,
}

pub struct App {
    pub server: Server,
    pub backend: Backend,
    pub renderer: Renderer,
    /// The windows.
    pub scene: Scene,
    /// What is under everything: Stroma's own background, until Bioma's
    /// wallpaper covers it.
    ground: Scene,
    /// Lists that surfaces send instead of buffers (`stroma-scene-v1`).
    pub scene_protocol: SceneState,
    /// A layer surface changed what it shows.
    pub layers_dirty: bool,
    /// What layer surfaces drawing their own buffers show.
    pub layer_parts: HashMap<smithay::reexports::wayland_server::backend::ObjectId, Vec<crate::surfaces::Part>>,
    /// The layer surface holding the keyboard because it was pressed or
    /// asked for it (`on_demand`), until a window is chosen or it lets go.
    pub layer_keys: Option<WlSurface>,
    /// Each layer surface's keyboard interactivity as last committed: a
    /// change is what moves the keyboard, not every commit.
    pub layer_wants: HashMap<smithay::reexports::wayland_server::backend::ObjectId, smithay::wayland::shell::wlr_layer::KeyboardInteractivity>,
    pub surfaces: Surfaces,
    pub space: Space,
    pub config: Keeper,
    pub socket_path: std::path::PathBuf,
    /// A draw list another program sends (the scene protocol's trial).
    pub feed: Feed,
    keys: Vec<Key>,
    modes: HashMap<String, Vec<Key>>,
    mode: Option<String>,
    /// Keys whose press was a bind: their release is not the client's.
    suppressed: HashSet<u32>,
    windows: HashMap<WindowId, Win>,
    next_window: WindowId,
    monitor: MonitorId,
    pub size: (u32, u32),
    back: NodeId,
    pointer: (f64, f64),
    /// A floating window moved by hand (Mod and the left button): which,
    /// and where the pointer was.
    dragging: Option<(WindowId, (f64, f64))>,
    /// The windows' frames in the order last given to the scene.
    stacked: Vec<NodeId>,
    pub exit: bool,
    start: Instant,
    /// How long Stroma's own motion takes: the shell's pace once told.
    pub motion: Motion,
    /// Windows mapped and not arranged yet: they grow over `motion.open`.
    opening: HashSet<WindowId>,
    /// Windows leaving the screen: their frame, the pictures it still
    /// shows (kept until then) and when they go.
    closing: Vec<(NodeId, crate::surfaces::Kept, Instant)>,
    /// Frames drawn since the start; at rest this stops counting.
    pub frames: u64,
    /// STROMA_HEADLESS_INTO: headless frames drawn as a terminal draws
    /// them (crate::into).
    into: Option<crate::into::Into>,
    /// For `stats`: frames, render time summed, since when, and the late
    /// frames and wake-ups counted before.
    tally: (u64, f64, Instant, u64, u64),
    /// Frames late since the start (see `Stats::late`).
    pub late: u64,
    /// Times the loop woke for anything but a request on the socket.
    pub wakeups: u64,
    /// The loop's last wake-up was a request on the socket.
    pub asked: bool,
    /// When the last frame started, and whether Stroma's own motion asked
    /// for the next.
    last_frame: Option<(Instant, bool)>,
    /// Where the headless backend hears that a frame is drawn.
    pub rendered_tx: Option<smithay::reexports::calloop::channel::Sender<Instant>>,
    /// The connections reading the event stream.
    pub subscribers: crate::ipc::Subscribers,
    pub popups: crate::popups::Popups,
    pub protocols: crate::protocols::Protocols,
    pub lock: crate::lock::Lock,
    pub effects: crate::effects::Effects,
    pub output_management: crate::output_management::OutputManagement,
    pub cursor: crate::cursor::Cursor,
    pub gamma: crate::gamma::Gamma,
    pub foreign_toplevels: crate::foreign_toplevel::ForeignToplevels,
    pub workspaces: crate::workspaces::Workspaces,
    /// What a locked screen shows under the lock surface: black.
    pub black: Scene,
    black_node: NodeId,
    /// `STROMA_RECORD=<file>`: every input written there as it comes, a
    /// JSON line each, for `stroma msg replay`.
    recorder: Option<(std::fs::File, Instant)>,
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
/// Placed by its own offsets, not by the layout engine.
fn overlay(s: &mut Scene, n: NodeId) {
    let _ = s.set(n, Prop::Overlay, Value::Bool(true), None);
    text(s, n, Prop::Attach, "corner");
}

// Until Bioma sends its scene and theme (phase 5), the frame of a window is
// drawn in Bioma's default palette.
const RIM: [f32; 4] = [0.44, 0.49, 0.66, 1.0];
const LINE: [f32; 4] = [0.24, 0.27, 0.40, 1.0];
const CLEAR: [f32; 4] = [0.0; 4];
/// The frost's Gaussian, physical pixels. A setting, later.
pub(crate) const GLASS: f32 = 18.0;

impl App {
    #[allow(clippy::too_many_arguments)] // the pieces main.rs made, put together once
    pub fn new(
        server: Server,
        backend: Backend,
        renderer: Renderer,
        fonts: Fonts,
        surfaces: Surfaces,
        config: Keeper,
        socket_path: std::path::PathBuf,
        size: (u32, u32),
        protocols: crate::protocols::Protocols,
    ) -> App {
        let c = config.config();
        let mut space = Space::new(stroma_space::Settings { gap: c.layout.gap, column: c.layout.column, room_gap: c.layout.room_gap });
        let axis = c.monitors.first().map_or(stroma_space::Axis::Horizontal, |m| match m.axis {
            stroma_config::Axis::Horizontal => stroma_space::Axis::Horizontal,
            stroma_config::Axis::Vertical => stroma_space::Axis::Vertical,
        });
        let monitor = space.add_monitor(&server.output.name(), Size { w: size.0 as f64, h: size.1 as f64 }, axis);
        let scene = Scene::new(fonts.clone());
        let mut ground = Scene::new(fonts.clone());
        let s = &mut ground;
        let back = s.create(Kind::Capsule, Role::None);
        overlay(s, back);
        num(s, back, Prop::Radius, 0.0, None);
        col(s, back, Prop::Fill, [0.11, 0.13, 0.20, 1.0]);
        col(s, back, Prop::FillBottom, [0.05, 0.055, 0.08, 1.0]);
        col(s, back, Prop::RimTop, CLEAR);
        col(s, back, Prop::RimBottom, CLEAR);
        let root = ground.root();
        ground.set_children(root, &[back]);
        let scene_protocol = SceneState::new(&server.handle, fonts.clone());
        let cursor = crate::cursor::Cursor::new(&c.input.cursor);
        let lock = crate::lock::Lock::new(&server.handle);
        let effects = crate::effects::Effects::new(&server.handle);
        crate::screencopy::global(&server.handle);
        crate::output_management::global(&server.handle);
        crate::gamma::global(&server.handle);
        crate::virtual_pointer::global(&server.handle);
        crate::foreign_toplevel::global(&server.handle);
        crate::workspaces::global(&server.handle);
        let mut black = Scene::new(fonts.clone());
        let black_node = black.create(Kind::Capsule, Role::None);
        overlay(&mut black, black_node);
        num(&mut black, black_node, Prop::Radius, 0.0, None);
        col(&mut black, black_node, Prop::Fill, [0.0, 0.0, 0.0, 1.0]);
        col(&mut black, black_node, Prop::RimTop, CLEAR);
        col(&mut black, black_node, Prop::RimBottom, CLEAR);
        let black_root = black.root();
        black.set_children(black_root, &[black_node]);
        let mut app = App {
            server,
            backend,
            renderer,
            scene,
            ground,
            scene_protocol,
            layers_dirty: false,
            layer_parts: HashMap::new(),
            layer_keys: None,
            layer_wants: HashMap::new(),
            surfaces,
            space,
            config,
            socket_path,
            feed: Feed::new(fonts),
            keys: Vec::new(),
            modes: HashMap::new(),
            mode: None,
            suppressed: HashSet::new(),
            windows: HashMap::new(),
            next_window: 0,
            monitor,
            size: (0, 0),
            back,
            pointer: (0.0, 0.0),
            dragging: None,
            stacked: Vec::new(),
            exit: false,
            start: Instant::now(),
            motion: Motion::default().slowed(),
            opening: HashSet::new(),
            closing: Vec::new(),
            frames: 0,
            into: None,
            tally: (0, 0.0, Instant::now(), 0, 0),
            late: 0,
            wakeups: 0,
            asked: false,
            last_frame: None,
            rendered_tx: None,
            subscribers: Default::default(),
            popups: Default::default(),
            protocols,
            lock,
            effects,
            output_management: Default::default(),
            cursor,
            gamma: Default::default(),
            foreign_toplevels: Default::default(),
            workspaces: Default::default(),
            black,
            black_node,
            recorder: std::env::var_os("STROMA_RECORD").and_then(|p| match std::fs::File::create(&p) {
                Ok(f) => {
                    log::info!("recording input to {}", std::path::Path::new(&p).display());
                    Some((f, Instant::now()))
                }
                Err(e) => {
                    log::error!("STROMA_RECORD: {e}");
                    None
                }
            }),
        };
        app.bind_keys();
        app.apply_numlock();
        app.resize(size.0, size.1);
        app.declare_rooms();
        app
    }

    // Configuration.

    fn resolve(&self, binds: &[Bind]) -> Vec<Key> {
        let mod_key = self.backend.mod_key();
        binds
            .iter()
            .filter_map(|b| {
                let sym = xkb::keysym_from_name(&b.chord.key, xkb::KEYSYM_CASE_INSENSITIVE);
                if sym.raw() == 0 {
                    log::warn!("no key named `{}`", b.chord.key);
                    return None;
                }
                let m = b.chord.mods;
                let m = if m & mods::MOD != 0 { (m & !mods::MOD) | mod_key } else { m };
                Some(Key { mods: m, sym, action: b.action.clone(), when_locked: b.when_locked })
            })
            .collect()
    }

    /// The rooms the config declares, on their monitors. One removed from
    /// the config stays until it is emptied and left.
    fn declare_rooms(&mut self) {
        let name = self.server.output.name();
        let rooms = self.config.config().rooms.clone();
        for d in rooms.iter().filter(|d| d.monitor.as_ref().is_none_or(|m| *m == name)) {
            self.space.declare_room(self.monitor, &d.name);
        }
    }

    /// Num lock as the config says (on by default): set at the start and
    /// after every keymap reload, which loses it (as niri does).
    fn apply_numlock(&mut self) {
        let on = self.config.config().input.keyboard.numlock;
        if let Some(k) = self.server.seat.get_keyboard() {
            let mut m = k.modifier_state();
            if m.num_lock != on {
                m.num_lock = on;
                k.set_modifier_state(m);
            }
        }
    }

    fn bind_keys(&mut self) {
        let c = self.config.config().clone();
        self.keys = self.resolve(&c.keybinds);
        self.modes = c.modes.iter().map(|(n, b)| (n.clone(), self.resolve(b))).collect();
    }

    fn reload_config(&mut self) {
        if let Err(e) = self.config.reload() {
            // Bioma will show this (phase 1); the last good config stays.
            log::error!("config not reloaded: {e}");
            return;
        }
        let c = self.config.config().clone();
        self.space.settings.gap = c.layout.gap;
        self.space.settings.column = c.layout.column;
        self.space.settings.room_gap = c.layout.room_gap;
        if let Some(k) = self.server.seat.get_keyboard()
            && let Err(e) = k.set_xkb_config(self, crate::server::xkb(&c.input.keyboard))
        {
            log::error!("keyboard {}: {e}", c.input.keyboard.layout);
        }
        self.bind_keys();
        self.apply_numlock();
        self.cursor.configure(&c.input.cursor);
        self.declare_rooms();
        self.arrange();
        log::info!("config reloaded");
    }

    // Windows.

    pub fn window_opened(&mut self, toplevel: ToplevelSurface) {
        self.next_window += 1;
        let id = self.next_window;
        let frame = self.new_frame();
        self.windows.insert(id, Win { toplevel, frame, images: Vec::new(), mapped: false, asked: None, parts: Vec::new() });
        self.order();
    }

    /// A window's frame, not shown until its first picture.
    fn new_frame(&mut self) -> NodeId {
        let s = &mut self.scene;
        let frame = s.create(Kind::Capsule, Role::None);
        overlay(s, frame);
        col(s, frame, Prop::Fill, [0.07, 0.075, 0.10, 1.0]);
        col(s, frame, Prop::RimTop, RIM);
        col(s, frame, Prop::RimBottom, LINE);
        num(s, frame, Prop::Radius, 18.0, None);
        // Said, so that leaving fades from it: a value never set is not
        // animated from, it is jumped to.
        num(s, frame, Prop::Opacity, 1.0, None);
        let _ = s.set(frame, Prop::Clip, Value::Bool(true), None);
        let _ = s.set(frame, Prop::Present, Value::Bool(false), None);
        frame
    }

    /// A new window's place, decided at its first commit, when its program,
    /// title, parent and size limits are known: the rules first, then a
    /// dialog or a window of one fixed size floats, the rest is tiled.
    pub fn place_new(&mut self, root: &WlSurface) {
        let Some(id) = self.window_of(root) else { return };
        if self.space.room_of(id).is_some() {
            return;
        }
        let (title, app_id) = self.title_of(root);
        let (mut floating, mut room, mut size) = (None, None, None);
        // The last rule that says a thing wins it.
        for r in self.config.config().rules.iter().rev().filter(|r| r.matches(&app_id, &title)) {
            floating = floating.or(r.floating);
            room = room.or(r.room.clone());
            size = size.or(r.size);
        }
        let parent = self.windows[&id].toplevel.parent().is_some();
        let (min, max) = with_states(root, |s| {
            let mut c = s.cached_state.get::<SurfaceCachedState>();
            let c = c.current();
            (c.min_size, c.max_size)
        });
        let fixed = max.w > 0 && max.h > 0 && min == max;
        let floating = floating.unwrap_or(parent || fixed);
        let room = room.and_then(|n| self.space.room_named(&n));
        self.space.set_active_monitor(self.monitor);
        if floating {
            let size = size.map(|[w, h]| Size { w, h }).or(fixed.then_some(Size { w: max.w as f64, h: max.h as f64 }));
            // Without a size of the rule's, the client chooses: told none.
            let placeholder = size.unwrap_or(Size { w: self.size.0 as f64 * 0.5, h: self.size.1 as f64 * 0.5 });
            match room {
                Some(r) => self.space.open_floating_in(id, r, placeholder),
                None => self.space.open_floating(id, placeholder),
            };
            if let Some(s) = size {
                let win = self.windows.get_mut(&id).expect("found above");
                let asked = (s.w.round() as i32, s.h.round() as i32);
                win.asked = Some(asked);
                win.toplevel.with_pending_state(|st| st.size = Some(asked.into()));
            }
        } else {
            match room {
                Some(r) => self.space.open_in(id, r),
                None => self.space.open(id),
            };
        }
        self.order();
        self.arrange();
    }

    /// A window's title and program, as its client last said ("" for none).
    pub fn title_of(&self, surface: &WlSurface) -> (String, String) {
        with_states(surface, |s| {
            let d = s.data_map.get::<XdgToplevelSurfaceData>()?.lock().ok()?;
            Some((d.title.clone().unwrap_or_default(), d.app_id.clone().unwrap_or_default()))
        })
        .unwrap_or_default()
    }

    /// A window's title or program changed: the list of windows told.
    pub fn retitled(&mut self, surface: &WlSurface) {
        if self.window_of(surface).is_some_and(|id| self.windows[&id].mapped) {
            let (title, app_id) = self.title_of(surface);
            self.list_window(surface, &title, &app_id);
        }
    }

    /// A window brought forward (activation): focused, its room shown.
    pub fn activate(&mut self, surface: &WlSurface) {
        let Some(id) = self.window_of(surface) else { return };
        self.space.focus(id);
        self.layer_keys = None;
        self.focus_keyboard();
        self.arrange();
    }

    /// Where a window's geometry has its corner on the screen, as last
    /// drawn (its frame may be moving).
    pub fn window_origin(&self, root: &WlSurface) -> Option<(f64, f64)> {
        let w = &self.windows[&self.window_of(root)?];
        let e = self.scene.extent(w.frame)?;
        Some((e[0] as f64, e[1] as f64))
    }

    /// Where a window's geometry will have its corner on the screen once
    /// its frame has arrived: where the layout puts it.
    pub fn window_home(&self, root: &WlSurface) -> Option<(f64, f64)> {
        let id = self.window_of(root)?;
        let view = self.view();
        let r = self.space.arrange().into_iter().find(|p| p.window == id)?.rect;
        Some(((r.x - view.x).round(), (r.y - view.y).round()))
    }

    fn window_of(&self, surface: &WlSurface) -> Option<WindowId> {
        self.windows.iter().find(|(_, w)| w.toplevel.wl_surface() == surface).map(|(id, _)| *id)
    }

    pub fn window_closed(&mut self, surface: &WlSurface) {
        let Some(id) = self.window_of(surface) else { return };
        let w = self.windows.remove(&id).expect("found above");
        self.unlist_window(surface);
        self.opening.remove(&id);
        self.space.close(id);
        if !w.mapped {
            // Already left, at its unmapping, or never shown.
            self.scene.remove(w.frame);
            self.surfaces.forget_surface(&self.renderer, surface);
            self.order();
            self.focus_keyboard();
            self.arrange();
            return;
        }
        self.leave(w.frame, &w.parts);
        self.surfaces.forget_surface(&self.renderer, surface);
        self.order();
        self.focus_keyboard();
        self.arrange();
    }

    /// A mapped window's client took its picture away (unmapped it): it
    /// leaves as a closed one does, and a frame of its own waits for it to
    /// be shown again.
    fn window_unmapped(&mut self, id: WindowId, root: &WlSurface) {
        let frame = self.new_frame();
        let Some(w) = self.windows.get_mut(&id) else { return };
        let (old, parts) = (std::mem::replace(&mut w.frame, frame), std::mem::take(&mut w.parts));
        w.images.clear();
        w.mapped = false;
        w.asked = None;
        self.unlist_window(root);
        self.opening.remove(&id);
        self.space.close(id);
        self.leave(old, &parts);
        self.order();
        self.focus_keyboard();
        self.arrange();
    }

    /// A window's frame leaving: the opening the other way, back into the
    /// pointer as its content fades, over the closing time. The pictures it
    /// shows are kept until it has gone (`sweep_closing`).
    fn leave(&mut self, frame: NodeId, parts: &[smithay::reexports::wayland_server::backend::ObjectId]) {
        let kept = self.surfaces.detach(parts);
        let close = self.motion.close;
        let (x, y) = (self.pointer.0 as f32, self.pointer.1 as f32);
        let s = &mut self.scene;
        num(s, frame, Prop::OffsetX, x - 20.0, Some(close));
        num(s, frame, Prop::OffsetY, y - 14.0, Some(close));
        num(s, frame, Prop::Width, 40.0, Some(close));
        num(s, frame, Prop::Height, 28.0, Some(close));
        num(s, frame, Prop::Opacity, 0.0, Some(close));
        // A spring has no duration: it is given the time a critically damped
        // one takes to come within a pixel in a thousand.
        let lasts = close.spring.map_or(close.duration, |sp| 9.2 / (sp.stiffness / sp.mass.max(1e-3)).sqrt());
        self.closing.push((frame, kept, Instant::now() + Duration::from_secs_f64(lasts + close.delay)));
    }

    /// The closed windows whose content has left, let go.
    fn sweep_closing(&mut self, now: Instant) {
        // A frame's last step lands at its end, give or take a timer's slack.
        let slack = Duration::from_millis(4);
        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.closing).into_iter().partition(|(_, _, until)| now + slack >= *until);
        self.closing = kept;
        if gone.is_empty() {
            return;
        }
        for (frame, kept, _) in gone {
            self.scene.remove(frame);
            self.surfaces.release(&self.renderer, kept);
        }
        self.order();
    }

    /// The scene's order: the windows, oldest first.
    fn order(&mut self) {
        let root = self.scene.root();
        let floating: Vec<WindowId> = self.space.arrange().into_iter().filter(|p| p.floating).map(|p| p.window).collect();
        let mut ids: Vec<_> = self.windows.keys().copied().filter(|id| !floating.contains(id)).collect();
        ids.sort_unstable();
        // The tiles, oldest first, then the floating windows as stacked,
        // then what is still leaving, over all of them.
        ids.extend(floating.iter().filter(|id| self.windows.contains_key(id)));
        let mut all: Vec<NodeId> = ids.iter().map(|id| self.windows[id].frame).collect();
        all.extend(self.closing.iter().map(|(f, _, _)| *f));
        if all != self.stacked {
            self.scene.set_children(root, &all);
            self.stacked = all;
        }
    }

    pub fn committed(&mut self, root: &WlSurface) {
        let Some(id) = self.window_of(root) else {
            // A layer surface or a popup: drawn in phase 1.
            return;
        };
        let geometry = with_states(root, |s| s.cached_state.get::<SurfaceCachedState>().current().geometry);
        let off = geometry.map_or((0.0, 0.0), |g| (g.loc.x as f32, g.loc.y as f32));
        let parts = self.surfaces.committed(&self.renderer, root, off);
        log::trace!("window {id}: commit, {} parts", parts.len());
        if parts.is_empty() && self.windows[&id].mapped {
            self.window_unmapped(id, root);
            return;
        }
        let win = self.windows.get_mut(&id).expect("found above");
        if !parts.is_empty() {
            win.parts = parts.iter().map(|p| p.surface.clone()).collect();
        }
        while win.images.len() < parts.len() {
            let n = self.scene.create(Kind::Image, Role::None);
            overlay(&mut self.scene, n);
            self.scene.append(win.frame, n);
            win.images.push(n);
        }
        for (k, n) in win.images.iter().enumerate() {
            let s = &mut self.scene;
            match parts.get(k) {
                Some(p) => {
                    num(s, *n, Prop::OffsetX, p.at.0, None);
                    num(s, *n, Prop::OffsetY, p.at.1, None);
                    num(s, *n, Prop::Width, p.size.0, None);
                    num(s, *n, Prop::Height, p.size.1, None);
                    text(s, *n, Prop::Src, &format!("genoma:external/{}/{}", p.key, p.opaque as u8));
                    let _ = s.set(*n, Prop::Present, Value::Bool(true), None);
                }
                None => {
                    let _ = s.set(*n, Prop::Present, Value::Bool(false), None);
                }
            }
        }
        // A floating window is the size its client drew it.
        if self.space.is_floating(id) && !parts.is_empty() {
            let (w, h) = geometry.map_or_else(
                || parts.iter().fold((0.0f32, 0.0f32), |a, p| (a.0.max(p.at.0 + p.size.0), a.1.max(p.at.1 + p.size.1))),
                |g| (g.size.w as f32, g.size.h as f32),
            );
            let size = Size { w: w as f64, h: h as f64 };
            if !self.windows[&id].mapped {
                self.space.recentre_floating(id, size);
            } else {
                self.space.resize_floating(id, size);
            }
            self.arrange();
        }
        let win = self.windows.get_mut(&id).expect("found above");
        if !win.mapped && !parts.is_empty() {
            win.mapped = true;
            let (title, app_id) = self.title_of(root);
            self.list_window(root, &title, &app_id);
            let win = self.windows.get_mut(&id).expect("found above");
            self.opening.insert(id);
            // Nothing appears from nowhere: it grows from the pointer.
            let f = win.frame;
            let (x, y) = (self.pointer.0 as f32, self.pointer.1 as f32);
            let s = &mut self.scene;
            num(s, f, Prop::OffsetX, x - 20.0, None);
            num(s, f, Prop::OffsetY, y - 14.0, None);
            num(s, f, Prop::Width, 40.0, None);
            num(s, f, Prop::Height, 28.0, None);
            let _ = s.set(f, Prop::Present, Value::Bool(true), None);
            self.arrange();
            // A window that opens is where the keys go.
            self.layer_keys = None;
            self.focus_keyboard();
        }
        self.backend.redraw();
    }

    /// Where the camera of the monitor looks from: its top left corner on
    /// the plane.
    fn view(&self) -> Point {
        let c = self.space.camera(self.monitor).map_or(Point::default(), |c| c.centre);
        Point { x: c.x - self.size.0 as f64 / 2.0, y: c.y - self.size.1 as f64 / 2.0 }
    }

    /// Every window to where the space puts it, seen through the camera.
    pub fn arrange(&mut self) {
        let view = self.view();
        // Dragged by hand, a window follows the pointer at once.
        let timing = if self.dragging.is_some() { None } else { Some(self.motion.moving) };
        for p in self.space.arrange() {
            let Some(win) = self.windows.get_mut(&p.window) else { continue };
            let r = p.rect;
            let size = (r.w.round() as i32, r.h.round() as i32);
            // A floating window's size is its client's.
            if !p.floating && win.asked != Some(size) {
                win.asked = Some(size);
                win.toplevel.with_pending_state(|s| s.size = Some(size.into()));
                if win.toplevel.is_initial_configure_sent() {
                    win.toplevel.send_pending_configure();
                }
            }
            if win.mapped {
                // A new window grows over the opening time, the others make
                // room over the moving time.
                let g = if self.opening.remove(&p.window) { Some(self.motion.open) } else { timing };
                let f = win.frame;
                let s = &mut self.scene;
                num(s, f, Prop::OffsetX, (r.x - view.x).round() as f32, g);
                num(s, f, Prop::OffsetY, (r.y - view.y).round() as f32, g);
                num(s, f, Prop::Width, r.w.round() as f32, g);
                num(s, f, Prop::Height, r.h.round() as f32, g);
            }
        }
        self.order();
        self.backend.redraw();
    }

    pub fn resize(&mut self, w: u32, h: u32) {
        if (w, h) == self.size {
            return;
        }
        self.size = (w, h);
        self.server.set_size(w, h);
        self.space.set_monitor_size(self.monitor, Size { w: w as f64, h: h as f64 });
        num(&mut self.ground, self.back, Prop::Width, w as f32, None);
        num(&mut self.ground, self.back, Prop::Height, h as f32, None);
        self.ground.layout(Some(w as f32), Some(h as f32));
        num(&mut self.black, self.black_node, Prop::Width, w as f32, None);
        num(&mut self.black, self.black_node, Prop::Height, h as f32, None);
        self.black.layout(Some(w as f32), Some(h as f32));
        self.resize_lock();
        self.outputs_changed();
        crate::layers::arrange(&self.server.output);
        self.work_area();
        self.arrange();
    }

    pub fn monitor_id(&self) -> MonitorId {
        self.monitor
    }

    /// The keyboard back where it belongs (the session unlocked).
    pub fn refocus(&mut self) {
        self.focus_keyboard();
    }

    /// The keyboard where it belongs: locked, to the lock surface and
    /// nowhere else; else to a layer surface over the windows that keeps it
    /// (`exclusive`), else to the one that took it (`layer_keys`), else to
    /// the space's focused window.
    pub(crate) fn focus_keyboard(&mut self) {
        if self.lock.is_locked() {
            let surface = self.lock.surface().cloned();
            if let Some(k) = self.server.seat.get_keyboard() {
                k.set_focus(self, surface, SERIAL_COUNTER.next_serial());
            }
            return;
        }
        let surface = crate::layers::keeping_keys(&self.server.output)
            .or_else(|| self.layer_keys.clone())
            .or_else(|| self.space.focused().and_then(|id| self.windows.get(&id)).map(|w| w.toplevel.wl_surface().clone()));
        if let Some(k) = self.server.seat.get_keyboard() {
            k.set_focus(self, surface, SERIAL_COUNTER.next_serial());
        }
    }

    // Input.

    /// An input event, from the backend's devices or from the socket (a
    /// test, a replay): recorded if asked, then taken as a device's.
    pub fn input(&mut self, input: Input) {
        self.active();
        if let Some((file, t0)) = &mut self.recorder {
            use std::io::Write;
            let line = serde_json::to_string(&Recorded { at_ms: t0.elapsed().as_millis() as u64, input }).unwrap_or_default();
            if let Err(e) = writeln!(file, "{line}") {
                log::error!("recording: {e}");
                self.recorder = None;
            }
        }
        let time = self.start.elapsed().as_millis() as u32;
        match input {
            Input::Motion { x, y } => self.pointer_moved(x, y, time),
            Input::Button { button, pressed } => {
                let (x, y) = self.pointer;
                self.pointer_button(x, y, button, pressed, time);
            }
            Input::Key { code, pressed } => self.key(code, pressed, time),
            Input::Axis { dy, steps } => self.pointer_axis(dy, steps, time),
        }
    }

    /// Whether the modifier Stroma's binds call Mod is held.
    fn mod_held(&self) -> bool {
        let Some(k) = self.server.seat.get_keyboard() else { return false };
        let m = k.modifier_state();
        if self.backend.mod_key() == mods::ALT { m.alt } else { m.logo }
    }

    /// Where the pointer is on the screen.
    pub fn pointer_position(&self) -> (f64, f64) {
        self.pointer
    }

    pub fn key(&mut self, code: u32, pressed: bool, time: u32) {
        let Some(k) = self.server.seat.get_keyboard() else { return };
        let state = if pressed { KeyState::Pressed } else { KeyState::Released };
        if !pressed && self.suppressed.remove(&code) {
            // Its press was a bind; the release only updates the keymap.
            k.input::<(), _>(self, (code + 8).into(), state, SERIAL_COUNTER.next_serial(), time, |_, _, _| FilterResult::Intercept(()));
            return;
        }
        let tty = matches!(self.backend, Backend::Tty(_));
        let took = k.input(self, (code + 8).into(), state, SERIAL_COUNTER.next_serial(), time, |app, m, h| {
            if !pressed {
                return FilterResult::Forward;
            }
            // On a terminal, before any bind and locked or not: the
            // terminals are switched (xkb makes Ctrl+Alt+Fn these keysyms),
            // and Ctrl+Alt+Backspace always ends Stroma.
            if tty {
                let vt = h.modified_sym().raw();
                if (Keysym::XF86_Switch_VT_1.raw()..=Keysym::XF86_Switch_VT_12.raw()).contains(&vt) {
                    return FilterResult::Intercept(Took::Terminal((vt - Keysym::XF86_Switch_VT_1.raw() + 1) as i32));
                }
                if m.ctrl && m.alt && h.raw_latin_sym_or_raw_current_sym() == Some(Keysym::BackSpace) {
                    return FilterResult::Intercept(Took::End);
                }
            }
            let Some(sym) = h.raw_latin_sym_or_raw_current_sym() else { return FilterResult::Forward };
            match app.bound(m, sym) {
                Some(a) => FilterResult::Intercept(Took::Bind(a)),
                None => FilterResult::Forward,
            }
        });
        if let Some(t) = took {
            self.suppressed.insert(code);
            match t {
                Took::Bind(a) => self.run(a),
                Took::Terminal(n) => {
                    if let Backend::Tty(t) = &mut self.backend {
                        t.change_vt(n);
                    }
                }
                Took::End => {
                    log::info!("Ctrl+Alt+Backspace: ending");
                    self.exit = true;
                }
            }
        }
    }

    /// The action a chord is bound to: in a mode, that mode's keys only, and
    /// Escape leaves it.
    fn bound(&self, m: &ModifiersState, sym: Keysym) -> Option<Action> {
        let held = (m.shift as u8 * mods::SHIFT) | (m.ctrl as u8 * mods::CTRL) | (m.alt as u8 * mods::ALT) | (m.logo as u8 * mods::SUPER);
        // Locked, only the binds said to run then (volume, brightness):
        // every other key is the lock surface's alone.
        let locked = self.lock.is_locked();
        if self.shortcuts_inhibited() && !locked {
            return None;
        }
        let find = |keys: &[Key]| keys.iter().find(|k| k.mods == held && k.sym == sym && (k.when_locked || !locked)).map(|k| k.action.clone());
        if locked {
            return find(&self.keys);
        }
        match &self.mode {
            Some(name) => find(self.modes.get(name).map_or(&[][..], |v| v)).or_else(|| (sym == Keysym::Escape).then_some(Action::LeaveMode)),
            None => find(&self.keys),
        }
    }

    pub fn pointer_moved(&mut self, x: f64, y: f64, time: u32) {
        use smithay::wayland::shell::wlr_layer::Layer;
        let from = std::mem::replace(&mut self.pointer, (x, y));
        if let Some((id, _)) = self.dragging {
            self.space.move_floating(id, Point { x: x - from.0, y: y - from.1 });
            self.arrange();
            return;
        }
        // The pointer is Stroma's to draw: it moved, a frame shows it.
        if !matches!(self.cursor.status, smithay::input::pointer::CursorImageStatus::Hidden) {
            self.layers_dirty = true;
            self.backend.redraw();
        }
        self.space.set_active_monitor(self.monitor);
        // Over the windows: overlay and top layers; then the windows; then
        // what is under them.
        if self.lock.is_locked() {
            let target = self.lock.surface().cloned().map(|s| (s, (0.0, 0.0).into()));
            if let Some(p) = self.server.seat.get_pointer() {
                p.motion(self, target, &MotionEvent { location: (x, y).into(), serial: SERIAL_COUNTER.next_serial(), time });
                p.frame(self);
            }
            return;
        }
        let output = self.server.output.clone();
        let popup = self.popup_under(x, y);
        let target = match popup.or_else(|| crate::layers::under(&output, x, y, &[Layer::Overlay, Layer::Top]).map(|(s, at, _)| (s, at))) {
            Some((surface, at)) => Some((surface, at)),
            None => {
                let under = self.under(x, y);
                if self.config.config().input.focus_follows_mouse
                    && let Some((id, _)) = &under
                    && self.space.focused() != Some(*id)
                {
                    self.space.focus(*id);
                    self.focus_keyboard();
                    self.arrange();
                }
                under
                    .map(|(id, at)| (self.windows[&id].toplevel.wl_surface().clone(), at))
                    .or_else(|| crate::layers::under(&output, x, y, &[Layer::Bottom, Layer::Background]).map(|(s, at, _)| (s, at)))
            }
        };
        let target: Option<(WlSurface, smithay::utils::Point<f64, smithay::utils::Logical>)> = target.map(|(s, at)| (s, at.into()));
        log::debug!("pointer at {x:.0},{y:.0} over {:?}", target.as_ref().map(|t: &(WlSurface, smithay::utils::Point<f64, smithay::utils::Logical>)| smithay::reexports::wayland_server::Resource::id(&t.0)));
        if let Some(p) = self.server.seat.get_pointer() {
            p.motion(self, target, &MotionEvent { location: (x, y).into(), serial: SERIAL_COUNTER.next_serial(), time });
            p.frame(self);
        }
    }

    pub fn pointer_button(&mut self, x: f64, y: f64, button: u32, pressed: bool, time: u32) {
        use smithay::wayland::shell::wlr_layer::Layer;
        // Mod and the left button move a floating window; the client hears
        // neither the press nor the release.
        const BTN_LEFT: u32 = 0x110;
        if button == BTN_LEFT && !self.lock.is_locked() {
            if !pressed && self.dragging.take().is_some() {
                self.arrange();
                return;
            }
            if pressed
                && self.mod_held()
                && let Some((id, _)) = self.under(x, y)
                && self.space.is_floating(id)
            {
                self.dragging = Some((id, (x, y)));
                self.space.focus(id);
                self.layer_keys = None;
                self.focus_keyboard();
                self.arrange();
                return;
            }
        }
        if pressed && !self.lock.is_locked() && self.popup_under(x, y).is_none() {
            let output = self.server.output.clone();
            match crate::layers::under(&output, x, y, &[Layer::Overlay, Layer::Top]) {
                // A layer surface that takes the keyboard (a launcher, a
                // cell with a field) gets it when pressed.
                Some((surface, _, true)) => {
                    self.layer_keys = Some(surface);
                    self.focus_keyboard();
                }
                Some(_) => {}
                None => {
                    if let Some((id, _)) = self.under(x, y) {
                        self.space.focus(id);
                        self.layer_keys = None;
                        self.focus_keyboard();
                        self.arrange();
                    }
                }
            }
        }
        if let Some(p) = self.server.seat.get_pointer() {
            let state = if pressed { ButtonState::Pressed } else { ButtonState::Released };
            p.button(self, &ButtonEvent { serial: SERIAL_COUNTER.next_serial(), time, button, state });
            p.frame(self);
        }
    }

    pub fn pointer_axis(&mut self, dy: f64, steps: i32, time: u32) {
        if let Some(p) = self.server.seat.get_pointer() {
            let mut f = AxisFrame::new(time).source(AxisSource::Wheel).value(InputAxis::Vertical, dy);
            if steps != 0 {
                f = f.v120(InputAxis::Vertical, steps);
            }
            p.axis(self, f);
            p.frame(self);
        }
    }

    /// The window under a point of the screen, and where its surface's
    /// corner is on the screen.
    fn under(&self, x: f64, y: f64) -> Option<(WindowId, (f64, f64))> {
        let view = self.view();
        let p = Point { x: x + view.x, y: y + view.y };
        let id = self.space.window_at(p)?;
        let rect = self.space.arrange().into_iter().find(|w| w.window == id)?.rect;
        let win = self.windows.get(&id).filter(|w| w.mapped)?;
        let g = with_states(win.toplevel.wl_surface(), |s| s.cached_state.get::<SurfaceCachedState>().current().geometry);
        let o = g.map_or((0, 0), |g| (g.loc.x, g.loc.y));
        Some((id, (rect.x - view.x - o.0 as f64, rect.y - view.y - o.1 as f64)))
    }

    // Actions.

    pub fn run(&mut self, action: Action) {
        log::debug!("{action}");
        let before = self.space.focused();
        // What moves the focus from the keyboard brings the pointer along.
        let warps = matches!(
            action,
            Action::FocusColumn(_) | Action::MoveColumn(_) | Action::SwitchRoom(_) | Action::SendToRoom(_) | Action::FocusWindow(_) | Action::ShowRoom(_) | Action::Undo | Action::CenterColumn
        );
        match action {
            Action::Spawn(cmd) => self.spawn(&cmd),
            Action::Quit => self.exit = true,
            Action::CloseWindow(which) => {
                for id in which.map_or_else(|| self.space.targets(), |id| vec![id]) {
                    if let Some(w) = self.windows.get(&id) {
                        w.toplevel.send_close();
                    }
                }
            }
            Action::FocusWindow(id) => {
                if self.windows.contains_key(&id) {
                    self.space.focus(id);
                }
            }
            Action::ShowRoom(id) => self.space.show_room(stroma_space::RoomId(id)),
            Action::CenterColumn => self.space.center_column(),
            Action::ToggleFloating => {
                let placed = self.space.arrange();
                for id in self.space.targets() {
                    // Floating, it keeps its size, up to most of the screen.
                    let r = placed.iter().find(|p| p.window == id).map_or(Rect::default(), |p| p.rect);
                    let size = Size { w: r.w.min(self.size.0 as f64 * 0.8), h: r.h.min(self.size.1 as f64 * 0.8) };
                    self.space.toggle_floating(id, size);
                    if let Some(w) = self.windows.get_mut(&id) {
                        w.asked = None;
                    }
                }
            }
            // Nested and headless there are no monitors of Stroma's own to
            // power: the screens come in phase 2.
            Action::PowerMonitors(on) => log::info!("power-monitors {}: no monitors of Stroma's own yet", if on { "on" } else { "off" }),
            Action::SwitchLayout(to) => {
                if let Some(k) = self.server.seat.get_keyboard() {
                    k.with_xkb_state(self, |mut c| match to.as_str() {
                        "next" => c.cycle_next_layout(),
                        "prev" => c.cycle_prev_layout(),
                        n => c.set_layout(smithay::input::keyboard::Layout(n.parse().unwrap_or(0))),
                    });
                }
            }
            Action::FocusColumn(by) => self.space.focus_column(by as isize),
            Action::MoveColumn(by) => self.space.move_column(by as isize),
            Action::SwitchRoom(by) => self.space.switch_room(self.monitor, by as isize),
            Action::SendToRoom(by) => self.space.send_to_room(by as isize),
            Action::Undo => {
                self.space.undo();
            }
            Action::ToggleSelected => {
                if let Some(w) = self.space.focused() {
                    let on = !self.space.selection().contains(&w);
                    self.space.select(w, on);
                }
            }
            Action::ClearSelection => self.space.clear_selection(),
            Action::EnterMode(name) => {
                if self.modes.contains_key(&name) {
                    self.mode = Some(name);
                } else {
                    log::warn!("no mode `{name}`");
                }
            }
            Action::LeaveMode => self.mode = None,
            Action::ReloadConfig => self.reload_config(),
        }
        // A window chosen from the keyboard takes the keys from a layer
        // surface that had them.
        if self.space.focused() != before {
            self.layer_keys = None;
        }
        self.focus_keyboard();
        self.arrange();
        if warps && self.config.config().input.warp && self.space.focused() != before {
            self.warp_to_focus();
        }
    }

    /// The pointer to the middle of the focused window, where the layout
    /// puts it, unless it is on it already.
    fn warp_to_focus(&mut self) {
        let Some(id) = self.space.focused() else { return };
        let view = self.view();
        let Some(r) = self.space.arrange().into_iter().find(|p| p.window == id).map(|p| p.rect) else { return };
        let (x, y) = (self.pointer.0 + view.x, self.pointer.1 + view.y);
        if r.contains(Point { x, y }) {
            return;
        }
        let c = r.centre();
        let time = self.start.elapsed().as_millis() as u32;
        self.pointer_moved((c.x - view.x).round(), (c.y - view.y).round(), time);
    }

    pub fn spawn(&self, cmd: &str) {
        use std::os::unix::process::CommandExt;
        // `sh` puts the program in the background and goes at once: the
        // program is nobody's child here, and nothing is left to reap.
        let mut command = std::process::Command::new("sh");
        // Stroma blocks SIGTERM and SIGINT to take them on its loop; a mask
        // is inherited across exec, and with it every program it started
        // would ignore SIGTERM (a `kill`, the session's end). So the child
        // starts with none blocked.
        // SAFETY: only pthread_sigmask, which is async-signal-safe, runs
        // between fork and exec.
        unsafe {
            command.pre_exec(|| {
                let mut none: libc::sigset_t = std::mem::zeroed();
                libc::sigemptyset(&mut none);
                libc::pthread_sigmask(libc::SIG_SETMASK, &none, std::ptr::null_mut());
                Ok(())
            });
        }
        let child = command
            .arg("-c")
            .arg(format!("{cmd} &"))
            .env("WAYLAND_DISPLAY", &self.server.socket)
            .env(stroma_ipc::SOCKET_ENV, &self.socket_path)
            .env(stroma_ipc::CONFIG_ENV, self.config.path())
            .env("XDG_CURRENT_DESKTOP", "Stroma")
            .env("XDG_SESSION_DESKTOP", "Stroma")
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_SOCKET")
            // Nested, the compositor around is not this one's programs'.
            .env_remove("NIRI_SOCKET")
            .env_remove("HYPRLAND_INSTANCE_SIGNATURE")
            .env_remove("UMBRIEL_SOCKET")
            .env_remove("SWAYSOCK")
            .spawn();
        match child {
            Ok(mut c) => {
                let _ = c.wait();
            }
            Err(e) => log::error!("spawn {cmd}: {e}"),
        }
    }

    pub fn answer(&mut self, request: Request) -> Answer {
        match request {
            Request::Version => Ok(Reply::Version(env!("CARGO_PKG_VERSION").to_owned())),
            Request::Windows => Ok(Reply::Windows(self.window_records())),
            Request::Monitors => Ok(Reply::Monitors(
                self.space
                    .monitors()
                    .iter()
                    .map(|m| stroma_ipc::Monitor {
                        name: m.name.clone(),
                        size: [m.size.w, m.size.h],
                        rooms: m.rooms().iter().map(|r| r.0).collect(),
                        active_room: self.space.active_room(m.id).map_or(0, |r| r.0),
                    })
                    .collect(),
            )),
            // Taken by the socket before it gets here.
            Request::EventStream => Err("an event stream is opened on a connection of its own".into()),
            Request::Frames => Ok(Reply::Frames(self.frames)),
            Request::Stats => {
                let s = self.renderer.stats();
                let (frames, render, since, late, wakeups) = std::mem::replace(&mut self.tally, (0, 0.0, Instant::now(), self.late, self.wakeups));
                Ok(Reply::Stats(stroma_ipc::Stats {
                    frames,
                    seconds: since.elapsed().as_secs_f64(),
                    render_ms: render / frames.max(1) as f64,
                    late: self.late - late,
                    wakeups: self.wakeups - wakeups,
                    textures: s.textures,
                    texture_bytes: s.texture_bytes,
                }))
            }
            Request::Screenshot(path) => self.screenshot(&path).map(|_| Reply::Done),
            Request::Action(a) => {
                self.run(a);
                Ok(Reply::Done)
            }
            Request::Input(i) => {
                self.input(i);
                Ok(Reply::Done)
            }
        }
    }

    // What the socket tells.

    /// Every window, as `windows` and the event stream tell it.
    pub fn window_records(&self) -> Vec<stroma_ipc::Window> {
        let focused = self.space.focused();
        let selection = self.space.selection();
        self.space
            .arrange()
            .into_iter()
            .filter_map(|p| {
                let w = self.windows.get(&p.window)?;
                let surface = w.toplevel.wl_surface();
                let (app_id, title) = with_states(surface, |s| {
                    let d = s.data_map.get::<XdgToplevelSurfaceData>()?.lock().ok()?;
                    Some((d.app_id.clone(), d.title.clone()))
                })
                .unwrap_or_default();
                let pid = self.server.handle.get_client(smithay::reexports::wayland_server::Resource::id(surface)).ok().and_then(|c| c.get_credentials(&self.server.handle).ok()).map(|c| c.pid);
                let room = self.space.room_rect(p.room).unwrap_or_default();
                let spot = self.space.place(p.window).map(|pl| pl.spot);
                let Rect { x, y, w: width, h } = p.rect;
                Some(stroma_ipc::Window {
                    id: p.window,
                    app_id,
                    title,
                    room: p.room.0,
                    focused: focused == Some(p.window),
                    selected: selection.contains(&p.window),
                    rect: [x, y, width, h],
                    place: [x - room.x, y - room.y, width, h],
                    column: spot.map_or(0, |s| s.column + 1),
                    row: spot.map_or(0, |s| s.row + 1),
                    pid,
                    floating: p.floating,
                    urgent: false,
                })
            })
            .collect()
    }

    /// Every room, monitor by monitor, in their lines' order.
    pub fn room_records(&self) -> Vec<stroma_ipc::Room> {
        let active = self.space.active_monitor();
        self.space
            .monitors()
            .iter()
            .flat_map(|m| {
                m.rooms().iter().enumerate().filter_map(move |(i, id)| {
                    let room = self.space.room(*id)?;
                    let shown = m.shown() == Some(*id);
                    Some(stroma_ipc::Room {
                        id: id.0,
                        index: i + 1,
                        name: room.name.clone(),
                        monitor: m.name.clone(),
                        shown,
                        focused: shown && active == Some(m.id),
                        vacant: room.is_vacant(),
                        urgent: false,
                        focused_window: self.space.room_focus(*id),
                    })
                })
            })
            .collect()
    }

    /// The window holding the keyboard, if a window does.
    pub fn keyboard_window(&self) -> Option<u64> {
        let surface = self.server.seat.get_keyboard()?.current_focus()?;
        self.window_of(&surface)
    }

    pub fn keyboard_record(&mut self) -> stroma_ipc::Keyboard {
        let Some(k) = self.server.seat.get_keyboard() else { return stroma_ipc::Keyboard { layouts: Vec::new(), current: 0 } };
        k.with_xkb_state(self, |c| {
            let xkb = c.xkb().lock().unwrap();
            stroma_ipc::Keyboard { layouts: xkb.layouts().map(|l| xkb.layout_name(l).to_owned()).collect(), current: xkb.active_layout().0 as usize }
        })
    }

    /// Stroma's own scene, then what the feed sends over it: under each of
    /// its glass shapes Stroma's windows frosted, in this same frame.
    /// `cursor`: with the pointer drawn over it (frames, and captures that
    /// ask for it; not screenshots for tests).
    pub fn composed(&mut self, cursor: bool) -> genoma_render::DrawList {
        use smithay::wayland::shell::wlr_layer::Layer;
        let (w, h) = self.size;
        self.forget_popup_places();
        if self.lock.is_locked() {
            let mut list = self.locked_frame();
            if cursor {
                self.draw_cursor(&mut list);
            }
            self.draw_gamma(&mut list);
            return list;
        }
        let mut list = self.ground.draw_list(1.0);
        self.draw_layers(&mut list, &[Layer::Background, Layer::Bottom]);
        self.scene.layout(Some(w as f32), Some(h as f32));
        list.split();
        list.append(self.scene.draw_list(1.0));
        // The windows' popups over every window, under the top layers.
        let roots: Vec<WlSurface> = self.windows.values().filter(|w| w.mapped).map(|w| w.toplevel.wl_surface().clone()).collect();
        for root in &roots {
            self.draw_popups(&mut list, root, None);
        }
        self.draw_layers(&mut list, &[Layer::Top, Layer::Overlay]);
        if let Some(fed) = &self.feed.list {
            let [x, y] = self.feed.at;
            for (n, b) in self.feed.blurs.iter().enumerate() {
                crate::feed::backdrop(&mut list, [w as f32, h as f32], [b[0] + x, b[1] + y, b[2], b[3]], b[4], GLASS, genoma_render::Image::NO_FILTER, 0xfeed_0000 | n as u64);
            }
            list.split();
            log::debug!("fed: {} rects, {} texts, {} images, {} fields, {} breaks", fed.rects.len(), fed.texts.len(), fed.images.len(), fed.fields.len(), fed.breaks.len());
            // `shifted` takes away: the list's corner goes to (x, y).
            list.append(fed.clone().shifted(-x, -y));
            log::debug!("composed: {} rects, {} texts, {} images, {} groups, {} layers", list.rects.len(), list.texts.len(), list.images.len(), list.groups.len(), list.layers().count());
        }
        if cursor {
            self.draw_cursor(&mut list);
        }
        self.draw_gamma(&mut list);
        list
    }

    /// The headless backend's frame started at `started` is drawn.
    pub fn rendered(&mut self, started: Instant) {
        // The first frame makes the pipelines: a cost paid once, not late.
        if let Backend::Headless(h) = &mut self.backend
            && h.rendered(started)
            && self.frames > 1
        {
            self.late += 1;
            log::debug!("late: drawn in {:.1} ms", started.elapsed().as_secs_f64() * 1e3);
        }
    }

    /// The screen as it stands, drawn into a picture of its own.
    fn screenshot(&mut self, path: &str) -> Result<(), String> {
        let (w, h) = self.size;
        // STROMA_SHOT_CURSOR: the pointer in it too, for checking how it is
        // drawn (a screenshot leaves it out, as grim does).
        let list = self.composed(std::env::var_os("STROMA_SHOT_CURSOR").is_some());
        // STROMA_SHOT_INTO, and always on a terminal: drawn as a terminal
        // draws its frames (Genoma's `draw_into` on a GBM buffer), so a
        // picture of what the monitor was sent can be set beside what it
        // shows.
        let rgba = if let Some(f) = self.into.as_mut().and_then(|i| i.last_frame()) {
            f
        } else if std::env::var_os("STROMA_SHOT_INTO").is_some() || matches!(self.backend, Backend::Tty(_)) {
            self.shot_into(w, h, list)?
        } else {
            self.renderer.snapshot(w, h, list)?
        };
        image::save_buffer(path, &rgba, w, h, image::ExtendedColorType::Rgba8).map_err(|e| format!("{path}: {e}"))
    }

    /// `list` drawn into a linear GBM buffer on the renderer's GPU, read
    /// back as RGBA.
    fn shot_into(&self, w: u32, h: u32, list: genoma_render::DrawList) -> Result<Vec<u8>, String> {
        use smithay::backend::allocator::{Allocator, Fourcc, Modifier, dmabuf::AsDmabuf};
        let mut allocator = crate::into::allocator(&self.renderer)?;
        let mut buffer = allocator.create_buffer(w, h, Fourcc::Xrgb8888, &[Modifier::Linear]).map_err(|e| e.to_string())?;
        let dmabuf = buffer.export().map_err(|e| e.to_string())?;
        self.renderer.draw_into(crate::backend::tty::external(&dmabuf)?, list)?;
        crate::into::read(&mut buffer, w, h)
    }

    // Frames.

    /// A frame, if anything changed: transitions stepped, the one scene
    /// drawn, the clients told they may draw again. Nothing changed is no
    /// frame, and the loop goes back to sleep.
    pub fn frame(&mut self) {
        let now = Instant::now();
        self.sweep_closing(now);
        let motion = self.scene.advance(now, 1.0);
        let dirty = std::mem::take(&mut self.feed.changed) | std::mem::take(&mut self.layers_dirty) | self.ground.take_dirty() | self.scene.take_dirty();
        log::trace!("frame: dirty {dirty}, moving {}", motion.moving);
        if !dirty && !motion.moving {
            self.backend.idle();
            self.last_frame = None;
            return;
        }
        let (w, h) = self.size;
        let list = self.composed(true);
        match self.backend {
            Backend::Nested(_) => {
                self.renderer.draw(SCREEN, w, h, list, Box::new(|_| {}));
                // Buffers the GPU is done with are heard of between frames too.
                self.renderer.when_done(|| {});
            }
            Backend::Tty(ref mut t) => {
                if let Err(e) = t.draw(&self.renderer, list) {
                    log::error!("frame: {e}");
                }
            }
            Backend::Headless(_) if std::env::var_os("STROMA_HEADLESS_INTO").is_some() => {
                if self.into.is_none() {
                    match crate::into::Into::new(&self.renderer, (w, h)) {
                        Ok(i) => self.into = Some(i),
                        Err(e) => log::error!("buffers to draw into: {e}"),
                    }
                }
                let told = self.rendered_tx.clone();
                if let Some(into) = &mut self.into {
                    into.draw(&self.renderer, list, move || {
                        if let Some(t) = told {
                            let _ = t.send(now);
                        }
                    });
                }
            }
            Backend::Headless(_) => {
                let told = self.rendered_tx.clone();
                self.renderer.draw(
                    SCREEN,
                    w,
                    h,
                    list,
                    Box::new(move |_| {
                        if let Some(t) = told {
                            let _ = t.send(now);
                        }
                    }),
                );
            }
        }
        // Stroma's own motion asked for this frame at the last: it is late
        // if it comes more than half a refresh after its time.
        if let (Some(interval), Some((prev, true))) = (self.backend.interval(), self.last_frame)
            && now.duration_since(prev) > interval.mul_f32(1.5)
        {
            self.late += 1;
            log::debug!("late: {:.1} ms after the last frame", now.duration_since(prev).as_secs_f64() * 1e3);
        }
        self.last_frame = Some((now, motion.moving));
        self.backend.presented(now);
        self.lock_drawn();
        self.frames += 1;
        for s in self.scene_protocol.shown.values_mut() {
            s.still = s.still.saturating_add(1);
        }
        // The render thread's last frame: one behind, as good for an average.
        let render = self.renderer.stats().surfaces.get(&SCREEN).map_or(0.0, |s| s.render_ms);
        self.tally.0 += 1;
        self.tally.1 += f64::from(render);
        let time = self.start.elapsed();
        let output = self.server.output.clone();
        for win in self.windows.values().filter(|w| w.mapped) {
            send_frames_surface_tree(win.toplevel.wl_surface(), &output, time, None, |_, _| Some(output.clone()));
        }
        for surface in crate::layers::surfaces(&output) {
            send_frames_surface_tree(&surface, &output, time, None, |_, _| Some(output.clone()));
        }
        // Popups and the lock surface draw their next frame when told, as
        // windows do: a menu's opening, the lock screen's whole life.
        let mut roots: Vec<WlSurface> = self.windows.values().filter(|w| w.mapped).map(|w| w.toplevel.wl_surface().clone()).collect();
        roots.extend(crate::layers::surfaces(&output));
        for root in &roots {
            for (popup, _) in smithay::desktop::PopupManager::popups_for_surface(root) {
                send_frames_surface_tree(popup.wl_surface(), &output, time, None, |_, _| Some(output.clone()));
            }
        }
        if let Some(lock) = self.lock.surface() {
            send_frames_surface_tree(lock, &output, time, None, |_, _| Some(output.clone()));
        }
        if let smithay::input::pointer::CursorImageStatus::Surface(s) = &self.cursor.status {
            send_frames_surface_tree(s, &output, time, None, |_, _| Some(output.clone()));
        }
        if motion.moving {
            self.backend.redraw();
        }
    }
}

/// How long Stroma's own motion takes. Bioma's timing set is the measure
/// (`window_open`, `window_close`, `window_move`, told over stroma-scene-v1
/// when Bioma runs); until it is told, the same values as Bioma's own: a
/// cell's opening and closing, and for windows making room and the camera
/// going along its line a critically damped spring (Umbriel's, stiffness
/// 800): no jolt at the start, and a motion redirected keeps its speed.
#[derive(Clone, Copy, Debug)]
pub struct Motion {
    pub open: Timing,
    pub close: Timing,
    pub moving: Timing,
}

impl Default for Motion {
    fn default() -> Motion {
        let t = |ms: f64, [x1, y1, x2, y2]: [f64; 4]| Timing { duration: ms / 1000.0, curve: Curve { x1, y1, x2, y2 }, delay: 0.0, spring: None };
        // Bioma's open_flat (a large form does not overshoot) and close.
        let (flat, close) = ([0.2, 0.9, 0.3, 1.0], [0.5, 0.0, 0.9, 0.5]);
        let spring = Spring { stiffness: 800.0, damping: 2.0 * 800f64.sqrt(), mass: 1.0 };
        Motion { open: t(250.0, flat), close: t(150.0, close), moving: Timing { spring: Some(spring), ..t(0.0, flat) } }
    }
}

impl Motion {
    /// `STROMA_SLOW=N`: every motion N times slower, to see what it does
    /// (a debugging aid).
    pub fn slowed(self) -> Motion {
        Motion { open: slow(self.open), close: slow(self.close), moving: slow(self.moving) }
    }

    /// An entry the shell told (`timing` in stroma-scene-v1).
    pub fn told(&mut self, name: &str, ms: u32, [x1, y1, x2, y2]: [f64; 4], [stiffness, damping, mass]: [f64; 3]) {
        let spring = (stiffness > 0.0).then_some(Spring { stiffness, damping, mass: if mass > 0.0 { mass } else { 1.0 } });
        let t = Timing { duration: f64::from(ms) / 1000.0, curve: Curve { x1, y1, x2, y2 }, delay: 0.0, spring };
        match name {
            "window_open" => self.open = slow(t),
            "window_close" => self.close = slow(t),
            "window_move" => self.moving = slow(t),
            _ => return,
        }
        match spring {
            Some(s) => log::info!("timing: {name} a spring ({} / {:.1}), as the shell says", s.stiffness, s.damping),
            None => log::info!("timing: {name} {ms} ms, as the shell says"),
        }
    }
}

/// A timing `STROMA_SLOW` times slower.
fn slow(mut t: Timing) -> Timing {
    let n = std::env::var("STROMA_SLOW").ok().and_then(|v| v.parse::<f64>().ok()).filter(|n| *n > 0.0).unwrap_or(1.0);
    t.duration *= n;
    t.delay *= n;
    if let Some(s) = &mut t.spring {
        s.stiffness /= n * n;
        s.damping /= n;
    }
    t
}

/// What a key press was taken for, rather than given to a client.
enum Took {
    Bind(Action),
    /// Ctrl+Alt+Fn on a terminal: that virtual terminal.
    Terminal(i32),
    /// Ctrl+Alt+Backspace on a terminal.
    End,
}
