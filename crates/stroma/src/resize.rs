//! Resizing by hand (Akusen, 2026-12-02), which niri and Umbriel do not
//! offer for tiled windows: a window's edge or corner dragged with the
//! left button resizes it — a floating window's size, a tiled column's
//! width (the strip makes room), a tiled window's share of its column.
//! Near an edge the pointer takes the resize shape; no modifier is needed.
//! Mod and the right button anywhere in a window resize it from the
//! nearest corner.

use smithay::input::pointer::CursorIcon;
use stroma_space::{Axis, Layout, Point, Rect, Size, WindowId};

use crate::App;

/// How far outside a window's edge the pointer takes it: the gap between
/// windows is the edges'. Never inside it, where a scrollbar at its edge
/// is the client's.
const OUTSIDE: f64 = 8.0;
const INSIDE: f64 = 0.0;
/// The least a window is made, either way.
const LEAST: f64 = 80.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Edges {
    pub left: bool,
    pub right: bool,
    pub top: bool,
    pub bottom: bool,
}

impl Edges {
    fn any(self) -> bool {
        self.left || self.right || self.top || self.bottom
    }

    /// The shape the pointer takes over them.
    pub fn cursor(self) -> CursorIcon {
        match (self.left, self.right, self.top, self.bottom) {
            (true, _, true, _) | (_, true, _, true) => CursorIcon::NwseResize,
            (true, _, _, true) | (_, true, true, _) => CursorIcon::NeswResize,
            (true, _, _, _) | (_, true, _, _) => CursorIcon::EwResize,
            _ => CursorIcon::NsResize,
        }
    }
}

impl Resizing {
    /// Whether `w` is the window resized by its left edge, by its top:
    /// its far edge stays where it is.
    pub fn from_far(&self, w: WindowId) -> (bool, bool) {
        (w == self.window && self.edges.left, w == self.window && self.edges.top)
    }
}

/// A resize under way.
pub struct Resizing {
    window: WindowId,
    edges: Edges,
    /// Where the pointer was pressed, on the screens.
    from: (f64, f64),
    /// The window's rectangle then, on the plane.
    rect: Rect,
    floating: bool,
    /// A tiled window's zone: its axis and length along it.
    axis: Axis,
    length: f64,
    /// Its column's windows and their lengths across the axis then.
    column: Vec<(WindowId, f64)>,
    /// In a dwindle zone, the cuts under the edges taken: moved with the
    /// pointer, each along its own way.
    cuts: Vec<stroma_space::dwindle::Cut>,
    /// Taken by its tissue's outer edge: the tissue's windows in its zone
    /// and their lengths along the axis then, resized as one window, in
    /// proportion (docs/plan.md, tissues). Empty otherwise.
    tissue: Vec<(WindowId, f64)>,
}

impl App {
    /// The window whose edge (or corner) is at a point of the screens, and
    /// which edges: those that resize it as it is laid out.
    pub(crate) fn edge_at(&self, x: f64, y: f64) -> Option<(WindowId, Edges)> {
        use smithay::wayland::shell::wlr_layer::Layer;
        if self.overview.open || self.lock.is_locked() {
            return None;
        }
        let head = self.head_at(x, y);
        let full = self.fullscreen_on(head);
        if full && !self.space.any_pinned() {
            return None;
        }
        let (lx, ly) = self.heads[head].local(x, y);
        if crate::layers::under(&self.heads[head].output, lx, ly, &[Layer::Overlay, Layer::Top]).is_some() || self.popup_under(x, y).is_some() {
            return None;
        }
        let view = self.view(head);
        let p = Point { x: lx + view.x, y: ly + view.y };
        let placed = self.space.arrange();
        // The floating ones over the tiles, the topmost first.
        let order = placed.iter().rev().filter(|w| w.floating).chain(placed.iter().filter(|w| !w.floating));
        for w in order {
            if self.head_of_window(w.window) != head || self.windows.get(&w.window).is_none_or(|x| !x.mapped || x.fullscreen) {
                continue;
            }
            // Over a fullscreen window, only the pinned ones are there.
            if full && !w.pinned {
                return None;
            }
            if w.over && self.space.pad_shown().is_none() {
                continue;
            }
            // Past its zone's edge, it is not there.
            if w.zone.is_some_and(|z| !z.contains(p)) {
                continue;
            }
            let r = w.rect;
            let outer = Rect::new(r.x - OUTSIDE, r.y - OUTSIDE, r.w + 2.0 * OUTSIDE, r.h + 2.0 * OUTSIDE);
            if !outer.contains(p) {
                continue;
            }
            let mut e = Edges { left: p.x < r.x + INSIDE, right: p.x > r.x + r.w - INSIDE, top: p.y < r.y + INSIDE, bottom: p.y > r.y + r.h - INSIDE };
            if !e.any() {
                // Inside it, away from its edges: its own.
                return None;
            }
            if !w.floating {
                e = self.tiled_edges(w.window, e);
            }
            if e.any() {
                return Some((w.window, e));
            }
        }
        None
    }

