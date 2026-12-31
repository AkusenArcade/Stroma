//! The screens Stroma shows, a head each: its wl_output, its corner in the
//! layout the pointer moves through, its size, the renderer's target it is
//! drawn into, what is under everything on it and what a locked screen
//! shows there. The space (stroma-space) has a monitor for each, whose
//! camera says which part of the plane it shows.
//!
//! Heads stand where their monitor's config places them (`position`, which
//! Bioma's MONITORS page writes); the others side by side right of them, in
//! the order they came, their top edges level: the layout the pointer
//! crosses from one to the next.
//!
//! The windows are one scene: each head's windows are put in it around an
//! origin of the head's own, far from every other head's, and a head's
//! frame is that scene seen from its origin, in the middle of the head's
//! part. A room a head keeps aside, at the side of the one it shows, then
//! never falls on another head, nor outside the scene.

use genoma_render::SurfaceId;
use genoma_scene::{Kind, NodeId, Prop, Role, Scene, Value};
use smithay::{
    output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
    reexports::wayland_server::{backend::GlobalId, protocol::wl_output::WlOutput},
    utils::Transform,
};
use stroma_space::{MonitorId, Point, Size};

use crate::App;

/// How long what a head shows must have asked for HDR before an `auto` or
/// `fullscreen` monitor is switched to it, and asked for SDR before it is
/// switched back (each switch blanks most monitors a moment).
const HDR_ON_AFTER: std::time::Duration = std::time::Duration::from_millis(500);
const HDR_OFF_AFTER: std::time::Duration = std::time::Duration::from_secs(2);

/// How far apart heads' windows are put in the scene of windows: more than
/// any head's line of rooms is wide.
const APART: f32 = 131_072.0;

/// The scene of windows' size, every head's part in it.
pub fn scene_size(heads: &[Head]) -> (f32, f32) {
    (heads.iter().map(|h| h.origin.0 + APART / 2.0).fold(APART, f32::max), APART)
}

/// The middle of the first part of the scene no head has: by their number,
/// the first head gone and back stood where the one left did, and each
/// showed the other's windows.
fn free_part(heads: &[Head]) -> (f32, f32) {
    let middle = |i: usize| i as f32 * APART + APART / 2.0;
    let i = (0..).find(|i| heads.iter().all(|h| h.origin.0 != middle(*i))).unwrap_or(0);
    (middle(i), APART / 2.0)
}

/// One mode a monitor has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModeSpec {
    pub size: (u32, u32),
    /// mHz.
    pub refresh: i32,
    pub preferred: bool,
}

/// What a backend says of a screen it drives.
#[derive(Clone, Debug)]
pub struct HeadSpec {
    /// The connector's name (DP-1); nested and headless, STROMA-N.
    pub name: String,
    pub make: String,
    pub model: String,
    /// Millimetres.
    pub physical: (i32, i32),
    pub size: (u32, u32),
    /// mHz.
    pub refresh: i32,
    /// Every mode the monitor has (a terminal's); none but the one it runs
    /// at for Stroma's own screens.
    pub modes: Vec<ModeSpec>,
}

impl HeadSpec {
    /// A screen of Stroma's own (nested, headless): STROMA-`n`.
    pub fn virtual_screen(n: usize, size: (u32, u32)) -> HeadSpec {
        HeadSpec { name: format!("STROMA-{n}"), make: "Stroma".into(), model: "virtual".into(), physical: (0, 0), size, refresh: 60_000, modes: Vec::new() }
    }
}

