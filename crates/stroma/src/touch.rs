//! Touch screens: each finger told to the surface under it as it lands
//! (`wl_touch`), and followed by it until it lifts, wherever it goes. A
//! finger on a window focuses it, as a press does. The screen a touch
//! device lies on is the config's (`[input.touch] map-to-output`).

use std::collections::HashMap;

use smithay::{
    backend::input::InputTime,
    input::touch::{DownEvent, MotionEvent, UpEvent},
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::SERIAL_COUNTER,
};

use crate::App;

/// Where a finger landed: the surface and its corner, if any.
type Landed = Option<(WlSurface, (f64, f64))>;

/// The fingers down, by slot.
#[derive(Default)]
pub struct Fingers(HashMap<u32, Landed>);

impl App {
    /// The head a touch screen lies on: the config's, else the first.
    pub(crate) fn touch_head(&self) -> usize {
        let wanted = self.config.config().input.touch.map_to_output.clone();
        wanted.and_then(|n| self.heads.iter().position(|h| h.name == n)).unwrap_or(0)
    }

    pub(crate) fn touch_down(&mut self, slot: u32, x: f64, y: f64, time: u32) {
        let Some(touch) = self.server.seat.get_touch() else { return };
        let (x, y) = self.touched_at(x, y);
        let target = if self.lock.is_locked() {
            let head = self.head_at(x, y);
            let corner = (f64::from(self.heads[head].at.0), f64::from(self.heads[head].at.1));
            self.lock.surface_on(&self.heads[head].output).cloned().map(|s| (s, corner))
        } else {
            let (target, window) = self.pointer_target(x, y);
            // A finger on a window focuses it, as a press does.
            if let Some(id) = window {
                self.space.focus(id);
                self.layer_keys = None;
                self.focus_keyboard();
                self.arrange();
            }
            target
        };
        self.fingers.0.insert(slot, target.clone());
        let event = DownEvent { slot: Some(slot).into(), location: (x, y).into(), serial: SERIAL_COUNTER.next_serial(), time: InputTime::from_millis(time) };
        let target = target.map(|(s, at)| (self.pointed(s), at.into()));
        touch.down(self, target, &event);
    }

    pub(crate) fn touch_motion(&mut self, slot: u32, x: f64, y: f64, time: u32) {
        let Some(touch) = self.server.seat.get_touch() else { return };
        let (x, y) = self.touched_at(x, y);
        let focus = self.fingers.0.get(&slot).cloned().flatten();
        let focus = focus.map(|(s, at)| (self.pointed(s), at.into()));
        touch.motion(self, focus, &MotionEvent { slot: Some(slot).into(), location: (x, y).into(), time: InputTime::from_millis(time) });
    }

    pub(crate) fn touch_up(&mut self, slot: u32, time: u32) {
        let Some(touch) = self.server.seat.get_touch() else { return };
        self.fingers.0.remove(&slot);
        touch.up(self, &UpEvent { slot: Some(slot).into(), serial: SERIAL_COUNTER.next_serial(), time: InputTime::from_millis(time) });
    }

    pub(crate) fn touch_frame(&mut self) {
        if let Some(touch) = self.server.seat.get_touch() {
            touch.frame(self);
        }
    }

    pub(crate) fn touch_cancel(&mut self) {
        self.fingers.0.clear();
        if let Some(touch) = self.server.seat.get_touch() {
            touch.cancel(self);
        }
    }
}
