# The prototype: Smithay and Genoma's renderer

*Written when the project was called Protoma (renamed Stroma 2026-11-30). The
prototype's crate and the Genoma branch keep the old name: `protoma-prototype`.
The folder is now `Stroma/`.*

2026-11-25. The question (round 1, 3): can Genoma's renderer draw a Smithay
compositor? **Yes.** Kept as the record of what was tried; not a foundation.

## What it is

- `prototype/`: a nested compositor (Smithay 0.7, `wayland_frontend` and
  `desktop` only; none of its renderers). Its screen is a window; every frame
  is one Genoma scene: background, windows, a cell, a glass pill.
- Genoma's part (about 270 lines: `external.rs`, dmabufs and pixels brought in
  by key, the formats and modifiers sampled, drawing into a dmabuf; an opaque
  picture; an image node that shows an external key) was written on a
  worktree branch and landed in Genoma's main branch on 2026-11-30 (8d95247,
  with tests). The prototype now builds against the Genoma checkout beside
  this repository (`../Genoma`).
- `prototype/src/bin/scanout.rs`: drawing into a buffer a screen can show.

```
cd prototype
cargo build --release
PROTO_SPAWN="alacritty;vkcube --wsi wayland" target/release/protoma-prototype
PROTO_SLOW=6 …       the growth from the cell, slowed
target/release/scanout 0000:03:00.0 [10]
```

## What was seen (RX 9070 XT, headless Umbriel around it, 1280×720 at 60 Hz)

| Question | Answer |
|---|---|
| A client's GPU buffer drawn with no copy | yes: OpenGL (alacritty, mpv), Vulkan (vkcube, Rizoma itself), tiled modifiers |
| Shared-memory clients | yes, copied once a commit (mpv `wlshm`) |
| Windows and cells in one frame | yes: a live window grows from the cell on a spring, its corners rounded, the glass over it blurring what it shows at that moment |
| Main thread | 0.03-0.05 ms a frame (two clients at 60), 0.15 with a shm video |
| Render thread | 0.3-0.5 ms a frame, live blur included |
| The whole process | about 3 % of a core with two clients at 60 |
| At rest | no CPU at all, no frames |
| Memory | 10-17 MB of its own, flat over 15 s of video; GPU 230-260 MB |
| Drawing into a scanout buffer, 3440×1440 | yes on both GPUs (dGPU 0.2 ms, iGPU 3.7 ms), read back right; accepted as a framebuffer (`ADDFB2`) |
| The same at 10 bit (XB30, what HDR needs) | drawn and accepted; its content not read back, nothing shown |

wgpu 30 has the dmabuf import (`texture_from_dmabuf_fd`), one plane only.

## Not answered

- A real screen: page flips, vblank pacing, 165 Hz, VRR, HDR metadata, direct
  scanout, hardware planes and cursor.
- **Explicit sync**: the client's fence is waited for with a blocking poll
  (0.00-0.08 ms seen, but a heavy game would stall the frame), and the buffer's
  own fence is not handed to the display. Smithay has what is needed on its
  side (`drm_syncobj`, blockers); wgpu does not export semaphores: raw Vulkan
  (ash through wgpu-hal) is needed for it. The one hard part left.
- NVIDIA (the laptop's RTX 3060), and two GPUs at once.
- Modifiers with more than one plane (DCC on older AMD, CCS on Intel): left out
  of the feedback, so clients draw uncompressed. Vega is in the laptop.
- Genoma keeps one texture format for the whole process: an HDR screen beside
  an SDR one needs pipelines by format.
- Popups, layer-shell, viewport cropping, buffer transforms, Xwayland, input
  beyond the basics.

## What it says for Protoma

1. The base is **Smithay for the protocols, Genoma for the pixels**. Smithay
   0.7 already has fifo, commit timing, content type, syncobj, pointer
   constraints, relative pointer, presentation time, session lock.
2. HDR does not wait for Smithay's Vulkan renderer: the renderer is ours.
3. The scene protocol with Bioma is the next thing to try, before KMS: it is
   what sets Protoma apart, and it decides how Genoma is cut in two.

## Found on the way

Genoma asks for wlr-layer-shell at start even for a plain `g.window`: its
programs (Rizoma, Sinestesia) do not start where there is none (GNOME).
