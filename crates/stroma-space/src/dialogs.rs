//! Dialogs over the windows they belong to. A floating window raised
//! (focused) goes on top of its room's stack; a dialog of it must stay
//! over it, or the dialog it is waiting on is hidden and out of reach (a
//! file chooser's "replace?" under the chooser, Akusen 2026-12-14).

use std::collections::{HashMap, HashSet};

use crate::{Rect, Space, WindowId};

impl Space {
    /// `w` a dialog of `parent` (None: of none). While both float in one
    /// room, `w` is stacked over `parent` and raised with it.
    pub fn set_parent(&mut self, w: WindowId, parent: Option<WindowId>) {
        match parent.filter(|p| *p != w) {
            Some(p) => {
                self.dialogs.insert(w, p);
            }
            None => {
                self.dialogs.remove(&w);
            }
        }
        self.dialogs_over();
    }

    /// The window `w` is a dialog of, if any.
    pub fn parent_of(&self, w: WindowId) -> Option<WindowId> {
        self.dialogs.get(&w).copied()
    }

    /// Whether `w` is a dialog of `of`, or of a dialog of it, both in one
    /// room.
    pub fn is_dialog_of(&self, w: WindowId, of: WindowId) -> bool {
        let mut seen = HashSet::from([w]);
        let mut up = self.parent_of(w);
        while let Some(p) = up.filter(|p| seen.insert(*p)) {
            if p == of {
                return self.room_of(w).is_some() && self.room_of(w) == self.room_of(of);
            }
            up = self.parent_of(p);
        }
        false
    }

    /// Every room's floating stack with each dialog over the window it
    /// belongs to.
    pub(crate) fn dialogs_over(&mut self) {
        if self.dialogs.is_empty() {
            return;
        }
        let dialogs = &self.dialogs;
        for r in self.rooms.values_mut() {
            if r.floating.len() > 1 {
                r.floating = kept_over(&r.floating, dialogs);
            }
        }
    }
}

/// `stack` (bottom first) with every window's dialogs right over it, in
/// the order they had, theirs over them in turn; the windows that are no
/// dialog of one here keep their order. A cycle (no window at its root)
/// keeps its order, on top.
fn kept_over(stack: &[(WindowId, Rect)], dialogs: &HashMap<WindowId, WindowId>) -> Vec<(WindowId, Rect)> {
    let here: HashSet<WindowId> = stack.iter().map(|(w, _)| *w).collect();
    let up = |w: WindowId| dialogs.get(&w).copied().filter(|p| *p != w && here.contains(p));
    let mut out: Vec<(WindowId, Rect)> = Vec::with_capacity(stack.len());
    let mut done: HashSet<WindowId> = HashSet::with_capacity(stack.len());
    // Depth first: popped in stack order, each followed by its own.
    let mut todo: Vec<WindowId> = stack.iter().rev().map(|(w, _)| *w).filter(|w| up(*w).is_none()).collect();
    while let Some(w) = todo.pop() {
        if !done.insert(w) {
            continue;
        }
        out.extend(stack.iter().find(|(x, _)| *x == w).copied());
        todo.extend(stack.iter().rev().map(|(x, _)| *x).filter(|x| up(*x) == Some(w)));
    }
    out.extend(stack.iter().filter(|(x, _)| !done.contains(x)).copied());
    out
}
