//! Permissions (plan, phase 3; Akusen, 2026-12-08): a program asks before
//! it copies the screen (`capture`: wlr-screencopy, as grim) or types and
//! moves the pointer as a device would (`input`: virtual keyboards and
//! pointers, as wtype, wayvnc, lan-mouse). The shell and everything it
//! starts never ask (its screenshots, its recordings): Bioma, and whatever
//! `[permissions] shell` names, for any other shell; `[permissions]` says it
//! ahead for any program, and ALWAYS is kept by path in `allowed.toml`.
//!
//! A question is open from a program's first try until it is answered or the
//! program ends. Meanwhile what it asked waits: a capture's frame is not
//! offered its buffer yet, input is kept (up to [`HELD`]) and goes in once
//! allowed. The shell is told the open questions on the event stream, says it
//! shows one (`showing-permission`), and answers (`answer-permission`); an
//! answer is taken only from a process under the shell's, so a program
//! cannot answer its own question over the socket. A question the shell has
//! not shown within [`SHELL_WAIT`] Stroma draws itself, on the focused
//! monitor: Return allows it once, Escape denies, and its three buttons.
//!
//! A guard against a program doing it unnoticed, not a sandbox: a program of
//! the same user can still write the configuration. X11 programs do it
//! inside Xwayland and are not asked; the ScreenCast portal has its picker,
//! which is the asking.

use std::{
    collections::HashMap,
    path::PathBuf,
    time::{Duration, Instant},
};

use genoma_render::DrawList;
use genoma_scene::{Kind, Prop, Role, Scene, Value};
use smithay::{
    backend::input::InputEvent,
    reexports::{
        wayland_protocols_wlr::screencopy::v1::server::zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1,
        wayland_server::{Client, DisplayHandle, backend::ClientId},
    },
    wayland::virtual_keyboard::VirtualKeyboardBackend,
};
use stroma_config::{Allowed, Policy};
use stroma_ipc::{Input, PermissionAnswer, PermissionAsk, Power};

use crate::App;

/// How long the shell has to say it shows a question before Stroma draws
/// its own.
pub const SHELL_WAIT: Duration = Duration::from_millis(1000);
/// Input kept from a program while it waits for an answer; past it, the
/// oldest goes.
const HELD: usize = 4096;
/// After ALLOW, how long a capture waits for the dialog to have left the
/// screen, so it is not in the picture.
const CAPTURE_AFTER: Duration = Duration::from_millis(400);

/// What a program asked while its question was open.
pub enum Held {
    Frame(ZwlrScreencopyFrameV1),
    Input(Input),
    Key(InputEvent<VirtualKeyboardBackend>),
    /// What follows the answer (a portal's Start): told whether it was yes.
    Then(Box<dyn FnOnce(&mut App, bool)>),
}

/// Who asks: a program connected to Stroma, or one through the portal (the
/// RemoteDesktop portal's session), known by its app id.
pub enum Who {
    Client(Client),
    Portal { session: String },
}

pub struct Ask {
    pub id: u64,
    pub power: Power,
    who: Who,
    pub pid: i32,
    pub path: String,
    opened: Instant,
    /// The shell said it shows it.
    shown: bool,
    held: Vec<Held>,
}

impl Ask {
    /// Still to be answered: its program runs (its portal session is
    /// open), or it ended having typed or moved something that still waits
    /// (wtype ends once it has typed).
    fn open(&self, dh: &DisplayHandle, sessions: &HashMap<String, crate::casting::Session>) -> bool {
        let alive = match &self.who {
            Who::Client(c) => c.get_credentials(dh).is_ok(),
            Who::Portal { session } => sessions.contains_key(session),
        };
        alive || self.held.iter().any(|h| matches!(h, Held::Input(_) | Held::Key(_)))
    }

