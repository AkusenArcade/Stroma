//! Stroma run headless, as a program, with real clients and input sent as a
//! device would: the plan's phase 0 harness. A frame at rest, a wake-up at
//! rest or a late frame in motion fails a test.
//!
//! Each Stroma gets a runtime directory of its own and is ended by its
//! handle, never by name, as is every client. Needs a Vulkan device (the
//! headless backend draws for real, offscreen); `STROMA_GPU` picks it.
//! The tests take turns: timing is measured, and two Stromas drawing at once
//! would measure each other.

use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use stroma_ipc::{Action, Event, Input, Reply, Request, Stats, Window};

static TURN: Mutex<()> = Mutex::new(());
thread_local! {
    /// The config the next Stroma of this test starts with.
    static CONFIG: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}
static COUNT: AtomicUsize = AtomicUsize::new(0);

// evdev codes.
const SUPER: u32 = 125;
const LEFT: u32 = 105;

struct Stroma {
    child: Child,
    dir: PathBuf,
    socket: PathBuf,
    display: String,
    clients: Vec<Child>,
    _turn: MutexGuard<'static, ()>,
}

/// A client's lines on stdout, as they come.
struct Client {
    lines: mpsc::Receiver<String>,
    /// Its first configure, as it said it.
    first: String,
}

impl Client {
    /// The first line starting with `start`, waiting at most `within`.
    fn wait_for(&self, start: &str, within: Duration) -> String {
        let until = Instant::now() + within;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(left) {
                Ok(l) if l.starts_with(start) => return l,
                Ok(_) => {}
                Err(_) => panic!("the client never said `{start}`"),
            }
        }
    }

    /// Whether a line said so far starts with `start` (the lines read).
    fn said(&self, start: &str) -> bool {
        self.lines.try_iter().any(|l| l.starts_with(start))
    }
}

impl Stroma {
    fn start() -> Stroma {
        Stroma::start_with(&[])
    }

    /// Started with this config file.
    fn start_config(toml: &str) -> Stroma {
        CONFIG.with(|c| *c.borrow_mut() = Some(toml.to_owned()));
        Stroma::start_with(&[])
    }

    fn start_with(env: &[(&str, &std::ffi::OsStr)]) -> Stroma {
        Stroma::start_full(env, "--headless")
    }

    /// Headless with these screens side by side (`WxH+WxH…`).
    fn start_heads(sizes: &str) -> Stroma {
        Stroma::start_full(&[], &format!("--headless={sizes}"))
    }

    fn start_full(env: &[(&str, &std::ffi::OsStr)], headless: &str) -> Stroma {
        let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("stroma-test-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let log = std::fs::File::create(dir.join("stroma.log")).unwrap();
        // Windows whole, so a pixel is the colour its client drew, unless a
        // test says otherwise (`[window]`).
        let toml = CONFIG.with(|c| c.borrow_mut().take()).unwrap_or_default();
        let toml = if toml.contains("[window]") { toml } else { format!("{toml}\n[window]\nopacity-focused = 1.0\nopacity-unfocused = 1.0\n") };
        // Programs capture and type without asking, unless a test asks
        // about asking.
        let toml = if toml.contains("[permissions]") { toml } else { format!("{toml}\n[permissions]\ncapture = \"allow\"\ninput = \"allow\"\n") };
        std::fs::write(dir.join("config.toml"), toml).unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_stroma"));
        cmd.args([headless, "--config"])
            .arg(dir.join("config.toml"))
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", &dir)
            .env("XDG_RUNTIME_DIR", &dir)
            .env("RUST_LOG", std::env::var("STROMA_TEST_LOG").unwrap_or_else(|_| "warn,stroma=debug".into()))
            .stdout(Stdio::null())
            .stderr(log);
        if let Some(gpu) = std::env::var_os("STROMA_GPU") {
            cmd.env("STROMA_GPU", gpu);
        }
        for (k, v) in env {
            cmd.env(k, v);
        }
        let child = cmd.spawn().expect("stroma started");
        let mut s = Stroma { child, dir, socket: PathBuf::new(), display: String::new(), clients: Vec::new(), _turn: turn };
        let until = Instant::now() + Duration::from_secs(15);
        while s.socket.as_os_str().is_empty() {
            assert!(Instant::now() < until, "no socket; the log:\n{}", s.log());
            assert!(s.child.try_wait().unwrap().is_none(), "Stroma ended; the log:\n{}", s.log());
            for e in std::fs::read_dir(&s.dir).unwrap().flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if let Some(d) = name.strip_prefix("stroma.").and_then(|n| n.strip_suffix(".sock")) {
                    s.display = d.to_owned();
                    s.socket = e.path();
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        s.settle();
        s
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.join("stroma.log")).unwrap_or_default()
    }

    fn ask(&self, request: Request) -> Reply {
        let stream = UnixStream::connect(&self.socket).expect("Stroma listening");
        let mut line = serde_json::to_string(&request).unwrap();
        line.push('\n');
        (&stream).write_all(line.as_bytes()).unwrap();
        let mut back = String::new();
        BufReader::new(&stream).read_line(&mut back).unwrap();
        let answer: Result<Reply, String> = serde_json::from_str(&back).unwrap();
        answer.unwrap_or_else(|e| panic!("{request:?}: {e}"))
    }

    fn act(&self, a: Action) {
        self.ask(Request::Action(a));
    }

    fn input(&self, i: Input) {
        self.ask(Request::Input(i));
    }

    fn key(&self, code: u32, pressed: bool) {
        self.input(Input::Key { code, pressed });
    }

    fn frames(&self) -> u64 {
        match self.ask(Request::Frames) {
            Reply::Frames(n) => n,
            r => panic!("{r:?}"),
        }
    }

    /// What it cost since the last time it was asked.
    fn stats(&self) -> Stats {
        match self.ask(Request::Stats) {
            Reply::Stats(s) => s,
            r => panic!("{r:?}"),
        }
    }

    fn windows(&self) -> Vec<Window> {
        match self.ask(Request::Windows) {
            Reply::Windows(w) => w,
            r => panic!("{r:?}"),
        }
    }

    fn focused(&self) -> Option<u64> {
        self.windows().iter().find(|w| w.focused).map(|w| w.id)
    }

    /// Until no frame has been drawn for a while (a spring may still be
    /// settling): at most five seconds.
    fn settle(&self) {
        let until = Instant::now() + Duration::from_secs(5);
        let mut last = (self.frames(), Instant::now());
        while Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
            let n = self.frames();
            if n != last.0 {
                last = (n, Instant::now());
            } else if last.1.elapsed() > Duration::from_millis(400) {
                return;
            }
        }
        panic!("still drawing after five seconds");
    }

    /// A test client on this Stroma, its lines read as they come.
    fn client(&mut self, args: &[&str]) -> Client {
        let mut child = Command::new(env!("CARGO_BIN_EXE_stroma-test-client"))
            .args(args)
            .env_clear()
            .env("XDG_RUNTIME_DIR", &self.dir)
            .env("WAYLAND_DISPLAY", &self.display)
            .stdout(Stdio::piped())
            .spawn()
            .expect("the test client started");
        let out = child.stdout.take().unwrap();
        let (tx, lines) = mpsc::channel();
        // Read to the end even once nobody listens: a client whose stdout
        // closes dies at its next line, and its window with it.
        std::thread::spawn(move || {
            for l in BufReader::new(out).lines().map_while(Result::ok) {
                let _ = tx.send(l);
            }
        });
        self.clients.push(child);
        let mut c = Client { lines, first: String::new() };
        c.first = c.wait_for("configured", Duration::from_secs(5));
        c
    }

    /// A still client, mapped and settled: its window's id.
    fn window(&mut self) -> u64 {
        let before: Vec<u64> = self.windows().iter().map(|w| w.id).collect();
        self.client(&[]);
        self.settle();
        self.windows().iter().map(|w| w.id).find(|id| !before.contains(id)).expect("a new window")
    }
}

impl Drop for Stroma {
    fn drop(&mut self) {
        for c in &mut self.clients {
            let _ = c.kill();
            let _ = c.wait();
        }
        // Asked to end first, as a session would: it lets go of what it
        // holds outside its folder (Xwayland's display lock and sockets in
        // /tmp). Killed if it does not.
        // SAFETY: kill(2) on our own child's pid.
        unsafe { libc::kill(self.child.id() as i32, libc::SIGTERM) };
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until && self.child.try_wait().ok().flatten().is_none() {
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn rest(s: &Stroma) -> Stats {
    // A second after its last frame the renderer lets its waiting textures
    // go, once (App::watch_rest): rest is what follows.
    std::thread::sleep(Duration::from_millis(1100));
    s.stats();
    std::thread::sleep(Duration::from_secs(1));
    s.stats()
}

#[test]
fn at_rest_nothing_is_drawn_and_nothing_wakes() {
    let s = Stroma::start();
    let r = rest(&s);
    assert_eq!((r.frames, r.wakeups), (0, 0), "{r:?}");
}

#[test]
fn a_still_window_is_drawn_and_left_alone() {
    let mut s = Stroma::start();
    s.window();
    let r = rest(&s);
    assert_eq!((r.frames, r.wakeups), (0, 0), "{r:?}");
}

#[test]
fn a_window_animating_drops_no_frame() {
    let mut s = Stroma::start();
    s.window();
    s.stats();
    let c = s.client(&["--animate", "2"]);
    let animated: u64 = c.wait_for("animated", Duration::from_secs(10))["animated ".len()..].parse().unwrap();
    let r = s.stats();
    // 60 Hz for two seconds is 120: one refresh missed at the edges at most.
    assert!(animated >= 118, "{animated} frames in two seconds; {r:?}");
    assert_eq!(r.late, 0, "{r:?}\n{}", s.log());
    s.settle();
    let r = rest(&s);
    assert_eq!((r.frames, r.wakeups), (0, 0), "after the animation: {r:?}");
}

/// The other side of the tests above: at a refresh no frame can keep, the
/// late frames are counted, so a count of none means something.
#[test]
fn a_frame_too_slow_for_the_refresh_is_counted_late() {
    let mut s = Stroma::start_with(&[("STROMA_HEADLESS_HZ", "5000".as_ref())]);
    s.window();
    s.stats();
    let c = s.client(&["--animate", "0.5"]);
    c.wait_for("animated", Duration::from_secs(10));
    let r = s.stats();
    assert!(r.late > 0, "{r:?}");
}

#[test]
fn stromas_own_motion_drops_no_frame() {
    let mut s = Stroma::start();
    s.window();
    s.window();
    s.stats();
    for _ in 0..4 {
        s.act(Action::MoveColumn(-1));
        std::thread::sleep(Duration::from_millis(120));
        s.act(Action::MoveColumn(1));
        std::thread::sleep(Duration::from_millis(120));
    }
    s.settle();
    let r = s.stats();
    assert!(r.frames > 30, "the columns moved: {r:?}");
    assert_eq!(r.late, 0, "{r:?}\n{}", s.log());
}

#[test]
fn keys_reach_the_binds_and_the_pointer_the_windows() {
    let mut s = Stroma::start();
    let first = s.window();
    let second = s.window();
    assert_eq!(s.focused(), Some(second), "a new window takes the focus");
    // Super+Left: focus-column -1.
    s.key(SUPER, true);
    s.key(LEFT, true);
    s.key(LEFT, false);
    s.key(SUPER, false);
    assert_eq!(s.focused(), Some(first));
    // The focus follows the pointer onto the other window.
    let w = s.windows().into_iter().find(|w| w.id == second).unwrap();
    s.input(Input::Motion { x: w.rect[0] + w.rect[2] / 2.0, y: w.rect[1] + w.rect[3] / 2.0 });
    assert_eq!(s.focused(), Some(second));
}

/// A game's pointer: once its window locks it, every movement of the mouse
/// is told to it as it came and the pointer stays where it is; before, the
/// pointer ran to the monitor's edge and the camera stopped there (Crimson
/// Desert in a Stroma session, 2026-12-01).
#[test]
fn a_locked_pointer_stays_and_tells_each_movement() {
    let mut s = Stroma::start();
    let game = s.client(&["--lock-pointer"]);
    s.settle();
    let w = s.windows()[0].clone();
    let centre = (w.rect[0] + w.rect[2] / 2.0, w.rect[1] + w.rect[3] / 2.0);
    s.input(Input::Motion { x: centre.0, y: centre.1 });
    game.wait_for("pointer locked", Duration::from_secs(5));
    s.input(Input::Relative { dx: 4000.0, dy: -30.0, ux: 2000.0, uy: -15.0 });
    assert_eq!(game.wait_for("relative", Duration::from_secs(5)), "relative 2000 -15");
    s.input(Input::Relative { dx: 5.0, dy: 5.0, ux: 5.0, uy: 5.0 });
    game.wait_for("relative 5 5", Duration::from_secs(5));
    // Locked: the pointer where it was, so no motion told and the window
    // never left (4000 to the right is off the monitor).
    std::thread::sleep(Duration::from_millis(200));
    let rest: Vec<String> = game.lines.try_iter().collect();
    assert!(!rest.iter().any(|l| l.starts_with("motion") || l.starts_with("pointer unlocked")), "a locked pointer moved: {rest:?}");
}

/// Mod+Escape always frees a locked pointer, and a press on the window
/// gives it back: a game holding the pointer can always be left.
#[test]
fn mod_escape_frees_a_locked_pointer_until_the_window_is_pressed() {
    const ESCAPE: u32 = 1;
    const BTN_LEFT: u32 = 272;
    let mut s = Stroma::start();
    let game = s.client(&["--lock-pointer"]);
    s.settle();
    let w = s.windows()[0].clone();
    s.input(Input::Motion { x: w.rect[0] + w.rect[2] / 2.0, y: w.rect[1] + w.rect[3] / 2.0 });
    game.wait_for("pointer locked", Duration::from_secs(5));
    s.key(SUPER, true);
    s.key(ESCAPE, true);
    s.key(ESCAPE, false);
    s.key(SUPER, false);
    game.wait_for("pointer unlocked", Duration::from_secs(5));
    game.wait_for("pointer left", Duration::from_secs(5));
    // Free: the pointer moves over the window, which neither locks it nor
    // hears of it (a game's camera stops turning).
    s.input(Input::Relative { dx: 10.0, dy: 0.0, ux: 10.0, uy: 0.0 });
    s.input(Input::Relative { dx: 10.0, dy: 0.0, ux: 10.0, uy: 0.0 });
    std::thread::sleep(Duration::from_millis(300));
    let heard: Vec<String> = game.lines.try_iter().collect();
    assert!(!heard.iter().any(|l| l.starts_with("motion") || l.starts_with("relative") || l.starts_with("pointer locked")), "a window let go heard the mouse: {heard:?}");
    // A press takes it back: the pointer enters, locks, and the press is
    // the window's.
    s.input(Input::Button { button: BTN_LEFT, pressed: true });
    s.input(Input::Button { button: BTN_LEFT, pressed: false });
    game.wait_for("pointer locked", Duration::from_secs(5));
    game.wait_for("pressed", Duration::from_secs(5));
}

/// Each picture drawn is told presented (wp-presentation): with the
/// monitor's refresh and a sequence that counts up. Xwayland, Mesa's
/// present-wait (DXVK, vkd3d) and video players time frames by it.
#[test]
fn a_picture_drawn_is_told_presented() {
    let mut s = Stroma::start();
    let c = s.client(&["--presentation", "--animate", "0.5"]);
    let first = c.wait_for("presented", Duration::from_secs(5));
    let words: Vec<u64> = first.split_whitespace().skip(1).map(|w| w.parse().unwrap()).collect();
    // 60 Hz headless: 16.67 ms.
    assert!((16_000_000..17_000_000).contains(&words[1]), "refresh {} ns", words[1]);
    let later = c.wait_for("presented", Duration::from_secs(5));
    let seq: u64 = later.split_whitespace().nth(1).unwrap().parse().unwrap();
    assert!(seq > words[0], "sequence {seq} after {}", words[0]);
}

/// Mesa's FIFO present mode through wp-fifo and wp-commit-timing (vkcube
/// asks for both): each frame waits on the last one's barrier and its own
/// time, and none waits for ever: vkcube keeps the monitor's 60 frames a
/// second.
#[test]
fn vkcube_keeps_its_pace_through_fifo_and_commit_timers() {
    let found = std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("vkcube").is_file()));
    if !found {
        return;
    }
    let s = Stroma::start();
    // Its protocol log to a file: a pipe nobody reads till the end fills
    // and stops vkcube in the middle of a line.
    let log_path = s.dir.join("vkcube.log");
    let mut cube = Command::new("vkcube")
        .args(["--wsi", "wayland"])
        .env_clear()
        .env("XDG_RUNTIME_DIR", &s.dir)
        .env("WAYLAND_DISPLAY", &s.display)
        .env("WAYLAND_DEBUG", "client")
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&log_path).expect("a log"))
        .spawn()
        .expect("vkcube started");
    std::thread::sleep(Duration::from_secs(1));
    let before = s.frames();
    std::thread::sleep(Duration::from_secs(2));
    let drawn = s.frames() - before;
    // Killed by its own handle: vkcube spins once its compositor is gone.
    let _ = cube.kill();
    let _ = cube.wait();
    let log = std::fs::read_to_string(&log_path).unwrap_or_default();
    assert!(log.contains("wp_fifo_v1") && log.contains("set_timestamp"), "vkcube asked for neither FIFO nor commit timers");
    let tail: Vec<&str> = log.lines().rev().take(25).collect();
    assert!((100..=130).contains(&drawn), "{drawn} frames in two seconds; vkcube's last lines: {tail:#?}");
}

/// A layer surface over the windows that asks for the keyboard after it
/// is shown (`on_demand`, as Bioma's launcher does when its field takes the
/// keys) gets it without being pressed, and gives it back when a window is
/// pressed. Stroma once gave a layer surface the keys only when pressed: a
/// launcher opened from a key could not be typed into (2026-12-01).
#[test]
fn a_layer_surface_asking_for_the_keys_gets_them() {
    const BTN_LEFT: u32 = 272;
    let mut s = Stroma::start();
    s.window();
    let bar = s.client(&["--bar", "40", "--zone", "0", "--keys", "on_demand"]);
    bar.wait_for("keys", Duration::from_secs(5));
    s.input(Input::Motion { x: 500.0, y: 500.0 });
    s.input(Input::Button { button: BTN_LEFT, pressed: true });
    s.input(Input::Button { button: BTN_LEFT, pressed: false });
    bar.wait_for("keys gone", Duration::from_secs(5));
}

/// `exclusive` keeps the keys while it says so: a new window does not take
/// them.
#[test]
fn an_exclusive_layer_surface_keeps_the_keys() {
    let mut s = Stroma::start();
    let bar = s.client(&["--bar", "40", "--zone", "0", "--keys", "exclusive"]);
    bar.wait_for("keys", Duration::from_secs(5));
    s.window();
    s.settle();
    assert!(!bar.said("keys gone"), "an exclusive layer surface lost the keys to a window");
}

/// A fullscreen window covers the top layer, so a top surface keeping the
/// keys (`exclusive`, as Bioma's membrane does while a cell is open) gives
/// them to it, and has them back when the window leaves fullscreen. Stroma
/// once left them under the game: no key reached anything, and the hidden
/// cell could not be closed by a press (Akusen, GW2, 2026-12-09).
#[test]
fn a_fullscreen_window_takes_the_keys_from_a_top_surface_it_covers() {
    let mut s = Stroma::start();
    let bar = s.client(&["--bar", "40", "--zone", "0", "--keys", "exclusive"]);
    bar.wait_for("keys", Duration::from_secs(5));
    let game = s.client(&["--fullscreen", "--colour", "c06040"]);
    game.wait_for("keys", Duration::from_secs(5));
    bar.wait_for("keys gone", Duration::from_secs(5));
    s.act(Action::ToggleFullscreen);
    s.settle();
    assert!(s.windows().iter().all(|w| !w.fullscreen), "fullscreen left");
    game.wait_for("keys gone", Duration::from_secs(5));
    assert_eq!(bar.wait_for("keys", Duration::from_secs(5)), "keys", "the bar has them back");
}

/// A press on a layer surface over a window is the layer surface's: Stroma
/// once found none (their size was Smithay's renderer state, 0×0 under
/// Stroma), so the pointer went through Bioma to the window under it.
#[test]
fn the_pointer_reaches_a_bar_over_a_window() {
    const BTN_LEFT: u32 = 272;
    let mut s = Stroma::start();
    s.window();
    let bar = s.client(&["--bar", "40", "--zone", "0"]);
    s.settle();
    s.input(Input::Motion { x: 500.0, y: 20.0 });
    s.input(Input::Button { button: BTN_LEFT, pressed: true });
    s.input(Input::Button { button: BTN_LEFT, pressed: false });
    bar.wait_for("pressed", Duration::from_secs(5));
}

/// Mod held (and Shift), a press on a layer surface over a window is still
/// the layer surface's: the window under it is neither selected, moved nor
/// resized. Bioma's rectangle for a screenshot, asked for with Mod+Shift+S
/// and drawn before the keys were let go, selected the window under the
/// veil and never started (a tester, 2026-12-25).
#[test]
fn mod_and_a_press_over_a_window_reach_the_layer_surface() {
    const SHIFT: u32 = 42;
    for (button, shift) in [(272, true), (272, false), (273, false)] {
        let mut s = Stroma::start();
        let id = s.window();
        let bar = s.client(&["--bar", "40", "--zone", "0"]);
        s.settle();
        s.input(Input::Motion { x: 500.0, y: 20.0 });
        s.key(SUPER, true);
        if shift {
            s.key(SHIFT, true);
        }
        s.input(Input::Button { button, pressed: true });
        s.input(Input::Button { button, pressed: false });
        if shift {
            s.key(SHIFT, false);
        }
        s.key(SUPER, false);
        s.settle();
        assert!(s.windows().iter().all(|w| w.id != id || !w.selected), "button {button}, shift {shift}: the window was selected\n{}", s.log());
        bar.wait_for("pressed", Duration::from_secs(5));
    }
}

#[test]
fn undo_walks_a_move_back() {
    let mut s = Stroma::start();
    let first = s.window();
    let second = s.window();
    let order = |s: &Stroma| {
        let mut w = s.windows();
        w.sort_by(|a, b| a.rect[0].total_cmp(&b.rect[0]));
        w.iter().map(|w| w.id).collect::<Vec<_>>()
    };
    assert_eq!(order(&s), [first, second]);
    s.act(Action::MoveColumn(-1));
    assert_eq!(order(&s), [second, first]);
    s.act(Action::Undo);
    assert_eq!(order(&s), [first, second]);
}

#[test]
fn a_recording_replays_to_the_same_place() {
    let recording = std::env::temp_dir().join(format!("stroma-test-{}-recording.jsonl", std::process::id()));
    let focus_after = |s: &mut Stroma, replay: Option<&Path>| {
        let first = s.window();
        let second = s.window();
        match replay {
            None => {
                s.key(SUPER, true);
                s.key(LEFT, true);
                s.key(LEFT, false);
                s.key(SUPER, false);
            }
            Some(file) => {
                let status = Command::new(env!("CARGO_BIN_EXE_stroma"))
                    .args(["msg", "replay"])
                    .arg(file)
                    .env("STROMA_SOCKET", &s.socket)
                    .stdout(Stdio::null())
                    .status()
                    .unwrap();
                assert!(status.success());
            }
        }
        (first, second, s.focused())
    };
    let recorded = {
        let mut s = Stroma::start_with(&[("STROMA_RECORD", recording.as_os_str())]);
        focus_after(&mut s, None)
    };
    let lines = std::fs::read_to_string(&recording).unwrap();
    assert_eq!(lines.lines().count(), 4, "four keys recorded:\n{lines}");
    let replayed = {
        let mut s = Stroma::start();
        focus_after(&mut s, Some(&recording))
    };
    let _ = std::fs::remove_file(&recording);
    assert_eq!(recorded, replayed);
    assert_eq!(replayed.2, Some(replayed.0), "the focus went left");
}

#[test]
fn a_window_closes_and_stroma_quits_cleanly() {
    let mut s = Stroma::start();
    s.window();
    let c = s.client(&[]);
    s.settle();
    s.act(Action::CloseWindow(None));
    c.wait_for("closed", Duration::from_secs(5));
    let until = Instant::now() + Duration::from_secs(5);
    while s.windows().len() != 1 {
        assert!(Instant::now() < until, "the window never went");
        std::thread::sleep(Duration::from_millis(20));
    }
    s.act(Action::Quit);
    let until = Instant::now() + Duration::from_secs(5);
    let status = loop {
        if let Some(st) = s.child.try_wait().unwrap() {
            break st;
        }
        assert!(Instant::now() < until, "Stroma did not quit");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(status.success(), "{status}\n{}", s.log());
    assert!(!s.socket.exists(), "the socket is taken away");
}

impl Stroma {
    /// The event stream, its lines parsed as they come.
    fn events(&self) -> mpsc::Receiver<Event> {
        let stream = UnixStream::connect(&self.socket).unwrap();
        (&stream).write_all(b"\"event-stream\"\n").unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut lines = BufReader::new(stream).lines();
            assert_eq!(lines.next().unwrap().unwrap(), r#"{"Ok":"done"}"#);
            for l in lines.map_while(Result::ok) {
                if tx.send(serde_json::from_str::<Event>(&l).unwrap()).is_err() {
                    break;
                }
            }
        });
        rx
    }
}

/// The latest of each kind of event, as a reader of the stream knows it.
#[derive(Default)]
struct Seen {
    rooms: Vec<stroma_ipc::Room>,
    windows: Vec<Window>,
    focus: Option<u64>,
    keyboard: Option<stroma_ipc::Keyboard>,
    gap: Option<f64>,
    permissions: Vec<stroma_ipc::PermissionAsk>,
    picking: Option<stroma_ipc::PickAsk>,
    zoom: Vec<stroma_ipc::Zoomed>,
    config: Option<stroma_ipc::ConfigRead>,
    combos: Vec<Vec<String>>,
    frames: Vec<stroma_ipc::WindowFrames>,
}

impl Seen {
    /// Events taken in until `ok` holds, within two seconds.
    #[track_caller]
    fn until(&mut self, events: &mpsc::Receiver<Event>, what: &str, ok: impl Fn(&Seen) -> bool) {
        let until = Instant::now() + Duration::from_secs(2);
        while !ok(self) {
            match events.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(Event::Rooms(r)) => self.rooms = r,
                Ok(Event::Windows(w)) => self.windows = w,
                Ok(Event::Focus(f)) => self.focus = f,
                Ok(Event::Keyboard(k)) => self.keyboard = Some(k),
                Ok(Event::Layout { gap }) => self.gap = Some(gap),
                Ok(Event::Permissions(p)) => self.permissions = p,
                Ok(Event::Picking(p)) => self.picking = p,
                Ok(Event::Zoom(z)) => self.zoom = z,
                Ok(Event::Config(c)) => self.config = Some(c),
                Ok(Event::Combo(c)) => self.combos.push(c.keys),
                Ok(Event::WindowFrames(f)) => self.frames.push(f),
                Ok(Event::PointerHalo(_)) => {}
                Err(_) => panic!("never {what}: rooms {:?}, windows {:?}, focus {:?}", self.rooms, self.windows, self.focus),
            }
        }
    }
}

#[test]
fn the_event_stream_tells_rooms_windows_and_focus_as_they_change() {
    let mut s = Stroma::start();
    let events = s.events();
    let mut seen = Seen::default();
    // Everything first: one empty room, shown, no window, the keyboard.
    seen.until(&events, "everything", |s| !s.rooms.is_empty() && s.keyboard.is_some());
    assert_eq!(seen.rooms.len(), 1);
    assert!(seen.rooms[0].shown && seen.rooms[0].focused && seen.rooms[0].vacant);
    assert!(seen.windows.is_empty() && seen.focus.is_none());
    assert!(!seen.keyboard.as_ref().unwrap().layouts.is_empty());
    seen.until(&events, "the gap", |s| s.gap.is_some());
    assert_eq!(seen.gap, Some(12.0), "the layout's gap, for a shell to line up with");
    // A window opens: told with its program, focused, its room taken and a
    // new empty one after it.
    let first = s.window();
    seen.until(&events, "the window", |s| s.windows.len() == 1 && s.focus == Some(first) && s.rooms.len() == 2);
    let w = &seen.windows[0];
    assert_eq!((w.id, w.app_id.as_deref(), w.column, w.row), (first, Some("stroma.test"), 1, 1));
    assert_eq!(w.pid, Some(s.clients[0].id() as i32));
    assert!(!seen.rooms[0].vacant && seen.rooms[1].vacant);
    assert_eq!(seen.rooms[0].focused_window, Some(first));
    // By ids: a window sent away, the first room shown, the other window
    // focused and its room shown with it.
    let second = s.window();
    s.act(Action::SendToRoom(1));
    let room = |id: u64| s.windows().into_iter().find(|w| w.id == id).unwrap().room;
    let (home, away) = (room(first), room(second));
    assert_ne!(home, away);
    s.act(Action::ShowRoom(home));
    seen.until(&events, "the first room shown", |s| s.focus == Some(first) && s.rooms.iter().any(|r| r.id == home && r.shown));
    s.act(Action::FocusWindow(second));
    seen.until(&events, "the second window focused", |s| s.focus == Some(second) && s.rooms.iter().any(|r| r.id == away && r.shown));
    // And at rest it says nothing.
    s.settle();
    while events.try_recv().is_ok() {}
    std::thread::sleep(Duration::from_millis(500));
    assert!(events.try_recv().is_err(), "an event at rest");
}

#[test]
fn windows_keep_out_of_a_bars_exclusive_zone() {
    let mut s = Stroma::start();
    let w = s.window();
    let before = s.windows().into_iter().find(|x| x.id == w).unwrap().place;
    s.client(&["--bar", "40"]);
    s.settle();
    let after = s.windows().into_iter().find(|x| x.id == w).unwrap().place;
    assert_eq!(after[1], before[1] + 40.0, "moved down by the bar: {before:?} → {after:?}");
    assert_eq!(after[3], before[3] - 40.0, "and shorter by it");
    // The bar gone, the room is whole again.
    let bar = s.clients.pop().unwrap();
    drop(Killed(bar));
    s.settle();
    let again = s.windows().into_iter().find(|x| x.id == w).unwrap().place;
    assert_eq!(again, before);
}

/// A child killed and reaped when dropped.
struct Killed(Child);
impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn a_popup_past_the_screens_edge_is_flipped_and_drawn() {
    let mut s = Stroma::start();
    s.window();
    let c = s.client(&["--popup", "300", "200"]);
    let line = c.wait_for("popup ", Duration::from_secs(5));
    let n: Vec<f64> = line.split_whitespace().skip(1).map(|v| v.parse().unwrap()).collect();
    s.settle();
    let win = s.windows().into_iter().find(|w| w.focused).unwrap();
    let (x, y) = (win.place[0] + n[0], win.place[1] + n[1]);
    // Anchored at the window's right edge it would end past the screen's;
    // flipped, it grows leftwards from there instead.
    assert_eq!((n[2], n[3]), (300.0, 200.0));
    assert!(x + n[2] <= 1920.0, "kept on the screen: {line}, window at {:?}", win.place);
    assert!(n[0] < win.place[2] - 1.0, "flipped to the left of its anchor: {line}");
    // Drawn where it was placed, over its window.
    let shot = s.dir.join("shot.png");
    s.ask(Request::Screenshot(shot.to_string_lossy().into_owned()));
    let img = image::open(&shot).unwrap().to_rgba8();
    let px = img.get_pixel((x + 150.0) as u32, (y + 100.0) as u32).0;
    assert_eq!(&px[..3], &[0x40, 0xc0, 0x40], "the popup's green at its centre");
}

#[test]
fn a_grabbing_popup_closes_on_a_press_elsewhere() {
    const BTN_LEFT: u32 = 272;
    let mut s = Stroma::start();
    let first = s.window();
    let c = s.client(&["--popup", "200", "150", "--grab"]);
    s.settle();
    let centre = |s: &Stroma, id: Option<u64>| {
        let w = s.windows().into_iter().find(|w| id.map_or(w.focused, |id| w.id == id)).unwrap();
        (w.place[0] + w.place[2] / 2.0, w.place[1] + w.place[3] / 2.0)
    };
    let click = |s: &Stroma, (x, y): (f64, f64)| {
        s.input(Input::Motion { x, y });
        s.input(Input::Button { button: BTN_LEFT, pressed: true });
        s.input(Input::Button { button: BTN_LEFT, pressed: false });
    };
    click(&s, centre(&s, None));
    c.wait_for("pressed", Duration::from_secs(2));
    c.wait_for("popup ", Duration::from_secs(2));
    s.settle();
    // A press on the other window: the grab ends, the popup is dismissed.
    click(&s, centre(&s, Some(first)));
    c.wait_for("popup done", Duration::from_secs(2));
}

/// wl-copy and wl-paste (wl-clipboard) through Stroma: the clipboard
/// managers' protocol (data-control), no window needed. Skipped without
/// wl-clipboard installed.
#[test]
fn the_clipboard_carries_between_programs() {
    if Command::new("wl-copy").arg("--version").output().is_err() {
        eprintln!("no wl-clipboard: skipped");
        return;
    }
    let s = Stroma::start();
    let env = |c: &mut Command| {
        c.env_clear().env("XDG_RUNTIME_DIR", &s.dir).env("WAYLAND_DISPLAY", &s.display).env("PATH", std::env::var_os("PATH").unwrap_or_default());
    };
    let mut copy = Command::new("wl-copy");
    env(&mut copy);
    let copier = Killed(copy.args(["--foreground", "a cell of Stroma"]).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap());
    let until = Instant::now() + Duration::from_secs(5);
    let pasted = loop {
        let mut paste = Command::new("wl-paste");
        env(&mut paste);
        let out = paste.arg("--no-newline").output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        if text == "a cell of Stroma" || Instant::now() > until {
            break (text, String::from_utf8_lossy(&out.stderr).into_owned());
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    drop(copier);
    assert_eq!(pasted.0, "a cell of Stroma", "wl-paste said: {}", pasted.1);
}

impl Stroma {
    /// The screen's pixel at a point, drawn again now.
    fn pixel(&self, x: f64, y: f64) -> [u8; 3] {
        let shot = self.dir.join("pixel.png");
        self.ask(Request::Screenshot(shot.to_string_lossy().into_owned()));
        let px = image::open(&shot).unwrap().to_rgba8().get_pixel(x as u32, y as u32).0;
        [px[0], px[1], px[2]]
    }
}

#[test]
fn locked_nothing_of_the_session_shows_or_hears() {
    const ORANGE: [u8; 3] = [0xc0, 0x60, 0x40];
    const BLUE: [u8; 3] = [0x40, 0x80, 0xc0];
    let mut s = Stroma::start();
    s.client(&["--colour", "c06040"]);
    s.settle();
    let first = s.windows()[0].id;
    s.client(&["--colour", "c06040"]);
    s.settle();
    let w = s.windows().into_iter().find(|w| w.id == first).unwrap();
    let (x, y) = (w.place[0] + 100.0, w.place[1] + 100.0);
    assert_eq!(s.pixel(x, y), ORANGE);
    let focused = s.focused();

    let lock = s.client(&["--lock"]);
    lock.wait_for("locked", Duration::from_secs(5));
    s.settle();
    assert_eq!(s.pixel(x, y), BLUE, "the lock surface, not the window");
    // No bind runs: Super+Left leaves the focus where it was.
    s.key(SUPER, true);
    s.key(LEFT, true);
    s.key(LEFT, false);
    s.key(SUPER, false);
    assert_eq!(s.focused(), focused);
    // The lock surface has the pointer: a press there unlocks.
    s.input(Input::Motion { x, y });
    s.input(Input::Button { button: 272, pressed: true });
    lock.wait_for("unlocked", Duration::from_secs(2));
    s.input(Input::Button { button: 272, pressed: false });
    s.settle();
    assert_eq!(s.pixel(x, y), ORANGE, "the session back");

    // A lock whose program dies stays locked: black, nothing shown.
    let lock = s.client(&["--lock"]);
    lock.wait_for("locked", Duration::from_secs(5));
    drop(Killed(s.clients.pop().unwrap()));
    std::thread::sleep(Duration::from_millis(300));
    s.settle();
    assert_eq!(s.pixel(x, y), [0, 0, 0], "still locked");
    // Another lock program takes over, and unlocks.
    let lock = s.client(&["--lock"]);
    lock.wait_for("locked", Duration::from_secs(5));
    s.settle();
    s.input(Input::Motion { x: x + 1.0, y });
    s.input(Input::Button { button: 272, pressed: true });
    lock.wait_for("unlocked", Duration::from_secs(2));
    s.input(Input::Button { button: 272, pressed: false });
    s.settle();
    assert_eq!(s.pixel(x, y), ORANGE, "the session back after a new lock");
}

/// Locked while the monitors are off: told so at once, for they show
/// nothing. Waiting for a frame none would draw, the lock was never told it
/// had taken: Bioma's guard ended it after five seconds, and the monitors
/// woke on black and the pointer (Akusen's laptop, 2026-12-15).
#[test]
fn locked_with_the_monitors_off_is_locked() {
    const ORANGE: [u8; 3] = [0xc0, 0x60, 0x40];
    const BLUE: [u8; 3] = [0x40, 0x80, 0xc0];
    let mut s = Stroma::start();
    s.client(&["--colour", "c06040"]);
    s.settle();
    let w = s.windows()[0].clone();
    let (x, y) = (w.place[0] + 100.0, w.place[1] + 100.0);
    assert_eq!(s.pixel(x, y), ORANGE);
    s.act(Action::PowerMonitors(false));
    let lock = s.client(&["--lock"]);
    lock.wait_for("locked", Duration::from_secs(5));
    // Woken by the pointer: the lock's picture, not black, and it answers.
    s.input(Input::Motion { x, y });
    s.settle();
    assert_eq!(s.pixel(x, y), BLUE, "the lock surface once the monitors are on");
    s.input(Input::Button { button: 272, pressed: true });
    lock.wait_for("unlocked", Duration::from_secs(2));
    s.input(Input::Button { button: 272, pressed: false });
    s.settle();
    assert_eq!(s.pixel(x, y), ORANGE, "the session back");
}

#[test]
fn a_blur_region_frosts_what_is_under_it() {
    const ORANGE: [u8; 3] = [0xc0, 0x60, 0x40];
    let mut s = Stroma::start();
    s.client(&["--colour", "c06040"]);
    s.settle();
    s.client(&["--colour", "4080c0"]);
    s.settle();
    // Next to the edge between the two windows, under where the bar goes.
    let left = s.windows().into_iter().min_by(|a, b| a.place[0].total_cmp(&b.place[0])).unwrap();
    let (x, y) = (left.place[0] + left.place[2] - 4.0, 40.0);
    assert_eq!(s.pixel(x, y), ORANGE);
    // A clear bar over the windows: nothing changes.
    s.client(&["--bar", "80", "--zone", "0", "--clear"]);
    s.settle();
    assert_eq!(s.pixel(x, y), ORANGE, "a clear bar without blur");
    drop(Killed(s.clients.pop().unwrap()));
    s.settle();
    // Blurred: the orange runs into the gap and the blue beside it.
    s.client(&["--bar", "80", "--zone", "0", "--clear", "--blur"]);
    s.settle();
    let frosted = s.pixel(x, y);
    assert_ne!(frosted, ORANGE, "frosted under the bar");
    assert!(frosted[2] > ORANGE[2], "the blue beside comes through: {frosted:?}");
    // Below the bar, the window as it is.
    assert_eq!(s.pixel(x, 200.0), ORANGE);
}

/// grim through Stroma (wlr-screencopy): the whole screen, and a region.
/// Skipped without grim installed.
#[test]
fn grim_captures_the_screen_and_a_region() {
    if Command::new("grim").arg("-h").output().is_err() {
        eprintln!("no grim: skipped");
        return;
    }
    let mut s = Stroma::start();
    s.client(&["--colour", "c06040"]);
    s.settle();
    let w = s.windows()[0].place;
    let grim = |args: &[&str], out: &Path| {
        let o = Command::new("grim")
            .args(args)
            .arg(out)
            .env_clear()
            .env("XDG_RUNTIME_DIR", &s.dir)
            .env("WAYLAND_DISPLAY", &s.display)
            .output()
            .unwrap();
        assert!(o.status.success(), "grim: {}", String::from_utf8_lossy(&o.stderr));
        image::open(out).unwrap().to_rgb8()
    };
    let whole = grim(&[], &s.dir.join("grim.png"));
    assert_eq!(whole.dimensions(), (1920, 1080));
    assert_eq!(whole.get_pixel((w[0] + 50.0) as u32, (w[1] + 50.0) as u32).0, [0xc0, 0x60, 0x40]);
    let g = format!("{},{} 40x30", w[0] + 10.0, w[1] + 10.0);
    let part = grim(&["-g", &g], &s.dir.join("part.png"));
    assert_eq!(part.dimensions(), (40, 30));
    assert_eq!(part.get_pixel(20, 15).0, [0xc0, 0x60, 0x40]);
}

/// wl-screenrec through Stroma: it takes only a dmabuf (wlr-screencopy
/// version 3), which the screen is drawn into on the GPU. A frame of the
/// recording shows the window. Skipped without wl-screenrec or ffmpeg.
#[test]
fn wl_screenrec_records_the_screen_through_a_dmabuf() {
    let has = |c: &str| Command::new(c).arg("-h").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok();
    if !has("wl-screenrec") || !has("ffmpeg") {
        eprintln!("no wl-screenrec or ffmpeg: skipped");
        return;
    }
    let mut s = Stroma::start();
    s.client(&["--colour", "c06040"]);
    s.settle();
    let w = s.windows()[0].place;
    let video = s.dir.join("recording.mp4");
    let rec = Command::new("wl-screenrec")
        .arg("--no-cursor")
        .arg("--filename")
        .arg(&video)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("XDG_RUNTIME_DIR", &s.dir)
        .env("WAYLAND_DISPLAY", &s.display)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_secs(2));
    // SIGINT is how a recording ends, its file finished.
    Command::new("kill").args(["-INT", &rec.id().to_string()]).status().unwrap();
    let out = rec.wait_with_output().unwrap();
    assert!(out.status.success(), "wl-screenrec ({:?}): {}", out.status, String::from_utf8_lossy(&out.stderr));
    let frame = s.dir.join("frame.png");
    let o = Command::new("ffmpeg")
        .args(["-loglevel", "error", "-y", "-sseof", "-0.5", "-i"])
        .arg(&video)
        .args(["-frames:v", "1"])
        .arg(&frame)
        .output()
        .unwrap();
    assert!(o.status.success(), "ffmpeg: {}", String::from_utf8_lossy(&o.stderr));
    let picture = image::open(&frame).unwrap().to_rgb8();
    assert_eq!(picture.dimensions(), (1920, 1080));
    // H.264 is lossy: the window's colour, near enough.
    let p = picture.get_pixel((w[0] + 50.0) as u32, (w[1] + 50.0) as u32).0;
    let near = |a: u8, e: u8| (i16::from(a) - i16::from(e)).abs() <= 10;
    assert!(near(p[0], 0xc0) && near(p[1], 0x60) && near(p[2], 0x40), "the window in the recording: {p:?}");
}

#[test]
fn gamma_ramps_tint_the_screen_while_their_client_lives() {
    let mut s = Stroma::start();
    s.client(&["--colour", "c06040"]);
    s.settle();
    let w = s.windows()[0].place;
    let (x, y) = (w[0] + 50.0, w[1] + 50.0);
    assert_eq!(s.pixel(x, y), [0xc0, 0x60, 0x40]);
    let night = s.client(&["--bar", "10", "--zone", "0", "--gamma", "1", "0.5", "0.25"]);
    night.wait_for("gamma", Duration::from_secs(5));
    s.settle();
    let [r, g, b] = s.pixel(x, y);
    let near = |a: u8, e: f32| (f32::from(a) - e).abs() <= 2.0;
    assert!(near(r, 192.0) && near(g, 48.0) && near(b, 16.0), "warmer: {:?}", [r, g, b]);
    // The monitor's, not the picture's: a screenshot is without them.
    let shot = s.dir.join("night.png");
    match Command::new("grim").arg(&shot).env_clear().env("XDG_RUNTIME_DIR", &s.dir).env("WAYLAND_DISPLAY", &s.display).status() {
        Ok(done) => {
            assert!(done.success());
            let px = image::open(&shot).unwrap().to_rgb8().get_pixel(x as u32, y as u32).0;
            assert_eq!(px, [0xc0, 0x60, 0x40], "a screenshot in the monitor's ramps");
        }
        Err(_) => eprintln!("no grim: the screenshot skipped"),
    }
    drop(Killed(s.clients.pop().unwrap()));
    std::thread::sleep(Duration::from_millis(200));
    s.settle();
    assert_eq!(s.pixel(x, y), [0xc0, 0x60, 0x40], "the ramps gone with their client");
}

/// A program asks for each monitor's ramps by itself, as the protocol has
/// it: every one of them is given, and one monitor's change it alone.
#[test]
fn each_monitor_has_its_own_ramps() {
    let mut s = Stroma::start_heads("800x600+800x600");
    s.settle();
    let names: Vec<String> = s.monitors().into_iter().map(|m| m.name).collect();
    let before = [0, 1].map(|i| s.pixel_of(&names[i], 400.0, 300.0));
    let near = |a: [u8; 3], of: [u8; 3], gains: [f32; 3]| (0..3).all(|c| (f32::from(a[c]) - f32::from(of[c]) * gains[c]).abs() <= 2.0);
    let first = s.client(&["--bar", "10", "--zone", "0", "--gamma", "1", "0.5", "0.25"]);
    first.wait_for("gamma", Duration::from_secs(5));
    let second = s.client(&["--bar", "10", "--zone", "0", "--gamma", "0.25", "0.5", "1", "--gamma-monitor", "1"]);
    second.wait_for("gamma", Duration::from_secs(5));
    s.settle();
    let both = |s: &Stroma, said: &str| {
        assert!(near(s.pixel_of(&names[0], 400.0, 300.0), before[0], [1.0, 0.5, 0.25]), "{said}, the first");
        assert!(near(s.pixel_of(&names[1], 400.0, 300.0), before[1], [0.25, 0.5, 1.0]), "{said}, the second");
    };
    both(&s, "each its own");
    // One held is not another program's to change.
    let late = s.client(&["--bar", "10", "--zone", "0", "--gamma", "1", "1", "1"]);
    late.wait_for("gamma", Duration::from_secs(5));
    s.settle();
    both(&s, "still");
}

#[test]
fn a_virtual_pointer_moves_the_focus() {
    let mut s = Stroma::start();
    let first = s.window();
    let second = s.window();
    assert_eq!(s.focused(), Some(second));
    let w = s.windows().into_iter().find(|w| w.id == first).unwrap().place;
    let (x, y) = ((w[0] + w[2] / 2.0) as u32, (w[1] + w[3] / 2.0) as u32);
    let c = s.client(&["--bar", "10", "--zone", "0", "--clear", "--point", &x.to_string(), &y.to_string()]);
    c.wait_for("pointed", Duration::from_secs(5));
    let until = Instant::now() + Duration::from_secs(2);
    while s.focused() != Some(first) {
        assert!(Instant::now() < until, "the focus never followed the virtual pointer");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A lock screen animates (Bioma's dissolves the desktop, then breathes):
/// its surface is told when to draw, as windows are.
#[test]
fn a_lock_surface_gets_its_frames() {
    let mut s = Stroma::start();
    let c = s.client(&["--lock", "--animate", "1"]);
    c.wait_for("locked", Duration::from_secs(5));
    let n: u64 = c.wait_for("animated", Duration::from_secs(5))["animated ".len()..].parse().unwrap();
    assert!(n >= 55, "{n} frames in a second");
}

#[test]
fn a_config_saved_is_read_again_by_itself() {
    const J: u32 = 36;
    let mut s = Stroma::start();
    let first = s.window();
    let second = s.window();
    let super_j = |s: &Stroma| {
        s.key(SUPER, true);
        s.key(J, true);
        s.key(J, false);
        s.key(SUPER, false);
    };
    super_j(&s);
    assert_eq!(s.focused(), Some(second), "Super+J is nothing yet");
    // Written as an editor would: a new file renamed over the old.
    let tmp = s.dir.join("config.toml.new");
    std::fs::write(&tmp, "[keybinds]\n\"Mod+J\" = \"focus-column -1\"\n").unwrap();
    std::fs::rename(&tmp, s.dir.join("config.toml")).unwrap();
    let until = Instant::now() + Duration::from_secs(3);
    loop {
        super_j(&s);
        if s.focused() == Some(first) {
            break;
        }
        assert!(Instant::now() < until, "the new bind never came:\n{}", s.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    // A broken file changes nothing: the last good config stays.
    std::fs::write(s.dir.join("config.toml"), "[keybinds\n").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    s.act(Action::FocusWindow(second));
    super_j(&s);
    assert_eq!(s.focused(), Some(first), "the bind still there");
}

/// grim's image of the screen, with the pointer or without.
fn grim_shot(s: &Stroma, cursor: bool) -> image::RgbImage {
    let out = s.dir.join(if cursor { "c.png" } else { "n.png" });
    let mut c = Command::new("grim");
    if cursor {
        c.arg("-c");
    }
    let o = c.arg(&out).env_clear().env("XDG_RUNTIME_DIR", &s.dir).env("WAYLAND_DISPLAY", &s.display).output().unwrap();
    assert!(o.status.success(), "grim: {}", String::from_utf8_lossy(&o.stderr));
    image::open(&out).unwrap().to_rgb8()
}

/// How many pixels of the square around a point differ between two shots.
fn differing(a: &image::RgbImage, b: &image::RgbImage, (x, y): (u32, u32)) -> usize {
    let mut n = 0;
    for dy in 0..24 {
        for dx in 0..24 {
            if a.get_pixel(x + dx, y + dy) != b.get_pixel(x + dx, y + dy) {
                n += 1;
            }
        }
    }
    n
}

#[test]
fn the_pointer_is_drawn_and_follows_a_keyboard_focus() {
    if Command::new("grim").arg("-h").output().is_err() || !Path::new("/usr/share/icons/Adwaita/cursors").exists() {
        eprintln!("no grim or no Adwaita cursors: skipped");
        return;
    }
    let mut s = Stroma::start_with(&[("XCURSOR_THEME", "Adwaita".as_ref()), ("XCURSOR_SIZE", "24".as_ref())]);
    let first = s.window();
    let _second = s.window();
    // Over the second window: drawn where the pointer is, in a capture
    // that asks for it only.
    s.input(Input::Motion { x: 1500.0, y: 500.0 });
    s.settle();
    let (with, without) = (grim_shot(&s, true), grim_shot(&s, false));
    assert!(differing(&with, &without, (1500, 500)) > 20, "the arrow at the pointer");
    assert_eq!(differing(&with, &without, (700, 500)), 0, "nothing elsewhere");
    // Super+Left focuses the first window: the pointer goes to its middle.
    s.key(SUPER, true);
    s.key(LEFT, true);
    s.key(LEFT, false);
    s.key(SUPER, false);
    assert_eq!(s.focused(), Some(first));
    s.settle();
    let w = s.windows().into_iter().find(|w| w.id == first).unwrap().place;
    let middle = ((w[0] + w[2] / 2.0) as u32, (w[1] + w[3] / 2.0) as u32);
    let (with, without) = (grim_shot(&s, true), grim_shot(&s, false));
    assert!(differing(&with, &without, middle) > 20, "the arrow warped to the focused window");
    assert_eq!(differing(&with, &without, (1500, 500)), 0, "and gone from where it was");
}

/// A theme's colours drawn as they are: a cursor of pure red in the file
/// (an ARGB word) is red on the screen, not blue (XCursor's bytes are B,
/// G, R, A; read as R, G, B, A, Bioma's coloured cursors came out wrong).
#[test]
fn a_cursor_theme_is_drawn_in_its_own_colours() {
    let icons = std::env::temp_dir().join(format!("stroma-red-cursor-{}", std::process::id()));
    let dir = icons.join("stroma-red").join("cursors");
    std::fs::create_dir_all(&dir).unwrap();
    let (w, h) = (24u32, 24u32);
    let mut file = Vec::new();
    for v in [0x7275_6358u32, 16, 0x1_0000, 1, 0xfffd_0002, 24, 28, 36, 0xfffd_0002, 24, 1, w, h, 0, 0, 0] {
        file.extend_from_slice(&v.to_le_bytes());
    }
    for _ in 0..w * h {
        file.extend_from_slice(&0xffff_0000u32.to_le_bytes());
    }
    std::fs::write(dir.join("default"), &file).unwrap();
    std::fs::write(dir.join("left_ptr"), &file).unwrap();
    CONFIG.with(|c| *c.borrow_mut() = Some("[input.cursor]\ntheme = \"stroma-red\"\nsize = 24\n".into()));
    let s = Stroma::start_with(&[("XCURSOR_PATH", icons.as_os_str()), ("STROMA_SHOT_CURSOR", "1".as_ref())]);
    s.input(Input::Motion { x: 300.0, y: 300.0 });
    s.settle();
    let colour = s.pixel(310.0, 310.0);
    let _ = std::fs::remove_dir_all(&icons);
    assert_eq!(colour, [255, 0, 0], "{}", s.log());
}

/// The arrow on a head at scale 2 is the theme's 48 px picture for a
/// 24 px cursor, covering four times the pixels it does at scale 1: sharp,
/// not the small picture grown.
#[test]
fn the_pointer_on_a_scaled_head_is_the_theme_at_its_pixels() {
    if !Path::new("/usr/share/icons/Adwaita/cursors").exists() {
        eprintln!("no Adwaita cursors: skipped");
        return;
    }
    let covered = |scale: &str| {
        CONFIG.with(|c| *c.borrow_mut() = Some(format!("[[monitor]]\nname = \"STROMA-1\"\nscale = {scale}\n")));
        let s = Stroma::start_with(&[("XCURSOR_THEME", "Adwaita".as_ref()), ("XCURSOR_SIZE", "24".as_ref()), ("STROMA_SHOT_CURSOR", "1".as_ref())]);
        s.input(Input::Motion { x: 200.0, y: 200.0 });
        s.settle();
        let shot = s.dir.join("arrow.png");
        s.ask(Request::Screenshot(shot.to_string_lossy().into_owned()));
        let p = image::open(&shot).unwrap().to_rgb8();
        // Against the ground beside it, the same on each row.
        let k: u32 = if scale == "2" { 2 } else { 1 };
        let mut n = 0;
        for y in 190 * k..260 * k {
            for x in 190 * k..260 * k {
                if p.get_pixel(x, y) != p.get_pixel(x + 400, y) {
                    n += 1;
                }
            }
        }
        (n, s.log())
    };
    let (one, _) = covered("1");
    let (two, log) = covered("2");
    assert!(log.contains("from its 48 px picture, for 48 px"), "the 48 px picture: {log}");
    let ratio = two as f64 / one.max(1) as f64;
    assert!((3.0..5.0).contains(&ratio), "four times the pixels: {one} at 1, {two} at 2");
}

#[test]
fn a_window_of_one_size_floats_in_the_middle() {
    let mut s = Stroma::start();
    s.window();
    s.client(&["--fixed", "400", "300"]);
    s.settle();
    let w = s.windows().into_iter().find(|w| w.floating).expect("a floating window");
    assert_eq!((w.place[2], w.place[3]), (400.0, 300.0), "its own size");
    assert!(((w.place[0] + 200.0) - 960.0).abs() < 1.0 && ((w.place[1] + 150.0) - 540.0).abs() < 1.0, "in the middle: {:?}", w.place);
    assert!(w.focused);
    // Mod and the left button move it; the tiles stay.
    let tiles: Vec<_> = s.windows().into_iter().filter(|w| !w.floating).map(|w| w.place).collect();
    let (x, y) = (w.place[0] + 50.0, w.place[1] + 50.0);
    s.input(Input::Motion { x, y });
    s.key(SUPER, true);
    s.input(Input::Button { button: 272, pressed: true });
    s.input(Input::Motion { x: x + 120.0, y: y + 40.0 });
    s.input(Input::Button { button: 272, pressed: false });
    s.key(SUPER, false);
    let moved = s.windows().into_iter().find(|v| v.id == w.id).unwrap().place;
    assert_eq!((moved[0] - w.place[0], moved[1] - w.place[1]), (120.0, 40.0));
    assert_eq!(s.windows().into_iter().filter(|w| !w.floating).map(|w| w.place).collect::<Vec<_>>(), tiles);
}

#[test]
fn rules_send_windows_to_declared_rooms_and_float_them() {
    let mut s = Stroma::start_config(
        "[[room]]\nname = \"web\"\n\n[[rule]]\napp-id = \"^org\\\\.test\\\\.Web$\"\nroom = \"web\"\n\n[[rule]]\napp-id = \"Picture\"\nfloating = true\nsize = [480, 270]\n",
    );
    let events = s.events();
    let mut seen = Seen::default();
    seen.until(&events, "the declared room", |s| s.rooms.iter().any(|r| r.name.as_deref() == Some("web")));
    let web = seen.rooms.iter().find(|r| r.name.as_deref() == Some("web")).unwrap().id;
    assert_eq!(seen.rooms[0].id, web, "at the head of the line");
    s.client(&["--app-id", "org.test.Web"]);
    s.settle();
    let w = s.windows().into_iter().find(|w| w.app_id.as_deref() == Some("org.test.Web")).unwrap();
    assert_eq!(w.room, web);
    s.client(&["--app-id", "org.test.Picture"]);
    s.settle();
    let p = s.windows().into_iter().find(|w| w.app_id.as_deref() == Some("org.test.Picture")).unwrap();
    assert!(p.floating);
    assert_eq!((p.place[2], p.place[3]), (480.0, 270.0), "the rule's size");
    // Tiled again, and floating again, by the action.
    s.act(Action::FocusWindow(p.id));
    s.act(Action::ToggleFloating);
    s.settle();
    assert!(!s.windows().into_iter().find(|w| w.id == p.id).unwrap().floating);
    s.act(Action::ToggleFloating);
    s.settle();
    assert!(s.windows().into_iter().find(|w| w.id == p.id).unwrap().floating);
}

#[test]
fn a_title_given_once_shown_floats_a_programs_second_window() {
    // A browser's window a page opened: named as the browser's every
    // window first, as its page once it has shown.
    let mut s = Stroma::start_config("[[rule]]\napp-id = \"^org\\\\.test\\\\.Browser$\"\ntitle = \"^Sign in\"\nfloating = true\n\n[[rule]]\napp-id = \"Shop\"\ntitle = \"^Log in\"\nfloating = true\nsize = [300, 200]\n");
    // The program's first window, named so by a page it restores, stays.
    s.client(&["--app-id", "org.test.Browser", "--title-later", "Sign in - Accounts"]).wait_for("retitled", Duration::from_secs(5));
    s.settle();
    let first = s.windows().into_iter().find(|w| w.app_id.as_deref() == Some("org.test.Browser")).unwrap();
    assert!(!first.floating, "the program's only window");
    // A second one, opened while the first is: floating, at its own size.
    s.client(&["--app-id", "org.test.Browser", "--title-later", "Sign in - Accounts"]).wait_for("retitled", Duration::from_secs(5));
    s.settle();
    let popup = s.windows().into_iter().find(|w| w.id != first.id).unwrap();
    assert!(popup.floating, "named a sign-in once shown");
    assert_eq!((popup.place[2], popup.place[3]), (256.0, 256.0), "the size its client chose");
    // A title of another kind leaves a second window tiled.
    s.client(&["--app-id", "org.test.Browser", "--title-later", "News"]).wait_for("retitled", Duration::from_secs(5));
    s.settle();
    let news = s.windows().into_iter().find(|w| w.title.as_deref() == Some("News")).unwrap();
    assert!(!news.floating);
    // A rule's size: asked of it at once, shown as it is.
    s.client(&["--app-id", "org.test.Shop"]);
    s.settle();
    s.client(&["--app-id", "org.test.Shop", "--title-later", "Log in to your account"]).wait_for("retitled", Duration::from_secs(5));
    s.settle();
    let shop = s.windows().into_iter().find(|w| w.title.as_deref() == Some("Log in to your account")).unwrap();
    assert!(shop.floating);
    assert_eq!((shop.place[2], shop.place[3], shop.rect[2], shop.rect[3]), (300.0, 200.0, 300.0, 200.0), "the rule's size, drawn");
}

#[test]
fn a_bar_lists_the_rooms_and_shows_one() {
    let mut s = Stroma::start_config("[[room]]\nname = \"web\"\n\n[[room]]\nname = \"chat\"\n");
    let events = s.events();
    let mut seen = Seen::default();
    seen.until(&events, "the declared rooms", |s| s.rooms.iter().any(|r| r.name.as_deref() == Some("chat")));
    // The session starts on the topmost room, the first declared.
    assert!(seen.rooms.iter().find(|r| r.name.as_deref() == Some("web")).unwrap().shown, "web shown at first");
    assert!(!seen.rooms.iter().find(|r| r.name.as_deref() == Some("chat")).unwrap().shown, "chat not shown at first");
    let bar = s.client(&["--rooms", "chat"]);
    let listed = bar.wait_for("rooms ", Duration::from_secs(5));
    assert!(listed.starts_with("rooms web"), "{listed}");
    bar.wait_for("activating chat", Duration::from_secs(5));
    seen.until(&events, "chat shown", |s| s.rooms.iter().any(|r| r.name.as_deref() == Some("chat") && r.shown));
    // The bar is told too.
    let mut line = bar.wait_for("rooms ", Duration::from_secs(5));
    while !line.contains("chat*") {
        line = bar.wait_for("rooms ", Duration::from_secs(5));
    }
}

#[test]
fn an_input_method_writes_into_the_focused_field() {
    let mut s = Stroma::start();
    let ime = s.client(&["--ime", "è già"]);
    let field = s.client(&["--text"]);
    field.wait_for("text enter", Duration::from_secs(5));
    ime.wait_for("ime wrote", Duration::from_secs(5));
    assert_eq!(field.wait_for("text ", Duration::from_secs(5)), "text è già");
}

#[test]
fn locked_only_the_binds_said_to_run_then_do() {
    const RIGHT: u32 = 106;
    let mut s = Stroma::start_config(
        "[keybinds]\n\"Mod+Right\" = \"focus-column 1\"\n\"Mod+Left\" = { action = \"focus-column -1\", when-locked = true }\n",
    );
    let first = s.window();
    let second = s.window();
    assert_eq!(s.focused(), Some(second));
    let lock = s.client(&["--lock"]);
    lock.wait_for("locked", Duration::from_secs(5));
    s.settle();
    s.key(SUPER, true);
    s.key(LEFT, true);
    s.key(LEFT, false);
    s.key(SUPER, false);
    s.settle();
    assert_eq!(s.focused(), Some(first), "the bind said to run while locked ran");
    s.key(SUPER, true);
    s.key(RIGHT, true);
    s.key(RIGHT, false);
    s.key(SUPER, false);
    s.settle();
    assert_eq!(s.focused(), Some(first), "the other did not");
}

#[test]
fn what_stroma_starts_takes_sigterm() {
    let s = Stroma::start();
    let out = s.dir.join("signals");
    s.act(Action::Spawn(format!("grep SigBlk /proc/self/status > {}", out.display())));
    let until = Instant::now() + Duration::from_secs(5);
    while std::fs::read_to_string(&out).map_or(true, |t| t.is_empty()) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    let line = std::fs::read_to_string(&out).unwrap();
    assert_eq!(line.split_whitespace().nth(1), Some("0000000000000000"), "nothing blocked: {line}");
}

#[test]
fn a_closed_windows_content_leaves_then_all_rests() {
    const ORANGE: [u8; 3] = [0xc0, 0x60, 0x40];
    // Eight times slower: the leaving lasts over a second, long enough
    // to be seen between two requests.
    let mut s = Stroma::start_with(&[("STROMA_SLOW", std::ffi::OsStr::new("8"))]);
    let c = s.client(&["--colour", "c06040"]);
    s.settle();
    let w = s.windows()[0].clone();
    let (x, y) = (w.place[0] + 50.0, w.place[1] + 50.0);
    assert_eq!(s.pixel(x, y), ORANGE);
    s.act(Action::CloseWindow(None));
    c.wait_for("closed", Duration::from_secs(5));
    // The client is gone, its buffers with it: what leaves is the picture
    // Stroma kept.
    let shot = s.dir.join("leaving.png");
    s.ask(Request::Screenshot(shot.to_string_lossy().into_owned()));
    let leaving = image::open(&shot).unwrap().to_rgba8();
    let near = |p: &image::Rgba<u8>| p.0[..3].iter().zip(ORANGE).all(|(a, b)| a.abs_diff(b) < 24);
    assert!(leaving.pixels().any(near), "the window seen while it leaves");
    s.settle();
    assert_ne!(s.pixel(x, y), ORANGE, "the content has left");
    let r = rest(&s);
    assert_eq!((r.frames, r.wakeups), (0, 0), "nothing left moving: {r:?}");
}

impl Stroma {
    fn monitors(&self) -> Vec<stroma_ipc::Monitor> {
        match self.ask(Request::Monitors) {
            Reply::Monitors(m) => m,
            r => panic!("{r:?}"),
        }
    }

    /// A monitor's pixel at a point of its own, drawn again now.
    fn pixel_of(&self, monitor: &str, x: f64, y: f64) -> [u8; 3] {
        let shot = self.dir.join(format!("pixel-{monitor}.png"));
        self.ask(Request::ScreenshotOf { path: shot.to_string_lossy().into_owned(), monitor: monitor.to_owned() });
        let px = image::open(&shot).unwrap().to_rgba8().get_pixel(x as u32, y as u32).0;
        [px[0], px[1], px[2]]
    }

    /// The monitor whose rooms a window's room is among.
    fn monitor_of(&self, window: u64) -> String {
        let room = self.windows().into_iter().find(|w| w.id == window).expect("the window").room;
        self.monitors().into_iter().find(|m| m.rooms.contains(&room)).expect("its monitor").name
    }
}

/// Two screens stand side by side in the order they came, each a monitor
/// of its own with its rooms.
#[test]
fn two_heads_stand_side_by_side() {
    let s = Stroma::start_heads("1920x1080+1280x720");
    let m = s.monitors();
    assert_eq!(m.len(), 2);
    assert_eq!((m[0].name.as_str(), m[0].size, m[0].position), ("STROMA-1", [1920.0, 1080.0], [0.0, 0.0]));
    assert_eq!((m[1].name.as_str(), m[1].size, m[1].position), ("STROMA-2", [1280.0, 720.0], [1920.0, 0.0]));
    assert_ne!(m[0].active_room, m[1].active_room);
}

/// A screen placed by its monitor's `position` stands there (Akusen's
/// second monitor, below the first), the pointer reaches it going down,
/// and a configuration saved without it puts it back beside the first.
#[test]
fn a_head_stands_where_its_monitor_is_placed() {
    CONFIG.with(|c| *c.borrow_mut() = Some("[[monitor]]\nname = \"STROMA-2\"\nposition = [320, 1080]\n".into()));
    let mut s = Stroma::start_heads("1920x1080+1280x720");
    let m = s.monitors();
    assert_eq!((m[0].position, m[1].position), ([0.0, 0.0], [320.0, 1080.0]));
    s.input(Input::Motion { x: 900.0, y: 1500.0 });
    let before: Vec<u64> = s.windows().iter().map(|w| w.id).collect();
    s.client(&["--colour", "c06040"]);
    s.settle();
    let below = s.windows().iter().map(|w| w.id).find(|id| !before.contains(id)).unwrap();
    assert_eq!(s.monitor_of(below), "STROMA-2");
    // Placed above: the whole moves so its corner is 0,0.
    std::fs::write(s.dir.join("config.toml"), "[[monitor]]\nname = \"STROMA-2\"\nposition = [0, -720]\n").unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while s.monitors()[1].position != [0.0, 0.0] {
        assert!(Instant::now() < until, "never placed above: {:?}", s.monitors());
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(s.monitors()[0].position, [0.0, 720.0]);
    std::fs::write(s.dir.join("config.toml"), "").unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while s.monitors()[1].position != [1920.0, 0.0] {
        assert!(Instant::now() < until, "never put back beside: {:?}", s.monitors());
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(s.monitors()[0].position, [0.0, 0.0]);
}

/// Pushed against an edge with no monitor past it, the pointer stays on
/// its monitor and slides along the edge, however wide the monitor and
/// wherever its middle is. A tester's four (2026-12-26), at a quarter:
/// near the ends of the wide one below, the pointer pushed down or out
/// came back on a monitor above, whose middle was nearer.
#[test]
fn the_pointer_stops_at_an_edge_with_no_monitor_past_it() {
    let place = |n: u32, x: i32, y: i32| format!("[[monitor]]\nname = \"STROMA-{n}\"\nposition = [{x}, {y}]\n");
    CONFIG.with(|c| *c.borrow_mut() = Some([place(1, 0, 360), place(2, 0, 0), place(3, 640, 0), place(4, 1280, 45)].concat()));
    let mut s = Stroma::start_heads("1280x360+640x360+640x360+640x360");
    assert_eq!(s.monitors().iter().map(|m| m.position).collect::<Vec<_>>(), [[0.0, 360.0], [0.0, 0.0], [640.0, 0.0], [1280.0, 45.0]]);
    let mut pushed = |from: (f64, f64), by: (f64, f64)| {
        s.input(Input::Motion { x: from.0, y: from.1 });
        s.input(Input::Relative { dx: by.0, dy: by.1, ux: by.0, uy: by.1 });
        s.settle();
        let log = s.log();
        let at = log.lines().rev().find_map(|l| l.split("pointer at ").nth(1)).expect("the pointer told").split(' ').next().unwrap().to_owned();
        let (x, y) = at.split_once(',').unwrap();
        (x.parse::<f64>().unwrap(), y.parse::<f64>().unwrap())
    };
    // The wide one: down at its ends and its middle, out at its sides.
    assert_eq!(pushed((10.0, 700.0), (0.0, 40.0)), (10.0, 719.0));
    assert_eq!(pushed((1270.0, 700.0), (0.0, 40.0)), (1270.0, 719.0));
    assert_eq!(pushed((640.0, 700.0), (0.0, 40.0)), (640.0, 719.0));
    assert_eq!(pushed((5.0, 500.0), (-40.0, 0.0)), (0.0, 500.0));
    assert_eq!(pushed((1275.0, 600.0), (40.0, 0.0)), (1279.0, 600.0));
    // Along the edge it is pushed against, it slides.
    assert_eq!(pushed((5.0, 500.0), (-40.0, 30.0)), (0.0, 530.0));
    // A fast push past the lower edge of the one at the right, nearer then
    // to the wide one than to its own: still its own.
    assert_eq!(pushed((1290.0, 400.0), (0.0, 100.0)), (1290.0, 404.0));
    // Where there is a monitor past the edge, it is crossed.
    assert_eq!(pushed((10.0, 370.0), (0.0, -40.0)), (10.0, 330.0));
    assert_eq!(pushed((1275.0, 380.0), (40.0, 0.0)), (1315.0, 380.0));
    // Slowly too, less than a pixel at a time.
    s.input(Input::Motion { x: 1279.0, y: 380.0 });
    for _ in 0..5 {
        s.input(Input::Relative { dx: 0.4, dy: 0.0, ux: 0.4, uy: 0.0 });
    }
    s.settle();
    assert!(s.log().lines().rev().find(|l| l.contains("pointer at ")).unwrap().contains("pointer at 1281,380"), "a slow push never crosses");
}

/// A monitor switched off by a client (a shell's settings) goes as one
/// unplugged does, its window to the one left, but is told still, as off;
/// switched on it stands where its config places it, and is told whole. The
/// last one on stays on.
#[test]
fn a_monitor_is_switched_off_and_on() {
    const SOON: Duration = Duration::from_secs(5);
    CONFIG.with(|c| *c.borrow_mut() = Some("[[monitor]]\nname = \"STROMA-2\"\nposition = [320, 1080]\n".into()));
    let mut s = Stroma::start_heads("1920x1080+1280x720");
    let both = "displays STROMA-1 1920x1080+0+0, STROMA-2 1280x720+320+1080";
    let shell = s.client(&["--displays"]);
    shell.wait_for(both, SOON);
    s.input(Input::Motion { x: 900.0, y: 1500.0 });
    let id = s.window();
    assert_eq!(s.monitor_of(id), "STROMA-2");

    for _ in 0..3 {
        s.client(&["--displays", "STROMA-2", "off"]).wait_for("succeeded", SOON);
        shell.wait_for("displays STROMA-1 1920x1080+0+0, STROMA-2 off", SOON);
        s.settle();
        assert_eq!(s.monitors().iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["STROMA-1"]);
        assert_eq!(s.monitor_of(id), "STROMA-1");
        // One that comes now is told so too, and the last one stays on.
        let late = s.client(&["--displays", "STROMA-1", "off"]);
        late.wait_for("displays STROMA-1 1920x1080+0+0, STROMA-2 off", SOON);
        late.wait_for("failed", SOON);
        assert_eq!(s.monitors().len(), 1);

        s.client(&["--displays", "STROMA-2", "on"]).wait_for("succeeded", SOON);
        shell.wait_for(both, SOON);
        s.settle();
        assert_eq!(s.monitors().len(), 2);
    }
    // The other one off, and the two exchanged in one go.
    s.client(&["--displays", "STROMA-1", "off"]).wait_for("succeeded", SOON);
    shell.wait_for("displays STROMA-1 off, STROMA-2 1280x720+0+0", SOON);
    s.client(&["--displays", "STROMA-1", "on", "STROMA-2", "off"]).wait_for("succeeded", SOON);
    shell.wait_for("displays STROMA-1 1920x1080+0+0, STROMA-2 off", SOON);
    s.settle();
    assert_eq!(s.monitor_of(id), "STROMA-1");
}

/// Waits for what the config or a client asked to have come about.
fn until(what: &str, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < until, "never: {what}");
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// `[[monitor]] mirror`: the monitor shows another's picture, whole, black
/// where the proportions differ, turned as it stands; it is no place for
/// windows nor the pointer, and is its own again when the config says so.
#[test]
fn a_monitor_mirrors_another() {
    const ORANGE: [u8; 3] = [0xc0, 0x60, 0x40];
    const BLACK: [u8; 3] = [0, 0, 0];
    let mirror = "[window]\nopacity-focused = 1.0\nopacity-unfocused = 1.0\n[[monitor]]\nname = \"STROMA-2\"\nmirror = \"STROMA-1\"\n";
    CONFIG.with(|c| *c.borrow_mut() = Some(mirror.into()));
    let mut s = Stroma::start_heads("1920x1080+1280x1024");
    let m = s.monitors();
    assert_eq!(m.iter().map(|m| (m.name.as_str(), m.mirrored_on.clone())).collect::<Vec<_>>(), [("STROMA-1", vec!["STROMA-2".to_owned()])]);
    // Told as lit, where what it shows is.
    s.client(&["--displays"]).wait_for("displays STROMA-1 1920x1080+0+0, STROMA-2 1280x1024+0+0", Duration::from_secs(5));
    s.input(Input::Motion { x: 5000.0, y: 500.0 });
    s.client(&["--fullscreen", "--colour", "c06040"]);
    s.settle();
    assert_eq!(s.monitor_of(s.focused().unwrap()), "STROMA-1");
    // 1920x1080 on 1280 across: 720 high, 152 of black over and under.
    assert_eq!(s.pixel_of("STROMA-2", 640.0, 150.0), BLACK);
    assert_eq!(s.pixel_of("STROMA-2", 640.0, 154.0), ORANGE);
    assert_eq!(s.pixel_of("STROMA-2", 2.0, 512.0), ORANGE);
    assert_eq!(s.pixel_of("STROMA-2", 1277.0, 869.0), ORANGE);
    assert_eq!(s.pixel_of("STROMA-2", 640.0, 874.0), BLACK);

    // Turned on its side, it is 1024 across.
    std::fs::write(s.dir.join("config.toml"), format!("{mirror}transform = \"90\"\n")).unwrap();
    until("turned", || s.pixel_of("STROMA-2", 512.0, 340.0) == BLACK);
    s.settle();
    assert_eq!(s.pixel_of("STROMA-2", 512.0, 360.0), ORANGE);
    assert_eq!(s.pixel_of("STROMA-2", 512.0, 920.0), ORANGE);
    assert_eq!(s.pixel_of("STROMA-2", 512.0, 934.0), BLACK);

    // Off and on again by hand: the config's mirror.
    s.act(Action::MirrorMonitors(None));
    s.settle();
    assert_eq!(s.monitors().len(), 2);
    s.act(Action::MirrorMonitors(None));
    s.settle();
    assert_eq!(s.monitors()[0].mirrored_on, ["STROMA-2"]);
    // The config has the last word over what was asked by hand.
    s.act(Action::MirrorMonitors(Some(false)));
    std::fs::write(s.dir.join("config.toml"), mirror.replace("STROMA-1", "x").replace("STROMA-2", "STROMA-1").replace("\"x\"", "\"STROMA-2\"")).unwrap();
    until("the other way", || s.monitors().first().is_some_and(|m| m.mirrored_on == ["STROMA-1"]));

    std::fs::write(s.dir.join("config.toml"), "").unwrap();
    until("its own again", || s.monitors().len() == 2);
    s.settle();
    assert_eq!(s.monitor_of(s.focused().unwrap()), "STROMA-1");
    assert_ne!(s.pixel_of("STROMA-2", 640.0, 512.0), ORANGE);
    assert!(s.monitors()[0].mirrored_on.is_empty());
}

/// A Steam installation's streaming log, written as Steam writes it.
struct SteamLog {
    data: PathBuf,
}

impl SteamLog {
    fn new() -> SteamLog {
        let data = std::env::temp_dir().join(format!("stroma-steam-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(data.join("Steam/logs")).unwrap();
        let log = SteamLog { data };
        // A stream of another day, never ended.
        std::fs::write(log.file(), "").unwrap();
        log.write(&["Streaming started to Old at 0.0.0.0:0, audio channels = 2", "Client resolution: 640x480, maximum capture: 640x480 60.00 FPS"]);
        log
    }

    fn file(&self) -> PathBuf {
        self.data.join("Steam/logs/streaming_log.txt")
    }

    fn write(&self, lines: &[&str]) {
        let mut f = std::fs::OpenOptions::new().append(true).open(self.file()).unwrap();
        for l in lines {
            writeln!(f, "[2026-12-27 00:56:23][44824.799858] {l}").unwrap();
        }
    }

    fn begin(&self, size: &str) {
        self.write(&["Streaming started to Deck at 0.0.0.0:0, audio channels = 2, MTU = 1200", &format!("Client resolution: {size}, maximum capture: 1920x960 60.00 FPS"), "PipeWire: Initializing streaming"]);
    }

    fn end(&self) {
        self.write(&["Encoding complete", "PipeWire: Deinitializing streaming"]);
    }
}

impl Drop for SteamLog {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.data);
    }
}

/// Steam streaming an ultrawide to a Steam Deck (user report, 2026-12-26):
/// the monitor's picture has the Deck's size, whole in the middle of the
/// panel, Steam's windows on it, the other monitor still beside it; and all
/// is as before when the stream ends, when Steam dies, or when the config
/// says not to.
#[test]
fn a_monitor_streamed_by_steam_has_its_devices_size() {
    const ORANGE: [u8; 3] = [0xc0, 0x60, 0x40];
    const BLACK: [u8; 3] = [0, 0, 0];
    let steam = SteamLog::new();
    let data = std::ffi::OsString::from(&steam.data);
    let mut s = Stroma::start_full(&[("XDG_DATA_HOME", &data), ("STROMA_SHOT_PANEL", "1".as_ref())], "--headless=1720x720+1280x720");
    let look = |s: &Stroma| s.monitors().iter().map(|m| (m.size, m.position, m.streamed)).collect::<Vec<_>>();
    let own = vec![([1720.0, 720.0], [0.0, 0.0], None), ([1280.0, 720.0], [1720.0, 0.0], None)];
    let deck = vec![([1280.0, 800.0], [0.0, 0.0], Some([1280, 800])), ([1280.0, 720.0], [1280.0, 0.0], None)];
    assert_eq!(look(&s), own, "an old stream is none");
    let size_of = |s: &Stroma, id: u64| s.windows().into_iter().find(|w| w.id == id).map(|w| [w.place[2], w.place[3]]).unwrap();

    // Big Picture on the wide one; a game opens on the other, where the
    // pointer is: it comes over.
    s.input(Input::Motion { x: 100.0, y: 100.0 });
    s.client(&["--fullscreen", "--colour", "c06040", "--app-id", "steam"]);
    s.settle();
    let big = s.focused().unwrap();
    s.input(Input::Motion { x: 2300.0, y: 100.0 });
    steam.begin("1280x800");
    until("the Deck's size", || look(&s) == deck);
    s.settle();
    assert_eq!(size_of(&s, big), [1280.0, 800.0]);
    // 1280x800 on 720 high: 1152 across, 284 of black on either side.
    for (x, colour) in [(5.0, BLACK), (280.0, BLACK), (288.0, ORANGE), (860.0, ORANGE), (1432.0, ORANGE), (1440.0, BLACK), (1715.0, BLACK)] {
        assert_eq!(s.pixel_of("STROMA-1", x, 360.0), colour, "at {x}");
    }
    s.input(Input::Motion { x: 1500.0, y: 100.0 });
    s.client(&["--fullscreen", "--colour", "4060c0", "--app-id", "steam_app_4115450"]);
    until("the game", || s.windows().len() == 2);
    s.settle();
    let game = s.focused().unwrap();
    assert_eq!((s.monitor_of(game).as_str(), size_of(&s, game)), ("STROMA-1", [1280.0, 800.0]));
    // What is no game of Steam's stays where it opened.
    s.input(Input::Motion { x: 1500.0, y: 100.0 });
    s.client(&["--fullscreen", "--app-id", "other"]);
    s.settle();
    assert_eq!(s.monitor_of(s.focused().unwrap()), "STROMA-2");

    // Off in the config, and on, with a size of its own.
    let config = |toml: &str| std::fs::write(s.dir.join("config.toml"), toml).unwrap();
    config("[streaming]\nmatch-client = false\n");
    until("off", || look(&s) == own);
    config("[streaming]\nsize = [1024, 768]\n");
    until("the config's size", || s.monitors()[0].streamed == Some([1024, 768]));
    config("");
    until("the Deck's again", || look(&s) == deck);
    steam.end();
    until("its own again", || look(&s) == own);
    s.settle();
    assert_eq!(size_of(&s, game), [1720.0, 720.0]);

    // A device that says no size: 16:9.
    steam.write(&["Streaming started to PC at 0.0.0.0:0", "PipeWire: Initializing streaming"]);
    until("16:9", || look(&s) == [([1280.0, 720.0], [0.0, 0.0], Some([1280, 720])), ([1280.0, 720.0], [1280.0, 0.0], None)]);
    steam.end();
    until("its own after 16:9", || look(&s) == own);

    // Steam dies in the middle.
    let mut dying = Command::new("sh").args(["-c", "exec 3>>\"$0\"; read x"]).arg(steam.file()).stdin(Stdio::piped()).spawn().unwrap();
    std::thread::sleep(Duration::from_millis(200));
    steam.begin("1280x800");
    until("a stream again", || look(&s) == deck);
    dying.kill().unwrap();
    dying.wait().unwrap();
    until("over with Steam", || look(&s) == own);

    // Started again, Steam has a new log.
    std::fs::rename(steam.file(), steam.data.join("Steam/logs/streaming_log.previous.txt")).unwrap();
    std::fs::write(steam.file(), "").unwrap();
    steam.begin("1280x800");
    until("read in the new log", || look(&s) == deck);
}

/// Steam's cast says which monitor is streamed, and has the device's size
/// from its first frame; it closes when a game runs, and the monitor keeps
/// that size until the stream ends. The cast Steam opens as it starts, with
/// no stream, changes nothing. Needs PipeWire.
#[test]
fn steams_cast_says_the_monitor_streamed() {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_default();
    if !Path::new(&runtime).join("pipewire-0").exists() {
        eprintln!("no PipeWire: skipped");
        return;
    }
    let steam = SteamLog::new();
    let bus = Bus::start();
    let (address, data) = (std::ffi::OsString::from(&bus.address), std::ffi::OsString::from(&steam.data));
    let env: [(&str, &std::ffi::OsStr); 5] =
        [("DBUS_SESSION_BUS_ADDRESS", &address), ("STROMA_PORTAL", "1".as_ref()), ("PIPEWIRE_RUNTIME_DIR", &runtime), ("STROMA_HEADLESS_INTO", "1".as_ref()), ("XDG_DATA_HOME", &data)];
    let mut s = Stroma::start_full(&env, "--headless=1280x720+1720x720");
    until("the portal", || s.log().contains("portal backend"));
    s.client(&["--colour", "c06040", "--animate", "60"]);
    let streamed = |s: &Stroma| s.monitors().iter().map(|m| m.streamed).collect::<Vec<_>>();
    let out = s.dir.join("consumed.txt");
    let consumer = |node: u32| {
        let file = std::fs::File::create(&out).unwrap();
        Killed(Command::new(env!("CARGO_BIN_EXE_stroma-test-client")).args(["--consume", &node.to_string(), "99999"]).stdout(file).spawn().expect("the consumer"))
    };
    let formats = || std::fs::read_to_string(&out).unwrap().lines().filter(|l| l.starts_with("format ")).map(str::to_owned).collect::<Vec<_>>();
    let cast = |n: &str| cast_for(&bus.address, "steam", &format!("/org/freedesktop/portal/desktop/session/1_1/{n}"), 1, Some("monitor:STROMA-2"), 2);

    let probe = consumer(cast("probe"));
    until("the probe's picture", || !formats().is_empty());
    assert_eq!(streamed(&s), [None, None]);
    // Closed as Steam closes it: the portal's session.
    let close = |n: &str| {
        let (address, path) = (bus.address.clone(), format!("/org/freedesktop/portal/desktop/session/1_1/{n}"));
        zbus::block_on(async move {
            let conn = zbus::connection::Builder::address(address.as_str()).build().await.unwrap();
            conn.call_method(Some("org.freedesktop.impl.portal.desktop.stroma"), path.as_str(), Some("org.freedesktop.impl.portal.Session"), "Close", &()).await.unwrap();
        });
    };
    close("probe");
    drop(probe);
    until("the probe gone", || s.log().contains("cast 1: stopped"));

    steam.begin("1280x800");
    until("the stream known", || s.log().contains("Steam streams to"));
    let node = cast("stream");
    assert_eq!(streamed(&s), [None, Some([1280, 800])]);
    let stream = consumer(node);
    until("the stream's picture", || !formats().is_empty());
    assert!(formats().iter().all(|f| f.starts_with("format 1280 800")), "{:?}", formats());
    // Another size while it is on (a phone turned).
    steam.write(&["Client resolution: 800x1280, maximum capture: 800x1280 60.00 FPS"]);
    until("turned", || formats().last().is_some_and(|f| f.starts_with("format 800 1280")));
    // A game runs: Steam shares the monitor no more.
    close("stream");
    drop(stream);
    until("the cast closed", || s.log().contains("cast 2: stopped"));
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(streamed(&s), [None, Some([800, 1280])]);
    steam.end();
    until("over", || streamed(&s) == [None, None]);
}

/// `mirror-monitors`: every other monitor shows the one in use, and back,
/// its windows with it; over what the config says; a mirror switched off is
/// off, and one whose monitor is switched off has its own picture again.
#[test]
fn monitors_mirror_the_one_in_use_and_back() {
    const SOON: Duration = Duration::from_secs(5);
    let mut s = Stroma::start_heads("1920x1080+1280x720");
    let names = |s: &Stroma| s.monitors().iter().map(|m| m.name.clone()).collect::<Vec<_>>();
    s.input(Input::Motion { x: 2500.0, y: 300.0 });
    // Two rooms on the other monitor, the second shown.
    s.input(Input::Motion { x: 100.0, y: 300.0 });
    let (first, second) = (s.window(), {
        s.act(Action::SwitchRoom(1));
        s.settle();
        s.window()
    });
    s.input(Input::Motion { x: 2500.0, y: 300.0 });
    let id = s.window();
    assert_eq!(s.monitor_of(id), "STROMA-2");
    for _ in 0..3 {
        s.act(Action::MirrorMonitors(None));
        s.settle();
        assert_eq!(names(&s), ["STROMA-2"]);
        assert_eq!(s.monitors()[0].mirrored_on, ["STROMA-1"]);
        s.act(Action::MirrorMonitors(None));
        s.settle();
        assert_eq!(names(&s).len(), 2);
        assert_eq!(s.monitor_of(id), "STROMA-2");
        // The mirror's windows come back with it, the same room shown.
        assert_eq!((s.monitor_of(first), s.monitor_of(second)), ("STROMA-1".into(), "STROMA-1".into()));
        let room = s.windows().iter().find(|w| w.id == second).unwrap().room;
        assert_eq!(s.monitors().iter().find(|m| m.name == "STROMA-1").unwrap().active_room, room);
    }
    // Off and on by a client.
    s.act(Action::MirrorMonitors(Some(true)));
    s.client(&["--displays", "STROMA-1", "off"]).wait_for("succeeded", SOON);
    s.settle();
    assert!(s.monitors()[0].mirrored_on.is_empty());
    s.client(&["--displays", "STROMA-1", "on"]).wait_for("succeeded", SOON);
    s.settle();
    assert_eq!(s.monitors()[0].mirrored_on, ["STROMA-1"], "it mirrors again");
    // The one shown switched off: the mirror takes over.
    s.client(&["--displays", "STROMA-2", "off"]).wait_for("succeeded", SOON);
    s.settle();
    assert_eq!(names(&s), ["STROMA-1"]);
    assert_eq!(s.monitor_of(id), "STROMA-1");
    s.client(&["--displays", "STROMA-2", "on"]).wait_for("succeeded", SOON);
    s.settle();
    assert_eq!(names(&s).len(), 2, "both their own");
}

/// The mirror shows the lock as the monitor does, and the session is told
/// locked with it; nothing is drawn at rest, a frame a frame in motion.
#[test]
fn a_mirror_locks_rests_and_keeps_pace() {
    const BLUE: [u8; 3] = [0x40, 0x80, 0xc0];
    let mut s = Stroma::start_heads("1920x1080+1280x720");
    s.input(Input::Motion { x: 100.0, y: 100.0 });
    s.window();
    s.act(Action::MirrorMonitors(Some(true)));
    s.settle();
    let r = rest(&s);
    assert_eq!((r.frames, r.wakeups), (0, 0), "{r:?}");
    s.stats();
    let c = s.client(&["--animate", "1"]);
    c.wait_for("animated", Duration::from_secs(10));
    let r = s.stats();
    assert_eq!(r.late, 0, "{r:?}");
    s.settle();
    let lock = s.client(&["--lock"]);
    lock.wait_for("locked", Duration::from_secs(5));
    s.settle();
    assert_eq!(s.pixel_of("STROMA-1", 600.0, 400.0), BLUE);
    assert_eq!(s.pixel_of("STROMA-2", 600.0, 400.0), BLUE);
}

/// A window opens on the screen the pointer is on, and only that screen
/// shows it.
#[test]
fn a_window_opens_on_the_head_the_pointer_is_on() {
    const ORANGE: [u8; 3] = [0xc0, 0x60, 0x40];
    const BLUE: [u8; 3] = [0x40, 0x80, 0xc0];
    let mut s = Stroma::start_heads("1920x1080+1280x720");
    s.input(Input::Motion { x: 2500.0, y: 300.0 });
    let before: Vec<u64> = s.windows().iter().map(|w| w.id).collect();
    s.client(&["--colour", "c06040"]);
    s.settle();
    let right = s.windows().iter().map(|w| w.id).find(|id| !before.contains(id)).unwrap();
    assert_eq!(s.monitor_of(right), "STROMA-2");
    s.input(Input::Motion { x: 300.0, y: 300.0 });
    let before: Vec<u64> = s.windows().iter().map(|w| w.id).collect();
    s.client(&["--colour", "4080c0"]);
    s.settle();
    let left = s.windows().iter().map(|w| w.id).find(|id| !before.contains(id)).unwrap();
    assert_eq!(s.monitor_of(left), "STROMA-1");
    // Each shows on its own screen (a lone column, in its middle), and
    // the other's shows nothing of it.
    assert_eq!(s.pixel_of("STROMA-2", 640.0, 360.0), ORANGE);
    assert_eq!(s.pixel_of("STROMA-1", 960.0, 540.0), BLUE);
    // The pointer over the right one reaches it: focus follows a press.
    s.input(Input::Motion { x: 2500.0, y: 300.0 });
    s.input(Input::Button { button: 272, pressed: true });
    s.input(Input::Button { button: 272, pressed: false });
    assert_eq!(s.focused(), Some(right));
}

/// A monitor at a fractional scale covers its pixels over the scale of
/// the layout, is drawn at its pixels (a bar 40 units tall is 60 pixels at
/// 1.5), tells what is on it the scale and the screen it is on, and takes
/// a new scale from its config.
#[test]
fn a_scaled_head_is_drawn_at_its_pixels_and_tells_its_surfaces() {
    const GREEN: [u8; 3] = [0x20, 0xa0, 0x40];
    CONFIG.with(|c| *c.borrow_mut() = Some("[[monitor]]\nname = \"STROMA-2\"\nscale = 1.5\n".into()));
    let mut s = Stroma::start_heads("1920x1080+1920x1080");
    let m = s.monitors();
    assert_eq!((m[1].size, m[1].position), ([1280.0, 720.0], [1920.0, 0.0]));
    s.input(Input::Motion { x: 2500.0, y: 500.0 });
    let bar = s.client(&["--bar", "40", "--zone", "0", "--colour", "20a040", "--fractional"]);
    // Told in any order.
    let mut told: Vec<&str> = vec!["preferred scale 1.5", "on output STROMA-2", "buffer scale 2"];
    let until = Instant::now() + Duration::from_secs(5);
    while !told.is_empty() {
        let left = until.saturating_duration_since(Instant::now());
        let line = bar.lines.recv_timeout(left).unwrap_or_else(|_| panic!("never told {told:?}"));
        told.retain(|t| *t != line);
    }
    s.settle();
    let shot = s.dir.join("scaled.png");
    s.ask(Request::ScreenshotOf { path: shot.to_string_lossy().into_owned(), monitor: "STROMA-2".into() });
    let picture = image::open(&shot).unwrap().to_rgba8();
    assert_eq!(picture.dimensions(), (1920, 1080), "drawn at its pixels");
    let at = |x: u32, y: u32| {
        let p = picture.get_pixel(x, y).0;
        [p[0], p[1], p[2]]
    };
    assert_eq!(at(960, 57), GREEN, "the bar's foot, grown");
    assert_ne!(at(960, 63), GREEN, "below it");
    // A new scale from the config: the layout's size follows, and the
    // bar is told it.
    std::fs::write(s.dir.join("config.toml"), "[[monitor]]\nname = \"STROMA-2\"\nscale = 2\n").unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while s.monitors()[1].size != [960.0, 540.0] {
        assert!(Instant::now() < until, "never rescaled: {:?}", s.monitors());
        std::thread::sleep(Duration::from_millis(50));
    }
    bar.wait_for("preferred scale 2", Duration::from_secs(5));
}

/// A monitor standing on its side (`transform = "90"`): its layout is
/// upright (1080 × 1920 for a 1920 × 1080 panel), a bar at its top is at
/// the top of a screenshot, and grim, which turns what screencopy gives by
/// the output's transform, sees the same.
#[test]
fn a_turned_head_is_laid_out_and_seen_upright() {
    const GREEN: [u8; 3] = [0x20, 0xa0, 0x40];
    CONFIG.with(|c| *c.borrow_mut() = Some("[[monitor]]\nname = \"STROMA-1\"\ntransform = \"90\"\n".into()));
    let mut s = Stroma::start();
    assert_eq!(s.monitors()[0].size, [1080.0, 1920.0]);
    let _bar = s.client(&["--bar", "40", "--zone", "0", "--colour", "20a040"]);
    s.settle();
    let shot = s.dir.join("turned.png");
    s.ask(Request::Screenshot(shot.to_string_lossy().into_owned()));
    let p = image::open(&shot).unwrap().to_rgb8();
    assert_eq!(p.dimensions(), (1080, 1920));
    assert_eq!(p.get_pixel(540, 20).0, GREEN);
    assert_ne!(p.get_pixel(540, 60).0, GREEN);
    if Command::new("grim").arg("-h").output().is_err() {
        eprintln!("no grim: the screencopy half skipped");
        return;
    }
    let g = grim_shot(&s, false);
    assert_eq!(g.dimensions(), (1080, 1920), "grim turned the panel's buffer upright");
    assert_eq!(g.get_pixel(540, 20).0, GREEN);
    assert_ne!(g.get_pixel(540, 60).0, GREEN);
    assert_ne!(g.get_pixel(20, 540).0, GREEN, "not on its side");
}

/// A layer surface naming no output goes on the screen the pointer is on,
/// placed by its anchors there, and the pointer finds it.
#[test]
fn a_bar_goes_on_the_head_the_pointer_is_on() {
    const BTN_LEFT: u32 = 272;
    let mut s = Stroma::start_heads("1920x1080+1280x720");
    s.input(Input::Motion { x: 2500.0, y: 500.0 });
    let bar = s.client(&["--bar", "40", "--zone", "0", "--colour", "20a040"]);
    s.settle();
    assert_eq!(s.pixel_of("STROMA-2", 640.0, 20.0), [0x20, 0xa0, 0x40]);
    assert_ne!(s.pixel_of("STROMA-1", 960.0, 20.0), [0x20, 0xa0, 0x40]);
    // Its own exclusive zone is its screen's alone: windows on the other
    // are not moved by it.
    s.input(Input::Motion { x: 2100.0, y: 20.0 });
    s.input(Input::Button { button: BTN_LEFT, pressed: true });
    s.input(Input::Button { button: BTN_LEFT, pressed: false });
    bar.wait_for("pressed", Duration::from_secs(5));
}

/// A bar keeping room for itself on one screen leaves the other's windows
/// where they were.
#[test]
fn a_bars_exclusive_zone_is_its_screens_alone() {
    let mut s = Stroma::start_heads("1920x1080+1280x720");
    s.input(Input::Motion { x: 300.0, y: 300.0 });
    let left = s.window();
    s.input(Input::Motion { x: 2500.0, y: 300.0 });
    let right = s.window();
    let place = |s: &Stroma, id: u64| s.windows().into_iter().find(|w| w.id == id).unwrap().place;
    let (l0, r0) = (place(&s, left), place(&s, right));
    s.client(&["--bar", "40"]);
    s.settle();
    assert_eq!(place(&s, left), l0, "the other screen's window moved");
    assert!(place(&s, right)[1] >= r0[1] + 40.0, "the bar's screen kept no room for it: {:?} → {:?}", r0, place(&s, right));
}

/// Locked, every screen hides the session: one with a lock surface shows
/// it, one without shows black. A press on the lock surface reaches it.
#[test]
fn locked_every_head_hides_the_session() {
    const ORANGE: [u8; 3] = [0xc0, 0x60, 0x40];
    let mut s = Stroma::start_heads("1920x1080+1280x720");
    s.input(Input::Motion { x: 2500.0, y: 300.0 });
    s.client(&["--colour", "c06040"]);
    s.settle();
    assert_eq!(s.pixel_of("STROMA-2", 640.0, 360.0), ORANGE);
    // The test client covers the first screen only.
    let lock = s.client(&["--lock", "--colour", "2040a0"]);
    lock.wait_for("locked", Duration::from_secs(5));
    s.settle();
    assert_eq!(s.pixel_of("STROMA-2", 100.0, 100.0), [0, 0, 0], "the second screen shows the session while locked");
    assert_eq!(s.pixel_of("STROMA-1", 100.0, 100.0), [0x20, 0x40, 0xa0], "the lock surface not on the first screen");
    s.input(Input::Motion { x: 500.0, y: 500.0 });
    s.input(Input::Button { button: 272, pressed: true });
    lock.wait_for("unlocked", Duration::from_secs(2));
    s.input(Input::Button { button: 272, pressed: false });
    s.settle();
    assert_eq!(s.pixel_of("STROMA-2", 640.0, 360.0), ORANGE, "the session back");
}

/// A window asking to be maximized before its first commit (GTK 4, a
/// window remembered maximized: Hylki) is placed and shown as any other:
/// the request answered before that commit had made it look configured,
/// so it was never placed, never shown, never listed.
#[test]
fn a_window_maximized_before_its_first_commit_is_shown() {
    const ORANGE: [u8; 3] = [0xc0, 0x60, 0x40];
    let mut s = Stroma::start_heads("1280x720");
    let _w = s.client(&["--maximized", "--colour", "c06040"]);
    s.settle();
    let w = s.windows().into_iter().next().expect("the window listed");
    assert!(w.rect[2] > 100.0 && w.rect[3] > 100.0, "given a size: {:?}", w.rect);
    let (x, y) = (w.rect[0] + w.rect[2] / 2.0, w.rect[1] + w.rect[3] / 2.0);
    assert_eq!(s.pixel_of("STROMA-1", x, y), ORANGE, "drawn");
}

/// A window that takes its picture away and comes back fullscreen, as
/// gamescope does when its game replaces its launcher (Akusen, 2026-12-09,
/// Guild Wars 2), is placed again and shown: the unmap, which Smithay
/// takes as a reset in the same commit, used to be seen after the new
/// first configure had gone, so the window was never placed again and
/// stayed a 40 × 28 frame at the pointer.
#[test]
fn a_window_unmapped_and_back_fullscreen_is_shown() {
    const ORANGE: [u8; 3] = [0xc0, 0x60, 0x40];
    let mut s = Stroma::start_heads("1280x720");
    let w = s.client(&["--remap", "--colour", "c06040"]);
    w.wait_for("remapping", Duration::from_secs(5));
    s.settle();
    let listed = s.windows().into_iter().next().expect("the window listed again");
    assert!(listed.fullscreen, "fullscreen as asked: {listed:?}");
    assert_eq!(listed.rect, [0.0, 0.0, 1280.0, 720.0], "its whole monitor");
    assert_eq!(s.pixel_of("STROMA-1", 640.0, 360.0), ORANGE, "drawn");
}

/// A window asking to be fullscreen before it is shown, as a game does,
/// covers its whole monitor, the bar over it included, and is told the
/// monitor's size; the other monitor goes on as it was.
#[test]
fn a_fullscreen_window_covers_its_monitor_and_its_bar() {
    const ORANGE: [u8; 3] = [0xc0, 0x60, 0x40];
    let mut s = Stroma::start_heads("1920x1080+1280x720");
    s.input(Input::Motion { x: 2500.0, y: 300.0 });
    s.client(&["--bar", "40", "--colour", "20a040"]);
    s.settle();
    let game = s.client(&["--fullscreen", "--colour", "c06040"]);
    s.settle();
    let _ = game;
    let w = s.windows().into_iter().find(|w| w.fullscreen).expect("a fullscreen window");
    assert_eq!([w.rect[2], w.rect[3]], [1280.0, 720.0], "told the monitor's size");
    assert_eq!(s.pixel_of("STROMA-2", 5.0, 5.0), ORANGE, "the bar shows over a fullscreen window");
    assert_eq!(s.pixel_of("STROMA-2", 1275.0, 715.0), ORANGE, "not to the far corner");
    assert_ne!(s.pixel_of("STROMA-1", 5.0, 5.0), ORANGE, "the other monitor covered too");
    // The pointer over the bar's place reaches the window, not the bar.
    s.input(Input::Motion { x: 2000.0, y: 10.0 });
    s.input(Input::Button { button: 272, pressed: true });
    s.input(Input::Button { button: 272, pressed: false });
    assert_eq!(s.focused(), Some(w.id));
}

/// `toggle-fullscreen` takes the focused window over its monitor and back
/// to its place in the tiles.
#[test]
fn toggle_fullscreen_goes_and_comes_back() {
    let mut s = Stroma::start();
    let id = s.window();
    let place = |s: &Stroma| s.windows().into_iter().find(|w| w.id == id).unwrap();
    let before = place(&s);
    s.act(Action::ToggleFullscreen);
    s.settle();
    let full = place(&s);
    assert!(full.fullscreen);
    assert_eq!([full.place[0], full.place[1], full.place[2], full.place[3]], [0.0, 0.0, 1920.0, 1080.0]);
    s.act(Action::ToggleFullscreen);
    s.settle();
    let back = place(&s);
    assert!(!back.fullscreen);
    assert_eq!(back.place, before.place);
}

/// A monitor showing a fullscreen window is drawn for that window and the
/// overlay, not for what changes elsewhere or under it: a bar animating on
/// the other monitor no longer redraws it, and a bar under it is not told
/// to draw. With every change redrawing every monitor, a game's monitor
/// flipped at its full rate and variable refresh had nothing to follow
/// (2026-12-01).
#[test]
fn a_fullscreen_window_rests_its_monitor_from_what_it_hides() {
    let mut s = Stroma::start_heads("1920x1080+1920x1080");
    s.window();
    s.act(Action::ToggleFullscreen);
    s.settle();
    let frames = |s: &Stroma| s.monitors().iter().map(|m| m.frames).collect::<Vec<_>>();
    // A bar on the other monitor (the pointer's), animating.
    s.input(Input::Motion { x: 2500.0, y: 500.0 });
    let other = s.client(&["--bar", "40", "--animate", "1"]);
    let before = frames(&s);
    other.wait_for("animated", Duration::from_secs(10));
    let after = frames(&s);
    assert!(after[1] - before[1] > 30, "the other monitor drew {} frames for its bar", after[1] - before[1]);
    assert!(after[0] - before[0] <= 3, "the fullscreen monitor drew {} frames for the other's bar", after[0] - before[0]);
    // A bar under the fullscreen window: never told to draw.
    s.input(Input::Motion { x: 500.0, y: 500.0 });
    let under = s.client(&["--bar", "40", "--animate", "1"]);
    std::thread::sleep(Duration::from_millis(1200));
    assert!(!under.said("animated"), "a bar under a fullscreen window was told to draw");
}

/// A surface's change redraws its own monitor only: a bar animating on one
/// monitor leaves the other at rest. Every change once redrew every
/// monitor, Bioma's organisms on one keeping both at full rate.
#[test]
fn a_bar_animating_on_one_monitor_leaves_the_other_at_rest() {
    let mut s = Stroma::start_heads("1920x1080+1920x1080");
    s.input(Input::Motion { x: 2500.0, y: 500.0 });
    let bar = s.client(&["--bar", "40", "--animate", "1"]);
    let before: Vec<u64> = s.monitors().iter().map(|m| m.frames).collect();
    bar.wait_for("animated", Duration::from_secs(10));
    let after: Vec<u64> = s.monitors().iter().map(|m| m.frames).collect();
    assert!(after[1] - before[1] > 30, "the bar's monitor drew {} frames", after[1] - before[1]);
    assert!(after[0] - before[0] <= 3, "the other monitor drew {} frames", after[0] - before[0]);
}

/// What a shell's surfaces draw on one beat is one frame of their monitor,
/// though they commit one after the other: the frame begun at the first's
/// commit was made again for the second's.
#[test]
fn a_shells_surfaces_on_one_beat_are_drawn_in_one_frame() {
    let mut s = Stroma::start_with(&[("STROMA_HEADLESS_HZ", "165".as_ref())]);
    let a = s.client(&["--bar", "40", "--animate", "4", "--beat", "50"]);
    let b = s.client(&["--bar", "30", "--animate", "4", "--beat", "50", "--behind", "700"]);
    std::thread::sleep(Duration::from_secs(1));
    let before = s.frames();
    std::thread::sleep(Duration::from_secs(2));
    let drawn = s.frames() - before;
    for c in [a, b] {
        c.wait_for("animated", Duration::from_secs(10));
    }
    // Forty beats; a busy machine may part a few.
    assert!((36..=56).contains(&drawn), "{drawn} frames for forty beats of two bars");
}

/// A window drawing on one monitor leaves the other at rest, tiled or
/// floating: a page that animates in a browser kept every monitor at its
/// full rate (2026-12-16). In the overview, where it may show on more than
/// its own, every monitor still follows it.
#[test]
fn a_window_drawing_on_one_monitor_leaves_the_other_at_rest() {
    let mut s = Stroma::start_heads("1920x1080+1920x1080");
    s.input(Input::Motion { x: 2500.0, y: 500.0 });
    s.window();
    s.input(Input::Motion { x: 500.0, y: 500.0 });
    let frames = |s: &Stroma| s.monitors().iter().map(|m| m.frames).collect::<Vec<_>>();
    for floating in [false, true] {
        let page = s.client(&["--animate", "3"]);
        if floating {
            s.act(Action::ToggleFloating);
        }
        // Opened, and its neighbours in their places.
        std::thread::sleep(Duration::from_millis(1200));
        let before = frames(&s);
        std::thread::sleep(Duration::from_secs(1));
        let after = frames(&s);
        assert!(after[0] - before[0] > 30, "floating {floating}: its monitor drew {} frames", after[0] - before[0]);
        assert!(after[1] - before[1] <= 3, "floating {floating}: the other monitor drew {} frames", after[1] - before[1]);
        page.wait_for("animated", Duration::from_secs(10));
    }
}

/// A fullscreen window drawing draws its monitor, at its own pace.
#[test]
fn a_fullscreen_window_drawing_draws_its_monitor() {
    let mut s = Stroma::start();
    let game = s.client(&["--animate", "2"]);
    s.act(Action::ToggleFullscreen);
    let drawn: u64 = game.wait_for("animated", Duration::from_secs(10))["animated ".len()..].parse().unwrap();
    assert!(drawn >= 100, "{drawn} frames in two seconds of a fullscreen window");
    assert!(s.windows()[0].fullscreen);
}

impl Stroma {
    /// Started with Xwayland (headless runs without, unless asked), and
    /// its display once it is ready; None where Xwayland is not installed.
    fn start_x11() -> Option<(Stroma, String)> {
        Stroma::start_x11_on("--headless")
    }

    /// The same on the heads `headless` says (`--headless=…`).
    fn start_x11_on(headless: &str) -> Option<(Stroma, String)> {
        let found = std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("Xwayland").is_file()));
        if !found {
            eprintln!("no Xwayland: skipped");
            return None;
        }
        let x = [("STROMA_XWAYLAND", std::ffi::OsStr::new("1"))];
        let s = Stroma::start_full(&x, headless);
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(d) = s.log().lines().find_map(|l| l.split("Xwayland ready: DISPLAY=").nth(1).map(str::to_owned)) {
                return Some((s, d.trim().to_owned()));
            }
            assert!(Instant::now() < until, "Xwayland never ready; the log:\n{}", s.log());
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// A test client on Xwayland's display (`--x11`).
    fn client_x11(&mut self, display: &str, args: &[&str]) -> Client {
        let mut child = Command::new(env!("CARGO_BIN_EXE_stroma-test-client"))
            .arg("--x11")
            .args(args)
            .env_clear()
            .env("DISPLAY", display)
            .stdout(Stdio::piped())
            .spawn()
            .expect("the test client started");
        let out = child.stdout.take().unwrap();
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for l in BufReader::new(out).lines().map_while(Result::ok) {
                let _ = tx.send(l);
            }
        });
        self.clients.push(child);
        Client { lines, first: String::new() }
    }
}

/// An X11 window is one of Stroma's windows: laid out, named by its class,
/// drawn, focused, and closed by Stroma's close (WM_DELETE_WINDOW).
#[test]
fn an_x11_window_is_laid_out_drawn_and_closed() {
    const ORANGE: [u8; 3] = [0xc0, 0x60, 0x40];
    let Some((mut s, display)) = Stroma::start_x11() else { return };
    let x = s.client_x11(&display, &["--colour", "c06040"]);
    x.wait_for("x11 mapped", Duration::from_secs(10));
    s.settle();
    let w = s.windows().into_iter().find(|w| w.app_id.as_deref() == Some("stroma-x11")).expect("the X11 window among Stroma's");
    assert!(w.focused, "a new X11 window takes the focus");
    // Told its place and size in the layout, as X11 windows are.
    let told = x.wait_for("x11 configured", Duration::from_secs(5));
    assert!(told.ends_with(&format!("{} {}", w.rect[2] as i32, w.rect[3] as i32)), "told {told}, laid out {:?}", w.rect);
    assert_eq!(s.pixel(w.place[0] + 50.0, w.place[1] + 50.0), ORANGE);
    s.act(Action::CloseWindow(None));
    x.wait_for("closed", Duration::from_secs(5));
}

/// Every X11 window is seen, also one whose only picture came before X11
/// said whose surface it was: the two come by two sockets, in either order,
/// so many are opened. One left unseen was never told to draw, and stayed
/// so (Spotify, 2026-12-15).
#[test]
fn an_x11_window_drawn_before_it_is_known_is_seen() {
    let Some((mut s, display)) = Stroma::start_x11() else { return };
    for n in 0..16 {
        let x = s.client_x11(&display, &["--colour", "c06040"]);
        x.wait_for("x11 mapped", Duration::from_secs(10));
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            let Reply::Under(lines) = s.ask(Request::Under(Some([500.0, 500.0]))) else { panic!("not what is under a point") };
            if lines.iter().filter(|l| l.contains("stroma-x11") && l.contains(": mapped true")).count() == n + 1 {
                break;
            }
            assert!(Instant::now() < until, "X11 window {} never seen:\n{}", n + 1, lines.join("\n"));
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// On a head at scale 2, X11 works in its pixels: its screen is the head's
/// pixels, a window is told twice its size in the layout and drawn 1:1, a
/// menu X11 puts at (700, 400) is at that pixel, and programs are told 192
/// dpi; at a new scale its screen is still the head's pixels. A game
/// full-screen at 1.25 drew in four fifths of it, X11 told the head's
/// size in the old scale (a user's report, 2026-12-17).
#[test]
fn x11_on_a_scaled_head_works_in_its_pixels() {
    const ORANGE: [u8; 3] = [0xc0, 0x60, 0x40];
    CONFIG.with(|c| *c.borrow_mut() = Some("[[monitor]]\nname = \"STROMA-1\"\nscale = 2\n".into()));
    let Some((mut s, display)) = Stroma::start_x11() else { return };
    assert!(s.log().contains("Xwayland: scale 2"), "{}", s.log());
    let screen = || {
        use x11rb::{connection::Connection as _, protocol::xproto::ConnectionExt as _};
        let (c, n) = x11rb::rust_connection::RustConnection::connect(Some(&display)).expect("Xwayland's display");
        let g = c.get_geometry(c.setup().roots[n].root).unwrap().reply().unwrap();
        (g.width, g.height)
    };
    let until = Instant::now() + Duration::from_secs(5);
    while screen() != (1920, 1080) {
        assert!(Instant::now() < until, "X11's screen {:?}, not the head's pixels", screen());
        std::thread::sleep(Duration::from_millis(50));
    }
    let x = s.client_x11(&display, &["--colour", "c06040"]);
    x.wait_for("x11 mapped", Duration::from_secs(10));
    s.settle();
    let ws = s.windows();
    eprintln!("LOG\n{}", s.log().lines().filter(|l| !l.contains("TRACE")).collect::<Vec<_>>().join("\n"));
    eprintln!("windows {:?}", ws.iter().map(|w| (w.id, w.app_id.clone(), w.place)).collect::<Vec<_>>());
    let w = ws.into_iter().find(|w| w.app_id.as_deref() == Some("stroma-x11")).expect("the X11 window");
    let told = x.wait_for("x11 configured", Duration::from_secs(5));
    assert!(told.ends_with(&format!("{} {}", (w.rect[2] * 2.0) as i32, (w.rect[3] * 2.0) as i32)), "told {told}, laid out {:?}", w.rect);
    s.settle();
    assert_eq!(s.pixel((w.place[0] + 50.0) * 2.0, (w.place[1] + 50.0) * 2.0), ORANGE);
    let menu = s.client_x11(&display, &["--colour", "20a040", "--override", "700", "400"]);
    menu.wait_for("x11 mapped", Duration::from_secs(10));
    s.settle();
    assert_eq!(s.pixel(750.0, 450.0), [0x20, 0xa0, 0x40]);
    assert_ne!(s.pixel(690.0, 390.0), [0x20, 0xa0, 0x40]);
    let settings = s.client_x11(&display, &["--xsettings"]);
    let mut said = Vec::new();
    loop {
        let line = settings.wait_for("xsetting", Duration::from_secs(10));
        if line == "xsettings read" {
            break;
        }
        said.push(line);
    }
    assert!(said.iter().any(|l| l == "xsetting Xft/DPI=196608"), "{said:?}");
    std::fs::write(s.dir.join("config.toml"), "[[monitor]]\nname = \"STROMA-1\"\nscale = 1.25\n").unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while !s.log().contains("Xwayland: scale 1.25") {
        assert!(Instant::now() < until, "never rescaled; the log:\n{}", s.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(screen(), (1920, 1080), "X11's screen at 1.25");
}

/// Text dragged from a Wayland window lands on an X11 window by XDND (a
/// file dragged onto Steam or a game's launcher); the Wayland source hears
/// the drop finished.
#[test]
fn a_wayland_drag_lands_on_an_x11_window() {
    let Some((mut s, display)) = Stroma::start_x11() else { return };
    let target = s.client_x11(&display, &["--xdnd-target", "--colour", "40c060"]);
    target.wait_for("x11 mapped", Duration::from_secs(10));
    s.settle();
    let source = s.client(&["--drag", "--colour", "c06040"]);
    s.settle();
    let windows = s.windows();
    let x = windows.iter().find(|w| w.app_id.as_deref() == Some("stroma-x11")).expect("the X11 window").place;
    let d = windows.iter().find(|w| w.app_id.as_deref() != Some("stroma-x11")).expect("the Wayland window").place;
    let (dx, dy) = (d[0] + 100.0, d[1] + 100.0);
    s.input(Input::Motion { x: dx, y: dy });
    s.input(Input::Button { button: 272, pressed: true });
    source.wait_for("dragging", Duration::from_secs(5));
    let (tx, ty) = (x[0] + x[2] / 2.0, x[1] + x[3] / 2.0);
    for i in 1..=8 {
        let f = f64::from(i) / 8.0;
        s.input(Input::Motion { x: dx + (tx - dx) * f, y: dy + (ty - dy) * f });
    }
    target.wait_for("xdnd entered", Duration::from_secs(5));
    s.input(Input::Motion { x: tx + 5.0, y: ty + 5.0 });
    s.settle();
    s.input(Input::Button { button: 272, pressed: false });
    target.wait_for("x11 dropped stroma", Duration::from_secs(5));
    source.wait_for("drag finished", Duration::from_secs(5));
}

/// Text dragged from an X11 window lands on a Wayland window: the X11
/// program speaks XDND to Smithay's proxy, the Wayland window is offered
/// text/plain, and the X11 program hears its drop taken.
#[test]
fn an_x11_drag_lands_on_a_wayland_window() {
    let Some((mut s, display)) = Stroma::start_x11() else { return };
    let source = s.client_x11(&display, &["--xdnd-source", "fromx11", "--colour", "c06040"]);
    source.wait_for("x11 mapped", Duration::from_secs(10));
    s.settle();
    let target = s.client(&["--accept", "--colour", "40c060"]);
    s.settle();
    let windows = s.windows();
    let x = windows.iter().find(|w| w.app_id.as_deref() == Some("stroma-x11")).expect("the X11 window").place;
    let t = windows.iter().find(|w| w.app_id.as_deref() != Some("stroma-x11")).expect("the Wayland window").place;
    let (sx, sy) = (x[0] + 100.0, x[1] + 100.0);
    s.input(Input::Motion { x: sx, y: sy });
    s.settle();
    s.input(Input::Button { button: 272, pressed: true });
    source.wait_for("x11 dragging", Duration::from_secs(5));
    s.settle();
    let (tx, ty) = (t[0] + t[2] / 2.0, t[1] + t[3] / 2.0);
    for i in 1..=8 {
        let f = f64::from(i) / 8.0;
        s.input(Input::Motion { x: sx + (tx - sx) * f, y: sy + (ty - sy) * f });
        s.settle();
    }
    s.input(Input::Button { button: 272, pressed: false });
    target.wait_for("dropped fromx11", Duration::from_secs(5));
    source.wait_for("x11 drag finished", Duration::from_secs(5));
}

/// X11 programs are told the session's scale and cursor by XSETTINGS, as
/// Umbriel tells them: 96 dpi at scale 1, the cursor theme and size of
/// `[input.cursor]`.
#[test]
fn x11_programs_are_told_the_cursor_and_dpi() {
    CONFIG.with(|c| *c.borrow_mut() = Some("[input.cursor]\ntheme = \"Adwaita\"\nsize = 32\n".into()));
    let Some((mut s, display)) = Stroma::start_x11() else { return };
    let x = s.client_x11(&display, &["--xsettings"]);
    let mut said = Vec::new();
    loop {
        let line = x.wait_for("xsetting", Duration::from_secs(10));
        if line == "xsettings read" {
            break;
        }
        said.push(line);
    }
    for want in ["xsetting Xft/DPI=98304", "xsetting Gtk/CursorThemeName=Adwaita", "xsetting Gtk/CursorThemeSize=32"] {
        assert!(said.iter().any(|l| l == want), "{want} not in {said:?}");
    }
}

/// An override-redirect window (a menu, a tooltip) is drawn where X11 puts
/// it, over the windows, and is not laid out.
#[test]
fn an_x11_menu_is_drawn_where_x11_puts_it() {
    let Some((mut s, display)) = Stroma::start_x11() else { return };
    s.window();
    let menu = s.client_x11(&display, &["--colour", "20a040", "--override", "700", "400"]);
    menu.wait_for("x11 mapped", Duration::from_secs(10));
    s.settle();
    assert_eq!(s.pixel(750.0, 450.0), [0x20, 0xa0, 0x40]);
    assert!(s.windows().iter().all(|w| w.app_id.as_deref() != Some("stroma-x11")), "a menu laid out as a window");
}

/// A dialog keeps the focus while the pointer moves over the window it
/// belongs to: it opens in the middle, the pointer still where the menu
/// that asked for it was, and DaVinci Resolve closes a dialog that loses
/// the focus, so each was gone as the mouse moved (Akusen, 2026-12-15). A
/// press on the window still takes it, and so does the pointer over a
/// window of another program.
#[test]
fn a_dialog_keeps_the_focus_from_the_pointer_over_its_window() {
    const BTN_LEFT: u32 = 0x110;
    let Some((mut s, display)) = Stroma::start_x11() else { return };
    let other = s.window();
    let x = s.client_x11(&display, &["--colour", "c06040", "--transient"]);
    x.wait_for("x11 dialog", Duration::from_secs(10));
    s.settle();
    let find = |s: &Stroma, app: &str| s.windows().into_iter().find(|w| w.app_id.as_deref() == Some(app)).unwrap_or_else(|| panic!("no {app}"));
    let (main, dialog) = (find(&s, "stroma-x11"), find(&s, "stroma-x11-dialog"));
    assert!(dialog.floating && dialog.focused, "a new dialog floats and takes the focus: {dialog:?}");
    let (x0, y0) = (main.rect[0] + 40.0, main.rect[1] + main.rect[3] - 40.0);
    for i in 0..5 {
        s.input(Input::Motion { x: x0 + f64::from(i), y: y0 });
    }
    assert_eq!(s.focused(), Some(dialog.id), "the pointer over its window took the focus from the dialog");
    // Asked for by a press, it is given.
    s.input(Input::Button { button: BTN_LEFT, pressed: true });
    s.input(Input::Button { button: BTN_LEFT, pressed: false });
    assert_eq!(s.focused(), Some(main.id), "a press takes the focus");
    s.input(Input::Motion { x: dialog.rect[0] + 20.0, y: dialog.rect[1] + 20.0 });
    assert_eq!(s.focused(), Some(dialog.id), "the dialog takes it as any window");
    let o = s.windows().into_iter().find(|w| w.id == other).unwrap();
    s.input(Input::Motion { x: o.rect[0] + 20.0, y: o.rect[1] + o.rect[3] - 20.0 });
    assert_eq!(s.focused(), Some(other), "another program's window takes it");
}

/// An X11 window fullscreen from the start: by the state set before it was
/// mapped (Wine's way: Chrono CCG opened in a window, 2026-12-01), or with
/// no decorations at its monitor's size (X11's older way).
#[test]
fn an_x11_window_fullscreen_from_the_start_is() {
    let Some((mut s, display)) = Stroma::start_x11() else { return };
    s.window();
    let full = |s: &Stroma| s.windows().into_iter().find(|w| w.app_id.as_deref() == Some("stroma-x11")).map(|w| w.fullscreen);
    let state = s.client_x11(&display, &["--fullscreen-state"]);
    state.wait_for("x11 mapped", Duration::from_secs(10));
    s.settle();
    assert_eq!(full(&s), Some(true), "fullscreen by its state");
    s.act(Action::CloseWindow(None));
    state.wait_for("closed", Duration::from_secs(5));
    s.settle();
    let sized = s.client_x11(&display, &["--undecorated", "--size", "1920", "1080"]);
    sized.wait_for("x11 mapped", Duration::from_secs(10));
    s.settle();
    assert_eq!(full(&s), Some(true), "fullscreen by its size");
    s.act(Action::CloseWindow(None));
    sized.wait_for("closed", Duration::from_secs(5));
    s.settle();
    // Decorated at the same size, or undecorated smaller: a window.
    let window = s.client_x11(&display, &["--undecorated", "--size", "800", "600"]);
    window.wait_for("x11 mapped", Duration::from_secs(10));
    s.settle();
    assert_eq!(full(&s), Some(false));
}

/// The clipboard both ways between X11 and Wayland: what an X11 program
/// copies a Wayland one pastes, and what a Wayland one copies an X11
/// window holding the keys pastes (Steam's fields, 2026-12-01).
#[test]
fn the_clipboard_goes_both_ways_between_x11_and_wayland() {
    let has = |p: &str| std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|d| d.join(p).is_file()));
    if !has("wl-copy") || !has("wl-paste") {
        return;
    }
    let Some((mut s, display)) = Stroma::start_x11() else { return };
    let wayland = |s: &Stroma, prog: &str, args: &[&str]| {
        Command::new(prog)
            .args(args)
            .env_clear()
            .env("XDG_RUNTIME_DIR", &s.dir)
            .env("WAYLAND_DISPLAY", &s.display)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("started")
    };
    // X11 to Wayland.
    let x = s.client_x11(&display, &["--copy", "from X11"]);
    x.wait_for("x11 mapped", Duration::from_secs(10));
    s.settle();
    let out = wayland(&s, "wl-paste", &["--no-newline"]).wait_with_output().expect("pasted");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "from X11", "wl-paste said {:?}", String::from_utf8_lossy(&out.stderr));
    s.act(Action::CloseWindow(None));
    x.wait_for("closed", Duration::from_secs(5));
    // Wayland to X11: copied, then pasted in an X11 window with the keys.
    let mut copier = wayland(&s, "wl-copy", &["--foreground", "from Wayland"]);
    std::thread::sleep(Duration::from_millis(500));
    let x = s.client_x11(&display, &["--paste"]);
    let pasted = x.wait_for("pasted", Duration::from_secs(10));
    let _ = copier.kill();
    assert_eq!(pasted, "pasted from Wayland");
}

/// A menu painted again shows its new picture: Xwayland sends it once the
/// menu's surface is told it may draw, and a menu never told stayed at its
/// first picture (Steam's menus all black, 2026-12-01).
#[test]
fn an_x11_menu_painted_again_shows_it() {
    let Some((mut s, display)) = Stroma::start_x11() else { return };
    s.window();
    let menu = s.client_x11(&display, &["--colour", "000000", "--override", "700", "400", "--repaint", "20a040"]);
    menu.wait_for("x11 repainted", Duration::from_secs(10));
    std::thread::sleep(Duration::from_millis(300));
    s.settle();
    assert_eq!(s.pixel(750.0, 450.0), [0x20, 0xa0, 0x40]);
}

/// The root's _NET_ACTIVE_WINDOW is the X11 window holding the keys, and
/// none while a Wayland window has them. Wine takes it as the foreground:
/// Smithay wrote the root there, Wine's desktop, and a game got no raw
/// input or controller (Crimson Desert, 2026-12-02).
#[test]
fn the_active_x11_window_is_the_one_with_the_keys() {
    use x11rb::{
        connection::Connection as _,
        protocol::xproto::{AtomEnum, ConnectionExt as _},
    };
    let Some((mut s, display)) = Stroma::start_x11() else { return };
    let x = s.client_x11(&display, &["--colour", "c06040"]);
    x.wait_for("x11 mapped", Duration::from_secs(10));
    s.settle();
    let (c, screen) = x11rb::rust_connection::RustConnection::connect(Some(&display)).expect("Xwayland's display");
    let root = c.setup().roots[screen].root;
    let net_active = c.intern_atom(false, b"_NET_ACTIVE_WINDOW").unwrap().reply().unwrap().atom;
    let active = || -> u32 {
        std::thread::sleep(Duration::from_millis(300));
        c.get_property(false, root, net_active, AtomEnum::WINDOW, 0, 1).unwrap().reply().unwrap().value32().and_then(|mut v| v.next()).unwrap_or(0)
    };
    let class = |w: u32| -> String {
        let r = c.get_property(false, w, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 64).unwrap().reply().unwrap();
        String::from_utf8_lossy(&r.value).into_owned()
    };
    let first = active();
    assert!(first != root && class(first).contains("stroma-x11"), "active {first:#x}, the root {root:#x}");
    let x11 = s.windows().into_iter().find(|w| w.app_id.as_deref() == Some("stroma-x11")).expect("the X11 window").id;
    s.window();
    assert_eq!(active(), 0, "a Wayland window has the keys");
    s.act(Action::FocusWindow(x11));
    s.settle();
    assert_eq!(active(), first, "the X11 window has the keys again");
}

/// Wine's dialog with no owner names no parent, and Wine disables the
/// window it belongs to (its Motif hints then have no function to close
/// it). Focusing that window, by a click or the pointer over it, leaves
/// the keys with the dialog and the dialog over it; Wine is told to take
/// the focus at X's time, not none (Wine drops that while another of its
/// windows is its foreground). Enabled again, the window takes the keys and
/// comes over the dialog. LPI Hub under Wine, a user's report 2026-12-16.
#[test]
fn a_disabled_wine_window_leaves_the_keys_with_its_dialog() {
    use x11rb::{
        connection::Connection as _,
        protocol::{
            Event,
            xproto::{AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, WindowClass},
        },
        wrapper::ConnectionExt as _,
    };
    CONFIG.with(|c| *c.borrow_mut() = Some("[input]\nfocus-follows-mouse = true\n\n[[rule]]\napp-id = \"stroma-wine\"\nfloating = true\n".into()));
    let Some((s, display)) = Stroma::start_x11() else { return };
    let (c, screen) = x11rb::rust_connection::RustConnection::connect(Some(&display)).expect("Xwayland's display");
    let root = c.setup().roots[screen].root;
    let atom = |n: &[u8]| c.intern_atom(false, n).unwrap().reply().unwrap().atom;
    let (protocols, take_focus, motif) = (atom(b"WM_PROTOCOLS"), atom(b"WM_TAKE_FOCUS"), atom(b"_MOTIF_WM_HINTS"));
    const MOVE: u32 = 4;
    const RESIZE: u32 = 2;
    const CLOSE: u32 = 0x20;
    // As Wine's: the focus taken by the window itself (no input hint,
    // WM_TAKE_FOCUS), functions and decorations in the Motif hints.
    let make = |w: u32, h: u16, colour: u32, functions: u32| -> u32 {
        let win = c.generate_id().unwrap();
        let aux = CreateWindowAux::new().background_pixel(colour).event_mask(EventMask::STRUCTURE_NOTIFY | EventMask::FOCUS_CHANGE);
        c.create_window(x11rb::COPY_DEPTH_FROM_PARENT, win, root, 0, 0, w as u16, h, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
        c.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, b"stroma-wine\0stroma-wine\0").unwrap();
        c.change_property32(PropMode::REPLACE, win, AtomEnum::WM_HINTS, AtomEnum::WM_HINTS, &[1, 0, 0, 0, 0, 0, 0, 0, 0]).unwrap();
        c.change_property32(PropMode::REPLACE, win, protocols, AtomEnum::ATOM, &[take_focus]).unwrap();
        c.change_property32(PropMode::REPLACE, win, motif, motif, &[3, functions, 0x1a, 0, 0]).unwrap();
        win
    };
    let main = make(600, 400, 0x00c0_6040, MOVE | RESIZE);
    c.map_window(main).unwrap();
    c.flush().unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    while s.windows().len() < 1 {
        assert!(Instant::now() < until, "no main window; the log:\n{}", s.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    let dialog = make(300, 150, 0x0020_40c0, MOVE | CLOSE);
    c.map_window(dialog).unwrap();
    c.flush().unwrap();
    while s.windows().len() < 2 {
        assert!(Instant::now() < until, "no dialog; the log:\n{}", s.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    s.settle();
    let ws = s.windows();
    let by_size = |w: f64| ws.iter().find(|x| (x.rect[2] - w).abs() < 1.0).map(|x| (x.id, x.rect)).expect("the window");
    let ((main_id, m), (dialog_id, d)) = (by_size(600.0), by_size(300.0));
    assert_eq!(s.focused(), Some(dialog_id), "a new window has the focus");
    // Told to take the focus at a time.
    std::thread::sleep(Duration::from_millis(300));
    let mut timed = false;
    while let Some(e) = c.poll_for_event().unwrap() {
        if let Event::ClientMessage(e) = e
            && e.window == dialog
            && e.type_ == protocols
        {
            let data = e.data.as_data32();
            timed |= data[0] == take_focus && data[1] != 0;
        }
    }
    assert!(timed, "WM_TAKE_FOCUS at no time; the log:\n{}", s.log());
    let centre = (d[0] + d[2] / 2.0, d[1] + d[3] / 2.0);
    let blue = [0x20, 0x40, 0xc0];
    // The main window focused by hand, then the pointer over it.
    s.act(Action::FocusWindow(main_id));
    s.settle();
    assert_eq!(s.focused(), Some(dialog_id), "a disabled window took the keys");
    assert_eq!(s.pixel(centre.0, centre.1), blue, "the dialog under its window");
    s.input(Input::Motion { x: m[0] + 20.0, y: m[1] + 20.0 });
    s.input(Input::Motion { x: m[0] + 24.0, y: m[1] + 22.0 });
    s.settle();
    assert_eq!(s.focused(), Some(dialog_id), "the pointer gave a disabled window the keys");
    assert_eq!(s.pixel(centre.0, centre.1), blue, "the dialog under its window");
    // Enabled again: the window takes the keys, and comes over.
    c.change_property32(PropMode::REPLACE, main, motif, motif, &[3, MOVE | RESIZE | CLOSE, 0x1a, 0, 0]).unwrap();
    c.flush().unwrap();
    std::thread::sleep(Duration::from_millis(200));
    s.act(Action::FocusWindow(main_id));
    s.settle();
    assert_eq!(s.focused(), Some(main_id));
    assert_eq!(s.pixel(centre.0, centre.1), [0xc0, 0x60, 0x40], "an enabled window still under the dialog");
}

/// A window that takes the focus itself (no input hint, WM_TAKE_FOCUS)
/// and is told to and does not, still gets X's focus while it holds the
/// keys, the first time and when come back to from a Wayland window. A
/// Proton game in fullscreen took no key after a switch away and back:
/// X's focus stayed on nothing (Rogue Trader, a tester's report
/// 2026-12-18). It starts iconic, as that one did, and is told it is
/// shown: Stroma minimizes nothing.
#[test]
fn an_x11_window_that_does_not_take_the_focus_is_given_it() {
    use x11rb::{
        connection::Connection as _,
        protocol::xproto::{AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, WindowClass},
        wrapper::ConnectionExt as _,
    };
    let Some((mut s, display)) = Stroma::start_x11() else { return };
    let (c, screen) = x11rb::rust_connection::RustConnection::connect(Some(&display)).expect("Xwayland's display");
    let root = c.setup().roots[screen].root;
    let atom = |n: &[u8]| c.intern_atom(false, n).unwrap().reply().unwrap().atom;
    let (protocols, take_focus, wm_state, net_state, hidden) =
        (atom(b"WM_PROTOCOLS"), atom(b"WM_TAKE_FOCUS"), atom(b"WM_STATE"), atom(b"_NET_WM_STATE"), atom(b"_NET_WM_STATE_HIDDEN"));
    let win = c.generate_id().unwrap();
    let aux = CreateWindowAux::new().background_pixel(0x00c0_6040).event_mask(EventMask::STRUCTURE_NOTIFY | EventMask::FOCUS_CHANGE);
    c.create_window(x11rb::COPY_DEPTH_FROM_PARENT, win, root, 0, 0, 600, 400, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
    c.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, b"stroma-game\0stroma-game\0").unwrap();
    // Input and initial state given: no input, iconic.
    c.change_property32(PropMode::REPLACE, win, AtomEnum::WM_HINTS, AtomEnum::WM_HINTS, &[1 | 2, 0, 3, 0, 0, 0, 0, 0, 0]).unwrap();
    c.change_property32(PropMode::REPLACE, win, protocols, AtomEnum::ATOM, &[take_focus]).unwrap();
    c.map_window(win).unwrap();
    c.flush().unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    while s.windows().is_empty() {
        assert!(Instant::now() < until, "no window; the log:\n{}", s.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    s.settle();
    let game = s.windows()[0].id;
    let focus = || -> u32 {
        std::thread::sleep(Duration::from_millis(400));
        c.get_input_focus().unwrap().reply().unwrap().focus
    };
    assert_eq!(focus(), win, "X's focus on nothing; the log:\n{}", s.log());
    let state = c.get_property(false, win, wm_state, wm_state, 0, 2).unwrap().reply().unwrap().value32().and_then(|mut v| v.next());
    assert_eq!(state, Some(1), "WM_STATE not Normal");
    let states: Vec<u32> = c.get_property(false, win, net_state, AtomEnum::ATOM, 0, 32).unwrap().reply().unwrap().value32().map(|v| v.collect()).unwrap_or_default();
    assert!(!states.contains(&hidden), "a shown window said hidden");
    // Away to a Wayland window, and back.
    s.window();
    assert_ne!(focus(), win, "a Wayland window has the keys");
    s.act(Action::FocusWindow(game));
    s.settle();
    assert_eq!(focus(), win, "X's focus on nothing after coming back; the log:\n{}", s.log());
}

/// An X11 window that draws its own shadow says how wide it is
/// (_GTK_FRAME_EXTENTS): its geometry, not the shadow, fills its tile, as
/// Mutter and KWin place it; told none any more (maximized by its own
/// button), it is its tile exactly. OnlyOffice drew its shadow inside its
/// tile, a margin all around (a user's report, 2026-12-17).
#[test]
fn an_x11_window_s_shadow_lies_outside_its_tile() {
    use x11rb::{
        connection::Connection as _,
        protocol::xproto::{AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, CreateWindowAux, PropMode, WindowClass},
        wrapper::ConnectionExt as _,
    };
    let Some((s, display)) = Stroma::start_x11() else { return };
    let (c, screen) = x11rb::rust_connection::RustConnection::connect(Some(&display)).expect("Xwayland's display");
    let root = c.setup().roots[screen].root;
    let extents = c.intern_atom(false, b"_GTK_FRAME_EXTENTS").unwrap().reply().unwrap().atom;
    let win = c.generate_id().unwrap();
    c.create_window(x11rb::COPY_DEPTH_FROM_PARENT, win, root, 0, 0, 400, 300, 0, WindowClass::INPUT_OUTPUT, 0, &CreateWindowAux::new().background_pixel(0x0030_6090)).unwrap();
    c.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, b"stroma-shadow\0stroma-shadow\0").unwrap();
    // Left, right, top, bottom.
    c.change_property32(PropMode::REPLACE, win, extents, AtomEnum::CARDINAL, &[20, 20, 10, 30]).unwrap();
    c.map_window(win).unwrap();
    c.flush().unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    while s.windows().is_empty() {
        assert!(Instant::now() < until, "no window; the log:\n{}", s.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    s.settle();
    std::thread::sleep(Duration::from_millis(300));
    let r = s.windows()[0].rect;
    let geometry = || {
        let g = c.get_geometry(win).unwrap().reply().unwrap();
        let at = c.translate_coordinates(win, root, 0, 0).unwrap().reply().unwrap();
        (i32::from(at.dst_x), i32::from(at.dst_y), i32::from(g.width), i32::from(g.height))
    };
    let tile = (r[0].round() as i32, r[1].round() as i32, r[2].round() as i32, r[3].round() as i32);
    assert_eq!(geometry(), (tile.0 - 20, tile.1 - 10, tile.2 + 40, tile.3 + 40), "tile {tile:?}");
    // No shadow any more, and drawn again: its tile exactly.
    c.change_property32(PropMode::REPLACE, win, extents, AtomEnum::CARDINAL, &[0, 0, 0, 0]).unwrap();
    c.change_window_attributes(win, &ChangeWindowAttributesAux::new().background_pixel(0x0090_6030)).unwrap();
    c.clear_area(true, win, 0, 0, 0, 0).unwrap();
    c.flush().unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while geometry() != tile {
        assert!(Instant::now() < until, "{:?}, tile {tile:?}; the log:\n{}", geometry(), s.log());
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn press(s: &Stroma, held: &[u32], key: u32) {
    for k in held {
        s.key(*k, true);
    }
    s.key(key, true);
    s.key(key, false);
    for k in held.iter().rev() {
        s.key(*k, false);
    }
}

fn active_room(s: &Stroma) -> u64 {
    match s.ask(Request::Monitors) {
        Reply::Monitors(m) => m[0].active_room,
        r => panic!("{r:?}"),
    }
}

/// The default keys as Akusen listed them: windows stacked in a column and
/// out again, focus up and down inside it, a column maximized, rooms by the
/// wheel and by number.
#[test]
fn the_default_keys_stack_maximize_and_go_between_rooms() {
    const UP: u32 = 103;
    const BRACKET_LEFT: u32 = 26;
    const BRACKET_RIGHT: u32 = 27;
    const F: u32 = 33;
    const ONE: u32 = 2;
    let mut s = Stroma::start();
    let first = s.window();
    let second = s.window();
    let of = |s: &Stroma, id: u64| s.windows().into_iter().find(|w| w.id == id).unwrap();
    // Super+[: the second into the first's column, under it.
    press(&s, &[SUPER], BRACKET_LEFT);
    s.settle();
    let (a, b) = (of(&s, first), of(&s, second));
    assert_eq!((a.column, b.column), (1, 1));
    assert_eq!((a.row, b.row), (1, 2));
    // Super+Up: the focus to the window above.
    press(&s, &[SUPER], UP);
    assert_eq!(s.focused(), Some(first));
    // Super+]: out of the column, to the right.
    press(&s, &[SUPER], BRACKET_RIGHT);
    s.settle();
    assert_eq!((of(&s, second).column, of(&s, first).column), (1, 2));
    // Super+F: its column as wide as the screen, then back.
    let half = of(&s, first).rect[2];
    press(&s, &[SUPER], F);
    s.settle();
    assert!(of(&s, first).rect[2] > half * 1.9, "maximized: {:?}", of(&s, first).rect);
    press(&s, &[SUPER], F);
    s.settle();
    assert_eq!(of(&s, first).rect[2], half);
    // Super and the wheel a notch down: the next room, empty.
    let home = active_room(&s);
    s.key(SUPER, true);
    s.input(Input::Axis { dy: 15.0, steps: 120 });
    s.key(SUPER, false);
    assert_ne!(active_room(&s), home);
    assert_eq!(s.focused(), None);
    // Super+1: the first room again, its window focused.
    press(&s, &[SUPER], ONE);
    assert_eq!(active_room(&s), home);
    assert_eq!(s.focused(), Some(first));
}

/// A mouse button bound is Stroma's: its action runs.
#[test]
fn a_bound_mouse_button_runs_its_action() {
    const BTN_MIDDLE: u32 = 0x112;
    let mut s = Stroma::start_config("[keybinds]\n\"Mod+MouseMiddle\" = \"toggle-maximized\"\n");
    let w = s.window();
    let before = s.windows()[0].rect[2];
    let r = s.windows()[0].rect;
    s.input(Input::Motion { x: r[0] + r[2] / 2.0, y: r[1] + r[3] / 2.0 });
    s.key(SUPER, true);
    s.input(Input::Button { button: BTN_MIDDLE, pressed: true });
    s.input(Input::Button { button: BTN_MIDDLE, pressed: false });
    s.key(SUPER, false);
    s.settle();
    let after = s.windows().into_iter().find(|x| x.id == w).unwrap().rect[2];
    assert!(after > before * 1.9, "{before} → {after}");
}

/// Every window has a ring over its edge: the focused one's lit, from
/// Bioma's rim at the top left to its outline at the bottom right, the
/// others' in the background's colour; it follows the focus.
#[test]
fn the_focused_windows_ring_is_lit_and_follows_the_focus() {
    const BG: [u8; 3] = [0x12, 0x16, 0x0f];
    let mut s = Stroma::start();
    let a = s.window();
    let b = s.window();
    assert_eq!(s.focused(), Some(b));
    let place = |s: &Stroma, id: u64| s.windows().into_iter().find(|w| w.id == id).unwrap().place;
    // The middle of the top edge and of the bottom edge, inside the ring.
    let top = |s: &Stroma, id: u64| {
        let p = place(s, id);
        s.pixel(p[0] + p[2] / 2.0, p[1] + 0.5)
    };
    let bottom = |s: &Stroma, id: u64| {
        let p = place(s, id);
        s.pixel(p[0] + p[2] / 2.0, p[1] + p[3] - 1.5)
    };
    let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(x, y)| x.abs_diff(y) < 6);
    let light = |c: [u8; 3]| c.iter().map(|v| u32::from(*v)).sum::<u32>();
    assert!(near(top(&s, a), BG), "the other window's ring is the background's: {:?}", top(&s, a));
    let (t, b_) = (top(&s, b), bottom(&s, b));
    assert!(!near(t, BG) && light(t) > light(b_), "the focused one's is lit from the top: {t:?} over {b_:?}");
    s.act(Action::FocusColumn(-1));
    assert_eq!(s.focused(), Some(a));
    s.settle();
    assert!(!near(top(&s, a), BG), "lit where the focus went: {:?}", top(&s, a));
    assert!(near(top(&s, b), BG), "put out where it left: {:?}", top(&s, b));
    let r = rest(&s);
    assert_eq!((r.frames, r.wakeups), (0, 0), "at rest: {r:?}");
}

/// Where a colour is on the first screen now: the middle of its pixels,
/// and how many there are.
fn colour_at(s: &Stroma, colour: [u8; 3]) -> Option<(f64, f64, usize)> {
    let shot = s.dir.join("find.png");
    s.ask(Request::Screenshot(shot.to_string_lossy().into_owned()));
    let img = image::open(&shot).unwrap().to_rgb8();
    let (mut sx, mut sy, mut n) = (0u64, 0u64, 0usize);
    for (x, y, p) in img.enumerate_pixels() {
        if p.0.iter().zip(colour).all(|(a, b)| a.abs_diff(b) < 12) {
            (sx, sy, n) = (sx + u64::from(x), sy + u64::from(y), n + 1);
        }
    }
    (n > 0).then(|| (sx as f64 / n as f64, sy as f64 / n as f64, n))
}

/// Three windows in two rooms, coloured, for the overview: (first room's
/// two, the second room's one).
fn three_in_two_rooms(s: &mut Stroma) -> (u64, u64, u64) {
    let new = |s: &mut Stroma, colour: &str| {
        let before: Vec<u64> = s.windows().iter().map(|w| w.id).collect();
        s.client(&["--colour", colour]);
        s.settle();
        s.windows().iter().map(|w| w.id).find(|id| !before.contains(id)).unwrap()
    };
    let a = new(s, "c06040");
    let b = new(s, "40c060");
    s.act(Action::GoToRoom(2));
    let c = new(s, "4060c0");
    s.act(Action::GoToRoom(1));
    s.act(Action::FocusWindow(a));
    s.settle();
    (a, b, c)
}

const RED: [u8; 3] = [0xc0, 0x60, 0x40];
const GREEN: [u8; 3] = [0x40, 0xc0, 0x60];
const BLUE: [u8; 3] = [0x40, 0x60, 0xc0];

/// The overview draws every room back, the second room's window seen
/// beside the first's; at rest nothing moves; a click on a window focuses
/// it, shows its room and leaves; then all rests again.
#[test]
fn the_overview_shows_every_room_and_a_click_chooses() {
    let mut s = Stroma::start();
    let (a, _, c) = three_in_two_rooms(&mut s);
    let (_, _, whole) = colour_at(&s, RED).expect("the first window");
    assert!(colour_at(&s, BLUE).is_none(), "the second room is not shown");
    s.act(Action::ToggleOverview);
    s.settle();
    let (_, _, small) = colour_at(&s, RED).expect("the first window, drawn back");
    assert!(small * 3 < whole, "drawn back: {small} of {whole} pixels");
    let (bx, by, _) = colour_at(&s, BLUE).expect("the second room's window, in the overview");
    let r = rest(&s);
    assert_eq!((r.frames, r.wakeups), (0, 0), "the overview at rest: {r:?}");
    assert_eq!(s.focused(), Some(a));
    s.input(Input::Motion { x: bx, y: by });
    s.input(Input::Button { button: 272, pressed: true });
    s.input(Input::Button { button: 272, pressed: false });
    s.settle();
    assert_eq!(s.focused(), Some(c), "the window clicked has the focus");
    let (_, _, back) = colour_at(&s, BLUE).expect("its room shown");
    assert!(back * 3 > whole, "drawn whole again: {back} of {whole}");
    assert!(colour_at(&s, RED).is_none(), "the first room is not shown now");
    let r = rest(&s);
    assert_eq!((r.frames, r.wakeups), (0, 0), "back at rest: {r:?}");
}

/// In the overview the window under the pointer has the focus, whatever
/// room is shown, which stays (Akusen 2026-12-16: Mod+Q closed one of the
/// room shown, not the one lit). Closed, its room's next has the focus;
/// left with the pointer on nothing, the room shown has it back.
#[test]
fn in_the_overview_the_focus_follows_the_pointer_into_any_room() {
    let mut s = Stroma::start();
    let (a, b, c) = three_in_two_rooms(&mut s);
    let shown = active_room(&s);
    let ids = |s: &Stroma| {
        let mut v: Vec<u64> = s.windows().iter().map(|w| w.id).collect();
        v.sort();
        v
    };
    s.act(Action::ToggleOverview);
    s.settle();
    assert_eq!(s.focused(), Some(a), "opening it moves no focus");
    let (rx, ry, _) = colour_at(&s, RED).unwrap();
    let (bx, by, _) = colour_at(&s, BLUE).expect("the second room's window");
    s.input(Input::Motion { x: bx, y: by });
    s.settle();
    assert_eq!(s.focused(), Some(c), "the one under the pointer");
    assert_eq!(active_room(&s), shown, "the room shown stays");
    let (x, y, _) = colour_at(&s, RED).unwrap();
    assert!((x - rx).abs() < 1.0 && (y - ry).abs() < 1.0, "the map holds still");
    // Off it, on nothing: it keeps the focus until the overview is left.
    s.input(Input::Motion { x: 4.0, y: 540.0 });
    assert_eq!(s.focused(), Some(c));
    s.act(Action::ToggleOverview);
    s.settle();
    assert_eq!((s.focused(), active_room(&s)), (Some(a), shown), "left on nothing: the room shown");
    // Again, and the one lit closed; what is in the room shown is not.
    s.act(Action::ToggleOverview);
    s.settle();
    let (bx, by, _) = colour_at(&s, BLUE).unwrap();
    s.input(Input::Motion { x: bx, y: by });
    s.act(Action::CloseWindow(None));
    s.settle();
    assert_eq!(ids(&s), vec![a, b], "{}", s.log());
    assert_eq!(active_room(&s), shown);
    // Its room is empty: the same keys again close nothing elsewhere.
    s.act(Action::CloseWindow(None));
    s.settle();
    assert_eq!(ids(&s), vec![a, b], "nothing else closed");
    let (gx, gy, _) = colour_at(&s, GREEN).unwrap();
    s.input(Input::Motion { x: gx, y: gy });
    assert_eq!(s.focused(), Some(b));
    // A key moves the focus on, the pointer still: the overview left by
    // a key goes where the key put it.
    s.act(Action::FocusColumn(-1));
    s.settle();
    assert_eq!(s.focused(), Some(a), "the key's");
    s.act(Action::ToggleOverview);
    s.settle();
    assert_eq!(s.focused(), Some(a), "not the one the pointer had been on");
}

/// A room with one column shows it in the middle of the screen, unless
/// the config says otherwise; two columns start at the left as before.
#[test]
fn a_lone_window_stands_in_the_middle() {
    let mut s = Stroma::start();
    let a = s.window();
    let place = |s: &Stroma, id: u64| s.windows().into_iter().find(|w| w.id == id).unwrap().place;
    let p = place(&s, a);
    assert!((p[0] + p[2] / 2.0 - 960.0).abs() < 1.0, "in the middle: {p:?}");
    s.window();
    assert_eq!(place(&s, a)[0], 12.0, "two columns from the left");
    // One Stroma at a time: this one ends before the next starts.
    drop(s);
    let mut s = Stroma::start_config("[layout]\ncenter-single-column = false\n");
    let a = s.window();
    assert_eq!(s.windows().into_iter().find(|w| w.id == a).unwrap().place[0], 12.0, "asked not to");
}

/// A window sent to the scratchpad leaves the screen; Mod and the middle
/// button bring the scratchpad in from the left, over the room, which does
/// not move; a window opened with the pointer over it goes in it; hidden
/// again, the room's window has the focus back, and all rests.
#[test]
fn the_scratchpad_comes_in_from_the_left_over_the_room() {
    const KEY_LEFTMETA: u32 = 125;
    const BTN_MIDDLE: u32 = 274;
    let mut s = Stroma::start();
    let new = |s: &mut Stroma, colour: &str| {
        let before: Vec<u64> = s.windows().iter().map(|w| w.id).collect();
        s.client(&["--colour", colour]);
        s.settle();
        s.windows().iter().map(|w| w.id).find(|id| !before.contains(id)).unwrap()
    };
    let a = new(&mut s, "c06040");
    let b = new(&mut s, "4060c0");
    s.act(Action::SendToScratchpad);
    s.settle();
    assert!(colour_at(&s, BLUE).is_none(), "sent away");
    assert_eq!(s.focused(), Some(a));
    let (rx, ry, red) = colour_at(&s, RED).unwrap();
    // Mod + middle button, the pointer on the room's window.
    s.input(Input::Motion { x: rx, y: ry });
    s.input(Input::Key { code: KEY_LEFTMETA, pressed: true });
    s.input(Input::Button { button: BTN_MIDDLE, pressed: true });
    s.input(Input::Button { button: BTN_MIDDLE, pressed: false });
    s.input(Input::Key { code: KEY_LEFTMETA, pressed: false });
    s.settle();
    let (bx, _, _) = colour_at(&s, BLUE).expect("the scratchpad shown");
    assert!(bx < 960.0, "on the left: {bx}");
    assert_eq!(s.focused(), Some(b));
    let place = |s: &Stroma, id: u64| s.windows().into_iter().find(|w| w.id == id).unwrap().place;
    assert!(place(&s, a)[0] > 400.0, "the room's lone window stays in the middle: {:?}", place(&s, a));
    let (_, _, red_now) = colour_at(&s, RED).unwrap();
    assert!(red_now < red, "covered in part, not moved");
    // Opened with the pointer over the scratchpad: in it.
    s.input(Input::Motion { x: 200.0, y: 540.0 });
    let c = new(&mut s, "40c060");
    assert_ne!(s.windows().into_iter().find(|w| w.id == c).unwrap().room, s.windows().into_iter().find(|w| w.id == a).unwrap().room, "in the scratchpad");
    s.act(Action::ToggleScratchpad);
    s.settle();
    assert!(colour_at(&s, BLUE).is_none() && colour_at(&s, GREEN).is_none(), "hidden");
    assert_eq!(s.focused(), Some(a), "the focus back");
    let r = rest(&s);
    assert_eq!((r.frames, r.wakeups), (0, 0), "at rest: {r:?}");
}

/// The scratchpad from the keyboard alone, for a laptop with no mouse:
/// Mod+Ctrl+` sends the focused window into it, Mod+` shows it and hides
/// it again.
#[test]
fn the_scratchpad_answers_the_keyboard_alone() {
    const KEY_LEFTMETA: u32 = 125;
    const KEY_LEFTCTRL: u32 = 29;
    const KEY_GRAVE: u32 = 41;
    let mut s = Stroma::start();
    let chord = |s: &Stroma, keys: &[u32]| {
        for k in keys {
            s.input(Input::Key { code: *k, pressed: true });
        }
        for k in keys.iter().rev() {
            s.input(Input::Key { code: *k, pressed: false });
        }
    };
    s.client(&["--colour", "c06040"]);
    s.settle();
    s.client(&["--colour", "4060c0"]);
    s.settle();
    chord(&s, &[KEY_LEFTMETA, KEY_LEFTCTRL, KEY_GRAVE]);
    s.settle();
    assert!(colour_at(&s, BLUE).is_none(), "sent into the scratchpad");
    chord(&s, &[KEY_LEFTMETA, KEY_GRAVE]);
    s.settle();
    assert!(colour_at(&s, BLUE).is_some(), "the scratchpad shown");
    chord(&s, &[KEY_LEFTMETA, KEY_GRAVE]);
    s.settle();
    assert!(colour_at(&s, BLUE).is_none(), "hidden again");
}

/// Mod+Shift+` steps the scratchpad through a third of the screen, half,
/// two thirds and all of it, then a third again, its window as wide as it
/// (Akusen, 2026-12-21); hidden, the key shows it as it is.
#[test]
fn the_scratchpad_cycles_its_size() {
    const KEY_LEFTMETA: u32 = 125;
    const KEY_LEFTSHIFT: u32 = 42;
    const KEY_GRAVE: u32 = 41;
    let mut s = Stroma::start();
    let chord = |s: &Stroma, keys: &[u32]| {
        for k in keys {
            s.input(Input::Key { code: *k, pressed: true });
        }
        for k in keys.iter().rev() {
            s.input(Input::Key { code: *k, pressed: false });
        }
    };
    s.client(&["--colour", "4060c0"]);
    s.settle();
    s.act(Action::SendToScratchpad);
    s.settle();
    assert!(colour_at(&s, BLUE).is_none(), "sent into the hidden scratchpad");
    let width = |s: &Stroma| s.windows().into_iter().map(|w| w.rect[2]).fold(0.0, f64::max);
    chord(&s, &[KEY_LEFTMETA, KEY_LEFTSHIFT, KEY_GRAVE]);
    s.settle();
    assert!(colour_at(&s, BLUE).is_some(), "hidden, the key shows it");
    let third = width(&s);
    let mut seen = vec![third];
    for _ in 0..4 {
        chord(&s, &[KEY_LEFTMETA, KEY_LEFTSHIFT, KEY_GRAVE]);
        s.settle();
        seen.push(width(&s));
    }
    assert!(seen[0] < seen[1] && seen[1] < seen[2] && seen[2] < seen[3], "a third, half, two thirds, all: {seen:?}");
    assert!(seen[3] > 1800.0, "all of the 1920 screen, but its gaps: {seen:?}");
    assert!((seen[1] / seen[0] - 1.5).abs() < 0.1, "half is half again a third: {seen:?}");
    assert!((seen[4] - seen[0]).abs() < 1.0, "and a third again: {seen:?}");
    let r = rest(&s);
    assert_eq!((r.frames, r.wakeups), (0, 0), "at rest: {r:?}");
}

/// A bind names its key by place, as Bioma's Keybinds page records it:
/// Mod+Grave is the key under Escape whatever the layout gives there,
/// `backslash` in Italian, `dead_grave` in US international (Akusen's
/// laptop and desktop, 2026-12-15). A letter stays the letter.
#[test]
fn a_bind_by_place_answers_any_layout() {
    const KEY_LEFTMETA: u32 = 125;
    const KEY_GRAVE: u32 = 41;
    for (layout, variant) in [("it", ""), ("us", "intl")] {
        let mut s = Stroma::start_config(&format!("[input.keyboard]\nlayout = \"{layout}\"\nvariant = \"{variant}\"\n"));
        s.client(&["--colour", "4060c0"]);
        s.settle();
        s.act(Action::SendToScratchpad);
        s.settle();
        assert!(colour_at(&s, BLUE).is_none(), "{layout} {variant}: sent into the scratchpad");
        s.input(Input::Key { code: KEY_LEFTMETA, pressed: true });
        s.input(Input::Key { code: KEY_GRAVE, pressed: true });
        s.input(Input::Key { code: KEY_GRAVE, pressed: false });
        s.input(Input::Key { code: KEY_LEFTMETA, pressed: false });
        s.settle();
        assert!(colour_at(&s, BLUE).is_some(), "{layout} {variant}: Mod and the key under Escape show the scratchpad");
    }
}

/// The scratchpad's lens bends the wallpaper under it, not only the
/// windows: over vertical stripes, near its right edge the stripes are
/// moved, where the frost-less glass would let them through straight
/// (Akusen, 2026-12-07: "il glass del pannello scratchpad non distorce il
/// wallpaper").
#[test]
fn the_scratchpads_lens_bends_the_wallpaper() {
    CONFIG.with(|c| *c.borrow_mut() = Some("[scratchpad]\nglass = \"lens\"\n".into()));
    let mut s = Stroma::start();
    let _wall = s.client(&["--wallpaper", "--stripes", "6"]);
    s.settle();
    let before: Vec<u64> = s.windows().iter().map(|w| w.id).collect();
    s.client(&["--colour", "4060c0"]);
    s.settle();
    let id = s.windows().iter().map(|w| w.id).find(|id| !before.contains(id)).unwrap();
    s.act(Action::SendToScratchpad);
    s.settle();
    s.act(Action::ToggleScratchpad);
    s.settle();
    let place = s.windows().into_iter().find(|w| w.id == id).unwrap().place;
    let shot = s.dir.join("lens.png");
    s.ask(Request::Screenshot(shot.to_string_lossy().into_owned()));
    let p = image::open(&shot).unwrap().to_rgb8();
    // The band between the window's right edge and the plate's, where the
    // lens bends most: black and white stripes bent through its colours'
    // parting come out coloured; let through straight, only tinted, they
    // stay grey (0 of 1950 such pixels before the fix, 1398 after).
    let right = (place[0] + place[2]) as u32;
    let (mut coloured, mut all) = (0, 0);
    for y in (200..800).step_by(4) {
        for x in right + 2..right + 15 {
            let px = p.get_pixel(x, y).0;
            all += 1;
            if px.iter().max().unwrap() - px.iter().min().unwrap() > 60 {
                coloured += 1;
            }
        }
    }
    assert!(coloured * 4 > all, "the stripes under the lens's rim not bent: {coloured} of {all} coloured");
}

/// A see-through window on the scratchpad has what is behind it frosted,
/// as any other has (Akusen, 2026-12-09: "le finestre quando finiscono
/// nello scratchpad perdono il frost dietro"): over stripes, the stripes'
/// edges are soft through the window, where seen straight through they
/// step at once (a step of 70 between two pixels before, 6 after).
/// A see-through window whose picture is clear frosts nothing behind it:
/// Steam's windows go clear before they close, and their frost stood alone
/// a moment (Akusen, 2026-12-09). The stripes behind are seen sharp
/// through it; under an opaque picture they are frosted (the scratchpad's
/// test below).
#[test]
fn a_see_through_window_gone_clear_frosts_nothing() {
    CONFIG.with(|c| *c.borrow_mut() = Some("[window]\nopacity-focused = 0.5\nopacity-unfocused = 0.5\n".into()));
    let mut s = Stroma::start();
    let _wall = s.client(&["--wallpaper", "--stripes", "96"]);
    s.settle();
    let before: Vec<u64> = s.windows().iter().map(|w| w.id).collect();
    s.client(&["--clear"]);
    s.settle();
    let place = s.windows().into_iter().find(|w| !before.contains(&w.id)).unwrap().place;
    let shot = s.dir.join("clear-frost.png");
    s.ask(Request::Screenshot(shot.to_string_lossy().into_owned()));
    let p = image::open(&shot).unwrap().to_rgb8();
    let y = (place[1] + place[3] / 2.0) as u32;
    let (from, to) = ((place[0] + place[2] * 0.3) as u32, (place[0] + place[2] * 0.7) as u32);
    let light = |x: u32| p.get_pixel(x, y).0.iter().map(|c| u32::from(*c)).sum::<u32>();
    let step = (from..to).map(|x| light(x).abs_diff(light(x + 1))).max().unwrap();
    assert!(step > 300, "the stripes frosted behind a clear window: a step of only {step}");
}

/// A surface of shapes and texts alone sends no resource before its list:
/// Stroma once dropped such a list without a word, and the surface was
/// never seen (Genoma's `examples/keyboard`, 2026-12-30).
#[test]
fn a_list_with_no_resource_is_drawn() {
    let mut s = Stroma::start();
    let c = s.client(&["--bar", "40", "--scene-list", "ff0000"]);
    c.wait_for("list", Duration::from_secs(5));
    let until = Instant::now() + Duration::from_secs(5);
    while s.pixel(100.0, 20.0) != [255, 0, 0] {
        assert!(Instant::now() < until, "the shape is not there: {:?}", s.pixel(100.0, 20.0));
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A program's keyboard says Shift before the first letter it types: Stroma
/// once heard its modifiers only from its first key on, and the capital was
/// a small letter (2026-12-30).
#[test]
fn the_first_letter_a_program_types_keeps_its_shift() {
    let mut s = Stroma::start();
    let field = s.client(&["--keys", "on_demand"]);
    field.wait_for("keys", Duration::from_secs(5));
    s.client(&["--bar", "10", "--type", "1", "30"]);
    // Each is looked for after the one before it.
    field.wait_for("mods 1", Duration::from_secs(5));
    field.wait_for("key 30 pressed", Duration::from_secs(5));
}

/// What a shell sent to be drawn (its fonts, its pictures) goes when it
/// does: started again ten times, it would have left ten copies.
#[test]
fn a_shell_gone_leaves_nothing_behind() {
    let mut s = Stroma::start();
    assert_eq!(s.stats().scene_clients, 0);
    for _ in 0..3 {
        s.client(&["--scene-resource"]);
        assert_eq!(s.stats().scene_clients, 1, "its resources while it is there");
        let mut shell = s.clients.pop().unwrap();
        shell.kill().unwrap();
        shell.wait().unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while s.stats().scene_clients != 0 {
            assert!(Instant::now() < until, "a shell gone, its resources kept");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// A subsurface destroyed while its window stays (a browser's bubble, a
/// video) takes its picture with it: kept until the window closed, or for
/// good, each held a buffer (2026-12-28).
#[test]
fn a_subsurface_destroyed_takes_its_picture_with_it() {
    let mut s = Stroma::start();
    let c = s.client(&["--subsurface", "40", "30", "120", "80", "--animate", "20", "--sub-gone"]);
    c.wait_for("subsurface", Duration::from_secs(5));
    let until = Instant::now() + Duration::from_secs(5);
    while s.stats().pictures != 2 {
        assert!(Instant::now() < until, "the window and its subsurface: {} pictures", s.stats().pictures);
        std::thread::sleep(Duration::from_millis(5));
    }
    c.wait_for("sub gone", Duration::from_secs(5));
    let until = Instant::now() + Duration::from_secs(5);
    while s.stats().pictures != 1 {
        assert!(Instant::now() < until, "a subsurface gone, its picture kept: {} pictures", s.stats().pictures);
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A Vulkan program closed leaves neither a buffer nor a sync point: each
/// left its last ones, 19 MB of video memory for an mpv (2026-12-28).
#[test]
fn a_vulkan_program_closed_leaves_nothing_behind() {
    let found = std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("mpv").is_file()));
    if !found {
        return;
    }
    let s = Stroma::start();
    let syncobjs = || {
        let fds = std::fs::read_dir(format!("/proc/{}/fd", s.child.id())).expect("its descriptors");
        fds.flatten().filter(|f| std::fs::read_link(f.path()).is_ok_and(|l| l.to_string_lossy().contains("syncobj"))).count()
    };
    let before = syncobjs();
    // It closes by itself, its swapchain taken down in order. Not vkcube,
    // which asks for no colour feedback: those were what kept them.
    for _ in 0..3 {
        let mut player = Command::new("mpv")
            .args(["--no-config", "--really-quiet", "--vo=gpu-next", "--gpu-context=waylandvk", "--no-audio", "--hwdec=no", "--length=1", "av://lavfi:testsrc2=size=1920x1080:rate=60"])
            .env_clear()
            .env("XDG_RUNTIME_DIR", &s.dir)
            .env("WAYLAND_DISPLAY", &s.display)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("mpv started");
        let until = Instant::now() + Duration::from_secs(10);
        while player.try_wait().expect("mpv waited for").is_none() {
            if Instant::now() > until {
                let _ = player.kill();
                let _ = player.wait();
                panic!("mpv did not close");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let (st, now) = (s.stats(), syncobjs());
        if st.pictures == 0 && st.buffers == 0 && now == before {
            break;
        }
        assert!(Instant::now() < until, "three players closed: {} pictures, {} buffers, {} sync points kept", st.pictures, st.buffers, now - before);
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The windows on a monitor out of focus behind the shell (`soften` in
/// stroma-scene-v1; Akusen, 2026-12-12): a striped window's stripes step
/// at once, sharp, until the shell says how far; then they are soft. A
/// fullscreen window is left as it is (a game is not softened).
#[test]
fn a_shell_softens_the_windows_behind_it() {
    let mut s = Stroma::start();
    let before: Vec<u64> = s.windows().iter().map(|w| w.id).collect();
    s.client(&["--stripes", "48"]);
    s.settle();
    let id = s.windows().iter().map(|w| w.id).find(|id| !before.contains(id)).unwrap();
    // The largest step between two pixels along the window's middle row,
    // away from its edges.
    let step = |s: &mut Stroma, name: &str| -> u32 {
        let place = s.windows().into_iter().find(|w| w.id == id).unwrap().place;
        let shot = s.dir.join(name);
        s.ask(Request::Screenshot(shot.to_string_lossy().into_owned()));
        let p = image::open(&shot).unwrap().to_rgb8();
        let y = (place[1] + place[3] / 2.0) as u32;
        let (from, to) = ((place[0] + place[2] * 0.3) as u32, (place[0] + place[2] * 0.7) as u32);
        let light = |x: u32| p.get_pixel(x, y).0.iter().map(|c| u32::from(*c)).sum::<u32>();
        (from..to).map(|x| light(x).abs_diff(light(x + 1))).max().unwrap()
    };
    let sharp = step(&mut s, "soften-before.png");
    assert!(sharp > 300, "the stripes soft before anything was said: a step of {sharp}");
    let _shell = s.client(&["--soften", "8"]);
    s.settle();
    let soft = step(&mut s, "soften-after.png");
    assert!(soft < 120, "the stripes still sharp behind the shell: a step of {soft}");
    s.act(Action::FocusWindow(id));
    s.act(Action::ToggleFullscreen);
    s.settle();
    let full = step(&mut s, "soften-fullscreen.png");
    assert!(full > 300, "a fullscreen window softened: a step of {full}");
}

#[test]
fn a_see_through_window_on_the_scratchpad_frosts_what_is_behind() {
    CONFIG.with(|c| *c.borrow_mut() = Some("[scratchpad]\nglass = \"lens\"\n\n[window]\nopacity-focused = 0.5\nopacity-unfocused = 0.5\n".into()));
    let mut s = Stroma::start();
    let _wall = s.client(&["--wallpaper", "--stripes", "96"]);
    s.settle();
    let before: Vec<u64> = s.windows().iter().map(|w| w.id).collect();
    s.client(&["--colour", "4060c0"]);
    s.settle();
    let id = s.windows().iter().map(|w| w.id).find(|id| !before.contains(id)).unwrap();
    s.act(Action::SendToScratchpad);
    s.settle();
    s.act(Action::ToggleScratchpad);
    s.settle();
    let place = s.windows().into_iter().find(|w| w.id == id).unwrap().place;
    let shot = s.dir.join("pad-frost.png");
    s.ask(Request::Screenshot(shot.to_string_lossy().into_owned()));
    let p = image::open(&shot).unwrap().to_rgb8();
    // Along a row in the window's middle, away from its edges.
    let y = (place[1] + place[3] / 2.0) as u32;
    let (from, to) = ((place[0] + place[2] * 0.3) as u32, (place[0] + place[2] * 0.7) as u32);
    let light = |x: u32| p.get_pixel(x, y).0.iter().map(|c| u32::from(*c)).sum::<u32>();
    let step = (from..to).map(|x| light(x).abs_diff(light(x + 1))).max().unwrap();
    assert!(step < 30, "the stripes seen straight through the window: a step of {step}");
}

/// The pointer moved into a screen's top left corner opens the overview;
/// told again where it is there, nothing more happens; Escape leaves.
#[test]
fn the_top_left_corner_opens_the_overview() {
    let mut s = Stroma::start();
    three_in_two_rooms(&mut s);
    let (_, _, whole) = colour_at(&s, RED).unwrap();
    s.input(Input::Motion { x: 500.0, y: 500.0 });
    s.input(Input::Motion { x: 0.0, y: 0.0 });
    s.settle();
    let (_, _, small) = colour_at(&s, RED).unwrap();
    assert!(small * 3 < whole, "the overview: {small} of {whole}");
    assert!(colour_at(&s, BLUE).is_some());
    s.input(Input::Key { code: 1, pressed: true });
    s.input(Input::Key { code: 1, pressed: false });
    s.settle();
    let (_, _, back) = colour_at(&s, RED).unwrap();
    assert_eq!(back, whole, "left");
    // The corner again opens it, and once more closes it.
    s.input(Input::Motion { x: 500.0, y: 500.0 });
    s.input(Input::Motion { x: 0.0, y: 0.0 });
    s.settle();
    assert!(colour_at(&s, RED).unwrap().2 * 3 < whole, "open again");
    s.input(Input::Motion { x: 500.0, y: 500.0 });
    s.input(Input::Motion { x: 0.0, y: 0.0 });
    s.settle();
    assert_eq!(colour_at(&s, RED).unwrap().2, whole, "closed by the corner");
}

/// Each monitor its own hot corners: here the bottom right one on every
/// monitor but the second, which has none.
#[test]
fn each_monitor_has_its_own_hot_corners() {
    CONFIG.with(|c| *c.borrow_mut() = Some("[hot-corners]\ncorners = [\"bottom-right\"]\nmonitors = { \"STROMA-2\" = [] }\n".into()));
    let mut s = Stroma::start_heads("1920x1080+1280x720");
    s.client(&["--colour", "c06040"]);
    s.settle();
    let (_, _, whole) = colour_at(&s, RED).unwrap();
    let push = |s: &mut Stroma, x: f64, y: f64| {
        s.input(Input::Motion { x: 500.0, y: 500.0 });
        s.input(Input::Motion { x, y });
        s.settle();
    };
    push(&mut s, 0.0, 0.0);
    assert_eq!(colour_at(&s, RED).unwrap().2, whole, "the top left corner is not hot");
    push(&mut s, 1920.0 + 1279.0, 719.0);
    assert_eq!(colour_at(&s, RED).unwrap().2, whole, "the second monitor has none");
    push(&mut s, 1920.0, 0.0);
    assert_eq!(colour_at(&s, RED).unwrap().2, whole, "nor that one");
    push(&mut s, 1919.0, 1079.0);
    let (_, _, small) = colour_at(&s, RED).unwrap();
    assert!(small * 3 < whole, "the bottom right corner opens the overview: {small} of {whole}");
}

/// In the overview the scratchpad holding windows comes in beside the
/// rooms, at their size; a click on its window shows it there.
#[test]
fn the_overview_shows_the_scratchpad_beside_the_rooms() {
    let mut s = Stroma::start();
    let new = |s: &mut Stroma, colour: &str| {
        let before: Vec<u64> = s.windows().iter().map(|w| w.id).collect();
        s.client(&["--colour", colour]);
        s.settle();
        s.windows().iter().map(|w| w.id).find(|id| !before.contains(id)).unwrap()
    };
    let a = new(&mut s, "c06040");
    let b = new(&mut s, "4060c0");
    s.act(Action::SendToScratchpad);
    s.settle();
    assert!(colour_at(&s, BLUE).is_none(), "hidden");
    s.act(Action::ToggleOverview);
    s.settle();
    let (bx, by, blue) = colour_at(&s, BLUE).expect("the scratchpad in the overview");
    let (rx, _, red) = colour_at(&s, RED).unwrap();
    assert!(bx < rx && bx < 1920.0 / 4.0, "beside the rooms, in the left quarter: {bx} {rx}");
    let ratio = blue as f64 / red as f64;
    assert!(ratio > 0.5 && ratio < 1.5, "at the rooms' size: {blue} against {red}");
    s.input(Input::Motion { x: bx, y: by });
    s.input(Input::Button { button: 272, pressed: true });
    s.input(Input::Button { button: 272, pressed: false });
    s.settle();
    assert_eq!(s.focused(), Some(b), "chosen");
    let (bx, _, blue_now) = colour_at(&s, BLUE).expect("shown");
    assert!(bx < 960.0 && blue_now > blue * 3, "the scratchpad shown, whole: {blue_now}");
    assert!(colour_at(&s, RED).is_some(), "the room under it: {a}");
}

/// In the overview a window's number focuses it; letters typed find a
/// window by its program, and Return chooses the first found.
#[test]
fn in_the_overview_a_number_or_a_word_chooses_a_window() {
    const KEY_2: u32 = 3;
    let mut s = Stroma::start();
    let (a, b, _) = three_in_two_rooms(&mut s);
    s.act(Action::ToggleOverview);
    s.settle();
    s.input(Input::Key { code: KEY_2, pressed: true });
    s.input(Input::Key { code: KEY_2, pressed: false });
    s.settle();
    assert_eq!(s.focused(), Some(b), "2 is the first room's second window");
    s.act(Action::FocusWindow(a));
    s.act(Action::ToggleOverview);
    s.settle();
    // "test" is in every test client's title: Return takes the first.
    for code in [20u32, 18, 31, 20, 28] {
        s.input(Input::Key { code, pressed: true });
        s.input(Input::Key { code, pressed: false });
    }
    s.settle();
    assert_eq!(s.focused(), Some(a));
}

/// A window dragged in the overview onto another room goes there; the
/// overview stays; Escape leaves with the window under the pointer.
#[test]
fn a_window_dragged_in_the_overview_changes_room() {
    let mut s = Stroma::start();
    let (a, _, c) = three_in_two_rooms(&mut s);
    s.act(Action::ToggleOverview);
    s.settle();
    let (rx, ry, _) = colour_at(&s, RED).unwrap();
    let (bx, by, _) = colour_at(&s, BLUE).unwrap();
    s.input(Input::Motion { x: rx, y: ry });
    s.input(Input::Button { button: 272, pressed: true });
    for k in 1..=10 {
        let t = f64::from(k) / 10.0;
        s.input(Input::Motion { x: rx + (bx - rx) * t, y: ry + (by - ry) * t });
    }
    s.input(Input::Button { button: 272, pressed: false });
    s.settle();
    let room = |s: &Stroma, id: u64| s.windows().into_iter().find(|w| w.id == id).unwrap().room;
    assert_eq!(room(&s, a), room(&s, c), "the red window is in the blue one's room");
    assert!(colour_at(&s, GREEN).is_some(), "still the overview: the first room shown too");
    let (gx, gy, _) = colour_at(&s, GREEN).unwrap();
    s.input(Input::Motion { x: gx, y: gy });
    s.input(Input::Key { code: 1, pressed: true });
    s.input(Input::Key { code: 1, pressed: false });
    s.settle();
    let green = s.windows().into_iter().find(|w| w.room != room(&s, c)).unwrap().id;
    assert_eq!(s.focused(), Some(green), "Escape leaves with the window under the pointer");
}

/// In the overview a divided room's zones unfold: a window its strip had
/// scrolled out of its zone is seen past the plate, and a window dragged
/// onto it lands in that zone (Akusen 2026-12-20: windows moved in the
/// overview of a zoned room vanished).
#[test]
fn a_zone_unfolds_in_the_overview_and_takes_a_window_past_the_plate() {
    const YELLOW: [u8; 3] = [0xe0, 0xe0, 0x20];
    let mut s = Stroma::start();
    let new = |s: &mut Stroma, colour: &str| {
        let before: Vec<u64> = s.windows().iter().map(|w| w.id).collect();
        s.client(&["--colour", colour]);
        s.settle();
        s.windows().into_iter().map(|w| w.id).find(|id| !before.contains(id)).expect("a new window")
    };
    let red = new(&mut s, "c06040");
    s.act(Action::RoomPreset("beside".into()));
    s.settle();
    for colour in ["40c060", "4060c0", "e0e020"] {
        let id = new(&mut s, colour);
        s.act(Action::FocusWindow(id));
        s.act(Action::SendToZone(1));
        s.settle();
    }
    s.act(Action::FocusWindow(red));
    s.settle();
    let strip = [GREEN, BLUE, YELLOW];
    let seen = |s: &Stroma| strip.iter().filter_map(|c| colour_at(s, *c)).collect::<Vec<_>>();
    assert_eq!(seen(&s).len(), 2, "at rest one of the strip's three is out of its zone");
    s.act(Action::ToggleOverview);
    s.settle();
    let (rx, ry, _) = colour_at(&s, RED).unwrap();
    let row = seen(&s);
    assert_eq!(row.len(), 3, "unfolded, all three are seen");
    let ys: Vec<f64> = row.iter().map(|r| r.1).collect();
    assert!(ys.iter().all(|y| (y - ys[0]).abs() < 2.0), "in a row along the monitor: {row:?}");
    let (yx, yy, _) = row.iter().copied().max_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
    s.input(Input::Motion { x: rx, y: ry });
    s.input(Input::Button { button: 272, pressed: true });
    for k in 1..=10 {
        let t = f64::from(k) / 10.0;
        s.input(Input::Motion { x: rx + (yx - rx) * t, y: ry + (yy - ry) * t });
    }
    s.input(Input::Button { button: 272, pressed: false });
    s.settle();
    s.act(Action::ToggleOverview);
    s.settle();
    let w = s.windows();
    let rect = |id: u64| w.iter().find(|x| x.id == id).unwrap().rect;
    let strip = w.iter().filter(|x| x.id != red).map(|x| x.rect[0]).fold(f64::INFINITY, f64::min);
    assert!((rect(red)[0] - strip).abs() < 1.0, "the red window in the strip's zone: {:?}, the strip at {strip}", rect(red));
}

/// A layer surface taking input under a pointer that does not move is told
/// the pointer is over it, and where: so Bioma learns where the pointer is
/// and brings its ring up there.
#[test]
fn a_bar_coming_under_a_still_pointer_is_entered() {
    let mut s = Stroma::start();
    s.input(Input::Motion { x: 500.0, y: 20.0 });
    // It takes no input at first, then all of it.
    let bar = s.client(&["--bar", "40", "--zone", "0", "--animate", "0.3", "--input-later"]);
    bar.wait_for("animated", Duration::from_secs(5));
    bar.wait_for("entered 500 20", Duration::from_secs(5));
}

/// A window sent to the monitor beside travels there: while it goes, the
/// monitor it leaves still shows the part of it not yet across; arrived,
/// only the other shows it, and all rests.
#[test]
fn a_window_sent_to_the_monitor_beside_travels_there() {
    const ORANGE: [u8; 3] = [0xc0, 0x60, 0x40];
    let mut s = Stroma::start_full(&[("STROMA_SLOW", std::ffi::OsStr::new("4"))], "--headless=1280x720+1280x720");
    s.input(Input::Motion { x: 300.0, y: 300.0 });
    s.client(&["--colour", "c06040"]);
    s.settle();
    let shot = |s: &Stroma, monitor: &str| {
        let path = s.dir.join(format!("crossing-{monitor}.png"));
        s.ask(Request::ScreenshotOf { path: path.to_string_lossy().into_owned(), monitor: monitor.to_owned() });
        image::open(&path).unwrap().to_rgba8()
    };
    let orange = |img: &image::RgbaImage| img.pixels().filter(|p| p.0[..3].iter().zip(ORANGE).all(|(a, b)| a.abs_diff(b) < 24)).count();
    assert!(orange(&shot(&s, "STROMA-1")) > 0);
    s.act(Action::SendToMonitor(1));
    std::thread::sleep(Duration::from_millis(250));
    let (left, right) = (orange(&shot(&s, "STROMA-1")), orange(&shot(&s, "STROMA-2")));
    assert!(left > 0 && right > 0, "both monitors show a part of it on its way ({left}, {right})");
    s.settle();
    assert_eq!(orange(&shot(&s, "STROMA-1")), 0, "arrived, it is no longer on the first");
    assert!(orange(&shot(&s, "STROMA-2")) > 0, "arrived, it is on the second");
    let r = rest(&s);
    assert_eq!((r.frames, r.wakeups), (0, 0), "nothing left moving: {r:?}");
}

/// Two monitors side by side: the focus and a window go from one to the
/// other by where they stand.
#[test]
fn the_focus_and_a_window_cross_to_the_monitor_beside() {
    let mut s = Stroma::start_heads("1280x720+1280x720");
    let w = s.window();
    let monitors = || match s.ask(Request::Monitors) {
        Reply::Monitors(m) => m,
        r => panic!("{r:?}"),
    };
    let m = monitors();
    assert_eq!(s.windows()[0].room, m[0].active_room);
    s.act(Action::SendToMonitor(1));
    let m = monitors();
    assert_eq!(s.windows().into_iter().find(|x| x.id == w).unwrap().room, m[1].active_room);
    assert_eq!(s.focused(), Some(w));
    s.act(Action::FocusMonitor(-1));
    assert_eq!(s.focused(), None, "the first monitor's room is empty now");
    s.act(Action::FocusMonitor(1));
    assert_eq!(s.focused(), Some(w));
}

#[test]
fn a_drag_carries_its_icon_at_the_pointer_until_let_go() {
    const BTN_LEFT: u32 = 272;
    const YELLOW: [u8; 3] = [0xe0, 0xc0, 0x20];
    let mut s = Stroma::start();
    let c = s.client(&["--drag", "--colour", "e0c020"]);
    s.settle();
    let r = s.windows()[0].rect;
    s.input(Input::Motion { x: r[0] + 100.0, y: r[1] + 100.0 });
    s.input(Input::Button { button: BTN_LEFT, pressed: true });
    c.wait_for("dragging", Duration::from_secs(5));
    // Past the window, over nothing of its colour.
    let (x, y) = (r[0] + r[2] + 60.0, r[1] + r[3] / 2.0);
    s.input(Input::Motion { x, y });
    s.settle();
    // The icon's corner 10 up and left of the pointer, 48 wide.
    assert_eq!(s.pixel(x + 14.0, y + 14.0), YELLOW, "the icon at the pointer");
    assert_ne!(s.pixel(x + 40.0, y + 40.0), YELLOW, "the icon only 48 wide");
    s.input(Input::Button { button: BTN_LEFT, pressed: false });
    s.settle();
    assert_ne!(s.pixel(x + 14.0, y + 14.0), YELLOW, "the icon gone with the drag");
}

#[test]
fn windows_are_as_opaque_as_the_config_says_with_the_focus_and_without() {
    const ORANGE: [u8; 3] = [0xc0, 0x60, 0x40];
    let mut s = Stroma::start_config("[window]\nopacity-focused = 1.0\nopacity-unfocused = 0.5\n\n[[rule]]\napp-id = \"^seen$\"\nopacity = 0.5\n");
    s.client(&["--colour", "c06040"]);
    s.settle();
    let first = s.windows()[0].clone();
    let (x, y) = (first.place[0] + 100.0, first.place[1] + 100.0);
    assert_eq!(s.pixel(x, y), ORANGE, "focused, whole");
    s.client(&["--colour", "3f80c0"]);
    s.settle();
    let first = s.windows().into_iter().find(|w| w.id == first.id).unwrap();
    let (x, y) = (first.place[0] + 100.0, first.place[1] + 100.0);
    assert_ne!(s.pixel(x, y), ORANGE, "unfocused, half seen through");
    // A program's rule: its window half seen through with the focus too.
    s.client(&["--colour", "c06040", "--app-id", "seen"]);
    s.settle();
    let seen = s.windows().into_iter().find(|w| w.focused).unwrap();
    assert_ne!(s.pixel(seen.place[0] + 100.0, seen.place[1] + 100.0), ORANGE, "the rule's opacity");
}

/// Shown over one monitor, the scratchpad is hidden by a press on another,
/// not brought over to it (Akusen's session, 2026-12-02: the presses on
/// the second monitor's windows took it there, then hid it); shown there
/// by its key, it leaves the first at once instead of crossing over.
#[test]
fn the_scratchpad_shown_on_one_monitor_hides_on_a_press_on_another() {
    const ORANGE: [u8; 3] = [0xc0, 0x60, 0x40];
    const GREEN: [u8; 3] = [0x40, 0xc0, 0x60];
    let mut s = Stroma::start_heads("1920x1080+1280x720");
    s.input(Input::Motion { x: 300.0, y: 300.0 });
    s.client(&["--colour", "40c060"]);
    s.settle();
    s.act(Action::SendToScratchpad);
    s.settle();
    s.input(Input::Motion { x: 2560.0, y: 360.0 });
    let right = s.client(&["--colour", "c06040"]);
    s.settle();
    assert_eq!(s.pixel_of("STROMA-2", 640.0, 360.0), ORANGE);
    // Shown over the first monitor.
    s.input(Input::Motion { x: 960.0, y: 540.0 });
    s.act(Action::ToggleScratchpad);
    s.settle();
    assert_eq!(s.pixel_of("STROMA-1", 300.0, 540.0), GREEN, "shown on the first");
    // A press on the second's window: hidden, and only hidden.
    s.input(Input::Motion { x: 2560.0, y: 360.0 });
    s.input(Input::Button { button: 272, pressed: true });
    s.input(Input::Button { button: 272, pressed: false });
    s.settle();
    assert_ne!(s.pixel_of("STROMA-1", 300.0, 540.0), GREEN, "hidden on the first");
    assert_eq!(s.pixel_of("STROMA-2", 640.0, 360.0), ORANGE, "not brought to the second");
    // The next press reaches the window.
    s.input(Input::Button { button: 272, pressed: true });
    s.input(Input::Button { button: 272, pressed: false });
    right.wait_for("pressed", Duration::from_secs(5));
    // Shown on the first, then on the second by its key: there, gone
    // from the first.
    s.input(Input::Motion { x: 960.0, y: 540.0 });
    s.act(Action::ToggleScratchpad);
    s.settle();
    s.input(Input::Motion { x: 2560.0, y: 360.0 });
    s.act(Action::ToggleScratchpad);
    s.settle();
    assert_ne!(s.pixel_of("STROMA-1", 300.0, 540.0), GREEN, "gone from the first");
    assert_eq!(s.pixel_of("STROMA-2", 200.0, 360.0), GREEN, "shown on the second");
}

/// A D-Bus session bus of the test's own, ended with it.
struct Bus {
    child: Child,
    address: String,
}

impl Bus {
    fn start() -> Bus {
        let mut child = Command::new("dbus-daemon").args(["--session", "--nofork", "--print-address=1"]).stdout(Stdio::piped()).spawn().expect("dbus-daemon");
        let mut address = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut address).unwrap();
        Bus { child, address: address.trim().to_owned() }
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Stroma's ScreenCast backend asked as xdg-desktop-portal asks it:
/// a session, its sources, its start; the stream's node.
fn cast(bus: &str, session: &str, types: u32, restore: Option<&str>) -> u32 {
    cast_with(bus, session, types, restore, 2)
}

/// As `cast`, the pointer asked for in this cursor mode (2 in the
/// picture, 4 as metadata).
fn cast_with(bus: &str, session: &str, types: u32, restore: Option<&str>, cursor_mode: u32) -> u32 {
    cast_for(bus, "test", session, types, restore, cursor_mode)
}

/// As the program `app`.
fn cast_for(bus: &str, app: &str, session: &str, types: u32, restore: Option<&str>, cursor_mode: u32) -> u32 {
    use std::collections::HashMap;
    use zbus::{OwnedVariant, Variant};
    let (bus, app, session, restore) = (bus.to_owned(), app.to_owned(), session.to_owned(), restore.map(str::to_owned));
    zbus::block_on(async move {
        let conn = zbus::connection::Builder::address(bus.as_str()).build().await.unwrap();
        let path = zbus::ObjectPath::try_from(session.as_str()).unwrap();
        let handle = zbus::ObjectPath::try_from("/org/freedesktop/portal/desktop/request/1_1/t").unwrap();
        let (dest, at, iface) = ("org.freedesktop.impl.portal.desktop.stroma", "/org/freedesktop/portal/desktop", "org.freedesktop.impl.portal.ScreenCast");
        let none: HashMap<&str, Variant> = HashMap::new();
        conn.call_method(Some(dest), at, Some(iface), "CreateSession", &(&handle, &path, app.as_str(), &none)).await.unwrap();
        let mut options: HashMap<&str, Variant> = HashMap::new();
        options.insert("types", Variant::from(types));
        options.insert("cursor_mode", Variant::from(cursor_mode));
        if let Some(r) = &restore {
            options.insert("restore_data", Variant::from(("stroma", 1u32, Variant::from(r.as_str()))));
        }
        conn.call_method(Some(dest), at, Some(iface), "SelectSources", &(&handle, &path, app.as_str(), &options)).await.unwrap();
        let reply = conn.call_method(Some(dest), at, Some(iface), "Start", &(&handle, &path, app.as_str(), "", &none)).await.unwrap();
        let (code, results): (u32, HashMap<String, OwnedVariant>) = reply.body().deserialize().unwrap();
        assert_eq!(code, 0, "Start answered");
        let streams: Vec<(u32, HashMap<String, OwnedVariant>)> = results["streams"].try_clone().unwrap().try_into().unwrap();
        streams[0].0
    })
}

/// A cast's frames taken by the test client: (how many, ms, middle pixel).
fn consume(node: u32, frames: u32, dmabuf: bool) -> (u32, u64, [u8; 3]) {
    let (n, ms, px, _) = consume_counting(node, frames, dmabuf);
    (n, ms, px)
}

/// As `consume`, and how many frames had a black middle.
fn consume_counting(node: u32, frames: u32, dmabuf: bool) -> (u32, u64, [u8; 3], u32) {
    let mut args = vec!["--consume".to_owned(), node.to_string(), frames.to_string()];
    if dmabuf {
        args.push("--dmabuf".into());
    }
    let out = Command::new(env!("CARGO_BIN_EXE_stroma-test-client")).args(&args).output().expect("the consumer");
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().find(|l| l.starts_with("frames ")).unwrap_or_else(|| panic!("no frames: {text}"));
    let n: Vec<u64> = line.split_whitespace().skip(1).map(|w| w.parse().unwrap()).collect();
    (n[0] as u32, n[1], [n[2] as u8, n[3] as u8, n[4] as u8], n[5] as u32)
}

/// The portal backend casts a window no monitor shows, at the pace it
/// draws, chosen again by what a program kept; and the monitor a press
/// chooses in the overview. Frames as DMA-BUFs and in shared memory.
/// Needs the session's PipeWire (skipped without it) and dbus-daemon.
#[test]
fn the_portal_casts_a_hidden_window_and_a_chosen_monitor() {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_default();
    if !Path::new(&runtime).join("pipewire-0").exists() {
        eprintln!("no PipeWire: skipped");
        return;
    }
    let bus = Bus::start();
    let address = std::ffi::OsString::from(&bus.address);
    let mut s = Stroma::start_full(&[("DBUS_SESSION_BUS_ADDRESS", &address), ("STROMA_PORTAL", "1".as_ref()), ("PIPEWIRE_RUNTIME_DIR", &runtime)], "--headless");
    let until = Instant::now() + Duration::from_secs(5);
    while !s.log().contains("portal backend") {
        assert!(Instant::now() < until, "the portal not served:\n{}", s.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    // A window drawing, hidden in the scratchpad.
    s.client(&["--colour", "c06040", "--animate", "30", "--app-id", "cast.me"]);
    std::thread::sleep(Duration::from_millis(500));
    s.act(Action::SendToScratchpad);
    let (n, ms, px) = {
        let node = cast(&bus.address, "/org/freedesktop/portal/desktop/session/1_1/w", 2, Some("window:cast.me"));
        consume(node, 60, true)
    };
    assert_eq!(n, 60);
    assert!(ms < 1500, "60 frames of a hidden window in {ms} ms");
    assert!(px != [0, 0, 0], "the window's picture: {px:?}");
    // A window's menu is in its cast, where it is over it.
    s.client(&["--colour", "c06040", "--app-id", "cast.menu", "--popup", "120", "90", "--popup-inside"]);
    std::thread::sleep(Duration::from_millis(500));
    {
        let node = cast(&bus.address, "/org/freedesktop/portal/desktop/session/1_3/w", 2, Some("window:cast.menu"));
        let shot = s.dir.join("menu.ppm");
        let out = Command::new(env!("CARGO_BIN_EXE_stroma-test-client"))
            .args(["--consume", &node.to_string(), "1", "--save", &shot.to_string_lossy()])
            .output()
            .expect("the consumer");
        assert!(String::from_utf8_lossy(&out.stdout).contains("frames "), "no frames");
        // P6: "P6\nW H\n255\n", then RGB.
        let bytes = std::fs::read(&shot).expect("the frame");
        let text = String::from_utf8_lossy(&bytes[..bytes.len().min(32)]).into_owned();
        let head: Vec<&str> = text.split_whitespace().take(4).collect();
        let (w, h): (usize, usize) = (head[1].parse().unwrap(), head[2].parse().unwrap());
        let body = &bytes[bytes.len() - w * h * 3..];
        let px = |x: usize, y: usize| [body[(y * w + x) * 3], body[(y * w + x) * 3 + 1], body[(y * w + x) * 3 + 2]];
        assert_eq!(px(80, 65), [0x40, 0xc0, 0x40], "the menu in the cast");
        assert_eq!(px(w - 20, h - 20), [0xc0, 0x60, 0x40], "the window round it");
    }
    // A monitor, chosen by a press in the overview while a window draws.
    s.client(&["--colour", "4080c0", "--animate", "30"]);
    let address = bus.address.clone();
    let start = std::thread::spawn(move || cast(&address, "/org/freedesktop/portal/desktop/session/1_1/m", 1, None));
    let until = Instant::now() + Duration::from_secs(5);
    while !s.log().contains("choose what to share") {
        assert!(Instant::now() < until, "no choice asked:\n{}", s.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    s.input(Input::Motion { x: 100.0, y: 650.0 });
    s.input(Input::Button { button: 272, pressed: true });
    s.input(Input::Button { button: 272, pressed: false });
    let node = start.join().unwrap();
    let (n, ms, _) = consume(node, 60, false);
    assert_eq!(n, 60);
    assert!(ms < 1500, "60 frames of a monitor in {ms} ms");
    assert!(s.log().contains("Monitor(\"STROMA-1\")"), "the monitor cast:\n{}", s.log());
}

/// A window that draws at every frame (as one under a moving pointer does)
/// is cast without a black frame: the cast drew the picture before the
/// one just committed, whose key the renderer had let go — black when no
/// screen had drawn it. Needs PipeWire.
#[test]
fn a_window_drawing_all_the_time_is_cast_without_black_frames() {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_default();
    if !Path::new(&runtime).join("pipewire-0").exists() {
        eprintln!("no PipeWire: skipped");
        return;
    }
    let bus = Bus::start();
    let address = std::ffi::OsString::from(&bus.address);
    let s = Stroma::start_full(&[("DBUS_SESSION_BUS_ADDRESS", &address), ("STROMA_PORTAL", "1".as_ref()), ("PIPEWIRE_RUNTIME_DIR", &runtime)], "--headless");
    let until = Instant::now() + Duration::from_secs(5);
    while !s.log().contains("portal backend") {
        assert!(Instant::now() < until, "the portal not served:\n{}", s.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut s = s;
    s.client(&["--colour", "c06040", "--animate", "30", "--app-id", "cast.busy"]);
    std::thread::sleep(Duration::from_millis(500));
    // Shown on no screen (another room, under OBS): no frame of a monitor
    // has taken its pictures before the cast does.
    s.act(Action::SendToScratchpad);
    let node = cast(&bus.address, "/org/freedesktop/portal/desktop/session/1_1/b", 2, Some("window:cast.busy"));
    let (n, _, _, black) = consume_counting(node, 90, false);
    assert_eq!(n, 90);
    assert_eq!(black, 0, "{black} of {n} frames black");
}

/// What is shared changes size while a program takes it in shared memory: a
/// window made fullscreen and back, then a monitor whose picture is another
/// size. Stroma goes on (a frame of the new size was copied into a buffer of
/// the old, past its end, and the session went down with it), and the
/// program is given the new size. Needs PipeWire.
#[test]
fn what_is_cast_may_change_size() {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_default();
    if !Path::new(&runtime).join("pipewire-0").exists() {
        eprintln!("no PipeWire: skipped");
        return;
    }
    let bus = Bus::start();
    let address = std::ffi::OsString::from(&bus.address);
    let env: [(&str, &std::ffi::OsStr); 4] =
        [("DBUS_SESSION_BUS_ADDRESS", &address), ("STROMA_PORTAL", "1".as_ref()), ("PIPEWIRE_RUNTIME_DIR", &runtime), ("STROMA_HEADLESS_INTO", "1".as_ref())];
    let mut s = Stroma::start_full(&env, "--headless");
    let until = Instant::now() + Duration::from_secs(5);
    while !s.log().contains("portal backend") {
        assert!(Instant::now() < until, "the portal not served:\n{}", s.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    s.client(&["--colour", "c06040", "--animate", "60", "--app-id", "cast.sized"]);
    std::thread::sleep(Duration::from_millis(500));
    let out = s.dir.join("consumed.txt");
    let take = |node: u32, way: &[&str]| {
        let file = std::fs::File::create(&out).unwrap();
        Command::new(env!("CARGO_BIN_EXE_stroma-test-client")).args(["--consume", &node.to_string(), "99999"]).args(way).stdout(file).spawn().expect("the consumer")
    };
    let formats = || std::fs::read_to_string(&out).unwrap().lines().filter(|l| l.starts_with("format ")).map(str::to_owned).collect::<Vec<_>>();
    for (n, way) in [&[][..], &["--dmabuf"][..]].into_iter().enumerate() {
        let node = cast(&bus.address, &format!("/org/freedesktop/portal/desktop/session/1_1/w{n}"), 2, Some("window:cast.sized"));
        let mut consumer = take(node, way);
        std::thread::sleep(Duration::from_millis(700));
        for _ in 0..6 {
            s.act(Action::ToggleFullscreen);
            std::thread::sleep(Duration::from_millis(400));
            assert!(s.child.try_wait().unwrap().is_none(), "Stroma ended {way:?}:\n{}", s.log());
        }
        let told = formats();
        let _ = consumer.kill();
        let _ = consumer.wait();
        assert!(told.iter().any(|f| f.starts_with("format 1920 1080")), "never told of the window whole {way:?}: {told:?}");
        assert!(!told.last().unwrap().starts_with("format 1920 1080"), "not told of the window back {way:?}: {told:?}");
    }
    let node = cast(&bus.address, "/org/freedesktop/portal/desktop/session/1_1/m", 1, Some("monitor:STROMA-1"));
    let mut consumer = take(node, &[]);
    std::thread::sleep(Duration::from_millis(700));
    for (turn, size) in [("90", "format 1080 1920"), ("normal", "format 1920 1080"), ("270", "format 1080 1920")] {
        std::fs::write(s.dir.join("config.toml"), format!("[[monitor]]\nname = \"STROMA-1\"\ntransform = \"{turn}\"\n")).unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while !formats().last().is_some_and(|f| f.starts_with(size)) {
            assert!(s.child.try_wait().unwrap().is_none(), "Stroma ended:\n{}", s.log());
            assert!(Instant::now() < until, "the monitor at {turn}: {:?}\n{}", formats(), s.log());
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    let _ = consumer.kill();
    let _ = consumer.wait();
}

/// A monitor cast four times at once (OBS with it in several scenes) is
/// drawn once, for the screen: every cast's frame is copied from it. Each
/// takes the pace it asked on a faster screen (60 of 165, where counting
/// from each frame gave 55), and the last picture before a rest comes to
/// one too slow to have taken it. Needs PipeWire.
#[test]
fn a_monitors_casts_are_copied_from_its_frames_at_their_pace() {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_default();
    if !Path::new(&runtime).join("pipewire-0").exists() {
        eprintln!("no PipeWire: skipped");
        return;
    }
    let bus = Bus::start();
    let address = std::ffi::OsString::from(&bus.address);
    let env: [(&str, &std::ffi::OsStr); 5] = [
        ("DBUS_SESSION_BUS_ADDRESS", &address),
        ("STROMA_PORTAL", "1".as_ref()),
        ("PIPEWIRE_RUNTIME_DIR", &runtime),
        ("STROMA_HEADLESS_INTO", "1".as_ref()),
        ("STROMA_HEADLESS_HZ", "165".as_ref()),
    ];
    let mut s = Stroma::start_full(&env, "--headless");
    let until = Instant::now() + Duration::from_secs(5);
    while !s.log().contains("portal backend") {
        assert!(Instant::now() < until, "the portal not served:\n{}", s.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    let session = |n: &str| format!("/org/freedesktop/portal/desktop/session/1_1/{n}");
    // One frame a second, over a still desktop: the first at once, the
    // second as a window begins to open, the third once it is whole.
    let slow = cast(&bus.address, &session("slow"), 1, Some("monitor:STROMA-1"));
    let shot = s.dir.join("last.ppm");
    let consumer = Command::new(env!("CARGO_BIN_EXE_stroma-test-client"))
        .args(["--consume", &slow.to_string(), "3", "--fps", "1", "--save", &shot.to_string_lossy()])
        .stdout(Stdio::piped())
        .spawn()
        .expect("the consumer");
    std::thread::sleep(Duration::from_millis(2500));
    s.client(&["--colour", "c06040"]);
    let out = consumer.wait_with_output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("frames 3"), "the last picture never came: {}\n{}", String::from_utf8_lossy(&out.stdout), s.log());
    let bytes = std::fs::read(&shot).expect("the frame");
    let body = &bytes[bytes.len() - 1920 * 1080 * 3..];
    let at = (540 * 1920 + 960) * 3;
    assert_eq!(body[at..at + 3], [0xc0, 0x60, 0x40], "the window whole in the last frame");
    // Two at one pace, begun apart while a window draws so their beats never
    // fall together, then the desktop goes still: each gets its last
    // picture, and the screen rests (each was owed the frame drawn again
    // for the other, for ever).
    s.client(&["--colour", "80c040", "--animate", "3"]);
    let mut paced: Vec<Child> = ["a", "b"]
        .map(|n| {
            let node = cast(&bus.address, &session(n), 1, Some("monitor:STROMA-1"));
            let c = Command::new(env!("CARGO_BIN_EXE_stroma-test-client")).args(["--consume", &node.to_string(), "9999", "--dmabuf", "--fps", "3"]).stdout(Stdio::null()).spawn().expect("a consumer");
            std::thread::sleep(Duration::from_millis(450));
            c
        })
        .into();
    std::thread::sleep(Duration::from_millis(3500));
    let before = s.frames();
    std::thread::sleep(Duration::from_secs(1));
    let after = s.frames();
    paced.iter_mut().for_each(|c| {
        let _ = c.kill();
        let _ = c.wait();
    });
    assert_eq!(after, before, "a still screen kept drawing for its casts");
    // Four at 60 a second while a window draws all the time.
    s.client(&["--colour", "4080c0", "--animate", "60"]);
    std::thread::sleep(Duration::from_millis(800));
    // Two with the pointer in the picture, two with it as metadata, as OBS
    // asks: the screen draws it over its frame, and all copy what is under.
    let nodes: Vec<u32> = (0..4).map(|n| cast_with(&bus.address, &session(&format!("m{n}")), 1, Some("monitor:STROMA-1"), if n % 2 == 0 { 2 } else { 4 })).collect();
    let taken: Vec<_> = nodes
        .into_iter()
        .map(|n| {
            std::thread::spawn(move || {
                let out = Command::new(env!("CARGO_BIN_EXE_stroma-test-client")).args(["--consume", &n.to_string(), "241", "--dmabuf", "--fps", "60"]).output().expect("the consumer");
                let text = String::from_utf8_lossy(&out.stdout).into_owned();
                let line = text.lines().find(|l| l.starts_with("frames ")).unwrap_or_else(|| panic!("no frames: {text}")).to_owned();
                line.split_whitespace().nth(2).unwrap().parse::<u64>().unwrap()
            })
        })
        .collect();
    for t in taken {
        let ms = t.join().unwrap();
        assert!((3900..4200).contains(&ms), "240 frames at 60 a second in {ms} ms");
    }
    let log = s.log();
    let copied: Vec<&str> = log.lines().filter(|l| l.contains(": frame 200, ")).collect();
    assert_eq!(copied.len(), 4, "{copied:?}");
    assert!(copied.iter().all(|l| l.contains("frame 200, 200 copied")), "every frame copied: {copied:?}");
    // The pointer is in the picture that asked for it, not in the other,
    // nor gone from the screen.
    s.input(Input::Motion { x: 700.0, y: 400.0 });
    let around = |path: &Path| {
        let bytes = std::fs::read(path).expect("the frame");
        let body = &bytes[bytes.len() - 1920 * 1080 * 3..];
        let mut other = 0;
        for y in 402..412 {
            for x in 701..709 {
                other += usize::from(body[(y * 1920 + x) * 3..][..3] != body[(390 * 1920 + 690) * 3..][..3]);
            }
        }
        other
    };
    for (n, mode, seen) in [(5, 2, true), (6, 4, false)] {
        let node = cast_with(&bus.address, &session(&format!("m{n}")), 1, Some("monitor:STROMA-1"), mode);
        let shot = s.dir.join(format!("pointer-{n}.ppm"));
        let out = Command::new(env!("CARGO_BIN_EXE_stroma-test-client")).args(["--consume", &node.to_string(), "10", "--save", &shot.to_string_lossy()]).output().expect("the consumer");
        assert!(String::from_utf8_lossy(&out.stdout).contains("frames 10"), "no frames");
        assert_eq!(around(&shot) > 5, seen, "cursor mode {mode}: {} pixels of a pointer", around(&shot));
    }
}

/// On a head at scale 1.5, a window's cast and the monitor's are in its
/// pixels: the window's logical size half as large again, the monitor's
/// mode. Needs PipeWire.
#[test]
fn casts_on_a_scaled_head_are_in_its_pixels() {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_default();
    if !Path::new(&runtime).join("pipewire-0").exists() {
        eprintln!("no PipeWire: skipped");
        return;
    }
    CONFIG.with(|c| *c.borrow_mut() = Some("[[monitor]]\nname = \"STROMA-1\"\nscale = 1.5\n".into()));
    let bus = Bus::start();
    let address = std::ffi::OsString::from(&bus.address);
    let s = Stroma::start_full(&[("DBUS_SESSION_BUS_ADDRESS", &address), ("STROMA_PORTAL", "1".as_ref()), ("PIPEWIRE_RUNTIME_DIR", &runtime)], "--headless");
    let until = Instant::now() + Duration::from_secs(5);
    while !s.log().contains("portal backend") {
        assert!(Instant::now() < until, "the portal not served:\n{}", s.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut s = s;
    s.client(&["--colour", "c06040", "--app-id", "cast.scaled"]);
    s.settle();
    let place = s.windows()[0].place;
    let format = |node: u32| {
        let out = Command::new(env!("CARGO_BIN_EXE_stroma-test-client")).args(["--consume", &node.to_string(), "5"]).output().expect("the consumer");
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let line = text.lines().find(|l| l.starts_with("format ")).unwrap_or_else(|| panic!("no format: {text}")).to_owned();
        let n: Vec<u32> = line.split_whitespace().skip(1).take(2).map(|w| w.parse().unwrap()).collect();
        (n[0], n[1])
    };
    let window = cast(&bus.address, "/org/freedesktop/portal/desktop/session/1_1/b", 2, Some("window:cast.scaled"));
    assert_eq!(format(window), ((place[2] * 1.5).round() as u32, (place[3] * 1.5).round() as u32), "the window at {place:?}");
    let monitor = cast(&bus.address, "/org/freedesktop/portal/desktop/session/1_1/c", 1, Some("monitor:STROMA-1"));
    assert_eq!(format(monitor), (1920, 1080));
}

/// On a head at scale 1.5, a fractional-scale client's buffer (round(size ×
/// 1.5) pixels shown through wp_viewport, as Chromium and Electron draw)
/// lands one to one on the screen's pixels: stripes one pixel wide come
/// out pure black and white, never resampled grey, wherever the window
/// stands (gaps of 13 put windows on half pixels: 13 × 1.5 = 19.5).
#[test]
fn a_fractional_buffer_lands_one_to_one_on_a_scaled_head() {
    CONFIG.with(|c| *c.borrow_mut() = Some("[layout]\ngap = 13\n\n[[monitor]]\nname = \"STROMA-1\"\nscale = 1.5\n".into()));
    let mut s = Stroma::start();
    s.client(&["--viewport", "1.5", "--stripes", "1", "--app-id", "a"]);
    s.client(&["--viewport", "1.5", "--stripes", "1", "--app-id", "b"]);
    s.settle();
    let shot = s.dir.join("stripes.png");
    s.ask(Request::Screenshot(shot.to_string_lossy().into_owned()));
    let picture = image::open(&shot).unwrap().to_rgba8();
    for w in s.windows() {
        let [x, y, width, height] = w.place.map(|v| v * 1.5);
        let (x0, y) = ((x + 24.0).ceil() as u32, (y + height / 2.0) as u32);
        let x1 = ((x + width - 24.0).floor() as u32).min(picture.width() - 1);
        let row: Vec<u8> = (x0..x1).map(|x| picture.get_pixel(x, y).0[0]).collect();
        let greys: Vec<u8> = row.iter().copied().filter(|v| *v != 0 && *v != 0xff).collect();
        assert!(greys.is_empty(), "window {:?} at {:?}: {} of {} pixels resampled, e.g. {:?}", w.app_id, w.place, greys.len(), row.len(), &greys[..greys.len().min(8)]);
        assert!(row.len() > 100 && row.windows(2).all(|p| p[0] != p[1]), "window {:?} at {:?}: stripes not one pixel apart: {:?}", w.app_id, w.place, &row[..row.len().min(16)]);
        eprintln!("window {:?} at {:?}: {} pixels one to one", w.app_id, w.place, row.len());
    }
}

/// A buffer larger than what its client shows of it (the viewport's source),
/// as Chromium and Electron draw while they are resized: that part alone
/// fills the window, at rest and on its way to another size. Drawn whole,
/// the window was squeezed to the left, the rest black.
#[test]
fn a_larger_buffer_shows_only_its_part() {
    const ORANGE: [u8; 3] = [0xc0, 0x60, 0x40];
    const BLACK: [u8; 3] = [0, 0, 0];
    CONFIG.with(|c| *c.borrow_mut() = Some("[background]\ncolour = \"#0000ff\"\n".into()));
    let mut s = Stroma::start_with(&[("STROMA_SLOW", std::ffi::OsStr::new("12"))]);
    let c = s.client(&["--colour", "c06040", "--viewport", "1.5", "--spare", "900"]);
    s.settle();
    let wide = |s: &Stroma| s.windows()[0].place[2] as usize;
    let half = wide(&s);
    assert!(run_of(&s, ORANGE) + 8 > half, "at rest: {} of {half}", run_of(&s, ORANGE));
    for _ in 0..2 {
        while c.lines.try_recv().is_ok() {}
        s.act(Action::ToggleMaximized);
        c.wait_for(&format!("configured {} ", wide(&s)), Duration::from_secs(2));
        for _ in 0..4 {
            std::thread::sleep(Duration::from_millis(60));
            let black = run_of(&s, BLACK);
            assert!(black < 8, "on its way to {}: {black} black", wide(&s));
        }
        s.settle();
        assert!(run_of(&s, ORANGE) + 8 > wide(&s), "at rest: {} of {}", run_of(&s, ORANGE), wide(&s));
    }
}

/// An X11 program's drop-down (an override-redirect window of its own, as
/// Steam's) is in its window's cast, where it is over it. Needs Xwayland
/// and PipeWire.
#[test]
fn an_x11_windows_menu_is_in_its_cast() {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_default();
    let xwayland = std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("Xwayland").is_file()));
    if !Path::new(&runtime).join("pipewire-0").exists() || !xwayland {
        eprintln!("no PipeWire or Xwayland: skipped");
        return;
    }
    let bus = Bus::start();
    let address = std::ffi::OsString::from(&bus.address);
    let mut s = Stroma::start_full(&[("DBUS_SESSION_BUS_ADDRESS", &address), ("STROMA_PORTAL", "1".as_ref()), ("PIPEWIRE_RUNTIME_DIR", &runtime), ("STROMA_XWAYLAND", "1".as_ref())], "--headless");
    let until = Instant::now() + Duration::from_secs(10);
    let display = loop {
        let log = s.log();
        if log.contains("portal backend")
            && let Some(d) = log.lines().find_map(|l| l.split("Xwayland ready: DISPLAY=").nth(1).map(str::to_owned))
        {
            break d.trim().to_owned();
        }
        assert!(Instant::now() < until, "no portal or Xwayland:\n{}", s.log());
        std::thread::sleep(Duration::from_millis(50));
    };
    let x = s.client_x11(&display, &["--colour", "c06040", "--menu", "40", "30"]);
    x.wait_for("x11 menu", Duration::from_secs(10));
    s.settle();
    let node = cast(&bus.address, "/org/freedesktop/portal/desktop/session/1_1/x", 2, Some("window:stroma-x11"));
    let shot = s.dir.join("x11menu.ppm");
    let out = Command::new(env!("CARGO_BIN_EXE_stroma-test-client"))
        .args(["--consume", &node.to_string(), "1", "--save", &shot.to_string_lossy()])
        .output()
        .expect("the consumer");
    assert!(String::from_utf8_lossy(&out.stdout).contains("frames "), "no frames");
    let bytes = std::fs::read(&shot).expect("the frame");
    let text = String::from_utf8_lossy(&bytes[..bytes.len().min(32)]).into_owned();
    let head: Vec<&str> = text.split_whitespace().take(4).collect();
    let (w, h): (usize, usize) = (head[1].parse().unwrap(), head[2].parse().unwrap());
    let body = &bytes[bytes.len() - w * h * 3..];
    let px = |x: usize, y: usize| [body[(y * w + x) * 3], body[(y * w + x) * 3 + 1], body[(y * w + x) * 3 + 2]];
    assert_eq!(px(100, 60), [0x40, 0xc0, 0x40], "the menu in the cast");
    assert_eq!(px(w - 20, h - 20), [0xc0, 0x60, 0x40], "the window round it");
}

/// Arriving from the greeter: a head is black, a window held, until the
/// wallpaper has drawn; then the wallpaper fades in from black and the
/// window follows it.
#[test]
fn a_session_arrives_from_black_with_its_wallpaper() {
    let mut s = Stroma::start_with(&[("STROMA_ARRIVAL", "1".as_ref())]);
    s.client(&["--colour", "c06040"]);
    s.settle();
    let near = |p: [u8; 3], q: [u8; 3], by: u8| p.iter().zip(q).all(|(a, b)| a.abs_diff(b) <= by);
    assert!(near(s.pixel(960.0, 540.0), [0, 0, 0], 2), "the window held: {:?}", s.pixel(960.0, 540.0));
    s.client(&["--wallpaper", "--colour", "20a040"]);
    std::thread::sleep(Duration::from_millis(400));
    let early = s.pixel(20.0, 1060.0);
    assert!(early[1] > 4 && early[1] < 0x90, "the wallpaper on its way in: {early:?}");
    let middle = s.pixel(960.0, 540.0);
    assert!(middle[0] < 0x20, "the window not yet, the wallpaper under it: {middle:?}");
    std::thread::sleep(Duration::from_millis(2000));
    assert!(near(s.pixel(20.0, 1060.0), [0x20, 0xa0, 0x40], 3), "the wallpaper there: {:?}", s.pixel(20.0, 1060.0));
    assert!(near(s.pixel(960.0, 540.0), [0xc0, 0x60, 0x40], 3), "the window there: {:?}", s.pixel(960.0, 540.0));
    assert!(s.log().contains("wallpaper drawn, arriving"), "{}", s.log());
}

/// Without a wallpaper (no shell) a head arrives as it is after a short
/// wait; a window held meanwhile opens then, growing as any window does.
#[test]
fn a_session_without_a_wallpaper_arrives_after_a_wait() {
    let mut s = Stroma::start_with(&[("STROMA_ARRIVAL", "1".as_ref())]);
    s.client(&["--colour", "c06040"]);
    std::thread::sleep(Duration::from_millis(2000));
    assert_ne!(s.pixel(960.0, 540.0), [0xc0, 0x60, 0x40], "held while it waits");
    std::thread::sleep(Duration::from_millis(2500));
    let near = |p: [u8; 3], q: [u8; 3]| p.iter().zip(q).all(|(a, b)| a.abs_diff(b) <= 3);
    assert!(near(s.pixel(960.0, 540.0), [0xc0, 0x60, 0x40]), "the window there: {:?}", s.pixel(960.0, 540.0));
}

/// The pointer sent as a cast's metadata (cursor mode 4): where it is from
/// the window's corner, with its picture; not drawn in the frames.
#[test]
fn a_window_cast_sends_the_pointer_as_metadata() {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_default();
    if !Path::new(&runtime).join("pipewire-0").exists() {
        eprintln!("no PipeWire: skipped");
        return;
    }
    let bus = Bus::start();
    let address = std::ffi::OsString::from(&bus.address);
    let mut s = Stroma::start_full(&[("DBUS_SESSION_BUS_ADDRESS", &address), ("STROMA_PORTAL", "1".as_ref()), ("PIPEWIRE_RUNTIME_DIR", &runtime)], "--headless");
    let until = Instant::now() + Duration::from_secs(5);
    while !s.log().contains("portal backend") {
        assert!(Instant::now() < until, "the portal not served:\n{}", s.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    s.client(&["--colour", "c06040", "--animate", "30", "--app-id", "cast.pointer"]);
    std::thread::sleep(Duration::from_millis(800));
    let place = s.windows().into_iter().find(|w| w.app_id.as_deref() == Some("cast.pointer")).unwrap().place;
    s.input(Input::Motion { x: place[0] + 100.0, y: place[1] + 70.0 });
    let node = cast_with(&bus.address, "/org/freedesktop/portal/desktop/session/1_1/p", 2, Some("window:cast.pointer"), 4);
    let out = Command::new(env!("CARGO_BIN_EXE_stroma-test-client")).args(["--consume", &node.to_string(), "20", "--cursor-meta"]).output().expect("the consumer");
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().find(|l| l.starts_with("cursor ")).unwrap_or_else(|| panic!("no cursor metadata: {text}\n{}", s.log()));
    let n: Vec<i64> = line.split_whitespace().skip(1).map(|w| w.parse().unwrap()).collect();
    assert!((n[0] - 100).abs() <= 1 && (n[1] - 70).abs() <= 1, "where the pointer is in the window: {line}");
    assert!(n[2] > 0 && n[3] > 0, "its picture: {line}");
}

/// A room laid out as dwindle by the config: each window halves what the
/// one before left; focus and moves go by direction; `room-layout` turns
/// it back to scrolling and its windows keep their order.
#[test]
fn a_dwindle_room_halves_and_goes_by_direction() {
    let mut s = Stroma::start_config("[layout]\nmode = \"dwindle\"\ngap = 0\n");
    let a = s.window();
    let b = s.window();
    let c = s.window();
    let rect = |s: &Stroma, id: u64| s.windows().into_iter().find(|w| w.id == id).unwrap().place;
    let (ra, rb, rc) = (rect(&s, a), rect(&s, b), rect(&s, c));
    // A wide screen: the first window the left half, the next two stacked
    // on the right.
    assert!(ra[2] > 600.0 && ra[3] > rb[3], "a: {ra:?}, b: {rb:?}");
    assert!(rb[0] > ra[0] && (rb[0] - rc[0]).abs() < 1.0 && rc[1] > rb[1], "b: {rb:?}, c: {rc:?}");
    // By direction: from c, up is b, left is a.
    s.act(Action::FocusWindow(c));
    s.act(Action::FocusRow(-1));
    assert_eq!(s.focused(), Some(b));
    s.act(Action::FocusColumn(-1));
    assert_eq!(s.focused(), Some(a));
    // a moved right: it swaps with the window there.
    s.act(Action::MoveColumn(1));
    s.settle();
    assert!(rect(&s, a)[0] > rect(&s, b)[0] || rect(&s, a)[0] > rect(&s, c)[0], "a moved right: {:?}", rect(&s, a));
    // Back to scrolling: columns of half the screen.
    s.act(Action::RoomLayout("scrolling".into()));
    s.settle();
    let widths: Vec<f64> = [a, b, c].iter().map(|id| rect(&s, *id)[2]).collect();
    assert!(widths.iter().all(|w| (w - widths[0]).abs() < 1.0), "columns alike: {widths:?}");
}

/// A program's rule opens its windows on a named monitor, as wide a column
/// as it says, or fullscreen.
#[test]
fn rules_choose_the_monitor_the_width_and_fullscreen() {
    CONFIG.with(|c| {
        *c.borrow_mut() = Some(
            "[[rule]]\napp-id = \"^narrow$\"\nwidth = 0.25\n\n[[rule]]\napp-id = \"^there$\"\nmonitor = \"STROMA-2\"\n\n[[rule]]\napp-id = \"^whole$\"\nfullscreen = true\n".into(),
        )
    });
    let mut s = Stroma::start_heads("1920x1080+1280x720");
    s.input(Input::Motion { x: 300.0, y: 300.0 });
    let new = |s: &mut Stroma, app: &str| {
        let before: Vec<u64> = s.windows().iter().map(|w| w.id).collect();
        s.client(&["--app-id", app]);
        s.settle();
        s.windows().into_iter().find(|w| !before.contains(&w.id)).unwrap()
    };
    let narrow = new(&mut s, "narrow");
    assert!((narrow.place[2] - 1920.0 * 0.25).abs() < 30.0, "a quarter of the screen: {:?}", narrow.place);
    let there = new(&mut s, "there");
    assert_eq!(s.monitor_of(there.id), "STROMA-2", "on the monitor its rule names");
    let whole = new(&mut s, "whole");
    assert!(whole.fullscreen, "fullscreen by its rule");
}

/// A window's edge dragged with the left button resizes it: a tiled
/// column's width, a tiled window's share of its column, a floating
/// window's size; Mod and the right button from the nearest corner.
#[test]
fn edges_dragged_by_hand_resize_windows() {
    const LEFT_BUTTON: u32 = 272;
    const RIGHT_BUTTON: u32 = 273;
    let mut s = Stroma::start();
    let a = s.window();
    let b = s.window();
    let rect = |s: &Stroma, id: u64| s.windows().into_iter().find(|w| w.id == id).unwrap().rect;
    let drag = |s: &Stroma, from: (f64, f64), by: (f64, f64), button: u32| {
        s.input(Input::Motion { x: from.0, y: from.1 });
        s.input(Input::Button { button, pressed: true });
        for i in 1..=10 {
            s.input(Input::Motion { x: from.0 + by.0 * f64::from(i) / 10.0, y: from.1 + by.1 * f64::from(i) / 10.0 });
        }
        s.input(Input::Button { button, pressed: false });
        s.settle();
    };
    // The gap between the two columns, nearer a's right edge.
    s.act(Action::FocusWindow(a));
    s.settle();
    let (ra, rb) = (rect(&s, a), rect(&s, b));
    let screen_x = |s: &Stroma, plane: f64| plane - rect(s, a)[0] + s.windows().into_iter().find(|w| w.id == a).unwrap().place[0];
    let edge = (screen_x(&s, ra[0] + ra[2] + 3.0), ra[1] + ra[3] / 2.0);
    drag(&s, edge, (-150.0, 0.0), LEFT_BUTTON);
    let now = rect(&s, a);
    assert!((now[2] - (ra[2] - 150.0)).abs() < 20.0, "a's column narrower by the drag: {:?} → {:?}", ra, now);
    let _ = rb;
    // b joins a's column: the edge between them shares its height.
    s.act(Action::FocusWindow(b));
    s.act(Action::JoinColumn(-1));
    s.settle();
    let (ta, tb) = (s.windows().into_iter().find(|w| w.id == a).unwrap().place, s.windows().into_iter().find(|w| w.id == b).unwrap().place);
    let (upper, lower) = if ta[1] < tb[1] { (ta, tb) } else { (tb, ta) };
    let between = (upper[0] + upper[2] / 2.0, upper[1] + upper[3] + 3.0);
    drag(&s, between, (0.0, 100.0), LEFT_BUTTON);
    let upper_now = s.windows().into_iter().find(|w| (w.place[0] - upper[0]).abs() < 1.0 && (w.place[1] - upper[1]).abs() < 1.0).map(|w| w.place[3]).unwrap_or(0.0);
    assert!((upper_now - (upper[3] + 100.0)).abs() < 20.0, "the upper one taller by the drag: {} → {upper_now}", upper[3]);
    assert!(lower[3] > 100.0);
    // A floating window from its bottom right corner, then by Mod and the
    // right button from the nearest corner.
    let c = s.window();
    s.act(Action::FocusWindow(c));
    s.act(Action::ToggleFloating);
    s.settle();
    let f = s.windows().into_iter().find(|w| w.id == c).unwrap().place;
    drag(&s, (f[0] + f[2] + 3.0, f[1] + f[3] + 3.0), (80.0, 60.0), LEFT_BUTTON);
    let g = s.windows().into_iter().find(|w| w.id == c).unwrap().place;
    assert!((g[2] - (f[2] + 80.0)).abs() < 10.0 && (g[3] - (f[3] + 60.0)).abs() < 10.0, "the floating window grown: {f:?} → {g:?}");
    s.key(SUPER, true);
    drag(&s, (g[0] + g[2] * 0.8, g[1] + g[3] * 0.8), (-50.0, -40.0), RIGHT_BUTTON);
    s.key(SUPER, false);
    let h = s.windows().into_iter().find(|w| w.id == c).unwrap().place;
    assert!((h[2] - (g[2] - 50.0)).abs() < 10.0 && (h[3] - (g[3] - 40.0)).abs() < 10.0, "shrunk from its nearest corner: {g:?} → {h:?}");
}

/// A floating window dragged with Mod onto another monitor goes to the
/// room shown there, still held where it was taken (Akusen 2026-12-22: it
/// stayed on its own monitor, cut at the edge).
#[test]
fn a_floating_window_is_dragged_onto_another_monitor() {
    const BTN_LEFT: u32 = 272;
    let mut s = Stroma::start_heads("1920x1080+1280x720");
    s.input(Input::Motion { x: 900.0, y: 500.0 });
    let c = s.window();
    s.act(Action::FocusWindow(c));
    s.act(Action::ToggleFloating);
    s.settle();
    assert_eq!(s.monitor_of(c), "STROMA-1");
    let f = s.windows().into_iter().find(|w| w.id == c).unwrap().place;
    let grab = (f[2] / 3.0, f[3] / 4.0);
    let from = (f[0] + grab.0, f[1] + grab.1);
    let to = (1920.0 + 500.0, 300.0);
    s.key(SUPER, true);
    s.input(Input::Motion { x: from.0, y: from.1 });
    s.input(Input::Button { button: BTN_LEFT, pressed: true });
    for i in 1..=20 {
        let t = f64::from(i) / 20.0;
        s.input(Input::Motion { x: from.0 + (to.0 - from.0) * t, y: from.1 + (to.1 - from.1) * t });
    }
    s.input(Input::Button { button: BTN_LEFT, pressed: false });
    s.key(SUPER, false);
    s.settle();
    assert_eq!(s.monitor_of(c), "STROMA-2", "it went with the pointer");
    let w = s.windows().into_iter().find(|w| w.id == c).unwrap();
    assert!(w.floating, "still floating");
    let held = (w.place[0] + grab.0, w.place[1] + grab.1);
    assert!((held.0 - 500.0).abs() < 2.0 && (held.1 - 300.0).abs() < 2.0, "held where it was taken: {:?}, grab {grab:?}", w.place);
}

/// In the overview a floating window dragged onto a room of another
/// monitor goes there, dropped where it was let go (Akusen 2026-12-22:
/// dragged with Mod it crossed, from the overview it did not).
#[test]
fn a_floating_window_is_dragged_in_the_overview_onto_another_monitor() {
    let mut s = Stroma::start_heads("1920x1080+1280x720");
    s.input(Input::Motion { x: 900.0, y: 500.0 });
    let before: Vec<u64> = s.windows().iter().map(|w| w.id).collect();
    s.client(&["--colour", "c06040"]);
    s.settle();
    let c = s.windows().into_iter().map(|w| w.id).find(|id| !before.contains(id)).unwrap();
    s.act(Action::FocusWindow(c));
    s.act(Action::ToggleFloating);
    s.settle();
    assert_eq!(s.monitor_of(c), "STROMA-1");
    s.act(Action::ToggleOverview);
    s.settle();
    let (rx, ry, _) = colour_at(&s, RED).expect("the red window in the overview");
    let to = (1920.0 + 640.0, 360.0);
    s.input(Input::Motion { x: rx, y: ry });
    s.input(Input::Button { button: 272, pressed: true });
    let red_on = |s: &Stroma, monitor: &str| {
        let shot = s.dir.join("on.png");
        s.ask(Request::ScreenshotOf { path: shot.to_string_lossy().into_owned(), monitor: monitor.into() });
        let img = image::open(&shot).unwrap().to_rgb8();
        let (mut sx, mut sy, mut n) = (0.0, 0.0, 0.0);
        for (x, y, p) in img.enumerate_pixels() {
            if p.0.iter().zip(RED).all(|(a, b)| a.abs_diff(b) < 12) {
                (sx, sy, n) = (sx + f64::from(x), sy + f64::from(y), n + 1.0);
            }
        }
        (n > 0.0).then(|| (sx / n, sy / n))
    };
    for k in 1..=20 {
        let t = f64::from(k) / 20.0;
        s.input(Input::Motion { x: rx + (to.0 - rx) * t, y: ry + (to.1 - ry) * t });
    }
    // Still held, it is seen on the monitor it is over, under the pointer
    // (Akusen 2026-12-22: it vanished there until let go).
    s.settle();
    let (hx, hy) = red_on(&s, "STROMA-2").expect("seen on the second monitor while dragged");
    assert!((hx - 640.0).abs() < 20.0 && (hy - 360.0).abs() < 20.0, "under the pointer while dragged: ({hx}, {hy})");
    s.input(Input::Button { button: 272, pressed: false });
    s.settle();
    assert_eq!(s.monitor_of(c), "STROMA-2", "it went to the room it was dropped on");
    let w = s.windows().into_iter().find(|w| w.id == c).unwrap();
    assert!(w.floating, "still floating");
    // Taken by its middle, its middle where it was let go.
    let (mx, my) = red_on(&s, "STROMA-2").expect("drawn on the second monitor");
    assert!((mx - 640.0).abs() < 20.0 && (my - 360.0).abs() < 20.0, "its middle where it was let go: ({mx}, {my})");
    // Dragged within its room, it moves as far.
    let before = w.place;
    let (to2x, to2y) = (to.0 - 150.0, to.1 + 80.0);
    s.input(Input::Button { button: 272, pressed: true });
    for k in 1..=10 {
        let t = f64::from(k) / 10.0;
        s.input(Input::Motion { x: to.0 + (to2x - to.0) * t, y: to.1 + (to2y - to.1) * t });
    }
    s.input(Input::Button { button: 272, pressed: false });
    s.settle();
    let after = s.windows().into_iter().find(|w| w.id == c).unwrap().place;
    assert!(after[0] < before[0] - 50.0 && after[1] > before[1] + 30.0, "moved in its room: {before:?} → {after:?}");
    let (nx, ny) = red_on(&s, "STROMA-2").unwrap();
    assert!((nx - 490.0).abs() < 20.0 && (ny - 440.0).abs() < 20.0, "its middle where it was let go: ({nx}, {ny})");
}

/// A floating window casts Bioma's floating shadow (--shadow-float, 24
/// down, 52 soft): the screen just beside it is darker than further away;
/// tiled again, it casts none.
#[test]
fn a_floating_window_casts_a_shadow() {
    let mut s = Stroma::start();
    let c = s.window();
    s.act(Action::FocusWindow(c));
    s.act(Action::ToggleFloating);
    s.settle();
    let f = s.windows().into_iter().find(|w| w.id == c).unwrap().place;
    let shot = s.dir.join("shadow.png");
    let look = |s: &Stroma| {
        s.ask(Request::Screenshot(shot.to_string_lossy().into_owned()));
        let img = image::open(&shot).unwrap().to_rgba8();
        let lum = |x: f64, y: f64| {
            let p = img.get_pixel(x as u32, y.min(f64::from(img.height() - 1)) as u32).0;
            u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2])
        };
        let y = f[1] + f[3] / 2.0;
        (lum(f[0] + f[2] + 10.0, y), lum(f[0] + f[2] + 200.0, y))
    };
    let (near, far) = look(&s);
    assert!(f[0] + f[2] + 200.0 < 1920.0, "room beside the window to see it: {f:?}");
    assert!(far > 0, "a background with some light to darken");
    assert!(near + 10 < far, "darker just beside the floating window: {near} against {far}");
    s.act(Action::ToggleFloating);
    s.settle();
    let tiled = s.windows().into_iter().find(|w| w.id == c).unwrap().place;
    assert!(tiled != f, "tiled again");
}

/// A finger on a touch screen lands on the window under it, in its own
/// coordinates, follows it and lifts; the window touched takes the focus.
#[test]
fn a_finger_lands_on_the_window_under_it() {
    let mut s = Stroma::start();
    let touched = s.client(&["--colour", "c06040"]);
    s.settle();
    let a = s.windows()[0].id;
    let c = s.client(&["--colour", "40c060"]);
    s.settle();
    let b = s.windows().into_iter().find(|w| w.id != a).unwrap();
    assert_eq!(s.focused(), Some(b.id));
    let wa = s.windows().into_iter().find(|w| w.id == a).unwrap();
    let (x, y) = (wa.place[0] + 50.0, wa.place[1] + 60.0);
    s.input(Input::TouchDown { slot: 0, x, y });
    s.input(Input::TouchFrame);
    s.input(Input::TouchMotion { slot: 0, x: x + 10.0, y });
    s.input(Input::TouchFrame);
    s.input(Input::TouchUp { slot: 0 });
    s.input(Input::TouchFrame);
    s.settle();
    assert_eq!(s.focused(), Some(a), "the window touched has the focus");
    touched.wait_for("touch down 0 50 60", Duration::from_secs(5));
    touched.wait_for("touch motion 0 60 60", Duration::from_secs(5));
    touched.wait_for("touch up 0", Duration::from_secs(5));
    // The other client heard nothing of it.
    assert!(!c.said("touch down"), "the finger was not on it");
}

/// A file dragged, the overview opened on the way, let go over another
/// window there: it lands in that window. The target accepts only as the
/// drag moves over it, as GTK does: the drop waits for that.
#[test]
fn a_drag_let_go_in_the_overview_lands_on_the_window_under_it() {
    let mut s = Stroma::start();
    let target = s.client(&["--accept", "--colour", "40c060"]);
    s.settle();
    let t = s.windows()[0].id;
    let source = s.client(&["--drag", "--colour", "c06040"]);
    s.settle();
    let d = s.windows().into_iter().find(|w| w.id != t).unwrap();
    let (dx, dy) = (d.place[0] + 100.0, d.place[1] + 100.0);
    s.input(Input::Motion { x: dx, y: dy });
    s.input(Input::Button { button: 272, pressed: true });
    source.wait_for("dragging", Duration::from_secs(5));
    s.input(Input::Motion { x: dx + 20.0, y: dy + 20.0 });
    s.act(Action::ToggleOverview);
    s.settle();
    // The overview draws the room shown at half its size, in the middle.
    let size = s.monitors()[0].size;
    let tw = s.windows().into_iter().find(|w| w.id == t).unwrap().place;
    let (x, y) = ((tw[0] + tw[2] / 2.0) * 0.5 + size[0] / 4.0, (tw[1] + tw[3] / 2.0) * 0.5 + size[1] / 4.0);
    for i in 1..=8 {
        let f = f64::from(i) / 8.0;
        s.input(Input::Motion { x: dx + (x - dx) * f, y: dy + (y - dy) * f });
    }
    s.input(Input::Button { button: 272, pressed: false });
    target.wait_for("dropped stroma", Duration::from_secs(5));
    source.wait_for("drag finished", Duration::from_secs(5));
    assert_eq!(s.focused(), Some(t), "the overview left onto the window let go over");
}

/// Escape during a drag of data lets it go: its source is told it was
/// cancelled, and the window under it is given nothing when the button
/// is let go (Akusen 2026-12-17).
#[test]
fn escape_cancels_a_drag() {
    const ESCAPE: u32 = 1;
    let mut s = Stroma::start();
    let target = s.client(&["--accept", "--colour", "40c060"]);
    s.settle();
    let t = s.windows()[0].id;
    let source = s.client(&["--drag", "--colour", "c06040"]);
    s.settle();
    let windows = s.windows();
    let d = windows.iter().find(|w| w.id != t).unwrap().place;
    let tw = windows.iter().find(|w| w.id == t).unwrap().place;
    let (dx, dy) = (d[0] + 100.0, d[1] + 100.0);
    let (x, y) = (tw[0] + tw[2] / 2.0, tw[1] + tw[3] / 2.0);
    s.input(Input::Motion { x: dx, y: dy });
    s.input(Input::Button { button: 272, pressed: true });
    source.wait_for("dragging", Duration::from_secs(5));
    for i in 1..=8 {
        let f = f64::from(i) / 8.0;
        s.input(Input::Motion { x: dx + (x - dx) * f, y: dy + (y - dy) * f });
    }
    s.settle();
    s.key(ESCAPE, true);
    s.key(ESCAPE, false);
    source.wait_for("drag cancelled", Duration::from_secs(5));
    s.input(Input::Button { button: 272, pressed: false });
    s.settle();
    std::thread::sleep(Duration::from_millis(300));
    assert!(!target.said("dropped"), "nothing dropped\n{}", s.log());
    assert!(s.log().contains("drag cancelled"));
}

/// A file dragged in the overview and held still over a window for a
/// second: the overview leaves onto it, the drag still going, and let go
/// there it lands (Akusen 2026-12-17).
#[test]
fn a_drag_held_over_a_window_in_the_overview_leaves_onto_it() {
    let mut s = Stroma::start();
    let target = s.client(&["--accept", "--colour", "40c060"]);
    s.settle();
    let t = s.windows()[0].id;
    let source = s.client(&["--drag", "--colour", "c06040"]);
    s.settle();
    let d = s.windows().into_iter().find(|w| w.id != t).unwrap();
    let (dx, dy) = (d.place[0] + 100.0, d.place[1] + 100.0);
    s.input(Input::Motion { x: dx, y: dy });
    s.input(Input::Button { button: 272, pressed: true });
    source.wait_for("dragging", Duration::from_secs(5));
    s.input(Input::Motion { x: dx + 20.0, y: dy + 20.0 });
    s.act(Action::ToggleOverview);
    s.settle();
    // Opened with the pointer over a window: it has not moved there, the
    // overview stays.
    std::thread::sleep(Duration::from_millis(1200));
    assert!(!s.log().contains("overview left"), "left without the pointer moving\n{}", s.log());
    let size = s.monitors()[0].size;
    let tw = s.windows().into_iter().find(|w| w.id == t).unwrap().place;
    let (x, y) = ((tw[0] + tw[2] / 2.0) * 0.5 + size[0] / 4.0, (tw[1] + tw[3] / 2.0) * 0.5 + size[1] / 4.0);
    for i in 1..=8 {
        let f = f64::from(i) / 8.0;
        s.input(Input::Motion { x: dx + (x - dx) * f, y: dy + (y - dy) * f });
    }
    // Held, the button still down: a ring grows toward the window's
    // outline, a frame at each step though nothing else moves.
    std::thread::sleep(Duration::from_millis(100));
    let before = s.frames();
    std::thread::sleep(Duration::from_millis(400));
    let drawn = s.frames() - before;
    assert!(drawn >= 10, "{drawn} frames in 400 ms of the hold\n{}", s.log());
    std::thread::sleep(Duration::from_millis(800));
    s.settle();
    assert!(s.log().contains("a drag held over a window"), "{}", s.log());
    assert_eq!(s.focused(), Some(t), "the overview left onto the window held over");
    assert!(!source.said("drag cancelled"), "the drag still going");
    s.input(Input::Button { button: 272, pressed: false });
    target.wait_for("dropped stroma", Duration::from_secs(5));
    source.wait_for("drag finished", Duration::from_secs(5));
}

/// A file dragged in the overview near a screen's edge moves the map's
/// camera, as a window dragged there does; not the edges it came in on
/// before it has left them (a hot corner opens the overview there).
#[test]
fn a_drag_near_the_edge_of_the_overview_moves_its_camera() {
    const ESCAPE: u32 = 1;
    let mut s = Stroma::start();
    let source = s.client(&["--drag", "--colour", "c06040"]);
    s.settle();
    let d = s.windows()[0].place;
    let (dx, dy) = (d[0] + 100.0, d[1] + 100.0);
    s.input(Input::Motion { x: dx, y: dy });
    s.input(Input::Button { button: 272, pressed: true });
    source.wait_for("dragging", Duration::from_secs(5));
    let size = s.monitors()[0].size;
    // To the top edge, then the overview: the camera stays.
    s.input(Input::Motion { x: size[0] / 2.0, y: 2.0 });
    s.act(Action::ToggleOverview);
    s.settle();
    let (x0, y0, _) = colour_at(&s, RED).expect("the window, drawn back");
    // Away from the edges, over nothing above the rooms.
    s.input(Input::Motion { x: size[0] / 2.0, y: 120.0 });
    s.settle();
    let (x1, y1, _) = colour_at(&s, RED).expect("still seen");
    assert!((x1 - x0).abs() < 2.0 && (y1 - y0).abs() < 2.0, "the camera still: {x0},{y0} → {x1},{y1}");
    // Held at the right edge: the camera goes right, the plane left.
    s.input(Input::Motion { x: size[0] - 4.0, y: 120.0 });
    std::thread::sleep(Duration::from_millis(400));
    s.key(ESCAPE, true);
    s.key(ESCAPE, false);
    source.wait_for("drag cancelled", Duration::from_secs(5));
    s.input(Input::Button { button: 272, pressed: false });
    s.settle();
    let (x2, _, _) = colour_at(&s, RED).expect("still seen");
    assert!(x2 < x1 - 100.0, "moved left on the screen: {x1} → {x2}\n{}", s.log());
    assert!(!s.log().contains("overview left"), "Escape let the drag go, the overview kept");
}

/// A program's shortcuts, bound through the GlobalShortcuts portal: the
/// keys it would like, or the config's; pressed with any window in focus,
/// the program is told (Activated, then Deactivated as they are let go).
#[test]
fn a_programs_shortcuts_are_heard_whatever_has_the_focus() {
    use futures_util::StreamExt;
    use std::collections::HashMap;
    use zbus::{OwnedVariant, Variant};
    const CTRL: u32 = 29;
    const SHIFT: u32 = 42;
    const K: u32 = 37;
    const F9: u32 = 67;
    let bus = Bus::start();
    let address = std::ffi::OsString::from(&bus.address);
    CONFIG.with(|c| *c.borrow_mut() = Some("[[shortcut]]\nid = \"record\"\nkeys = \"Mod+F9\"\n".into()));
    let mut s = Stroma::start_full(&[("DBUS_SESSION_BUS_ADDRESS", &address), ("STROMA_PORTAL", "1".as_ref())], "--headless");
    let until = Instant::now() + Duration::from_secs(5);
    while !s.log().contains("portal backend") {
        assert!(Instant::now() < until, "the portal not served:\n{}", s.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    s.window();
    let addr = bus.address.clone();
    let (heard_in, heard) = mpsc::channel::<String>();
    let (bound_in, bound) = mpsc::channel::<Vec<(String, String)>>();
    std::thread::spawn(move || {
        zbus::block_on(async move {
            let conn = zbus::connection::Builder::address(addr.as_str()).build().await.unwrap();
            let rule = zbus::MatchRule::builder().msg_type(zbus::message::Type::Signal).interface("org.freedesktop.impl.portal.GlobalShortcuts").build().unwrap();
            let mut signals = zbus::MessageStream::for_match_rule(rule, &conn, None).await.unwrap();
            let (dest, at, iface) = ("org.freedesktop.impl.portal.desktop.stroma", "/org/freedesktop/portal/desktop", "org.freedesktop.impl.portal.GlobalShortcuts");
            let handle = zbus::ObjectPath::try_from("/org/freedesktop/portal/desktop/request/1_1/t").unwrap();
            let session = zbus::ObjectPath::try_from("/org/freedesktop/portal/desktop/session/1_1/g").unwrap();
            let none: HashMap<&str, Variant> = HashMap::new();
            conn.call_method(Some(dest), at, Some(iface), "CreateSession", &(&handle, &session, "test", &none)).await.unwrap();
            let shortcut = |id: &str, description: &str, preferred: &str| {
                let mut d: HashMap<&str, Variant> = HashMap::new();
                d.insert("description", Variant::from(description.to_owned()));
                if !preferred.is_empty() {
                    d.insert("preferred_trigger", Variant::from(preferred.to_owned()));
                }
                (id.to_owned(), d)
            };
            let asked = vec![shortcut("mute", "Mute", "CTRL+SHIFT+k"), shortcut("record", "Record", "")];
            let reply = conn.call_method(Some(dest), at, Some(iface), "BindShortcuts", &(&handle, &session, asked, "", &none)).await.unwrap();
            let (_, results): (u32, HashMap<String, OwnedVariant>) = reply.body().deserialize().unwrap();
            let list: Vec<(String, HashMap<String, OwnedVariant>)> = results["shortcuts"].try_clone().unwrap().try_into().unwrap();
            let said = list.into_iter().map(|(id, d)| (id, String::try_from(d["trigger_description"].try_clone().unwrap()).unwrap())).collect();
            bound_in.send(said).unwrap();
            while let Some(Ok(m)) = signals.next().await {
                let member = m.header().member().map(|m| m.to_string()).unwrap_or_default();
                let (_, id, _, _): (zbus::OwnedObjectPath, String, u64, HashMap<String, OwnedVariant>) = m.body().deserialize().unwrap();
                let _ = heard_in.send(format!("{member} {id}"));
            }
        });
    });
    let mut said = bound.recv_timeout(Duration::from_secs(5)).expect("bound");
    said.sort();
    assert_eq!(said, vec![("mute".into(), "Ctrl+Shift+k".into()), ("record".into(), "Mod+F9".into())]);
    for (keys, id) in [(vec![CTRL, SHIFT, K], "mute"), (vec![SUPER, F9], "record")] {
        for k in &keys {
            s.key(*k, true);
        }
        for k in keys.iter().rev() {
            s.key(*k, false);
        }
        assert_eq!(heard.recv_timeout(Duration::from_secs(5)).unwrap(), format!("Activated {id}"));
        assert_eq!(heard.recv_timeout(Duration::from_secs(5)).unwrap(), format!("Deactivated {id}"));
    }
}

/// A room cast while another is shown: its windows keep drawing for it at
/// their pace, and the stream shows them where they are in it.
#[test]
fn a_room_not_shown_is_cast_at_its_pace() {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_default();
    if !Path::new(&runtime).join("pipewire-0").exists() {
        eprintln!("no PipeWire: skipped");
        return;
    }
    let bus = Bus::start();
    let address = std::ffi::OsString::from(&bus.address);
    let mut s = Stroma::start_full(&[("DBUS_SESSION_BUS_ADDRESS", &address), ("STROMA_PORTAL", "1".as_ref()), ("PIPEWIRE_RUNTIME_DIR", &runtime)], "--headless");
    let until = Instant::now() + Duration::from_secs(5);
    while !s.log().contains("portal backend") {
        assert!(Instant::now() < until, "the portal not served:\n{}", s.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    s.client(&["--colour", "c06040", "--animate", "30"]);
    std::thread::sleep(Duration::from_millis(500));
    let room = s.windows()[0].room;
    s.act(Action::GoToRoom(2));
    std::thread::sleep(Duration::from_millis(500));
    assert_ne!(s.monitors()[0].active_room, room, "another room shown");
    let node = cast(&bus.address, "/org/freedesktop/portal/desktop/session/1_1/r", 1, Some(&format!("room:{room}")));
    let (n, ms, px) = consume(node, 60, true);
    assert_eq!(n, 60);
    assert!(ms < 1500, "60 frames of a room not shown in {ms} ms");
    assert!(px[0] > px[2], "the window in the middle of the room: {px:?}");
    assert!(s.log().contains("Room("), "a room's cast:\n{}", s.log());
}

/// A window moved by its own title bar is told the pointer left as the
/// move begins, and entered again once let go: it hears the next press
/// whole (Akusen, 2026-12-12: Telegram deaf to clicks after a move).
#[test]
fn a_window_moved_by_its_title_bar_is_left_then_entered() {
    const LEFT_BUTTON: u32 = 272;
    let mut s = Stroma::start();
    let a = s.window();
    let before: Vec<u64> = s.windows().iter().map(|w| w.id).collect();
    let c = s.client(&["--title-bar"]);
    s.settle();
    let b = s.windows().into_iter().map(|w| w.id).find(|id| !before.contains(id)).expect("its window");
    let p = s.place(b);
    let from = (p[0] + p[2] / 2.0, p[1] + p[3] / 2.0);
    s.input(Input::Motion { x: from.0, y: from.1 });
    c.wait_for("entered", Duration::from_secs(5));
    s.input(Input::Button { button: LEFT_BUTTON, pressed: true });
    c.wait_for("pressed", Duration::from_secs(5));
    c.wait_for("left", Duration::from_secs(5));
    for i in 1..=5 {
        s.input(Input::Motion { x: from.0 - 20.0 * f64::from(i), y: from.1 });
    }
    s.input(Input::Button { button: LEFT_BUTTON, pressed: false });
    s.settle();
    assert!(s.log().contains("moved by hand"), "{}", s.log());
    let _ = a;
    // Over it again: entered, and a press and a release are its.
    let p = s.place(b);
    s.input(Input::Motion { x: p[0] + p[2] / 2.0, y: p[1] + p[3] / 2.0 });
    c.wait_for("entered", Duration::from_secs(5));
}

/// The pointer over a window's subsurface is on that subsurface, not on
/// the window under it: Chrome draws its download bubble in a subsurface,
/// and every hover and press went to the page under it (a user's report,
/// 2026-12-17). Beside it, the window's own surface has the pointer.
#[test]
fn a_subsurface_takes_the_pointer_over_it() {
    const LEFT_BUTTON: u32 = 272;
    let mut s = Stroma::start();
    let c = s.client(&["--subsurface", "40", "30", "120", "80"]);
    c.wait_for("subsurface", Duration::from_secs(5));
    s.settle();
    let id = s.windows()[0].id;
    let p = s.place(id);
    s.input(Input::Motion { x: p[0] + 100.0, y: p[1] + 70.0 });
    c.wait_for("sub entered", Duration::from_secs(5));
    s.input(Input::Button { button: LEFT_BUTTON, pressed: true });
    s.input(Input::Button { button: LEFT_BUTTON, pressed: false });
    c.wait_for("sub pressed", Duration::from_secs(5));
    // Beside it, the window.
    s.input(Input::Motion { x: p[0] + 20.0, y: p[1] + p[3] - 20.0 });
    c.wait_for("entered", Duration::from_secs(5));
    s.input(Input::Button { button: LEFT_BUTTON, pressed: true });
    s.input(Input::Button { button: LEFT_BUTTON, pressed: false });
    c.wait_for("pressed", Duration::from_secs(5));
}

#[test]
fn a_tiled_window_moved_by_hand_lands_where_its_placeholder_stands() {
    const LEFT_BUTTON: u32 = 272;
    const ESCAPE: u32 = 1;
    let mut s = Stroma::start();
    let a = s.window();
    let b = s.window();
    let c = s.window();
    let column = |s: &Stroma, id: u64| s.windows().into_iter().find(|w| w.id == id).map(|w| w.column);
    let place = |s: &Stroma, id: u64| s.windows().into_iter().find(|w| w.id == id).unwrap().place;
    s.act(Action::FocusWindow(b));
    s.settle();
    assert_eq!((column(&s, a), column(&s, b), column(&s, c)), (Some(1), Some(2), Some(3)));
    // Mod and the left button on b, dragged past a's left edge: b first.
    let (pb, pa) = (place(&s, b), place(&s, a));
    let from = (pb[0] + pb[2] / 2.0, pb[1] + pb[3] / 2.0);
    let to = (pa[0] + pa[2] * 0.2, pa[1] + pa[3] / 2.0);
    s.input(Input::Motion { x: from.0, y: from.1 });
    s.key(SUPER, true);
    s.input(Input::Button { button: LEFT_BUTTON, pressed: true });
    for i in 1..=10 {
        s.input(Input::Motion { x: from.0 + (to.0 - from.0) * f64::from(i) / 10.0, y: from.1 + (to.1 - from.1) * f64::from(i) / 10.0 });
    }
    // While moved, it is in no column; the others made room.
    assert_eq!(column(&s, b), Some(0), "lifted:\n{}", s.log());
    s.input(Input::Button { button: LEFT_BUTTON, pressed: false });
    s.key(SUPER, false);
    s.settle();
    assert_eq!((column(&s, b), column(&s, a), column(&s, c)), (Some(1), Some(2), Some(3)), "landed:\n{}", s.log());
    assert!(s.log().contains("moved by hand"));
    // Moved again, Escape puts it back.
    let pb = place(&s, b);
    let pc = place(&s, c);
    s.input(Input::Motion { x: pb[0] + pb[2] / 2.0, y: pb[1] + pb[3] / 2.0 });
    s.key(SUPER, true);
    s.input(Input::Button { button: LEFT_BUTTON, pressed: true });
    s.input(Input::Motion { x: pc[0] + pc[2] * 0.9, y: pc[1] + pc[3] / 2.0 });
    s.key(SUPER, false);
    s.key(ESCAPE, true);
    s.key(ESCAPE, false);
    s.input(Input::Button { button: LEFT_BUTTON, pressed: false });
    s.settle();
    assert_eq!(column(&s, b), Some(1), "put back:\n{}", s.log());
}

/// From a fullscreen window the focus goes to the column beside it, which
/// is then what the screen shows; back on it, it covers the screen again
/// (Akusen, 2026-12-07: he could not leave a fullscreen window's column).
#[test]
fn from_a_fullscreen_window_the_focus_goes_to_the_column_beside_it() {
    const BLUE: [u8; 3] = [0x20, 0x60, 0xc0];
    const ORANGE: [u8; 3] = [0xc0, 0x60, 0x40];
    let mut s = Stroma::start();
    let before: Vec<u64> = s.windows().iter().map(|w| w.id).collect();
    s.client(&["--colour", "2060c0"]);
    s.settle();
    let first = s.windows().into_iter().find(|w| !before.contains(&w.id)).expect("the first window").id;
    s.client(&["--colour", "c06040"]);
    s.settle();
    s.act(Action::ToggleFullscreen);
    s.settle();
    assert_eq!(s.pixel_of("STROMA-1", 960.0, 540.0), ORANGE, "fullscreen, it is the screen");
    s.act(Action::FocusColumn(-1));
    s.settle();
    assert_eq!(s.focused(), Some(first));
    let w = s.windows().into_iter().find(|w| w.id == first).unwrap();
    let (cx, cy) = (w.place[0] + w.place[2] / 2.0, w.place[1] + w.place[3] / 2.0);
    assert!(cx > 0.0 && cx < 1920.0, "the first window in view: {:?}", w.place);
    assert_eq!(s.pixel_of("STROMA-1", cx, cy), BLUE, "and seen, not under the fullscreen one");
    s.act(Action::FocusColumn(1));
    s.settle();
    assert_eq!(s.pixel_of("STROMA-1", 960.0, 540.0), ORANGE, "back on it, the screen again");
}

/// A floating window is never wider or taller than its screen, however
/// big its client draws it (Akusen, 2026-12-07).
#[test]
fn a_floating_window_is_no_larger_than_its_screen() {
    let mut s = Stroma::start();
    s.client(&["--fixed", "2400", "300"]);
    s.settle();
    let w = s.windows().into_iter().find(|w| w.floating).expect("a floating window");
    assert!(w.place[2] <= 1920.0 && w.place[0] >= 0.0, "within the screen: {:?}", w.place);
}

/// The gap a shell lines its panels up with is told again when the config
/// changes it (Akusen, 2026-12-07: Bioma's panels stuck to their cell on
/// Stroma, whatever the gap).
#[test]
fn the_event_stream_tells_the_gap_as_the_config_changes_it() {
    let s = Stroma::start();
    let events = s.events();
    let mut seen = Seen::default();
    seen.until(&events, "the gap", |s| s.gap == Some(12.0));
    let tmp = s.dir.join("config.toml.new");
    std::fs::write(&tmp, "[layout]\ngap = 30\n").unwrap();
    std::fs::rename(&tmp, s.dir.join("config.toml")).unwrap();
    seen.until(&events, "the new gap", |s| s.gap == Some(30.0));
}

/// A floating window dragged with Mod over the tiles stays floating; with
/// Mod+Shift it shows where in the tiles it would go and is tiled there
/// when let go (docs/plan.md, moving windows by hand).
#[test]
fn mod_shift_tiles_a_floating_window_where_it_is_let_go() {
    const SHIFT: u32 = 42;
    let mut s = Stroma::start();
    let tile = s.window();
    s.client(&["--fixed", "400", "300"]);
    s.settle();
    let w = s.windows().into_iter().find(|w| w.floating).expect("a floating window");
    let t = s.windows().into_iter().find(|x| x.id == tile).unwrap();
    let drag = |s: &Stroma, shift: bool| {
        let at = s.windows().into_iter().find(|x| x.id == w.id).unwrap().place;
        // Taken further in the second time: it lies where the first left
        // it, and Mod+Shift let go where pressed is a click (it selects).
        let into = if shift { 150.0 } else { 50.0 };
        let (x, y) = (at[0] + into, at[1] + into);
        s.input(Input::Motion { x, y });
        s.key(SUPER, true);
        if shift {
            s.key(SHIFT, true);
        }
        s.input(Input::Button { button: 272, pressed: true });
        // Over the right part of the tile.
        let (tx, ty) = (t.place[0] + t.place[2] * 0.85, t.place[1] + t.place[3] / 2.0);
        for k in 1..=6 {
            let f = f64::from(k) / 6.0;
            s.input(Input::Motion { x: x + (tx - x) * f, y: y + (ty - y) * f });
        }
        s.input(Input::Button { button: 272, pressed: false });
        if shift {
            s.key(SHIFT, false);
        }
        s.key(SUPER, false);
        s.settle();
    };
    drag(&s, false);
    assert!(s.windows().into_iter().find(|x| x.id == w.id).unwrap().floating, "Mod alone moves it, floating");
    drag(&s, true);
    let now = s.windows().into_iter().find(|x| x.id == w.id).unwrap();
    assert!(!now.floating, "Mod+Shift: tiled");
    assert_eq!(s.focused(), Some(w.id));
}

/// While a window is moved by hand, the scratchpad shown draws back to a
/// strip at its edge, its windows their size; let go, it is whole again.
#[test]
fn the_scratchpad_draws_back_while_a_window_is_moved() {
    let mut s = Stroma::start();
    let tile = s.window();
    let pad = s.window();
    s.act(Action::SendToScratchpad);
    s.settle();
    s.act(Action::ToggleScratchpad);
    s.settle();
    let at = |s: &Stroma, id: u64| s.windows().into_iter().find(|w| w.id == id).unwrap().place;
    let before = at(&s, pad);
    let t = at(&s, tile);
    // The tile is under the scratchpad's right: take it from its far right.
    let (x, y) = (t[0] + t[2] - 40.0, t[1] + t[3] / 2.0);
    s.input(Input::Motion { x, y });
    s.key(SUPER, true);
    s.input(Input::Button { button: 272, pressed: true });
    s.input(Input::Motion { x: x - 20.0, y });
    s.input(Input::Motion { x: x - 40.0, y });
    s.settle();
    let during = at(&s, pad);
    assert!(during[0] + during[2] < before[0] + before[2] - 100.0, "drawn back: {before:?} → {during:?}");
    assert_eq!(during[2], before[2], "its windows keep their size");
    s.input(Input::Button { button: 272, pressed: false });
    s.key(SUPER, false);
    s.settle();
    assert_eq!(at(&s, pad), before, "whole again");
}

/// Between columns by the mouse (Akusen, 2026-12-07): the wheel with
/// Mod+Alt, a horizontal scroll with Mod; a horizontal scroll alone
/// is the window's.
#[test]
fn the_mouse_moves_between_columns() {
    const ALT: u32 = 56;
    let mut s = Stroma::start();
    let first = s.window();
    let second = s.window();
    assert_eq!(s.focused(), Some(second));
    let mods = |s: &Stroma, keys: &[u32], on: bool| {
        for k in keys {
            s.key(*k, on);
        }
    };
    s.input(Input::Motion { x: 960.0, y: 540.0 });
    mods(&s, &[SUPER, ALT], true);
    s.input(Input::Axis { dy: -15.0, steps: -120 });
    mods(&s, &[SUPER, ALT], false);
    s.settle();
    assert_eq!(s.focused(), Some(first), "the wheel up: the column on the left");
    s.key(SUPER, true);
    s.input(Input::HAxis { dx: 15.0, steps: 120 });
    s.key(SUPER, false);
    s.settle();
    assert_eq!(s.focused(), Some(second), "a scroll right: the column on the right");
    s.input(Input::HAxis { dx: -15.0, steps: -120 });
    s.settle();
    assert_eq!(s.focused(), Some(second), "without Mod it is the window's");
}

/// In dwindle, the edge between two windows moves the cut between them:
/// one wider, the other narrower (docs/plan.md, resizing by hand).
#[test]
fn a_dwindle_cut_is_dragged_by_its_edge() {
    let mut s = Stroma::start();
    let a = s.window();
    let b = s.window();
    s.act(Action::RoomLayout("dwindle".into()));
    s.settle();
    let place = |s: &Stroma, id: u64| s.windows().into_iter().find(|w| w.id == id).unwrap().place;
    let (pa, pb) = (place(&s, a), place(&s, b));
    assert!(pb[0] > pa[0] + pa[2], "side by side: {pa:?} {pb:?}");
    // In the gap between them, then 200 to the right.
    let (x, y) = (pa[0] + pa[2] + 3.0, pa[1] + pa[3] / 2.0);
    s.input(Input::Motion { x, y });
    s.input(Input::Button { button: 272, pressed: true });
    for i in 1..=10 {
        s.input(Input::Motion { x: x + 20.0 * f64::from(i), y });
    }
    s.input(Input::Button { button: 272, pressed: false });
    s.settle();
    let (na, nb) = (place(&s, a), place(&s, b));
    assert!((na[2] - (pa[2] + 200.0)).abs() < 3.0, "a wider by the drag: {pa:?} → {na:?}");
    assert!((nb[2] - (pb[2] - 200.0)).abs() < 3.0, "b narrower: {pb:?} → {nb:?}");
}

// ---- Permissions (crate::permissions) ---------------------------------------

const ASK: &str = "[permissions]\ncapture = \"ask\"\ninput = \"ask\"\n";

impl Stroma {
    /// grim, started: what it writes at `out`.
    fn grim(&self, out: &Path) -> Child {
        Command::new("grim")
            .arg(out)
            .env_clear()
            .env("XDG_RUNTIME_DIR", &self.dir)
            .env("WAYLAND_DISPLAY", &self.display)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    }
}

/// How a program ended, within `secs`; none if it has not.
fn ended(c: &mut Child, secs: u64) -> Option<std::process::ExitStatus> {
    let until = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < until {
        if let Some(st) = c.try_wait().unwrap() {
            return Some(st);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    None
}

#[test]
fn a_capture_waits_for_its_answer_and_always_is_kept() {
    if Command::new("grim").arg("-h").output().is_err() {
        eprintln!("no grim: skipped");
        return;
    }
    let s = Stroma::start_config(ASK);
    let events = s.events();
    let mut seen = Seen::default();
    let out = s.dir.join("asked.png");
    let mut grim = s.grim(&out);
    seen.until(&events, "a question", |s| s.permissions.len() == 1);
    let q = seen.permissions[0].clone();
    assert_eq!(q.power, stroma_ipc::Power::Capture);
    assert_eq!(q.program, "grim", "{q:?}");
    assert!(ended(&mut grim, 1).is_none(), "grim waits for the answer");
    s.ask(Request::ShowingPermission(q.id));
    s.ask(Request::AnswerPermission { id: q.id, answer: stroma_ipc::PermissionAnswer::Always });
    seen.until(&events, "the question gone", |s| s.permissions.is_empty());
    let st = ended(&mut grim, 5).expect("grim ends once allowed");
    assert!(st.success(), "{st}\n{}", s.log());
    assert!(out.exists());
    let allowed = std::fs::read_to_string(s.dir.join(".local/state/stroma/allowed.toml")).unwrap();
    assert!(allowed.contains(&q.path), "{allowed}");
    // Asked no more.
    let mut again = s.grim(&s.dir.join("again.png"));
    assert!(ended(&mut again, 5).expect("grim allowed for good").success());
    // Its line taken out (Bioma's settings do it): asked again.
    std::fs::write(s.dir.join(".local/state/stroma/allowed.toml"), "capture = []\ninput = []\n").unwrap();
    let mut forgotten = s.grim(&s.dir.join("forgotten.png"));
    seen.until(&events, "the question again", |s| s.permissions.len() == 1);
    assert!(ended(&mut forgotten, 1).is_none(), "grim waits again");
    let id = seen.permissions[0].id;
    s.ask(Request::AnswerPermission { id, answer: stroma_ipc::PermissionAnswer::Deny });
    assert!(!ended(&mut forgotten, 5).expect("grim ends once denied").success());
}

#[test]
fn a_capture_denied_fails() {
    if Command::new("grim").arg("-h").output().is_err() {
        eprintln!("no grim: skipped");
        return;
    }
    let s = Stroma::start_config(ASK);
    let events = s.events();
    let mut seen = Seen::default();
    let mut grim = s.grim(&s.dir.join("denied.png"));
    seen.until(&events, "a question", |s| s.permissions.len() == 1);
    let id = seen.permissions[0].id;
    s.ask(Request::ShowingPermission(id));
    s.ask(Request::AnswerPermission { id, answer: stroma_ipc::PermissionAnswer::Deny });
    let st = ended(&mut grim, 5).expect("grim ends once denied");
    assert!(!st.success(), "grim failed");
}

#[test]
fn stroma_asks_itself_when_no_shell_shows_the_question() {
    if Command::new("grim").arg("-h").output().is_err() {
        eprintln!("no grim: skipped");
        return;
    }
    let s = Stroma::start_config(ASK);
    let events = s.events();
    let mut seen = Seen::default();
    s.settle();
    let before = s.pixel(960.0, 540.0);
    let mut grim = s.grim(&s.dir.join("own.png"));
    seen.until(&events, "a question", |s| s.permissions.len() == 1);
    std::thread::sleep(Duration::from_millis(1300));
    s.settle();
    assert_ne!(s.pixel(960.0, 540.0), before, "Stroma's own question in the middle of the screen");
    // Return: allowed once.
    s.key(28, true);
    s.key(28, false);
    let st = ended(&mut grim, 5).expect("grim ends once allowed");
    assert!(st.success(), "{st}\n{}", s.log());
    s.settle();
    assert_eq!(s.pixel(960.0, 540.0), before, "the question gone");
    assert!(!s.dir.join(".local/state/stroma/allowed.toml").exists(), "once is not kept");
}

#[test]
fn a_virtual_pointer_waits_and_its_movements_go_in_once_allowed() {
    let mut s = Stroma::start_config(ASK);
    let first = s.window();
    let second = s.window();
    assert_eq!(s.focused(), Some(second));
    let w = s.windows().into_iter().find(|w| w.id == first).unwrap().place;
    let (x, y) = ((w[0] + w[2] / 2.0) as u32, (w[1] + w[3] / 2.0) as u32);
    let events = s.events();
    let mut seen = Seen::default();
    let c = s.client(&["--bar", "10", "--zone", "0", "--clear", "--point", &x.to_string(), &y.to_string()]);
    c.wait_for("pointed", Duration::from_secs(5));
    seen.until(&events, "a question", |s| s.permissions.iter().any(|q| q.power == stroma_ipc::Power::Input));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(s.focused(), Some(second), "nothing moved while it waits");
    let id = seen.permissions[0].id;
    s.ask(Request::ShowingPermission(id));
    s.ask(Request::AnswerPermission { id, answer: stroma_ipc::PermissionAnswer::Once });
    let until = Instant::now() + Duration::from_secs(2);
    while s.focused() != Some(first) {
        assert!(Instant::now() < until, "the held movement went in and moved the focus");
        std::thread::sleep(Duration::from_millis(20));
    }
}

// ---- Remote desktop (crate::remote) --------------------------------------------

/// A libei sender on `fd`: binds the keyboard it is offered and, once its
/// device is resumed, presses and lets go of `code`.
fn ei_type(fd: std::os::fd::OwnedFd, code: u32) {
    use reis::{PendingRequestResult, ei};
    let context = ei::Context::new(UnixStream::from(fd)).unwrap();
    let handshake = context.handshake();
    let _ = (&handshake, context.flush());
    let mut keyboards: std::collections::HashMap<ei::Device, Option<ei::Keyboard>> = Default::default();
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        assert!(Instant::now() < until, "the libei device never came");
        let _ = context.read();
        while let Some(PendingRequestResult::Request(event)) = context.pending_event() {
            match event {
                ei::Event::Handshake(h, ei::handshake::Event::HandshakeVersion { .. }) => {
                    h.handshake_version(1);
                    h.name("stroma-test");
                    h.context_type(ei::handshake::ContextType::Sender);
                    for (i, v) in [("ei_callback", 1), ("ei_connection", 1), ("ei_seat", 1), ("ei_device", 1), ("ei_pingpong", 1), ("ei_keyboard", 1)] {
                        h.interface_version(i, v);
                    }
                    h.finish();
                }
                ei::Event::Connection(_, ei::connection::Event::Ping { ping }) => ping.done(0),
                ei::Event::Seat(seat, ei::seat::Event::Capability { mask, interface }) if interface == "ei_keyboard" => seat.bind(mask),
                ei::Event::Seat(_, ei::seat::Event::Device { device }) => {
                    keyboards.insert(device, None);
                }
                ei::Event::Device(device, ei::device::Event::Interface { object }) => {
                    if let Some(k) = object.downcast::<ei::Keyboard>() {
                        keyboards.insert(device, Some(k));
                    }
                }
                ei::Event::Device(device, ei::device::Event::Resumed { serial }) => {
                    if let Some(Some(k)) = keyboards.get(&device) {
                        device.start_emulating(serial, 1);
                        k.key(code, ei::keyboard::KeyState::Press);
                        device.frame(serial, 1);
                        k.key(code, ei::keyboard::KeyState::Released);
                        device.frame(serial, 2);
                        device.stop_emulating(serial);
                        let _ = context.flush();
                        std::thread::sleep(Duration::from_millis(200));
                        return;
                    }
                }
                _ => {}
            }
        }
        let _ = context.flush();
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A remote desktop asks before it drives anything (crate::permissions);
/// allowed, its keys reach the focused window through the portal's calls
/// and through its own libei connection. Needs dbus-daemon.
#[test]
fn a_remote_desktop_asks_then_types_through_the_portal_and_libei() {
    use std::collections::HashMap;
    use zbus::{OwnedVariant, Variant};
    let bus = Bus::start();
    let address = std::ffi::OsString::from(&bus.address);
    CONFIG.with(|c| *c.borrow_mut() = Some(ASK.to_owned()));
    let mut s = Stroma::start_full(&[("DBUS_SESSION_BUS_ADDRESS", &address), ("STROMA_PORTAL", "1".as_ref())], "--headless");
    let until = Instant::now() + Duration::from_secs(5);
    while !s.log().contains("portal backend") {
        assert!(Instant::now() < until, "the portal not served:\n{}", s.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    let typed = s.client(&["--app-id", "typed.here"]);
    typed.wait_for("keys", Duration::from_secs(5));
    let events = s.events();
    let mut seen = Seen::default();
    let addr = bus.address.clone();
    let conn = zbus::block_on(zbus::connection::Builder::address(addr.as_str()).build()).unwrap();
    let path = zbus::ObjectPath::try_from("/org/freedesktop/portal/desktop/session/1_1/r").unwrap();
    let handle = zbus::ObjectPath::try_from("/org/freedesktop/portal/desktop/request/1_1/r").unwrap();
    let (dest, at, iface) = ("org.freedesktop.impl.portal.desktop.stroma", "/org/freedesktop/portal/desktop", "org.freedesktop.impl.portal.RemoteDesktop");
    let none: HashMap<&str, Variant> = HashMap::new();
    zbus::block_on(conn.call_method(Some(dest), at, Some(iface), "CreateSession", &(&handle, &path, "org.example.Remote", &none))).unwrap();
    let mut devices: HashMap<&str, Variant> = HashMap::new();
    devices.insert("types", Variant::from(1u32));
    zbus::block_on(conn.call_method(Some(dest), at, Some(iface), "SelectDevices", &(&handle, &path, "org.example.Remote", &devices))).unwrap();
    // Before it is allowed, its keys go nowhere.
    zbus::block_on(conn.call_method(Some(dest), at, Some(iface), "NotifyKeyboardKeycode", &(&path, &none, 30i32, 1u32))).unwrap();
    zbus::block_on(conn.call_method(Some(dest), at, Some(iface), "NotifyKeyboardKeycode", &(&path, &none, 30i32, 0u32))).unwrap();
    let starting = {
        let (conn, path, handle) = (conn.clone(), path.to_owned(), handle.to_owned());
        std::thread::spawn(move || {
            let none: HashMap<&str, Variant> = HashMap::new();
            let reply = zbus::block_on(conn.call_method(Some(dest), at, Some(iface), "Start", &(&handle, &path, "org.example.Remote", "", &none))).unwrap();
            let (code, results): (u32, HashMap<String, OwnedVariant>) = reply.body().deserialize().unwrap();
            (code, results.get("devices").and_then(|v| u32::try_from(v).ok()))
        })
    };
    seen.until(&events, "the remote desktop's question", |s| s.permissions.iter().any(|q| q.power == stroma_ipc::Power::Input));
    let q = seen.permissions[0].clone();
    assert_eq!((q.program.as_str(), q.path.as_str()), ("Remote", "org.example.Remote"));
    s.ask(Request::ShowingPermission(q.id));
    s.ask(Request::AnswerPermission { id: q.id, answer: stroma_ipc::PermissionAnswer::Once });
    assert_eq!(starting.join().unwrap(), (0, Some(1)), "Start answered: the keyboard");
    assert!(!typed.said("key 30"), "nothing typed before it was allowed");
    // Through the portal's calls.
    zbus::block_on(conn.call_method(Some(dest), at, Some(iface), "NotifyKeyboardKeycode", &(&path, &none, 32i32, 1u32))).unwrap();
    zbus::block_on(conn.call_method(Some(dest), at, Some(iface), "NotifyKeyboardKeycode", &(&path, &none, 32i32, 0u32))).unwrap();
    typed.wait_for("key 32 pressed", Duration::from_secs(5));
    typed.wait_for("key 32 released", Duration::from_secs(5));
    // Through its libei connection.
    let reply = zbus::block_on(conn.call_method(Some(dest), at, Some(iface), "ConnectToEIS", &(&path, "org.example.Remote", &none))).unwrap();
    let fd: zbus::OwnedFd = reply.body().deserialize().unwrap();
    ei_type(std::os::fd::OwnedFd::from(fd), 33);
    typed.wait_for("key 33 pressed", Duration::from_secs(5));
    typed.wait_for("key 33 released", Duration::from_secs(5));
    // Another, denied: its Start cancelled, no libei connection.
    let other = zbus::ObjectPath::try_from("/org/freedesktop/portal/desktop/session/1_1/denied").unwrap();
    zbus::block_on(conn.call_method(Some(dest), at, Some(iface), "CreateSession", &(&handle, &other, "org.example.Remote", &none))).unwrap();
    let starting = {
        let (conn, other, handle) = (conn.clone(), other.to_owned(), handle.to_owned());
        std::thread::spawn(move || {
            let none: HashMap<&str, Variant> = HashMap::new();
            let reply = zbus::block_on(conn.call_method(Some(dest), at, Some(iface), "Start", &(&handle, &other, "org.example.Remote", "", &none))).unwrap();
            reply.body().deserialize::<(u32, HashMap<String, OwnedVariant>)>().unwrap().0
        })
    };
    seen.until(&events, "the second question", |s| s.permissions.iter().any(|p| p.id != q.id));
    let id = seen.permissions.iter().find(|p| p.id != q.id).unwrap().id;
    s.ask(Request::AnswerPermission { id, answer: stroma_ipc::PermissionAnswer::Deny });
    assert_eq!(starting.join().unwrap(), 1, "Start cancelled");
    let refused = zbus::block_on(conn.call_method(Some(dest), at, Some(iface), "ConnectToEIS", &(&other, "org.example.Remote", &none)));
    assert!(refused.is_err(), "no libei for a session denied");
}

/// What is chosen to share is told to the shell; shown by it, the
/// overview's own field goes; its CANCEL cancels the program's Start and
/// leaves the overview. Needs dbus-daemon.
#[test]
fn the_shell_shows_and_cancels_what_is_chosen_to_share() {
    use std::collections::HashMap;
    use zbus::{OwnedVariant, Variant};
    let bus = Bus::start();
    let address = std::ffi::OsString::from(&bus.address);
    let s = Stroma::start_full(&[("DBUS_SESSION_BUS_ADDRESS", &address), ("STROMA_PORTAL", "1".as_ref())], "--headless");
    let until = Instant::now() + Duration::from_secs(5);
    while !s.log().contains("portal backend") {
        assert!(Instant::now() < until, "the portal not served:\n{}", s.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    let events = s.events();
    let mut seen = Seen::default();
    let conn = zbus::block_on(zbus::connection::Builder::address(bus.address.as_str()).build()).unwrap();
    let path = zbus::ObjectPath::try_from("/org/freedesktop/portal/desktop/session/1_1/p").unwrap();
    let handle = zbus::ObjectPath::try_from("/org/freedesktop/portal/desktop/request/1_1/p").unwrap();
    let (dest, at, iface) = ("org.freedesktop.impl.portal.desktop.stroma", "/org/freedesktop/portal/desktop", "org.freedesktop.impl.portal.ScreenCast");
    let none: HashMap<&str, Variant> = HashMap::new();
    zbus::block_on(conn.call_method(Some(dest), at, Some(iface), "CreateSession", &(&handle, &path, "com.obsproject.Studio", &none))).unwrap();
    let mut options: HashMap<&str, Variant> = HashMap::new();
    options.insert("types", Variant::from(3u32));
    zbus::block_on(conn.call_method(Some(dest), at, Some(iface), "SelectSources", &(&handle, &path, "com.obsproject.Studio", &options))).unwrap();
    let starting = {
        let (conn, path, handle) = (conn.clone(), path.to_owned(), handle.to_owned());
        std::thread::spawn(move || {
            let none: HashMap<&str, Variant> = HashMap::new();
            let reply = zbus::block_on(conn.call_method(Some(dest), at, Some(iface), "Start", &(&handle, &path, "com.obsproject.Studio", "", &none))).unwrap();
            reply.body().deserialize::<(u32, HashMap<String, OwnedVariant>)>().unwrap().0
        })
    };
    seen.until(&events, "the choice told", |s| s.picking.is_some());
    let p = seen.picking.clone().unwrap();
    assert_eq!((p.app_id.as_str(), p.monitors, p.windows), ("com.obsproject.Studio", true, true));
    std::thread::sleep(Duration::from_millis(600));
    s.settle();
    let field = s.pixel(960.0, 540.0);
    s.ask(Request::ShowingPick);
    s.settle();
    assert_ne!(s.pixel(960.0, 540.0), field, "the overview's field gone once the shell shows the choice");
    s.ask(Request::CancelPick);
    assert_eq!(starting.join().unwrap(), 1, "Start cancelled");
    seen.until(&events, "the choice over", |s| s.picking.is_none());
}

/// Another shell, named in `[permissions] shell`: what it runs is not
/// asked (grim standing in for its screenshot tool).
#[test]
fn a_shell_named_in_the_config_is_not_asked() {
    if Command::new("grim").arg("-h").output().is_err() {
        eprintln!("no grim: skipped");
        return;
    }
    let s = Stroma::start_config(&format!("{ASK}shell = [\"grim\"]\n"));
    let mut grim = s.grim(&s.dir.join("shell.png"));
    assert!(ended(&mut grim, 5).expect("grim not held").success(), "{}", s.log());
}

// ---- The session restored (crate::restore) --------------------------------------

/// With `[session] restore`, the windows are written down once they rest;
/// the next Stroma starts their programs again (by their desktop entries)
/// and each window comes back where it was: a tiled one in the second
/// room of its monitor, a floating one at its size. The first Stroma ends
/// with its programs closed all at once, as a session does: what it wrote
/// down while they rested is kept.
#[test]
fn the_session_comes_back_where_it_was() {
    let home = std::env::temp_dir().join(format!("stroma-test-home-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let apps = home.join(".local/share/applications");
    std::fs::create_dir_all(&apps).unwrap();
    let client = env!("CARGO_BIN_EXE_stroma-test-client");
    for (id, colour) in [("rest.a", "4060c0"), ("rest.b", "c06040")] {
        std::fs::write(apps.join(format!("{id}.desktop")), format!("[Desktop Entry]\nType=Application\nName={id}\nExec={client} --app-id {id} --colour {colour}\n")).unwrap();
    }
    let config = "[session]\nrestore = true\n\n[[rule]]\napp-id = \"^rest\\\\.b$\"\nfloating = true\nsize = [400, 300]\n";
    let room_place = |s: &Stroma, room: u64| s.monitors().iter().find_map(|m| m.rooms.iter().position(|r| *r == room)).unwrap();
    {
        CONFIG.with(|c| *c.borrow_mut() = Some(config.to_owned()));
        let mut s = Stroma::start_full(&[("HOME", home.as_os_str())], "--headless");
        // rest.b floats in the first room and keeps it; rest.a goes on to
        // the second.
        s.client(&["--app-id", "rest.b", "--colour", "c06040"]);
        s.settle();
        s.client(&["--app-id", "rest.a", "--colour", "4060c0"]);
        let until = Instant::now() + Duration::from_secs(5);
        while !s.windows().iter().any(|w| w.app_id.as_deref() == Some("rest.a") && w.focused) {
            assert!(Instant::now() < until, "rest.a never focused");
            std::thread::sleep(Duration::from_millis(50));
        }
        s.act(Action::TakeToRoom(2));
        s.settle();
        let a = s.windows().into_iter().find(|w| w.app_id.as_deref() == Some("rest.a")).unwrap();
        assert_eq!(room_place(&s, a.room), 1, "rest.a in the second room");
        let saved = home.join(".local/state/stroma/session.toml");
        let until = Instant::now() + Duration::from_secs(8);
        while !std::fs::read_to_string(&saved).is_ok_and(|t| t.contains("rest.a") && t.contains("rest.b")) {
            assert!(Instant::now() < until, "never written down:\n{}", s.log());
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    CONFIG.with(|c| *c.borrow_mut() = Some(config.to_owned()));
    let s = Stroma::start_full(&[("HOME", home.as_os_str())], "--headless");
    let until = Instant::now() + Duration::from_secs(10);
    let both = loop {
        let w = s.windows();
        if ["rest.a", "rest.b"].iter().all(|id| w.iter().any(|x| x.app_id.as_deref() == Some(*id))) {
            break w;
        }
        assert!(Instant::now() < until, "not started again:\n{}", s.log());
        std::thread::sleep(Duration::from_millis(100));
    };
    s.settle();
    let a = both.iter().find(|w| w.app_id.as_deref() == Some("rest.a")).unwrap();
    let b = s.windows().into_iter().find(|w| w.app_id.as_deref() == Some("rest.b")).unwrap();
    assert_eq!(room_place(&s, a.room), 1, "rest.a back in the second room");
    assert_eq!(room_place(&s, b.room), 0, "rest.b back in the first");
    assert!(b.floating, "rest.b floating again");
    assert_eq!((b.place[2].round(), b.place[3].round()), (400.0, 300.0), "at its size");
    drop(s);
    let _ = std::fs::remove_dir_all(&home);
}

/// The windows of a room come back laid out as they were: two stacked in
/// one column, at the heights a hand gave them, a third in the column
/// beside it, whatever order their programs bring them in.
#[test]
fn a_room_comes_back_with_its_columns() {
    let home = std::env::temp_dir().join(format!("stroma-test-home-cols-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let apps = home.join(".local/share/applications");
    std::fs::create_dir_all(&apps).unwrap();
    let client = env!("CARGO_BIN_EXE_stroma-test-client");
    let ids = [("col.c", "4060c0"), ("col.d", "c06040"), ("col.e", "40c060")];
    for (id, colour) in ids {
        std::fs::write(apps.join(format!("{id}.desktop")), format!("[Desktop Entry]\nType=Application\nName={id}\nExec={client} --app-id {id} --colour {colour}\n")).unwrap();
    }
    let config = "[session]\nrestore = true\n";
    // (column, row) of each, from 1.
    let layout = |w: &[stroma_ipc::Window]| -> Vec<(String, u64, usize, usize)> {
        let mut l: Vec<_> = w.iter().filter_map(|x| Some((x.app_id.clone()?, x.room, x.column, x.row))).filter(|x| x.0.starts_with("col.")).collect();
        l.sort();
        l
    };
    let before = {
        CONFIG.with(|c| *c.borrow_mut() = Some(config.to_owned()));
        let mut s = Stroma::start_full(&[("HOME", home.as_os_str())], "--headless");
        for (id, colour) in ids {
            s.client(&["--app-id", id, "--colour", colour]);
            let until = Instant::now() + Duration::from_secs(5);
            while !s.windows().iter().any(|w| w.app_id.as_deref() == Some(id) && w.focused) {
                assert!(Instant::now() < until, "{id} never focused");
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        // c | d | e  ->  [c, d] | e
        s.act(Action::FocusColumn(-1));
        s.settle();
        s.act(Action::JoinColumn(-1));
        s.settle();
        let before = layout(&s.windows());
        let cr: Vec<_> = before.iter().map(|x| (x.2, x.3)).collect();
        assert_eq!(cr, vec![(1, 1), (1, 2), (2, 1)], "laid out before:\n{}", s.log());
        // The edge between c and d dragged down: c taller.
        let upper = s.windows().into_iter().find(|w| w.app_id.as_deref() == Some("col.c")).unwrap().place;
        let from = (upper[0] + upper[2] / 2.0, upper[1] + upper[3] + 3.0);
        s.input(Input::Motion { x: from.0, y: from.1 });
        s.input(Input::Button { button: 272, pressed: true });
        for i in 1..=10 {
            s.input(Input::Motion { x: from.0, y: from.1 + 20.0 * f64::from(i) });
        }
        s.input(Input::Button { button: 272, pressed: false });
        s.settle();
        let tall = s.windows().into_iter().find(|w| w.app_id.as_deref() == Some("col.c")).unwrap().place[3];
        assert!((tall - (upper[3] + 200.0)).abs() < 20.0, "c taller by the drag: {} → {tall}", upper[3]);
        let saved = home.join(".local/state/stroma/session.toml");
        let until = Instant::now() + Duration::from_secs(8);
        while !std::fs::read_to_string(&saved).is_ok_and(|t| t.matches("spot = ").count() == 3 && t.matches("height = ").count() == 2) {
            assert!(Instant::now() < until, "never written down:\n{}", s.log());
            std::thread::sleep(Duration::from_millis(100));
        }
        (before, tall)
    };
    let (before, tall) = before;
    CONFIG.with(|c| *c.borrow_mut() = Some(config.to_owned()));
    let s = Stroma::start_full(&[("HOME", home.as_os_str())], "--headless");
    let until = Instant::now() + Duration::from_secs(10);
    while layout(&s.windows()).len() < 3 {
        assert!(Instant::now() < until, "not started again:\n{}", s.log());
        std::thread::sleep(Duration::from_millis(100));
    }
    s.settle();
    let after = layout(&s.windows());
    assert!(after.iter().all(|x| x.1 == after[0].1), "all in one room: {after:?}");
    let cr = |l: &[(String, u64, usize, usize)]| l.iter().map(|x| (x.0.clone(), x.2, x.3)).collect::<Vec<_>>();
    assert_eq!(cr(&after), cr(&before), "laid out as before:\n{}", s.log());
    let height = |id: &str| s.windows().into_iter().find(|w| w.app_id.as_deref() == Some(id)).unwrap().place[3];
    assert!((height("col.c") - tall).abs() < 2.0, "c as tall as the hand made it: {tall} → {}", height("col.c"));
    drop(s);
    let _ = std::fs::remove_dir_all(&home);
}

/// A room turned to dwindle by hand comes back in dwindle, its windows in
/// their order (one moved by hand) and the cut a hand dragged where it was
/// left, whatever order their programs bring them in.
#[test]
fn a_dwindle_room_comes_back_as_it_was() {
    let home = std::env::temp_dir().join(format!("stroma-test-home-dwindle-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let apps = home.join(".local/share/applications");
    std::fs::create_dir_all(&apps).unwrap();
    let client = env!("CARGO_BIN_EXE_stroma-test-client");
    let ids = [("dw.f", "4060c0"), ("dw.g", "c06040"), ("dw.h", "40c060")];
    for (id, colour) in ids {
        std::fs::write(apps.join(format!("{id}.desktop")), format!("[Desktop Entry]\nType=Application\nName={id}\nExec={client} --app-id {id} --colour {colour}\n")).unwrap();
    }
    let config = "[session]\nrestore = true\n";
    let places = |s: &Stroma| -> Vec<(String, [i64; 4])> {
        let mut l: Vec<_> = s
            .windows()
            .into_iter()
            .filter_map(|w| Some((w.app_id.clone().filter(|a| a.starts_with("dw."))?, w.place.map(|v| v.round() as i64))))
            .collect();
        l.sort();
        l
    };
    let before = {
        CONFIG.with(|c| *c.borrow_mut() = Some(config.to_owned()));
        let mut s = Stroma::start_full(&[("HOME", home.as_os_str())], "--headless");
        for (id, colour) in ids {
            s.client(&["--app-id", id, "--colour", colour]);
            let until = Instant::now() + Duration::from_secs(5);
            while !s.windows().iter().any(|w| w.app_id.as_deref() == Some(id) && w.focused) {
                assert!(Instant::now() < until, "{id} never focused");
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        s.act(Action::RoomLayout("dwindle".into()));
        s.settle();
        // h, focused, moved left: it swaps with f.
        s.act(Action::MoveColumn(-1));
        s.settle();
        // The cut of the left half dragged 200 to the right.
        let left = places(&s).into_iter().map(|(_, p)| p).min_by_key(|p| p[0]).unwrap();
        let (x, y) = ((left[0] + left[2]) as f64 + 3.0, (left[1] + left[3] / 2) as f64);
        s.input(Input::Motion { x, y });
        s.input(Input::Button { button: 272, pressed: true });
        for i in 1..=10 {
            s.input(Input::Motion { x: x + 20.0 * f64::from(i), y });
        }
        s.input(Input::Button { button: 272, pressed: false });
        s.settle();
        let before = places(&s);
        let wide = before.iter().map(|(_, p)| p[2]).max().unwrap();
        assert!((wide - (left[2] + 200)).abs() < 4, "the left one wider by the drag: {left:?} → {before:?}");
        let saved = home.join(".local/state/stroma/session.toml");
        let until = Instant::now() + Duration::from_secs(8);
        while !std::fs::read_to_string(&saved).is_ok_and(|t| t.matches("layout = \"dwindle\"").count() == 3 && t.contains("split = ")) {
            assert!(Instant::now() < until, "never written down:\n{}", s.log());
            std::thread::sleep(Duration::from_millis(100));
        }
        before
    };
    CONFIG.with(|c| *c.borrow_mut() = Some(config.to_owned()));
    let s = Stroma::start_full(&[("HOME", home.as_os_str())], "--headless");
    let until = Instant::now() + Duration::from_secs(10);
    while places(&s).len() < 3 {
        assert!(Instant::now() < until, "not started again:\n{}", s.log());
        std::thread::sleep(Duration::from_millis(100));
    }
    s.settle();
    let after = places(&s);
    let close = before.iter().zip(&after).all(|((a, p), (b, q))| a == b && p.iter().zip(q).all(|(x, y)| (x - y).abs() <= 2));
    assert!(close, "laid out as before:\n{before:?}\n{after:?}\n{}", s.log());
    drop(s);
    let _ = std::fs::remove_dir_all(&home);
}

/// A window opened over another and closed gives the focus back to the
/// one it came from, told it is the active window again, and the screen
/// shows it; a fullscreen one too (Akusen, 2026-12-09: Telegram's picture
/// viewer closed left Telegram taking no keys, and the screen empty when
/// it was fullscreen).
#[test]
fn a_window_closed_gives_back_the_focus_and_the_screen() {
    const BLUE: [u8; 3] = [0x20, 0x60, 0xc0];
    for fullscreen in [false, true] {
        let mut s = Stroma::start();
        // Another column before it, as Steam beside Telegram: the strip
        // scrolls to the viewer's column and must come back.
        s.client(&["--app-id", "other", "--colour", "40c060"]);
        s.settle();
        let chat_client = s.client(&["--app-id", "chat", "--colour", "2060c0"]);
        s.settle();
        let chat = s.windows().into_iter().find(|w| w.app_id.as_deref() == Some("chat")).expect("the chat").id;
        chat_client.wait_for("active yes", Duration::from_secs(5));
        let mut args = vec!["--app-id", "viewer", "--colour", "c06040"];
        if fullscreen {
            args.push("--fullscreen");
        }
        let viewer = s.client(&args);
        s.settle();
        assert!(s.windows().iter().any(|w| w.app_id.as_deref() == Some("viewer") && w.focused), "the viewer focused (fullscreen {fullscreen})");
        chat_client.wait_for("active no", Duration::from_secs(5));
        s.act(Action::CloseWindow(None));
        viewer.wait_for("closed", Duration::from_secs(5));
        let until = Instant::now() + Duration::from_secs(3);
        while s.windows().iter().any(|w| w.app_id.as_deref() == Some("viewer")) {
            assert!(Instant::now() < until, "the viewer never closed");
            std::thread::sleep(Duration::from_millis(50));
        }
        s.settle();
        assert_eq!(s.focused(), Some(chat), "the focus back on the chat (fullscreen {fullscreen}):\n{}", s.log());
        // And told it is the active window again: a program with two
        // windows (Qt's) takes keys in the one it hears is active.
        let mut said = chat_client.wait_for("active ", Duration::from_secs(5));
        while said != "active yes" {
            said = chat_client.wait_for("active ", Duration::from_secs(5));
        }
        let w = s.windows().into_iter().find(|w| w.id == chat).unwrap();
        let (cx, cy) = (w.place[0] + w.place[2] / 2.0, w.place[1] + w.place[3] / 2.0);
        assert!(cx > 0.0 && cx < 1920.0, "the chat in view (fullscreen {fullscreen}): {:?}", w.place);
        assert_eq!(s.pixel_of("STROMA-1", cx, cy), BLUE, "and seen (fullscreen {fullscreen})");
    }
}

/// A program the person is not on asking to come forward (a chat at a
/// message, with a token made from no input of the person's) takes
/// nothing: the focus stays where it was, the window and its room are
/// told urgent, and back on it the urgency goes (Akusen, 2026-12-09:
/// Telegram took the focus at every message).
#[test]
fn a_window_asking_unasked_is_urgent_not_focused() {
    let mut s = Stroma::start();
    let events = s.events();
    let chat = s.client(&["--app-id", "chat", "--colour", "2060c0", "--activate-after", "1500"]);
    s.settle();
    s.client(&["--app-id", "work", "--colour", "c06040"]);
    s.settle();
    let id = |s: &Stroma, app: &str| s.windows().into_iter().find(|w| w.app_id.as_deref() == Some(app)).unwrap().id;
    let (chat_id, work_id) = (id(&s, "chat"), id(&s, "work"));
    assert_eq!(s.focused(), Some(work_id), "on the work");
    chat.wait_for("activation asked", Duration::from_secs(5));
    let mut seen = Seen::default();
    seen.until(&events, "the chat urgent", |e| e.windows.iter().any(|w| w.id == chat_id && w.urgent));
    assert!(seen.rooms.iter().any(|r| r.urgent), "its room urgent too");
    assert_eq!(s.focused(), Some(work_id), "the focus kept:\n{}", s.log());
    s.act(Action::FocusWindow(chat_id));
    s.settle();
    seen.until(&events, "the urgency gone", |e| e.windows.iter().any(|w| w.id == chat_id && !w.urgent));
}

/// A window whose pixels it says are PQ over BT.2020 (color-management-v1)
/// is decoded as it is drawn: bytes of 148, PQ's 203 cd/m² (its reference
/// white), are near SDR white on an SDR screen (compressed under it, as
/// Umbriel does), where the same bytes untagged are mid grey.
#[test]
fn a_window_in_pq_is_decoded_onto_the_screen() {
    let mut s = Stroma::start();
    s.client(&["--colour", "949494", "--pq"]);
    s.settle();
    let w = s.windows()[0].clone();
    let tagged = s.pixel(w.place[0] + 100.0, w.place[1] + 100.0);
    assert!(tagged.iter().all(|c| (238..=248).contains(c)), "PQ reference white drawn as {tagged:?}");
    s.client(&["--colour", "949494"]);
    s.settle();
    let plain = s.windows().into_iter().find(|x| x.id != w.id).unwrap();
    assert_eq!(s.pixel(plain.place[0] + 100.0, plain.place[1] + 100.0), [0x94; 3], "untagged, as its bytes are");
}

impl Stroma {
    /// Until the first monitor's HDR is `want` (its SDR white, None for
    /// SDR): how long that took.
    fn until_hdr(&self, want: Option<f32>, within: Duration) -> Duration {
        let start = Instant::now();
        while self.monitors()[0].hdr != want {
            assert!(start.elapsed() < within, "HDR never {want:?}: {:?}\n{}", self.monitors()[0].hdr, self.log());
            std::thread::sleep(Duration::from_millis(20));
        }
        start.elapsed()
    }
}

/// `hdr = "fullscreen"`: a monitor goes HDR while a window is fullscreen
/// on it, once it has stayed so half a second, and back to SDR two
/// seconds after it is gone (each switch blanks most monitors).
#[test]
fn a_fullscreen_hdr_monitor_follows_a_fullscreen_window() {
    CONFIG.with(|c| *c.borrow_mut() = Some("[[monitor]]\nname = \"STROMA-1\"\nhdr = \"fullscreen\"\n".into()));
    let mut s = Stroma::start_full(&[("STROMA_HEADLESS_HDR", "1".as_ref())], "--headless");
    s.client(&[]);
    s.settle();
    assert_eq!(s.monitors()[0].hdr, None, "SDR with no window fullscreen");
    s.client(&["--fullscreen"]);
    let on = s.until_hdr(Some(203.0), Duration::from_secs(5));
    assert!(on >= Duration::from_millis(400), "on at once: {on:?}");
    s.act(Action::CloseWindow(None));
    let off = s.until_hdr(None, Duration::from_secs(5));
    assert!(off >= Duration::from_millis(1800), "off at once: {off:?}");
}

/// `hdr = "auto"`: the screen is told as PQ while it runs in SDR; a
/// fullscreen window of SDR leaves the monitor in SDR; one whose surface
/// is described PQ turns it to HDR.
/// An SDR screen tells its panel's own primaries as its target, so a
/// program matching colours knows what the screen can show; its signal
/// stays sRGB at SDR's reference.
#[test]
fn an_sdr_screen_tells_its_panels_primaries() {
    let mut s = Stroma::start_with(&[("STROMA_HEADLESS_HDR", std::ffi::OsStr::new("1"))]);
    let asking = s.client(&["--describe"]);
    // Told in the protocol's order: the curve, then the target.
    let tf = asking.wait_for("screen tf", Duration::from_secs(5));
    assert!(tf.contains("Gamma22"), "{tf}");
    let target = asking.wait_for("screen target", Duration::from_secs(5));
    assert_eq!(target, "screen target 680000 320000 265000 690000 150000 60000 312700 329000", "{}", s.log());
}

/// A window whose pixels an ICC profile describes is drawn as they are:
/// its Display P3 red shown redder on an sRGB screen than the same
/// numbers untagged. A profile Stroma cannot show right is refused.
#[test]
fn a_clients_icc_profile_describes_its_pixels() {
    let dir = std::env::temp_dir().join(format!("stroma-test-icc-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (p3, pro) = (dir.join("p3.icc"), dir.join("prophoto.icc"));
    std::fs::write(&p3, moxcms::ColorProfile::new_display_p3().encode().unwrap()).unwrap();
    std::fs::write(&pro, moxcms::ColorProfile::new_pro_photo_rgb().encode().unwrap()).unwrap();
    let mut s = Stroma::start();
    let c = s.client(&["--colour", "c04040", "--icc", p3.to_str().unwrap()]);
    c.wait_for("icc ready", Duration::from_secs(5));
    s.settle();
    let p = s.windows()[0].place;
    let px = s.pixel(p[0] + p[2] / 2.0, p[1] + p[3] / 2.0);
    assert!(px[0] > 0xc8 && px[1] < 0x3c, "P3's red shown redder than its numbers: {px:02x?}; {}", s.log());
    let refused = s.client(&["--colour", "c04040", "--icc", pro.to_str().unwrap()]);
    refused.wait_for("icc failed", Duration::from_secs(5));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_auto_hdr_monitor_follows_hdr_content_fullscreen() {
    CONFIG.with(|c| *c.borrow_mut() = Some("[[monitor]]\nname = \"STROMA-1\"\nhdr = \"auto\"\nsdr-white = 300\n".into()));
    let mut s = Stroma::start_full(&[("STROMA_HEADLESS_HDR", "1".as_ref())], "--headless");
    // Told HDR while it is still SDR, so a game finds it before going
    // fullscreen.
    let asking = s.client(&["--describe"]);
    let tf = asking.wait_for("screen tf", Duration::from_secs(5));
    assert!(tf.contains("St2084Pq"), "the screen told as {tf}");
    assert_eq!(asking.wait_for("screen reference", Duration::from_secs(5)), "screen reference 300");
    s.act(Action::CloseWindow(None));
    s.settle();
    s.client(&["--fullscreen"]);
    s.settle();
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(s.monitors()[0].hdr, None, "SDR content fullscreen keeps SDR");
    s.act(Action::CloseWindow(None));
    s.settle();
    s.client(&["--fullscreen", "--pq"]);
    s.until_hdr(Some(300.0), Duration::from_secs(5));
}

/// Direct scanout is chosen from the frame composed: a fullscreen window
/// alone on a head is a client's picture covering it (here a shared-memory
/// one, so it is drawn: the reason says the rest held); one not said
/// opaque, the cursor drawn over it, or `direct-scanout = false`, keeps
/// it drawn too; the cursor of a pointer elsewhere does not; with no
/// window fullscreen nothing is said.
#[test]
fn direct_scanout_is_chosen_from_the_frame() {
    let scanout = |s: &Stroma| s.monitors()[0].scanout.clone();
    let mut s = Stroma::start();
    s.client(&[]);
    s.settle();
    assert_eq!(scanout(&s), None, "no window fullscreen");
    s.client(&["--fullscreen", "--app-id", "full"]);
    s.settle();
    // The pointer away from this head: no cursor drawn over it.
    s.input(Input::Motion { x: 5000.0, y: 5000.0 });
    s.settle();
    // Not said opaque: what is under would show through its alpha.
    s.client(&["--fullscreen", "--app-id", "see-through"]);
    s.settle();
    assert_eq!(scanout(&s).as_deref(), Some("the picture on top is not opaque"));
    s.client(&["--fullscreen", "--opaque", "--app-id", "again", "--colour", "102030"]);
    s.settle();
    assert_eq!(scanout(&s).as_deref(), Some("its buffer is not a dmabuf"), "{:?}", s.windows());
    // The pointer over it: its cursor, drawn with the frame (headless has
    // no cursor plane), lies over the picture.
    s.input(Input::Motion { x: 500.0, y: 500.0 });
    s.settle();
    assert_eq!(scanout(&s).as_deref(), Some("the picture on top does not cover the screen"));
    std::fs::write(s.dir.join("config.toml"), "[[monitor]]\nname = \"STROMA-1\"\ndirect-scanout = false\n").unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while scanout(&s).as_deref() != Some("off in its config") {
        assert!(Instant::now() < until, "still {:?}", scanout(&s));
        s.client(&["--fullscreen", "--opaque", "--app-id", "more"]);
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// A fullscreen window tears where its monitor's config lets it and it
/// asks, or a rule asks for it; a rule's no is the last word, and nothing
/// but a fullscreen window does.
#[test]
fn tearing_is_the_monitors_leave_and_the_windows_wish() {
    let mut s = Stroma::start();
    let config = |s: &Stroma, text: &str| std::fs::write(s.dir.join("config.toml"), text).unwrap();
    let until = |s: &Stroma, what: &str, tears: bool| {
        let end = Instant::now() + Duration::from_secs(5);
        while s.monitors()[0].tearing != tears {
            assert!(Instant::now() < end, "{what}: {:?}\n{}", s.monitors()[0], s.log());
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    const ON: &str = "[[monitor]]\nname = \"STROMA-1\"\ntearing = true\n";
    s.client(&["--fullscreen", "--opaque", "--tear", "--app-id", "game"]);
    s.settle();
    assert!(!s.monitors()[0].tearing, "off unless set");
    config(&s, ON);
    until(&s, "asked and let", true);
    config(&s, &format!("{ON}[[rule]]\napp-id = \"game\"\ntearing = false\n"));
    until(&s, "a rule's no", false);
    config(&s, ON);
    until(&s, "asked again", true);
    s.act(Action::ToggleFullscreen);
    until(&s, "in its tile", false);
    s.client(&["--fullscreen", "--opaque", "--app-id", "film"]);
    s.settle();
    assert!(!s.monitors()[0].tearing, "it does not ask");
    config(&s, &format!("{ON}[[rule]]\napp-id = \"film\"\ntearing = true\n"));
    until(&s, "a rule's yes", true);
}

/// A monitor's ICC profile is read when the configuration is: its name is
/// told, a file that is no profile is said, and none named is none.
#[test]
fn a_monitors_icc_profile_is_read_and_said() {
    // sRGB's primaries, gamma 2.2: the least a profile holds.
    let profile = |name: &str| {
        let mut tags: Vec<([u8; 4], Vec<u8>)> = Vec::new();
        let fixed = |v: f64| ((v * 65536.0).round() as i32).to_be_bytes();
        for (tag, xyz) in [(b"rXYZ", [0.4361, 0.2225, 0.0139]), (b"gXYZ", [0.3851, 0.7169, 0.0971]), (b"bXYZ", [0.1431, 0.0606, 0.7139]), (b"wtpt", [0.9642, 1.0, 0.8249])] {
            let mut t = b"XYZ \0\0\0\0".to_vec();
            xyz.iter().for_each(|v| t.extend(fixed(*v)));
            tags.push((*tag, t));
        }
        for tag in [b"rTRC", b"gTRC", b"bTRC"] {
            tags.push((*tag, b"curv\0\0\0\0\0\0\0\x01\x02\x33\0\0".to_vec()));
        }
        let mut desc = b"desc\0\0\0\0".to_vec();
        desc.extend((name.len() as u32 + 1).to_be_bytes());
        desc.extend(name.as_bytes());
        desc.resize(desc.len() + 1 + 4 + 4 + 2 + 1 + 67, 0);
        desc.resize(desc.len().next_multiple_of(4), 0);
        tags.push((*b"desc", desc));
        let mut out = vec![0u8; 128];
        out[8..10].copy_from_slice(&[2, 0x40]);
        out[12..24].copy_from_slice(b"mntrRGB XYZ ");
        out[36..40].copy_from_slice(b"acsp");
        out[68..80].copy_from_slice(&[fixed(0.9642), fixed(1.0), fixed(0.8249)].concat());
        out.extend((tags.len() as u32).to_be_bytes());
        let mut at = 132 + tags.len() * 12;
        for (tag, t) in &tags {
            out.extend(tag);
            out.extend((at as u32).to_be_bytes());
            out.extend((t.len() as u32).to_be_bytes());
            at += t.len();
        }
        tags.iter().for_each(|(_, t)| out.extend(t));
        let len = out.len() as u32;
        out[..4].copy_from_slice(&len.to_be_bytes());
        out
    };
    let s = Stroma::start();
    let file = s.dir.join("desk.icc");
    let said = |s: &Stroma| s.monitors()[0].clone();
    let config = |s: &Stroma, icc: &str| std::fs::write(s.dir.join("config.toml"), format!("[[monitor]]\nname = \"STROMA-1\"\n{icc}")).unwrap();
    let until = |s: &Stroma, what: &str, held: &dyn Fn(&stroma_ipc::Monitor) -> bool| {
        let end = Instant::now() + Duration::from_secs(5);
        while !held(&said(s)) {
            assert!(Instant::now() < end, "{what}: {:?}\n{}", said(s), s.log());
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    assert_eq!((said(&s).icc, said(&s).icc_error), (None, None));
    std::fs::write(&file, profile("Desk, D65")).unwrap();
    config(&s, &format!("icc = {file:?}\n"));
    until(&s, "the profile read", &|m| m.icc.as_deref() == Some("Desk, D65") && m.icc_error.is_none());
    std::fs::write(&file, "not one at all").unwrap();
    config(&s, &format!("icc = {file:?}\n\n"));
    until(&s, "the file said to be none", &|m| m.icc.is_none() && m.icc_error.as_deref() == Some("not an ICC profile"));
    config(&s, "icc = \"/nowhere/desk.icc\"\n");
    until(&s, "the file missing", &|m| m.icc_error.as_deref().is_some_and(|e| e.contains("No such file")));
    config(&s, "");
    until(&s, "none again", &|m| m.icc.is_none() && m.icc_error.is_none());
}

/// A client asking what its screen is (color-management-v1's
/// `get_information`, which a terminal does as it opens) is told, and
/// Stroma lives on: `done` sent inside that request panicked
/// wayland-backend and ended Akusen's session (2026-12-09).
#[test]
fn a_client_asking_what_the_screen_is_is_told() {
    let mut s = Stroma::start();
    s.client(&["--describe"]);
    s.settle();
    s.client(&[]);
    s.settle();
    assert_eq!(s.windows().len(), 2, "Stroma still there:\n{}", s.log());
}

/// An X11 window its program paints clear and then closes leaves with what
/// it showed before: Steam's windows do so, and the window was gone at
/// once, its frame leaving alone (Akusen, 2026-12-09).
#[test]
fn an_x11_window_emptied_before_it_closes_leaves_with_what_it_showed() {
    const ORANGE: [u8; 3] = [0xc0, 0x60, 0x40];
    // Eight times slower: the leaving lasts over a second.
    let mut s = Stroma::start_with(&[("STROMA_XWAYLAND", std::ffi::OsStr::new("1")), ("STROMA_SLOW", std::ffi::OsStr::new("8"))]);
    let until = Instant::now() + Duration::from_secs(10);
    let display = loop {
        if let Some(d) = s.log().lines().find_map(|l| l.split("Xwayland ready: DISPLAY=").nth(1).map(str::to_owned)) {
            break d.trim().to_owned();
        }
        assert!(Instant::now() < until, "Xwayland never ready; the log:\n{}", s.log());
        std::thread::sleep(Duration::from_millis(50));
    };
    let x = s.client_x11(&display, &["--argb", "--colour", "c06040", "--leave-after", "6000", "--emptied"]);
    x.wait_for("x11 mapped", Duration::from_secs(10));
    s.settle();
    let w = s.windows().into_iter().find(|w| w.app_id.as_deref() == Some("stroma-x11")).expect("the X11 window");
    assert_eq!(s.pixel(w.place[0] + 50.0, w.place[1] + 50.0), ORANGE);
    x.wait_for("x11 left", Duration::from_secs(10));
    let until = Instant::now() + Duration::from_secs(5);
    while !s.log().contains("(stroma-x11) closed") {
        assert!(Instant::now() < until, "the window never closed");
        std::thread::sleep(Duration::from_millis(10));
    }
    let shot = s.dir.join("leaving.png");
    s.ask(Request::Screenshot(shot.to_string_lossy().into_owned()));
    let leaving = image::open(&shot).unwrap().to_rgba8();
    let near = |p: &image::Rgba<u8>| p.0[..3].iter().zip(ORANGE).all(|(a, b)| a.abs_diff(b) < 40);
    assert!(leaving.pixels().filter(|p| near(p)).count() > 1000, "the window seen as it was while it leaves");
    s.settle();
    assert_ne!(s.pixel(w.place[0] + 50.0, w.place[1] + 50.0), ORANGE, "the window has left");
}

/// With no shell, a screen shows the config's background: its colour, and
/// its picture over it once decoded (`[background]`); at rest after.
#[test]
fn a_screen_without_a_shell_shows_the_configured_background() {
    let dir = std::env::temp_dir().join(format!("stroma-background-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let picture = dir.join("halves.png");
    image::RgbImage::from_fn(64, 32, |x, _| if x < 32 { image::Rgb([200, 40, 40]) } else { image::Rgb([40, 200, 40]) }).save(&picture).unwrap();
    CONFIG.with(|c| *c.borrow_mut() = Some("[background]\ncolour = \"#203040\"\n".into()));
    let s = Stroma::start();
    s.settle();
    assert_eq!(s.pixel(960.0, 540.0), [0x20, 0x30, 0x40], "the colour, flat");
    drop(s);
    CONFIG.with(|c| *c.borrow_mut() = Some(format!("[background]\ncolour = \"#203040\"\nimage = \"{}\"\nfit = \"fill\"\n", picture.display())));
    let s = Stroma::start();
    let until = Instant::now() + Duration::from_secs(5);
    while s.pixel(480.0, 540.0) != [200, 40, 40] {
        assert!(Instant::now() < until, "the picture never showed: {:?}", s.pixel(480.0, 540.0));
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(s.pixel(1440.0, 540.0), [40, 200, 40], "stretched over the screen");
    s.settle();
    let r = rest(&s);
    assert_eq!((r.frames, r.wakeups), (0, 0), "at rest once shown: {r:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// How many of a screenshot's middle row are near a colour.
fn run_of(s: &Stroma, colour: [u8; 3]) -> usize {
    let shot = s.dir.join("row.png");
    s.ask(Request::Screenshot(shot.to_string_lossy().into_owned()));
    let img = image::open(&shot).unwrap().to_rgba8();
    let y = img.height() / 2;
    (0..img.width()).filter(|x| img.get_pixel(*x, y).0[..3].iter().zip(colour).all(|(a, b)| a.abs_diff(b) < 8)).count()
}

/// A window shrinking shows the picture it had until its frame is there,
/// though its client has drawn the smaller one at once (docs/questions.md,
/// 24: `hold`); made smaller again on the way, still.
#[test]
fn a_shrinking_window_is_never_empty() {
    const ORANGE: [u8; 3] = [0xc0, 0x60, 0x40];
    let mut s = Stroma::start_with(&[("STROMA_SLOW", std::ffi::OsStr::new("12"))]);
    let c = s.client(&["--colour", "c06040"]);
    s.settle();
    let id = s.focused().unwrap();
    let wide = |s: &Stroma| s.windows().into_iter().find(|w| w.id == id).unwrap().place[2] as usize;
    let half = wide(&s);
    s.act(Action::ToggleMaximized);
    s.settle();
    let whole = wide(&s);
    assert!(whole > half + 400, "maximized: {half} to {whole}");
    assert!(run_of(&s, ORANGE) + 8 > whole, "drawn as wide as the screen");
    while c.lines.try_recv().is_ok() {}
    s.act(Action::ToggleMaximized);
    c.wait_for(&format!("configured {half} "), Duration::from_secs(2));
    std::thread::sleep(Duration::from_millis(100));
    let first = run_of(&s, ORANGE);
    assert!(first > half + 200, "setting out, its frame still wide is full: {first} of {half}");
    s.act(Action::ResizeColumn(-20));
    let less = wide(&s);
    assert!(less < half, "smaller still: {less}");
    c.wait_for(&format!("configured {less} "), Duration::from_secs(2));
    std::thread::sleep(Duration::from_millis(50));
    let second = run_of(&s, ORANGE);
    assert!(second > half + 50, "sent elsewhere on its way, full: {second}");
    s.settle();
    let last = run_of(&s, ORANGE);
    assert!(last.abs_diff(less) < 8, "at rest as its client drew it: {last} of {less}");
}

/// See-through, a window shrinking covers as much all the way: its two
/// pictures, one fading into the other, do not darken it. Followed until it
/// is there: a screenshot holds the frames up, so how far the animation has
/// come cannot be told by the clock, and the old picture fades in the last
/// part of the way alone.
#[test]
fn a_see_through_window_shrinks_at_one_opacity() {
    CONFIG.with(|c| *c.borrow_mut() = Some("[window]\nopacity-focused = 0.5\nopacity-unfocused = 0.5\n\n[background]\ncolour = \"#000000\"\n".into()));
    let mut s = Stroma::start_with(&[("STROMA_SLOW", std::ffi::OsStr::new("4"))]);
    s.client(&["--colour", "c06040"]);
    s.settle();
    // How wide the window is drawn, and its red in the middle.
    let look = |s: &Stroma| -> (usize, u8) {
        let shot = s.dir.join("row.png");
        s.ask(Request::Screenshot(shot.to_string_lossy().into_owned()));
        let img = image::open(&shot).unwrap().to_rgb8();
        let y = img.height() / 2;
        ((0..img.width()).filter(|x| img.get_pixel(*x, y).0[0] > 40).count(), img.get_pixel(960, y).0[0])
    };
    let (half, _) = look(&s);
    s.act(Action::ToggleMaximized);
    s.settle();
    let (whole, red) = look(&s);
    assert!(whole > half + 400, "maximized: {half} to {whole}");
    s.act(Action::ToggleMaximized);
    let mut seen = Vec::new();
    let until = Instant::now() + Duration::from_secs(20);
    while seen.last().is_none_or(|(wide, _)| *wide > half) {
        assert!(Instant::now() < until, "never there, {half}: {seen:?}");
        seen.push(look(&s));
    }
    let fading = seen.iter().filter(|(wide, _)| *wide > half && *wide < half + (whole - half) * 15 / 100).count();
    assert!(fading > 5, "its fade seen {fading} times: {seen:?}");
    assert!(seen.iter().all(|(_, r)| r.abs_diff(red) < 8), "{red} all the way: {seen:?}");
}

/// Zoomed, a monitor shows the part around its pointer, larger, the pointer
/// where it was; the other monitor and a screenshot of a program's show all.
#[test]
fn a_zoomed_monitor_shows_the_part_around_the_pointer() {
    let mut s = Stroma::start_full(&[("STROMA_HEADLESS_INTO", "1".as_ref())], "--headless=1200x800+1200x800");
    s.client(&["--colour", "c06040"]);
    s.settle();
    let w = s.windows()[0].place;
    let shown = |s: &Stroma, monitor: &str| {
        let path = s.dir.join(format!("{monitor}.png"));
        s.ask(Request::ScreenshotOf { path: path.to_string_lossy().into_owned(), monitor: monitor.to_owned() });
        image::open(path).unwrap().to_rgb8()
    };
    let alike = |a: image::Rgb<u8>, b: image::Rgb<u8>| (0..3).all(|c| a[c].abs_diff(b[c]) <= 4);
    // On the window's left edge, half way down.
    let p = (w[0], w[1] + w[3] / 2.0);
    s.input(Input::Motion { x: p.0, y: p.1 });
    s.settle();
    let events = s.events();
    let mut seen = Seen::default();
    seen.until(&events, "everything", |s| s.keyboard.is_some());
    let (whole, other) = (shown(&s, "STROMA-1"), shown(&s, "STROMA-2"));
    s.act(Action::ZoomTo(200, None));
    s.settle();
    seen.until(&events, "the zoom", |s| s.zoom.len() == 1 && s.zoom[0].monitor == "STROMA-1" && s.zoom[0].percent == 200);
    let zoomed = shown(&s, "STROMA-1");
    let (mut same, mut all) = (0, 0);
    for y in (5..795).step_by(10) {
        for x in (5..1195).step_by(10) {
            let from = (p.0 + (f64::from(x) + 0.5 - p.0) / 2.0, p.1 + (f64::from(y) + 0.5 - p.1) / 2.0);
            all += 1;
            same += usize::from(alike(*zoomed.get_pixel(x, y), *whole.get_pixel(from.0 as u32, from.1 as u32)));
        }
    }
    assert!(same * 100 >= all * 97, "{same} of {all} points as the part around the pointer");
    assert!(whole.pixels().zip(zoomed.pixels()).filter(|(a, b)| !alike(**a, **b)).count() > 10_000, "and not as it was");
    assert_eq!(other, shown(&s, "STROMA-2"), "the other monitor as it was");
    // Still, it draws nothing.
    let n = s.frames();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(s.frames(), n, "a frame at rest");
    // The pointer on the other monitor: the zoom stays where it was left.
    s.input(Input::Motion { x: 1800.0, y: 100.0 });
    s.settle();
    let left = shown(&s, "STROMA-1");
    assert!(alike(*left.get_pixel(1100, 400), *zoomed.get_pixel(1100, 400)));
    s.input(Input::Motion { x: p.0, y: p.1 });
    s.act(Action::ToggleZoom);
    s.settle();
    seen.until(&events, "out", |s| s.zoom.is_empty());
    let out = shown(&s, "STROMA-1");
    assert!(whole.pixels().zip(out.pixels()).all(|(a, b)| alike(*a, *b)), "out, as it was");
}

/// The pointer on a zoomed monitor is made at the size it is seen: from the
/// theme's own drawing where it has one, its edges as sharp as without the
/// zoom, not its picture's pixels grown.
#[test]
fn the_pointer_on_a_zoomed_monitor_is_sharp() {
    let icons = std::env::temp_dir().join(format!("stroma-drawn-cursor-{}", std::process::id()));
    let (pictures, drawing) = (icons.join("stroma-drawn/cursors"), icons.join("stroma-drawn/cursors_scalable/default"));
    std::fs::create_dir_all(&pictures).unwrap();
    std::fs::create_dir_all(&drawing).unwrap();
    // The picture: 24 blue pixels a side. The drawing: red, the left half
    // of it.
    let mut file = Vec::new();
    for v in [0x7275_6358u32, 16, 0x1_0000, 1, 0xfffd_0002, 24, 28, 36, 0xfffd_0002, 24, 1, 24, 24, 0, 0, 0] {
        file.extend_from_slice(&v.to_le_bytes());
    }
    for _ in 0..24 * 24 {
        file.extend_from_slice(&0xff00_00ffu32.to_le_bytes());
    }
    std::fs::write(pictures.join("default"), &file).unwrap();
    std::fs::write(drawing.join("metadata.json"), r#"[{"filename": "default.svg", "hotspot_x": 0, "hotspot_y": 0, "nominal_size": 24}]"#).unwrap();
    std::fs::write(drawing.join("default.svg"), r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24"><rect width="12" height="24" fill="#ff0000"/></svg>"##).unwrap();
    CONFIG.with(|c| *c.borrow_mut() = Some("[input.cursor]\ntheme = \"stroma-drawn\"\nsize = 24\n\n[background]\ncolour = \"#000000\"\n".into()));
    let s = Stroma::start_with(&[("XCURSOR_PATH", icons.as_os_str()), ("STROMA_HEADLESS_INTO", "1".as_ref())]);
    let shown = || {
        let path = s.dir.join("zoomed.png");
        s.ask(Request::ScreenshotOf { path: path.to_string_lossy().into_owned(), monitor: "STROMA-1".to_owned() });
        image::open(path).unwrap().to_rgb8()
    };
    s.input(Input::Motion { x: 300.0, y: 300.0 });
    s.settle();
    assert_eq!(shown().get_pixel(318, 310).0, [0, 0, 255], "the picture, at its own size: {}", s.log());
    s.act(Action::ZoomTo(800, None));
    s.settle();
    let zoomed = shown();
    let _ = std::fs::remove_dir_all(&icons);
    // Eight times larger, from where the pointer is: 96 red pixels.
    let row: Vec<[u8; 3]> = (300..500).map(|x| zoomed.get_pixel(x, 340).0).collect();
    let red = row.iter().filter(|p| **p == [255, 0, 0]).count();
    let between = row.iter().filter(|p| **p != [255, 0, 0] && **p != [0, 0, 0]).count();
    assert!(red.abs_diff(96) <= 2 && between <= 2, "{red} red, {between} between: {}", s.log());
}

/// A finger on a zoomed monitor touches what it sees under it.
#[test]
fn a_finger_on_a_zoomed_monitor_touches_what_it_sees() {
    let mut s = Stroma::start();
    let c = s.client(&["--colour", "c06040"]);
    s.settle();
    s.input(Input::Motion { x: 960.0, y: 540.0 });
    s.act(Action::ZoomTo(200, None));
    s.settle();
    let w = s.windows()[0].place;
    // The window's (700, 500) as the zoom around the middle shows it.
    let (x, y) = (960.0 + (w[0] + 700.0 - 960.0) * 2.0, 540.0 + (w[1] + 500.0 - 540.0) * 2.0);
    s.input(Input::TouchDown { slot: 0, x, y });
    s.input(Input::TouchFrame);
    s.input(Input::TouchMotion { slot: 0, x: x + 20.0, y });
    s.input(Input::TouchFrame);
    c.wait_for("touch down 0 700 500", Duration::from_secs(5));
    c.wait_for("touch motion 0 710 500", Duration::from_secs(5));
}

// Gestures (crate::gestures, crate::touch).

impl Stroma {
    /// Fingers swept over a touchpad by so much, a little at a time, not
    /// lifted.
    fn sweep(&self, (dx, dy): (f64, f64)) {
        for _ in 0..10 {
            self.input(Input::SwipeUpdate { dx: dx / 10.0, dy: dy / 10.0, ux: dx / 10.0, uy: dy / 10.0 });
            std::thread::sleep(Duration::from_millis(8));
        }
    }

    /// Lifted after standing still, so that nothing is a flick.
    fn lift(&self) {
        std::thread::sleep(Duration::from_millis(250));
        self.input(Input::SwipeEnd { cancelled: false });
        self.settle();
    }

    fn place(&self, id: u64) -> [f64; 4] {
        self.windows().into_iter().find(|w| w.id == id).unwrap().place
    }

    /// So many fingers on the glass around a point, moved by so much, a
    /// little at a time, not lifted.
    fn fingers(&self, n: u32, (x, y): (f64, f64), (dx, dy): (f64, f64)) {
        for i in 0..n {
            self.input(Input::TouchDown { slot: i, x: x + f64::from(i) * 60.0, y });
            self.input(Input::TouchFrame);
        }
        for k in 1..=10 {
            let t = f64::from(k) / 10.0;
            for i in 0..n {
                self.input(Input::TouchMotion { slot: i, x: x + f64::from(i) * 60.0 + dx * t, y: y + dy * t });
            }
            self.input(Input::TouchFrame);
            std::thread::sleep(Duration::from_millis(8));
        }
    }

    fn lift_fingers(&self, n: u32) {
        for i in 0..n {
            self.input(Input::TouchUp { slot: i });
            self.input(Input::TouchFrame);
        }
    }
}

/// Three fingers along the columns: the strip follows them, a step of
/// travel a column however wide, and let go it rests on the nearest; a
/// flick goes on to the next; one cancelled goes back.
#[test]
fn three_fingers_move_between_the_columns() {
    let mut s = Stroma::start();
    let a = s.window();
    s.window();
    let c = s.window();
    s.act(Action::FocusWindow(a));
    s.settle();
    let start = s.place(c)[0];
    s.input(Input::SwipeBegin { fingers: 3 });
    s.sweep((-120.0, 0.0));
    let part = s.place(c)[0];
    s.sweep((-100.0, 10.0));
    let more = s.place(c)[0];
    assert!(start > part && part > more, "it follows the fingers: {start} {part} {more}");
    assert_eq!(s.focused(), Some(a), "the focus waits");
    s.lift();
    assert_eq!(s.focused(), Some(c), "the column brought into view");
    assert!(s.place(c)[0] + s.place(c)[2] <= 1920.0, "whole: {:?}", s.place(c));
    // A flick back, short: the column before, all the same.
    s.input(Input::SwipeBegin { fingers: 3 });
    s.input(Input::SwipeUpdate { dx: 20.0, dy: 0.0, ux: 20.0, uy: 0.0 });
    std::thread::sleep(Duration::from_millis(20));
    s.input(Input::SwipeUpdate { dx: 50.0, dy: 0.0, ux: 50.0, uy: 0.0 });
    s.input(Input::SwipeEnd { cancelled: false });
    s.settle();
    assert_eq!(s.focused(), Some(a), "a flick completes it");
    // Cancelled (the hand rested on the touchpad): nothing changes.
    let before = s.place(a);
    s.input(Input::SwipeBegin { fingers: 3 });
    s.sweep((-200.0, 0.0));
    assert_ne!(s.place(a), before);
    s.input(Input::SwipeEnd { cancelled: true });
    s.settle();
    assert_eq!((s.focused(), s.place(a)), (Some(a), before));
    let r = rest(&s);
    assert_eq!((r.frames, r.wakeups), (0, 0), "at rest: {r:?}");
}

/// Three fingers across the columns: the rooms, the next coming in as they
/// go and shown once they let go.
#[test]
fn three_fingers_move_between_the_rooms() {
    let mut s = Stroma::start();
    let (a, _, c) = three_in_two_rooms(&mut s);
    assert!(colour_at(&s, BLUE).is_none());
    s.input(Input::SwipeBegin { fingers: 3 });
    s.sweep((0.0, -200.0));
    std::thread::sleep(Duration::from_millis(200));
    assert!(colour_at(&s, BLUE).is_some() && colour_at(&s, RED).is_some(), "both rooms seen on the way");
    assert_eq!(s.focused(), Some(a));
    s.lift();
    assert_eq!(s.focused(), Some(c));
    assert!(colour_at(&s, RED).is_none(), "the second room shown");
    // Past the last room there is nothing: it gives, and comes back.
    s.input(Input::SwipeBegin { fingers: 3 });
    s.sweep((0.0, 900.0));
    s.lift();
    assert_eq!(s.focused(), Some(a), "never past the first");
}

/// Four fingers up draw the overview back as far as they go, and leave it
/// open past half the way; down, they close it.
#[test]
fn four_fingers_draw_the_overview() {
    let mut s = Stroma::start();
    let (a, _, _) = three_in_two_rooms(&mut s);
    let red = |s: &Stroma| colour_at(s, RED).map_or(0, |c| c.2);
    let whole = red(&s);
    s.input(Input::SwipeBegin { fingers: 4 });
    s.sweep((0.0, -100.0));
    std::thread::sleep(Duration::from_millis(250));
    let part = red(&s);
    assert!(part < whole && part * 3 > whole, "drawn back in part: {part} of {whole}");
    s.sweep((0.0, -150.0));
    s.lift();
    let open = red(&s);
    assert!(open * 3 < whole && open < part, "open: {open} of {whole}");
    s.input(Input::SwipeBegin { fingers: 4 });
    s.sweep((0.0, 250.0));
    s.lift();
    assert_eq!(red(&s), whole, "left");
    assert_eq!(s.focused(), Some(a));
    // Not far enough: it goes back.
    s.input(Input::SwipeBegin { fingers: 4 });
    s.sweep((0.0, -80.0));
    s.lift();
    assert_eq!(red(&s), whole);
    let r = rest(&s);
    assert_eq!((r.frames, r.wakeups), (0, 0), "at rest: {r:?}");
}

/// A window alone in each of three rooms, the first shown, the overview
/// open: their ids.
fn a_room_each_in_the_overview(s: &mut Stroma) -> [u64; 3] {
    let ids = [(1, "c06040"), (2, "40c060"), (3, "4060c0")].map(|(room, colour)| {
        s.act(Action::GoToRoom(room));
        let before: Vec<u64> = s.windows().iter().map(|w| w.id).collect();
        s.client(&["--colour", colour]);
        s.settle();
        s.windows().iter().map(|w| w.id).find(|id| !before.contains(id)).unwrap()
    });
    s.act(Action::GoToRoom(1));
    s.act(Action::ToggleOverview);
    s.input(Input::Motion { x: 4.0, y: 540.0 });
    s.settle();
    ids
}

/// The window of this colour drawn in the middle of the screen.
#[track_caller]
fn in_the_middle(s: &Stroma, colour: [u8; 3], when: &str) {
    let (x, y, _) = colour_at(s, colour).unwrap_or_else(|| panic!("{when}: its window is not in sight"));
    assert!((x - 960.0).abs() < 4.0 && (y - 540.0).abs() < 4.0, "{when}: its window is at {x:.0}, {y:.0}");
}

/// In the overview the room gone to is in the middle, however it is gone
/// to (Akusen 2026-12-15: the focus going to its window, still on its way,
/// moved the camera to bring it in, and it stayed moved), and though the
/// map had been moved by hand.
#[test]
fn the_overview_keeps_the_room_shown_in_the_middle() {
    let mut s = Stroma::start();
    let ids = a_room_each_in_the_overview(&mut s);
    in_the_middle(&s, RED, "opened");
    for (by, id, colour) in [(120, ids[1], GREEN), (120, ids[2], BLUE), (-120, ids[1], GREEN), (-120, ids[0], RED)] {
        s.input(Input::Axis { dy: f64::from(by) / 8.0, steps: by });
        s.settle();
        assert_eq!(s.focused(), Some(id));
        in_the_middle(&s, colour, "a notch of the wheel");
    }
    // Two at once, the second while the first moves.
    s.input(Input::Axis { dy: 15.0, steps: 120 });
    std::thread::sleep(Duration::from_millis(60));
    s.input(Input::Axis { dy: 15.0, steps: 120 });
    s.settle();
    in_the_middle(&s, BLUE, "two notches");
    s.act(Action::GoToRoom(1));
    s.settle();
    in_the_middle(&s, RED, "a key");
    // Moved by hand (a drag on nothing, where the key did not bring the
    // pointer), then on to a room.
    s.input(Input::Motion { x: 200.0, y: 700.0 });
    s.input(Input::Button { button: 272, pressed: true });
    s.input(Input::Motion { x: 300.0, y: 760.0 });
    s.input(Input::Motion { x: 400.0, y: 800.0 });
    s.input(Input::Button { button: 272, pressed: false });
    s.settle();
    let (x, ..) = colour_at(&s, RED).expect("the map moved, its window in sight");
    assert!(x > 1100.0, "the map stays where it is put: {x:.0}");
    s.input(Input::Axis { dy: 15.0, steps: 120 });
    s.settle();
    in_the_middle(&s, GREEN, "a notch, the map moved by hand");
    let r = rest(&s);
    assert_eq!((r.frames, r.wakeups), (0, 0), "at rest: {r:?}");
}

/// Two fingers scrolling in the overview move the rooms as three do: with
/// the fingers, to the nearest room when they lift, and nothing left over
/// for the next time (Akusen 2026-12-15: a notch every 50 units of travel
/// went through several).
#[test]
fn two_fingers_in_the_overview_go_to_the_next_room() {
    let mut s = Stroma::start();
    let ids = a_room_each_in_the_overview(&mut s);
    let scroll = |s: &Stroma, by: f64, wait: u64| {
        for _ in 0..10 {
            s.input(Input::Scroll { dx: None, dy: Some(by / 10.0) });
            std::thread::sleep(Duration::from_millis(8));
        }
        std::thread::sleep(Duration::from_millis(wait));
    };
    let lift = |s: &Stroma| {
        s.input(Input::Scroll { dx: Some(0.0), dy: Some(0.0) });
        s.settle();
    };
    scroll(&s, 120.0, 250);
    let (_, y, _) = colour_at(&s, RED).expect("the first room's window");
    assert!(y < 500.0 && y > 200.0, "it follows the fingers: {y:.0}");
    lift(&s);
    assert_eq!(s.focused(), Some(ids[0]), "not far enough: back");
    in_the_middle(&s, RED, "back");
    for _ in 0..3 {
        scroll(&s, 100.0, 250);
        lift(&s);
    }
    assert_eq!(s.focused(), Some(ids[0]), "nothing is left over from a scroll to the next");
    scroll(&s, 280.0, 250);
    lift(&s);
    assert_eq!(s.focused(), Some(ids[1]), "one room, not several");
    in_the_middle(&s, GREEN, "the next room");
    // A flick, short: the next.
    scroll(&s, 90.0, 0);
    lift(&s);
    assert_eq!(s.focused(), Some(ids[2]), "a flick goes to the next");
    in_the_middle(&s, BLUE, "flicked");
    scroll(&s, -560.0, 250);
    lift(&s);
    assert_eq!(s.focused(), Some(ids[0]), "far, two rooms");
    in_the_middle(&s, RED, "two rooms back");
    // Sideways, nothing.
    for _ in 0..10 {
        s.input(Input::Scroll { dx: Some(30.0), dy: None });
    }
    lift(&s);
    in_the_middle(&s, RED, "sideways");
    let r = rest(&s);
    assert_eq!((r.frames, r.wakeups), (0, 0), "at rest: {r:?}");
}

/// Three fingers pinched zoom the screen as far as they spread; two do
/// with Mod held, and are the program's without.
#[test]
fn pinched_fingers_zoom_the_screen() {
    let mut s = Stroma::start();
    s.window();
    let events = s.events();
    let mut seen = Seen::default();
    s.input(Input::PinchBegin { fingers: 2 });
    s.input(Input::PinchUpdate { dx: 0.0, dy: 0.0, scale: 2.0, rotation: 0.0 });
    s.input(Input::PinchEnd { cancelled: false });
    s.settle();
    assert!(seen.zoom.is_empty());
    s.input(Input::PinchBegin { fingers: 3 });
    for scale in [1.2, 1.6, 2.0] {
        s.input(Input::PinchUpdate { dx: 0.0, dy: 0.0, scale, rotation: 0.0 });
    }
    s.input(Input::PinchEnd { cancelled: false });
    seen.until(&events, "zoomed", |s| s.zoom.first().is_some_and(|z| z.percent == 200));
    s.key(SUPER, true);
    s.input(Input::PinchBegin { fingers: 2 });
    s.input(Input::PinchUpdate { dx: 0.0, dy: 0.0, scale: 0.4, rotation: 0.0 });
    s.input(Input::PinchEnd { cancelled: false });
    s.key(SUPER, false);
    seen.until(&events, "out again", |s| s.zoom.is_empty());
}

/// Two fingers scrolling are told as fingers, and when they lift: what
/// makes a list let go of go on by itself.
#[test]
fn a_touchpads_scroll_is_fingers_that_lift() {
    let mut s = Stroma::start();
    let c = s.client(&[]);
    s.settle();
    s.input(Input::Motion { x: 960.0, y: 540.0 });
    s.input(Input::Scroll { dx: None, dy: Some(12.0) });
    c.wait_for("scrolled 12 by fingers", Duration::from_secs(5));
    s.input(Input::Scroll { dx: None, dy: Some(0.0) });
    c.wait_for("scroll stopped", Duration::from_secs(5));
}

/// The scroll factors (`[input.mouse]`, `[input.touchpad]`): a notch of
/// the wheel half as far, its 120ths too, a fine wheel's carried over so
/// none is lost; the fingers twice as far (a user's mouse scrolled too
/// fast, 2026-12-17).
#[test]
fn the_scroll_factor_scales_wheel_and_fingers() {
    let mut s = Stroma::start_config("[input.mouse]\nscroll-factor = 0.5\n\n[input.touchpad]\nscroll-factor = 2.0\n");
    let c = s.client(&[]);
    s.settle();
    s.input(Input::Motion { x: 960.0, y: 540.0 });
    s.input(Input::Axis { dy: 15.0, steps: 120 });
    c.wait_for("scrolled 7.5 by a wheel in 120ths 60", Duration::from_secs(5));
    // A fine wheel's 30ths of a notch: 15 120ths each, 7 then 8.
    s.input(Input::Axis { dy: 3.75, steps: 30 });
    c.wait_for("scrolled 1.875 by a wheel in 120ths 15", Duration::from_secs(5));
    s.input(Input::Axis { dy: 1.875, steps: 15 });
    c.wait_for("scrolled 0.9375 by a wheel in 120ths 7", Duration::from_secs(5));
    s.input(Input::Axis { dy: 1.875, steps: 15 });
    c.wait_for("scrolled 0.9375 by a wheel in 120ths 8", Duration::from_secs(5));
    s.input(Input::Scroll { dx: None, dy: Some(12.0) });
    c.wait_for("scrolled 24 by fingers", Duration::from_secs(5));
}

/// A tap of three fingers on a touchpad brings the scratchpad, and takes
/// it away.
#[test]
fn a_tap_of_three_fingers_brings_the_scratchpad() {
    let mut s = Stroma::start();
    s.window();
    s.client(&["--colour", "4060c0"]);
    s.settle();
    s.act(Action::SendToScratchpad);
    s.settle();
    assert!(colour_at(&s, BLUE).is_none());
    s.input(Input::Tap { fingers: 3 });
    s.settle();
    assert!(colour_at(&s, BLUE).is_some(), "brought");
    s.input(Input::Tap { fingers: 3 });
    s.settle();
    assert!(colour_at(&s, BLUE).is_none(), "and taken away");
    // On a touch screen.
    s.fingers(3, (900.0, 500.0), (0.0, 0.0));
    s.lift_fingers(3);
    s.settle();
    assert!(colour_at(&s, BLUE).is_some(), "brought by fingers on the glass: {}", s.log());
}

/// Three fingers on a touch screen move the columns, and the window they
/// landed on hears its touch is over; four up open the overview.
#[test]
fn fingers_together_on_the_glass_are_gestures() {
    let mut s = Stroma::start();
    let a = s.window();
    let under = s.client(&["--colour", "c06040"]);
    s.settle();
    s.window();
    s.act(Action::FocusWindow(a));
    s.settle();
    let third = s.windows().into_iter().map(|w| w.id).max().unwrap();
    s.fingers(3, (1400.0, 500.0), (-240.0, 0.0));
    under.wait_for("touch cancelled", Duration::from_secs(5));
    std::thread::sleep(Duration::from_millis(200));
    s.lift_fingers(3);
    s.settle();
    assert_eq!(s.focused(), Some(third), "the column brought into view");
    let whole = colour_at(&s, RED).expect("the second window").2;
    s.fingers(4, (900.0, 900.0), (0.0, -300.0));
    s.lift_fingers(4);
    s.settle();
    let small = colour_at(&s, RED).expect("drawn back").2;
    assert!(small * 3 < whole, "the overview: {small} of {whole}");
    // A finger on a window there chooses it.
    let (x, y, _) = colour_at(&s, RED).unwrap();
    s.fingers(1, (x, y), (0.0, 0.0));
    s.lift_fingers(1);
    s.settle();
    assert!(colour_at(&s, RED).unwrap().2 * 2 > whole, "left for the window");
    // One finger is the program's again.
    s.fingers(1, (colour_at(&s, RED).unwrap().0, 500.0), (0.0, 0.0));
    under.wait_for("touch down 0", Duration::from_secs(5));
    s.lift_fingers(1);
}

/// Three fingers spread on the glass zoom the screen.
#[test]
fn fingers_spread_on_the_glass_zoom_the_screen() {
    let mut s = Stroma::start();
    s.window();
    let events = s.events();
    let mut seen = Seen::default();
    let at = |r: f64, i: u32| {
        let a = f64::from(i) * 2.0944;
        (960.0 + r * a.cos(), 540.0 + r * a.sin())
    };
    for i in 0..3 {
        let (x, y) = at(60.0, i);
        s.input(Input::TouchDown { slot: i, x, y });
    }
    for r in [70.0, 100.0, 140.0, 180.0] {
        for i in 0..3 {
            let (x, y) = at(r, i);
            s.input(Input::TouchMotion { slot: i, x, y });
        }
        s.input(Input::TouchFrame);
    }
    s.lift_fingers(3);
    seen.until(&events, "zoomed", |s| s.zoom.first().is_some_and(|z| (160..=200).contains(&z.percent)));
}

/// Two fingers in the overview pinch it: together, back until its line of
/// rooms fits; apart, nearer, and past its own distance out of it. They
/// choose no window, though one is under them; nor does a tap of two.
#[test]
fn fingers_pinch_the_overview() {
    let mut s = Stroma::start();
    let (a, _, _) = three_in_two_rooms(&mut s);
    let red = |s: &Stroma| colour_at(s, RED).map_or(0, |c| c.2);
    let whole = red(&s);
    s.act(Action::ToggleOverview);
    s.settle();
    let open = red(&s);
    let (x, y, _) = colour_at(&s, RED).expect("drawn back");
    let land = |s: &Stroma, r: f64| {
        s.input(Input::TouchDown { slot: 0, x: x - r, y });
        s.input(Input::TouchDown { slot: 1, x: x + r, y });
        s.input(Input::TouchFrame);
    };
    let to = |s: &Stroma, rs: &[f64]| {
        for r in rs {
            s.input(Input::TouchMotion { slot: 0, x: x - r, y });
            s.input(Input::TouchMotion { slot: 1, x: x + r, y });
            s.input(Input::TouchFrame);
            std::thread::sleep(Duration::from_millis(16));
        }
        std::thread::sleep(Duration::from_millis(250));
    };
    // A tap of two: nothing.
    land(&s, 40.0);
    s.lift_fingers(2);
    s.settle();
    assert_eq!(red(&s), open, "a tap of two fingers");
    // Together: further back, and it stays there.
    land(&s, 200.0);
    to(&s, &[180.0, 150.0, 120.0, 90.0, 60.0]);
    s.lift_fingers(2);
    s.settle();
    let far = red(&s);
    assert!(far < open, "further back: {far} of {open}");
    // Apart: nearer again, to its own distance.
    land(&s, 60.0);
    to(&s, &[80.0, 110.0, 150.0, 200.0]);
    s.lift_fingers(2);
    s.settle();
    assert_eq!(red(&s), open, "its own distance");
    // Apart a little more: under the fingers, and back when let go.
    land(&s, 60.0);
    to(&s, &[78.0, 85.0, 92.0]);
    let held = red(&s);
    assert!(held > open && held < whole, "nearer: {held}, from {open} to {whole}");
    s.lift_fingers(2);
    s.settle();
    assert_eq!(red(&s), open, "not far enough");
    // And far apart: out of it.
    land(&s, 60.0);
    to(&s, &[80.0, 110.0, 150.0]);
    s.lift_fingers(2);
    s.settle();
    assert_eq!(red(&s), whole, "left");
    assert_eq!(s.focused(), Some(a), "no window chosen");
    let r = rest(&s);
    assert_eq!((r.frames, r.wakeups), (0, 0), "at rest: {r:?}");
}

/// A finger in from the left edge brings the scratchpad under it, and lets
/// it go when it does not come far; a tap at the edge is the program's.
#[test]
fn a_finger_from_the_edge_brings_the_scratchpad() {
    let mut s = Stroma::start();
    s.client(&["--colour", "4060c0"]);
    s.settle();
    s.act(Action::SendToScratchpad);
    s.settle();
    let c = s.client(&["--fullscreen", "--colour", "c06040"]);
    s.settle();
    s.act(Action::ToggleFullscreen);
    s.settle();
    s.act(Action::ToggleMaximized);
    s.settle();
    s.fingers(1, (4.0, 500.0), (90.0, 6.0));
    std::thread::sleep(Duration::from_millis(300));
    let part = colour_at(&s, BLUE).map_or(0, |c| c.2);
    s.lift_fingers(1);
    s.settle();
    assert!(colour_at(&s, BLUE).is_none(), "let go, not far enough");
    s.fingers(1, (4.0, 500.0), (500.0, 6.0));
    std::thread::sleep(Duration::from_millis(300));
    let most = colour_at(&s, BLUE).expect("under the finger").2;
    assert!(most > part, "it follows the finger: {part} then {most}");
    s.lift_fingers(1);
    s.settle();
    let whole = colour_at(&s, BLUE).expect("brought").2;
    assert!(whole >= most);
    // A finger outside hides it.
    s.fingers(1, (1500.0, 500.0), (0.0, 0.0));
    s.lift_fingers(1);
    s.settle();
    assert!(colour_at(&s, BLUE).is_none(), "hidden");
    assert!(!c.said("touch"), "none of it was the program's");
    s.fingers(1, (13.0, 500.0), (0.0, 0.0));
    s.lift_fingers(1);
    c.wait_for("touch down 0", Duration::from_secs(5));
    c.wait_for("touch up 0", Duration::from_secs(5));
}

/// A finger held still is a right click where it is; moved, or where a
/// rule says so, it is not.
#[test]
fn a_finger_held_still_is_a_right_click() {
    CONFIG.with(|c| *c.borrow_mut() = Some("[[rule]]\napp-id = \"^own$\"\nlong-press = false\n".into()));
    let mut s = Stroma::start();
    let c = s.client(&["--colour", "c06040"]);
    s.settle();
    let w = s.windows()[0].place;
    let (x, y) = (w[0] + 200.0, w[1] + 150.0);
    // Moved: a drag, the program's.
    s.fingers(1, (x, y), (80.0, 0.0));
    std::thread::sleep(Duration::from_millis(700));
    s.lift_fingers(1);
    s.settle();
    assert!(!c.said("touch cancelled"));
    s.fingers(1, (x, y), (0.0, 0.0));
    c.wait_for("touch cancelled", Duration::from_secs(2));
    c.wait_for("right pressed 200 150", Duration::from_secs(2));
    s.lift_fingers(1);
    s.settle();
    let own = s.client(&["--app-id", "own"]);
    s.settle();
    let id = s.windows().into_iter().find(|w| w.app_id.as_deref() == Some("own")).unwrap().place;
    s.fingers(1, (id[0] + 100.0, id[1] + 100.0), (0.0, 0.0));
    std::thread::sleep(Duration::from_millis(700));
    s.lift_fingers(1);
    own.wait_for("touch up 0", Duration::from_secs(2));
    assert!(!own.said("right pressed"));
}

// Accessibility (crate::access, crate::found).

/// A modifier tapped is held for the next key, and no more after; tapped
/// twice, until it is tapped again; held by a finger, it is as ever.
#[test]
fn sticky_keys_keep_a_tapped_modifier_for_the_next_key() {
    const CTRL: u32 = 29;
    const SHIFT: u32 = 42;
    const A: u32 = 30;
    let mut s = Stroma::start_config("[accessibility]\nsticky-keys = true\n");
    let c = s.client(&[]);
    s.settle();
    let events = s.events();
    let mut seen = Seen::default();
    let tap = |s: &Stroma, k: u32| {
        s.key(k, true);
        s.key(k, false);
    };
    let soon = Duration::from_secs(2);
    let kept = |s: &Seen, latched: &[&str], locked: &[&str]| s.keyboard.as_ref().is_some_and(|k| k.latched == latched && k.locked == locked);
    tap(&s, CTRL);
    c.wait_for("mods 4", soon);
    seen.until(&events, "ctrl kept", |s| kept(s, &["ctrl"], &[]));
    tap(&s, SHIFT);
    c.wait_for("mods 5", soon);
    seen.until(&events, "both kept", |s| kept(s, &["ctrl", "shift"], &[]));
    tap(&s, A);
    c.wait_for("key 30 pressed", soon);
    c.wait_for("key 30 released", soon);
    c.wait_for("mods 0", soon);
    seen.until(&events, "none kept", |s| kept(s, &[], &[]));
    // Twice: locked, over two keys.
    tap(&s, SHIFT);
    tap(&s, SHIFT);
    seen.until(&events, "shift locked", |s| kept(s, &[], &["shift"]));
    tap(&s, A);
    tap(&s, A);
    c.wait_for("key 30 released", soon);
    c.wait_for("key 30 released", soon);
    std::thread::sleep(Duration::from_millis(100));
    assert!(!c.said("mods 0"), "still shifted");
    tap(&s, SHIFT);
    c.wait_for("mods 0", soon);
    seen.until(&events, "unlocked", |s| kept(s, &[], &[]));
    // Held with another key: let go with the finger.
    s.key(CTRL, true);
    tap(&s, A);
    s.key(CTRL, false);
    c.wait_for("mods 0", soon);
    // Mod tapped, then a bind's key.
    let windows = s.windows().len();
    s.client(&[]);
    s.settle();
    let last = s.focused();
    tap(&s, SUPER);
    tap(&s, 105);
    s.settle();
    assert_eq!(s.windows().len(), windows + 1);
    assert_ne!(s.focused(), last, "Mod+Left went to the column before");
    seen.until(&events, "none kept", |s| kept(s, &[], &[]));
    // A click has it, and takes it.
    tap(&s, SHIFT);
    seen.until(&events, "shift kept", |s| kept(s, &["shift"], &[]));
    s.input(Input::Button { button: 272, pressed: true });
    s.input(Input::Button { button: 272, pressed: false });
    seen.until(&events, "none kept", |s| kept(s, &[], &[]));
    // Turned off, what was locked is let go.
    tap(&s, CTRL);
    tap(&s, CTRL);
    seen.until(&events, "ctrl locked", |s| kept(s, &[], &["ctrl"]));
    std::fs::write(s.dir.join("config.toml"), "").unwrap();
    seen.until(&events, "let go", |s| kept(s, &[], &[]));
}

/// A key let go before its moment does not count, nor one pressed again too
/// soon.
#[test]
fn slow_and_bounce_keys_leave_presses_out() {
    let mut s = Stroma::start_config("[accessibility]\nslow-keys = 200\n");
    let c = s.client(&[]);
    s.settle();
    s.key(30, true);
    std::thread::sleep(Duration::from_millis(80));
    s.key(30, false);
    std::thread::sleep(Duration::from_millis(250));
    assert!(!c.said("key 30"), "let go too soon");
    s.key(30, true);
    c.wait_for("key 30 pressed", Duration::from_secs(1));
    s.key(30, false);
    c.wait_for("key 30 released", Duration::from_secs(1));
    drop(s);
    let mut s = Stroma::start_config("[accessibility]\nbounce-keys = 300\n");
    let c = s.client(&[]);
    s.settle();
    for _ in 0..3 {
        s.key(30, true);
        s.key(30, false);
    }
    c.wait_for("key 30 released", Duration::from_secs(1));
    std::thread::sleep(Duration::from_millis(100));
    assert!(!c.said("key 30"), "the tremor's presses");
    // Another key is heard at once.
    s.key(30, true);
    s.key(31, true);
    c.wait_for("key 31 pressed", Duration::from_millis(200));
    s.key(30, false);
    std::thread::sleep(Duration::from_millis(350));
    s.key(30, true);
    c.wait_for("key 30 pressed", Duration::from_secs(1));
}

/// A colour filter changes what the monitor shows, all of it, and the
/// config taken away brings it back.
#[test]
fn a_colour_filter_changes_the_screen() {
    let toml = "[accessibility]\ncolour-filter = \"inverted\"\n\n[background]\ncolour = \"#204060\"\n";
    CONFIG.with(|c| *c.borrow_mut() = Some(toml.into()));
    let s = Stroma::start_with(&[("STROMA_HEADLESS_INTO", "1".as_ref())]);
    let at = || {
        let path = s.dir.join("filtered.png");
        s.ask(Request::ScreenshotOf { path: path.to_string_lossy().into_owned(), monitor: "STROMA-1".to_owned() });
        image::open(path).unwrap().to_rgb8().get_pixel(1500, 900).0
    };
    s.settle();
    assert_eq!(at(), [0xdf, 0xbf, 0x9f], "inverted");
    std::fs::write(s.dir.join("config.toml"), toml.replace("inverted", "grey")).unwrap();
    std::thread::sleep(Duration::from_millis(600));
    s.settle();
    let [r, g, b] = at();
    assert!(r == g && g == b && (0x39..=0x41).contains(&r), "grey: {r:02x} {g:02x} {b:02x}");
    std::fs::write(s.dir.join("config.toml"), "[background]\ncolour = \"#204060\"\n").unwrap();
    std::thread::sleep(Duration::from_millis(600));
    s.settle();
    assert_eq!(at(), [0x20, 0x40, 0x60], "as it was");
}

/// Shaken, the pointer grows where it is, and goes back on its own; moved
/// across the screen it does not; then nothing is drawn.
#[test]
fn a_shaken_pointer_grows() {
    CONFIG.with(|c| *c.borrow_mut() = Some("[background]\ncolour = \"#204060\"\n".into()));
    let s = Stroma::start_with(&[("STROMA_HEADLESS_INTO", "1".as_ref())]);
    // How much of the screen is the pointer.
    let pointer = || {
        let path = s.dir.join("pointer.png");
        s.ask(Request::ScreenshotOf { path: path.to_string_lossy().into_owned(), monitor: "STROMA-1".to_owned() });
        image::open(path).unwrap().to_rgb8().pixels().filter(|p| p.0 != [0x20, 0x40, 0x60]).count()
    };
    s.input(Input::Motion { x: 600.0, y: 500.0 });
    s.settle();
    let small = pointer();
    if small == 0 {
        eprintln!("no pointer theme here, skipped");
        return;
    }
    for x in (600..1400).step_by(20) {
        s.input(Input::Motion { x: f64::from(x), y: 500.0 });
    }
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(pointer(), small, "moved across");
    let shake = || {
        for i in 0..60 {
            let x = 1000.0 + 150.0 * (f64::from(i) * 0.5).sin();
            s.input(Input::Motion { x, y: 500.0 });
            std::thread::sleep(Duration::from_millis(6));
        }
    };
    shake();
    let large = pointer();
    assert!(large > small * 4, "grown: {large} of {small}: {}", s.log());
    std::thread::sleep(Duration::from_millis(900));
    s.settle();
    assert_eq!(pointer(), small, "its own size again");
    let r = rest(&s);
    assert_eq!((r.frames, r.wakeups), (0, 0), "at rest: {r:?}");
    s.act(Action::FindPointer);
    std::thread::sleep(Duration::from_millis(700));
    assert!(pointer() > small * 4, "asked for");
}

/// The pointer lit: a disc in the theme's colour goes with it, a press
/// sends a wave out, a screenshot without the pointer has them; put out,
/// all is as it was and nothing is drawn.
#[test]
fn the_pointers_halo_goes_with_it() {
    const GROUND: [u8; 3] = [0x20, 0x40, 0x60];
    const BTN_LEFT: u32 = 272;
    CONFIG.with(|c| *c.borrow_mut() = Some("[background]\ncolour = \"#204060\"\n".into()));
    // What goes to the monitor, zoomed and with the pointer: looked at beside it.
    let s = Stroma::start_with(&[("STROMA_HEADLESS_INTO", "1".as_ref())]);
    let events = s.events();
    let told = |on: bool| {
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until {
            if matches!(events.recv_timeout(Duration::from_millis(100)), Ok(Event::PointerHalo(now)) if now == on) {
                return;
            }
        }
        panic!("never told {on}");
    };
    told(false);
    s.input(Input::Motion { x: 600.0, y: 500.0 });
    s.settle();
    assert_eq!(s.pixel(586.0, 500.0), GROUND);
    s.act(Action::TogglePointerHalo);
    told(true);
    s.settle();
    let lit = |s: &Stroma, x: f64| s.pixel(x - 14.0, 500.0) != GROUND && s.pixel(x - 28.0, 500.0) != GROUND;
    assert!(lit(&s, 600.0), "under the pointer: {:?}", s.pixel(586.0, 500.0));
    assert_eq!(s.pixel(660.0, 500.0), GROUND, "no further than its edge");
    let r = rest(&s);
    assert_eq!((r.frames, r.wakeups), (0, 0), "still while the pointer is: {r:?}");
    s.input(Input::Motion { x: 900.0, y: 500.0 });
    s.settle();
    assert!(lit(&s, 900.0), "with the pointer");
    assert_eq!(s.pixel(586.0, 500.0), GROUND, "gone from where it was");
    // A press: past the disc's edge something goes by.
    s.input(Input::Button { button: BTN_LEFT, pressed: true });
    let until = Instant::now() + Duration::from_secs(3);
    let (out, mut seen) = (s.dir.join("wave.png"), false);
    while !seen && Instant::now() < until {
        s.ask(Request::Screenshot(out.to_string_lossy().into_owned()));
        let img = image::open(&out).unwrap().to_rgb8();
        seen = (938..968).any(|x| img.get_pixel(x, 500).0 != GROUND);
    }
    assert!(seen, "a wave");
    s.input(Input::Button { button: BTN_LEFT, pressed: false });
    s.settle();
    assert!(lit(&s, 900.0) && s.pixel(950.0, 500.0) == GROUND, "the wave gone, the disc there");
    // Zoomed, it is as large as the picture is, and still where the pointer is.
    s.act(Action::ZoomTo(200, None));
    s.settle();
    assert!(s.pixel(855.0, 500.0) != GROUND && s.pixel(830.0, 500.0) == GROUND, "twice as large");
    s.act(Action::ZoomTo(100, None));
    s.settle();
    // Locked, nothing of it.
    let mut s = s;
    let lock = s.client(&["--lock"]);
    lock.wait_for("locked", Duration::from_secs(5));
    s.settle();
    assert_eq!(s.pixel(886.0, 500.0), s.pixel(300.0, 300.0), "only the lock");
    s.input(Input::Motion { x: 901.0, y: 500.0 });
    s.input(Input::Button { button: BTN_LEFT, pressed: true });
    lock.wait_for("unlocked", Duration::from_secs(2));
    s.input(Input::Button { button: BTN_LEFT, pressed: false });
    s.settle();
    assert!(lit(&s, 900.0), "back with the session");
    s.act(Action::TogglePointerHalo);
    told(false);
    s.settle();
    assert_eq!(s.pixel(886.0, 500.0), GROUND, "put out");
    let r = rest(&s);
    assert_eq!((r.frames, r.wakeups), (0, 0), "{r:?}");
}

/// With motion reduced a window is whole as it opens, and the columns where
/// they belong, at the first frames; what follows the fingers still does.
#[test]
fn reduced_motion_moves_nothing_on_its_own() {
    // Slow, so that motion would be seen.
    let toml = "[timing]\nspeed = 8\n\n[accessibility]\nreduced-motion = true\n";
    let mut s = Stroma::start_config(toml);
    s.client(&["--colour", "c06040"]);
    std::thread::sleep(Duration::from_millis(250));
    let whole = colour_at(&s, RED).expect("the window").2;
    s.settle();
    assert_eq!(colour_at(&s, RED).unwrap().2, whole, "whole at once");
    s.act(Action::ToggleOverview);
    std::thread::sleep(Duration::from_millis(250));
    let small = colour_at(&s, RED).unwrap().2;
    assert!(small * 3 < whole);
    s.settle();
    assert_eq!(colour_at(&s, RED).unwrap().2, small, "drawn back at once");
    s.act(Action::ToggleOverview);
    s.settle();
    s.input(Input::SwipeBegin { fingers: 4 });
    s.sweep((0.0, -100.0));
    std::thread::sleep(Duration::from_millis(250));
    let part = colour_at(&s, RED).unwrap().2;
    assert!(part < whole && part > small, "under the fingers: {part}, between {small} and {whole}");
    s.lift();
}

// Zones (crate::zones).

impl Stroma {
    /// A window of this colour, its id.
    /// A window of the program `app`: its id.
    fn program(&mut self, app: &str) -> u64 {
        let before: Vec<u64> = self.windows().iter().map(|w| w.id).collect();
        self.client(&["--app-id", app]);
        self.settle();
        self.windows().iter().map(|w| w.id).find(|id| !before.contains(id)).expect("a new window")
    }

    /// The windows in their columns' order.
    fn line(&self) -> Vec<u64> {
        let mut v: Vec<(usize, u64)> = self.windows().iter().map(|w| (w.column, w.id)).collect();
        v.sort_unstable();
        v.into_iter().map(|(_, id)| id).collect()
    }

    /// Until `id` is closed.
    fn gone(&self, id: u64) {
        for _ in 0..100 {
            if !self.windows().iter().any(|w| w.id == id) {
                self.settle();
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("window {id} still there: {}", self.log());
    }

    fn coloured(&mut self, colour: &str) -> u64 {
        let before: Vec<u64> = self.windows().iter().map(|w| w.id).collect();
        self.client(&["--colour", colour]);
        self.settle();
        self.windows().iter().map(|w| w.id).find(|id| !before.contains(id)).expect("a new window")
    }
}

/// A room divided by a preset: the windows stay in its main zone, one sent
/// to the other goes there; whole again by "none". Nothing at rest.
#[test]
fn a_preset_divides_a_room_into_zones() {
    let mut s = Stroma::start();
    let events = s.events();
    let mut seen = Seen::default();
    let (a, b) = (s.window(), s.window());
    s.act(Action::RoomPreset("beside".into()));
    s.settle();
    seen.until(&events, "the preset", |s| s.rooms.first().is_some_and(|r| r.preset.as_deref() == Some("beside")));
    // Seven tenths of 1920: both there, half of it each.
    assert_eq!(s.place(a)[0], 12.0);
    assert!(s.place(b)[0] + s.place(b)[2] <= 1344.0 - 11.0, "{:?}", s.place(b));
    s.act(Action::SendToZone(1));
    s.settle();
    let p = s.place(b);
    assert_eq!((p[0], p[0] + p[2]), (1356.0, 1908.0), "the strip beside: {p:?}");
    assert_eq!(s.focused(), Some(b));
    s.act(Action::FocusColumn(-1));
    assert_eq!(s.focused(), Some(a), "over the line between them");
    s.act(Action::FocusZone(1));
    assert_eq!(s.focused(), Some(b));
    s.settle();
    let r = rest(&s);
    assert_eq!((r.frames, r.wakeups), (0, 0), "at rest: {r:?}");
    // The layout of the zone with the focus alone.
    s.act(Action::RoomLayout("monocle".into()));
    s.settle();
    assert_eq!(s.place(b)[3], 1056.0, "the zone's whole height");
    s.act(Action::RoomPreset("none".into()));
    s.settle();
    seen.until(&events, "whole again", |s| s.rooms.first().is_some_and(|r| r.preset.is_none()));
    assert_eq!(s.place(a)[0], 12.0);
    assert_eq!(s.place(b)[2], s.place(a)[2]);
}

/// A window scrolled past its zone's edge is cut there, drawn and pressed:
/// the zone beside it is not its.
#[test]
fn a_window_past_its_zones_edge_is_cut_there() {
    let toml = "[presets.two]\nzones = [{ size = 1 }, { size = 1, main = true, column = 0.7 }]\n\n[input]\nfocus-follows-mouse = false\n";
    let mut s = Stroma::start_config(toml);
    s.act(Action::RoomPreset("two".into()));
    let a = s.coloured("c06040");
    s.act(Action::SendToZone(-1));
    s.settle();
    // Two in the other zone, more than it shows: the first reaches past
    // its left edge, over the first zone's window.
    s.act(Action::FocusWindow(a));
    let b = s.coloured("40c060");
    s.act(Action::SendToZone(1));
    s.act(Action::FocusWindow(b));
    let c = s.coloured("4060c0");
    s.settle();
    let (pa, pb, pc) = (s.place(a), s.place(b), s.place(c));
    assert!(pb[0] < 960.0 && pb[0] + pb[2] > 972.0 && pc[0] > 960.0, "{pa:?} {pb:?} {pc:?}");
    let shot = s.dir.join("cut.png");
    s.ask(Request::Screenshot(shot.to_string_lossy().into_owned()));
    let img = image::open(&shot).unwrap().to_rgb8();
    let y = 300;
    let mine = |x: u32| img.get_pixel(x, y).0;
    let near = |p: [u8; 3], q: [u8; 3]| p.iter().zip(q).all(|(a, b)| a.abs_diff(b) < 12);
    assert!((0..960).all(|x| !near(mine(x), [0x40, 0xc0, 0x60])), "none of it over the other zone");
    assert!((962..pc[0] as u32).any(|x| near(mine(x), [0x40, 0xc0, 0x60])), "and what is left of it is there");
    // A press on the first zone, where the strip would reach, is its own.
    s.input(Input::Motion { x: pb[0].max(pa[0]) + 20.0, y: 300.0 });
    s.input(Input::Button { button: 272, pressed: true });
    s.input(Input::Button { button: 272, pressed: false });
    s.settle();
    assert_eq!(s.focused(), Some(a));
    let r = rest(&s);
    assert_eq!((r.frames, r.wakeups), (0, 0), "at rest: {r:?}");
}

/// `under` tells what is at a point, in a divided room too: the window
/// in its zone, and nothing past the zone's edge.
#[test]
fn under_tells_what_is_at_a_point() {
    let mut s = Stroma::start_config("[presets.two]\nzones = [{ layout = \"monocle\" }, { layout = \"monocle\" }]\n");
    let a = s.window();
    s.act(Action::RoomPreset("two".into()));
    s.settle();
    let lines = |s: &Stroma, at: [f64; 2]| match s.ask(Request::Under(Some(at))) {
        Reply::Under(l) => l,
        r => panic!("{r:?}"),
    };
    let here = lines(&s, [100.0, 500.0]);
    assert!(here.iter().any(|l| l == &format!("window here (`under`): {a} at 12,12")), "{here:#?}");
    assert!(here.iter().any(|l| l.starts_with(&format!("window {a} ")) && l.contains("model 12,12 936×1056 (here)")), "{here:#?}");
    let past = lines(&s, [1400.0, 500.0]);
    assert!(past.iter().any(|l| l == "window here (`under`): none"), "{past:#?}");
}

/// The line between two zones, dragged, gives one what the other loses.
#[test]
fn the_line_between_two_zones_is_dragged() {
    let mut s = Stroma::start_config("[presets.two]\nzones = [{ layout = \"monocle\" }, { layout = \"monocle\" }]\n");
    let a = s.window();
    s.act(Action::RoomPreset("two".into()));
    s.settle();
    assert_eq!(s.place(a), [12.0, 12.0, 936.0, 1056.0]);
    s.input(Input::Motion { x: 961.0, y: 900.0 });
    s.input(Input::Button { button: 272, pressed: true });
    for x in [1000.0, 1100.0, 1201.0] {
        s.input(Input::Motion { x, y: 880.0 });
    }
    s.input(Input::Button { button: 272, pressed: false });
    s.settle();
    assert_eq!(s.place(a)[2], 1176.0, "240 more");
    s.input(Input::Motion { x: 1400.0, y: 880.0 });
    s.settle();
    assert_eq!(s.place(a)[2], 1176.0, "let go");
    // It shows at rest: the theme's line, in the middle of its length.
    let shot = s.dir.join("line.png");
    s.ask(Request::Screenshot(shot.to_string_lossy().into_owned()));
    let img = image::open(&shot).unwrap().to_rgb8();
    assert_ne!(img.get_pixel(1200, 540), img.get_pixel(1200, 60), "the line");
    let r = rest(&s);
    assert_eq!((r.frames, r.wakeups), (0, 0), "at rest: {r:?}");
}

/// Center focus: the window pressed in a wing takes the middle, the one
/// there its place; a pointer passing over it does nothing.
#[test]
fn center_focus_brings_a_wing_to_the_middle() {
    let mut s = Stroma::start();
    let (a, b, c) = (s.window(), s.window(), s.window());
    s.act(Action::RoomPreset("center-focus".into()));
    s.settle();
    let middle = s.place(c);
    assert!((middle[0] - 434.4).abs() < 1.0 && (middle[2] - 1051.2).abs() < 1.5, "{middle:?}");
    let wing = s.place(a);
    s.input(Input::Motion { x: wing[0] + 50.0, y: wing[1] + 50.0 });
    s.settle();
    assert_eq!(s.place(a), wing, "passed over");
    assert_eq!(s.focused(), Some(a));
    s.input(Input::Button { button: 272, pressed: true });
    s.input(Input::Button { button: 272, pressed: false });
    s.settle();
    assert_eq!((s.place(a), s.place(c)), (middle, wing));
    assert_eq!(s.focused(), Some(a));
    // The focus keys move the focus only (Akusen, 2026-12-11); moved into
    // the middle, the one on the other side takes it.
    s.act(Action::FocusWindow(b));
    s.settle();
    let other = s.place(b);
    assert_ne!(other, middle, "focused, it stays");
    assert_eq!(s.focused(), Some(b));
    s.act(Action::MoveColumn(if other[0] > middle[0] { -1 } else { 1 }));
    s.settle();
    assert_eq!(s.place(b), middle);
    // A new one is the middle's, and gives it back as it closes.
    let d = s.window();
    assert_eq!(s.place(d), middle);
    s.act(Action::CloseWindow(Some(d)));
    let until = Instant::now() + Duration::from_secs(5);
    while s.windows().len() != 3 {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(20));
    }
    s.settle();
    let f = s.focused().expect("a focus");
    assert_eq!(s.place(f), middle);
}

/// The stage: a window of 1920 by 1080 pixels on a larger screen, whatever
/// its scale.
#[test]
fn the_stage_is_an_exact_size() {
    for (scale, wide) in [("1", 1920.0), ("1.5", 1280.0)] {
        CONFIG.with(|c| *c.borrow_mut() = Some(format!("[[monitor]]\nname = \"STROMA-1\"\nscale = {scale}\n")));
        let mut s = Stroma::start_heads("3440x1440");
        let a = s.window();
        s.act(Action::RoomPreset("stage".into()));
        s.settle();
        let p = s.place(a);
        assert!((p[2] - wide).abs() < 0.5 && (p[3] - wide * 9.0 / 16.0).abs() < 0.5, "{scale}: {p:?}");
        // The next window beside it, not on it.
        let b = s.window();
        assert_eq!(s.place(a), p);
        assert!(s.place(b)[0] >= p[0] + p[2] || s.place(b)[1] >= p[1] + p[3]);
    }
}

/// A room's division, its line dragged, saved by name: written beside the
/// config, given back by that name to another room, and after a reload.
#[test]
fn a_division_is_saved_by_name() {
    let mut s = Stroma::start_config("[presets.two]\nzones = [{ layout = \"monocle\" }, { layout = \"monocle\" }]\n");
    let a = s.window();
    s.act(Action::RoomPreset("two".into()));
    s.settle();
    s.input(Input::Motion { x: 960.0, y: 900.0 });
    s.input(Input::Button { button: 272, pressed: true });
    s.input(Input::Motion { x: 1100.0, y: 900.0 });
    s.input(Input::Motion { x: 1200.0, y: 900.0 });
    s.input(Input::Button { button: 272, pressed: false });
    s.settle();
    let wide = s.place(a)[2];
    s.act(Action::SavePreset("mine".into()));
    std::thread::sleep(Duration::from_millis(800));
    s.settle();
    let text = std::fs::read_to_string(s.dir.join("presets.toml")).expect("written");
    assert!(text.contains("[presets.mine]"), "{text}");
    assert!((s.place(a)[2] - wide).abs() < 2.0, "as it was: {}", s.log());
    s.act(Action::RoomPreset("none".into()));
    s.act(Action::RoomPreset("two".into()));
    s.settle();
    assert_eq!(s.place(a)[2], 936.0);
    s.act(Action::RoomPreset("mine".into()));
    s.settle();
    assert!((s.place(a)[2] - wide).abs() < 2.0, "{text}");
    // A name that is a word of room-preset's is none.
    s.act(Action::SavePreset("next".into()));
    assert!(!std::fs::read_to_string(s.dir.join("presets.toml")).unwrap().contains("next"));
}

/// A dialog floats, in the middle, with the focus, however it says it is
/// one: a parent named before its first commit or just after (GTK's
/// portal, Figma's export: Akusen 2026-12-12), xdg-dialog-v1's modal, or a
/// portal's window with no parent at all.
#[test]
fn a_dialog_floats_however_it_says_so() {
    let mut s = Stroma::start();
    let c = s.client(&["--export"]);
    let handle = c.wait_for("exported ", Duration::from_secs(5)).trim_start_matches("exported ").to_owned();
    s.settle();
    let main = s.windows()[0].id;
    let cases: [&[&str]; 4] = [&["--import", &handle], &["--import-late", &handle], &["--modal"], &["--app-id", "xdg-desktop-portal-gtk"]];
    for args in cases {
        let before: Vec<u64> = s.windows().iter().map(|w| w.id).collect();
        s.client(args);
        let until = Instant::now() + Duration::from_secs(5);
        while s.windows().len() == before.len() {
            assert!(Instant::now() < until, "{args:?}: no window");
            std::thread::sleep(Duration::from_millis(20));
        }
        s.settle();
        let all = s.windows();
        let w = all.iter().find(|w| !before.contains(&w.id)).unwrap();
        assert!(w.floating && w.focused, "{args:?}: {w:?}");
        assert!((w.rect[0] + w.rect[2] / 2.0 - 960.0).abs() < 1.0, "{args:?} in the middle: {w:?}");
        let m = all.iter().find(|w| w.id == main).unwrap();
        assert!(!m.floating, "the program's window stays tiled");
        s.act(Action::CloseWindow(Some(w.id)));
        let until = Instant::now() + Duration::from_secs(5);
        while s.windows().len() != before.len() {
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// A program's main window with an xdg-dialog-v1 object that is not modal
/// and has no parent is no dialog: tiled, as GTK's are.
#[test]
fn a_window_not_modal_and_with_no_parent_is_tiled() {
    let mut s = Stroma::start();
    s.client(&["--dialog"]);
    s.settle();
    let w = &s.windows()[0];
    assert!(!w.floating, "{w:?}");
}

/// A dialog of a floating window stays over it when that window takes the
/// focus: a file chooser's "replace?" was left under the chooser, out of
/// reach (Akusen 2026-12-14).
#[test]
fn a_dialog_stays_over_its_floating_window() {
    // The focus where the keys put it: the pointer brought to the chooser's
    // middle would otherwise hand it back to the dialog there.
    let mut s = Stroma::start_config("[input]\nfocus-follows-mouse = false\n");
    let c = s.client(&["--modal", "--child", "--colour", "c06040"]);
    c.wait_for("child", Duration::from_secs(5));
    s.settle();
    let all = s.windows();
    assert_eq!(all.len(), 2);
    let child = all.iter().find(|w| w.title.as_deref() == Some("Stroma test child")).expect("the dialog").id;
    let main = all.iter().find(|w| w.id != child).unwrap().id;
    assert!(all.iter().all(|w| w.floating), "{all:?}");
    let here = |s: &Stroma| match s.ask(Request::Under(Some([960.0, 540.0]))) {
        Reply::Under(l) => l.into_iter().find(|l| l.starts_with("window here")).unwrap_or_default(),
        r => panic!("{r:?}"),
    };
    assert!(here(&s).starts_with(&format!("window here (`under`): {child} ")), "{}", here(&s));
    // The chooser focused (a press on it, the pointer over it): its dialog
    // still over it, what a press in the middle reaches.
    s.act(Action::FocusWindow(main));
    s.settle();
    assert!(s.windows().iter().any(|w| w.id == main && w.focused), "{:#?}", s.windows());
    assert!(here(&s).starts_with(&format!("window here (`under`): {child} ")), "{}", here(&s));
}

/// What a program at work in the scratchpad opens, opens there: a dialog,
/// and a fullscreen window that names no parent (Telegram's picture
/// viewer), though a rule sends the program to a room of its own (Akusen,
/// 2026-12-15). Closed, the scratchpad is as it was.
#[test]
fn a_window_opened_from_the_scratchpad_stays_in_it() {
    const BTN_LEFT: u32 = 0x110;
    for viewer in [true, false] {
        let mut s = Stroma::start_config("[[room]]\nname = \"Comms\"\nmonitor = \"STROMA-1\"\n\n[[rule]]\napp-id = \"^stroma.test$\"\nroom = \"Comms\"\n");
        let c = s.client(if viewer { &["--colour", "4060c0", "--child", "--on-press", "--viewer"] } else { &["--colour", "4060c0", "--child", "--on-press"] });
        s.settle();
        s.act(Action::SendToScratchpad);
        s.act(Action::ToggleScratchpad);
        s.settle();
        let main = s.windows()[0].clone();
        let [x, y, w, h] = main.rect;
        s.input(Input::Motion { x: x + w / 2.0, y: y + h / 2.0 });
        for pressed in [true, false] {
            s.input(Input::Button { button: BTN_LEFT, pressed });
        }
        c.wait_for("child ", Duration::from_secs(5));
        s.settle();
        let all = s.windows();
        let child = all.iter().find(|w| w.id != main.id).expect("what it opened");
        assert_eq!(child.room, main.room, "viewer {viewer}: in the scratchpad: {all:#?}");
        assert!(child.focused && child.floating != viewer, "{child:?}");
        let [cx, cy, cw, ch] = child.rect;
        assert!(cx >= 0.0 && cy >= 0.0 && cw > 100.0 && cx + cw <= 960.0 && cy + ch <= 1080.0, "viewer {viewer}: within it: {child:?}");
        if viewer {
            assert!(cw >= w && ch >= h, "all of it: {child:?} over {main:?}");
            // Its corners round, as the scratchpad's are: what it draws is
            // at its edge's middle, not in its corner.
            let grey = |p: [u8; 3]| p.iter().all(|v| v.abs_diff(0x90) < 6);
            let at = |x: f64, y: f64| {
                let p = s.pixel(x, y);
                [p[0], p[1], p[2]]
            };
            assert!(grey(at(cx + cw - 4.0, cy + ch / 2.0)), "its right edge: {:?}", at(cx + cw - 4.0, cy + ch / 2.0));
            for y in [cy + 2.0, cy + ch - 3.0] {
                assert!(!grey(at(cx + cw - 3.0, y)), "a corner of it at {y}: {:?}", at(cx + cw - 3.0, y));
            }
        }
        s.act(Action::CloseWindow(Some(child.id)));
        s.settle();
        let left = s.windows();
        assert!(left.len() == 1 && left[0].focused && left[0].rect == main.rect, "as it was: {left:#?}");
    }
}

/// The rooms switched (Mod+wheel's action) under the scratchpad shown: it
/// does not move, its window keeps the keys, the room behind changes.
#[test]
fn the_rooms_switch_behind_the_scratchpad() {
    let mut s = Stroma::start_with(&[("STROMA_SLOW", std::ffi::OsStr::new("6"))]);
    s.client(&["--colour", "c06040"]);
    s.settle();
    s.client(&["--colour", "4060c0"]);
    s.settle();
    let chat = s.focused().unwrap();
    s.act(Action::SendToScratchpad);
    s.act(Action::ToggleScratchpad);
    s.settle();
    assert_eq!(s.focused(), Some(chat));
    let at = colour_at(&s, BLUE).expect("the scratchpad's window");
    let orange = |s: &Stroma| run_of(s, [0xc0, 0x60, 0x40]);
    assert!(orange(&s) > 200, "the room behind it");
    s.act(Action::SwitchRoom(1));
    for _ in 0..4 {
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(colour_at(&s, BLUE), Some(at), "it stays still as the room goes");
    }
    s.settle();
    assert_eq!(colour_at(&s, BLUE), Some(at));
    assert!(orange(&s) < 8, "another room behind it");
    assert_eq!(s.focused(), Some(chat), "the keys still its");
}

/// A dialog a rule racks is tiled beside its program's window, which makes
/// room for it and has it back when it closes.
#[test]
fn a_dialog_is_racked_beside_its_window() {
    let mut s = Stroma::start_config("[[rule]]\ntitle = \"child\"\nrack = true\n");
    let c = s.client(&["--child", "--colour", "c06040"]);
    c.wait_for("child", Duration::from_secs(5));
    s.settle();
    let all = s.windows();
    assert_eq!(all.len(), 2);
    let child = all.iter().find(|w| w.title.as_deref() == Some("Stroma test child")).expect("the dialog");
    let main = all.iter().find(|w| w.id != child.id).unwrap();
    assert!(!child.floating && child.focused);
    assert!((child.place[0] - (1920.0 * 0.72 + 12.0)).abs() < 1.0, "{:?}", child.place);
    assert!(main.place[0] + main.place[2] <= 1920.0 * 0.72, "{:?}", main.place);
    let (id, main) = (child.id, main.id);
    s.act(Action::CloseWindow(Some(id)));
    let until = Instant::now() + Duration::from_secs(5);
    while s.windows().len() != 1 {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(20));
    }
    s.settle();
    let p = s.place(main);
    assert!((p[0] + p[2] / 2.0 - 960.0).abs() < 1.0, "in the middle again: {p:?}");
}

// Tabs and groups (crate::tabs).

/// A group by keys: the window joins its neighbour's group and shows in
/// its place under a strip of tabs; the keys and a press on a tab change
/// the one shown; ungrouped, it is a window of its own again.
#[test]
fn a_group_of_tabs_shows_one_window_under_its_strip() {
    const ORANGE: [u8; 3] = [0xc0, 0x60, 0x40];
    const BLUE: [u8; 3] = [0x40, 0x80, 0xc0];
    let mut s = Stroma::start();
    let a = s.coloured("c06040");
    let b = s.coloured("4080c0");
    let alone = s.place(a);
    s.act(Action::FocusWindow(b));
    s.act(Action::GroupWith(-1));
    s.settle();
    // One place, b in it, under the band its tabs take.
    let ids: Vec<u64> = s.windows().iter().map(|w| w.id).collect();
    assert_eq!(ids, vec![b], "{}", s.log());
    let p = s.place(b);
    // One column left, centred; its window under the band.
    assert!((p[1] - alone[1] - 34.0).abs() < 1.0 && (p[3] - (alone[3] - 34.0)).abs() < 1.0, "{alone:?} {p:?}");
    let middle = (p[0] + p[2] / 2.0, p[1] + p[3] / 2.0);
    assert_eq!(s.pixel(middle.0, middle.1), BLUE);
    // The next tab: a, in the same place, with the focus.
    s.act(Action::Tab(1));
    s.settle();
    assert_eq!(s.focused(), Some(a));
    assert_eq!(s.place(a), p);
    assert_eq!(s.pixel(middle.0, middle.1), ORANGE);
    // A press on b's tab (the second half of the strip) shows it again.
    let tab = (p[0] + p[2] * 0.75, p[1] - 34.0 + 14.0);
    s.input(Input::Motion { x: tab.0, y: tab.1 });
    s.input(Input::Button { button: 272, pressed: true });
    s.input(Input::Button { button: 272, pressed: false });
    s.settle();
    assert_eq!(s.focused(), Some(b), "{}", s.log());
    assert_eq!(s.pixel(middle.0, middle.1), BLUE);
    // Out of the group (one key both ways): two windows, no band.
    s.act(Action::ToggleGroup);
    s.settle();
    assert_eq!(s.windows().len(), 2);
    assert!((s.place(a)[1] - alone[1]).abs() < 1.0, "the band went with the group");
    assert_ne!(s.place(a)[0], s.place(b)[0]);
}

/// Each tab leads with its program's icon, found by its app id as a
/// desktop entry names it; a program without one has its title alone.
#[test]
fn a_tab_shows_its_programs_icon() {
    let data = std::env::temp_dir().join(format!("stroma-test-icons-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    std::fs::create_dir_all(data.join("applications")).unwrap();
    let icon = data.join("green.svg");
    std::fs::write(&icon, r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16" fill="#00ff00"/></svg>"##).unwrap();
    std::fs::write(data.join("applications/stroma.icon.desktop"), format!("[Desktop Entry]\nType=Application\nName=Icon\nIcon={}\n", icon.display())).unwrap();
    // The system's after it: Vulkan finds its drivers there.
    let dirs = std::ffi::OsString::from(format!("{}:/usr/local/share:/usr/share", data.display()));
    let mut s = Stroma::start_with(&[("XDG_DATA_DIRS", dirs.as_os_str()), ("XDG_DATA_HOME", data.as_os_str())]);
    let a = s.coloured("c06040");
    let before: Vec<u64> = s.windows().iter().map(|w| w.id).collect();
    s.client(&["--app-id", "stroma.icon", "--colour", "4080c0"]);
    s.settle();
    let b = s.windows().iter().map(|w| w.id).find(|id| !before.contains(id)).expect("a new window");
    s.act(Action::FocusWindow(b));
    s.act(Action::GroupWith(-1));
    s.settle();
    // The lookup's answer comes back from its thread.
    std::thread::sleep(Duration::from_millis(300));
    s.settle();
    let p = s.place(b);
    let shot = s.dir.join("tabs.png");
    s.ask(Request::Screenshot(shot.to_string_lossy().into_owned()));
    let img = image::open(&shot).unwrap().to_rgba8();
    let green = |from: f64, to: f64| -> usize {
        let y = (p[1] - 34.0 + 14.0) as u32;
        (from as u32..to as u32).filter(|x| {
            let px = img.get_pixel(*x, y).0;
            px[1] > 200 && px[0] < 60 && px[2] < 60
        }).count()
    };
    // a's tab first, b's second: b's icon is in its half, none in a's.
    let half = p[0] + p[2] / 2.0;
    assert!(green(half, p[0] + p[2]) >= 10, "no icon in b's tab; {}", s.log());
    assert_eq!(green(p[0], half), 0, "an icon in a's tab");
    let _ = a;
    let _ = std::fs::remove_dir_all(&data);
}

/// On a light theme the title bars' and the tabs' words are dark; those
/// already drawn follow the theme when it changes, nothing else moving.
#[test]
fn a_light_theme_turns_the_bars_and_the_tabs_ink_dark() {
    let mut s = Stroma::start_config(TITLE_BARS);
    s.client(&["--decorated"]);
    // The shell, whose own window is one of the group's.
    let shell = s.client(&["--decorated", "--look", "12160f", "--then-look", "f4f1ea"]);
    s.settle();
    s.act(Action::GroupWith(-1));
    s.settle();
    let id = s.focused().expect("a window");
    let p = window_of(&s, id).rect;
    // The darkest, the commonest (the ground) and the lightest of the
    // strip of tabs, then of the bar.
    let span = |s: &mut Stroma, name: &str| -> [(u8, u8, u8); 2] {
        let shot = s.dir.join(name);
        s.ask(Request::Screenshot(shot.to_string_lossy().into_owned()));
        let img = image::open(&shot).unwrap().to_rgba8();
        [(p[1] - 32.0, p[1] - 10.0), (p[1] + 6.0, p[1] + 34.0)].map(|(top, bottom)| {
            let mut all = Vec::new();
            for y in top as u32..bottom as u32 {
                for x in (p[0] + 24.0) as u32..(p[0] + p[2] - 24.0) as u32 {
                    all.push(img.get_pixel(x, y).0[1]);
                }
            }
            all.sort_unstable();
            (all[0], all[all.len() / 2], all[all.len() - 1])
        })
    };
    for (dark, ground, light) in span(&mut s, "theme-dark.png") {
        assert!(ground < 90 && light > 170, "light words on a dark ground: {dark} {ground} {light}");
    }
    assert!(last_said(&shell, "looked again", Duration::from_secs(6)).is_some(), "the theme never changed");
    s.settle();
    for (dark, ground, light) in span(&mut s, "theme-paper.png") {
        assert!(ground > 170 && dark < 90, "dark words on a pale ground: {dark} {ground} {light}");
    }
}

/// In the overview a group's strip is drawn over its window, through the
/// lens; a click on a tab not shown shows it and leaves onto it.
#[test]
fn a_tab_is_chosen_in_the_overview() {
    let mut s = Stroma::start();
    let a = s.coloured("c06040");
    let b = s.coloured("4080c0");
    s.act(Action::FocusWindow(b));
    s.act(Action::GroupWith(-1));
    s.settle();
    s.act(Action::ToggleOverview);
    s.settle();
    // b's picture, drawn back: its bounds.
    let shot = s.dir.join("overview.png");
    s.ask(Request::Screenshot(shot.to_string_lossy().into_owned()));
    let img = image::open(&shot).unwrap().to_rgba8();
    let blue = |x: u32, y: u32| {
        let p = img.get_pixel(x, y).0;
        p[0].abs_diff(0x40) < 12 && p[1].abs_diff(0x80) < 12 && p[2].abs_diff(0xc0) < 12
    };
    let (mut left, mut top, mut right) = (u32::MAX, u32::MAX, 0);
    for y in 0..img.height() {
        for x in 0..img.width() {
            if blue(x, y) {
                left = left.min(x);
                top = top.min(y);
                right = right.max(x);
            }
        }
    }
    assert!(right > left, "b not drawn in the overview; {}", s.log());
    // The strip over it, at the overview's distance (0.5): a's tab is its
    // first half. Drawn there, not the wallpaper.
    let (x, y) = (f64::from(left) + f64::from(right - left) * 0.25, f64::from(top) - (34.0 - 14.0) * 0.5);
    s.input(Input::Motion { x, y });
    s.input(Input::Button { button: 272, pressed: true });
    s.input(Input::Button { button: 272, pressed: false });
    s.settle();
    assert_eq!(s.focused(), Some(a), "{}", s.log());
    let p = s.place(a);
    assert_eq!(s.pixel(p[0] + p[2] / 2.0, p[1] + p[3] / 2.0), [0xc0, 0x60, 0x40], "a shown, the overview gone");
}

/// A tab shown after its group moved shows in the group's place at once:
/// kept out of the space, its frame stayed where it was before it joined,
/// and it came in from the side the first time (Akusen 2026-12-14).
#[test]
fn a_tab_shown_after_its_group_moved_does_not_come_from_the_side() {
    const ORANGE: [u8; 3] = [0xc0, 0x60, 0x40];
    let mut s = Stroma::start();
    let a = s.coloured("c06040");
    let b = s.coloured("4080c0");
    s.act(Action::FocusWindow(b));
    s.act(Action::GroupWith(-1));
    s.settle();
    // A window beside: the group's column goes from the middle to the left.
    let before = s.place(b);
    s.coloured("40c080");
    s.act(Action::FocusWindow(b));
    s.settle();
    let p = s.place(b);
    assert!((p[0] - before[0]).abs() > 100.0, "the group moved: {before:?} {p:?}");
    s.act(Action::Tab(1));
    std::thread::sleep(Duration::from_millis(40));
    let middle = (p[0] + p[2] / 2.0, p[1] + p[3] / 2.0);
    assert_eq!(s.pixel(middle.0, middle.1), ORANGE, "a in its place at once\n{}", s.log());
    s.settle();
    assert_eq!(s.focused(), Some(a));
}

/// A tab pulled off its strip: its window leaves the group as the pointer
/// goes and is moved by hand from there, seen while it goes, then lands
/// where it is let go (Akusen 2026-12-14).
#[test]
fn a_tab_pulled_off_its_strip_is_seen_while_it_goes() {
    let mut s = Stroma::start();
    let a = s.coloured("c06040");
    let b = s.coloured("4080c0");
    s.act(Action::FocusWindow(b));
    s.act(Action::GroupWith(-1));
    s.settle();
    s.act(Action::Tab(1));
    s.settle();
    assert_eq!(s.focused(), Some(a));
    let p = s.place(a);
    // b's capsule, the second half of the strip, pulled down and right.
    let tab = (p[0] + p[2] * 0.75, p[1] - 34.0 + 14.0);
    s.input(Input::Motion { x: tab.0, y: tab.1 });
    s.input(Input::Button { button: 272, pressed: true });
    let to = (tab.0 + 500.0, tab.1 + 400.0);
    for i in 1..=10 {
        s.input(Input::Motion { x: tab.0 + (to.0 - tab.0) * f64::from(i) / 10.0, y: tab.1 + (to.1 - tab.1) * f64::from(i) / 10.0 });
    }
    s.settle();
    assert_eq!(s.windows().len(), 2, "out of the group while it goes");
    // Moved by hand from there: the lifted window is drawn apart from
    // the scene a screenshot reads, so the log says it.
    assert!(s.log().contains(&format!("window {b}: moved by hand")), "{}", s.log());
    s.input(Input::Button { button: 272, pressed: false });
    s.settle();
    assert_eq!(s.windows().len(), 2);
    assert_ne!(s.place(a)[0], s.place(b)[0], "a window of its own");
}

/// A window moved by hand onto another's middle joins its group; the one
/// shown closing gives its place to the next tab, and a group of one is
/// none.
#[test]
fn a_window_dragged_onto_another_joins_its_group() {
    const LEFT_BUTTON: u32 = 272;
    let mut s = Stroma::start();
    let a = s.window();
    let b = s.window();
    let (pa, pb) = (s.place(a), s.place(b));
    let from = (pb[0] + pb[2] / 2.0, pb[1] + pb[3] / 2.0);
    let to = (pa[0] + pa[2] / 2.0, pa[1] + pa[3] / 2.0);
    s.input(Input::Motion { x: from.0, y: from.1 });
    s.key(SUPER, true);
    s.input(Input::Button { button: LEFT_BUTTON, pressed: true });
    for i in 1..=10 {
        s.input(Input::Motion { x: from.0 + (to.0 - from.0) * f64::from(i) / 10.0, y: from.1 + (to.1 - from.1) * f64::from(i) / 10.0 });
    }
    s.input(Input::Button { button: LEFT_BUTTON, pressed: false });
    s.key(SUPER, false);
    s.settle();
    let ids: Vec<u64> = s.windows().iter().map(|w| w.id).collect();
    assert_eq!(ids, vec![b], "joined:\n{}", s.log());
    let shown = s.place(b);
    // b closes: a takes its place, the band gone with the group.
    s.act(Action::CloseWindow(Some(b)));
    let until = Instant::now() + Duration::from_secs(5);
    while s.windows().iter().all(|w| w.id != a) {
        assert!(Instant::now() < until, "{}", s.log());
        std::thread::sleep(Duration::from_millis(20));
    }
    s.settle();
    assert_eq!(s.windows().len(), 1);
    assert!((s.place(a)[1] - (shown[1] - 34.0)).abs() < 1.0, "{:?} {:?}", s.place(a), shown);
}

/// A rule's `group = true`: the program's second window opens as a tab of
/// its first.
#[test]
fn a_rule_groups_a_programs_windows() {
    let mut s = Stroma::start_config("[[rule]]\napp-id = \"^grouped$\"\ngroup = true\n");
    s.client(&["--app-id", "grouped"]);
    s.settle();
    s.client(&["--app-id", "grouped"]);
    s.settle();
    std::thread::sleep(Duration::from_millis(300));
    s.settle();
    assert_eq!(s.windows().len(), 1, "{}", s.log());
}

// The map (crate::overview, plan phase 8).

/// The overview zooms on, nearer than niri's to a room the whole screen;
/// its camera moves only when asked: by the arrows, or a drag on nothing.
#[test]
fn the_map_zooms_near_and_its_camera_moves_when_asked() {
    let mut s = Stroma::start();
    let (_, b, _) = three_in_two_rooms(&mut s);
    s.act(Action::ToggleOverview);
    s.settle();
    let (_, _, overview) = colour_at(&s, RED).expect("the first window, drawn back");
    // Further back, then nearer again, by Mod and the wheel (in the
    // overview the wheel that changes rooms zooms the map); the map open.
    s.key(SUPER, true);
    s.input(Input::Axis { dy: 15.0, steps: 120 });
    s.key(SUPER, false);
    s.settle();
    let (_, _, back) = colour_at(&s, RED).expect("further back");
    assert!(back * 6 / 5 < overview, "{back} of {overview}");
    s.key(SUPER, true);
    s.input(Input::Axis { dy: -15.0, steps: -120 });
    s.key(SUPER, false);
    s.settle();
    let (x0, _, nearer) = colour_at(&s, RED).expect("nearer");
    assert!(nearer > back * 6 / 5, "{nearer} of {back}");
    // The arrows: the plane moves the other way, as a camera does.
    s.key(LEFT, true);
    s.key(LEFT, false);
    s.settle();
    let (x1, y1, _) = colour_at(&s, RED).expect("still seen");
    assert!(x1 > x0 + 50.0, "moved right on the screen: {x0} → {x1}");
    // A drag on nothing: the plane under the pointer stays under it.
    let (px, py) = (960.0, 1070.0);
    s.input(Input::Motion { x: px, y: py });
    s.input(Input::Button { button: 272, pressed: true });
    for i in 1..=10 {
        s.input(Input::Motion { x: px, y: py - 10.0 * f64::from(i) });
    }
    s.input(Input::Button { button: 272, pressed: false });
    s.settle();
    let (_, y2, _) = colour_at(&s, RED).expect("still seen");
    assert!((y2 - (y1 - 100.0)).abs() < 3.0, "dragged up by 100: {y1} → {y2}\n{}", s.log());
    assert!(s.log().matches("overview left").count() == 0, "the map stays");
    // The camera far from the windows; the focus going to one brings it in.
    for _ in 0..8 {
        s.key(LEFT, true);
        s.key(LEFT, false);
    }
    s.settle();
    assert!(colour_at(&s, GREEN).is_none(), "out of view");
    s.act(Action::FocusWindow(b));
    s.settle();
    assert!(colour_at(&s, GREEN).is_some_and(|g| g.2 > 1000), "brought in");
    // Never nearer than niri's distance: from there a notch nearer leaves,
    // the overview's own leaving (Akusen 2026-12-14).
    s.act(Action::ZoomOverview(-1));
    s.settle();
    assert!(s.log().contains("overview left"));
}

/// A drag on nothing draws the map at each step of the pointer, not when
/// something else asks for a frame (Akusen 2026-12-14: "very jerky").
/// Headless the pointer is drawn in the frame, so its motion asks for one
/// anyway: this holds the drag to a frame a step, the jerk itself is seen
/// only where a cursor plane carries the pointer (a terminal).
#[test]
fn the_map_dragged_on_nothing_is_drawn_at_each_step() {
    let mut s = Stroma::start();
    three_in_two_rooms(&mut s);
    s.act(Action::ToggleOverview);
    s.settle();
    // On nothing, away from the screen's edges.
    let (px, py) = (200.0, 700.0);
    s.input(Input::Motion { x: px, y: py });
    s.input(Input::Button { button: 272, pressed: true });
    // Past the drag's start.
    s.input(Input::Motion { x: px, y: py - 20.0 });
    s.settle();
    let before = s.frames();
    for i in 1..=10 {
        s.input(Input::Motion { x: px, y: py - 20.0 - 10.0 * f64::from(i) });
        std::thread::sleep(Duration::from_millis(40));
    }
    let drawn = s.frames() - before;
    s.input(Input::Button { button: 272, pressed: false });
    assert!(drawn >= 9, "{drawn} frames for 10 steps of the drag\n{}", s.log());
}

// Several windows selected (plan, phase 9).

/// A press on nothing (the wallpaper beside a lone column) lets the
/// selection go (Akusen 2026-12-14).
#[test]
fn a_press_on_nothing_lets_the_selection_go() {
    let mut s = Stroma::start();
    let a = s.window();
    s.act(Action::ToggleSelected);
    s.settle();
    assert!(s.windows().iter().any(|w| w.id == a && w.selected));
    let p = s.place(a);
    assert!(p[0] > 100.0, "a lone column in the middle: {p:?}");
    s.input(Input::Motion { x: p[0] / 2.0, y: p[1] + p[3] / 2.0 });
    s.input(Input::Button { button: 272, pressed: true });
    s.input(Input::Button { button: 272, pressed: false });
    s.settle();
    assert!(s.windows().iter().all(|w| !w.selected), "{}", s.log());
}

/// Mod, Shift and a click select a window (the modifiers of Mod+Shift+S);
/// one of those selected moved by hand brings the others beside it; sent
/// to another room, they all go.
#[test]
fn the_windows_selected_move_together() {
    const LEFT_BUTTON: u32 = 272;
    const SHIFT: u32 = 42;
    let mut s = Stroma::start();
    let a = s.window();
    let b = s.window();
    let c = s.window();
    let column = |s: &Stroma, id: u64| s.windows().into_iter().find(|w| w.id == id).map(|w| w.column);
    let selected = |s: &Stroma| s.windows().into_iter().filter(|w| w.selected).map(|w| w.id).collect::<Vec<_>>();
    // a by the key, c by Mod, Shift and a click.
    s.act(Action::FocusWindow(a));
    s.act(Action::ToggleSelected);
    s.act(Action::FocusWindow(c));
    s.settle();
    let pc = s.place(c);
    s.input(Input::Motion { x: pc[0] + pc[2] / 2.0, y: pc[1] + pc[3] / 2.0 });
    s.key(SUPER, true);
    s.key(SHIFT, true);
    s.input(Input::Button { button: LEFT_BUTTON, pressed: true });
    s.input(Input::Button { button: LEFT_BUTTON, pressed: false });
    s.key(SHIFT, false);
    s.key(SUPER, false);
    s.settle();
    let mut sel = selected(&s);
    sel.sort();
    assert_eq!(sel, vec![a, c], "{}", s.log());
    // a moved by hand past c: c comes beside it, b left first.
    s.act(Action::FocusWindow(a));
    s.settle();
    let (pa, pc) = (s.place(a), s.place(c));
    let from = (pa[0] + pa[2] / 2.0, pa[1] + pa[3] / 2.0);
    let to = (pc[0] + pc[2] * 0.85, pc[1] + pc[3] / 2.0);
    s.input(Input::Motion { x: from.0, y: from.1 });
    s.key(SUPER, true);
    s.input(Input::Button { button: LEFT_BUTTON, pressed: true });
    for i in 1..=10 {
        s.input(Input::Motion { x: from.0 + (to.0 - from.0) * f64::from(i) / 10.0, y: from.1 + (to.1 - from.1) * f64::from(i) / 10.0 });
    }
    s.input(Input::Button { button: LEFT_BUTTON, pressed: false });
    s.key(SUPER, false);
    s.settle();
    let (ca, cb, cc) = (column(&s, a).unwrap(), column(&s, b).unwrap(), column(&s, c).unwrap());
    assert_eq!((cb, cc), (1, ca + 1), "b {cb}, a {ca}, c {cc}\n{}", s.log());
    // Sent to the next room: both go, b stays.
    s.act(Action::SendToRoom(1));
    s.settle();
    let room = |s: &Stroma, id: u64| s.windows().into_iter().find(|w| w.id == id).map(|w| w.room);
    assert_eq!(room(&s, a), room(&s, c));
    assert_ne!(room(&s, a), room(&s, b));
}

/// The windows selected bound into a tissue come side by side in one tray,
/// as a Bioma tissue holds its cells: drawn in from their places by its
/// margin, twice that between them; they move as one; unbound, the tray
/// is gone and they are as they were (Akusen 2026-12-14).
#[test]
fn a_tissue_holds_its_windows_in_a_tray() {
    let mut s = Stroma::start_config("[layout]\ncolumn = 0.3\n");
    let a = s.coloured("c06040");
    let b = s.coloured("4080c0");
    let c = s.coloured("40c080");
    let column = |s: &Stroma, id: u64| s.windows().into_iter().find(|w| w.id == id).map(|w| w.column).unwrap();
    s.act(Action::FocusWindow(a));
    s.act(Action::ToggleSelected);
    s.act(Action::FocusWindow(c));
    s.act(Action::ToggleSelected);
    // One key both ways: with windows selected it binds them.
    s.act(Action::ToggleTissue);
    s.settle();
    assert_eq!((column(&s, a), column(&s, c), column(&s, b)), (1, 2, 3), "{}", s.log());
    assert!(s.windows().iter().all(|w| !w.selected), "the selection spent");
    std::thread::sleep(Duration::from_millis(600));
    s.settle();
    let (pa, pc, pb) = (s.place(a), s.place(c), s.place(b));
    // Twice the margin (2) between them, the margin above and below.
    assert!((pc[0] - (pa[0] + pa[2]) - 4.0).abs() < 0.5, "{pa:?} {pc:?}");
    assert!((pa[1] - (pb[1] + 2.0)).abs() < 0.5 && (pa[3] - (pb[3] - 4.0)).abs() < 0.5, "{pa:?} {pb:?}");
    let gap = |l: [f64; 4], r: [f64; 4]| ((l[0] + l[2] + r[0]) / 2.0, l[1] + l[3] / 2.0);
    let (held, open) = (gap(pa, pc), gap(pc, pb));
    let (on, off) = (s.pixel(held.0, held.1), s.pixel(open.0, open.1));
    assert_ne!(on, off, "the tray between the tissue's windows, nothing in the other gap");
    // Moved as one: past b.
    s.act(Action::FocusWindow(a));
    s.act(Action::MoveColumn(1));
    s.settle();
    assert_eq!((column(&s, b), column(&s, a), column(&s, c)), (1, 2, 3));
    // Unbound (none selected: the focused window's tissue): the tray
    // draws back, the windows whole again.
    s.act(Action::ToggleTissue);
    std::thread::sleep(Duration::from_millis(800));
    s.settle();
    let (pa, pc) = (s.place(a), s.place(c));
    let g = gap(pa, pc);
    let pb = s.place(b);
    let o = gap(pb, pa);
    assert_eq!(s.pixel(g.0, g.1), s.pixel(o.0, o.1), "no tray once unbound");
    assert_eq!((pa[1], pa[3]), (pb[1], pb[3]), "whole again");
}

/// A tissue taken by its outer edge is resized as one window: its edge
/// where the pointer goes, its windows in proportion. The edge between
/// two of them resizes the one taken.
#[test]
fn a_tissue_is_resized_by_hand_at_its_outer_edge_as_one() {
    const LEFT_BUTTON: u32 = 272;
    let mut s = Stroma::start_config("[layout]\ncolumn = 0.3\n");
    let a = s.coloured("c06040");
    let b = s.coloured("4080c0");
    s.act(Action::FocusWindow(a));
    s.act(Action::ToggleSelected);
    s.act(Action::FocusWindow(b));
    s.act(Action::ToggleSelected);
    s.act(Action::ToggleTissue);
    std::thread::sleep(Duration::from_millis(600));
    s.settle();
    let drag = |s: &Stroma, from: (f64, f64), by: f64| {
        s.input(Input::Motion { x: from.0, y: from.1 });
        s.input(Input::Button { button: LEFT_BUTTON, pressed: true });
        for i in 1..=10 {
            s.input(Input::Motion { x: from.0 + by * f64::from(i) / 10.0, y: from.1 });
        }
        s.input(Input::Button { button: LEFT_BUTTON, pressed: false });
        std::thread::sleep(Duration::from_millis(400));
        s.settle();
    };
    let (pa, pb) = (s.place(a), s.place(b));
    let (left, right) = if pa[0] < pb[0] { (a, b) } else { (b, a) };
    let (pl, pr) = (s.place(left), s.place(right));
    // The outer edge: the right one's, 80 further.
    drag(&s, (pr[0] + pr[2] + 3.0, pr[1] + pr[3] / 2.0), 80.0);
    let (ql, qr) = (s.place(left), s.place(right));
    let grown = (ql[2] + qr[2]) - (pl[2] + pr[2]);
    assert!((grown - 80.0).abs() < 12.0, "the tissue 80 wider: {pl:?} {pr:?} → {ql:?} {qr:?}; {}", s.log());
    assert!(ql[2] > pl[2] + 20.0 && qr[2] > pr[2] + 20.0, "both wider, in proportion: {pl:?} {pr:?} → {ql:?} {qr:?}");
    // The edge between them: the left one alone, 50 narrower.
    drag(&s, (ql[0] + ql[2] + 2.0, ql[1] + ql[3] / 2.0), -50.0);
    let (rl, rr) = (s.place(left), s.place(right));
    assert!((rl[2] - (ql[2] - 50.0)).abs() < 12.0, "the left one narrower: {ql:?} → {rl:?}");
    assert!((rr[2] - qr[2]).abs() < 2.0, "the right one as it was: {qr:?} → {rr:?}");
}

/// A tissue's window moved by hand takes the tissue with it: the others
/// follow the pointer with it, not left in their places, and all land
/// together, in their order (Akusen 2026-12-14).
#[test]
fn a_tissue_moved_by_hand_goes_as_one_window() {
    const LEFT_BUTTON: u32 = 272;
    let mut s = Stroma::start_config("[layout]\ncolumn = 0.3\n");
    let a = s.coloured("c06040");
    let c = s.coloured("40c080");
    let b = s.coloured("4080c0");
    let d = s.coloured("c0c040");
    let column = |s: &Stroma, id: u64| s.windows().into_iter().find(|w| w.id == id).map(|w| w.column).unwrap();
    s.act(Action::FocusWindow(a));
    s.act(Action::ToggleSelected);
    s.act(Action::FocusWindow(c));
    s.act(Action::ToggleSelected);
    s.act(Action::ToggleTissue);
    s.settle();
    assert_eq!((column(&s, a), column(&s, c), column(&s, b), column(&s, d)), (1, 2, 3, 4));
    let (pa, pc, pd) = (s.place(a), s.place(c), s.place(d));
    let green = [0x40, 0xc0, 0x80];
    let at_c = (pc[0] + pc[2] / 2.0, pc[1] + pc[3] / 2.0);
    // a taken, past d.
    let from = (pa[0] + pa[2] / 2.0, pa[1] + pa[3] / 2.0);
    let to = (pd[0] + pd[2] * 0.85, pd[1] + pd[3] / 2.0);
    s.input(Input::Motion { x: from.0, y: from.1 });
    s.key(SUPER, true);
    s.input(Input::Button { button: LEFT_BUTTON, pressed: true });
    for i in 1..=4 {
        s.input(Input::Motion { x: from.0 + (to.0 - from.0) * f64::from(i) / 10.0, y: from.1 });
    }
    s.settle();
    // c went with it: not where it was.
    assert_ne!(s.pixel(at_c.0, at_c.1), green, "c left in its place\n{}", s.log());
    for i in 5..=10 {
        s.input(Input::Motion { x: from.0 + (to.0 - from.0) * f64::from(i) / 10.0, y: from.1 });
    }
    s.input(Input::Button { button: LEFT_BUTTON, pressed: false });
    s.key(SUPER, false);
    s.settle();
    let (ca, cc, cb, cd) = (column(&s, a), column(&s, c), column(&s, b), column(&s, d));
    assert_eq!((cb, cd, ca, cc), (1, 2, 3, 4), "b, d, then the tissue in its order\n{}", s.log());
    // One step to undo: the tissue back where it was.
    s.act(Action::Undo);
    s.settle();
    assert_eq!((column(&s, a), column(&s, c)), (1, 2), "{}", s.log());
}

/// A selected window's ring is in the theme's primary, plain, so the
/// selection is seen (Akusen 2026-12-14: the focus's light, fainter, was
/// not).
#[test]
fn a_selected_window_is_ringed_in_the_primary() {
    let mut s = Stroma::start_config("[layout]\ncolumn = 0.3\n");
    let a = s.coloured("c06040");
    let b = s.coloured("4080c0");
    s.act(Action::FocusWindow(a));
    s.act(Action::ToggleSelected);
    s.act(Action::FocusWindow(b));
    s.settle();
    let pa = s.place(a);
    let ring = s.pixel(pa[0] + 1.0, pa[1] + pa[3] / 2.0);
    let primary = [0xb9, 0xde, 0x6b];
    assert!(ring.iter().zip(primary).all(|(p, q)| p.abs_diff(q) < 24), "the ring {ring:?}, the primary {primary:?}");
}

/// The focused window selected too: the focus's light outside, the
/// selection's primary inside it, both seen (Akusen 2026-12-14: lit, a
/// selected window did not look selected).
#[test]
fn a_focused_window_selected_shows_both_rings() {
    let mut s = Stroma::start_config("[layout]\ncolumn = 0.3\n");
    let a = s.coloured("c06040");
    let _b = s.coloured("4080c0");
    s.act(Action::FocusWindow(a));
    s.act(Action::ToggleSelected);
    s.settle();
    let pa = s.place(a);
    let near = |p: [u8; 3], q: [u8; 3]| p.iter().zip(q).all(|(p, q)| p.abs_diff(q) < 24);
    let primary = [0xb9, 0xde, 0x6b];
    let outer = s.pixel(pa[0] + 1.0, pa[1] + pa[3] / 2.0);
    let inner = s.pixel(pa[0] + 3.5, pa[1] + pa[3] / 2.0);
    assert!(!near(outer, primary), "the focus's light outside: {outer:?}");
    assert!(near(inner, primary), "the selection inside it: {inner:?}");
    // No longer selected: the window's own picture there again.
    s.act(Action::ToggleSelected);
    s.settle();
    let inner = s.pixel(pa[0] + 3.5, pa[1] + pa[3] / 2.0);
    assert!(near(inner, [0xc0, 0x60, 0x40]), "the window there: {inner:?}");
}

/// In the overview Mod, Shift and a click select a window, or no longer,
/// and the overview stays (Akusen 2026-12-14: it left, onto the window).
#[test]
fn in_the_overview_mod_shift_and_a_click_select() {
    const SHIFT: u32 = 42;
    let mut s = Stroma::start();
    let (_, b, c) = three_in_two_rooms(&mut s);
    let shown = active_room(&s);
    s.act(Action::ToggleOverview);
    s.settle();
    let click = |s: &mut Stroma, colour: [u8; 3]| {
        let (x, y, _) = colour_at(s, colour).unwrap();
        s.input(Input::Motion { x, y });
        s.key(SUPER, true);
        s.key(SHIFT, true);
        s.input(Input::Button { button: 272, pressed: true });
        s.input(Input::Button { button: 272, pressed: false });
        s.key(SHIFT, false);
        s.key(SUPER, false);
        s.settle();
    };
    let selected = |s: &Stroma| {
        let mut v: Vec<u64> = s.windows().into_iter().filter(|w| w.selected).map(|w| w.id).collect();
        v.sort();
        v
    };
    click(&mut s, BLUE);
    click(&mut s, GREEN);
    let mut both = vec![b, c];
    both.sort();
    assert_eq!(selected(&s), both, "{}", s.log());
    assert_eq!(s.focused(), Some(b), "the focus with the pointer");
    assert_eq!(active_room(&s), shown, "the room shown stays");
    assert!(colour_at(&s, BLUE).is_some() && colour_at(&s, RED).is_some(), "still the overview, both rooms seen");
    click(&mut s, BLUE);
    assert_eq!(selected(&s), vec![b]);
}

// Undo (plan, phase 9).

/// A room's layout, a window floated and a floating window dragged by
/// hand: each one step, walked back in turn.
#[test]
fn undo_walks_back_layout_floating_and_moves_by_hand() {
    const LEFT_BUTTON: u32 = 272;
    let mut s = Stroma::start();
    let a = s.window();
    let b = s.window();
    let _c = s.window();
    let tiled = (s.place(a), s.place(b));
    // A layout.
    s.act(Action::RoomLayout("dwindle".into()));
    s.settle();
    let dwindle = (s.place(a), s.place(b));
    assert_ne!(dwindle, tiled);
    // b floated, then dragged by hand.
    s.act(Action::FocusWindow(b));
    s.act(Action::ToggleFloating);
    s.settle();
    let floated = s.place(b);
    let from = (floated[0] + floated[2] / 2.0, floated[1] + floated[3] / 2.0);
    s.input(Input::Motion { x: from.0, y: from.1 });
    s.key(SUPER, true);
    s.input(Input::Button { button: LEFT_BUTTON, pressed: true });
    for i in 1..=10 {
        s.input(Input::Motion { x: from.0 - 10.0 * f64::from(i), y: from.1 + 5.0 * f64::from(i) });
    }
    s.input(Input::Button { button: LEFT_BUTTON, pressed: false });
    s.key(SUPER, false);
    s.settle();
    let dragged = s.place(b);
    assert!((dragged[0] - (floated[0] - 100.0)).abs() < 1.0, "{floated:?} {dragged:?}");
    let floating = |s: &Stroma| s.windows().into_iter().find(|w| w.id == b).unwrap().floating;
    // Back, one step at a time.
    s.act(Action::Undo);
    s.settle();
    assert_eq!(s.place(b), floated, "the drag, at once");
    s.act(Action::Undo);
    s.settle();
    assert!(!floating(&s));
    assert_eq!((s.place(a), s.place(b)), dwindle);
    s.act(Action::Undo);
    s.settle();
    assert_eq!((s.place(a), s.place(b)), tiled);
}

/// A see-through window frosts what is behind it in the overview too, so
/// that as the overview leaves (its frost on the wallpaper fading) the
/// wallpaper behind it never shows sharp, to be frosted at once when it
/// has gone (Akusen, 2026-12-14).
#[test]
fn a_see_through_window_stays_frosted_as_the_overview_leaves() {
    CONFIG.with(|c| *c.borrow_mut() = Some("[window]\nopacity-focused = 0.5\nopacity-unfocused = 0.5\n".into()));
    let mut s = Stroma::start_with(&[("STROMA_SLOW", std::ffi::OsStr::new("6"))]);
    let _wall = s.client(&["--wallpaper", "--stripes", "96"]);
    s.settle();
    let before: Vec<u64> = s.windows().iter().map(|w| w.id).collect();
    s.client(&["--colour", "c06040"]);
    std::thread::sleep(Duration::from_secs(4));
    let place = s.windows().into_iter().find(|w| !before.contains(&w.id)).unwrap().place;
    // The largest step between two pixels along the window's middle row,
    // away from its edges: the stripes behind it, sharp or frosted.
    let step = |s: &Stroma| -> u32 {
        let shot = s.dir.join("leaving.png");
        s.ask(Request::Screenshot(shot.to_string_lossy().into_owned()));
        let p = image::open(&shot).unwrap().to_rgb8();
        let y = (place[1] + place[3] / 2.0) as u32;
        let (from, to) = ((place[0] + place[2] * 0.3) as u32, (place[0] + place[2] * 0.7) as u32);
        let light = |x: u32| p.get_pixel(x, y).0.iter().map(|c| u32::from(*c)).sum::<u32>();
        (from..to).map(|x| light(x).abs_diff(light(x + 1))).max().unwrap()
    };
    let rest = step(&s);
    assert!(rest < 60, "frosted at rest: a step of {rest}");
    s.act(Action::ToggleOverview);
    std::thread::sleep(Duration::from_secs(5));
    let n = s.frames();
    s.act(Action::ToggleOverview);
    let until = Instant::now() + Duration::from_secs(4);
    let mut seen = Vec::new();
    while Instant::now() < until {
        seen.push(step(&s));
    }
    assert!(s.frames() > n + 20, "the overview left over {} frames", s.frames() - n);
    assert!(seen.iter().all(|v| *v < 60), "the stripes sharp behind the window as the overview left: {seen:?}");
}

/// The pointer on one screen reaches only that screen's windows. On the
/// map's plane the first screen's room runs on past its edge, under the
/// second screen's camera: its columns out of sight there took the point,
/// and the window shown under the pointer was not found (Akusen,
/// 2026-12-14: on his second monitor, in dwindle, focus followed the mouse
/// only now and then; a press on a window let the selection go).
#[test]
fn the_pointer_reaches_its_own_screens_windows_over_another_rooms_columns() {
    CONFIG.with(|c| *c.borrow_mut() = Some("[[monitor]]\nname = \"STROMA-2\"\nposition = [320, 1080]\n\n[layout.monitors]\nSTROMA-2 = \"dwindle\"\n".into()));
    let mut s = Stroma::start_heads("1920x1080+1920x1080");
    // The first screen's room runs on past its edge.
    s.input(Input::Motion { x: 900.0, y: 500.0 });
    let first: Vec<u64> = ["c06040", "c06040", "c06040", "c06040"].iter().map(|c| s.coloured(c)).collect();
    assert!(first.iter().all(|&w| s.monitor_of(w) == "STROMA-1"));
    s.input(Input::Motion { x: 1200.0, y: 1600.0 });
    let ids: Vec<u64> = ["4080c0", "40c060", "c0c040"].iter().map(|c| s.coloured(c)).collect();
    // Its first column in sight, the others run on under the second screen.
    s.act(Action::FocusWindow(first[0]));
    s.settle();
    assert!(s.place(first[3])[0] > 1984.0, "{:?}", s.place(first[3]));
    let mut misses = Vec::new();
    for round in 0..4 {
        for &id in ids.iter().rev().chain(ids.iter()) {
            assert_eq!(s.monitor_of(id), "STROMA-2");
            let p = s.place(id);
            let (x, y) = (320.0 + p[0] + p[2] / 2.0 + f64::from(round) * 7.0, 1080.0 + p[1] + p[3] / 2.0);
            s.input(Input::Motion { x, y });
            s.settle();
            if s.focused() != Some(id) {
                misses.push((round, id, (x, y), s.focused()));
            }
        }
    }
    assert!(misses.is_empty(), "focus missed {misses:?}");
    // A press on a window keeps the selection.
    s.act(Action::FocusWindow(ids[0]));
    s.act(Action::ToggleSelected);
    let p = s.place(ids[1]);
    s.input(Input::Motion { x: 320.0 + p[0] + p[2] / 2.0, y: 1080.0 + p[1] + p[3] / 2.0 });
    s.input(Input::Button { button: 272, pressed: true });
    s.input(Input::Button { button: 272, pressed: false });
    s.settle();
    assert!(s.windows().iter().any(|w| w.id == ids[0] && w.selected), "the selection let go by a press on a window");
    // Mod, Shift and a click add to it.
    let p = s.place(ids[2]);
    s.input(Input::Motion { x: 320.0 + p[0] + p[2] / 2.0, y: 1080.0 + p[1] + p[3] / 2.0 });
    s.key(125, true);
    s.key(42, true);
    s.input(Input::Button { button: 272, pressed: true });
    s.input(Input::Button { button: 272, pressed: false });
    s.key(42, false);
    s.key(125, false);
    s.settle();
    let selected: Vec<u64> = s.windows().iter().filter(|w| w.selected).map(|w| w.id).collect();
    assert_eq!(selected.len(), 2, "{selected:?}");
    assert!(selected.contains(&ids[2]), "{selected:?}");
}

/// In a dwindle room there is no strip to lay a tissue in: the key leaves
/// the windows as they are and the selection kept, and says why (a desktop
/// notification; Akusen, 2026-12-14).
#[test]
fn a_tissue_is_not_bound_in_dwindle_and_the_key_says_so() {
    let mut s = Stroma::start_config("[layout]\nmode = \"dwindle\"\n");
    let a = s.coloured("c06040");
    let b = s.coloured("4080c0");
    let before = (s.place(a), s.place(b));
    s.act(Action::FocusWindow(a));
    s.act(Action::ToggleSelected);
    s.act(Action::FocusWindow(b));
    s.act(Action::ToggleSelected);
    s.act(Action::ToggleTissue);
    s.settle();
    assert_eq!((s.place(a), s.place(b)), before);
    assert_eq!(s.windows().iter().filter(|w| w.selected).count(), 2, "the selection kept");
    assert!(s.log().contains("notice: Tissues work in scrolling only"), "{}", s.log());
}

/// The windows of programs declared in a `[[tissue]]` bind by themselves:
/// in the order declared, where the first of them is, the focus on the one
/// just opened. A program's second window stays out; unbound by hand they
/// stay apart until one is closed and opened again.
#[test]
fn programs_declared_in_a_tissue_bind_as_they_open() {
    let mut s = Stroma::start_config("[layout]\ncolumn = 0.2\n[[tissue]]\nname = \"Work\"\napps = [\"^left$\", \"^middle$\", \"^right$\"]\n");
    let middle = s.program("middle");
    let other = s.program("other");
    let left = s.program("left");
    assert_eq!(s.line(), [left, middle, other], "{}", s.log());
    assert_eq!(s.focused(), Some(left));
    let spare = s.program("left");
    let right = s.program("right");
    assert_eq!(s.line(), [left, middle, right, spare, other], "{}", s.log());
    // One window to the others: it moves whole.
    s.act(Action::MoveColumn(1));
    s.settle();
    assert_eq!(s.line(), [spare, left, middle, right, other]);
    // Unbound by hand: another window of theirs leaves them apart.
    s.act(Action::Unbind);
    s.act(Action::MoveColumn(1));
    s.settle();
    assert_eq!(s.line(), [spare, left, middle, other, right]);
    s.act(Action::CloseWindow(Some(spare)));
    s.gone(spare);
    let again = s.program("middle");
    assert_eq!(s.line(), [left, middle, other, right, again], "{}", s.log());
    s.act(Action::CloseWindow(Some(again)));
    s.gone(again);
    // One of them closed and opened again: bound.
    s.act(Action::CloseWindow(Some(right)));
    s.gone(right);
    assert_eq!(s.line(), [left, middle, other]);
    let right = s.program("right");
    assert_eq!(s.line(), [left, middle, right, other], "{}", s.log());
    s.act(Action::MoveColumn(1));
    s.settle();
    assert_eq!(s.line(), [other, left, middle, right]);
}

/// A tissue declared while its programs are open binds them at once, where
/// the first opened lies and with the focus where it was; its order changed,
/// they change places; one named that was not is taken in. Unbound by hand
/// they stay apart.
#[test]
fn a_tissue_declared_binds_the_windows_already_open() {
    let mut s = Stroma::start_config("[layout]\ncolumn = 0.2\n");
    let declare = |s: &Stroma, apps: &str| {
        let toml = format!("[layout]\ncolumn = 0.2\n[[tissue]]\nname = \"Work\"\napps = [{apps}]\n[permissions]\ncapture = \"allow\"\ninput = \"allow\"\n");
        std::fs::write(s.dir.join("config.toml"), toml).unwrap();
        std::thread::sleep(Duration::from_millis(600));
        s.settle();
    };
    let right = s.program("right");
    let other = s.program("other");
    let left = s.program("left");
    let third = s.program("third");
    assert_eq!(s.line(), [right, other, left, third]);
    declare(&s, "\"^left$\", \"^right$\"");
    assert_eq!(s.line(), [left, right, other, third], "{}", s.log());
    assert_eq!(s.focused(), Some(third));
    declare(&s, "\"^right$\", \"^left$\"");
    assert_eq!(s.line(), [right, left, other, third], "{}", s.log());
    declare(&s, "\"^right$\", \"^third$\", \"^left$\"");
    assert_eq!(s.line(), [right, third, left, other], "{}", s.log());
    s.act(Action::FocusWindow(left));
    s.act(Action::Unbind);
    s.act(Action::MoveColumn(1));
    s.settle();
    assert_eq!(s.line(), [right, third, other, left]);
    declare(&s, "\"^left$\", \"^right$\"");
    assert_eq!(s.line(), [right, third, other, left], "{}", s.log());
}

/// Declared programs in two rooms stay where they are; one sent to the
/// other's room is bound there. Where a room does not scroll there is no
/// tissue, and nothing moves or is said.
#[test]
fn a_declared_tissue_forms_only_in_one_scrolling_room() {
    const TISSUE: &str = "[[tissue]]\nname = \"Work\"\napps = [\"^left$\", \"^right$\"]\n";
    let mut s = Stroma::start_config(&format!("[layout]\ncolumn = 0.2\n{TISSUE}"));
    let right = s.program("right");
    let other = s.program("other");
    s.act(Action::SwitchRoom(1));
    let left = s.program("left");
    let room = |s: &Stroma, id: u64| s.windows().into_iter().find(|w| w.id == id).map(|w| w.room).unwrap();
    assert_ne!(room(&s, left), room(&s, right), "{}", s.log());
    s.act(Action::SendToRoom(-1));
    s.settle();
    assert_eq!(room(&s, left), room(&s, right));
    assert_eq!(s.line(), [left, right, other], "{}", s.log());
    drop(s);
    let mut s = Stroma::start_config(&format!("[layout]\nmode = \"dwindle\"\n{TISSUE}"));
    let right = s.program("right");
    let before = s.place(right);
    let left = s.program("left");
    assert!(s.place(left)[0] > before[0], "opened as any other: {:?}", s.place(left));
    assert!(!s.log().contains("tissue Work") && !s.log().contains("notice:"), "{}", s.log());
}

/// Several windows selected and sent together: each goes into its tissue
/// in the room they come to, not the focused one alone, beside the window
/// that was there.
#[test]
fn every_window_sent_to_a_room_goes_into_its_tissue() {
    let mut s = Stroma::start_config("[layout]\ncolumn = 0.15\n[[tissue]]\nname = \"Work\"\napps = [\"^left$\", \"^right$\"]\n[[tissue]]\nname = \"Talk\"\napps = [\"^chat$\", \"^mail$\"]\n");
    let left = s.program("left");
    let chat = s.program("chat");
    s.act(Action::SwitchRoom(1));
    let mail = s.program("mail");
    let other = s.program("other");
    let right = s.program("right");
    s.act(Action::SwitchRoom(-1));
    for w in [left, chat] {
        s.act(Action::FocusWindow(w));
        s.act(Action::ToggleSelected);
    }
    s.act(Action::SendToRoom(1));
    s.settle();
    assert_eq!(s.line(), [chat, mail, other, left, right], "{}", s.log());
}

/// Unbound by hand, then one of the two closed: the one left, moved to a
/// room where the other's program is open again, is bound there.
#[test]
fn the_window_left_of_an_unbound_tissue_binds_again_when_moved() {
    let mut s = Stroma::start_config("[layout]\ncolumn = 0.2\n[[tissue]]\nname = \"Work\"\napps = [\"^left$\", \"^right$\"]\n");
    let left = s.program("left");
    let right = s.program("right");
    s.act(Action::Unbind);
    s.act(Action::CloseWindow(Some(right)));
    s.gone(right);
    s.act(Action::SwitchRoom(1));
    let right = s.program("right");
    let other = s.program("other");
    s.act(Action::FocusWindow(left));
    s.act(Action::SendToRoom(1));
    s.settle();
    assert_eq!(s.line(), [left, right, other], "{}", s.log());
}

/// A floating window tiled by hand in the room it floated in is not moved
/// beside its tissue's other program, whatever was moved by hand before.
#[test]
fn a_floating_window_tiled_by_hand_in_its_room_stays_where_it_is_let_go() {
    const SHIFT: u32 = 42;
    let mut s = Stroma::start_config("[layout]\ncolumn = 0.2\n[[tissue]]\nname = \"Work\"\napps = [\"^left$\", \"^right$\"]\n[[rule]]\napp-id = \"^left$\"\nfloating = true\nsize = [300, 200]\n");
    let place = |s: &Stroma, id: u64| s.windows().into_iter().find(|w| w.id == id).unwrap().place;
    let drag = |s: &Stroma, from: (f64, f64), to: (f64, f64), shift: bool, cancel: bool| {
        s.input(Input::Motion { x: from.0, y: from.1 });
        s.key(SUPER, true);
        if shift {
            s.key(SHIFT, true);
        }
        s.input(Input::Button { button: 272, pressed: true });
        for k in 1..=6 {
            let f = f64::from(k) / 6.0;
            s.input(Input::Motion { x: from.0 + (to.0 - from.0) * f, y: from.1 + (to.1 - from.1) * f });
        }
        if cancel {
            // Mod+Escape is another key.
            s.key(SUPER, false);
            s.key(1, true);
            s.key(1, false);
        }
        s.input(Input::Button { button: 272, pressed: false });
        if shift {
            s.key(SHIFT, false);
        }
        s.key(SUPER, false);
        s.settle();
    };
    // A window lifted in the first room, its move cancelled: the room it
    // was lifted from stayed behind.
    let first = s.program("first");
    let p = place(&s, first);
    drag(&s, (p[0] + 40.0, p[1] + 40.0), (p[0] + 300.0, p[1] + 60.0), false, true);
    s.act(Action::SwitchRoom(1));
    let right = s.program("right");
    let other = s.program("other");
    let left = s.program("left");
    let (l, o) = (place(&s, left), place(&s, other));
    drag(&s, (l[0] + 150.0, l[1] + 100.0), (o[0] + o[2] * 0.9, o[1] + o[3] / 2.0), true, false);
    let now = s.windows().into_iter().find(|w| w.id == left).unwrap();
    assert!(!now.floating, "tiled: {}", s.log());
    let mut here: Vec<(usize, u64)> = s.windows().iter().filter(|w| w.room == now.room).map(|w| (w.column, w.id)).collect();
    here.sort_unstable();
    assert_eq!(here.into_iter().map(|(_, id)| id).collect::<Vec<_>>(), [right, other, left], "{}", s.log());
}

/// Moved by hand in its room, a declared window unbound stays apart; let
/// go on the other monitor, where its tissue's other program is, it binds.
#[test]
fn a_declared_window_dropped_in_the_others_room_binds() {
    const LEFT_BUTTON: u32 = 272;
    CONFIG.with(|c| *c.borrow_mut() = Some("[layout]\ncolumn = 0.2\n[[tissue]]\nname = \"Work\"\napps = [\"^left$\", \"^right$\"]\n".into()));
    let mut s = Stroma::start_heads("1000x600+1000x600");
    s.input(Input::Motion { x: 500.0, y: 590.0 });
    let right = s.program("right");
    let other = s.program("other");
    s.input(Input::Motion { x: 1990.0, y: 590.0 });
    let left = s.program("left");
    let room = |s: &Stroma, id: u64| s.windows().into_iter().find(|w| w.id == id).map(|w| w.room).unwrap();
    assert_ne!(room(&s, left), room(&s, right), "{}", s.log());
    let (pl, po) = (s.place(left), s.place(other));
    let from = (1000.0 + pl[0].rem_euclid(1000.0) + pl[2] / 2.0, pl[1] + pl[3] / 2.0);
    let to = (po[0].rem_euclid(1000.0) + po[2] * 0.9, from.1);
    s.input(Input::Motion { x: from.0, y: from.1 });
    s.key(SUPER, true);
    s.input(Input::Button { button: LEFT_BUTTON, pressed: true });
    for i in 1..=10 {
        s.input(Input::Motion { x: from.0 + (to.0 - from.0) * f64::from(i) / 10.0, y: from.1 });
    }
    s.settle();
    s.input(Input::Button { button: LEFT_BUTTON, pressed: false });
    s.key(SUPER, false);
    s.settle();
    assert_eq!(room(&s, left), room(&s, right), "{}", s.log());
    assert_eq!(s.line(), [left, right, other], "{}", s.log());
}

/// The shell's tissues (`tissue_look`): its padding is the margin the
/// windows are drawn in by, its opacity the tray's fill (Bioma's
/// `tissue.padding` and `tissue.opacity`).
#[test]
fn a_tissue_takes_the_shells_padding_and_opacity() {
    let mut s = Stroma::start_config("[layout]\ncolumn = 0.3\n");
    let a = s.coloured("c06040");
    let b = s.coloured("4080c0");
    s.act(Action::FocusWindow(a));
    s.act(Action::ToggleSelected);
    s.act(Action::FocusWindow(b));
    s.act(Action::ToggleSelected);
    s.act(Action::ToggleTissue);
    std::thread::sleep(Duration::from_millis(600));
    s.settle();
    let (pa, pb) = (s.place(a), s.place(b));
    assert!((pb[0] - (pa[0] + pa[2]) - 4.0).abs() < 0.5, "Stroma's own margin of 2: {pa:?} {pb:?}");
    let between = (pa[0] + pa[2] + 2.0, pa[1] + pa[3] / 2.0);
    let before = s.pixel(between.0, between.1);
    let shell = s.client(&["--tissue-look", "0.9", "8"]);
    shell.wait_for("tissue look", Duration::from_secs(5));
    std::thread::sleep(Duration::from_millis(600));
    s.settle();
    let (qa, qb) = (s.place(a), s.place(b));
    assert!((qb[0] - (qa[0] + qa[2]) - 16.0).abs() < 0.5, "the shell's padding of 8, twice between: {qa:?} {qb:?}");
    assert!((qa[1] - (pa[1] - 2.0 + 8.0)).abs() < 0.5, "drawn in by 8 from the top: {pa:?} {qa:?}");
    let between = (qa[0] + qa[2] + 4.0, qa[1] + qa[3] / 2.0);
    assert_ne!(s.pixel(between.0, between.1), before, "the tray's fill as the shell says");
}

/// A fullscreen X11 window left in its room while another is shown keeps
/// its place on the monitor: Wine takes a window told it is off its
/// monitor for one no longer fullscreen and asks to leave it (a Proton
/// game came back windowed from another room, Akusen 2026-12-15).
#[test]
fn an_x11_window_left_in_its_room_stays_fullscreen() {
    let Some((mut s, display)) = Stroma::start_x11() else { return };
    let x = s.client_x11(&display, &["--fullscreen-state"]);
    x.wait_for("x11 mapped", Duration::from_secs(10));
    s.settle();
    let full = |s: &Stroma| s.windows().into_iter().find(|w| w.app_id.as_deref() == Some("stroma-x11")).map(|w| w.fullscreen);
    assert_eq!(full(&s), Some(true));
    let _ = x.lines.try_iter().count();
    s.act(Action::GoToRoom(2));
    s.settle();
    let told: Vec<String> = x.lines.try_iter().filter(|l| l.starts_with("x11 configured")).collect();
    eprintln!("told while away: {told:?}");
    for l in &told {
        let n: Vec<i32> = l["x11 configured ".len()..].split(' ').map(|v| v.parse().unwrap()).collect();
        assert_eq!((n[0], n[1]), (0, 0), "told off its monitor: {l}");
    }
    s.act(Action::GoToRoom(1));
    s.settle();
    assert_eq!(full(&s), Some(true), "fullscreen again in its room");
}

/// A dialog of a fullscreen window shows over it as a dialog: asking to be
/// fullscreen too, it is refused (Resolve's did, and was drawn under its
/// window or past the screen, Akusen 2026-12-17); it is on top, its pixels
/// are seen and the pointer over it is its.
#[test]
fn a_dialog_over_a_fullscreen_window_shows_over_it() {
    dialog_over_fullscreen(&["--fullscreen-state", "--transient", "--dialog-fullscreen"], "x11 dialog asked fullscreen");
    dialog_over_fullscreen(&["--fullscreen-state", "--transient"], "x11 dialog");
}

fn dialog_over_fullscreen(args: &[&str], said: &str) {
    let Some((mut s, display)) = Stroma::start_x11_on("--headless=3440x1440+1920x1080") else { return };
    s.client(&["--bar", "56"]);
    s.settle();
    let x = s.client_x11(&display, args);
    x.wait_for(said, Duration::from_secs(10));
    s.settle();
    std::thread::sleep(Duration::from_millis(300));
    s.settle();
    let windows = s.windows();
    let of = |app: &str| windows.iter().find(|w| w.app_id.as_deref() == Some(app)).cloned().expect(app);
    let (parent, dialog) = (of("stroma-x11"), of("stroma-x11-dialog"));
    assert!(parent.fullscreen, "its window fullscreen");
    assert!(!dialog.fullscreen, "the dialog not");
    assert_eq!((dialog.place[2], dialog.place[3]), (300.0, 200.0), "at its own size");
    let (cx, cy) = (dialog.place[0] + 150.0, dialog.place[1] + 100.0);
    assert_eq!(s.pixel_of("STROMA-1", cx, cy), [0xc0, 0x40, 0x40], "seen over its window");
    let under = match s.ask(Request::Under(Some([cx, cy]))) {
        Reply::Under(l) => l,
        r => panic!("{r:?}"),
    };
    let here = under.iter().find(|l| l.starts_with("window here")).expect("a window line");
    assert!(here.contains(&format!(": {} at", dialog.id)), "the pointer over it is its: {here}");
    let elsewhere = match s.ask(Request::Under(Some([20.0, 20.0]))) {
        Reply::Under(l) => l,
        r => panic!("{r:?}"),
    };
    let there = elsewhere.iter().find(|l| l.starts_with("window here")).expect("a window line");
    assert!(there.contains(&format!(": {} at", parent.id)), "and elsewhere its window's: {there}");
}

/// The socket waits for no one: programs connecting and saying nothing, or
/// saying their request slowly, hold only their own connections. Each was
/// read with a 100 ms timeout on the compositor's loop (the review of
/// 2026-12-15): twenty silent ones held it two seconds.
#[test]
fn the_socket_waits_for_no_one() {
    let s = Stroma::start();
    let silent: Vec<UnixStream> = (0..20).map(|_| UnixStream::connect(&s.socket).expect("connected")).collect();
    let started = Instant::now();
    for _ in 0..10 {
        s.frames();
    }
    let took = started.elapsed();
    assert!(took < Duration::from_millis(500), "ten requests behind twenty silent connections took {took:?}");
    // A request said in two halves, the second 300 ms after the first:
    // answered all the same.
    let slow = UnixStream::connect(&s.socket).expect("connected");
    let line = format!("{}\n", serde_json::to_string(&Request::Version).unwrap());
    let (a, b) = line.split_at(4);
    (&slow).write_all(a.as_bytes()).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(s.frames() > 0, true, "answered meanwhile");
    (&slow).write_all(b.as_bytes()).unwrap();
    slow.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut back = String::new();
    BufReader::new(&slow).read_line(&mut back).unwrap();
    assert!(back.contains("\"version\""), "the slow request answered: {back}");
    drop(silent);
}

/// Each reading of the configuration is told on the event stream: one that
/// fails with its reason (the last good one stays), the next that reads
/// with none; a shell says it (Bioma's OSD).
#[test]
fn the_event_stream_tells_each_reading_of_the_configuration() {
    let s = Stroma::start();
    let events = s.events();
    let mut seen = Seen::default();
    seen.until(&events, "the configuration as started", |s| s.config.as_ref().is_some_and(|c| c.reloads == 0 && c.error.is_none()));
    let file = s.dir.join("config.toml");
    let good = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, format!("{good}\n[layout\ngap = 3\n")).unwrap();
    seen.until(&events, "the reading that failed", |s| s.config.as_ref().is_some_and(|c| c.reloads >= 1 && c.error.is_some()));
    let error = seen.config.as_ref().unwrap().error.clone().unwrap();
    assert_eq!(seen.config.as_ref().unwrap().changed, ["config.toml"], "the file it was read for");
    assert!(!error.contains('\n') && error.chars().count() <= 161, "one short line: {error}");
    std::fs::write(&file, &good).unwrap();
    seen.until(&events, "the reading after", |s| s.config.as_ref().is_some_and(|c| c.reloads >= 2 && c.error.is_none()));
}

/// While the shell shows them, the combinations pressed are told: with
/// Super, Ctrl or Alt held, a key, a button or the wheel; plain typing and
/// Shift's capitals never.
#[test]
fn the_combinations_pressed_are_told_while_shown() {
    const SUPER: u32 = 125;
    const SHIFT: u32 = 42;
    const CTRL: u32 = 29;
    const KEY_T: u32 = 20;
    const KEY_A: u32 = 30;
    let s = Stroma::start();
    let events = s.events();
    let mut seen = Seen::default();
    seen.until(&events, "everything", |s| s.keyboard.is_some());
    let press = |s: &Stroma, keys: &[u32]| {
        for k in keys {
            s.key(*k, true);
        }
        for k in keys.iter().rev() {
            s.key(*k, false);
        }
    };
    // Not shown: nothing told.
    press(&s, &[CTRL, KEY_A]);
    s.ask(Request::ShowKeys(true));
    press(&s, &[KEY_T]);
    press(&s, &[SHIFT, KEY_T]);
    press(&s, &[CTRL, SHIFT, KEY_A]);
    s.input(Input::Axis { dy: 15.0, steps: 120 });
    s.key(SUPER, true);
    s.input(Input::Button { button: 0x110, pressed: true });
    s.input(Input::Button { button: 0x110, pressed: false });
    s.key(SUPER, false);
    s.ask(Request::ShowKeys(false));
    press(&s, &[CTRL, KEY_T]);
    seen.until(&events, "the combinations", |s| s.combos.len() >= 2);
    std::thread::sleep(Duration::from_millis(300));
    while let Ok(e) = events.try_recv() {
        if let Event::Combo(c) = e {
            seen.combos.push(c.keys);
        }
    }
    let said: Vec<String> = seen.combos.iter().map(|k| k.join("+")).collect();
    assert_eq!(said, ["Ctrl+Shift+a", "Super+MouseLeft"]);
}

/// A window followed for the shell (crate::frames_watched): each second
/// its pictures on screen, as the time between them, and the time from an
/// input it took to the first picture after it; nothing once let go.
#[test]
fn a_window_followed_tells_its_frames_and_inputs_each_second() {
    const KEY_A: u32 = 30;
    let mut s = Stroma::start();
    let events = s.events();
    let before: Vec<u64> = s.windows().iter().map(|w| w.id).collect();
    // Not settled: settling waits for the drawing to stop.
    let _c = s.client(&["--animate", "6"]);
    let until = Instant::now() + Duration::from_secs(3);
    let id = loop {
        if let Some(i) = s.windows().iter().map(|w| w.id).find(|i| !before.contains(i)) {
            break i;
        }
        assert!(Instant::now() < until, "no new window");
        std::thread::sleep(Duration::from_millis(20));
    };
    s.ask(Request::WatchFrames(Some(id)));
    let until = Instant::now() + Duration::from_secs(3);
    let mut told: Vec<stroma_ipc::WindowFrames> = Vec::new();
    while told.len() < 2 && Instant::now() < until {
        s.key(KEY_A, true);
        s.key(KEY_A, false);
        s.input(Input::Motion { x: 300.0, y: 300.0 });
        while let Ok(e) = events.try_recv() {
            if let Event::WindowFrames(f) = e {
                told.push(f);
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(told.len() >= 2, "told {told:?}");
    let f = &told[1];
    assert_eq!(f.window, id);
    // 60 Hz headless.
    assert!((16_000..17_400).contains(&f.refresh), "refresh {} µs", f.refresh);
    assert!(f.frames.len() >= 30, "{} frames in a second", f.frames.len());
    let mut sorted = f.frames.clone();
    sorted.sort_unstable();
    let median = sorted[sorted.len() / 2];
    assert!((12_000..40_000).contains(&median), "median frame {median} µs");
    // Each made: as many as shown, the client waiting for its frame callback.
    assert!(f.made.len() + 2 >= f.frames.len(), "{} made, {} shown", f.made.len(), f.frames.len());
    assert!(!f.inputs.is_empty(), "no input answered");
    assert!(f.inputs.iter().all(|&i| i < 200_000), "inputs {:?}", f.inputs);
    s.ask(Request::WatchFrames(None));
    std::thread::sleep(Duration::from_millis(200));
    while events.try_recv().is_ok() {}
    std::thread::sleep(Duration::from_millis(1300));
    let after = std::iter::from_fn(|| events.try_recv().ok()).filter(|e| matches!(e, Event::WindowFrames(_))).count();
    assert_eq!(after, 0, "told after it was let go");
}

// The switcher (crate::switcher), as niri's Alt+Tab.
const ALT: u32 = 56;
const TAB: u32 = 15;
const ESC: u32 = 1;

/// Each new window counted as used at once, so the order is known.
const AT_ONCE: &str = "[switcher]\ndebounce-ms = 0\n";

#[test]
fn alt_tab_goes_back_to_the_last_window_and_on_through_the_others() {
    let mut s = Stroma::start_config(AT_ONCE);
    let a = s.window();
    let b = s.window();
    let c = s.window();
    assert_eq!(s.focused(), Some(c));
    // A quick Alt+Tab: the last window.
    press(&s, &[ALT], TAB);
    assert_eq!(s.focused(), Some(b));
    press(&s, &[ALT], TAB);
    assert_eq!(s.focused(), Some(c), "and back again");
    // Tab twice with Alt held: the one before.
    s.key(ALT, true);
    press(&s, &[], TAB);
    press(&s, &[], TAB);
    assert_eq!(s.focused(), Some(c), "nothing focused while Alt is held");
    s.key(ALT, false);
    assert_eq!(s.focused(), Some(a));
    // Shift goes back: from a, the last of the order (b).
    press(&s, &[ALT, 42], TAB);
    assert_eq!(s.focused(), Some(b));
}

#[test]
fn escape_leaves_the_switcher_with_nothing_focused() {
    let mut s = Stroma::start_config(AT_ONCE);
    let _a = s.window();
    let b = s.window();
    s.key(ALT, true);
    press(&s, &[], TAB);
    press(&s, &[], ESC);
    s.key(ALT, false);
    assert_eq!(s.focused(), Some(b));
}

#[test]
fn the_switcher_shows_after_its_delay_and_rests_while_held() {
    let mut s = Stroma::start_config(AT_ONCE);
    let a = s.window();
    let _b = s.window();
    s.settle();
    let before = s.frames();
    s.key(ALT, true);
    press(&s, &[], TAB);
    std::thread::sleep(Duration::from_millis(400));
    s.settle();
    let shown = s.frames();
    assert!(shown > before, "drawn once its delay passed");
    // Open and still: nothing more drawn.
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(s.frames(), shown, "at rest while held");
    s.key(ALT, false);
    assert_eq!(s.focused(), Some(a));
}

#[test]
fn the_switchers_glass_grows_in_and_draws_back_out() {
    let mut s = Stroma::start_config(AT_ONCE);
    let a = s.window();
    let _b = s.window();
    s.settle();
    let before = s.frames();
    s.key(ALT, true);
    press(&s, &[], TAB);
    std::thread::sleep(Duration::from_millis(600));
    s.settle();
    let shown = s.frames();
    // Grown over frames, not drawn whole at once (Akusen, 2026-12-18).
    assert!(shown - before > 3, "grown over frames: {}", shown - before);
    s.key(ALT, false);
    assert_eq!(s.focused(), Some(a), "focused at once, as it leaves");
    std::thread::sleep(Duration::from_millis(600));
    s.settle();
    let gone = s.frames();
    assert!(gone - shown > 3, "drawn back over frames: {}", gone - shown);
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(s.frames(), gone, "at rest once gone");
}

/// While the switcher is shown the windows behind it go out of focus, as
/// behind a shell's open cell (Akusen, 2026-12-18), and come back sharp
/// once it has gone.
#[test]
fn the_switcher_softens_the_windows_behind_it() {
    let mut s = Stroma::start_config("[switcher]\ndebounce-ms = 0\nsoften = 8.0\n");
    let before: Vec<u64> = s.windows().iter().map(|w| w.id).collect();
    s.client(&["--stripes", "48"]);
    s.settle();
    let id = s.windows().iter().map(|w| w.id).find(|id| !before.contains(id)).unwrap();
    let _b = s.window();
    s.act(Action::FocusWindow(id));
    s.settle();
    // The largest step along a row near the window's top, clear of the
    // switcher's glass in the middle of the screen.
    let step = |s: &mut Stroma, name: &str| -> u32 {
        let place = s.windows().into_iter().find(|w| w.id == id).unwrap().place;
        let shot = s.dir.join(name);
        s.ask(Request::Screenshot(shot.to_string_lossy().into_owned()));
        let p = image::open(&shot).unwrap().to_rgb8();
        let y = (place[1] + place[3] * 0.08) as u32;
        let (from, to) = ((place[0] + place[2] * 0.3) as u32, (place[0] + place[2] * 0.7) as u32);
        let light = |x: u32| p.get_pixel(x, y).0.iter().map(|c| u32::from(*c)).sum::<u32>();
        (from..to).map(|x| light(x).abs_diff(light(x + 1))).max().unwrap()
    };
    let sharp = step(&mut s, "switcher-soften-before.png");
    assert!(sharp > 300, "soft before the switcher: a step of {sharp}");
    s.key(ALT, true);
    press(&s, &[], TAB);
    std::thread::sleep(Duration::from_millis(400));
    s.settle();
    let soft = step(&mut s, "switcher-soften-shown.png");
    assert!(soft < 120, "sharp behind the switcher: a step of {soft}");
    s.key(ALT, false);
    s.settle();
    let after = step(&mut s, "switcher-soften-after.png");
    assert!(after > 300, "still soft after the switcher: a step of {after}");
}

#[test]
fn a_window_passed_through_does_not_count_as_used() {
    let mut s = Stroma::start();
    let used = Duration::from_millis(1000);
    let _a = s.window();
    std::thread::sleep(used);
    let _b = s.window();
    std::thread::sleep(used);
    let c = s.window();
    std::thread::sleep(used);
    // c → b → a, b passed through quickly, a kept.
    press(&s, &[SUPER], LEFT);
    press(&s, &[SUPER], LEFT);
    std::thread::sleep(used);
    press(&s, &[ALT], TAB);
    assert_eq!(s.focused(), Some(c), "back to c, not to b passed through");
}

// Title bars (crate::bars).
const BAR_BUTTON: u32 = 0x110;
const TITLE_BARS: &str = "[window]\ntitle-bars = true\n";

/// The last line starting with `start` the client said within `within`.
fn last_said(c: &Client, start: &str, within: Duration) -> Option<String> {
    let until = Instant::now() + within;
    let mut last = None;
    while let Some(left) = until.checked_duration_since(Instant::now()) {
        match c.lines.recv_timeout(left) {
            Ok(l) if l.starts_with(start) => last = Some(l),
            Ok(_) => {}
            Err(_) => break,
        }
    }
    last
}

fn window_of(s: &Stroma, id: u64) -> Window {
    s.windows().into_iter().find(|w| w.id == id).expect("the window")
}

fn click_at(s: &Stroma, x: f64, y: f64) {
    s.input(Input::Motion { x, y });
    s.input(Input::Button { button: BAR_BUTTON, pressed: true });
    s.input(Input::Button { button: BAR_BUTTON, pressed: false });
}

#[test]
fn title_bars_are_off_unless_asked() {
    let mut s = Stroma::start();
    let c = s.client(&["--decorated"]);
    s.settle();
    let id = s.windows()[0].id;
    let w = window_of(&s, id);
    let said = last_said(&c, "configured ", Duration::from_millis(300)).unwrap_or(c.first.clone());
    assert_eq!(said, format!("configured {} {}", w.rect[2], w.rect[3]));
}

#[test]
fn a_title_bar_takes_the_top_of_the_frame_and_the_pointer_there() {
    let mut s = Stroma::start_config(TITLE_BARS);
    let c = s.client(&["--decorated"]);
    s.settle();
    let id = s.windows()[0].id;
    let w = window_of(&s, id);
    let said = last_said(&c, "configured ", Duration::from_millis(500)).unwrap_or(c.first.clone());
    assert_eq!(said, format!("configured {} {}", w.rect[2], w.rect[3] - 40.0));
    // Over the bar: the client is not told.
    s.input(Input::Motion { x: w.rect[0] + 200.0, y: w.rect[1] + 20.0 });
    assert!(last_said(&c, "entered", Duration::from_millis(300)).is_none(), "the bar is Stroma's");
    // Under it: the client, from its own top.
    s.input(Input::Motion { x: w.rect[0] + 200.0, y: w.rect[1] + 60.0 });
    let entered = last_said(&c, "entered", Duration::from_millis(500)).expect("the client entered");
    assert_eq!(entered, "entered 200 20");
}

#[test]
fn a_surface_over_a_title_bar_takes_its_press() {
    const BTN_LEFT: u32 = 272;
    let mut s = Stroma::start_config(TITLE_BARS);
    s.client(&["--decorated"]);
    s.settle();
    let id = s.windows()[0].id;
    // A shell's cell over the windows, across their bars (Akusen,
    // 2026-12-18: a Bioma cell's buttons there went to the bar).
    let cell = s.client(&["--bar", "200", "--zone", "0"]);
    s.settle();
    let w = window_of(&s, id);
    // Over the close button: the cell is pressed, the window stays.
    s.input(Input::Motion { x: w.rect[0] + w.rect[2] - 5.0 - 15.0, y: w.rect[1] + 20.0 });
    s.input(Input::Button { button: BTN_LEFT, pressed: true });
    s.input(Input::Button { button: BTN_LEFT, pressed: false });
    cell.wait_for("pressed", Duration::from_secs(5));
    s.settle();
    assert!(s.windows().iter().any(|w| w.id == id), "the window is not closed");
}

#[test]
fn a_window_drawing_its_own_decorations_gets_no_bar() {
    let mut s = Stroma::start_config(TITLE_BARS);
    let c = s.client(&[]);
    s.settle();
    let w = s.windows()[0].clone();
    let said = last_said(&c, "configured ", Duration::from_millis(300)).unwrap_or(c.first.clone());
    assert_eq!(said, format!("configured {} {}", w.rect[2], w.rect[3]));
}

#[test]
fn a_title_bars_buttons_fullscreen_and_close_their_window() {
    let mut s = Stroma::start_config(TITLE_BARS);
    s.client(&["--decorated"]);
    s.settle();
    let id = s.windows()[0].id;
    let w = window_of(&s, id);
    // Right to left: close at 5 from the edge, fullscreen beside it.
    let (right, y) = (w.rect[0] + w.rect[2] - 5.0, w.rect[1] + 20.0);
    click_at(&s, right - 15.0 - 34.0, y);
    s.settle();
    assert!(window_of(&s, id).fullscreen, "fullscreen");
    s.act(Action::ToggleFullscreen);
    s.settle();
    let w = window_of(&s, id);
    click_at(&s, w.rect[0] + w.rect[2] - 5.0 - 15.0, w.rect[1] + 20.0);
    let until = Instant::now() + Duration::from_secs(3);
    while s.windows().iter().any(|w| w.id == id) {
        assert!(Instant::now() < until, "closed");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_floating_window_is_moved_by_its_title_bar() {
    let mut s = Stroma::start_config(&format!("{TITLE_BARS}\n[[rule]]\napp-id = \"^stroma\\\\.test$\"\nfloating = true\n"));
    s.client(&["--decorated", "--size", "400", "300"]);
    s.settle();
    let w = s.windows()[0].clone();
    assert!(w.floating);
    let (x, y) = (w.rect[0] + 100.0, w.rect[1] + 20.0);
    s.input(Input::Motion { x, y });
    s.input(Input::Button { button: BAR_BUTTON, pressed: true });
    s.input(Input::Motion { x: x + 60.0, y: y + 40.0 });
    s.input(Input::Button { button: BAR_BUTTON, pressed: false });
    s.settle();
    let moved = window_of(&s, w.id);
    assert_eq!((moved.rect[0] - w.rect[0], moved.rect[1] - w.rect[1]), (60.0, 40.0));
}

/// A see-through window's title bar is frosted as the rest of it: cut to
/// the client's picture, the frost stopped under the bar, and the
/// wallpaper showed sharp and light through it (Akusen, 2026-12-18:
/// "sfondo troppo chiaro"). Over stripes, their edges are soft in the bar.
#[test]
fn a_see_through_windows_title_bar_is_frosted() {
    let mut s = Stroma::start_config(&format!("{TITLE_BARS}opacity-focused = 0.85\nopacity-unfocused = 0.85\n"));
    let _wall = s.client(&["--wallpaper", "--stripes", "96"]);
    s.settle();
    let before: Vec<u64> = s.windows().iter().map(|w| w.id).collect();
    s.client(&["--decorated"]);
    s.settle();
    let w = s.windows().into_iter().find(|w| !before.contains(&w.id)).unwrap();
    let shot = s.dir.join("bar-frost.png");
    s.ask(Request::Screenshot(shot.to_string_lossy().into_owned()));
    if let Ok(out) = std::env::var("STROMA_LOOK_OUT") {
        let _ = std::fs::copy(&shot, out);
    }
    let p = image::open(&shot).unwrap().to_rgb8();
    // In the bar, between the icon and the buttons.
    let y = (w.place[1] + 20.0) as u32;
    let (from, to) = ((w.place[0] + w.place[2] * 0.4) as u32, (w.place[0] + w.place[2] - 160.0) as u32);
    let light = |x: u32| p.get_pixel(x, y).0.iter().map(|c| u32::from(*c)).sum::<u32>();
    let step = (from..to).map(|x| light(x).abs_diff(light(x + 1))).max().unwrap();
    assert!(step < 60, "the stripes sharp through the bar: a step of {step}");
    // And the bar's own glass over them: dark, as the shell's background.
    let brightest = (from..to).map(light).max().unwrap();
    assert!(brightest < 3 * 140, "the bar lets the white stripes through: {brightest}");
}

/// How a title bar looks over a wallpaper, to be seen, not checked:
/// `STROMA_LOOK_WALL` the picture, `STROMA_LOOK_OUT` where the screenshot
/// goes (cargo test -- --ignored title_bar_look).
#[test]
#[ignore]
fn title_bar_look() {
    let wall = std::env::var("STROMA_LOOK_WALL").expect("STROMA_LOOK_WALL");
    let out = std::env::var("STROMA_LOOK_OUT").expect("STROMA_LOOK_OUT");
    let mut s = Stroma::start_config(&format!("[background]\nimage = \"{wall}\"\n{TITLE_BARS}opacity-focused = 0.85\nopacity-unfocused = 0.85\n"));
    s.client(&["--decorated"]);
    s.client(&["--decorated"]);
    s.settle();
    std::thread::sleep(Duration::from_millis(800));
    s.ask(Request::Screenshot(out));
}

/// How the switcher grows in and draws back, slowed twenty times, to be
/// seen, not checked: `STROMA_LOOK_OUT` a folder for the screenshots
/// (cargo test -- --ignored switcher_growing_look).
#[test]
#[ignore]
fn switcher_growing_look() {
    let wall = std::env::var("STROMA_LOOK_WALL").expect("STROMA_LOOK_WALL");
    let out = std::env::var("STROMA_LOOK_OUT").expect("STROMA_LOOK_OUT");
    let mut s = Stroma::start_config(&format!("[background]\nimage = \"{wall}\"\n[timing]\nspeed = 20.0\n[switcher]\nopen-delay-ms = 0\n"));
    s.client(&[]);
    s.client(&[]);
    s.client(&[]);
    // The windows' own opening, slowed too.
    std::thread::sleep(Duration::from_secs(9));
    s.key(ALT, true);
    press(&s, &[], TAB);
    for (i, ms) in [300u64, 700, 1300, 2000, 3500].iter().enumerate() {
        std::thread::sleep(Duration::from_millis(if i == 0 { *ms } else { ms - [300u64, 700, 1300, 2000, 3500][i - 1] }));
        s.ask(Request::Screenshot(format!("{out}/open-{ms}.png")));
    }
    std::thread::sleep(Duration::from_millis(2500));
    s.key(ALT, false);
    for (i, ms) in [400u64, 1300, 2200, 3000].iter().enumerate() {
        std::thread::sleep(Duration::from_millis(if i == 0 { *ms } else { ms - [400u64, 1300, 2200, 3000][i - 1] }));
        s.ask(Request::Screenshot(format!("{out}/close-{ms}.png")));
    }
}

/// A working window's spinner glyph shows Bioma's loader in its bar: the
/// segment travels, and frames are drawn while it does; a title without
/// one leaves the bar at rest.
#[test]
fn a_working_windows_bar_shows_the_loader() {
    let mut s = Stroma::start_config(TITLE_BARS);
    let c = s.client(&["--decorated", "--title-later", "\u{280b} Working"]);
    c.wait_for("retitled", Duration::from_secs(5));
    std::thread::sleep(Duration::from_millis(800));
    let before = s.frames();
    std::thread::sleep(Duration::from_millis(400));
    assert!(s.frames() > before + 5, "the loader still: {} → {}", before, s.frames());
    drop(c);
    drop(s);
    let mut s = Stroma::start_config(TITLE_BARS);
    let c = s.client(&["--decorated", "--title-later", "Resting"]);
    c.wait_for("retitled", Duration::from_secs(5));
    s.settle();
    std::thread::sleep(Duration::from_millis(500));
    let before = s.frames();
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(s.frames(), before, "a bar with nothing to say moved");
}

/// A fullscreen window has no bar until the pointer reaches the top edge:
/// then its bar comes down over it, the client left its whole size, and
/// its buttons work; away from it, the bar goes back up and the top is
/// the client's again.
#[test]
fn a_fullscreen_windows_bar_comes_down_from_the_top_edge() {
    let mut s = Stroma::start_config(TITLE_BARS);
    let c = s.client(&["--decorated"]);
    s.settle();
    let id = s.windows()[0].id;
    s.act(Action::ToggleFullscreen);
    s.settle();
    let w = window_of(&s, id);
    assert!(w.fullscreen);
    let said = last_said(&c, "configured ", Duration::from_millis(500)).unwrap_or(c.first.clone());
    assert_eq!(said, format!("configured {} {}", w.rect[2], w.rect[3]), "the client its whole screen");
    // Away from the edge, the top is the client's.
    s.input(Input::Motion { x: w.rect[0] + 200.0, y: w.rect[1] + 20.0 });
    assert!(last_said(&c, "entered", Duration::from_millis(500)).is_some(), "the client under the pointer");
    // At the edge, the bar's: the client is not told of the pointer there.
    s.input(Input::Motion { x: w.rect[0] + 200.0, y: w.rect[1] });
    s.input(Input::Motion { x: w.rect[0] + 210.0, y: w.rect[1] + 20.0 });
    s.settle();
    // Its client was not asked another size.
    assert!(last_said(&c, "configured ", Duration::from_millis(300)).is_none(), "the client resized under the bar");
    // Down the screen, the bar goes back up and the client has the pointer
    // again (entered: the bar had taken it); a click at the top is its.
    s.input(Input::Motion { x: w.rect[0] + 200.0, y: w.rect[1] + 300.0 });
    assert!(last_said(&c, "entered", Duration::from_millis(500)).is_some(), "the bar never took the pointer");
    s.settle();
    click_at(&s, w.rect[0] + w.rect[2] - 5.0 - 15.0, w.rect[1] + 20.0);
    s.settle();
    assert!(s.windows().iter().any(|w| w.id == id), "a hidden bar's close button closed the window");
    // Brought down again, its close button closes it.
    s.input(Input::Motion { x: w.rect[0] + w.rect[2] - 20.0, y: w.rect[1] });
    s.settle();
    click_at(&s, w.rect[0] + w.rect[2] - 5.0 - 15.0, w.rect[1] + 20.0);
    let until = Instant::now() + Duration::from_secs(3);
    while s.windows().iter().any(|w| w.id == id) {
        assert!(Instant::now() < until, "closed from the bar brought down");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The switcher's title pill leads with the chosen program's icon: drawn
/// in a scene made anew each frame, it was never decoded in time to show
/// (Akusen, 2026-12-18).
#[test]
fn the_switchers_title_shows_the_programs_icon() {
    let data = std::env::temp_dir().join(format!("stroma-test-switch-icons-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    std::fs::create_dir_all(data.join("applications")).unwrap();
    let icon = data.join("green.svg");
    std::fs::write(&icon, r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16" fill="#00ff00"/></svg>"##).unwrap();
    std::fs::write(data.join("applications/stroma.icon.desktop"), format!("[Desktop Entry]\nType=Application\nName=Icon\nIcon={}\n", icon.display())).unwrap();
    let dirs = std::ffi::OsString::from(format!("{}:/usr/local/share:/usr/share", data.display()));
    CONFIG.with(|c| *c.borrow_mut() = Some(AT_ONCE.to_owned()));
    let mut s = Stroma::start_with(&[("XDG_DATA_DIRS", dirs.as_os_str()), ("XDG_DATA_HOME", data.as_os_str())]);
    s.client(&["--app-id", "stroma.icon", "--colour", "4080c0"]);
    s.client(&["--app-id", "stroma.icon", "--colour", "c06040"]);
    s.settle();
    s.key(ALT, true);
    press(&s, &[], TAB);
    std::thread::sleep(Duration::from_millis(700));
    s.settle();
    let shot = s.dir.join("switcher.png");
    s.ask(Request::Screenshot(shot.to_string_lossy().into_owned()));
    s.key(ALT, false);
    if let Ok(out) = std::env::var("STROMA_LOOK_OUT") {
        let _ = std::fs::copy(&shot, out);
    }
    let img = image::open(&shot).unwrap().to_rgba8();
    let green = img.pixels().filter(|p| p.0[1] > 200 && p.0[0] < 60 && p.0[2] < 60).count();
    assert!(green >= 100, "no icon in the switcher's title: {green} green pixels");
    let _ = std::fs::remove_dir_all(&data);
}

/// An X11 Vulkan program with no vsync (a Proton game's), faster than the
/// monitor: Xwayland hands Stroma each of its pictures, so `made` counts
/// what it makes (as MangoHud does) and `frames` what is shown (Akusen
/// 2026-12-21: 132 made, 99 shown). PRESENT_MODE=1 tries mailbox.
#[test]
#[ignore = "needs vkcube and a GPU"]
fn an_unsynced_x11_program_makes_more_pictures_than_are_shown() {
    let Some((mut s, display)) = Stroma::start_x11() else { return };
    let events = s.events();
    let mode = std::env::var("PRESENT_MODE").unwrap_or_else(|_| "0".into());
    let mut child = Command::new("vkcube")
        .args(["--present_mode", &mode])
        .env_clear()
        .env("DISPLAY", &display)
        .env("HOME", std::env::var("HOME").unwrap())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("vkcube");
    let until = Instant::now() + Duration::from_secs(10);
    let id = loop {
        if let Some(w) = s.windows().first() {
            break w.id;
        }
        assert!(Instant::now() < until, "no window: {}", s.log());
        std::thread::sleep(Duration::from_millis(50));
    };
    s.ask(Request::WatchFrames(Some(id)));
    let mut told: Vec<stroma_ipc::WindowFrames> = Vec::new();
    let until = Instant::now() + Duration::from_secs(5);
    while Instant::now() < until {
        while let Ok(e) = events.try_recv() {
            if let Event::WindowFrames(f) = e {
                told.push(f);
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    for f in &told {
        let rate = |v: &[u32]| if v.is_empty() { 0.0 } else { 1e6 * v.len() as f64 / v.iter().map(|x| f64::from(*x)).sum::<f64>() };
        let min = f.made.iter().min().copied().unwrap_or(0);
        println!("made {:4} ({:7.1}/s, shortest {min} µs)  shown {:4} ({:6.1}/s)  refresh {} µs", f.made.len(), rate(&f.made), f.frames.len(), rate(&f.frames), f.refresh);
    }
    let f = told.get(1).expect("two seconds told");
    assert!(f.made.len() > 2 * f.frames.len(), "{} made, {} shown", f.made.len(), f.frames.len());
}

/// A program that ends without taking its inhibitor back (killed, crashed)
/// holds the session no longer: the monitors power off as before.
#[test]
fn an_idle_inhibitor_ends_with_its_program() {
    let mut s = Stroma::start();
    let watcher = s.client(&["--idle", "500"]);
    watcher.wait_for("idle", Duration::from_secs(5));
    let _player = s.client(&["--inhibit", "1"]);
    watcher.wait_for("active", Duration::from_secs(5));
    std::thread::sleep(Duration::from_millis(1500));
    assert!(!watcher.said("idle"), "idle while a program inhibits");
    let mut player = s.clients.pop().unwrap();
    player.kill().unwrap();
    player.wait().unwrap();
    watcher.wait_for("idle", Duration::from_secs(5));
}

/// Two inhibitors on one surface, one taken back: the other still holds.
#[test]
fn an_idle_inhibitor_left_on_a_surface_still_holds() {
    let mut s = Stroma::start();
    let _player = s.client(&["--inhibit", "2", "--release", "1"]);
    let watcher = s.client(&["--idle", "500"]);
    std::thread::sleep(Duration::from_millis(2000));
    assert!(!watcher.said("idle"), "idle while an inhibitor is left");
}

/// A fatal signal leaves a report, named and readable, with no window's
/// title in it; `stroma crash` prints it. A session asked to end leaves none.
#[test]
fn a_crash_leaves_a_report() {
    let mut s = Stroma::start();
    let _c = s.client(&[]);
    s.settle();
    let pid = s.child.id() as i32;
    // One byte: no core dump in the machine's journal for a crash made on
    // purpose (a limit of 0 does not stop a handler that is a program).
    let none = libc::rlimit { rlim_cur: 1, rlim_max: 1 };
    // SAFETY: a limit of, and a signal to, our own child.
    unsafe {
        libc::prlimit(pid, libc::RLIMIT_CORE, &none, std::ptr::null_mut());
        libc::kill(pid, libc::SIGSEGV);
    }
    use std::os::unix::process::ExitStatusExt;
    assert_eq!(s.child.wait().unwrap().signal(), Some(libc::SIGSEGV));
    let printed = || {
        let out = Command::new(env!("CARGO_BIN_EXE_stroma")).arg("crash").env_clear().env("HOME", &s.dir).output().unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    // Finished by a process of its own; a debug build's names take it a while.
    let until = Instant::now() + Duration::from_secs(30);
    let mut report = printed();
    while !report.contains("== Backtrace") && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
        report = printed();
    }
    for wanted in ["program     stroma ", "SIGSEGV", "stroma::run", "screens     headless"] {
        assert!(report.contains(wanted), "no {wanted:?} in\n{report}");
    }
    assert!(!report.contains("Stroma test client"), "{report}");

    // The next one's turn.
    drop(s);
    let mut s = Stroma::start();
    // SAFETY: a signal to our own child.
    unsafe { libc::kill(s.child.id() as i32, libc::SIGTERM) };
    assert!(s.child.wait().unwrap().success());
    assert_eq!(std::fs::read_dir(s.dir.join(".local/state/genoma/crashes")).unwrap().count(), 0);
}

const VIDEO: [u8; 3] = [0x40, 0x60, 0xc0];

/// A video put aside: pinned by its title, in the corner, the focus left
/// where it was; still while the rooms go under it, over a fullscreen
/// window and the scratchpad, gone while the overview is open.
#[test]
fn a_picture_in_picture_stays_over_every_room() {
    let mut s = Stroma::start_with(&[("STROMA_SLOW", std::ffi::OsStr::new("6"))]);
    s.client(&["--app-id", "org.test.Browser", "--colour", "c06040"]);
    s.settle();
    let browser = s.focused().unwrap();
    s.client(&["--app-id", "org.test.Browser", "--colour", "4060c0", "--title-later", "Picture-in-Picture"]).wait_for("retitled", Duration::from_secs(5));
    s.settle();
    let video = s.windows().into_iter().find(|w| w.id != browser).unwrap();
    assert!(video.pinned && video.floating, "{video:?}");
    let p = video.place;
    assert_eq!((p[0] + p[2], p[1] + p[3]), (1920.0 - 12.0, 1080.0 - 12.0), "in the corner: {p:?}");
    assert_eq!(s.focused(), Some(browser), "the keys stay the browser's");
    let (x, y) = (p[0] + p[2] / 2.0, p[1] + p[3] / 2.0);
    assert_eq!(s.pixel(x, y), VIDEO);
    let rooms = |s: &Stroma| s.monitors()[0].rooms.len();
    let had = rooms(&s);
    s.act(Action::SwitchRoom(1));
    for _ in 0..4 {
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(s.pixel(x, y), VIDEO, "still as the room goes");
        assert_eq!(s.pixel(p[0] + 3.0 + 20.0, p[1] + 40.0), VIDEO);
    }
    s.settle();
    assert_eq!(s.pixel(x, y), VIDEO);
    assert_eq!(rooms(&s), had, "it makes no room full");
    s.act(Action::SwitchRoom(-1));
    s.act(Action::FocusWindow(browser));
    s.act(Action::ToggleFullscreen);
    s.settle();
    assert!(window_of(&s, browser).fullscreen);
    assert_eq!(s.pixel(300.0, 300.0), [0xc0, 0x60, 0x40]);
    assert_eq!(s.pixel(x, y), VIDEO, "over a fullscreen window");
    // A press on it is its own.
    click_at(&s, x, y);
    s.settle();
    assert_eq!(s.focused(), Some(video.id));
    s.act(Action::FocusWindow(browser));
    s.act(Action::ToggleFullscreen);
    s.act(Action::ToggleScratchpad);
    s.act(Action::CycleScratchpadSize);
    s.act(Action::CycleScratchpadSize);
    s.act(Action::CycleScratchpadSize);
    s.settle();
    assert_eq!(s.pixel(x, y), VIDEO, "over the scratchpad, the whole screen's");
    s.act(Action::ToggleScratchpad);
    s.act(Action::ToggleOverview);
    s.settle();
    assert_ne!(s.pixel(x, y), VIDEO, "not over the map");
    s.act(Action::ToggleOverview);
    s.settle();
    assert_eq!(s.pixel(x, y), VIDEO);
    let r = rest(&s);
    assert_eq!((r.frames, r.wakeups), (0, 0), "{r:?}");
}

/// A pinned window under a fullscreen one's screen still draws: the frames
/// it asks for come, and what it draws is seen.
#[test]
fn a_pinned_window_draws_over_a_fullscreen_one() {
    let mut s = Stroma::start_config("[[rule]]\napp-id = \"Video\"\npinned = true\nsize = [480, 270]\n");
    s.client(&["--fullscreen"]);
    s.settle();
    s.stats();
    let c = s.client(&["--app-id", "org.test.Video", "--animate", "1"]);
    let drawn: u64 = c.wait_for("animated", Duration::from_secs(10))["animated ".len()..].parse().unwrap();
    assert!(drawn > 50, "{drawn} frames in a second");
    let r = s.stats();
    assert!(r.frames > 50, "each seen: {r:?}");
    let w = s.windows().into_iter().find(|w| w.pinned).unwrap();
    assert_eq!((w.place[2], w.place[3]), (480.0, 270.0));
}

/// Any window pinned by the key: small, in the corner, whole; moved by Mod
/// and the pointer, onto another monitor too; tiled again by the key.
#[test]
fn a_window_is_pinned_by_the_key_moved_and_let_go() {
    CONFIG.with(|c| *c.borrow_mut() = Some("[window]\nopacity-focused = 1.0\nopacity-unfocused = 0.5\n".into()));
    let mut s = Stroma::start_heads("1920x1080+1280x720");
    s.input(Input::Motion { x: 400.0, y: 400.0 });
    let a = s.coloured("c06040");
    let v = s.coloured("4060c0");
    assert_eq!(s.focused(), Some(v));
    const O: u32 = 24;
    press(&s, &[SUPER, 42], O);
    s.settle();
    let w = window_of(&s, v);
    assert!(w.pinned, "{w:?}");
    assert_eq!((w.place[2], w.place[3]), (576.0, 324.0));
    assert_eq!(s.focused(), Some(a), "the keys go to the room's");
    assert_eq!(s.pixel_of("STROMA-1", w.place[0] + 288.0, w.place[1] + 160.0), VIDEO, "whole, unfocused");
    // Moved within its screen.
    let (x, y) = (w.place[0] + 100.0, w.place[1] + 100.0);
    s.input(Input::Motion { x, y });
    s.key(SUPER, true);
    s.input(Input::Button { button: 272, pressed: true });
    s.input(Input::Motion { x: x - 300.0, y: y - 200.0 });
    s.settle();
    assert_eq!((s.place(v)[0], s.place(v)[1]), (w.place[0] - 300.0, w.place[1] - 200.0));
    // And onto the other.
    s.input(Input::Motion { x: 1920.0 + 300.0, y: 300.0 });
    s.input(Input::Button { button: 272, pressed: false });
    s.key(SUPER, false);
    s.settle();
    let there = window_of(&s, v);
    assert!(there.pinned);
    assert_eq!((there.place[0], there.place[1]), (200.0, 200.0), "held where it was taken");
    assert_eq!(s.pixel_of("STROMA-2", 500.0, 400.0), VIDEO);
    s.act(Action::SwitchRoom(1));
    s.settle();
    assert_eq!(s.pixel_of("STROMA-2", 500.0, 400.0), VIDEO, "in that one's next room");
    // Let go: tiled, in the room shown there.
    s.act(Action::FocusWindow(v));
    s.act(Action::TogglePinned);
    s.settle();
    let w = window_of(&s, v);
    assert!(!w.pinned && !w.floating, "{w:?}");
    assert_eq!(s.monitor_of(v), "STROMA-2");
}

/// Its client drawing it at another size (a video of another shape), it
/// stays in its corner; a rule that says no leaves a video a window.
#[test]
fn a_rule_keeps_a_video_a_window() {
    let mut s = Stroma::start_config("[[rule]]\ntitle = \"Picture\"\npinned = false\n");
    s.client(&["--app-id", "org.test.Browser"]);
    s.settle();
    s.client(&["--app-id", "org.test.Browser", "--title-later", "Picture in picture"]).wait_for("retitled", Duration::from_secs(5));
    s.settle();
    assert!(s.windows().iter().all(|w| !w.pinned && !w.floating), "{:?}", s.windows());
}

// Swallowing (crate::swallow).

const TERMINAL: [u8; 3] = [0x20, 0x40, 0x20];
const FILM: [u8; 3] = [0x40, 0x60, 0xc0];

/// A terminal a rule names, in the middle of two other windows, and the
/// file whose lines it runs.
fn terminal(rules: &str) -> (Stroma, u64, std::path::PathBuf) {
    let mut s = Stroma::start_config(&format!("[[rule]]\napp-id = \"^term$\"\nswallow = true\n{rules}"));
    let runs = s.dir.join("runs");
    std::fs::write(&runs, "").unwrap();
    s.coloured("c06040");
    s.client(&["--app-id", "term", "--colour", "204020", "--runs", runs.to_str().unwrap()]);
    s.settle();
    let t = s.focused().unwrap();
    s.coloured("806080");
    s.act(Action::FocusWindow(t));
    s.settle();
    (s, t, runs)
}

/// A line for the terminal to run: the window it opens.
fn runs(s: &Stroma, file: &std::path::Path, line: &str) -> u64 {
    use std::io::Write as _;
    let had: Vec<u64> = s.windows().iter().map(|w| w.id).collect();
    writeln!(std::fs::OpenOptions::new().append(true).open(file).unwrap(), "{line}").unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(w) = s.windows().iter().find(|w| !had.contains(&w.id)) {
            s.settle();
            return w.id;
        }
        assert!(Instant::now() < end, "nothing opened: {}", s.log());
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn middle_of(s: &Stroma, id: u64) -> [u8; 3] {
    let p = s.place(id);
    s.pixel(p[0] + p[2] / 2.0, p[1] + p[3] / 2.0)
}

fn listed(s: &Stroma) -> Vec<u64> {
    s.windows().iter().map(|w| w.id).collect()
}

/// A program started from a terminal takes its place, and gives it back as
/// it closes, wherever it has gone meanwhile; the terminal asked for
/// meanwhile is the program.
#[test]
fn a_program_takes_its_terminals_place_and_gives_it_back() {
    let (s, t, file) = terminal("");
    let (before, n) = (s.place(t), s.windows().len());
    let film = runs(&s, &file, "--app-id film --colour 4060c0");
    assert_eq!(s.windows().len(), n, "in the terminal's place: {}", s.log());
    assert!(!listed(&s).contains(&t));
    assert_eq!(s.place(film), before);
    assert_eq!(s.focused(), Some(film));
    assert_eq!(middle_of(&s, film), FILM);
    s.act(Action::FocusWindow(t));
    assert_eq!(s.focused(), Some(film));
    // Moved: the terminal is back where it went.
    s.act(Action::MoveColumn(1));
    s.settle();
    let moved = s.windows().iter().find(|w| w.id == film).unwrap().column;
    assert_eq!(moved, 3);
    s.act(Action::CloseWindow(Some(film)));
    s.settle();
    let back = window_of(&s, t);
    assert_eq!((back.column, back.focused), (3, true), "{back:?}");
    assert_eq!(s.windows().len(), n);
    assert_eq!(middle_of(&s, t), TERMINAL);
    // Floating when it closes: the terminal is a tile again.
    let film = runs(&s, &file, "--app-id film --colour 4060c0");
    s.act(Action::ToggleFloating);
    s.settle();
    s.act(Action::CloseWindow(Some(film)));
    s.settle();
    assert!(!window_of(&s, t).floating);
    assert_eq!(middle_of(&s, t), TERMINAL);
    // Fullscreen too.
    let film = runs(&s, &file, "--app-id film --colour 4060c0");
    s.act(Action::ToggleFullscreen);
    s.settle();
    assert!(window_of(&s, film).fullscreen);
    s.act(Action::CloseWindow(Some(film)));
    s.settle();
    let back = window_of(&s, t);
    assert!(!back.fullscreen && back.place[2] < 1920.0, "{back:?}");
    assert_eq!(middle_of(&s, t), TERMINAL);
}

/// What opens beside a terminal: a program a rule refuses, one that floats,
/// one not started from it, one that let go of it; and by `toggle-swallow`,
/// both ways.
#[test]
fn a_program_that_is_not_the_terminals_opens_beside_it() {
    let (mut s, t, file) = terminal("[[rule]]\napp-id = \"^apart$\"\nswallow = false\n");
    for line in ["--app-id apart", "--app-id small --fixed 300 200"] {
        let w = runs(&s, &file, line);
        assert!(listed(&s).contains(&t), "{line}: {}", s.log());
        s.act(Action::CloseWindow(Some(w)));
        s.act(Action::FocusWindow(t));
        s.settle();
    }
    s.client(&["--app-id", "film"]);
    s.settle();
    assert!(listed(&s).contains(&t), "not its own");
    s.act(Action::FocusWindow(t));
    let film = runs(&s, &file, "--app-id film --colour 4060c0");
    assert!(!listed(&s).contains(&t));
    s.act(Action::ToggleSwallow);
    s.settle();
    assert!(listed(&s).contains(&t) && s.focused() == Some(film));
    assert_eq!((middle_of(&s, t), middle_of(&s, film)), (TERMINAL, FILM));
    s.act(Action::ToggleSwallow);
    s.settle();
    assert!(!listed(&s).contains(&t) && s.focused() == Some(film), "{}", s.log());
    assert_eq!(middle_of(&s, film), FILM);
    // The terminal gone while out of sight: the program stays, and leaves
    // nothing as it closes.
    let n = s.windows().len();
    s.act(Action::CloseWindow(Some(t)));
    s.settle();
    assert_eq!(s.windows().len(), n);
    s.act(Action::CloseWindow(Some(film)));
    s.settle();
    assert_eq!(s.windows().len(), n - 1);
}

/// A terminal that is a tab: its program is that tab, shown or not when it
/// closes.
#[test]
fn a_terminal_in_a_group_is_swallowed_in_its_tab() {
    let (s, t, file) = terminal("");
    s.act(Action::GroupWith(-1));
    s.settle();
    let n = s.windows().len();
    for hidden in [false, true] {
        let film = runs_in_place(&s, &file, t);
        assert_eq!(s.windows().len(), n);
        if hidden {
            s.act(Action::Tab(1));
            s.settle();
            assert!(!listed(&s).contains(&film));
        }
        s.act(Action::CloseWindow(Some(film)));
        s.settle();
        if hidden {
            assert!(!listed(&s).contains(&t), "still the tab not shown");
            s.act(Action::Tab(1));
            s.settle();
        }
        assert_eq!(s.focused(), Some(t));
        assert_eq!(s.windows().len(), n);
        assert_eq!(middle_of(&s, t), TERMINAL);
    }
}

fn runs_in_place(s: &Stroma, file: &std::path::Path, terminal: u64) -> u64 {
    s.act(Action::FocusWindow(terminal));
    let film = runs(s, file, "--app-id film --colour 4060c0");
    assert!(!listed(s).contains(&terminal), "{}", s.log());
    film
}

// Tabs pulled off a browser's strip (crate::tearoff).

/// A browser beside another window, a tab pulled down off its strip: the
/// test, the browser, its client, and where its window is.
fn browser(args: &[&str], rules: &str) -> (Stroma, u64, Client, [f64; 4]) {
    let mut s = Stroma::start_config(&format!("[gestures]\n[input]\nfocus-follows-mouse = true\n{rules}"));
    s.coloured("c06040");
    let c = s.client(&[&["--app-id", "browser", "--colour", "4060c0"], args].concat());
    s.settle();
    let b = s.focused().unwrap();
    let p = s.place(b);
    s.input(Input::Motion { x: p[0] + 100.0, y: p[1] + 10.0 });
    s.settle();
    s.input(Input::Button { button: 272, pressed: true });
    c.wait_for("dragging", Duration::from_secs(5));
    (s, b, c, p)
}

fn drag_to(s: &Stroma, from: (f64, f64), to: (f64, f64)) {
    for i in 1..=8 {
        let f = f64::from(i) / 8.0;
        s.input(Input::Motion { x: from.0 + (to.0 - from.0) * f, y: from.1 + (to.1 - from.1) * f });
        std::thread::sleep(Duration::from_millis(15));
    }
}

const TORN: [u8; 3] = [0x90, 0x90, 0x90];

/// The tab is a window under the pointer as soon as it is off the strip,
/// the others still; back over the strip it is the browser's again; let go
/// over the desktop it is a tile of its own, and its client is told it was
/// dropped before it is told nothing took it.
#[test]
fn a_tab_pulled_off_a_browser_is_a_window_where_it_is_let_go() {
    let (s, b, c, p) = browser(&["--tabs"], "");
    let n = s.windows().len();
    let strip = (p[0] + 100.0, p[1] + 10.0);
    let page = (p[0] + p[2] / 2.0, p[1] + p[3] / 2.0);
    drag_to(&s, strip, page);
    c.wait_for("torn", Duration::from_secs(5));
    s.settle();
    assert_eq!(s.place(b), p, "the browser stays where it is\n{:#?}\n{}", s.windows(), s.log());
    // Drawn small and see-through under the pointer: neither the page's
    // colour nor its own.
    let there = s.pixel(page.0 + 10.0, page.1 + 20.0);
    assert!(there != VIDEO && there[0] > 0x40, "{there:?}");
    // Back in the strip.
    drag_to(&s, page, strip);
    c.wait_for("docked", Duration::from_secs(5));
    s.settle();
    assert_eq!((s.windows().len(), s.place(b)), (n, p), "{}", s.log());
    assert_eq!(s.pixel(page.0, page.1), VIDEO);
    // Out again, and let go over the page: beside the browser.
    drag_to(&s, strip, page);
    c.wait_for("torn", Duration::from_secs(5));
    s.settle();
    s.input(Input::Button { button: 272, pressed: false });
    c.wait_for("drag dropped", Duration::from_secs(5));
    c.wait_for("drag cancelled", Duration::from_secs(5));
    s.settle();
    let w = s.windows();
    assert_eq!(w.len(), n + 1, "{}", s.log());
    let torn = w.iter().find(|w| w.title.as_deref() == Some("Stroma test child")).unwrap();
    assert!(!torn.floating && torn.focused && torn.column > 0, "{torn:?}");
    assert_eq!(s.pixel(torn.rect[0] + torn.rect[2] / 2.0, torn.rect[1] + torn.rect[3] / 2.0), TORN);
    // Nothing left of the drag: the pointer is the windows' again.
    s.input(Input::Motion { x: torn.rect[0] + 60.0, y: torn.rect[1] + 60.0 });
    s.settle();
    let r = rest(&s);
    assert_eq!((r.frames, r.wakeups), (0, 0), "{r:?}");
}

/// Escape: the client is told the drag was cancelled and no more, and with
/// its window gone everything is as before.
#[test]
fn escape_gives_a_pulled_tab_back() {
    let (s, b, c, p) = browser(&["--tabs"], "");
    drag_to(&s, (p[0] + 100.0, p[1] + 10.0), (p[0] + 200.0, p[1] + 300.0));
    c.wait_for("torn", Duration::from_secs(5));
    s.settle();
    s.key(1, true);
    s.key(1, false);
    s.settle();
    let said = c.wait_for("drag ", Duration::from_secs(5));
    assert_eq!(said, "drag cancelled");
    s.input(Input::Button { button: 272, pressed: false });
    s.settle();
    assert_eq!(s.place(b)[2], p[2]);
}

/// A rule that floats the browser's windows: the tab floats where it is let
/// go, held where its client said.
#[test]
fn a_tab_of_a_floating_browser_floats_where_it_is_let_go() {
    let (s, _, c, p) = browser(&["--tabs", "--fixed", "600", "400"], "[[rule]]\ntitle = \"^Stroma test child$\"\nfloating = true\n");
    let to = (p[0] + 300.0, p[1] + 250.0);
    drag_to(&s, (p[0] + 100.0, p[1] + 10.0), to);
    c.wait_for("torn", Duration::from_secs(5));
    s.settle();
    let to2 = (to.0 + 150.0, to.1 + 80.0);
    drag_to(&s, to, to2);
    s.input(Input::Button { button: 272, pressed: false });
    s.settle();
    let w = s.windows().into_iter().find(|w| w.title.as_deref() == Some("Stroma test child")).unwrap();
    assert!(w.floating);
    assert!((w.rect[0] - (to2.0 - 100.0)).abs() < 2.0 && (w.rect[1] - (to2.1 - 10.0)).abs() < 2.0, "{w:?} {to2:?}");
}

/// A browser of one tab: its window itself is carried, and lands as one
/// moved by hand.
#[test]
fn a_window_of_one_tab_is_carried_whole() {
    let (s, b, c, p) = browser(&["--one-tab"], "");
    let before = window_of(&s, b).column;
    let other = s.windows().into_iter().find(|w| w.id != b).unwrap().rect;
    drag_to(&s, (p[0] + 100.0, p[1] + 10.0), (other[0] + 20.0, other[1] + 300.0));
    s.settle();
    s.input(Input::Button { button: 272, pressed: false });
    c.wait_for("drag dropped", Duration::from_secs(5));
    s.settle();
    let now = window_of(&s, b);
    assert!(now.column != before && !now.floating, "{before} {now:?} {}", s.log());
    assert_eq!(s.windows().len(), 2);
}
