//! Stroma's configuration.
//!
//! One TOML file, `$XDG_CONFIG_HOME/stroma/config.toml`, which may `include`
//! others (Bioma's Settings write theirs, and [`edit`] includes them). What a
//! file says wins over what it includes, key by key; the lists (`rule`,
//! `room`, `monitor`, `tissue`, `startup`) are joined instead, the includes'
//! first, and a later rule, or a later room, monitor or tissue of one name,
//! wins. A file that cannot be
//! read as a whole changes nothing: the last good configuration stays and
//! the problem is said, so a mistake never costs the session.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
pub use stroma_ipc::Action;
use toml::{Table, Value};

pub mod edit;
mod presets;

pub use presets::{Preset, Split, ZoneDecl, ZoneSize, is_name as is_preset_name, save as save_preset};

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Config {
    pub layout: Layout,
    pub window: Window,
    pub scratchpad: Scratchpad,
    pub switcher: Switcher,
    pub input: Input,
    pub hot_corners: HotCorners,
    pub gestures: Gestures,
    pub permissions: Permissions,
    pub session: Session,
    pub background: Background,
    pub timing: Timing,
    pub accessibility: Accessibility,
    pub streaming: Streaming,
    /// Rooms divided into zones, by name, Stroma's own among them.
    pub presets: BTreeMap<String, Preset>,
    #[serde(rename = "monitor")]
    pub monitors: Vec<MonitorConfig>,
    /// Command lines run once, when Stroma starts.
    pub startup: Vec<String>,
    #[serde(deserialize_with = "binds", skip_serializing)]
    pub keybinds: Vec<Bind>,
    /// Named sets of keys, entered by `enter-mode <name>`; Escape leaves.
    #[serde(deserialize_with = "modes", skip_serializing)]
    pub modes: BTreeMap<String, Vec<Bind>>,
    /// Rooms declared by name: at the head of their monitor's line, kept
    /// when empty.
    #[serde(rename = "room")]
    pub rooms: Vec<RoomDecl>,
    /// What a new window is given by its program or title, the last rule
    /// that says a thing winning for that thing (a file's own rules come
    /// after those it includes).
    #[serde(rename = "rule")]
    pub rules: Vec<Rule>,
    /// Programs whose windows bind into a tissue by themselves.
    #[serde(rename = "tissue")]
    pub tissues: Vec<TissueDecl>,
    /// Keys for a program's shortcuts (the GlobalShortcuts portal), over
    /// the ones it would like.
    #[serde(rename = "shortcut")]
    pub shortcuts: Vec<ShortcutDecl>,
}

/// `[[shortcut]] app-id = "com.obsproject.Studio", id = "record", keys = "Super+F9"`:
/// without `app-id`, any program's shortcut of that id.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct ShortcutDecl {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_id: Option<String>,
    pub id: String,
    pub keys: String,
}

/// `[[tissue]] name = "Code", apps = ["^dev\\.zed\\.Zed$", "^floema$"]`: the
/// windows of these programs, two of them or more open in one room, bound
/// into a tissue, side by side in this order.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct TissueDecl {
    pub name: String,
    /// Regular expressions on the app-id, as a rule's.
    pub apps: Vec<String>,
}

impl TissueDecl {
    /// Where in the list a program stands, if it is there.
    pub fn place_of(&self, app_id: &str) -> Option<usize> {
        self.apps.iter().position(|re| regex::Regex::new(re).is_ok_and(|re| re.is_match(app_id)))
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct RoomDecl {
    pub name: String,
    /// Its monitor by name; the first one without.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub monitor: Option<String>,
    /// How it lays out its windows, over its monitor's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layout: Option<RoomLayout>,
    /// The preset that divides it into zones, or "none".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
}

/// How a room lays out its windows: columns in a strip that scrolls (as
/// niri), each new window halving the space left (dwindle), or one window
/// at a time (monocle).
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum RoomLayout {
    #[default]
    Scrolling,
    Dwindle,
    Monocle,
}

/// A window rule. `app-id` and `title` are regular expressions, matched
/// anywhere in the text unless anchored; a rule with neither matches every
/// window.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Rule {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Only a dialog (a window with a parent), or only a window without.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<WindowKind>,
    /// Floating, or tiled. Matched again on a title the window is given in
    /// its first seconds, while another window of its program is open: a
    /// browser names a window a page opened (a sign-in) only once it shows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub floating: Option<bool>,
    /// Pinned: small in the corner, over every window and in every room of
    /// its monitor. Matched again on a late title, as `floating`. A
    /// browser's picture-in-picture is pinned unless a rule says no.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pinned: Option<bool>,
    /// True for a terminal: a tiled window that a program started from it
    /// opens takes its place, and the terminal is back there when that
    /// closes. False for a program that is to open beside it all the same.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub swallow: Option<bool>,
    /// Fullscreen on a monitor with `tearing`: torn though it does not ask,
    /// or never though it does.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tearing: Option<bool>,
    /// A declared room's name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub room: Option<String>,
    /// Width and height, logical units (floating windows).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<[f64; 2]>,
    /// Its opacity while it has the focus, 0 to 1, over `[window]`'s
    /// (niri's and Umbriel's way: a program's rule leaves the unfocused
    /// opacity to every window's).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f64>,
    /// The monitor it opens on, by name (its shown room), where no `room`
    /// says otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub monitor: Option<String>,
    /// A tiled window's column width, as a share of the screen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    /// A dialog (a window with a parent: a plugin's, a palette's) tiled in
    /// a rack beside its program's windows instead of floating.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rack: Option<bool>,
    /// A new window of the program goes into the group of tabs of one of
    /// its windows already open in the room, as a tab.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<bool>,
    /// Opened fullscreen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fullscreen: Option<bool>,
    /// A finger held still on it is a right click (`[gestures]
    /// long-press` unless said): no, for a program that answers a long
    /// press of its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub long_press: Option<bool>,
}

/// Whether a window is a browser's video put aside, by the title they all
/// give it (Firefox's and Chrome's, English in most of their languages):
/// pinned without a rule.
pub fn is_picture_in_picture(title: &str) -> bool {
    title.trim().to_lowercase().replace('-', " ") == "picture in picture"
}

/// What a rule's `kind` matches.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum WindowKind {
    Dialog,
    Window,
}

impl Rule {
    /// Whether a window of this program and title is this rule's, a dialog
    /// or not.
    pub fn matches(&self, app_id: &str, title: &str, dialog: bool) -> bool {
        let hit = |re: &Option<String>, text: &str| re.as_ref().is_none_or(|r| regex::Regex::new(r).is_ok_and(|re| re.is_match(text)));
        let kind = self.kind.is_none_or(|k| (k == WindowKind::Dialog) == dialog);
        hit(&self.app_id, app_id) && hit(&self.title, title) && kind
    }
}

