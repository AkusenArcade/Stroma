//! Stroma's socket: a request a line in, an answer a line out, both JSON.
//! The same actions are bound to keys in the config and sent by
//! `stroma msg action …`, so a script, a shell or a key all do one thing
//! one way.

use std::{fmt, path::PathBuf, str::FromStr};

use serde::{Deserialize, Serialize};

/// The socket, from `STROMA_SOCKET`, which Stroma sets for what it starts.
pub const SOCKET_ENV: &str = "STROMA_SOCKET";

/// The configuration's main file, which Stroma sets for what it starts:
/// `stroma config` changes the one in use.
pub const CONFIG_ENV: &str = "STROMA_CONFIG";

/// What a key can be bound to whole, in a picker: every action that needs
/// no word of the person's (a command, an id, a mode's name).
pub const PICKABLE: &[&str] = &[
    "close-window",
    "toggle-floating",
    "toggle-pinned",
    "toggle-swallow",
    "toggle-maximized",
    "toggle-fullscreen",
    "toggle-overview",
    "switch-window 1",
    "switch-window -1",
    "switch-window 1 app",
    "switch-window -1 app",
    "room-layout next",
    "room-preset next",
    "room-preset none",
    "focus-zone -1",
    "focus-zone 1",
    "send-to-zone -1",
    "send-to-zone 1",
    "zoom-overview -1",
    "zoom-overview 1",
    "zoom 1",
    "zoom -1",
    "toggle-zoom",
    "find-pointer",
    "toggle-pointer-halo",
    "toggle-scratchpad",
    "send-to-scratchpad",
    "cycle-scratchpad-size",
    "center-column",
    "cycle-width",
    "resize-column -10",
    "resize-column 10",
    "focus-column -1",
    "focus-column 1",
    "focus-row -1",
    "focus-row 1",
    "move-column -1",
    "move-column 1",
    "move-row -1",
    "move-row 1",
    "join-column -1",
    "join-column 1",
    "leave-column -1",
    "leave-column 1",
    "group-with -1",
    "group-with 1",
    "ungroup",
    "bind",
    "unbind",
    "toggle-group",
    "toggle-tissue",
    "tab -1",
    "tab 1",
    "switch-room -1",
    "switch-room 1",
    "send-to-room -1",
    "send-to-room 1",
    "focus-monitor -1",
    "focus-monitor 1",
    "send-to-monitor -1",
    "send-to-monitor 1",
    "release-pointer",
    "undo",
    "redo",
    "toggle-selected",
    "clear-selection",
    "switch-layout next",
    "power-monitors off",
    "mirror-monitors toggle",
    "reload-config",
    "quit",
];

/// Where a Stroma on `wayland_display` listens.
pub fn socket_path(wayland_display: &str) -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
    dir.join(format!("stroma.{wayland_display}.sock"))
}

