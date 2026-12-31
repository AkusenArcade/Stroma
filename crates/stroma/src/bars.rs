//! Title bars, for those who reach for the mouse first (`[window]
//! title-bars`, off by default; Akusen, 2026-12-18).
//!
//! A window that draws no decorations of its own gets one over the top of
//! its frame, inside its corners: an xdg window that asked through
//! xdg-decoration (Stroma answers that the server draws them), an X11
//! window that did not ask for none. Never a fullscreen one. Its client is
//! the bar's height shorter and lower.
//!
//! It is drawn as Bioma's title cell: the program's icon in a dark disc
//! with a thin outline, concentric with the window's corner, then the
//! title in the expressive face, quieter on a window out of focus. On the
//! right three round buttons, left to right: send it to the scratchpad,
//! fullscreen, close; the one under the pointer lit with the theme's
//! primary. The pointer over the bar is Stroma's, never the client's: a
//! press focuses the window, a drag moves it (floating, it follows; tiled,
//! it is moved by hand as Mod and a drag do), a double click maximizes it
//! or gives it back its size.
//!
//! A window that is working says so in its title, a spinner glyph in front
//! of the name rewritten several times a second: as in Bioma's title cell,
//! the glyph is taken out and Bioma's loader shown beside the icon instead,
//! late in (a wait under a moment shows nothing), at once out.
//!
//! A fullscreen window has none until the pointer reaches the top edge of
//! its screen: the bar comes down over the window, its client left as it
//! is, and goes back up when the pointer leaves it (Akusen, 2026-12-18).

use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

use genoma_scene::{Kind, NodeId, Prop, Role, Scene, Value};
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use stroma_config::Action;
use stroma_space::{Point, WindowId};

use crate::{
    App,
    app::{Look, col, num, text},
};

/// How tall a bar is: a Bioma cell's height.
pub const BAR: f32 = 40.0;
/// The icon's disc, as the title cell's (30), and the space around it:
/// concentric with the window's corner.
const DISC: f32 = 30.0;
const INSET: f32 = (BAR - DISC) / 2.0;
const GAP: f32 = 10.0;
/// The title as the title cell sets it.
const TITLE: f32 = 14.5;
const EXPRESSIVE: &str = "IBM Plex Serif";
/// The round buttons, their glyphs, and the space between them.
const BUTTON: f32 = 30.0;
const GLYPH: f32 = 16.0;
const BUTTON_GAP: f32 = 4.0;
/// How much of the theme's primary lights the button under the pointer.
const LIT: f32 = 0.24;
/// Two presses on a title this close are a double click.
const DOUBLE: Duration = Duration::from_millis(400);
/// Bioma's loader (components/sweep.luau, assets/icons/loader.svg in its
/// 24-unit space): its size, one sway there and back (Timing.loader), the
/// wait before it shows (Timing.debounce), and the most frames a second
/// it asks (ambient motion, never past 60).
const LOADER: f32 = 16.0;
const LOADER_SWAY: f32 = 1.2;
const LOADER_LATE: Duration = Duration::from_millis(180);
const LOADER_FPS: f32 = 60.0;
/// How much more see-through than its window a bar is, so that the line
/// between them shows (Akusen, 2026-12-18).
pub(crate) const SHEER: f32 = 0.05;
/// How strong the ink is on a window out of focus, and on the disc's outline.
const QUIET: f32 = 0.55;
const OUTLINE: f32 = 0.5;

/// What a point of a bar is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    Title,
    Scratchpad,
    Fullscreen,
    Close,
}

/// The buttons, left to right, and their glyphs.
const BUTTONS: [(Part, &str); 3] = [(Part::Scratchpad, "scratchpad"), (Part::Fullscreen, "fullscreen"), (Part::Close, "close")];

/// A frame's bar: the row, the icon in its disc, the title, the buttons.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BarNodes {
    pub(crate) bar: NodeId,
    disc: NodeId,
    icon: NodeId,
    /// The neutral glyph where the program's icon is not found: never
    /// another program's.
    fallback: NodeId,
    /// Bioma's loader, while the window says it is working, and its
    /// travelling segment.
    loader: NodeId,
    track: NodeId,
    segment: NodeId,
    title: NodeId,
    buttons: [NodeId; 3],
    glyphs: [NodeId; 3],
}

