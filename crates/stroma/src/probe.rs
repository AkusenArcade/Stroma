//! `stroma msg under [X Y]`: what Stroma takes to be at a point of the
//! screens (the pointer's, by default), and why, as lines of text. For
//! a press that reaches nothing it should: Rizoma's places deaf on the
//! second monitor until the window went to the other one and back
//! (Akusen, 2026-12-12), gone before anything could be looked at.
//!
//! It reads and changes nothing.

use smithay::{
    desktop::{WindowSurfaceType, layer_map_for_output},
    reexports::wayland_server::{Resource, protocol::wl_surface::WlSurface},
    wayland::{
        compositor::{SurfaceAttributes, get_parent, with_states},
        seat::WaylandFocus,
        shell::{wlr_layer::Layer, xdg::XdgPopupSurfaceData},
    },
};

use crate::App;

fn rect(r: [f64; 4]) -> String {
    format!("{:.0},{:.0} {:.0}×{:.0}", r[0], r[1], r[2], r[3])
}

fn inside(r: [f64; 4], x: f64, y: f64) -> bool {
    x >= r[0] && y >= r[1] && x < r[0] + r[2] && y < r[1] + r[3]
}

impl App {
    /// What a surface is: a window's, a layer surface (and whose), a
    /// popup, or only a client's.
    fn described(&self, surface: &WlSurface) -> String {
        let mut root = surface.clone();
        while let Some(p) = get_parent(&root) {
            root = p;
        }
        let pid = surface.client().and_then(|c| c.get_credentials(&self.server.handle).ok()).map_or(-1, |c| c.pid);
        let sub = if root == *surface { "" } else { "a subsurface of " };
        if let Some(id) = self.window_of(&root) {
            let (title, app_id) = self.title_of(&root);
            return format!("{sub}window {} ({app_id}, \"{title}\", pid {pid})", id);
        }
        for h in &self.heads {
            let map = layer_map_for_output(&h.output);
            if let Some(l) = map.layer_for_surface(&root, WindowSurfaceType::ALL) {
                return format!("{sub}layer surface \"{}\" ({:?}) on {}, pid {pid}", l.namespace(), l.layer(), h.output.name());
            }
        }
        if with_states(&root, |st| st.data_map.get::<XdgPopupSurfaceData>().is_some()) {
            return format!("{sub}popup of pid {pid}");
        }
        format!("{sub}surface {} of pid {pid}", root.id())
    }

    fn described_at(&self, t: &Option<(WlSurface, (f64, f64))>) -> String {
        match t {
            Some((s, at)) => format!("{}, its corner at {:.0},{:.0}", self.described(s), at.0, at.1),
            None => "nothing".into(),
        }
    }