/// Something Stroma does. Written in the config and on the command line as
/// words: `spawn ghostty`, `focus-column -1`, `switch-room 1`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "action", content = "with")]
pub enum Action {
    /// A command line, run by `sh -c`.
    Spawn(String),
    Quit,
    /// The targets closed, or the window with this id.
    CloseWindow(Option<u64>),
    /// The window with this id focused, its room shown.
    FocusWindow(u64),
    /// The room with this id shown on its monitor.
    ShowRoom(u64),
    /// The keyboard layout: `next`, `prev`, or its index from 0.
    SwitchLayout(String),
    /// The room the focus is in laid out otherwise: `next`, `prev`, or a
    /// layout's name (`scrolling`, `dwindle`).
    RoomLayout(String),
    /// The room with the focus divided into zones as the preset of this
    /// name says: "none" makes it whole, "next" and "prev" go along them.
    RoomPreset(String),
    /// The room's division, as it is now, saved as a preset of this name.
    SavePreset(String),
    /// The zone so many places along the room's, its window focused.
    FocusZone(i32),
    /// The focused window sent to the zone so many places along.
    SendToZone(i32),
    /// The focused column in the middle of the screen.
    CenterColumn,
    /// The targets out of the tiles to float over them, or back.
    ToggleFloating,
    /// The targets over every window and in every room of their monitor (a
    /// video put aside), or back in the room shown.
    TogglePinned,
    /// The focused window over its whole monitor, or back.
    ToggleFullscreen,
    /// The monitors' power: off blanks them, the session still running.
    PowerMonitors(bool),
    /// Every other monitor shows the one in use, or its own picture again;
    /// None: the other way.
    MirrorMonitors(Option<bool>),
    /// The column so many places away; negative is left (or up).
    FocusColumn(i32),
    MoveColumn(i32),
    /// The camera to the room so many places along the monitor's line.
    SwitchRoom(i32),
    /// The targets (selection, or the focused window) to that room.
    SendToRoom(i32),
    /// The last placement change walked back.
    Undo,
    /// The last change walked back done again.
    Redo,
    /// The focused window in or out of the selection.
    ToggleSelected,
    ClearSelection,
    /// Keys mean what the named mode binds them to, until it is left.
    EnterMode(String),
    LeaveMode,
    ReloadConfig,
    /// The pointer and the keys let go by the window holding them (a
    /// game's locked pointer, its shortcuts inhibited) until it is pressed.
    ReleasePointer,
    /// The window so many rows away in the focused column; negative is up.
    FocusRow(i32),
    /// The focused window moved so many rows inside its column.
    MoveRow(i32),
    /// The focused window into the column beside it: -1 the one before
    /// (left, or above), 1 the one after.
    JoinColumn(i32),
    /// The focused window out of its column, into one of its own beside it.
    LeaveColumn(i32),
    /// The focused window into the group of tabs of the window beside it
    /// (-1 before, 1 after, along the room), made a group if it was none.
    GroupWith(i32),
    /// The focused window out of its group, a window of its own beside it.
    Ungroup,
    /// The terminal whose place the focused window took out beside it, or
    /// the one it was opened from taken in (a rule's `swallow`).
    ToggleSwallow,
    /// The windows selected bound into a tissue, moved, sent and resized
    /// as one.
    Bind,
    /// The focused window's tissue unbound.
    Unbind,
    /// The focused window out of its group, or grouped with the next one.
    ToggleGroup,
    /// The selected windows bound into a tissue, or else the focused
    /// window's tissue unbound.
    ToggleTissue,
    /// The tab so many places along in the focused window's group.
    Tab(i32),
    /// The focused column as wide as the screen, or back to its width.
    ToggleMaximized,
    /// The focused column to the next width: 1/4, 1/3, 1/2, 2/3 of the
    /// screen, then 1/4 again.
    CycleWidth,
    /// The focused column wider by so many percent of the screen (negative
    /// narrower).
    ResizeColumn(i32),
    /// The room with this number on the monitor (1 the first); past the
    /// last, the empty room that ends the line.
    GoToRoom(u32),
    /// The targets taken to the room with this number on their monitor.
    TakeToRoom(u32),
    /// The monitor so many places away (by where it stands), its shown
    /// room's window focused; negative is left.
    FocusMonitor(i32),
    /// The targets sent to the room shown on the monitor so many places
    /// away.
    SendToMonitor(i32),
    /// Every room of every monitor seen at once, or back.
    ToggleOverview,
    /// The windows in the order they were last used, one chosen so many
    /// places on (negative: back), as niri's Alt+Tab: shown while the
    /// bind's modifiers are held, the one chosen focused as they are let
    /// go. `true`: only the windows of the focused one's program.
    SwitchWindow(i32, bool),
    /// The overview drawn further back (1) or nearer (-1), a notch: past
    /// niri's distance until every room fits, opened by the first notch
    /// back and left by a notch nearer than niri's.
    ZoomOverview(i32),
    /// The pointer's monitor zoomed by so many notches, around the pointer;
    /// negative is out.
    Zoom(i32),
    /// A monitor (the pointer's, unless named) shown so many percent of
    /// its size: 100 is out.
    ZoomTo(u32, Option<String>),
    /// The pointer's monitor out when zoomed, else as far in as the last time.
    ToggleZoom,
    /// The pointer grown for a moment, to be seen.
    FindPointer,
    /// The pointer lit by a disc under it, and a wave at each press, for
    /// who watches the screen: shown, or no longer.
    TogglePointerHalo,
    /// The scratchpad shown over the monitor the pointer is on, or hidden.
    ToggleScratchpad,
    /// The targets into the scratchpad, or out of it to the room shown.
    SendToScratchpad,
    /// The scratchpad a third of the screen, half, two thirds, all of it,
    /// and a third again; hidden, it is shown as it is.
    CycleScratchpadSize,
}

impl Action {
    fn name(&self) -> &'static str {
        match self {
            Action::Spawn(_) => "spawn",
            Action::Quit => "quit",
            Action::CloseWindow(_) => "close-window",
            Action::FocusWindow(_) => "focus-window",
            Action::ShowRoom(_) => "show-room",
            Action::SwitchLayout(_) => "switch-layout",
            Action::RoomLayout(_) => "room-layout",
            Action::RoomPreset(_) => "room-preset",
            Action::SavePreset(_) => "save-preset",
            Action::FocusZone(_) => "focus-zone",
            Action::SendToZone(_) => "send-to-zone",
            Action::CenterColumn => "center-column",
            Action::ToggleFloating => "toggle-floating",
            Action::TogglePinned => "toggle-pinned",
            Action::ToggleFullscreen => "toggle-fullscreen",
            Action::PowerMonitors(_) => "power-monitors",
            Action::MirrorMonitors(_) => "mirror-monitors",
            Action::FocusColumn(_) => "focus-column",
            Action::MoveColumn(_) => "move-column",
            Action::SwitchRoom(_) => "switch-room",
            Action::SendToRoom(_) => "send-to-room",
            Action::Undo => "undo",
            Action::Redo => "redo",
            Action::ToggleSelected => "toggle-selected",
            Action::ClearSelection => "clear-selection",
            Action::EnterMode(_) => "enter-mode",
            Action::LeaveMode => "leave-mode",
            Action::ReloadConfig => "reload-config",
            Action::ReleasePointer => "release-pointer",
            Action::FocusRow(_) => "focus-row",
            Action::MoveRow(_) => "move-row",
            Action::JoinColumn(_) => "join-column",
            Action::LeaveColumn(_) => "leave-column",
            Action::GroupWith(_) => "group-with",
            Action::Ungroup => "ungroup",
            Action::ToggleSwallow => "toggle-swallow",
            Action::Bind => "bind",
            Action::Unbind => "unbind",
            Action::ToggleGroup => "toggle-group",
            Action::ToggleTissue => "toggle-tissue",
            Action::Tab(_) => "tab",
            Action::ToggleMaximized => "toggle-maximized",
            Action::ToggleOverview => "toggle-overview",
            Action::SwitchWindow(..) => "switch-window",
            Action::ZoomOverview(_) => "zoom-overview",
            Action::Zoom(_) => "zoom",
            Action::ZoomTo(..) => "zoom-to",
            Action::ToggleZoom => "toggle-zoom",
            Action::FindPointer => "find-pointer",
            Action::TogglePointerHalo => "toggle-pointer-halo",
            Action::ToggleScratchpad => "toggle-scratchpad",
            Action::CycleScratchpadSize => "cycle-scratchpad-size",
            Action::SendToScratchpad => "send-to-scratchpad",
            Action::CycleWidth => "cycle-width",
            Action::ResizeColumn(_) => "resize-column",
            Action::GoToRoom(_) => "go-to-room",
            Action::TakeToRoom(_) => "take-to-room",
            Action::FocusMonitor(_) => "focus-monitor",
            Action::SendToMonitor(_) => "send-to-monitor",
        }
    }
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())?;
        match self {
            Action::Spawn(s) | Action::EnterMode(s) | Action::SwitchLayout(s) | Action::RoomLayout(s) | Action::RoomPreset(s) | Action::SavePreset(s) => write!(f, " {s}"),
            Action::CloseWindow(Some(id)) | Action::FocusWindow(id) | Action::ShowRoom(id) => write!(f, " {id}"),
            Action::PowerMonitors(on) => f.write_str(if *on { " on" } else { " off" }),
            Action::MirrorMonitors(on) => f.write_str(on.map_or(" toggle", |on| if on { " on" } else { " off" })),
            Action::SwitchWindow(n, app) => write!(f, " {n}{}", if *app { " app" } else { "" }),
            Action::FocusColumn(n)
            | Action::MoveColumn(n)
            | Action::SwitchRoom(n)
            | Action::SendToRoom(n)
            | Action::FocusRow(n)
            | Action::MoveRow(n)
            | Action::JoinColumn(n)
            | Action::LeaveColumn(n)
            | Action::GroupWith(n)
            | Action::Tab(n)
            | Action::ResizeColumn(n)
            | Action::FocusMonitor(n)
            | Action::SendToMonitor(n)
            | Action::FocusZone(n)
            | Action::SendToZone(n)
            | Action::Zoom(n)
            | Action::ZoomOverview(n) => write!(f, " {n}"),
            Action::GoToRoom(n) | Action::TakeToRoom(n) => write!(f, " {n}"),
            Action::ZoomTo(n, None) => write!(f, " {n}"),
            Action::ZoomTo(n, Some(m)) => write!(f, " {n} {m}"),
            _ => Ok(()),
        }
    }
}

