# Changelog

What each release of Stroma changed for the person using it. Versions follow
[semantic versioning](https://semver.org); the configuration and the
`stroma msg` interface may still change before 1.0, and each such change is
marked **Breaking** with what to change.

## 0.1.0-beta.35 — 2026-12-31

- Added: pinned windows, for a video put aside. A pinned window is over every
  window, a fullscreen game and the scratchpad too, and stays where it is in
  every room of its monitor. A browser's picture-in-picture is pinned by
  itself, in the bottom right corner, and leaves the keys where they were.
  Mod+Shift+O (`toggle-pinned`) pins the focused window or lets it go; a rule
  says `pinned = true`, or `pinned = false` to leave a video a window like
  the others. It is moved and resized as a floating one, onto another monitor
  too.
- Added: tearing for fullscreen games, off unless set. With `tearing = true`
  in a `[[monitor]]`, a game with its vertical sync off shows each frame the
  moment it is ready, without waiting for the monitor: a frame sooner, and a
  line where two pictures meet. A rule's `tearing` says yes or no for one
  program. `stroma msg monitors` tells `tearing`.
- Added: a program started from a terminal can take its place, and give it
  back when it closes: `swallow = true` in a rule for the terminal, `swallow =
  false` for a program that is to open beside it all the same.
  `toggle-swallow`, without a key of its own, has the terminal out beside the
  program or takes it back.
- Added: a browser's tab pulled off its strip is a window under the pointer
  as it goes (`xdg-toplevel-drag`), put back when it returns to the strip, or
  a tile where it is let go. Escape gives it back to the browser. For
  browsers that ask for it; by a finger the tab opens as any other window.

## 0.1.0-beta.34 — 2026-12-31

- Night lights (`wlr-gamma-control`: Bioma's, gammastep, wlsunset): each
  monitor has its own colours. Only the first was given, and its colours went
  over every monitor.
- What a night light does to a monitor is no longer in screenshots, in
  recordings and in a shared screen: they keep the picture's own colours.

## 0.1.0-beta.33 — 2026-12-30

- Fixed: on a light theme (Bioma's Paper) the title bars' words and buttons
  were light on light, and could not be seen. They are dark there, and so are
  the tabs', the window switcher's, the overview's and the permission
  question's. Tabs already open follow the theme when it changes.

## 0.1.0-beta.32 — 2026-12-30

- Added: crash reports. A session that ends by a fault leaves one in
  `~/.local/state/genoma/crashes`: where in the code, the last log lines, the
  graphics card, the monitors and the windows' programs without their titles.
  `stroma crash` prints the last one. Nothing is sent anywhere.
- Fixed: should the thread that draws die, the session ends and says so,
  instead of staying on a still picture.
- Fixed: the first letter typed by a program (`wtype`, an on-screen keyboard)
  lost its Shift.
- Fixed: a shell's surface made of shapes and texts alone was never drawn.

## 0.1.0-beta.31 — 2026-12-30

- Fixed: memory grew for as long as the session lasted. Every program drawing
  with Vulkan left its last buffers in video memory when it closed (19 MB for
  a video at 1080p), every part of a window taken away while the window stayed
  (a browser's bubbles, Steam's panels) left its picture, and the pictures a
  shell sent stayed in the heap once freed: over a gigabyte of swap after
  three hours. The shell's side needs Genoma 0.1.61.
- Fixed: memory grew with every frame an X11 program drew (games through
  Proton, Steam) until its window closed: about 0.6 MB a minute in a game,
  far more in one drawing without vsync.
- Added: `stroma msg stats` says how many pictures and buffers of programs
  are kept (`pictures`, `buffers`).
- **Breaking:** the wheel goes between columns with Mod+Alt, not
  Mod+Ctrl+Alt: a key less to hold. To have the old keys back, bind
  `"Mod+Ctrl+Alt+WheelScrollUp" = "focus-column -1"` and
  `"Mod+Ctrl+Alt+WheelScrollDown" = "focus-column 1"`.

## 0.1.0-beta.30 — 2026-12-28

- Changed: a fullscreen game on a monitor with an ICC profile now goes
  straight to the screen, its colours corrected by the display hardware
  instead of being drawn again by Stroma. Measured in a game on a Radeon
  RX 9070 XT: from 132 to 148 frames a second, with the compositor's GPU
  use from 9.8% to 0.3%. It needs a kernel and a driver that offer plane
  colour pipelines, and a matrix profile; anything else is drawn as before.

## 0.1.0-beta.29 — 2026-12-27

- Fixed: at a fractional scale (125%, 175%) a window that draws its own
  shadow, as Chrome does, was soft and half a pixel out of place, and its
  content could jump back and forth under a still border.

## 0.1.0-beta.28 — 2026-12-27

- Added: while Steam streams to another device (Steam Link, a Steam Deck),
  the monitor it sends takes that device's resolution, so an ultrawide no
  longer arrives as a strip between two black bands. The panel keeps its
  mode and shows the picture whole in the middle; when the stream ends the
  monitor has its own size back. Steam's windows and its games come to that
  monitor. A device that does not say its resolution is taken as 16:9. On
  by default: `match-client = false` under `[streaming]` turns it off, and
  `size = [1280, 800]` there sets a size of your own.
- `stroma msg` tells a monitor's size while it is streamed (`streamed`).

## 0.1.0-beta.27 — 2026-12-27

- Fixed: a window shared with a program (a stream, a call, a recording)
  that changed size while it was shared could end the whole session. The
  program is now told of the new size and goes on.
- Fixed: a shared monitor stayed at the resolution it had when the sharing
  began; it now follows a change of resolution or rotation.
- Fixed: a screenshot or a recording asked just as a monitor went to a
  smaller resolution could end the session too.

## 0.1.0-beta.26 — 2026-12-26

- Added: the pointer lit for who watches the screen (a video, a call, a
  projector): a disc in the theme's colour under it, smaller while a button
  is held, and a wave at each press. It is in recordings, screen shares and
  screenshots too. The action is `toggle-pointer-halo`, for a bind or
  `stroma msg action toggle-pointer-halo`; Bioma has it in the utility
  cell and on Super+Alt+H.

## 0.1.0-beta.25 — 2026-12-26

- Fixed: with several monitors, the pointer pushed past an edge with no
  monitor behind it could come back on another one: near the ends of a wide
  monitor with others above it, down or out at the sides brought it up
  there. It now stops at the edge and slides along it.
- Fixed: moved very slowly, the pointer did not cross to the monitor at the
  right or below.

## 0.1.0-beta.24 — 2026-12-26

- Fixed: one of Stroma's own keys taken away on Bioma's Keybinds page (or
  with `stroma config unbind`) and then given to a bind of an included
  file stayed dead: its `"none"` in config.toml lay over the new bind.
  `stroma config rebind` now takes that line out. If a key is dead
  already, delete its `"none"` line from `~/.config/stroma/config.toml`.

## 0.1.0-beta.23 — 2026-12-25

- Fixed: with Mod held, a press on a shell's surface (a cell, the
  rectangle of a screenshot) went to the window under it, which was
  selected, moved or resized. A screenshot of a region bound to
  Mod+Shift+S could not be drawn until the keys were let go.

## 0.1.0-beta.22 — 2026-12-23

- **A monitor can mirror another**, for a projector or a television.
  Mod+Shift+M (or a laptop's display key) makes every other monitor show
  the one in use, and gives each its own picture back; `[[monitor]]
  mirror = "DP-1"` makes one mirror for good. The picture is whole, black
  where the proportions differ, drawn at the mirror's own pixels and
  refresh, with the pointer and the zoom. Its windows wait on the monitors
  left, and come back with it. Also `mirror-monitors on | off | toggle`,
  for a key or `stroma msg action`.
- **Windows return to their monitor.** One unplugged, switched off or
  mirroring leaves its rooms to the first monitor left; when it comes back
  they go home, in their order, the one it showed shown.
- Fixed: the first monitor gone and back showed the other's windows, and
  the other its own.
- Fixed: a window sent to another size and called back at once kept
  Stroma drawing at every refresh with nothing moving.
- Fixed: Stroma in a window or headless ended when a monitor turned on its
  side was turned back.

## 0.1.0-beta.21 — 2026-12-23

- **Monitors power off again after a program that kept them on is killed.**
  A video player or a browser that crashed while it held the session awake
  held it until the session ended. What it asked now goes with its window;
  and a window that asked twice keeps the session awake until it has taken
  both back.
- **The AUR package builds on a machine without libheif.** It is needed to
  build and to run Stroma, and the package did not say so.

## 0.1.0-beta.20 — 2026-12-22

- **A floating window dragged onto another monitor goes there.** Dragged
  with Mod it stayed in its room, cut at its monitor's edge, and the
  pointer's picture could stay where the drag began. It now goes to the
  room shown on the monitor under the pointer, held where it was taken.
- **In the overview a floating window lands where it is let go**, on
  another monitor or in its own room, and is seen on the monitor it is
  over while it is dragged.
- **A window's popups stay with it in the overview**, drawn through the
  lens as the window is: they were gone while it was open.

## 0.1.0-beta.19 — 2026-12-22

- **A window's frames, followed for the shell.** A shell can ask Stroma
  to follow a window (`watch-frames`, a game's) and is told once a second
  each of its pictures that reached the screen and the time from an input
  it took to the first picture after it on screen, and each picture it
  made, shown or not (a game with no vsync makes more than the monitor
  shows; MangoHud counts those): Bioma's game session cell draws them.
  Only the shell can ask.
- **The scratchpad's size, in steps.** Mod+Shift+` (`cycle-scratchpad-size`)
  makes the scratchpad a third of the screen, half, two thirds, all of it,
  then a third again; its windows, as wide as it, follow. Hidden, the key
  shows it as it is.
- **Floating windows cast a shadow.** Every floating window, focused or
  not, casts Bioma's floating shadow (24 below, 52 soft; darker on a dark
  theme than on a light one), so it reads as above the tiles. Not a
  fullscreen one, nor the scratchpad's, whose plate casts its own.

## 0.1.0-beta.18 — 2026-12-21

- **A Wine or Proton game keeps its keys when come back to.** A window
  that takes the focus itself (Wine's) and does not take it when told to
  is given X's focus while it holds Stroma's keys: a fullscreen Proton
  game left for another window and come back to took no key until
  something outside set X's focus. A window that asked to start
  minimized is told it is shown, since Stroma minimizes nothing: Wine
  read it as minimized and turned the focus down.
- **A window dropped into a zone that holds no more changes places with
  the one there**, as sending it there does: the middle of center-focus
  or stage ended with two windows, one laid out past the zone's edge and
  never seen again. A window that has no place to give (one that was
  floating, a tissue) stays, and the one there goes where there is room.
- **In the overview a divided room unfolds.** Each zone lays all its
  windows out in a row along the monitor, none scrolled out of sight and
  none cut at the zone's edge, with a bare line between the zones; the
  plate stays the monitor's size, and what unfolds runs on past it, as an
  undivided strip's windows do. The main zone keeps its place, the others
  unfold away from it from their own divider, a zone stacked with the
  main one goes to its free side; a zone whose windows fit stays where it
  is. A window dragged past the plate lands in the zone there. Leaving
  the overview, every window goes back to its place at rest. Windows
  moved in the overview of a zoned room no longer vanish. There the
  direction keys go by where the windows lie: left and right step
  through a vertical zone's windows in their row, and past its end into
  the zone beside; moving a window follows the row the same way.
- **A window sent to another room keeps its width.** A column widened or
  narrowed by hand came back to the default width in the room beside;
  now only a zone that sets its own columns' width gives it a new one.

## 0.1.0-beta.17 — 2026-12-18

- **Alt+Tab, as niri's**: the windows in the order they were last used,
  every room's and monitor's. A quick Alt+Tab goes back to the last
  window with nothing drawn; held, the windows are shown live on the
  shell's glass after 150 ms, Tab and Shift+Tab move the choice and
  letting Alt go focuses it. Alt+` shows only the focused window's
  program. While it is open: Escape leaves, Enter focuses, the arrows,
  Home and End move, A, W and O show every window, the room's or the
  monitor's (S the next of them), the keys of `close-window` and
  `focus-column` work without their modifiers; the pointer chooses, a
  click focuses. A window counts as used once it has kept the focus for
  750 ms or a key has been typed into it. The action is
  `switch-window 1|-1 [app]`; `[switcher]` sets `off`, `debounce-ms`,
  `open-delay-ms`, `max-height` and `max-scale` (niri's defaults) and
  `soften`. Its glass grows from its middle and draws back as a Bioma
  cell's, what is on it coming after and leaving first; while it is
  shown the windows behind it go out of focus, as behind a shell's open
  cell (`soften = 3`, or as far as the shell softens them; 0 leaves them
  sharp). Nested, where Mod is Alt, Mod+Tab stays the overview.
- **Title bars, for those who reach for the mouse first**:
  `[window] title-bars = true` (off by default; a switch on Bioma's
  STROMA page). A window that draws none of its own gets one inside its
  corners, drawn as Bioma's title cell: its program's icon in a dark disc,
  its title, and three round buttons, send to the scratchpad, fullscreen
  and close. A drag on it moves the window (a tiled one as Mod and a drag
  do), a double click maximizes it. A window that says it is working (a
  spinner glyph in front of its title, as Claude Code's) shows Bioma's
  loader beside the icon instead of the glyph. On a fullscreen window it
  comes down from the top edge of the screen when the pointer reaches it,
  over the window, and goes back up when the pointer leaves. Never on one
  that draws its own (GTK 4's header bars). A see-through window is
  frosted under its bar too.

## 0.1.0-beta.16 — 2026-12-17

- **The keyboard's lights follow Caps Lock, Num Lock and Scroll Lock**:
  the keys worked, their lights stayed off. A keyboard plugged in later
  is lit as the others are.
- **In the overview, a file held over a window fills it with the theme's
  primary**, a translucent wash growing from where the pointer stopped to
  the window's outline as the second passes, in place of the lit ring:
  easier to see over what the window shows.

## 0.1.0-beta.15 — 2026-12-17

- **Escape cancels a drag of data**: a file dragged from a window is let
  go with nothing dropped, its program told so. In the overview the first
  Escape lets the drag go and the overview stays.
- **The overview carries a file to its window.** Dragged near a screen's
  edge, a file moves the map's camera as a dragged window does (once it
  has left the edges, so a hot corner does not pan it). Held still over a
  window for a second, it leaves the overview onto that window, the drag
  still going: a lit ring grows from the pointer to the window's outline
  as the second passes.
- **The scroll speed is yours to set**: `[input.mouse] scroll-factor` and
  `[input.touchpad] scroll-factor` (0.1 to 10; 0.5 half as far). A
  high-resolution wheel slowed down loses none of its steps; binds on the
  wheel still take one notch an action.

## 0.1.0-beta.14 — 2026-12-17

- **A program's own ICC profile describes its pixels**
  (`color-management-v1`): a photo in Display P3 or Adobe RGB is shown in
  its colours. Profiles made of a matrix and an sRGB, gamma 2.2 or linear
  curve are taken; others are refused, so the program draws in sRGB
  itself, never shown wrong.
- **Less GPU memory held after a program that animated has gone**: about
  70 MB less (Genoma's memory in small blocks), 7 MB less at rest.
- **Programs learn what each SDR screen can show**: its panel's own
  primaries, from its EDID, are told as the screen's target
  (`color-management-v1`), for a player that maps colours to the screen
  (mpv). What Stroma draws does not change.
- **A tissue is resized by hand as one window**: taken by its outer edge,
  it grows or shrinks with the pointer, its windows in proportion. The
  edge between two of its windows still resizes the one taken.
- **Tabs show their program's icon**, before the title, quieter on the
  tabs not shown. **The strip shows in the overview too**, over its
  window, and a click on a tab there shows that window and leaves onto
  it.
- **The configuration says whether it was read.** Each reading of the
  configuration, at the start and at each change of its files, is told on
  the event stream (`config`): what was wrong, on one line (the file, where
  in it, why), and which files changed; the shell says it (Bioma's OSD, as
  niri's own notice). Without a shell that
  listens, a desktop notification says a configuration that could not be
  read, and the reading that works after it.
- **The keys pressed, shown for a video.** While the shell asks for them
  (`show-keys`), each combination pressed with Super, Ctrl or Alt held, a
  button with them or the wheel's notches, is told to the shell's event
  stream (`combo`), and to no other program's. Plain typing and Shift's
  capitals never are, nor anything while the screen is locked.
- **A sandboxed program asks the socket nothing but the version.** A
  program in a sandbox of its own (Flatpak, Snap, bwrap) that reaches
  Stroma's socket could run a command outside its sandbox through it, or
  end the session; it is refused. And the socket no longer waits on its
  loop for a program that connects and says nothing, or says it slowly.
- **Only the shell restyles the desktop through stroma-scene-v1** (the
  motion's timing, the windows' look, the glass's tint, the softening, the
  tissues' look). Any Genoma program could, for every window.
- **A dialog over a fullscreen window shows over it, as a dialog.** A
  window made fullscreen was the whole screen to Stroma: its dialogs were
  drawn under it, the pointer never reached them and what they drew was
  not shown, so a program's dialog was seen only made fullscreen too, and
  that one was asked two sizes in turn (DaVinci Resolve's, over Resolve
  fullscreen). A fullscreen window's dialogs now go with it, over it, have
  the pointer where they are and are drawn as they change; one asking to be
  fullscreen over its fullscreen window is told no and stays a dialog.
- **A first start writes a configuration**, as niri and Hyprland do: where
  `~/.config/stroma/config.toml` is missing, Stroma writes one, with a few
  settings shown in comments and the rule below. Bioma's install, run
  before Stroma's first start, starts from the same file. A file that is
  there is never touched.
- **A browser's sign-in window floats.** A window a page opens (signing in
  with Google, paying with PayPal) is named by the browser like any other
  window and takes its page's title only once it has shown, so a rule on
  that title never found it. A rule's `floating` and `size` now also take a
  window by a title it is given in its first seconds, while another window
  of its program is open. The configuration a first start writes has the
  rule; a configuration written before, add it:

  ```toml
  [[rule]]
  app-id = "^(zen|zen-browser|firefox|firefox-esr|librewolf|floorp|chromium|chromium-browser|google-chrome|brave-browser|vivaldi-stable|microsoft-edge|app\\.zen_browser\\.zen|org\\.mozilla\\.firefox|io\\.gitlab\\.librewolf-community|org\\.chromium\\.Chromium|com\\.google\\.Chrome|com\\.brave\\.Browser)$"
  title = "(?i)(sign ?in|log ?in|accedi|paypal|authori[sz]e)"
  floating = true
  size = [560, 720]
  ```

## 0.1.0-beta.13 — 2026-12-17

- **A Windows program's dialog under Wine takes the keys and the clicks, and
  stays over its window.** Wine (10 and later) ignored Stroma's request to
  give a dialog the focus while another of its windows was in front, so the
  dialog seemed dead. And a dialog that names no window of its own went under
  the window waiting on it as soon as the pointer crossed that window. Now the
  focus request carries X's time; a window disabled behind its dialog leaves
  the keys there, and the dialog stays over it; a program's request to make
  one of its windows the active one is granted.
- **What a program draws in a part of its window of its own takes the
  pointer there.** Chrome's download bubble, its address bar's suggestions:
  shown, but every hover and click went to the page under them. The pointer
  over a window now reaches the topmost of its surfaces that takes input
  there.
- **An X11 program that draws its own shadow fills its tile.** OnlyOffice
  left an empty margin all around inside its place: the shadow it says it
  draws (`_GTK_FRAME_EXTENTS`) now lies outside the tile, as on GNOME and
  KDE, and the window is its tile exactly when it draws none.
- **X11 games fill a scaled monitor.** At a fractional scale (1.25) X11
  saw each monitor at its size in the old scale, so a full-screen game
  (Rogue Trader under Proton) drew its picture in four fifths of the
  screen, at the top left. X11 is now told the monitors again whenever
  its scale changes, at startup too.

## 0.1.0-beta.12 — 2026-12-16

- **The pointer is there even when its theme is not.** With a cursor theme
  that is not installed, or is broken, nothing was drawn at all: now the
  system's default theme is taken, then Adwaita, and with neither an arrow of
  Stroma's own.

## 0.1.0-beta.11 — 2026-12-16

- **A monitor in HDR or with a colour profile costs the graphics card less.**
  Its colours are converted only where the picture changed, not over the
  whole screen at every frame.
- **A window that changes in one place is drawn again in that place.** A
  counter in a terminal, a cursor that blinks, a spinner in a page: the
  whole window was drawn again for it, and the glass behind it blurred
  again. On our test bench, 24.2% of the graphics card before, 5.7% now. A
  surface of a window that lies whole under an opaque one is not drawn.
- The small movements of the shell on a monitor at rest are drawn together,
  in one frame rather than one each. Windows, the pointer and everything
  moved by hand wait for nothing and keep the monitor's full rate.
- The graphics card's memory held by a monitor's old frames is given back
  when the monitors are powered on again: each time left some of it taken
  until the session ended.
- **One monitor can be switched off, the others staying on**, from Bioma's
  MONITORS page or any program that speaks `wlr-output-management`
  (wlr-randr, kanshi): its windows go to the monitor left, as when it is
  unplugged, and it is listed as off until it is switched on again. The last
  monitor on stays on, and one switched off lights up if the others are
  unplugged. It is for the session: at the next login every monitor is on.
- **Every window sent to a room goes into its tissue there**, not only the
  focused one: those selected with it, and those carried with it by hand or
  in the overview.
- The window left alone by an unbound tissue binds again when it is moved to
  another room with the programs of its `[[tissue]]`.
- A floating window tiled by hand in the room it is in stays where it is let
  go, rather than being put into its tissue.
- Windows bound in a room no monitor shows (from the overview) no longer
  bring that room to the screen.
- A program that records the screen and stops taking frames gets the last
  picture once it takes them again, also when nothing moves on the screen.

### Fixed

- A window that keeps drawing (a page that animates, a video) redraws the
  monitor it is on and no other: every monitor followed it at its full
  rate. A floating window drawn again at the size it has moves nothing.
- The memory Stroma holds no longer grows with every frame a program draws:
  the list of what each had changed was never emptied.

## 0.1.0-beta.10 — 2026-12-16

- **See-through windows cost the graphics card far less.** What moves behind
  one is blurred again where it moved, not over the whole window: with two
  of them side by side over a moving wallpaper the whole screen was drawn
  again at every frame. On our test bench, 7.9% of the graphics card before,
  2.4% now.

## 0.1.0-beta.9 — 2026-12-16

- **Tissues by themselves.** Programs named in a `[[tissue]]` (`name`, and
  `apps`, a list of patterns on the app-id) bind into a tissue when two of
  them or more are in one scrolling room, side by side in the order written:
  as they open, and those already open when the tissue is written.
  Unbound by hand they stay apart until one is closed and opened again.
- The tray behind a tissue's windows is the theme's primary, at the shell's
  tissue opacity: it was nearly the background's colour, lost on the
  wallpaper.
- In the overview the window under the pointer has the focus, whatever room
  it is in: a key that closes it, or does anything else to it, no longer
  goes to a window of the room shown. With `focus-follows-mouse` off the
  focus stays where it is, as before.
- **Recording costs what it should.** Each screen cast of a monitor drew the
  whole desktop again, at the monitor's rate: OBS with the same monitor in
  four scenes had the graphics card draw it five times over, and with enough
  windows open both the recording and the desktop dropped frames. A cast is
  now a copy of the frame the monitor was just sent, and casts of the same
  window or room share one drawing. With an ICC profile the cast stays in
  sRGB, as it was.
- A program that asks for fewer frames than the monitor shows gets as many
  as it asked: 60 a second on a 165 Hz monitor were 55.
- The pointer moves in a monitor's cast over a still desktop too, and the
  last change before the desktop goes still is always cast.
- **A desktop at rest costs the graphics card little.** A monitor's frame was
  drawn whole whenever anything on it moved, all the frosted glass included;
  now only what changed is drawn again.
- The scratchpad's lens stays see-through over a window at full opacity: with
  a frosted cell or organism of the shell behind it too, it showed that
  window's dark ground instead.

## 0.1.0-beta.8 — 2026-12-15

- **ICC profiles.** `icc = "~/.local/share/icc/desk.icc"` in a
  `[[monitor]]`: everything shown on that monitor goes through its profile,
  with the calibration a probe left in it, so colours are the same on two
  different monitors and as a program meant them. It is followed as the
  configuration is saved, and `stroma msg monitors` says the profile's name,
  or why the file is none. It is for SDR: while the monitor is in HDR it is
  not applied. With a profile a fullscreen game is drawn through it, not
  shown straight (direct scanout).
- A picture in Display P3, or another SDR space wider than sRGB, keeps its
  white: it came out dimmer.

## 0.1.0-beta.7 — 2026-12-15

- An X11 program's window no longer stays unseen, its place held and empty
  (Spotify): it did when its first picture reached Stroma before X11 had
  said whose it was.
- A dialog keeps the focus while the pointer moves over the window it
  belongs to; a press there still takes it. DaVinci Resolve's dialogs, which
  close when they lose the focus, were gone as soon as the mouse moved.
- The session locked while the monitors are off wakes on the lock screen. It
  woke on black, with the pointer alone and no way to type the password.

## 0.1.0-beta.6 — 2026-12-15

- Electron and Chromium windows are no longer squeezed to one side, black
  beside them, while they are resized on a monitor at a fractional scale:
  they draw into larger buffers then and show a part of them, and only
  that part is drawn now (the viewport's source).
- A program's main window that says it is not modal is tiled: GTK programs
  that mark every window of theirs so (Hylki) opened floating over the
  others. A dialog floats as before.
- What a program in the scratchpad opens, opens in the scratchpad: its
  dialogs, and a window of its own such as Telegram's picture viewer, even
  when a rule sends that program to a room. Floating windows are laid out
  on the scratchpad, over its windows; sent there before, one was lost
  from sight.
- **Breaking:** there is one scratchpad, not several. Mod+wheel (and the
  rooms' swipe) with it open switches the room behind it, and it stays
  open in front with the focus; its windows are side by side, gone
  through with Mod+Ctrl+Alt+wheel or a horizontal scroll with Mod.
- A window fullscreen in the scratchpad has its rounded corners: square,
  they stuck out of it.
- Two fingers scrolling on a touchpad in the overview move the rooms as
  three do: with the fingers, and to the nearest room when they lift (a
  flick goes to the next). They went a room every few millimetres, several
  at a swipe, and what was left of one scroll counted for the next.
- In the overview the room gone to is always in the middle: the camera
  moved to bring in its window, still on its way there, and stayed moved,
  with the wheel and the keys too. A map moved by hand comes back to the
  middle when another room is gone to.
- A shell started again leaves nothing behind: what it had sent to be drawn
  (fonts, pictures, a few megabytes) stayed in Stroma's memory until the end
  of the session, once for every restart.
- The `stroma-scene.*.sock` socket is gone: left from the first trials of
  the scene protocol, it let any program draw over the desktop.

## 0.1.0-beta.5 — 2026-12-15

- A bind on a key that is not a letter answers by the key's place as well
  as by its symbol, as Bioma's Keybinds page records keys: Mod+` (the
  scratchpad) is the key under Escape on an Italian keyboard, which gives
  `\` there, and in US international, where it is a dead key. A letter is
  still the letter written on the key.

## 0.1.0-beta.4 — 2026-12-15

- A fullscreen X11 game (Proton, Wine) stays fullscreen while another
  room is shown: its window is no longer told it is off its monitor,
  which Wine took for one no longer fullscreen.

## 0.1.0-beta.3 — 2026-12-15

- Screen recorders that take only a GPU buffer work: a whole screen
  captured through wlr-screencopy is offered a dmabuf too, and drawn
  straight into it. `wl-screenrec` (Bioma's RECORD) failed on Stroma
  before.
- The scratchpad from the keyboard: Mod+` shows or hides it, Mod+Ctrl+`
  sends the window into it (the key under Escape), beside the middle
  button's, for a laptop with no mouse.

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
