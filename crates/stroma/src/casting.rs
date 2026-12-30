//! The portal's calls answered (crate::portal), the casts they start kept
//! fed (crate::cast). A source is chosen in the overview: a press on a
//! window shares the window, one anywhere else on a monitor shares the
//! monitor; Escape (or leaving the overview otherwise) cancels. A source
//! chosen before is shared again without asking, when the program kept it
//! (`restore_data`: Stroma's words for it).

use std::{collections::HashMap, time::Instant};

use futures_channel::oneshot;
use genoma_render::DrawList;
use stroma_space::WindowId;

use crate::{
    App,
    cast::{Cast, Event, PipeWire, Source},
    portal::{self, Call, Selection, Started},
};

/// A portal session, as Stroma knows it.
#[derive(Default)]
pub struct Session {
    pub app_id: String,
    pub selection: Selection,
    /// A remote desktop's (crate::remote): what it may drive, whether it
    /// was allowed, its libei connection.
    pub remote: Option<crate::remote::Remote>,
}

/// A Start waiting to be answered: the source being chosen, or its stream
/// waiting for its node.
pub struct Pending {
    pub session: String,
    pub reply: Reply,
}

/// How a Start is answered: ScreenCast's straight, a remote desktop's with
/// what it may drive around the stream.
pub struct Reply(Box<dyn FnOnce(Result<Started, u32>) -> bool>);

impl Reply {
    pub fn new(f: impl FnOnce(Result<Started, u32>) -> bool + 'static) -> Reply {
        Reply(Box::new(f))
    }

    /// Err when nobody waits for it any more.
    pub fn send(self, r: Result<Started, u32>) -> Result<(), ()> {
        if (self.0)(r) { Ok(()) } else { Err(()) }
    }
}

impl From<oneshot::Sender<Result<Started, u32>>> for Reply {
    fn from(tx: oneshot::Sender<Result<Started, u32>>) -> Reply {
        Reply::new(move |r| tx.send(r).is_ok())
    }
}

/// A head's frame just drawn, for its casts to copy.
pub struct Shown {
    /// The renderer's owner it was drawn as.
    pub owner: u32,
    /// The pointer is in it, not on a plane of the screen's.
    pub pointer: bool,
}

/// Casting's own state in Stroma.
#[derive(Default)]
pub struct Casting {
    pub pipewire: Option<PipeWire>,
    pub casts: Vec<Cast>,
    pub sessions: HashMap<String, Session>,
    /// Choosing a source in the overview, for this Start.
    pub picking: Option<Pending>,
    /// The shell shows the choice (`showing-pick`): the overview's field
    /// stays away.
    pub pick_shown: bool,
    /// Starts answered once their stream has a node: by cast.
    waiting: HashMap<u64, (Pending, Started)>,
    next: u64,
    /// A window cast's pace kept: the timer that asks its window to draw
    /// while no monitor shows it.
    ticking: bool,
    /// A cast not due yet when its monitor drew is waited for (`cast_owed`).
    owing: bool,
}

/// A window's cast, its frames at most this often while hidden.
const WINDOW_HZ: u32 = 60;

