//! Tabs and window groups (docs/plan.md, phase 7, decided 2026-12-14): a
//! group holds one place of a zone, one of its windows shown at a time,
//! the others kept here, out of the space (stroma-space's `tabs`). Over the
//! shown window a strip of capsules, one a window, its title in it; the
//! chosen one a pill on an outline-less track that moves to the one chosen
//! as a drop would (Bioma's tab component). Stroma draws it, so every shell
//! has it, in the colours the shell gives.
//!
//! A group is formed by a window dragged onto the middle of another, by
//! `group-with`, or by a rule's `group = true`; a window leaves it dragged
//! out by its capsule, or by `ungroup`, and a group of one is none.

use std::collections::HashSet;

use genoma_core::timing::Timing;
use genoma_scene::{Kind, NodeId, Prop, Role, Value};
use stroma_space::{Point, Rect, WindowId};

use crate::app::{App, col, num};

/// The band over a group's window its strip takes, logical units: the
/// track and the gap under it.
pub(crate) const BAND: f64 = 34.0;
const TRACK: f32 = 28.0;
/// How far from its strip a capsule is let go to take its window out.
const OUT: f64 = 40.0;
/// Of a window, the middle that a window dragged over it joins.
const MIDDLE: f64 = 0.3;

const TEXT: [f32; 4] = [0.92, 0.95, 0.90, 1.0];
const MUTED: [f32; 4] = [0.92, 0.95, 0.90, 0.6];
const EXPRESSIVE: &str = "IBM Plex Serif";

pub(crate) struct Group {
    members: Vec<WindowId>,
    shown: usize,
    track: NodeId,
    pill: NodeId,
    /// Each tab's cell and the title in it.
    labels: Vec<(NodeId, NodeId)>,
    /// Where its strip was laid last, on the plane, and its head.
    band: Option<(Rect, usize)>,
}

#[derive(Default)]
pub(crate) struct Tabs {
    groups: Vec<Group>,
    /// A capsule pressed with the left button: its window, and where.
    pressed: Option<(WindowId, (f64, f64))>,
    /// The window a moved one would join, let go now.
    pub(crate) joining: Option<WindowId>,
    /// New windows a rule puts into a group once they show.
    pub(crate) wanting: HashSet<WindowId>,
}

impl App {
    fn group_of(&self, w: WindowId) -> Option<usize> {
        self.tabs.groups.iter().position(|g| g.members.contains(&w))
    }

    /// A window in a group, shown or not.
    pub(crate) fn in_group(&self, w: WindowId) -> bool {
        self.group_of(w).is_some()
    }

    /// A window kept in a group, not the one it shows.
    pub(crate) fn tab_hidden(&self, w: WindowId) -> bool {
        self.group_of(w).is_some_and(|g| self.tabs.groups[g].members[self.tabs.groups[g].shown] != w)
    }

    /// The scene nodes of the groups' strips, over the tiles.
    pub(crate) fn tab_nodes(&self) -> Vec<NodeId> {
        self.tabs.groups.iter().map(|g| g.track).collect()
    }

    fn present(&mut self, w: WindowId, on: bool) {
        if let Some(win) = self.windows.get(&w) {
            let _ = self.scene.set(win.frame.node, Prop::Present, Value::Bool(on), None);
        }
    }

    /// `new` shown in its group's place instead of `old`, from where `old`
    /// is drawn. Kept out of the space, `new`'s frame stayed where it was
    /// last placed (before it joined, or where the group was when it was
    /// last shown): moved from there, it came in from the side the first
    /// time (Akusen 2026-12-14).
    fn swap_shown(&mut self, old: WindowId, new: WindowId) {
        if !self.space.stand_in(old, new) {
            return;
        }
        if let (Some(o), Some(n)) = (self.windows.get(&old), self.windows.get(&new)) {
            let (from, to, origin, shape) = (o.frame, n.frame, o.origin, o.shape);
            let s = &mut self.scene;
            for prop in [Prop::OffsetX, Prop::OffsetY] {
                if let Some(Value::Number(v)) = s.value(from.node, prop) {
                    num(s, to.node, prop, v, None);
                }
            }
            if let Some((w, h)) = shape {
                App::size_frame(s, to, w, h, None);
            }
            let n = self.windows.get_mut(&new).expect("found above");
            n.origin = origin;
            n.shape = shape;
        }
        self.present(old, false);
        self.present(new, true);
    }