    /// Its name: the file name of what it runs, or the last word of its
    /// app id (`com.rustdesk.RustDesk`: RustDesk).
    pub fn program(&self) -> String {
        match &self.who {
            Who::Client(_) => self.path.rsplit('/').next().unwrap_or(&self.path).to_owned(),
            Who::Portal { .. } if self.path == PORTAL => "A program".to_owned(),
            Who::Portal { .. } => self.path.rsplit('.').next().unwrap_or(&self.path).to_owned(),
        }
    }

    fn client_id(&self) -> Option<ClientId> {
        match &self.who {
            Who::Client(c) => Some(c.id()),
            Who::Portal { .. } => None,
        }
    }
}

/// What a portal program without an app id is called: answered once at a
/// time, never for good (ALWAYS would let every such program through).
const PORTAL: &str = "xdg-desktop-portal";

/// What a program is answered now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum May {
    Yes,
    No,
    /// Asked, not answered yet: what it asked is held (`hold`).
    Wait(u64),
}

#[derive(Default)]
pub struct Permissions {
    /// Said for a program while it runs, by its connection.
    said: HashMap<(ClientId, Power), bool>,
    pub asks: Vec<Ask>,
    next: u64,
    /// The question Stroma draws itself, the shell having shown none.
    pub own: Option<u64>,
    /// Its button under the pointer.
    hovered: Option<usize>,
    /// `allowed.toml`, and when it was last read as it was then: read
    /// again once it changes (the shell's settings take a line out).
    allowed: Option<(PathBuf, Allowed, Option<std::time::SystemTime>)>,
}

/// The program a process runs, by its path.
fn exe(pid: i32) -> String {
    std::fs::read_link(format!("/proc/{pid}/exe")).map_or_else(|_| format!("process {pid}"), |p| p.to_string_lossy().into_owned())
}

/// Whether a process is the shell's or under it: Bioma runs as `bioma`
/// (scripts/genoma, `exec -a`) on Genoma's runtime; another shell is one of
/// `named` (`[permissions] shell`), by the name or the path of what it
/// runs, or the name it runs as.
pub fn under_shell(pid: i32, named: &[String]) -> bool {
    let mut p = pid;
    for _ in 0..64 {
        if p <= 1 {
            return false;
        }
        let argv0 = std::fs::read(format!("/proc/{p}/cmdline")).ok().and_then(|c| c.split(|b| *b == 0).next().map(|a| String::from_utf8_lossy(a).into_owned()));
        let runs = exe(p);
        let called = argv0.as_deref().map(|a| a.rsplit('/').next().unwrap_or(a));
        if called == Some("bioma") && runs.rsplit('/').next().is_some_and(|r| r.starts_with("genoma")) {
            return true;
        }
        let file = runs.rsplit('/').next().unwrap_or(&runs);
        if named.iter().any(|n| n == &runs || n == file || Some(n.as_str()) == called) {
            return true;
        }
        let Some(parent) = parent(p) else { return false };
        p = parent;
    }
    false
}

/// The process that started this one, while it lives.
fn parent(pid: i32) -> Option<i32> {
    // `pid (comm) state ppid …`, the name possibly holding spaces.
    let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    s.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()
}

/// Whether a process is `of`, or was started by it, however far down.
pub fn comes_from(pid: i32, of: i32) -> bool {
    std::iter::successors(Some(pid), |p| parent(*p)).take(64).take_while(|p| *p > 1).any(|p| p == of)
}

/// Whether a process runs in a sandbox of its own (Flatpak, Snap, bwrap,
/// a container): in a mount namespace other than Stroma's, or one Stroma
/// cannot read. Such a program reaching Stroma's socket (one given
/// `xdg-run`) would otherwise run commands outside its sandbox through it.
pub fn sandboxed(pid: i32) -> bool {
    let ns = |p: &str| std::fs::read_link(format!("/proc/{p}/ns/mnt")).ok();
    match (ns(&pid.to_string()), ns("self")) {
        (Some(theirs), Some(ours)) => theirs != ours || std::path::Path::new(&format!("/proc/{pid}/root/.flatpak-info")).exists(),
        _ => true,
    }
}