pub struct Head {
    pub monitor: MonitorId,
    pub output: Output,
    global: GlobalId,
    pub name: String,
    pub make: String,
    pub model: String,
    pub physical: (i32, i32),
    /// Its corner in the layout.
    pub at: (i32, i32),
    /// What it covers of the layout, logical units: its pixels, turned as
    /// it stands, over its scale.
    pub size: (u32, u32),
    /// The mode it runs at, physical pixels as the panel has them.
    pub mode: (u32, u32),
    /// The size its picture has while it is streamed to a device of that
    /// size, upright (crate::streaming): shown in the middle of the panel.
    pub matched: Option<(u32, u32)>,
    /// Physical pixels a logical unit (`[[monitor]] scale`).
    pub scale: f64,
    /// How it stands.
    pub transform: Transform,
    pub refresh: i32,
    /// Every mode its monitor has: none but `size` at `refresh` where the
    /// backend does not say.
    pub modes: Vec<ModeSpec>,
    /// The mode its config asked, as last told to the backend: asked
    /// again only when the config says another.
    pub mode_asked: Option<Option<stroma_config::ModeAsked>>,
    /// HDR as last told to the backend (None: not yet): as its config
    /// asks, or, for `auto` and `fullscreen`, as what it shows asks.
    pub hdr_asked: Option<Option<stroma_config::HdrAsked>>,
    /// Since when what it shows has asked the other way (`auto`,
    /// `fullscreen`): followed once that has held (`HDR_ON_AFTER`,
    /// `HDR_OFF_AFTER`), with a timer set to look again.
    hdr_since: Option<std::time::Instant>,
    hdr_waking: bool,
    /// Its ICC profile, as its config names it (crate::icc).
    pub icc: crate::icc::Asked,
    /// Its last frame shown straight from a client's buffer ("direct"), or
    /// why not (crate::scanout): told by `stroma msg monitors`.
    pub scanout: Option<String>,
    /// Whether its fullscreen window may tear, and whether its last frame
    /// did (crate::tearing).
    pub tearing: crate::tearing::Tearing,
    pub torn: bool,
    /// How far its picture is zoomed (crate::zoom).
    pub zoom: crate::zoom::Zoom,
    /// How many rooms along its line the fingers have its camera, from
    /// the one shown (crate::gestures).
    pub(crate) drift: f64,
    /// The renderer's target its frames are drawn into.
    pub target: SurfaceId,
    /// Where its windows' corner is in the scene of windows.
    pub origin: (f32, f32),
    /// An empty node of the scene of windows moved as its windows are,
    /// around its origin: where its camera is drawn now, mid-motion (what
    /// the overview's plates follow, so they move with their windows).
    pub camera: NodeId,
    /// Stroma's own background, until a shell's wallpaper covers it.
    pub ground: Scene,
    back: NodeId,
    /// The background's picture over its colour (`[background] image`).
    picture: NodeId,
    /// A look again is armed for the picture still being decoded.
    ground_waking: bool,
    /// Black, under the lock surface.
    pub black: Scene,
    black_node: NodeId,
    /// STROMA_HEADLESS_INTO: its frames drawn as a terminal's are.
    pub into: Option<crate::into::Into>,
    /// Something changed that it has not shown yet.
    pub pending: bool,
    /// Nothing changed on it since its last frame, but a cast was not due
    /// then: drawn again for that cast alone (crate::casting).
    pub owed: bool,
    /// How far it has arrived from the greeter (crate::arrival).
    pub arrival: crate::arrival::Arrival,
    /// Frames drawn on it.
    pub frames: u64,
    /// When its last was.
    pub drawn_at: Option<std::time::Instant>,
    /// Its shell began to draw on it while it rested: its frame waits until
    /// then for the shell's other surfaces (crate::app::GATHER).
    pub gather: Option<std::time::Instant>,
    /// The presentation feedback of what its last frame drew, told when
    /// that frame is on screen (crate::presentation).
    pub feedback: Option<smithay::desktop::utils::OutputPresentationFeedback>,
    /// Its frames' pace while Stroma's motion moves (crate::presentation).
    pub pace: crate::presentation::Pace,
    /// The surfaces its last frame drew: their FIFO barriers are let go
    /// when that frame is on screen.
    pub shown: Vec<smithay::reexports::wayland_server::protocol::wl_surface::WlSurface>,
}

impl Head {
    /// What its backend says of it: what makes a head of it again.
    pub fn spec(&self) -> HeadSpec {
        HeadSpec {
            name: self.name.clone(),
            make: self.make.clone(),
            model: self.model.clone(),
            physical: self.physical,
            size: self.mode,
            refresh: self.refresh,
            modes: self.modes.clone(),
        }
    }

    /// The layout's rectangle it covers.
    pub fn contains(&self, x: f64, y: f64) -> bool {
        let (ax, ay) = (f64::from(self.at.0), f64::from(self.at.1));
        x >= ax && y >= ay && x < ax + f64::from(self.size.0) && y < ay + f64::from(self.size.1)
    }

    /// The point of this head nearest to a point of the layout.
    fn held(&self, x: f64, y: f64) -> (f64, f64) {
        let (ax, ay) = (f64::from(self.at.0), f64::from(self.at.1));
        (x.clamp(ax, ax + f64::from(self.size.0) - 1.0), y.clamp(ay, ay + f64::from(self.size.1) - 1.0))
    }

    /// A point of the layout in this head's own coordinates.
    pub fn local(&self, x: f64, y: f64) -> (f64, f64) {
        (x - f64::from(self.at.0), y - f64::from(self.at.1))
    }

    /// The pixels its frames are composed at: its mode, turned as it
    /// stands (upright). They are drawn onto the panel turned back
    /// (`turn`), at its mode; or in the middle of it, `matched`.
    pub fn pixels(&self) -> (u32, u32) {
        self.matched.unwrap_or(turned(self.mode, self.transform))
    }

    /// The mode programs are told, and the size of a copy of the screen:
    /// its pixels as the panel stands.
    pub fn told_mode(&self) -> (u32, u32) {
        turned(self.pixels(), self.transform)
    }

    /// A size in pixels, in the layout's units.
    fn logical(&self, (w, h): (u32, u32)) -> (u32, u32) {
        ((f64::from(w) / self.scale).round().max(1.0) as u32, (f64::from(h) / self.scale).round().max(1.0) as u32)
    }

    /// What it covers of the layout when it is not `matched`.
    fn whole(&self) -> (u32, u32) {
        self.logical(turned(self.mode, self.transform))
    }

    /// Whether a refresh went by with no frame since its last: nothing is in
    /// motion on it.
    pub fn rested(&self, now: std::time::Instant) -> bool {
        let refresh = std::time::Duration::from_secs_f64(1000.0 / f64::from(self.refresh.max(1000)));
        self.drawn_at.is_none_or(|d| now.saturating_duration_since(d) > refresh.mul_f32(1.5))
    }

