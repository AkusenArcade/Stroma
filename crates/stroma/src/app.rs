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
    backend::input::{Axis as InputAxis, AxisSource, ButtonState, InputTime, KeyState},
    desktop::utils::send_frames_surface_tree,
    input::{
        keyboard::{FilterResult, Keysym, ModifiersState, xkb},
        pointer::{AxisFrame, ButtonEvent, MotionEvent},
    },
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::SERIAL_COUNTER,
};
use stroma_config::{Action, Bind, Keeper, mods};
use stroma_ipc::{Answer, Input, Recorded, Reply, Request};
use stroma_space::{Point, Rect, Size, Space, WindowId};

use crate::access::Pressed;
use crate::{backend::Backend, scene::SceneState, server::Server, surfaces::Surfaces};

/// A window in the scene: the box it is placed and faded by, the capsule
/// its pictures are cut to, the box holding them, and its ring, drawn over
/// them outside the cut: a rounded cut is a mask, and a ring inside one has
/// its edge's coverage taken twice at the corners, thinned and jagged there.
/// A floating window's shadow (Bioma's --shadow-float): how dark on a dark
/// theme and on a light one (theme.luau's shadow_float), how far down, how
/// soft.
const FLOAT_SHADOW_DARK: f32 = 0.60;
const FLOAT_SHADOW_LIGHT: f32 = 0.30;
const FLOAT_SHADOW_Y: f32 = 24.0;
const FLOAT_SHADOW_BLUR: f32 = 52.0;

#[derive(Clone, Copy)]
pub(crate) struct Frame {
    pub(crate) node: NodeId,
    pub(crate) cut: NodeId,
    pub(crate) content: NodeId,
    pub(crate) ring: NodeId,
    /// The selection's ring inside the focus's, on the window both lit and
    /// selected: else one hid the other.
    pub(crate) mark: NodeId,
    /// Its title bar (crate::bars), over the content's top when it has one.
    pub(crate) bar: crate::bars::BarNodes,
}

/// How the windows are drawn: Bioma's default palette until the shell says
/// (`window_look` in stroma-scene-v1). Colours sRGB, as the scene takes
/// them; lengths logical.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// The focused window's ring, lit from this…
    pub ring_from: [f32; 4],
    /// …to this, along `ring_angle`.
    pub ring_to: [f32; 4],
    /// Every other window's ring.
    pub ring: [f32; 4],
    pub ring_width: f32,
    pub ring_angle: f32,
    pub radius: f32,
    /// The theme's primary (`glass_tint`): Stroma's own glass takes a hint
    /// of it, the lines between rooms are drawn in it.
    pub tint: [f32; 4],
}

/// Text on the theme's background: light on a dark one, dark on a light one
/// (Bioma's own two).
const LIGHT_INK: [f32; 3] = [0.92, 0.95, 0.90];
const DARK_INK: [f32; 3] = [0.118, 0.106, 0.086];

impl Look {
    /// The colour words and glyphs are drawn in over this look's background,
    /// `alpha` strong: the shell tells the background and not the text, and
    /// a light theme's hid what was always written light.
    pub fn ink(&self, alpha: f32) -> [f32; 4] {
        let [r, g, b, _] = self.ring;
        let light = 0.299 * r + 0.587 * g + 0.114 * b > 0.5;
        let [r, g, b] = if light { DARK_INK } else { LIGHT_INK };
        [r, g, b, alpha]
    }
}

impl Default for Look {
    /// Bioma's tokens: the rim, the outline, the background.
    fn default() -> Look {
        Look { ring_from: srgb(0x88a7_72ff), ring_to: srgb(0x4f64_3fff), ring: srgb(0x1216_0fff), ring_width: 2.0, ring_angle: 165.0, radius: 20.0, tint: srgb(0xb9de_6bff) }
    }
}

/// An sRGB colour, 0xRRGGBBAA, as the scene takes it (sRGB, 0…1).
pub fn srgb(c: u32) -> [f32; 4] {
    let channel = |shift: u32| f32::from(((c >> shift) & 0xff) as u8) / 255.0;
    [channel(24), channel(16), channel(8), channel(0)]
}

pub(crate) struct Win {
    pub(crate) toplevel: crate::window::Toplevel,
    pub(crate) frame: Frame,
    /// How tall its title bar is (crate::bars), 0 with none: its client is
    /// that much shorter than its frame, and that much lower.
    pub(crate) bar: f32,
    pub(crate) images: Vec<NodeId>,
    pub(crate) mapped: bool,
    /// The size last asked of the client.
    pub(crate) asked: Option<(i32, i32)>,
    /// The size its frame was last sent to.
    pub(crate) shape: Option<(f32, f32)>,
    /// The surfaces its last picture was made of (the root and its
    /// subsurfaces): what it takes with it when it leaves.
    parts: Vec<smithay::reexports::wayland_server::backend::ObjectId>,
    /// Its last picture's parts, from its geometry's corner: what a cast of
    /// it draws (crate::casting).
    pub(crate) pictures: Vec<crate::surfaces::Part>,
    /// The origin of the head it was last put on (crate::heads).
    pub(crate) origin: Option<(f32, f32)>,
    /// Its place in the layout as last told (an X11 window's).
    pub(crate) asked_place: Option<(i32, i32)>,
    /// Over its whole monitor (xdg fullscreen, or `toggle-fullscreen`).
    pub(crate) fullscreen: bool,
    /// It asked to come forward unasked by the person (an activation not
    /// earned): told as urgent until it has the focus.
    pub(crate) urgent: bool,
    /// A portal's dialog waiting for its parent before it is placed
    /// (App::hold_for_parent).
    held: bool,
    /// Placed again as a dialog after it was told its tiled size
    /// (App::dialog_named): put in the middle again at the size it draws
    /// once it has answered this configure, its first pictures being
    /// still the tiled size.
    centre_after: Option<smithay::utils::Serial>,
    /// When it first showed, while a title it is given late may still
    /// place it (App::placed_by_title); none once placed by hand.
    pub(crate) shown: Option<Instant>,
}

/// A bind with its key resolved to a keysym for this keymap.
/// How long after the overview leaves onto a window a drag let go there
/// is dropped: the window answers the drag's entering first.
const DROP_AFTER_MS: u64 = 150;
/// How long after a window first shows a title given to it still floats
/// or tiles it by the rules: a browser names a window a page opened (a
/// sign-in's) once the page has loaded, after it has shown (Zen: 60 ms
/// after, from a file; later over the network).
pub(crate) const LATE_TITLE: Duration = Duration::from_secs(5);
/// A touchpad's scroll distance that counts as one notch of a bound wheel.
const WHEEL_FINGER: f64 = 50.0;

/// The widths `cycle-width` steps through, shares of the screen.
const COLUMN_WIDTHS: [f64; 4] = [0.25, 1.0 / 3.0, 0.5, 2.0 / 3.0];

/// What a bind is pressed with: a key, a mouse button, or a step of the
/// wheel (-1 up, 1 down) or of a horizontal scroll (-1 left, 1 right).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Trigger {
    Key(Keysym),
    Button(u32),
    Wheel(i8),
    Tilt(i8),
}

/// A mouse button or the wheel by the name a bind gives it, as niri names
/// them; anything else is a key.
fn pointer_trigger(name: &str) -> Option<Trigger> {
    Some(match name.to_ascii_lowercase().as_str() {
        "mouseleft" => Trigger::Button(0x110),
        "mouseright" => Trigger::Button(0x111),
        "mousemiddle" => Trigger::Button(0x112),
        "mouseback" => Trigger::Button(0x113),
        "mouseforward" => Trigger::Button(0x114),
        "wheelscrollup" => Trigger::Wheel(-1),
        "wheelscrolldown" => Trigger::Wheel(1),
        "wheelscrollleft" => Trigger::Tilt(-1),
        "wheelscrollright" => Trigger::Tilt(1),
        _ => return None,
    })
}

/// What the key at this place gives on a US keyboard, unshifted: a bind
/// names its key as Bioma's Keybinds page records it, by place (the key
/// under Escape is `Grave`), where the layout in use may give another
/// symbol there (`backslash` in Italian, `dead_grave` in US international).
/// None for a letter pressed: a letter is the letter written on the key,
/// so Mod+Q stays Q on an AZERTY keyboard and fires from no other key.
fn us_sym_at(code: xkb::Keycode, pressed: Keysym) -> Option<Keysym> {
    thread_local! {
        static US: Option<xkb::Keymap> = xkb::Keymap::new_from_names(&xkb::Context::new(xkb::CONTEXT_NO_FLAGS), "", "", "us", "", None, xkb::KEYMAP_COMPILE_NO_FLAGS);
    }
    let letter = |k: Keysym| matches!(char::from_u32(k.raw()), Some(c) if k.raw() < 0x80 && c.is_ascii_alphabetic());
    if letter(pressed) {
        return None;
    }
    let sym = US.with(|us| us.as_ref().and_then(|m| m.key_get_syms_by_level(code, 0, 0).first().copied()))?;
    (sym != pressed && !letter(sym)).then_some(sym)
}

/// How far a press may stray and still be one, logical units.
pub(crate) const PRESS: f64 = 6.0;
/// How much wider than the others a selected window's ring is, logical
/// units: with the theme's primary, plain, it says selected at a glance.
const SELECTED_WIDTH: f32 = 1.0;

pub(crate) struct Key {
    pub(crate) mods: u8,
    pub(crate) trigger: Trigger,
    pub(crate) action: Action,
    when_locked: bool,
}

pub struct App {
    pub server: Server,
    pub backend: Backend,
    pub renderer: Renderer,
    /// The windows, every head's around its own origin (crate::heads).
    pub scene: Scene,
    /// The screens.
    pub heads: Vec<crate::heads::Head>,
    /// The renderer's target the next head gets.
    pub next_target: genoma_render::SurfaceId,
    pub fonts: Fonts,
    /// Lists that surfaces send instead of buffers (`stroma-scene-v1`).
    pub scene_protocol: SceneState,
    /// A layer surface changed what it shows.
    pub layers_dirty: bool,
    /// The monitors that show another's picture (crate::mirror).
    pub mirrors: crate::mirror::Mirrors,
    pub streaming: crate::streaming::Streaming,
    /// Heads where something they show changed since their last frame:
    /// what a head showing a fullscreen window is redrawn for, so it flips
    /// at the pace of what it shows (variable refresh follows the game),
    /// not at every change on the other heads or under that window.
    pub touched: HashSet<usize>,
    /// Asked to draw again once a head has waited `GATHER`.
    gathering: bool,
    /// The heads a shell's surface (a layer's) changed on.
    pub touched_by_shell: HashSet<usize>,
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
    pub(crate) keys: Vec<Key>,
    modes: HashMap<String, Vec<Key>>,
    mode: Option<String>,
    /// Keys whose press was a bind: their release is not the client's.
    suppressed: HashSet<u32>,
    /// Mouse buttons whose press ran a bind: their release is Stroma's too.
    pub(crate) suppressed_buttons: HashSet<u32>,
    /// Mod, Shift and the left button pressed on a window, where: let go
    /// there, it is selected (as Mod+Shift+S); dragged, it is moved as
    /// Mod and the button move it.
    select_press: Option<(WindowId, (f64, f64))>,
    /// A bound wheel's scroll not yet a whole notch.
    pub(crate) wheel: f64,
    /// The same for a bound horizontal scroll.
    pub(crate) tilt: f64,
    /// The wheel's 120ths, vertical and horizontal, its scroll factor left
    /// over: a fine wheel slowed down loses none of its steps.
    v120_rest: (f64, f64),
    pub(crate) windows: HashMap<WindowId, Win>,
    next_window: WindowId,
    /// Where the pointer is in the layout of the heads.
    pub pointer: (f64, f64),
    /// The surface the pointer is over, and its corner in the layout:
    /// what a pointer constraint holds the pointer to.
    pub pointer_focus: Option<(WlSurface, (f64, f64))>,
    /// The client whose pointer constraints and shortcut inhibitors were
    /// let go (Mod+Escape), until one of its surfaces is pressed.
    pub released: Option<smithay::reexports::wayland_server::backend::ClientId>,
    /// A floating window moved by hand (Mod and the left button): which,
    /// and where the pointer was.
    pub(crate) dragging: Option<(WindowId, (f64, f64))>,
    /// The windows' frames in the order last given to the scene.
    pub(crate) stacked: Vec<NodeId>,
    /// The plate under the scratchpad's windows (crate::scratchpad), and
    /// whether showing it took the pointer from a game.
    pub(crate) pad_plate: NodeId,
    /// Inside it, Genoma's lens, for `[scratchpad] glass = "lens"`.
    pub(crate) pad_lens: NodeId,
    pub(crate) pad_took_pointer: bool,
    /// The scratchpad, hidden, moved to wait past another monitor's
    /// edge: its plate and windows go there at once, not across.
    pub(crate) pad_jumps: bool,
    pub exit: bool,
    /// It ends for something that broke (crate::crash), not asked to.
    pub failed: bool,
    pub(crate) start: Instant,
    /// How long Stroma's own motion takes: the shell's pace once told.
    pub motion: Motion,
    /// Windows mapped and not arranged yet: they grow over `motion.open`.
    opening: HashSet<WindowId>,
    /// The terminals out of sight, each with the window that took its
    /// place (crate::swallow).
    pub(crate) swallowed: HashMap<WindowId, WindowId>,
    /// Windows leaving the screen: their frame, the pictures it still
    /// shows (kept until then) and when they go.
    closing: Vec<(NodeId, crate::surfaces::Kept, Instant)>,
    /// How the windows are drawn, and the one whose ring is lit now.
    pub(crate) look: Look,
    lit: Option<WindowId>,
    /// The window told it is the active one (xdg `activated`): the focused
    /// one, whatever the overview lights.
    active: Option<WindowId>,
    /// Every room seen at once (crate::overview).
    pub overview: crate::overview::Overview,
    /// The windows in the order they were last used (crate::switcher).
    pub(crate) switcher: crate::switcher::Switcher,
    /// The title bars' state: the button under the pointer, the last click.
    pub(crate) bars: crate::bars::Bars,
    /// The toplevels told the server draws their decorations
    /// (xdg-decoration): only they get a title bar.
    pub(crate) server_side: HashSet<WlSurface>,
    /// The windows out of focus behind the shell, by monitor
    /// (crate::soften).
    pub(crate) soften: crate::soften::Soften,
    /// Windows sent to another head, until they have arrived: each head
    /// they cross shows the part of them that is over it (`crossing_over`).
    crossing: HashMap<WindowId, Instant>,
    /// Frames drawn since the start; at rest this stops counting.
    pub frames: u64,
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
    /// When the last frame was drawn, for the renderer's waiting textures
    /// to go once none has been for a while (`TRIM_AFTER`); and whether a
    /// timer watches for that.
    drawn_at: Instant,
    trim_watch: bool,
    /// Where the headless backend hears that a frame is drawn.
    pub rendered_tx: Option<smithay::reexports::calloop::channel::Sender<Instant>>,
    /// The connections reading the event stream.
    pub subscribers: crate::ipc::Subscribers,
    /// The socket's connections still reading their request, oldest
    /// first, each by its number (crate::ipc).
    pub(crate) ipc_waiting: Vec<(u64, smithay::reexports::calloop::RegistrationToken)>,
    pub(crate) ipc_next: u64,
    /// The configuration as last read, told on the event stream.
    pub config_read: stroma_ipc::ConfigRead,
    /// The files whose change the next reading is for (crate::watch).
    pub(crate) config_files_changed: Vec<String>,
    /// The shell shows the combinations pressed (crate::keys_shown), and
    /// how many have been told.
    pub(crate) show_keys: bool,
    /// The pointer lit (crate::halo).
    pub(crate) halo: crate::halo::Halo,
    pub(crate) combos: u64,
    /// A window's pictures followed for the shell (crate::frames_watched).
    pub(crate) frames_watched: Option<crate::frames_watched::Watched>,
    pub popups: crate::popups::Popups,
    pub protocols: crate::protocols::Protocols,
    /// Programs' questions: capture and input (crate::permissions).
    pub permissions: crate::permissions::Permissions,
    /// The session written down and started again (crate::restore).
    pub restore: crate::restore::Restore,
    pub lock: crate::lock::Lock,
    pub effects: crate::effects::Effects,
    pub colour: crate::colour::Colour,
    pub output_management: crate::output_management::OutputManagement,
    pub cursor: crate::cursor::Cursor,
    /// The pointer grown to be found (crate::found).
    pub(crate) found: crate::found::Found,
    /// The modifiers kept, the keys held back (crate::access).
    pub(crate) keys_kept: crate::access::Keys,
    pub gamma: crate::gamma::Gamma,
    pub foreign_toplevels: crate::foreign_toplevel::ForeignToplevels,
    pub workspaces: crate::workspaces::Workspaces,
    /// `linux-drm-syncobj-v1`, where the kernel can wait on its points.
    pub syncobj: Option<smithay::wayland::drm_syncobj::DrmSyncobjState>,
    /// The pointer is on the monitors' cursor planes, not in the frames.
    pub cursor_on_planes: bool,
    /// The picture a drag of data carries (crate::dnd).
    pub(crate) drag_icon: crate::dnd::DragIcon,
    /// A window a drag carries (crate::tearoff).
    pub(crate) tear_off: crate::tearoff::TearOff,
    /// Programs' shortcuts (crate::shortcuts).
    pub(crate) shortcuts: crate::shortcuts::Shortcuts,
    /// The fingers on a touch screen (crate::touch).
    pub(crate) fingers: crate::touch::Fingers,
    /// What the fingers move (crate::gestures), and whether a touchpad's
    /// swipe or pinch is the program's under the pointer.
    pub(crate) gesture: Option<crate::gestures::Gesture>,
    pub(crate) swiping: bool,
    pub(crate) pinching: bool,
    /// A window resized by hand (crate::resize).
    pub(crate) resizing: Option<crate::resize::Resizing>,
    /// Windows on their way to another size (crate::reshape).
    pub(crate) reshaping: HashMap<WindowId, crate::reshape::Reshape>,
    /// A tiled window moved by hand (crate::moving), the placeholder
    /// where it would land, and the window drawn see-through meanwhile.
    pub(crate) moving: Option<crate::moving::Moving>,
    pub(crate) holder: Option<Frame>,
    /// The lines between rooms (crate::dividers), by monitor and gap.
    pub(crate) dividers: Vec<((stroma_space::MonitorId, usize), [NodeId; 2])>,
    /// Rooms' zones (crate::zones).
    pub(crate) zones: crate::zones::Zones,
    /// Groups of windows shown as tabs (crate::tabs).
    pub(crate) tabs: crate::tabs::Tabs,
    pub(crate) tissues: crate::tissues::Tissues,
    pub(crate) faint: Option<WindowId>,
    /// The rest of a tissue moved by hand with the window lifted, each
    /// where it stands from that window's corner (crate::moving).
    pub(crate) carried: Vec<(WindowId, (f32, f32))>,
    /// Its tray carried too: from that corner, and its size.
    pub(crate) carried_tray: Option<(NodeId, [f32; 4])>,
    /// Windows on their way into a hidden scratchpad, drawn whole until
    /// then.
    pub(crate) pad_leaving: HashMap<WindowId, Instant>,
    /// Windows drawn see-through: what is behind them frosted.
    pub(crate) see_through: HashSet<WindowId>,
    /// A frame is asked for on the beat the scene named: what moves at
    /// fewer frames a second than the screen's (a title bar's loader at
    /// 60), or an image still decoding.
    scene_waking: bool,
    /// Screen casts and the portal's sessions (crate::casting).
    pub(crate) casting: crate::casting::Casting,
    /// Stroma's portal backend, when it is served (crate::portal).
    pub portal: Option<crate::portal::Portal>,
    /// X11 programs: Xwayland's window manager, xwayland-shell, and what
    /// Stroma keeps of them (crate::xwayland).
    pub xwm: Option<smithay::xwayland::X11Wm>,
    pub xwayland_shell: smithay::wayland::xwayland_shell::XWaylandShellState,
    pub x11: crate::xwayland::X11,
    /// Run as a session (`--session`).
    pub session: bool,
    /// `STROMA_RECORD=<file>`: every input written there as it comes, a
    /// JSON line each, for `stroma msg replay`.
    recorder: Option<(std::fs::File, Instant)>,
}

/// Every item of a list cut to `r` (x0, y0, x1, y1).
pub(crate) fn cut_to(list: &mut genoma_render::DrawList, r: [f32; 4]) {
    let cut = |c: &mut [f32; 4]| {
        c[0] = c[0].max(r[0]);
        c[1] = c[1].max(r[1]);
        c[2] = c[2].min(r[2]);
        c[3] = c[3].min(r[3]);
    };
    list.rects.iter_mut().for_each(|i| cut(&mut i.clip));
    list.paths.iter_mut().for_each(|i| cut(&mut i.clip));
    list.images.iter_mut().for_each(|i| cut(&mut i.clip));
    list.shaders.iter_mut().for_each(|i| cut(&mut i.clip));
    list.texts.iter_mut().for_each(|i| cut(&mut i.clip));
    list.emitters.iter_mut().for_each(|i| cut(&mut i.params.clip));
}

/// A surface the pointer is over, and its corner on the screens.
type PointerTarget = (WlSurface, (f64, f64));

/// How long a transition takes. A spring has no duration: it is given the
/// time a critically damped one takes to come within a pixel in a thousand.
/// How long a portal's dialog waits for its program's window to be named
/// as its parent before it is placed without one (App::hold_for_parent):
/// GTK's portal names it a moment after its first commit.
const PARENT_WAIT: Duration = Duration::from_millis(60);
/// How long the first frame of a head at rest waits for the rest of what its
/// shell draws: a shell's surfaces that move of themselves (a wallpaper's
/// light, a widget) keep one beat and commit within this of each other, and
/// a frame begun at the first was made again for the second. A window's
/// frame, the pointer's, and any frame that follows another wait for nothing.
const GATHER: Duration = Duration::from_millis(1);
/// How long at rest before the renderer lets its waiting textures go.
const TRIM_AFTER: Duration = Duration::from_secs(1);

pub(crate) fn lasting(t: &Timing) -> Duration {
    let lasts = t.spring.map_or(t.duration, |sp| 9.2 / (sp.stiffness / sp.mass.max(1e-3)).sqrt());
    Duration::from_secs_f64(lasts + t.delay)
}

pub(crate) fn num(s: &mut Scene, n: NodeId, p: Prop, v: f32, t: Option<Timing>) {
    let _ = s.set(n, p, Value::Number(v), t);
}
pub(crate) fn col(s: &mut Scene, n: NodeId, p: Prop, c: [f32; 4]) {
    let _ = s.set(n, p, Value::Color(c), None);
}
pub(crate) fn text(s: &mut Scene, n: NodeId, p: Prop, t: &str) {
    let _ = s.set(n, p, Value::Text(t.to_owned()), None);
}
/// A window's corners: the look's; square when it is the whole screen; on a
/// scratchpad, which it fills to just inside its outline, round as that is
/// there (Akusen, 2026-12-15: square, they stuck out of it).
/// How long a configuration not read at the start waits for a shell to
/// say so before Stroma's own notification does.
const CONFIG_WAIT: Duration = Duration::from_secs(10);

fn corners(look: &Look, fullscreen: bool, pad: bool) -> f32 {
    match (fullscreen, pad) {
        (false, _) => look.radius,
        (true, false) => 0.0,
        (true, true) => (look.radius - crate::scratchpad::PAD_INSET).max(0.0),
    }
}

/// Placed by its own offsets, not by the layout engine.
pub(crate) fn overlay(s: &mut Scene, n: NodeId) {
    let _ = s.set(n, Prop::Overlay, Value::Bool(true), None);
    text(s, n, Prop::Attach, "corner");
}

/// The frost's Gaussian, physical pixels. A setting, later.
pub(crate) const GLASS: f32 = 18.0;

