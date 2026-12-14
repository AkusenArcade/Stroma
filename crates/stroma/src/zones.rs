//! Zones as Stroma shows them (the model is stroma-space's `zones`): a
//! room's preset, from the config or a key; a window cut at its zone's
//! edge where its strip goes on past it; the lines between zones, taken by
//! hand to give one more room.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use genoma_scene::NodeId;
use smithay::input::pointer::CursorIcon;
use stroma_config::{Split, ZoneDecl, ZoneSize};
use stroma_space::{Axis, Border, Length, Placed, Plan, Point, Preset, Rect, RoomId, WindowId, ZonePlan};

use crate::{App, app::lasting};

/// How near a line between two zones the pointer takes it: what the
/// windows' own edges (crate::resize) leave of the gap, or this.
const NEAR: f64 = 4.0;

/// What Stroma keeps of the zones.
#[derive(Default)]
pub struct Zones {
    /// The line dragged, and how far from it the pointer took it.
    pub(crate) border: Option<(Border, f64)>,
    /// Where each window's zone was, from its room's corner.
    was: HashMap<WindowId, (RoomId, Option<[i64; 4]>)>,
    /// Windows on their way to a zone, not cut at its edge until then.
    going: HashMap<WindowId, Instant>,
    /// A window pressed, and where: let go there, it may change places.
    pub(crate) pressed: Option<(WindowId, (f64, f64))>,
}

impl Zones {
    /// A window just opened grows from where it does, not cut.
    pub(crate) fn opened(&mut self, w: WindowId, lasts: Duration) {
        self.going.insert(w, Instant::now() + lasts);
    }

    /// Whether a window is still on its way to its zone, drawn uncut.
    pub(crate) fn going(&self, w: WindowId) -> bool {
        self.going.contains_key(&w)
    }
}

/// A preset of the config's as the space has it.
pub(crate) fn preset_of(name: &str, p: &stroma_config::Preset) -> Preset {
    let axis = |s: Split| match s {
        Split::Columns => Axis::Horizontal,
        Split::Rows => Axis::Vertical,
    };
    fn parts(zones: &[ZoneDecl], axis: &dyn Fn(Split) -> Axis) -> Vec<(Length, Plan)> {
        zones
            .iter()
            .map(|z| {
                let length = match z.size {
                    ZoneSize::Share(s) => Length::Share(s),
                    ZoneSize::Pixels(p) => Length::Exact(p),
                };
                let plan = if z.zones.is_empty() {
                    Plan::Zone(ZonePlan {
                        layout: z.layout.map(crate::app::layout_of),
                        axis: z.axis.map(|a| match a {
                            stroma_config::Axis::Horizontal => Axis::Horizontal,
                            stroma_config::Axis::Vertical => Axis::Vertical,
                        }),
                        column: z.column,
                        holds: z.holds,
                        swaps: z.swaps,
                        main: z.main,
                    })
                } else {
                    Plan::Split { axis: axis(z.split), parts: parts(&z.zones, axis) }
                };
                (length, plan)
            })
            .collect()
    }
    Preset { name: name.to_owned(), whole: Plan::Split { axis: axis(p.split), parts: parts(&p.zones, &axis) } }
}

/// A preset of the space's as the config has it.
fn written(p: &Preset) -> stroma_config::Preset {
    fn zone(length: &Length, plan: &Plan) -> ZoneDecl {
        let size = match length {
            // To the thousandth: what a hand dragged.
            Length::Share(s) => ZoneSize::Share((s * 1000.0).round().max(1.0) / 1000.0),
            Length::Exact(p) => ZoneSize::Pixels(*p),
        };
        match plan {
            Plan::Zone(z) => ZoneDecl {
                size,
                layout: z.layout.map(|l| match l {
                    stroma_space::Layout::Scrolling => stroma_config::RoomLayout::Scrolling,
                    stroma_space::Layout::Dwindle => stroma_config::RoomLayout::Dwindle,
                    stroma_space::Layout::Monocle => stroma_config::RoomLayout::Monocle,
                    stroma_space::Layout::Reference => stroma_config::RoomLayout::Reference,
                }),
                axis: z.axis.map(|a| match a {
                    Axis::Horizontal => stroma_config::Axis::Horizontal,
                    Axis::Vertical => stroma_config::Axis::Vertical,
                }),
                column: z.column,
                holds: z.holds,
                swaps: z.swaps,
                main: z.main,
                ..ZoneDecl::default()
            },
            Plan::Split { axis, parts } => ZoneDecl { size, split: split(*axis), zones: parts.iter().map(|(l, p)| zone(l, p)).collect(), ..ZoneDecl::default() },
        }
    }
    fn split(axis: Axis) -> Split {
        match axis {
            Axis::Horizontal => Split::Columns,
            Axis::Vertical => Split::Rows,
        }
    }
    match &p.whole {
        Plan::Split { axis, parts } => stroma_config::Preset { split: split(*axis), zones: parts.iter().map(|(l, p)| zone(l, p)).collect() },
        whole => stroma_config::Preset { split: Split::Columns, zones: vec![zone(&Length::Share(1.0), whole)] },
    }
}