impl App {
    pub fn portal_call(&mut self, call: Call) {
        match call {
            Call::CreateSession { session, app_id } => {
                log::info!("portal: session {session} for {app_id:?}");
                self.casting.sessions.insert(session, Session { app_id, ..Session::default() });
            }
            Call::SelectSources { session, selection } => {
                if let Some(s) = self.casting.sessions.get_mut(&session) {
                    s.selection = selection;
                }
            }
            Call::Start { session, reply } => self.portal_start(session, reply.into()),
            Call::CreateRemote { session, app_id } => {
                log::info!("portal: remote desktop {session} for {app_id:?}");
                self.casting.sessions.insert(session, Session { app_id, remote: Some(crate::remote::Remote::default()), ..Session::default() });
            }
            Call::SelectDevices { session, devices } => {
                if let Some(r) = self.casting.sessions.get_mut(&session).and_then(|s| s.remote.as_mut()) {
                    r.devices = devices;
                }
            }
            Call::StartRemote { session, reply } => self.remote_start(session, reply),
            Call::Notify { session, notify } => self.remote_notify(&session, notify),
            Call::ConnectEis { session, reply } => {
                let _ = reply.send(self.connect_eis(&session));
            }
            Call::BindShortcuts { session, shortcuts, reply, .. } => {
                let bound = self.bind_shortcuts(session, shortcuts);
                let _ = reply.send(bound);
            }
            Call::ListShortcuts { session, reply } => {
                let _ = reply.send(self.list_shortcuts(&session));
            }
            Call::Close { session } => {
                log::info!("portal: session {session} closed");
                self.close_shortcuts(&session);
                if let Some(s) = self.casting.sessions.remove(&session) {
                    self.remote_closed(s);
                }
                if self.casting.picking.as_ref().is_some_and(|p| p.session == session) {
                    self.cancel_pick();
                }
                self.stop_casts(|c| c.session == session, false);
            }
        }
    }

    pub(crate) fn portal_start(&mut self, session: String, reply: Reply) {
        let Some(s) = self.casting.sessions.get(&session) else {
            let _ = reply.send(Err(portal::FAILED));
            return;
        };
        let pending = Pending { session, reply };
        // Chosen before: shared again at once, if it is still there.
        if let Some(source) = s.selection.restore.as_deref().and_then(|r| self.restored(r, s.selection.types)) {
            self.start_cast(pending, source);
            return;
        }
        // One choice at a time: an earlier one waiting is cancelled.
        if let Some(old) = self.casting.picking.replace(pending) {
            let _ = old.reply.send(Err(portal::CANCELLED));
        }
        self.casting.pick_shown = false;
        log::info!("portal: choose what to share in the overview");
        self.open_overview();
        self.backend.redraw();
    }

    /// A source from Stroma's own words for it: `monitor:NAME` or
    /// `window:APP_ID`.
    fn restored(&self, words: &str, types: u32) -> Option<Source> {
        let (kind, name) = words.split_once(':')?;
        match kind {
            "monitor" if types & portal::MONITOR != 0 => self.heads.iter().any(|h| h.name == name).then(|| Source::Monitor(name.to_owned())),
            "room" if types & portal::MONITOR != 0 => {
                let room = self.space.room_named(name).or_else(|| name.parse().ok().map(stroma_space::RoomId))?;
                self.space.room(room).map(|_| Source::Room(room))
            }
            "window" if types & portal::WINDOW != 0 => {
                self.windows.iter().filter(|(_, w)| w.mapped).find(|(_, w)| w.toplevel.title_and_app().1 == name).map(|(id, _)| Source::Window(*id))
            }
            _ => None,
        }
    }

    /// The choice under way, as the event stream tells it.
    pub(crate) fn pick_record(&self) -> Option<stroma_ipc::PickAsk> {
        let p = self.casting.picking.as_ref()?;
        let s = self.casting.sessions.get(&p.session);
        let types = s.map_or(portal::MONITOR, |s| s.selection.types);
        Some(stroma_ipc::PickAsk { app_id: s.map(|s| s.app_id.clone()).unwrap_or_default(), monitors: types & portal::MONITOR != 0, windows: types & portal::WINDOW != 0 })
    }

    /// The shell's CANCEL: nothing shared, the overview left.
    pub(crate) fn cancel_pick_asked(&mut self) {
        if self.casting.picking.is_none() {
            return;
        }
        if self.overview.open {
            self.leave_overview(None, false);
        }
        self.cancel_pick();
    }

    /// Whether the overview is choosing a source, and which kinds it takes.
    pub(crate) fn picking(&self) -> Option<u32> {
        let p = self.casting.picking.as_ref()?;
        Some(self.casting.sessions.get(&p.session).map_or(portal::MONITOR, |s| s.selection.types))
    }

