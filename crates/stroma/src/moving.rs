//! Moving a tiled window by hand (docs/plan.md, "Moving windows by hand,
//! with a lit placeholder"): Mod and the left button anywhere in it, its
//! own title bar (xdg_toplevel.move), or a drag in the overview lift it out
//! of its strip (stroma-space's `lift`). It follows the pointer, drawn
//! smaller and see-through, and a placeholder of its size, lit in the
//! theme's light, stands where it would land while the others make room;
//! let go, it takes the placeholder's place. Escape puts it back.
//!
//! The placeholder is a frame of the scene of windows, laid out as a window
//! is (`HOLDER` in its strip), so it moves on the same springs, and the
//! overview draws it through its lens as it draws the windows.

use std::time::Instant;

use genoma_scene::{Prop, Value};
use stroma_space::{HOLDER, Point, WindowId};

use crate::{
    App,
    app::{Frame, col, lasting, num},
};

/// How small a window being moved is drawn, of its size.
pub const SMALL: f32 = 0.6;
/// How see-through, of its opacity.
pub const FAINT: f32 = 0.7;
/// The placeholder's glass: the theme's light, this strong.
const GLOW: f32 = 0.16;

/// A window moved by hand, out of the overview.
pub struct Moving {
    pub window: WindowId,
    /// Lifted floating: where the pointer was then, for going back to
    /// floating where it now is.
    pub floating_from: Option<(f64, f64)>,
    /// Where it was taken, from its corner, at its full size.
    pub grab: (f32, f32),
    pub since: Instant,
    /// Carried by a drag of data (crate::tearoff), which the windows under
    /// it hear of.
    pub torn: bool,
}

impl App {
    /// A tiled window lifted to be moved by hand from a press at (x, y),
    /// layout coordinates. False when it cannot be (floating, or another
    /// being moved).
    pub(crate) fn move_begin(&mut self, id: WindowId, x: f64, y: f64) -> bool {
        if self.moving.is_some() || self.space.is_floating(id) {
            return false;
        }
        let Some(rect) = self.space.arrange().into_iter().find(|p| p.window == id).map(|p| p.rect) else { return false };
        let head = self.head_at(x, y);
        let view = self.view(head);
        let (lx, ly) = self.heads[head].local(x, y);
        let grab = ((lx + view.x - rect.x) as f32, (ly + view.y - rect.y) as f32);
        if !self.lift(id) {
            return false;
        }
        log::info!("window {id}: moved by hand");
        self.moving = Some(Moving { window: id, floating_from: None, grab, since: Instant::now(), torn: false });
        self.lifted_look(id, true);
        self.arrange();
        true
    }

    /// `id` lifted out of its strip (stroma-space's `lift`), its tissue
    /// with it: where each window carried stands from its corner, kept, so
    /// they go as one window (Akusen 2026-12-14).
    pub(crate) fn lift(&mut self, id: WindowId) -> bool {
        let placed = self.space.arrange();
        let rect = |w: WindowId| placed.iter().find(|p| p.window == w).map(|p| p.rect);
        let Some(from) = rect(id) else { return false };
        let rooms = self.rooms_now();
        if !self.space.lift(id) {
            return false;
        }
        self.tissues.before_lift = rooms;
        self.carried = self.space.lifted_all().into_iter().skip(1).filter_map(|w| rect(w).map(|r| (w, ((r.x - from.x) as f32, (r.y - from.y) as f32)))).collect();
        self.carried_tray = if self.carried.is_empty() { None } else { self.tray_of(id).zip(self.tray_from(id, &placed)).map(|(n, (x, y, w, h))| (n, [x, y, w, h])) };
        true
    }

    /// The window lifted and those carried with it: their frames.
    pub(crate) fn lifted_nodes(&self, id: WindowId) -> Vec<genoma_scene::NodeId> {
        std::iter::once(id).chain(self.carried.iter().map(|(w, _)| *w)).filter_map(|w| self.windows.get(&w)).map(|w| w.frame.node).collect()
    }

