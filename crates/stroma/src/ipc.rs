//! The socket, and `stroma msg`, its client.

use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    time::Duration,
};

use smithay::reexports::calloop::{Interest, LoopHandle, Mode, PostAction, generic::Generic};
use stroma_ipc::{Answer, Request};

use crate::App;

/// Listens at `path`; a request a connection, answered on the loop.
pub fn listen(events: &LoopHandle<'static, App>, path: &Path) -> Result<(), String> {
    // A socket left by a Stroma that crashed.
    let _ = std::fs::remove_file(path);
    let listener = UnixListener::bind(path).map_err(|e| format!("{}: {e}", path.display()))?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    events
        .insert_source(Generic::new(listener, Interest::READ, Mode::Level), |_, listener, app| {
            while let Ok((stream, _)) = listener.accept() {
                if let Err(e) = serve(app, stream) {
                    log::debug!("ipc: {e}");
                }
            }
            Ok(PostAction::Continue)
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn serve(app: &mut App, stream: UnixStream) -> std::io::Result<()> {
    app.asked = true;
    // A client that connects and says nothing does not hold the compositor.
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_millis(100)))?;
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line)?;
    let answer: Answer = match serde_json::from_str::<Request>(&line) {
        Ok(Request::EventStream) => {
            (&stream).write_all(b"{\"Ok\":\"done\"}\n")?;
            app.subscribers.add(stream);
            return Ok(());
        }
        Ok(r) => app.answer_peer(r, crate::permissions::peer_pid(&stream)),
        Err(e) => Err(format!("not a request: {e}")),
    };
    let mut out = serde_json::to_string(&answer).map_err(std::io::Error::other)?;
    out.push('\n');
    (&stream).write_all(out.as_bytes())
}

/// The connections reading the event stream, and what each kind of event
/// last said: a line goes out only when it says something new.
#[derive(Default)]
pub struct Subscribers {
    streams: Vec<UnixStream>,
    /// Joined since the last telling: they are told everything.
    new: Vec<UnixStream>,
    told: [String; 8],
}

impl Subscribers {
    fn add(&mut self, stream: UnixStream) {
        if stream.set_nonblocking(true).is_ok() {
            self.new.push(stream);
        }
    }
}

impl App {
    /// What changed since the last telling, to every subscriber; all of it
    /// to those who just joined. A subscriber that cannot keep up (its
    /// socket full) or has gone is let go.
    pub fn tell(&mut self) {
        if self.subscribers.streams.is_empty() && self.subscribers.new.is_empty() {
            return;
        }
        self.forget_ended_questions();
        let keyboard = self.keyboard_record();
        let events = [
            stroma_ipc::Event::Rooms(self.room_records()),
            stroma_ipc::Event::Windows(self.window_records()),
            stroma_ipc::Event::Focus(self.keyboard_window()),
            stroma_ipc::Event::Keyboard(keyboard),
            stroma_ipc::Event::Layout { gap: self.space.settings.gap },
            stroma_ipc::Event::Permissions(self.permissions.records()),
            stroma_ipc::Event::Picking(self.pick_record()),
            stroma_ipc::Event::Zoom(self.zoom_records()),
        ];
        let s = &mut self.subscribers;
        let mut changed = String::new();
        let mut all = String::new();
        for (k, e) in events.iter().enumerate() {
            let mut line = serde_json::to_string(e).unwrap_or_default();
            line.push('\n');
            if line != s.told[k] {
                changed.push_str(&line);
                s.told[k] = line.clone();
            }
            all.push_str(&line);
        }
        if !changed.is_empty() {
            s.streams.retain(|mut st| st.write_all(changed.as_bytes()).is_ok());
        }
        for mut st in std::mem::take(&mut s.new) {
            if st.write_all(all.as_bytes()).is_ok() {
                s.streams.push(st);
            }
        }
    }
}

fn socket() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os(stroma_ipc::SOCKET_ENV) {
        return Some(p.into());
    }
    let display = std::env::var("WAYLAND_DISPLAY").ok()?;
    Some(stroma_ipc::socket_path(&display))
}

const USAGE: &str = "stroma msg version | windows | monitors | frames | stats | under [x y] | event-stream | screenshot <file.png> [monitor] | action <action …> | input <motion x y | button code press|release | key code press|release | axis dy steps> | replay <recording> | answer <question> once|always|deny";

