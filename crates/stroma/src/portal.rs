//! Stroma's own xdg-desktop-portal backend: ScreenCast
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
}

/// What Stroma's loop asks of the bus.
pub enum Command {
    /// A session ended on Stroma's side (the window gone, the stream
    /// stopped): the portal told, the session's object gone.
    Closed(String),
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
                        zbus::connection::Builder::session().name(NAME).serve_at(PATH, ScreenCast { calls: calls.clone() }).build().await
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
            selection.cursor = if c & CURSOR_EMBEDDED != 0 { CURSOR_EMBEDDED } else { CURSOR_HIDDEN };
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
        CURSOR_HIDDEN | CURSOR_EMBEDDED
    }

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        5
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