    /// The windows carried where the lifted one's frame now stands, at
    /// once, on `origin`'s head.
    pub(crate) fn place_carried(&mut self, id: WindowId, origin: (f32, f32)) {
        let Some(f) = self.windows.get(&id).map(|w| w.frame.node) else { return };
        let at = |prop| match self.scene.value(f, prop) {
            Some(Value::Number(n)) => n,
            _ => 0.0,
        };
        let (x, y) = (at(Prop::OffsetX), at(Prop::OffsetY));
        for (w, (dx, dy)) in self.carried.clone() {
            let Some(win) = self.windows.get_mut(&w) else { continue };
            win.origin = Some(origin);
            let n = win.frame.node;
            num(&mut self.scene, n, Prop::OffsetX, x + dx, None);
            num(&mut self.scene, n, Prop::OffsetY, y + dy, None);
        }
        if let Some((n, [dx, dy, w, h])) = self.carried_tray {
            self.place_tray(n, [x + dx, y + dy, w, h]);
        }
    }

    /// Nothing carried any more: the windows that were drawn as they are.
    pub(crate) fn let_carried_go(&mut self) {
        self.carried_tray = None;
        for (w, _) in std::mem::take(&mut self.carried) {
            self.ring_of(w);
        }
    }

    /// A floating window being dragged, Mod+Shift held: lifted as a tiled
    /// one is, the placeholder showing where in the tiles it would go.
    /// False when it cannot be.
    pub(crate) fn tile_by_hand(&mut self, id: WindowId, x: f64, y: f64) -> bool {
        if self.moving.is_some() {
            return false;
        }
        let Some(rect) = self.space.arrange().into_iter().find(|p| p.window == id).map(|p| p.rect) else { return false };
        let head = self.head_at(x, y);
        let view = self.view(head);
        let (lx, ly) = self.heads[head].local(x, y);
        let grab = ((lx + view.x - rect.x) as f32, (ly + view.y - rect.y) as f32);
        let rooms = self.rooms_now();
        if !self.space.lift_floating(id) {
            return false;
        }
        self.tissues.before_lift = rooms;
        log::info!("window {id}: floating, to be tiled by hand");
        self.dragging = None;
        self.moving = Some(Moving { window: id, floating_from: Some((x, y)), grab, since: Instant::now(), torn: false });
        self.lifted_look(id, true);
        self.move_motion(x, y);
        true
    }

    /// A floating window dragged from `from` to `to` (layout coordinates):
    /// with the pointer on another monitor, it goes to the room shown
    /// there, the point it was taken by still under the pointer, those
    /// selected with it beside it as they were.
    pub(crate) fn floating_crosses(&mut self, id: WindowId, from: (f64, f64), to: (f64, f64)) {
        let (was, now) = (self.head_at(from.0, from.1), self.head_at(to.0, to.1));
        if was == now {
            return;
        }
        let monitor = self.heads[now].monitor;
        if self.space.room_of(id).and_then(|r| self.space.monitor_of_room(r)) == Some(monitor) {
            return;
        }
        let Some(room) = self.space.active_room(monitor) else { return };
        let rect_of = |app: &Self| app.space.arrange().into_iter().find(|p| p.window == id).map(|p| p.rect);
        // Where the pointer holds it, from its corner, on the monitor it
        // leaves (already moved to `to`, so measured from there).
        let Some(old) = rect_of(self) else { return };
        let view = self.view(was);
        let (lx, ly) = self.heads[was].local(to.0, to.1);
        let grab = Point { x: lx + view.x - old.x, y: ly + view.y - old.y };
        self.space.send_window_to(id, room);
        let Some(new) = rect_of(self) else { return };
        let view = self.view(now);
        let (lx, ly) = self.heads[now].local(to.0, to.1);
        let by = Point { x: lx + view.x - grab.x - new.x, y: ly + view.y - grab.y - new.y };
        self.space.move_floating_with(id, by);
        log::info!("window {id}: dragged floating onto another monitor");
    }

    /// Shift let go while a floating window was held over the tiles: it
    /// floats again, moved as far as the pointer went, and is dragged on.
    pub(crate) fn untile_by_hand(&mut self) {
        let Some(m) = self.moving.take() else { return };
        let id = m.window;
        self.space.cancel_lifted();
        self.space.set_pad_peek(false);
        self.lifted_look(id, false);
        if let Some(from) = m.floating_from {
            let (x, y) = self.pointer;
            self.space.move_floating(id, Point { x: x - from.0, y: y - from.1 });
        }
        self.dragging = Some((id, self.pointer));
        self.arrange();
    }

