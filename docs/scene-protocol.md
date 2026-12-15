# How Bioma's scene reaches Stroma

2026-11-30. Phase 0's experiment (plan.md): Bioma sends Stroma its scene,
not its pixels (questions.md, round 1, question 5), and Stroma draws cells
and windows in one frame. This file says what crosses the boundary, and why.

## What crosses: the draw list, not the node tree

Genoma has two levels a shell could hand over.

- **The node tree** (`genoma_scene::Scene`): nodes, properties, timings,
  layout. Handing it over would let Stroma run Bioma's animations by itself,
  as Core Animation's render server does. But the tree is where Genoma is
  interactive: text fields and their editing, grids fed by Luau data
  sources, drag and drop, scroll, hit-testing, focus. Mirroring it would
  move half of Genoma into the compositor and put a round trip under every
  keystroke.
- **The draw list** (`genoma_render::DrawList`): what one frame of a surface
  paints, already laid out and animated: rectangles with their distance
  fields, paths, images, shaders, texts, particle emitters, blurred groups.
  It is data. Bioma keeps its tree, its Luau, its input, its timing; it
  sends what it would have drawn.

**The draw list crosses.** Everything Bioma does stays where it is, and on
any other compositor it keeps drawing into its surfaces as today: the
protocol is never the only way in (question 2).

What it buys, once Stroma draws the lists in its own frame:

- glass over live windows, blurred from what is under it in the same frame,
  without `ext-background-effect` or a layer rule;
- one render pass and no buffer between Bioma and the screen: Bioma's
  surfaces carry a 1×1 transparent buffer, stretched by the viewporter;
- cells and windows in one frame, so a window can grow from a cell: Bioma
  says where the cell is (the rectangle comes with the list), Stroma
  animates the window from there.

What it does not buy: Bioma's animations still run in Bioma, paced by its
frame callbacks, as now. A Bioma that stalls stalls its own cells, never the
windows.

## The wire

A private Wayland protocol, `stroma-scene-v1`, so a list is tied to its
surface and applied atomically with the surface's commit:

- global `stroma_scene_manager_v1` → `get_scene(wl_surface)` →
  `stroma_scene_v1`;
- `stroma_scene_v1.set_list(fd, size)`: a sealed memfd holding the encoded
  list; double-buffered, applied on `wl_surface.commit`;
