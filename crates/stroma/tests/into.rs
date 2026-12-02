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
        let renderer = Renderer::spawn(pci, fonts.clone()).ok()?;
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