    /// How its frames are turned onto its panel (Genoma's `DrawList::turn`).
    pub fn turn(&self) -> u8 {
        turn_of(self.transform)
    }

    /// Its size in the layout from its mode, scale and transform.
    fn measure(&mut self) {
        self.size = self.logical(self.pixels());
    }

    fn set_mode(&self) {
        let (w, h) = self.told_mode();
        let mode = Mode { size: (w as i32, h as i32).into(), refresh: self.refresh };
        // The last one told is no mode of its own, once another is.
        if let Some(was) = self.output.current_mode().filter(|m| *m != mode) {
            self.output.delete_mode(was);
        }
        self.output.change_current_state(Some(mode), Some(self.transform), Some(Scale::Fractional(self.scale)), Some(self.at.into()));
        self.output.set_preferred(mode);
    }

    fn lay_out(&mut self) {
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        for (scene, nodes) in [(&mut self.ground, [self.back, self.picture]), (&mut self.black, [self.black_node; 2])] {
            for node in nodes {
                let _ = scene.set(node, Prop::Width, Value::Number(w), None);
                let _ = scene.set(node, Prop::Height, Value::Number(h), None);
            }
            scene.layout(Some(w), Some(h));
        }
    }
}

/// Stroma's own background: dark blue, lighter at the top.
const GROUND: ([f32; 4], [f32; 4]) = ([0.11, 0.13, 0.20, 1.0], [0.05, 0.055, 0.08, 1.0]);

impl Head {
    /// Its background as the config says: a colour, a picture over it.
    fn set_ground(&mut self, top: [f32; 4], bottom: [f32; 4], picture: Option<&str>, fit: &str) {
        let s = &mut self.ground;
        let _ = s.set(self.back, Prop::Fill, Value::Color(top), None);
        let _ = s.set(self.back, Prop::FillBottom, Value::Color(bottom), None);
        match picture {
            Some(src) => {
                let _ = s.set(self.picture, Prop::Fit, Value::Text(fit.into()), None);
                let _ = s.set(self.picture, Prop::Src, Value::Text(src.into()), None);
                let _ = s.set(self.picture, Prop::Present, Value::Bool(true), None);
            }
            None => {
                let _ = s.set(self.picture, Prop::Present, Value::Bool(false), None);
            }
        }
        self.lay_out();
    }
}

impl App {
    /// Every head's background as the config says (`[background]`): what
    /// a screen shows where no shell draws a wallpaper, so Stroma works
    /// without Bioma.
    pub fn apply_background(&mut self) {
        let b = self.config.config().background.clone();
        let (top, bottom) = b.colour.map_or(GROUND, |c| (c, c));
        let src = b.image_path().map(|p| p.to_string_lossy().into_owned());
        for h in &mut self.heads {
            h.set_ground(top, bottom, src.as_deref(), b.fit.name());
        }
    }

    /// A background picture still being decoded is looked at again on a
    /// short beat, until it shows; at rest nothing wakes.
    pub fn watch_grounds(&mut self) {
        for h in &mut self.heads {
            let Some(after) = h.ground.images_pending() else { continue };
            if h.ground_waking {
                continue;
            }
            h.ground_waking = true;
            log::debug!("{}: background picture pending, looked at again in {after:?}", h.name);
            let name = h.name.clone();
            let timer = smithay::reexports::calloop::timer::Timer::from_duration(after);
            let _ = self.server.events.insert_source(timer, move |_, _, app: &mut App| {
                if let Some(h) = app.heads.iter_mut().find(|h| h.name == name) {
                    h.ground_waking = false;
                    // What the decoding threads finished, taken in: the
                    // ground is to be drawn again when it is news.
                    h.ground.advance(std::time::Instant::now(), 1.0);
                    app.backend.redraw();
                }
                app.watch_grounds();
                smithay::reexports::calloop::timer::TimeoutAction::Drop
            });
        }
    }
}

/// A mode's pixels as a transform turns them.
pub(crate) fn turned(size: (u32, u32), transform: Transform) -> (u32, u32) {
    match transform {
        Transform::_90 | Transform::_270 | Transform::Flipped90 | Transform::Flipped270 => (size.1, size.0),
        _ => size,
    }
}

/// How a monitor's panel stands, as its config says (`transform`).
pub fn transform_of(config: &stroma_config::Config, name: &str) -> Transform {
    use stroma_config::Transform as T;
    match config.monitors.iter().find(|m| m.name == name).map_or(T::Normal, |m| m.transform) {
        T::Normal => Transform::Normal,
        T::_90 => Transform::_90,
        T::_180 => Transform::_180,
        T::_270 => Transform::_270,
        T::Flipped => Transform::Flipped,
        T::Flipped90 => Transform::Flipped90,
        T::Flipped180 => Transform::Flipped180,
        T::Flipped270 => Transform::Flipped270,
    }
}

