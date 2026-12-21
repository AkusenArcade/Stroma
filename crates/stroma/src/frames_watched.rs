//! A window's pictures followed for the shell (Akusen 2026-12-21: Bioma's
//! game session cell). Stroma's alone: only the compositor sees when a
//! picture reached the monitor (crate::presentation, at its vertical
//! blank) and when the input it answers came in.
//!
//! A picture is counted when a commit brought the window a new buffer and
//! a head frame holding it is on screen. An input given to the window
//! (holding the keyboard) waits for the first such commit after it; the
//! time from the input to that picture on screen is told too. Each new
//! picture as it came is counted apart (`made`), shown or not: a program
//! with no vsync makes more than the monitor shows. Once a
//! second, what was gathered goes to the shell's streams (crate::ipc) as
//! [`stroma_ipc::Event::WindowFrames`], and only while the shell asks.

use std::time::Duration;

use smithay::{
    reexports::calloop::timer::{TimeoutAction, Timer},
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Clock, Monotonic},
    wayland::compositor::{BufferAssignment, SurfaceAttributes, with_states},
};
use stroma_space::WindowId;

use crate::App;

/// The window followed, and what was gathered of it since the last
/// second told.
pub struct Watched {
    pub window: WindowId,
    /// A commit brought it a new buffer not yet drawn into a head's frame,
    /// and the input it answers.
    fresh: bool,
    fresh_answers: Option<Duration>,
    /// Drawn into a head's frame not yet on screen: that head, and the
    /// input it answers.
    flying: Option<(usize, Option<Duration>)>,
    /// An input given to it that no commit has answered yet.
    waiting: Option<Duration>,
    /// When its last new picture reached the screen.
    last: Option<Duration>,
    /// When its last new picture came.
    last_made: Option<Duration>,
    frames: Vec<u32>,
    made: Vec<u32>,
    inputs: Vec<u32>,
    refresh: u32,
    /// The timer that tells each second is running.
    ticking: bool,
}

/// The monotonic clock's now, as wp-presentation's times are.
fn now() -> Duration {
    Clock::<Monotonic>::new().now().into()
}

fn micros(d: Duration) -> u32 {
    u32::try_from(d.as_micros()).unwrap_or(u32::MAX)
}

impl App {
    /// Follow `window`'s pictures, or none.
    pub(crate) fn watch_frames(&mut self, window: Option<WindowId>) -> Result<(), String> {
        let Some(window) = window else {
            if self.frames_watched.take().is_some() {
                log::info!("frames no longer followed");
            }
            return Ok(());
        };
        if !self.windows.contains_key(&window) {
            return Err(format!("no window {window}"));
        }
        let ticking = self.frames_watched.as_ref().is_some_and(|w| w.ticking);
        self.frames_watched = Some(Watched {
            window,
            fresh: false,
            fresh_answers: None,
            flying: None,
            waiting: None,
            last: None,
            last_made: None,
            frames: Vec::new(),
            made: Vec::new(),
            inputs: Vec::new(),
            refresh: 0,
            ticking,
        });
        log::info!("frames of window {window} followed");
        if !ticking {
            self.frames_tick();
        }
        Ok(())
    }

    /// Each second, what was gathered told, until nothing is followed or
    /// its window is gone.
    fn frames_tick(&mut self) {
        if let Some(w) = &mut self.frames_watched {
            w.ticking = true;
        }
        let r = self.server.events.insert_source(Timer::from_duration(Duration::from_secs(1)), |_, _, app: &mut App| {
            let Some(w) = &mut app.frames_watched else { return TimeoutAction::Drop };
            if !app.windows.contains_key(&w.window) {
                log::info!("window {} gone: its frames no longer followed", w.window);
                app.frames_watched = None;
                return TimeoutAction::Drop;
            }
            // A second with no picture: the next one after it is no
            // frame that long, the window was hidden or resting.
            if w.frames.is_empty() {
                w.last = None;
            }
            if w.made.is_empty() {
                w.last_made = None;
            }
            let told = stroma_ipc::Event::WindowFrames(stroma_ipc::WindowFrames {
                window: w.window,
                frames: std::mem::take(&mut w.frames),
                inputs: std::mem::take(&mut w.inputs),
                refresh: w.refresh,
                made: std::mem::take(&mut w.made),
            });
            app.subscribers.tell_shell(&told);
            TimeoutAction::ToDuration(Duration::from_secs(1))
        });
        if let Err(e) = r {
            log::error!("following frames: {e}");
            self.frames_watched = None;
        }
    }

    /// A commit of window `id`'s root `root`: before its buffer is taken.
    pub(crate) fn frames_committed(&mut self, id: WindowId, root: &WlSurface) {
        let Some(w) = self.frames_watched.as_mut().filter(|w| w.window == id) else { return };
        let new = with_states(root, |s| matches!(s.cached_state.get::<SurfaceAttributes>().current().buffer, Some(BufferAssignment::NewBuffer(_))));
        if new {
            let at = now();
            if let Some(last) = w.last_made {
                w.made.push(micros(at.saturating_sub(last)));
            }
            w.last_made = Some(at);
            w.fresh = true;
            if w.fresh_answers.is_none() {
                w.fresh_answers = w.waiting.take();
            }
        }
    }

    /// An input as a device gives it: given to the window followed, if it
    /// holds the keyboard. Releases are their presses' answer, not asked.
    pub(crate) fn frames_input(&mut self, input: &stroma_ipc::Input) {
        use stroma_ipc::Input as I;
        let Some(window) = self.frames_watched.as_ref().map(|w| w.window) else { return };
        let asks = matches!(
            input,
            I::Key { pressed: true, .. } | I::Button { pressed: true, .. } | I::Motion { .. } | I::Relative { .. } | I::Axis { .. } | I::HAxis { .. } | I::Scroll { .. }
        );
        if !asks || self.keyboard_window() != Some(window) {
            return;
        }
        if let Some(w) = &mut self.frames_watched
            && w.waiting.is_none()
        {
            w.waiting = Some(now());
        }
    }

    /// Head `head` drew `roots` into its frame: the window's new picture
    /// with them is on its way to the screen.
    pub(crate) fn frames_drawn(&mut self, head: usize, roots: &[WlSurface]) {
        let Some(w) = &self.frames_watched else { return };
        let Some(win) = self.windows.get(&w.window) else { return };
        if !roots.contains(win.toplevel.wl_surface()) {
            return;
        }
        let refresh = self.heads[head].refresh;
        let Some(w) = &mut self.frames_watched else { return };
        if refresh > 0 {
            w.refresh = u32::try_from(1_000_000_000i64 / i64::from(refresh)).unwrap_or(0);
        }
        if w.fresh {
            w.fresh = false;
            w.flying = Some((head, w.fresh_answers.take()));
        }
    }

    /// Head `head`'s frame on screen at `time`.
    pub(crate) fn frames_presented(&mut self, head: usize, time: Option<Duration>) {
        let Some(w) = &mut self.frames_watched else { return };
        let Some((on, answers)) = w.flying else { return };
        if on != head {
            return;
        }
        w.flying = None;
        let at = time.unwrap_or_else(now);
        if let Some(last) = w.last {
            w.frames.push(micros(at.saturating_sub(last)));
        }
        w.last = Some(at);
        if let Some(input) = answers {
            w.inputs.push(micros(at.saturating_sub(input)));
        }
    }
}
