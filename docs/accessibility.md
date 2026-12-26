# Accessibility

The list round 4 asked for before deciding what goes in v1 and when
(questions.md, 37: "a precise list first, then decide when"). Written
2026-12-11; the days are guesses. **Decided the same day (Akusen): all as
proposed**, the last column being when each is done.

| What | What it is | Where it would be done | Days | When |
|---|---|---|---|---|
| Native zoom | The screen magnified around the pointer | Stroma (crate::zoom) | done | done |
| Reduced motion | No motion where nothing is followed by hand | Stroma's `[accessibility] reduced-motion` (over `[timing]` and the shell's timing; X11 programs told); a switch in Bioma for its own, Stroma's and the programs' (`enable-animations`) | 1 | done |
| Sticky keys | Modifiers pressed one after the other, not together | Stroma, before the binds (crate::access): `sticky-keys`; which are kept is in the event stream's `keyboard` | 1 | done |
| Slow and bounce keys | A key held a moment before it counts; a tremor's second press left out | Stroma, with sticky keys: `slow-keys`, `bounce-keys`, milliseconds | 0.5 | done |
| Colour filters | For the three kinds of colour blindness; grey; inverted | Genoma's last pass over a screen (`DrawList::recolour`), after the zoom's: `colour-filter`; no direct scanout while on, the pointer drawn with the frame; casts and screenshots as they are | 1 | done |
| Pointer lit | A disc under the pointer and a wave at each press, for who watches the screen | Stroma (crate::halo): the action `toggle-pointer-halo`, told as `pointer-halo` | 0.1 | done |
| Pointer found | The pointer grown while it is shaken, or a key held | Stroma (crate::found), from the theme's drawings: `find-pointer`, on unless said otherwise, and the action `find-pointer` | 0.5 | done |
| The zoom follows the typing | The part shown goes to the text cursor, not only to the pointer | Stroma, from text-input's rectangle | 0.5 | after v1 |
| Mouse keys | The keypad moves and presses the pointer | Stroma | 0.5 | after v1 |
| Dwell click | The pointer held still clicks | Stroma | 0.5 | after v1 |
| The bell seen | A flash of the screen or window for a sound | Stroma, `xdg-system-bell` | 0.5 | after v1 |
| Screen reader's keys | Orca's own keys over any program (`org.freedesktop.a11y.KeyboardMonitor`, as Mutter and niri) | Stroma | 1 | v1 |
| Bioma read aloud | Every cell's content and control told to Orca (AT-SPI, through AccessKit) | Genoma, for Bioma and the apps alike | 10 | after v1 |
| Text larger everywhere | The programs' text scale, with Bioma's | Bioma's Appearance (`text-scaling-factor`) | 0.5 | v1 |
| On-screen keyboard | | not for now (round 4) | | no |
