# Stroma — the plan

2026-11-30. Written from `questions.md` (nine rounds, all answered) and
`prototype.md`. Where this plan and an answer there disagree, the answer wins
and this file is wrong.

Stroma is the suite's compositor: the supporting tissue the windows and
Bioma's cells live in. Smithay speaks the protocols, Genoma's renderer draws
the pixels, Bioma is a separate process that sends its scene. It is made
above all for gaming, streaming and content creation, and it is the fourth
peer of niri, Hyprland and Umbriel: Bioma has here only what is impossible
elsewhere.

## Principles that shape every phase

- **The model is designed in from the start, even where it is shown later.**
  Retrofitting it would mean redoing the core, as an override layer would
  have meant redoing Bioma's config loading:
  - *Space*: one plane; monitors are cameras on it; workspaces are rooms on
    the plane, in a line across the monitor's scrolling axis. Phase 1 shows
    one camera per monitor sitting still on one room, but positions are plane
    coordinates from the first line of code. This is what the map (phase 8)
    needs.
  - *Layout*: a room holds **zones**, each with a layout, an orientation and a
    share; a layout is code that places windows inside one zone. Phase 1 has
    one zone and scrolling; nothing assumes there is only one.
  - *Changes*: every placement change (move, resize, send, bind, zone change)
    is a recorded transaction, so undo (phase 9) is a walk back the log, not a
    rewrite.
  - *Selection*: what an action applies to is a set of windows, usually of
    one. Multi-selection and tissues (phase 9) then cost no new paths.
- **At rest: zero frames, zero wake-ups. In motion: never a dropped frame at
  165 Hz.** Measured in tests, not hoped for.
- **Everything works without Bioma.** Keybinds, config, pointer, wallpaper
  (a plain image), permissions fall back to Stroma's own. If Bioma dies, the
  session goes on.
- **Config is declarative TOML.** Bioma's Settings write their own included
  file; the user's file wins; a broken file keeps the last good config and
  says so. Luau comes later, for layouts as scripts.
- **Gestures follow the fingers and take flicks**; the travel of a gesture is
  fixed in finger distance, never scaled by what it moves.
- **Each phase ends with something he can try**, nested first, then on the
  machine. Nothing is merged that has not been measured.

## Phases

Estimates are working weeks, offscreen verification included; his own test
stays his. The total is many months, as round 1 said; the order puts what he
needs to live in it first, then what nobody else has.

### 0. Foundations — 2 weeks

- Repository, GPL-3, crate layout: `stroma` (the compositor, and `stroma msg`,
  its socket's client), `stroma-space` (the model: plane, rooms, zones,
  cameras, the log, the selection; no Smithay, tested alone), `stroma-config`,
  `stroma-ipc`. **Done 2026-11-30.**
- **Genoma cut in two**: its renderer usable in-process by a compositor, with
  no Wayland client side (the prototype's `external.rs` lands in Genoma's main
  branch as a real feature; the `protoma-prototype` branch is then retired).
  **Done**: `genoma-render`, `genoma-scene` and `genoma-core` carry no
  Wayland client code, Stroma draws with them in-process, pictures come in
  by `external` (shm, dmabuf) and frames go to a swapchain or an offscreen
  target (2026-12-01); the prototype branch is gone.
- **The scene protocol experiment** (prototype.md: "the next thing to try,
  before KMS"): Bioma sends Stroma its scene, not pixels; one cell and one
  window drawn in one frame from two processes. It decides how Genoma's scene
  crosses the process boundary. **Done 2026-11-30** (docs/scene-protocol.md):
  the draw list crosses, by `stroma-scene-v1`; his Bioma ran on Stroma with
  its glass over live windows; lists cost no more CPU than pixels and save
  hundreds of MB of VRAM; the frost is the cost to bring down in phase 1.
- Backends: nested (a window in the current session) and headless. **Done
  2026-11-30**: real clients (alacritty in shared memory, vkcube by dmabuf)
  tiled by the model, rooms switched by moving the camera, windows grown
  from the pointer; with a static client, no frame and no wake-up at rest.
  `stroma msg screenshot` draws the scene into a PNG, for tests.
- Test harness: headless run with recorded input; a dropped frame or a frame
  at rest is a failing test. **Done 2026-12-01** (`cargo test -p stroma
  --test headless`, `crates/stroma/tests/headless.rs`): each test starts its
  own headless Stroma in a runtime directory of its own, with
  `stroma-test-client` windows (still, or redrawn at each frame callback);
  the headless backend draws for real into Genoma's offscreen target, one
  frame at a time as a screen takes them. Input goes in as a device's
  (`stroma msg input`, `Request::Input`); `STROMA_RECORD=<file>` records
  every input, nested or injected, and `stroma msg replay <file>` plays it
  back at its timing. `stats` counts late frames (Stroma's own motion past
  its refresh, or a frame drawn slower than one) and wake-ups that were not
  a request on the socket. Failing: a frame or a wake-up at rest, a late
  frame while a client animates at 60 Hz or the columns move, and a test at
  5000 Hz checks that late frames are seen at all.
- Config loader (TOML, include, last good config) and `stroma msg` with
  niri-like JSON. **Done 2026-11-30** (reload by action; watching the files
  comes in phase 1).

### 1. A desktop, nested — 3 weeks

- xdg-shell complete (popups, positioners, constraints), layer-shell,
  viewporter, fractional scale, decorations refused (none, ever).
- The space model with one zone of **scrolling** per room; dynamic rooms,
  named ones declared in config.
- Keyboard: any xkb layout, compose, num lock on by default; keybinds from
  config, hot-reloaded; **modes** (submaps) for families such as resize and
  move.
- Pointer: focus follows mouse and warp (both on, both settable), XCursor
  theme drawn by Stroma.
- New windows open where the pointer is, unless a rule says otherwise;
  floating windows above the tiling, centred, moved by hand.
- **Every protocol Bioma uses**: `ext-background-effect`, layer-shell,
  data-control, session-lock, idle notify and inhibit, gamma, output
  management, foreign-toplevel, screencopy / image-copy-capture, virtual
  keyboard and pointer.
- Bioma's `services/compositor` gains Stroma as its fourth peer (IPC, events).
- **Done when**: Bioma runs nested on Stroma with its cells, glass and
  keybinds, and nothing in it says "unsupported".

Progress (2026-12-01):
- Bioma's peer: Stroma's `event-stream` (rooms, windows, focus, keyboard)
  and actions by id; Genoma's `@genoma/compositor` reads them
  (`compositor.name` "stroma"); workspace and title cells on Stroma.
  Exclusive zones kept.
- Popups placed, drawn, grabbed. Every protocol Genoma binds is offered:
  Smithay's (data-control, primary selection, idle notify and inhibit,
  cursor shape, fractional scale, shortcuts inhibit, gestures, relative
  pointer and constraints, text input, virtual keyboard, ext foreign
  toplevel list, activation, session lock) and Stroma's own
  (ext-background-effect, wlr screencopy, output management, gamma
  applied in the frame, virtual pointer, foreign toplevel management).
  Bioma's lock screen runs on Stroma; Genoma finds nothing missing.
- The config watched (its directory, made if missing) and num lock
  applied; the pointer drawn by Stroma (XCursor theme, cursor-shape,
  client cursors) and warped; floating windows (rules, dialogs, fixed
  sizes, Mod+drag, `toggle-floating`); `[[rule]]` by app-id and title
  (float, room, size; the later rule wins), `[[room]]` declared rooms.
- Pinned windows (2026-12-31): a video put aside is over every window, a
  fullscreen game and the scratchpad, in every room of its monitor, still as
  the rooms go under it (`toggle-pinned`, `pinned` in a rule; a browser's
  picture-in-picture without one). It lives in a room of its own on no line
  (stroma-space's `pins`), so it fills no room; it goes while the overview
  is open.
- Bioma's Settings write Stroma's config (2026-12-01): `stroma config`
  (check, get, write, binds, bind, unbind, rebind, actions) edits the
  files as text (toml_edit: comments and order kept), writes nothing the
  whole configuration would not read with, and replaces files by a
  rename. Bioma's pages write `bioma-settings.toml` (gaps, focus follows
  the pointer, num lock, declared rooms, rules), `bioma-keyboard.toml`,
  `bioma-cursor.toml` and `bioma-binds.toml` beside config.toml, which
  is made to include them and loses the keys they set; the keybinds page
  rewrites any bind where it stands. Lists (`rule`, `room`, `monitor`,
  `startup`) join across files instead of replacing. Stroma's own keys
  lie under what the files bind, key by key (Mod is Super), so a later
  version's new keys reach every configuration; `"none"` takes one away,
  and changing one of them from the keybinds page writes that change
  alone into config.toml (2026-12-14: they used to be copied there whole
  when a file first bound a key, which kept every new one out).
- ext-workspace (2026-12-01): each monitor a group, each room a
  workspace (a declared room's name its id), shown one active; a bar can
  activate one (bars other than Bioma: waybar and the like).
- input-method-v2 beside text-input-v3: an IME writes into the focused
  field; its candidate popup is tracked with the other popups and drawn
  over the field (not yet seen with a real IME: none installed here).
  Compose is the clients' (xkbcommon's tables); Stroma passes the xkb
  option that names the key (`options = "compose:ralt"`).
