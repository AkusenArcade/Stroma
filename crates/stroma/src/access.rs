//! The keyboard for hands that cannot press several keys at once, or that
//! press one without meaning to (`[accessibility]`, docs/accessibility.md),
//! between the keyboard's keys and what they do:
//!
//! - **Sticky keys**: a modifier tapped alone stays held for the next key
//!   (or click, or touch); tapped again it stays until a third tap. It is
//!   its release that is kept back, so the binds, the programs and the
//!   pointer see a modifier held as by a finger.
//! - **Slow keys**: a key counts once it has been held a moment.
//! - **Bounce keys**: a key pressed again too soon after it was let go is
//!   left out.
//!
//! The keys a program types (a virtual keyboard) are as it sends them.

use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use smithay::{
    input::keyboard::Keysym,
    reexports::calloop::timer::{TimeoutAction, Timer},
};

use crate::App;

/// What a modifier tapped is kept for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pressed {
    Key(u32),
    Button(u32),
    Finger,
}

#[derive(Default)]
pub struct Keys {
    /// Modifiers a finger is on, and whether something else has been
    /// pressed since: then they are held, not tapped.
    held: Vec<(u32, bool)>,
    /// Modifiers tapped, kept for the next press.
    latched: Vec<u32>,
    /// Modifiers tapped twice, kept until tapped again.
    locked: Vec<u32>,
    /// The press the latched ones are kept for, until it is let go.
    with: Option<Pressed>,
    /// Keys held, not counted yet (slow keys), and which press each is.
    waiting: HashMap<u32, u64>,
    presses: u64,
    /// When each key was let go (bounce keys), and the keys down whose
    /// press was left out.
    let_go: HashMap<u32, Instant>,
    left_out: HashSet<u32>,
}

/// The modifiers a tap of keeps: not the locks, which are kept as they are.
fn sticks(sym: Keysym) -> bool {
    modifier(sym).is_some()
}

/// A modifier's name, for who shows which are kept.
fn modifier(sym: Keysym) -> Option<&'static str> {
    Some(match sym {
        Keysym::Shift_L | Keysym::Shift_R => "shift",
        Keysym::Control_L | Keysym::Control_R => "ctrl",
        Keysym::Alt_L | Keysym::Alt_R | Keysym::Meta_L | Keysym::Meta_R => "alt",
        Keysym::Super_L | Keysym::Super_R | Keysym::Hyper_L | Keysym::Hyper_R => "super",
        Keysym::ISO_Level3_Shift | Keysym::Mode_switch => "altgr",
        Keysym::ISO_Level5_Shift => "level5",
        _ => return None,
    })
}

impl App {
    /// A key of the keyboard, down or up: counted as the config's slow and
    /// bounce keys say.
    pub fn key(&mut self, code: u32, pressed: bool, time: u32) {
        let a = &self.config.config().accessibility;
        let (slow, bounce) = (u64::from(a.slow_keys), u64::from(a.bounce_keys));
        if pressed {
            if self.keys_kept.let_go.get(&code).is_some_and(|t| t.elapsed() < Duration::from_millis(bounce)) {
                log::debug!("key {code}: too soon, left out");
                self.keys_kept.left_out.insert(code);
                return;
            }
            if slow > 0 {
                self.keys_kept.presses += 1;
                let press = self.keys_kept.presses;
                self.keys_kept.waiting.insert(code, press);
                let timer = Timer::from_duration(Duration::from_millis(slow));
                let _ = self.server.events.insert_source(timer, move |_, _, app: &mut App| {
                    if app.keys_kept.waiting.get(&code) == Some(&press) {
                        app.keys_kept.waiting.remove(&code);
                        let time = app.start.elapsed().as_millis() as u32;
                        app.key_counts(code, true, time);
                    }
                    TimeoutAction::Drop
                });
                return;
            }
        } else {
            if bounce > 0 {
                self.keys_kept.let_go.insert(code, Instant::now());
            }
            // Its press was left out, or never long enough to count.
            if self.keys_kept.left_out.remove(&code) || self.keys_kept.waiting.remove(&code).is_some() {
                return;
            }
        }
        self.key_counts(code, pressed, time);
    }