impl FromStr for Action {
    type Err = String;

    fn from_str(s: &str) -> Result<Action, String> {
        let s = s.trim();
        let (word, rest) = s.split_once(char::is_whitespace).map_or((s, ""), |(w, r)| (w, r.trim()));
        let text = |what: &str| if rest.is_empty() { Err(format!("`{word}` needs {what}")) } else { Ok(rest.to_owned()) };
        let by = || rest.parse::<i32>().map_err(|_| format!("`{word}` needs a number of places, as `{word} -1`"));
        let id = || rest.parse::<u64>().map_err(|_| format!("`{word}` needs an id, as `{word} 3`"));
        let number = || match rest.parse::<u32>() {
            Ok(n) if n > 0 => Ok(n),
            _ => Err(format!("`{word}` needs a room's number from 1, as `{word} 3`")),
        };
        let side = || match by()? {
            n @ (-1 | 1) => Ok(n),
            _ => Err(format!("`{word}` needs -1 (before) or 1 (after)")),
        };
        let none = |a: Action| if rest.is_empty() { Ok(a) } else { Err(format!("`{word}` takes nothing after it")) };
        match word {
            "spawn" => Ok(Action::Spawn(text("a command")?)),
            "quit" => none(Action::Quit),
            "close-window" if rest.is_empty() => Ok(Action::CloseWindow(None)),
            "close-window" => Ok(Action::CloseWindow(Some(id()?))),
            "focus-window" => Ok(Action::FocusWindow(id()?)),
            "show-room" => Ok(Action::ShowRoom(id()?)),
            "center-column" => none(Action::CenterColumn),
            "toggle-floating" => none(Action::ToggleFloating),
            "toggle-pinned" => none(Action::TogglePinned),
            "toggle-fullscreen" => none(Action::ToggleFullscreen),
            "power-monitors" => match rest {
                "on" => Ok(Action::PowerMonitors(true)),
                "off" => Ok(Action::PowerMonitors(false)),
                _ => Err("`power-monitors` needs on or off".into()),
            },
            "mirror-monitors" => match rest {
                "on" => Ok(Action::MirrorMonitors(Some(true))),
                "off" => Ok(Action::MirrorMonitors(Some(false))),
                "toggle" => Ok(Action::MirrorMonitors(None)),
                _ => Err("`mirror-monitors` needs on, off or toggle".into()),
            },
            "switch-layout" => {
                let t = text("next, prev or a layout's index")?;
                if t == "next" || t == "prev" || t.parse::<usize>().is_ok() { Ok(Action::SwitchLayout(t)) } else { Err(format!("`switch-layout {t}`: next, prev or an index")) }
            }
            "room-layout" => {
                let t = text("next, prev, scrolling, dwindle or monocle")?;
                if ["next", "prev", "scrolling", "dwindle", "monocle"].contains(&t.as_str()) { Ok(Action::RoomLayout(t)) } else { Err(format!("`room-layout {t}`: next, prev, scrolling, dwindle or monocle")) }
            }
            "room-preset" => Ok(Action::RoomPreset(text("a preset's name, none, next or prev")?)),
            "save-preset" => Ok(Action::SavePreset(text("a name")?)),
            "focus-zone" => Ok(Action::FocusZone(by()?)),
            "send-to-zone" => Ok(Action::SendToZone(by()?)),
            "focus-column" => Ok(Action::FocusColumn(by()?)),
            "move-column" => Ok(Action::MoveColumn(by()?)),
            "switch-room" => Ok(Action::SwitchRoom(by()?)),
            "send-to-room" => Ok(Action::SendToRoom(by()?)),
            "undo" => none(Action::Undo),
            "redo" => none(Action::Redo),
            "toggle-selected" => none(Action::ToggleSelected),
            "clear-selection" => none(Action::ClearSelection),
            "enter-mode" => Ok(Action::EnterMode(text("a mode's name")?)),
            "leave-mode" => none(Action::LeaveMode),
            "reload-config" => none(Action::ReloadConfig),
            "release-pointer" => none(Action::ReleasePointer),
            "focus-row" => Ok(Action::FocusRow(by()?)),
            "move-row" => Ok(Action::MoveRow(by()?)),
            "join-column" => Ok(Action::JoinColumn(side()?)),
            "leave-column" => Ok(Action::LeaveColumn(side()?)),
            "group-with" => Ok(Action::GroupWith(side()?)),
            "ungroup" => none(Action::Ungroup),
            "toggle-swallow" => none(Action::ToggleSwallow),
            "bind" => none(Action::Bind),
            "unbind" => none(Action::Unbind),
            "toggle-group" => none(Action::ToggleGroup),
            "toggle-tissue" => none(Action::ToggleTissue),
            "tab" => Ok(Action::Tab(by()?)),
            "toggle-maximized" => none(Action::ToggleMaximized),
            "toggle-overview" => none(Action::ToggleOverview),
            "switch-window" => {
                let (n, app) = rest.split_once(char::is_whitespace).map_or((rest, ""), |(n, a)| (n, a.trim()));
                match (n.parse::<i32>(), app) {
                    (Ok(n), "") if n != 0 => Ok(Action::SwitchWindow(n, false)),
                    (Ok(n), "app") if n != 0 => Ok(Action::SwitchWindow(n, true)),
                    _ => Err("`switch-window` needs a number of places, and `app` for one program's windows: `switch-window 1`, `switch-window -1 app`".into()),
                }
            }
            "zoom-overview" => Ok(Action::ZoomOverview(by()?)),
            "zoom" => match by()? {
                0 => Err("`zoom` needs a number of notches, as `zoom 1`".into()),
                n => Ok(Action::Zoom(n)),
            },
            "zoom-to" => {
                let (percent, monitor) = rest.split_once(char::is_whitespace).map_or((rest, None), |(p, m)| (p, Some(m.trim().to_owned())));
                match percent.parse::<u32>() {
                    Ok(n) if n >= 100 => Ok(Action::ZoomTo(n, monitor)),
                    _ => Err("`zoom-to` needs a percent from 100, as `zoom-to 250` or `zoom-to 250 DP-1`".into()),
                }
            }
            "toggle-zoom" => none(Action::ToggleZoom),
            "find-pointer" => none(Action::FindPointer),
            "toggle-pointer-halo" => none(Action::TogglePointerHalo),
            "toggle-scratchpad" => none(Action::ToggleScratchpad),
            "cycle-scratchpad-size" => none(Action::CycleScratchpadSize),
            "send-to-scratchpad" => none(Action::SendToScratchpad),
            "cycle-width" => none(Action::CycleWidth),
            "resize-column" => match by()? {
                n @ -100..=100 if n != 0 => Ok(Action::ResizeColumn(n)),
                _ => Err("`resize-column` needs a percent of the screen, as `resize-column -10`".into()),
            },
            "go-to-room" => Ok(Action::GoToRoom(number()?)),
            "take-to-room" => Ok(Action::TakeToRoom(number()?)),
            "focus-monitor" => Ok(Action::FocusMonitor(by()?)),
            "send-to-monitor" => Ok(Action::SendToMonitor(by()?)),
            _ => Err(format!("no action `{word}`")),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Request {
    Version,
    Windows,
    Monitors,
    /// Frames drawn since the start: at rest the count stands still.
    Frames,
    /// What drawing has cost since the last time this was asked.
    Stats,
    /// What Stroma takes to be at a point of the layout (the pointer's,
    /// by default) and why: lines of text, for finding where a press went.
    Under(Option<[f64; 2]>),
    /// What the screen shows, drawn again and written as a PNG at this path.
    Screenshot(String),
    /// The same of one monitor, by its name.
    ScreenshotOf { path: String, monitor: String },
    Action(Action),
    /// The connection stays open and Stroma writes on it, a JSON line each,
    /// the rooms, the windows and the keyboard whenever one changes, all of
    /// them at once first: an [`Event`] a line.
    EventStream,
    /// Input as a device would give it: for tests, and replaying a
    /// recording (`STROMA_RECORD`).
    Input(Input),
    /// The answer to a program's question ([`Event::Permissions`]). Taken
    /// only from the shell (Bioma, or what `[permissions] shell` names) or Stroma's own dialog:
    /// a program cannot answer for itself.
    AnswerPermission { id: u64, answer: PermissionAnswer },
    /// The shell has shown this question: Stroma does not draw its own.
    ShowingPermission(u64),
    /// The shell shows what is being chosen to share ([`Event::Picking`]):
    /// the overview's own field goes.
    ShowingPick,
    /// Nothing is shared: the choice cancelled, the overview left.
    CancelPick,
    /// The shell shows the combinations pressed (a presenter's keys, for
    /// a video): [`Event::Combo`] told to it while on. Taken from the
    /// shell only.
    ShowKeys(bool),
    /// The shell follows a window's pictures (a game's): while it does,
    /// [`Event::WindowFrames`] is told to it once a second. None stops it;
    /// asking for another window follows that one instead. Taken from the
    /// shell only: what is told follows its input.
    WatchFrames(Option<u64>),
}

/// A program waiting for a source to share, chosen in the overview.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PickAsk {
    /// Its app id, as the portal gives it ("" when it has none).
    pub app_id: String,
    /// What it takes: whole monitors (and rooms), windows.
    pub monitors: bool,
    pub windows: bool,
}

/// What a program may do only once allowed (`[permissions]`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Power {
    /// Copy the screen (wlr-screencopy).
    Capture,
    /// Type and move the pointer as a device would (virtual keyboards and
    /// pointers).
    Input,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PermissionAnswer {
    /// Until the program ends.
    Once,
    /// For good, by its path (`allowed.toml`).
    Always,
    /// Not this time: until the program ends, it is not asked again.
    Deny,
}

/// A program's question, open until it is answered or the program ends.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PermissionAsk {
    pub id: u64,
    pub power: Power,
    /// Its name, the file name of what it runs (`grim`).
    pub program: String,
    /// What it runs (`/usr/bin/grim`).
    pub path: String,
    pub pid: i32,
}

/// One input event, as the seat takes it. Codes are evdev's: keys as
/// `KEY_*` (Super 125, Left 105), buttons as `BTN_*` (left 272).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "kind")]
pub enum Input {
    /// The pointer to this point of the screen, logical units.
    Motion { x: f64, y: f64 },
    /// The mouse moved by this much, accelerated and as the device gave it
    /// (`ux`, `uy`): told as it is to the surface under the pointer (a
    /// game's camera), then the pointer moved unless a constraint holds it.
    Relative { dx: f64, dy: f64, ux: f64, uy: f64 },
    Button { button: u32, pressed: bool },
    Key { code: u32, pressed: bool },
    /// A vertical scroll: its distance, and wheel steps in 120ths.
    Axis { dy: f64, steps: i32 },
    /// A horizontal one (a touchpad's, a tilting wheel's), as the vertical:
    /// right positive.
    HAxis { dx: f64, steps: i32 },
    /// A finger on a touch screen at this point of the screens (logical
    /// units), moved, lifted; a frame ends what came together, a cancel
    /// takes every finger away from the clients.
    TouchDown { slot: u32, x: f64, y: f64 },
    TouchMotion { slot: u32, x: f64, y: f64 },
    TouchUp { slot: u32 },
    TouchFrame,
    TouchCancel,
    /// Two fingers scrolling on a touchpad, each way the distance (none:
    /// not that way; 0: the fingers lifted, that way's scroll is over).
    Scroll { dx: Option<f64>, dy: Option<f64> },
    /// Fingers moving together over a touchpad (three or more): how far,
    /// accelerated and as the device gave it (`ux`, `uy`).
    SwipeBegin { fingers: u32 },
    SwipeUpdate { dx: f64, dy: f64, ux: f64, uy: f64 },
    SwipeEnd { cancelled: bool },
    /// Fingers spread or brought together on a touchpad: `scale` from the
    /// start, `rotation` degrees since the last.
    PinchBegin { fingers: u32 },
    PinchUpdate { dx: f64, dy: f64, scale: f64, rotation: f64 },
    PinchEnd { cancelled: bool },
    /// Fingers resting on a touchpad.
    HoldBegin { fingers: u32 },
    HoldEnd { cancelled: bool },
    /// A touchpad tapped with so many fingers.
    Tap { fingers: u32 },
}

impl fmt::Display for Input {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = |p: bool| if p { "press" } else { "release" };
        match self {
            Input::Motion { x, y } => write!(f, "motion {x} {y}"),
            Input::Relative { dx, dy, ux, uy } => write!(f, "relative {dx} {dy} {ux} {uy}"),
            Input::Button { button, pressed } => write!(f, "button {button} {}", state(*pressed)),
            Input::Key { code, pressed } => write!(f, "key {code} {}", state(*pressed)),
            Input::Axis { dy, steps } => write!(f, "axis {dy} {steps}"),
            Input::HAxis { dx, steps } => write!(f, "haxis {dx} {steps}"),
            Input::TouchDown { slot, x, y } => write!(f, "touch-down {slot} {x} {y}"),
            Input::TouchMotion { slot, x, y } => write!(f, "touch-motion {slot} {x} {y}"),
            Input::TouchUp { slot } => write!(f, "touch-up {slot}"),
            Input::TouchFrame => f.write_str("touch-frame"),
            Input::TouchCancel => f.write_str("touch-cancel"),
            Input::Scroll { dx, dy } => {
                let n = |v: &Option<f64>| v.map_or_else(|| "-".to_owned(), |v| v.to_string());
                write!(f, "scroll {} {}", n(dx), n(dy))
            }
            Input::SwipeBegin { fingers } => write!(f, "swipe-begin {fingers}"),
            Input::SwipeUpdate { dx, dy, ux, uy } => write!(f, "swipe-update {dx} {dy} {ux} {uy}"),
            Input::SwipeEnd { cancelled } => f.write_str(if *cancelled { "swipe-end cancelled" } else { "swipe-end" }),
            Input::PinchBegin { fingers } => write!(f, "pinch-begin {fingers}"),
            Input::PinchUpdate { dx, dy, scale, rotation } => write!(f, "pinch-update {dx} {dy} {scale} {rotation}"),
            Input::PinchEnd { cancelled } => f.write_str(if *cancelled { "pinch-end cancelled" } else { "pinch-end" }),
            Input::HoldBegin { fingers } => write!(f, "hold-begin {fingers}"),
            Input::HoldEnd { cancelled } => f.write_str(if *cancelled { "hold-end cancelled" } else { "hold-end" }),
            Input::Tap { fingers } => write!(f, "tap {fingers}"),
        }
    }
}

