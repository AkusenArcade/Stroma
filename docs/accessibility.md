# Accessibility

The list round 4 asked for before deciding what goes in v1 and when
(questions.md, 37: "a precise list first, then decide when"). Written
2026-12-11; the days are guesses. **Decided the same day (Akusen): all as
proposed**, the last column being when each is done.

| What | What it is | Where it would be done | Days | When |
|---|---|---|---|---|
| Native zoom | The screen magnified around the pointer | Stroma (crate::zoom) | done | done |
| Reduced motion | No motion where nothing is followed by hand | Stroma has `[timing] speed = 0`; a switch in Bioma for its own and Stroma's, told to programs (`enable-animations`) | 1 | phase 6 |
| Sticky keys | Modifiers pressed one after the other, not together | Stroma, before the binds | 1 | phase 6 |
| Slow and bounce keys | A key held a moment before it counts; a tremor's second press left out | Stroma, with sticky keys | 0.5 | phase 6 |
| Colour filters | For the three kinds of colour blindness; grey; inverted | Genoma's last pass over a screen, as the zoom's is; no direct scanout while on | 1 | phase 6 |
| Pointer found | The pointer grown while it is shaken, or a key held | Stroma, from the theme's drawings | 0.5 | phase 6 |
| The zoom follows the typing | The part shown goes to the text cursor, not only to the pointer | Stroma, from text-input's rectangle | 0.5 | after v1 |
| Mouse keys | The keypad moves and presses the pointer | Stroma | 0.5 | after v1 |
| Dwell click | The pointer held still clicks | Stroma | 0.5 | after v1 |
| The bell seen | A flash of the screen or window for a sound | Stroma, `xdg-system-bell` | 0.5 | after v1 |
| Screen reader's keys | Orca's own keys over any program (`org.freedesktop.a11y.KeyboardMonitor`, as Mutter and niri) | Stroma | 1 | v1 |
| Bioma read aloud | Every cell's content and control told to Orca (AT-SPI, through AccessKit) | Genoma, for Bioma and the apps alike | 10 | after v1 |
| Text larger everywhere | The programs' text scale, with Bioma's | Bioma's Appearance (`text-scaling-factor`) | 0.5 | v1 |
| On-screen keyboard | | not for now (round 4) | | no |
