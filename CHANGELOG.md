# Changelog

What each release of Stroma changed for the person using it. Versions follow
[semantic versioning](https://semver.org); the configuration and the
`stroma msg` interface may still change before 1.0, and each such change is
marked **Breaking** with what to change.

## 0.1.0-beta.2 — 2026-12-14

- `own-keys = false` in the configuration: the files' binds alone, none of
  Stroma's own (no terminal on Mod+T, no quit). `stroma config binds`
  lists them so. A login screen's compositor says it: Bioma's greeter now
  runs on Stroma too, where niri, Hyprland and Umbriel are not installed.

## 0.1.0-beta.1 — 2026-12-14

The first public release: Stroma as a daily desktop.

- Scrolling, dwindle and monocle layouts, per monitor and per room; zones
  with presets (`beside`, `center-focus`, `stage`, your own saved by name),
  draggable lines, a rack for dialogs.
- Rooms on a map: the overview zooms continuously from one room to every
  room of every monitor; window numbers, typing to find, drags between
  rooms, borders lit by a dragged window.
- Scratchpad from the left edge; groups as tabs; multi-selection
  (Mod+Shift+S, Mod+Shift+click); tissues of windows in scrolling
  (Mod+Shift+B; elsewhere a notification says why); undo and redo.
- Games: pointer lock and confine, Mod+Escape frees the pointer, variable
  refresh, direct scanout, Xwayland built in.
- HDR10 and colour management; native zoom; touch and touchpad gestures;
  colour filters, slow and sticky keys.
- Portal backend for screen casts (monitors, windows, a room), remote
  desktop and global shortcuts; screencopy.
- `stroma config` and `stroma msg` for the configuration and the running
  compositor; a configuration that does not read leaves the last good one.
- A shell speaking stroma-scene-v1 version 6 (Genoma 0.1.32, Bioma
  1.0.0-beta.90) gives the windows its look, and its tissues' padding and
  opacity.