/// Windows past their zone's edge: which are drawn cut, and to what.
pub(crate) struct Cuts {
    /// Those no part of is seen.
    pub hidden: HashSet<NodeId>,
    /// Those partly seen, by zone: its area on the head (x0, y0, x1, y1).
    pub parts: Vec<([f32; 4], HashSet<NodeId>)>,
}

impl Cuts {
    pub fn all(&self) -> HashSet<NodeId> {
        self.parts.iter().flat_map(|(_, n)| n.iter().copied()).chain(self.hidden.iter().copied()).collect()
    }
}

impl App {
    /// A room divided as the preset of this name says; whole, by "none".
    pub(crate) fn give_preset(&mut self, room: RoomId, name: &str) {
        if name == "none" {
            self.space.set_room_preset(room, None);
            return;
        }
        match self.config.config().presets.get(name).map(|p| preset_of(name, p)) {
            Some(p) => self.space.set_room_preset(room, Some(&p)),
            None => log::warn!("no preset `{name}`"),
        }
    }

    /// `room-preset`: the room the focus is in given a preset by name, or
    /// the one after or before its own (whole is one of them).
    pub(crate) fn room_preset(&mut self, to: &str) {
        let Some(room) = self.space.current_room() else { return };
        let now = self.space.room(room).and_then(|r| r.preset()).map(str::to_owned);
        let names: Vec<String> = std::iter::once("none".to_owned()).chain(self.config.config().presets.keys().cloned()).collect();
        let at = now.as_ref().and_then(|n| names.iter().position(|x| x == n)).unwrap_or(0) as isize;
        let step = |by: isize| names[(at + by).rem_euclid(names.len() as isize) as usize].clone();
        let name = match to {
            "next" => step(1),
            "prev" => step(-1),
            name => name.to_owned(),
        };
        log::info!("room {}: preset {name}", room.0);
        self.give_preset(room, &name);
    }

    /// `save-preset`: how the room the focus is in is divided now, kept
    /// under a name, and its preset from here.
    pub(crate) fn save_preset(&mut self, name: &str) {
        let Some(room) = self.space.current_room() else { return };
        if !stroma_config::is_preset_name(name) {
            log::error!("save-preset `{name}`: letters, figures, - and _, and not none, next or prev");
            return;
        }
        let Some(preset) = self.space.name_preset(room, name) else { return };
        let written = written(&preset);
        let main = self.config.path().to_owned();
        match stroma_config::save_preset(&main, name, &written) {
            Ok(()) => log::info!("room {}: saved as preset {name}", room.0),
            Err(e) => log::error!("save-preset {name}: {e}"),
        }
    }

    /// The window a dialog is of.
    pub(crate) fn parent_window(&self, parent: crate::window::Parent) -> Option<WindowId> {
        match parent {
            crate::window::Parent::Surface(s) => self.window_of(&s),
            crate::window::Parent::X11(id) => self.windows.iter().find(|(_, w)| w.toplevel.x11().is_some_and(|x| x.window_id() == id)).map(|(id, _)| *id),
        }
    }

    /// The presets changed in the config: the rooms divided by those that
    /// did are divided again.
    pub(crate) fn presets_changed(&mut self, before: &std::collections::BTreeMap<String, stroma_config::Preset>) {
        let rooms: Vec<(RoomId, String)> = self.space.monitors().iter().flat_map(|m| m.rooms().iter().copied()).filter_map(|r| Some((r, self.space.room(r)?.preset()?.to_owned()))).collect();
        for (room, name) in rooms {
            let now = self.config.config().presets.get(&name).cloned();
            if now.as_ref() != before.get(&name) {
                self.give_preset(room, if now.is_some() { &name } else { "none" });
            }
        }
    }

    /// The windows as they are placed: one in another zone than it was
    /// travels there, uncut until it has arrived.
    pub(crate) fn note_zones(&mut self, placed: &[Placed], moving: bool) {
        let until = Instant::now() + lasting(&self.motion.moving);
        let mut now = HashMap::with_capacity(placed.len());
        for p in placed.iter().filter(|p| !p.floating && !p.over) {
            let corner = self.space.room_rect(p.room).map_or((0.0, 0.0), |r| (r.x, r.y));
            let zone = p.zone.map(|z| [z.x - corner.0, z.y - corner.1, z.w, z.h].map(|v| v.round() as i64));
            if moving && self.zones.was.get(&p.window).is_some_and(|w| *w != (p.room, zone)) {
                self.zones.going.insert(p.window, until);
            }
            now.insert(p.window, (p.room, zone));
        }
        self.zones.was = now;
    }

    /// Whether a window is still on its way to a zone: a frame more.
    pub(crate) fn zones_settle(&mut self, now: Instant) -> bool {
        self.zones.going.retain(|_, until| *until > now);
        !self.zones.going.is_empty()
    }

