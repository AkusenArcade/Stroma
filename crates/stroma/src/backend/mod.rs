//! Where frames go and input comes from: a window in the session around
//! (nested), nowhere at all (headless, for tests), or the screens themselves,
//! from a virtual terminal (tty).

pub mod edid;
pub mod headless;
pub mod nested;
pub mod pipeline;
pub mod tty;

use std::time::Instant;

pub enum Backend {
    Nested(Box<nested::Nested>),
    Headless(headless::Headless),
    Tty(Box<tty::Tty>),
}

impl Backend {
    pub fn name(&self) -> &'static str {
        match self {
            Backend::Nested(_) => "nested",
            Backend::Headless(_) => "headless",
            Backend::Tty(_) => "tty",
        }
    }

    /// The monitors are on. Nested they always are.
    pub fn powered(&self) -> bool {
        match self {
            Backend::Tty(t) => t.powered(),
            Backend::Headless(h) => h.powered(),
            Backend::Nested(_) => true,
        }
    }

    /// Nothing Stroma drew is on any monitor, and nothing will be before
    /// its next frame: they are off, or another terminal has them.
    pub fn unseen(&self) -> bool {
        match self {
            Backend::Tty(t) => t.unseen(),
            Backend::Headless(h) => h.unseen(),
            Backend::Nested(_) => false,
        }
    }

    /// The monitors powered off or on; nested there are none of Stroma's
    /// own to power.
    pub fn power(&mut self, on: bool, renderer: &genoma_render::Renderer) {
        match self {
            Backend::Tty(t) => t.power(on, renderer),
            Backend::Headless(h) => h.power(on),
            Backend::Nested(_) => log::info!("power-monitors {}: no monitors of Stroma's own here", if on { "on" } else { "off" }),
        }
    }

    /// A monitor in HDR: its SDR white and what its EDID says. None for
    /// SDR, and for every monitor nested or headless.
    pub fn hdr_of(&self, name: &str) -> Option<(f32, edid::Hdr)> {
        match self {
            Backend::Tty(t) => t.hdr_of(name),
            Backend::Headless(h) => h.hdr_of(name),
            Backend::Nested(_) => None,
        }
    }

    /// A monitor's panel's own primaries (red, green, blue, white), as its
    /// EDID says, where they are plausible. Headless screens have the
    /// panel of `STROMA_HEADLESS_HDR` when it is set.
    pub fn panel(&self, name: &str) -> Option<[[f32; 2]; 4]> {
        match self {
            Backend::Tty(t) => t.panel(name),
            Backend::Headless(h) => h.hdr_able().map(|h| h.primaries),
            Backend::Nested(_) => None,
        }
    }

    /// A monitor that can be driven in HDR, whether it is or not: what
    /// its EDID says. Headless screens can when `STROMA_HEADLESS_HDR` is
    /// set (for tests: they then say they are, drawing as before).
    pub fn hdr_able(&self, name: &str) -> Option<edid::Hdr> {
        match self {
            Backend::Tty(t) => t.hdr_able(name),
            Backend::Headless(h) => h.hdr_able(),
            Backend::Nested(_) => None,
        }
    }

    /// A monitor's HDR as asked now (None: SDR): driven again where it
    /// changes on or off.
    pub fn want_hdr(&mut self, name: &str, asked: Option<stroma_config::HdrAsked>) {
        match self {
            Backend::Tty(t) => t.want_hdr(name, asked),
            Backend::Headless(h) => h.want_hdr(name, asked),
            Backend::Nested(_) => {}
        }
    }

    /// A monitor's ICC profile (None: none), and whether what is drawn is
    /// decoded with the piecewise sRGB curve: applied to its frames while
    /// it is in SDR. A headless or nested screen is nobody's monitor: its
    /// frames are drawn as they are.
    pub fn want_profile(&mut self, name: &str, asked: Option<(std::sync::Arc<genoma_render::Profile>, bool)>) {
        if let Backend::Tty(t) = self {
            t.want_profile(name, asked);
        }
    }

    /// A frame is wanted: drawn when the backend can take it.
    pub fn redraw(&mut self) {
        match self {
            Backend::Nested(n) => n.redraw(),
            Backend::Headless(h) => h.redraw(),
            Backend::Tty(t) => t.redraw(),
        }
    }

    /// Asked for a frame, nothing had changed: no frame is wanted any more.
    pub fn idle(&mut self) {
        match self {
            Backend::Nested(n) => n.idle(),
            Backend::Headless(h) => h.idle(),
            Backend::Tty(t) => t.idle(),
        }
    }

    /// The last frame is shown and another is wanted.
    pub fn ready(&self, now: Instant) -> bool {
        match self {
            Backend::Nested(n) => n.ready(),
            Backend::Headless(h) => h.ready(now),
            Backend::Tty(t) => t.ready(),
        }
    }

    /// Whether a head can take a frame now (its last is shown), wanted or
    /// not. Nested and headless, the heads go together.
    pub fn head_free(&self, now: Instant, name: &str) -> bool {
        match self {
            Backend::Nested(n) => n.free(),
            Backend::Headless(h) => h.free(now),
            Backend::Tty(t) => t.head_free(name),
        }
    }

    /// These heads' frames drawn: the backend paces their next.
    pub fn presented(&mut self, now: Instant, drawn: &[String]) {
        match self {
            Backend::Nested(n) => n.ask_frame(),
            Backend::Headless(h) => h.presented(now, drawn.len()),
            Backend::Tty(t) => t.presented(drawn),
        }
    }

    /// How long the loop may sleep: forever unless a frame is due.
    pub fn timeout(&self, now: Instant) -> Option<std::time::Duration> {
        match self {
            Backend::Nested(_) | Backend::Tty(_) => None,
            Backend::Headless(h) => h.timeout(now),
        }
    }

    /// The refresh Stroma keeps itself, where frames are its own to pace
    /// (headless): what a late frame is measured against.
    pub fn interval(&self) -> Option<std::time::Duration> {
        match self {
            Backend::Nested(_) => None,
            Backend::Headless(h) => Some(h.interval),
            Backend::Tty(t) => t.fastest(),
        }
    }

    /// Monitors with cursor planes the pointer can go on (a terminal's).
    pub fn has_cursor_planes(&self) -> bool {
        matches!(self, Backend::Tty(t) if t.has_cursor_planes())
    }

    pub fn flush(&self) {
        if let Backend::Nested(n) = self {
            n.flush();
        }
    }

    /// The modifier `Mod` means: Super on a session of its own, and nested
    /// when the compositor around lets its keys through
    /// (keyboard-shortcuts-inhibit); Alt nested in one that keeps Super for
    /// itself.
    pub fn mod_key(&self) -> u8 {
        match self {
            Backend::Nested(n) if n.host_keys_through() => stroma_config::mods::SUPER,
            Backend::Nested(_) => stroma_config::mods::ALT,
            Backend::Headless(_) | Backend::Tty(_) => stroma_config::mods::SUPER,
        }
    }
}