/// How every window is drawn.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Window {
    /// Its opacity, 0 to 1, with the focus and without. A fullscreen
    /// window is whole.
    pub opacity_focused: f64,
    pub opacity_unfocused: f64,
    /// A title bar on each window that draws none of its own: its
    /// program's icon and title, and buttons to send it to the scratchpad,
    /// make it fullscreen and close it. Off: for those who reach for the
    /// mouse first.
    pub title_bars: bool,
}

impl Default for Window {
    fn default() -> Window {
        Window { opacity_focused: 0.95, opacity_unfocused: 0.75, title_bars: false }
    }
}

/// The windows in the order they were last used (`switch-window`, Alt+Tab),
/// as niri's `recent-windows`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Switcher {
    /// None: `switch-window` does nothing.
    pub off: bool,
    /// How long a window keeps the focus before it counts as used, so one
    /// passed through on the way to another is not; a key typed into it
    /// counts it at once. Milliseconds.
    pub debounce_ms: u64,
    /// How long the keys are held before the windows are shown: a quick
    /// Alt+Tab goes back to the last window with nothing drawn.
    /// Milliseconds.
    pub open_delay_ms: u64,
    /// The tallest a window is drawn among the others, logical units…
    pub max_height: f64,
    /// …and the most of its size.
    pub max_scale: f64,
    /// While it is shown, the windows behind it out of focus, as behind a
    /// shell's open cell (`[accessibility]`'s reduced motion aside, on the
    /// same spring), logical units; 0: left sharp. A shell that has told
    /// how far it softens them behind its cells sets it instead.
    pub soften: f64,
}

impl Default for Switcher {
    fn default() -> Switcher {
        Switcher { off: false, debounce_ms: 750, open_delay_ms: 150, max_height: 480.0, max_scale: 0.5, soften: 3.0 }
    }
}

/// The scratchpad's look.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Scratchpad {
    pub glass: PadGlass,
}

/// What the scratchpad's plate is made of: Genoma's lens, what is under it
/// bent at its rim and its colours parting there (the default: Akusen,
/// 2026-12-07, so the scratchpad stands apart from the shell's surfaces);
/// or frosted glass, as the shell's.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum PadGlass {
    Frost,
    #[default]
    Lens,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Layout {
    pub gap: f64,
    /// A new column's width, as a share of the screen.
    pub column: f64,
    pub room_gap: f64,
    /// A room with a single column shows it in the middle of the screen
    /// (niri's `always-center-single-column`); false keeps it at the start.
    pub center_single_column: bool,
    /// How a room lays out its windows, where its monitor or its own
    /// declaration says nothing else.
    pub mode: RoomLayout,
    /// A monitor's rooms' layout, by the monitor's name, over `mode`: a
    /// table of its own, so a file that sets it (Bioma's Settings) leaves
    /// the person's `[[monitor]]` alone.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub monitors: BTreeMap<String, RoomLayout>,
}

impl Default for Layout {
    fn default() -> Layout {
        Layout { gap: 12.0, column: 0.5, room_gap: 64.0, center_single_column: true, mode: RoomLayout::Scrolling, monitors: BTreeMap::new() }
    }
}

/// The corners of a screen that open the overview when the pointer is
/// pushed into them: `corners` on every monitor, a monitor's own by its
/// name in `monitors` (`[]`, none). A table of its own, as
/// `[layout.monitors]`, so Bioma's Settings leave the person's
/// `[[monitor]]` alone. A corner another screen touches is still one: a
/// monitor below another may want its top corners off, since the pointer
/// crosses them on its way up.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct HotCorners {
    pub corners: Vec<Corner>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub monitors: BTreeMap<String, Vec<Corner>>,
}

impl Default for HotCorners {
    fn default() -> HotCorners {
        HotCorners { corners: vec![Corner::TopLeft], monitors: BTreeMap::new() }
    }
}

impl HotCorners {
    /// The corners hot on the monitor of this name.
    pub fn on(&self, monitor: &str) -> &[Corner] {
        self.monitors.get(monitor).unwrap_or(&self.corners)
    }
}

/// What the fingers do beyond the gestures that are always there (three
/// moved along the columns or the rooms, four up for the overview, three
/// pinched for the zoom): taps, a finger held still, and a swipe in from
/// an edge of a touch screen. An action as a bind's, or "none".
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Gestures {
    /// A tap of three fingers, on a touchpad or a touch screen.
    pub three_finger_tap: Does,
    /// Of four, on a touch screen (libinput tells no taps of four on a
    /// touchpad).
    pub four_finger_tap: Does,
    /// A finger held still on a window of a touch screen: a right click.
    pub long_press: bool,
    /// A swipe in from an edge of a touch screen, by the edge's name
    /// (`left`, `right`, `top`, `bottom`). Not said, the edge the
    /// scratchpad comes from brings it, and the others do nothing.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub edges: BTreeMap<Edge, Does>,
}

impl Default for Gestures {
    fn default() -> Gestures {
        Gestures { three_finger_tap: Does(Some(Action::ToggleScratchpad)), four_finger_tap: Does(None), long_press: true, edges: BTreeMap::new() }
    }
}

/// An edge of a screen.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "kebab-case")]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

/// An action written as a bind's is, or "none".
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(try_from = "String", into = "String")]
pub struct Does(pub Option<Action>);

impl TryFrom<String> for Does {
    type Error = String;

    fn try_from(s: String) -> Result<Does, String> {
        match s.trim() {
            "" | "none" => Ok(Does(None)),
            a => a.parse().map(|a| Does(Some(a))),
        }
    }
}

impl From<Does> for String {
    fn from(d: Does) -> String {
        d.0.map_or_else(|| "none".to_owned(), |a| a.to_string())
    }
}

/// `[permissions]`: what a program asks before it copies the screen
/// (`capture`: wlr-screencopy, as grim does) or types and moves the pointer
/// as a device would (`input`: virtual keyboards and pointers, as wtype,
/// wayvnc and lan-mouse do). Asked by a dialog the shell draws (Bioma), or
/// Stroma's own; the shell and what it starts never ask. `programs` says it
/// for one program, by its path (`/usr/bin/wayvnc`) or its name (`wayvnc`).
/// `shell` names the shell's programs, by name or path: they and what they
/// start never ask, and only they answer the questions and show them in
/// Stroma's place (the event stream's `permissions` and `picking`). Bioma
/// (`bioma` on Genoma) is one without being named; any other shell is
/// named here, and without one Stroma asks with its own dialog.
///
/// ```toml
/// [permissions]
/// capture = "ask"
/// shell = ["quickshell"]
/// programs = { wayvnc = { capture = "allow", input = "allow" } }
/// ```
///
/// A guard against a program doing it unnoticed, not a sandbox: a program
/// of the same user can still change this file.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Permissions {
    pub capture: Policy,
    pub input: Policy,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub shell: Vec<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub programs: BTreeMap<String, ProgramPolicy>,
}

