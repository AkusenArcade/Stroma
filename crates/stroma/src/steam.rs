//! Steam streaming to another device (Steam Link, a Steam Deck), as its
//! own log tells it: nothing else does. Steam shares the monitor only until
//! a game runs, then takes the game's picture by itself, so the cast it
//! opens says neither when a stream ends nor what size the device is.
//!
//! `logs/streaming_log.txt`, a stream of it:
//!
//! ```text
//! [2026-12-27 00:56:23][44824.799858] Streaming started to Deck at 0.0.0.0:0, …
//! [2026-12-27 00:56:23][44824.800070] Client resolution: 1280x800, maximum capture: …
//! [2026-12-27 00:56:23][44824.804779] PipeWire: Initializing streaming
//! …
//! [2026-12-27 00:59:31][45013.043201] PipeWire: Deinitializing streaming
//! ```
//!
//! Not every client says its resolution. The log is read on a thread
//! asleep until Steam writes in it, and only a stream's beginning and end
//! reach Stroma's loop. A Steam that ends without a word (killed, crashed)
//! ends its stream too: its process is watched meanwhile.

use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    mem::MaybeUninit,
    os::{
        fd::{AsFd, OwnedFd},
        unix::fs::MetadataExt,
    },
    path::{Path, PathBuf},
};

use rustix::{
    event::{PollFd, PollFlags, poll},
    fs::inotify::{self, CreateFlags, WatchFlags},
    process::{Pid, PidfdFlags, pidfd_open},
};
use smithay::reexports::calloop::channel::Sender;

/// The log's name, in Steam's `logs`.
const LOG: &str = "streaming_log.txt";

/// How much of the log's end is read for a stream already begun.
const TAIL: u64 = 256 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub enum News {
    /// A stream to this device began, or its device has another size now.
    Began { device: String, size: Option<(u32, u32)>, steam: Option<i32> },
    Ended,
}

/// What a line of the log says of a stream.
#[derive(Debug, PartialEq)]
enum Line<'a> {
    Started(&'a str),
    Size(u32, u32),
    Begun,
    Over,
}

fn line(l: &str) -> Option<Line<'_>> {
    // Past the two stamps: a window's title is in the log too, never first.
    let said = l.strip_prefix('[')?.split_once("][")?.1.split_once("] ")?.1;
    if let Some(to) = said.strip_prefix("Streaming started to ") {
        return Some(Line::Started(to.split(" at ").next().unwrap_or(to)));
    }
    if let Some(size) = said.strip_prefix("Client resolution: ") {
        let (w, h) = size.split(',').next()?.trim().split_once('x')?;
        let (w, h) = (w.parse().ok()?, h.parse().ok()?);
        return sensible((w, h)).then_some(Line::Size(w, h));
    }
    match said.trim_end() {
        "PipeWire: Initializing streaming" => Some(Line::Begun),
        "PipeWire: Deinitializing streaming" => Some(Line::Over),
        _ => None,
    }
}

/// A size a screen may have.
pub fn sensible((w, h): (u32, u32)) -> bool {
    (320..=7680).contains(&w) && (200..=7680).contains(&h)
}

/// The streams of a log, read as it grows.
#[derive(Default)]
struct Streams {
    /// A line not ended yet.
    rest: Vec<u8>,
    device: String,
    size: Option<(u32, u32)>,
    on: bool,
}

/// What the lines read said last: nothing, a stream on, none.
#[derive(Debug, PartialEq)]
enum Said {
    On(String, Option<(u32, u32)>),
    Off,
}

impl Streams {
    fn read(&mut self, bytes: &[u8]) -> Option<Said> {
        self.rest.extend_from_slice(bytes);
        let whole = self.rest.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        let lines: Vec<u8> = self.rest.drain(..whole).collect();
        let mut last = None;
        for l in String::from_utf8_lossy(&lines).lines() {
            match line(l) {
                Some(Line::Started(to)) => {
                    self.device = to.to_owned();
                    self.size = None;
                }
                Some(Line::Size(w, h)) => {
                    self.size = Some((w, h));
                    self.on = true;
                    last = Some(Said::On(self.device.clone(), self.size));
                }
                // Its size comes before this, when it comes.
                Some(Line::Begun) if !self.on => {
                    self.on = true;
                    last = Some(Said::On(self.device.clone(), self.size));
                }
                Some(Line::Over) => {
                    self.on = false;
                    self.size = None;
                    last = Some(Said::Off);
                }
                _ => {}
            }
        }
        last
    }
}