    /// A press in the overview while choosing: the window under it, else
    /// the room whose plate it is on, else its monitor, as the session
    /// takes them (a room is shared as a monitor is). True when it chose.
    pub(crate) fn pick_at(&mut self, head: usize, window: Option<WindowId>, room: Option<stroma_space::RoomId>) -> bool {
        let Some(types) = self.picking() else { return false };
        let source = match (window, room) {
            (Some(id), _) if types & portal::WINDOW != 0 => Source::Window(id),
            (_, Some(r)) if types & portal::MONITOR != 0 => Source::Room(r),
            _ if types & portal::MONITOR != 0 => Source::Monitor(self.heads[head].name.clone()),
            _ => return false,
        };
        let Some(pending) = self.casting.picking.take() else { return false };
        self.start_cast(pending, source);
        true
    }

    /// The choice given up (Escape, the overview left otherwise).
    pub(crate) fn cancel_pick(&mut self) {
        if let Some(p) = self.casting.picking.take() {
            log::info!("portal: nothing chosen to share");
            let _ = p.reply.send(Err(portal::CANCELLED));
        }
    }

    fn start_cast(&mut self, pending: Pending, source: Source) {
        // Steam's, to stream: its monitor has the device's size first.
        if let Source::Monitor(name) = &source
            && let Some(app) = self.casting.sessions.get(&pending.session).map(|s| s.app_id.clone())
        {
            self.steam_casts(&app, name);
        }
        if self.casting.pipewire.is_none() {
            match PipeWire::connect(&self.server.events) {
                Ok(pw) => self.casting.pipewire = Some(pw),
                Err(e) => {
                    log::warn!("cast: {e}");
                    let _ = pending.reply.send(Err(portal::FAILED));
                    return;
                }
            }
        }
        let cursor = self.casting.sessions.get(&pending.session).is_some_and(|s| s.selection.cursor == portal::CURSOR_EMBEDDED);
        let meta_cursor = self.casting.sessions.get(&pending.session).is_some_and(|s| s.selection.cursor == portal::CURSOR_METADATA);
        let fastest = self.heads.iter().map(|h| (h.refresh.max(1000) as u32).div_ceil(1000)).max().unwrap_or(60);
        let (size, position, restore, kind, hz) = match &source {
            Source::Monitor(name) => {
                let Some(h) = self.heads.iter().find(|h| &h.name == name) else {
                    let _ = pending.reply.send(Err(portal::FAILED));
                    return;
                };
                (h.pixels(), h.at, format!("monitor:{name}"), portal::MONITOR, (h.refresh.max(1000) as u32).div_ceil(1000))
            }
            Source::Room(room) => {
                let Some(head) = self.space.monitor_of_room(*room).and_then(|m| self.heads.iter().position(|h| h.monitor == m)) else {
                    let _ = pending.reply.send(Err(portal::FAILED));
                    return;
                };
                let name = self.space.room(*room).and_then(|r| r.name.clone()).unwrap_or_else(|| room.0.to_string());
                (self.heads[head].pixels(), (0, 0), format!("room:{name}"), portal::MONITOR, fastest)
            }
            Source::Window(id) => {
                let Some(size) = self.window_cast_size(*id) else {
                    let _ = pending.reply.send(Err(portal::FAILED));
                    return;
                };
                let app = self.windows[id].toplevel.title_and_app().1;
                (size, (0, 0), format!("window:{app}"), portal::WINDOW, fastest)
            }
        };
        self.casting.next += 1;
        let id = self.casting.next;
        let pw = self.casting.pipewire.as_ref().expect("connected above");
        match Cast::start(pw, &self.renderer, id, pending.session.clone(), source.clone(), cursor, meta_cursor, size, hz) {
            Ok(cast) => {
                let app = self.casting.sessions.get(&pending.session).map(|s| s.app_id.clone()).unwrap_or_default();
                log::info!("cast {id}: {source:?}, {}×{}, for {app:?}", size.0, size.1);
                self.casting.casts.push(cast);
                let started = Started { node: 0, source: kind, position, size: (size.0 as i32, size.1 as i32), restore };
                self.casting.waiting.insert(id, (pending, started));
                if matches!(source, Source::Window(_) | Source::Room(_)) {
                    self.cast_tick();
                }
            }
            Err(e) => {
                log::warn!("cast: {e}");
                let _ = pending.reply.send(Err(portal::FAILED));
            }
        }
    }