impl FromStr for Input {
    type Err = String;

    /// `motion 100 200`, `relative 5 -3` (or `relative 5 -3 4 -2`, unaccelerated last), `button 272 press`, `key 125 release`, `axis 15 120`,
    /// `touch-down 0 100 200`, `touch-motion 0 110 200`, `touch-up 0`, `touch-frame`, `touch-cancel`,
    /// a touchpad's `scroll - 12` (`-`: not that way), `swipe-begin 3`, `swipe-update -20 0`, `swipe-end`
    /// (or `swipe-end cancelled`), `pinch-begin 2`, `pinch-update 0 0 1.5 0`, `pinch-end`, `hold-begin 3`,
    /// `hold-end`, `tap 3`.
    fn from_str(s: &str) -> Result<Input, String> {
        let words: Vec<&str> = s.split_whitespace().collect();
        let n = |i: usize| words.get(i).and_then(|w| w.parse::<f64>().ok()).ok_or_else(|| format!("`{s}`: a number at {}", i + 1));
        let code = |i: usize| words.get(i).and_then(|w| w.parse::<u32>().ok()).ok_or_else(|| format!("`{s}`: a code at {}", i + 1));
        let pressed = |i: usize| match words.get(i) {
            Some(&"press") => Ok(true),
            Some(&"release") => Ok(false),
            _ => Err(format!("`{s}`: press or release")),
        };
        match (words.first().copied(), words.len()) {
            (Some("touch-down"), 4) => return Ok(Input::TouchDown { slot: code(1)?, x: n(2)?, y: n(3)? }),
            (Some("touch-motion"), 4) => return Ok(Input::TouchMotion { slot: code(1)?, x: n(2)?, y: n(3)? }),
            (Some("touch-up"), 2) => return Ok(Input::TouchUp { slot: code(1)? }),
            (Some("touch-frame"), 1) => return Ok(Input::TouchFrame),
            (Some("touch-cancel"), 1) => return Ok(Input::TouchCancel),
            (Some("scroll"), 3) => {
                let way = |i: usize| if words[i] == "-" { Ok(None) } else { n(i).map(Some) };
                return Ok(Input::Scroll { dx: way(1)?, dy: way(2)? });
            }
            (Some("swipe-begin"), 2) => return Ok(Input::SwipeBegin { fingers: code(1)? }),
            (Some("swipe-update"), 3) => return Ok(Input::SwipeUpdate { dx: n(1)?, dy: n(2)?, ux: n(1)?, uy: n(2)? }),
            (Some("swipe-update"), 5) => return Ok(Input::SwipeUpdate { dx: n(1)?, dy: n(2)?, ux: n(3)?, uy: n(4)? }),
            (Some("pinch-begin"), 2) => return Ok(Input::PinchBegin { fingers: code(1)? }),
            (Some("pinch-update"), 5) => return Ok(Input::PinchUpdate { dx: n(1)?, dy: n(2)?, scale: n(3)?, rotation: n(4)? }),
            (Some("hold-begin"), 2) => return Ok(Input::HoldBegin { fingers: code(1)? }),
            (Some("tap"), 2) => return Ok(Input::Tap { fingers: code(1)? }),
            (Some(end @ ("swipe-end" | "pinch-end" | "hold-end")), 1 | 2) => {
                let cancelled = match words.get(1) {
                    None => false,
                    Some(&"cancelled") => true,
                    Some(w) => return Err(format!("`{end} {w}`: cancelled, or nothing")),
                };
                return Ok(match end {
                    "swipe-end" => Input::SwipeEnd { cancelled },
                    "pinch-end" => Input::PinchEnd { cancelled },
                    _ => Input::HoldEnd { cancelled },
                });
            }
            _ => {}
        }
        if words.first() == Some(&"relative") && words.len() == 5 {
            return Ok(Input::Relative { dx: n(1)?, dy: n(2)?, ux: n(3)?, uy: n(4)? });
        }
        if words.len() != 3 {
            return Err(format!("`{s}`: motion x y | relative dx dy | button code press|release | key code press|release | axis dy steps | haxis dx steps"));
        }
        match words[0] {
            "motion" => Ok(Input::Motion { x: n(1)?, y: n(2)? }),
            "relative" => Ok(Input::Relative { dx: n(1)?, dy: n(2)?, ux: n(1)?, uy: n(2)? }),
            "button" => Ok(Input::Button { button: code(1)?, pressed: pressed(2)? }),
            "key" => Ok(Input::Key { code: code(1)?, pressed: pressed(2)? }),
            "axis" => Ok(Input::Axis { dy: n(1)?, steps: n(2)? as i32 }),
            "haxis" => Ok(Input::HAxis { dx: n(1)?, steps: n(2)? as i32 }),
            w => Err(format!("no input `{w}`")),
        }
    }
}