/// One request to the Stroma at `path`, its answer back.
fn send(path: &Path, request: &Request) -> Result<Answer, String> {
    let stream = UnixStream::connect(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut line = serde_json::to_string(request).map_err(|e| e.to_string())?;
    line.push('\n');
    (&stream).write_all(line.as_bytes()).map_err(|e| e.to_string())?;
    let mut back = String::new();
    BufReader::new(&stream).read_line(&mut back).map_err(|e| e.to_string())?;
    serde_json::from_str(&back).map_err(|e| e.to_string())
}

/// A recording (`STROMA_RECORD`) sent again, each input at its time.
fn replay(path: &Path, recording: &str) -> Result<usize, String> {
    let text = std::fs::read_to_string(recording).map_err(|e| format!("{recording}: {e}"))?;
    let start = std::time::Instant::now();
    let mut sent = 0;
    for (n, line) in text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()) {
        let r: stroma_ipc::Recorded = serde_json::from_str(line).map_err(|e| format!("{recording}:{}: {e}", n + 1))?;
        let due = Duration::from_millis(r.at_ms);
        if let Some(wait) = due.checked_sub(start.elapsed()) {
            std::thread::sleep(wait);
        }
        send(path, &Request::Input(r.input))??;
        sent += 1;
    }
    Ok(sent)
}

/// `stroma msg …`: the request sent, the answer printed as JSON.
pub fn client(args: &[String]) -> i32 {
    let request = match args.first().map(String::as_str) {
        Some("version") => Request::Version,
        Some("windows") => Request::Windows,
        Some("monitors") => Request::Monitors,
        Some("frames") => Request::Frames,
        Some("stats") => Request::Stats,
        Some("under") if args.len() == 1 => Request::Under(None),
        Some("under") if args.len() == 3 => match (args[1].parse(), args[2].parse()) {
            (Ok(x), Ok(y)) => Request::Under(Some([x, y])),
            _ => {
                eprintln!("under X Y: a point of the layout, in logical units");
                return 2;
            }
        },
        Some("event-stream") => {
            let Some(path) = socket() else {
                eprintln!("no Stroma here: neither {} nor WAYLAND_DISPLAY is set", stroma_ipc::SOCKET_ENV);
                return 1;
            };
            let follow = || -> Result<(), String> {
                let stream = UnixStream::connect(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                (&stream).write_all(b"\"event-stream\"\n").map_err(|e| e.to_string())?;
                for line in BufReader::new(stream).lines() {
                    println!("{}", line.map_err(|e| e.to_string())?);
                }
                Ok(())
            };
            return match follow() {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("{e}");
                    1
                }
            };
        }
        Some("screenshot") if args.len() == 2 || args.len() == 3 => {
            let p = std::path::Path::new(&args[1]);
            let p = if p.is_absolute() { p.to_owned() } else { std::env::current_dir().unwrap_or_default().join(p) };
            let path = p.to_string_lossy().into_owned();
            match args.get(2) {
                Some(monitor) => Request::ScreenshotOf { path, monitor: monitor.clone() },
                None => Request::Screenshot(path),
            }
        }
        Some("input") => match args[1..].join(" ").parse() {
            Ok(i) => Request::Input(i),
            Err(e) => {
                eprintln!("{e}");
                return 2;
            }
        },
        Some("replay") if args.len() == 2 => {
            let Some(path) = socket() else {
                eprintln!("no Stroma here: neither {} nor WAYLAND_DISPLAY is set", stroma_ipc::SOCKET_ENV);
                return 1;
            };
            return match replay(&path, &args[1]) {
                Ok(n) => {
                    println!("{n} inputs replayed");
                    0
                }
                Err(e) => {
                    eprintln!("{e}");
                    1
                }
            };
        }
        Some("answer") if args.len() == 3 => {
            let answer = match args[2].as_str() {
                "once" => stroma_ipc::PermissionAnswer::Once,
                "always" => stroma_ipc::PermissionAnswer::Always,
                "deny" => stroma_ipc::PermissionAnswer::Deny,
                w => {
                    eprintln!("`{w}`: once, always or deny");
                    return 2;
                }
            };
            match args[1].parse() {
                Ok(id) => Request::AnswerPermission { id, answer },
                Err(_) => {
                    eprintln!("`{}`: a question's number", args[1]);
                    return 2;
                }
            }
        }
        Some("action") => match args[1..].join(" ").parse() {
            Ok(a) => Request::Action(a),
            Err(e) => {
                eprintln!("{e}");
                return 2;
            }
        },
        _ => {
            eprintln!("{USAGE}");
            return 2;
        }
    };
    let Some(path) = socket() else {
        eprintln!("no Stroma here: neither {} nor WAYLAND_DISPLAY is set", stroma_ipc::SOCKET_ENV);
        return 1;
    };
    match send(&path, &request) {
        Ok(Ok(reply)) => {
            println!("{}", serde_json::to_string_pretty(&reply).unwrap_or_default());
            0
        }
        Ok(Err(e)) | Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}