- `stroma_scene_v1.resource(key, kind, fd, size)`: a payload too big to send
  each frame (an image's pixels, a distance field, a path's mesh, a shader's
  source, an emitter's births, a font file), sent once per key and
  connection; lists refer to it by key;
- `stroma_scene_v1.forget(key)`.

Texts are sent as what they say (lines, attributes, metrics, width) and
shaped again in Stroma, with the same font files.

## Steps

1. **Codec** in `genoma-render`: a list encoded and decoded, payloads split
   out by key; round-trip tests, sizes measured on Bioma's real lists.
   **Done 2026-11-30** (`genoma_render::wire`, Genoma 20a9f14, five tests:
   the same bytes after a round trip, resources once, texts shaped once,
   errors instead of panics). Measured on his own Bioma configuration,
   isolated in a headless Umbriel, by a probe at Genoma's one draw call
   (removed after):

   | Bioma | Lists a second | A list | To encode | Resources |
   |---|---|---|---|---|
   | at rest (organisms moving) | about 120 | 8–13 KB | 6–8 µs | 3.7 MB at the start, then none |
   | clock cell opening | about 145 | 18 KB | 12 µs | 4 KB |
   | system cell open | about 140 | 24–27 KB | 15–20 µs | 39 KB |

   At 165 Hz on two surfaces that is under 10 MB/s through shared memory
   and a few tenths of a millisecond a second: the boundary costs nothing
   worth measuring against a frame.
2. **Stroma draws a list** from a socket of a test program: one cell over a
   live window, its glass blurring the window, in one frame. **Done
   2026-11-30**: `examples/cell.rs` builds a cell with Genoma (thin fill, lit
   rim, `blur`, a text that changes every second) and sends its list, its
   blur shapes and its place; Stroma (`feed.rs`, both taken out 2026-12-15:
   step 3 does it) lays its windows' frost
   under each shape, as Genoma's own backdrop does, then the list over it.
   Six lists in six seconds were 5 KB in all.

   ![The cell's glass over vkcube, nested](media/step2-glass-over-a-live-window.png)

   Two things learnt. Bioma's glass is the compositor's: its cells sit on
   transparent surfaces and ask for blur by shape (`Prop::Blur`,
   `blur_shapes`, sent today as an `ext-background-effect` region), so the
   lists carry no frost of their own; Stroma makes it from what it draws
   under them. And `DrawList::shifted` takes the offset away (it brings a
   corner to the origin): a list is placed with the offset negated.
3. **The protocol**: Genoma sends lists for its surfaces when the global is
   there; Stroma maps them to layer surfaces and draws them where those are.
   **Done 2026-11-30.** `protocol/stroma-scene-v1.xml` (the resources moved
   to the manager: they are the client's, not a surface's). Genoma
   (`wayland/scene_out.rs`): layer surfaces only, for now; windows and
   popups draw themselves until Stroma draws lists for them too. Stroma:
   `scene.rs` (lists applied on the surface's commit, a decoder a client),
   `layers.rs` (Smithay's layer map: anchors and margins; background and
   bottom under the windows, top and overlay over them; the pointer to
   layer surfaces, the keyboard to one that takes it when pressed).
   Bioma, his own configuration isolated, ran nested on Stroma: wallpaper,
   cells and an opening clock cell all drawn by Stroma from lists, the
   cell's glass frosting the wallpaper and a live vkcube window under it,
   in one frame. Learnt: a pool's memfd must not be sealed against writing
   (Smithay maps pools read-write); lists and resources are read with
   `pread`, so theirs can be.
   Left for phase 1: exclusive zones (windows still pass under a bar that
   reserves space), popups and windows as lists, the client's decoder
   dropped when it disconnects, the surface's scale against the output's.
4. **Bioma on it**, nested: every cell drawn by Stroma; measured against
   Bioma drawing its own surfaces (frame time, memory, CPU). **Done
   2026-11-30.** His Bioma configuration, isolated, on a release Stroma
   maximised in a 1920×1080 headless Umbriel, the discrete GPU; ten
   seconds a phase; CPU is a share of one core, the process with its
   threads. "Lists" is `stroma-scene-v1`; "itself" is `GENOMA_NO_SCENE=1`,
   Bioma drawing its surfaces and Stroma compositing their buffers, which
   has no glass yet (Stroma does not offer `ext-background-effect`). So the
   fair pair is lists without glass (`STROMA_NO_GLASS=1`) against itself.

   | Phase | Lists, glass | Lists, no glass | Itself, no glass |
   |---|---|---|---|
   | at rest (organisms moving) | 7.1 + 0.9 = 8.0 % | 3.3 + 1.4 = **4.7 %** | 2.1 + 3.2 = **5.3 %** |
   | clock cell opening and closing | 11.0 + 2.2 = 13.2 % | 4.9 + 3.4 = **8.3 %** | 2.5 + 6.0 = **8.5 %** |
   | a live window (vkcube) under the cells | 9.4 + 0.9 = 10.3 % | 4.2 + 1.5 = **5.7 %** | 3.2 + 3.3 = **6.5 %** |
   | Stroma's render thread a frame | 1.04–1.65 ms | 0.38–0.61 ms | 0.22–0.34 ms (Bioma draws the rest) |
   | VRAM, Stroma + Bioma | 287 + 194 MB | 146 + 2 MB | 578 + 537 MB |
   | memory (PSS), Stroma + Bioma | 51 + 82 MB | 39 + 82 MB | 24 + 87 MB |

   (Stroma + Bioma CPU; VRAM from the processes' DRM fdinfo, where a buffer
   imported by Stroma from Bioma counts in both, so "itself" is inflated;
   Bioma's 194 MB with glass against 2 MB without is unexplained yet.)

   What it says. **Lists cost no more than pixels**: a little less CPU in
   all, the work moved from Bioma to Stroma. **VRAM drops by hundreds of
   megabytes**: Bioma keeps no swapchains for its full-screen surfaces.
   **The glass is what costs**, 3.5–6 % of a core and about 0.7 ms on the
   GPU a frame, because the frost is made again on every frame in which
   what is under it moved (here the organisms) and its key is found by
   walking the list under it each frame. It is also what Bioma cannot have
   on its own; making it cheap is phase 1's work (the frost kept while what
   is under it holds still, the walk replaced by damage Stroma already
   knows, the blur at a lower resolution as compositors do).

   **Against Umbriel + Bioma** (his question, the same day: was one engine
   for both meant to be the more efficient?). The same isolated Bioma, the
   same phases, straight on the headless Umbriel at 1920×1080 with its glass
   on (Bioma's layer rule); Umbriel's CPU in Stroma's place. The nested
   Stroma's host compositor is not counted, which flatters Stroma a little;
   Bioma on Stroma lacks the workspace and title cells (it does not know
   Stroma yet), still cells.

   | Phase | Umbriel + Bioma (glass) | Stroma + Bioma (glass) | Stroma + Bioma (no glass) |
   |---|---|---|---|
   | at rest | 3.4 + 2.9 = **6.3 %** | 7.1 + 0.9 = 8.0 % | 3.3 + 1.4 = 4.7 % |
   | clock cell cycle | 3.8 + 4.8 = **8.6 %** | 11.0 + 2.2 = 13.2 % | 4.9 + 3.4 = 8.3 % |
   | vkcube under the cells | 3.7 + 2.1 = **5.8 %** | 9.4 + 0.9 = 10.3 % | 4.2 + 1.5 = 5.7 % |
   | VRAM | 333 + 405 = 738 MB | 287 + 194 = **481 MB** | 146 + 2 = 148 MB |
   | memory (PSS) | 65 + 99 = 164 MB | 51 + 82 = **133 MB** | 39 + 82 = 121 MB |

   So, today: **memory, yes** (a third less VRAM, a fifth less RAM, glass
   included); **CPU, not yet**: with glass Stroma spends 1.3–1.8 times what
   Umbriel and Bioma spend together. Without glass it is already level or
   better, so the whole difference is how Stroma makes its frost, and the
   prototype makes it the naive way: every frame it walks the list under
   each glass shape to key the frost, makes the frost again whenever
   anything under it moved (the organisms move all the time), blurs at full
   resolution, and draws the whole screen again for any change. Umbriel
   keeps a cached blur and draws only what changed. Those are the measures
   to take, and they are where the shared engine should come out ahead:
   Stroma knows exactly what changed under a glass shape (both scenes are
   its own) without asking the GPU.

## The glass made cheap (2026-11-30)

**A correction first.** The tables above were taken while vkcube clients
from earlier runs were still running: vkcube does not exit when its
compositor dies, it spins, and the measuring script started it without
keeping its PID. Up to six piled up (load average 18). Every number after
the first run is inflated by an unknown amount. They are kept as written;
the table below replaces them, all taken in one sitting on an idle machine
(load under 1, no client left between runs), the "before" built from the
commits before this work.

What changed, in Genoma (e2e79f2), after reading how Umbriel does it
(UmbrielFX: dual Kawase over the already composed frame, within the damage
grown by the blur's reach; a cached wallpaper blur for its optimized mode):

- **The glass reads the surface as drawn.** A glass is a `live` group with
  no list: the renderer splits the pass before the layer of its image,
  copies its area from the canvas, blurs it, and goes on. Nothing under it is
  drawn twice, and no list is walked to name it: its key is the glass's own
  (the node, or Stroma's surface and shape).
- **Its textures are kept**, grown by 64 px steps (an opening cell does not
  allocate every frame), and its passes are bound once.
- **It is made again only where it must**: when the frame's damage meets
  its area, which the damage then grows to cover, so it never reads its own
  last frost.
- **Damage is up to eight rectangles**, not one around everything. The
  organisms moving in two corners had made almost every frame whole.

Gathering glasses whose areas meet into one blur was tried and measured: no
gain, so it is not there.

CPU, compositor + Bioma, a share of one core; release builds; ten seconds a
phase; his Bioma configuration isolated; 1920×1080 headless Umbriel.

| Phase | Umbriel + Bioma (glass) | Stroma before (glass) | **Stroma now (glass)** | Stroma, no glass | Bioma drawing itself (no glass) |
|---|---|---|---|---|---|
| at rest | **6.3 %** | 9.4 % | **6.6 %** | 3.9 % | 7.4 % |
| clock cell cycle | **8.3 %** | 14.5 % | 11.9 % | 6.8 % | 10.3 % |
| vkcube under the cells | **6.2 %** | 11.8 % | 8.9 % | 5.0 % | 8.5 % |
| Stroma's render thread a frame | — | 1.23–1.80 ms | 0.79–1.37 ms | 0.36–0.61 ms | 0.34–0.48 ms |

So: the glass costs 18–30 % less than it did; at rest Stroma with glass is
level with Umbriel and below Bioma drawing itself without glass; while
things move under the glass it is still about 40 % above Umbriel. Profiled
by timing the render thread (perf cannot open events here): what is left is
wgpu's recording and submission (about 0.45 ms a frame, growing with the
passes: five a glass made again), and a group of Bioma's own (the CPU/RAM
card, 0.16 ms) that Bioma paid for itself before. Next candidates: fewer
passes a glass (a Kawase pair per level, or the blur at a lower resolution
still), and that card's texture kept instead of made each frame.

### VRAM (2026-11-30, the same night)

Stroma's VRAM (the kernel's fdinfo, every 2 s) climbs in steps and holds:
with glass about 310 MB at rest, 433 during the cell cycle, 471 with
vkcube; without glass 253 / 259 / 277. It is not a leak: it settles, and
wgpu's own allocator report says why it is not ours, 22–39 MB allocated in
192 MB reserved, both steady, while the kernel's figure grows. GTT does not
move (33 MB). Bisected: it goes with the blur passes (the glass without
them stays at 267 / 284 / 302); not with bind groups made per frame (the
surface's binding is made once), nor with compression (`RADV_DEBUG=nodcc`
changes nothing). What the driver keeps for that work needs its own tools
(root, `amdgpu_gem_info`), left for later; bounded, and on a 16 GB card.

The first guess, textures made for each glass, was wrong but led to a
better shape anyway (Genoma 4b0843e, see its changelog): **one frost chain a
surface**, textures at its size halved, made once and shared by all its
glasses, each blurring its own region through viewports, read straight
from the canvas without a copy, a level's regions in one pass. CPU after it,
same conditions: **6.4 / 11.1 / 8.0 %** (at rest / cell cycle / vkcube),
against 6.6 / 11.9 / 8.9 before it and Umbriel's 6.3 / 8.3 / 6.2.

### Level with Umbriel (2026-12-01, past midnight)

His word: "vorrei almeno essere al pari di Umbriel prima di proseguire".
Found by timing Stroma's render thread phase by phase and by what each
group of Bioma's is (Genoma 007965c, Stroma this commit):

- **One submission a frame.** Bioma's groups (the CPU/RAM card and its
  effect, the organisms blurred behind an open cell) were each drawn and
  submitted on their own, because the pipelines' buffers were written
  through the queue, all before a submission runs. They are written in the
  encoder now, in order (a staging belt), so the groups go in the frame's
  submission; their textures come from a pool.
- **Frosts gathered.** A glass need wait only for the layers that paint
  into its area: the bar's cells, each its own layer, are frosted at one
  point instead of one each. The main submission fell from 0.77 to 0.45 ms
  a frame during the cell cycle.
- **A changed rectangle draws only the layers that reach it.**
- **A still surface is one picture** (Stroma, layers.rs): a Bioma surface
  whose list has not changed for two frames is drawn once into a texture
  and composited, so a change under its glass redraws one image, not every
  item of the panel. Pixel-identical to drawing it directly.

Measured alternately with Umbriel (the machine in use, load 2–3; two runs
each, averaged; CPU compositor + Bioma):

| Phase | Umbriel + Bioma | **Stroma + Bioma** |
|---|---|---|
| at rest | 7.2 % | **5.9 %** |
| clock cell cycle | 9.1 % | **9.1 %** |
| vkcube under the cells | 6.9 % | **6.8 %** |

Level or better in every phase, and less memory (Stroma 47 MB PSS). Bioma
drawing itself with the new Genoma looks the same as with the old (398
pixels apart, all animated). The glass is still not free; what is left is
wgpu's own cost a submission.