/// A recording's line: an input and when it came, milliseconds from the
/// recording's start.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Recorded {
    pub at_ms: u64,
    pub input: Input,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Window {
    pub id: u64,
    pub app_id: Option<String>,
    pub title: Option<String>,
    pub room: u64,
    pub focused: bool,
    pub selected: bool,
    /// On the plane, in logical units: x, y, width, height.
    pub rect: [f64; 4],
    /// In its room, logical units: where its monitor shows it when the
    /// room is shown.
    pub place: [f64; 4],
    /// Its column and row in its zone, from 1.
    pub column: usize,
    pub row: usize,
    /// The program's process.
    pub pid: Option<i32>,
    pub floating: bool,
    pub urgent: bool,
    /// Over its whole monitor.
    #[serde(default)]
    pub fullscreen: bool,
    /// Over every window, in every room of its monitor: `room` is none of
    /// the rooms listed.
    #[serde(default)]
    pub pinned: bool,
}

/// A room as the event stream and `rooms` tell it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Room {
    pub id: u64,
    /// Its place in its monitor's line, from 1.
    pub index: usize,
    /// Declared rooms have one.
    pub name: Option<String>,
    pub monitor: String,
    /// Shown on its monitor.
    pub shown: bool,
    /// Shown on the monitor that has the focus.
    pub focused: bool,
    pub vacant: bool,
    pub urgent: bool,
    /// The window that has, or last had, the focus in it.
    pub focused_window: Option<u64>,
    /// How its zone with the focus lays out its windows.
    #[serde(default)]
    pub layout: String,
    /// The preset that divides it into zones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
}