    /// The report: a line a fact.
    pub(crate) fn under_report(&self, at: Option<[f64; 2]>) -> Vec<String> {
        let (x, y) = at.map_or(self.pointer, |p| (p[0], p[1]));
        let mut out = Vec::new();
        let head = self.head_at(x, y);
        let h = &self.heads[head];
        let (lx, ly) = h.local(x, y);
        let (view, drawn) = (self.view(head), self.drawn_view(head));
        out.push(format!("point {x:.0},{y:.0}: {} at {lx:.0},{ly:.0} (the pointer is at {:.0},{:.0})", h.output.name(), self.pointer.0, self.pointer.1));
        out.push(format!("camera {:.1},{:.1}, drawn at {:.1},{:.1}", view.x, view.y, drawn.x, drawn.y));

        // What has the pointer now, and what would.
        let pointer = self.server.seat.get_pointer();
        out.push(format!("pointer focus kept by Stroma: {}", self.described_at(&self.pointer_focus)));
        if let Some(p) = &pointer {
            let seat = p.current_focus().and_then(|f| f.wl_surface().map(|s| s.into_owned())).map_or("nothing".into(), |s| self.described(&s));
            out.push(format!("seat pointer: focus {seat}; grabbed {}", p.is_grabbed()));
        }
        let (target, window) = self.pointer_target(x, y);
        out.push(format!("pointer target here: {} (window {:?})", self.described_at(&target), window));
        out.push(format!("popup here: {}", self.described_at(&self.popup_under(x, y))));
        out.push(format!("window here (`under`): {}", self.under(x, y).map_or("none".into(), |(w, at)| format!("{w} at {:.0},{:.0}", at.0, at.1))));
        out.push(format!("zone line here: {}", self.border_at(x, y).map_or("none".into(), |(b, off)| format!("{:?} {off:.1} off", b.axis))));
        out.push(format!("window edge here: {}", self.edge_at(x, y).map_or("none".into(), |(w, e)| format!("window {w} {e:?}"))));
        out.push(format!(
            "state: overview {}, locked {}, scratchpad shown {:?}, dragging {:?}, moving {}, resizing {}, line dragged {}, buttons held back {:?}, layer keys {}",
            self.overview.open,
            self.lock.is_locked(),
            self.space.pad_shown().map(|m| m.0),
            self.dragging.map(|d| d.0),
            self.moving.is_some(),
            self.resizing.is_some(),
            self.zones.border.is_some(),
            self.suppressed_buttons,
            self.layer_keys.as_ref().map_or("none".into(), |s| self.described(s)),
        ));

        // Every layer surface of this head whose box holds the point.
        let map = layer_map_for_output(&h.output);
        for kind in [Layer::Overlay, Layer::Top, Layer::Bottom, Layer::Background] {
            for layer in map.layers_on(kind).rev() {
                let Some(geo) = map.layer_geometry(layer) else { continue };
                let size = layer.layer_surface().with_committed_state(|s| s.and_then(|s| s.size)).unwrap_or(geo.size);
                let b = [f64::from(geo.loc.x), f64::from(geo.loc.y), f64::from(size.w), f64::from(size.h)];
                if !inside(b, lx, ly) {
                    continue;
                }
                let local = ((lx - b[0]).floor() as i32, (ly - b[1]).floor() as i32);
                let takes = with_states(layer.wl_surface(), |st| st.cached_state.get::<SurfaceAttributes>().current().input_region.as_ref().is_none_or(|r| r.contains(local)));
                out.push(format!("layer {:?} \"{}\": {}, takes the point {takes}", kind, layer.namespace(), rect(b)));
            }
        }

        // Every window of this head, as the model places it and as it is
        // drawn, on the head's screen.
        let placed = self.space.arrange();
        let o = h.origin;
        for (id, w) in &self.windows {
            if self.head_of_window(*id) != head {
                continue;
            }
            let (title, app_id) = w.toplevel.title_and_app();
            let p = placed.iter().find(|p| p.window == *id);
            let model = p.map(|p| [p.rect.x - view.x, p.rect.y - view.y, p.rect.w, p.rect.h]);
            let zone = p.and_then(|p| p.zone).map(|z| [z.x - view.x, z.y - view.y, z.w, z.h]);
            let shown = self.scene.extent(w.frame.node).map(|e| [f64::from(e[0] - o.0), f64::from(e[1] - o.1), f64::from(e[2]), f64::from(e[3])]);
            let here = |r: Option<[f64; 4]>| r.map_or("-".to_owned(), |r| format!("{}{}", rect(r), if inside(r, lx, ly) { " (here)" } else { "" }));
            out.push(format!(
                "window {} {app_id} \"{title}\": mapped {}, floating {}, model {}, drawn {}, zone {}, its own size {:?}, its picture {:?}, asked {:?}, going to its zone {}",
                id,
                w.mapped,
                p.is_some_and(|p| p.floating),
                here(model),
                here(shown),
                here(zone),
                w.toplevel.geometry_size(),
                self.surfaces.shown_size(&w.toplevel.wl_surface().id()),
                w.asked,
                self.zones.going(*id),
            ));
        }
        out
    }
}
