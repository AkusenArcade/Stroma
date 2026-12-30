//! Drawing into a monitor's buffer, as `stroma --tty` does (Genoma's
//! `draw_into` on a GBM buffer), checked without a monitor: the buffer is
//! made on the render node of `STROMA_GPU` (or the first one), drawn into,
//! and its pixels read back. Skipped where no GPU can be opened.
//!
//! The terminal is the one place the frames are drawn this way: nested and
//! headless Stroma draw into surfaces of the renderer's own.

use std::{
    os::fd::OwnedFd,
    sync::{Arc, Mutex},
};

use genoma_render::{DrawList, Image, Rect, Renderer, external};
use genoma_scene::{Kind, Role, Scene, Value, schema::Prop};
use smithay::backend::allocator::{
    Allocator, Fourcc, Modifier,
    dmabuf::{AsDmabuf, Dmabuf},
    gbm::{GbmAllocator, GbmBuffer, GbmBufferFlags, GbmDevice},
};

const W: u32 = 64;
const H: u32 = 64;

/// The render node of the GPU the renderer draws on.
fn node(pci: Option<&str>) -> Option<std::path::PathBuf> {
    let dir = match pci {
        Some(p) => std::path::PathBuf::from(format!("/sys/bus/pci/devices/{p}/drm")),
        None => return std::fs::read_dir("/dev/dri").ok()?.flatten().map(|e| e.path()).find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("renderD"))),
    };
    std::fs::read_dir(dir).ok()?.flatten().find_map(|e| {
        let n = e.file_name().to_string_lossy().into_owned();
        n.starts_with("renderD").then(|| std::path::PathBuf::from("/dev/dri").join(n))
    })
}

struct Into {
    renderer: Renderer,
    fonts: genoma_render::Fonts,
    allocator: GbmAllocator<OwnedFd>,
}

impl Into {
    fn open() -> Option<Into> {
        let pci = std::env::var("STROMA_GPU").ok();
        let path = node(pci.as_deref())?;
        let fd: OwnedFd = std::fs::OpenOptions::new().read(true).write(true).open(&path).ok()?.into();
        let gbm = GbmDevice::new(fd).ok()?;
        let fonts: genoma_render::Fonts = Arc::new(Mutex::new(genoma_render::cosmic_text::FontSystem::new()));
        // One at a time: the Vulkan loader crashed when the tests, side by
        // side, each made its instance at the same moment.
        static STARTING: Mutex<()> = Mutex::new(());
        let starting = STARTING.lock().unwrap_or_else(|e| e.into_inner());
        let renderer = Renderer::spawn(pci, fonts.clone()).ok()?;
        drop(starting);
        Some(Into { renderer, fonts, allocator: GbmAllocator::new(gbm, GbmBufferFlags::RENDERING) })
    }

    /// `list` drawn into a fresh buffer; its pixels as BGRA rows.
    fn draw(&mut self, list: DrawList) -> Vec<u8> {
        let mut buffer: GbmBuffer = self.allocator.create_buffer(W, H, Fourcc::Xrgb8888, &[Modifier::Linear]).expect("a linear buffer");
        let dmabuf: Dmabuf = buffer.export().expect("exported");
        let fd: OwnedFd = dmabuf.handles().next().expect("a plane").try_clone_to_owned().unwrap();
        let into = external::Dmabuf {
            fd,
            width: W,
            height: H,
            fourcc: Fourcc::Xrgb8888 as u32,
            modifier: Modifier::Linear.into(),
            stride: dmabuf.strides().next().unwrap(),
            offset: dmabuf.offsets().next().unwrap(),
        };
        self.renderer.draw_into(into, list).expect("drawn");
        let stride = dmabuf.strides().next().unwrap() as usize;
        let bo: &mut smithay::reexports::gbm::BufferObject<()> = &mut buffer;
        bo.map(0, 0, W, H, |m| {
            let b = m.buffer();
            (0..H as usize).flat_map(|y| b[y * stride..y * stride + W as usize * 4].to_vec()).collect()
        })
        .expect("mapped")
    }

