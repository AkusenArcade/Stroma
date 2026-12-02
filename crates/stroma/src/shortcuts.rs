//! The GlobalShortcuts portal's side in Stroma (crate::portal): a
//! program's shortcuts get keys, which Stroma then keeps from every client
//! and tells the program as pressed and let go, whatever has the focus.
//! The keys are the config's (`[[shortcut]]`), else the ones the program
//! would like, unless Stroma's own binds have them.

use std::collections::HashMap;

use smithay::input::keyboard::{Keysym, ModifiersState, xkb};
use stroma_config::mods;

use crate::{App, portal::Shortcut};

/// A shortcut with keys: its session, id, and the keys.
struct Keyed {
    session: String,
    id: String,
    mods: u8,
    sym: Keysym,
}

#[derive(Default)]
pub struct Shortcuts {
    /// Each session's shortcuts, as answered.
    sessions: HashMap<String, Vec<Shortcut>>,
    keyed: Vec<Keyed>,
    /// Keys down that were a shortcut's: its release told too.
    held: HashMap<u32, (String, String)>,
}

/// XDG's words for keys (`CTRL+SHIFT+a`, `LOGO+F9`) in Stroma's
/// (`Ctrl+Shift+a`, `Super+F9`).
fn stroma_words(xdg: &str) -> Option<String> {
    let mut parts: Vec<&str> = xdg.split('+').map(str::trim).filter(|p| !p.is_empty()).collect();
    let key = parts.pop()?;
    let mut out: Vec<&str> = Vec::new();
    for p in parts {
        out.push(match p.to_ascii_uppercase().as_str() {
            "CTRL" | "CONTROL" | "PRIMARY" => "Ctrl",
            "ALT" => "Alt",
            "SHIFT" => "Shift",
            "LOGO" | "SUPER" | "META" => "Super",
            "NUM" => continue,
            _ => return None,
        });
    }
    out.push(key);
    Some(out.join("+"))
}

/// A chord in Stroma's words as held modifiers and a keysym.
fn keys_of(words: &str) -> Option<(u8, Keysym)> {
    let chord: stroma_config::Chord = words.parse().ok()?;
    let sym = xkb::keysym_from_name(&chord.key, xkb::KEYSYM_CASE_INSENSITIVE);
    (sym.raw() != 0).then_some((chord.mods, sym))
}

impl App {
    /// A program's shortcuts given keys, as answered to the portal.
    pub(crate) fn bind_shortcuts(&mut self, session: String, asked: Vec<Shortcut>) -> Vec<Shortcut> {
        let app_id = self.casting.sessions.get(&session).map(|s| s.app_id.clone()).unwrap_or_default();
        let declared = self.config.config().shortcuts.clone();
        self.shortcuts.keyed.retain(|k| k.session != session);
        let mut bound = Vec::new();
        for mut s in asked {
            let config = declared.iter().rev().find(|d| d.id == s.id && d.app_id.as_ref().is_none_or(|a| *a == app_id)).map(|d| d.keys.clone());
            let words = config.or_else(|| stroma_words(&s.preferred));
            // Mod is the key Stroma's binds call Mod.
            let mod_key = self.backend.mod_key();
            let keys = words.as_deref().and_then(|w| {
                let (m, sym) = keys_of(w)?;
                Some((w, (if m & mods::MOD != 0 { (m & !mods::MOD) | mod_key } else { m }, sym)))
            });
            s.trigger = String::new();
            if let Some((w, (m, sym))) = keys {
                let taken = self.keys.iter().any(|k| k.mods == m && k.trigger == crate::app::Trigger::Key(sym)) || self.shortcuts.keyed.iter().any(|k| k.mods == m && k.sym == sym);
                if taken {
                    log::info!("shortcut {}: {w} is taken", s.id);
                } else {
                    s.trigger = w.to_owned();
                    self.shortcuts.keyed.push(Keyed { session: session.clone(), id: s.id.clone(), mods: m, sym });
                }
            }
            log::info!("shortcut {:?} for {app_id:?}: {}", s.id, if s.trigger.is_empty() { "no keys" } else { &s.trigger });
            bound.push(s);
        }
        self.shortcuts.sessions.insert(session, bound.clone());
        bound
    }

    pub(crate) fn list_shortcuts(&self, session: &str) -> Vec<Shortcut> {
        self.shortcuts.sessions.get(session).cloned().unwrap_or_default()
    }

    pub(crate) fn close_shortcuts(&mut self, session: &str) {
        self.shortcuts.sessions.remove(session);
        self.shortcuts.keyed.retain(|k| k.session != session);
        self.shortcuts.held.retain(|_, (s, _)| s != session);
    }

    /// The program's shortcut these keys are, if any.
    pub(crate) fn shortcut_for(&self, m: &ModifiersState, sym: Keysym) -> Option<(String, String)> {
        let held = (m.shift as u8 * mods::SHIFT) | (m.ctrl as u8 * mods::CTRL) | (m.alt as u8 * mods::ALT) | (m.logo as u8 * mods::SUPER);
        let sym = xkb::keysym_from_name(&xkb::keysym_get_name(sym), xkb::KEYSYM_CASE_INSENSITIVE);
        self.shortcuts.keyed.iter().find(|k| k.mods == held && k.sym == sym).map(|k| (k.session.clone(), k.id.clone()))
    }

    /// A shortcut's keys pressed: its program told; their release later.
    pub(crate) fn shortcut_pressed(&mut self, code: u32, session: String, id: String, time: u32) {
        if let Some(p) = &self.portal {
            p.shortcut(&session, &id, true, u64::from(time));
        }
        self.shortcuts.held.insert(code, (session, id));
    }

    /// A key let go: its shortcut's program told, if it was one's.
    pub(crate) fn shortcut_released(&mut self, code: u32, time: u32) {
        if let Some((session, id)) = self.shortcuts.held.remove(&code)
            && let Some(p) = &self.portal
        {
            p.shortcut(&session, &id, false, u64::from(time));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xdg_words_become_stromas() {
        assert_eq!(stroma_words("CTRL+SHIFT+a").as_deref(), Some("Ctrl+Shift+a"));
        assert_eq!(stroma_words("LOGO+F9").as_deref(), Some("Super+F9"));
        assert_eq!(stroma_words("NUM+ALT+KP_1").as_deref(), Some("Alt+KP_1"));
        assert_eq!(stroma_words("HYPER+x"), None);
    }
}