/// The process at the other end of a socket.
pub fn peer_pid(stream: &std::os::unix::net::UnixStream) -> Option<i32> {
    use std::os::fd::AsRawFd;
    let mut cred = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: SO_PEERCRED writes one ucred into `cred`, of the size given.
    let r = unsafe { libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut cred).cast(), &raw mut len) };
    (r == 0 && cred.pid > 0).then_some(cred.pid)
}

impl Permissions {
    fn allowed(&mut self) -> &mut Allowed {
        let modified = |p: &PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).ok();
        let stale = self.allowed.as_ref().is_some_and(|(path, _, at)| modified(path) != *at);
        if stale {
            self.allowed = None;
        }
        let (_, a, _) = self.allowed.get_or_insert_with(|| {
            let path = Allowed::path().unwrap_or_else(|| PathBuf::from("/nonexistent/allowed.toml"));
            let a = Allowed::load(&path);
            let at = modified(&path);
            (path, a, at)
        });
        a
    }

    /// The open questions, as the event stream tells them.
    pub fn records(&self) -> Vec<PermissionAsk> {
        self.asks.iter().map(|a| PermissionAsk { id: a.id, power: a.power, program: a.program(), path: a.path.clone(), pid: a.pid }).collect()
    }
}

impl App {
    /// What `client` is answered for `power` now; a question opened when
    /// it must be asked.
    pub fn may(&mut self, client: &Client, power: Power) -> May {
        let id = client.id();
        if let Some(&yes) = self.permissions.said.get(&(id.clone(), power)) {
            return if yes { May::Yes } else { May::No };
        }
        let pid = client.get_credentials(&self.server.handle).map_or(0, |c| c.pid);
        let path = exe(pid);
        let decided = if pid > 0 && under_shell(pid, &self.config.config().permissions.shell) {
            Some(true)
        } else {
            match self.config.config().permissions.policy(&path, power) {
                Policy::Allow => Some(true),
                Policy::Deny => Some(false),
                Policy::Ask => self.permissions.allowed().has(&path, power).then_some(true),
            }
        };
        if let Some(yes) = decided {
            self.permissions.said.insert((id, power), yes);
            return if yes { May::Yes } else { May::No };
        }
        if let Some(a) = self.permissions.asks.iter().find(|a| a.client_id().as_ref() == Some(&id) && a.power == power) {
            return May::Wait(a.id);
        }
        log::info!("permissions: {path} (pid {pid}) asks for {power:?}");
        May::Wait(self.open_question(Who::Client(client.clone()), power, pid, path))
    }

    /// A program through the RemoteDesktop portal, by its app id: asked at
    /// each Start unless allowed ahead (`[permissions]`, ALWAYS).
    pub fn may_portal(&mut self, session: &str, app_id: &str, power: Power) -> May {
        let path = if app_id.is_empty() { PORTAL.to_owned() } else { app_id.to_owned() };
        match self.config.config().permissions.policy(&path, power) {
            Policy::Allow => return May::Yes,
            Policy::Deny => return May::No,
            Policy::Ask if path != PORTAL && self.permissions.allowed().has(&path, power) => return May::Yes,
            Policy::Ask => {}
        }
        log::info!("permissions: {path} asks through the portal for {power:?}");
        May::Wait(self.open_question(Who::Portal { session: session.to_owned() }, power, 0, path))
    }

    fn open_question(&mut self, who: Who, power: Power, pid: i32, path: String) -> u64 {
        self.permissions.next += 1;
        let n = self.permissions.next;
        self.permissions.asks.push(Ask { id: n, power, who, pid, path, opened: Instant::now(), shown: false, held: Vec::new() });
        // Not shown by the shell in time: Stroma's own.
        let timer = smithay::reexports::calloop::timer::Timer::from_duration(SHELL_WAIT);
        let _ = self.server.events.insert_source(timer, move |_, _, app: &mut App| {
            app.own_question();
            smithay::reexports::calloop::timer::TimeoutAction::Drop
        });
        n
    }