    /// A window's size to cast it at: its geometry, else its picture's.
    fn window_cast_size(&self, id: WindowId) -> Option<(u32, u32)> {
        let w = self.windows.get(&id)?;
        let (gw, gh) = w.toplevel.geometry_size().filter(|(w, h)| *w > 0 && *h > 0).or_else(|| {
            let p = w.pictures.first()?;
            Some((p.size.0 as i32, p.size.1 as i32))
        })?;
        // In the pixels of the screen it is on, as its buffer is drawn.
        let k = self.heads.get(self.head_of_window(id)).map_or(1.0, |h| h.scale);
        Some((((f64::from(gw) * k).round() as u32).max(1), ((f64::from(gh) * k).round() as u32).max(1)))
    }

    /// The size of what a cast shows, as it now is; none, gone.
    fn cast_size(&self, source: &Source) -> Option<(u32, u32)> {
        match source {
            Source::Monitor(name) => self.heads.iter().find(|h| &h.name == name).map(|h| h.pixels()),
            Source::Room(room) => self.space.monitor_of_room(*room).and_then(|m| self.head_of_monitor(m)).map(|i| self.heads[i].pixels()),
            Source::Window(id) => self.window_cast_size(*id),
        }
    }

    /// A cast whose source has another size offers it to its program.
    /// Whether it did: it has no frame to draw until the program takes it.
    fn cast_resized(&mut self, i: usize) -> bool {
        let Some(size) = self.cast_size(&self.casting.casts[i].source) else { return false };
        if size == self.casting.casts[i].size() {
            return false;
        }
        let fastest = self.heads.iter().map(|h| (h.refresh.max(1000) as u32).div_ceil(1000)).max().unwrap_or(60);
        log::info!("cast {}: now {}×{}", self.casting.casts[i].id, size.0, size.1);
        self.casting.casts[i].resize(size, fastest);
        true
    }

    /// The heads changed: the casts of a monitor or a room follow the size
    /// theirs has now.
    pub(crate) fn casts_follow_heads(&mut self) {
        for i in 0..self.casting.casts.len() {
            self.cast_resized(i);
        }
    }

    pub fn cast_event(&mut self, e: Event) {
        match e {
            Event::Node { cast, node } => {
                if let Some((pending, mut started)) = self.casting.waiting.remove(&cast) {
                    started.node = node;
                    log::info!("cast {cast}: node {node}");
                    if pending.reply.send(Ok(started)).is_err() {
                        self.stop_casts(|c| c.id == cast, true);
                    }
                }
            }
            Event::Streaming { cast } => {
                if let Some(c) = self.casting.casts.iter_mut().find(|c| c.id == cast) {
                    c.start_over();
                }
                self.layers_dirty = true;
                self.backend.redraw();
                self.cast_windows(Instant::now());
            }
            Event::Stop { cast } => self.stop_casts(|c| c.id == cast, true),
            Event::Drawn { cast, key, fence, copied } => {
                if copied && let Some(c) = self.casting.casts.iter_mut().find(|c| c.id == cast) {
                    c.copied += 1;
                }
                match fence {
                    Some(fence) => crate::cast::after_fence(&self.server.events, fence, cast, key),
                    None => self.cast_handed(cast, key),
                }
            }
        }
    }

    pub fn cast_handed(&mut self, cast: u64, key: u64) {
        if let Some(c) = self.casting.casts.iter_mut().find(|c| c.id == cast) {
            c.hand_over(key);
        }
    }