    fn new_strip(&mut self) -> (NodeId, NodeId) {
        let s = &mut self.scene;
        let track = s.create(Kind::Capsule, Role::None);
        let pill = s.create(Kind::Capsule, Role::None);
        for n in [track, pill] {
            let _ = s.set(n, Prop::Overlay, Value::Bool(true), None);
            let _ = s.set(n, Prop::Attach, Value::Text("corner".into()), None);
        }
        s.append(track, pill);
        (track, pill)
    }

    /// `w` into the group of `into` (made one if it was none), shown.
    pub(crate) fn tab_join(&mut self, w: WindowId, into: WindowId) -> bool {
        if w == into || self.space.place(into).is_none() || self.space.is_floating(into) || self.group_of(into).is_some_and(|g| self.group_of(w) == Some(g)) {
            return false;
        }
        if self.group_of(w).is_some() {
            self.tab_leave(w);
        }
        if self.space.place(w).is_none() && !self.space.is_floating(w) {
            return false;
        }
        let g = match self.group_of(into) {
            Some(g) => g,
            None => {
                let (track, pill) = self.new_strip();
                self.tabs.groups.push(Group { members: vec![into], shown: 0, track, pill, labels: Vec::new(), band: None });
                self.space.set_band(into, BAND);
                self.tabs.groups.len() - 1
            }
        };
        let shown = self.tabs.groups[g].members[self.tabs.groups[g].shown];
        self.space.close(w);
        self.swap_shown(shown, w);
        let group = &mut self.tabs.groups[g];
        group.members.push(w);
        group.shown = group.members.len() - 1;
        self.space.focus(w);
        self.focus_keyboard();
        self.arrange();
        true
    }

    /// The tab `i` of group `g` shown, with the focus.
    fn tab_show(&mut self, g: usize, i: usize) {
        let group = &self.tabs.groups[g];
        let (old, new) = (group.members[group.shown], group.members[i]);
        if old != new {
            self.swap_shown(old, new);
            self.tabs.groups[g].shown = i;
        }
        self.space.focus(new);
        self.focus_keyboard();
        self.arrange();
    }

    /// The focused window's group's tab `by` places along, round.
    pub(crate) fn tab_step(&mut self, by: i32) {
        let Some(g) = self.space.focused().and_then(|f| self.group_of(f)) else { return };
        let n = self.tabs.groups[g].members.len() as i32;
        let i = (self.tabs.groups[g].shown as i32 + by).rem_euclid(n) as usize;
        self.tab_show(g, i);
    }

    /// `w` taken out of its group, its place given to the next tab when
    /// it was the one shown; a group left with one window is none.
    /// Whether it was in one.
    fn tab_out(&mut self, w: WindowId) -> bool {
        let Some(g) = self.group_of(w) else { return false };
        let at = self.tabs.groups[g].members.iter().position(|x| *x == w).expect("found above");
        let shown = self.tabs.groups[g].shown;
        let n = self.tabs.groups[g].members.len();
        if at == shown && n > 1 {
            let next = if at + 1 < n { at + 1 } else { at - 1 };
            let other = self.tabs.groups[g].members[next];
            self.swap_shown(w, other);
        }
        let group = &mut self.tabs.groups[g];
        let showing = group.members[if at == shown { if at + 1 < n { at + 1 } else { at.saturating_sub(1) } } else { shown }];
        group.members.remove(at);
        group.shown = group.members.iter().position(|x| *x == showing).unwrap_or(0);
        self.space.set_band(w, 0.0);
        if self.tabs.groups[g].members.len() <= 1 {
            let group = self.tabs.groups.remove(g);
            for m in &group.members {
                self.space.set_band(*m, 0.0);
            }
            self.scene.remove(group.track);
        }
        true
    }