    /// A tissue's windows in `w`'s zone, with their lengths along its axis,
    /// when the edge taken is the tissue's own outer one along that axis:
    /// the first window's start, or the last's end. Nothing otherwise (an
    /// edge between two of its windows resizes the one taken).
    fn outer_edge_of_tissue(&self, w: WindowId, e: Edges, axis: Axis) -> Vec<(WindowId, f64)> {
        let Some(members) = self.space.tissue_of(w) else { return Vec::new() };
        let zone = self.space.place(w).map(|p| (p.room, p.zone));
        let placed = self.space.arrange();
        let mut along: Vec<(WindowId, f64, f64)> = members
            .iter()
            .filter(|m| self.space.place(**m).map(|p| (p.room, p.zone)) == zone)
            .filter_map(|m| {
                let r = placed.iter().find(|p| p.window == *m)?.rect;
                Some(if axis == Axis::Horizontal { (*m, r.x, r.w) } else { (*m, r.y, r.h) })
            })
            .collect();
        if along.len() < 2 {
            return Vec::new();
        }
        along.sort_by(|a, b| a.1.total_cmp(&b.1));
        let (start, end) = if axis == Axis::Horizontal { (e.left, e.right) } else { (e.top, e.bottom) };
        let outer = (start && along.first().is_some_and(|f| f.0 == w)) || (end && along.last().is_some_and(|l| l.0 == w));
        if !outer {
            return Vec::new();
        }
        // One length a column: a window stacked under another of the
        // tissue's shares its column's width.
        let mut seen = Vec::new();
        along
            .into_iter()
            .filter(|(m, _, _)| {
                let head = self.space.column_of(*m).first().copied();
                if seen.contains(&head) {
                    return false;
                }
                seen.push(head);
                true
            })
            .map(|(m, _, l)| (m, l))
            .collect()
    }

    /// Of a tiled window's edges, those that resize it: along its zone's
    /// axis its column's (either side), across it only towards a
    /// neighbour in its column; in a dwindle zone, those over a cut.
    fn tiled_edges(&self, w: WindowId, mut e: Edges) -> Edges {
        let Some((axis, _, layout)) = self.space.zone_of(w) else { return Edges::default() };
        if layout == Layout::Dwindle {
            e.left &= self.space.dwindle_cut(w, true, false).is_some();
            e.right &= self.space.dwindle_cut(w, true, true).is_some();
            e.top &= self.space.dwindle_cut(w, false, false).is_some();
            e.bottom &= self.space.dwindle_cut(w, false, true).is_some();
            return e;
        }
        if layout == Layout::Monocle {
            return Edges::default();
        }
        let column = self.space.column_of(w);
        let at = column.iter().position(|x| *x == w).unwrap_or(0);
        let (before, after) = (at > 0, at + 1 < column.len());
        match axis {
            Axis::Horizontal => {
                e.top &= before;
                e.bottom &= after;
            }
            Axis::Vertical => {
                e.left &= before;
                e.right &= after;
            }
        }
        e
    }