#[derive(Default)]
pub struct Bars {
    /// The button under the pointer, lit.
    hovered: Option<(WindowId, Part)>,
    /// The last press on a title: which window, when.
    clicked: Option<(WindowId, Instant)>,
    /// A title pressed and held: which window, where. A drag past a
    /// press moves the window; let go before, it was a click.
    pub(crate) pressed: Option<(WindowId, (f64, f64))>,
    /// The fullscreen window whose bar the pointer brought down.
    pub(crate) revealed: Option<WindowId>,
    /// The windows whose loader shows, and those whose wait has yet to
    /// last the moment that shows it.
    waiting: HashSet<WindowId>,
    soon: HashSet<WindowId>,
}

/// A spinner glyph, as Bioma's title cell knows them.
fn spins(c: char) -> bool {
    matches!(u32::from(c),
        0x25D0..=0x25D3 // half-filled circles
        | 0x25F4..=0x25F7 // quartered circles
        | 0x2800..=0x28FF // braille, the usual dots
        | 0x1F550..=0x1F55B // clock faces
        | 0x1F311..=0x1F318) // moon phases
}

/// A title without its spinner glyph, and whether it had one.
pub(crate) fn settled(title: &str) -> (bool, &str) {
    let mut chars = title.chars();
    match chars.next() {
        Some(c) if spins(c) => (true, chars.as_str().trim_start()),
        _ => (false, title),
    }
}

/// A frame's bar, made once with the frame and shown only when it has one.
pub(crate) fn new_bar(s: &mut Scene, cut: NodeId, look: Look) -> BarNodes {
    // A capsule, not a box: a box draws no fill, and the bar showed what
    // was behind the window (Akusen, 2026-12-18). Square, its corners the
    // cut's: rounded, it left an empty corner between it and the window
    // at each end of its lower edge (Akusen, 2026-12-18).
    let bar = s.create(Kind::Capsule, Role::None);
    num(s, bar, Prop::Radius, 0.0, None);
    // Pinned to the top, the frame's width.
    let _ = s.set(bar, Prop::Overlay, Value::Bool(true), None);
    // Its top said, so that a fullscreen window's comes down to it.
    for edge in [Prop::Left, Prop::Right, Prop::Top] {
        num(s, bar, edge, 0.0, None);
    }
    num(s, bar, Prop::Height, BAR, None);
    let _ = s.set(bar, Prop::Present, Value::Bool(false), None);
    text(s, bar, Prop::Direction, "row");
    text(s, bar, Prop::Align, "center");
    num(s, bar, Prop::PaddingLeft, INSET, None);
    num(s, bar, Prop::PaddingRight, INSET, None);
    num(s, bar, Prop::Gap, GAP, None);
    // Third-party icons made a family by the dark disc and its outline.
    let disc = s.create(Kind::Capsule, Role::None);
    num(s, disc, Prop::Width, DISC, None);
    num(s, disc, Prop::Height, DISC, None);
    num(s, disc, Prop::Radius, DISC / 2.0, None);
    text(s, disc, Prop::Align, "center");
    text(s, disc, Prop::Justify, "center");
    let icon = s.create(Kind::Image, Role::None);
    num(s, icon, Prop::Width, DISC * 0.62, None);
    num(s, icon, Prop::Height, DISC * 0.62, None);
    let _ = s.set(icon, Prop::Present, Value::Bool(false), None);
    s.append(disc, icon);
    let fallback = s.create(Kind::Icon, Role::None);
    text(s, fallback, Prop::Icon, "app-fallback");
    num(s, fallback, Prop::Width, DISC * 0.62, None);
    num(s, fallback, Prop::Height, DISC * 0.62, None);
    s.append(disc, fallback);
    s.append(bar, disc);
    // Beside the icon, never in its place: replacing it would make the
    // row jump twice. A segment travelling inside a track, in the muted
    // text: a wait is not a warning.
    let u = LOADER / 24.0;
    let loader = s.create(Kind::Box, Role::None);
    num(s, loader, Prop::Width, LOADER, None);
    num(s, loader, Prop::Height, LOADER, None);
    text(s, loader, Prop::Align, "center");
    text(s, loader, Prop::Justify, "center");
    let _ = s.set(loader, Prop::Present, Value::Bool(false), None);
    let track = s.create(Kind::Capsule, Role::None);
    num(s, track, Prop::Width, 18.0 * u, None);
    num(s, track, Prop::Height, 7.0 * u, None);
    num(s, track, Prop::Radius, 3.5 * u, None);
    num(s, track, Prop::Stroke, 1.5 * u, None);
    col(s, track, Prop::Fill, [0.0; 4]);
    text(s, track, Prop::Align, "center");
    text(s, track, Prop::Justify, "start");
    num(s, track, Prop::PaddingX, 1.2 * u, None);
    let segment = s.create(Kind::Capsule, Role::None);
    num(s, segment, Prop::Width, 6.0 * u, None);
    num(s, segment, Prop::Height, 2.6 * u, None);
    num(s, segment, Prop::Radius, 1.3 * u, None);
    // Stopped, it holds still at the left end, the file's own rest.
    num(s, segment, Prop::Sway, 0.0, None);
    num(s, segment, Prop::SwayRange, 7.6 * u, None);
    num(s, segment, Prop::Fps, LOADER_FPS, None);
    s.append(track, segment);
    s.append(loader, track);
    s.append(bar, loader);
    let title = s.create(Kind::Text, Role::None);
    text(s, title, Prop::Font, EXPRESSIVE);
    num(s, title, Prop::FontSize, TITLE, None);
    text(s, title, Prop::Ellipsize, "end");
    num(s, title, Prop::Grow, 1.0, None);
    num(s, title, Prop::MinWidth, 0.0, None);
    s.append(bar, title);
    let row = s.create(Kind::Box, Role::None);
    text(s, row, Prop::Direction, "row");
    text(s, row, Prop::Align, "center");
    num(s, row, Prop::Gap, BUTTON_GAP, None);
    let mut buttons = [bar; 3];
    let mut glyphs = [bar; 3];
    for (i, (_, name)) in BUTTONS.iter().enumerate() {
        let b = s.create(Kind::Capsule, Role::None);
        num(s, b, Prop::Width, BUTTON, None);
        num(s, b, Prop::Height, BUTTON, None);
        num(s, b, Prop::Radius, BUTTON / 2.0, None);
        col(s, b, Prop::Fill, [0.0; 4]);
        text(s, b, Prop::Align, "center");
        text(s, b, Prop::Justify, "center");
        let g = s.create(Kind::Icon, Role::None);
        text(s, g, Prop::Icon, name);
        num(s, g, Prop::Width, GLYPH, None);
        num(s, g, Prop::Height, GLYPH, None);
        s.append(b, g);
        s.append(row, b);
        (buttons[i], glyphs[i]) = (b, g);
    }
    s.append(bar, row);
    s.append(cut, bar);
    let nodes = BarNodes { bar, disc, icon, fallback, loader, track, segment, title, buttons, glyphs };
    light_bar(s, nodes, false, look);
    nodes
}

