//! What a run that ends badly leaves behind: a report where Genoma's
//! programs leave theirs (`$XDG_STATE_HOME/genoma/crashes`), written by the
//! same code (genoma-crash). Nothing is sent. `stroma crash` prints the last.
//!
//! The drawing thread gone ends the session: nothing would ever change on
//! the screens again, and the way out of a picture that stands still is not
//! one a person finds.

use std::{
    fmt::Write,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Mutex,
};

use smithay::reexports::calloop::{LoopHandle, channel};

use crate::App;

/// Which threads panicked, told to the loop once there is one.
pub struct Panics(channel::Channel<String>);

/// From here on a panic or a fatal signal is written down.
pub fn watch() -> Panics {
    let (tx, panics) = channel::channel::<String>();
    let tx = Mutex::new(tx);
    let untold = genoma_crash::install("stroma", env!("CARGO_PKG_VERSION"), &["crash", "--finish"], move |thread| {
        if let Ok(tx) = tx.lock() {
            let _ = tx.send(thread.to_owned());
        }
    });
    if let Some(report) = untold {
        log::warn!("the last run crashed: {}", report.display());
    }
    Panics(panics)
}

impl Panics {
    /// A thread that panics alone is written down and the session goes on,
    /// but for the one that draws.
    pub fn follow(self, events: &LoopHandle<'static, App>) -> Result<(), String> {
        let heard = events.insert_source(self.0, |e, _, app: &mut App| {
            if matches!(e, channel::Event::Msg(thread) if thread == "genoma-render") {
                attach(app);
                log::error!("the drawing thread is gone: ending");
                app.failed = true;
                app.exit = true;
            }
        });
        heard.map(|_| ()).map_err(|e| e.to_string())
    }
}

/// The monitors and windows, added to this run's report if they can still be
/// read: what crashed may have left them half changed.
pub fn attach(app: &App) {
    let shown = genoma_crash::expecting_panics(|| catch_unwind(AssertUnwindSafe(|| outline(app))));
    genoma_crash::attach("Monitors and windows (titles left out)", &shown.unwrap_or_else(|_| "could not be read".to_owned()));
}

fn outline(app: &App) -> String {
    let mut out = String::new();
    for h in &app.heads {
        let hdr = if app.backend.hdr_of(&h.name).is_some() { ", HDR" } else { "" };
        let _ = writeln!(out, "monitor {}: {}x{} at {:.2} Hz, scale {}{hdr}", h.name, h.mode.0, h.mode.1, f64::from(h.refresh) / 1e3, h.scale);
    }
    for w in app.window_records() {
        let [x, y, width, height] = w.rect;
        let _ = write!(out, "window {} {}: {width:.0}x{height:.0} at {x:.0},{y:.0} in room {}", w.id, w.app_id.as_deref().unwrap_or("(no app-id)"), w.room);
        for (is, word) in [(w.focused, "focused"), (w.floating, "floating"), (w.fullscreen, "fullscreen")] {
            if is {
                let _ = write!(out, ", {word}");
            }
        }
        out.push('\n');
    }
    out
}
