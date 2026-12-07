//! Stroma's own xdg-desktop-portal backend: GlobalShortcuts (a program's
//! shortcuts heard whatever has the focus: OBS's, a call's push-to-talk;
//! crate::shortcuts) and ScreenCast
//! (`org.freedesktop.impl.portal.ScreenCast`, version 5), so what shares a
//! screen or a window (OBS, a browser's call) is served by Stroma itself,
//! its source chosen in Stroma's overview and its frames drawn by Stroma
//! (crate::cast), a hidden window's too (questions.md, rounds 7 and 9).
//!
//! The bus is served on a thread of its own (zbus runs its futures there);
//! each call is handed to Stroma's loop as a [`Call`] and answered from
//! there. Stroma's loop asks the thread for what only it can do on the bus
//! (a session closed by Stroma, said to the portal) with [`Command`]s.
//!
//! xdg-desktop-portal finds the backend by `stroma.portal` and chooses it
//! for a Stroma session by `stroma-portals.conf` (`dist/`).

use std::collections::HashMap;

use futures_channel::oneshot;
use zbus::{ObjectPath, OwnedObjectPath, OwnedVariant, Variant, object_server::SignalEmitter};

/// The bus name xdg-desktop-portal looks for (`stroma.portal`).
pub const NAME: &str = "org.freedesktop.impl.portal.desktop.stroma";
const PATH: &str = "/org/freedesktop/portal/desktop";

/// What may be shared, as the portal counts it.
pub const MONITOR: u32 = 1;
pub const WINDOW: u32 = 2;
/// How the pointer is shared: not at all, or drawn into the frames.
pub const CURSOR_HIDDEN: u32 = 1;
pub const CURSOR_EMBEDDED: u32 = 2;
pub const CURSOR_METADATA: u32 = 4;

/// The answers the portal knows.
pub const SUCCESS: u32 = 0;
pub const CANCELLED: u32 = 1;
pub const FAILED: u32 = 2;

/// What a session asked for in SelectSources.
#[derive(Clone, Debug)]
pub struct Selection {
    pub types: u32,
    pub cursor: u32,
    /// 0 not kept, 1 while the program runs, 2 until revoked.
    pub persist: u32,
    /// What a source chosen before was (`restore`'s own words).
    pub restore: Option<String>,
}

impl Default for Selection {
    fn default() -> Selection {
        Selection { types: MONITOR, cursor: CURSOR_HIDDEN, persist: 0, restore: None }
    }
}

/// A stream started: its PipeWire node and what it shows.
#[derive(Clone, Debug)]
pub struct Started {
    pub node: u32,
    pub source: u32,
    pub position: (i32, i32),
    pub size: (i32, i32),
    /// What to say to choose it again without asking (`restore_data`).
    pub restore: String,
}

/// A portal call, for Stroma's loop.
pub enum Call {
    CreateSession { session: String, app_id: String },
    SelectSources { session: String, selection: Selection },
    /// The source chosen (or restored), its stream started: answered once
    /// it has a node, or cancelled.
    Start { session: String, reply: oneshot::Sender<Result<Started, u32>> },
    /// The session closed by the program (or the portal).
    Close { session: String },
    /// A program's shortcuts: each given the keys it gets (or none),
    /// answered with how each is triggered.
    BindShortcuts { session: String, app_id: String, shortcuts: Vec<Shortcut>, reply: oneshot::Sender<Vec<Shortcut>> },
    ListShortcuts { session: String, reply: oneshot::Sender<Vec<Shortcut>> },
}

/// A program's shortcut: its id, what it does, the keys it would like
/// (XDG's words, `CTRL+SHIFT+a`), and, answered, the keys it got (Stroma's
/// words, empty for none).
#[derive(Clone, Debug, Default)]
pub struct Shortcut {
    pub id: String,
    pub description: String,
    pub preferred: String,
    pub trigger: String,
}

/// What Stroma's loop asks of the bus.
pub enum Command {
    /// A session ended on Stroma's side (the window gone, the stream
    /// stopped): the portal told, the session's object gone.
    Closed(String),
    /// A shortcut's keys pressed (true) or let go.
    Shortcut { session: String, id: String, pressed: bool, ms: u64 },
}

/// The backend's handle, kept by Stroma's loop.
pub struct Portal {
    commands: async_channel::Sender<Command>,
}