/// Steam's `logs`, where they are: its own installation's, the Flatpak's.
fn logs() -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return Vec::new() };
    let data = std::env::var_os("XDG_DATA_HOME").map_or_else(|| home.join(".local/share"), PathBuf::from);
    let mut out: Vec<PathBuf> = Vec::new();
    for steam in [home.join(".steam/steam"), data.join("Steam"), home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam")] {
        // One folder by two names is one.
        if let Ok(dir) = steam.join("logs").canonicalize()
            && !out.contains(&dir)
        {
            out.push(dir);
        }
    }
    out
}

/// One log followed.
struct Followed {
    dir: PathBuf,
    file: Option<File>,
    streams: Streams,
}

impl Followed {
    /// The log opened, its beginning unread but for the last of it
    /// (`tail`): a stream begun before this.
    fn new(dir: PathBuf, tail: bool) -> (Followed, Option<Said>) {
        let mut f = Followed { dir, file: File::open("/dev/null").ok(), streams: Streams::default() };
        f.file = File::open(f.dir.join(LOG)).ok();
        let mut said = None;
        if let Some(file) = &mut f.file {
            let end = file.seek(SeekFrom::End(0)).unwrap_or(0);
            if tail {
                let _ = file.seek(SeekFrom::Start(end.saturating_sub(TAIL)));
                said = f.more();
            }
        }
        (f, said)
    }

    /// What was written since.
    fn more(&mut self) -> Option<Said> {
        let path = self.dir.join(LOG);
        let id = |m: std::fs::Metadata| (m.dev(), m.ino());
        // Another file by that name (Steam started again), or this one cut:
        // read from its beginning; a stream of the old one is over.
        let same = match (&self.file, std::fs::metadata(&path)) {
            (Some(f), Ok(now)) => {
                let len = now.len();
                f.metadata().is_ok_and(|m| id(m) == id(now)) && (&*f).stream_position().is_ok_and(|at| at <= len)
            }
            (None, Err(_)) => return None,
            _ => false,
        };
        let mut over = None;
        if !same {
            self.file = File::open(&path).ok();
            if std::mem::take(&mut self.streams).on {
                over = Some(Said::Off);
            }
        }
        let mut bytes = Vec::new();
        self.file.as_mut()?.read_to_end(&mut bytes).ok()?;
        self.streams.read(&bytes).or(over)
    }
}

/// The process writing this log, Steam's: who has it open to write.
fn writer(log: &Path) -> Option<i32> {
    let of = std::fs::metadata(log).ok()?;
    std::fs::read_dir("/proc").ok()?.flatten().find_map(|p| {
        let pid: i32 = p.file_name().to_str()?.parse().ok()?;
        std::fs::read_dir(p.path().join("fd")).ok()?.flatten().find_map(|fd| {
            let writes = fd.metadata().is_ok_and(|m| m.mode() & 0o200 != 0);
            let there = writes.then(|| std::fs::metadata(fd.path()).ok()).flatten()?;
            ((there.dev(), there.ino()) == (of.dev(), of.ino())).then_some(pid)
        })
    })
}

/// Steam's streams told through `tell` from now on; with `tail`, one that
/// began already too. False: no Steam here (or no thread for it).
pub fn follow(tell: Sender<News>, tail: bool) -> bool {
    let logs = logs();
    if logs.is_empty() {
        return false;
    }
    let spawned = std::thread::Builder::new().name("stroma-steam".into()).spawn(move || {
        if let Err(e) = followed(&logs, &tell, tail) {
            log::warn!("Steam's streams are not followed: {e}");
        }
    });
    if let Err(e) = &spawned {
        log::warn!("Steam's streams are not followed: {e}");
    }
    spawned.is_ok()
}