    /// The casts that `which` picks stopped; their portal sessions told,
    /// when Stroma ends them (`tell`).
    pub(crate) fn stop_casts(&mut self, which: impl Fn(&Cast) -> bool, tell: bool) {
        let (gone, kept): (Vec<Cast>, Vec<Cast>) = std::mem::take(&mut self.casting.casts).into_iter().partition(|c| which(c));
        self.casting.casts = kept;
        for c in gone {
            log::info!("cast {}: stopped, {} frames, {} of them copied", c.id, c.frames(), c.copied);
            if let Some((pending, _)) = self.casting.waiting.remove(&c.id) {
                let _ = pending.reply.send(Err(portal::FAILED));
            }
            if tell {
                if let Some(p) = &self.portal {
                    p.closed(&c.session);
                }
                self.casting.sessions.remove(&c.session);
            }
            c.stop(&self.renderer);
        }
    }

    /// A head just drawn: its casts fed, at their pace, with what it shows
    /// (the pointer in it when asked): copied from the frame it was sent
    /// (`shown`), or drawn once for all of them when it has none to copy.
    /// Without `news` it was drawn again only for the casts still owed its
    /// last picture: the others have it, and one of those not due now is
    /// not owed it in turn (two casts at two paces would have kept a still
    /// screen drawing for ever).
    pub(crate) fn cast_head(&mut self, head: usize, shown: Option<Shown>, news: bool, now: Instant) {
        if self.casting.casts.is_empty() {
            return;
        }
        let Some(events) = self.casting.pipewire.as_ref().map(|p| p.events.clone()) else { return };
        let name = self.heads[head].name.clone();
        let zoomed = self.heads[head].zoom.is_on();
        // Its list without the pointer and with it, made once; and the
        // casts fed so far, the same two ways.
        let mut lists: [Option<DrawList>; 2] = [None, None];
        let mut fed: [Vec<u32>; 2] = Default::default();
        let mut wait = None::<std::time::Duration>;
        for i in 0..self.casting.casts.len() {
            let c = &mut self.casting.casts[i];
            if !matches!(&c.source, Source::Monitor(n) if *n == name) || !c.streaming() || !(news || c.dirty) {
                continue;
            }
            if !c.wants_frame(now) {
                // Too soon for it: if this frame is the last for a while,
                // it is sent when due (`cast_owed`).
                c.dirty = true;
                let w = c.wait(now);
                wait = Some(wait.map_or(w, |o| o.min(w)));
                continue;
            }
            let (id, cursor) = (c.id, c.cursor);
            // The pointer in no frame (on a plane, or put over the screen's
            // own): put over the copy.
            let over = cursor && !zoomed && shown.as_ref().is_some_and(|s| !s.pointer);
            let way = usize::from(cursor);
            if lists[way].is_none() {
                lists[way] = Some(if over { self.seen_under_pointer(head) } else { self.seen_bare(head, cursor) });
            }
            let list = lists[way].clone().expect("made above");
            // Zoomed, the pointer is over the part shown, in no frame
            // either: every cast puts its own.
            let mut from: Vec<u32> = shown.as_ref().filter(|s| zoomed || over || s.pointer == cursor).map(|s| s.owner).into_iter().collect();
            from.extend_from_slice(&fed[way]);
            self.point_cast(i);
            if self.casting.casts[i].draw(&self.renderer, list, from, &events, now) {
                fed[way].push(crate::cast::owner(id));
            } else if let Some(w) = self.casting.casts[i].starved() {
                wait = Some(wait.map_or(w, |o| o.min(w)));
            }
        }
        if let Some(wait) = wait {
            self.cast_owed(wait);
        }
        // The rooms of its monitor shared: drawn in the same frame, so
        // Bioma moves in them as it does on the screen.
        let monitor = self.heads[head].monitor;
        let mut fed: Vec<(Source, u32)> = Vec::new();
        for i in 0..self.casting.casts.len() {
            let Source::Room(room) = self.casting.casts[i].source else { continue };
            if self.space.monitor_of_room(room) != Some(monitor) || !self.casting.casts[i].wants_frame(now) {
                continue;
            }
            let Some(list) = self.room_list(room) else { continue };
            self.feed(i, list, &mut fed, now);
        }
    }

