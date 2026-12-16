//! Tissues of windows drawn (plan, phase 9; the model is stroma-space's
//! `tissues`): the windows of a tissue side by side held in one tray, as a
//! Bioma tissue holds its cells (Akusen 2026-12-14): the primary, not blurred,
//! the windows drawn in from their places by the margin (stroma-space's
//! `in_tissues`), its corners concentric with theirs. Bound, the tray
//! spreads from the middle of the run out under them, as cells fuse;
//! unbound, it draws back to that line and is gone, as one divides. It
//! moves on the windows' own springs, so they go as one window, and moved
//! by hand it is carried with them (crate::moving).

use std::collections::HashMap;
use std::time::Instant;

use genoma_core::timing::Timing;
use genoma_scene::{Kind, NodeId, Prop, Role, Value};
use stroma_space::{Point, Rect, WindowId};

use crate::app::{App, col, lasting, num};

/// The tray's fill opacity, until the shell says its own (`tissue_look`):
/// Bioma's `tissue.opacity`.
const OPACITY: f32 = 0.5;

/// Windows whose tissue was unbound by hand, kept out of the one their
/// programs are declared in; `over` once one of them has closed.
pub(crate) struct Apart {
    windows: Vec<WindowId>,
    over: bool,
}

#[derive(Default)]
pub(crate) struct Tissues {
    apart: Vec<Apart>,
    /// Every window's room when one was last lifted to be moved by hand:
    /// those that land in another are told from the rest by it.
    pub(crate) before_lift: HashMap<WindowId, stroma_space::RoomId>,
    /// Each tray, by the first window of its run: its node, its windows,
    /// and where it was last put on the screens (x, y, width, height).
    trays: HashMap<WindowId, Tray>,
    /// Trays drawing back, and when they are gone.
    dying: Vec<(NodeId, Instant)>,
    /// The fill's opacity the shell said (`tissue_look`).
    opacity: Option<f32>,
}

struct Tray {
    node: NodeId,
    run: Vec<WindowId>,
    at: [f32; 4],
}

impl App {
    /// The trays drawing back (crate::app's `order` puts them under the
    /// tiles, and each other tray under its windows).
    pub(crate) fn tissues_dying_nodes(&self) -> Vec<NodeId> {
        self.tissues.dying.iter().map(|(n, _)| *n).collect()
    }

    /// The tray holding `w`, and the windows it holds.
    pub(crate) fn tray_run(&self, w: WindowId) -> Option<(NodeId, &[WindowId])> {
        self.tissues.trays.values().find(|t| t.run.contains(&w)).map(|t| (t.node, t.run.as_slice()))
    }

    /// The tray holding `w`.
    pub(crate) fn tray_of(&self, w: WindowId) -> Option<NodeId> {
        self.tray_run(w).map(|(n, _)| n)
    }

    /// Where the tray of `w`'s tissue stands from `w`'s corner, and its
    /// size, on the plane: `in_tissues` drew the windows in by the margin
    /// from the tray, so it is theirs grown by as much.
    pub(crate) fn tray_from(&self, w: WindowId, placed: &[stroma_space::Placed]) -> Option<(f32, f32, f32, f32)> {
        let (_, run) = self.tray_run(w)?;
        let rect = |x: WindowId| placed.iter().find(|p| p.window == x).map(|p| p.rect);
        let own = rect(w)?;
        let r = tray_rect(run.iter().filter_map(|x| rect(*x)), self.space.settings.tissue_margin)?;
        Some(((r.x - own.x) as f32, (r.y - own.y) as f32, r.w as f32, r.h as f32))
    }

    /// A tray carried with the windows moved by hand, put at once.
    pub(crate) fn place_tray(&mut self, node: NodeId, at: [f32; 4]) {
        let s = &mut self.scene;
        num(s, node, Prop::OffsetX, at[0], None);
        num(s, node, Prop::OffsetY, at[1], None);
        num(s, node, Prop::Width, at[2], None);
        num(s, node, Prop::Height, at[3], None);
        if let Some(t) = self.tissues.trays.values_mut().find(|t| t.node == node) {
            t.at = at;
        }
    }