    /// `w` out of its group, a window of its own beside it, with the focus.
    pub(crate) fn tab_leave(&mut self, w: WindowId) {
        let beside = self.group_of(w).map(|g| self.tabs.groups[g].members.clone());
        if !self.tab_out(w) {
            return;
        }
        // Beside the group: from its window, so it opens next to it.
        if let Some(stays) = beside.and_then(|m| m.into_iter().find(|x| *x != w && self.space.place(*x).is_some())) {
            self.space.focus(stays);
        }
        if self.space.place(w).is_none() {
            self.space.open(w);
        }
        self.present(w, true);
        self.space.focus(w);
        self.focus_keyboard();
        self.arrange();
    }

    /// A window closing or unmapped: out of its group first, so the group
    /// keeps its place.
    pub(crate) fn tab_gone(&mut self, w: WindowId) {
        self.tabs.wanting.remove(&w);
        // Its caller orders the scene again.
        self.tab_out(w);
    }

    /// `group-with`: the focused window into the group of the one beside it
    /// along its room.
    pub(crate) fn group_with(&mut self, by: i32) {
        let Some(f) = self.space.focused() else { return };
        let Some(room) = self.space.room_of(f) else { return };
        let across = self.space.monitor_of_room(room).and_then(|m| self.space.monitor(m)).is_some_and(|m| m.axis == stroma_space::Axis::Vertical);
        let placed: Vec<(WindowId, Rect)> = self.space.arrange().into_iter().filter(|p| p.room == room && !p.floating && !p.over).map(|p| (p.window, p.thumb.map_or(p.rect, |t| t.slot))).collect();
        let (dx, dy) = if across { (0, by) } else { (by, 0) };
        if let Some(other) = stroma_space::dwindle::neighbour(&placed, f, dx, dy) {
            self.tab_join(f, other);
        }
    }

    /// A window a rule groups, shown now: into the group of another of its
    /// program's in its room.
    pub(crate) fn tab_wanted(&mut self, w: WindowId) {
        if !self.tabs.wanting.remove(&w) {
            return;
        }
        let Some(room) = self.space.room_of(w) else { return };
        let app = self.windows.get(&w).map(|x| x.toplevel.title_and_app().1).unwrap_or_default();
        let mut others: Vec<WindowId> = self.windows.iter().filter(|(id, x)| **id != w && x.mapped && x.toplevel.title_and_app().1 == app && self.space.room_of(**id) == Some(room) && !self.space.is_floating(**id)).map(|(id, _)| *id).collect();
        others.sort_unstable();
        // The one shown of a group of them, else the newest.
        if let Some(into) = others.iter().rev().find(|id| self.space.place(**id).is_some()) {
            self.tab_join(w, *into);
        }
    }