/// What a bar's title may take of a frame `w` wide: the rest is the icon's
/// and the buttons'. Past it, the title ends in an ellipsis.
pub(crate) fn fit_bar(s: &mut Scene, b: BarNodes, w: f32) {
    let waits = matches!(s.value(b.loader, Prop::Present), Some(Value::Bool(true)));
    let fixed = 2.0 * INSET + DISC + 2.0 * GAP + 3.0 * BUTTON + 2.0 * BUTTON_GAP + if waits { LOADER + GAP } else { 0.0 };
    num(s, b.title, Prop::MaxWidth, (w - fixed).max(0.0), None);
}

/// A bar as its window's focus says: the title and glyphs whole on the
/// window in focus, quieter on the others. All its colours are here, so that
/// a theme changed reaches the bars already drawn.
pub(crate) fn light_bar(s: &mut Scene, b: BarNodes, lit: bool, look: Look) {
    let quiet = look.ink(QUIET);
    let ink = if lit { look.ink(1.0) } else { quiet };
    col(s, b.title, Prop::Color, ink);
    for g in b.glyphs {
        col(s, g, Prop::Color, ink);
    }
    col(s, b.bar, Prop::Fill, look.ring);
    col(s, b.disc, Prop::Fill, [look.ring[0] * 0.85, look.ring[1] * 0.85, look.ring[2] * 0.85, 1.0]);
    for p in [Prop::RimTop, Prop::RimBottom] {
        col(s, b.disc, p, look.ink(OUTLINE));
        col(s, b.track, p, quiet);
    }
    col(s, b.fallback, Prop::Color, quiet);
    col(s, b.segment, Prop::Fill, quiet);
}

