//! A browser's tab pulled off its strip (`xdg-toplevel-drag-v1`): the drag
//! of data carries a window, which goes with the pointer from the moment it
//! opens, and lands where it is let go. The windows under it hear the drag
//! as they do any other, so the tab can be put back in its strip or in
//! another window's: the browser then takes the window away itself.
//!
//! The window is moved as one moved by hand is (crate::moving): lifted out
//! of the space, drawn small and see-through under the pointer, with the
//! lit placeholder where it would land. Over a window of its own program
//! the placeholder is not laid, for that would move the very strip the tab
//! may be going to; let go there, it lands beside that window. A window a
//! rule floats, or that floated, floats where it is let go.
//!
//! By a finger there is no pointer for it to go with: it opens as any other
//! window, and the drag goes on.

use std::{
    os::fd::OwnedFd,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use smithay::{
    input::dnd::{DndAction, Source, SourceMetadata},
    reexports::{
        wayland_protocols::xdg::toplevel_drag::v1::server::{
            xdg_toplevel_drag_manager_v1::{self, XdgToplevelDragManagerV1},
            xdg_toplevel_drag_v1::{self, XdgToplevelDragV1},
        },
        wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, backend::ClientId, protocol::wl_data_source::WlDataSource},
    },
    utils::IsAlive,
};
use stroma_space::{Point, Room, RoomId, Size, WindowId};

use crate::{App, moving::Moving};

/// The drags that may carry a window, and the one under way.
#[derive(Default)]
pub struct TearOff {
    drags: Vec<Drag>,
    /// The source of the drag under way.
    active: Option<WlDataSource>,
    /// The drag is ending because it was let go, not because it was
    /// cancelled (`Carrying`).
    let_go: Arc<AtomicBool>,
    /// The last window opened before the button was pressed: one after it
    /// was opened by the pull.
    before: WindowId,
    /// The last window opened during the drag, and its room without it.
    opened: Option<(WindowId, Room)>,
}

struct Drag {
    object: XdgToplevelDragV1,
    source: WlDataSource,
    /// The window it carries, and where the pointer holds it, from its
    /// corner.
    window: Option<(WindowId, (i32, i32))>,
    /// It opened with this drag, and is to be a tile once let go.
    tile: bool,
}

/// The source of a drag that carries a window. Let go where nothing takes
/// it, a drag is cancelled; this one was let go all the same, and its
/// client is told so first: only a cancel is to it an Escape, with the tab
/// back where it was.
pub struct Carrying<S>(S, Arc<AtomicBool>);

impl<S: IsAlive> IsAlive for Carrying<S> {
    fn alive(&self) -> bool {
        self.0.alive()
    }
}

impl<S: Source> Source for Carrying<S> {
    fn is_client_local(&self, target: &dyn std::any::Any) -> bool {
        self.0.is_client_local(target)
    }
    fn metadata(&self) -> Option<SourceMetadata> {
        self.0.metadata()
    }
    fn accepted(&self, mime_type: Option<String>) {
        self.0.accepted(mime_type);
    }
    fn choose_action(&self, action: DndAction) {
        self.0.choose_action(action);
    }
    fn send(&self, mime_type: &str, fd: OwnedFd) {
        self.0.send(mime_type, fd);
    }
    fn drop_performed(&self) {
        self.0.drop_performed();
    }
    fn cancel(&self) {
        if self.1.load(Ordering::Relaxed) {
            self.0.drop_performed();
        }
        self.0.cancel();
    }
    fn finished(&self) {
        self.0.finished();
    }
}

pub fn global(dh: &DisplayHandle) {
    dh.create_global::<App, XdgToplevelDragManagerV1, _>(1, ());
}

impl App {
    fn carried_drag(&mut self) -> Option<&mut Drag> {
        let source = self.tear_off.active.clone()?;
        self.tear_off.drags.iter_mut().find(|d| d.source == source)
    }

    /// Whether `source`'s drag may carry a window.
    pub(crate) fn may_carry<S: Source>(&self, source: &S) -> bool {
        let source = (source as &dyn std::any::Any).downcast_ref::<WlDataSource>();
        source.is_some_and(|s| self.tear_off.drags.iter().any(|d| d.source == *s))
    }

    /// A drag that may carry a window begins: its source as the grab is to
    /// have it.
    pub(crate) fn carrying<S: Source>(&mut self, source: S) -> Carrying<S> {
        self.tear_off.active = (&source as &dyn std::any::Any).downcast_ref::<WlDataSource>().cloned();
        self.tear_off.let_go.store(false, Ordering::Relaxed);
        Carrying(source, self.tear_off.let_go.clone())
    }

    /// The window the drag under way carries, once that has begun, if it
    /// has one already.
    pub(crate) fn carry_attached(&mut self) {
        if let Some((id, _)) = self.carried_drag().and_then(|d| d.window) {
            self.untile_torn(id);
            self.carry(id);
        }
    }