impl Default for Permissions {
    fn default() -> Permissions {
        Permissions { capture: Policy::Ask, input: Policy::Ask, shell: Vec::new(), programs: BTreeMap::new() }
    }
}

impl Permissions {
    /// What a program at `path` is answered for `power` before anyone is
    /// asked: its own line by path, then by name, then the default.
    pub fn policy(&self, path: &str, power: Power) -> Policy {
        let name = path.rsplit('/').next().unwrap_or(path);
        let own = self.programs.get(path).or_else(|| self.programs.get(name));
        let said = own.and_then(|p| match power {
            Power::Capture => p.capture,
            Power::Input => p.input,
        });
        said.unwrap_or(match power {
            Power::Capture => self.capture,
            Power::Input => self.input,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Policy {
    #[default]
    Ask,
    Allow,
    Deny,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct ProgramPolicy {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capture: Option<Policy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<Policy>,
}

pub use stroma_ipc::Power;

/// `[session]`: `restore = true` starts again, at the next session, the
/// programs whose windows were open, each window back in its room (or on
/// its monitor), floating at its size, its column as wide, fullscreen. The
/// windows are written down in `$XDG_STATE_HOME/stroma/session.toml` a few
/// seconds after they last changed.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Session {
    pub restore: bool,
}

/// Stroma's own motion, for a session without a shell that tells its
/// timing: a shell that does (Bioma, its timing set) is the one source for
/// both while it runs, and wins entry by entry.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Timing {
    /// Every duration multiplied by it, as Bioma's `timing.speed`: 2 is
    /// twice as slow, 0 no motion at all.
    pub speed: f64,
    /// A window growing from the pointer, milliseconds.
    pub window_open: u32,
    /// A window leaving toward it, milliseconds.
    pub window_close: u32,
}

impl Default for Timing {
    fn default() -> Timing {
        // Bioma's open and close.
        Timing { speed: 1.0, window_open: 250, window_close: 150 }
    }
}

/// Helps for eyes and hands (docs/accessibility.md), none of them on at
/// first but the pointer found by shaking it.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Accessibility {
    /// Nothing moves on its own: what follows a hand does still. Over
    /// `[timing]` and a shell's.
    pub reduced_motion: bool,
    /// Every colour on the screens changed (not in casts or screenshots).
    pub colour_filter: ColourFilter,
    /// The pointer grown while it is shaken.
    pub find_pointer: bool,
    /// A modifier tapped stays held for the next key, tapped twice until
    /// it is tapped again.
    pub sticky_keys: bool,
    /// How long a key is held before it counts, milliseconds; 0, at once.
    pub slow_keys: u32,
    /// How soon after it is let go a key pressed again is left out,
    /// milliseconds; 0, never.
    pub bounce_keys: u32,
}

impl Default for Accessibility {
    fn default() -> Accessibility {
        Accessibility { reduced_motion: false, colour_filter: ColourFilter::None, find_pointer: true, sticky_keys: false, slow_keys: 0, bounce_keys: 0 }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ColourFilter {
    #[default]
    None,
    /// Colours confused by who sees no red, no green or no blue told apart.
    Protanopia,
    Deuteranopia,
    Tritanopia,
    #[serde(alias = "gray")]
    Grey,
    Inverted,
}

/// While Steam streams a monitor to another device (Steam Link, a Steam
/// Deck): the picture at the device's size, for windows, games and what is
/// sent, whole in the middle of the panel. The monitor keeps its mode.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Streaming {
    pub match_client: bool,
    /// `[1280, 800]`: this size, whatever the device says of itself; for
    /// one that says something else than it shows. Without it, one that says
    /// nothing is taken as 16:9.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<[u32; 2]>,
}

impl Default for Streaming {
    fn default() -> Streaming {
        Streaming { match_client: true, size: None }
    }
}

/// What a screen shows under everything, where no shell draws a wallpaper
/// (Stroma works without Bioma): a colour, and a picture over it. Bioma's
/// wallpaper covers it.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Background {
    /// `#rrggbb`: one colour; none, Stroma's own dark blue, lighter at
    /// the top.
    #[serde(deserialize_with = "colour", serialize_with = "colour_out", skip_serializing_if = "Option::is_none")]
    pub colour: Option<[f32; 4]>,
    /// A picture's file (PNG, JPEG, WebP, SVG); `~` is the home folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    pub fit: Fit,
}

/// How the background picture fills a screen.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Fit {
    /// The whole screen, the picture cropped about its centre.
    #[default]
    Cover,
    /// The whole picture, inside the screen, on the colour.
    Contain,
    /// Stretched to the screen.
    Fill,
}

impl Fit {
    pub fn name(self) -> &'static str {
        match self {
            Fit::Cover => "cover",
            Fit::Contain => "contain",
            Fit::Fill => "fill",
        }
    }
}

impl Background {
    /// The picture's path, `~` and `$HOME` read as the home folder.
    pub fn image_path(&self) -> Option<PathBuf> {
        at_home(self.image.as_deref()?)
    }
}

/// A file as the config names it, `~` and `$HOME` read as the home folder;
/// None for an empty name.
fn at_home(text: &str) -> Option<PathBuf> {
    let i = text.trim();
    if i.is_empty() {
        return None;
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    Some(if let Some(rest) = i.strip_prefix("~/").or_else(|| i.strip_prefix("$HOME/")) { home.join(rest) } else { PathBuf::from(i) })
}

/// `#rrggbb` (or `#rrggbbaa`) as four values from 0 to 1, sRGB as written.
pub fn parse_colour(text: &str) -> Option<[f32; 4]> {
    let h = text.trim().strip_prefix('#')?;
    if !(h.len() == 6 || h.len() == 8) || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let at = |k: usize| u8::from_str_radix(&h[k..k + 2], 16).map(|v| f32::from(v) / 255.0).ok();
    Some([at(0)?, at(2)?, at(4)?, if h.len() == 8 { at(6)? } else { 1.0 }])
}

fn colour_out<S: serde::Serializer>(c: &Option<[f32; 4]>, s: S) -> Result<S::Ok, S::Error> {
    let [r, g, b, a] = c.unwrap_or([0.0, 0.0, 0.0, 1.0]).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    s.serialize_str(&if a == 255 { format!("#{r:02x}{g:02x}{b:02x}") } else { format!("#{r:02x}{g:02x}{b:02x}{a:02x}") })
}

fn colour<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<[f32; 4]>, D::Error> {
    let text = String::deserialize(d)?;
    parse_colour(&text).map(Some).ok_or_else(|| serde::de::Error::custom(format!("`{text}` is not a colour: write #rrggbb")))
}

/// The windows of the last session (`session.toml`), Stroma's to write.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, rename_all = "kebab-case")]
pub struct Saved {
    #[serde(rename = "window")]
    pub windows: Vec<SavedWindow>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, rename_all = "kebab-case")]