    /// A list with a red square filling the buffer, as a shell's cell is.
    fn red(&self) -> DrawList {
        let mut scene = Scene::new(self.fonts.clone());
        let root = scene.root();
        let card = scene.create(Kind::Capsule, Role::None);
        scene.append(root, card);
        scene.set(card, Prop::Width, Value::Number(W as f32), None).unwrap();
        scene.set(card, Prop::Height, Value::Number(H as f32), None).unwrap();
        scene.set(card, Prop::Fill, Value::Color([1.0, 0.0, 0.0, 1.0]), None).unwrap();
        scene.set(card, Prop::Radius, Value::Number(0.0), None).unwrap();
        scene.layout(Some(W as f32), Some(H as f32));
        scene.draw_list(1.0)
    }
}

fn blue(key: u64, pixels: Option<Arc<Vec<u8>>>) -> Image {
    Image {
        key,
        pixels: pixels.unwrap_or_default(),
        width: 1,
        height: 1,
        origin: [16.0, 16.0],
        size: [32.0, 32.0],
        uv: [0.0, 0.0, 1.0, 1.0],
        radius: 0.0,
        alpha: 1.0,
        clip: Rect::NO_CLIP,
        fade: [0.0; 4],
        transform: Rect::IDENTITY,
        filter: Image::NO_FILTER,
        mask: None,
        blend: 0,
    }
}

fn at(px: &[u8], x: u32, y: u32) -> [u8; 4] {
    let i = ((y * W + x) * 4) as usize;
    [px[i], px[i + 1], px[i + 2], px[i + 3]]
}

/// The pointer: a picture after the shell's cell, in a layer of its own,
/// is drawn over it (on his terminal it was drawn under Bioma's cells).
#[test]
fn a_picture_split_after_a_cell_is_over_it() {
    let Some(mut t) = Into::open() else {
        eprintln!("no GPU: skipped");
        return;
    };
    let mut list = t.red();
    list.split();
    // RGBA, straight: blue.
    list.push_image(blue(0x5157_0001, Some(Arc::new(vec![0, 0, 255, 255]))));
    let px = t.draw(list);
    let (edge, middle) = (at(&px, 4, 4), at(&px, 32, 32));
    assert!(edge[2] > 200 && edge[0] < 50, "the cell, red, at the edge: {edge:?} (BGRA)");
    assert!(middle[0] > 200 && middle[2] < 50, "the picture, blue, over it: {middle:?} (BGRA)");
}

/// The same drawn twice: what one frame drew does not stay for the next.
#[test]
fn frames_drawn_one_after_another_are_the_same() {
    let Some(mut t) = Into::open() else {
        eprintln!("no GPU: skipped");
        return;
    };
    let mut frames = Vec::new();
    for _ in 0..3 {
        let mut list = t.red();
        list.split();
        list.push_image(blue(0x5157_0002, Some(Arc::new(vec![0, 0, 255, 255]))));
        frames.push(t.draw(list));
    }
    for f in &frames {
        assert!(at(f, 32, 32)[0] > 200, "blue in the middle of every frame: {:?}", at(f, 32, 32));
    }
}

/// Frosted glass: on a terminal it was never made (`draw_into` drew with no
/// canvas to read), and every glass of Bioma's, with what only it showed,
/// was missing. Half red, half blue under a glass: mixed in the middle.
#[test]
fn a_glass_frosts_what_is_under_it() {
    let Some(mut t) = Into::open() else {
        eprintln!("no GPU: skipped");
        return;
    };
    let mut list = DrawList::default();
    let half = |key: u64, rgba: [u8; 4], x: f32| Image { key, origin: [x, 0.0], size: [32.0, 64.0], ..blue(key, Some(Arc::new(rgba.to_vec()))) };
    list.push_image(half(0x5157_0011, [255, 0, 0, 255], 0.0));
    list.push_image(half(0x5157_0012, [0, 0, 255, 255], 32.0));
    let key = 1 << 63 | 0x5157;
    list.groups.push(genoma_render::Group { key, list: DrawList::default(), bounds: [0.0, 0.0, 64.0, 64.0], sigma: 6.0, passes: Vec::new(), live: true });
    list.split();
    list.push_image(Image { key, origin: [8.0, 8.0], size: [48.0, 48.0], uv: [0.125, 0.125, 0.875, 0.875], ..blue(key, None) });
    let px = t.draw(list);
    let middle = at(&px, 32, 32);
    assert!(middle[0] > 60 && middle[2] > 60, "red and blue mixed under the glass: {middle:?} (BGRA)");
    assert_eq!(at(&px, 2, 2)[2], 255, "outside the glass, red as drawn");
}