    /// The trays where the tissues' windows now are: new ones spread,
    /// gone ones draw back.
    pub(crate) fn place_tissues(&mut self, views: &[(stroma_space::MonitorId, Point, (f32, f32))], timing: Option<Timing>) {
        if self.space.tissues().is_empty() && self.tissues.trays.is_empty() {
            return;
        }
        let placed = self.space.arrange();
        let margin = self.space.settings.tissue_margin;
        let mut wanted: Vec<(WindowId, Vec<WindowId>, [f32; 4])> = Vec::new();
        for run in self.space.tissue_runs() {
            let rects: Vec<&stroma_space::Placed> = run.iter().filter_map(|w| placed.iter().find(|p| p.window == *w && !p.floating)).collect();
            if rects.len() != run.len() {
                continue;
            }
            let Some(&(_, view, origin)) = self.space.monitor_of_room(rects[0].room).and_then(|m| views.iter().find(|v| v.0 == m)) else { continue };
            let Some(r) = tray_rect(rects.iter().map(|p| p.rect), margin) else { continue };
            wanted.push((run[0], run, [origin.0 + (r.x - view.x) as f32, origin.1 + (r.y - view.y) as f32, r.w as f32, r.h as f32]));
        }
        let look = self.look;
        // The theme's primary: the background a step lighter, as Bioma's own
        // tissue, was lost on the wallpaper (Akusen 2026-12-16).
        let mut fill = look.tint;
        fill[3] = self.tissues.opacity.unwrap_or(OPACITY);
        let radius = look.radius + margin as f32;
        let fuse = Some(self.motion.moving);
        for (key, run, [x, y, w, h]) in &wanted {
            let s = &mut self.scene;
            match self.tissues.trays.get_mut(key) {
                Some(t) => {
                    num(s, t.node, Prop::OffsetX, *x, timing);
                    num(s, t.node, Prop::OffsetY, *y, timing);
                    num(s, t.node, Prop::Width, *w, timing);
                    num(s, t.node, Prop::Height, *h, timing);
                    t.at = [*x, *y, *w, *h];
                    t.run = run.clone();
                    num(s, t.node, Prop::Radius, radius, None);
                    col(s, t.node, Prop::Fill, fill);
                }
                None => {
                    // A line down the middle of the run, spreading out
                    // under the windows to hold them.
                    let n = s.create(Kind::Capsule, Role::None);
                    let _ = s.set(n, Prop::Overlay, Value::Bool(true), None);
                    let _ = s.set(n, Prop::Attach, Value::Text("corner".into()), None);
                    num(s, n, Prop::Stroke, 0.0, None);
                    num(s, n, Prop::Radius, radius, None);
                    col(s, n, Prop::Fill, fill);
                    num(s, n, Prop::OffsetX, x + w / 2.0, None);
                    num(s, n, Prop::Width, 0.0, None);
                    num(s, n, Prop::OffsetY, *y, None);
                    num(s, n, Prop::Height, *h, None);
                    num(s, n, Prop::OffsetX, *x, fuse);
                    num(s, n, Prop::Width, *w, fuse);
                    self.tissues.trays.insert(*key, Tray { node: n, run: run.clone(), at: [*x, *y, *w, *h] });
                }
            }
        }
        // Gone: drawn back to the middle line. Not one carried by hand: it
        // is out of its strip until it lands.
        let gone: Vec<WindowId> = self.tissues.trays.iter().filter(|(k, t)| !wanted.iter().any(|(w, _, _)| w == *k) && !t.run.iter().any(|w| self.space.is_lifted(*w))).map(|(k, _)| *k).collect();
        let close = self.motion.close;
        let until = Instant::now() + lasting(&close);
        for key in gone {
            let t = self.tissues.trays.remove(&key).expect("listed");
            let [x, _, w, _] = t.at;
            let s = &mut self.scene;
            num(s, t.node, Prop::OffsetX, x + w / 2.0, Some(close));
            num(s, t.node, Prop::Width, 0.0, Some(close));
            self.tissues.dying.push((t.node, until));
        }
    }

    /// Trays that have drawn back let go: whether any is still drawing back.
    pub(crate) fn tissues_dying(&mut self) -> bool {
        let now = Instant::now();
        let (gone, left): (Vec<_>, Vec<_>) = self.tissues.dying.drain(..).partition(|(_, t)| *t <= now);
        self.tissues.dying = left;
        for (n, _) in gone {
            self.scene.remove(n);
        }
        !self.tissues.dying.is_empty()
    }