fn followed(logs: &[PathBuf], tell: &Sender<News>, tail: bool) -> rustix::io::Result<()> {
    let notify = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)?;
    let watch = |dir: &Path| {
        // The folder for a log made anew; the log alone for what is written
        // (Steam writes in the others all the time).
        if let Err(e) = inotify::add_watch(&notify, dir, WatchFlags::CREATE | WatchFlags::MOVED_TO) {
            log::debug!("{}: not watched: {e}", dir.display());
        }
        let _ = inotify::add_watch(&notify, dir.join(LOG), WatchFlags::MODIFY);
    };
    let mut steam: Option<OwnedFd> = None;
    // Told: the stream begun, or over; false, nobody listens any more.
    let say = |said: Option<Said>, dir: &Path, steam: &mut Option<OwnedFd>| match said {
        Some(Said::On(device, size)) => {
            let pid = writer(&dir.join(LOG));
            *steam = pid.and_then(Pid::from_raw).and_then(|p| pidfd_open(p, PidfdFlags::empty()).ok());
            tell.send(News::Began { device, size, steam: pid }).is_ok()
        }
        Some(Said::Off) => {
            *steam = None;
            tell.send(News::Ended).is_ok()
        }
        None => true,
    };
    let mut all = Vec::new();
    for dir in logs {
        watch(dir);
        let (f, said) = Followed::new(dir.clone(), tail);
        if !say(said.filter(|s| matches!(s, Said::On(..))), dir, &mut steam) {
            return Ok(());
        }
        all.push(f);
    }
    loop {
        let gone = {
            let mut fds = vec![PollFd::from_borrowed_fd(notify.as_fd(), PollFlags::IN)];
            fds.extend(steam.iter().map(|s| PollFd::from_borrowed_fd(s.as_fd(), PollFlags::IN)));
            match poll(&mut fds, None) {
                Err(rustix::io::Errno::INTR) => continue,
                r => r?,
            };
            fds.get(1).is_some_and(|s| !s.revents().is_empty())
        };
        let mut buf = [MaybeUninit::<u8>::uninit(); 4096];
        let mut events = inotify::Reader::new(notify.as_fd(), &mut buf);
        let mut made = false;
        while let Ok(e) = events.next() {
            made |= e.file_name().is_some_and(|n| n.to_bytes() == LOG.as_bytes());
        }
        for f in &mut all {
            if made {
                watch(&f.dir);
            }
            let said = f.more();
            if !say(said, &f.dir, &mut steam) {
                return Ok(());
            }
        }
        if gone && steam.take().is_some() {
            log::info!("Steam ended while it streamed");
            for f in &mut all {
                f.streams.on = false;
            }
            if tell.send(News::Ended).is_err() {
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STARTED: &str = "[2026-12-27 00:56:23][44824.799858] Streaming started to Google Pixel 9 Pro Android 17 at 0.0.0.0:0, audio channels = 2, MTU = 1200\n";
    const SIZE: &str = "[2026-12-27 00:56:23][44824.800070] Client resolution: 1920x860, maximum capture: 1920x960 60.00 FPS\n";
    const BEGUN: &str = "[2026-12-27 00:56:23][44824.804779] PipeWire: Initializing streaming\n";
    const OVER: &str = "[2026-12-27 00:59:31][45013.043201] PipeWire: Deinitializing streaming\n";

    #[test]
    fn a_stream_is_read_from_steams_log() {
        let pixel = "Google Pixel 9 Pro Android 17".to_owned();
        let mut s = Streams::default();
        assert_eq!(s.read(STARTED.as_bytes()), None);
        // A line in two writes.
        assert_eq!(s.read(&SIZE.as_bytes()[..50]), None);
        assert_eq!(s.read(&SIZE.as_bytes()[50..]), Some(Said::On(pixel.clone(), Some((1920, 860)))));
        assert_eq!(s.read(BEGUN.as_bytes()), None);
        assert_eq!(s.read(OVER.as_bytes()), Some(Said::Off));
        // One whose device says no size (Steam on a PC, September 2026).
        assert_eq!(s.read(format!("{STARTED}{BEGUN}").as_bytes()), Some(Said::On(pixel, None)));
        // Begun and over between two reads: over.
        assert_eq!(s.read(format!("{OVER}{STARTED}{SIZE}{BEGUN}{OVER}").as_bytes()), Some(Said::Off));
    }

    #[test]
    fn a_title_in_the_log_is_no_stream() {
        assert_eq!(line("[a][1.0] Window title set to Client resolution: 640x480, maximum"), None);
        assert_eq!(line("[a][1.0] Client resolution: 0x0, maximum capture: 0x0"), None);
        assert_eq!(line("Client resolution: 1280x800"), None);
    }
}