/// A point across a panel turned by `turn`, 0 to 1 either way, where it
/// is in the upright picture, 0 to 1: the turn undone.
pub fn upright_point(turn: u8, (u, v): (f64, f64)) -> (f64, f64) {
    // The turn takes the unit square onto itself: x' = a x + b y + c,
    // y' = d x + e y + f, a quarter turn or a flip, undone by its inverse.
    let m = genoma_render::turn_matrix(turn, [1.0, 1.0]);
    let (a, b, c) = (f64::from(m[0][0]), f64::from(m[0][1]), f64::from(m[0][3]));
    let (d, e, f) = (f64::from(m[1][0]), f64::from(m[1][1]), f64::from(m[1][3]));
    let det = a * e - b * d;
    let (px, py) = (u - c, v - f);
    ((e * px - b * py) / det, (a * py - d * px) / det)
}

/// wl_output's number for a transform, as Genoma's `DrawList::turn` takes
/// it.
pub fn turn_of(t: Transform) -> u8 {
    match t {
        Transform::Normal => 0,
        Transform::_90 => 1,
        Transform::_180 => 2,
        Transform::_270 => 3,
        Transform::Flipped => 4,
        Transform::Flipped90 => 5,
        Transform::Flipped180 => 6,
        Transform::Flipped270 => 7,
    }
}

/// A monitor's scale as its config says: 1 unless set, kept to what a
/// client is told (wp-fractional-scale's 120ths) and to sense.
pub fn scale_of(config: &stroma_config::Config, name: &str) -> f64 {
    let s = config.monitors.iter().find(|m| m.name == name).and_then(|m| m.scale).filter(|s| s.is_finite()).unwrap_or(1.0);
    ((s.clamp(0.5, 4.0) * 120.0).round() / 120.0).max(0.5)
}

/// A rectangle filling a head: Stroma's background (its two colours) or
/// black.
fn filled(fonts: &genoma_render::Fonts, top: [f32; 4], bottom: [f32; 4]) -> (Scene, NodeId) {
    let mut s = Scene::new(fonts.clone());
    let n = s.create(Kind::Capsule, Role::None);
    let _ = s.set(n, Prop::Overlay, Value::Bool(true), None);
    let _ = s.set(n, Prop::Attach, Value::Text("corner".into()), None);
    let _ = s.set(n, Prop::Radius, Value::Number(0.0), None);
    let _ = s.set(n, Prop::Fill, Value::Color(top), None);
    let _ = s.set(n, Prop::FillBottom, Value::Color(bottom), None);
    let _ = s.set(n, Prop::RimTop, Value::Color([0.0; 4]), None);
    let _ = s.set(n, Prop::RimBottom, Value::Color([0.0; 4]), None);
    let root = s.root();
    s.set_children(root, &[n]);
    (s, n)
}

impl App {
    /// A screen to show: its output announced, a monitor of the space for
    /// it (its rooms as the config declares), a target to draw into, placed
    /// right of the others. Its index.
    pub fn add_head(&mut self, spec: HeadSpec) -> usize {
        let output = Output::new(
            spec.name.clone(),
            PhysicalProperties { size: spec.physical.into(), subpixel: Subpixel::Unknown, make: spec.make.clone(), model: spec.model.clone(), serial_number: String::new() },
        );
        let global = output.create_global::<App>(&self.server.handle);
        let axis = self.config.config().monitors.iter().find(|m| m.name == spec.name).or(self.config.config().monitors.first()).map_or(stroma_space::Axis::Horizontal, |m| match m.axis {
            stroma_config::Axis::Horizontal => stroma_space::Axis::Horizontal,
            stroma_config::Axis::Vertical => stroma_space::Axis::Vertical,
        });
        let scale = scale_of(self.config.config(), &spec.name);
        let transform = transform_of(self.config.config(), &spec.name);
        let logical = turned(spec.size, transform);
        let logical = ((f64::from(logical.0) / scale).round().max(1.0), (f64::from(logical.1) / scale).round().max(1.0));
        let monitor = self.space.add_monitor(&spec.name, Size { w: logical.0, h: logical.1 }, axis);
        self.space.set_monitor_scale(monitor, scale);
        let target = self.next_target;
        self.next_target += 1;
        if !matches!(self.backend, crate::backend::Backend::Nested(_)) {
            self.renderer.offscreen(target);
        }
        let (mut ground, back) = filled(&self.fonts, GROUND.0, GROUND.1);
        let picture = ground.create(Kind::Image, Role::None);
        let _ = ground.set(picture, Prop::Overlay, Value::Bool(true), None);
        let _ = ground.set(picture, Prop::Attach, Value::Text("corner".into()), None);
        let _ = ground.set(picture, Prop::Present, Value::Bool(false), None);
        let root = ground.root();
        ground.set_children(root, &[back, picture]);
        let (black, black_node) = filled(&self.fonts, [0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.0, 1.0]);
        // In the middle of its part: the rooms above, below and beside the
        // one shown (all seen at once in the overview) stay inside the
        // scene, which leaves out what falls outside it.
        let origin = free_part(&self.heads);
        let camera = self.scene.create(Kind::Box, Role::None);
        let _ = self.scene.set(camera, Prop::Overlay, Value::Bool(true), None);
        let _ = self.scene.set(camera, Prop::Attach, Value::Text("corner".into()), None);
        // Of no size, so nothing of it is drawn, but present: a node out of
        // the layout keeps its transitions waiting.
        let _ = self.scene.set(camera, Prop::Width, Value::Number(0.0), None);
        let _ = self.scene.set(camera, Prop::Height, Value::Number(0.0), None);
        let mut head = Head {
            monitor,
            output,
            global,
            name: spec.name,
            make: spec.make,
            model: spec.model,
            physical: spec.physical,
            at: (0, 0),
            size: spec.size,
            mode: spec.size,
            matched: None,
            scale,
            transform,
            refresh: spec.refresh,
            modes: spec.modes,
            mode_asked: None,
            hdr_asked: None,
            hdr_since: None,
            hdr_waking: false,
            icc: Default::default(),
            scanout: None,
            tearing: Default::default(),
            torn: false,
            zoom: crate::zoom::Zoom::default(),
            drift: 0.0,
            target,
            origin,
            camera,
            ground,
            back,
            picture,
            ground_waking: false,
            black,
            black_node,
            into: None,
            pending: true,
            owed: false,
            arrival: Default::default(),
            frames: 0,
            drawn_at: None,
            gather: None,
            feedback: None,
            pace: Default::default(),
            shown: Vec::new(),
        };
        head.measure();
        head.lay_out();
        self.heads.push(head);
        let i = self.heads.len() - 1;
        self.apply_background();
        self.place_heads();
        self.heads[i].set_mode();
        let head = &self.heads[i];
        log::info!("{}: {}×{} at {},{}, scale {}", head.name, head.mode.0, head.mode.1, head.at.0, head.at.1, head.scale);
        self.declare_rooms(i);
        self.space.show_first_room(self.heads[i].monitor);
        self.heads_changed();
        i
    }