impl Portal {
    /// Serves the backend on the session bus, on a thread of its own;
    /// `calls` reaches Stroma's loop. None without a session bus (tests,
    /// nested in a bare environment) or with the name taken.
    pub fn start(calls: smithay::reexports::calloop::channel::Sender<Call>) -> Option<Portal> {
        let (commands, received) = async_channel::unbounded();
        let (ready_in, ready) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("stroma-portal".into())
            .spawn(move || {
                zbus::block_on(async move {
                    let built = async {
                        zbus::connection::Builder::session()
                            .name(NAME)
                            .serve_at(PATH, ScreenCast { calls: calls.clone() })
                            .serve_at(PATH, GlobalShortcuts { calls: calls.clone() })
                            .build()
                            .await
                    }
                    .await;
                    let conn = match built {
                        Ok(c) => {
                            let _ = ready_in.send(true);
                            c
                        }
                        Err(e) => {
                            log::warn!("portal not served: {e}");
                            let _ = ready_in.send(false);
                            return;
                        }
                    };
                    while let Ok(command) = received.recv().await {
                        match command {
                            Command::Shortcut { session, id, pressed, ms } => {
                                let Ok(path) = ObjectPath::try_from(session.as_str()) else { continue };
                                if let Ok(iface) = conn.object_server().interface::<_, GlobalShortcuts>(PATH).await {
                                    let none: HashMap<String, OwnedVariant> = HashMap::new();
                                    let e = iface.signal_emitter();
                                    let _ = if pressed { GlobalShortcuts::activated(e, &path, &id, ms, &none).await } else { GlobalShortcuts::deactivated(e, &path, &id, ms, &none).await };
                                }
                            }
                            Command::Closed(session) => {
                                let Ok(path) = ObjectPath::try_from(session.as_str()) else { continue };
                                if let Ok(iface) = conn.object_server().interface::<_, Session>(&path).await {
                                    let _ = Session::closed(iface.signal_emitter()).await;
                                }
                                let _ = conn.object_server().remove::<Session, _>(&path).await;
                            }
                        }
                    }
                });
            })
            .ok()?;
        if ready.recv().unwrap_or(false) {
            log::info!("portal backend: {NAME}");
            Some(Portal { commands })
        } else {
            None
        }
    }

    pub fn closed(&self, session: &str) {
        let _ = self.commands.try_send(Command::Closed(session.to_owned()));
    }

    pub fn shortcut(&self, session: &str, id: &str, pressed: bool, ms: u64) {
        let _ = self.commands.try_send(Command::Shortcut { session: session.to_owned(), id: id.to_owned(), pressed, ms });
    }
}

struct ScreenCast {
    calls: smithay::reexports::calloop::channel::Sender<Call>,
}

type Results = HashMap<String, OwnedVariant>;

fn number(options: &HashMap<String, OwnedVariant>, key: &str) -> Option<u32> {
    options.get(key).and_then(|v| u32::try_from(v).ok())
}

fn owned(v: Variant<'_>) -> OwnedVariant {
    v.try_to_owned().expect("a value with no file descriptor")
}

#[zbus::interface(name = "org.freedesktop.impl.portal.ScreenCast")]
impl ScreenCast {
    async fn create_session(
        &self,
        _handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        app_id: String,
        _options: HashMap<String, OwnedVariant>,
        #[zbus(object_server)] server: &zbus::ObjectServer,
    ) -> (u32, Results) {
        let session = session_handle.to_string();
        let served = Session { calls: self.calls.clone(), path: session.clone() };
        if let Err(e) = server.at(&session_handle, served).await {
            log::warn!("portal session {session}: {e}");
            return (FAILED, Results::new());
        }
        let _ = self.calls.send(Call::CreateSession { session: session.clone(), app_id });
        let mut results = Results::new();
        results.insert("session_id".into(), owned(Variant::from(session)));
        (SUCCESS, results)
    }

    async fn select_sources(
        &self,
        _handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        _app_id: String,
        options: HashMap<String, OwnedVariant>,
    ) -> (u32, Results) {
        let mut selection = Selection::default();
        if let Some(t) = number(&options, "types") {
            selection.types = t & (MONITOR | WINDOW);
            if selection.types == 0 {
                selection.types = MONITOR;
            }
        }
        if let Some(c) = number(&options, "cursor_mode") {
            selection.cursor = if c & CURSOR_METADATA != 0 {
                CURSOR_METADATA
            } else if c & CURSOR_EMBEDDED != 0 {
                CURSOR_EMBEDDED
            } else {
                CURSOR_HIDDEN
            };
        }
        selection.persist = number(&options, "persist_mode").unwrap_or(0);
        // (vendor, version, data): Stroma's own, a string.
        selection.restore = options.get("restore_data").and_then(|v| {
            let Variant::Structure(st) = &**v else { return None };
            let fields = st.fields();
            let vendor: &str = fields.first()?.downcast_ref().ok()?;
            let data = match fields.get(2)? {
                Variant::Variant(inner) => &**inner,
                other => other,
            };
            let data: &str = data.downcast_ref().ok()?;
            (vendor == "stroma").then(|| data.to_owned())
        });
        let _ = self.calls.send(Call::SelectSources { session: session_handle.to_string(), selection });
        (SUCCESS, Results::new())
    }