impl App {
    /// Whether a window has a bar: it may have one, and it is not
    /// fullscreen.
    fn wants_bar(&self, id: WindowId) -> bool {
        // A video put aside is all picture.
        self.may_have_bar(id) && !self.space.is_pinned(id) && self.windows.get(&id).is_some_and(|w| !w.fullscreen)
    }

    /// Whether a window may have a bar: the config asks for them, and it
    /// draws no decorations of its own.
    fn may_have_bar(&self, id: WindowId) -> bool {
        if !self.config.config().window.title_bars {
            return false;
        }
        let Some(w) = self.windows.get(&id) else { return false };
        match &w.toplevel {
            crate::window::Toplevel::X11(x, _) => !x.is_decorated() && !x.is_override_redirect(),
            t => self.server_side.contains(t.wl_surface()),
        }
    }

    /// A window's bar shown or taken away as it should be now (App::arrange
    /// then asks its client for the size under it).
    pub(crate) fn update_bar(&mut self, id: WindowId) {
        let want = if self.wants_bar(id) { BAR } else { 0.0 };
        let Some(w) = self.windows.get_mut(&id) else { return };
        if w.bar == want {
            return;
        }
        w.bar = want;
        // Into fullscreen or out of it, a bar brought down is no longer.
        if self.bars.revealed == Some(id) {
            self.bars.revealed = None;
        }
        let f = w.frame;
        let s = &mut self.scene;
        let _ = s.set(f.bar.bar, Prop::Present, Value::Bool(want > 0.0), None);
        num(s, f.bar.bar, Prop::Top, 0.0, None);
        num(s, f.content, Prop::OffsetY, want, None);
        let size = |p| match s.value(f.node, p) {
            Some(Value::Number(n)) => n,
            _ => 0.0,
        };
        let (fw, fh) = (size(Prop::Width), size(Prop::Height));
        App::size_frame(s, f, fw, fh, None);
        if want > 0.0 {
            self.bar_named(id);
        }
    }

    /// A bar's title and icon as its window has them now.
    pub(crate) fn bar_named(&mut self, id: WindowId) {
        let Some(w) = self.windows.get(&id).filter(|w| w.bar > 0.0 || self.bars.revealed == Some(id)) else { return };
        let (b, (title, app_id)) = (w.frame.bar, w.toplevel.title_and_app());
        let icon = self.tab_icon(&app_id);
        let (spinning, words) = settled(&title);
        self.bar_waits(id, spinning);
        let s = &mut self.scene;
        let words = if words.is_empty() { app_id } else { words.to_owned() };
        if !matches!(s.value(b.title, Prop::Text), Some(Value::Text(was)) if was == words) {
            text(s, b.title, Prop::Text, &words);
        }
        let _ = s.set(b.icon, Prop::Present, Value::Bool(icon.is_some()), None);
        let _ = s.set(b.fallback, Prop::Present, Value::Bool(icon.is_none()), None);
        if let Some(file) = icon {
            let src = file.display().to_string();
            if !matches!(s.value(b.icon, Prop::Src), Some(Value::Text(was)) if was == src) {
                text(s, b.icon, Prop::Src, &src);
            }
        }
    }

    /// Late in, at once out: a window that has said it is working for a
    /// moment gets the loader, one that stopped loses it.
    fn bar_waits(&mut self, id: WindowId, spinning: bool) {
        if !spinning {
            self.bars.soon.remove(&id);
            if self.bars.waiting.remove(&id) {
                self.bar_loader(id, false);
            }
            return;
        }
        if self.bars.waiting.contains(&id) || !self.bars.soon.insert(id) {
            return;
        }
        let timer = Timer::from_duration(LOADER_LATE);
        let _ = self.server.events.insert_source(timer, move |_, _, app: &mut App| {
            let still = app.windows.get(&id).is_some_and(|w| settled(&w.toplevel.title_and_app().0).0);
            if app.bars.soon.remove(&id) && still {
                app.bars.waiting.insert(id);
                app.bar_loader(id, true);
            }
            TimeoutAction::Drop
        });
    }

    /// A bar's loader shown and running, or gone.
    fn bar_loader(&mut self, id: WindowId, on: bool) {
        let Some(w) = self.windows.get(&id) else { return };
        let f = w.frame;
        let s = &mut self.scene;
        let _ = s.set(f.bar.loader, Prop::Present, Value::Bool(on), None);
        num(s, f.bar.segment, Prop::Sway, if on { LOADER_SWAY } else { 0.0 }, None);
        if let Some(Value::Number(width)) = s.value(f.node, Prop::Width) {
            fit_bar(s, f.bar, width);
        }
        self.backend.redraw();
    }