/// The keyboard's layouts, by xkb's descriptions ("English (US)").
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Keyboard {
    pub layouts: Vec<String>,
    pub current: usize,
    /// Sticky keys' modifiers (shift, ctrl, alt, super, altgr, level5),
    /// kept for the next key, and until they are tapped again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub latched: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locked: Vec<String>,
}

/// A line of the event stream: one thing, whole, as it is now.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Event {
    Rooms(Vec<Room>),
    Windows(Vec<Window>),
    /// The window that holds the keyboard; none while a layer surface (a
    /// launcher) or nothing does.
    Focus(Option<u64>),
    Keyboard(Keyboard),
    /// The layout's figures a shell lines its own things up with: the gap
    /// between windows, and between them and the screen's edges (or a
    /// bar's strip), in logical units.
    Layout { gap: f64 },
    /// The programs' questions open now, oldest first: the shell shows
    /// them (and says so, [`Request::ShowingPermission`]) and answers
    /// ([`Request::AnswerPermission`]).
    Permissions(Vec<PermissionAsk>),
    /// A source being chosen to share in the overview, or none.
    Picking(Option<PickAsk>),
    /// The monitors zoomed, and how far: none of them, an empty list.
    Zoom(Vec<Zoomed>),
    /// Whether the pointer is lit ([`Action::TogglePointerHalo`]).
    PointerHalo(bool),
    /// The configuration as last read: at the start, and again each time
    /// its files change. The shell says it (Bioma's OSD); without one that
    /// listens, Stroma's desktop notification does, for a file it could not
    /// read and for the one read again after.
    Config(ConfigRead),
    /// A combination pressed, while the shell asks to show them
    /// ([`Request::ShowKeys`]): told to the shell's streams only, never
    /// while locked, and only with Super, Ctrl or Alt held (never plain
    /// typing, Shift's capitals included).
    Combo(Combo),
    /// What a window followed ([`Request::WatchFrames`]) showed in the
    /// second just gone: told to the shell's streams only.
    WindowFrames(WindowFrames),
}

