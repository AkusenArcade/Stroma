//! A monitor at the size of the device Steam streams it to (`[streaming]
//! match-client`): an ultrawide sent to a Steam Deck is a strip between two
//! black bands, and Steam sends the monitor, so a game made smaller does
//! not help. The monitor keeps its mode, which may well have none of the
//! device's shape: its picture is composed at the device's size, for
//! windows, games and what is sent alike, and shown in the middle of the
//! panel, black around it. The stream over, everything is as it was.
//!
//! When a stream begins and ends, and the device's size, Steam's log says
//! (crate::steam); which monitor, the cast Steam opens as it begins.

use std::time::Duration;

use stroma_space::WindowId;

use crate::{App, cast::Source, steam::News};

/// How long after a stream begins Steam's cast is waited for, before the
/// monitor is told from Steam's windows instead.
const CAST_WITHIN: Duration = Duration::from_secs(3);

struct Stream {
    device: String,
    /// The device's own size, when it says it; 16:9 when it does not
    /// (`wide`).
    size: Option<(u32, u32)>,
    /// Steam's process.
    steam: Option<i32>,
    /// The monitor streamed, once known.
    monitor: Option<String>,
}

#[derive(Default)]
pub struct Streaming {
    now: Option<Stream>,
    /// Counts the streams: a timer of one does nothing to the next.
    turn: u64,
    /// Steam's log is followed.
    followed: bool,
}

impl App {
    /// Steam's log followed, if there is a Steam (`tail`: a stream begun
    /// already too).
    pub(crate) fn follow_steam(&mut self, tail: bool) {
        use smithay::reexports::calloop::channel;
        if self.streaming.followed {
            return;
        }
        let (tell, news) = channel::channel::<News>();
        if !crate::steam::follow(tell, tail) {
            return;
        }
        let set = self.server.events.insert_source(news, |e, _, app: &mut App| {
            if let channel::Event::Msg(n) = e {
                app.steam_news(n);
            }
        });
        self.streaming.followed = set.is_ok();
    }

    fn steam_news(&mut self, news: News) {
        match news {
            News::Began { device, size, steam } => {
                log::info!("Steam streams to {device:?}, {}", size.map_or("which says no size".to_owned(), |(w, h)| format!("{w}×{h}")));
                let monitor = self.streaming.now.take().and_then(|s| s.monitor).or_else(|| self.steam_cast());
                let known = monitor.is_some();
                self.streaming.turn += 1;
                self.streaming.now = Some(Stream { device, size, steam, monitor });
                if known {
                    self.apply_streaming();
                } else {
                    self.await_steam_cast();
                }
            }
            News::Ended => {
                if self.streaming.now.take().is_some() {
                    log::info!("Steam's stream is over");
                    self.apply_streaming();
                }
            }
        }
    }

    /// The monitor a cast of Steam's shows now.
    fn steam_cast(&self) -> Option<String> {
        self.casting.casts.iter().find_map(|c| match &c.source {
            Source::Monitor(name) if self.casting.sessions.get(&c.session).is_some_and(|s| is_steam(&s.app_id)) => Some(name.clone()),
            _ => None,
        })
    }

    /// Steam opens no cast (it takes a game's picture by itself from the
    /// start): the monitor its window is on. Not while it is being chosen.
    fn await_steam_cast(&mut self) {
        use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
        let turn = self.streaming.turn;
        let set = self.server.events.insert_source(Timer::from_duration(CAST_WITHIN), move |_, _, app: &mut App| {
            if app.streaming.turn != turn || app.streaming.now.as_ref().is_none_or(|s| s.monitor.is_some()) {
                return TimeoutAction::Drop;
            }
            if app.casting.picking.is_some() {
                return TimeoutAction::ToDuration(CAST_WITHIN);
            }
            let on = app.steam_windows().into_iter().find(|id| app.windows[id].fullscreen).map_or_else(|| app.pointer_head(), |id| app.head_of_window(id));
            let name = app.heads[on].name.clone();
            app.stream_on(name);
            TimeoutAction::Drop
        });
        if let Err(e) = set {
            log::warn!("Steam's cast is not waited for: {e}");
        }
    }

    /// Steam is about to cast this monitor. It does as it starts too, with
    /// no stream: nothing comes of that.
    pub(crate) fn steam_casts(&mut self, app_id: &str, monitor: &str) {
        if is_steam(app_id) {
            // Steam installed since Stroma started.
            self.follow_steam(true);
            if self.streaming.now.is_some() {
                self.stream_on(monitor.to_owned());
            }
        }
    }