pub struct SavedWindow {
    pub app_id: String,
    pub title: String,
    /// How its program was started, when no desktop entry starts it: its
    /// command line, word by word.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub command: Vec<String>,
    pub monitor: String,
    /// Its room's place in its monitor's line, from 0, and its name if it
    /// was declared.
    pub room: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub room_name: Option<String>,
    pub floating: bool,
    /// Pinned over its monitor, in every room.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    /// Logical units.
    pub size: [f64; 2],
    /// A tiled window's column width, as a share of its screen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    /// A tiled window's place in its room: its zone, its column along the
    /// zone and its row in that column, each from 0.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spot: Option<[usize; 3]>,
    /// A tiled window's weight in its column where a hand set the heights
    /// (logical units, beside the others' of that column).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<f64>,
    /// A tiled window's share of what it cuts in dwindle, where a hand
    /// moved the line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub split: Option<f64>,
    /// How its room laid out its windows (`scrolling`, `dwindle`…), chosen
    /// by hand or not: the room comes back so.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layout: Option<String>,
    /// The preset that divided its room into zones.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    pub fullscreen: bool,
}

impl Saved {
    pub fn path() -> Option<PathBuf> {
        Some(Allowed::path()?.with_file_name("session.toml"))
    }

    pub fn load(path: &Path) -> Saved {
        std::fs::read_to_string(path).ok().and_then(|t| toml::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let mut text = String::from("# The windows of the last session, for `[session] restore` (Stroma's to write).\n");
        text.push_str(&toml::to_string(self).map_err(|e| e.to_string())?);
        let tmp = path.with_extension("toml.new");
        std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())
    }
}

/// The programs allowed for good from the dialog (ALWAYS), by path, in
/// `$XDG_STATE_HOME/stroma/allowed.toml`: Stroma's to write, apart from the
/// configuration, which is the user's. A line taken out asks again.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, rename_all = "kebab-case")]
pub struct Allowed {
    pub capture: Vec<String>,
    pub input: Vec<String>,
}

impl Allowed {
    pub fn path() -> Option<PathBuf> {
        let state = std::env::var_os("XDG_STATE_HOME")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").filter(|h| !h.is_empty()).map(|h| PathBuf::from(h).join(".local/state")))?;
        Some(state.join("stroma/allowed.toml"))
    }

    /// What the file says; nothing when it is not there or cannot be read.
    pub fn load(path: &Path) -> Allowed {
        std::fs::read_to_string(path).ok().and_then(|t| toml::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let mut text = String::from("# Programs allowed for good from Stroma's question (ALWAYS), by path.\n# Take a line out to be asked again.\n");
        text.push_str(&toml::to_string(self).map_err(|e| e.to_string())?);
        let tmp = path.with_extension("toml.new");
        std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())
    }

    pub fn has(&self, path: &str, power: Power) -> bool {
        self.list(power).iter().any(|p| p == path)
    }

    pub fn add(&mut self, path: &str, power: Power) {
        if !self.has(path, power) {
            match power {
                Power::Capture => self.capture.push(path.to_owned()),
                Power::Input => self.input.push(path.to_owned()),
            }
        }
    }

    fn list(&self, power: Power) -> &[String] {
        match power {
            Power::Capture => &self.capture,
            Power::Input => &self.input,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Input {
    pub keyboard: Keyboard,
    pub mouse: Mouse,
    pub touchpad: Touchpad,
    pub touch: Touch,
    pub focus_follows_mouse: bool,
    /// The pointer moved onto a window focused from the keyboard.
    pub warp: bool,
    pub cursor: Cursor,
}

impl Default for Input {
    fn default() -> Input {
        Input { keyboard: Keyboard::default(), mouse: Mouse::default(), touchpad: Touchpad::default(), touch: Touch::default(), focus_follows_mouse: true, warp: true, cursor: Cursor::default() }
    }
}

/// A mouse, as libinput drives it. What is not said here is left as
/// libinput has it for the device.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Mouse {
    /// -1 (slowest) to 1 (fastest).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accel_speed: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accel_profile: Option<AccelProfile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub natural_scroll: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left_handed: Option<bool>,
    /// Both buttons pressed at once are the middle one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub middle_emulation: Option<bool>,
    /// How far a notch of the wheel scrolls, against what it sends: 0.5
    /// half as far, 2 twice (0.1 to 10). Binds on the wheel still take a
    /// notch an action.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scroll_factor: Option<f64>,
}

/// A touchpad, as libinput drives it: a tap is a click and the content
/// follows the fingers, unless said otherwise.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Touchpad {
    pub tap: bool,
    pub natural_scroll: bool,
    /// Deaf while typing.
    pub disable_while_typing: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accel_speed: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accel_profile: Option<AccelProfile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub click_method: Option<ClickMethod>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left_handed: Option<bool>,
    /// How far two fingers scroll, against how far they move (0.1 to 10).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scroll_factor: Option<f64>,
}

impl Default for Touchpad {
    fn default() -> Touchpad {
        Touchpad { tap: true, natural_scroll: true, disable_while_typing: true, accel_speed: None, accel_profile: None, click_method: None, left_handed: None, scroll_factor: None }
    }
}

/// How the pointer's speed goes with the hand's.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum AccelProfile {
    /// Faster, the faster the hand.
    Adaptive,
    /// In proportion.
    Flat,
}

/// What a press of the whole touchpad is, by how many fingers are on it
/// or by where it is pressed.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ClickMethod {
    ButtonAreas,
    Clickfinger,
}

/// The pointer's look: an XCursor theme and its size in logical units.
/// Touch screens: the monitor they lie on, by name (niri's and Umbriel's
/// `map-to-output`); without one, the first monitor.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Touch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub map_to_output: Option<String>,
}

/// Empty and 0 take `XCURSOR_THEME` and `XCURSOR_SIZE`, else "default", 24.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Cursor {
    pub theme: String,
    pub size: u32,
}

/// As xkb has it: `layout = "us,it"`, `variant = "intl,"`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Keyboard {
    pub layout: String,
    pub variant: String,
    pub options: String,
    pub model: String,
    pub numlock: bool,
}