    /// Each group's strip over its window: where the window is laid, on its
    /// head; the pill moving to the tab shown.
    pub(crate) fn place_tabs(&mut self, views: &[(stroma_space::MonitorId, Point, (f32, f32))], timing: Option<Timing>) {
        if self.tabs.groups.is_empty() {
            return;
        }
        let placed = self.space.arrange();
        let look = self.look;
        let overview = self.overview.open || self.overview.amount > 0.0;
        for gi in 0..self.tabs.groups.len() {
            let shown = self.tabs.groups[gi].members[self.tabs.groups[gi].shown];
            let p = placed.iter().find(|p| p.window == shown);
            let view = p.and_then(|p| self.space.monitor_of_room(p.room)).and_then(|m| views.iter().find(|v| v.0 == m));
            let full = self.windows.get(&shown).is_some_and(|w| w.fullscreen);
            let (Some(p), Some(&(monitor, view, origin))) = (p, view) else {
                let _ = self.scene.set(self.tabs.groups[gi].track, Prop::Present, Value::Bool(false), None);
                self.tabs.groups[gi].band = None;
                continue;
            };
            let head = self.heads.iter().position(|h| h.monitor == monitor).unwrap_or(0);
            let band = Rect::new(p.rect.x, p.rect.y - BAND, p.rect.w, f64::from(TRACK));
            let was = self.tabs.groups[gi].band;
            self.tabs.groups[gi].band = Some((band, head));
            let titles: Vec<String> = self.tabs.groups[gi].members.iter().map(|m| self.windows.get(m).map(|w| w.toplevel.title_and_app()).map(|(t, a)| if t.is_empty() { a } else { t }).unwrap_or_default()).collect();
            let n = titles.len();
            let chosen = self.tabs.groups[gi].shown;
            let (track, pill) = (self.tabs.groups[gi].track, self.tabs.groups[gi].pill);
            // The labels, one a tab, made or let go as the group changes.
            while self.tabs.groups[gi].labels.len() < n {
                let s = &mut self.scene;
                let cell = s.create(Kind::Capsule, Role::None);
                let _ = s.set(cell, Prop::Overlay, Value::Bool(true), None);
                let _ = s.set(cell, Prop::Attach, Value::Text("corner".into()), None);
                let _ = s.set(cell, Prop::Align, Value::Text("center".into()), None);
                let _ = s.set(cell, Prop::Justify, Value::Text("center".into()), None);
                let t = s.create(Kind::Text, Role::None);
                let _ = s.set(t, Prop::Font, Value::Text(EXPRESSIVE.into()), None);
                let _ = s.set(t, Prop::FontSize, Value::Number(13.0), None);
                let _ = s.set(t, Prop::Ellipsize, Value::Text("end".into()), None);
                s.append(cell, t);
                s.append(track, cell);
                self.tabs.groups[gi].labels.push((cell, t));
            }
            while self.tabs.groups[gi].labels.len() > n {
                let (cell, _) = self.tabs.groups[gi].labels.pop().expect("more than n");
                self.scene.remove(cell);
            }
            let x = origin.0 + (band.x - view.x) as f32;
            let y = origin.1 + (band.y - view.y) as f32;
            let w = band.w as f32;
            let each = w / n as f32;
            // The pill appears in its place; then it moves there.
            let t = if was.is_some() { timing } else { None };
            let labels = self.tabs.groups[gi].labels.clone();
            let s = &mut self.scene;
            let _ = s.set(track, Prop::Present, Value::Bool(!overview && !full), None);
            num(s, track, Prop::OffsetX, x, t);
            num(s, track, Prop::OffsetY, y, t);
            num(s, track, Prop::Width, w, t);
            num(s, track, Prop::Height, TRACK, None);
            num(s, track, Prop::Radius, TRACK / 2.0, None);
            col(s, track, Prop::Fill, [look.ring[0], look.ring[1], look.ring[2], 0.86]);
            // Outline-less: the track is a ground, not a control.
            col(s, track, Prop::RimTop, [0.0; 4]);
            col(s, track, Prop::RimBottom, [0.0; 4]);
            num(s, pill, Prop::OffsetX, each * chosen as f32 + 2.0, timing.filter(|_| was.is_some()));
            num(s, pill, Prop::OffsetY, 2.0, None);
            num(s, pill, Prop::Width, (each - 4.0).max(1.0), t);
            num(s, pill, Prop::Height, TRACK - 4.0, None);
            num(s, pill, Prop::Radius, (TRACK - 4.0) / 2.0, None);
            col(s, pill, Prop::Fill, [look.tint[0], look.tint[1], look.tint[2], 0.22]);
            col(s, pill, Prop::RimTop, look.ring_from);
            col(s, pill, Prop::RimBottom, look.ring_to);
            for (i, ((cell, text), title)) in labels.iter().zip(&titles).enumerate() {
                let (cell, text) = (*cell, *text);
                num(s, cell, Prop::OffsetX, each * i as f32, t);
                num(s, cell, Prop::OffsetY, 0.0, None);
                num(s, cell, Prop::Width, each, t);
                num(s, cell, Prop::Height, TRACK, None);
                col(s, cell, Prop::Fill, [0.0; 4]);
                col(s, cell, Prop::RimTop, [0.0; 4]);
                col(s, cell, Prop::RimBottom, [0.0; 4]);
                let _ = s.set(text, Prop::Text, Value::Text(title.clone()), None);
                let _ = s.set(text, Prop::MaxWidth, Value::Number((each - 20.0).max(10.0)), None);
                let _ = s.set(text, Prop::Color, Value::Color(if i == chosen { TEXT } else { MUTED }), None);
            }
        }
    }