    /// What a program asked, kept until its question is answered.
    pub fn hold(&mut self, id: u64, held: Held) {
        if let Some(a) = self.permissions.asks.iter_mut().find(|a| a.id == id) {
            if a.held.len() >= HELD {
                a.held.remove(0);
            }
            a.held.push(held);
        }
    }

    /// The shell shows this question.
    pub fn showing_permission(&mut self, id: u64) {
        if let Some(a) = self.permissions.asks.iter_mut().find(|a| a.id == id) {
            a.shown = true;
        }
        if self.permissions.own == Some(id) {
            self.permissions.own = None;
            self.own_question();
            self.redraw_everywhere();
        }
    }

    /// An answer, from the shell or Stroma's own dialog.
    pub fn answer_permission(&mut self, id: u64, answer: PermissionAnswer) -> Result<(), String> {
        let Some(i) = self.permissions.asks.iter().position(|a| a.id == id) else { return Err(format!("no question {id}")) };
        let ask = self.permissions.asks.remove(i);
        let yes = answer != PermissionAnswer::Deny;
        log::info!("permissions: {} {:?}: {answer:?}", ask.path, ask.power);
        if let Some(id) = ask.client_id() {
            self.permissions.said.insert((id, ask.power), yes);
        }
        if answer == PermissionAnswer::Always && ask.path != PORTAL {
            let path = ask.path.clone();
            self.permissions.allowed().add(&path, ask.power);
            if let Some((file, a, at)) = &mut self.permissions.allowed {
                match a.save(file) {
                    Ok(()) => *at = std::fs::metadata(&*file).and_then(|m| m.modified()).ok(),
                    Err(e) => log::warn!("permissions: {}: {e}", file.display()),
                }
            }
        }
        let mut frames = Vec::new();
        for held in ask.held {
            match held {
                Held::Frame(f) if yes => frames.push(f),
                Held::Frame(f) => f.failed(),
                Held::Input(i) if yes => self.input(i),
                Held::Key(k) if yes => self.virtual_key(k),
                Held::Then(then) => then(self, yes),
                _ => {}
            }
        }
        if !frames.is_empty() {
            // Once the question has left the screen.
            let timer = smithay::reexports::calloop::timer::Timer::from_duration(CAPTURE_AFTER);
            let _ = self.server.events.insert_source(timer, move |_, _, _app: &mut App| {
                for f in &frames {
                    crate::screencopy::offer(f);
                }
                smithay::reexports::calloop::timer::TimeoutAction::Drop
            });
        }
        if self.permissions.own == Some(id) {
            self.permissions.own = None;
            self.permissions.hovered = None;
            self.own_question();
            self.redraw_everywhere();
        }
        Ok(())
    }

    /// Questions of programs that have ended go.
    pub fn forget_ended_questions(&mut self) {
        let dh: DisplayHandle = self.server.handle.clone();
        let before = self.permissions.asks.len();
        let sessions = &self.casting.sessions;
        self.permissions.asks.retain(|a| a.open(&dh, sessions));
        self.permissions.said.retain(|(id, _), _| dh.backend_handle().get_client_credentials(id.clone()).is_ok());
        if self.permissions.asks.len() != before {
            if self.permissions.own.is_some_and(|o| !self.permissions.asks.iter().any(|a| a.id == o)) {
                self.permissions.own = None;
                self.own_question();
            }
            self.redraw_everywhere();
        }
    }