    /// The pointer moved while a window is moved: the placeholder where it
    /// would land, the window where the pointer is.
    pub(crate) fn move_motion(&mut self, x: f64, y: f64) {
        let head = self.head_at(x, y);
        let (lx, ly) = self.heads[head].local(x, y);
        let view = self.drawn_view(head);
        let p = Point { x: lx + view.x, y: ly + view.y };
        let monitor = self.heads[head].monitor;
        // The scratchpad shown there draws back to a strip while the
        // window is away from it, so it can land anywhere under it; the
        // pointer on the strip brings it back, to land in it. Both reach
        // the screen's edge, so the strip lies inside the whole and a
        // pointer at the edge does not toggle between them.
        let over_pad = match (self.space.pad_shown(), self.space.pad_reach(monitor)) {
            (Some(m), Some(area)) if m == monitor => area.contains(p),
            _ => false,
        };
        if self.space.pad_shown() == Some(monitor) {
            let peeking = self.space.pad_peeking();
            if peeking == over_pad {
                self.space.set_pad_peek(!over_pad);
            }
        }
        let over_pad = over_pad && !self.space.pad_peeking();
        // Over another window's middle: let go, it joins that window's
        // group of tabs (crate::tabs); the placeholder lights that window.
        let moved = self.moving.as_ref().map(|m| m.window);
        if !over_pad && let Some((target, r)) = moved.and_then(|id| self.join_target(id, p)) {
            self.tabs.joining = Some(target);
            self.arrange();
            let o = self.heads[head].origin;
            let at = (o.0 + (r.x - view.x) as f32, o.1 + (r.y - view.y) as f32, r.w as f32, r.h as f32);
            self.place_holder(Some(at), Some(self.motion.moving));
            return;
        }
        self.tabs.joining = None;
        let room = if over_pad { self.space.pad() } else { self.space.active_room(monitor) };
        if let Some(room) = room {
            self.space.hold_over(room, p);
        }
        self.arrange();
    }

    /// Let go: the window where the placeholder stands, growing back to
    /// its size from where it was drawn.
    pub(crate) fn move_end(&mut self) {
        let Some(m) = self.moving.take() else { return };
        let join = self.tabs.joining.take();
        self.land(m.window, Some(&m));
        self.space.drop_lifted();
        self.let_carried_go();
        // Floating before it was tiled by hand: the room it floated in is
        // one step to undo.
        self.space.commit_mark();
        self.space.set_pad_peek(false);
        self.lifted_look(m.window, false);
        self.arrange();
        if let Some(target) = join {
            self.tab_join(m.window, target);
        } else {
            // The windows selected with it come beside it.
            self.space.gather(m.window);
            self.tissue_landed();
            self.arrange();
        }
    }

    /// Escape: put back where it was.
    pub(crate) fn move_cancel(&mut self) {
        let Some(m) = self.moving.take() else { return };
        self.tabs.joining = None;
        self.land(m.window, Some(&m));
        self.space.cancel_lifted();
        self.let_carried_go();
        self.space.commit_mark();
        self.space.set_pad_peek(false);
        self.lifted_look(m.window, false);
        self.arrange();
    }

    /// A window let go is drawn at its full scale again: its frame takes
    /// the size and place it was drawn at, and grows from there to where
    /// it goes.
    fn land(&mut self, id: WindowId, m: Option<&Moving>) {
        let Some(m) = m else { return };
        let z = self.lifted_zoom(m);
        let head = self.pointer_head();
        let o = self.heads[head].origin;
        let (lx, ly) = self.heads[head].local(self.pointer.0, self.pointer.1);
        // Each from where it is drawn, the lifted one's grab under the
        // pointer, those carried where they stand from its corner.
        let all: Vec<(WindowId, (f32, f32))> = std::iter::once((id, (0.0, 0.0))).chain(self.carried.iter().copied()).collect();
        for (w, (dx, dy)) in all {
            let Some(rect) = self.lifted_size(w) else { continue };
            let Some(win) = self.windows.get_mut(&w) else { continue };
            win.origin = Some(o);
            let f = win.frame;
            let s = &mut self.scene;
            num(s, f.node, Prop::OffsetX, o.0 + lx as f32 + (dx - m.grab.0) * z, None);
            num(s, f.node, Prop::OffsetY, o.1 + ly as f32 + (dy - m.grab.1) * z, None);
            App::size_frame(s, f, rect.0 * z, rect.1 * z, None);
        }
        if let Some((n, [dx, dy, w, h])) = self.carried_tray {
            self.place_tray(n, [o.0 + lx as f32 + (dx - m.grab.0) * z, o.1 + ly as f32 + (dy - m.grab.1) * z, w * z, h * z]);
        }
    }