    async fn start(
        &self,
        _handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        _app_id: String,
        _parent_window: String,
        _options: HashMap<String, OwnedVariant>,
    ) -> (u32, Results) {
        let (reply, answer) = oneshot::channel();
        if self.calls.send(Call::Start { session: session_handle.to_string(), reply }).is_err() {
            return (FAILED, Results::new());
        }
        match answer.await {
            Ok(Ok(s)) => {
                let mut props = Results::new();
                props.insert("source_type".into(), owned(Variant::from(s.source)));
                props.insert("position".into(), owned(Variant::from(s.position)));
                props.insert("size".into(), owned(Variant::from(s.size)));
                let streams: Vec<(u32, Results)> = vec![(s.node, props)];
                let mut results = Results::new();
                results.insert("streams".into(), owned(Variant::from(streams)));
                results.insert("persist_mode".into(), owned(Variant::from(2u32)));
                results.insert("restore_data".into(), owned(Variant::from(("stroma".to_owned(), 1u32, Variant::from(s.restore)))));
                (SUCCESS, results)
            }
            Ok(Err(code)) => (code, Results::new()),
            Err(_) => (FAILED, Results::new()),
        }
    }

    #[zbus(property)]
    fn available_source_types(&self) -> u32 {
        MONITOR | WINDOW
    }

    #[zbus(property)]
    fn available_cursor_modes(&self) -> u32 {
        CURSOR_HIDDEN | CURSOR_EMBEDDED | CURSOR_METADATA
    }

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        5
    }
}

struct GlobalShortcuts {
    calls: smithay::reexports::calloop::channel::Sender<Call>,
}

/// Shortcuts as the portal says them: (id, { description, trigger_description }).
fn said(shortcuts: Vec<Shortcut>) -> Vec<(String, Results)> {
    shortcuts
        .into_iter()
        .map(|s| {
            let mut d = Results::new();
            d.insert("description".into(), owned(Variant::from(s.description)));
            d.insert("trigger_description".into(), owned(Variant::from(s.trigger)));
            (s.id, d)
        })
        .collect()
}

#[zbus::interface(name = "org.freedesktop.impl.portal.GlobalShortcuts")]
impl GlobalShortcuts {
    async fn create_session(
        &self,
        _handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        app_id: String,
        _options: HashMap<String, OwnedVariant>,
        #[zbus(object_server)] server: &zbus::ObjectServer,
    ) -> (u32, Results) {
        let session = session_handle.to_string();
        if let Err(e) = server.at(&session_handle, Session { calls: self.calls.clone(), path: session.clone() }).await {
            log::warn!("portal session {session}: {e}");
            return (FAILED, Results::new());
        }
        let _ = self.calls.send(Call::CreateSession { session: session.clone(), app_id });
        let mut results = Results::new();
        results.insert("session_id".into(), owned(Variant::from(session)));
        (SUCCESS, results)
    }

    async fn bind_shortcuts(
        &self,
        _handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        shortcuts: Vec<(String, HashMap<String, OwnedVariant>)>,
        _parent_window: String,
        _options: HashMap<String, OwnedVariant>,
    ) -> (u32, Results) {
        let text = |d: &HashMap<String, OwnedVariant>, k: &str| d.get(k).and_then(|v| String::try_from(v.try_clone().ok()?).ok()).unwrap_or_default();
        let asked = shortcuts.iter().map(|(id, d)| Shortcut { id: id.clone(), description: text(d, "description"), preferred: text(d, "preferred_trigger"), trigger: String::new() }).collect();
        let (reply, answer) = oneshot::channel();
        let _ = self.calls.send(Call::BindShortcuts { session: session_handle.to_string(), app_id: String::new(), shortcuts: asked, reply });
        let Ok(bound) = answer.await else { return (FAILED, Results::new()) };
        let mut results = Results::new();
        results.insert("shortcuts".into(), owned(Variant::from(said(bound))));
        (SUCCESS, results)
    }

    async fn list_shortcuts(&self, _handle: OwnedObjectPath, session_handle: OwnedObjectPath) -> (u32, Results) {
        let (reply, answer) = oneshot::channel();
        let _ = self.calls.send(Call::ListShortcuts { session: session_handle.to_string(), reply });
        let Ok(bound) = answer.await else { return (FAILED, Results::new()) };
        let mut results = Results::new();
        results.insert("shortcuts".into(), owned(Variant::from(said(bound))));
        (SUCCESS, results)
    }

    #[zbus(signal)]
    async fn activated(emitter: &SignalEmitter<'_>, session_handle: &ObjectPath<'_>, shortcut_id: &str, timestamp: u64, options: &HashMap<String, OwnedVariant>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn deactivated(emitter: &SignalEmitter<'_>, session_handle: &ObjectPath<'_>, shortcut_id: &str, timestamp: u64, options: &HashMap<String, OwnedVariant>) -> zbus::Result<()>;

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        1
    }
}

/// A session's object, at the path the portal named: closed from either
/// side.
struct Session {
    calls: smithay::reexports::calloop::channel::Sender<Call>,
    path: String,
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Session")]
impl Session {
    async fn close(&self, #[zbus(object_server)] server: &zbus::ObjectServer) {
        let _ = self.calls.send(Call::Close { session: self.path.clone() });
        if let Ok(path) = ObjectPath::try_from(self.path.as_str()) {
            let _ = server.remove::<Session, _>(&path).await;
        }
    }

    #[zbus(signal)]
    async fn closed(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        1
    }
}
