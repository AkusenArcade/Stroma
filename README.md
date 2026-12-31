<h1 align="center">
  <img src="docs/media/logo.png" width="240" alt="Stroma — A Living Compositor">
</h1>

A Wayland compositor for gaming, streaming and content creation, and the
compositor of the Bioma suite. [Smithay](https://github.com/Smithay/smithay)
speaks the protocols, [Genoma](https://github.com/AkusenArcade/Genoma)'s
renderer draws the pixels, and the shell runs beside it as a separate
process: [Bioma](https://github.com/AkusenArcade/Bioma) or any other.

**Beta.** It is the author's daily desktop, on AMD and NVIDIA, one screen or
several, HDR included; expect rough edges, and report them.

## What it does

- **Layouts**: scrolling columns (as niri), dwindle and monocle, chosen per
  monitor and per room. **Zones** divide a room into layouts side by side,
  from presets (`beside`, `center-focus`, `stage`) or your own, with
  draggable lines; a dialog can go to a **rack** beside its window.
- **Rooms** (workspaces) on a **map**: one plane, every monitor a camera on
  it. The overview is the map from afar, zoomed continuously from one room
  to all of them, with window numbers, typing to find a window, and drags
  between rooms.
- **Scratchpad**: a layer from the left edge, over the room, never pushing
  it.
- **Groups** shown as tabs; **selection** of several windows moved together;
  **tissues**, windows bound side by side as one (scrolling only), by a key
  or by themselves for the programs you name; **undo and redo** of layout changes.
- **Games**: pointer lock and confine, a key that always frees the pointer,
  fullscreen at the right mode, variable refresh, direct scanout; Xwayland
  built in and started at the first X11 client. While Steam streams to
  another device (Steam Link, a Steam Deck), the monitor it sends takes
  that device's resolution, so an ultrawide does not arrive as a strip.
- **HDR and colour**: HDR10 output, colour management for clients,
  per-monitor SDR brightness.
- **Capture**: its own portal backend for screen casts (monitors, windows,
  a whole room), remote desktop and global shortcuts; screencopy for tools
  such as grim and OBS.
- **Touch, touchpad and zoom**: gestures with fixed travel, native zoom,
  accessibility (colour filters, slow and sticky keys).
- **The shell's look on windows**: a shell speaking `stroma-scene-v1` (Bioma
  does) gives the windows its rings, corners, glass and motion; without
  one, Stroma has its own.

## Install

On Arch Linux, from the AUR:

```sh
paru -S stroma          # or yay, or makepkg from packaging/aur
```

Then choose **Stroma** in your display manager, or run `stroma-session`
from a text console. `stroma` with no options runs it in a window inside
another compositor, to try it.

From source: clone [Genoma](https://github.com/AkusenArcade/Genoma) beside
this repository (`Genoma/` next to `Stroma/`), then `cargo build --release
-p stroma`. `scripts/install-session` builds it and writes a session entry
for the greeter.

It needs a Vulkan driver, libinput, seatd or logind, PipeWire for screen
casts, and Xwayland for X11 programs.

## With Bioma

Install `bioma-shell`, start a Stroma session and run `bioma-shell start`
once from a terminal (Mod+T). On a first install that opens Bioma's setup,
whose STROMA step puts Bioma's keys and autostart into Stroma's configuration
as files of their own. Bioma's Settings then have a STROMA page. Step by
step, in [Bioma's README](https://github.com/AkusenArcade/Bioma#with-stroma).

Bioma already set up on niri or another compositor? Its setup does not open
again: run these once in the Stroma session instead (from Bioma's own
checkout, `scripts/install` and `scripts/shell start`):

```sh
bioma-install --compositor stroma --autostart   # Bioma's keys, and its start at login
bioma-shell start                               # and now
```

The whole way from niri, keeping it as the way back, is in
[Already running Bioma on niri](https://github.com/AkusenArcade/Bioma#already-running-bioma-on-niri).

## Configuration

One TOML file, `~/.config/stroma/config.toml`, which may `include` others;
a running Stroma reads it again when it is saved, and refuses a file it
cannot read, keeping the last good one. Where there is none, the first start
writes one (`crates/stroma-config/src/default-config.toml`): a few settings
shown in comments, and a rule floating a browser's sign-in windows.

```sh
stroma config check          # is the configuration readable?
stroma config binds          # every key, and where it comes from
stroma config bind mine Mod+B "spawn firefox"   # into mine.toml
stroma msg windows           # the running compositor, as JSON
stroma msg action toggle-overview
stroma crash                 # the last crash report (`stroma crash list`: all)
```

A session that ends by a fault leaves a report in
`~/.local/state/genoma/crashes` (`$XDG_STATE_HOME`), sent nowhere: read it,
then attach it to an [issue](https://github.com/AkusenArcade/Stroma/issues).

Stroma's own keys lie under what the files bind. The first ones to know:

| Key | Does |
| --- | --- |
| Mod+T | a terminal (`xdg-terminal-exec`) |
| Mod+Q | close the window |
| Mod+Tab | the overview |
| Alt+Tab / Alt+Shift+Tab | the windows by last use, as niri's (Alt+`: one program's) |
| Mod+arrows | focus the column or row beside |
| Mod+F / Mod+Shift+F | maximise / fullscreen |
| Mod+Shift+V | floating |
| Mod+Shift+O | pinned: over everything, in every room (a browser's picture-in-picture is by itself) |
| Mod+1…9 | go to a room |
| Mod+Ctrl+Space | the room's next layout |
| Mod+middle button, Mod+` | the scratchpad (with Ctrl: the window into it) |
| Mod+Shift+S | select the window (Mod+Shift+click too) |
| Mod+Shift+B | bind the selection into a tissue, or unbind |
| Mod+Shift+G | group with the neighbour, shown as tabs |
| Mod+Shift+Z / Mod+Ctrl+Shift+Z | undo / redo |
| Mod+Escape | free the pointer from a game |
| Mod+Shift+E | quit |

Programs whose windows belong together bind into a tissue as they open, or
at once when the tissue is declared with them open:

```toml
[[tissue]]
name = "Code"
apps = ["^dev\\.zed\\.Zed$", "^floema$"]   # regular expressions on the app-id
```

Two or more of them in one room come side by side in the order written, the
first window of each; a window's width stays its own. Unbound by hand
(Mod+Shift+B) they stay apart until one is closed and opened again. A
program's new windows open as tabs of the one it has with `group = true` in
its `[[rule]]`.

`own-keys = false` at the top of the configuration leaves the files' binds
alone, none of Stroma's own: what a login screen's compositor needs, where
no key may start a program (Bioma's greeter runs Stroma so).

## Documents

- `CHANGELOG.md`: what each release changed.
- `docs/plan.md`: the plan, phase by phase, with what each one built.
- `docs/scene-protocol.md` and `protocol/stroma-scene-v1.xml`: how a shell
  hands its surfaces and look to Stroma.
- `docs/questions.md`: what Stroma is, settled question by question.

GPL-3.0-or-later.