/// A monitor's buffer kept by the renderer and drawn into without waiting
/// (`draw_kept`): told when done, and drawn again with the next frame.
#[test]
fn a_kept_buffer_is_drawn_into_frame_after_frame() {
    let Some(mut t) = Into::open() else {
        eprintln!("no GPU: skipped");
        return;
    };
    let mut buffer: GbmBuffer = t.allocator.create_buffer(W, H, Fourcc::Xrgb8888, &[Modifier::Linear]).expect("a linear buffer");
    let dmabuf: Dmabuf = buffer.export().expect("exported");
    let into = external::Dmabuf {
        fd: dmabuf.handles().next().unwrap().try_clone_to_owned().unwrap(),
        width: W,
        height: H,
        fourcc: Fourcc::Xrgb8888 as u32,
        modifier: Modifier::Linear.into(),
        stride: dmabuf.strides().next().unwrap(),
        offset: dmabuf.offsets().next().unwrap(),
    };
    let key = 0x5157_00aa;
    t.renderer.keep_target(key, into, 1).expect("kept");
    let stride = dmabuf.strides().next().unwrap() as usize;
    let mut middle = |t: &mut Into, rgba: [u8; 4]| -> [u8; 4] {
        let mut list = t.red();
        list.split();
        list.push_image(blue(0x5157_00ab ^ u64::from(rgba[1]), Some(Arc::new(rgba.to_vec()))));
        let (tx, rx) = std::sync::mpsc::channel();
        t.renderer.draw_kept(key, list, move |r| {
            let _ = tx.send(r);
        });
        rx.recv_timeout(std::time::Duration::from_secs(5)).expect("told").expect("drawn");
        let bo: &mut smithay::reexports::gbm::BufferObject<()> = &mut buffer;
        bo.map(0, 0, W, H, |m| {
            let i = 32 * stride + 32 * 4;
            let b = m.buffer();
            [b[i], b[i + 1], b[i + 2], b[i + 3]]
        })
        .expect("mapped")
    };
    let first = middle(&mut t, [0, 0, 255, 255]);
    assert!(first[0] > 200 && first[1] < 50, "blue: {first:?} (BGRA)");
    let second = middle(&mut t, [0, 255, 0, 255]);
    assert!(second[1] > 200 && second[0] < 50, "then green, in the same buffer: {second:?} (BGRA)");
    t.renderer.forget_target(key);
}