    /// The pointer's button, or the finger, is let go in a drag; or not,
    /// the drag ending otherwise.
    pub(crate) fn drag_let_go(&mut self, let_go: bool) {
        self.tear_off.let_go.store(let_go, Ordering::Relaxed);
    }

    /// Whether a window opening is the drag's, to go with the pointer.
    pub(crate) fn opens_torn(&mut self, id: WindowId) -> bool {
        !self.drag_icon.by_touch() && self.carried_drag().is_some_and(|d| d.window.is_some_and(|(w, _)| w == id))
    }

    /// The pointer's button pressed, `last` being the last window opened.
    pub(crate) fn drag_may_begin(&mut self, last: WindowId) {
        self.tear_off.before = last;
    }

    /// A window about to open in `room`, else the one shown: the drag under
    /// way may turn out to carry it.
    pub(crate) fn opening_in(&mut self, id: WindowId, room: Option<RoomId>) {
        if self.tear_off.active.is_some() {
            let room = room.or_else(|| self.space.active_room(self.heads[self.pointer_head()].monitor));
            self.tear_off.opened = room.and_then(|r| self.space.room(r).cloned()).map(|r| (id, r));
        }
    }

    /// A window its client opened for the drag and gave it only after its
    /// place was found: out of the tiles, which are as they were, to be one
    /// of them where it is let go.
    fn untile_torn(&mut self, id: WindowId) {
        let fullscreen = self.windows.get(&id).is_none_or(|w| w.fullscreen);
        if id <= self.tear_off.before || fullscreen || !self.opens_torn(id) || self.space.place(id).is_none() || self.space.lifted().is_some() {
            return;
        }
        let Some(r) = self.space.arrange().into_iter().find(|p| p.window == id).map(|p| p.rect) else { return };
        let before = self.tear_off.opened.take().filter(|(w, _)| *w == id).map(|(_, r)| r);
        self.space.untile_new(id, before, Size { w: r.w, h: r.h });
        self.tile_torn();
        self.arrange();
    }

    /// The drag's window, opened floating while it is carried, is to be a
    /// tile.
    pub(crate) fn tile_torn(&mut self) {
        if let Some(d) = self.carried_drag() {
            d.tile = true;
        }
    }

    /// A window shown for the first time: under the pointer if the drag
    /// under way carries it.
    pub(crate) fn torn_shown(&mut self, id: WindowId) {
        if self.opens_torn(id) {
            self.carry(id);
        }
    }

    /// Whether a window goes with a drag.
    pub(crate) fn is_carrying(&self) -> bool {
        self.moving.as_ref().is_some_and(|m| m.torn)
    }

    /// The drag's window lifted, held where its client says.
    fn carry(&mut self, id: WindowId) {
        if self.drag_icon.by_touch() || self.moving.is_some() || self.dragging.is_some() || self.overview.open || self.lock.is_locked() || self.space.is_pinned(id) {
            return;
        }
        let Some(win) = self.windows.get(&id).filter(|w| w.mapped && !w.fullscreen) else { return };
        let bar = win.bar;
        let Some((at, tile)) = self.carried_drag().and_then(|d| Some((d.window?.1, d.tile))) else { return };
        let floating = self.space.is_floating(id);
        if !(if floating { self.space.lift_floating(id) } else { self.lift(id) }) {
            return;
        }
        log::info!("window {id}: carried by a drag");
        let grab = (at.0 as f32, at.1 as f32 + bar);
        self.moving = Some(Moving { window: id, floating_from: (floating && !tile).then_some(self.pointer), grab, since: std::time::Instant::now(), torn: true });
        self.carried_look(id);
        self.arrange();
        self.backend.redraw();
    }

    /// Whether the pointer is over a window of the program whose window is
    /// carried.
    fn over_its_own(&self, x: f64, y: f64) -> bool {
        let Some(m) = &self.moving else { return false };
        let client = |id: WindowId| self.windows.get(&id).and_then(|w| w.toplevel.wl_surface().client()).map(|c| c.id());
        self.pointer_target(x, y).1.is_some_and(|over| client(over).is_some() && client(over) == client(m.window))
    }

    /// The pointer moved with the window it carries. The windows under it
    /// are told as of any drag, after this.
    pub(crate) fn carry_motion(&mut self, x: f64, y: f64) {
        let floats = self.moving.as_ref().is_some_and(|m| m.floating_from.is_some());
        if floats || self.over_its_own(x, y) {
            self.tabs.joining = None;
            self.arrange();
        } else {
            self.move_motion(x, y);
        }
        self.backend.redraw();
    }

