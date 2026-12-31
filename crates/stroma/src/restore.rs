//! The session restored (plan, phase 3, optional; `[session] restore`):
//! the programs whose windows were open start again at the next session,
//! each window back where it was.
//!
//! Written down: the windows (program, monitor, room, floating size, column
//! width, a tiled one's zone, column, row, hand-set height or dwindle cut,
//! its room's layout, fullscreen) go into `$XDG_STATE_HOME/stroma/session.toml` once
//! nothing has changed for [`SETTLE`]. A session ending closes every
//! program at once and Stroma goes before the wait is over, so the file
//! keeps the desktop as it was, not as it emptied.
//!
//! Started again: each program once (its own windows come back with it, a
//! browser's included), by its desktop entry, else by the command line it
//! ran; not one already there or among `startup`'s, not a game. As its
//! windows come, each takes the place of a window of its program not yet
//! given back: its room (a declared one by name; otherwise its monitor's
//! room of that place, a new one at the end of the line the first time, so
//! the windows that shared a room share one again), floating at its size,
//! its column as wide, fullscreen. A tiled one goes among the windows of
//! its room already back as it was among them: into the column of one that
//! shared its column, at its row; else a column of its own, after those
//! that were before it. Whatever order the programs bring their windows
//! in, the room is laid out again as it was. What has not come within
//! [`WAIT`] is let go.

use std::{
    collections::HashMap,
    path::PathBuf,
    time::{Duration, Instant},
};

use stroma_config::{Saved, SavedWindow};
use stroma_space::{RoomId, Size, Spot, WindowId};

use crate::App;

/// Unchanged this long, the windows are written down.
const SETTLE: Duration = Duration::from_secs(3);
/// How long the programs started again have to bring their windows.
const WAIT: Duration = Duration::from_secs(90);

#[derive(Default)]
pub struct Restore {
    /// When the windows last changed, and how they were then: the space's
    /// transactions, the windows, those fullscreen.
    changed: Option<Instant>,
    seen: (u64, usize, usize),
    /// The timer that writes them down is set.
    armed: bool,
    /// What was last written.
    written: Option<Saved>,
    /// Windows waiting for their program's to come, until this.
    pending: Vec<SavedWindow>,
    until: Option<Instant>,
    /// A saved room (monitor, place) and the room it became.
    rooms: HashMap<(String, usize), RoomId>,
    /// The tiled windows given back, and their saved zone, column and row.
    given: Vec<(WindowId, [usize; 3])>,
}

/// Where a window goes back to.
pub struct Back {
    /// Its monitor's name, its rooms put back in order once it is there.
    pub monitor: String,
    pub room: Option<RoomId>,
    pub floating: bool,
    pub pinned: bool,
    pub size: Option<Size>,
    pub width: Option<f64>,
    /// A tiled window's saved zone, column and row.
    pub spot: Option<[usize; 3]>,
    /// Its weight in its column, where a hand set the heights.
    pub height: Option<f64>,
    /// Its share of what it cuts in dwindle, where a hand moved the line.
    pub split: Option<f64>,
    /// Its room's layout.
    pub layout: Option<stroma_space::Layout>,
    /// The preset that divided it.
    pub preset: Option<String>,
    pub fullscreen: bool,
}