- Bioma's keys on Stroma (2026-12-01): `scripts/install --compositor
  stroma` writes bioma-binds.toml (Bioma's template, config/stroma/) and,
  with --autostart, bioma-session.toml (Bioma in `startup`); a bind may run
  while locked (`{ action = …, when-locked = true }`); a person's bind on a
  key Bioma takes stays in config.toml as a comment saying so. Checked
  headless end to end: Stroma starts Bioma from `startup`, Super+Alt+S
  opens its Settings. Found on the way: what Stroma started inherited its
  blocked SIGTERM and SIGINT and ignored them; children now start with
  none blocked.
- **Phase 1's code is done.** What is left is his: Bioma nested on Stroma
  on the machine, with his own configuration.

### 2. On the machine — 4 weeks

- DRM/KMS through Smithay with libseat and udev: hotplug, several monitors,
  modes, fractional scale per monitor, rotation, page flips paced at 165 Hz
  and 120 Hz side by side without slowing each other.
- **Explicit sync**: the client's fence waited without blocking the frame,
  the buffer's fence handed to the display (raw Vulkan through wgpu-hal: the
  one hard part the prototype left).
- Direct scanout of fullscreen windows, hardware cursor plane, tearing per
  window (`tearing-control`), VRR per monitor: off, always, fullscreen only.
- Render GPU: the discrete one on desktops. Multi-plane modifiers.
- Session: a greeter entry, systemd units, the lock as its own process with
  its guard (as Bioma does now).
- Left of this phase (found 2026-12-07): **fractional scale per monitor**
  and **rotation**. Stroma has neither: every head is drawn at scale 1,
  untransformed (`heads.rs` sets `Transform::Normal`, the fractional-scale
  handler always prefers 1.0, `[[monitor]] scale` is read and unused,
  stroma-scene-v1's `set_list` scale is ignored); 44 places in 13 files
  take a head's size as both its layout size and its pixels. Not urgent on
  his desktop (both monitors at 1, landscape); it is for a laptop, for
  anyone else's screens, and for sharp X11 (Xwayland's scale follows it).
  The way chosen:
  - The layout stays logical: a head's `size` and `at` are logical, as
    now; a head gains `scale` (config `[[monitor]] scale`, else 1) and a
    `transform` (config `rotation`), its physical size derived.
  - Everything is still composed in logical units; one conversion at the
    end, in Genoma: `DrawList::scaled(s)` (positions, sizes, radii, clips,
    strokes, shadows and blur sigmas, matrices, shader and emitter
    parameters; texts through their `scale`, so glyphs are rasterised at
    the size they are seen), then the head's target drawn at its physical
    size, turned by its transform (a renderer target transform, or a
    `DrawList::turned`).
  - Clients told: wl_output's integer scale (rounded up) and transform,
    wp-fractional-scale's preferred scale per surface by the head it is
    on; buffer scale and viewporter are honoured already (a picture's
    logical size), so a buffer at the head's scale is sampled 1:1.
    Bioma's lists arrive in physical pixels at the surface's scale: taken
    as they are when it is the head's, else rescaled.
  - Input stays logical; touch and tablet mapped from the panel's
    physical, turned space. Screencopy and monitor casts in physical
    pixels; a window cast at its buffer's size; the cursor theme loaded
    at size × scale.
  - Xwayland: the largest scale as its client scale and Xft/DPI from it
    (Umbriel's way, Smithay master's client scale), as already planned.
  - Steps, each tested headless before the next: (1) Genoma
    `DrawList::scaled` with tests; (2) head scale and transform in Stroma,
    told to clients; (3) heads composed and drawn at their physical size;
    (4) screencopy, casts, cursor; (5) Xwayland's scale; (6) rotation;
    then Bioma's MONITORS page writes `scale` and `rotation` for Stroma.
  - Progress 2026-12-07: (1) done (Genoma b65fec3; a GPU test compares a
    grown list with one composed at 2 and 1.5, worst channel 2/255).
    (2) and most of (3) done: a head has `mode` (physical), `scale`
    (config, kept to 120ths, reloaded live), `transform` (Normal until
    step 6) and `size` (logical, derived); `composed` is the logical
    frame grown by `scaled`, drawn at `pixels()`; wl_output, wl_surface
    enter/leave, wp-fractional-scale and wl_surface's preferred buffer
    scale told as each surface is drawn (`protocols::tell_screen`);
    Bioma's lists taken back to logical units from their scale (a field
    resampled twice: keeping a list at the head's scale as it came is
    left for later); screencopy (regions asked in logical units), monitor
    and room casts in pixels; the cursor plane placed in pixels;
    wlr-output-management tells the scale. Test
    `a_scaled_head_is_drawn_at_its_pixels_and_tells_its_surfaces`.
    (4) done: the theme's cursor loaded at size × the head's scale (a
    shape per scale; the plane's picture and hotspot in pixels); a
    client's cursor surface and a drag icon told the pointer head's
    scale; window casts in their head's pixels (size, list, the
    pointer's metadata). Touch needs nothing until rotation (it maps
    onto the head's logical rectangle). Tests
    `the_pointer_on_a_scaled_head_is_the_theme_at_its_pixels`,
    `casts_on_a_scaled_head_are_in_its_pixels`.
    (5) done: Xwayland's client scale is the largest head's
    (`apply_xwayland_scale`, from `heads_changed`); Smithay's X11Wm turns
    X11's coordinates (configures, geometry, requests) and pointer
    motion; `surfaces.rs` divides Xwayland's pictures and subsurface
    offsets by it; XSETTINGS tell 96 × scale dpi and the cursor at size
    × scale; a change re-asks every X11 window's size. Test
    `x11_on_a_scaled_head_works_in_its_pixels`.
    (6) done: `[[monitor]] transform` (niri's names: "normal", "90",
    "180", "270", "flipped", "flipped-90" …; wl_output's meaning,
    counter-clockwise). Genoma's `DrawList::turn` (da25f89): a list
    composed upright drawn whole in a canvas (frost, damage as ever) and
    turned onto the target, in every drawing path; a GPU test checks the
    eight turns pixel for pixel. Stroma composes upright at `pixels()`,
    turns the panel's frames and screencopy (the panel's buffer, which
    grim turns back by the output's transform); casts and `stroma msg
    screenshot` stay upright. Touch undone through the turn; no cursor
    plane on a turned panel (drawn with the frame); no buffer transform
    suggested to clients (Stroma does not turn pictures back);
    wlr-output-management tells the transform. Tests
    `a_turned_head_is_laid_out_and_seen_upright` (grim included),
    `a_touch_on_a_turned_panel_lands_upright`.
    Then: Bioma's MONITORS writes `scale` for Stroma (0120619); a rotation
    control is on no compositor's page yet (Bioma only reads a transform):
    a new row, his design call. `vertical` in `[[monitor]]` is read by
    nothing. As first scoped:
    Smithay's per-client scale
    (`ClientCompositorState::set_client_scale`) on Xwayland's client, the
    largest head scale, set at start and when a scale changes; X11's
    coordinates are then client space (logical × that scale): the
    configures in `window.rs` (two) and `xwayland.rs` (`configure_request`
    asks, `configure_notify` and overlays' geometry) converted both ways;
    `surfaces.rs` sizing a picture from its buffer divides by the
    surface's `client_scale` too (Smithay's own SurfaceView does);
    pointer and relative motion Smithay converts. XSETTINGS: `Xft/DPI` and
    `Gdk/UnscaledDPI` 96 × scale (× 1024), `Gdk/WindowScalingFactor` 1,
    the cursor size × scale. At scale 1 nothing changes; tested with the
    X11 test client (`--x11`) on a head at 2: its window's buffer twice
    its logical size, a menu where it is asked, a click where it lands.
- **Done when**: he logs into Stroma from the greeter and works an hour on
  both screens with no dropped frame and nothing at rest.

Progress (2026-12-01):
- Step 1 written, awaiting his first try on a terminal: `stroma --tty`
  (and `scripts/try-bioma --tty`) takes the seat by libseat, the GPU udev
  names (the boot one, or `STROMA_GPU`; the renderer draws on it), drives
  one monitor (the first connected, or `STROMA_OUTPUT`) at its preferred
  mode with the connector's own name (DP-1), Genoma drawing into its GBM
  buffers, flipped at each vertical blank; libinput for keys and pointer;
  terminals switched (Ctrl+Alt+Fn) and the session paused and taken back;
  Ctrl+Alt+Backspace always ends it. Genoma still waits for the GPU before
  each flip, and imports the buffer each frame.
- His first try (2026-12-01): Bioma on DP-1 at 3440×1440 165 Hz, but
  "very saturated and very contrasted", where nested was right. DP-1 was
  left in HDR by Umbriel (`hdr = "on"`): its HDR metadata and BT.2020
  colour space stay on the connector, Smithay clears none of it, and
  Stroma's sRGB frames were shown as HDR10. Now `plain_colour` clears the
  connector's `HDR_OUTPUT_METADATA` and `Colorspace` and the CRTC's `CTM`
  and LUTs before the first frame and each time the seat comes back, and
  logs what it found. His second try: colours right (the log said
  `Colorspace (9 → 0), HDR_OUTPUT_METADATA (510 → 0)`).
- Same try: the pointer went through Bioma ("under the membranes") and
  terminals opened empty, not answering. The first reproduced headless:
  Smithay measured every layer surface 0×0 (its renderer state, which
  Stroma does not keep), so no layer surface ever had the pointer, nested
  too. Fixed (Stroma's own hit test: configured size and input region) with
  a test. Also: the xcursor crate takes `XDG_DATA_HOME` for a theme folder
  itself, so Bioma's cursors in ~/.local/share/icons went undrawn under
  try-bioma; Stroma now sets `XCURSOR_PATH`. The empty terminals did not
  reproduce headless (Floema with fish answers): open.
- His third try: Bioma takes clicks, but the pointer is still drawn under
  it and terminals are still empty. Neither reproduces headless, even
  drawn as the terminal draws (`STROMA_HEADLESS_INTO=1`: every frame by
  `draw_into` into a GBM buffer, `stroma msg screenshot` returns it;
  tests/into.rs for the same in tests). That found the terminal drew no
  frosted glass, nor what showed through it (Genoma fixed). Asked him for
  a photo of the screen.
- Found on the way: the still-surface picture (layers.rs) needs a size and
  had 0×0 too, so it has never been in use; to look at with the
  measurements before turning it on.
- His fourth try: the pointer over Bioma (the "under" was the missing
  frost), Alacritty showing its prompt; opening the launcher froze it all:
  the GPU ran out of memory for a submission and was lost. Each frame had
  imported the monitor's buffer again and held Stroma's loop until the GPU
  was done. Now the buffers are kept by the renderer (by their dma-buf's
  identity, let go when the seat comes back) and frames are drawn on the
  render thread, the flip queued when it says done. Headless drawn the same
  way at 3440×1440, launcher opened ten times: 1 frame late in 1904 (1301
  in 1302 before), VRAM flat.
- His fifth try: the launcher again ran the GPU out of memory, and a
  headless run with Bioma's organisms did the same in a minute (it took
  his Umbriel session down with it). Genoma's drawing into a buffer never
  let go of the pictures of the groups it drew, and the organisms' blur
  changes its key at every frame: +256 MiB every 11 s. Fixed in Genoma
  (the same letting go as a surface's frame): flat at 342 MiB for 100 s,
  launcher opened twenty times with no frame late. Receding organisms'
  glass now keeps its round corners (Genoma's scaled rounded rectangle).
- His sixth try: no crash, but the launcher could not be typed into.
  Stroma gave a layer surface the keys only when pressed and never read
  what it asked for; now `exclusive` keeps them over the windows,
  `on_demand` takes them when asked until a window is chosen, `none` gives
  them back (two headless tests). His seventh try: the launcher types.
- Several monitors, step 1 (the model, tested headless): Stroma's one
  output, size and target became heads (`heads.rs`): each a wl_output, a
  corner in a layout of heads side by side, a monitor of the space, a
  renderer target, its own background and black. The windows stay one
  scene, each head's around an origin of its own far from the others, so
  a room a head keeps aside never falls on another; a head's frame is that
  scene seen from its origin, its own layer surfaces and popups, and the
  pointer. The pointer moves through the layout; a window opens on the
  head the pointer is on; a layer surface on the output it asks for (none:
  the pointer's); each head's exclusive zones are its own; the lock covers
  every head (black where the lock client puts no surface); output
  management, screencopy, foreign toplevels and workspaces name each
  head. `--headless=3440x1440+1920x1080`, `stroma msg screenshot FILE
  MONITOR`; five headless tests. His Bioma (isolated) on two headless
  heads: the top membrane and its organisms on the first, the dock and
  its organisms on the second.
- Several monitors, step 2 (on a terminal, awaiting his try): every
  connected monitor driven on a CRTC of its own (or `STROMA_OUTPUT`
  alone), plugged in and out while Stroma runs (udev). Each head keeps
  what it has not shown yet; a frame draws only the heads whose last
  frame is on screen, so each monitor goes at its own vertical blank, and
  a surface is told it may draw again only by its own monitor's frame.
  The lock is confirmed once every head has drawn a locked frame.
- His try on both screens: "everything works well, everything very
  smooth". Left: organisms' glass with square corners when behind (Genoma:
  depth under a perspective now keeps a rounded rectangle).
- Explicit sync, first half: `linux-drm-syncobj-v1` offered (on the render
  node of the GPU Stroma draws on, where the kernel waits on a timeline
  point by eventfd). A client's commit is held back without the loop
  waiting until its buffer is ready: its acquire point, or, without
  syncobj, the dma-buf's own fence (Stroma used to poll it on the loop, up
  to 50 ms a commit). Given back, a buffer's release point is signalled.
  vkcube on headless Stroma: every frame with an acquire and a release
  point, 60 frames a second.
- Explicit sync, second half: a monitor's frame is handed to its flip
  with its own fence. Genoma opens its device with
  VK_KHR_external_semaphore_fd (through wgpu-hal: wgpu does not enable
  it), submits a screen's frame with an exportable semaphore and returns
  it at once as a sync_file; the tty queues the buffer with it and the
  display waits on it (`IN_FENCE_FD`). Neither the loop nor the render
  thread waits for the GPU now. A test draws three fenced frames into a
  kept buffer: each fenced, each right once its fence is signalled.
- Hardware cursor: on a terminal the pointer goes on the cursor plane of
  the monitor it is on (legacy cursor ioctls: an atomic commit for the
  cursor alone is refused while a flip is pending), so its motion draws
  no frame; a client's own cursor surface is still drawn with the frames,
  as is everything when a plane is refused or `STROMA_SOFTWARE_CURSOR`.
- Fullscreen windows (xdg fullscreen, `toggle-fullscreen` on Mod+F): over
  the whole monitor, exclusive zones and the top layer (bars) under it,
  the overlay still over it; the pointer finds it there. Two headless
  tests.
- Variable refresh per monitor: `vrr = "off" | "on" | "fullscreen"` in a
  `[[monitor]]` table; on a terminal the CRTC's `VRR_ENABLED`, set between
  flips, where the connector says `vrr_capable`.
- A monitor's mode: `mode = "WIDTHxHEIGHT[@HZ]"` in its `[[monitor]]`
  table (Bioma's MONITORS page writes the refresh), else its preferred
  mode; changed between flips, the head resized when the size changes.
  wlr-output-management lists every mode a monitor has and takes a
  configuration that changes modes, or switches a monitor off or on; a
  mode chosen so stays until the config asks another, a monitor switched
  off until it is switched on, unplugged, or the only one left.
- The session: `stroma --session` (a terminal's Stroma that tells systemd
  and D-Bus its WAYLAND_DISPLAY and XDG_CURRENT_DESKTOP before its startup
  programs, and takes them back at its end); `scripts/stroma-session`
  (what a greeter starts, logging to the journal as `stroma`) and
  `scripts/install-session` (builds, writes stroma.desktop, says the sudo
  command that offers it in the greeter).
- His try of all of it on a terminal: explicit sync, cursor planes,
  fullscreen and VRR fine. His first evening from the greeter (2026-12-01)
  with games, and what it found: variable refresh never held (every flip
  Smithay commits writes `VRR_ENABLED` as it holds it: now set through the
  surface), and a game's monitor flipped at full rate for every change on
  the other monitor. Now a head is redrawn only for what changed on it (a
  surface's change touches its head; Stroma's scene of windows and what is
  no surface's touch all), and a head showing a fullscreen window only for
  it and the overlay, the layers it hides not called back. His Bioma at
  rest, headless at 165 Hz: 165 + 165 frames a second before, 96 + 61
  after. Programs installed in ~/.local/bin were not found from the
  greeter: `stroma-session` goes through the login shell first.
- Next: his second evening from the greeter; then direct scanout of a
  fullscreen window, and tearing (Smithay 0.7 has no `tearing-control`).

### 3. Living in it — 4 weeks

This phase ends with the **daily driver**: the point from which he can use
Stroma instead of niri/Umbriel, and the first public test package.

- **XWayland built in**, started at the first X11 client (Smithay's xwayland
  + X11Wm), sharp at fractional scale (Xft.dpi / GDK_SCALE set by Stroma);
  clipboard and drag between X11 and Wayland.
- **dwindle** beside scrolling; layout chosen per monitor and per room;
  layout orientation independent of monitor orientation.
- Window rules in config (app id, title, kind, monitor), written by a STROMA
  page in Bioma's Settings, as for the other compositors.
- **Games**: pointer lock and confine honoured by default, a keybind that
  always frees the pointer; relative pointer; fifo, commit timing,
  content type, presentation time; fullscreen at start, at the right
  resolution (round 1: Proton's Wayland driver, Street Fighter's locked frame
  rate). Parity on every path: native Wayland, XWayland, Proton, gamescope
  nested, emulators; overlays (MangoHud, Steam, Discord) work.
- **Capture**: Stroma's own portal backend for ScreenCast, RemoteDesktop and
  GlobalShortcuts, its picker drawn by Bioma; **hidden windows captured at
  60 fps at least**, at their own size; obs-vkcapture and per-app audio
  checked; libei, wayvnc, lan-mouse work.
- Permissions (capture, input injection; clipboard left free by his choice,
  2026-12-08: managers read it all the time) asked by dialogs Bioma
  draws, like its polkit agent; Stroma's own when Bioma is absent.
- Optional session restore (applications and places). Built 2026-12-08,
  see its progress note.
- **Arriving from the greeter** (Akusen, 2026-12-02): today Stroma and
  Bioma appear at once. The wallpaper fades in, slowly and softly, from
  black; Bioma's surfaces arrive right after it, softly too, each as it
  grows from its origin (Bioma's rules), not all in one cut. Stroma fades
  a head in at its first frame and holds the shell's surfaces back until
  the wallpaper is there; Bioma's own arrival is Bioma's.
- **Resizing by the edges, with the mouse** (Akusen, 2026-12-02), which
  the other compositors do not offer for tiled windows: dragging a
  window's edge or corner resizes it — a floating window's size, a tiled
  column's width (the strip makes room) or a window's share of its
  column's height. The pointer takes the resize shape near an edge; no
  modifier needed; Mod + right button anywhere in the window does it too,
  from the nearest corner.
- **Moving windows by hand, with a lit placeholder** (Akusen, 2026-12-02,
  as Umbriel does it): a tiled window dragged with the mouse (Mod and the
  left button anywhere in it, or its own title bar: xdg_toplevel.move and
  X11's move requests) leaves the strip and follows the pointer, smaller
  and see-through; where it would land, between two columns, into a
  column above or below a window, or in an empty room, a placeholder of
  its size glows in the theme's light (the focus ring's rim) while the
  others make room for it over the moving time; let go, it takes the
  placeholder's place, and the move is one change in the undo log.
  Dragged to another monitor it lands there; near a screen's edge the
  strip scrolls; Escape puts it back. A floating window dragged over the
  tiles shows the placeholder too only with Mod+Shift (to tile it there).
  In dwindle the placeholder is the half it would split. The overview's
  drag to a room and the scratchpad's design (a window dragged out of it
  or into it) use the same placeholder.
- Progress (2026-12-01): Xwayland built in. Stroma spawns it rootless (on
  the screens and nested; headless with `STROMA_XWAYLAND=1`), is its
  window manager (Smithay's X11Wm), and tells DISPLAY to everything it
  starts and to the session, from the spawn on (a program connecting
  before Xwayland is ready waits in the socket's queue). An X11 window is
  one of Stroma's windows once xwayland-shell names its surface
  (`window.rs`: xdg or X11, the layout asks either the same): tiled,
  floating, fullscreen, focused (X's input focus set, raised in X's
  stacking: `focus.rs`), closed by WM_DELETE_WINDOW, told its place in the
  layout (the root window's coordinates are the layout's).
  Override-redirect windows (menus, tooltips) are drawn where X11 puts
  them, over the windows, and take the pointer first. At its end Stroma
  lets Xwayland go, removing its display's lock and sockets. Two headless
  tests on an X11 test client (`stroma-test-client --x11`).
- Progress (2026-12-02), after his first evening with games: X11's menus
  are called back (Xwayland held each at its first, black picture:
  Steam's); a window fullscreen before it is mapped (Wine sets the state,
  no request) or undecorated at a monitor's size is fullscreen; the
  clipboard and primary selection go both ways between X11 and Wayland.
  Games: relative pointer motion (libinput and the virtual pointer, as
  `Input::Relative`), pointer lock and confinement honoured, Mod+Escape
  built in to free them (and a window's inhibited shortcuts) until the
  window is pressed; wp-presentation (vertical blank time and sequence
  from DRM), wp-fifo and wp-commit-timing (vkcube keeps its pace through
  both). Since done: drag between X11 and Wayland (XDND both ways),
  Xft/DPI by XSETTINGS, content type. Xwayland at the first X11 client
  dropped (his word 2026-12-07: too complex with Smithay as it is).
  Left: gamescope and overlays checked.
- Progress (2026-12-14), the default keys again (Akusen): Mod and a
  letter are for programs (his: B browser, T terminal, E files, V the
  audio visualiser). Stroma keeps Q, F, R and C; its own doings take
  Shift, one key both ways: Mod+Shift+V floating, Mod+Shift+G a group
  (`toggle-group`), Mod+Shift+B a tissue (`toggle-tissue`), Mod+Shift+S
  selected (a press on nothing lets the selection go), Mod+Shift+Z undo,
  Mod+Ctrl+Shift+Z redo. In the overview Mod and the wheel zoom the map
  (they change rooms outside it). A tab pulled off its strip is moved by
  hand from there, seen while it goes.
- Progress (2026-12-02), the default keys: Stroma's own keys follow
  Akusen's list (his vault, "Stroma compositor"). New actions for them:
  focus and move inside a column (`focus-row`, `move-row`), a window into
  the column beside it and out again (`join-column`, `leave-column`),
  `toggle-maximized`, `cycle-width` (1/4, 1/3, 1/2, 2/3), `resize-column`
  by percent, rooms by number (`go-to-room`, `take-to-room`), monitors by
  where they stand (`focus-monitor`, `send-to-monitor`); widths are undone
  like moves. Binds take mouse buttons and the wheel (`MouseMiddle`,
  `WheelScrollDown`… as niri names them), a bound one Stroma's alone.
  `power-monitors off` disables the CRTCs on the screens; a press, a
  scroll or a move lights them again. Mod and Super are one key when a
  file takes one (Bioma's Super+T over Stroma's Mod+T). Kept as comments
  until their action exists: the overview (Mod+Tab), the scratchpad
  (Mod+Middle), the next layout (Mod+Ctrl+Space), zoom.
- Progress (2026-12-02), the first group of what is left: every window
  has a ring over its edge, the focused one's lit as niri lights it, its
  colours, width and radius told by Bioma (`window_look`, stroma-scene-v1
  version 3); the overview (Mod+Tab, the top left corner): every room of a
  monitor drawn back through a lens on the moving spring, rooms as plates
  with Bioma's corners, the window under the pointer lit, click, drag to
  another room, numbers, typing to find, a data drag dropped where it is
  let go; the scratchpad (Mod+middle button, Mod+Ctrl+middle to send a
  window): scratchpads as rooms of their own over the shown room, from the
  left (the bottom on a tall screen), on a plate, as many as hold windows
  (one alone since 2026-12-15, the rooms switched under it),
  a game's pointer taken while shown and given back; a lone column in the
  middle of the screen (`center-single-column`, on by default). Left of
  the scratchpad's design: dragging windows between it and the room, and
  it shrinking while a window is dragged (window drag by hand is phase 7's).
- Progress (2026-12-02, evening), after his second session: the overview
  opens at niri's distance and the wheel (Mod+Alt) draws it back until
  every room fits; windows whole past their room's plate; no outlines on
  the plates nor on the scratchpad, which casts a wide shadow; a press
  outside the scratchpad hides it where it is (on another monitor it was
  brought over); a drag of data carries its picture; every window's
  opacity (`[window]`, 0.95 and 0.75 by default, a rule's `opacity` with
  the focus); frames missed in motion told in the journal.
- Progress (2026-12-02, evening), **capture**: Stroma's own portal backend
  for ScreenCast (`org.freedesktop.impl.portal.desktop.stroma`, version 5;
  `dist/stroma.portal`, `dist/stroma-portals.conf`), served on the session
  bus by Stroma itself. The source is chosen in the overview (a press on a
  window shares it, anywhere else shares the monitor; Escape cancels), or
  again without asking from what the program kept (`restore_data`). The
  streams are PipeWire video Stroma drives: linear DMA-BUFs, else shared
  memory; a monitor's frames as it draws them, the pointer in them when
  asked; a window's at its own size, unrounded and whole, and **while no
  monitor shows it** (asked to draw at 60 Hz). A headless test goes the
  whole way (its own bus, the session's PipeWire): a hidden window and a
  chosen monitor, 60 frames each within a second and a half. Left of
  capture: the pointer as metadata, RemoteDesktop, the picker drawn by
  Bioma (a window's popups are in its cast since 2026-12-07: its menus
  and drop-downs over it, where they are, as a person sees them).
- Progress (2026-12-02, night), **layouts**: dwindle beside scrolling
  (`stroma-space` `dwindle.rs`): each window halves what the one before
  left, across the longer side; the windows stay the strip's, so a room
  changes layout keeping their order, focus and undo, and focus and moves
  go by direction on the screen. Chosen for every room (`[layout] mode`),
  per monitor (`[layout.monitors]`, a table so a file setting it leaves
  the person's `[[monitor]]` alone), per declared room (`[[room]] layout`),
  and for the room in focus by `room-layout next|prev|scrolling|dwindle`
  (Mod+Ctrl+Space). Bioma's LAYOUT page writes all three for Stroma.
- Progress (2026-12-02, night), **window rules**: besides a program and
  a title, a rule matches a `kind` (dialog or window); besides floating, a
  room, a size and an opacity, it opens a window on a named `monitor`, as
  wide a column as `width` says, or `fullscreen`. Bioma's rules for Stroma
  write `width` and `opacity` too.
- Progress (2026-12-02, night), **resizing by hand**: a window's edge or
  corner, taken in the gap just outside it (never inside, where a
  scrollbar is the client's), dragged with the left button: a floating
  window's size (the edge held still stays), a tiled column's width, a
  tiled window's share of its column against its neighbour (columns weigh
  their windows now); the pointer takes the resize shape there. Mod and
  the right button anywhere in a window resize it from the nearest corner.
  In a dwindle zone (2026-12-07) the edge over a cut moves that cut,
  its window taking a share of what it cuts (a tenth at least).
- Progress (2026-12-02, night), **touch**: libinput's touch screens on
  the head the config names (`[input.touch] map-to-output`, as niri and
  Umbriel say it), each finger told to the surface under it (`wl_touch`)
  and followed by it until it lifts; a window touched takes the focus.
  Touch input over IPC too (`touch-down`, `touch-motion`, `touch-up`,
  `touch-frame`, `touch-cancel`). Gestures are phase 6's.
- Progress (2026-12-02, night), **global shortcuts**: the portal backend
  serves GlobalShortcuts too: a program's shortcuts get the keys the
  config gives them (`[[shortcut]] app-id, id, keys`), else the ones it
  would like (XDG's `CTRL+SHIFT+a`), unless Stroma's binds have them;
  pressed with anything in focus they are kept from the clients and the
  program is told (Activated, Deactivated). No dialog to choose keys yet
  (Bioma's, later).
- Progress (2026-12-02, night): a drag let go in the overview lands on the
  window under it (checked with two Nautilus windows in two rooms).
- Progress (2026-12-02, night), **a room as a capture source** (round 7,
  60): in the picker a press on a room's plate, away from its windows,
  shares the room (as a monitor, to the program), shown or not: its
  monitor's wallpaper and its windows where they are in it, which keep
  drawing at 60 Hz for it. `room:NAME` (or its id) to share it again.
  A pen moves the pointer on the touch screen's head, its tip the left
  button (not tried on a pen).
- Progress (2026-12-03), after his session of 2026-12-02 night: a room's
  cast is its monitor as it would be with that room shown, Bioma and all,
  its windows drawn as the screen draws them (he saw only the wallpaper;
  not reproduced headless, so the cast now takes the screen's own path);
  the overview's plates move with their windows when the wheel switches
  rooms (each head's camera is an empty node of the scene of windows on
  the same springs). **Moving windows by hand, with a lit placeholder**:
  Mod and the left button, a title bar (xdg_toplevel.move, X11's move),
  or a drag in the overview lift a tiled window (stroma-space `lift`,
  `hold_over`, `drop_lifted`, `cancel_lifted`; the placeholder is
  `HOLDER` in a strip, so the layout makes room for it); it follows the
  pointer at 0.6 of its size, see-through, the placeholder lit in the
  theme's light on the windows' springs, the strip scrolling to show it;
  let go it grows back into its place, Escape puts it back. Into and out
  of a scratchpad too, in the overview and out of it (shown, over the
  room). A window sent to a hidden scratchpad travels to its edge, seen.
  Opacity follows the focus over the moving time; what is behind a
  see-through window is frosted as the shell's glass. Left: a floating
  window tiled by Mod+Shift, the scratchpad shrinking while a window is
  dragged, the placeholder of a window dragged in from another program.
- Progress (2026-12-07), his list and what was left of moving by hand: a
  tiled fullscreen window lives in its column as on niri (the column the
  zone's whole length; the focus moved beside it scrolls it away, back
  on it it covers the screen again); no window wider than its screen (a
  column never past its zone, a floating window drawn larger asked to
  fit, and stopped there when resized); rooms coming and going in the
  overview grow in and shrink out on the moving spring, the others
  sliding to their place; the layout's gap told on the event stream, so
  Bioma's panels hang where the windows start; a floating window dragged
  with Mod+Shift is lifted as a tiled one, the placeholder showing where
  in the tiles it goes, tiled there when let go (Shift let go first:
  floating again, under the pointer); while a window is moved by hand
  the scratchpad shown draws back to a strip at its edge (moved, its
  windows keeping their size), and the pointer on the strip brings it
  back to land in it. Left of moving by hand: the placeholder of a
  window dragged in from another program. Between two rooms of a
  monitor, a short linear glow in the theme's primary (crate::dividers):
  off the screen at rest, crossing it on the windows' spring as the room
  changes, so a switch between empty rooms over a still wallpaper is
  seen; phase 7's zones are divided by the same line.
- Found 2026-12-07, what is left of X11 is bigger than it looked:
  starting Xwayland at the first X11 client cannot be done with Smithay
  0.7 as it is (`XWayland::spawn` makes the lock and the sockets itself,
  its helpers are private, and `xwayland_shell` knows Xwayland only by
  `XWaylandClientData`, whose fields are private): it needs a patched
  Smithay or a change upstream, for the memory of an idle Xwayland.
  Drag and drop between X11 and Wayland: Smithay's X11Wm has no XDND at
  all; Stroma would speak it both ways itself. Sharp X11 programs at a
  fractional scale: X11's coordinates in physical pixels and the
  programs told Xft.dpi/GDK_SCALE (KWin's way), the layout mapping
  changed for X11 windows. Each is days; his order decides.
  His answer (Akusen, 2026-12-07): Xwayland at the first X11 client is
  dropped if it stays this complex; for drag and drop and fractional
  scale, read how Umbriel does Xwayland (it works well for him) and
  follow it, copying where it fits.
- Read 2026-12-07, Umbriel's Xwayland: it is wlroots', whose window
  manager speaks XDND one way only (a Wayland drag onto an X11 window);
  X11 at a fractional scale is KWin's way (`xwayland_native_resolution`:
  X11 shown each output at its physical size, the largest scale spreading
  them, XSETTINGS telling Xft/DPI, Gdk/WindowScalingFactor and the
  cursor). Smithay's own master (not yet released) does XDND both ways
  and XSETTINGS, and its client scale does what Umbriel's private
  xdg-output manager does. So Stroma follows Smithay's master at a pinned
  revision (as niri does): XDND both ways and XSETTINGS (96 dpi and the
  session's cursor) now; X11's scale with Stroma's own per-monitor scale,
  when outputs have one (the largest scale as Xwayland's client scale,
  Xft/DPI from it, as Umbriel).
- Progress (2026-12-07, evening): **arriving from the greeter**
  (`crate::arrival`): a session's heads start black and wait for the
  shell's wallpaper (a background layer that has drawn); then it fades in
  from black over 1.4 s, soft at both ends, and the rest (Bioma's other
  layers, the windows, held until then) follows from 70% of it over
  0.6 s; a window held meanwhile opens then, growing as any window does.
  No wallpaper within 3 s (no shell): shown as it is. Bioma's surfaces
  growing from their origins as they arrive is Bioma's part: done
  2026-12-08 (Bioma da78417, `structure/arrival.luau`), each cell growing
  into place one after another once Stroma lets the shell through.
  Also: `stroma-session.target` (BindsTo=graphical-session.target),
  started by `stroma --session`, so the user's graphical-session services
  (lan-mouse, trays) start in Stroma as under niri and Umbriel; lan-mouse
  (layer-shell capture, wlroots emulation) and wayvnc checked headless.
  It wants xdg-desktop-autostart.target too (2026-12-12, as niri.service):
  the XDG autostart entries start with Stroma, those Bioma's settings list
  (AT STARTUP) among them; an entry whose OnlyShowIn leaves Stroma out
  does not.
  Window casts: no stale pictures, X11 menus (Steam's drop-downs) in them.
  The pointer as a cast's metadata (cursor mode 4, OBS's "show cursor"
  switch): where it is from the source's corner and its picture (a
  theme's shape, or a client's cursor read back once per change), a
  picture of none off the source; window casts sent a frame when it moves.
- Progress (2026-12-08): **permissions** (`crate::permissions`, his
  choices: capture and input ask, the clipboard does not; the shell and
  what it starts are trusted). A program asks at its first wlr-screencopy
  frame (`capture`) or its first virtual pointer or keyboard (`input`):
  the frame waits for its buffer, the input is kept (a program that has
  ended having typed keeps its question), and both go on once allowed —
  a capture 400 ms later, the dialog gone from the picture. Answers:
  ALLOW ONCE (until the program ends), ALWAYS (by path, in
  `$XDG_STATE_HOME/stroma/allowed.toml`, Stroma's file, apart from the
  user's config), DENY (the frame fails; not asked again while it runs).
  `[permissions] capture/input = "ask"|"allow"|"deny"` and `programs = {
  NAME or PATH = { capture, input } }` say it ahead. The shell reads the
  open questions on the event stream (`permissions`), says it shows one
  (`showing-permission`) and answers (`answer-permission`); answers are
  taken only from a process under Bioma's (SO_PEERCRED, parents walked to
  `bioma` on Genoma), so a program cannot answer itself over the socket,
  and `stroma msg input` and `screenshot` are gated the same way (free
  headless, for tests). Unshown within 1 s, Stroma draws its own dialog on
  the focused monitor (Return once, Escape deny, three buttons). Bioma:
  the PERMISSION cell (`cells/permission.luau`), summoned as
  AUTHENTICATION is; Genoma: `compositor.permissions`,
  `:answer_permission`, `:showing_permission`. A guard against programs
  doing it unnoticed, not a sandbox: X11 programs do it inside Xwayland,
  unasked, and a program of the same user can still write the config.
  Checked headless (grim held, allowed for good, denied; Stroma's own
  dialog answered by Return; a virtual pointer's movement held then
  replayed) and end to end with an isolated Bioma on headless Stroma
  (grim asked, Bioma's cell shown, Return, Escape, Bioma's own screenshot
  unasked). Bioma's Settings → Stroma → PERMISSIONS lists `allowed.toml`
  and takes a line out (FORGET); Stroma reads the file again when it
  changes.
- Progress (2026-12-08): **RemoteDesktop** (`crate::remote`,
  impl.portal.RemoteDesktop version 2, `dist/` files updated): its Start
  asks the `input` question (the app id for a name; a program without one
  is asked every time, ALWAYS never kept for it), then, when it selected
  sources too, the overview's picker as a cast's. Allowed, its input goes
  in through the Notify calls (relative and absolute pointer, buttons,
  wheel, evdev keys, keysyms on Stroma's keymap with Shift when the second
  level gives them, touch; stream coordinates mapped onto its source) and
  through `ConnectToEIS`: Smithay's `EiInput` (feature `backend_libei`), a
  seat with a keyboard of Stroma's keymap, a pointer, an absolute pointer
  and touch over the monitors, as selected. Denied, Start is cancelled
  and ConnectToEIS refused. Headless test with a reis sender: nothing
  before the answer, keys through the portal and through libei, a second
  session denied. To serve it in his session the portal file must be
  installed again (`sudo install -Dm644 dist/stroma.portal
  /usr/share/xdg-desktop-portal/portals/stroma.portal`) and
  `dist/stroma-portals.conf` copied to `~/.config/xdg-desktop-portal/`.
  Not yet tried with a real program (Deskflow, RustDesk).
- Progress (2026-12-08): **the picker with Bioma** (his choice: the
  overview stays where the source is chosen, Bioma draws who asks). The
  event stream tells `picking` (app id, monitors, windows); the shell says
  `showing-pick` and the overview's own field goes; `cancel-pick` shares
  nothing and leaves the overview. Bioma's SHARE cell lets presses through
  to the overview under it. Checked end to end on a private bus (a press
  on a room's plate chose it; CANCEL cancelled the Start).
- **Other shells** (Akusen, 2026-12-08: Stroma works with any shell):
  `[permissions] shell = [...]` names the shell's programs (by name, path
  or the name they run as); they and what they start never ask, and only
  they answer the questions and show them and the choice. Bioma is one
  without being named. With no shell at all, Stroma's own dialog and
  field do it; the protocol is the event stream's, for any shell.
- Progress (2026-12-08): **the session restored** (`crate::restore`,
  `[session] restore`, off by default; Bioma's STROMA page has the
  switch). The windows are written down in
  `$XDG_STATE_HOME/stroma/session.toml` 3 s after they last changed (the
  space's transactions, the windows, those fullscreen): a session ending
  closes every program at once and Stroma goes first, so the file keeps
  the desktop as it was. At the next start, after `startup`, each program
  once, by its desktop entry (by name or StartupWMClass), else its command
  line; not one `startup` runs, not a Steam game. Its windows, as they
  come within 90 s, take their saved places: a declared room by name,
  otherwise their monitor's room of that place (a saved room becomes the
  empty room at the end of the line the first time, and the rooms given
  back are put in their saved order at the head of the line,
  `Space::order_rooms`), floating at their size, columns as wide,
  fullscreen. Headless test with two programs started again by
  desktop entries; unit test for the rooms' order.
- Progress (2026-12-09): **a room comes back laid out as it was.** A tiled
  window's zone, column and row are written down (`spot`); coming back,
  it goes among the windows of its room already back as it was among
  them (`App::spot_back`, `Space::open_at`): into the column of one that
  shared its column, at its row; else a column of its own after those
  that were before it. The programs' order no longer decides: started
  again they brought c, d, e as three columns in reverse; now `[c, d] | e`
  as saved (headless `a_room_comes_back_with_its_columns`). Since
  2026-12-09 also the heights a hand set inside a column (`height`, the
  window's weight), a dwindle cut a hand dragged (`split`) and the room's
  layout, chosen by hand or not (`layout`): a room turned to dwindle comes
  back in dwindle, its windows in order (headless
  `a_dwindle_room_comes_back_as_it_was`). Not yet: tabs, when Stroma has
  them.
- **Done when** the five things of round 1 work: games hold their frame rate
  and the mouse natively; a file dragged through the overview lands where he
  means; a vertical strip on a vertical screen; touch lands on the touch
  screen; Bioma loses nothing.

### 4. HDR, colour, GPUs — 3 weeks

- Genoma's pipelines by format (one HDR screen beside an SDR one), 10-bit
  scanout, PQ / BT.2020 with metadata, `color-management-v1` for clients,
  SDR brightness per monitor. Umbriel's handling is the reference.
- Captures of an HDR screen tone-mapped to SDR, so they look as the screen
  does.
- ICC profiles per monitor.
- Hybrid laptops: integrated GPU on battery, discrete on mains, the renderer
  rebuilt and every client buffer re-imported on the switch (to be measured
  on the RTX 3060 laptop, whose panel hangs off the iGPU). NVIDIA.

**How it is built (decided 2026-12-09, from Umbriel's design notes; his to
overrule).** One composition space for every screen: what Genoma draws is
blended as on an SDR screen (gamma-encoded BT.709, SDR white at 1), so the
desktop looks the same in HDR, only at the brightness asked. An HDR screen
draws it in half floats, room above 1 for HDR content, and a last pass
writes PQ over BT.2020 into 10-bit buffers: SDR decoded with gamma 2.2
(Umbriel's default; `sdr-transfer = "srgb"` for the piecewise curve), SDR
white at `sdr-white` cd/m² (203 unless set; his Umbriel has 345). HDR
clients will be decoded into the same space, their reference white on SDR
white, and compressed (a Reinhard shoulder, as Umbriel) where a screen is
SDR. Captures draw the scene again into SDR buffers, so they look as the
screen does without a tone-mapping pass of their own.

**Progress.**
- 2026-12-09: Genoma b82ad7f: pipelines by format (one renderer draws an
  HDR screen beside an SDR one); `Renderer::encode(owner, Encoding::Pq)`,
  the half-float canvas and the PQ pass; tests/encode.rs checks codes
  against the curve. Stroma: `[[monitor]] hdr = "off" | "on"`,
  `sdr-white`, `sdr-transfer`; the EDID read (CTA-861.3 HDR static
  metadata, colorimetry, primaries); a monitor asked and able driven with
  Colorspace BT2020_RGB, HDR_OUTPUT_METADATA (its own primaries and peak)
  and max bpc 10, XB30 buffers, frames encoded PQ; SDR on any refusal;
  on or off at a config reload drives it again; the cursor plane's pixels
  encoded too. `color-management-v1` (version 1, parametric: sRGB,
  gamma 2.2, PQ, extended linear and Windows scRGB; any primaries): a
  screen described as it is driven (PQ / BT.2020, reference white its SDR
  white, its panel as target), clients told when that changes; a
  surface's description goes with its buffers to Genoma (4991b58), which
  decodes them (headless `a_window_in_pq_is_decoded_onto_the_screen`).
  Bioma's MONITORS page has the HDR switch and SDR white (Bioma fb1658c);
  he saw HDR on DP-1 working (2026-12-09).
- 2026-12-09: captures of an HDR screen are SDR by construction:
  screencopy (`renderer.snapshot`) and casts (`keep_target`, no `Pq`)
  draw the scene again into SDR buffers, HDR windows compressed by
  Genoma's shoulder as on any SDR screen.
- 2026-12-09: `hdr = "auto" | "fullscreen"` as Umbriel's. `auto` tells
  the screen as PQ / BT.2020 while it runs in SDR (a game finds HDR before
  it goes fullscreen) and drives HDR while a fullscreen window shows HDR
  content (PQ or linear light, MaxCLL above reference white or untold);
  `fullscreen` while any window is fullscreen. Most monitors blank at each
  switch, so what is shown must hold: on after 0.5 s, off after 2 s
  (`apply_hdr`, heads.rs). Headless screens can say they are HDR
  (`STROMA_HEADLESS_HDR`) for the tests. Untagged X11 content cannot be
  told apart: `on`, as on Umbriel.
  Bioma's page offers OFF / ON / AUTO / FULLSCREEN (Hyprland OFF / ON /
  AUTO, its `cm_auto_hdr` being global).
- 2026-12-09: **direct scanout** (crate::scanout, phase 2's leftover too):
  a head whose composed frame is nothing but one client's picture shows
  that buffer straight. Read off the frame, not a list of cases: layers
  from the top, those painting nothing on the screen passed (a window
  scrolled away, its rim and shadow, the cursor of a pointer elsewhere);
  the first that paints must be one opaque image covering the screen at
  its pixels, unrounded, unfiltered, unfaded, nothing over it (the cursor
  drawn with the frame, Bioma's overlay, a dialog, the gamma ramps all
  are); a client's dmabuf of the screen's size; its colour the screen's
  (SDR on SDR; PQ over BT.2020 at the screen's SDR white on HDR: a game's
  reference white of 203 on a screen whose SDR white is 300 is drawn, as
  Umbriel does). The flip goes through the KMS surface under Smithay's
  GbmBufferedSurface (its `frame_submitted` is a no-op for a flip it did
  not make); framebuffers made once a buffer (four kept), a format tested
  once (TEST_ONLY), refused for good if the test or the flip fails. The
  client's buffer is held until another flip has replaced it on screen
  (`Surfaces::hold_on_screen` / `off_screen`), then given back.
  `[[monitor]] direct-scanout = false` turns it off; `stroma msg
  monitors` says "direct" or why not while a window is fullscreen.
  Headless tests the choice (`direct_scanout_is_chosen_from_the_frame`);
  the KMS flip only on his machine.
  Not yet: GPUs; tearing (Smithay 0.7 has no `tearing-control`).
- 2026-12-15: **ICC profiles per monitor** (crate::icc; genoma-render's
  icc.rs): `[[monitor]] icc`. The frame is drawn in half floats as for HDR,
  and a last pass takes it to the panel's colours: a matrix and a curve a
  channel, or BT.2020 through a 65-node cube for a table profile, then the
  `vcgt` calibration; relative colorimetric, black point compensated;
  content decoded with `sdr-transfer` (gamma 2.2 unless set); dithered,
  the buffers staying 8-bit. The cursor plane's pixels go through it too.
  Captures are drawn without it, so a screenshot is sRGB. Checked against
  Little CMS: curves within 0.1 of a step of 255, tables within 3. Not in
  HDR, and no direct scanout with one. Bioma's MONITORS page imports the
  file. The panel's primaries told to programs (2026-12-17): an SDR
  screen's target is its EDID's chromaticity, where plausible. A
  client's own ICC profile (`color-management-v1`'s ICC creator,
  2026-12-17, `crate::colour_icc`): a matrix and one of the curves Stroma
  decodes read into the parametric description of the same pixels
  (primaries from the colorants taken back from D50); tables alone and
  other curves (ProPhoto's 1.8, BT.709's) answered unsupported.

### 5. Bioma's look on windows — 3 weeks

- Windows drawn as cells: frosted glass, the lit coloured border, Bioma's
  radius; the focused window less transparent with its border at full colour
  (settable); gaps from Settings or config.
- Windows grow from the pointer and leave toward it; content leaves before
  its shape.
- One timing source shared with Bioma; settable in Stroma's config alone.
  Done: Bioma tells its open, close and move through stroma-scene-v1
  (`timing`); without a shell, `[timing] speed`, `window-open`,
  `window-close` (2026-12-09), which a shell's entries override one by one.
- **The glass is Bioma's** (done 2026-12-01): its strength and tone come with
  each list (`g.glass`: Bioma's blur slider, `--glass-saturation`,
  `--glass-grain`), frosted over the whole shape, the very transparent
  cells included (his choice: frosted, not see-through as Umbriel's
  `blur_ignore_alpha` leaves them).
- **Grain in Genoma's frost** (done 2026-12-09): Bioma's glass grain (0.02,
  as niri has it) laid on the frost against banding on an 8-bit screen.
  Genoma 1bcee36 draws `Image::filter[3]` as grain (a hash per screen
  pixel, still at rest); Stroma 80412ee puts the shell's there.
- **A resize holds** (question 24, done 2026-12-10): of five trials shown
  side by side (clip, stretch, crossfade, hold, shape) Akusen chose `hold`,
  the only one now (crate::reshape). A window going to another size is never
  stretched and never empty: growing, its frame sets out once the client has
  drawn (5 to 19 ms after it is asked, 100 at most); shrinking, the old
  picture stays and fades into the new one as the frame comes to rest.
- **Windows soften behind an open cell** (Akusen, 2026-12-12; optional,
  off by default): when the shell opens a cell, the windows below it blur,
  as Bioma's organisms do, but more lightly and without stepping back (no
  scale, no fade). The shell says so through stroma-scene-v1 (a panel open,
  with its progress, so the blur follows the cell's own opening and
  closing and its timing); Stroma draws the blur, so any shell that says it
  gets it. Its strength is settable, and a shell may send its own. The
  window being typed into by the cell (none today) would stay sharp. A
  fullscreen game is left out (Akusen, 2026-12-12).
  **Built 2026-12-12** (crate::soften): `soften(output, blur)` in
  stroma-scene-v1 version 5, the `soften` timing (Bioma's `emerge`
  spring, the organisms' blur's); each window on the monitor frosted over
  itself after the windows and before the shell's layers, the wallpaper
  and the organisms left as they are; nothing on a monitor showing a
  fullscreen window. Bioma: STROMA → SOFTEN BEHIND A CELL (off, 3 px).
  Headless `a_shell_softens_the_windows_behind_it`; seen end to end with an
  isolated Bioma on a headless Stroma.
- The wallpaper comes with Bioma's scene and is drawn in Stroma's frame (one
  texture): so it is, through stroma-scene-v1. Without Bioma (done
  2026-12-09): `[background] colour = "#rrggbb"`, `image = "~/…"`, `fit =
  "cover" | "contain" | "fill"`, drawn in each head's ground under every
  layer; a shell's wallpaper covers it. The picture is decoded off the
  frame and looked at again on a short beat until it shows; at rest
  nothing wakes.

### 6. Gestures, touch, zoom — 2 weeks

- Trackpad: two-finger scroll, pinch zoom, three-finger swipe between columns,
  four-finger swipe to the overview, three-finger tap opens the scratchpad,
  four-finger tap free. All following the fingers, all taking flicks.
- Touch: edge swipe for the scratchpad, three fingers for columns, drag, long
  press for the right button, four fingers up for the overview, pinch zoom.
- **Native zoom** following the pointer, driven from Bioma's utility cell and
  a keybind (the zoom postponed on the other compositors arrives here first).
- The accessibility list written and scheduled (sticky keys, colour filters,
  screen reader, reduced motion).
- Progress (2026-12-11): **the native zoom** (crate::zoom), KWin's as the
  measure. The frame is composed as ever and a part of it shown (Genoma's
  `DrawList::part`), on the pass that already turns a screen, so it holds
  for a turned or an HDR one too. The part goes with the pointer in
  proportion (KWin's default): the pointer is drawn where it is, and input
  needs no mapping; a finger's place is mapped to what is seen under it.
  Each monitor has its own zoom, kept where the pointer left it. Actions
  `zoom 1|-1` (a notch, ×1.2, to ×20), `zoom-to PERCENT [MONITOR]`,
  `toggle-zoom`; Mod+Ctrl+Shift+wheel and +middle button; the event stream
  says `zoom`. What OBS casts is zoomed, a screenshot is not. Bioma's
  utility cell has a Zoom choice with a slider. The pointer is drawn over
  the part, at the screen's own pixels, as large as before but sharp: from
  the theme's drawing (`cursors_scalable`, KWin's SVG cursors, which Bioma's
  themes carry), else from its largest picture.
- Progress (2026-12-11): **the fingers' gestures** (crate::gestures, touchpad
  and touch screen alike; crate::touch). Three along the rooms' axis move
  the strip, a fixed travel a column however wide: a step brings the next
  column into view and the focus to it (stroma-space's `slide`), and with
  all of them in view goes to the column beside. Three across it move
  between the rooms. Four up draw the overview back, down leave it. What
  moves follows the fingers on a stiff spring and, let go, goes on at
  their speed; a flick completes it, past an end it gives a little. Three
  fingers pinched zoom the screen (two with Mod, on a touchpad), any in
  the overview draw it nearer or further; two, alone, are the program's
  (`zwp_pointer_gestures`, which now hears them). A tap of three brings
  the scratchpad (`[gestures] three-finger-tap`).
  - On a touch screen: fingers landing together (a quarter of a second)
    are a gesture and the programs hear their touch cancelled; a third one
    later than that is the program's. A finger in from the left edge (the
    bottom on a tall screen) brings the scratchpad under it;
    `[gestures.edges]` gives any edge an action (`top =
    "toggle-overview"` follows the finger too). Held still on a window, a
    right click (`long-press`; a `[[rule]]` with `long-press = false` for a
    program with a long press of its own). In the overview, with Mod, or
    moving a window by its title bar, a finger is the pointer; two or more
    in the overview pinch it. A finger outside the scratchpad hides it.
  - Two fingers scrolling are told to programs as fingers, with when they
    lift, so a list let go goes on by itself. `[input.touchpad]` (tap,
    natural-scroll, disable-while-typing, accel-speed, accel-profile,
    click-method, left-handed) and `[input.mouse]`.
  - libinput tells no taps of four fingers, and tells a tap of three as it
    does a press of the middle button of a touchpad.
- The accessibility list: docs/accessibility.md, scheduled (2026-12-11), and
  this phase's part of it built the same day: `[accessibility]` with
  `reduced-motion`, `sticky-keys`, `slow-keys`, `bounce-keys`,
  `colour-filter` (protanopia, deuteranopia, tritanopia, grey, inverted) and
  `find-pointer`. Bioma's Settings have a page for them (its branch
  `accessibility`, until Akusen runs a Stroma that reads them).

### 7. Stroma's layouts — 4 weeks

Decided 2026-12-07 (Akusen): no layout of its own for each use. A room is
divided into **zones**, each with one of a few layouts, and what the
special layouts were to do comes from combining them; a combination is
saved as a preset and applied to a room.

- **Zones** made visible: two or more layouts side by side in a room (a
  dwindle beside a narrow vertical strip; a wide zone in the middle and
  two vertical strips at its sides), each zone's share set in the config,
  by Bioma's LAYOUT page, or by dragging the border between them; windows
  moved between zones by drag or keybind. Between two zones a **divider**:
  a short linear glow in the theme's primary, the same that marks the line
  between rooms (phase 3, 2026-12-07).
- **Zone layouts**: scrolling (along either axis), dwindle, and
  **monocle** (one window at a time, the zone's whole size, the others
  behind it, switched in turn). No master layout: a master is a wide
  zone beside narrower ones.
- **Zone options**, for what geometry alone does not give: a zone of an
  exact pixel size (Stage: the game or OBS's scene at 1920×1080
  unscaled, the other zones around it); a side zone whose window pressed,
  or moved into the middle, swaps with the middle zone's (Center Focus;
  the focus keys only move the focus, Akusen 2026-12-11).
- **Presets**: a room's zones, their layouts, shares and options, saved
  by name (streaming, Center Focus, Stage…) and applied to a room from
  the config, a keybind, or Bioma.
- **Rack**: not geometry but a rule — a parent application's child
  windows (plugins, palettes) go to a zone beside it instead of floating,
  and leave with it.
- **Reference**: a zone of live thumbnails that grow under the pointer
  without taking focus (a zone layout of its own).
- **Scratchpad**: a layer from the left edge (the bottom on a vertical
  screen), a third of the screen (half until 2026-12-07; its windows a
  third too), scrolling inside, several of them, the same
  on every monitor; over the room, never pushing it; while a window is dragged
  it shrinks to a strip or turns transparent so the window can land anywhere
  below; a game's pointer grab taken away while it is open and given back.
- Tabs and window groups, managed by Stroma so every shell has them.
  Decided 2026-12-14 (Akusen): a group holds one place of a zone, one of
  its windows shown at a time. Over it a **strip of capsules** (icon and
  title), in the style of Bioma's tab component (the chosen one a
  secondary pill on an outline-less track, moving as a drop would), drawn
  by Stroma so it is there under any shell, in the colours the shell
  gives it. Formed and dissolved three ways: a window **dragged onto the
  middle** of another joins its group (the landing lit), dragged out by
  its capsule leaves it; **keys** join the focused window to the group
  beside it in a direction, take it out, and step to the next or previous
  tab; a **rule** (`group = true` on an app-id) puts a program's new
  windows in its open group.
- Progress (2026-12-11): **zones and presets** (stroma-space's `zones`,
  crate::zones, stroma-config's `presets`). A room is whole or divided by a
  preset, a tree of splits (`columns`, `rows`) whose leaves are its zones:
  `[presets.NAME]`, given by `[[room]] preset`, `room-preset
  NAME|none|next|prev`. Each zone has its layout, axis, new columns' width,
  size (a share, or pixels: `"1920px"`, the window's own), `holds` (no more
  windows than this), `swaps` and `main`. Stroma's own: `beside`,
  `center-focus`, `stage`. **Monocle**: one window at a time, the others
  beside it out of sight, so switching slides as a strip does.
  - The focus and a window moved go past a zone's edge into the one beside
    (`focus-column`, `move-column`, across for the rows); `focus-zone`,
    `send-to-zone`; a window dragged lands in the zone it is over. The keys
    go by the room's axis, whichever way a zone's strip runs.
  - A wing's window chosen (a key, or a press let go where it was; never the
    pointer passing over it) changes places with the middle's, the pointer
    going with it; a new window takes the middle; the middle's closed, the
    next takes it.
  - A window scrolled past its zone is cut there, drawn and pressed, in the
    overview too. Fullscreen in a divided room is while it has the focus.
  - The lines between zones show at rest, and are dragged; beside an
    exact zone the zone stays exact, at the pixels it is dragged to
    (Akusen, 2026-12-11: Stage's lines did not move). The session's restore brings a room's preset back.
  - **Saved by name**: `save-preset NAME` keeps a room's division as it is
    now (lines dragged, layouts changed) in `presets.toml` beside the
    config, which includes it. Bioma's STROMA page draws the presets, gives
    one to the workspace it is over and saves (its branch `zones`, until
    Akusen runs a Stroma that has them).
  - **Rack**: a rule with `rack = true` tiles a dialog of its program (a
    plugin's window, a palette) in a rack beside the room's zones, made for
    the first and gone with the last; its program sent to another room, it
    goes along. A window of one size takes its length in it.
  - **Reference** (2026-12-14, stroma-space's `reference`,
    crate::reference): a zone layout given by a preset (`layout =
    "reference"`; Stroma's own `reference` preset, the work and a strip of
    18%). Its windows run the long way of the zone, each told half the
    room's breadth and drawn small in its slot; the one under the pointer
    grows toward the room (at most 80% of it, its shape kept) over what is
    there, without the focus, and no client hears the pointer over it. A
    press let go where it was brings it into the main zone. Not in the
    room-layout cycle: a whole room of thumbnails is no way to work. Not yet
    drawn in the overview (hidden there).
    **Taken out of main on 2026-12-14** before the first beta, Akusen's
    word: not yet convinced by its use, the grown picture shakes, and the
    thumbnails have no frost. It is kept whole on the branch `reference`
    (commit cdc648e and what came after); to bring it back, revert the
    commit that took it out and answer those three first.
  - **Tabs and groups** (2026-12-14, crate::tabs, stroma-space's `tabs`):
    a group's shown window stands in its place (`stand_in`), the others kept
    out of the space, so every layout, zone and move takes a group as one
    window; over it a band of 34 units holds the strip (a track of 28,
    outline-less, in the shell's background; the chosen tab a pill of the
    primary on the windows' spring; titles in the expressive face). Formed
    by `group-with -1|1` or `toggle-group` (Mod+Shift+G), a window moved by hand let go over
    another's middle (that window lit by the placeholder), or a rule's
    `group = true`; `tab -1|1` (Mod+Comma, Mod+Period) and a press on a tab
    change the one shown; `ungroup` (or `toggle-group` again) or a tab pulled away
    from the strip takes a window out. The shown one closing gives its place
    to the next; a group of one is none. Hidden tabs are not in `windows`.
    Progress (2026-12-17): each tab leads with its program's icon (found
    by app id on a thread, genoma_core::icons); the strip is drawn in the
    overview through its lens, and a click on a tab there shows it and
    leaves onto it.

### 8. The map — 4 weeks

The candidate killer feature.

- The plane shown: a continuous zoom from one window to every room of every
  monitor, by wheel with a keybind or by pinch, stopping anywhere.
- The camera moves only when asked: a dragged window near the screen's edge,
  a pan gesture or key, focus going to a window out of view. Never by
  following the pointer at rest.
- Rooms with Bioma's radius on the wallpaper; a number on each window to
  focus it by key; type to find a window; scratchpads shown; windows moved by
  drag between rooms.
- **Borders lit by the dragged window** as it nears them: the light says how
  close.
- The overview of the other compositors is simply the far end of the zoom.
- Progress (2026-12-14): the map is the overview zoomed on (crate::overview).
  `zoom-overview` (Mod and the wheel, in the overview) draws it from
  niri's distance out to where every room fits, stopping anywhere; a notch
  nearer than niri's leaves, and a pinch apart from there too: the way
  from a room the whole screen to niri's distance is the overview's own
  opening and leaving, both ways (Akusen 2026-12-14: drawn nearer than
  niri's, leaving from a room already the whole screen was only a fade). The camera moves only when asked: a
  drag on nothing (the plane stays under the pointer), the arrows (a
  quarter of the screen, on the moving spring), a window dragged within 56
  units of a screen's edge (faster the nearer), the focus going to a
  window the map does not show whole (as little as brings it in). The
  rooms' borders light as a window dragged comes within 320 units, the
  nearer the brighter. Numbers, typing to find, the scratchpad and drags
  between rooms are the overview's own.

### 9. Tissues, undo, capture of a room — 3 weeks

- **Multi-selection**: several windows moved together, in place or to another
  room.
  Progress (2026-12-14): selected by `toggle-selected` (Mod+Shift+S) or Mod,
  Shift and a click, the same modifiers (his word 2026-12-14; it was Mod,
  Ctrl and a click); Mod and Shift pressed and dragged further than a
  click is Mod's drag (a floating window over the tiles at once, Shift
  held), `clear-selection` or a press on nothing; a selected window's
  ring in the theme's primary, plain, 1 unit wider than the others (his
  choice 2026-12-14: at 0.55 of the focus's light it did not show); the
  focused window selected too keeps the focus's ring, and the selection's
  goes just inside it, concentric, so both are seen (his note 2026-12-14).
  In the overview Mod, Shift and a click select too, and the overview
  stays (his note 2026-12-14: it left, onto the window). One moved by hand (tiled, in the
  overview too) brings the tiled others beside it as columns in the order
  selected, one step to undo; floating ones move by as much as it does;
  sent to a room, by keys or a drag in the overview, they all go. A window
  lifted stays selected.
- **Tissues of windows**: a keybind binds the selected windows into a tissue
  moved and resized as one; binding looks like cells fusing, unbinding like
  mitosis.
  Progress (2026-12-14): `bind` (or `toggle-tissue`, Mod+Shift+B, with windows selected) binds the selected tiled windows
  beside the first selected, in the order selected, and spends the
  selection; `unbind` (or `toggle-tissue` with none selected) unbinds the focused window's tissue.
  Bound, they move as a block (`move-column`, a move by hand brings the
  others beside), go to a room together, and a column resized resizes the
  others by as much, one step to undo. His notes of 2026-12-14 redrew it:
  the windows of a tissue side by side are held in one tray, as a Bioma
  tissue holds its cells: its fill the theme's primary, at Bioma's tissue
  opacity, not blurred (Bioma's own `--tissue`, the background a step
  lighter, was lost on the wallpaper: Akusen 2026-12-16), the windows
  drawn in from their places by the margin (Bioma's tissue padding, 2) and twice that
  apart, its corners concentric with theirs (stroma-space `in_tissues`,
  stroma `tissues`). Bound, the tray spreads from the run's middle line
  (fusing); unbound, it draws back to it and is gone (mitosis). They go as
  one window: grouped in the stacking, so a window they pass goes under
  them and their tray; moved by hand, the whole tissue is lifted with the
  window taken (the placeholder as wide as all of them, the others and the
  tray carried at the pointer), set down in its order, one step to undo
  (the room's snapshot). Sent to another room, a tissue lands in the order
  it lay and keeps its widths, the focus on the window that had it (his
  note 2026-12-14: its windows came in another order). A window closed leaves its tissue; one of one is
  none. The shell's own tissue padding and opacity reach Stroma
  (stroma-scene-v1 `tissue_look`). Progress (2026-12-17): a tissue taken
  by its outer edge is resized by hand as one window, its edge at the
  pointer and its windows in proportion; the edge between two of them
  resizes the one taken.
  Progress (2026-12-15): **declared tissues** (`[[tissue]]`, a name and an
  ordered list of app-id patterns; Akusen 2026-12-15): the windows of two
  of its programs or more in one scrolling room bind by themselves, as one
  opens or is brought to the others' room, in the list's order, where the
  first of them lies. The first window of each program; dialogs, floating
  windows and rooms that do not scroll stay out, nothing is moved between
  rooms, widths stay. Unbound by hand they stay apart until one of them has
  closed and its program opened again (stroma `tissues`, `tissue_wanted`;
  stroma-space `bind_beside`).
- **Compositor undo**: placement and layout changes walked back step by step.
  Progress (2026-12-14): besides moves and widths, `undo` (Mod+Shift+Z) walks
  back what changes a room as a whole: `room-layout`, `room-preset`, a
  window floated or tiled (by key or by hand), a zone's border dragged, a
  window resized by hand, a floating window dragged; each one step however
  long the hand took (stroma-space `undo`: the room as it was kept in the
  log). Undone, what opened since stays in it and what closed since does
  not come back. The config and a restored session set layouts unrecorded.
  `redo` (Mod+Ctrl+Shift+Z) does again what was undone, until a new change.
- **A room as a capture source**: Stroma renders a chosen room offscreen at
  its own resolution and offers it as a PipeWire stream, shown or not; with
  Stage and OBS Touch Control.
  Decided 2026-12-14 (Akusen): offered through Stroma's own ScreenCast
  portal, each room one more monitor in its chooser, so OBS takes it as it
  takes any screen, with no plugin.
  Done since 2026-12-02/03 (see phase 3's progress): in the overview's
  chooser a press on a room's plate shares the room as a monitor, shown or
  not, at its monitor's resolution, its windows kept drawing at the
  stream's pace; `room:NAME` restores it. Left to OBS Touch Control: a
  room chosen from its own controls (Genoma app, not Stroma).

### 10. Measured against Umbriel, then optimised

When phases 8 and 9 are in (Akusen, 2026-12-13), the whole is measured
again against Umbriel, and optimised where the numbers say it can be.
What is compared is the sum, never a process alone: Stroma draws Bioma's
scene, so Stroma + Bioma + Xwayland against Umbriel + Bioma + Xwayland.

- **Headless**, as on 2026-12-13: two isolated sessions interleaved, the
  same configuration, 3440×1440 at 60 Hz, at rest, cells opening and
  closing, an animated client (`vkcube`).
- **On the machine**: real sessions on both, the same monitors and the same
  Bioma (Umbriel's run is Akusen's, when he changes session). Desktop at
  rest, typing in a terminal, video in a window, a fullscreen game (direct
  scanout on both, tearing off on Umbriel), the launcher open with its
  frost, a room change and the overview or the map.
- **Effects** measured twice: as used, and off on both so the work is the
  same.
- **What is read**: CPU, PSS, VRAM and GPU time per process, wake-ups a
  second, package and card power, late frames.

Baseline, headless, 2026-12-13 (rest / cells / vkcube): CPU 4.6 / 7.7 /
5.9 % against Umbriel's 4.8 / 7.3 / 5.4; GPU time level within the runs'
noise; PSS 195–200 MB against 172–180; VRAM about 0.4 GB against 1.75–2.1
(Umbriel counts Bioma's imported buffers twice, but Bioma alone holds
193 MB on Stroma and about 950 MB on Umbriel).

Measured again, headless, 2026-12-14 (after phases 7 to 9; rest / cells /
vkcube, two runs each, interleaved): CPU 4.2 / 7.5 / 5.7 % against
Umbriel's 4.7 / 7.3 / 5.4; GPU time level; PSS up on both compositors
alike (the machine's, not Stroma's: Bioma on Umbriel 90 -> 131 MB, on
Stroma 129 -> 140 MB, the 35 MB gap gone).
Optimised (2026-12-14), VRAM: Genoma's renderer opened wgpu with its
default memory hint, Performance, which keeps large blocks for reuse;
MemoryUsage (Genoma 996d125) brings Stroma's VRAM at rest 414 -> 233 MB,
with Bioma's cells 424 -> 243, with vkcube 965 -> 400, CPU and GPU time
within the noise. Alone (no Bioma) Stroma went 205 -> 73 MB at rest and
500 -> 240 with vkcube. Stroma also lets the renderer's waiting sheets go
after a second without a frame (`Renderer::trim`): they waited 120 frames
that never came at rest. The ~135 MB held after a client that animated
had gone were the allocator's last blocks, grown to 64 MiB (32 for the
host) and kept however empty: Genoma ab79cd9 (2026-12-17) takes fixed
8 MiB blocks, larger pictures in blocks of their own. Headless with
vkcube: at rest 41 -> 34 MB, with it 157 -> 86, after it 144 -> 73, a
plateau over repeated clients (not a leak), render time unchanged.

Measured again, headless, 2026-12-28 (Stroma beta.29, Genoma 0.1.59,
Umbriel 1.1.0; rest / cells / vkcube, two pairs side by side, level to a
few tenths). Compositor and Bioma together, Stroma against Umbriel: CPU
5.2 / 7.7 / 4.4 % against 5.5 / 7.8 / 6.8; GPU time 2.8 / 3.9 / 6.4 %
against 4.1 / 5.0 / 6.6; PSS 165 / 171 / 174 MB against 167 / 170 / 175;
VRAM 134 / 144 / 174 MB against about 1860 / 1980 / 2080 (Bioma's buffers
counted twice there). With Bioma's performance mode on both (one pair):
CPU 4.6 / 5.6 / 3.4 against 4.0 / 4.9 / 5.8, GPU 3.5 / 3.9 / 6.6 against
5.1 / 5.4 / 8.3.
The runs against Umbriel between 2026-12-14's memory-hint ones and
2026-12-24 are void: Umbriel drew 1280x720, or had no output, since the kit
asked for its output before its socket was ready and its configuration was
one Umbriel 1.1 refuses. The kit now drops a run whose output is not
3440x1440. Stroma's own before and after stand.
Found on the way, in Bioma: with the mycelium on, the idle level rising
over five minutes eased the light of hyphae that stood still, and of the
colour cycling that was off: 60 frames a second under a maximised window
or in performance mode. With the fix, 7.6 and 3.3. The numbers above were
taken before it.
On the machine, 2026-12-28 (`~/.cache/claude-cmp/live.py`, run by Akusen in
a session on each; one run of 30 s a step, done by hand). Compositor and
Bioma together, Stroma / Umbriel; "card" is the whole GPU:

| step | CPU % | GPU time % | card busy % | card W |
|---|---|---|---|---|
| rest | 7.2 / 18.8 | 3.3 / 14.0 | 6.8 / 18.5 | 44 / 57 |
| typing | 13.4 / 23.4 | 12.3 / 23.6 | 16.2 / 26.7 | 53 / 62 |
| video | 19.4 / 26.8 | 13.1 / 25.8 | 17.7 / 30.0 | 47 / 54 |
| launcher | 22.1 / 23.3 | 25.5 / 23.7 | 29.7 / 26.4 | 62 / 61 |
| rooms | 15.0 / 27.7 | 7.6 / 20.7 | 11.1 / 24.1 | 49 / 60 |
| overview | 9.7 / 17.3 | 10.0 / 16.0 | 12.5 / 18.7 | 50 / 57 |
| game | 41.2 / 27.0 | 9.2 / 4.7 | 99.8 / 99.7 | 317 / 292 |

Stroma is behind in the game (the compositor alone: CPU 29.8 against 14.5,
GPU 9.2 against 4.2) and level in the launcher. The game
(Phantom Blade Zero) ran at 135 fps on both, so the gap is Stroma's.
The sessions' monitors were not set alike: DP-1 on Stroma had `hdr =
"auto"`, an ICC profile and VRR in fullscreen; on Umbriel `hdr = "on"`, no
profile, VRR off. An ICC profile refuses direct scanout (crate::scanout).
Run again the same day in the game, one run each, Stroma alone:

| DP-1 | scanout | CPU % | GPU time % | DP-1 fps | HDMI-A-1 fps |
|---|---|---|---|---|---|
| no profile | direct | 21.3 | 1.9 | 148 | 119 |
| ICC profile | drawn | 35.5 | 9.8 | 132 | 104 |

So the profile costs the GPU gap and most of the CPU's; without it the GPU
time is under Umbriel's 4.2. Left: CPU 21.3 against 14.5, and what drives
HDMI-A-1 at about its 120 Hz during the game (63 at rest). A game's commit
does not redraw the other monitor by itself (`committed`, `alone`), unless
`seen_on_its_head_alone` says no.
Akusen's guess for HDMI-A-1: Bioma's leaves, blown by the fans (up in a
game) at 60 fps at most, beside what already moves there. To be measured
with LEAVES off.

**ICC in the display hardware** (2026-12-28): a matrix profile is
applied to a client's buffer shown straight by its plane's colour pipeline
(crate::backend::pipeline; the RX 9070's CRTC has no `DEGAMMA_LUT`, its
planes have `COLOR_PIPELINE`): gamma 2.2 or sRGB decoded, matrix, gamma 2.2
encoded, 4096 entries a channel, the same steps as Genoma's pass. It starts
and stops in the flip that changes the buffer, so direct and drawn frames
follow each other in the same colours (Akusen saw no flicker). Smithay's surface cannot carry the
property: that flip is Stroma's own, and a drawn buffer is flipped once
more through Smithay after it. Table profiles, or a plane without a
pipeline: drawn as before. The arithmetic agrees with the pass to under a
10-bit step on his profile; amdgpu takes the settings in a test-only commit
on the idle integrated GPU.
On DP-1 the same day, one run each in the same game, on the branch's binary
(the runs above were beta.27's, the session's until then):

| DP-1 | scanout | CPU % | GPU time % | DP-1 fps | HDMI-A-1 fps |
|---|---|---|---|---|---|
| ICC profile | direct | 13.6 | 0.3 | 148 | 120 |
| no profile | direct | 13.8 | 0.2 | 148 | 120 |

The profile costs nothing measurable, and the compositor is level with
Umbriel's CPU (14.5) and under its GPU time (4.2). The fall from 21.3 to
13.8 without a profile is not the pipeline's: a newer binary and a fresh
session, not told apart. The kernel warned once, at the first flip with a
profile (dcn401_hwseq.c, `ASSERT(false)`, a WARN_ON_ONCE): amdgpu's path
for a shaper curve given as points. It goes on and converts the curve.
HDMI-A-1 at 120: not the leaves alone, it stayed at 118 with them off.
In Bioma's vitals the GPU past its alert threshold sends out a ring every
0.9 s (`components/vital.luau`, `emit`), whose transitions run at the
monitor's rate. Held to 60 the same day (a shader on its own clock):
HDMI-A-1 118 to 94 in the game. The rest is not told apart yet; the
notifications' particles ask for no limit.
PSS at rest was 422 MB against 214, but Stroma's session was four hours old
and Umbriel's a few minutes: a Stroma session one minute old holds 268.

**Memory that only grew** (2026-12-28): his session, three hours old, held
1.2 GB of heap (most of it in swap) and 1.76 GB of video memory, 475 MB of
that shared with clients. Four causes, and a fifth found the day after, each reproduced headless:

| cause | seen as | fix |
|---|---|---|
| Genoma never sent `forget`: every picture, mesh and field a shell ever listed stayed in Stroma's decoder | +19 MB a wallpaper | Genoma's `Encoder::stale`: forgotten 20 s after no surface shows it |
| glibc raises its mmap threshold at the first large block freed, and the heap keeps the next ones | freed and still held | `bound_malloc`, as Genoma has |
| `colour.feedbacks` was swept only when a monitor changed; each held its `WlSurface`, with its sync points and dmabuf | 1 to 3 syncobj a Vulkan client | swept when the object is destroyed |
| a buffer destroyed while its commit waited for its acquire point was imported after `forget_buffer` | +19 MB of VRAM a 1080p mpv | the import goes with that picture |
| Smithay's xwayland-shell hook adds a destruction hook at every commit of an X11 window (found 2026-12-29, his session with a game) | 2 blocks a frame until the window closes; +31 MB in 50 minutes | the serial told to that hook once (`xwayland::hear_serial_once`) |

And a surface destroyed was forgotten only with its window: subsurfaces,
cursors and drag icons kept their last picture (`Surfaces::sweep_dead`).
Eight wallpapers: 263 MB, back to 125 once aged, against 277 before. Five
mpv: 228 MB of VRAM at the end as after the first, against 305. Overview,
width and fullscreen toggled 24 to 32 times rise and level off, and fall
back when the windows rest. Read in his session, 2026-12-30, on the new
binary: nearly six hours idle and 41 minutes of the game, both flat (65 MB
of anonymous memory and 611 MiB of VRAM in the game, 36 MB in swap).

**Closed 2026-12-30** (Akusen). The last readings, in the same game
(Phantom Blade Zero, ICC profile, 20 s each, Bioma of that day):

| HDMI-A-1 shows | scanout | CPU % | GPU time % | HDMI-A-1 fps |
|---|---|---|---|---|
| Steam's window | direct | 15.0 | 0.65 | 84 |
| an empty room, its organisms | direct | 23.0–23.6 | 2.2 | 84–85 |

Umbriel's, on 2026-12-28: CPU 14.5, GPU 4.2 (another scene, and what
HDMI-A-1 showed was not written down). HDMI-A-1 is down from 118–120:
all that Bioma moves there by itself keeps to 60 or 30, and the rest is
taken to be surfaces committing on either side of a refresh (not proven).
The game's own fps are not compared: the scene differed and the card was full.

Accepted, or left:
- Bioma holds about 35 MB more PSS on Stroma (accepted, 2026-12-28).
- The glass over the desktop's organisms is the difference between the two
  rows above.

### Added 2026-12-17

- **The configuration's readings said** (Akusen, 2026-12-17, as niri
  does): each reading is told on the event stream (`config`: how many,
  and why the last could not be read, its first line); Bioma's OSD says a
  file that could not be read until one is, and one read again after a
  change by hand. Without a shell listening, Stroma's notification says
  the failure and the reading after it.
- **The keys shown** (Akusen, 2026-12-17, for his demonstration videos):
  while the shell asks (`show-keys`), each combination with Super, Ctrl or
  Alt held (a key, a button, the wheel's notch) is told to the shell's
  event streams only (`combo`), never plain typing and never while locked;
  Bioma draws them, switched on in its settings. Stroma's alone: on Wayland
  only the compositor sees the keys, so the presenter's keys are not
  Bioma's on every compositor after all (2026-11-30's answer, revised).
- **The socket and the scene protocol guarded** (the review of
  2026-12-15): a request is read as it comes, never waited for on the
  loop; a sandboxed program (another mount namespace: Flatpak, Snap,
  bwrap) is told the version and nothing else; what restyles the whole
  desktop through stroma-scene-v1 is the shell's alone.

### Added 2026-12-18

- **Alt+Tab as niri's** (Akusen, 2026-12-18): the windows in the order
  last used, drawn by Stroma (live, on the shell's glass, with or without
  Bioma), every window at first, the room's or the monitor's by a key;
  niri's keys, delays and limits (`switch-window`, `[switcher]`).
- **Title bars** (Akusen, 2026-12-18, for users who go by the mouse;
  he uses none): optional, off by default, on every window that draws no
  decorations of its own; on a fullscreen one only brought down from the
  top edge by the pointer; Bioma's title cell on the left (its loader for
  a spinner glyph in the title), scratchpad, fullscreen and close on the
  right; drag moves, double click maximizes; `[window] title-bars` and a
  switch in Bioma's Settings.

### Added 2026-12-21

- **A window's frames followed** (Akusen, 2026-12-21, for Bioma's game
  session cell): while the shell asks (`watch-frames`, a window's id),
  once a second its shell streams are told (`window-frames`) each of the
  window's new pictures that reached the screen, as the time since the one
  before (wp-presentation's vertical blank), each picture as it came,
  shown or not (`made`: Xwayland hands over each one even with no vsync,
  so this is the rate MangoHud reads), and the time from a key,
  button, scroll or pointer motion it took holding the keyboard to the
  first new picture committed after it on screen, a floor (the device's
  and the panel's time are not in it; controllers are never seen). The
  shell's alone: what is told follows its input.

### Added 2026-12-27

- **A streamed monitor at its device's size** (user report 2026-12-26: an
  ultrawide streamed to a Steam Deck; Akusen, 2026-12-27: automatic, on by
  default, a switch in Bioma's STROMA settings). `[streaming] match-client`:
  while Steam streams, the monitor's picture is composed at the device's
  size, for windows, X11's screen and the cast alike, and drawn in the
  middle of the panel as a mirror is (crate::streaming). No mode is
  switched: a panel seldom has 1280x800, and a switch blacks it out. Begin,
  end and size are read from Steam's `streaming_log.txt` (crate::steam):
  its cast closes as soon as a game runs, so it cannot tell the end. A
  device that says no size is taken as 16:9; `size = [w, h]` overrides
  both. Windows of Steam's and of its games come to that monitor.

### Added 2026-12-30

- [x] **Crash reports** (crate::crash), Genoma's own (genoma-crash, its
  `docs/1.0-plan.md` 1): a panic, a fatal signal or a broken event loop
  leaves one in `$XDG_STATE_HOME/genoma/crashes`, with the monitors and the
  windows' app-ids and places, never their titles. `stroma crash` prints the
  last. The drawing thread gone ends the session with exit 1; it used to
  leave a still picture. Bioma says it once at the next start. Tried
  headless: a panic on the main thread and on the drawing one, SIGSEGV,
  SIGABRT, SIGTERM, a session at rest. Not tried: on the screens, a driver's
  own crash.

## Later, or maybe

- Activity memory: things used together drawn near; "as yesterday at 18"
  (explore in detail when it is built).
- Focus that breathes (maybe). Per-app retint by shader (needs examples).
- Layouts as Luau scripts, hot-reloaded (not v1).
- A game kept visible as a live picture in a Bioma cell. Gamescope's features
  (FSR, integer scaling) if ever needed. A compositor game mode only if
  Bioma's performance mode proves not enough.
- Exclusion from capture. Pen, gamepad, MIDI and macro pads beyond what
  applications already do.
- Windows contracted into capsules: dropped unless users ask.
- **Tearing** (built 2026-12-31, crate::tearing): `[[monitor]] tearing`, off
  by default, and a rule's `tearing`; `wp-tearing-control-v1` written here
  (Smithay has none). Only a buffer shown straight tears, by the legacy
  flip ioctl with its async flag; refused, the flip is an ordinary one. The
  choice is tested headless; the flip itself only on a real monitor.
- **Swallowing** (built 2026-12-31, crate::swallow): a rule's `swallow` on
  the terminal, never by itself. The program's process must descend from
  the terminal's (`/proc`); it stands in the terminal's place in the space as
  a tab does, and the terminal comes back wherever it has gone.
- **A browser's tab torn off** (built 2026-12-31, crate::tearoff):
  `xdg-toplevel-drag-v1`. The window is moved as one moved by hand is, while
  the windows under it hear the drag; over a window of its own program no
  placeholder is laid, for it would move the strip the tab may be going to.
  Attached after it opened, it is taken out of the tiles and its room put
  back as it was. Not by touch: there the window opens as any other.
- Low priority (Akusen, 2026-12-17): an **IME** tried with a real
  input method (fcitx5, IBus): text-input-v3 and input-method-v2 are in,
  never seen with one.
- **InputCapture portal** (Akusen, 2026-12-18), so that this machine can be
  a Deskflow server: Deskflow 1.27 on Wayland refuses to start without
  `org.freedesktop.portal.InputCapture` (only GNOME and KDE have it). A
  portal backend with zones and pointer barriers on the screens' edges;
  past a barrier Stroma stops giving input to clients and sends it to the
  capturing program over EIS (reis, as RemoteDesktop already does);
  Release gives the pointer back where it re-enters. As a Deskflow client
  Stroma's RemoteDesktop should already serve.

## Outside Stroma, from the same rounds

In Bioma's "Nuove idee" (his vault), so they work on every compositor: the
latency cell; presenter tools in the utility cell (drawing on the screen,
pointer highlight; the keys shown are Stroma's, 2026-12-17 above).

**Mirroring (2026-12-23, crate::mirror).** A mirror is no head: it leaves
the layout as a monitor switched off does (output withdrawn, rooms to the
monitors left), but its connector stays driven and draws the other head's
composed frame again, scaled whole into its own mode. Drawn, not copied:
sharp at its own pixels, SDR beside an HDR screen, at its own refresh.
`mirror-monitors` over the config's `mirror`; a mirror plugged in is one
from the start, one whose monitor goes is a head again; the lock is told
taken once the mirrors have drawn it too. Told over
wlr-output-management as on, where what it shows is; `stroma msg monitors`
has `mirrored_on`. A touch panel that mirrors lands on what is seen.

**One GPU (found 2026-12-23).** Stroma opens one card, and draws and drives
monitors with it: a monitor on another card's connector (a hybrid laptop's
HDMI, often) stays dark. Starting the renderer costs about 0.2 s on both
of Akusen's cards, so a switch at runtime is not held back by that, but by
frames having no way from one card to another. Monitors on a second card
come first; the switch would stand on the same thing.

## Open questions carried forward

- What Genoma's cut looks like (phase 0 decides it).
- Changing the render GPU at runtime: after monitors on a second card (above).
- The repository's publication date and the AUR package (from phase 3).