    /// The pointer's shape over a window's edge, or the client's again.
    pub(crate) fn edge_hover(&mut self, x: f64, y: f64) {
        let wanted = if self.resizing.is_some() || self.zones.border.is_some() {
            self.cursor.forced
        } else {
            self.border_at(x, y).map(|(b, _)| App::border_cursor(&b)).or_else(|| self.edge_at(x, y).map(|(_, e)| e.cursor()))
        };
        if wanted != self.cursor.forced {
            self.cursor.forced = wanted;
            if !self.place_cursor() {
                self.layers_dirty = true;
                self.backend.redraw();
            }
        }
    }

    /// A resize begun on these edges of `w`, the pointer at (x, y).
    pub(crate) fn resize_begin(&mut self, w: WindowId, edges: Edges, x: f64, y: f64) {
        let Some(rect) = self.space.arrange().into_iter().find(|p| p.window == w).map(|p| p.rect) else { return };
        // One step to undo, however far it goes.
        self.space.mark_room_of(w);
        let floating = self.space.is_floating(w);
        let (axis, length) = self.space.zone_of(w).map_or((Axis::Horizontal, 1.0), |(a, l, _)| (a, l));
        let placed = self.space.arrange();
        let column = self
            .space
            .column_of(w)
            .into_iter()
            .filter_map(|x| {
                let r = placed.iter().find(|p| p.window == x)?.rect;
                Some((x, if axis == Axis::Horizontal { r.h } else { r.w }))
            })
            .collect();
        let mut cuts = Vec::new();
        if !floating && self.space.zone_of(w).is_some_and(|(_, _, l)| l == Layout::Dwindle) {
            for (on, vertical, far) in [(edges.left, true, false), (edges.right, true, true), (edges.top, false, false), (edges.bottom, false, true)] {
                if on && let Some(c) = self.space.dwindle_cut(w, vertical, far) {
                    cuts.push(c);
                }
            }
        }
        let tissue = if floating { Vec::new() } else { self.outer_edge_of_tissue(w, edges, axis) };
        self.space.focus(w);
        self.focus_keyboard();
        self.resizing = Some(Resizing { window: w, edges, from: (x, y), rect, floating, axis, length, column, cuts, tissue });
        self.cursor.forced = Some(edges.cursor());
        self.layers_dirty = true;
        self.backend.redraw();
    }

    /// Mod and the right button: a resize from the corner nearest the
    /// pointer, wherever in the window it is.
    pub(crate) fn resize_from_corner(&mut self, w: WindowId, x: f64, y: f64) -> bool {
        let head = self.head_at(x, y);
        let (lx, ly) = self.heads[head].local(x, y);
        let view = self.view(head);
        let Some(r) = self.space.arrange().into_iter().find(|p| p.window == w).map(|p| p.rect) else { return false };
        let (px, py) = (lx + view.x, ly + view.y);
        let left = px < r.x + r.w / 2.0;
        let top = py < r.y + r.h / 2.0;
        let mut e = Edges { left, right: !left, top, bottom: !top };
        if !self.space.is_floating(w) {
            e = self.tiled_edges(w, e);
        }
        if !e.any() {
            return false;
        }
        self.resize_begin(w, e, x, y);
        true
    }