/// What a desktop entry starts: its `Exec`, its field codes gone.
fn entry_command(app_id: &str) -> Option<String> {
    let data_home = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    let dirs = std::env::var("XDG_DATA_DIRS").ok().filter(|d| !d.is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let roots: Vec<PathBuf> = data_home.into_iter().chain(dirs.split(':').filter(|d| !d.is_empty()).map(PathBuf::from)).map(|d| d.join("applications")).collect();
    let wanted = app_id.to_lowercase();
    let exec_of = |text: &str| -> Option<String> {
        let mut in_entry = false;
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('[') {
                in_entry = line == "[Desktop Entry]";
            } else if in_entry && let Some(exec) = line.strip_prefix("Exec=") {
                let words: Vec<&str> = exec.split_whitespace().filter(|w| !(w.starts_with('%') && w.len() == 2) && !w.starts_with("@@")).collect();
                return (!words.is_empty()).then(|| words.join(" "));
            }
        }
        None
    };
    // By its file's name first, then by the window class it says it opens.
    for root in &roots {
        if let Ok(text) = std::fs::read_to_string(root.join(format!("{app_id}.desktop"))) {
            return exec_of(&text);
        }
    }
    for root in &roots {
        let Ok(dir) = std::fs::read_dir(root) else { continue };
        for e in dir.flatten() {
            let name = e.file_name().to_string_lossy().to_lowercase();
            if !name.ends_with(".desktop") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(e.path()) else { continue };
            let class = text.lines().find_map(|l| l.trim().strip_prefix("StartupWMClass=")).map(str::to_lowercase);
            if name.trim_end_matches(".desktop") == wanted || class.as_deref() == Some(wanted.as_str()) {
                return exec_of(&text);
            }
        }
    }
    None
}

/// A command line said back for `sh -c`.
fn quoted(words: &[String]) -> String {
    words.iter().map(|w| format!("'{}'", w.replace('\'', "'\\''"))).collect::<Vec<_>>().join(" ")
}

/// Not started again: a game (Steam's), the compositor's own nested ones.
fn skipped(app_id: &str) -> bool {
    app_id.is_empty() || app_id.starts_with("steam_app_") || app_id == "gamescope"
}

impl App {
    fn restoring(&self) -> bool {
        self.config.config().session.restore
    }

    /// Called as the windows are laid out (every frame of a motion): when
    /// they changed, written down once they rest.
    pub(crate) fn session_touched(&mut self) {
        if !self.restoring() {
            return;
        }
        let now = (self.space.log().recorded(), self.windows.len(), self.windows.values().filter(|w| w.fullscreen).count());
        if now == self.restore.seen {
            return;
        }
        self.restore.seen = now;
        self.restore.changed = Some(Instant::now());
        if !self.restore.armed {
            self.restore.armed = true;
            self.arm_session_timer(SETTLE);
        }
    }

    fn arm_session_timer(&mut self, after: Duration) {
        let timer = smithay::reexports::calloop::timer::Timer::from_duration(after);
        let _ = self.server.events.insert_source(timer, |_, _, app: &mut App| {
            let rested = app.restore.changed.map_or(SETTLE, |c| c.elapsed());
            if rested < SETTLE {
                return smithay::reexports::calloop::timer::TimeoutAction::ToDuration(SETTLE - rested);
            }
            app.restore.armed = false;
            app.write_session();
            smithay::reexports::calloop::timer::TimeoutAction::Drop
        });
    }