/// Drawn into a kept buffer with a fence (`draw_kept_fenced`): told at once
/// with a sync_file, not once the GPU is done; waiting on the sync_file, as
/// a monitor's flip does, the picture is there.
#[test]
fn a_fenced_frame_is_there_once_its_fence_is_signalled() {
    let Some(mut t) = Into::open() else {
        eprintln!("no GPU: skipped");
        return;
    };
    let mut buffer: GbmBuffer = t.allocator.create_buffer(W, H, Fourcc::Xrgb8888, &[Modifier::Linear]).expect("a linear buffer");
    let dmabuf: Dmabuf = buffer.export().expect("exported");
    let into = external::Dmabuf {
        fd: dmabuf.handles().next().unwrap().try_clone_to_owned().unwrap(),
        width: W,
        height: H,
        fourcc: Fourcc::Xrgb8888 as u32,
        modifier: Modifier::Linear.into(),
        stride: dmabuf.strides().next().unwrap(),
        offset: dmabuf.offsets().next().unwrap(),
    };
    let key = 0x5157_00ac;
    t.renderer.keep_target(key, into, 1).expect("kept");
    let stride = dmabuf.strides().next().unwrap() as usize;
    let mut fenced = 0;
    for (n, rgba) in [[0, 0, 255, 255], [0, 255, 0, 255], [0, 0, 255, 255]].into_iter().enumerate() {
        let mut list = t.red();
        list.split();
        list.push_image(blue(0x5157_00ad + n as u64, Some(Arc::new(rgba.to_vec()))));
        let (tx, rx) = std::sync::mpsc::channel();
        t.renderer.draw_kept_fenced(key, list, move |r| {
            let _ = tx.send(r);
        });
        let fence = rx.recv_timeout(std::time::Duration::from_secs(5)).expect("told").expect("drawn");
        if let Some(fd) = fence {
            fenced += 1;
            let mut p = [rustix::event::PollFd::new(&fd, rustix::event::PollFlags::IN)];
            let ready = rustix::event::poll(&mut p, Some(&rustix::time::Timespec { tv_sec: 5, tv_nsec: 0 })).expect("polled");
            assert_eq!(ready, 1, "the fence never signalled");
        }
        let bo: &mut smithay::reexports::gbm::BufferObject<()> = &mut buffer;
        let px = bo
            .map(0, 0, W, H, |m| {
                let i = 32 * stride + 32 * 4;
                let b = m.buffer();
                [b[i], b[i + 1], b[i + 2], b[i + 3]]
            })
            .expect("mapped");
        let (want, other) = if rgba[1] == 255 { (1, 0) } else { (0, 1) };
        assert!(px[want] > 200 && px[other] < 50, "frame {n}: {px:?} (BGRA) for {rgba:?}");
    }
    // A GPU with VK_KHR_external_semaphore_fd gives a fence for each.
    eprintln!("{fenced} of 3 frames fenced");
    t.renderer.forget_target(key);
}

/// A buffer of the renderer's keeping, and its pixels once told it is done.
struct Kept {
    buffer: GbmBuffer,
    key: u64,
}

impl Kept {
    fn new(t: &mut Into, key: u64, owner: u32) -> Kept {
        let buffer: GbmBuffer = t.allocator.create_buffer(W, H, Fourcc::Xrgb8888, &[Modifier::Linear]).expect("a linear buffer");
        let dmabuf: Dmabuf = buffer.export().expect("exported");
        let into = external::Dmabuf {
            fd: dmabuf.handles().next().unwrap().try_clone_to_owned().unwrap(),
            width: W,
            height: H,
            fourcc: Fourcc::Xrgb8888 as u32,
            modifier: Modifier::Linear.into(),
            stride: dmabuf.strides().next().unwrap(),
            offset: dmabuf.offsets().next().unwrap(),
        };
        t.renderer.keep_target(key, into, owner).expect("kept");
        Kept { buffer, key }
    }

    fn drawn(&mut self, t: &Into, list: DrawList) -> Vec<u8> {
        let (tx, rx) = std::sync::mpsc::channel();
        t.renderer.draw_kept(self.key, list, move |r| {
            let _ = tx.send(r);
        });
        rx.recv_timeout(std::time::Duration::from_secs(5)).expect("told").expect("drawn");
        self.pixels()
    }

    /// `copy_kept` from these owners: its pixels, and whether it copied.
    fn copied(&mut self, t: &Into, from: &[u32], list: DrawList) -> (Vec<u8>, bool) {
        let (tx, rx) = std::sync::mpsc::channel();
        t.renderer.copy_kept(self.key, from.to_vec(), list, false, move |r| {
            let _ = tx.send(r);
        });
        let (_, copied) = rx.recv_timeout(std::time::Duration::from_secs(5)).expect("told").expect("copied or drawn");
        (self.pixels(), copied)
    }

    fn pixels(&mut self) -> Vec<u8> {
        let stride = self.buffer.export().unwrap().strides().next().unwrap() as usize;
        let bo: &mut smithay::reexports::gbm::BufferObject<()> = &mut self.buffer;
        bo.map(0, 0, W, H, |m| {
            let b = m.buffer();
            (0..H as usize).flat_map(|y| b[y * stride..y * stride + W as usize * 4].to_vec()).collect()
        })
        .expect("mapped")
    }
}