    /// The shell's tissues (`tissue_look`): its padding the margin the
    /// windows are drawn in by, its opacity the tray's fill. The trays
    /// and their windows go there at once.
    pub fn tissue_look(&mut self, opacity: f64, padding: f64) {
        let opacity = opacity.clamp(0.0, 1.0) as f32;
        let padding = padding.clamp(0.0, 64.0);
        if self.tissues.opacity == Some(opacity) && self.space.settings.tissue_margin == padding {
            return;
        }
        self.tissues.opacity = Some(opacity);
        self.space.settings.tissue_margin = padding;
        self.arrange();
        self.backend.redraw();
    }

    /// The selection bound into a tissue (`bind`).
    pub(crate) fn bind(&mut self) {
        // A tissue is windows side by side in a strip: in a dwindle or
        // monocle zone there is no strip to lay them in (Akusen,
        // 2026-12-14: the key there says so, it does not just do nothing).
        let chosen = self.space.chosen();
        if let Some(layout) = chosen.iter().filter_map(|w| self.space.zone_of(*w)).map(|(_, _, l)| l).find(|l| *l != stroma_space::Layout::Scrolling) {
            crate::notice::tell(
                "Tissues work in scrolling only",
                &format!("These windows are laid out as {}: switch the room to scrolling to bind them into a tissue.", layout.name()),
            );
            return;
        }
        let was = self.space.selection().to_vec();
        if self.space.bind() {
            // Bound again by hand: no longer apart.
            self.tissues.apart.retain(|a| !a.windows.iter().any(|w| chosen.contains(w)));
            for w in was {
                self.ring_of(w);
            }
        }
    }

    /// The focused window's tissue unbound (`unbind`).
    pub(crate) fn unbind(&mut self) {
        if let Some(windows) = self.space.focused().and_then(|f| self.space.unbind(f)) {
            self.tissues.apart.push(Apart { windows, over: false });
        }
    }

    /// `w`, shown now or brought to another room, into the tissue its
    /// program is declared in (`[[tissue]]`): with the first window of each
    /// of its other programs that is in its room, in the order declared,
    /// where the one there first lies. The second window of a program, a
    /// dialog, a floating window and a room that does not scroll stay out.
    pub(crate) fn tissue_wanted(&mut self, w: WindowId) {
        self.tissue_wanted_among(w, &[]);
    }

    /// `tissue_wanted`, `arrived` the windows that came to the room with it:
    /// they go to one that was there.
    fn tissue_wanted_among(&mut self, w: WindowId, arrived: &[WindowId]) {
        if self.config.config().tissues.is_empty() {
            return;
        }
        let Some(room) = self.space.room_of(w) else { return };
        // The room's windows that may stand in one, the oldest first.
        let mut here: Vec<(WindowId, String)> = self
            .windows
            .iter()
            .filter(|(id, x)| {
                x.mapped
                    && !x.toplevel.is_dialog()
                    && self.space.place(**id).is_some_and(|p| p.room == room)
                    && self.space.zone_of(**id).is_some_and(|(_, _, l)| l == stroma_space::Layout::Scrolling)
            })
            .map(|(id, x)| (*id, x.toplevel.title_and_app().1))
            .collect();
        here.sort_unstable();
        let Some((_, app)) = here.iter().find(|(id, _)| *id == w) else { return };
        let Some(decl) = self.config.config().tissues.iter().find(|t| t.place_of(app).is_some()) else { return };
        // Each window's place in it asked once: its patterns are compiled
        // at every question.
        let places: Vec<(WindowId, usize)> = here.iter().filter_map(|(id, a)| Some((*id, decl.place_of(a)?))).collect();
        let members: Vec<WindowId> = (0..decl.apps.len())
            .filter_map(|i| {
                let of: Vec<WindowId> = places.iter().filter(|(_, at)| *at == i).map(|(id, _)| *id).collect();
                // The one in a tissue already, else the first opened.
                of.iter().find(|id| self.space.tissue_of(**id).is_some()).or(of.first()).copied()
            })
            .collect();
        if !members.contains(&w) {
            return;
        }
        // Unbound by hand they stay apart, until one of them has closed
        // and its program opened again.
        if self.tissues.apart.iter().any(|a| !a.over && a.windows.iter().any(|x| members.contains(x))) {
            return;
        }
        self.tissues.apart.retain(|a| !a.windows.iter().any(|x| members.contains(x)));
        let others = members.iter().copied().filter(|x| *x != w);
        let Some(anchor) = others.clone().find(|x| self.space.tissue_of(*x).is_some()).or(others.clone().filter(|x| !arrived.contains(x)).min()).or(others.min()) else { return };
        let name = decl.name.clone();
        if self.space.bind_beside(anchor, &members) {
            log::info!("tissue {name}: {members:?}");
            self.arrange();
        }
    }