    /// A key that counts: a modifier's release kept back when it was a tap
    /// and the keys are sticky.
    fn key_counts(&mut self, code: u32, pressed: bool, time: u32) {
        if !self.config.config().accessibility.sticky_keys {
            self.key_does(code, pressed, time);
            return;
        }
        if !self.sym_of(code).is_some_and(sticks) {
            if pressed {
                self.kept_for(Pressed::Key(code));
            }
            self.key_does(code, pressed, time);
            if !pressed {
                self.kept_until(Pressed::Key(code));
            }
            return;
        }
        let k = &mut self.keys_kept;
        if pressed {
            k.held.push((code, false));
            // Kept since its last tap, it is down already.
            if !k.latched.contains(&code) && !k.locked.contains(&code) {
                self.key_does(code, true, time);
            }
            return;
        }
        let Some(i) = k.held.iter().position(|(c, _)| *c == code) else {
            // Pressed before the keys were sticky.
            self.key_does(code, false, time);
            return;
        };
        let (_, used) = k.held.remove(i);
        if let Some(i) = k.locked.iter().position(|c| *c == code) {
            // Tapped a third time.
            if !used {
                k.locked.remove(i);
                self.key_does(code, false, time);
            }
        } else if let Some(i) = k.latched.iter().position(|c| *c == code) {
            k.latched.remove(i);
            if used {
                self.key_does(code, false, time);
            } else {
                k.locked.push(code);
            }
        } else if used {
            self.key_does(code, false, time);
        } else {
            k.latched.push(code);
        }
    }

    /// Something pressed that is no modifier: those kept are for it, and
    /// those under a finger are held, no tap.
    pub(crate) fn kept_for(&mut self, what: Pressed) {
        // Kept for another, still down: that had them.
        if self.keys_kept.with.take().is_some() {
            self.let_latched_go();
        }
        let k = &mut self.keys_kept;
        k.held.iter_mut().for_each(|(_, used)| *used = true);
        if !k.latched.is_empty() {
            k.with = Some(what);
        }
    }

    /// It is let go: so are they.
    pub(crate) fn kept_until(&mut self, what: Pressed) {
        if self.keys_kept.with == Some(what) {
            self.keys_kept.with = None;
            self.let_latched_go();
        }
    }

    /// A scroll or a gesture: modifiers under a finger are held, no tap;
    /// those kept were for it, once it is `over`.
    pub(crate) fn kept_for_a_scroll(&mut self, over: bool) {
        let k = &mut self.keys_kept;
        k.held.iter_mut().for_each(|(_, used)| *used = true);
        if over && k.with.is_none() {
            self.let_latched_go();
        }
    }

    fn let_latched_go(&mut self) {
        let time = self.start.elapsed().as_millis() as u32;
        for code in std::mem::take(&mut self.keys_kept.latched) {
            // One a finger is on goes with the finger.
            if !self.keys_kept.held.iter().any(|(c, _)| *c == code) {
                self.key_does(code, false, time);
            }
        }
    }

    /// Every modifier kept let go: the keys are sticky no more.
    pub(crate) fn let_kept_go(&mut self) {
        let locked = std::mem::take(&mut self.keys_kept.locked);
        self.keys_kept.latched.extend(locked);
        self.keys_kept.with = None;
        self.let_latched_go();
        self.keys_kept.held.clear();
    }

    /// What a key is, whatever else is held.
    fn sym_of(&mut self, code: u32) -> Option<Keysym> {
        let k = self.server.seat.get_keyboard()?;
        k.with_xkb_state(self, |c| {
            let xkb = c.xkb().lock().unwrap();
            xkb.raw_syms_for_key_in_layout((code + 8).into(), xkb.active_layout()).first().copied()
        })
    }