/// A monitor's profile far from sRGB: its primaries, a gamma of 1.1.
fn profile() -> Arc<genoma_render::Profile> {
    let fixed = |v: f64| ((v * 65536.0).round() as i32).to_be_bytes();
    let mut tags: Vec<([u8; 4], Vec<u8>)> = Vec::new();
    for (tag, xyz) in [(b"rXYZ", [0.4361, 0.2225, 0.0139]), (b"gXYZ", [0.3851, 0.7169, 0.0971]), (b"bXYZ", [0.1431, 0.0606, 0.7139]), (b"wtpt", [0.9642, 1.0, 0.8249])] {
        let mut t = b"XYZ \0\0\0\0".to_vec();
        xyz.iter().for_each(|v| t.extend(fixed(*v)));
        tags.push((*tag, t));
    }
    for tag in [b"rTRC", b"gTRC", b"bTRC"] {
        tags.push((*tag, b"curv\0\0\0\0\0\0\0\x01\x01\x19\0\0".to_vec()));
    }
    let mut out = vec![0u8; 128];
    out[8..10].copy_from_slice(&[2, 0x40]);
    out[12..24].copy_from_slice(b"mntrRGB XYZ ");
    out[36..40].copy_from_slice(b"acsp");
    out[68..80].copy_from_slice(&[fixed(0.9642), fixed(1.0), fixed(0.8249)].concat());
    out.extend((tags.len() as u32).to_be_bytes());
    let mut at = 132 + tags.len() * 12;
    for (tag, t) in &tags {
        out.extend(tag);
        out.extend((at as u32).to_be_bytes());
        out.extend((t.len() as u32).to_be_bytes());
        at += t.len();
    }
    tags.iter().for_each(|(_, t)| out.extend(t));
    let len = out.len() as u32;
    out[..4].copy_from_slice(&len.to_be_bytes());
    Arc::new(genoma_render::Profile::read(&out).expect("a profile"))
}

/// The furthest two pictures are from each other, a channel (BGR).
fn apart(a: &[u8], b: &[u8]) -> u8 {
    a.chunks_exact(4).zip(b.chunks_exact(4)).flat_map(|(a, b)| (0..3).map(|c| a[c].abs_diff(b[c])).collect::<Vec<_>>()).max().unwrap()
}