    /// The size the window had in its strip, as its frame has it now.
    fn lifted_size(&self, id: WindowId) -> Option<(f32, f32)> {
        let f = self.windows.get(&id)?.frame.node;
        let w = match self.scene.value(f, Prop::Width) {
            Some(Value::Number(n)) => n,
            _ => return None,
        };
        let h = match self.scene.value(f, Prop::Height) {
            Some(Value::Number(n)) => n,
            _ => return None,
        };
        Some((w, h))
    }

    /// How small the window being moved is drawn now: shrinking to
    /// `SMALL` over the moving time from when it was lifted.
    pub(crate) fn lifted_zoom(&self, m: &Moving) -> f32 {
        let t = (m.since.elapsed().as_secs_f32() / lasting(&self.motion.moving).as_secs_f32().max(1e-3)).clamp(0.0, 1.0);
        let ease = 1.0 - (1.0 - t).powi(3);
        1.0 + (SMALL - 1.0) * ease
    }

    /// Whether the window being moved still shrinks (frames wanted).
    pub(crate) fn lifted_shrinking(&self) -> bool {
        self.moving.as_ref().is_some_and(|m| m.since.elapsed() < lasting(&self.motion.moving))
    }

    /// The window being moved, out of the overview, follows the pointer:
    /// its frame at its full size, its grab under the pointer (it is drawn
    /// smaller around that point, `draw_lifted`).
    pub(crate) fn place_lifted(&mut self) {
        let Some(m) = &self.moving else { return };
        let (id, grab) = (m.window, m.grab);
        let head = self.pointer_head();
        let o = self.heads[head].origin;
        let (lx, ly) = self.heads[head].local(self.pointer.0, self.pointer.1);
        let Some(win) = self.windows.get_mut(&id) else { return };
        win.origin = Some(o);
        let f = win.frame.node;
        num(&mut self.scene, f, Prop::OffsetX, o.0 + lx as f32 - grab.0, None);
        num(&mut self.scene, f, Prop::OffsetY, o.1 + ly as f32 - grab.1, None);
        self.place_carried(id, o);
    }

    /// The window being moved, drawn smaller around the pointer, over the
    /// others, on the head the pointer is on.
    pub(crate) fn draw_lifted(&mut self, list: &mut genoma_render::DrawList, head: usize) {
        let Some(m) = &self.moving else { return };
        if self.pointer_head() != head {
            return;
        }
        let z = self.lifted_zoom(m);
        let (id, grab) = (m.window, m.grab);
        let nodes = self.lifted_nodes(id);
        if nodes.is_empty() {
            return;
        }
        let o = self.heads[head].origin;
        let (lx, ly) = self.heads[head].local(self.pointer.0, self.pointer.1);
        // Its tissue's tray with it (crate::tissues).
        let tray = self.tray_of(id);
        let others: std::collections::HashSet<_> = self.stacked.iter().copied().filter(|n| !nodes.contains(n) && Some(*n) != tray).collect();
        // Its frame stands with its grab under the pointer; drawn `z` times
        // as large, that point stays there.
        let at = (o.0 + lx as f32, o.1 + ly as f32);
        let _ = grab;
        let part = self.scene.draw_list_without(z, &others).shifted(at.0 * z - lx as f32, at.1 * z - ly as f32);
        list.split();
        list.append(part);
    }

    /// The placeholder's frame, made the first time: under every window.
    fn holder(&mut self) -> Frame {
        if let Some(f) = self.holder {
            return f;
        }
        let f = self.new_frame();
        self.holder = Some(f);
        self.holder_look();
        f
    }