    /// Whether a program is taking this head's frames.
    pub(crate) fn is_cast(&self, head: usize) -> bool {
        self.casting.casts.iter().any(|c| matches!(&c.source, Source::Monitor(n) if *n == self.heads[head].name) && c.streaming())
    }

    /// A head's frame with the pointer over it, not in it: what is drawn
    /// before the pointer is the same for who shows it and who does not.
    /// (Zoomed, `seen_bare` does so by itself.) Without the ramps, as every
    /// cast is.
    pub(crate) fn seen_under_pointer(&mut self, head: usize) -> DrawList {
        const WHOLE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
        if self.heads[head].zoom.is_on() {
            return self.seen_bare(head, true);
        }
        let mut list = self.seen_bare(head, false);
        list.above = self.cursor_above(head, WHOLE);
        if !list.above.is_empty() {
            list.part = Some(WHOLE);
        }
        list
    }

    /// Casts of monitors that were not due when their monitor last drew:
    /// asked again in `wait`, so the last picture before a rest is cast
    /// too. Nothing to do if a frame has come meanwhile.
    fn cast_owed(&mut self, wait: std::time::Duration) {
        use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
        if std::mem::replace(&mut self.casting.owing, true) {
            return;
        }
        let r = self.server.events.insert_source(Timer::from_duration(wait), |_, _, app: &mut App| {
            app.casting.owing = false;
            let owed: Vec<String> = app.casting.casts.iter().filter(|c| c.dirty && c.streaming()).filter_map(|c| if let Source::Monitor(n) = &c.source { Some(n.clone()) } else { None }).collect();
            for h in app.heads.iter_mut().filter(|h| owed.contains(&h.name)) {
                h.owed = true;
            }
            if !owed.is_empty() {
                app.backend.redraw();
            }
            TimeoutAction::Drop
        });
        if let Err(e) = r {
            log::warn!("cast: a last frame not waited for: {e}");
            self.casting.owing = false;
        }
    }

    /// Where the pointer is for a cast that sends it as metadata: from its
    /// source's corner (a monitor's, a room's monitor's, a window's), with
    /// its picture; none when it is not over the source.
    fn point_cast(&mut self, i: usize) {
        if !self.casting.casts[i].meta_cursor {
            return;
        }
        let (px, py) = self.pointer_position();
        let source = self.casting.casts[i].source.clone();
        let place = match &source {
            // In the screen's pixels, as its frames are.
            Source::Monitor(name) => self.heads.iter().find(|h| &h.name == name).map(|h| on_pixels(h, px, py)),
            Source::Room(room) => self.space.monitor_of_room(*room).and_then(|m| self.heads.iter().find(|h| h.monitor == m)).map(|h| on_pixels(h, px, py)),
            Source::Window(id) => self.windows.get(id).and_then(|w| self.scene.extent(w.frame.node)).map(|e| {
                let (sx, sy) = self.to_scene(px, py);
                let k = self.heads.get(self.head_of_window(*id)).map_or(1.0, |h| h.scale);
                (((sx - f64::from(e[0])) * k, (sy - f64::from(e[1])) * k), (f64::from(e[2]) * k, f64::from(e[3]) * k))
            }),
        };
        let inside = place.filter(|((x, y), (w, h))| *x >= 0.0 && *y >= 0.0 && x < w && y < h);
        let pointer = match inside {
            Some(((x, y), _)) => self.cursor_picture().map(|(size, hot, pixels)| crate::cast::CursorMeta { at: (x.round() as i32, y.round() as i32), hot, size, pixels }),
            None => None,
        };
        self.casting.casts[i].pointer = pointer;
    }

