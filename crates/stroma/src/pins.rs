//! The pinned windows as Stroma shows them (the model is stroma-space's
//! `pins`): a video put aside, over the windows, a fullscreen game and the
//! scratchpad, in every room of its monitor; under the shell's own
//! surfaces. A browser's picture-in-picture is pinned by itself
//! (stroma_config::is_picture_in_picture), any other window by
//! `toggle-pinned`.

use std::collections::HashSet;

use genoma_render::DrawList;
use genoma_scene::NodeId;
use stroma_space::WindowId;

use crate::App;

impl App {
    /// A window pinned, or let go into the room shown.
    pub(crate) fn toggle_pinned(&mut self, id: WindowId) {
        let asked = self.space.toggle_pinned(id);
        log::info!("window {id}: {}", if self.space.is_pinned(id) { "pinned" } else { "pinned no more" });
        let Some(win) = self.windows.get_mut(&id) else { return };
        // Placed by hand: a title it is given late leaves it.
        win.shown = None;
        win.asked = None;
        win.asked_place = None;
        // Small, from a tile's size.
        if let Some(s) = asked.filter(|_| !win.fullscreen) {
            let to = (s.w.round() as i32, s.h.round() as i32);
            win.asked = Some(to);
            win.toplevel.ask(to, (0, 0));
            win.toplevel.send();
        }
        self.ring_of(id);
    }

    /// Whether a window asking to come forward is only a video put aside,
    /// or one pinned by a rule just opened: Firefox asks for the keys as it
    /// opens its picture-in-picture, taken from the page being read.
    pub(crate) fn put_aside(&self, id: WindowId) -> bool {
        self.space.is_pinned(id)
            && self.windows.get(&id).is_some_and(|w| {
                stroma_config::is_picture_in_picture(&w.toplevel.title_and_app().0) || !w.mapped || w.shown.is_some_and(|t| t.elapsed() < crate::app::LATE_TITLE)
            })
    }

    /// The scene's nodes of every pinned window.
    pub(crate) fn pinned_nodes(&self) -> HashSet<NodeId> {
        if !self.space.any_pinned() {
            return HashSet::new();
        }
        self.windows.iter().filter(|(id, _)| self.space.is_pinned(**id)).map(|(_, w)| w.frame.node).collect()
    }

    /// A head's pinned windows, `alpha` of them.
    pub(crate) fn draw_pinned(&mut self, list: &mut DrawList, head: usize, alpha: f32) {
        if alpha <= 0.0 {
            return;
        }
        let here: HashSet<NodeId> =
            self.windows.iter().filter(|(id, w)| w.mapped && self.space.is_pinned(**id) && self.head_of_window(**id) == head).map(|(_, w)| w.frame.node).collect();
        if here.is_empty() {
            return;
        }
        let o = self.heads[head].origin;
        let others: HashSet<NodeId> = self.stacked.iter().copied().filter(|n| !here.contains(n)).collect();
        let part = self.scene.draw_list_without(1.0, &others).shifted(o.0, o.1);
        list.split();
        if alpha < 1.0 {
            let (w, h) = (self.heads[head].size.0 as f32, self.heads[head].size.1 as f32);
            crate::layers::faded(list, part, alpha, [0.0, 0.0, w, h]);
        } else {
            list.append(part);
        }
    }
}