    /// The question Stroma draws itself: the oldest the shell has not
    /// shown, once it has had its time.
    fn own_question(&mut self) {
        self.forget_ended_questions_quietly();
        if self.permissions.own.is_some() {
            return;
        }
        let due = self.permissions.asks.iter().find(|a| !a.shown && a.opened.elapsed() >= SHELL_WAIT - Duration::from_millis(20)).map(|a| a.id);
        if let Some(id) = due {
            log::info!("permissions: question {id} unseen by a shell; Stroma asks itself");
            self.permissions.own = Some(id);
            self.redraw_everywhere();
        }
    }

    fn forget_ended_questions_quietly(&mut self) {
        let dh: DisplayHandle = self.server.handle.clone();
        let sessions = &self.casting.sessions;
        self.permissions.asks.retain(|a| a.open(&dh, sessions));
    }

    pub(crate) fn redraw_everywhere(&mut self) {
        for h in &mut self.heads {
            h.pending = true;
        }
        self.backend.redraw();
    }

    // ---- Stroma's own question ---------------------------------------------

    /// The head it is drawn on: the focused monitor's.
    fn own_head(&self) -> usize {
        let m = self.space.active_monitor();
        self.heads.iter().position(|h| Some(h.monitor) == m).unwrap_or(0)
    }

    /// Its panel and its three buttons, in its head's logical units.
    fn own_rects(&self, head: usize) -> ([f32; 4], [[f32; 4]; 3]) {
        let (w, h) = (self.heads[head].size.0 as f32, self.heads[head].size.1 as f32);
        let (pw, ph) = (OWN.0, OWN.1);
        let panel = [(w - pw) / 2.0, (h - ph) / 2.0, pw, ph];
        let (bw, bh, gap) = (BUTTON.0, BUTTON.1, 10.0);
        let y = panel[1] + ph - PAD - bh;
        let right = panel[0] + pw - PAD;
        let buttons = std::array::from_fn(|i| [right - bw * (3 - i) as f32 - gap * (2 - i) as f32, y, bw, bh]);
        (panel, buttons)
    }

    /// Return and Escape while it is up: allowed once, denied.
    pub fn own_question_key(&mut self, allow: bool) {
        if let Some(id) = self.permissions.own {
            let _ = self.answer_permission(id, if allow { PermissionAnswer::Once } else { PermissionAnswer::Deny });
        }
    }

    /// A press at a point of the layout: on one of its buttons, answered.
    /// Whether the press was its (on the panel at all).
    /// Whether a point of the layout is on Stroma's own question.
    pub(crate) fn own_question_at(&self, x: f64, y: f64) -> bool {
        if self.permissions.own.is_none() {
            return false;
        }
        let head = self.own_head();
        let (px, py) = (x as f32 - self.heads[head].at.0 as f32, y as f32 - self.heads[head].at.1 as f32);
        let (panel, _) = self.own_rects(head);
        inside(panel, px, py)
    }

    pub fn own_question_press(&mut self, x: f64, y: f64) -> bool {
        let Some(id) = self.permissions.own else { return false };
        let head = self.own_head();
        let (px, py) = (x as f32 - self.heads[head].at.0 as f32, y as f32 - self.heads[head].at.1 as f32);
        let (panel, buttons) = self.own_rects(head);
        if !inside(panel, px, py) {
            return false;
        }
        if let Some(b) = buttons.iter().position(|r| inside(*r, px, py)) {
            let _ = self.answer_permission(id, ANSWERS[b]);
        }
        true
    }

    /// The pointer over it: its button lit.
    pub fn own_question_hover(&mut self, x: f64, y: f64) {
        if self.permissions.own.is_none() {
            return;
        }
        let head = self.own_head();
        let (px, py) = (x as f32 - self.heads[head].at.0 as f32, y as f32 - self.heads[head].at.1 as f32);
        let (_, buttons) = self.own_rects(head);
        let now = buttons.iter().position(|r| inside(*r, px, py));
        if now != self.permissions.hovered {
            self.permissions.hovered = now;
            self.redraw_everywhere();
        }
    }

