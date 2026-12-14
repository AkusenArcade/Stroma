//! Every placement change, recorded so it can be walked back.

use crate::{RoomId, WindowId, scrolling::Spot};

/// Where a window is: its room, its zone, its spot in the zone's layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub room: RoomId,
    pub zone: usize,
    pub spot: Spot,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// From nowhere is opened, to nowhere is closed.
    Moved { window: WindowId, from: Option<Place>, to: Option<Place> },
    /// The column holding the window made wider or narrower (shares of
    /// its zone).
    Resized { window: WindowId, from: f64, to: f64 },
    /// A room changed as a whole: as it was (crate::undo).
    Room(crate::undo::Snapshot),
}

/// The transactions, oldest first. One action is one transaction, however
/// many windows it moved.
#[derive(Debug, Default)]
pub struct Log {
    done: Vec<Vec<Change>>,
    /// Transactions undone, the last undone last, each as it would be done
    /// again; a new change forgets them.
    undone: Vec<Vec<Change>>,
    /// Transactions recorded since the start, undone ones too: what
    /// changed, for whoever watches (the session written down).
    recorded: u64,
}

impl Log {
    /// How many transactions are kept: an evening's work, a few kilobytes.
    const KEPT: usize = 512;

    pub(crate) fn record(&mut self, changes: Vec<Change>) {
        if changes.is_empty() {
            return;
        }
        self.undone.clear();
        self.keep(changes);
    }

    fn keep(&mut self, changes: Vec<Change>) {
        if self.done.len() == Self::KEPT {
            self.done.remove(0);
        }
        self.done.push(changes);
        self.recorded += 1;
    }

    /// A transaction undone, kept to be done again.
    pub(crate) fn undid(&mut self, changes: Vec<Change>) {
        self.undone.push(changes);
    }

    /// The last transaction undone, to be done again.
    pub(crate) fn pop_undone(&mut self) -> Option<Vec<Change>> {
        self.undone.pop()
    }

    /// A transaction done again: undone again by the next undo, the others
    /// undone still there to be done.
    pub(crate) fn redid(&mut self, changes: Vec<Change>) {
        self.keep(changes);
    }

    /// Transactions recorded since the start.
    pub fn recorded(&self) -> u64 {
        self.recorded
    }

    /// What was said of `old` said of `new`: a tab took its place.
    pub(crate) fn rename(&mut self, old: crate::WindowId, new: crate::WindowId) {
        for change in self.done.iter_mut().chain(self.undone.iter_mut()).flatten() {
            match change {
                Change::Moved { window, .. } | Change::Resized { window, .. } if *window == old => *window = new,
                Change::Room(s) => s.rename(old, new),
                _ => {}
            }
        }
    }

    pub(crate) fn pop(&mut self) -> Option<Vec<Change>> {
        self.recorded += 1;
        self.done.pop()
    }

    pub fn len(&self) -> usize {
        self.done.len()
    }

    pub fn is_empty(&self) -> bool {
        self.done.is_empty()
    }
}