    /// The windows as they are, for `session.toml`.
    fn saved_now(&self) -> Saved {
        let monitors = self.space.monitors();
        let mut records: Vec<(stroma_space::WindowId, stroma_ipc::Window)> = self.window_records().into_iter().map(|w| (w.id, w)).collect();
        // A terminal out of sight, where the window that took its place is.
        for (t, by) in &self.swallowed {
            let Some((_, over)) = records.iter().find(|(id, _)| id == by) else { continue };
            let (title, app_id) = self.windows[t].toplevel.title_and_app();
            let w = stroma_ipc::Window { id: *t, title: Some(title), app_id: Some(app_id), pid: self.pid_of(*t), floating: false, pinned: false, fullscreen: false, ..over.clone() };
            records.push((*by, w));
        }
        let windows = records
            .into_iter()
            .filter_map(|(at, w)| {
                let app_id = w.app_id.clone().unwrap_or_default();
                if skipped(&app_id) {
                    return None;
                }
                let id = self.windows.keys().find(|k| **k == w.id)?;
                if self.windows[id].toplevel.is_dialog() {
                    return None;
                }
                // A browser's video put aside is not a window to bring back:
                // the browser's own would take its place.
                if stroma_config::is_picture_in_picture(w.title.as_deref().unwrap_or("")) {
                    return None;
                }
                // Pinned, it is in no room of the line: the one shown.
                let room = RoomId(w.room);
                let room = if w.pinned { self.space.monitor_of_room(room).and_then(|m| self.space.active_room(m))? } else { room };
                let (index, _) = self.space.room_index(room)?;
                let m = self.space.monitor_of_room(room)?;
                let monitor = monitors.iter().find(|x| x.id == m)?;
                let command = match w.pid {
                    Some(pid) if entry_command(&app_id).is_none() => std::fs::read(format!("/proc/{pid}/cmdline"))
                        .map(|c| c.split(|b| *b == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned()).collect())
                        .unwrap_or_default(),
                    _ => Vec::new(),
                };
                Some(SavedWindow {
                    app_id,
                    title: w.title.clone().unwrap_or_default(),
                    command,
                    monitor: monitor.name.clone(),
                    room: index,
                    room_name: self.space.room(room).and_then(|r| r.name.clone()),
                    floating: w.floating,
                    pinned: w.pinned,
                    size: [w.place[2], w.place[3]],
                    width: match self.space.room(room) {
                        // In a zone, its column's share of it.
                        Some(r) if r.zone_count() > 1 => self.space.column_width(at),
                        _ => (!w.floating && monitor.size.w > 0.0).then(|| w.place[2] / monitor.size.w),
                    },
                    spot: if w.floating { None } else { self.space.place(at).map(|p| [p.zone, p.spot.column, p.spot.row]) },
                    height: if w.floating { None } else { self.space.window_height(at) },
                    split: if w.floating { None } else { self.space.window_split(at) },
                    layout: if w.floating { None } else { self.space.room(room).map(|r| r.layout().name().to_owned()) },
                    preset: self.space.room(room).and_then(|r| r.preset().map(str::to_owned)),
                    fullscreen: w.fullscreen,
                })
            })
            .collect();
        Saved { windows }
    }

    fn write_session(&mut self) {
        // While programs are still coming back, what is there is not the
        // session yet.
        if self.restore.until.is_some_and(|u| Instant::now() < u) && !self.restore.pending.is_empty() {
            self.arm_session_timer(SETTLE);
            self.restore.armed = true;
            return;
        }
        let now = self.saved_now();
        if self.restore.written.as_ref() == Some(&now) {
            return;
        }
        let Some(path) = Saved::path() else { return };
        match now.save(&path) {
            Ok(()) => log::debug!("session: {} windows written down", now.windows.len()),
            Err(e) => log::warn!("session: {}: {e}", path.display()),
        }
        self.restore.written = Some(now);
    }

    /// At the start, after `startup`'s programs: the last session's started
    /// again.
    pub fn restore_session(&mut self, startup: &[String]) {
        if !self.restoring() {
            return;
        }
        let Some(path) = Saved::path() else { return };
        let saved = Saved::load(&path);
        self.restore.written = Some(saved.clone());
        if saved.windows.is_empty() {
            return;
        }
        // What `startup` runs, by its program's name.
        let started: Vec<String> = startup.iter().filter_map(|c| c.split_whitespace().next()).map(|p| p.rsplit('/').next().unwrap_or(p).to_lowercase()).collect();
        let mut launched: Vec<&str> = Vec::new();
        for w in &saved.windows {
            if skipped(&w.app_id) || launched.contains(&w.app_id.as_str()) {
                continue;
            }
            launched.push(&w.app_id);
            let command = entry_command(&w.app_id).or_else(|| (!w.command.is_empty()).then(|| quoted(&w.command)));
            let Some(command) = command else {
                log::info!("session: nothing starts {}", w.app_id);
                continue;
            };
            let program = command.split_whitespace().next().unwrap_or("").trim_matches('\'');
            let program = program.rsplit('/').next().unwrap_or(program).to_lowercase();
            if started.contains(&program) || started.contains(&w.app_id.to_lowercase()) {
                continue;
            }
            log::info!("session: {} started again ({command})", w.app_id);
            self.spawn(&command);
        }
        self.restore.pending = saved.windows.into_iter().filter(|w| !skipped(&w.app_id)).collect();
        self.restore.until = Some(Instant::now() + WAIT);
    }