    /// The pointer moved: a fullscreen window's bar brought down when it
    /// reaches the top edge of the screen, sent back up when it leaves the
    /// bar.
    pub(crate) fn bar_reveal(&mut self, x: f64, y: f64) {
        let busy = self.overview.open || self.lock.is_locked() || self.switcher_open();
        let head = self.head_at(x, y);
        let (_, ly) = self.heads[head].local(x, y);
        let full = if busy { None } else { self.fullscreen_window(head).filter(|id| self.may_have_bar(*id)) };
        let now = match (full, self.bars.revealed) {
            (Some(f), Some(r)) if f == r => (ly < f64::from(BAR) || self.bars.pressed.is_some()).then_some(f),
            (Some(f), _) => (ly < 1.0).then_some(f),
            _ => None,
        };
        if now == self.bars.revealed {
            return;
        }
        let (open, close) = (self.motion.open, self.motion.close);
        if let Some(old) = std::mem::replace(&mut self.bars.revealed, now)
            && let Some(w) = self.windows.get(&old).filter(|w| w.bar == 0.0)
        {
            let b = w.frame.bar.bar;
            num(&mut self.scene, b, Prop::Top, -BAR, Some(close));
            // Up and out of the cut, then gone: a bar left there would
            // keep the screen from showing the window straight.
            let timer = Timer::from_duration(crate::app::lasting(&close));
            let _ = self.server.events.insert_source(timer, move |_, _, app: &mut App| {
                if app.bars.revealed != Some(old)
                    && let Some(w) = app.windows.get(&old).filter(|w| w.bar == 0.0)
                {
                    let _ = app.scene.set(w.frame.bar.bar, Prop::Present, Value::Bool(false), None);
                    num(&mut app.scene, w.frame.bar.bar, Prop::Top, 0.0, None);
                    app.backend.redraw();
                }
                TimeoutAction::Drop
            });
        }
        if let Some(id) = now
            && let Some(w) = self.windows.get(&id)
        {
            let f = w.frame;
            let lit = self.space.focused() == Some(id);
            let look = self.look;
            let s = &mut self.scene;
            // From above the screen, where it was hidden.
            if !matches!(s.value(f.bar.bar, Prop::Present), Some(Value::Bool(true))) {
                num(s, f.bar.bar, Prop::Top, -BAR, None);
                let _ = s.set(f.bar.bar, Prop::Present, Value::Bool(true), None);
            }
            num(s, f.bar.bar, Prop::Top, 0.0, Some(open));
            light_bar(s, f.bar, lit, look);
            if let Some(Value::Number(width)) = s.value(f.node, Prop::Width) {
                fit_bar(s, f.bar, width);
            }
            self.bar_named(id);
        }
        self.backend.redraw();
    }

    /// How tall a window's bar is where the pointer meets it: its own, or a
    /// fullscreen one's brought down.
    fn bar_height(&self, id: WindowId) -> f32 {
        match self.windows.get(&id) {
            Some(w) if w.bar > 0.0 => w.bar,
            Some(_) if self.bars.revealed == Some(id) => BAR,
            _ => 0.0,
        }
    }

    /// Every bar named again: an icon was found.
    pub(crate) fn bars_named(&mut self) {
        let ids: Vec<WindowId> = self.windows.iter().filter(|(_, w)| w.bar > 0.0).map(|(id, _)| *id).collect();
        for id in ids {
            self.bar_named(id);
        }
    }