    /// Drawn over everything on its head, the frost behind it the shell's.
    pub(crate) fn draw_own_question(&mut self, list: &mut DrawList, head: usize) {
        let Some(id) = self.permissions.own else { return };
        if head != self.own_head() {
            return;
        }
        let Some(ask) = self.permissions.asks.iter().find(|a| a.id == id) else { return };
        let (w, h) = (self.heads[head].size.0 as f32, self.heads[head].size.1 as f32);
        let (panel, buttons) = self.own_rects(head);
        let look = self.look;
        let what = match ask.power {
            Power::Capture => "copy what the screen shows",
            Power::Input => "type and move the pointer",
        };
        let title = format!("{} asks to {what}", ask.program());
        let path = ask.path.clone();
        let hovered = self.permissions.hovered;
        let (sigma, filter) = self.shell_glass();
        list.split();
        crate::glass::backdrop(list, [w, h], panel, look.radius, sigma, filter, 0x0f1e_2000 | head as u64);
        let mut s = Scene::new(self.fonts.clone());
        let root = s.root();
        let p = s.create(Kind::Capsule, Role::None);
        set_box(&mut s, p, panel);
        let _ = s.set(p, Prop::Radius, Value::Number(look.radius), None);
        let mut fill = look.ring;
        fill[3] = 0.82;
        let _ = s.set(p, Prop::Fill, Value::Color(fill), None);
        let _ = s.set(p, Prop::RimAngle, Value::Number(look.ring_angle), None);
        let _ = s.set(p, Prop::RimTop, Value::Color(look.ring_from), None);
        let _ = s.set(p, Prop::RimBottom, Value::Color(look.ring_to), None);
        let mut nodes = vec![p];
        // What asks, and what it runs, from the top; the choices at the foot.
        let words = s.create(Kind::Box, Role::None);
        set_box(&mut s, words, [panel[0] + PAD, panel[1] + PAD, panel[2] - 2.0 * PAD, panel[3] - 3.0 * PAD - BUTTON.1]);
        let _ = s.set(words, Prop::Direction, Value::Text("column".into()), None);
        let _ = s.set(words, Prop::Align, Value::Text("start".into()), None);
        let _ = s.set(words, Prop::Gap, Value::Number(8.0), None);
        let t = text(&mut s, &title, panel[2] - 2.0 * PAD, 17.0, look.ink(1.0), true);
        s.append(words, t);
        let t = text(&mut s, &path, panel[2] - 2.0 * PAD, 13.0, look.ink(MUTED), false);
        s.append(words, t);
        nodes.push(words);
        for (i, r) in buttons.iter().enumerate() {
            nodes.push(button(&mut s, LABELS[i], *r, i == 1, hovered == Some(i), look));
        }
        s.set_children(root, &nodes);
        s.layout(Some(w), Some(h));
        list.split();
        list.append(s.draw_list(1.0));
    }
}

/// The panel, logical units; its inside margin; a button.
const OWN: (f32, f32) = (520.0, 176.0);
const PAD: f32 = 22.0;
const BUTTON: (f32, f32) = (120.0, 34.0);
const LABELS: [&str; 3] = ["DENY", "ALLOW ONCE", "ALWAYS"];
const ANSWERS: [PermissionAnswer; 3] = [PermissionAnswer::Deny, PermissionAnswer::Once, PermissionAnswer::Always];
/// How strong what the program runs is written.
const MUTED: f32 = 0.6;
/// The faces Bioma speaks in.
const EXPRESSIVE: &str = "IBM Plex Serif";
const TECHNICAL: &str = "Orbitron";

fn inside(r: [f32; 4], x: f32, y: f32) -> bool {
    x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3]
}