    fn stream_on(&mut self, monitor: String) {
        if let Some(s) = &mut self.streaming.now
            && s.monitor.as_ref() != Some(&monitor)
        {
            s.monitor = Some(monitor);
            self.apply_streaming();
        }
    }

    /// Each head at its own size, or at a stream's: as the stream and the
    /// config say now.
    pub(crate) fn apply_streaming(&mut self) {
        let c = self.config.config().streaming.clone();
        let wanted = self.streaming.now.as_ref().filter(|_| c.match_client).and_then(|s| {
            let own = c.size.map(|[w, h]| (w, h)).filter(|s| crate::steam::sensible(*s));
            let monitor = s.monitor.clone()?;
            let panel = self.heads.iter().find(|h| h.name == monitor).map(|h| crate::heads::turned(h.mode, h.transform))?;
            Some((monitor, own.or(s.size).unwrap_or_else(|| wide(panel)), s.device.clone()))
        });
        for i in 0..self.heads.len() {
            let size = wanted.as_ref().filter(|(m, ..)| *m == self.heads[i].name).map(|(_, s, _)| *s);
            if self.match_head(i, size) {
                match &wanted {
                    Some((m, (w, h), device)) if size.is_some() => log::info!("{m}: {w}×{h}, as {device:?} it is streamed to"),
                    _ => log::info!("{}: its own size again", self.heads[i].name),
                }
            }
        }
        // What is played, where it is seen: Big Picture opens on the
        // monitor the pointer is on (Akusen 2026-12-27: on the other one).
        for id in self.steam_windows() {
            if self.windows[&id].fullscreen {
                self.join_stream(id);
            }
        }
    }

    /// The head a stream shows, at the device's size.
    fn streamed_head(&self) -> Option<usize> {
        self.heads.iter().position(|h| h.matched.is_some())
    }

    /// A window of Steam's or of a game of its own, newly open or newly
    /// fullscreen while a stream is on: on the monitor streamed.
    pub(crate) fn join_stream(&mut self, id: WindowId) {
        let Some(head) = self.streamed_head() else { return };
        if self.space.room_of(id).is_none_or(|r| self.space.is_pad(r)) || self.head_of_window(id) == head || !self.is_steams(id) {
            return;
        }
        let Some(room) = self.space.active_room(self.heads[head].monitor) else { return };
        log::info!("window {id}: to {}, the monitor streamed", self.heads[head].name);
        self.space.send_window_to(id, room);
        self.space.focus(id);
        self.order();
        self.arrange();
        // The active monitor is the pointer's: it goes along.
        self.warp_to_focus();
        self.focus_keyboard();
    }

    fn steam_windows(&self) -> Vec<WindowId> {
        self.windows.iter().filter(|(_, w)| w.mapped).map(|(id, _)| *id).filter(|id| self.is_steams(*id)).collect()
    }

    /// Steam's own window, or one of a program Steam started.
    fn is_steams(&self, id: WindowId) -> bool {
        let app = self.windows[&id].toplevel.title_and_app().1;
        if is_steam(&app) || app.starts_with("steam_app_") {
            return true;
        }
        let steam = self.streaming.now.as_ref().and_then(|s| s.steam);
        steam.is_some_and(|s| self.pid_of(id).is_some_and(|p| crate::permissions::comes_from(p, s)))
    }
}

/// The largest 16:9 a panel holds: for a device that does not say its size,
/// what most have (Akusen 2026-12-27).
fn wide((w, h): (u32, u32)) -> (u32, u32) {
    // Even either way, as video is.
    let even = |v: u32| (v & !1).max(2);
    if u64::from(w) * 9 >= u64::from(h) * 16 { (even(h * 16 / 9), h) } else { (w, even(w * 9 / 16)) }
}

fn is_steam(app_id: &str) -> bool {
    app_id.eq_ignore_ascii_case("steam") || app_id == "com.valvesoftware.Steam"
}

#[cfg(test)]
mod tests {
    use super::wide;

    #[test]
    fn a_device_of_no_size_is_sixteen_by_nine() {
        assert_eq!(wide((3440, 1440)), (2560, 1440));
        assert_eq!(wide((2560, 1440)), (2560, 1440));
        assert_eq!(wide((1920, 1200)), (1920, 1080));
        assert_eq!(wide((1080, 1920)), (1080, 606));
    }
}