    /// The drag is over: the window it carries lands (`dropped`), or goes
    /// back where it was.
    pub(crate) fn carry_end(&mut self, dropped: bool) {
        self.tear_off.active = None;
        self.tear_off.opened = None;
        if !self.is_carrying() {
            return;
        }
        if !dropped {
            self.move_cancel();
            return;
        }
        let (x, y) = self.pointer;
        let Some(m) = &self.moving else { return };
        if let Some(from) = m.floating_from {
            let (id, grab) = (m.window, m.grab);
            self.untile_by_hand();
            self.dragging = None;
            self.floating_crosses(id, from, (x, y));
            // Held where its client said, whatever place it opened in.
            let head = self.head_at(x, y);
            let (view, (lx, ly)) = (self.view(head), self.heads[head].local(x, y));
            if let Some(r) = self.space.arrange().into_iter().find(|p| p.window == id).map(|p| p.rect) {
                self.space.move_floating(id, Point { x: lx + view.x - f64::from(grab.0) - r.x, y: ly + view.y - f64::from(grab.1) - r.y });
            }
            self.space.commit_mark();
            self.arrange();
            return;
        }
        // Beside the window of its own it was let go over, or wherever it
        // is when it never moved.
        if self.tabs.joining.is_none() && (self.over_its_own(x, y) || self.space.holder_rect().is_none()) {
            let head = self.head_at(x, y);
            let (view, (lx, ly)) = (self.view(head), self.heads[head].local(x, y));
            if let Some(room) = self.space.active_room(self.heads[head].monitor) {
                self.space.hold_over(room, Point { x: lx + view.x, y: ly + view.y });
            }
        }
        self.move_end();
    }

    /// A window closing or unmapped: no drag carries it any more, and it is
    /// not moved by hand. Its place is let go of after this, as any other's.
    pub(crate) fn carried_gone(&mut self, id: WindowId) {
        for d in &mut self.tear_off.drags {
            if d.window.is_some_and(|(w, _)| w == id) {
                (d.window, d.tile) = (None, false);
            }
        }
        if self.moving.as_ref().is_some_and(|m| m.window == id) {
            self.move_cancel();
        }
    }
}

impl GlobalDispatch<XdgToplevelDragManagerV1, ()> for App {
    fn bind(_: &mut App, _: &DisplayHandle, _: &Client, resource: New<XdgToplevelDragManagerV1>, _: &(), data: &mut DataInit<'_, App>) {
        data.init(resource, ());
    }
}

impl Dispatch<XdgToplevelDragManagerV1, ()> for App {
    fn request(app: &mut App, _: &Client, manager: &XdgToplevelDragManagerV1, request: xdg_toplevel_drag_manager_v1::Request, _: &(), _: &DisplayHandle, data: &mut DataInit<'_, App>) {
        if let xdg_toplevel_drag_manager_v1::Request::GetXdgToplevelDrag { id, data_source } = request {
            let object = data.init(id, ());
            if app.tear_off.drags.iter().any(|d| d.source == data_source) {
                manager.post_error(xdg_toplevel_drag_manager_v1::Error::InvalidSource, "the source has a toplevel drag already");
                return;
            }
            app.tear_off.drags.push(Drag { object, source: data_source, window: None, tile: false });
        }
    }
}

impl Dispatch<XdgToplevelDragV1, ()> for App {
    fn request(app: &mut App, _: &Client, object: &XdgToplevelDragV1, request: xdg_toplevel_drag_v1::Request, _: &(), _: &DisplayHandle, _: &mut DataInit<'_, App>) {
        let Some(i) = app.tear_off.drags.iter().position(|d| d.object == *object) else { return };
        let under_way = app.tear_off.active.as_ref() == Some(&app.tear_off.drags[i].source);
        match request {
            xdg_toplevel_drag_v1::Request::Attach { toplevel, x_offset, y_offset } => {
                if app.tear_off.drags[i].window.is_some() {
                    object.post_error(xdg_toplevel_drag_v1::Error::ToplevelAttached, "a toplevel is attached already");
                    return;
                }
                let of = |w: &crate::app::Win| matches!(&w.toplevel, crate::window::Toplevel::Xdg(t) if *t.xdg_toplevel() == toplevel);
                let Some(id) = app.windows.iter().find(|(_, w)| of(w)).map(|(id, _)| *id) else { return };
                app.tear_off.drags[i].window = Some((id, (x_offset, y_offset)));
                // Shown already: it goes from here. Else once it is.
                if under_way {
                    app.untile_torn(id);
                    app.carry(id);
                }
            }
            xdg_toplevel_drag_v1::Request::Destroy if under_way => {
                object.post_error(xdg_toplevel_drag_v1::Error::OngoingDrag, "the drag has not ended");
            }
            _ => {}
        }
    }

    fn destroyed(app: &mut App, _: ClientId, object: &XdgToplevelDragV1, _: &()) {
        app.tear_off.drags.retain(|d| d.object != *object);
    }
}
