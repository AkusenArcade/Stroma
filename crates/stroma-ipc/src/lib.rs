//! Stroma's socket: a request a line in, an answer a line out, both JSON.
//! The same actions are bound to keys in the config and sent by
//! `stroma msg action …`, so a script, a shell or a key all do one thing
//! one way.

use std::{fmt, path::PathBuf, str::FromStr};

use serde::{Deserialize, Serialize};

/// The socket, from `STROMA_SOCKET`, which Stroma sets for what it starts.
pub const SOCKET_ENV: &str = "STROMA_SOCKET";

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
    CloseWindow,
    /// The column so many places away; negative is left (or up).
    FocusColumn(i32),
    MoveColumn(i32),
    /// The camera to the room so many places along the monitor's line.
    SwitchRoom(i32),
    /// The targets (selection, or the focused window) to that room.
    SendToRoom(i32),
    /// The last placement change walked back.
    Undo,
    /// The focused window in or out of the selection.
    ToggleSelected,
    ClearSelection,
    /// Keys mean what the named mode binds them to, until it is left.
    EnterMode(String),
    LeaveMode,
    ReloadConfig,
}

impl Action {
    fn name(&self) -> &'static str {
        match self {
            Action::Spawn(_) => "spawn",
            Action::Quit => "quit",
            Action::CloseWindow => "close-window",
            Action::FocusColumn(_) => "focus-column",
            Action::MoveColumn(_) => "move-column",
            Action::SwitchRoom(_) => "switch-room",
            Action::SendToRoom(_) => "send-to-room",
            Action::Undo => "undo",
            Action::ToggleSelected => "toggle-selected",
            Action::ClearSelection => "clear-selection",
            Action::EnterMode(_) => "enter-mode",
            Action::LeaveMode => "leave-mode",
            Action::ReloadConfig => "reload-config",
        }
    }
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())?;
        match self {
            Action::Spawn(s) | Action::EnterMode(s) => write!(f, " {s}"),
            Action::FocusColumn(n) | Action::MoveColumn(n) | Action::SwitchRoom(n) | Action::SendToRoom(n) => write!(f, " {n}"),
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
        let none = |a: Action| if rest.is_empty() { Ok(a) } else { Err(format!("`{word}` takes nothing after it")) };
        match word {
            "spawn" => Ok(Action::Spawn(text("a command")?)),
            "quit" => none(Action::Quit),
            "close-window" => none(Action::CloseWindow),
            "focus-column" => Ok(Action::FocusColumn(by()?)),
            "move-column" => Ok(Action::MoveColumn(by()?)),
            "switch-room" => Ok(Action::SwitchRoom(by()?)),
            "send-to-room" => Ok(Action::SendToRoom(by()?)),
            "undo" => none(Action::Undo),
            "toggle-selected" => none(Action::ToggleSelected),
            "clear-selection" => none(Action::ClearSelection),
            "enter-mode" => Ok(Action::EnterMode(text("a mode's name")?)),
            "leave-mode" => none(Action::LeaveMode),
            "reload-config" => none(Action::ReloadConfig),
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
    /// What the screen shows, drawn again and written as a PNG at this path.
    Screenshot(String),
    Action(Action),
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
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Monitor {
    pub name: String,
    pub size: [f64; 2],
    pub rooms: Vec<u64>,
    pub active_room: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Reply {
    Version(String),
    Windows(Vec<Window>),
    Monitors(Vec<Monitor>),
    Frames(u64),
    Stats(Stats),
    Done,
}

/// Since the last `stats` request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stats {
    pub frames: u64,
    pub seconds: f64,
    /// The render thread's time a frame, on average, milliseconds.
    pub render_ms: f64,
    pub textures: usize,
    pub texture_bytes: u64,
}

pub type Answer = Result<Reply, String>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_read_as_they_are_written() {
        for a in [Action::Spawn("ghostty -e htop".into()), Action::FocusColumn(-1), Action::Undo, Action::EnterMode("resize".into())] {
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
    fn a_request_is_one_line_of_json() {
        let r = Request::Action(Action::SwitchRoom(1));
        let line = serde_json::to_string(&r).unwrap();
        assert!(!line.contains('\n'));
        assert_eq!(serde_json::from_str::<Request>(&line).unwrap(), r);
    }
}
