//! The combinations pressed, told to the shell while it shows them (Akusen
//! 2026-12-17: a presenter's keys, for his videos). Stroma's alone: on
//! Wayland only the compositor sees the keys, and a shell reading the
//! input devices would need what lets any program read every key.
//!
//! Told only with Super, Ctrl or Alt held: never plain typing, Shift's
//! capitals included, never while locked, and only on the shell's own
//! streams of events (crate::ipc), never another program's.

use smithay::input::keyboard::{ModifiersState, xkb::Keysym};

use crate::App;

impl App {
    /// A key pressed with modifiers `m`: told, if shown and a combination.
    pub(crate) fn key_shown(&mut self, m: &ModifiersState, sym: Keysym) {
        if !self.show_keys || is_modifier(sym) {
            return;
        }
        let name = smithay::input::keyboard::xkb::keysym_get_name(sym);
        self.combo_shown(m, name);
    }

    /// A button pressed or the wheel turned (`what`, as [`Combo`] names
    /// them): told, if shown and a modifier is held.
    ///
    /// [`Combo`]: stroma_ipc::Combo
    pub(crate) fn pointer_shown(&mut self, what: &str) {
        if !self.show_keys {
            return;
        }
        let Some(m) = self.server.seat.get_keyboard().map(|k| k.modifier_state()) else { return };
        self.combo_shown(&m, what.to_owned());
    }

    fn combo_shown(&mut self, m: &ModifiersState, last: String) {
        if !(m.logo || m.ctrl || m.alt) || self.lock.is_locked() {
            return;
        }
        let mut keys: Vec<String> = [(m.logo, "Super"), (m.ctrl, "Ctrl"), (m.alt, "Alt"), (m.shift, "Shift")].into_iter().filter(|(held, _)| *held).map(|(_, n)| n.to_owned()).collect();
        keys.push(last);
        self.combos += 1;
        let combo = stroma_ipc::Event::Combo(stroma_ipc::Combo { keys, n: self.combos });
        self.subscribers.tell_shell(&combo);
    }
}

/// The name a button has in a [`stroma_ipc::Combo`], by its evdev code.
pub(crate) fn button_name(code: u32) -> &'static str {
    match code {
        0x110 => "MouseLeft",
        0x111 => "MouseRight",
        0x112 => "MouseMiddle",
        0x113 | 0x116 => "MouseBack",
        0x114 | 0x115 => "MouseForward",
        _ => "Mouse",
    }
}

fn is_modifier(sym: Keysym) -> bool {
    matches!(
        sym,
        Keysym::Shift_L
            | Keysym::Shift_R
            | Keysym::Control_L
            | Keysym::Control_R
            | Keysym::Alt_L
            | Keysym::Alt_R
            | Keysym::Super_L
            | Keysym::Super_R
            | Keysym::Meta_L
            | Keysym::Meta_R
            | Keysym::Hyper_L
            | Keysym::Hyper_R
            | Keysym::ISO_Level3_Shift
            | Keysym::ISO_Level5_Shift
            | Keysym::Caps_Lock
            | Keysym::Num_Lock
    )
}