    /// The pointer moved, from `from`: the window casts that send it as
    /// metadata have a frame to send. A monitor's follows its head's own
    /// frame, and with the pointer on a plane a motion asks for none: it is
    /// asked for here, or over a still desktop the pointer stands still in
    /// a recording.
    pub(crate) fn casts_follow_pointer(&mut self, from: (f64, f64)) {
        if self.casting.casts.is_empty() {
            return;
        }
        if self.cursor_on_planes {
            let heads = [self.head_at(from.0, from.1), self.pointer_head()].map(|i| self.heads[i].name.clone());
            let shown: Vec<String> = self
                .casting
                .casts
                .iter()
                .filter(|c| (c.cursor || c.meta_cursor) && c.streaming())
                .filter_map(|c| if let Source::Monitor(n) = &c.source { heads.contains(n).then(|| n.clone()) } else { None })
                .collect();
            for h in self.heads.iter_mut().filter(|h| shown.contains(&h.name)) {
                h.pending = true;
            }
            if !shown.is_empty() {
                self.backend.redraw();
            }
        }
        let mut any = false;
        for c in &mut self.casting.casts {
            if c.meta_cursor && matches!(c.source, Source::Window(_)) {
                c.dirty = true;
                any = true;
            }
        }
        if any {
            self.cast_windows(Instant::now());
        }
    }

    /// A window showed a new picture: its casts, and its room's, have a
    /// frame to send.
    pub(crate) fn window_drew(&mut self, id: WindowId) {
        let mut any = false;
        let room = self.space.room_of(id);
        for c in &mut self.casting.casts {
            if c.source == Source::Window(id) || room.is_some_and(|r| c.source == Source::Room(r)) {
                c.dirty = true;
                any = true;
            }
        }
        if any {
            self.cast_windows(Instant::now());
        }
    }

    /// The window casts with a new picture sent, as their pace allows; a
    /// resized one's stream offered its new size first.
    fn cast_windows(&mut self, now: Instant) {
        // Those fed in this pass: another of the same source copies them.
        let mut fed: Vec<(Source, u32)> = Vec::new();
        for i in 0..self.casting.casts.len() {
            if !matches!(self.casting.casts[i].source, Source::Monitor(_)) && self.cast_resized(i) {
                continue;
            }
            if let Source::Room(room) = self.casting.casts[i].source {
                if !self.casting.casts[i].dirty || !self.casting.casts[i].wants_frame(now) {
                    continue;
                }
                // Drawn apart from the heads' frames: a frame of the
                // scene's own, as a screenshot is.
                self.scene.begin_parts();
                let list = self.room_list(room);
                self.scene.end_parts();
                let Some(list) = list else { continue };
                self.feed(i, list, &mut fed, now);
                continue;
            }
            let Source::Window(id) = self.casting.casts[i].source else { continue };
            if !self.casting.casts[i].dirty || !self.casting.casts[i].wants_frame(now) {
                continue;
            }
            let Some(w) = self.windows.get(&id) else { continue };
            let mut list = DrawList::default();
            for p in &w.pictures {
                crate::popups::push_part(&mut list, p, (0.0, 0.0));
            }
            // Its menus and drop-downs over it, as a person sees them.
            let root = w.toplevel.wl_surface().clone();
            self.cast_popups(&mut list, &root);
            if let Some(x) = w.toplevel.x11() {
                self.cast_x11_overlays(&mut list, x);
            }
            let k = self.heads.get(self.head_of_window(id)).map_or(1.0, |h| h.scale) as f32;
            let list = list.scaled(k);
            self.feed(i, list, &mut fed, now);
        }
    }

    /// A window's or a room's cast given its frame: copied from a cast of
    /// the same source `fed` before it in this pass, or drawn.
    fn feed(&mut self, i: usize, list: DrawList, fed: &mut Vec<(Source, u32)>, now: Instant) {
        let Some(events) = self.casting.pipewire.as_ref().map(|p| p.events.clone()) else { return };
        let source = self.casting.casts[i].source.clone();
        let from = fed.iter().filter(|(s, _)| *s == source).map(|(_, o)| *o).collect();
        self.point_cast(i);
        if self.casting.casts[i].draw(&self.renderer, list, from, &events, now) {
            fed.push((source, crate::cast::owner(self.casting.casts[i].id)));
        }
    }