impl Default for Keyboard {
    fn default() -> Keyboard {
        Keyboard { layout: "us".into(), variant: String::new(), options: String::new(), model: String::new(), numlock: true }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Axis {
    #[default]
    Horizontal,
    Vertical,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct MonitorConfig {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale: Option<f64>,
    /// Whether the screen stands upright: independent of `axis`.
    #[serde(default)]
    pub vertical: bool,
    /// How the panel stands, as niri and wl_output name it: `"normal"`,
    /// `"90"`, `"180"`, `"270"` (the picture turned counter-clockwise that
    /// much on the panel), or `"flipped"`, `"flipped-90"` … (left for right
    /// first). A panel turned clockwise to stand upright takes `"90"`.
    #[serde(default, skip_serializing_if = "Transform::is_normal")]
    pub transform: Transform,
    /// The axis its rooms scroll along.
    #[serde(default)]
    pub axis: Axis,
    /// Variable refresh (FreeSync, G-Sync compatible), where the monitor
    /// can: off, always on, or only while a window is fullscreen on it.
    #[serde(default)]
    pub vrr: Vrr,
    /// A fullscreen window's buffer shown straight, not drawn again by
    /// Stroma (direct scanout), where nothing else shows over it and its
    /// colour needs no converting: true unless set false, as Umbriel's
    /// `direct_scanout`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direct_scanout: Option<bool>,
    /// A fullscreen window that asks for it (a game with its vertical sync
    /// off) shown the moment each frame is ready, over the one the monitor
    /// is still drawing: a frame sooner, and a line where the two meet.
    /// Only while its buffer is shown straight. Off unless set.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tearing: bool,
    /// How its rooms lay out their windows, over `[layout] mode`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<RoomLayout>,
    /// Its top-left corner in the layout the pointer crosses, `[x, y]`
    /// (Bioma's MONITORS page writes it). Without one, right of the others.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<[i32; 2]>,
    /// The mode it runs at, `"WIDTHxHEIGHT"` or `"WIDTHxHEIGHT@HZ"`
    /// (`"2560x1440@143.912"`; Bioma's MONITORS page writes it): of the
    /// monitor's own modes of that size, the one nearest that refresh, or
    /// the fastest. Without one, or with a size it does not have, its
    /// preferred mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// The monitor whose picture it shows, by name, instead of having one
    /// of its own (a projector, a television): whole, black where the
    /// proportions differ. While that one is not there, or off, or itself
    /// a mirror, it is a monitor as any other.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mirror: Option<String>,
    /// High dynamic range, where the monitor can (PQ over BT.2020, 10
    /// bits), as Umbriel's `hdr`: `"off"`, `"on"`, `"auto"` (on while a
    /// fullscreen window shows HDR content; the screen is told to programs
    /// as HDR all along, so a game finds it before it goes fullscreen) or
    /// `"fullscreen"` (on while any window is fullscreen on it).
    #[serde(default, skip_serializing_if = "Hdr::is_off")]
    pub hdr: Hdr,
    /// In HDR, how bright SDR white is shown, in cd/m² (nits): the desktop,
    /// every SDR window, and the reference white HDR programs are told.
    /// 203 (ITU-R BT.2408) when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sdr_white: Option<f64>,
    /// In HDR, or through an ICC profile, the curve SDR content is decoded with: `"gamma22"` (its
    /// look on an SDR monitor; the default) or `"srgb"` (the piecewise
    /// curve, lighter shadows), as Umbriel's `sdr_transfer`.
    #[serde(default, skip_serializing_if = "SdrTransfer::is_gamma22")]
    pub sdr_transfer: SdrTransfer,
    /// Its ICC profile (`.icc`, `.icm`), as made with a probe or given by
    /// its maker: in SDR everything is shown in the monitor's own colours
    /// through it, with the calibration it carries. `~` is the home folder.
    /// Content is decoded as `sdr_transfer` says. While the monitor is in
    /// HDR it is not applied; with one, no window is shown straight.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icc: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Hdr {
    #[default]
    Off,
    On,
    Auto,
    Fullscreen,
}

impl Hdr {
    fn is_off(&self) -> bool {
        *self == Hdr::Off
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum SdrTransfer {
    #[default]
    Gamma22,
    Srgb,
}

impl SdrTransfer {
    fn is_gamma22(&self) -> bool {
        *self == SdrTransfer::Gamma22
    }
}

/// A monitor asked to run in HDR: SDR white in cd/m², and whether SDR is
/// decoded with the piecewise sRGB curve.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HdrAsked {
    pub sdr_white: f32,
    pub srgb: bool,
}

/// SDR white in HDR when the config names none (ITU-R BT.2408).
pub const SDR_WHITE: f64 = 203.0;

/// A monitor's mode as its config asks it: a size, and a refresh in mHz.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModeAsked {
    pub size: (u32, u32),
    pub refresh: Option<i32>,
}

impl ModeAsked {
    /// `"2560x1440"` or `"2560x1440@143.912"`.
    pub fn parse(text: &str) -> Option<ModeAsked> {
        let (size, hz) = match text.trim().split_once('@') {
            Some((s, r)) => (s, Some(r)),
            None => (text.trim(), None),
        };
        let (w, h) = size.split_once('x')?;
        let size = (w.trim().parse::<u32>().ok()?, h.trim().parse::<u32>().ok()?);
        if size.0 == 0 || size.1 == 0 {
            return None;
        }
        let refresh = match hz {
            Some(r) => {
                let hz = r.trim().parse::<f64>().ok()?;
                if !(hz > 0.0 && hz < 1000.0) {
                    return None;
                }
                Some((hz * 1000.0).round() as i32)
            }
            None => None,
        };
        Some(ModeAsked { size, refresh })
    }
}

impl MonitorConfig {
    /// The mode asked, where one is (and is well written: `load` refuses
    /// one that is not).
    pub fn mode_asked(&self) -> Option<ModeAsked> {
        self.mode.as_deref().and_then(ModeAsked::parse)
    }

    /// Its ICC profile's file.
    pub fn icc_path(&self) -> Option<PathBuf> {
        at_home(self.icc.as_deref()?)
    }

    /// HDR as its config asks it from the start: None for SDR, and for
    /// `auto` and `fullscreen`, which start in SDR and follow what is
    /// shown (`hdr_params`).
    pub fn hdr_asked(&self) -> Option<HdrAsked> {
        (self.hdr == Hdr::On).then(|| self.hdr_params()).flatten()
    }

    /// How HDR is driven when it is on: None where it never is. SDR white
    /// is kept between 80 and 1000 cd/m².
    pub fn hdr_params(&self) -> Option<HdrAsked> {
        (self.hdr != Hdr::Off).then(|| HdrAsked {
            sdr_white: self.sdr_white.unwrap_or(SDR_WHITE).clamp(80.0, 1000.0) as f32,
            srgb: self.sdr_transfer == SdrTransfer::Srgb,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub enum Transform {
    #[default]
    #[serde(rename = "normal")]
    Normal,
    #[serde(rename = "90")]
    _90,
    #[serde(rename = "180")]
    _180,
    #[serde(rename = "270")]
    _270,
    #[serde(rename = "flipped")]
    Flipped,
    #[serde(rename = "flipped-90")]
    Flipped90,
    #[serde(rename = "flipped-180")]
    Flipped180,
    #[serde(rename = "flipped-270")]
    Flipped270,
}

impl Transform {
    pub fn is_normal(&self) -> bool {
        *self == Transform::Normal
    }

    /// wl_output's number for it, 0 to 7.
    pub fn number(self) -> u8 {
        self as u8
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Vrr {
    #[default]
    Off,
    On,
    Fullscreen,
}

/// Modifier bits of a chord.
pub mod mods {
    pub const SHIFT: u8 = 1;
    pub const CTRL: u8 = 2;
    pub const ALT: u8 = 4;
    pub const SUPER: u8 = 8;
    /// Super on a session of its own, and nested when the host lets its keys
    /// through (keyboard-shortcuts-inhibit); Alt nested in one that keeps Super.
    pub const MOD: u8 = 16;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chord {
    pub mods: u8,
    /// An xkb keysym name, as written (`Return`, `h`, `XF86AudioMute`).
    pub key: String,
}

impl std::str::FromStr for Chord {
    type Err = String;

    fn from_str(s: &str) -> Result<Chord, String> {
        let parts: Vec<&str> = s.split('+').map(str::trim).collect();
        let (key, held) = parts.split_last().ok_or("an empty key")?;
        if key.is_empty() {
            return Err(format!("`{s}` names no key"));
        }
        let mut m = 0;
        for h in held {
            m |= match h.to_ascii_lowercase().as_str() {
                "mod" => mods::MOD,
                "super" | "logo" | "win" => mods::SUPER,
                "ctrl" | "control" => mods::CTRL,
                "alt" => mods::ALT,
                "shift" => mods::SHIFT,
                _ => return Err(format!("`{h}` in `{s}` is not a modifier (Mod, Super, Ctrl, Alt, Shift)")),
            };
        }
        Ok(Chord { mods: m, key: (*key).to_owned() })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bind {
    pub chord: Chord,
    pub action: Action,
    /// Run while the session is locked too (volume, brightness, media).
    pub when_locked: bool,
}

/// A bind's value as written: `"Mod+T" = "spawn …"`, or a table for its
/// options, `"XF86AudioMute" = { action = "spawn …", when-locked = true }`.
fn bind_value(v: Value) -> Result<(String, bool), String> {
    match v {
        Value::String(a) => Ok((a, false)),
        Value::Table(mut t) => {
            let action = match t.remove("action") {
                Some(Value::String(a)) => a,
                _ => return Err("a table needs `action`, a string".into()),
            };
            let when_locked = match t.remove("when-locked") {
                None => false,
                Some(Value::Boolean(b)) => b,
                Some(_) => return Err("`when-locked` is true or false".into()),
            };
            match t.keys().next() {
                Some(k) => Err(format!("`{k}` is not a bind's option (action, when-locked)")),
                None => Ok((action, when_locked)),
            }
        }
        _ => Err("an action, or a table with `action`".into()),
    }
}

fn parse_binds(table: BTreeMap<String, Value>) -> Result<Vec<Bind>, String> {
    let mut out = Vec::new();
    let mut wrong = Vec::new();
    for (chord, value) in table {
        let (action, when_locked) = match bind_value(value) {
            Ok(v) => v,
            Err(e) => {
                wrong.push(format!("\"{chord}\": {e}"));
                continue;
            }
        };
        match (chord.parse::<Chord>(), action.parse::<Action>()) {
            (Ok(chord), Ok(action)) => out.push(Bind { chord, action, when_locked }),
            (Err(e), _) | (_, Err(e)) => wrong.push(format!("\"{chord}\": {e}")),
        }
    }
    if wrong.is_empty() { Ok(out) } else { Err(wrong.join("; ")) }
}

fn binds<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Bind>, D::Error> {
    parse_binds(BTreeMap::deserialize(d)?).map_err(serde::de::Error::custom)
}

fn modes<'de, D: serde::Deserializer<'de>>(d: D) -> Result<BTreeMap<String, Vec<Bind>>, D::Error> {
    BTreeMap::<String, BTreeMap<String, Value>>::deserialize(d)?
        .into_iter()
        .map(|(name, t)| Ok((name.clone(), parse_binds(t).map_err(|e| serde::de::Error::custom(format!("mode {name}: {e}")))?)))
        .collect()
}

/// `theirs` (the files' binds) over Stroma's own: a key a file binds is the
/// file's, whatever it does, and `"none"` takes it away. Stroma's keys new
/// in a later version reach a configuration that binds its own (Akusen
/// 2026-12-14: a copy of them written into his file kept every new one
/// out).
fn with_own_keys(theirs: Table) -> Table {
    let own: Table = DEFAULT_KEYBINDS.parse().expect("the default keybinds are TOML");
    let mut out: Table = own.into_iter().filter(|(c, _)| !theirs.keys().any(|t| same_chord(c, t))).collect();
    out.extend(theirs.into_iter().filter(|(_, v)| v.as_str() != Some(UNBOUND)));
    out
}

/// A bind's action that takes the key away, a key of Stroma's own included.
pub const UNBOUND: &str = "none";

/// Two chords one key: Mod is Super in a session of Stroma's own, so
/// Bioma's Super+T and Stroma's Mod+T are one key there.
pub fn same_chord(a: &str, b: &str) -> bool {
    let held = |m: u8| if m & mods::MOD != 0 { (m & !mods::MOD) | mods::SUPER } else { m };
    match (a.parse::<Chord>(), b.parse::<Chord>()) {
        (Ok(a), Ok(b)) => held(a.mods) == held(b.mods) && a.key.eq_ignore_ascii_case(&b.key),
        _ => a == b,
    }
}

/// Stroma's own keys: Akusen's list (his vault, "Stroma compositor",
/// 2026-12-02), laid under what the files bind (`with_own_keys`). Mod and
/// a letter are left to programs, but for a window's basics (Q, F, R, C)
/// and the terminal; Stroma's own doings take Shift, one key both ways
/// (Akusen 2026-12-14).
pub const DEFAULT_KEYBINDS: &str = r#"
"Mod+T" = "spawn xdg-terminal-exec"
"Mod+Q" = "close-window"
"Mod+Shift+E" = "quit"
"Mod+Shift+C" = "reload-config"
"Mod+Shift+P" = "power-monitors off"
# Every monitor shows the one in use, and back: for a projector.
"Mod+Shift+M" = "mirror-monitors toggle"
"XF86Display" = "mirror-monitors toggle"
"Mod+Escape" = "release-pointer"

"Mod+Left" = "focus-column -1"
"Mod+Right" = "focus-column 1"
# Between columns by the mouse: the wheel with Mod+Alt, a horizontal
# scroll (a touchpad, a tilting wheel) with Mod.
"Mod+Alt+WheelScrollUp" = "focus-column -1"
"Mod+Alt+WheelScrollDown" = "focus-column 1"
"Mod+WheelScrollLeft" = "focus-column -1"
"Mod+WheelScrollRight" = "focus-column 1"
"Mod+Up" = "focus-row -1"
"Mod+Down" = "focus-row 1"
"Mod+Ctrl+Left" = "move-column -1"
"Mod+Ctrl+Right" = "move-column 1"
"Mod+Shift+Up" = "move-row -1"
"Mod+Shift+Down" = "move-row 1"
"Mod+BracketLeft" = "join-column -1"
"Mod+BracketRight" = "leave-column 1"
"Mod+Shift+G" = "toggle-group"
"Mod+Shift+B" = "toggle-tissue"
"Mod+Comma" = "tab -1"
"Mod+Period" = "tab 1"
"Mod+C" = "center-column"

"Mod+F" = "toggle-maximized"
"Mod+Shift+F" = "toggle-fullscreen"
"Mod+Shift+V" = "toggle-floating"
"Mod+Shift+O" = "toggle-pinned"
"Mod+R" = "cycle-width"
"Mod+Minus" = "resize-column -10"
"Mod+Equal" = "resize-column 10"
"Mod+Shift+WheelScrollDown" = "resize-column -10"
"Mod+Shift+WheelScrollUp" = "resize-column 10"

"Mod+Page_Up" = "switch-room -1"
"Mod+Page_Down" = "switch-room 1"
"Mod+WheelScrollUp" = "switch-room -1"
"Mod+WheelScrollDown" = "switch-room 1"
"Mod+Ctrl+Page_Up" = "send-to-room -1"
"Mod+Ctrl+Page_Down" = "send-to-room 1"
"Mod+Ctrl+WheelScrollUp" = "send-to-room -1"
"Mod+Ctrl+WheelScrollDown" = "send-to-room 1"
"Mod+1" = "go-to-room 1"
"Mod+2" = "go-to-room 2"
"Mod+3" = "go-to-room 3"
"Mod+4" = "go-to-room 4"
"Mod+5" = "go-to-room 5"
"Mod+6" = "go-to-room 6"
"Mod+7" = "go-to-room 7"
"Mod+8" = "go-to-room 8"
"Mod+9" = "go-to-room 9"
"Mod+Ctrl+1" = "take-to-room 1"
"Mod+Ctrl+2" = "take-to-room 2"
"Mod+Ctrl+3" = "take-to-room 3"
"Mod+Ctrl+4" = "take-to-room 4"
"Mod+Ctrl+5" = "take-to-room 5"
"Mod+Ctrl+6" = "take-to-room 6"
"Mod+Ctrl+7" = "take-to-room 7"
"Mod+Ctrl+8" = "take-to-room 8"
"Mod+Ctrl+9" = "take-to-room 9"

"Mod+Ctrl+Alt+Left" = "focus-monitor -1"
"Mod+Ctrl+Alt+Right" = "focus-monitor 1"
"Mod+Ctrl+Shift+Left" = "send-to-monitor -1"
"Mod+Ctrl+Shift+Right" = "send-to-monitor 1"

"Mod+Shift+Z" = "undo"
"Mod+Ctrl+Shift+Z" = "redo"
"Mod+Shift+S" = "toggle-selected"

"Mod+Tab" = "toggle-overview"
# The windows in the order they were last used, as niri's; Grave, one
# program's windows.
"Alt+Tab" = "switch-window 1"
"Alt+Shift+Tab" = "switch-window -1"
"Alt+Grave" = "switch-window 1 app"
"Alt+Shift+Grave" = "switch-window -1 app"
"Mod+Ctrl+Space" = "room-layout next"
"Mod+Ctrl+Shift+Space" = "room-preset next"
"Mod+MouseMiddle" = "toggle-scratchpad"
"Mod+Ctrl+MouseMiddle" = "send-to-scratchpad"
"Mod+Grave" = "toggle-scratchpad"
"Mod+Ctrl+Grave" = "send-to-scratchpad"
"Mod+Shift+Grave" = "cycle-scratchpad-size"

"Mod+Ctrl+Shift+WheelScrollUp" = "zoom 1"
"Mod+Ctrl+Shift+WheelScrollDown" = "zoom -1"
"Mod+Ctrl+Shift+MouseMiddle" = "toggle-zoom"
"#;

/// The configuration a first start writes where there is none (as niri
/// and Hyprland do): a few settings shown, and the rules every Stroma
/// starts with, a browser's sign-in windows floating.
pub const DEFAULT_CONFIG: &str = include_str!("default-config.toml");

/// `DEFAULT_CONFIG` written at `path` if nothing is there: whether it was.
pub fn write_default(path: &Path) -> Result<bool, String> {
    if std::fs::symlink_metadata(path).is_ok() {
        return Ok(false);
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(path, DEFAULT_CONFIG).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(true)
}

/// The file Stroma reads, unless told another.
pub fn default_path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config"));
    base.join("stroma/config.toml")
}

/// A configuration and the files it was read from (to be watched).
#[derive(Clone, Debug)]
pub struct Loaded {
    pub config: Config,
    pub files: Vec<PathBuf>,
    /// Stroma's own keys under the files' binds: false when a file says
    /// `own-keys = false`.
    pub own_keys: bool,
}

/// How a file's text is had: from the disk, or (to check a change before it
/// is written) from what it would become.
pub type Reader<'a> = &'a dyn Fn(&Path) -> std::io::Result<String>;

fn from_disk(path: &Path) -> std::io::Result<String> {
    std::fs::read_to_string(path)
}

/// `path` and what it includes, read as one. No file is no problem: the
/// defaults are a configuration.
pub fn load(path: &Path) -> Result<Loaded, String> {
    load_with(path, &from_disk)
}

/// [`load`], each file's text had from `reader`.
pub fn load_with(path: &Path, reader: Reader) -> Result<Loaded, String> {
    let mut files = Vec::new();
    let mut table = read(path, 0, &mut files, reader)?;
    same_monitors_joined(&mut table);
    // `own-keys = false`: the files' binds alone, none of Stroma's own. A
    // login screen's compositor, where no key may start a program or
    // leave, says it (Bioma's greeter).
    let own_keys = match table.remove("own-keys") {
        None => true,
        Some(Value::Boolean(b)) => b,
        Some(_) => return Err("`own-keys` is true or false".into()),
    };
    let keys = |theirs: Table| if own_keys { with_own_keys(theirs) } else { theirs.into_iter().filter(|(_, v)| v.as_str() != Some(UNBOUND)).collect() };
    // Stroma's own keys under what the files bind (one that is not a
    // table is left for the reading to refuse).
    match table.remove("keybinds") {
        Some(Value::Table(theirs)) => {
            table.insert("keybinds".into(), Value::Table(keys(theirs)));
        }
        Some(v) => {
            table.insert("keybinds".into(), v);
        }
        None => {
            table.insert("keybinds".into(), Value::Table(keys(Table::new())));
        }
    }
    let mut config = Config::deserialize(table).map_err(|e| e.to_string().trim().to_owned())?;
    // One name, one room and one monitor: the later says how it is, where
    // the first stood.
    config.rooms = last_by_name(std::mem::take(&mut config.rooms), |r| r.name.clone());
    config.monitors = last_by_name(std::mem::take(&mut config.monitors), |m| m.name.clone());
    config.tissues = last_by_name(std::mem::take(&mut config.tissues), |t| t.name.clone());
    for m in &config.monitors {
        if let Some(mode) = &m.mode
            && ModeAsked::parse(mode).is_none()
        {
            return Err(format!("monitor {}: mode `{mode}`: expected \"WIDTHxHEIGHT\" or \"WIDTHxHEIGHT@HZ\"", m.name));
        }
    }
    for (name, p) in &config.presets {
        if let Some(e) = presets::wrong(p) {
            return Err(format!("preset {name}: {e}"));
        }
    }
    for (name, p) in presets::built_in() {
        config.presets.entry(name).or_insert(p);
    }
    for r in &config.rooms {
        if let Some(p) = r.preset.as_ref().filter(|p| *p != "none" && !config.presets.contains_key(*p)) {
            return Err(format!("room {}: no preset `{p}`", r.name));
        }
    }
    // A rule that cannot match is a mistake to say now, not a rule
    // silently never taken.
    for (n, r) in config.rules.iter().enumerate() {
        for (what, re) in [("app-id", &r.app_id), ("title", &r.title)] {
            if let Some(re) = re
                && let Err(e) = regex::Regex::new(re)
            {
                return Err(format!("rule {}: {what} `{re}`: {e}", n + 1));
            }
        }
        if r.room.as_ref().is_some_and(|room| !config.rooms.iter().any(|d| &d.name == room)) {
            return Err(format!("rule {}: no room `{}` is declared", n + 1, r.room.as_deref().unwrap_or_default()));
        }
    }
    for t in &config.tissues {
        if t.name.is_empty() {
            return Err("a tissue without a name".into());
        }
        for re in &t.apps {
            if let Err(e) = regex::Regex::new(re) {
                return Err(format!("tissue {}: app `{re}`: {e}", t.name));
            }
        }
    }
    Ok(Loaded { config, files, own_keys })
}

/// The `[[monitor]]` entries of one name made one, key by key, the later
/// winning, where the first stood: Bioma's file places a monitor and the
/// person's own sets its refresh, and neither undoes the other. An entry
/// without a name is left for the configuration to refuse.
fn same_monitors_joined(table: &mut Table) {
    let Some(Value::Array(list)) = table.get_mut("monitor") else { return };
    let mut out: Vec<Value> = Vec::with_capacity(list.len());
    for item in std::mem::take(list) {
        let name = item.get("name").and_then(Value::as_str).map(str::to_owned);
        let first = name.as_ref().and_then(|n| out.iter_mut().find(|o| o.get("name").and_then(Value::as_str) == Some(n.as_str())));
        match (first, item) {
            (Some(Value::Table(base)), Value::Table(over)) => merge(base, over, false),
            (_, item) => out.push(item),
        }
    }
    *list = out;
}

/// Deep enough for Bioma's file and one of the user's own; a loop stops here.
pub(crate) const DEEPEST: usize = 4;

fn last_by_name<T>(list: Vec<T>, name: impl Fn(&T) -> String) -> Vec<T> {
    let mut out: Vec<T> = Vec::with_capacity(list.len());
    for item in list {
        match out.iter().position(|o| name(o) == name(&item)) {
            Some(i) => out[i] = item,
            None => out.push(item),
        }
    }
    out
}

/// The top-level keys whose lists every file adds to.
pub(crate) const LISTS: &[&str] = &["rule", "room", "monitor", "tissue", "startup", "shortcut"];

fn read(path: &Path, depth: usize, files: &mut Vec<PathBuf>, reader: Reader) -> Result<Table, String> {
    if depth > DEEPEST {
        return Err(format!("{}: included too deep (a file including itself?)", path.display()));
    }
    let text = match reader(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            files.push(path.to_owned());
            return Ok(Table::new());
        }
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    files.push(path.to_owned());
    let mut own: Table = text.parse().map_err(|e: toml::de::Error| format!("{}: {}", path.display(), e.to_string().trim()))?;
    let mut merged = Table::new();
    if let Some(include) = own.remove("include") {
        let Value::Array(list) = include else {
            return Err(format!("{}: `include` is a list of files", path.display()));
        };
        let dir = path.parent().unwrap_or(Path::new("."));
        for item in list {
            let Value::String(name) = item else {
                return Err(format!("{}: `include` is a list of files", path.display()));
            };
            merge(&mut merged, read(&dir.join(name), depth + 1, files, reader)?, true);
        }
    }
    merge(&mut merged, own, true);
    Ok(merged)
}

/// `over` laid on `base`: tables key by key, the top level's lists joined,
/// everything else replaced.
fn merge(base: &mut Table, over: Table, top: bool) {
    for (k, v) in over {
        match (base.get_mut(&k), v) {
            (Some(Value::Table(b)), Value::Table(o)) => merge(b, o, false),
            (Some(Value::Array(b)), Value::Array(o)) if top && LISTS.contains(&k.as_str()) => b.extend(o),
            (_, v) => {
                base.insert(k, v);
            }
        }
    }
}

/// The configuration in use, and the file it comes from.
pub struct Keeper {
    path: PathBuf,
    loaded: Loaded,
}

impl Keeper {
    /// The file read, or the defaults with the reason it could not be.
    pub fn open(path: PathBuf) -> (Keeper, Option<String>) {
        match load(&path) {
            Ok(loaded) => (Keeper { path, loaded }, None),
            Err(e) => {
                // No file at all: the defaults alone (a path under a file
                // is "not a directory", not "not found", so a reader says so).
                let none = |_: &Path| Err(std::io::Error::from(std::io::ErrorKind::NotFound));
                let loaded = load_with(Path::new("defaults"), &none).expect("the defaults load");
                (Keeper { path, loaded }, Some(e))
            }
        }
    }

    pub fn config(&self) -> &Config {
        &self.loaded.config
    }

    pub fn files(&self) -> &[PathBuf] {
        &self.loaded.files
    }

    /// The main file, whether or not it exists yet.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Every file worth watching: the main one, even before it exists,
    /// and what it includes.
    pub fn watched(&self) -> Vec<PathBuf> {
        let mut all = vec![self.path.clone()];
        all.extend(self.loaded.files.iter().filter(|f| **f != self.path).cloned());
        all
    }

    /// Read again; on a mistake the last good configuration stays.
    pub fn reload(&mut self) -> Result<(), String> {
        self.loaded = load(&self.path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
