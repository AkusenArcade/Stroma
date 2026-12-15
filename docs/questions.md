# Stroma — questions to settle before a plan

*Renamed from Protoma to Stroma on 2026-11-30 (his choice, question 80). The
answers below keep the old name where it was written.*

Status: 2026-11-25. Not a plan. To be asked in order, a round at a time: an
answer in round 1 removes or changes questions further down. Where there is a
leaning, it is said as *leaning*, to be argued with.

## What was asked for (his words, 2026-11-25)

A window manager of our own to complete the suite. As fluid and fast as niri,
with its overview (Umbriel's version of it is slightly better); as elastic as
Umbriel: several layouts, which also suit vertical screens; a scratchpad; HDR.
Good touchscreen and trackpad gestures. Friendly to gaming and to content
creation (screen capture, full OBS compatibility, mouse grab by games). Some
features nobody else has. Everything coherent with Bioma: its animations and
transitions, for a start.

Added the same day: he would rather not depend on xwayland-satellite, as niri
does. X11 is therefore Protoma's own (Xwayland run and managed by it).

## Facts the answers lean on (checked 2026-11-25)

- A Wayland "window manager" is a compositor: it also owns the GPU, the
  screens, input, capture and Xwayland. river 0.4 is the exception: policy is
  a separate client, through `river-window-management-v1` (stable).
- **Smithay** (Rust; niri, COSMIC): no colour management or HDR upstream.
  Issue #1143 and PR #982 are open, and so is its Vulkan renderer (#2165).
  Third-party branches exist for both Smithay and niri.
- **wlroots 0.20** (C; Umbriel, Sway): HDR works; on this desktop Umbriel
  drives DP-1 at PQ / BT.2020, 10 bit, today.
- **Umbriel**: C++23 on wlroots, MIT, repository created 2026-08-02, very
  active. Layouts scrolling, dwindle, master, stacking, per output and per
  workspace; scratchpads; HDR; tearing; shaders. No `ext-background-effect`.
- **niri**: Rust, GPL-3, 26.04. HDR absent; fifo, commit timing and syncobj
  still an open PR (#1449).
- **X11**: niri has no X window manager of its own and leaves X11 to
  xwayland-satellite. Umbriel has Xwayland built in (it opens its own DISPLAY;
  satellite is only optional there), as wlroots offers it. Smithay has a module
  for it too, which COSMIC uses (to be checked for what it lacks). river: to
  be checked.
- **Genoma**: Rust, wgpu/Vulkan, Luau, GPL-3; it is a Wayland *client*
  toolkit. Its PRD says it knows nothing of Bioma.
- Machines: desktop (RX 9070 XT; 3440×1440 165 Hz HDR, 1920×1080 touchscreen),
  laptop (Vega + RTX 3060, 2560×1600, scale 1.5), company laptop.

---

## Round 1 — what Protoma is (each answer changes everything after it)

1. **Why a compositor, and not Bioma on the ones there are?** Name the three
   things that bother you on niri and on Umbriel every day, and that a plugin,
   a patch or a setting could not fix. They are the acceptance test.
   **Answer (2026-11-25).**
   - *Games*: niri handles game windows badly and leans on gamescope. He wants
     everything on native Wayland; there niri struggles to capture the mouse
     and to start games straight in fullscreen.
   - *Overview while dragging a file*: impossible on Umbriel; possible on niri
     but awkward. The workflow could be better than both.
   - *Vertical scrolling layout*: niri has none, wanted for vertical monitors.
   - *Touch gestures*: both have some, neither as complete as they could be.
   - *Umbriel's animations*: not convinced (one evening of use).
   - *Technical*: full control of the layout (dynamic tiling, scrollable,
     floating); native wlr-layer-shell for Bioma; no IPC overhead between shell
     and compositor, in one process or with shared memory; if Genoma can be
     integrated with Smithay, one renderer for compositor and shell.
   (The last point also bears on questions 3, 4 and 5.)
   **Details (2026-11-25).**
   - *Games on niri*: those locked to a frame rate (Street Fighter) do not hold
     it steady outside gamescope. Under `PROTON_ENABLE_WAYLAND` many start in a
     window though set to fullscreen, and some get the screen's resolution
     wrong in their own graphics menus.
   - *Dropping a file through the overview*, as he wants it: start the drag;
     open the overview comfortably, by its key or a hot corner; the window
     under the pointer is highlighted, so it is certain which one has the focus
     on leaving; leave, and drop.
   - *Touch*: scrolling workspaces or columns sideways by touch is hard; three
     fingers, as on a trackpad, should do it. The overview: four fingers up, as
     on a trackpad, and something handier, a swipe in from an edge of one's
     choice. Touch input must land on the touch monitor (Umbriel put it on the
     other one).
   - *Vertical monitor*: none today; had them, and many users like them.
   **Checked the same day** (Umbriel 0.1.0 docs and commands, his configs):
   - Umbriel does have a vertical strip: `workspace_axis = "horizontal"`, per
     output. Vertical scrolling is then a reason against niri only.
   - Umbriel maps touch: `[input.touch] map_to_output`. Unset in his config
     (his niri config sets it).
   - VRR is on nowhere: neither niri's config nor Umbriel's asks for it
     (adaptive sync disabled on DP-1, 165 Hz; EDID range 48-165 Hz). 60 fps on
     165 Hz is 2.75 refreshes a frame, so never even. To be tried before the
     compositor is blamed.
   - His niri rule for games matches `steam_app_.*`. Under Proton's Wayland
     driver the app id may be another (the executable's name): to be read with
     `niri msg windows` while a game runs; unmatched, it opens as any window.
2. **Who is it for?** You; Bioma's users; anyone with any shell. Does Protoma
   without Bioma make sense, and does it have to be good there?
   **Answer (2026-11-25).** Above all for Bioma's users; anyone who wants it
   with another shell must be free to, as Umbriel is to Noctalia.
3. **The base.** Options, with what each costs:
   a. *Smithay from scratch*: Rust like everything else, full control; HDR and
      a Vulkan renderer become ours to write or to carry as branches.
   b. *wlroots from Rust or C*: HDR and gaming protocols ready; a C API under
      Rust bindings, or a project not in Rust.
   c. *Fork niri* (GPL-3): overview, scrolling and gestures on day one; other
      layouts, HDR and a different soul go against its design.
   d. *Fork Umbriel* (MIT): nearest to the list as asked; C++, four months old
      and moving fast, so a fork drifts quickly.
   e. *river 0.4 + our own window manager client*: the smallest work and the
      fastest to something usable; animations, overview, effects and gestures
      are limited to what river lets a client do.
   f. *Contribute upstream* (Umbriel or niri) and stop there.
   Which matters most: Rust everywhere, HDR early, or using it soon?
   Xwayland of our own (asked for) counts against (c), where it would have to
   be written, and is there already in (b) and (d).
   **Decided (2026-11-25): not at the desk.** A small prototype first: a nested
   Smithay compositor whose frame Genoma's renderer draws, with a real client's
   buffer imported as a texture. If it works, Smithay + Genoma; if not, wlroots.
   **Result, the same day: it works** (docs/prototype.md). Smithay for the
   protocols, Genoma for the pixels.
4. **Genoma's part.** Does Protoma draw with Genoma's renderer (wgpu,
   distance fields, shaders: one look, one timing set), or only borrow its
   language and look? Does Genoma become able to *be* a compositor, or is
   Protoma a Rust project beside it? Is a compositor's scene one of Genoma's
   milestones or forbidden to it?
   **Answer (2026-11-25).** Genoma's renderer draws Protoma, once the prototype
   says it can.
5. **Protoma and Bioma: one process or two?** Two: a crash of the shell never
   takes the windows, and Bioma stays portable. One: cells and windows in a
   single scene, so a window can truly grow from a cell; a fault takes both.
   A private protocol between two processes is the middle way. *Leaning: two
   processes and a private protocol.*
   **Answer (2026-11-25).** Two processes. Bioma sends Protoma its scene, not
   its pixels; a private protocol, never the only way in (question 2).
6. **"Compositors are peers."** It is a rule in Bioma's CLAUDE.md. With
   Protoma, does it stay (a fourth peer), or is Protoma the first-class home
   and the others supported? May Bioma have features only there?
   **Answer (2026-11-25).** It stays. Protoma is the fourth peer; Bioma has there
   only what is impossible elsewhere (the one scene).
7. **How much time, and in what order?** It is by far the largest project of
   the suite, measured in many months. Before, after or alongside Rizoma, OBS
   Touch Control and Floema? What must it do before *you* live in it daily?
   Is it fine that it is never finished?

   **Answer (2026-11-25).** Prototype now, as it is small; then Rizoma, OBS Touch
   Control, Floema; then Protoma proper, in small steps. Before that the features
   that set it apart have to be found, above all together with Bioma. Basic
   direction: **made for gaming and content creation workflows**. What it must do
   before he lives in it: still open.

## Round 2 — layouts and windows

8. Which layouts in v1: scrolling (niri), dwindle, master, stacking/floating,
   tabs, grid, monocle, others? Which do you actually use, and for what?
    **Answer (2026-11-30).** Scrolling is the default. Besides scrolling and dwindle, no layout borrowed from other window managers: Protoma gets layouts of its own, still to be designed (open to proposals), for its users: gaming, streaming and content creation, from video editing to music composition to 3D modelling.
9. Is a layout chosen per monitor, per workspace, per group of windows inside
   a workspace (a dwindle column in a scrolling strip)? Changed live, with an
   animation from one to the other?
    **Answer (2026-11-30).** The base layout is chosen per workspace and per monitor, and two layouts can sit side by side in the same workspace (e.g. a dwindle beside a vertical scrolling strip on a narrower part of the screen).
10. **Vertical screens**: which monitor, and what would you like to see there?
    Scrolling downwards, columns as full-width rows, automatic choice by
    aspect ratio, by rotation sensor?
    **Answer (2026-11-30).** Monitor orientation and layout orientation are independent, for full customisation: the user says which monitor is vertical (e.g. in Bioma's monitor settings) and picks each layout's orientation in layout management.
11. The **ultrawide**: is there a layout it deserves (a centred main window
    with wings, a focus zone)?
    **Answer (2026-11-30).** Yes: one of Protoma's own layouts is for ultrawides, called **Center Focus**, but it must work on any monitor.
12. Workspaces: dynamic and vertical (niri), fixed, named, per monitor or
    shared? Do they survive a monitor unplugged, and come back with it?
    **Answer (2026-11-30).** As niri/Umbriel: dynamic, with the option to declare named ones.
13. What opens a new window where: next to the focused one, by app, by rule,
    where the last one like it was? How much should it remember?
    **Answer (2026-11-30).** On the monitor/workspace under the pointer, unless a window rule says otherwise.
14. Floating: always on top of the tiling, a layer of its own, pinned,
    snapping to halves and quarters by drag?
    **Answer (2026-11-30).** Always above the tiling; they open centred and are moved by hand. No snapping needed.
15. **Scratchpad**: one or many, named, per app, per monitor? From where does
    it appear (an edge, a cell, the pointer), does it dim the rest, may several
    windows live in it? Dropdown terminal included?
    **Answer (2026-11-30).** A layer over the current workspace, entering from the left edge (from the bottom on a vertical screen), about half the screen. Scrolling layout of its own; several scratchpads, dynamic like workspaces (one alone since 2026-12-15: several were too much to keep in mind); not per monitor: whichever monitor opens it shows the same windows. A layer, so windows can be dragged with the mouse from the scratchpad to the workspace below and back. Undecided: over the workspace, or pushing it — to be reasoned out.
16. Window groups and tabs: wanted? Who draws the tabs, Protoma or Bioma?
    **Answer (2026-11-30).** Interesting, probably useful. To work across shells Protoma must manage the tabs; how, still to define.
17. Minimising: exists or not? If yes, where does a window go — into a Bioma
    cell that represents it?
    **Answer (2026-11-30).** No minimising: the scratchpad is for that.
18. Session restore: reopen applications and their places after a reboot?
    **Answer (2026-11-30).** Optional.
19. Window rules: by app_id, title, kind, monitor, time of day, mode
    (gaming, focus)? Edited in Bioma's Settings, in a file, or both?
    **Answer (2026-11-30).** Bioma's Settings write them into a config file, as they do today for the other compositors, which leaves Protoma usable with other shells.

### Decided after round 2 (2026-11-30)

- **Zones.** A workspace is split into zones, each with its own layout,
  orientation and share of the width; the border between two is dragged.
  One zone is the ordinary case; the two layouts side by side of question 9
  are two zones; Protoma's own layouts are arrangements of zones with a
  behaviour of their own. Windows move between zones by drag or keybind.
- **Protoma's own layouts** (besides scrolling, the default, and dwindle):
  - **Center Focus**: a main window of fixed width in the centre, two narrow
    wings of vertical scrolling stacks; a wing window taking focus swaps with
    the centre, animated. Any monitor, not only ultrawides.
  - **Stage**: one window is the stage (the game, OBS's scene) at an exact
    pixel size (e.g. 1920×1080, unscaled) whatever the screen; the others
    share what is left around it. Captured clean at the stream's size.
  - **Rack**: an application's child windows (VST plugins, palettes, tool
    windows, known by the xdg toplevel parent) line up in a rack beside the
    main one instead of floating; they go when it closes. For DAWs, Blender,
    GIMP.
  - **Reference**: a strip of live thumbnails (a reference picture, a tutorial
    video, chat) that grow under the pointer without taking focus. Maybe a
    kind of zone any layout can have rather than a layout.
- **Scratchpad: over the workspace, never pushing it.** Nothing below moves
  or resizes (a fullscreen game stays fullscreen at its size, a stream keeps
  its resolution). While a window is dragged, the scratchpad shrinks to a thin
  strip or turns transparent, so a window can be dropped anywhere below. No
  camera pan of a scrolling strip underneath (proposed, refused). Opening it
  over a game that grabbed the pointer takes the pointer away and gives it
  back on close; the game sees nothing else.

## Round 3 — overview, movement and look

20. What exactly does Umbriel's overview do better than niri's for you? What
    is still missing in both: search by typing, close and move by drag, a
    per-workspace wallpaper, scratchpads shown, all monitors at once?
    **Answer (2026-11-30).** From Umbriel keep: rounded workspace corners (following Bioma's radius) and a number on each window, focused by pressing that key. Moving by drag stays (every compositor has it). Closing from the overview: no, keybind only. Per-workspace wallpaper: no, too much chaos. **Yes** to finding a window by typing, and to the scratchpads shown.
21. In the overview, do Bioma's cells stay, fold away, or take part?
    **Answer (2026-11-30).** As on the other compositors.
22. Should the overview be zoomable without steps, from one window to all
    workspaces (a map)? That would be a different idea from both.
    **Answer (2026-11-30).** Yes: a continuous zoom whose far end resembles Umbriel's/niri's overview, but that can stop anywhere when driven by a keybind with the scroll wheel or a pinch gesture.
23. **Bioma's rules applied to windows.** "Nothing appears from nowhere":
    from where does a window grow — the launcher result, the dock icon, the
    parent window, the pointer? Where does it go when closed, minimised, sent
    to another workspace?
    **Answer (2026-11-30).** The pointer: windows open on the workspace under it, so it is their natural origin.
24. "Grow by animating width and height, never scale": for windows a resize
    asks the client for frames, and clients are late. Stretch the old frame,
    crossfade, hold, or a shape that grows with the content fading in
    ("content leaves before its shape")?
    **Answer (2026-11-30).** He decides after seeing several trials side by side.
    **2026-12-10, seen:** hold — never stretched, never empty, the larger picture of the two cut by the frame.
25. "Movement means something": which window animations would encode a value?
    (Load, audio, activity, urgency, time since last used.)
    **Answer (2026-11-30).** Fits Bioma and the suite's apps, hard to apply to Protoma. Not for now.
26. Physics: springs everywhere, interruptible and following the finger, or
    Bioma's timing set? One source of timing for both?
    **Answer (2026-11-30).** One source of timing for both, but a user running Protoma without Bioma must be able to set it in Protoma's config file.
27. Borders, focus ring, shadows, rounding, gaps: as cells (glass, rim), or
    quieter than cells so content wins? Do windows have Bioma's glass? What
    marks the focus: rim, light, dim the others, nothing?
    **Answer (2026-11-30).** Windows have Bioma's frosted glass and coloured borders; rounding follows Bioma; gaps set in Protoma's page of Bioma's Settings or in the config file. By default (configurable) the focused window is less transparent and its border full colour.
28. Server-side decorations: none, a minimal capsule, only for floating?
    Blur behind translucent windows: how much may it cost?
    **Answer (2026-11-30).** None.
29. Organic elements (mycelium between related windows, membranes that touch
    and fuse): beautiful or noise? Off in performance mode?
    **Answer (2026-11-30).** Not decoration, a feature: a keybind binds two or more windows with a tissue like Bioma's; bound windows are then moved and resized together. Needs **multi-selection** of windows, which is also wanted on its own: move several windows together, in place or to another workspace.
30. Wallpaper: drawn by Bioma as now, or by Protoma (parallax, overview,
    per workspace)?
    **Answer (2026-11-30).** Left to me, the most efficient way; in the overview yes, as Umbriel does, with rounded corners driven by Bioma's settings. See the decision below.
31. What is the budget at rest and in motion? *Leaning: Genoma's rule — zero
    frames and zero wake-ups at rest; never a dropped frame at 165 Hz.*
    **Answer (2026-11-30).** Agreed: zero frames and zero wake-ups at rest; never a dropped frame at 165 Hz.

### Decided after round 3 (2026-11-30)

- **Overview**: rounded workspaces (Bioma's radius), a number per window to
  focus it by key, drag to move, type to find a window, scratchpads shown,
  one wallpaper behind it all. Reached by a continuous zoom (wheel+keybind,
  pinch) that may stop anywhere between one window and the full map.
- **Windows grow from the pointer** and are drawn as Bioma's cells: frosted
  glass, coloured lit border, Bioma's radius; no server-side decorations.
  Focused window: less transparent, border at full colour (configurable).
  Gaps from Bioma's Settings or Protoma's config.
- **Timing**: one source shared with Bioma; Protoma's config can set it alone.
- **Tissues of windows** (new feature): multi-selection of windows (move
  several in place or to another workspace), and a keybind that binds the
  selected windows into a tissue, moved and resized as one.
- **Wallpaper (my call, as he asked):** Bioma owns it (choice, transitions,
  effects) and sends it with its scene, so Protoma draws it inside its own
  frame: one texture, no extra surface or copy, and the overview reuses the
  same texture behind every workspace with Bioma's radius. Without Bioma,
  Protoma shows a plain image or colour from its config. On the other
  compositors Bioma keeps its background layer as today.
- Resize behaviour (24) waits for trials side by side; live values in window
  animations (25) are out for now.

## Round 4 — input and gestures

32. Keyboard model: niri's, Umbriel's, yours? Modes/submaps, leader keys,
    chords? Bindings in Bioma's Keybinds page as today, hot-reloaded?
    **Answer (2026-11-30).** niri's model works well for him; modes/submaps, leader keys and chords needed explaining (explained 2026-11-30; chosen: niri's flat model plus optional **modes** (submaps) for families such as resize and move, Bioma showing a cell with the keys while a mode is on; no leader keys or chords in v1). Bindings written by Bioma's Keybinds page as today.
33. Trackpad: which gestures, with how many fingers, and which must follow
    the fingers continuously (workspaces, overview, scrolling, resize,
    scratchpad, Bioma's cells)?
    **Answer (2026-11-30).** Two-finger scroll; pinch to zoom; three-finger swipe moves between columns in scrolling; four-finger swipe opens the overview; three- and four-finger taps (three-finger tap opens the scratchpad by default). Everything follows the fingers continuously, and fast flicks work too. Against niri: there the swipe needed grows with the column's width, so full-width columns are tiring to change; in Protoma the travel for one column is fixed, never proportional to its width.
34. Touchscreen: is HDMI-A-1 used only by touch at times? Edge swipes, moving
    and resizing by finger, a window menu, an on-screen keyboard (ours?),
    gestures passed on to the app under the finger?
    **Answer (2026-11-30).** No on-screen keyboard for now. Edge swipe for the scratchpad, three-finger column scroll, drag, long press for right click, four-finger swipe up for the overview, pinch to zoom.
35. Pen/tablet, gamepad as desktop navigation, MIDI or macro pads?
    **Answer (2026-11-30).** Later. Devices must work in the applications that use them, which is mostly independent of the compositor.
36. Mouse: focus follows it or not, warp, side buttons, drag on empty desktop,
    hot corners? A pointer drawn by Bioma (trail, shape, magnifier/zoom)?
    **Answer (2026-11-30).** Focus follows the mouse by default, configurable, and warp too. Side buttons must not conflict with applications that use them. No drag on empty desktop. Hot corners optional. The pointer is Protoma's, so it works without Bioma (see below).
37. Accessibility: zoom (waiting on niri PR #3246 today), sticky keys, colour
    filters, screen reader, reduced motion — which are v1?
    **Answer (2026-11-30).** Native zoom, absolutely. The other accessibility features: a precise list first, then decide when.
38. lan-mouse, wayvnc, input capture (libei), remote desktop: must they work?
    **Answer (2026-11-30).** Yes, all must be usable on a Protoma system.
39. Keyboard layouts, compose, num lock (niri resets it), input methods
    (fcitx5): what do you need beyond us-intl?
    **Answer (2026-11-30).** Any keyboard layout, as in niri. Num lock on by default, with a setting. He needs us-intl with dead keys and Italian ISO; everyone must be able to use Protoma.

### Decided after round 4 (2026-11-30)

- **Gestures follow the fingers and take flicks.** A gesture's travel is fixed
  in finger distance, never scaled by what it moves (a full-width column
  changes with the same swipe as a narrow one); a fast flick completes it.
  Trackpad: 2-finger scroll, pinch zoom, 3-finger swipe columns, 4-finger
  swipe overview, 3-finger tap scratchpad (default), 4-finger tap free.
  Touch: edge swipe scratchpad, 3-finger columns, drag, long press = right
  click, 4-finger swipe up overview, pinch zoom.
- **Pointer drawn by Protoma** (hardware cursor plane, XCursor theme), so it
  works without Bioma; Bioma supplies its palette-driven cursor theme as today.
- **Native zoom in v1.** Accessibility: list first, schedule after.
- Focus follows mouse and warp: on by default, configurable. Hot corners
  optional. Side buttons left to applications unless bound.
- Remote and capture (lan-mouse, wayvnc, libei, remote desktop) must work.
- Any xkb layout; num lock on by default (setting).

## Round 5 — screens, colour, hardware

40. **HDR**: for games only, for video, for the whole desktop? SDR brightness
    per monitor, per-app override, HDR screenshots and recording? Auto HDR
    for SDR games (inverse tone mapping)?
    **Answer (2026-11-30).** Umbriel's handling seems good; optimisations welcome. No HDR video recording. Screenshots of an HDR screen must look right, never the washed-out/overexposed shots Windows gives (today on Umbriel with DP-1 in HDR they come out right): captures are tone-mapped to SDR.
41. ICC profiles and calibrated colour for content creation: needed?
    **Answer (2026-11-30).** Yes, needed.
42. VRR: always, fullscreen only, per app? Mixed refresh rates must never
    slow each other — any case where you see it today?
    **Answer (2026-11-30).** A setting: off, always, or fullscreen applications only. Monitors handled independently (he uses VRR on one only).
43. Scaling: fractional per monitor; what about XWayland apps, sharp or blurred?
    **Answer (2026-11-30).** Fractional per monitor as Umbriel. XWayland applications sharp, absolutely.
44. Hybrid GPUs: which GPU draws, which scans out, an app sent to the other
    one by rule? Is the RTX 3060 laptop a v1 target? NVIDIA in general?
    **Answer (2026-11-30).** Desktop: always the discrete GPU when there is one. Laptop: integrated on battery, discrete on mains.
45. Hotplug, mirroring, docking profiles, virtual outputs (a tablet as a
    screen), DDC brightness, night light, OLED care?
    **Answer (2026-11-30).** For now, what Umbriel does.
46. Minimum hardware: old iGPUs, software rendering, ARM?
    **Answer (2026-11-30).** Umbriel's requirements as a base, if stated; adjusted by measured performance.

### Decided after round 5 (2026-11-30)

- Umbriel is the reference for HDR, outputs, hotplug and minimum hardware; it
  runs on wlroots 0.20, which has what Smithay lacks for HDR (see the facts).
- HDR captures tone-mapped to SDR so they look as the screen does.
- ICC / calibrated colour: wanted.
- VRR per monitor: off, always, fullscreen only.
- XWayland sharp at fractional scale (apps get real pixels; they scale
  themselves via Xft.dpi/GDK_SCALE, which Protoma sets).
- Render GPU: discrete on desktops; on laptops integrated on battery, discrete
  on mains. Open: changing the render GPU while running means rebuilding the
  renderer and re-importing every client buffer; to be measured (on the
  RTX 3060 laptop the internal panel hangs off the iGPU).

## Round 6 — gaming

47. Which games and launchers (Steam, Proton, Battle.net, emulators)? Native
    Wayland games, XWayland, gamescope inside: which must be perfect?
    **Answer (2026-11-30).** All of them: Protoma must be at least on par with the other compositors.
48. Mouse grab: locked and confined pointer are protocols; what fails for you
    today, in which game? Should an escape gesture/key always exist?
    **Answer (2026-11-30).** Native Wayland games on niri generally fail to keep the mouse. Games grab the mouse by default; a keybind frees it.
49. Latency: tearing allowed per game, direct scanout, presentation timing,
    frame limiter, a measurement shown by a cell?
    **Answer (2026-11-30).** Measured latency shown in a cell: interesting, put in Bioma's "Nuove idee" (done 2026-11-30). Everything else as Umbriel, where gaming has been good.
50. Should Protoma embed what gamescope does: upscaling (FSR), integer scaling,
    forced resolution, frame cap, per-game HDR?
    **Answer (2026-11-30).** Probably unneeded since gamescope exists; kept in mind for later.
51. A "game mode" of the compositor: which monitor is left alone, what stops
    (effects, notifications, cells), triggered how — with Bioma's performance
    mode and GameMode?
    **Answer (2026-11-30).** Not needed: Bioma's performance mode is used. Revisit only if real benefits show.
52. Anti-cheat and overlays (MangoHud, Discord, Steam), VR (DRM lease)?
    **Answer (2026-11-30).** Overlays must work correctly.
53. Alt-Tab out of fullscreen, multi-monitor games, a game kept running and
    visible while the rest is used — as a picture in a cell?
    **Answer (2026-11-30).** As Umbriel. A game keeps running in its window and workspace while the overview is open, another workspace is shown, or another window of the same workspace has focus. The game as a picture in a cell: a future feature.

### Decided after round 6 (2026-11-30)

- Parity with niri/Umbriel for every game path (native Wayland, XWayland,
  Proton, gamescope nested, emulators) and overlays (MangoHud, Steam, Discord).
- Pointer lock/confine honoured by default for games (niri fails at it today);
  a keybind always frees the pointer.
- Latency, tearing, scanout, game running unseen: behave as Umbriel.
- No compositor game mode (Bioma's performance mode serves); no built-in
  gamescope features for now; game-in-a-cell later.

## Round 7 — content creation and capture

54. OBS: which sources and how — portal/PipeWire (windows, screens, regions),
    virtual camera, game capture plugin, per-app audio, hotkeys through the
    GlobalShortcuts portal? What is missing today?
    **Answer (2026-11-30).** OBS must have screen capture through PipeWire, game capture (usually obs-vkcapture) and per-app audio. Nothing missing today.
55. Capture of a window that is hidden, minimised, or on another workspace,
    at full rate? A window captured at a size other than the one on screen?
    **Answer (2026-11-30).** Yes, hidden windows captured at 60 fps at least. A game running in a smaller window must be captured correctly.
56. Excluding things from capture: notifications, passwords, Bioma's cells,
    private windows — by rule? A privacy indicator?
    **Answer (2026-11-30).** Nothing hidden from captures; exclusion options maybe later.
57. Our own recorder in Protoma (zero-copy, VA-API/NVENC, replay buffer of the
    last N minutes), or leave it to OBS/gpu-screen-recorder?
    **Answer (2026-11-30).** Redundant: content creators and streamers all use OBS.
58. Screenshots: region, window with its shadow and transparency, scrolling,
    annotation, HDR? Colour picker, ruler, OCR?
    **Answer (2026-11-30).** Every feature of Bioma's utility cell must work; Bioma's utility also gets a tool to draw annotations on the screen, besides zoom.
59. A presenter's layer: drawing on the screen, pointer highlight, keys shown,
    zoom on the pointer, a stage (one window centred and the rest hidden)?
    **Answer (2026-11-30).** Yes: drawing on the screen, pointer highlight, keys shown, zoom on the pointer, all useful.
60. Streaming scenes: could a Protoma workspace *be* an OBS scene (layout,
    sources and transitions in common with OBS Touch Control)?
    **Answer (2026-11-30).** Extremely useful: an OBS capture source bound to a workspace.

### Decided after round 7 (2026-11-30)

- Capture through PipeWire and the portal at parity; obs-vkcapture and
  per-app audio work (they are client/PipeWire side).
- **Hidden windows are captured at 60 fps at least** (scratchpad, other
  workspace, behind the overview), at their own size, not the on-screen one.
- **A workspace as a capture source**: Protoma renders a chosen workspace
  offscreen at its own resolution and offers it as a PipeWire stream, shown
  or not. Candidate differentiator; ties in with Stage and OBS Touch Control.
- Nothing excluded from capture for now; no built-in recorder (OBS).
- Presenter tools (drawing, pointer highlight, keys shown) live in Bioma's
  utility cell, so they work on every compositor; Protoma's part is a layer
  above everything that captures can include.

## Round 8 — what nobody else has

For each: does it attract you, is it noise, what would you make of it?

61. Windows as cells: a window contracts into a living capsule on a membrane
    (thumbnail, progress, audio), and grows back from there.
    **Answer (2026-11-30).** Another kind of minimising: dropped for now, unless users ask for it.
62. Mitosis and fusion: splitting and joining windows or groups as cells do;
    a group as a tissue with one membrane.
    **Answer (2026-11-30).** Yes: merged with his tissue of windows (round 3, 29); mitosis and fusion become how binding and unbinding look.
63. A map instead of workspaces: a plane without edges, zoom as navigation.
    **Answer (2026-11-30).** **Wanted, possibly the killer feature.** As he understands it: moving among windows and workspaces like on a Figma canvas, windows as frames; the camera may follow the mouse softly. Workspace borders must stay readable so moving a window between workspaces is easy: perhaps they appear while a window is dragged, as if the dragged window shed light on the borders near it.
    Follow-up (2026-11-30): the camera moves only when asked (a dragged
    window near the screen edge, a pan gesture or keybind, focus going to a
    window out of view), never by following the pointer at rest. A: a
    workspace is a room on the plane with its own zones and layouts; the map
    arranges rooms. B: one shared plane, each monitor a camera on it. C:
    workspaces in a line as niri, along the axis crossing that monitor's
    scrolling direction.
64. Memory of activity: things used together drawn near each other by
    themselves; "put me back as yesterday at 18".
    **Answer (2026-11-30).** Very good; explore in detail when it is built.
65. Focus that breathes: what is not used recedes, slowly, by a real value.
    **Answer (2026-11-30).** Maybe.
66. Time travel: the last minutes of a window, or of the layout, scrolled back.
    **Answer (2026-11-30).** Yes: a Ctrl+Z at compositor level (layout and window placement undone step by step).
67. Themes that reach into windows: a retint of any app by shader, per app.
    **Answer (2026-11-30).** Queued: he needs to see examples to judge whether it is needed.
68. Compositor scripts in Luau, hot-reloaded: layouts, rules, effects and
    gestures written as Bioma's cells are. Perhaps the true novelty: is
    the *layout itself* a script anyone can write?
    **Answer (2026-11-30).** An interesting level of customisation; not for v1, kept in memory.
69. What is yours, that is not here?
    **Answer (2026-11-30).** Enough on the table for now; he will say when something else comes.

### Decided after round 8 (2026-11-30)

- **The map (63) is the candidate killer feature**: one plane, monitors as
  cameras, workspaces as rooms in a line (crossing the monitor's scrolling
  axis), zones and layouts inside each room, a continuous zoom from one
  window to everything, borders lit by a dragged window as it nears them.
- **Compositor undo (66)**: placement and layout changes undone step by step.
- **Tissues with mitosis and fusion (62)**: binding windows looks like cells
  joining; unbinding like a division.
- Later or maybe: activity memory (64, explore when built), breathing focus
  (65, maybe), per-app retint (67, needs examples), Luau layouts (68, not v1).
- Dropped: windows contracted into capsules (61), unless users ask.

## Round 9 — structure, safety, project

70. Configuration: Luau, JSON in two layers as Bioma, a declarative file? Can
    a mistake ever leave you without a session?
    **Answer (2026-11-30).** Lua as Hyprland is fine if better; he has not used it. Left to me: see the decision below.
71. IPC: niri-like JSON so scripts and Bioma's backend come for free? A
    command-line tool? Compatibility with niri's or wlr protocols on purpose?
    **Answer (2026-11-30).** Agreed: niri-like JSON IPC and a `protoma msg` command.
72. Which protocols must be there for Bioma to lose nothing
    (`ext-background-effect`, layer-shell, data-control, session-lock, idle,
    gamma, output management, foreign-toplevel, screencopy, virtual input)?
    **Answer (2026-11-30).** Yes: everything Bioma uses today is there from the first day.
73. Crash: restart without losing the windows (is it worth what it costs)?
    A safe mode? What is drawn when the shell dies?
    **Answer (2026-11-30).** If Protoma crashes, what other window managers do (the session ends). If Bioma crashes, Protoma keeps working with its own keybinds.
74. Security: which apps may capture, inject input, read the clipboard;
    sandboxed apps (security-context); asked by a Bioma dialog?
    **Answer (2026-11-30).** Bioma's polkit by default.
75. X11 is built in, without xwayland-satellite (settled). Left to say: started
    always or at the first X11 app; scaled sharp or blurred on a fractional
    screen; rootful for one app when wanted; clipboard and drag between X11
    and Wayland; which X11 apps and games must be perfect; what bothers you
    about satellite today?
    **Answer (2026-11-30).** xwayland-satellite caused him trouble when its updates brought regressions. Left to me: the most efficient way, as the others do it.
76. Portal: our own xdg-desktop-portal backend (capture, shortcuts, remote
    desktop, with dialogs drawn by Bioma, the file chooser by Rizoma)?
    **Answer (2026-11-30).** Yes, if it brings advantages over a ready-made one.
77. Session: greeter entry, systemd units, the lock as a separate process
    with its guard as now?
    **Answer (2026-11-30).** Yes, as now.
78. Testing: headless backend, recorded input, nested in the current session;
    measured on which machines; how is a regression of a frame caught?
    **Answer (2026-11-30).** Agreed.
79. Licence (a fork of niri is GPL-3; Umbriel is MIT; Genoma is GPL-3),
    repository public from when, AUR package, distro?
    **Answer (2026-11-30).** GPL-3, as Genoma.
80. Is the name settled? "Protoma" reads as protoplasm and is free on
    crates.io and the AUR (no such name among GitHub's first results either); the
    suite's later names are
    botanical (Rizoma, Xilema, Floema). In or out of that rule, on purpose?
    **Answer (2026-11-30).** An invented name to make sense of the hierarchy; open to proposals.
81. What would make you stop: what result, by when, tells us it is not worth it?
    **Answer (2026-11-30).** Nothing: he is convinced it is worth it.

### Decided after round 9 (2026-11-30)

- **Configuration: declarative TOML in v1** (my call, as he asked). Bioma's
  Settings must read and rewrite it safely, and a program cannot reliably
  rewrite code; Bioma writes its own included file, the user's file wins, as
  with Hyprland and Umbriel today. A broken file keeps the last good
  configuration and says so. Luau arrives with layouts as scripts (68),
  as an extension, not as the config.
- IPC: niri-like JSON + `protoma msg`. Every protocol Bioma uses, day one.
- Protoma crash: the session ends, as elsewhere. Bioma crash: Protoma keeps
  running with its own keybinds.
- Permissions (capture, input, clipboard) asked through dialogs drawn by
  Bioma, like its polkit agent.
- **XWayland built in, started at the first X11 client** (my call: GNOME,
  KDE, Hyprland, Sway, Umbriel all embed it; only niri uses satellite).
  Smithay's xwayland + X11Wm; the X server is the distro's Xwayland, whose
  regressions hit every compositor alike and are rare. Started lazily so it
  costs nothing until an X11 app (Steam) appears.
- **Own portal backend for ScreenCast, RemoteDesktop and GlobalShortcuts**:
  needed anyway for the workspace as a capture source (60) and the
  picker drawn by Bioma; the rest (file chooser…) stays on the existing
  backends, Rizoma possibly serving the file chooser later.
- Session as now (greeter entry, systemd units, lock as its own process).
- Tests: headless backend, recorded input, nested; a dropped frame is a
  failing test.
- GPL-3. Name: Protoma unless a better one comes (proposed: Stroma, see the
  chat of 2026-11-30).
- No stop condition.