    /// While a window is cast, it is asked to draw at the stream's pace
    /// whether or not a monitor shows it; its new pictures sent.
    fn cast_tick(&mut self) {
        if self.casting.ticking {
            return;
        }
        self.casting.ticking = true;
        let interval = std::time::Duration::from_secs_f64(1.0 / f64::from(WINDOW_HZ));
        let timer = smithay::reexports::calloop::timer::Timer::from_duration(interval);
        let r = self.server.events.insert_source(timer, move |_, _, app: &mut App| {
            let windows: Vec<WindowId> = app
                .casting
                .casts
                .iter()
                .flat_map(|c| match c.source {
                    Source::Window(id) => vec![id],
                    Source::Room(r) => app.space.room(r).map(|room| room.windows().collect()).unwrap_or_default(),
                    Source::Monitor(_) => Vec::new(),
                })
                .collect();
            let rooms = app.casting.casts.iter().any(|c| matches!(c.source, Source::Room(_)));
            if windows.is_empty() && !rooms {
                app.casting.ticking = false;
                return smithay::reexports::calloop::timer::TimeoutAction::Drop;
            }
            let time = app.start.elapsed();
            let output = app.heads.first().map(|h| h.output.clone());
            for id in windows {
                let Some(w) = app.windows.get(&id) else { continue };
                if let Some(output) = &output {
                    smithay::desktop::utils::send_frames_surface_tree(w.toplevel.wl_surface(), output, time, None, |_, _| Some(output.clone()));
                }
            }
            app.cast_windows(Instant::now());
            smithay::reexports::calloop::timer::TimeoutAction::ToDuration(interval)
        });
        if let Err(e) = r {
            log::warn!("cast: the window pace not kept: {e}");
            self.casting.ticking = false;
        }
    }

    /// A room as a cast shows it: its monitor as it would be with that
    /// room shown, Bioma and all, its windows drawn as the screen draws
    /// them (the scene of windows without every other window).
    fn room_list(&mut self, room: stroma_space::RoomId) -> Option<DrawList> {
        use smithay::wayland::shell::wlr_layer::Layer;
        let head = self.space.monitor_of_room(room).and_then(|m| self.heads.iter().position(|h| h.monitor == m))?;
        let at = self.space.room_rect(room)?;
        let view = self.drawn_view(head);
        let o = self.heads[head].origin;
        let (w, h) = (self.heads[head].size.0 as f32, self.heads[head].size.1 as f32);
        let mine: std::collections::HashSet<genoma_scene::NodeId> =
            self.space.room(room).map(|r| r.windows().filter_map(|id| self.windows.get(&id).filter(|w| w.mapped).map(|w| w.frame.node)).collect()).unwrap_or_default();
        let mut left_out = self.all_pad_nodes();
        left_out.insert(self.pad_plate);
        left_out.extend(self.stacked.iter().copied().filter(|n| !mine.contains(n)));
        let mut list = self.heads[head].ground.draw_list(1.0);
        self.draw_layers(&mut list, head, &[Layer::Background, Layer::Bottom]);
        list.split();
        let mut scene = self.scene.draw_list_without(1.0, &left_out).shifted(o.0 + (at.x - view.x) as f32, o.1 + (at.y - view.y) as f32);
        crate::app::cut_to(&mut scene, [0.0, 0.0, w, h]);
        list.append(scene);
        self.draw_layers(&mut list, head, &[Layer::Top, Layer::Overlay]);
        Some(list.scaled(self.heads[head].scale as f32))
    }

    /// A window gone: its casts end, their programs told.
    pub(crate) fn window_cast_gone(&mut self, id: WindowId) {
        self.stop_casts(|c| c.source == Source::Window(id), true);
    }
}

/// A point of the layout on a head's pixels, and their extent.
fn on_pixels(h: &crate::heads::Head, x: f64, y: f64) -> ((f64, f64), (f64, f64)) {
    let (lx, ly) = h.local(x, y);
    let (w, ht) = h.pixels();
    ((lx * h.scale, ly * h.scale), (f64::from(w), f64::from(ht)))
}