    /// A screen gone: its output withdrawn, its layer surfaces closed, its
    /// rooms to the first head left (the space keeps them).
    pub fn remove_head(&mut self, name: &str) {
        let Some(i) = self.heads.iter().position(|h| h.name == name) else { return };
        if self.heads.len() == 1 {
            log::warn!("{name} gone, the last screen: kept until another comes");
            return;
        }
        let head = self.heads.remove(i);
        if let Some(i) = &head.into {
            i.forget(&self.renderer);
        }
        let layers: Vec<_> = smithay::desktop::layer_map_for_output(&head.output).layers().cloned().collect();
        for l in layers {
            l.layer_surface().send_close();
        }
        self.server.handle.disable_global::<App>(head.global.clone());
        self.space.remove_monitor(head.monitor);
        self.renderer.destroy_target(head.target);
        self.scene.remove(head.camera);
        // Those right of it close the gap.
        self.place_heads();
        log::info!("{name} gone");
        self.heads_changed();
    }

    /// A head's new mode, physical pixels (the nested window resized, a
    /// mode changed).
    pub fn resize_head(&mut self, i: usize, size: (u32, u32)) {
        let Some(head) = self.heads.get_mut(i) else { return };
        if head.mode == size {
            return;
        }
        head.mode = size;
        self.remeasure_head(i);
    }

    /// A head's picture at another size than its panel's (crate::streaming),
    /// or at its own again: whether that changed anything.
    pub(crate) fn match_head(&mut self, i: usize, size: Option<(u32, u32)>) -> bool {
        let h = &mut self.heads[i];
        let size = size.filter(|s| *s != turned(h.mode, h.transform));
        if h.matched == size {
            return false;
        }
        h.matched = size;
        self.remeasure_head(i);
        true
    }

    /// Each head's scale and transform as its monitor's config says:
    /// those changed made their new size. Whether any changed.
    pub fn apply_scales(&mut self) -> bool {
        let mut changed = false;
        for i in 0..self.heads.len() {
            let scale = scale_of(self.config.config(), &self.heads[i].name);
            let transform = transform_of(self.config.config(), &self.heads[i].name);
            if self.heads[i].scale != scale || self.heads[i].transform != transform {
                log::info!("{}: scale {}, {:?}", self.heads[i].name, scale, transform);
                self.heads[i].scale = scale;
                self.heads[i].transform = transform;
                self.remeasure_head(i);
                changed = true;
            }
        }
        changed
    }

    /// A head's mode, scale or transform changed: its size in the layout
    /// with them, and everything that follows it.
    fn remeasure_head(&mut self, i: usize) {
        let head = &mut self.heads[i];
        head.measure();
        let size = head.size;
        head.pending = true;
        if let Some(i) = head.into.take() {
            i.forget(&self.renderer);
        }
        let (monitor, scale) = (head.monitor, head.scale);
        head.lay_out();
        self.space.set_monitor_scale(monitor, scale);
        self.space.set_monitor_size(monitor, Size { w: f64::from(size.0), h: f64::from(size.1) });
        self.place_heads();
        self.heads[i].set_mode();
        self.heads_changed();
    }