/// A cast's frame copied from its screen's (`copy_kept`) is the picture it
/// would have drawn: of an SDR screen, and of one with an ICC profile,
/// whose own buffer is in the panel's colours; zoomed, its part of it with
/// the pointer above. From a screen in HDR, or one never drawn, it is
/// drawn, not copied.
#[test]
fn a_casts_frame_copied_from_the_screens_is_what_it_would_draw() {
    let Some(mut t) = Into::open() else {
        eprintln!("no GPU: skipped");
        return;
    };
    const SCREEN: u32 = 0x01_0000;
    const CAST: u32 = 0x02_0001;
    const OTHER: u32 = 0x02_0002;
    let mut screen = Kept::new(&mut t, 0x5157_0c01, SCREEN);
    let mut cast = Kept::new(&mut t, 0x5157_0c02, CAST);
    let mut other = Kept::new(&mut t, 0x5157_0c03, OTHER);
    let shown = |t: &Into, rgb: [u8; 3]| {
        let mut list = t.red();
        list.split();
        let key = 0x5157_0000_0000 | u64::from(rgb[0]) << 16 | u64::from(rgb[1]) << 8 | u64::from(rgb[2]);
        list.push_image(blue(key, Some(Arc::new(vec![rgb[0], rgb[1], rgb[2], 255]))));
        list
    };
    // Never drawn: nothing to copy.
    let (px, copied) = cast.copied(&t, &[SCREEN], shown(&t, [200, 120, 60]));
    assert!(!copied, "copied from a screen never drawn");
    assert_eq!(at(&px, 32, 32)[..3], [60, 120, 200], "drawn instead");
    // An SDR screen: the same picture. What the list says is not drawn
    // (another colour), so it was the screen's.
    let on_screen = screen.drawn(&t, shown(&t, [10, 200, 90]));
    let (px, copied) = cast.copied(&t, &[SCREEN], shown(&t, [200, 120, 60]));
    assert!(copied, "not copied from the screen");
    assert_eq!(apart(&px, &on_screen), 0, "not the screen's picture");
    // With a profile: the screen's buffer is in the panel's colours, its
    // cast in sRGB, as one drawn for itself.
    let plain = other.drawn(&t, shown(&t, [200, 120, 60]));
    t.renderer.encode(SCREEN, genoma_render::Encoding::Profile { profile: profile(), srgb: false });
    let on_screen = screen.drawn(&t, shown(&t, [200, 120, 60]));
    assert!(apart(&on_screen, &plain) > 20, "the profile changes nothing: no test of it");
    let (px, copied) = cast.copied(&t, &[SCREEN], shown(&t, [200, 120, 60]));
    assert!(copied, "not copied from a screen with a profile");
    assert!(apart(&px, &plain) <= 1, "{} from sRGB, {:?} for {:?}", apart(&px, &plain), at(&px, 32, 32), at(&plain, 32, 32));
    // Its middle half zoomed, the pointer (green) above it.
    let mut zoomed = shown(&t, [200, 120, 60]);
    zoomed.part = Some([0.25, 0.25, 0.75, 0.75]);
    let mut pointer = blue(0x5157_0c10, Some(Arc::new(vec![0, 255, 0, 255])));
    (pointer.origin, pointer.size) = ([40.0, 40.0], [8.0, 8.0]);
    zoomed.above = vec![pointer];
    let drawn = other.drawn(&t, zoomed.clone());
    let (px, copied) = cast.copied(&t, &[SCREEN], zoomed);
    assert!(copied, "not copied zoomed");
    assert_eq!(at(&px, 44, 44)[..3], [0, 255, 0], "the pointer over it");
    assert_eq!(at(&px, 4, 4)[..3], [60, 120, 200], "its part, grown to the edge");
    assert!(apart(&px, &drawn) <= 1, "zoomed, {} from one drawn", apart(&px, &drawn));
    // Its ramps over it (a night light): on the screen, not in the cast.
    let mut night = shown(&t, [200, 120, 60]);
    night.part = Some([0.0, 0.0, 1.0, 1.0]);
    let mut ramps = blue(0x5157_0c11, Some(Arc::new(vec![255, 128, 64, 255])));
    (ramps.origin, ramps.size, ramps.blend) = ([0.0, 0.0], [W as f32, H as f32], 1);
    night.above = vec![ramps];
    t.renderer.encode(SCREEN, genoma_render::Encoding::Sdr);
    let on_screen = screen.drawn(&t, night);
    let seen = at(&on_screen, 32, 32);
    assert!([15, 60, 200].iter().zip(seen).all(|(a, b)| b.abs_diff(*a) <= 2), "warmed on the screen: {seen:?}");
    let (px, copied) = cast.copied(&t, &[SCREEN], shown(&t, [200, 120, 60]));
    assert!(copied && apart(&px, &plain) <= 1, "the cast as it was: {:?}", at(&px, 32, 32));
    // In HDR the screen's canvas is no SDR picture: the next owner's that
    // has one is copied, and with none it is drawn.
    t.renderer.encode(SCREEN, genoma_render::Encoding::Pq { sdr_white: 203.0, srgb: false });
    screen.drawn(&t, shown(&t, [200, 120, 60]));
    let (px, copied) = cast.copied(&t, &[SCREEN], shown(&t, [200, 120, 60]));
    assert!(!copied && apart(&px, &plain) == 0, "drawn for a screen in HDR");
    let (px, copied) = other.copied(&t, &[SCREEN, CAST], shown(&t, [1, 2, 3]));
    assert!(copied && apart(&px, &plain) == 0, "the second cast copied from the first");
}