    /// The configuration read again, `before` the tissues it declared: the
    /// windows already open of one that is new or changed go into it at
    /// once (Akusen 2026-12-16), in its order. A tissue holding a window
    /// bound by hand too keeps the order it has.
    pub(crate) fn tissues_declared(&mut self, before: &[stroma_config::TissueDecl]) {
        let changed: Vec<stroma_config::TissueDecl> = self.config.config().tissues.iter().filter(|t| !before.contains(t)).cloned().collect();
        if changed.is_empty() {
            return;
        }
        // The newest first, so that they gather where the oldest lies.
        let mut open: Vec<(WindowId, usize, usize)> = self
            .windows
            .iter()
            .filter(|(_, x)| x.mapped)
            .filter_map(|(id, x)| {
                let app = x.toplevel.title_and_app().1;
                let decl = self.config.config().tissues.iter().find(|t| t.place_of(&app).is_some())?;
                Some((*id, changed.iter().position(|t| t == decl)?, decl.place_of(&app)?))
            })
            .collect();
        open.sort_unstable_by(|a, b| b.cmp(a));
        for (w, decl, _) in &open {
            // Bound already, in another order: let go, to be bound in this.
            let places: Option<Vec<usize>> = self.space.tissue_of(*w).and_then(|t| t.iter().map(|x| open.iter().find(|(o, d, _)| o == x && d == decl).map(|(_, _, at)| *at)).collect());
            if places.is_some_and(|p| !p.is_sorted()) {
                self.space.unbind(*w);
            }
            self.tissue_wanted(*w);
        }
    }

    /// The room each window is in.
    pub(crate) fn rooms_now(&self) -> HashMap<WindowId, stroma_space::RoomId> {
        self.windows.keys().filter_map(|w| Some((*w, self.space.room_of(*w)?))).collect()
    }

    /// Windows sent to another room, by a key or in the overview: every one
    /// that is not where it was `before`, the selected ones too, goes into
    /// its tissue there.
    pub(crate) fn tissue_sent(&mut self, before: &HashMap<WindowId, stroma_space::RoomId>) {
        let mut moved: Vec<WindowId> = before.iter().filter(|(w, from)| self.space.room_of(**w).is_some_and(|r| r != **from)).map(|(w, _)| *w).collect();
        moved.sort_unstable();
        for w in &moved {
            self.tissue_wanted_among(*w, &moved);
        }
    }

    /// What was moved by hand let go: in another room, as sent there.
    pub(crate) fn tissue_landed(&mut self) {
        let before = std::mem::take(&mut self.tissues.before_lift);
        self.tissue_sent(&before);
    }

    /// A window closed or unmapped: those it was unbound from may be bound
    /// again when its program opens one.
    pub(crate) fn tissue_gone(&mut self, w: WindowId) {
        for a in &mut self.tissues.apart {
            let n = a.windows.len();
            a.windows.retain(|x| *x != w);
            a.over |= a.windows.len() != n;
        }
        self.tissues.apart.retain(|a| !a.windows.is_empty());
    }
}

/// A tray round its windows' rectangles (drawn in by `margin`): their
/// bounds grown by it. None for none.
fn tray_rect(rects: impl Iterator<Item = Rect>, margin: f64) -> Option<Rect> {
    let mut bounds: Option<(f64, f64, f64, f64)> = None;
    for r in rects {
        let b = bounds.get_or_insert((r.x, r.y, r.x + r.w, r.y + r.h));
        *b = (b.0.min(r.x), b.1.min(r.y), b.2.max(r.x + r.w), b.3.max(r.y + r.h));
    }
    let (x0, y0, x1, y1) = bounds?;
    Some(Rect::new(x0 - margin, y0 - margin, x1 - x0 + 2.0 * margin, y1 - y0 + 2.0 * margin))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tray_holds_its_windows_by_the_margin() {
        let a = Rect::new(2.0, 2.0, 100.0, 200.0);
        let b = Rect::new(106.0, 2.0, 100.0, 200.0);
        assert_eq!(tray_rect([a, b].into_iter(), 2.0), Some(Rect::new(0.0, 0.0, 208.0, 204.0)));
        assert_eq!(tray_rect(std::iter::empty(), 2.0), None);
    }
}