    /// The pointer moved while resizing: the window's new size asked.
    pub(crate) fn resize_motion(&mut self, x: f64, y: f64) {
        let Some(r) = &self.resizing else { return };
        let (dx, dy) = (x - r.from.0, y - r.from.1);
        let (e, rect, w) = (r.edges, r.rect, r.window);
        if r.floating {
            let width = if e.left { rect.w - dx } else if e.right { rect.w + dx } else { rect.w }.max(LEAST);
            let height = if e.top { rect.h - dy } else if e.bottom { rect.h + dy } else { rect.h }.max(LEAST);
            // Never past its screen's size.
            let Size { w: width, h: height } = self.space.fit_floating(w, Size { w: width, h: height });
            // The edge held still stays where it was.
            let nx = if e.left { rect.x + rect.w - width } else { rect.x };
            let ny = if e.top { rect.y + rect.h - height } else { rect.y };
            if let Some(now) = self.space.arrange().into_iter().find(|p| p.window == w).map(|p| p.rect) {
                self.space.move_floating(w, Point { x: nx - now.x, y: ny - now.y });
            }
            self.space.resize_floating(w, Size { w: width, h: height });
            if let Some(win) = self.windows.get_mut(&w) {
                let asked = (width.round() as i32, height.round() as i32);
                win.asked = Some(asked);
                win.toplevel.ask(asked, win.asked_place.unwrap_or((0, 0)));
                win.toplevel.send();
            }
        } else if !r.cuts.is_empty() {
            // Dwindle: each cut's line moved as far as the pointer went
            // since the press (taken in the gap, a little off the line).
            let cuts = r.cuts.clone();
            for c in &cuts {
                self.space.move_dwindle_cut(c, c.at + if c.vertical { dx } else { dy });
            }
        } else {
            let gap = self.space.settings.gap;
            let (along, across) = if r.axis == Axis::Horizontal { (dx, dy) } else { (dy, dx) };
            let (grow_along, grow_across) = match r.axis {
                Axis::Horizontal => (if e.left { -along } else if e.right { along } else { 0.0 }, if e.top { -across } else if e.bottom { across } else { 0.0 }),
                Axis::Vertical => (if e.top { -along } else if e.bottom { along } else { 0.0 }, if e.left { -across } else if e.right { across } else { 0.0 }),
            };
            let start = if r.axis == Axis::Horizontal { rect.w } else { rect.h };
            if grow_along != 0.0 && !r.tissue.is_empty() {
                // The tissue as one: its outer edge where the pointer is,
                // each of its windows its share of the length.
                let tissue = r.tissue.clone();
                let sum: f64 = tissue.iter().map(|(_, l)| l).sum();
                let least = LEAST * tissue.len() as f64;
                let f = (sum + grow_along).max(least) / sum.max(1.0);
                for (m, len) in tissue {
                    self.space.set_window_width(m, (len * f + gap) / (r.length - gap).max(1.0));
                }
            } else if grow_along != 0.0 {
                // A column `len` long is `width` of the zone: len = width ·
                // (length − gap) − gap.
                let len = (start + grow_along).max(LEAST);
                self.space.set_window_width(w, (len + gap) / (r.length - gap).max(1.0));
            }
            if grow_across != 0.0 {
                let at = r.column.iter().position(|(x, _)| *x == w).unwrap_or(0);
                // The neighbour on the side dragged gives what this takes.
                let toward_start = match r.axis {
                    Axis::Horizontal => e.top,
                    Axis::Vertical => e.left,
                };
                let other = if toward_start { at.checked_sub(1) } else { Some(at + 1).filter(|i| *i < r.column.len()) };
                if let Some(o) = other {
                    let (mine, theirs) = (r.column[at].1, r.column[o].1);
                    let total = mine + theirs;
                    let mine = (mine + grow_across).clamp(LEAST, (total - LEAST).max(LEAST));
                    let mut weights: Vec<(WindowId, f64)> = r.column.clone();
                    weights[at].1 = mine;
                    weights[o].1 = total - mine;
                    self.space.set_column_heights(w, &weights);
                }
            }
        }
        self.arrange();
    }

    /// The button let go: the resize ends where it is.
    pub(crate) fn resize_end(&mut self) -> bool {
        if self.resizing.take().is_none() {
            return false;
        }
        self.space.commit_mark();
        let (x, y) = self.pointer;
        self.cursor.forced = None;
        self.edge_hover(x, y);
        self.arrange();
        true
    }
}