    /// The tab at a point of the screens.
    fn tab_at(&self, x: f64, y: f64) -> Option<WindowId> {
        let head = self.head_at(x, y);
        let view = self.drawn_view(head);
        let (lx, ly) = self.heads[head].local(x, y);
        let p = Point { x: lx + view.x, y: ly + view.y };
        self.tabs.groups.iter().find_map(|g| {
            let (band, h) = g.band?;
            if h != head || !band.contains(p) || self.windows.get(&g.members[g.shown]).is_some_and(|w| w.fullscreen) {
                return None;
            }
            let i = (((p.x - band.x) / (band.w / g.members.len() as f64)) as usize).min(g.members.len() - 1);
            Some(g.members[i])
        })
    }

    /// A left press on a capsule, kept for its release.
    pub(crate) fn tab_pressed(&mut self, x: f64, y: f64) -> bool {
        let Some(w) = self.tab_at(x, y) else { return false };
        self.tabs.pressed = Some((w, (x, y)));
        true
    }

    /// The pointer moved with a capsule pressed: past `OUT` from where it
    /// was pressed and off the strip, its window leaves the group and is
    /// moved by hand from there, hanging under the pointer by its top as
    /// the capsule held it, so what is taken out is seen while it goes
    /// (Akusen 2026-12-14). Let go, it lands where the placeholder is, or
    /// joins the group under it.
    pub(crate) fn tab_pulled(&mut self, x: f64, y: f64) {
        let Some((w, at)) = self.tabs.pressed else { return };
        if (x - at.0).hypot(y - at.1) <= OUT || self.tab_at(x, y).is_some() {
            return;
        }
        self.tabs.pressed = None;
        self.tab_leave(w);
        let Some(rect) = self.space.arrange().into_iter().find(|p| p.window == w).map(|p| p.rect) else { return };
        if self.move_begin(w, x, y)
            && let Some(m) = self.moving.as_mut()
        {
            // The caller moves it there.
            m.grab = ((rect.w / 2.0) as f32, -(BAND / 2.0) as f32);
        }
    }

    /// The left button let go: on the capsule pressed, its tab shown; far
    /// from the strip, its window taken out of the group.
    pub(crate) fn tab_released(&mut self, x: f64, y: f64) {
        let Some((w, at)) = self.tabs.pressed.take() else { return };
        if self.tab_at(x, y) == Some(w) {
            if let Some(g) = self.group_of(w) {
                let i = self.tabs.groups[g].members.iter().position(|m| *m == w).expect("found above");
                self.tab_show(g, i);
            }
        } else if (x - at.0).hypot(y - at.1) > OUT && self.tab_at(x, y).is_none() {
            self.tab_leave(w);
        }
    }

    /// While a window is moved: the tiled window whose middle the pointer
    /// is over, which it would join let go now.
    pub(crate) fn join_target(&self, moved: WindowId, p: Point) -> Option<(WindowId, Rect)> {
        let target = self.space.arrange().into_iter().find(|q| {
            q.window != moved && !App::is_holder(q.window) && !q.floating && !q.over && q.thumb.is_none() && q.rect.contains(p)
        })?;
        let r = target.rect;
        let middle = Rect::new(r.x + r.w * MIDDLE, r.y + r.h * MIDDLE, r.w * (1.0 - 2.0 * MIDDLE), r.h * (1.0 - 2.0 * MIDDLE));
        middle.contains(p).then_some((target.window, r))
    }
}