/// A followed window's second ([`Event::WindowFrames`]).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WindowFrames {
    pub window: u64,
    /// Each of its new pictures that reached the screen, as the time since
    /// the one before, in microseconds: at the vertical blank it was shown
    /// at (wp-presentation's). The first after a second with none is left
    /// out, so a window hidden or resting is no long frame. Empty: none
    /// shown.
    pub frames: Vec<u32>,
    /// From a key, button, scroll or pointer motion given to it (holding
    /// the keyboard) to the first of its new pictures committed after it
    /// reaching the screen, in microseconds, one for each picture that
    /// answered one. A floor: a picture committed after the input may have
    /// been drawn before it, and the device's and the panel's time are not
    /// counted. Controllers are read by programs directly and never seen.
    pub inputs: Vec<u32>,
    /// The refresh interval of the monitor it is on, in microseconds.
    pub refresh: u32,
    /// Each of its new pictures as it came (a commit bringing a new
    /// buffer), shown or not, as the time since the one before, in
    /// microseconds: the rate the program makes them at, as an in-game
    /// counter reads it. A picture replaced by the next before the monitor
    /// showed it is here and not in `frames`. The first after a second
    /// with none is left out.
    #[serde(default)]
    pub made: Vec<u32>,
}

/// A combination pressed ([`Event::Combo`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Combo {
    /// The modifiers held, as `Super`, `Ctrl`, `Alt`, `Shift` in that
    /// order, then the key (its xkb keysym's name, as the layout gives it
    /// unshifted: `t`, `Return`, `Left`), a button (`MouseLeft`,
    /// `MouseRight`, `MouseMiddle`, `MouseBack`, `MouseForward`) or the
    /// wheel (`WheelUp`, `WheelDown`, `WheelLeft`, `WheelRight`).
    pub keys: Vec<String>,
    /// Counted since the start: the same combination twice is told twice.
    pub n: u64,
}

/// The configuration read ([`Event::Config`]).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ConfigRead {
    /// Times read since the start, the start's not counted: each reading
    /// is told, the same outcome again too.
    pub reloads: u64,
    /// Why it could not be read, its first line: the last one read stays.
    /// None: read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The files whose change it was read again for, by name
    /// (`config.toml`, `bioma-binds.toml`): a shell that wrote its own can
    /// leave its own changes unsaid. None: asked (`reload-config`), or
    /// the start.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed: Vec<String>,
}