    /// The rooms given back on a monitor, in their saved order at the head
    /// of its line.
    pub(crate) fn rooms_in_order(&mut self, monitor: &str) {
        let Some(m) = self.space.monitors().iter().find(|m| m.name == monitor).map(|m| m.id) else { return };
        let mut given: Vec<(usize, RoomId)> = self.restore.rooms.iter().filter(|((name, _), _)| name == monitor).map(|((_, i), r)| (*i, *r)).collect();
        given.sort();
        let first: Vec<RoomId> = given.into_iter().map(|(_, r)| r).collect();
        self.space.order_rooms(m, &first);
    }

    /// A new window of a program started again: where its saved window was.
    pub(crate) fn coming_back(&mut self, app_id: &str) -> Option<Back> {
        if self.restore.until.is_none_or(|u| Instant::now() >= u) {
            self.restore.pending.clear();
            return None;
        }
        let i = self.restore.pending.iter().position(|w| w.app_id == app_id)?;
        let w = self.restore.pending.remove(i);
        let room = w.room_name.as_deref().and_then(|n| self.space.room_named(n)).or_else(|| {
            if let Some(r) = self.restore.rooms.get(&(w.monitor.clone(), w.room)).copied().filter(|r| self.space.room(*r).is_some()) {
                return Some(r);
            }
            // Its monitor's empty room at the end of the line: the next
            // window of the same saved room joins it there.
            let m = self.space.monitors().iter().find(|m| m.name == w.monitor)?;
            let r = *m.rooms().last()?;
            self.restore.rooms.insert((w.monitor.clone(), w.room), r);
            Some(r)
        });
        log::info!("session: a window of {app_id} back in its place");
        Some(Back {
            monitor: w.monitor.clone(),
            room,
            floating: w.floating,
            pinned: w.pinned,
            size: w.floating.then_some(Size { w: w.size[0], h: w.size[1] }),
            width: w.width,
            spot: if w.floating { None } else { w.spot },
            height: if w.floating { None } else { w.height },
            split: if w.floating { None } else { w.split },
            layout: if w.floating { None } else { w.layout.as_deref().and_then(stroma_space::Layout::from_name) },
            preset: w.preset.clone(),
            fullscreen: w.fullscreen,
        })
    }

    /// Where a tiled window coming back goes in `room`, by its saved zone,
    /// column and row: among the windows of that zone already given back
    /// and still there, as it was among them. None when none of them is
    /// there: it opens as any new window.
    pub(crate) fn spot_back(&mut self, room: RoomId, saved: [usize; 3]) -> Option<(usize, Spot)> {
        let [zone, column, row] = saved;
        let space = &self.space;
        self.restore.given.retain(|(w, _)| space.place(*w).is_some());
        let here: Vec<(Spot, [usize; 3])> = self
            .restore
            .given
            .iter()
            .filter_map(|(w, s)| {
                let p = self.space.place(*w)?;
                (p.room == room && s[0] == zone).then_some((p.spot, *s))
            })
            .collect();
        // Its column's windows back already: in their column, at its row
        // among them.
        if let Some((spot, _)) = here.iter().find(|(_, s)| s[1] == column) {
            let above = here.iter().filter(|(_, s)| s[1] == column && s[2] < row).count();
            return Some((zone, Spot { column: spot.column, row: above, alone: false }));
        }
        // A column of its own: after the last that was before it, else
        // before the first that was after it.
        let before = here.iter().filter(|(_, s)| s[1] < column).map(|(p, _)| p.column).max();
        let after = here.iter().filter(|(_, s)| s[1] > column).map(|(p, _)| p.column).min();
        let at = match before.map(|c| c + 1).or(after) {
            Some(at) => at,
            // The first back of its zone, in a room of several.
            None if self.space.room(room).is_some_and(|r| r.zone_count() > 1) => 0,
            None => return None,
        };
        Some((zone, Spot { column: at, row: 0, alone: true }))
    }

    /// A tiled window given back: the next ones of its room find it.
    pub(crate) fn given_back(&mut self, w: WindowId, saved: [usize; 3]) {
        self.restore.given.push((w, saved));
    }
}