    /// The windows of a head's divided rooms past their zones' edges.
    pub(crate) fn zone_cuts(&self, head: usize) -> Cuts {
        let mut cuts = Cuts { hidden: HashSet::new(), parts: Vec::new() };
        let h = &self.heads[head];
        let view = self.drawn_view(head);
        let o = h.origin;
        let mut by_zone: Vec<(Rect, HashSet<NodeId>)> = Vec::new();
        for p in self.space.arrange() {
            // A thumbnail is drawn apart, small (crate::reference).
            if p.thumb.is_some() {
                if let Some(win) = self.windows.get(&p.window) {
                    cuts.hidden.insert(win.frame.node);
                }
                continue;
            }
            let Some(area) = p.zone else { continue };
            if self.space.monitor_of_room(p.room) != Some(h.monitor) || self.zones.going.contains_key(&p.window) {
                continue;
            }
            let Some(win) = self.windows.get(&p.window).filter(|w| w.mapped) else { continue };
            let Some(e) = self.scene.extent(win.frame.node) else { continue };
            let (x, y) = (f64::from(e[0] - o.0) + view.x, f64::from(e[1] - o.1) + view.y);
            let (w, ht) = (f64::from(e[2]), f64::from(e[3]));
            let inside = x >= area.x - 1.0 && y >= area.y - 1.0 && x + w <= area.x + area.w + 1.0 && y + ht <= area.y + area.h + 1.0;
            if inside {
                continue;
            }
            let out = x >= area.x + area.w || y >= area.y + area.h || x + w <= area.x || y + ht <= area.y;
            if out {
                cuts.hidden.insert(win.frame.node);
                continue;
            }
            match by_zone.iter_mut().find(|(a, _)| *a == area) {
                Some((_, nodes)) => {
                    nodes.insert(win.frame.node);
                }
                None => by_zone.push((area, HashSet::from([win.frame.node]))),
            }
        }
        for (a, nodes) in by_zone {
            let (x, y) = ((a.x - view.x) as f32, (a.y - view.y) as f32);
            cuts.parts.push(([x, y, x + a.w as f32, y + a.h as f32], nodes));
        }
        cuts
    }

    /// Whether a window's zone shows it at a point of a head.
    pub(crate) fn zone_shows(&self, w: WindowId, head: usize, lx: f64, ly: f64) -> bool {
        let Some(area) = self.space.arrange().into_iter().find(|p| p.window == w).and_then(|p| p.zone) else { return true };
        let view = self.drawn_view(head);
        area.contains(Point { x: lx + view.x, y: ly + view.y })
    }

    /// The line between two zones at a point of the screens, if a hand can
    /// move it.
    pub(crate) fn border_at(&self, x: f64, y: f64) -> Option<(Border, f64)> {
        use smithay::wayland::shell::wlr_layer::Layer;
        if self.overview.open || self.lock.is_locked() {
            return None;
        }
        let head = self.head_at(x, y);
        let (lx, ly) = self.heads[head].local(x, y);
        let monitor = self.heads[head].monitor;
        if self.fullscreen_on(head) || self.space.pad_shown() == Some(monitor) {
            return None;
        }
        let room = self.space.active_room(monitor)?;
        let view = self.view(head);
        let p = Point { x: lx + view.x, y: ly + view.y };
        let found = self.space.borders(room).into_iter().find_map(|b| {
            let (off, along, from, len) = match b.axis {
                Axis::Horizontal => (p.x - b.line.x, p.y, b.line.y, b.line.h),
                Axis::Vertical => (p.y - b.line.y, p.x, b.line.x, b.line.w),
            };
            (off.abs() <= NEAR && along >= from && along <= from + len).then_some((b, off))
        })?;
        // Under a floating window, or a bar, it is theirs.
        let over = self.space.window_at(p).is_some_and(|w| self.space.is_floating(w));
        if over || crate::layers::under(&self.heads[head].output, lx, ly, &[Layer::Overlay, Layer::Top]).is_some() || self.popup_under(x, y).is_some() {
            return None;
        }
        Some(found)
    }

    /// The shape the pointer takes over a line.
    pub(crate) fn border_cursor(b: &Border) -> CursorIcon {
        match b.axis {
            Axis::Horizontal => CursorIcon::EwResize,
            Axis::Vertical => CursorIcon::NsResize,
        }
    }

    /// The line dragged, where the pointer is now.
    pub(crate) fn border_motion(&mut self, x: f64, y: f64) {
        let Some((b, off)) = self.zones.border.clone() else { return };
        let head = self.head_at(x, y);
        let (lx, ly) = self.heads[head].local(x, y);
        let view = self.view(head);
        let at = match b.axis {
            Axis::Horizontal => lx + view.x,
            Axis::Vertical => ly + view.y,
        };
        self.space.move_border(&b, at - off);
        self.arrange();
    }

    /// A window chosen by a press in a zone that swaps: it and
    /// the main zone's change places. The pointer goes with it.
    pub(crate) fn chosen(&mut self, w: WindowId) -> bool {
        if !self.space.swap_in(w) {
            return false;
        }
        self.focus_keyboard();
        self.arrange();
        if self.config.config().input.warp {
            self.warp_to_focus();
        }
        true
    }
}