    /// Every head's corner: where its monitor's config places it; each
    /// other, in the order they came, at 0,0 if no screen covers it there,
    /// else right of them all, top edges level;
    /// then the whole moved so its top-left corner is 0,0. A head moved has
    /// its output told. Whether any moved.
    pub(crate) fn place_heads(&mut self) -> bool {
        let c = self.config.config();
        let wanted: Vec<Option<(i32, i32)>> =
            self.heads.iter().map(|h| c.monitors.iter().find(|m| m.name == h.name).and_then(|m| m.position).map(|[x, y]| (x, y))).collect();
        // As they stand when none is streamed: one that is, and smaller
        // for it, has the others come closer after, in their order.
        let size = |i: usize| (self.heads[i].whole().0 as i32, self.heads[i].whole().1 as i32);
        // Placed: (index, corner). Those placed by the config first.
        let mut placed: Vec<(usize, (i32, i32))> = wanted.iter().enumerate().filter_map(|(i, w)| w.map(|p| (i, p))).collect();
        for i in (0..self.heads.len()).filter(|i| wanted[*i].is_none()) {
            let (w, h) = size(i);
            let free = |x: i32, y: i32| {
                placed.iter().all(|(j, (px, py))| {
                    let (pw, ph) = size(*j);
                    x + w <= *px || *px + pw <= x || y + h <= *py || *py + ph <= y
                })
            };
            // The corner where the first screen stands, if nothing does;
            // else right of them all, top edges level.
            let p = if free(0, 0) { (0, 0) } else { (placed.iter().map(|(j, (px, _))| px + size(*j).0).max().unwrap_or(0), 0) };
            placed.push((i, p));
        }
        placed.sort_by_key(|(i, _)| *i);
        let at: Vec<(i32, i32)> = placed.into_iter().map(|(_, p)| p).collect();
        // Past the far edge of one matched to a device: by as much as that
        // edge moved, so the pointer still crosses it.
        let at: Vec<(i32, i32)> = at
            .iter()
            .map(|&(x, y)| {
                let mut p = (x, y);
                for (i, h) in self.heads.iter().enumerate().filter(|(_, h)| h.matched.is_some()) {
                    let ((w, ht), (mx, my)) = (size(i), at[i]);
                    if x >= mx + w {
                        p.0 += h.size.0 as i32 - w;
                    }
                    if y >= my + ht {
                        p.1 += h.size.1 as i32 - ht;
                    }
                }
                p
            })
            .collect();
        let left = at.iter().map(|p| p.0).min().unwrap_or(0);
        let top = at.iter().map(|p| p.1).min().unwrap_or(0);
        let mut moved = false;
        for (h, (x, y)) in self.heads.iter_mut().zip(at) {
            let p = (x - left, y - top);
            if h.at != p {
                h.at = p;
                h.set_mode();
                log::info!("{}: at {},{}", h.name, p.0, p.1);
                moved = true;
            }
        }
        moved
    }

    /// Every head placed, sized or gone: what depends on them told.
    pub(crate) fn heads_changed(&mut self) {
        self.resize_lock();
        self.outputs_changed();
        for h in &self.heads {
            crate::layers::arrange(&h.output);
        }
        self.work_area();
        self.arrange();
        self.place_cursor();
        self.apply_vrr();
        self.apply_modes();
        self.apply_xwayland_scale();
        self.casts_follow_heads();
        self.layers_dirty = true;
        self.backend.redraw();
    }

    /// Each head's mode as its monitor's config asks it, told to the
    /// terminal when the config says another than it last did: a mode
    /// chosen through wlr-output-management stays until then.
    pub fn apply_modes(&mut self) {
        let mut told = Vec::new();
        for h in &mut self.heads {
            let asked = self.config.config().monitors.iter().find(|m| m.name == h.name).and_then(stroma_config::MonitorConfig::mode_asked);
            if h.mode_asked != Some(asked) {
                h.mode_asked = Some(asked);
                told.push((h.name.clone(), asked));
            }
        }
        if let crate::backend::Backend::Tty(t) = &mut self.backend {
            for (name, asked) in told {
                t.want_mode(&name, asked);
            }
        }
        self.apply_hdr();
        self.apply_icc();
    }