    /// The bar at a point of the layout, and what of it is there.
    pub(crate) fn bar_at(&self, x: f64, y: f64) -> Option<(WindowId, Part)> {
        use smithay::wayland::shell::wlr_layer::Layer;
        let head = self.head_at(x, y);
        let view = self.view(head);
        let (lx, ly) = self.heads[head].local(x, y);
        // A surface over the windows there (a shell's cell, a popup) takes
        // the pointer before any bar, as it does in pointer_target.
        let over: &[Layer] = if self.fullscreen_on(head) { &[Layer::Overlay] } else { &[Layer::Overlay, Layer::Top] };
        if self.popup_under(x, y).is_some() || self.x11_overlay_under(x, y).is_some() || crate::layers::under(&self.heads[head].output, lx, ly, over).is_some() {
            return None;
        }
        let p = Point { x: lx + view.x, y: ly + view.y };
        let placed = self.space.arrange();
        let id = match self.fullscreen_window(head) {
            // Over a fullscreen window, its dialogs, then its own bar if
            // brought down.
            Some(full) => placed
                .iter()
                .rev()
                .find(|w| self.space.is_dialog_of(w.window, full) && w.rect.contains(p))
                .map(|w| w.window)
                .or_else(|| (self.bars.revealed == Some(full)).then_some(full))?,
            None => self.space.window_at_on(p, Some(self.heads[head].monitor))?,
        };
        if self.head_of_window(id) != head {
            return None;
        }
        let height = self.bar_height(id);
        self.windows.get(&id).filter(|w| w.mapped && height > 0.0)?;
        // A fullscreen window's rectangle is its screen, not its place
        // among the others.
        let (bx, by, width) = if self.bars.revealed == Some(id) {
            (lx as f32, ly as f32, self.heads[head].size.0 as f32)
        } else {
            let r = placed.iter().find(|w| w.window == id)?.rect;
            ((p.x - r.x) as f32, (p.y - r.y) as f32, r.w as f32)
        };
        if by < 0.0 || by >= height {
            return None;
        }
        // The buttons from the right edge: close the last.
        let mut right = width - INSET;
        for (part, _) in BUTTONS.iter().rev() {
            if bx >= right - BUTTON && bx < right {
                return Some((id, *part));
            }
            right -= BUTTON + BUTTON_GAP;
        }
        Some((id, Part::Title))
    }

    /// The button under the pointer lit, the one before put out.
    pub(crate) fn bar_hover(&mut self, x: f64, y: f64) {
        let busy = self.overview.open || self.lock.is_locked() || self.moving.is_some() || self.dragging.is_some() || self.bars.pressed.is_some();
        let now = if busy { None } else { self.bar_at(x, y).filter(|(_, p)| *p != Part::Title) };
        if now == self.bars.hovered {
            return;
        }
        let before = std::mem::replace(&mut self.bars.hovered, now);
        let tint = self.look.tint;
        for (on, (id, part)) in [(false, before), (true, now)].into_iter().filter_map(|(on, h)| h.map(|h| (on, h))) {
            let Some(w) = self.windows.get(&id) else { continue };
            let Some(i) = BUTTONS.iter().position(|(p, _)| *p == part) else { continue };
            let fill = if on { [tint[0], tint[1], tint[2], LIT] } else { [0.0; 4] };
            col(&mut self.scene, w.frame.bar.buttons[i], Prop::Fill, fill);
        }
        self.backend.redraw();
    }

    /// A press on a bar: whether its release is the bar's too.
    pub(crate) fn bar_press(&mut self, id: WindowId, part: Part, button: u32, x: f64, y: f64) -> bool {
        const BTN_LEFT: u32 = 0x110;
        if button != BTN_LEFT {
            return true;
        }
        // Focused where it is: the pointer stays where it pressed.
        self.space.focus(id);
        self.layer_keys = None;
        self.focus_keyboard();
        match part {
            Part::Title => {
                let double = self.bars.clicked.is_some_and(|(w, t)| w == id && t.elapsed() < DOUBLE);
                if double {
                    self.bars.clicked = None;
                    self.run(Action::ToggleMaximized);
                } else {
                    self.bars.clicked = Some((id, Instant::now()));
                    self.bars.pressed = Some((id, (x, y)));
                    self.arrange();
                }
            }
            Part::Scratchpad => self.run(Action::SendToScratchpad),
            Part::Fullscreen => self.run(Action::ToggleFullscreen),
            Part::Close => self.run(Action::CloseWindow(Some(id))),
        }
        self.bar_hover(x, y);
        true
    }

    /// The pointer moved with a title held: past a press, the window is
    /// moved as Mod and a drag move it. Whether the motion was the bar's.
    pub(crate) fn bar_dragged(&mut self, x: f64, y: f64) -> bool {
        let Some((id, at)) = self.bars.pressed else { return false };
        if (x - at.0).hypot(y - at.1) <= crate::app::PRESS {
            return true;
        }
        self.bars.pressed = None;
        self.bars.clicked = None;
        if !self.mod_press(id, at.0, at.1) {
            return true;
        }
        // Its release ends the move now, not a click.
        self.suppressed_buttons.remove(&0x110);
        self.pointer = at;
        self.pointer_moved(x, y, 0);
        true
    }
}
