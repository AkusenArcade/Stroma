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
    let handle = events.clone();
    events
        .insert_source(Generic::new(listener, Interest::READ, Mode::Level), move |_, listener, app| {
            // A wake a request made, not Stroma's own (its stats).
            app.asked = true;
            while let Ok((stream, _)) = listener.accept() {
                if let Err(e) = take(&handle, app, stream) {
                    log::debug!("ipc: {e}");
                }
            }
            Ok(PostAction::Continue)
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// The most a request may be: a line longer is no request of Stroma's.
const LONGEST: usize = 1 << 20;
/// The most connections waiting at once for the rest of their line: one
/// more lets the oldest go.
const WAITING: usize = 64;

/// A connection taken: its line read as it comes, on the loop, never
/// waited for. A client that connects and says nothing, or says it a byte
/// at a time, holds nothing but its own connection (it was read with a
/// timeout of 100 ms on the loop, each connection: a program opening them
/// one after another kept the compositor waiting).
fn take(events: &LoopHandle<'static, App>, app: &mut App, stream: UnixStream) -> std::io::Result<()> {
    stream.set_nonblocking(true)?;
    let pid = crate::permissions::peer_pid(&stream);
    if app.ipc_waiting.len() >= WAITING {
        let (_, oldest) = app.ipc_waiting.remove(0);
        events.remove(oldest);
    }
    app.ipc_next += 1;
    let id = app.ipc_next;
    let mut line: Vec<u8> = Vec::new();
    let token = events
        .insert_source(Generic::new(stream, Interest::READ, Mode::Level), move |_, stream, app| {
            app.asked = true;
            let stream: &UnixStream = stream.as_ref();
            let mut buf = [0u8; 4096];
            let done = |app: &mut App| {
                app.ipc_waiting.retain(|(i, _)| *i != id);
                Ok(PostAction::Remove)
            };
            loop {
                match std::io::Read::read(&mut &*stream, &mut buf) {
                    Ok(0) => return done(app),
                    Ok(n) => {
                        line.extend_from_slice(&buf[..n]);
                        if let Some(end) = line.iter().position(|b| *b == b'\n') {
                            line.truncate(end);
                            let text = String::from_utf8_lossy(&line).into_owned();
                            if let Ok(s) = stream.try_clone()
                                && let Err(e) = serve(app, s, &text, pid)
                            {
                                log::debug!("ipc: {e}");
                            }
                            return done(app);
                        }
                        if line.len() > LONGEST {
                            log::debug!("ipc: a request longer than {LONGEST} bytes, let go");
                            return done(app);
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Ok(PostAction::Continue),
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => return done(app),
                }
            }
        })
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    app.ipc_waiting.push((id, token));
    Ok(())
}

/// A line read: answered, or the connection kept as an event stream.
fn serve(app: &mut App, stream: UnixStream, line: &str, pid: Option<i32>) -> std::io::Result<()> {
    app.asked = true;
    let answer: Answer = match serde_json::from_str::<Request>(line) {
        Ok(Request::EventStream) if app.peer_boxed(pid) => Err("not from a sandboxed program: only the version is told".into()),
        Ok(Request::EventStream) => {
            stream.set_nonblocking(false)?;
            stream.set_write_timeout(Some(Duration::from_millis(100)))?;
            (&stream).write_all(b"{\"Ok\":\"done\"}\n")?;
            let shell = pid.is_some_and(|p| app.peer_is_shell(p));
            app.subscribers.add(stream, shell);
            return Ok(());
        }
        Ok(r) => app.answer_peer(r, pid),
        Err(e) => Err(format!("not a request: {e}")),
    };
    let mut out = serde_json::to_string(&answer).map_err(std::io::Error::other)?;
    out.push('\n');
    // An answer fits the socket's buffer but for a very long list; one
    // that does not is given 100 ms for the client to read it.
    stream.set_nonblocking(false)?;
    stream.set_write_timeout(Some(Duration::from_millis(100)))?;
    (&stream).write_all(out.as_bytes())
}

/// The connections reading the event stream, and what each kind of event
/// last said: a line goes out only when it says something new.
#[derive(Default)]
pub struct Subscribers {
    streams: Vec<UnixStream>,
    /// Joined since the last telling: they are told everything.
    new: Vec<UnixStream>,
    told: [String; 10],
    /// Of the streams, those the shell reads.
    shell: Vec<i32>,
}

impl Subscribers {
    fn add(&mut self, stream: UnixStream, shell: bool) {
        if stream.set_nonblocking(true).is_ok() {
            if shell {
                use std::os::fd::AsRawFd;
                self.shell.push(stream.as_raw_fd());
            }
            self.new.push(stream);
        }
    }

    /// Whether the shell reads the event stream: it says what is told.
    pub fn shell_listens(&self) -> bool {
        use std::os::fd::AsRawFd;
        self.streams.iter().chain(&self.new).any(|s| self.shell.contains(&s.as_raw_fd()))
    }

    /// An event for the shell's streams alone (the keys it shows). One
    /// that cannot take it now goes without: a key is no state to catch up
    /// on.
    pub fn tell_shell(&mut self, event: &stroma_ipc::Event) {
        use std::os::fd::AsRawFd;
        let mut line = serde_json::to_string(event).unwrap_or_default();
        line.push('\n');
        for mut st in self.streams.iter().filter(|s| self.shell.contains(&s.as_raw_fd())) {
            let _ = st.write_all(line.as_bytes());
        }
    }

    fn forget_gone(&mut self) {
        use std::os::fd::AsRawFd;
        let open: Vec<i32> = self.streams.iter().chain(&self.new).map(|s| s.as_raw_fd()).collect();
        self.shell.retain(|fd| open.contains(fd));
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
            stroma_ipc::Event::PointerHalo(self.halo_shown()),
            stroma_ipc::Event::Config(self.config_read.clone()),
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
        s.forget_gone();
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