    /// Each head's HDR as its monitor's config says: off, on, or on while
    /// what it shows asks it (`auto`: a fullscreen window with HDR
    /// content; `fullscreen`: any fullscreen window). Most monitors go
    /// black a moment at each switch, so what is shown must have held
    /// before it is followed: on after `HDR_ON_AFTER` (a fullscreen
    /// toggled past is not), off after `HDR_OFF_AFTER` (a game leaving
    /// fullscreen a moment, a menu, keeps it). Told to the backend where
    /// it changes, and to programs as a new screen description.
    pub fn apply_hdr(&mut self) {
        let now = std::time::Instant::now();
        let mut told = Vec::new();
        let mut wake = Vec::new();
        for i in 0..self.heads.len() {
            let m = self.config.config().monitors.iter().find(|m| m.name == self.heads[i].name);
            let (policy, params) = m.map_or((stroma_config::Hdr::Off, None), |m| (m.hdr, m.hdr_params()));
            let shows = match policy {
                stroma_config::Hdr::Off => false,
                stroma_config::Hdr::On => true,
                stroma_config::Hdr::Fullscreen => self.fullscreen_on(i),
                stroma_config::Hdr::Auto => self.hdr_shown(i),
            };
            let h = &mut self.heads[i];
            let was = matches!(h.hdr_asked, Some(Some(_)));
            let follows = matches!(policy, stroma_config::Hdr::Auto | stroma_config::Hdr::Fullscreen);
            let on = if follows && h.hdr_asked.is_some() && shows != was {
                let wait = if shows { HDR_ON_AFTER } else { HDR_OFF_AFTER };
                let held = now.duration_since(*h.hdr_since.get_or_insert(now));
                if held >= wait {
                    h.hdr_since = None;
                    shows
                } else {
                    if !std::mem::replace(&mut h.hdr_waking, true) {
                        wake.push(wait - held);
                    }
                    was
                }
            } else {
                h.hdr_since = None;
                shows
            };
            let asked = if on { params } else { None };
            if h.hdr_asked != Some(asked) {
                if h.hdr_asked.is_some() && follows {
                    log::info!("{}: HDR {} for what it shows", h.name, if on { "on" } else { "off" });
                }
                h.hdr_asked = Some(asked);
                told.push((h.name.clone(), asked));
            }
        }
        for after in wake {
            let timer = smithay::reexports::calloop::timer::Timer::from_duration(after);
            let _ = self.server.events.insert_source(timer, |_, _, app: &mut App| {
                for h in &mut app.heads {
                    h.hdr_waking = false;
                }
                app.apply_hdr();
                smithay::reexports::calloop::timer::TimeoutAction::Drop
            });
        }
        for (name, asked) in told {
            self.backend.want_hdr(&name, asked);
        }
        // On or off, or a new SDR white: a new description at once.
        self.colour_changed();
    }

    /// A mode waiting on a terminal's monitor switched to, its head made
    /// that size and refresh: before a frame, which is the one that sets it.
    pub fn switch_modes(&mut self) {
        // A monitor driven again for HDR on or off: its old buffers let go.
        let mut redriven = false;
        if let crate::backend::Backend::Tty(t) = &mut self.backend {
            while let Some(kept) = t.redrive() {
                redriven = true;
                for k in kept {
                    self.renderer.forget_target(k);
                }
            }
        }
        if redriven {
            self.colour_changed();
        }
        loop {
            let crate::backend::Backend::Tty(t) = &mut self.backend else { return };
            let Some(screen) = t.switch_mode(&self.renderer) else { return };
            if let Some(m) = self.mirrors.all.iter_mut().find(|m| m.spec.name == screen.name) {
                m.spec.size = screen.size;
                m.spec.refresh = screen.refresh_mhz;
                m.spec.modes = screen.modes.clone();
                m.pending = true;
                self.outputs_changed();
                continue;
            }
            let Some(i) = self.heads.iter().position(|h| h.name == screen.name) else { continue };
            self.heads[i].refresh = screen.refresh_mhz;
            self.heads[i].modes = screen.modes.clone();
            self.heads[i].pending = true;
            if self.heads[i].mode == screen.size {
                self.heads[i].set_mode();
                self.outputs_changed();
            } else {
                self.resize_head(i, screen.size);
            }
        }
    }

    /// Each head's variable refresh as its monitor's config says: on, off,
    /// or on only while a window is fullscreen on it. The terminal sets it
    /// where the monitor can.
    pub fn apply_vrr(&mut self) {
        let wants: Vec<(String, bool)> = (0..self.heads.len())
            .map(|i| {
                let name = self.heads[i].name.clone();
                let mode = self.config.config().monitors.iter().find(|m| m.name == name).map_or(stroma_config::Vrr::Off, |m| m.vrr);
                let on = match mode {
                    stroma_config::Vrr::Off => false,
                    stroma_config::Vrr::On => true,
                    stroma_config::Vrr::Fullscreen => self.fullscreen_on(i),
                };
                (name, on)
            })
            .collect();
        if let crate::backend::Backend::Tty(t) = &mut self.backend {
            for (name, on) in wants {
                t.want_vrr(&name, on);
            }
        }
        self.apply_tearing();
        // HDR follows a fullscreen window too, where it is asked to.
        self.apply_hdr();
    }

    /// The head under a point of the layout; outside them all, the one
    /// whose edge is nearest (not its middle: a wide monitor's is far from
    /// its own ends).
    pub fn head_at(&self, x: f64, y: f64) -> usize {
        self.heads.iter().position(|h| h.contains(x, y)).unwrap_or_else(|| {
            let d = |h: &Head| {
                let (hx, hy) = h.held(x, y);
                (hx - x).powi(2) + (hy - y).powi(2)
            };
            self.heads.iter().enumerate().min_by(|a, b| d(a.1).total_cmp(&d(b.1))).map_or(0, |(i, _)| i)
        })
    }

    /// A point kept on the heads: one off them all goes to the nearest
    /// point of the nearest head.
    pub fn onto_heads(&self, x: f64, y: f64) -> (f64, f64) {
        self.heads[self.head_at(x, y)].held(x, y)
    }

