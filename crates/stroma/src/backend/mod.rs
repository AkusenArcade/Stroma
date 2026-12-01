//! Where frames go and input comes from: a window in the session around
//! (nested), nowhere at all (headless, for tests), or the screens themselves,
//! from a virtual terminal (tty).

pub mod headless;
pub mod nested;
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

    /// A frame of `heads` heads drawn: the backend paces the next.
    pub fn presented(&mut self, now: Instant, heads: usize) {
        match self {
            Backend::Nested(n) => n.ask_frame(),
            Backend::Headless(h) => h.presented(now, heads),
            Backend::Tty(t) => t.presented(),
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
            Backend::Tty(t) => Some(t.screen.refresh),
        }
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