    /// The modifiers kept for the next press, and until they are tapped.
    pub(crate) fn kept_names(&mut self) -> (Vec<String>, Vec<String>) {
        let (latched, locked) = (self.keys_kept.latched.clone(), self.keys_kept.locked.clone());
        let mut names = |codes: Vec<u32>| {
            let mut out: Vec<String> = codes.into_iter().filter_map(|c| self.sym_of(c).and_then(modifier)).map(str::to_owned).collect();
            out.sort();
            out.dedup();
            out
        };
        (names(latched), names(locked))
    }
}

/// The matrix a colour filter takes every colour through, in light, and
/// whether what comes out is inverted.
pub(crate) fn recolour(filter: stroma_config::ColourFilter) -> Option<genoma_render::Recolour> {
    use stroma_config::ColourFilter as F;
    const SAME: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    // BT.709's share of each in what is seen as light.
    const LIGHT: [f32; 3] = [0.2126, 0.7152, 0.0722];
    let (matrix, inverted) = match filter {
        F::None => return None,
        F::Grey => ([LIGHT; 3], false),
        F::Inverted => (SAME, true),
        F::Protanopia | F::Deuteranopia | F::Tritanopia => (told_apart(filter), false),
    };
    Some(genoma_render::Recolour { matrix, inverted })
}

/// The colours one kind of colour blindness confuses told apart (Fidaner's
/// daltonising, as KWin's): what an eye of that kind does not see of a
/// colour (the colour less how it sees it: Machado's, 2009, at its whole)
/// put where it sees. White and the greys stay as they are.
fn told_apart(filter: stroma_config::ColourFilter) -> [[f32; 3]; 3] {
    use stroma_config::ColourFilter as F;
    let (seen, put): ([[f32; 3]; 3], [[f32; 3]; 3]) = match filter {
        F::Protanopia => ([[0.152286, 1.052583, -0.204868], [0.114503, 0.786281, 0.099216], [-0.003882, -0.048116, 1.051998]], [[0.0, 0.0, 0.0], [0.7, 1.0, 0.0], [0.7, 0.0, 1.0]]),
        F::Deuteranopia => ([[0.367322, 0.860646, -0.227968], [0.280085, 0.672501, 0.047413], [-0.011820, 0.042940, 0.968881]], [[0.0, 0.0, 0.0], [0.7, 1.0, 0.0], [0.7, 0.0, 1.0]]),
        _ => ([[1.255528, -0.076749, -0.178779], [-0.078411, 0.930809, 0.147602], [0.004733, 0.691367, 0.303900]], [[1.0, 0.0, 0.7], [0.0, 1.0, 0.7], [0.0, 0.0, 0.0]]),
    };
    let one = |i: usize, j: usize| if i == j { 1.0 } else { 0.0 };
    let mut m = [[0.0; 3]; 3];
    for (i, row) in m.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            // c + put · (c − seen · c)
            *v = one(i, j) + (0..3).map(|k| put[i][k] * (one(k, j) - seen[k][j])).sum::<f32>();
        }
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;
    use stroma_config::ColourFilter as F;

    #[test]
    fn a_filter_leaves_white_and_grey() {
        for f in [F::Protanopia, F::Deuteranopia, F::Tritanopia, F::Grey] {
            for row in recolour(f).unwrap().matrix {
                assert!((row.iter().sum::<f32>() - 1.0).abs() < 1e-3, "{f:?}: {row:?}");
            }
        }
        assert!(recolour(F::None).is_none());
    }

    /// Red and green, alike to who confuses them, differ more in blue and
    /// light once filtered.
    #[test]
    fn a_filter_tells_colours_apart() {
        let m = recolour(F::Deuteranopia).unwrap().matrix;
        let through = |c: [f32; 3]| [0, 1, 2].map(|i| (0..3).map(|j| m[i][j] * c[j]).sum::<f32>());
        let (red, green) = (through([0.5, 0.1, 0.1]), through([0.1, 0.3, 0.1]));
        assert!((red[2] - green[2]).abs() > 0.1, "{red:?} {green:?}");
    }
}