    /// The placeholder in the theme's light: a lit ring round faint glass.
    pub(crate) fn holder_look(&mut self) {
        let Some(f) = self.holder else { return };
        let look = self.look;
        let s = &mut self.scene;
        let glass = [look.ring_from[0], look.ring_from[1], look.ring_from[2], GLOW];
        col(s, f.cut, Prop::Fill, glass);
        num(s, f.cut, Prop::Radius, look.radius, None);
        num(s, f.ring, Prop::Radius, look.radius, None);
        num(s, f.ring, Prop::Stroke, look.ring_width.max(2.0), None);
        let _ = s.set(f.ring, Prop::RimAngle, Value::Number(look.ring_angle), None);
        col(s, f.ring, Prop::RimTop, look.ring_from);
        col(s, f.ring, Prop::RimBottom, look.ring_to);
        let _ = s.set(f.ring, Prop::Present, Value::Bool(true), None);
    }

    /// The placeholder where the space lays it out (`rect`, at `at` in the
    /// scene), moving there as windows move; or gone.
    pub(crate) fn place_holder(&mut self, at: Option<(f32, f32, f32, f32)>, timing: Option<genoma_core::timing::Timing>) {
        let Some((x, y, w, h)) = at else {
            if let Some(f) = self.holder {
                let _ = self.scene.set(f.node, Prop::Present, Value::Bool(false), None);
            }
            return;
        };
        let f = self.holder();
        let shown = matches!(self.scene.value(f.node, Prop::Present), Some(Value::Bool(true)));
        // Where it first appears it is at once; then it moves.
        let g = if shown { timing } else { None };
        let s = &mut self.scene;
        let _ = s.set(f.node, Prop::Present, Value::Bool(true), None);
        num(s, f.node, Prop::OffsetX, x, g);
        num(s, f.node, Prop::OffsetY, y, g);
        App::size_frame(s, f, w, h, g);
    }

    /// The window a drag carries, see-through as one moved by hand.
    pub(crate) fn carried_look(&mut self, id: WindowId) {
        self.lifted_look(id, true);
    }

    /// The window being moved see-through, or as it was.
    fn lifted_look(&mut self, id: WindowId, lifted: bool) {
        self.faint = lifted.then_some(id);
        self.ring_of(id);
        for (w, _) in self.carried.clone() {
            self.ring_of(w);
        }
    }

    /// A window asking to be moved, its title bar pressed (xdg_toplevel's
    /// move, X11's): tiled, it is moved by hand; floating, it follows the
    /// pointer as Mod and the left button move it. Only while the left
    /// button is held.
    pub(crate) fn move_asked(&mut self, surface: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface) {
        if self.lock.is_locked() || self.overview.open {
            return;
        }
        let Some(id) = self.window_of(surface) else { return };
        // Pressed by the pointer, or by a finger, the pointer's from here.
        let held = self.server.seat.get_pointer().is_some_and(|p| p.is_grabbed());
        if !held && !self.finger_moves_window() {
            return;
        }
        let (x, y) = self.pointer;
        if self.space.is_floating(id) {
            self.space.mark_room_of(id);
            self.dragging = Some((id, (x, y)));
            self.space.focus(id);
            self.arrange();
        } else {
            self.move_begin(id, x, y);
        }
        // The window's press is over for it: what follows is Stroma's.
        // It is told the pointer left, as a move's grab tells it: never
        // hearing the release Stroma takes, nor a leave, a client keeps
        // the button held, and takes the next press for a motion (Akusen,
        // 2026-12-12: Telegram, moved by its own title bar, deaf to clicks
        // until the scratchpad took the pointer from it). The pointer
        // enters it again once the window is let go (`repoint`).
        if let Some(p) = self.server.seat.get_pointer() {
            let time = smithay::backend::input::InputTime::from_millis(self.start.elapsed().as_millis() as u32);
            p.unset_grab(self, smithay::utils::SERIAL_COUNTER.next_serial(), time);
            let location = self.pointer.into();
            p.motion(self, None, &smithay::input::pointer::MotionEvent { location, serial: smithay::utils::SERIAL_COUNTER.next_serial(), time });
            p.frame(self);
        }
        self.pointer_focus = None;
    }

    /// Whether `id` is the placeholder (never a window).
    pub(crate) fn is_holder(id: WindowId) -> bool {
        id == HOLDER
    }
}