    /// Where a push of the pointer takes it: onto the head it reaches, or,
    /// off them all, held on the head it is on, sliding along its edge. A
    /// fast push may end nearer to another head than to its own.
    pub fn pushed_to(&self, x: f64, y: f64) -> (f64, f64) {
        // On a head, just where it is: held to its last whole pixel, a slow
        // push (less than one at a time) would never leave it.
        if self.heads.iter().any(|h| h.contains(x, y)) {
            return (x, y);
        }
        self.heads[self.pointer_head()].held(x, y)
    }

    /// The head the pointer is on.
    /// The head `by` places from `from`, the heads ordered as they stand
    /// left to right (then top to bottom); the last one at either end.
    pub fn head_beside(&self, from: usize, by: i32) -> usize {
        let mut order: Vec<usize> = (0..self.heads.len()).collect();
        order.sort_by_key(|i| (self.heads[*i].at.0, self.heads[*i].at.1));
        let Some(at) = order.iter().position(|i| *i == from) else { return from };
        order[(at as i64 + i64::from(by)).clamp(0, order.len() as i64 - 1) as usize]
    }

    pub fn pointer_head(&self) -> usize {
        self.head_at(self.pointer.0, self.pointer.1)
    }

    pub fn head_of_output(&self, output: &Output) -> Option<usize> {
        self.heads.iter().position(|h| &h.output == output)
    }

    pub fn head_of_wl_output(&self, output: &WlOutput) -> Option<usize> {
        self.heads.iter().position(|h| h.output.owns(output))
    }

    pub fn head_of_monitor(&self, monitor: MonitorId) -> Option<usize> {
        self.heads.iter().position(|h| h.monitor == monitor)
    }

    /// The head whose monitor shows a window's room (the first, for one
    /// in none).
    pub fn head_of_window(&self, id: stroma_space::WindowId) -> usize {
        // Moved by hand, it is on the head the pointer is on.
        if self.space.is_lifted(id) {
            return self.pointer_head();
        }
        self.space.room_of(id).and_then(|r| self.space.monitor_of_room(r)).and_then(|m| self.head_of_monitor(m)).unwrap_or(0)
    }

    /// The head a layer surface is on.
    pub fn head_of_layer(&self, surface: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface) -> Option<usize> {
        self.heads.iter().position(|h| smithay::desktop::layer_map_for_output(&h.output).layer_for_surface(surface, smithay::desktop::WindowSurfaceType::TOPLEVEL).is_some())
    }

    /// Where a head's camera looks from: its top left corner on the plane.
    pub fn view(&self, i: usize) -> Point {
        let h = &self.heads[i];
        let mut c = self.space.camera(h.monitor).map_or(Point::default(), |c| c.centre);
        if h.drift != 0.0 {
            let gap = self.space.settings.room_gap;
            match self.space.monitor(h.monitor).map(|m| m.axis) {
                Some(stroma_space::Axis::Vertical) => c.x += h.drift * (f64::from(h.size.0) + gap),
                _ => c.y += h.drift * (f64::from(h.size.1) + gap),
            }
        }
        Point { x: c.x - f64::from(h.size.0) / 2.0, y: c.y - f64::from(h.size.1) / 2.0 }
    }

    /// Where a head's camera is drawn now: its view as its windows stand,
    /// moving to `view` over the moving time.
    pub fn drawn_view(&self, i: usize) -> Point {
        let h = &self.heads[i];
        let at = |prop| match self.scene.value(h.camera, prop) {
            Some(Value::Number(n)) => Some(n),
            _ => None,
        };
        match (at(Prop::OffsetX), at(Prop::OffsetY)) {
            (Some(x), Some(y)) => Point { x: f64::from(h.origin.0 - x), y: f64::from(h.origin.1 - y) },
            _ => self.view(i),
        }
    }

    /// The layout's whole extent: from its origin to the far corner of
    /// the furthest head.
    pub fn extent(&self) -> (f64, f64) {
        self.heads.iter().fold((1.0, 1.0), |(w, h), x| (w.max(f64::from(x.at.0) + f64::from(x.size.0)), h.max(f64::from(x.at.1) + f64::from(x.size.1))))
    }
}

#[cfg(test)]
mod tests {
    /// A touch at a point of a turned panel lands where that point of the
    /// upright picture is: each of the eight turns undone exactly.
    #[test]
    fn a_touch_on_a_turned_panel_lands_upright() {
        for turn in 0..8u8 {
            let m = genoma_render::turn_matrix(turn, [1.0, 1.0]);
            for p in [(0.0, 0.0), (1.0, 0.0), (0.25, 0.75), (0.5, 0.1)] {
                let panel = (
                    f64::from(m[0][0]) * p.0 + f64::from(m[0][1]) * p.1 + f64::from(m[0][3]),
                    f64::from(m[1][0]) * p.0 + f64::from(m[1][1]) * p.1 + f64::from(m[1][3]),
                );
                let back = super::upright_point(turn, panel);
                assert!((back.0 - p.0).abs() < 1e-6 && (back.1 - p.1).abs() < 1e-6, "turn {turn}: {p:?} → {panel:?} → {back:?}");
            }
        }
        // A quarter turn: the panel's bottom-left corner is the picture's
        // top-left (the picture's top along the panel's left edge).
        assert_eq!(super::upright_point(1, (0.0, 1.0)), (0.0, 0.0));
    }
}