/// The alpha of a see-through window's picture from which what is behind
/// it is frosted whole; less, the frost fades with it, and where the
/// picture is empty there is none (`App::frost_mask`).
const FROST_FULL_AT: f32 = 0.5;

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
        heads: Vec<crate::heads::HeadSpec>,
        protocols: crate::protocols::Protocols,
    ) -> App {
        let c = config.config();
        let space = Space::new(stroma_space::Settings { gap: c.layout.gap, column: c.layout.column, room_gap: c.layout.room_gap, centre_single: c.layout.center_single_column, layout: layout_of(c.layout.mode), ..Default::default() });
        let mut scene = Scene::new(fonts.clone());
        // The title bars' buttons (crate::bars).
        scene.set_icon_dirs(crate::overview::icon_dirs());
        let (pad_plate, pad_lens) = crate::scratchpad::new_plate(&mut scene);
        let scene_protocol = SceneState::new(&server.handle, fonts.clone());
        let cursor = crate::cursor::Cursor::new(&c.input.cursor);
        let mut motion = Motion::default();
        motion.configured(&c.timing, c.accessibility.reduced_motion);
        let lock = crate::lock::Lock::new(&server.handle);
        let effects = crate::effects::Effects::new(&server.handle);
        let colour = crate::colour::Colour::new(&server.handle);
        crate::screencopy::global(&server.handle);
        crate::output_management::global(&server.handle);
        crate::gamma::global(&server.handle);
        crate::tearing::global(&server.handle);
        crate::tearoff::global(&server.handle);
        crate::virtual_pointer::global(&server.handle);
        crate::foreign_toplevel::global(&server.handle);
        crate::workspaces::global(&server.handle);
        let syncobj = crate::sync::global(&server.handle, &renderer);
        let server_handle = server.handle.clone();
        let mut app = App {
            server,
            backend,
            renderer,
            scene,
            heads: Vec::new(),
            next_target: crate::SCREEN,
            fonts: fonts.clone(),
            scene_protocol,
            layers_dirty: false,
            touched: HashSet::new(),
            touched_by_shell: HashSet::new(),
            gathering: false,
            layer_parts: HashMap::new(),
            layer_keys: None,
            layer_wants: HashMap::new(),
            surfaces,
            space,
            config,
            socket_path,
            keys: Vec::new(),
            modes: HashMap::new(),
            mode: None,
            suppressed: HashSet::new(),
            suppressed_buttons: HashSet::new(),
            select_press: None,
            wheel: 0.0,
            tilt: 0.0,
            v120_rest: (0.0, 0.0),
            windows: HashMap::new(),
            next_window: 0,
            pointer: (0.0, 0.0),
            pointer_focus: None,
            released: None,
            dragging: None,
            moving: None,
            holder: None,
            dividers: Vec::new(),
            zones: Default::default(),
            tabs: Default::default(),
            tissues: Default::default(),
            faint: None,
            carried: Vec::new(),
            carried_tray: None,
            pad_leaving: HashMap::new(),
            see_through: HashSet::new(),
            scene_waking: false,
            pad_jumps: false,
            stacked: Vec::new(),
            pad_plate,
            pad_lens,
            pad_took_pointer: false,
            exit: false,
            failed: false,
            start: Instant::now(),
            motion,
            opening: HashSet::new(),
            swallowed: HashMap::new(),
            reshaping: HashMap::new(),
            closing: Vec::new(),
            look: Look::default(),
            lit: None,
            active: None,
            overview: Default::default(),
            switcher: Default::default(),
            bars: Default::default(),
            server_side: HashSet::new(),
            soften: Default::default(),
            crossing: HashMap::new(),
            frames: 0,
            tally: (0, 0.0, Instant::now(), 0, 0),
            late: 0,
            wakeups: 0,
            asked: false,
            last_frame: None,
            drawn_at: Instant::now(),
            trim_watch: false,
            rendered_tx: None,
            subscribers: Default::default(),
            ipc_waiting: Vec::new(),
            config_read: Default::default(),
            config_files_changed: Vec::new(),
            show_keys: false,
            halo: Default::default(),
            combos: 0,
            frames_watched: None,
            ipc_next: 0,
            permissions: Default::default(),
            restore: Default::default(),
            popups: Default::default(),
            protocols,
            lock,
            effects,
            colour,
            output_management: Default::default(),
            cursor,
            found: Default::default(),
            keys_kept: Default::default(),
            gamma: Default::default(),
            foreign_toplevels: Default::default(),
            workspaces: Default::default(),
            syncobj,
            cursor_on_planes: false,
            drag_icon: Default::default(),
            tear_off: Default::default(),
            fingers: Default::default(),
            gesture: None,
            swiping: false,
            pinching: false,
            shortcuts: Default::default(),
            resizing: None,
            casting: Default::default(),
            mirrors: Default::default(),
            streaming: Default::default(),
            portal: None,
            xwm: None,
            xwayland_shell: smithay::wayland::xwayland_shell::XWaylandShellState::new::<App>(&server_handle),
            x11: Default::default(),
            session: false,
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
        for h in heads {
            app.add_head(h);
        }
        app.apply_mirrors();
        // On the screens, the pointer starts in the middle of the first.
        if let (Backend::Tty(_), Some(h)) = (&app.backend, app.heads.first()) {
            app.pointer = (f64::from(h.size.0) / 2.0, f64::from(h.size.1) / 2.0);
        }
        app
    }

    // Configuration.

    fn resolve(&self, binds: &[Bind]) -> Vec<Key> {
        let mod_key = self.backend.mod_key();
        // Where Mod is Alt (nested in a compositor that keeps Super), a
        // key written with Mod wins over the same written with Alt:
        // Mod+Tab stays the overview, Alt+Tab is not the switcher there.
        let mut binds: Vec<&Bind> = binds.iter().collect();
        binds.sort_by_key(|b| b.chord.mods & mods::MOD == 0);
        binds
            .into_iter()
            .filter_map(|b| {
                let trigger = match pointer_trigger(&b.chord.key) {
                    Some(t) => t,
                    None => {
                        let sym = xkb::keysym_from_name(&b.chord.key, xkb::KEYSYM_CASE_INSENSITIVE);
                        if sym.raw() == 0 {
                            log::warn!("no key named `{}`", b.chord.key);
                            return None;
                        }
                        Trigger::Key(sym)
                    }
                };
                let m = b.chord.mods;
                let m = if m & mods::MOD != 0 { (m & !mods::MOD) | mod_key } else { m };
                Some(Key { mods: m, trigger, action: b.action.clone(), when_locked: b.when_locked })
            })
            .collect()
    }

    /// The rooms the config declares, on their monitors. One removed from
    /// the config stays until it is emptied and left.
    /// A room naming no monitor goes on the first head.
    pub(crate) fn declare_rooms(&mut self, head: usize) {
        let Some(h) = self.heads.get(head) else { return };
        let (name, monitor) = (h.name.clone(), h.monitor);
        let c = self.config.config();
        let rooms = c.rooms.clone();
        // Its rooms' layout: its own config's, else every room's.
        let layout = c.layout.monitors.get(&name).copied().or_else(|| c.monitors.iter().filter(|m| m.name == name).find_map(|m| m.layout)).unwrap_or(c.layout.mode);
        self.space.set_monitor_layout(monitor, layout_of(layout));
        for d in rooms.iter().filter(|d| d.monitor.as_ref().map_or(head == 0, |m| *m == name)) {
            if let Some(room) = self.space.declare_room(monitor, &d.name)
                && let Some(l) = d.layout
            {
                self.space.set_room_layout(room, layout_of(l));
            }
            if let (Some(room), Some(p)) = (self.space.room_named(&d.name), &d.preset)
                && self.space.room(room).is_some_and(|r| r.preset().unwrap_or("none") != p)
            {
                self.give_preset(room, p);
            }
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

    /// The configuration read again, or not (`error`): told on the event
    /// stream, and a shell listening says it. Without one, a desktop
    /// notification says a file that could not be read, and the reading
    /// after that one that could; a reading like the last says nothing.
    pub(crate) fn config_was_read(&mut self, error: Option<&str>) {
        let was_wrong = self.config_read.error.is_some();
        self.config_read.reloads += 1;
        self.config_read.error = error.map(crate::notice::reason);
        self.config_read.changed = std::mem::take(&mut self.config_files_changed);
        if self.subscribers.shell_listens() {
            return;
        }
        match error {
            Some(e) => crate::notice::tell("Stroma's configuration not read", &format!("{} The last one read stays.", crate::notice::reason(e))),
            None if was_wrong => crate::notice::tell("Stroma's configuration read", "Its files are read again as they are now."),
            None => {}
        }
    }

    /// The configuration could not be read at the start (the defaults
    /// stand in): told on the event stream; a notification says it if no
    /// shell has come to listen by `CONFIG_WAIT`.
    pub fn config_unread_at_start(&mut self, problem: &str) {
        self.config_read.error = Some(crate::notice::reason(problem));
        let timer = smithay::reexports::calloop::timer::Timer::from_duration(CONFIG_WAIT);
        let _ = self.server.events.insert_source(timer, |_, _, app: &mut App| {
            if app.config_read.reloads == 0 && !app.subscribers.shell_listens()
                && let Some(e) = app.config_read.error.clone()
            {
                crate::notice::tell("Stroma's configuration not read", &format!("{e} Stroma started with its defaults."));
            }
            smithay::reexports::calloop::timer::TimeoutAction::Drop
        });
    }

    fn reload_config(&mut self) {
        let presets = self.config.config().presets.clone();
        let tissues = self.config.config().tissues.clone();
        let mirrored = self.mirrors_asked();
        let read = self.config.reload();
        self.config_was_read(read.as_ref().err().map(String::as_str));
        if let Err(e) = read {
            // The last good config stays.
            log::error!("config not reloaded: {e}");
            return;
        }
        let c = self.config.config().clone();
        self.space.settings.gap = c.layout.gap;
        self.space.settings.column = c.layout.column;
        self.space.settings.room_gap = c.layout.room_gap;
        self.space.settings.centre_single = c.layout.center_single_column;
        self.space.settings.layout = layout_of(c.layout.mode);
        if let Some(k) = self.server.seat.get_keyboard()
            && let Err(e) = k.set_xkb_config(self, crate::server::xkb(&c.input.keyboard))
        {
            log::error!("keyboard {}: {e}", c.input.keyboard.layout);
        }
        self.bind_keys();
        self.apply_numlock();
        self.apply_background();
        self.motion.configured(&c.timing, c.accessibility.reduced_motion);
        if !c.accessibility.sticky_keys {
            self.let_kept_go();
        }
        // A colour filter comes or goes, and the pointer's plane with it.
        if !self.heads.is_empty() {
            self.place_cursor();
        }
        self.layers_dirty = true;
        self.backend.redraw();
        if let Backend::Tty(t) = &mut self.backend {
            t.set_up_devices(&c.input);
        }
        self.cursor.configure(&c.input.cursor);
        self.announce_xsettings();
        let ids: Vec<WindowId> = self.windows.keys().copied().collect();
        for id in ids {
            self.shade(id);
        }
        for i in 0..self.heads.len() {
            self.declare_rooms(i);
        }
        self.presets_changed(&presets);
        self.apply_scales();
        self.apply_streaming();
        if self.place_heads() {
            // Arranges and applies the refresh too.
            self.heads_changed();
        } else {
            self.arrange();
            self.apply_vrr();
            self.apply_modes();
        }
        // Asked otherwise in the config: that is the last word.
        if self.mirrors_asked() != mirrored {
            self.mirrors.now = None;
        }
        self.apply_mirrors();
        self.tissues_declared(&tissues);
        log::info!("config reloaded");
    }

    // Windows.

    pub fn window_opened(&mut self, toplevel: crate::window::Toplevel) {
        self.next_window += 1;
        let id = self.next_window;
        let frame = self.new_frame();
        self.windows.insert(id, Win { toplevel, frame, images: Vec::new(), mapped: false, asked: None, shape: None, parts: Vec::new(), pictures: Vec::new(), origin: None, asked_place: None, fullscreen: false, urgent: false, held: false, centre_after: None, shown: None, bar: 0.0 });
        self.order();
    }

    /// A window's frame, not shown until its first picture: its pictures
    /// go in `content`, cut to the frame's corners, and its ring is drawn
    /// over them, unlit.
    pub(crate) fn new_frame(&mut self) -> Frame {
        let look = self.look;
        let s = &mut self.scene;
        let frame = s.create(Kind::Box, Role::None);
        overlay(s, frame);
        // Said, so that leaving fades from it: a value never set is not
        // animated from, it is jumped to.
        num(s, frame, Prop::Opacity, 1.0, None);
        let _ = s.set(frame, Prop::Present, Value::Bool(false), None);
        let cut = s.create(Kind::Capsule, Role::None);
        overlay(s, cut);
        col(s, cut, Prop::Fill, [0.07, 0.075, 0.10, 1.0]);
        num(s, cut, Prop::Radius, look.radius, None);
        let _ = s.set(cut, Prop::Clip, Value::Bool(true), None);
        s.append(frame, cut);
        let content = s.create(Kind::Box, Role::None);
        overlay(s, content);
        s.append(cut, content);
        let ring = s.create(Kind::Capsule, Role::None);
        overlay(s, ring);
        num(s, ring, Prop::Radius, look.radius, None);
        num(s, ring, Prop::Stroke, look.ring_width, None);
        let _ = s.set(ring, Prop::RimAngle, Value::Number(look.ring_angle), None);
        col(s, ring, Prop::RimTop, look.ring);
        col(s, ring, Prop::RimBottom, look.ring);
        s.append(frame, ring);
        // Pinned to the frame's edges, so it follows its size: no width
        // of its own.
        let mark = s.create(Kind::Capsule, Role::None);
        let _ = s.set(mark, Prop::Overlay, Value::Bool(true), None);
        let _ = s.set(mark, Prop::Present, Value::Bool(false), None);
        s.append(frame, mark);
        // The title bar inside the cut, over the content: its top corners
        // the window's.
        let bar = crate::bars::new_bar(s, cut, look);
        Frame { node: frame, cut, content, ring, mark, bar }
    }

    /// A frame's size, its content's and its ring's with it.
    pub(crate) fn size_frame(s: &mut Scene, f: Frame, w: f32, h: f32, g: Option<Timing>) {
        for n in [f.node, f.cut, f.ring] {
            num(s, n, Prop::Width, w, g);
            num(s, n, Prop::Height, h, g);
        }
        // The content under its title bar, the bar's height lower.
        let bar = match s.value(f.content, Prop::OffsetY) {
            Some(Value::Number(b)) => b,
            _ => 0.0,
        };
        num(s, f.content, Prop::Width, w, g);
        num(s, f.content, Prop::Height, (h - bar).max(0.0), g);
        crate::bars::fit_bar(s, f.bar, w);
    }

    /// A window's ring as its focus and state say: lit along the look's
    /// angle when it is the focused one, the others' colour when not, gone
    /// with its corners when it is fullscreen.
    pub(crate) fn ring_of(&mut self, id: WindowId) {
        let Some(win) = self.windows.get(&id) else { return };
        let (f, full) = (win.frame, win.fullscreen);
        let pad = self.space.in_pad(id);
        let lit = self.lit == Some(id);
        // Selected (plan, phase 9): the theme's primary, plain and a little
        // wider, not the focus's light (Akusen 2026-12-14: a fainter light
        // did not show). The focused window selected too keeps the focus's,
        // and the selection's goes inside it, concentric (Akusen
        // 2026-12-14: lit, a selected window did not look selected).
        let chosen = self.space.selection().contains(&id);
        let selected = !lit && chosen;
        let look = self.look;
        let s = &mut self.scene;
        let radius = corners(&look, full, pad);
        num(s, f.cut, Prop::Radius, radius, None);
        num(s, f.ring, Prop::Radius, radius, None);
        num(s, f.ring, Prop::Stroke, if selected { look.ring_width + SELECTED_WIDTH } else { look.ring_width }, None);
        let _ = s.set(f.ring, Prop::RimAngle, Value::Number(look.ring_angle), None);
        let _ = s.set(f.ring, Prop::Present, Value::Bool(!full && look.ring_width > 0.0), None);
        let (top, bottom) = if lit {
            (look.ring_from, look.ring_to)
        } else if selected {
            (look.tint, look.tint)
        } else {
            (look.ring, look.ring)
        };
        col(s, f.ring, Prop::RimTop, top);
        col(s, f.ring, Prop::RimBottom, bottom);
        crate::bars::light_bar(s, f.bar, lit, look);
        let marked = lit && chosen && !full && look.ring_width > 0.0;
        let _ = s.set(f.mark, Prop::Present, Value::Bool(marked), None);
        if marked {
            let inset = look.ring_width;
            for edge in [Prop::Left, Prop::Right, Prop::Top, Prop::Bottom] {
                num(s, f.mark, edge, inset, None);
            }
            num(s, f.mark, Prop::Radius, (radius - inset).max(0.0), None);
            num(s, f.mark, Prop::Stroke, look.ring_width + SELECTED_WIDTH, None);
            col(s, f.mark, Prop::RimTop, look.tint);
            col(s, f.mark, Prop::RimBottom, look.tint);
        }
        self.shade(id);
    }

    /// A window's opacity as the config says, with the focus (lit) or
    /// without, a program's rule first; whole when fullscreen. The scene
    /// multiplies each picture's alpha, so the frame's dark ground under
    /// them goes while the window is see-through: else it would show
    /// through instead of what is behind.
    fn shade(&mut self, id: WindowId) {
        let Some(win) = self.windows.get(&id) else { return };
        let (f, full) = (win.frame, win.fullscreen);
        let lit = self.lit == Some(id);
        let c = self.config.config();
        // Nor is a video put aside see-through.
        let opacity = if full || self.space.is_pinned(id) {
            1.0
        } else if lit {
            let (title, app_id) = win.toplevel.title_and_app();
            let dialog = win.toplevel.is_dialog();
            c.rules.iter().rev().filter(|r| r.matches(&app_id, &title, dialog)).find_map(|r| r.opacity).unwrap_or(c.window.opacity_focused)
        } else {
            c.window.opacity_unfocused
        };
        // Moved by hand, its tissue carried with it as faint.
        let faint = if self.faint == Some(id) || (self.faint.is_some() && self.carried.iter().any(|(w, _)| *w == id)) { crate::moving::FAINT } else { 1.0 };
        let opacity = opacity.clamp(0.0, 1.0) as f32 * faint;
        // Focus moving from one window to another: their opacities change
        // over the moving time, not at once.
        let soft = Some(self.motion.moving);
        // See-through, what is behind it frosted as the shell's glass is
        // (STROMA_NO_GLASS: none, to measure what it costs).
        if opacity < 1.0 {
            self.see_through.insert(id);
        } else {
            self.see_through.remove(&id);
        }
        let s = &mut self.scene;
        num(s, f.content, Prop::Opacity, opacity, soft);
        num(s, f.bar.bar, Prop::Opacity, (opacity - crate::bars::SHEER).max(0.0), soft);
        col(s, f.cut, Prop::Fill, [0.07, 0.075, 0.10, if opacity < 1.0 { 0.0 } else { 1.0 }]);
    }

    /// The frost behind a see-through window, cut to where its picture is
    /// there: a client emptying its window shows what is behind as it is,
    /// not a frosted pane with nothing on it. Steam's windows (X11, with an
    /// alpha) go clear before they close, and their frost stood alone a
    /// moment, on niri and Umbriel too, which frost the window's whole
    /// shape as Stroma did (Akusen, 2026-12-09). `rect` is the frost's,
    /// where the frame was measured. A window of one surface only: of
    /// several, the others may paint where the first is clear (a video in
    /// a subsurface), and its frost stays whole.
    pub(crate) fn frost_mask(&self, id: WindowId, rect: [f32; 4], o: (f32, f32)) -> Option<genoma_render::Mask> {
        if self.reshaping.contains_key(&id) {
            return None;
        }
        let win = self.windows.get(&id)?;
        // A title bar is Stroma's, over no picture: cut to the client's, the
        // frost left the bar showing the wallpaper sharp through it (Akusen,
        // 2026-12-18: "sfondo troppo chiaro"). The whole shape is frosted.
        if win.bar > 0.0 {
            return None;
        }
        let [picture] = win.pictures.as_slice() else { return None };
        let e = self.scene.extent(*win.images.first()?)?;
        let (x, y, w, h) = (e[0] - o.0, e[1] - o.1, e[2], e[3]);
        if w <= 0.0 || h <= 0.0 {
            return None;
        }
        // Of the picture's part shown, then of its whole buffer.
        let [u0, v0, u1, v1] = picture.uv;
        let (u, v) = (|t: f32| u0 + t * (u1 - u0), |t: f32| v0 + t * (v1 - v0));
        let uv = [u((rect[0] - x) / w), v((rect[1] - y) / h), u((rect[0] + rect[2] - x) / w), v((rect[1] + rect[3] - y) / h)];
        Some(genoma_render::Mask { key: picture.key, uv: Some(uv), full_at: FROST_FULL_AT })
    }

    /// The focused window's ring lit, the one lit before put out: only
    /// when the focus moved, so a frame at rest stays at rest.
    pub(crate) fn relight(&mut self) {
        self.reactivate();
        // In the overview the window under the pointer is the one lit: it
        // has the focus too (`overview_focus`), until a key or the wheel
        // takes it elsewhere; then the pointer is on none until it moves.
        // Where the focus does not follow the pointer, or a window to share
        // is being chosen, it is lit and no more.
        if self.overview_focuses() && self.overview.hovered != self.space.focused() {
            self.overview.hovered = None;
        }
        let focused = if self.overview.open { self.overview.hovered.or(self.space.focused()) } else { self.space.focused() };
        let now = focused.filter(|id| self.windows.get(id).is_some_and(|w| w.mapped));
        if now == self.lit {
            return;
        }
        let before = std::mem::replace(&mut self.lit, now);
        for id in [before, now].into_iter().flatten() {
            self.ring_of(id);
        }
        self.backend.redraw();
    }

    /// The focused window told it is the active one, the one before told it
    /// no longer is. Every window opens told it is (it opens focused); left
    /// so, a program with two windows (Telegram and its picture viewer)
    /// never heard its first was active again when the second closed, and
    /// took no keys there (Akusen, 2026-12-09).
    fn reactivate(&mut self) {
        let now = self.space.focused().filter(|id| self.windows.get(id).is_some_and(|w| w.mapped));
        if now == self.active {
            return;
        }
        let before = std::mem::replace(&mut self.active, now);
        if let Some(w) = before.and_then(|id| self.windows.get(&id)) {
            w.toplevel.set_activated(false);
        }
        if let Some(w) = now.and_then(|id| self.windows.get(&id)) {
            w.toplevel.set_activated(true);
        }
    }

    /// How the shell would have the windows drawn (`window_look`): every
    /// window drawn so again.
    pub fn window_look(&mut self, look: Look) {
        if look == self.look {
            return;
        }
        self.look = look;
        let ids: Vec<WindowId> = self.windows.keys().copied().collect();
        for id in ids {
            self.ring_of(id);
        }
        // The strips of tabs already drawn are of the old theme until the
        // windows are next laid out.
        if self.tabs.any() {
            self.arrange();
        }
        // A light theme or a dark one: the floating windows' shadow with it.
        self.order();
        self.backend.redraw();
    }

    /// The colour the shell would have Stroma's own glass hint at
    /// (`glass_tint`): the scratchpad's plate tinted again.
    pub fn glass_tint(&mut self, tint: [f32; 4]) {
        if tint == self.look.tint {
            return;
        }
        self.look.tint = tint;
        self.place_pad_plate(None);
        self.recolour_dividers();
        // A selected window's ring is drawn in it.
        let selected: Vec<WindowId> = self.space.selection().iter().copied().filter(|id| self.windows.contains_key(id)).collect();
        for id in selected {
            self.ring_of(id);
        }
        self.backend.redraw();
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
        let parent = self.windows[&id].toplevel.is_dialog();
        let (mut floating, mut room, mut size, mut monitor, mut width, mut fullscreen, mut rack) = (None, None, None, None, None, None, None);
        let mut pinned = None;
        // The last rule that says a thing wins it.
        for r in self.config.config().rules.iter().rev().filter(|r| r.matches(&app_id, &title, parent)) {
            floating = floating.or(r.floating);
            pinned = pinned.or(r.pinned);
            room = room.or(r.room.clone());
            size = size.or(r.size);
            monitor = monitor.or(r.monitor.clone());
            width = width.or(r.width);
            rack = rack.or(r.rack);
            fullscreen = fullscreen.or(r.fullscreen);
            if r.group == Some(true) {
                self.tabs.wanting.insert(id);
            }
        }
        // A window of a program started again with the session: where its
        // window was, over what the rules say.
        let back = if parent { None } else { self.coming_back(&app_id) };
        if let Some(b) = &back {
            floating = Some(b.floating);
            pinned = Some(b.pinned);
            size = b.size.map(|s| [s.w, s.h]).or(size);
            width = b.width.or(width);
            fullscreen = if b.fullscreen { Some(true) } else { fullscreen };
        }
        let (min, max) = self.windows[&id].toplevel.limits();
        let fixed = max.0 > 0 && max.1 > 0 && min == max;
        let pinned = pinned.unwrap_or_else(|| stroma_config::is_picture_in_picture(&title));
        let floating = pinned || floating.unwrap_or(parent || fixed);
        // A room by name, else the room a named monitor shows.
        let room = room.and_then(|n| self.space.room_named(&n)).or_else(|| {
            let name = monitor?;
            let m = self.space.monitors().iter().find(|m| m.name == name)?.id;
            self.space.active_room(m)
        });
        let room = back.as_ref().and_then(|b| b.room).or_else(|| self.pad_of_kin(id)).or(room);
        // Given back with its room's zones.
        if let (Some(r), Some(p)) = (room, back.as_ref().and_then(|b| b.preset.clone()))
            && self.space.room(r).is_some_and(|x| x.preset() != Some(&p))
        {
            self.give_preset(r, &p);
        }
        // A tab pulled off its strip: floating while the drag carries it,
        // from the room under the pointer, whatever the rules say.
        let torn = self.opens_torn(id);
        if torn && !floating {
            self.tile_torn();
        }
        let floating = floating || torn;
        let (room, fullscreen, pinned) = if torn { (None, None, false) } else { (room, fullscreen, pinned) };
        // A new window opens on the head the pointer is on.
        let head = self.pointer_head();
        self.space.set_active_monitor(self.heads[head].monitor);
        self.opening_in(id, room);
        let screen = self.heads[head].size;
        // A dialog a rule racks: beside its program's window.
        let beside = if rack == Some(true) { self.windows[&id].toplevel.parent().and_then(|p| self.parent_window(p)) } else { None };
        let racked = beside.is_some_and(|parent| {
            // Of one size, as long as that along the rack.
            let length = fixed.then(|| self.space.rack_length(parent, Size { w: max.0 as f64, h: max.1 as f64 })).flatten();
            self.space.open_in_rack(id, parent, length).is_some()
        });
        // One a terminal's program opened: in the terminal's place.
        let terminal = if racked || floating || room.is_some() || back.is_some() { None } else { self.terminal_of(id) };
        if racked {
            log::debug!("window {id}: racked");
        } else if terminal.is_some_and(|t| self.swallow(id, t)) {
        } else if floating {
            let size = size.map(|[w, h]| Size { w, h }).or(fixed.then_some(Size { w: max.0 as f64, h: max.1 as f64 }));
            // Without a size of the rule's, the client chooses: told none.
            let placeholder = size.unwrap_or(Size { w: screen.0 as f64 * 0.5, h: screen.1 as f64 * 0.5 });
            // Pinned over the monitor of its room, else the pointer's.
            let over = room.and_then(|r| self.space.monitor_of_room(r)).unwrap_or(self.heads[head].monitor);
            match room {
                _ if pinned => self.space.open_pinned(id, over, placeholder),
                Some(r) => self.space.open_floating_in(id, r, placeholder),
                None => self.space.open_floating(id, placeholder),
            };
            if let Some(s) = size {
                let win = self.windows.get_mut(&id).expect("found above");
                let asked = (s.w.round() as i32, s.h.round() as i32);
                win.asked = Some(asked);
                win.asked_place = None;
                win.toplevel.ask(asked, (0, 0));
            }
        } else {
            // Over a scratchpad shown, a window opens in it.
            let pad = self.space.pad_shown().filter(|m| *m == self.heads[head].monitor).and_then(|m| {
                let area = self.space.pad_area(m, true)?;
                let view = self.view(head);
                let (lx, ly) = self.heads[head].local(self.pointer.0, self.pointer.1);
                area.contains(Point { x: lx + view.x, y: ly + view.y }).then(|| self.space.pad()).flatten()
            });
            // A window given back with the session: among its room's
            // windows back already, as it was among them.
            let saved = back.as_ref().and_then(|b| b.spot);
            let at = room.zip(saved).and_then(|(r, s)| Some((r, self.spot_back(r, s)?)));
            match (at, room.or(pad)) {
                (Some((r, (zone, spot))), _) => self.space.open_at(id, r, zone, spot),
                (None, Some(r)) => self.space.open_in(id, r),
                (None, None) => self.space.open(id),
            };
            if let Some(s) = saved {
                self.given_back(id, s);
            }
            if let Some(w) = width {
                self.space.set_window_width(id, w);
            }
            // Its height in its column and its dwindle cut, as a hand had
            // set them; its room laid out as it was.
            if let Some(b) = back.as_ref() {
                if let Some(h) = b.height {
                    self.space.set_column_heights(id, &[(id, h)]);
                }
                if let Some(s) = b.split {
                    self.space.set_window_split(id, s);
                }
                if let (Some(l), Some(r)) = (b.layout, self.space.place(id).map(|p| p.room))
                    && self.space.room(r).is_some_and(|x| x.zone_count() == 1 && x.layout() != l)
                {
                    self.space.set_room_layout(r, l);
                }
            }
        }
        // Fullscreen asked for before it was placed: the space learns it now.
        if self.windows.get(&id).is_some_and(|w| w.fullscreen) {
            self.space.set_fullscreen(id, true);
        }
        if fullscreen == Some(true) {
            let surface = root.clone();
            self.set_fullscreen(&surface, true);
        }
        if let Some(b) = &back {
            self.rooms_in_order(&b.monitor);
        }
        self.note_parent(id);
        self.order();
        self.arrange();
        self.join_stream(id);
    }

    /// The scratchpad shown, when the program of a new window is at work in
    /// it: its dialogs, and the windows it opens from there, open there too,
    /// whatever room a rule gives the program. Telegram's picture viewer, a
    /// fullscreen window that names no parent, went to the room of
    /// Telegram's rule, on another monitor (Akusen, 2026-12-15).
    fn pad_of_kin(&self, id: WindowId) -> Option<stroma_space::RoomId> {
        self.space.pad_shown()?;
        let pad = self.space.pad()?;
        let here = |w: &WindowId| self.space.room_of(*w) == Some(pad);
        if let Some(parent) = self.windows.get(&id)?.toplevel.parent().and_then(|p| self.parent_window(p)) {
            return here(&parent).then_some(pad);
        }
        let at_work = self.space.focused().filter(here)?;
        (self.pid_of(id)? == self.pid_of(at_work)?).then_some(pad)
    }

    /// The process a window is of: an X11 one says, its client being
    /// Xwayland.
    pub(crate) fn pid_of(&self, id: WindowId) -> Option<i32> {
        let t = &self.windows.get(&id)?.toplevel;
        if let Some(x) = t.x11() {
            return x.pid().map(|p| p as i32);
        }
        let client = self.server.handle.get_client(smithay::reexports::wayland_server::Resource::id(t.wl_surface())).ok()?;
        client.get_credentials(&self.server.handle).ok().map(|c| c.pid)
    }

    /// The space told which window `id` is a dialog of, so it stays over
    /// that one (a file chooser's "replace?" under the chooser it asks
    /// for, Akusen 2026-12-14).
    fn note_parent(&mut self, id: WindowId) {
        let parent = self.windows.get(&id).and_then(|w| w.toplevel.parent()).and_then(|p| self.parent_window(p));
        self.space.set_parent(id, parent);
    }

    /// A portal's dialog with no parent at its first commit: placed when
    /// the program's window is named over it, or after `PARENT_WAIT`
    /// without one (the program named none). GTK's portal commits its file
    /// chooser first and names the parent only after (xdg-foreign), in a
    /// read of its own; placed at once, the chooser was told the tiled size
    /// and kept it (Figma's export, Akusen 2026-12-12). True: held.
    pub fn hold_for_parent(&mut self, t: &smithay::wayland::shell::xdg::ToplevelSurface) -> bool {
        let Some(id) = self.window_of(t.wl_surface()) else { return false };
        let Some(win) = self.windows.get_mut(&id) else { return false };
        if win.held {
            return true;
        }
        if t.parent().is_some() || !crate::window::is_portal(&win.toplevel.title_and_app().1) {
            return false;
        }
        win.held = true;
        let held = t.clone();
        let timer = smithay::reexports::calloop::timer::Timer::from_duration(PARENT_WAIT);
        let _ = self.server.events.insert_source(timer, move |_, _, app: &mut App| {
            app.place_held(&held);
            smithay::reexports::calloop::timer::TimeoutAction::Drop
        });
        true
    }

    /// A held dialog placed and told its first configure (once).
    fn place_held(&mut self, t: &smithay::wayland::shell::xdg::ToplevelSurface) {
        let Some(id) = self.window_of(t.wl_surface()) else { return };
        let Some(win) = self.windows.get_mut(&id) else { return };
        if !std::mem::take(&mut win.held) || !t.alive() || t.is_initial_configure_sent() {
            return;
        }
        self.place_new(t.wl_surface());
        t.send_configure();
    }

    /// A parent named, or the window said to be a dialog (xdg-dialog-v1):
    /// a held dialog placed now; one placed already but not yet shown
    /// placed again, as the dialog it is (a client naming it after its
    /// first commit). A window already shown stays where it is.
    pub fn dialog_named(&mut self, t: &smithay::wayland::shell::xdg::ToplevelSurface) {
        let root = t.wl_surface();
        let Some(id) = self.window_of(root) else { return };
        // Over the window it belongs to now, wherever it is.
        if self.space.room_of(id).is_some() {
            self.note_parent(id);
            self.order();
        }
        let Some(win) = self.windows.get(&id) else { return };
        if win.held {
            self.place_held(t);
            return;
        }
        if win.mapped || !win.toplevel.is_dialog() || self.space.room_of(id).is_none() || self.space.is_floating(id) {
            return;
        }
        log::debug!("window {id}: named a dialog before it showed, placed again");
        self.space.close(id);
        self.place_new(root);
        if self.space.is_floating(id) {
            let win = self.windows.get_mut(&id).expect("found above");
            // Asked the tiled size before: now its client's (which it may
            // keep), unless a rule gave one (asked by the placing).
            if win.asked.is_none() || win.asked_place.is_some() {
                win.asked = None;
                win.asked_place = None;
                win.toplevel.ask((0, 0), (0, 0));
            }
            win.centre_after = t.send_pending_configure();
        }
        self.arrange();
    }

    /// A window's title and program, as its client last said ("" for none).
    pub fn title_of(&self, surface: &WlSurface) -> (String, String) {
        self.window_of(surface).map(|id| self.windows[&id].toplevel.title_and_app()).unwrap_or_default()
    }

    /// A window's title or program changed: the list of windows told.
    pub fn retitled(&mut self, surface: &WlSurface) {
        if let Some(id) = self.window_of(surface).filter(|id| self.windows[id].mapped) {
            // A program's rule may find it now.
            self.shade(id);
            let (title, app_id) = self.title_of(surface);
            self.list_window(surface, &title, &app_id);
            self.bar_named(id);
            self.placed_by_title(id);
        }
    }

    /// A window named only after it showed: floating or tiled again by
    /// the rules that find it now. A browser's window a page opened (a
    /// sign-in with Google, with PayPal) is first named as the browser's
    /// every window is, then as its page once loaded: a rule on that title
    /// takes it then. Only in its first seconds (LATE_TITLE), while it is
    /// where it opened, and while another window of its program is open
    /// (the one that opened it): the program's first window, named by a
    /// page it restores, stays where it opened.
    fn placed_by_title(&mut self, id: WindowId) {
        let Some(win) = self.windows.get(&id) else { return };
        if win.shown.is_none_or(|t| t.elapsed() > LATE_TITLE) || win.fullscreen || self.space.room_of(id).is_none() {
            return;
        }
        let (title, app_id) = win.toplevel.title_and_app();
        let dialog = win.toplevel.is_dialog();
        if !self.windows.iter().any(|(o, w)| *o != id && w.mapped && w.toplevel.title_and_app().1 == app_id) {
            return;
        }
        let (mut floating, mut size, mut pinned) = (None, None, None);
        for r in self.config.config().rules.iter().rev().filter(|r| r.matches(&app_id, &title, dialog)) {
            floating = floating.or(r.floating);
            size = size.or(r.size);
            pinned = pinned.or(r.pinned);
        }
        // A video put aside, named so only now.
        let pin = pinned.unwrap_or_else(|| stroma_config::is_picture_in_picture(&title)) && !self.space.is_pinned(id);
        let floating = if pin { Some(true) } else { floating };
        if pin && self.space.is_floating(id) {
            self.toggle_pinned(id);
            self.space.recentre_floating(id, self.space.arrange().iter().find(|p| p.window == id).map_or(Size::default(), |p| Size { w: p.rect.w, h: p.rect.h }));
            self.focus_keyboard();
            self.arrange();
            return;
        }
        let Some(floating) = floating.filter(|f| *f != self.space.is_floating(id)) else { return };
        log::debug!("window {id}: named \"{title}\" after it showed, {}", if floating { "floating" } else { "tiled" });
        let screen = self.heads[self.head_of_window(id)].size;
        let size = size.map(|[w, h]| Size { w, h });
        // Without a size of the rule's, the client chooses (a page's
        // window: the size the page asked for).
        let placeholder = size.unwrap_or(Size { w: screen.0 as f64 * 0.5, h: screen.1 as f64 * 0.5 });
        self.space.toggle_floating(id, placeholder);
        if pin {
            self.toggle_pinned(id);
            self.space.recentre_floating(id, placeholder);
            self.focus_keyboard();
        }
        let win = self.windows.get_mut(&id).expect("found above");
        win.asked = None;
        win.asked_place = None;
        if floating {
            match (size, &win.toplevel) {
                (Some(s), _) => {
                    let asked = (s.w.round() as i32, s.h.round() as i32);
                    win.asked = Some(asked);
                    win.toplevel.ask(asked, (0, 0));
                    // Shown already: told now, not at its next commit.
                    if let crate::window::Toplevel::Xdg(t) = &win.toplevel {
                        t.send_pending_configure();
                    }
                }
                (None, crate::window::Toplevel::Xdg(t)) => {
                    t.with_pending_state(|s| s.size = Some((0, 0).into()));
                    win.centre_after = t.send_pending_configure();
                }
                (None, _) => {
                    let asked = (placeholder.w.round() as i32, placeholder.h.round() as i32);
                    win.asked = Some(asked);
                    win.toplevel.ask(asked, (0, 0));
                }
            }
        }
        self.arrange();
    }

    /// A window that asked to come forward and was not let: urgent, for
    /// the shell to tell, until it has the focus.
    pub fn mark_urgent(&mut self, surface: &WlSurface) {
        let Some(id) = self.window_of(surface) else { return };
        if self.space.focused() == Some(id) || self.put_aside(id) {
            return;
        }
        if let Some(w) = self.windows.get_mut(&id) {
            w.urgent = true;
        }
    }

    /// A window brought forward (activation): focused, its room shown.
    pub fn activate(&mut self, surface: &WlSurface) {
        let Some(id) = self.window_of(surface) else { return };
        if self.put_aside(id) {
            log::debug!("window {id}: a video put aside, not brought forward");
            return;
        }
        self.space.focus(self.in_place_of(id));
        self.layer_keys = None;
        self.focus_keyboard();
        self.arrange();
    }

    /// A point of the layout in the scene of windows: around the origin of
    /// the head it is on.
    pub fn to_scene(&self, x: f64, y: f64) -> (f64, f64) {
        let h = &self.heads[self.head_at(x, y)];
        let (lx, ly) = h.local(x, y);
        (lx + f64::from(h.origin.0), ly + f64::from(h.origin.1))
    }

    /// A point of the scene of windows in the layout, seen on `head`.
    pub fn from_scene(&self, head: usize, x: f64, y: f64) -> (f64, f64) {
        let h = &self.heads[head];
        (x - f64::from(h.origin.0) + f64::from(h.at.0), y - f64::from(h.origin.1) + f64::from(h.at.1))
    }

    /// Whether a window is a dialog of a fullscreen one (or of one of its
    /// dialogs): shown over it, given the pointer where it is, drawn when
    /// it changes.
    pub(crate) fn over_fullscreen(&self, id: WindowId) -> bool {
        self.windows.iter().any(|(f, w)| w.fullscreen && *f != id && self.space.is_dialog_of(id, *f))
    }

    /// A program asks one of its windows fullscreen. A dialog of a window
    /// fullscreen already is not: it shows over that one as a dialog, at
    /// its own size (Resolve's, asked fullscreen over Resolve fullscreen,
    /// Akusen 2026-12-17). False: refused, and its program told so.
    pub fn client_fullscreen(&mut self, surface: &WlSurface) -> bool {
        let Some(id) = self.window_of(surface) else { return false };
        let parent = self.windows[&id].toplevel.parent().and_then(|p| self.parent_window(p));
        if parent.is_some_and(|p| self.windows.get(&p).is_some_and(|w| w.fullscreen)) {
            log::info!("window {id}: fullscreen refused, a dialog over its fullscreen window");
            if let Some(win) = self.windows.get(&id) {
                win.toplevel.set_fullscreen(false);
                win.toplevel.resend();
            }
            return false;
        }
        self.set_fullscreen(surface, true);
        true
    }

    /// A window over its whole monitor, or back: told so (and its size),
    /// its frame without rim or corners, over the other windows and the
    /// bars; focused when it goes fullscreen.
    pub fn set_fullscreen(&mut self, surface: &WlSurface, on: bool) {
        let Some(id) = self.window_of(surface) else { return };
        let Some(win) = self.windows.get_mut(&id) else { return };
        if win.fullscreen == on {
            win.toplevel.resend();
            return;
        }
        win.fullscreen = on;
        win.asked = None;
        win.toplevel.set_fullscreen(on);
        self.space.set_fullscreen(id, on);
        self.ring_of(id);
        log::info!("window {id} {}", if on { "fullscreen" } else { "back from fullscreen" });
        if on {
            self.space.focus(id);
            self.layer_keys = None;
        }
        // Back from fullscreen, a top layer surface it covered that keeps
        // the keys has them again.
        self.focus_keyboard();
        self.order();
        self.arrange();
        // The size may be the same (a floating window the screen's size):
        // the state goes all the same.
        if let Some(win) = self.windows.get(&id) {
            win.toplevel.send();
        }
        self.apply_vrr();
        self.layers_dirty = true;
        self.backend.redraw();
        if on {
            self.join_stream(id);
        }
    }

    /// The fullscreen window a head shows (in the room it shows), if any:
    /// a tiled one only while its column is the one shown — the focus
    /// gone to a column beside it scrolls it away, as on niri.
    pub fn fullscreen_window(&self, head: usize) -> Option<WindowId> {
        let room = self.space.active_room(self.heads.get(head)?.monitor)?;
        self.windows
            .iter()
            .filter(|(id, w)| w.fullscreen && w.mapped && self.space.covers(**id))
            .filter(|(id, _)| self.space.room_of(**id).is_some_and(|r| r == room || (self.space.is_pin_room(r) && self.space.monitor_of_room(r) == Some(self.heads[head].monitor))))
            .map(|(id, _)| *id)
            .max_by_key(|id| (self.space.is_pinned(*id), *id))
    }

    pub fn fullscreen_on(&self, head: usize) -> bool {
        self.fullscreen_window(head).is_some()
    }

    /// A top layer surface under a fullscreen window: not seen, so it has
    /// no keys while it stays there (they come back when the window goes).
    pub fn layer_covered(&self, surface: &WlSurface) -> bool {
        let Some(head) = self.head_of_layer(surface) else { return false };
        self.fullscreen_on(head)
            && smithay::desktop::layer_map_for_output(&self.heads[head].output)
                .layer_for_surface(surface, smithay::desktop::WindowSurfaceType::TOPLEVEL)
                .is_some_and(|l| l.layer() == smithay::wayland::shell::wlr_layer::Layer::Top)
    }

    /// The X11 windows among Stroma's, with their surfaces.
    pub fn windows_x11(&self) -> Vec<(smithay::xwayland::X11Surface, WlSurface)> {
        self.windows.values().filter_map(|w| w.toplevel.x11().map(|x| (x.clone(), w.toplevel.wl_surface().clone()))).collect()
    }

    /// An X11 window asks for a size: a floating one gets it; a tiled one
    /// is told its place and size again (X11 waits for an answer).
    pub fn x11_resize_request(&mut self, surface: &WlSurface, size: (i32, i32)) {
        let Some(id) = self.window_of(surface) else { return };
        if self.space.is_floating(id) && !self.windows[&id].fullscreen {
            self.space.resize_floating(id, Size { w: f64::from(size.0), h: f64::from(size.1) });
        }
        if let Some(w) = self.windows.get_mut(&id) {
            w.asked = None;
            w.asked_place = None;
        }
        self.arrange();
    }

    /// The head a window's surface is on.
    pub fn window_head(&self, root: &WlSurface) -> Option<usize> {
        self.window_of(root).map(|id| self.head_of_window(id))
    }

    /// Where a window's geometry has its corner in the scene of windows,
    /// as last drawn (its frame may be moving).
    pub fn window_origin(&self, root: &WlSurface) -> Option<(f64, f64)> {
        let w = &self.windows[&self.window_of(root)?];
        let e = self.scene.extent(w.frame.node)?;
        Some((e[0] as f64, (e[1] + w.bar) as f64))
    }

    /// Where a window's geometry will have its corner in the scene of
    /// windows once its frame has arrived: where the layout puts it.
    pub fn window_home(&self, root: &WlSurface) -> Option<(f64, f64)> {
        let id = self.window_of(root)?;
        let head = self.head_of_window(id);
        let view = self.view(head);
        let o = self.heads[head].origin;
        let r = self.space.arrange().into_iter().find(|p| p.window == id)?.rect;
        let bar = f64::from(self.windows[&id].bar);
        Some(((r.x - view.x).round() + f64::from(o.0), (r.y - view.y).round() + f64::from(o.1) + bar))
    }

    pub(crate) fn window_of(&self, surface: &WlSurface) -> Option<WindowId> {
        self.windows.iter().find(|(_, w)| w.toplevel.wl_surface() == surface).map(|(id, _)| *id)
    }

    /// A window's size as it shows (an X11 window's geometry, an xdg
    /// window's own, else the one asked), None for a surface not a window's.
    pub fn surface_extent(&self, surface: &WlSurface) -> Option<(f64, f64)> {
        let win = &self.windows[&self.window_of(surface)?];
        let size = match &win.toplevel {
            crate::window::Toplevel::X11(x, _) => Some((x.last_configure().size.w, x.last_configure().size.h)),
            t => t.geometry_size().or(win.asked),
        }?;
        Some((f64::from(size.0), f64::from(size.1)))
    }

    /// Whether no head but its own can show any of a window: not while the
    /// overview, a move by hand or the scratchpad may, nor one that reaches
    /// another head's part of the plane.
    fn seen_on_its_head_alone(&self, id: WindowId) -> bool {
        if self.overview.open || self.moving.is_some() || self.pad_leaving.contains_key(&id) || self.space.room_of(id).is_none_or(|r| self.space.is_pad(r)) {
            return false;
        }
        let win = &self.windows[&id];
        let Some([x, y, w, h]) = self.scene.extent(win.frame.node) else { return false };
        // Its surfaces may reach past its frame: a shadow of its own.
        let (mut x0, mut y0, mut x1, mut y1) = (x, y, x + w, y + h);
        for p in &win.pictures {
            (x0, y0) = (x0.min(x + p.at.0), y0.min(y + p.at.1));
            (x1, y1) = (x1.max(x + p.at.0 + p.size.0), y1.max(y + p.at.1 + p.size.1));
        }
        let own = self.head_of_window(id);
        self.heads.iter().enumerate().all(|(i, o)| i == own || x1 <= o.origin.0 || y1 <= o.origin.1 || x0 >= o.origin.0 + o.size.0 as f32 || y0 >= o.origin.1 + o.size.1 as f32)
    }

    /// Something a surface shows changed: the head that shows it is to be
    /// drawn again. A layer surface or a window hidden under a fullscreen
    /// window touches nothing; a surface that is neither, every head.
    pub fn touch(&mut self, root: &WlSurface) {
        use smithay::wayland::shell::wlr_layer::Layer;
        if let Some(id) = self.window_of(root) {
            let head = self.head_of_window(id);
            if self.fullscreen_window(head).is_none_or(|f| f == id || self.space.is_dialog_of(id, f) || self.space.is_pinned(id)) {
                self.touched.insert(head);
            }
        } else if let Some(head) = self.head_of_layer(root) {
            let over = smithay::desktop::layer_map_for_output(&self.heads[head].output)
                .layer_for_surface(root, smithay::desktop::WindowSurfaceType::TOPLEVEL)
                .is_some_and(|l| l.layer() == Layer::Overlay);
            if over || !self.fullscreen_on(head) {
                self.touched_by_shell.insert(head);
            }
        } else {
            self.layers_dirty = true;
        }
    }

    pub fn window_closed(&mut self, surface: &WlSurface) {
        let Some(id) = self.window_of(surface) else { return };
        self.reshaped(id);
        self.carried_gone(id);
        let w = self.windows.remove(&id).expect("found above");
        self.server_side.remove(surface);
        self.window_cast_gone(id);
        self.unlist_window(surface);
        self.opening.remove(&id);
        self.swallow_gone(id);
        self.tab_gone(id);
        self.tissue_gone(id);
        self.space.close(id);
        if !w.mapped {
            // Already left, at its unmapping, or never shown.
            self.scene.remove(w.frame.node);
            self.surfaces.forget_surface(&self.renderer, surface);
            self.order();
            self.focus_keyboard();
            self.arrange();
            return;
        }
        self.leave(w.frame, &w.parts, &w.images, &w.pictures);
        self.surfaces.forget_surface(&self.renderer, surface);
        self.order();
        self.focus_keyboard();
        self.arrange();
    }

    /// A mapped window's client took its picture away (unmapped it): it
    /// leaves as a closed one does, and a frame of its own waits for it to
    /// be shown again.
    fn window_unmapped(&mut self, id: WindowId, root: &WlSurface) {
        self.reshaped(id);
        self.carried_gone(id);
        let frame = self.new_frame();
        let Some(w) = self.windows.get_mut(&id) else { return };
        w.shape = None;
        let (old, parts) = (std::mem::replace(&mut w.frame, frame), std::mem::take(&mut w.parts));
        let (images, pictures) = (std::mem::take(&mut w.images), w.pictures.clone());
        w.mapped = false;
        w.asked = None;
        // Reset with it, as xdg-shell has an unmapped window: a fullscreen
        // it wants again it asks for again.
        w.fullscreen = false;
        self.unlist_window(root);
        self.opening.remove(&id);
        self.swallow_gone(id);
        self.tab_gone(id);
        self.tissue_gone(id);
        self.space.close(id);
        self.leave(old, &parts, &images, &pictures);
        self.order();
        self.focus_keyboard();
        self.arrange();
    }

    /// A window's frame leaving: the opening the other way, back into the
    /// pointer as its content fades, over the closing time. The pictures it
    /// shows are kept until it has gone (`sweep_closing`); one its program
    /// emptied first is shown as it was before (`Surfaces::detach`).
    fn leave(&mut self, frame: Frame, parts: &[smithay::reexports::wayland_server::backend::ObjectId], images: &[NodeId], pictures: &[crate::surfaces::Part]) {
        let kept = self.surfaces.detach(&self.renderer, parts);
        for (n, p) in images.iter().zip(pictures) {
            if let Some((_, before)) = kept.1.iter().find(|(emptied, _)| *emptied == p.key) {
                text(&mut self.scene, *n, Prop::Src, &crate::surfaces::Part { key: *before, ..p.clone() }.src());
            }
        }
        let close = self.motion.close;
        let (x, y) = self.to_scene(self.pointer.0, self.pointer.1);
        let (x, y) = (x as f32, y as f32);
        let s = &mut self.scene;
        num(s, frame.node, Prop::OffsetX, x - 20.0, Some(close));
        num(s, frame.node, Prop::OffsetY, y - 14.0, Some(close));
        App::size_frame(s, frame, 40.0, 28.0, Some(close));
        num(s, frame.node, Prop::Opacity, 0.0, Some(close));
        self.closing.push((frame.node, kept, Instant::now() + lasting(&close)));
    }

    /// Destroyed surfaces' pictures let go, but for those a window, a
    /// popup, a layer, the pointer or a drag still shows.
    pub fn sweep_dead(&mut self) {
        if !self.surfaces.any_dead() {
            return;
        }
        let of = |parts: &[crate::surfaces::Part], id: &_| parts.iter().any(|p| p.surface == *id);
        let App { surfaces, renderer, windows, popups, layer_parts, cursor, drag_icon, x11, .. } = self;
        surfaces.sweep_dead(renderer, |id| {
            windows.values().any(|w| w.parts.contains(id))
                || popups.parts.values().chain(layer_parts.values()).any(|p| of(p, id))
                || of(&cursor.parts, id)
                || of(&drag_icon.parts, id)
                || x11.overlays.iter().any(|(_, p)| of(p, id))
        });
    }

    /// The closed windows whose content has left, let go.
    fn sweep_closing(&mut self, now: Instant) {
        self.sweep_dead();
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

    /// A floating window casts Bioma's floating shadow (tokens.css
    /// --shadow-float: 0 24px 52px), so it reads as above the tiles
    /// (Akusen, 2026-12-21): not a fullscreen one, nor one on the
    /// scratchpad's plate, which casts its own. Set only when it changes:
    /// the order is asked for often.
    fn shade_floating(&mut self, floating: &[WindowId]) {
        // The theme is dark when its background, the other windows' ring,
        // is.
        let [r, g, b, _] = self.look.ring;
        let dark = 0.2126 * r + 0.7152 * g + 0.0722 * b < 0.5;
        let shadow = [0.0, 0.0, 0.0, if dark { FLOAT_SHADOW_DARK } else { FLOAT_SHADOW_LIGHT }];
        for (id, w) in &self.windows {
            let on = floating.contains(id) && !w.fullscreen && !self.space.in_pad(*id);
            let colour = if on { shadow } else { [0.0; 4] };
            let cut = w.frame.cut;
            if self.scene.value(cut, Prop::Shadow) == Some(Value::Color(colour)) {
                continue;
            }
            let _ = self.scene.set(cut, Prop::Shadow, Value::Color(colour), None);
            let _ = self.scene.set(cut, Prop::ShadowY, Value::Number(FLOAT_SHADOW_Y), None);
            let _ = self.scene.set(cut, Prop::ShadowBlur, Value::Number(FLOAT_SHADOW_BLUR), None);
        }
    }

    /// The scene's order: the windows, oldest first.
    pub(crate) fn order(&mut self) {
        let root = self.scene.root();
        let floating: Vec<WindowId> = self.space.arrange().into_iter().filter(|p| p.floating).map(|p| p.window).collect();
        self.shade_floating(&floating);
        let mut ids: Vec<_> = self.windows.keys().copied().filter(|id| !floating.contains(id)).collect();
        // A tissue's windows together, where its newest is, so no other
        // tile passes between them: they go as one window (Akusen
        // 2026-12-14).
        let runs = self.space.tissue_runs();
        let newest = |id: &WindowId| -> WindowId {
            runs.iter().find(|r| r.contains(id)).map(|r| r.iter().copied().max().unwrap_or(*id)).or_else(|| self.tray_run(*id).and_then(|(_, r)| r.iter().copied().max())).unwrap_or(*id)
        };
        ids.sort_unstable_by_key(|id| (newest(id), *id));
        // The tiles, oldest first, then the floating windows as stacked,
        // then the fullscreen ones, then what is still leaving, over all
        // of them.
        ids.extend(floating.iter().filter(|id| self.windows.contains_key(id)));
        // A fullscreen window's dialogs go with it, over it.
        ids.sort_by_key(|id| self.windows[id].fullscreen || self.over_fullscreen(*id));
        // The scratchpads over everything, a fullscreen game too, on their
        // plate.
        ids.sort_by_key(|id| self.space.in_pad(*id));
        // The pinned ones over those too.
        ids.sort_by_key(|id| self.space.is_pinned(*id));
        // The heads' cameras first: nothing drawn, moved as the windows are.
        let mut all: Vec<NodeId> = self.heads.iter().map(|h| h.camera).collect();
        all.extend(self.divider_nodes());
        all.extend(self.holder.map(|f| f.node));
        // Trays drawing back under all the tiles; each other just under
        // its windows (crate::tissues).
        all.extend(self.tissues_dying_nodes());
        for id in ids.iter().filter(|id| !self.space.in_pad(**id) && !self.space.is_pinned(**id)) {
            if let Some((tray, run)) = self.tray_run(*id)
                && run.iter().filter(|w| self.windows.contains_key(w)).min_by_key(|w| ids.iter().position(|x| x == *w)) == Some(id)
            {
                all.push(tray);
            }
            all.push(self.windows[id].frame.node);
        }
        // Groups' strips of tabs over the tiles (crate::tabs).
        all.extend(self.tab_nodes());
        all.push(self.pad_plate);
        all.extend(ids.iter().filter(|id| self.space.in_pad(**id)).map(|id| self.windows[id].frame.node));
        all.extend(ids.iter().filter(|id| self.space.is_pinned(**id)).map(|id| self.windows[id].frame.node));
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
        self.frames_committed(id, root);
        // An X11 window whose frame changed (_GTK_FRAME_EXTENTS) told its
        // place again, its geometry where the layout has it.
        if let Some(w) = self.windows.get(&id)
            && let (Some(asked), Some(at)) = (w.asked, w.asked_place)
            && w.toplevel.x11_frame_changed(asked, at)
        {
            log::debug!("window {id}: its X11 frame changed, told its place again");
        }
        let (gx, gy) = self.windows[&id].toplevel.geometry_offset();
        let off = (gx as f32, gy as f32);
        let parts = self.surfaces.committed(&self.renderer, root, off);
        self.touch(root);
        log::trace!("window {id}: commit, {} parts", parts.len());
        if parts.is_empty() && self.windows[&id].mapped {
            self.window_unmapped(id, root);
            return;
        }
        // Resized by hand: its frame takes the size it has drawn now.
        if !parts.is_empty() && self.resizing.is_some() && self.windows[&id].mapped && !self.space.is_floating(id) {
            self.arrange();
        }
        // Another picture in the same places, seen on one monitor: that one
        // alone is drawn again (`touch`), not every one the scene is on.
        let there = |p: &crate::surfaces::Part| (p.at, p.size);
        let alone = !parts.is_empty() && self.windows[&id].mapped && parts.iter().map(there).eq(self.windows[&id].pictures.iter().map(there)) && self.seen_on_its_head_alone(id);
        if !parts.is_empty() {
            let win = self.windows.get_mut(&id).expect("found above");
            win.parts = parts.iter().map(|p| p.surface.clone()).collect();
            win.pictures = parts.clone();
            // A cast of it has a new picture to send: this one. Told before
            // `pictures` took it, the cast drew the picture before, whose
            // key the renderer had just let go: a black frame at every
            // commit, a flicker while the pointer moved over it.
            self.window_drew(id);
        }
        let alone = alone && self.windows[&id].images.len() >= parts.len();
        let changed = self.scene.take_dirty();
        let win = self.windows.get_mut(&id).expect("found above");
        while win.images.len() < parts.len() {
            let n = self.scene.create(Kind::Image, Role::None);
            overlay(&mut self.scene, n);
            self.scene.append(win.frame.content, n);
            win.images.push(n);
        }
        let hidden = crate::surfaces::hidden(&parts, win.toplevel.geometry_size().map(|g| (g.0 as f32, g.1 as f32)));
        for (k, n) in win.images.iter().enumerate() {
            let s = &mut self.scene;
            match parts.get(k).filter(|_| !hidden[k]) {
                Some(p) => {
                    num(s, *n, Prop::OffsetX, p.at.0, None);
                    num(s, *n, Prop::OffsetY, p.at.1, None);
                    num(s, *n, Prop::Width, p.size.0, None);
                    num(s, *n, Prop::Height, p.size.1, None);
                    text(s, *n, Prop::Src, &p.src());
                    let _ = s.set(*n, Prop::Present, Value::Bool(true), None);
                }
                None => {
                    let _ = s.set(*n, Prop::Present, Value::Bool(false), None);
                }
            }
        }
        if alone {
            self.scene.take_dirty();
        }
        if changed {
            self.scene.touch();
        }
        self.reshape_drawn(id);
        // A floating window is the size its client drew it.
        // Fullscreen, it is its screen's size, bars and all: not fitted
        // between them (asked one size, then the other, again and again).
        if self.space.is_floating(id) && !self.windows[&id].fullscreen && !parts.is_empty() {
            let (w, h) = self.windows[&id].toplevel.geometry_size().map_or_else(
                || parts.iter().fold((0.0f32, 0.0f32), |a, p| (a.0.max(p.at.0 + p.size.0), a.1.max(p.at.1 + p.size.1))),
                |g| (g.0 as f32, g.1 as f32),
            );
            // Its frame: what it drew and its title bar over it.
            let bar = f64::from(self.windows[&id].bar);
            let drawn = Size { w: w as f64, h: h as f64 + bar };
            // Drawn wider or taller than its screen (a size remembered from
            // a bigger one): asked to fit it.
            let size = self.space.fit_floating(id, drawn);
            if size != drawn {
                let win = self.windows.get_mut(&id).expect("found above");
                let asked = (size.w.round() as i32, (size.h - bar).round() as i32);
                if win.asked != Some(asked) {
                    log::info!("window {id} drawn {}x{}, larger than its screen: asked {}x{}", w, h, asked.0, asked.1);
                    win.asked = Some(asked);
                    win.toplevel.ask(asked, win.asked_place.unwrap_or((0, 0)));
                    win.toplevel.send();
                }
            }
            let win = self.windows.get_mut(&id).expect("found above");
            let answered = win.centre_after.is_some_and(|serial| win.toplevel.acked(serial));
            if answered {
                win.centre_after = None;
            }
            let moved = if !win.mapped || answered {
                self.space.recentre_floating(id, size);
                true
            } else if self.space.is_pinned(id) && self.resizing.is_none() {
                self.space.resize_pinned(id, size)
            } else {
                self.space.resize_floating(id, size)
            };
            // Drawn at the size it has: every window stays where it is.
            if moved {
                self.arrange();
            }
        }
        let win = self.windows.get_mut(&id).expect("found above");
        if !win.mapped && !parts.is_empty() {
            win.mapped = true;
            win.shown = Some(Instant::now());
            let (title, app_id) = self.title_of(root);
            self.list_window(root, &title, &app_id);
            self.shade(id);
            let win = self.windows.get_mut(&id).expect("found above");
            let f = win.frame;
            // Where its terminal was, as a tab takes another's place.
            if !self.swallow_shown(id) {
                self.opening.insert(id);
                // Nothing appears from nowhere: it grows from the pointer.
                let (x, y) = self.to_scene(self.pointer.0, self.pointer.1);
                let (x, y) = (x as f32, y as f32);
                let s = &mut self.scene;
                num(s, f.node, Prop::OffsetX, x - 20.0, None);
                num(s, f.node, Prop::OffsetY, y - 14.0, None);
                App::size_frame(s, f, 40.0, 28.0, None);
                let _ = s.set(f.node, Prop::Present, Value::Bool(true), None);
            }
            self.arrange();
            // A window that opens is where the keys go.
            self.layer_keys = None;
            self.focus_keyboard();
            // A rule's group takes it now it shows (crate::tabs).
            self.tab_wanted(id);
            // And the tissue its program is declared in (crate::tissues).
            self.tissue_wanted(id);
            // And a drag it opened from (crate::tearoff).
            self.torn_shown(id);
        }
        self.backend.redraw();
    }

    /// Every window to where the space puts it, seen through its head's
    /// camera, around that head's origin in the scene of windows.
    pub fn arrange(&mut self) {
        self.session_touched();
        // Each head: its monitor, its camera's corner, its origin in the
        // scene of windows, its corner in the layout.
        type View = (stroma_space::MonitorId, Point, (f32, f32), (i32, i32));
        let views: Vec<View> = (0..self.heads.len()).map(|i| (self.heads[i].monitor, self.view(i), self.heads[i].origin, self.heads[i].at)).collect();
        // Dragged by hand, a window follows the pointer at once.
        // What the fingers move keeps up with them (crate::gestures).
        let following = self.following();
        let by_hand = self.resizing.is_some() || self.zones.border.is_some();
        let timing = if self.dragging.is_some() || by_hand { None } else { Some(following.unwrap_or(self.motion.moving)) };
        let resizing = by_hand;
        let mut holder = None;
        let placed = self.space.arrange();
        self.note_zones(&placed, timing.is_some());
        // The windows whose frames go to another size over the moving time:
        // what they show meanwhile (crate::reshape).
        for p in &placed {
            let Some(win) = self.windows.get(&p.window) else { continue };
            if !win.mapped || self.opening.contains(&p.window) || (p.floating && !win.fullscreen) {
                continue;
            }
            let r = match self.space.room_rect(p.room) {
                Some(room) if win.fullscreen && p.floating => room,
                _ => p.rect,
            };
            let to = (r.w.round() as f32, r.h.round() as f32);
            if timing.is_none() {
                self.reshaped(p.window);
            } else if win.shape.is_some_and(|s| s != to) {
                self.reshape(p.window, to);
            }
        }
        // A growing frame waits for its client to draw: all of them wait
        // together, so the gaps between them stay.
        let waits = if following.is_some() { 0.0 } else { self.shape_waits() };
        let timing = timing.map(|t| Timing { delay: t.delay + waits, ..t });
        for p in placed {
            let monitor = self.space.monitor_of_room(p.room);
            let Some(&(_, view, origin, corner)) = views.iter().find(|v| Some(v.0) == monitor).or(views.first()) else { continue };
            let room = self.space.room_rect(p.room);
            if App::is_holder(p.window) {
                let r = p.rect;
                let at = (origin.0 + r.x.round() as f32 - view.x.round() as f32, origin.1 + r.y.round() as f32 - view.y.round() as f32);
                holder = Some((at.0, at.1, r.w.round() as f32, r.h.round() as f32));
                continue;
            }
            // Its title bar, if it has one now (crate::bars).
            self.update_bar(p.window);
            let Some(win) = self.windows.get_mut(&p.window) else { continue };
            // Fullscreen: its whole room, exclusive zones and all (a tiled
            // one's place says so already, where its column is).
            let r = match room {
                Some(room) if win.fullscreen && p.floating => room,
                _ => p.rect,
            };
            // The client under its title bar: that much shorter and lower.
            let bar = win.bar.round() as i32;
            let size = (r.w.round() as i32, r.h.round() as i32 - bar);
            // Where it is in the layout: an X11 window is told. Its room
            // not shown, it keeps the place it was last told: told it is
            // off its monitor, Wine takes a fullscreen window for one no
            // longer so and asks to leave it (a Proton game came back
            // windowed from another room, Akusen 2026-12-15).
            let at = ((r.x - view.x).round() as i32 + corner.0, (r.y - view.y).round() as i32 + corner.1 + bar);
            let shown = p.pinned || monitor.and_then(|m| self.space.active_room(m)) == Some(p.room);
            let at = if shown || win.toplevel.x11().is_none() { at } else { win.asked_place.unwrap_or(at) };
            // A floating window's size is its client's. What the fingers
            // move is told where it is once they lift.
            if following.is_some() && win.asked == Some(size) {
            } else if (!p.floating || win.fullscreen) && (win.asked != Some(size) || (win.toplevel.x11().is_some() && win.asked_place != Some(at))) {
                win.asked = Some(size);
                win.asked_place = Some(at);
                win.toplevel.ask(size, at);
                win.toplevel.send();
            } else if win.asked_place != Some(at) {
                win.asked_place = Some(at);
                win.toplevel.moved(at);
            }
            if win.mapped {
                // A new window grows over the opening time, the others make
                // room over the moving time. One changing heads goes from
                // where it stood on the screens to where it goes, over the
                // moving time: put around its new head's origin where it
                // stands now, it travels from there, and the head it leaves
                // shows the part of it still over that head. Its old head
                // gone, it jumps.
                let opening = self.opening.remove(&p.window);
                if opening && p.zone.is_some() {
                    self.zones.opened(p.window, lasting(&self.motion.open));
                }
                let from = win.origin.filter(|o| *o != origin).and_then(|o| views.iter().find(|v| v.2 == o)).map(|v| (v.2, v.3));
                let g = if opening {
                    Some(self.motion.open)
                } else if win.origin != Some(origin) {
                    match (from, timing) {
                        (Some((old, old_corner)), Some(t)) => {
                            let f = win.frame.node;
                            let s = &mut self.scene;
                            let now = |prop| match s.value(f, prop) {
                                Some(Value::Number(n)) => n,
                                _ => 0.0,
                            };
                            let (x, y) = (now(Prop::OffsetX), now(Prop::OffsetY));
                            let x = x - old.0 + (old_corner.0 - corner.0) as f32 + origin.0;
                            let y = y - old.1 + (old_corner.1 - corner.1) as f32 + origin.1;
                            num(s, f, Prop::OffsetX, x, None);
                            num(s, f, Prop::OffsetY, y, None);
                            self.crossing.insert(p.window, Instant::now() + lasting(&t));
                            Some(t)
                        }
                        _ => None,
                    }
                } else {
                    timing
                };
                let g = if self.pad_jumps && self.space.in_pad(p.window) { None } else { g };
                // A pinned one is drawn apart: onto another head at once.
                let g = if p.pinned && win.origin.is_some_and(|o| o != origin) {
                    self.crossing.remove(&p.window);
                    None
                } else {
                    g
                };
                win.origin = Some(origin);
                let f = win.frame;
                let s = &mut self.scene;
                // Sent into a scratchpad or out of it, fullscreen.
                if win.fullscreen {
                    let radius = corners(&self.look, true, p.over);
                    num(s, f.cut, Prop::Radius, radius, None);
                    num(s, f.ring, Prop::Radius, radius, None);
                }
                // Resized by hand, a tile is drawn at the size its client
                // has drawn, not the one just asked: else for a frame the
                // frame and its picture differ, and what is behind shows
                // through (a flicker). Its far edge where the layout has it.
                let (fw, fh) = match (resizing, win.toplevel.geometry_size().filter(|(w, h)| *w > 0 && *h > 0)) {
                    (true, Some((w, h))) if !p.floating && !win.fullscreen => (w as f32, h as f32 + win.bar),
                    _ => (r.w.round() as f32, r.h.round() as f32),
                };
                let (left, top) = self.resizing.as_ref().map_or((false, false), |z| z.from_far(p.window));
                let fx = if left { (r.x + r.w).round() as f32 - fw } else { r.x.round() as f32 };
                let fy = if top { (r.y + r.h).round() as f32 - fh } else { r.y.round() as f32 };
                num(s, f.node, Prop::OffsetX, origin.0 + fx - view.x.round() as f32, g);
                num(s, f.node, Prop::OffsetY, origin.1 + fy - view.y.round() as f32, g);
                App::size_frame(s, f, fw, fh, g);
                win.shape = Some((fw, fh));
            }
        }
        self.place_holder(holder, Some(self.motion.moving));
        self.place_lifted();
        // Each head's camera, moved as its windows are.
        for &(_, view, origin, _) in &views {
            let Some(h) = self.heads.iter().find(|h| h.origin == origin) else { continue };
            let c = h.camera;
            num(&mut self.scene, c, Prop::OffsetX, origin.0 - view.x.round() as f32, timing);
            num(&mut self.scene, c, Prop::OffsetY, origin.1 - view.y.round() as f32, timing);
        }
        let lines: Vec<_> = views.iter().map(|&(m, view, origin, _)| (m, view, origin)).collect();
        self.place_dividers(&lines, timing);
        self.place_tabs(&lines, timing);
        self.place_tissues(&lines, timing);
        let jumps = std::mem::take(&mut self.pad_jumps);
        self.place_pad_plate(if jumps { None } else { timing });
        self.order();
        self.relight();
        // A fullscreen window shown or gone: variable refresh with it.
        self.apply_vrr();
        self.backend.redraw();
    }

    /// The nested window resized: its one head with it.
    pub fn resize(&mut self, w: u32, h: u32) {
        self.resize_head(0, (w, h));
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
            let output = &self.heads[self.pointer_head()].output;
            let surface = self.lock.surface_on(output).or(self.lock.surface()).cloned();
            if let Some(k) = self.server.seat.get_keyboard() {
                k.set_focus(self, surface.map(crate::focus::Focus::from), SERIAL_COUNTER.next_serial());
            }
            return;
        }
        // Not to a Wine window disabled behind its dialog.
        self.x11_keys_past_disabled();
        let surface = (0..self.heads.len()).find_map(|i| crate::layers::keeping_keys(&self.heads[i].output, self.fullscreen_on(i)))
            .or_else(|| self.layer_keys.clone().filter(|l| !self.layer_covered(l)))
            .map(crate::focus::Focus::from)
            .or_else(|| self.space.focused().and_then(|id| self.windows.get(&id)).map(|w| w.toplevel.focus()));
        // An X11 window brought over the others in X's own stacking.
        if let Some(crate::focus::Focus::X11(x, _)) = &surface
            && let Some(wm) = self.xwm.as_mut()
        {
            let _ = wm.raise_window(x.as_ref());
        }
        if let Some(k) = self.server.seat.get_keyboard() {
            k.set_focus(self, surface, SERIAL_COUNTER.next_serial());
        }
        // The window the person is on is no longer urgent.
        if let Some(w) = self.space.focused().and_then(|id| self.windows.get_mut(&id)) {
            w.urgent = false;
        }
        self.switcher_focus_seen();
        self.relight();
    }

    // Input.

    /// An input event, from the backend's devices or from the socket (a
    /// test, a replay): recorded if asked, then taken as a device's.
    pub fn input(&mut self, input: Input) {
        self.active();
        self.frames_input(&input);
        // Powered off, the monitors wake at a press, a scroll or a move,
        // never at a release (the bind's own keys let go after it).
        if !self.backend.powered() && !matches!(input, Input::Key { pressed: false, .. } | Input::Button { pressed: false, .. }) {
            self.backend.power(true, &self.renderer);
            self.layers_dirty = true;
            self.place_cursor();
        }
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
            Input::Motion { x, y } => {
                self.pointer_moved(x, y, time);
                self.overview_focus();
            }
            Input::Relative { dx, dy, ux, uy } => {
                let utime = self.start.elapsed().as_micros() as u64;
                if let Some((x, y)) = self.pointer_relative((dx, dy), (ux, uy), utime) {
                    self.pointer_moved(x, y, time);
                    self.overview_focus();
                }
            }
            Input::Button { button, pressed } => {
                let (x, y) = self.pointer;
                if pressed {
                    self.kept_for(Pressed::Button(button));
                    self.pointer_shown(crate::keys_shown::button_name(button));
                }
                self.halo_button(pressed);
                self.pointer_button(x, y, button, pressed, time);
                if !pressed {
                    self.kept_until(Pressed::Button(button));
                }
            }
            Input::Key { code, pressed } => self.key(code, pressed, time),
            Input::Axis { dy, steps } => {
                // A wheel's notches, not a touchpad's flow.
                if steps != 0 {
                    self.pointer_shown(if steps < 0 { "WheelUp" } else { "WheelDown" });
                }
                self.pointer_axis(dy, steps, time);
                self.kept_for_a_scroll(true);
            }
            Input::HAxis { dx, steps } => {
                if steps != 0 {
                    self.pointer_shown(if steps < 0 { "WheelLeft" } else { "WheelRight" });
                }
                self.pointer_haxis(dx, steps, time);
                self.kept_for_a_scroll(true);
            }
            Input::TouchDown { slot, x, y } => {
                self.kept_for(Pressed::Finger);
                self.touch_down(slot, x, y, time);
            }
            Input::TouchMotion { slot, x, y } => self.touch_motion(slot, x, y, time),
            Input::TouchUp { slot } => {
                self.touch_up(slot, time);
                if !self.fingers.any() {
                    self.kept_until(Pressed::Finger);
                }
            }
            Input::TouchFrame => self.touch_frame(),
            Input::TouchCancel => self.touch_cancel(),
            Input::Scroll { dx, dy } => {
                self.finger_scroll(dx, dy, time);
                // Over once the fingers have lifted.
                self.kept_for_a_scroll(dx.is_none_or(|d| d == 0.0) && dy.is_none_or(|d| d == 0.0));
            }
            Input::SwipeBegin { fingers } => self.swipe_begin(fingers),
            Input::SwipeUpdate { dx, dy, ux, uy } => self.swipe_update((dx, dy), (ux, uy)),
            Input::SwipeEnd { cancelled } => {
                self.swipe_end(cancelled);
                self.kept_for_a_scroll(true);
            }
            Input::PinchBegin { fingers } => self.pad_pinch_begin(fingers),
            Input::PinchUpdate { dx, dy, scale, rotation } => self.pad_pinch_update((dx, dy), scale, rotation),
            Input::PinchEnd { cancelled } => {
                self.pad_pinch_end(cancelled);
                self.kept_for_a_scroll(true);
            }
            Input::HoldBegin { fingers } => self.hold_begin(fingers),
            Input::HoldEnd { cancelled } => self.hold_end(cancelled),
            Input::Tap { fingers } => self.pad_tap(fingers),
        }
    }

    /// Whether the modifier Stroma's binds call Mod is held.
    pub(crate) fn mod_held(&self) -> bool {
        let Some(k) = self.server.seat.get_keyboard() else { return false };
        let m = k.modifier_state();
        if self.backend.mod_key() == mods::ALT { m.alt } else { m.logo }
    }

    pub(crate) fn shift_held(&self) -> bool {
        self.server.seat.get_keyboard().is_some_and(|k| k.modifier_state().shift)
    }

    /// A window selected, or no longer (plan, phase 9), its ring saying so.
    pub(crate) fn toggle_selected(&mut self, w: WindowId) {
        let on = !self.space.selection().contains(&w);
        self.space.select(w, on);
        self.ring_of(w);
        self.backend.redraw();
    }

    /// No window selected any more, their rings saying so.
    pub(crate) fn clear_selection(&mut self) {
        let was = self.space.selection().to_vec();
        if was.is_empty() {
            return;
        }
        self.space.clear_selection();
        for w in was {
            self.ring_of(w);
        }
        self.backend.redraw();
    }

    /// Where the pointer is on the screen.
    pub fn pointer_position(&self) -> (f64, f64) {
        self.pointer
    }

    /// What a key does: a bind's action, the overview's, or the program's.
    pub(crate) fn key_does(&mut self, code: u32, pressed: bool, time: u32) {
        self.keymap_back();
        let Some(k) = self.server.seat.get_keyboard() else { return };
        let state = if pressed { KeyState::Pressed } else { KeyState::Released };
        if !pressed && self.suppressed.remove(&code) {
            // Its press was a bind; the release only updates the keymap
            // (and a program's shortcut is told it is let go).
            self.shortcut_released(code, time);
            k.input::<(), _>(self, (code + 8).into(), state, SERIAL_COUNTER.next_serial(), InputTime::from_millis(time), |_, _, _| FilterResult::Intercept(()));
            self.switcher_keys_changed();
            return;
        }
        let tty = matches!(self.backend, Backend::Tty(_));
        let mut shown = None;
        // A key that is no modifier, pressed: if a window has it, it is
        // used (crate::switcher).
        let mut typed = false;
        let took = k.input(self, (code + 8).into(), state, SERIAL_COUNTER.next_serial(), InputTime::from_millis(time), |app, m, h| {
            if !pressed {
                return FilterResult::Forward;
            }
            // A combination the shell shows: the key as the layout has it
            // unshifted (Mod+Shift+F is `f`).
            if app.show_keys {
                shown = h.raw_latin_sym_or_raw_current_sym().map(|s| (*m, s));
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
            // Mod+Escape always, whatever a window inhibits or binds say:
            // the pointer and keys let go by a window that holds them.
            let held_mod = if app.backend.mod_key() == mods::ALT { m.alt && !m.logo } else { m.logo && !m.alt };
            if held_mod && !m.ctrl && !m.shift && !app.lock.is_locked() && h.raw_latin_sym_or_raw_current_sym() == Some(Keysym::Escape) {
                return FilterResult::Intercept(Took::Bind(Action::ReleasePointer));
            }
            let Some(sym) = h.raw_latin_sym_or_raw_current_sym() else { return FilterResult::Forward };
            typed = App::switcher_takes(sym);
            // A window moved by hand: Escape puts it back. One a drag
            // carries goes with the drag, below.
            if sym == Keysym::Escape && app.moving.is_some() && !app.is_carrying() {
                return FilterResult::Intercept(Took::PutBack);
            }
            // A drag of data (a file): Escape lets it go, dropped nowhere.
            if sym == Keysym::Escape && app.overview.dragging_data && !app.lock.is_locked() {
                return FilterResult::Intercept(Took::CancelDrag);
            }
            // Stroma's own question (crate::permissions): Return allows
            // once, Escape denies.
            if app.permissions.own.is_some() && !app.lock.is_locked() && matches!(sym, Keysym::Return | Keysym::KP_Enter | Keysym::Escape) {
                return FilterResult::Intercept(Took::Question(sym != Keysym::Escape));
            }
            // By the symbol the layout gives, else by the key's place.
            let bound = app.bound(m, Trigger::Key(sym)).or_else(|| us_sym_at(h.raw_code(), sym).and_then(|us| app.bound(m, Trigger::Key(us))));
            // The switcher open: its bind moves its choice, every other
            // key but the modifiers is its own (crate::switcher).
            if app.switcher_open() && !app.lock.is_locked() {
                return match bound {
                    Some(a @ Action::SwitchWindow(..)) => FilterResult::Intercept(Took::Bind(a)),
                    _ if App::switcher_takes(sym) => FilterResult::Intercept(Took::Switcher(us_sym_at(h.raw_code(), sym).unwrap_or(sym))),
                    _ => FilterResult::Forward,
                };
            }
            match bound {
                Some(a) => FilterResult::Intercept(Took::Bind(a)),
                // A program's shortcut (the GlobalShortcuts portal).
                None if !app.lock.is_locked() && !app.shortcuts_inhibited() && let Some((session, id)) = app.shortcut_for(m, sym) => FilterResult::Intercept(Took::Shortcut(session, id)),
                // In the overview, the keys are the overview's.
                None if app.overview.open && !app.lock.is_locked() => FilterResult::Intercept(Took::Overview(h.modified_sym())),
                None => FilterResult::Forward,
            }
        });
        if let Some((m, sym)) = shown {
            self.key_shown(&m, sym);
        }
        if took.is_none() && typed {
            self.switcher_typed();
        }
        if let Some(t) = took {
            self.suppressed.insert(code);
            match t {
                Took::Bind(a) => self.run(a),
                Took::Shortcut(session, id) => self.shortcut_pressed(code, session, id, time),
                Took::Overview(sym) => self.overview_key(sym),
                Took::Switcher(sym) => self.switcher_key(sym),
                Took::PutBack => self.move_cancel(),
                Took::CancelDrag => self.cancel_drag(),
                Took::Question(allow) => self.own_question_key(allow),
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
        // The switcher's modifiers let go: its choice focused.
        self.switcher_keys_changed();
    }

    /// The action a chord is bound to: in a mode, that mode's keys only, and
    /// Escape leaves it.
    fn bound(&self, m: &ModifiersState, trigger: Trigger) -> Option<Action> {
        let held = (m.shift as u8 * mods::SHIFT) | (m.ctrl as u8 * mods::CTRL) | (m.alt as u8 * mods::ALT) | (m.logo as u8 * mods::SUPER);
        // Locked, only the binds said to run then (volume, brightness):
        // every other key is the lock surface's alone.
        let locked = self.lock.is_locked();
        if self.shortcuts_inhibited() && !locked {
            return None;
        }
        let find = |keys: &[Key]| keys.iter().find(|k| k.mods == held && k.trigger == trigger && (k.when_locked || !locked)).map(|k| k.action.clone());
        if locked {
            return find(&self.keys);
        }
        match &self.mode {
            Some(name) => find(self.modes.get(name).map_or(&[][..], |v| v)).or_else(|| (trigger == Trigger::Key(Keysym::Escape)).then_some(Action::LeaveMode)),
            None => find(&self.keys),
        }
    }

    /// Mod and the left button pressed on a window at (x, y): a floating
    /// one dragged, a tiled one moved by hand. Whether it was.
    pub(crate) fn mod_press(&mut self, id: WindowId, x: f64, y: f64) -> bool {
        if self.space.is_floating(id) {
            self.space.mark_room_of(id);
            self.dragging = Some((id, (x, y)));
            self.space.focus(id);
            self.layer_keys = None;
            self.focus_keyboard();
            self.arrange();
            return true;
        }
        if self.overview.open {
            return false;
        }
        self.space.focus(id);
        self.layer_keys = None;
        self.focus_keyboard();
        self.move_begin(id, x, y)
    }

    /// Mod, Shift and the left button pressed on a window, and the pointer
    /// gone further than a click: no selection, the drag Mod's own from
    /// where it was pressed (a floating window over the tiles at once,
    /// Shift being held). Whether it was.
    fn select_dragged(&mut self, x: f64, y: f64) -> bool {
        let Some((id, at)) = self.select_press else { return false };
        if (x - at.0).hypot(y - at.1) <= PRESS {
            return true;
        }
        self.select_press = None;
        if !self.mod_press(id, at.0, at.1) {
            return true;
        }
        // Its release ends the drag now, not a click.
        self.suppressed_buttons.remove(&0x110);
        self.pointer = at;
        self.pointer_moved(x, y, 0);
        true
    }

    pub fn pointer_moved(&mut self, x: f64, y: f64, time: u32) {
        if self.select_press.is_some() && self.select_dragged(x, y) {
            self.pointer = (x, y);
            return;
        }
        // A title bar held: past a press, the window is moved (crate::bars).
        if self.bars.pressed.is_some() && self.bar_dragged(x, y) {
            self.pointer = (x, y);
            return;
        }
        let from = std::mem::replace(&mut self.pointer, (x, y));
        self.own_question_hover(x, y);
        self.casts_follow_pointer(from);
        self.mirrors_follow_pointer(from);
        if from != (x, y) {
            self.pointer_shaken(x, y);
        }
        // The pointer is Stroma's to draw: it moved, its cursor plane goes
        // with it, or else a frame shows it; a drag's picture is always the
        // frame's.
        let planes = self.place_cursor();
        // A zoomed screen goes with the pointer, shown or hidden.
        let zoomed = self.heads[self.pointer_head()].zoom.is_on();
        if zoomed || (!planes && !matches!(self.cursor.shown(), smithay::input::pointer::CursorImageStatus::Hidden)) || self.drag_icon.surface().is_some() {
            self.layers_dirty = true;
            self.backend.redraw();
        }
        // A floating window dragged: after the pointer's own picture is
        // placed, so the cursor goes with it (Akusen 2026-12-22: it stayed
        // where the drag began while the window moved).
        if let Some((id, _)) = self.dragging {
            self.space.move_floating_with(id, Point { x: x - from.0, y: y - from.1 });
            // Onto another monitor: into the room shown there, still under
            // the pointer where it was taken (Akusen 2026-12-22: a floating
            // window stayed on its own monitor, cut at its edge).
            self.floating_crosses(id, from, (x, y));
            // Mod+Shift: over the tiles, to be tiled where it is let go.
            if self.mod_held() && self.shift_held() && self.tile_by_hand(id, x, y) {
                return;
            }
            self.arrange();
            return;
        }
        // A tab pulled off its strip: its window out of the group, moved by
        // hand from here.
        self.tab_pulled(x, y);
        // Moving by hand: the window follows, the placeholder goes where
        // it would land, no client hears the motion.
        let carrying = self.is_carrying();
        if carrying {
            self.carry_motion(x, y);
        } else if self.moving.is_some() {
            // A floating window held over the tiles without Shift any more:
            // floating again, under the pointer.
            if self.space.lifted_floating() && !self.shift_held() {
                self.untile_by_hand();
                return;
            }
            self.move_motion(x, y);
            return;
        }
        if self.zones.border.is_some() {
            self.border_motion(x, y);
            return;
        }
        // Resizing by hand: the window follows, no client hears the motion.
        if self.resizing.is_some() {
            self.resize_motion(x, y);
            return;
        }
        let head = self.pointer_head();
        self.space.set_active_monitor(self.heads[head].monitor);
        let corner = (f64::from(self.heads[head].at.0), f64::from(self.heads[head].at.1));
        if self.lock.is_locked() {
            self.pointer_focus = self.lock.surface_on(&self.heads[head].output).cloned().map(|s| (s, corner));
            let target = self.pointer_focus.clone().map(|(s, at)| (s, at.into()));
            let target = target.map(|(s, at)| (self.pointed(s), at));
            if let Some(p) = self.server.seat.get_pointer() {
                p.motion(self, target, &MotionEvent { location: (x, y).into(), serial: SERIAL_COUNTER.next_serial(), time: InputTime::from_millis(time) });
                p.frame(self);
            }
            return;
        }
        // Only a pointer that moved there opens the overview from a corner:
        // one told again where it is (at 0,0 at the start) does not.
        if from != (x, y) && !carrying {
            let (lx, ly) = self.heads[head].local(x, y);
            self.hot_corner(lx, ly);
        }
        // A fullscreen window's title bar brought down from the top edge,
        // and a title bar's button under the pointer lit.
        self.bar_reveal(x, y);
        self.bar_hover(x, y);
        // The switcher shown: the window the pointer is over is its choice.
        if self.switcher_open() {
            self.switcher_moved(x, y);
        }
        // In the overview the pointer reaches the bars, never a window: the
        // window under it is lit instead.
        if self.overview.open {
            let target = self.layer_over(x, y);
            self.overview_moved(x, y);
            self.pointer_focus = target.clone();
            let target = target.map(|(s, at)| (s, at.into()));
            let target = target.map(|(s, at)| (self.pointed(s), at));
            if let Some(p) = self.server.seat.get_pointer() {
                p.motion(self, target, &MotionEvent { location: (x, y).into(), serial: SERIAL_COUNTER.next_serial(), time: InputTime::from_millis(time) });
                p.frame(self);
            }
            return;
        }
        // Over a window's edge, the resize shape.
        if from != (x, y) && !carrying {
            self.edge_hover(x, y);
        }
        let (target, window) = self.pointer_target(x, y);
        // Only a pointer that moved takes the focus along: one told again
        // where it is (a surface changed under it, the overview left by a
        // key) leaves the focus where the keys put it. Nor does a window
        // take it from its own dialog: that opens in the middle, the
        // pointer still over the window, and DaVinci Resolve closes a
        // dialog that loses the focus (Akusen, 2026-12-15). A press does.
        if self.config.config().input.focus_follows_mouse
            && from != (x, y)
            && !carrying
            && let Some(id) = window
            && self.space.focused().is_none_or(|f| f != id && !self.space.is_dialog_of(f, id))
        {
            self.space.focus(id);
            self.focus_keyboard();
            self.arrange();
        }
        self.pointer_focus = target.clone();
        // A client let go (Mod+Escape) is not told the pointer is over it.
        let target = target.filter(|(s, _)| !self.is_released(s));
        let target: Option<(WlSurface, smithay::utils::Point<f64, smithay::utils::Logical>)> = target.map(|(s, at)| (s, at.into()));
        log::debug!("pointer at {x:.0},{y:.0} over {:?}", target.as_ref().map(|t: &(WlSurface, smithay::utils::Point<f64, smithay::utils::Logical>)| smithay::reexports::wayland_server::Resource::id(&t.0)));
        let target = target.map(|(s, at)| (self.pointed(s), at));
        if let Some(p) = self.server.seat.get_pointer() {
            p.motion(self, target, &MotionEvent { location: (x, y).into(), serial: SERIAL_COUNTER.next_serial(), time: InputTime::from_millis(time) });
            p.frame(self);
        }
        self.constrain_pointer();
    }

    /// What the pointer at a point is over, and the window when that is a
    /// window: over the windows, popups and overlay and top layers; then the
    /// windows; then what is under them. Under a fullscreen window the bars
    /// are hidden: only the overlay is over it.
    pub(crate) fn pointer_target(&self, x: f64, y: f64) -> (Option<PointerTarget>, Option<WindowId>) {
        use smithay::wayland::shell::wlr_layer::Layer;
        let head = self.head_at(x, y);
        let corner = (f64::from(self.heads[head].at.0), f64::from(self.heads[head].at.1));
        let (lx, ly) = self.heads[head].local(x, y);
        let output = &self.heads[head].output;
        let on_layout = |(s, at, _): (WlSurface, (f64, f64), bool)| (s, (at.0 + corner.0, at.1 + corner.1));
        let popup = self.popup_under(x, y).or_else(|| self.x11_overlay_under(x, y));
        let over: &[Layer] = if self.fullscreen_on(head) { &[Layer::Overlay] } else { &[Layer::Overlay, Layer::Top] };
        if let Some(t) = popup.or_else(|| crate::layers::under(output, lx, ly, over).map(on_layout)) {
            return (Some(t), None);
        }
        // A window's title bar is Stroma's: its client is not told.
        if let Some((id, _)) = self.bar_at(x, y) {
            return (None, Some(id));
        }
        match self.under(x, y) {
            // The window's subsurface there, if one takes the pointer.
            Some((id, at)) => {
                let root = self.windows[&id].toplevel.wl_surface();
                let target = match self.surfaces.subsurface_at(root, (x - at.0, y - at.1)) {
                    Some((s, o)) => (s, (at.0 + o.0, at.1 + o.1)),
                    None => (root.clone(), at),
                };
                (Some(target), Some(id))
            }
            None => (crate::layers::under(output, lx, ly, &[Layer::Bottom, Layer::Background]).map(on_layout), None),
        }
    }

    /// The layer surface over the windows at a point (a bar, a cell), and
    /// its corner on the screens.
    pub(crate) fn layer_over(&self, x: f64, y: f64) -> Option<PointerTarget> {
        use smithay::wayland::shell::wlr_layer::Layer;
        let head = self.head_at(x, y);
        let corner = (f64::from(self.heads[head].at.0), f64::from(self.heads[head].at.1));
        let (lx, ly) = self.heads[head].local(x, y);
        let popup = self.popup_under(x, y);
        popup.or_else(|| crate::layers::under(&self.heads[head].output, lx, ly, &[Layer::Overlay, Layer::Top]).map(|(s, at, _)| (s, (at.0 + corner.0, at.1 + corner.1))))
    }

    /// The window a press with Mod held is for: the one under the point,
    /// unless a layer surface is over it there, whose press it is then. A
    /// top surface under a fullscreen window is not shown, and takes none.
    fn mod_window(&self, x: f64, y: f64) -> Option<WindowId> {
        use smithay::wayland::shell::wlr_layer::Layer;
        let head = self.head_at(x, y);
        let (lx, ly) = self.heads[head].local(x, y);
        let over: &[Layer] = if self.fullscreen_on(head) { &[Layer::Overlay] } else { &[Layer::Overlay, Layer::Top] };
        if crate::layers::under(&self.heads[head].output, lx, ly, over).is_some() {
            return None;
        }
        self.under(x, y).map(|(id, _)| id)
    }

    /// The pointer has not moved but what is under it may have: a layer
    /// surface took input where it is (Bioma's input surfaces grow over the
    /// whole screen to learn where the pointer is, and the ring comes up
    /// there), or gave it back. The surface now under it is told it entered,
    /// as niri tells it; nothing is sent while it stays the same, so a
    /// client sees no motion that did not happen.
    pub fn repoint(&mut self) {
        if self.dragging.is_some() || self.lock.is_locked() {
            return;
        }
        let (x, y) = self.pointer;
        let (target, _) = self.pointer_target(x, y);
        let same = match (&target, &self.pointer_focus) {
            (Some((a, at)), Some((b, bt))) => a == b && at == bt,
            (None, None) => true,
            _ => false,
        };
        if !same {
            let time = self.start.elapsed().as_millis() as u32;
            self.pointer_moved(x, y, time);
        }
    }

    /// The action a mouse button or the wheel is bound to, with the
    /// modifiers held now.
    pub(crate) fn pointer_bound(&self, trigger: Trigger) -> Option<Action> {
        let m = self.server.seat.get_keyboard()?.modifier_state();
        self.bound(&m, trigger)
    }

    pub fn pointer_button(&mut self, x: f64, y: f64, button: u32, pressed: bool, time: u32) {
        const BTN_LEFT: u32 = 0x110;
        const BTN_RIGHT: u32 = 0x111;
        use smithay::wayland::shell::wlr_layer::Layer;
        if !pressed && self.overview.dragging_data {
            self.drag_let_go(true);
        }
        if pressed {
            self.drag_may_begin(self.next_window);
        }
        // A bound button is Stroma's, its press and its release: the
        // client under the pointer hears neither.
        if pressed && let Some(a) = self.pointer_bound(Trigger::Button(button)) {
            self.suppressed_buttons.insert(button);
            self.run(a);
            return;
        }
        if !pressed && self.zones.border.take().is_some() {
            self.space.commit_mark();
            self.suppressed_buttons.remove(&button);
            self.cursor.forced = None;
            self.edge_hover(x, y);
            self.arrange();
            return;
        }
        if !pressed && self.resizing.is_some() {
            self.suppressed_buttons.remove(&button);
            self.resize_end();
            return;
        }
        // Mod, Shift and a click: the window selected, or no longer.
        if !pressed && button == BTN_LEFT && let Some((id, _)) = self.select_press.take() {
            self.suppressed_buttons.remove(&button);
            self.toggle_selected(id);
            return;
        }
        // A title bar clicked, not dragged: its window focused, no more.
        if !pressed && button == BTN_LEFT && self.bars.pressed.take().is_some() {
            self.suppressed_buttons.remove(&button);
            return;
        }
        if !pressed && self.suppressed_buttons.remove(&button) {
            return;
        }
        // Stroma's own question takes a press on it, and its release.
        if pressed && !self.lock.is_locked() && self.own_question_press(x, y) {
            self.suppressed_buttons.insert(button);
            return;
        }
        // The switcher shown takes a press, and its release.
        if !self.lock.is_locked() && self.switcher_button(x, y, pressed) {
            self.suppressed_buttons.insert(button);
            return;
        }
        // The overview's, but over a bar. A drag of data let go there
        // drops onto the window under the pointer, the overview left first.
        if self.overview.open && !self.lock.is_locked() && self.layer_over(x, y).is_none() {
            if !pressed && self.overview.dragging_data {
                self.overview_drop();
                // The window under the pointer has just been told the drag
                // entered it, and a client decides what it takes as the
                // drag moves over it (GTK accepts nothing on entering): it
                // is told a motion where the pointer is, then the drop once
                // it has had time to accept, or the drop finds nothing
                // accepted and is lost.
                let moved = smithay::reexports::calloop::timer::Timer::from_duration(std::time::Duration::from_millis(DROP_AFTER_MS / 3));
                let _ = self.server.events.insert_source(moved, |_, _, app: &mut App| {
                    let (x, y) = app.pointer;
                    let time = app.start.elapsed().as_millis() as u32;
                    app.pointer_moved(x, y, time);
                    smithay::reexports::calloop::timer::TimeoutAction::Drop
                });
                let timer = smithay::reexports::calloop::timer::Timer::from_duration(std::time::Duration::from_millis(DROP_AFTER_MS));
                let _ = self.server.events.insert_source(timer, move |_, _, app: &mut App| {
                    if let Some(p) = app.server.seat.get_pointer() {
                        let time = app.start.elapsed().as_millis() as u32;
                        p.button(app, &ButtonEvent { serial: SERIAL_COUNTER.next_serial(), time: InputTime::from_millis(time), button, state: ButtonState::Released });
                        p.frame(app);
                    }
                    smithay::reexports::calloop::timer::TimeoutAction::Drop
                });
                return;
            } else if self.overview_button(x, y, pressed) {
                return;
            }
        }
        // Mod and the left button move a floating window; the client hears
        // neither the press nor the release.
        // A window's edge pressed: resized by hand. Mod and the right
        // button: from the corner nearest the pointer.
        if pressed && !self.lock.is_locked() && !self.overview.open {
            if button == BTN_LEFT
                && !self.mod_held()
                && let Some((b, off)) = self.border_at(x, y)
            {
                self.cursor.forced = Some(App::border_cursor(&b));
                // One step to undo, however far it is dragged.
                self.space.mark_room(b.room);
                self.zones.border = Some((b, off));
                self.suppressed_buttons.insert(button);
                return;
            }
            let edge = if button == BTN_LEFT && !self.mod_held() { self.edge_at(x, y) } else { None };
            let started = match edge {
                Some((w, e)) => {
                    self.resize_begin(w, e, x, y);
                    true
                }
                None if button == BTN_RIGHT && self.mod_held() => self.mod_window(x, y).is_some_and(|w| self.resize_from_corner(w, x, y)),
                None => false,
            };
            if started {
                self.suppressed_buttons.insert(button);
                return;
            }
        }
        // A title bar pressed: its buttons, a drag that moves the window,
        // a double click that maximizes it (crate::bars).
        if pressed && !self.lock.is_locked() && !self.overview.open && let Some((id, part)) = self.bar_at(x, y) {
            if self.bar_press(id, part, button, x, y) {
                self.suppressed_buttons.insert(button);
            }
            return;
        }
        if button == BTN_LEFT && !self.lock.is_locked() {
            // Let go: the window under the pointer is entered again, if
            // it was left as the move began (crate::moving).
            if !pressed && self.dragging.take().is_some() {
                self.space.commit_mark();
                self.arrange();
                self.repoint();
                return;
            }
            if !pressed && self.moving.is_some() && !self.is_carrying() {
                self.move_end();
                self.repoint();
                return;
            }
            // Mod, Shift and the left button, the modifiers of Mod+Shift+S
            // (Akusen 2026-12-14): a click selects the window, or no
            // longer; a drag is Mod's (`select_dragged`).
            if pressed
                && self.mod_held()
                && self.shift_held()
                && !self.overview.open
                && let Some(id) = self.mod_window(x, y)
            {
                self.select_press = Some((id, (x, y)));
                self.suppressed_buttons.insert(button);
                return;
            }
            if pressed
                && self.mod_held()
                && let Some(id) = self.mod_window(x, y)
                && self.mod_press(id, x, y)
            {
                return;
            }
        }
        if pressed && !self.lock.is_locked() && self.popup_under(x, y).is_none() {
            let head = self.head_at(x, y);
            let output = self.heads[head].output.clone();
            let (lx, ly) = self.heads[head].local(x, y);
            let over: &[Layer] = if self.fullscreen_on(head) { &[Layer::Overlay] } else { &[Layer::Overlay, Layer::Top] };
            let layer = crate::layers::under(&output, lx, ly, over);
            // The scratchpad shown: a press outside it hides it, and is
            // its alone; one on its glass between its windows reaches
            // nothing under it. The bars answer as they do.
            if layer.is_none() && self.space.pad_shown().is_some() {
                let pinned = self.under(x, y).is_some_and(|(id, _)| self.space.is_pinned(id));
                if !pinned && !self.on_pad_plate(head, lx, ly) {
                    self.suppressed_buttons.insert(button);
                    self.hide_scratchpad();
                    self.arrange();
                    return;
                }
                if !pinned && !self.under(x, y).is_some_and(|(id, _)| self.space.in_pad(id)) {
                    self.suppressed_buttons.insert(button);
                    return;
                }
            }
            match layer {
                // A layer surface that takes the keyboard (a launcher, a
                // cell with a field) gets it when pressed.
                Some((surface, _, true)) => {
                    self.layer_keys = Some(surface);
                    self.focus_keyboard();
                }
                Some(_) => {}
                None if button == BTN_LEFT && self.tab_pressed(x, y) => {}
                None => {
                    if let Some((id, _)) = self.under(x, y) {
                        self.space.focus(id);
                        if button == BTN_LEFT {
                            self.zones.pressed = Some((id, (x, y)));
                        }
                        self.layer_keys = None;
                        self.focus_keyboard();
                        self.arrange();
                    } else if button == BTN_LEFT {
                        // A press on nothing lets the selection go.
                        self.clear_selection();
                    }
                }
            }
        }
        if pressed {
            self.press_takes_back();
        }
        if let Some(p) = self.server.seat.get_pointer() {
            let state = if pressed { ButtonState::Pressed } else { ButtonState::Released };
            p.button(self, &ButtonEvent { serial: SERIAL_COUNTER.next_serial(), time: InputTime::from_millis(time), button, state });
            p.frame(self);
        }
        if !pressed && button == BTN_LEFT {
            self.tab_released(x, y);
        }
        // A window pressed and let go where it was is chosen.
        if !pressed
            && button == BTN_LEFT
            && let Some((id, at)) = self.zones.pressed.take()
            && (x - at.0).hypot(y - at.1) < PRESS
            && self.under(x, y).is_some_and(|(w, _)| w == id)
        {
            self.chosen(id);
        }
    }

    /// Two fingers scrolling on a touchpad: each way as the wheel's when
    /// Stroma takes it (a bind, the overview), else told to the surface
    /// under the pointer as fingers, whose lifting it hears too, so a list
    /// let go goes on by itself.
    fn finger_scroll(&mut self, dx: Option<f64>, dy: Option<f64>, time: u32) {
        if self.overview_scrolled(dx.unwrap_or(0.0), dy.unwrap_or(0.0)) {
            return;
        }
        let mut f = AxisFrame::new(InputTime::from_millis(time)).source(AxisSource::Finger);
        let mut told = false;
        for (axis, d) in [(InputAxis::Horizontal, dx), (InputAxis::Vertical, dy)] {
            let Some(d) = d else { continue };
            let taken = match axis {
                InputAxis::Horizontal => self.scroll_taken_across(d, 0),
                InputAxis::Vertical => self.scroll_taken(d, 0),
            };
            if taken {
                continue;
            }
            let k = self.config.config().input.touchpad.scroll_factor.unwrap_or(1.0).clamp(0.1, 10.0);
            f = if d == 0.0 { f.stop(axis) } else { f.value(axis, d * k) };
            told = true;
        }
        if told && let Some(p) = self.server.seat.get_pointer() {
            p.axis(self, f);
            p.frame(self);
        }
    }

    /// Whether a vertical scroll is Stroma's: a bound one, or the
    /// overview's.
    fn scroll_taken(&mut self, dy: f64, steps: i32) -> bool {
        // A bound wheel takes the scroll whole while its modifiers are held:
        // one action a notch (a touchpad's scroll, without notches, one
        // every WHEEL_FINGER of travel).
        let up = self.pointer_bound(Trigger::Wheel(-1));
        let down = self.pointer_bound(Trigger::Wheel(1));
        // In the overview the wheel that changes rooms zooms the map: Mod
        // and the wheel, where the hand goes for it (Akusen 2026-12-14).
        let open = self.overview.open;
        let (up, down) = [up, down].map(|a| a.map(|a| match a {
            Action::SwitchRoom(by) if open => Action::ZoomOverview(by),
            a => a,
        })).into();
        if up.is_some() || down.is_some() {
            // Fingers lifted: what was left of a notch is not the next's.
            if dy == 0.0 && steps == 0 {
                self.wheel = 0.0;
            }
            self.wheel += if steps != 0 { f64::from(steps) / 120.0 } else { dy / WHEEL_FINGER };
            while self.wheel >= 1.0 {
                self.wheel -= 1.0;
                if let Some(a) = down.clone() {
                    self.run(a);
                }
            }
            while self.wheel <= -1.0 {
                self.wheel += 1.0;
                if let Some(a) = up.clone() {
                    self.run(a);
                }
            }
            return true;
        }
        if self.overview_wheel(dy, steps, WHEEL_FINGER) {
            return true;
        }
        self.wheel = 0.0;
        false
    }

    /// The mouse's scroll factor (`[input.mouse] scroll-factor`), 1 unsaid.
    fn wheel_factor(&self) -> f64 {
        self.config.config().input.mouse.scroll_factor.unwrap_or(1.0).clamp(0.1, 10.0)
    }

    /// A wheel's scroll as programs are told it: its distance and its
    /// 120ths by the scroll factor, what a 120th short carried to the next.
    fn wheel_scaled(&mut self, d: f64, steps: i32, across: bool) -> (f64, i32) {
        let k = self.wheel_factor();
        if k == 1.0 {
            return (d, steps);
        }
        let rest = if across { &mut self.v120_rest.0 } else { &mut self.v120_rest.1 };
        if steps == 0 {
            return (d * k, 0);
        }
        // Turned the other way: what was left belongs to the other way.
        if rest.signum() != f64::from(steps).signum() {
            *rest = 0.0;
        }
        *rest += f64::from(steps) * k;
        let whole = rest.trunc();
        *rest -= whole;
        (d * k, whole as i32)
    }

    pub fn pointer_axis(&mut self, dy: f64, steps: i32, time: u32) {
        if self.scroll_taken(dy, steps) {
            return;
        }
        let (dy, steps) = self.wheel_scaled(dy, steps, false);
        if let Some(p) = self.server.seat.get_pointer() {
            let mut f = AxisFrame::new(InputTime::from_millis(time)).source(AxisSource::Wheel).value(InputAxis::Vertical, dy);
            if steps != 0 {
                f = f.v120(InputAxis::Vertical, steps);
            }
            p.axis(self, f);
            p.frame(self);
        }
    }

    /// A horizontal scroll: a bound one (Mod+WheelScrollLeft/Right) takes
    /// it a notch an action, as the wheel; else it goes to the surface
    /// under the pointer.
    pub fn pointer_haxis(&mut self, dx: f64, steps: i32, time: u32) {
        if self.scroll_taken_across(dx, steps) {
            return;
        }
        let (dx, steps) = self.wheel_scaled(dx, steps, true);
        if let Some(p) = self.server.seat.get_pointer() {
            let mut f = AxisFrame::new(InputTime::from_millis(time)).source(AxisSource::Wheel).value(InputAxis::Horizontal, dx);
            if steps != 0 {
                f = f.v120(InputAxis::Horizontal, steps);
            }
            p.axis(self, f);
            p.frame(self);
        }
    }

    /// Whether a horizontal scroll is bound, and so Stroma's.
    fn scroll_taken_across(&mut self, dx: f64, steps: i32) -> bool {
        let left = self.pointer_bound(Trigger::Tilt(-1));
        let right = self.pointer_bound(Trigger::Tilt(1));
        if left.is_some() || right.is_some() {
            if dx == 0.0 && steps == 0 {
                self.tilt = 0.0;
            }
            self.tilt += if steps != 0 { f64::from(steps) / 120.0 } else { dx / WHEEL_FINGER };
            while self.tilt >= 1.0 {
                self.tilt -= 1.0;
                if let Some(a) = right.clone() {
                    self.run(a);
                }
            }
            while self.tilt <= -1.0 {
                self.tilt += 1.0;
                if let Some(a) = left.clone() {
                    self.run(a);
                }
            }
            return true;
        }
        self.tilt = 0.0;
        false
    }

    /// The window under a point of the layout, and where its surface's
    /// corner is in the layout.
    pub(crate) fn under(&self, x: f64, y: f64) -> Option<(WindowId, (f64, f64))> {
        let head = self.head_at(x, y);
        let view = self.view(head);
        let (lx, ly) = self.heads[head].local(x, y);
        // A fullscreen window takes the whole screen, but for the
        // scratchpad and the pinned windows over it.
        let monitor = self.heads[head].monitor;
        let pad = (self.space.pad_shown() == Some(monitor) || self.space.any_pinned())
            && self.space.window_at_on(Point { x: lx + view.x, y: ly + view.y }, Some(monitor)).is_some_and(|w| self.space.in_pad(w) || self.space.is_pinned(w));
        if !pad && let Some(id) = self.fullscreen_window(head) {
            // Its dialogs over it have the point they cover.
            let p = Point { x: lx + view.x, y: ly + view.y };
            let dialog = self.space.arrange().into_iter().rev().find(|w| self.space.is_dialog_of(w.window, id) && self.windows.get(&w.window).is_some_and(|x| x.mapped) && w.rect.contains(p));
            if let Some(d) = dialog {
                let o = self.windows[&d.window].toplevel.geometry_offset();
                let bar = f64::from(self.windows[&d.window].bar);
                let at = self.heads[head].at;
                return Some((d.window, (d.rect.x - view.x - o.0 as f64 + f64::from(at.0), d.rect.y - view.y - o.1 as f64 + f64::from(at.1) + bar)));
            }
            let o = self.windows[&id].toplevel.geometry_offset();
            let at = self.heads[head].at;
            return Some((id, (f64::from(at.0 - o.0), f64::from(at.1 - o.1))));
        }
        let p = Point { x: lx + view.x, y: ly + view.y };
        let id = self.space.window_at_on(p, Some(self.heads[head].monitor))?;
        // Only one its head shows.
        if self.head_of_window(id) != head {
            return None;
        }
        let rect = self.space.arrange().into_iter().find(|w| w.window == id)?.rect;
        let win = self.windows.get(&id).filter(|w| w.mapped)?;
        let o = win.toplevel.geometry_offset();
        let at = self.heads[head].at;
        Some((id, (rect.x - view.x - o.0 as f64 + f64::from(at.0), rect.y - view.y - o.1 as f64 + f64::from(at.1) + f64::from(win.bar))))
    }

    // Actions.

    pub fn run(&mut self, action: Action) {
        log::debug!("{action}");
        let before = self.space.focused();
        // What moves the focus from the keyboard brings the pointer along.
        let warps = matches!(
            action,
            Action::FocusColumn(_)
                | Action::MoveColumn(_)
                | Action::SwitchRoom(_)
                | Action::SendToRoom(_)
                | Action::FocusWindow(_)
                | Action::ShowRoom(_)
                | Action::Undo
                | Action::Redo
                | Action::CenterColumn
                | Action::FocusRow(_)
                | Action::MoveRow(_)
                | Action::JoinColumn(_)
                | Action::LeaveColumn(_)
                | Action::GroupWith(_)
                | Action::Ungroup
                | Action::ToggleSwallow
                | Action::Bind
                | Action::Unbind
                | Action::ToggleGroup
                | Action::ToggleTissue
                | Action::Tab(_)
                | Action::GoToRoom(_)
                | Action::TakeToRoom(_)
                | Action::FocusMonitor(_)
                | Action::SendToMonitor(_)
                | Action::RoomPreset(_)
                | Action::FocusZone(_)
                | Action::SendToZone(_)
        );
        match action {
            Action::Spawn(cmd) => self.spawn(&cmd),
            Action::Quit => self.exit = true,
            Action::CloseWindow(which) => {
                for id in which.map_or_else(|| self.space.targets(), |id| vec![id]) {
                    if let Some(w) = self.windows.get(&id) {
                        w.toplevel.close();
                    }
                }
            }
            Action::FocusWindow(id) => {
                if self.windows.contains_key(&id) {
                    self.space.focus(self.in_place_of(id));
                }
            }
            Action::SwitchWindow(step, app) => self.switch_window(step, app),
            Action::ShowRoom(id) => self.space.show_room(stroma_space::RoomId(id)),
            Action::CenterColumn => self.space.center_column(),
            Action::ToggleFullscreen => {
                if let Some(id) = self.space.focused()
                    && let Some(w) = self.windows.get(&id)
                {
                    let (surface, on) = (w.toplevel.wl_surface().clone(), !w.fullscreen);
                    self.set_fullscreen(&surface, on);
                }
            }
            Action::ToggleFloating => {
                let placed = self.space.arrange();
                for id in self.space.targets() {
                    // Floating, it keeps its size, up to most of the screen.
                    let r = placed.iter().find(|p| p.window == id).map_or(Rect::default(), |p| p.rect);
                    let screen = self.heads[self.head_of_window(id)].size;
                    let size = Size { w: r.w.min(screen.0 as f64 * 0.8), h: r.h.min(screen.1 as f64 * 0.8) };
                    self.space.toggle_floating(id, size);
                    if let Some(w) = self.windows.get_mut(&id) {
                        w.asked = None;
                        // Placed by hand: a title it is given late leaves it.
                        w.shown = None;
                    }
                }
            }
            Action::TogglePinned => {
                for id in self.space.targets() {
                    self.toggle_pinned(id);
                }
            }
            Action::PowerMonitors(on) => self.backend.power(on, &self.renderer),
            Action::MirrorMonitors(on) => self.mirror_monitors(on),
            Action::SwitchLayout(to) => {
                if let Some(k) = self.server.seat.get_keyboard() {
                    k.with_xkb_state(self, |mut c| match to.as_str() {
                        "next" => c.cycle_next_layout(),
                        "prev" => c.cycle_prev_layout(),
                        n => c.set_layout(smithay::input::keyboard::Layout(n.parse().unwrap_or(0))),
                    });
                }
            }
            Action::RoomLayout(to) => {
                if let Some(room) = self.space.current_room() {
                    let now = self.space.room(room).map(|r| r.layout()).unwrap_or_default();
                    let layout = match to.as_str() {
                        "next" => now.step(1),
                        "prev" => now.step(-1),
                        name => stroma_space::Layout::from_name(name).unwrap_or(now),
                    };
                    log::info!("room {}: {}", room.0, layout.name());
                    // A divided room's: the zone's with the focus. One
                    // step to undo.
                    if let Some((zone, _)) = self.space.focused_zone(room) {
                        self.space.mark_room(room);
                        self.space.set_zone_layout(room, zone, layout);
                        self.space.commit_mark();
                    }
                }
            }
            Action::RoomPreset(to) => {
                if let Some(room) = self.space.current_room() {
                    self.space.mark_room(room);
                }
                self.room_preset(&to);
                self.space.commit_mark();
            }
            Action::SavePreset(name) => self.save_preset(&name),
            Action::FocusZone(by) => self.space.focus_zone(by as isize),
            Action::SendToZone(by) => self.space.send_to_zone(by as isize),
            Action::FocusColumn(by) => self.space.focus_column(by as isize),
            Action::MoveColumn(by) => self.space.move_column(by as isize),
            Action::SwitchRoom(by) => {
                // Under the scratchpad shown, which stays.
                let monitor = self.heads[self.pointer_head()].monitor;
                self.space.switch_room(monitor, by as isize);
            }
            Action::SendToRoom(by) => {
                let before = self.rooms_now();
                self.space.send_to_room(by as isize);
                self.tissue_sent(&before);
            }
            Action::Undo => {
                self.space.undo();
            }
            Action::Redo => {
                self.space.redo();
            }
            Action::ToggleSelected => {
                if let Some(w) = self.space.focused() {
                    self.toggle_selected(w);
                }
            }
            Action::ClearSelection => self.clear_selection(),
            Action::EnterMode(name) => {
                if self.modes.contains_key(&name) {
                    self.mode = Some(name);
                } else {
                    log::warn!("no mode `{name}`");
                }
            }
            Action::LeaveMode => self.mode = None,
            Action::ReloadConfig => self.reload_config(),
            Action::ReleasePointer => self.release_pointer(),
            Action::FocusRow(by) => self.space.focus_row(by as isize),
            Action::MoveRow(by) => self.space.move_row(by as isize),
            Action::JoinColumn(side) => self.space.join_column(side as isize),
            Action::LeaveColumn(side) => self.space.leave_column(side as isize),
            Action::GroupWith(side) => self.group_with(side),
            Action::Ungroup => {
                if let Some(f) = self.space.focused() {
                    self.tab_leave(f);
                }
            }
            Action::Tab(by) => self.tab_step(by),
            Action::ToggleSwallow => self.toggle_swallow(),
            Action::Bind => self.bind(),
            Action::Unbind => self.unbind(),
            // One key, both ways (Akusen 2026-12-14: Mod and a letter are
            // for programs, so each of Stroma's takes one key, with Shift).
            Action::ToggleGroup => {
                if let Some(f) = self.space.focused() {
                    if self.in_group(f) { self.tab_leave(f) } else { self.group_with(1) }
                }
            }
            Action::ToggleTissue => {
                if self.space.chosen().len() > 1 {
                    self.bind();
                } else {
                    self.unbind();
                }
            }
            Action::ToggleMaximized => self.space.toggle_maximized(),
            Action::ToggleOverview => self.toggle_overview(),
            Action::ZoomOverview(by) => self.zoom_overview(by),
            Action::Zoom(notches) => self.zoom_by(notches),
            Action::ZoomTo(percent, monitor) => {
                let head = match &monitor {
                    Some(name) => self.heads.iter().position(|h| h.name == *name),
                    None => Some(self.pointer_head()),
                };
                match head {
                    Some(head) => self.zoom_to(head, f64::from(percent) / 100.0),
                    None => log::warn!("zoom-to: no monitor {monitor:?}"),
                }
            }
            Action::ToggleZoom => self.toggle_zoom(),
            Action::FindPointer => self.find_pointer(),
            Action::TogglePointerHalo => self.toggle_halo(),
            Action::ToggleScratchpad => self.toggle_scratchpad(),
            Action::CycleScratchpadSize => self.cycle_scratchpad_size(),
            Action::SendToScratchpad => {
                // Into a hidden scratchpad: the window travels to the edge
                // it waits past, seen until it leaves the screen, not cut
                // at once to a plate that is not there.
                let going: Vec<WindowId> = self.space.targets().into_iter().filter(|w| !self.space.in_pad(*w)).collect();
                self.space.send_to_pad();
                if self.space.pad_shown().is_none() {
                    let until = Instant::now() + lasting(&self.motion.moving);
                    for w in going.into_iter().filter(|w| self.space.in_pad(*w)) {
                        self.pad_leaving.insert(w, until);
                    }
                }
                self.layer_keys = None;
            }
            Action::CycleWidth => self.space.cycle_width(&COLUMN_WIDTHS),
            Action::ResizeColumn(by) => self.space.resize_column(f64::from(by) / 100.0),
            Action::GoToRoom(n) => {
                let monitor = self.heads[self.pointer_head()].monitor;
                self.space.go_to_room(monitor, n.saturating_sub(1) as usize);
            }
            Action::TakeToRoom(n) => {
                let before = self.rooms_now();
                self.space.take_to_room(n.saturating_sub(1) as usize);
                self.tissue_sent(&before);
            }
            Action::FocusMonitor(by) => self.focus_monitor(by),
            Action::SendToMonitor(by) => {
                let from = self.space.focused().map_or_else(|| self.pointer_head(), |w| self.head_of_window(w));
                let to = self.head_beside(from, by);
                if to != from
                    && let Some(room) = self.space.active_room(self.heads[to].monitor)
                {
                    let before = self.rooms_now();
                    self.space.send_to(room);
                    self.tissue_sent(&before);
                    // The pointer goes with it, the focus the same window:
                    // the active monitor is the pointer's.
                    self.arrange();
                    self.warp_to_focus();
                }
            }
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
    /// The monitor so many places from the pointer's: its shown room's
    /// window focused, the pointer in its middle (the active monitor is the
    /// pointer's).
    fn focus_monitor(&mut self, by: i32) {
        let from = self.pointer_head();
        let to = self.head_beside(from, by);
        if to == from {
            return;
        }
        let h = &self.heads[to];
        let (monitor, centre) = (h.monitor, (f64::from(h.at.0) + f64::from(h.size.0) / 2.0, f64::from(h.at.1) + f64::from(h.size.1) / 2.0));
        let time = self.start.elapsed().as_millis() as u32;
        self.pointer_moved(centre.0, centre.1, time);
        self.space.set_active_monitor(monitor);
        if let Some(room) = self.space.active_room(monitor) {
            self.space.show_room(room);
        }
    }

    pub(crate) fn warp_to_focus(&mut self) {
        let Some(id) = self.space.focused() else { return };
        let head = self.head_of_window(id);
        let view = self.view(head);
        let at = self.heads[head].at;
        let Some(r) = self.space.arrange().into_iter().find(|p| p.window == id).map(|p| p.rect) else { return };
        let (lx, ly) = self.heads[head].local(self.pointer.0, self.pointer.1);
        if self.pointer_head() == head && r.contains(Point { x: lx + view.x, y: ly + view.y }) {
            return;
        }
        let c = r.centre();
        let time = self.start.elapsed().as_millis() as u32;
        self.pointer_moved((c.x - view.x).round() + f64::from(at.0), (c.y - view.y).round() + f64::from(at.1), time);
    }

    /// As a session (`--session`): systemd's and D-Bus's environment told
    /// where Stroma is, waited for (the startup programs come after), and
    /// `stroma-session.target` started, which brings
    /// `graphical-session.target` and the user's services that want it; at
    /// its end, the target stopped and the environment told it is gone.
    pub fn tell_session(&self, on: bool) {
        if !on {
            session_target("stop");
        }
        let mut vars = vec!["WAYLAND_DISPLAY", "XDG_CURRENT_DESKTOP", "XDG_SESSION_DESKTOP", "XDG_SESSION_TYPE", stroma_ipc::SOCKET_ENV];
        // Xwayland's, once it is ready; taken back at the end.
        if self.x11.display.is_some() || !on {
            vars.push("DISPLAY");
        }
        let mut command = if on {
            let mut c = std::process::Command::new("dbus-update-activation-environment");
            c.arg("--systemd").args(&vars);
            c
        } else {
            let mut c = std::process::Command::new("systemctl");
            c.args(["--user", "unset-environment"]).args(&vars);
            c
        };
        if let Some(d) = self.x11.display {
            command.env("DISPLAY", format!(":{d}"));
        }
        let status = command
            .env("WAYLAND_DISPLAY", &self.server.socket)
            .env(stroma_ipc::SOCKET_ENV, &self.socket_path)
            .env("XDG_CURRENT_DESKTOP", "Stroma")
            .env("XDG_SESSION_DESKTOP", "Stroma")
            .env("XDG_SESSION_TYPE", "wayland")
            .status();
        match status {
            Ok(s) if s.success() => log::info!("session environment {}", if on { "told" } else { "taken back" }),
            Ok(s) => log::warn!("session environment: {s}"),
            Err(e) => log::warn!("session environment: {e}"),
        }
        if on {
            session_target("start");
        }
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
            .envs(self.x11.display.map(|d| ("DISPLAY", format!(":{d}"))))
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

    /// A request from the process `peer` on the socket: a question answered
    /// only by the shell (crate::permissions), and input and screenshots
    /// only by the shell or a program allowed them, so the socket is no way
    /// around asking. Headless (tests, benches) the socket is free.
    /// Whether a peer of the socket is a sandboxed program (not the
    /// shell's, not a headless Stroma's tests).
    pub(crate) fn peer_is_shell(&self, pid: i32) -> bool {
        matches!(self.backend, Backend::Headless(_)) || crate::permissions::under_shell(pid, &self.config.config().permissions.shell)
    }

    pub(crate) fn peer_boxed(&self, peer: Option<i32>) -> bool {
        let free = matches!(self.backend, Backend::Headless(_));
        let named = &self.config.config().permissions.shell;
        !free && !peer.is_some_and(|p| crate::permissions::under_shell(p, named)) && peer.is_none_or(crate::permissions::sandboxed)
    }

    pub fn answer_peer(&mut self, request: Request, peer: Option<i32>) -> Answer {
        let free = matches!(self.backend, Backend::Headless(_));
        let named = self.config.config().permissions.shell.clone();
        let shell = peer.is_some_and(|p| crate::permissions::under_shell(p, &named));
        let may = |app: &mut App, power: stroma_ipc::Power| {
            free || shell || peer.is_some_and(|p| {
                let path = std::fs::read_link(format!("/proc/{p}/exe")).map(|x| x.to_string_lossy().into_owned()).unwrap_or_default();
                app.config.config().permissions.policy(&path, power) == stroma_config::Policy::Allow
            })
        };
        // A sandboxed program is told the version, nothing else: no
        // actions (a command run outside its sandbox, the session ended),
        // no windows' titles, no input or screenshots.
        let boxed = self.peer_boxed(peer);
        match request {
            Request::Version => self.answer(Request::Version),
            _ if boxed => Err("not from a sandboxed program: only the version is told".into()),
            Request::AnswerPermission { id, answer } if free || shell => self.answer_permission(id, answer).map(|()| Reply::Done),
            Request::AnswerPermission { .. } => Err("a question is answered by the shell, or on Stroma's own dialog".into()),
            Request::ShowingPermission(id) if free || shell => {
                self.showing_permission(id);
                Ok(Reply::Done)
            }
            Request::ShowingPermission(_) => Err("only the shell shows questions".into()),
            Request::ShowingPick if !(free || shell) => Err("only the shell shows the choice".into()),
            Request::ShowKeys(_) if !(free || shell) => Err("only the shell shows the keys".into()),
            Request::WatchFrames(_) if !(free || shell) => Err("only the shell follows a window's frames".into()),
            Request::Input(_) if !may(self, stroma_ipc::Power::Input) => {
                Err("input over the socket: only the shell, or a program `[permissions]` allows `input`".into())
            }
            Request::Screenshot(_) | Request::ScreenshotOf { .. } if !may(self, stroma_ipc::Power::Capture) => {
                Err("a screenshot over the socket: only the shell, or a program `[permissions]` allows `capture`".into())
            }
            r => self.answer(r),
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
                        position: self.heads.iter().find(|h| h.monitor == m.id).map_or([0.0, 0.0], |h| [f64::from(h.at.0), f64::from(h.at.1)]),
                        rooms: m.rooms().iter().map(|r| r.0).collect(),
                        active_room: self.space.active_room(m.id).map_or(0, |r| r.0),
                        frames: self.heads.iter().find(|h| h.monitor == m.id).map_or(0, |h| h.frames),
                        hdr: self.backend.hdr_of(&m.name).map(|(white, _)| white),
                        icc: self.heads.iter().find(|h| h.monitor == m.id).and_then(|h| Some(h.icc.read.as_ref()?.as_ref().ok()?.name.clone())),
                        icc_error: self.heads.iter().find(|h| h.monitor == m.id).and_then(|h| h.icc.read.as_ref()?.as_ref().err().cloned()),
                        mirrored_on: self.mirrored_on(&m.name),
                        streamed: self.heads.iter().find(|h| h.monitor == m.id).and_then(|h| h.matched).map(|(w, h)| [w, h]),
                        scanout: self.heads.iter().position(|h| h.monitor == m.id).filter(|i| self.fullscreen_on(*i)).and_then(|i| self.heads[i].scanout.clone()),
                        tearing: self.heads.iter().position(|h| h.monitor == m.id).is_some_and(|i| self.tears(i)),
                    })
                    .collect(),
            )),
            // Taken by the socket before it gets here.
            Request::EventStream => Err("an event stream is opened on a connection of its own".into()),
            Request::Frames => Ok(Reply::Frames(self.frames)),
            Request::Under(at) => Ok(Reply::Under(self.under_report(at))),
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
                    scene_clients: self.scene_protocol.clients(),
                    pictures: self.surfaces.counts().0,
                    buffers: self.surfaces.counts().1,
                }))
            }
            Request::Screenshot(path) => self.screenshot(&path, None).map(|_| Reply::Done),
            Request::ScreenshotOf { path, monitor } => self.screenshot(&path, Some(&monitor)).map(|_| Reply::Done),
            Request::Action(a) => {
                self.run(a);
                Ok(Reply::Done)
            }
            Request::Input(i) => {
                self.input(i);
                Ok(Reply::Done)
            }
            Request::AnswerPermission { id, answer } => self.answer_permission(id, answer).map(|()| Reply::Done),
            Request::ShowingPermission(id) => {
                self.showing_permission(id);
                Ok(Reply::Done)
            }
            Request::WatchFrames(window) => self.watch_frames(window).map(|()| Reply::Done),
            Request::ShowKeys(on) => {
                self.show_keys = on;
                log::info!("keys {}", if on { "shown" } else { "no longer shown" });
                Ok(Reply::Done)
            }
            Request::ShowingPick => {
                if self.casting.picking.is_some() && !self.casting.pick_shown {
                    self.casting.pick_shown = true;
                    self.redraw_everywhere();
                }
                Ok(Reply::Done)
            }
            Request::CancelPick => {
                self.cancel_pick_asked();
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
            // A window moved by hand is where its placeholder is, in no
            // column; its tissue carried with it, each where it would
            // stand in the placeholder.
            .flat_map(|p| {
                if App::is_holder(p.window) {
                    self.space.lifted_in(p.rect).into_iter().map(|(window, rect)| stroma_space::Placed { window, rect, ..p }).collect()
                } else {
                    vec![p]
                }
            })
            .filter_map(|p| {
                let moving = self.space.is_lifted(p.window);
                let w = self.windows.get(&p.window)?;
                let surface = w.toplevel.wl_surface();
                let (title, app_id) = w.toplevel.title_and_app();
                let (title, app_id) = ((!title.is_empty()).then_some(title), (!app_id.is_empty()).then_some(app_id));
                let pid = self.server.handle.get_client(smithay::reexports::wayland_server::Resource::id(surface)).ok().and_then(|c| c.get_credentials(&self.server.handle).ok()).map(|c| c.pid);
                let whole = self.space.room_rect(p.room).filter(|_| w.fullscreen && p.floating);
                let room = self.space.room_rect(p.room).unwrap_or_default();
                let spot = self.space.place(p.window).map(|pl| pl.spot).filter(|_| !moving);
                let Rect { x, y, w: width, h } = whole.unwrap_or(p.rect);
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
                    urgent: w.urgent,
                    fullscreen: w.fullscreen,
                    pinned: p.pinned,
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
                        urgent: room.windows().any(|x| self.windows.get(&x).is_some_and(|w| w.urgent)),
                        focused_window: self.space.room_focus(*id),
                        layout: room.layout().name().to_owned(),
                        preset: room.preset().map(str::to_owned),
                    })
                })
            })
            .collect()
    }

    /// The window holding the keyboard, if a window does.
    pub fn keyboard_window(&self) -> Option<u64> {
        let surface = self.server.seat.get_keyboard()?.current_focus()?.surface()?;
        self.window_of(&surface)
    }

    pub fn keyboard_record(&mut self) -> stroma_ipc::Keyboard {
        let (latched, locked) = self.kept_names();
        let Some(k) = self.server.seat.get_keyboard() else { return stroma_ipc::Keyboard { layouts: Vec::new(), current: 0, latched, locked } };
        k.with_xkb_state(self, |c| {
            let xkb = c.xkb().lock().unwrap();
            stroma_ipc::Keyboard { layouts: xkb.layouts().map(|l| xkb.layout_name(l).to_owned()).collect(), current: xkb.active_layout().0 as usize, latched: latched.clone(), locked: locked.clone() }
        })
    }

    /// What a head shows now, in its own coordinates: the windows' scene
    /// seen from its origin, its layer surfaces, the popups of its windows
    /// and of its layer surfaces, the pointer if it is on it. `cursor`:
    /// with the pointer drawn over it (frames, and captures that ask for
    /// it; not screenshots for tests).
    pub fn composed(&mut self, head: usize, cursor: bool) -> genoma_render::DrawList {
        let scale = self.heads[head].scale as f32;
        self.composed_logical(head, cursor, true).scaled(scale)
    }

    /// A head's frame in logical units, as the layout has it: `composed`
    /// grows it to the head's pixels. `ramps`: with the gamma ramps over it.
    pub(crate) fn composed_logical(&mut self, head: usize, cursor: bool, ramps: bool) -> genoma_render::DrawList {
        use smithay::wayland::shell::wlr_layer::Layer;
        if self.lock.is_locked() {
            let mut list = self.locked_frame(head);
            if cursor {
                self.draw_cursor(&mut list, head);
            }
            if ramps {
                self.draw_gamma(&mut list, head);
            }
            return list;
        }
        // Arriving from the greeter (crate::arrival): black, the wallpaper
        // fading in, then the rest.
        let (wall, rest) = self.arrival(head, Instant::now());
        let arriving = wall < 1.0 || rest < 1.0;
        let mut list = if arriving { self.heads[head].black.draw_list(1.0) } else { self.heads[head].ground.draw_list(1.0) };
        // In the overview the windows are drawn back through a lens, a
        // fullscreen one too (crate::overview).
        let lens = self.lens(head);
        // A fullscreen window covers the bars (the top layer), not what
        // is over everything (the overlay).
        let fullscreen = self.fullscreen_on(head) && lens.is_none();
        // What stands on the wallpaper (Bioma's organisms) leaves quickly
        // as the overview comes, and comes back as it leaves.
        let bare = (self.overview.bare as f32).clamp(0.0, 1.0);
        if lens.is_none() {
            if arriving {
                self.draw_layers_faded(&mut list, head, &[Layer::Background], wall);
            } else {
                self.draw_layers(&mut list, head, &[Layer::Background]);
            }
            self.draw_layers_faded(&mut list, head, &[Layer::Bottom], (1.0 - bare) * rest);
            if fullscreen {
                self.draw_layers_faded(&mut list, head, &[Layer::Top], rest);
            }
        } else {
            // The overview comes over the wallpaper as frost, as far as it
            // has come.
            let s = (self.overview.amount as f32).clamp(0.0, 1.0);
            let (w, h) = (self.heads[head].size.0 as f32, self.heads[head].size.1 as f32);
            self.draw_layers(&mut list, head, &[Layer::Background]);
            list.split();
            crate::glass::backdrop(&mut list, [w, h], [0.0, 0.0, w, h], 0.0, crate::overview::FROST, genoma_render::Image::NO_FILTER, 0x0e0e_0000 | head as u64);
            if let Some(frost) = list.images.last_mut() {
                frost.alpha = s;
            }
            list.split();
            self.draw_layers_faded(&mut list, head, &[Layer::Bottom], 1.0 - bare);
        }
        list.split();
        if !lens.is_none() {
            self.draw_overview(&mut list, head, lens);
        } else if arriving {
            // Held, then softly in after the wallpaper.
            if rest > 0.0 {
                let mut part = genoma_render::DrawList::default();
                self.draw_windows(&mut part, head);
                let (w, h) = (self.heads[head].size.0 as f32, self.heads[head].size.1 as f32);
                crate::layers::faded(&mut list, part, rest, [0.0, 0.0, w, h]);
            }
        } else {
            self.draw_windows(&mut list, head);
            if !fullscreen {
                self.draw_soften(&mut list, head);
            }
        }
        let over: &[Layer] = if fullscreen { &[Layer::Overlay] } else { &[Layer::Top, Layer::Overlay] };
        if arriving {
            self.draw_layers_faded(&mut list, head, over, rest);
        } else {
            self.draw_layers(&mut list, head, over);
        }
        self.draw_switcher(&mut list, head);
        self.draw_own_question(&mut list, head);
        self.draw_drag_icon(&mut list, head);
        self.draw_halo(&mut list, head);
        if cursor {
            self.draw_cursor(&mut list, head);
        }
        if ramps {
            self.draw_gamma(&mut list, head);
        }
        list
    }

    /// A head's windows as they are: the scene of windows seen from its
    /// origin, the windows crossing to another head, their popups, X11's
    /// menus.
    fn draw_windows(&mut self, list: &mut genoma_render::DrawList, head: usize) {
        // `shifted` takes away: the head's origin goes to its corner.
        let o = self.heads[head].origin;
        // The scratchpads' windows drawn apart, cut to their plate: one
        // scrolled past it does not show outside it.
        let now = Instant::now();
        self.pad_leaving.retain(|_, until| *until > now);
        let leaving: std::collections::HashSet<NodeId> = self.pad_leaving.keys().filter_map(|id| self.windows.get(id)).map(|w| w.frame.node).collect();
        let pad_windows: std::collections::HashSet<NodeId> = self.all_pad_nodes().into_iter().filter(|n| *n != self.pad_plate && !leaving.contains(n)).collect();
        // The plate on its own head only (crate::scratchpad::pad_plate_on).
        let mut left_out = pad_windows.clone();
        if self.space.pad_home() != Some(self.heads[head].monitor) {
            left_out.insert(self.pad_plate);
        }
        // The window moved by hand is drawn apart, smaller, over the rest.
        let lifted: Vec<NodeId> = self.moving.as_ref().map(|m| self.lifted_nodes(m.window).into_iter().chain(self.carried_tray.map(|(n, _)| n)).collect()).unwrap_or_default();
        left_out.extend(lifted);
        // Windows past their zone's edge (crate::zones): those out of it
        // not at all, those across it apart, cut there; what stands over
        // the tiles then over them.
        // The pinned windows apart, over all of it (stroma-space's pins).
        let pinned = self.pinned_nodes();
        left_out.extend(pinned.iter().copied());
        let cuts = self.zone_cuts(head);
        left_out.extend(cuts.hidden.iter().copied());
        let mut top: Option<genoma_render::DrawList> = None;
        let scene = if cuts.parts.is_empty() {
            self.scene.draw_list_without(1.0, &left_out)
        } else {
            let tiles: std::collections::HashSet<NodeId> = self.windows.iter().filter(|(id, w)| !w.fullscreen && !self.space.is_floating(**id)).map(|(_, w)| w.frame.node).collect();
            let first = self.stacked.iter().rposition(|n| tiles.contains(n) && !pad_windows.contains(n)).map_or(self.stacked.len(), |i| i + 1);
            let over: std::collections::HashSet<NodeId> = self.stacked[first..].iter().copied().collect();
            let mut under: std::collections::HashSet<NodeId> = self.stacked[..first].iter().copied().collect();
            under.extend(left_out.iter().copied());
            top = Some(self.scene.draw_list_without(1.0, &under));
            let mut without = cuts.all();
            without.extend(left_out.iter().copied());
            without.extend(over);
            self.scene.draw_list_without(1.0, &without)
        };
        // The scratchpad's glass over a room with nothing under it: the
        // scene frosts only what it draws itself, so Stroma frosts the
        // wallpaper there.
        if !top.as_ref().unwrap_or(&scene).groups.iter().any(|g| g.live)
            && self.config.config().scratchpad.glass == stroma_config::PadGlass::Frost
            && let Some(r) = self.pad_plate_on(head)
        {
            let (w, h) = (self.heads[head].size.0 as f32, self.heads[head].size.1 as f32);
            let (sigma, filter) = self.shell_glass();
            crate::glass::backdrop(list, [w, h], r, self.look.radius, sigma, filter, 0x0bad_0000 | head as u64);
            list.split();
        }
        // What is behind a see-through window frosted, as the shell's glass
        // is: the scene frosts only what it draws itself, not the
        // wallpaper and the shell under it (STROMA_NO_GLASS: none).
        if std::env::var_os("STROMA_NO_GLASS").is_none() {
            let (w, h) = (self.heads[head].size.0 as f32, self.heads[head].size.1 as f32);
            let (sigma, filter) = self.shell_glass();
            let mut any = false;
            for id in &self.see_through {
                let cut = cuts.parts.iter().find(|(_, n)| self.windows.get(id).is_some_and(|w| n.contains(&w.frame.node))).map(|(c, _)| *c);
                let Some(win) = self.windows.get(id).filter(|w| w.mapped && !left_out.contains(&w.frame.node)) else { continue };
                if self.head_of_window(*id) != head {
                    continue;
                }
                let Some(e) = self.scene.extent(win.frame.node) else { continue };
                let r = [e[0] - o.0, e[1] - o.1, e[2], e[3]];
                if r[0] >= w || r[1] >= h || r[0] + r[2] <= 0.0 || r[1] + r[3] <= 0.0 {
                    continue;
                }
                let before = list.images.len();
                crate::glass::backdrop(list, [w, h], r, self.look.radius, sigma, filter, 0x0f40_0000_0000 | id);
                if list.images.len() > before
                    && let Some(frost) = list.images.last_mut()
                {
                    frost.mask = self.frost_mask(*id, r, o);
                    if let Some(cut) = cut {
                        frost.clip = cut;
                    }
                }
                any = true;
            }
            if any {
                list.split();
            }
        }
        let crossing = self.crossing_over(head);
        if crossing.is_empty() {
            let mut shown = scene.shifted(o.0, o.1);
            for (cut, nodes) in &cuts.parts {
                list.append(std::mem::take(&mut shown));
                let others: std::collections::HashSet<NodeId> = self.stacked.iter().copied().filter(|n| !nodes.contains(n)).collect();
                let mut part = self.scene.draw_list_without(1.0, &others).shifted(o.0, o.1);
                cut_to(&mut part, *cut);
                list.split();
                list.append(part);
                list.split();
            }
            if let Some(top) = top {
                shown = top.shifted(o.0, o.1);
            }
            // The scratchpad's lens bends what is under it: the scene
            // gives it only what the scene draws, so the wallpaper and the
            // shell under it are added, from what the frame holds so far.
            if self.config.config().scratchpad.glass == stroma_config::PadGlass::Lens && self.pad_plate_on(head).is_some() {
                lens_reads_the_frame(&mut shown, list);
            }
            list.append(shown);
        } else {
            list.append(scene.clone().shifted(o.0, o.1));
            if let Some(top) = top {
                list.split();
                list.append(top.shifted(o.0, o.1));
            }
            for (shift, cut) in crossing {
                let mut part = scene.clone().shifted(shift.0, shift.1);
                cut_to(&mut part, cut);
                list.split();
                list.append(part);
            }
        }
        if !pad_windows.is_empty()
            && let Some(r) = self.pad_plate_on(head)
        {
            let (w, h) = (self.heads[head].size.0 as f32, self.heads[head].size.1 as f32);
            // On the side the plate goes on past the screen, cut where
            // its windows' area ends: none peeks in at the screen's edge.
            let i = crate::scratchpad::PAD_INSET;
            let area = self.space.pad_area(self.heads[head].monitor, true);
            let (aw, ah) = area.map_or((r[2], r[3]), |a| (a.w as f32, a.h as f32));
            let cut = if self.pad_from_bottom(head) {
                [r[0] + i, r[1] + i, r[0] + r[2] - i, r[1] + ah]
            } else {
                [r[0] + r[2] - aw, r[1] + i, r[0] + r[2] - i, r[1] + r[3] - i]
            };
            let cut = [cut[0].max(0.0), cut[1].max(0.0), cut[2].min(w), cut[3].min(h)];
            if cut[0] < cut[2] && cut[1] < cut[3] {
                // What is behind a see-through window on the scratchpad
                // frosted too, as behind any other (Akusen, 2026-12-09):
                // the plate and what it shows, cut where the windows are.
                if std::env::var_os("STROMA_NO_GLASS").is_none() {
                    let (sigma, filter) = self.shell_glass();
                    let mut any = false;
                    for id in &self.see_through {
                        let Some(win) = self.windows.get(id).filter(|w| w.mapped && pad_windows.contains(&w.frame.node)) else { continue };
                        if self.head_of_window(*id) != head {
                            continue;
                        }
                        let Some(e) = self.scene.extent(win.frame.node) else { continue };
                        let r = [e[0] - o.0, e[1] - o.1, e[2], e[3]];
                        let before = list.images.len();
                        crate::glass::backdrop(list, [w, h], r, self.look.radius, sigma, filter, 0x0f41_0000_0000 | id);
                        if list.images.len() > before
                            && let Some(frost) = list.images.last_mut()
                        {
                            frost.clip = cut;
                            frost.mask = self.frost_mask(*id, r, o);
                            any = true;
                        }
                    }
                    if any {
                        list.split();
                    }
                }
                let others: std::collections::HashSet<NodeId> = self.stacked.iter().copied().filter(|n| !pad_windows.contains(n)).collect();
                let mut part = self.scene.draw_list_without(1.0, &others).shifted(o.0, o.1);
                cut_to(&mut part, cut);
                list.split();
                list.append(part);
            }
        }
        self.draw_pinned(list, head, 1.0);
        // Its windows' popups over every window, under the top layers.
        let moved: Vec<WindowId> = self.moving.as_ref().map(|m| std::iter::once(m.window).chain(self.carried.iter().map(|(w, _)| *w)).collect()).unwrap_or_default();
        let roots: Vec<(WlSurface, NodeId)> = self.windows.iter().filter(|(id, w)| w.mapped && !moved.contains(id) && !self.out_of_sight(**id) && self.head_of_window(**id) == head).map(|(_, w)| (w.toplevel.wl_surface().clone(), w.frame.node)).collect();
        for (root, frame) in &roots {
            if let Some(e) = self.scene.extent(*frame) {
                self.draw_popups(list, root, (f64::from(e[0] - o.0), f64::from(e[1] - o.1)), head);
            }
        }
        // X11's menus and tooltips, where X11 puts them, over the windows.
        self.draw_x11_overlays(list, head);
        self.draw_lifted(list, head);
    }

    /// The windows on their way from another head to theirs, over this
    /// head: for each, how far the scene of windows is moved to show it
    /// here (a point p of it is at p − shift) and the part of this head it
    /// covers. The scene seen from their head's origin, moved by the
    /// distance between the two heads' corners, cut to the window. A window
    /// that has arrived is let go.
    fn crossing_over(&mut self, head: usize) -> Vec<((f32, f32), [f32; 4])> {
        let now = Instant::now();
        self.crossing.retain(|_, until| now < *until + Duration::from_millis(4));
        let (w, h) = self.heads[head].size;
        let here = self.heads[head].at;
        let mut out = Vec::new();
        for id in self.crossing.keys() {
            let to = self.head_of_window(*id);
            if to == head {
                continue;
            }
            let Some(e) = self.windows.get(id).filter(|w| w.mapped).and_then(|w| self.scene.extent(w.frame.node)) else { continue };
            let (o, at) = (self.heads[to].origin, self.heads[to].at);
            let shift = (o.0 - (at.0 - here.0) as f32, o.1 - (at.1 - here.1) as f32);
            let cut = [e[0] - shift.0, e[1] - shift.1, e[0] - shift.0 + e[2], e[1] - shift.1 + e[3]];
            let cut = [cut[0].max(0.0), cut[1].max(0.0), cut[2].min(w as f32), cut[3].min(h as f32)];
            if cut[0] < cut[2] && cut[1] < cut[3] {
                out.push((shift, cut));
            }
        }
        out
    }

    /// The scene of windows laid out: once a frame, before any head's
    /// list. Its root covers every head's origin and the rooms around it:
    /// Genoma leaves out what falls outside the root.
    pub(crate) fn lay_out_windows(&mut self) {
        let (w, h) = crate::heads::scene_size(&self.heads);
        self.scene.layout(Some(w), Some(h));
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

    /// A head as it stands (the first, unless named), drawn into a picture
    /// of its own.
    fn screenshot(&mut self, path: &str, output: Option<&str>) -> Result<(), String> {
        if let Some(n) = output.filter(|n| self.is_mirror(n)) {
            self.lay_out_windows();
            self.scene.begin_parts();
            let shot = self.mirror_shot(n);
            self.scene.end_parts();
            let ((w, h), list) = shot.ok_or_else(|| format!("{n} mirrors nothing"))?;
            let rgba = if matches!(self.backend, Backend::Tty(_)) { self.shot_into(w, h, list)? } else { self.renderer.snapshot(w, h, list)? };
            return image::save_buffer(path, &rgba, w, h, image::ExtendedColorType::Rgba8).map_err(|e| format!("{path}: {e}"));
        }
        let head = match output {
            Some(n) => self.heads.iter().position(|h| h.name == n).ok_or_else(|| format!("no monitor {n}"))?,
            None => 0,
        };
        let (w, h) = self.heads[head].pixels();
        self.lay_out_windows();
        // STROMA_SHOT_CURSOR: the pointer in it too, for checking how it is
        // drawn (a screenshot leaves it out, as grim does).
        self.scene.begin_parts();
        let list = self.composed(head, std::env::var_os("STROMA_SHOT_CURSOR").is_some());
        self.scene.end_parts();
        // STROMA_SHOT_INTO, and always on a terminal: drawn as a terminal
        // draws its frames (Genoma's `draw_into` on a GBM buffer), so a
        // picture of what the monitor was sent can be set beside what it
        // shows.
        // STROMA_SHOT_PANEL: the panel's own frame, black around a picture
        // sized for a stream.
        let (w, h, list) = match self.heads[head].matched.filter(|_| std::env::var_os("STROMA_SHOT_PANEL").is_some()) {
            Some(_) => {
                let (w, h) = crate::heads::turned(self.heads[head].mode, self.heads[head].transform);
                self.scene.begin_parts();
                let list = self.mirrored(head, (w, h));
                self.scene.end_parts();
                (w, h, list)
            }
            None => (w, h, list),
        };
        // The terminal's last frame is the panel's, turned as it stands:
        // a screenshot is upright, so one of a turned panel is drawn anew.
        let upright = self.heads[head].turn() == 0 && self.heads[head].matched.is_none();
        let rgba = if let Some(f) = self.heads[head].into.as_mut().filter(|_| upright).and_then(|i| i.last_frame()) {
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

    /// A head's frame drawn where its backend shows it. Some: what its
    /// casts may copy it from (crate::casting); none when it was not drawn
    /// in a buffer of the renderer's keeping (a client's shown straight).
    fn draw_head(&mut self, head: usize, now: Instant) -> Option<crate::casting::Shown> {
        let cursor = !self.cursor_on_planes;
        let started = Instant::now();
        // Cast: the pointer over the frame rather than in it, so the casts
        // copy it whether they show the pointer or not.
        let cast = self.is_cast(head);
        let over = cursor && cast;
        // Streamed to a device of another size: whole in the middle of the
        // panel (crate::streaming). Its casts have that size, so they draw
        // their own rather than copy this.
        let matched = self.heads[head].matched.map(|_| crate::heads::turned(self.heads[head].mode, self.heads[head].transform));
        let list = match matched {
            Some(panel) => self.mirrored(head, panel),
            // The ramps over it too: the casts are without them.
            None if cast => {
                let mut list = if over { self.seen_under_pointer(head) } else { self.seen_bare(head, cursor) };
                self.ramps_above(&mut list, head);
                list
            }
            None => self.seen(head, cursor),
        };
        let pace = &mut self.heads[head].pace;
        pace.compose = pace.compose.max(started.elapsed());
        // Onto the panel as it stands: composed upright, turned there.
        let mut list = list;
        list.turn = self.heads[head].turn();
        list.recolour = crate::access::recolour(self.config.config().accessibility.colour_filter);
        // A fullscreen window alone on it: its buffer shown straight.
        if matched.is_some() {
            self.heads[head].scanout = Some("sized for a stream".into());
            self.forget_popup_places_of(head);
        } else if self.scan_out(head, &list) {
            return None;
        }
        let shown = |owner: u32| matched.is_none().then_some(crate::casting::Shown { owner, pointer: cursor && !over });
        let (w, h) = self.heads[head].mode;
        let target = self.heads[head].target;
        let told = self.rendered_tx.clone();
        let tell = move || {
            if let Some(t) = told {
                let _ = t.send(now);
            }
        };
        match self.backend {
            Backend::Nested(_) => {
                self.renderer.draw(target, w, h, list, Box::new(|_| {}));
                // Buffers the GPU is done with are heard of between frames too.
                self.renderer.when_done(|| {});
                None
            }
            Backend::Tty(ref mut t) => {
                let name = self.heads[head].name.clone();
                match t.draw(&name, &self.renderer, list) {
                    Ok(owner) => shown(owner),
                    Err(e) => {
                        log::error!("frame on {name}: {e}");
                        None
                    }
                }
            }
            Backend::Headless(_) if std::env::var_os("STROMA_HEADLESS_INTO").is_some() => {
                let renderer = &self.renderer;
                let into = &mut self.heads[head].into;
                if into.is_none() {
                    match crate::into::Into::new(renderer, (w, h)) {
                        Ok(i) => *into = Some(i),
                        Err(e) => log::error!("buffers to draw into: {e}"),
                    }
                }
                let into = into.as_mut()?;
                into.draw(renderer, list, tell);
                shown(into.owner)
            }
            Backend::Headless(_) => {
                self.renderer.draw(target, w, h, list, Box::new(move |_| tell()));
                None
            }
        }
    }

    /// A frame drawn: once none has been for `TRIM_AFTER`, the textures the
    /// renderer keeps for the next frames go. A window's opening leaves a
    /// sheet for each size it was drawn at, and with no frame after it to
    /// free them they stayed (260 MB after vkcube, phase 10).
    fn watch_rest(&mut self, now: Instant) {
        self.drawn_at = now;
        if self.trim_watch {
            return;
        }
        self.trim_watch = true;
        let timer = smithay::reexports::calloop::timer::Timer::from_duration(TRIM_AFTER);
        let _ = self.server.events.insert_source(timer, |_, _, app: &mut App| {
            let still = app.drawn_at.elapsed();
            if still < TRIM_AFTER {
                return smithay::reexports::calloop::timer::TimeoutAction::ToDuration(TRIM_AFTER - still);
            }
            app.trim_watch = false;
            app.renderer.trim();
            smithay::reexports::calloop::timer::TimeoutAction::Drop
        });
    }

    /// A head holds its frame for the rest of what its shell draws
    /// (`GATHER`): the frame asked again then.
    fn wait_for_the_rest(&mut self) {
        if std::mem::replace(&mut self.gathering, true) {
            return;
        }
        let timer = smithay::reexports::calloop::timer::Timer::from_duration(GATHER);
        let set = self.server.events.insert_source(timer, |_, _, app: &mut App| {
            app.gathering = false;
            app.backend.redraw();
            smithay::reexports::calloop::timer::TimeoutAction::Drop
        });
        if let Err(e) = set {
            log::warn!("a frame not held for the shell's other surfaces: {e}");
            self.gathering = false;
            self.backend.redraw();
            for h in &mut self.heads {
                h.gather = None;
            }
        }
    }

    /// A frame, if anything changed: transitions stepped, the one scene
    /// drawn, the clients told they may draw again. Nothing changed is no
    /// frame, and the loop goes back to sleep.
    pub fn frame(&mut self) {
        let now = Instant::now();
        self.give_back_off_screen();
        self.switch_modes();
        self.sweep_closing(now);
        let mut motion = self.scene.advance(now, 1.0);
        // Still now, moving again on its beat: woken then.
        if !motion.moving
            && let Some(after) = motion.wake
            && !self.scene_waking
        {
            self.scene_waking = true;
            let timer = smithay::reexports::calloop::timer::Timer::from_duration(after);
            let _ = self.server.events.insert_source(timer, |_, _, app: &mut App| {
                app.scene_waking = false;
                app.backend.redraw();
                smithay::reexports::calloop::timer::TimeoutAction::Drop
            });
        }
        motion.moving |= self.step_reshapes(now);
        // The overview drawing back or coming in: every head with it.
        let lens_moving = self.step_overview(now);
        motion.moving |= lens_moving;
        motion.moving |= self.step_zoom(now);
        motion.moving |= self.step_found(now);
        motion.moving |= self.step_halo(now);
        motion.moving |= self.zones_settle(now);
        motion.moving |= self.step_soften(now);
        motion.moving |= self.step_switcher(now);
        // Changed for every head: Stroma's own scene, what is
        // not one surface's. Changed for some: the surfaces touched.
        let all = std::mem::take(&mut self.layers_dirty) | lens_moving;
        let scene = self.scene.take_dirty();
        let touched = std::mem::take(&mut self.touched);
        let by_shell = std::mem::take(&mut self.touched_by_shell);
        let grounds: Vec<bool> = self.heads.iter_mut().map(|h| h.ground.take_dirty()).collect();
        // A fullscreen window whose title bar is brought down is drawn
        // with Stroma's scene, as any other (crate::bars).
        let revealed = self.bars.revealed.filter(|id| self.windows.contains_key(id)).map(|id| self.head_of_window(id));
        let fullscreen: Vec<bool> = (0..self.heads.len()).map(|i| self.fullscreen_on(i) && revealed != Some(i)).collect();
        log::trace!("frame: all {all}, scene {scene}, touched {touched:?}, by the shell {by_shell:?}, moving {}", motion.moving);
        // Each head shows what changed on it, when it can take a frame: on a
        // terminal at its own vertical blank, so a 60 Hz monitor does not
        // hold back a 165 Hz one. A surface's change is its head's alone
        // (Bioma's organisms animating on one monitor no longer redraw the
        // other); Stroma's scene of windows and what is no surface's are
        // every head's. A head showing a fullscreen window shows only it and
        // the overlay: drawn when they change, at their pace.
        // Fading in from the greeter (crate::arrival): every frame until
        // it has arrived.
        for (i, h) in self.heads.iter_mut().enumerate() {
            let own = all || motion.moving || grounds[i] || touched.contains(&i) || matches!(h.arrival, crate::arrival::Arrival::Since(_));
            let wanted = if fullscreen[i] { own } else { own || scene };
            if wanted {
                h.gather = None;
            } else if by_shell.contains(&i) && !h.pending && h.rested(now) {
                h.gather = Some(now + GATHER);
            }
            if wanted || by_shell.contains(&i) {
                h.pending = true;
            }
        }
        let mirrors = self.mirrors_due(now);
        if self.heads.iter().all(|h| !h.pending && !h.owed) && !mirrors {
            // A mirror still busy with its last frame is drawn when that
            // is shown, which wakes the loop.
            self.backend.idle();
            self.last_frame = None;
            return;
        }
        let drawn: Vec<usize> = (0..self.heads.len())
            .filter(|&i| (self.heads[i].pending || self.heads[i].owed) && self.heads[i].gather.is_none_or(|g| now >= g) && self.backend.head_free(now, &self.heads[i].name))
            .collect();
        if self.heads.iter().any(|h| h.gather.is_some_and(|g| now < g)) {
            self.wait_for_the_rest();
            if drawn.is_empty() && !mirrors {
                self.backend.idle();
                return;
            }
        }
        if drawn.is_empty() {
            // A mirror behind, or the pointer moved on it alone.
            if mirrors {
                self.lay_out_windows();
                self.scene.begin_parts();
                let names = self.draw_mirrors(now);
                self.scene.end_parts();
                self.backend.presented(now, &names);
                self.lock_drawn(&names);
                self.frames += 1;
                self.watch_rest(now);
                if motion.moving || self.heads.iter().any(|h| h.pending) {
                    self.backend.redraw();
                }
            }
            // Waiting for a head's last frame: its end wakes the loop.
            return;
        }
        self.lay_out_windows();
        // The scene of windows is drawn in parts (each head, the
        // scratchpad apart, the overview's lens): one frame, so what any
        // part shows is seen and its transitions go on.
        self.scene.begin_parts();
        for &head in &drawn {
            self.heads[head].pace.moving = motion.moving;
            self.forget_popup_places_of(head);
            let shown = self.draw_head(head, now);
            let news = self.heads[head].pending;
            self.cast_head(head, shown, news, now);
            self.heads[head].pending = false;
            self.heads[head].owed = false;
            self.heads[head].gather = None;
            self.heads[head].drawn_at = Some(now);
            self.heads[head].frames += 1;
        }
        self.mirrors_follow(&drawn);
        let mirrored = self.draw_mirrors(now);
        self.scene.end_parts();
        self.watch_grounds();
        if self.lifted_shrinking() | self.tissues_dying() {
            self.backend.redraw();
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
        self.watch_rest(now);
        let names: Vec<String> = drawn.iter().map(|&i| self.heads[i].name.clone()).chain(mirrored).collect();
        self.backend.presented(now, &names);
        // Arriving (crate::arrival): the next frame wanted, after the one
        // just presented, which takes the last wish back.
        if self.fading_in() {
            self.backend.redraw();
        }
        self.lock_drawn(&names);
        self.frames += 1;
        for s in self.scene_protocol.shown.values_mut() {
            s.still = s.still.saturating_add(1);
        }
        // The render thread's last frame: one behind, as good for an average.
        let stats = self.renderer.stats();
        let render = self.heads.iter().filter_map(|h| stats.surfaces.get(&h.target)).map(|s| s.render_ms).fold(0.0f32, f32::max);
        self.tally.0 += 1;
        self.tally.1 += f64::from(render);
        let time = self.start.elapsed();
        // Each surface on a head just drawn told it may draw again: a
        // client draws at its own monitor's pace.
        let mut roots: Vec<(WlSurface, smithay::output::Output)> = Vec::new();
        for (id, win) in self.windows.iter().filter(|(_, w)| w.mapped) {
            let head = self.head_of_window(*id);
            if drawn.contains(&head) {
                roots.push((win.toplevel.wl_surface().clone(), self.heads[head].output.clone()));
            }
        }
        for &i in &drawn {
            let h = &self.heads[i];
            // Under a fullscreen window the layers below the overlay are
            // hidden: not told to draw, they rest until it leaves.
            let shown: Vec<WlSurface> = if self.fullscreen_on(i) {
                crate::layers::surfaces_in(&h.output, &[smithay::wayland::shell::wlr_layer::Layer::Overlay])
            } else {
                crate::layers::surfaces(&h.output)
            };
            roots.extend(shown.into_iter().map(|s| (s, h.output.clone())));
            // X11's menus and tooltips draw their next picture when told,
            // as popups do: Xwayland waits for it, and a menu never told
            // stayed at its first, black picture (Steam's, 2026-12-01).
            roots.extend(self.x11_overlays_on(i).into_iter().map(|s| (s, h.output.clone())));
        }
        let outputs: Vec<smithay::output::Output> = self.heads.iter().map(|h| h.output.clone()).collect();
        for (root, output) in &roots {
            // On which screen, at which scale: told before the frame
            // callback, so the next picture is drawn for them.
            if let Some(h) = self.head_of_output(output).map(|i| &self.heads[i]) {
                crate::protocols::tell_screen(root, output, &outputs, h.scale, h.transform);
                for (popup, _) in smithay::desktop::PopupManager::popups_for_surface(root) {
                    crate::protocols::tell_screen(popup.wl_surface(), output, &outputs, h.scale, h.transform);
                }
            }
            send_frames_surface_tree(root, output, time, None, |_, _| Some(output.clone()));
            // Popups draw their next frame when told, as windows do: a
            // menu's opening.
            for (popup, _) in smithay::desktop::PopupManager::popups_for_surface(root) {
                send_frames_surface_tree(popup.wl_surface(), output, time, None, |_, _| Some(output.clone()));
            }
        }
        // The lock screen's whole life, on every head drawn.
        let outputs: Vec<smithay::output::Output> = drawn.iter().map(|&i| self.heads[i].output.clone()).collect();
        let every: Vec<smithay::output::Output> = self.heads.iter().map(|h| h.output.clone()).collect();
        for (output, lock) in self.lock.surfaces().into_iter().filter(|(o, _)| outputs.contains(o)) {
            if let Some(h) = self.head_of_output(&output).map(|i| &self.heads[i]) {
                crate::protocols::tell_screen(&lock, &output, &every, h.scale, h.transform);
            }
            send_frames_surface_tree(&lock, &output, time, None, |_, _| Some(output.clone()));
        }
        // The pointer's own surfaces, at the scale of the head it is on.
        let everywhere: Vec<smithay::output::Output> = self.heads.iter().map(|h| h.output.clone()).collect();
        let under = &self.heads[self.pointer_head()];
        if let Some(s) = self.drag_icon.surface()
            && drawn.contains(&self.pointer_head())
        {
            crate::protocols::tell_screen(s, &under.output, &everywhere, under.scale, under.transform);
            send_frames_surface_tree(s, &under.output, time, None, |_, _| Some(under.output.clone()));
        }
        if let smithay::input::pointer::CursorImageStatus::Surface(s) = &self.cursor.status
            && drawn.contains(&self.pointer_head())
        {
            crate::protocols::tell_screen(s, &under.output, &everywhere, under.scale, under.transform);
            send_frames_surface_tree(s, &under.output, time, None, |_, _| Some(under.output.clone()));
        }
        // What each head drew is told when it is on screen: on a terminal at
        // its flip's vertical blank, else now (crate::presentation).
        let tty = matches!(self.backend, Backend::Tty(_));
        for &i in &drawn {
            let output = self.heads[i].output.clone();
            let mut shown: Vec<WlSurface> = Vec::new();
            for (root, _) in roots.iter().filter(|(_, o)| *o == output) {
                shown.push(root.clone());
                shown.extend(smithay::desktop::PopupManager::popups_for_surface(root).map(|(p, _)| p.wl_surface().clone()));
            }
            shown.extend(self.lock.surfaces().into_iter().filter(|(o, _)| *o == output).map(|(_, s)| s));
            self.take_feedback(i, &shown);
            if !tty {
                let h = &self.heads[i];
                let refresh = std::time::Duration::from_secs_f64(1000.0 / f64::from(h.refresh.max(1)));
                let (name, seq) = (h.name.clone(), h.frames);
                self.head_presented(&name, None, seq, refresh, false, false);
            }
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
    /// The windows going out of focus behind the shell and back
    /// (crate::soften): Bioma's `emerge` spring until told.
    pub soften: Timing,
    /// The entries a shell has told (open, close, move, soften): the
    /// config's `[timing]` no longer sets them.
    told: [bool; 4],
    /// The four as they are when motion is not reduced.
    whole: [Timing; 4],
    /// Nothing moves on its own (`[accessibility] reduced-motion`).
    reduced: bool,
}

impl Default for Motion {
    fn default() -> Motion {
        let t = |ms: f64, [x1, y1, x2, y2]: [f64; 4]| Timing { duration: ms / 1000.0, curve: Curve { x1, y1, x2, y2 }, delay: 0.0, spring: None };
        // Bioma's open_flat (a large form does not overshoot) and close.
        let (flat, close) = ([0.2, 0.9, 0.3, 1.0], [0.5, 0.0, 0.9, 0.5]);
        let spring = Spring { stiffness: 800.0, damping: 2.0 * 800f64.sqrt(), mass: 1.0 };
        let (open, close, moving) = (t(250.0, flat), t(150.0, close), Timing { spring: Some(spring), ..t(0.0, flat) });
        let soften = Timing { spring: Some(Spring { stiffness: 150.0, damping: 24.0, mass: 1.0 }), ..t(0.0, flat) };
        Motion { open, close, moving, soften, told: [false; 4], whole: [open, close, moving, soften], reduced: false }
    }
}

impl Motion {
    /// The config's `[timing]`, for the entries no shell has told: a
    /// session without Bioma sets its motion there. `STROMA_SLOW=N` (a
    /// debugging aid) makes every motion N times slower on top.
    pub fn configured(&mut self, c: &stroma_config::Timing, reduced: bool) {
        let base = Motion::default();
        let speed = c.speed.max(0.0);
        let scaled = |mut t: Timing, ms: Option<u32>| {
            if let Some(ms) = ms {
                t.duration = f64::from(ms) / 1000.0;
            }
            t.duration *= speed;
            t.spring = if speed > 0.0 {
                t.spring.map(|s| Spring { stiffness: s.stiffness / (speed * speed), damping: s.damping / speed, mass: s.mass })
            } else {
                None
            };
            slow(t)
        };
        if !self.told[0] {
            self.whole[0] = scaled(base.open, Some(c.window_open));
        }
        if !self.told[1] {
            self.whole[1] = scaled(base.close, Some(c.window_close));
        }
        if !self.told[2] {
            self.whole[2] = scaled(base.moving, None);
        }
        if !self.told[3] {
            self.whole[3] = scaled(base.soften, None);
        }
        self.reduced = reduced;
        self.settle();
    }

    /// The four as they are to be: none at all when motion is reduced.
    fn settle(&mut self) {
        let still = |t: Timing| if self.reduced { Timing { duration: 0.0, delay: 0.0, spring: None, ..t } } else { t };
        [self.open, self.close, self.moving, self.soften] = self.whole.map(still);
    }

    /// An entry the shell told (`timing` in stroma-scene-v1).
    pub fn told(&mut self, name: &str, ms: u32, [x1, y1, x2, y2]: [f64; 4], [stiffness, damping, mass]: [f64; 3]) {
        let spring = (stiffness > 0.0).then_some(Spring { stiffness, damping, mass: if mass > 0.0 { mass } else { 1.0 } });
        let t = Timing { duration: f64::from(ms) / 1000.0, curve: Curve { x1, y1, x2, y2 }, delay: 0.0, spring };
        match name {
            "window_open" => (self.whole[0], self.told[0]) = (slow(t), true),
            "window_close" => (self.whole[1], self.told[1]) = (slow(t), true),
            "window_move" => (self.whole[2], self.told[2]) = (slow(t), true),
            "soften" => (self.whole[3], self.told[3]) = (slow(t), true),
            _ => return,
        }
        self.settle();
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
    /// A program's shortcut: its session and id.
    Shortcut(String, String),
    /// A key in the overview that no bind took.
    Overview(Keysym),
    /// A key while the switcher is open.
    Switcher(Keysym),
    /// Ctrl+Alt+Fn on a terminal: that virtual terminal.
    Terminal(i32),
    /// Ctrl+Alt+Backspace on a terminal.
    End,
    /// Escape while a window is moved by hand.
    PutBack,
    /// Escape while a drag of data is under way.
    CancelDrag,
    /// Return (true) or Escape on Stroma's own question.
    Question(bool),
}

/// The config's word for a layout, as the space has it.
pub(crate) fn layout_of(l: stroma_config::RoomLayout) -> stroma_space::Layout {
    match l {
        stroma_config::RoomLayout::Scrolling => stroma_space::Layout::Scrolling,
        stroma_config::RoomLayout::Dwindle => stroma_space::Layout::Dwindle,
        stroma_config::RoomLayout::Monocle => stroma_space::Layout::Monocle,
    }
}

/// `systemctl --user start|stop stroma-session.target`: started without
/// waiting (a service that wants the graphical session may wait on Stroma
/// itself); stopped waiting, before the environment is taken back. Its
/// unit missing (scripts/install-session puts it), said once in the log.
fn session_target(verb: &str) {
    let mut c = std::process::Command::new("systemctl");
    c.args(["--user", verb]);
    if verb == "start" {
        c.arg("--no-block");
    }
    match c.arg("stroma-session.target").stderr(std::process::Stdio::piped()).output() {
        Ok(o) if o.status.success() => log::info!("stroma-session.target: {verb}"),
        Ok(o) => log::warn!("stroma-session.target not {verb}ed: {}", String::from_utf8_lossy(&o.stderr).trim()),
        Err(e) => log::warn!("stroma-session.target: {e}"),
    }
}

/// Each shader of `scene` that reads what is under it (the scratchpad's
/// lens) given, under what the scene drew there, what `below` (the frame
/// so far: the ground, the wallpaper, the shell's lower layers) holds in
/// the same area: the scene sees only its own nodes, and a lens over the
/// wallpaper alone bent nothing (Akusen, 2026-12-07). Its group is named
/// anew by what it now holds.
pub(crate) fn lens_reads_the_frame(scene: &mut genoma_render::DrawList, below: &genoma_render::DrawList) {
    use std::hash::{Hash, Hasher};
    for sh in &mut scene.shaders {
        let Some((key, at)) = sh.backdrop else { continue };
        let Some(g) = scene.groups.iter_mut().find(|g| g.key == key && !g.live) else { continue };
        let b = g.bounds;
        let (x0, y0) = (b[0].max(0.0), b[1].max(0.0));
        let (x1, y1) = (b[2].max(x0), b[3].max(y0));
        let mut under = below.within([x0 as u32, y0 as u32, (x1 - x0).ceil() as u32, (y1 - y0).ceil() as u32]);
        under.split();
        under.append(std::mem::take(&mut g.list));
        let mut h = std::collections::hash_map::DefaultHasher::new();
        ("lens under the frame", under.fingerprint(), b.map(f32::to_bits)).hash(&mut h);
        let renamed = h.finish() | (1 << 63);
        g.list = under;
        g.key = renamed;
        sh.backdrop = Some((renamed, at));
    }
}



#[cfg(test)]
mod motion_tests {
    use super::Motion;

    /// The config's timing sets what no shell told, scaled by its speed;
    /// what the shell told stays; speed 0 is no motion.
    #[test]
    fn the_configs_timing_yields_to_the_shells() {
        let c = |speed: f64| stroma_config::Timing { speed, window_open: 300, window_close: 100 };
        let mut m = Motion::default();
        m.configured(&c(2.0), false);
        assert!((m.open.duration - 0.6).abs() < 1e-9 && (m.close.duration - 0.2).abs() < 1e-9);
        let base = Motion::default().moving.spring.unwrap();
        assert!((m.moving.spring.unwrap().stiffness - base.stiffness / 4.0).abs() < 1e-9, "a spring twice as slow");
        m.told("window_open", 400, [0.2, 0.9, 0.3, 1.0], [0.0; 3]);
        m.configured(&c(1.0), false);
        assert!((m.open.duration - 0.4).abs() < 1e-9, "the shell's stays");
        assert!((m.close.duration - 0.1).abs() < 1e-9);
        m.configured(&c(0.0), false);
        assert_eq!(m.close.duration, 0.0);
        assert!(m.moving.spring.is_none(), "no motion at all");
        // Reduced, what the shell told is no motion either, and is back
        // after.
        m.configured(&c(1.0), true);
        assert_eq!((m.open.duration, m.close.duration), (0.0, 0.0));
        m.told("window_open", 500, [0.2, 0.9, 0.3, 1.0], [0.0; 3]);
        assert_eq!(m.open.duration, 0.0);
        m.configured(&c(1.0), false);
        assert!((m.open.duration - 0.5).abs() < 1e-9 && m.moving.spring.is_some());
    }
}

#[cfg(test)]
mod look_tests {
    use super::*;

    /// Bioma's dark theme and its light one, Paper.
    #[test]
    fn ink_reads_on_the_themes_background() {
        let on = |ring: u32| Look { ring: srgb(ring), ..Look::default() }.ink(0.55);
        assert_eq!(on(0x1216_0fff), [0.92, 0.95, 0.90, 0.55]);
        let paper = on(0xf4f1_eaff);
        assert!(paper[..3].iter().all(|c| *c < 0.2), "{paper:?}");
    }
}