fn set_box(s: &mut Scene, n: genoma_scene::NodeId, r: [f32; 4]) {
    let _ = s.set(n, Prop::Overlay, Value::Bool(true), None);
    let _ = s.set(n, Prop::Attach, Value::Text("corner".into()), None);
    for (p, v) in [(Prop::OffsetX, r[0]), (Prop::OffsetY, r[1]), (Prop::Width, r[2]), (Prop::Height, r[3])] {
        let _ = s.set(n, p, Value::Number(v), None);
    }
}

/// The question in bold, wrapped; what the program runs on one line, cut
/// in its middle.
fn text(s: &mut Scene, words: &str, width: f32, size: f32, color: [f32; 4], bold: bool) -> genoma_scene::NodeId {
    let t = s.create(Kind::Text, Role::None);
    let _ = s.set(t, Prop::MaxWidth, Value::Number(width), None);
    if bold {
        let _ = s.set(t, Prop::Wrap, Value::Bool(true), None);
    } else {
        let _ = s.set(t, Prop::Ellipsize, Value::Text("middle".into()), None);
    }
    let _ = s.set(t, Prop::Text, Value::Text(words.to_owned()), None);
    let _ = s.set(t, Prop::Font, Value::Text(EXPRESSIVE.into()), None);
    let _ = s.set(t, Prop::FontSize, Value::Number(size), None);
    if bold {
        let _ = s.set(t, Prop::Weight, Value::Number(700.0), None);
    }
    let _ = s.set(t, Prop::Color, Value::Color(color), None);
    t
}

/// A choice as Bioma draws one: outlined in the rim's light, the one meant
/// filled with it.
fn button(s: &mut Scene, label: &str, r: [f32; 4], primary: bool, hovered: bool, look: crate::app::Look) -> genoma_scene::NodeId {
    let n = s.create(Kind::Capsule, Role::None);
    set_box(s, n, r);
    let _ = s.set(n, Prop::Radius, Value::Number(r[3] / 2.0), None);
    let _ = s.set(n, Prop::Align, Value::Text("center".into()), None);
    let _ = s.set(n, Prop::Justify, Value::Text("center".into()), None);
    let mut fill = if primary { look.ring_from } else { look.ring };
    fill[3] = if primary { 0.9 } else if hovered { 0.95 } else { 0.6 };
    if hovered && primary {
        fill[3] = 1.0;
    }
    let _ = s.set(n, Prop::Fill, Value::Color(fill), None);
    let _ = s.set(n, Prop::RimTop, Value::Color(look.ring_from), None);
    let _ = s.set(n, Prop::RimBottom, Value::Color(look.ring_to), None);
    let t = s.create(Kind::Text, Role::None);
    let _ = s.set(t, Prop::Text, Value::Text(label.to_owned()), None);
    let _ = s.set(t, Prop::Font, Value::Text(TECHNICAL.into()), None);
    let _ = s.set(t, Prop::FontSize, Value::Number(11.0), None);
    let _ = s.set(t, Prop::Tracking, Value::Number(0.06), None);
    let ink = if primary { look.ring } else { look.ink(1.0) };
    let _ = s.set(t, Prop::Color, Value::Color([ink[0], ink[1], ink[2], 1.0]), None);
    s.append(n, t);
    n
}

#[cfg(test)]
mod tests {
    /// Stroma's own process is not sandboxed; one in a mount namespace of
    /// its own (as Flatpak's, bwrap's) is.
    #[test]
    fn a_process_in_its_own_mount_namespace_is_sandboxed() {
        assert!(!super::sandboxed(std::process::id() as i32));
        let Ok(mut child) = std::process::Command::new("unshare").args(["--user", "--map-root-user", "--mount", "sleep", "5"]).spawn() else {
            eprintln!("no unshare: skipped");
            return;
        };
        std::thread::sleep(std::time::Duration::from_millis(300));
        let boxed = super::sandboxed(child.id() as i32);
        let _ = child.kill();
        let _ = child.wait();
        assert!(boxed, "its own mount namespace");
    }
}