/// A monitor zoomed ([`Action::Zoom`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Zoomed {
    pub monitor: String,
    /// How large it is shown, 100 its own size; where it is going.
    pub percent: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Monitor {
    pub name: String,
    pub size: [f64; 2],
    /// Its corner in the layout the pointer moves through.
    #[serde(default)]
    pub position: [f64; 2],
    pub rooms: Vec<u64>,
    pub active_room: u64,
    /// Frames drawn on it since Stroma started.
    #[serde(default)]
    pub frames: u64,
    /// Driven in HDR (PQ over BT.2020): its SDR white, cd/m². None: SDR.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hdr: Option<f32>,
    /// The name of the ICC profile its config gives it (not applied while
    /// it is in HDR).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icc: Option<String>,
    /// Why the file its config names is no profile of a monitor's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icc_error: Option<String>,
    /// The monitors that show its picture (`[[monitor]] mirror`,
    /// `mirror-monitors`): they are on no list of their own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mirrored_on: Vec<String>,
    /// The size its picture has, in pixels, while Steam streams it to a
    /// device of that size (`[streaming]`): whole in the middle of its
    /// panel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub streamed: Option<[u32; 2]>,
    /// While a window is fullscreen on it: "direct" when its buffer is
    /// shown straight (direct scanout), else why not, as its last frame
    /// found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scanout: Option<String>,
    /// Its fullscreen window is to tear (`[[monitor]] tearing`, and the
    /// window asks or a rule says so): it does while `scanout` is "direct".
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tearing: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Reply {
    Version(String),
    Windows(Vec<Window>),
    Monitors(Vec<Monitor>),
    Frames(u64),
    Stats(Stats),
    Under(Vec<String>),
    Done,
}

/// Since the last `stats` request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stats {
    pub frames: u64,
    pub seconds: f64,
    /// The render thread's time a frame, on average, milliseconds.
    pub render_ms: f64,
    /// Frames late: Stroma's own motion that missed its refresh, or a frame
    /// that took longer than one refresh to draw. Counted where the refresh
    /// is Stroma's to keep (headless); elsewhere always 0 for now.
    pub late: u64,
    /// Times the loop woke for something other than a request on this
    /// socket: at rest, none.
    pub wakeups: u64,
    pub textures: usize,
    pub texture_bytes: u64,
    /// Programs whose draw lists Stroma keeps resources for (a shell's
    /// fonts and pictures): gone with the program.
    #[serde(default)]
    pub scene_clients: usize,
    /// Programs' pictures Stroma keeps, and their buffers imported: gone
    /// with the surfaces that showed them.
    #[serde(default)]
    pub pictures: usize,
    #[serde(default)]
    pub buffers: usize,
}

pub type Answer = Result<Reply, String>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_read_as_they_are_written() {
        for a in [
            Action::Spawn("ghostty -e htop".into()),
            Action::FocusColumn(-1),
            Action::Undo,
            Action::Redo,
            Action::EnterMode("resize".into()),
            Action::CloseWindow(None),
            Action::CloseWindow(Some(4)),
            Action::FocusWindow(2),
            Action::SwitchWindow(1, false),
            Action::SwitchWindow(-1, true),
            Action::ShowRoom(7),
            Action::SwitchLayout("next".into()),
            Action::CenterColumn,
            Action::PowerMonitors(false),
            Action::MirrorMonitors(Some(true)),
            Action::MirrorMonitors(None),
            Action::FocusRow(-1),
            Action::MoveRow(1),
            Action::JoinColumn(-1),
            Action::LeaveColumn(1),
            Action::GroupWith(-1),
            Action::Ungroup,
            Action::ToggleSwallow,
            Action::Bind,
            Action::Unbind,
            Action::Tab(2),
            Action::ToggleMaximized,
            Action::CycleWidth,
            Action::ResizeColumn(-10),
            Action::GoToRoom(3),
            Action::TakeToRoom(9),
            Action::FocusMonitor(1),
            Action::SendToMonitor(-1),
        ] {
            assert_eq!(a.to_string().parse::<Action>(), Ok(a));
        }
    }

    #[test]
    fn a_wrong_action_says_what_is_wrong() {
        assert!("focus-column left".parse::<Action>().unwrap_err().contains("number"));
        assert!("undo now".parse::<Action>().unwrap_err().contains("nothing"));
        assert!("fly".parse::<Action>().unwrap_err().contains("no action"));
    }

    #[test]
    fn inputs_read_as_they_are_written() {
        for i in [Input::Motion { x: 10.5, y: 3.0 }, Input::Button { button: 272, pressed: true }, Input::Key { code: 125, pressed: false }, Input::Axis { dy: 15.0, steps: 120 }, Input::Scroll { dx: None, dy: Some(-3.5) }, Input::SwipeBegin { fingers: 3 }, Input::SwipeUpdate { dx: 1.0, dy: -2.0, ux: 0.5, uy: -1.0 }, Input::SwipeEnd { cancelled: true }, Input::PinchBegin { fingers: 2 }, Input::PinchUpdate { dx: 0.0, dy: 0.0, scale: 1.5, rotation: 2.0 }, Input::PinchEnd { cancelled: false }, Input::HoldBegin { fingers: 4 }, Input::HoldEnd { cancelled: false }, Input::Tap { fingers: 3 }] {
            assert_eq!(i.to_string().parse::<Input>(), Ok(i));
        }
        assert!("key 125 down".parse::<Input>().is_err());
    }

    #[test]
    fn a_request_is_one_line_of_json() {
        let r = Request::Action(Action::SwitchRoom(1));
        let line = serde_json::to_string(&r).unwrap();
        assert!(!line.contains('\n'));
        assert_eq!(serde_json::from_str::<Request>(&line).unwrap(), r);
    }
}
