//! Whether Genoma can draw straight into what a screen shows: a buffer the
//! display engine takes (GBM, its modifiers), drawn into by the renderer and
//! made a framebuffer. No mode is set and nothing is shown: the card is
//! opened beside whoever drives it.
use std::{
    os::fd::{AsFd, BorrowedFd},
    sync::{Arc, Mutex},
};

use drm::{
    Device as _,
    buffer::DrmFourcc,
    control::{Device as _, FbCmd2Flags, property},
};
use genoma_render::{DrawList, Rect, Renderer, cosmic_text::FontSystem, external::Dmabuf};

struct Card(std::fs::File);
impl AsFd for Card {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}
impl drm::Device for Card {}
impl drm::control::Device for Card {}

fn main() {
    let pci = std::env::args().nth(1).unwrap_or("0000:03:00.0".into());
    let want = match std::env::args().nth(2).as_deref() {
        Some("10") => DrmFourcc::Xbgr2101010,
        _ => DrmFourcc::Xrgb8888,
    };
    let (w, h) = (3440u32, 1440u32);
    let card = Card(std::fs::OpenOptions::new().read(true).write(true).open(format!("/dev/dri/by-path/pci-{pci}-card")).expect("card"));
    let _ = card.set_client_capability(drm::ClientCapability::UniversalPlanes, true);
    let _ = card.set_client_capability(drm::ClientCapability::Atomic, true);
    let renderer = Renderer::spawn(Some(pci), Arc::new(Mutex::new(FontSystem::new()))).unwrap();
    let ours: Vec<u64> = renderer.formats().into_iter().filter(|(f, _)| *f == want as u32).map(|(_, m)| m).collect();

    // What the planes show (IN_FORMATS), and what we draw.
    let mut shown: Vec<u64> = Vec::new();
    for p in card.plane_handles().expect("planes") {
        for (prop, value) in card.get_properties(p).expect("props").iter() {
            let info = card.get_property(*prop).unwrap();
            if info.name().to_bytes() != b"IN_FORMATS" {
                continue;
            }
            if let property::Value::Blob(id) = info.value_type().convert_value(*value)
                && let Ok(blob) = card.get_property_blob(id)
            {
                let u = |o: usize| u32::from_ne_bytes(blob[o..o + 4].try_into().unwrap());
                let (count, at, mods, mat) = (u(8) as usize, u(12) as usize, u(16) as usize, u(20) as usize);
                let formats: Vec<u32> = (0..count).map(|i| u(at + i * 4)).collect();
                let Some(which) = formats.iter().position(|f| *f == want as u32) else { continue };
                for i in 0..mods {
                    let o = mat + i * 24;
                    let bits = u64::from_ne_bytes(blob[o..o + 8].try_into().unwrap());
                    let offset = u(o + 8) as usize;
                    let modifier = u64::from_ne_bytes(blob[o + 16..o + 24].try_into().unwrap());
                    if which >= offset && which - offset < 64 && bits >> (which - offset) & 1 == 1 && !shown.contains(&modifier) {
                        shown.push(modifier);
                    }
                }
            }
        }
    }
    let both: Vec<u64> = shown.iter().copied().filter(|m| ours.contains(m)).collect();
    println!("{want}: the planes take {} modifiers, we draw {}, both {}", shown.len(), ours.len(), both.len());

    let gbm = gbm::Device::new(card.0.try_clone().unwrap()).unwrap();
    let bo = gbm
        .create_buffer_object_with_modifiers2::<()>(w, h, want, both.iter().map(|m| gbm::Modifier::from(*m)), gbm::BufferObjectFlags::SCANOUT | gbm::BufferObjectFlags::RENDERING)
        .expect("a buffer both take");
    println!("buffer {}x{} modifier {:?} planes {}", w, h, bo.modifier(), bo.plane_count());
    let mut list = DrawList::default();
    for i in 0..200u32 {
        let mut r: Rect = unsafe { std::mem::zeroed() };
        r.transform = Rect::IDENTITY;
        r.clip = Rect::NO_CLIP;
        r.origin = [(i % 20) as f32 * 170.0, (i / 20) as f32 * 140.0];
        r.size = [150.0, 120.0];
        r.radius = 24.0;
        r.level = 1.0;
        r.arc = Rect::WHOLE;
        r.fill = [0.2, 0.6, 0.4, 0.9];
        list.push_rect(r);
    }
    for k in 0..4 {
        let took = renderer.draw_into(
            Dmabuf {
                fd: bo.fd().unwrap(),
                width: w,
                height: h,
                fourcc: want as u32,
                modifier: bo.modifier().into(),
                stride: bo.stride(),
                offset: bo.offset(0),
            },
            list.clone(),
        );
        println!("drawn into it, GPU done: {took:?}");
        if k == 0 && took.is_err() {
            std::process::exit(1);
        }
    }
    // Read back through the other door: imported again as a picture.
    let from = Dmabuf { fd: bo.fd().unwrap(), width: w, height: h, fourcc: want as u32, modifier: bo.modifier().into(), stride: bo.stride(), offset: bo.offset(0) };
    if want == DrmFourcc::Xrgb8888 {
        let other = Renderer::spawn(std::env::args().nth(1).or(Some("0000:03:00.0".into())), Arc::new(Mutex::new(FontSystem::new()))).unwrap();
        other.bring(7, genoma_render::external::External::Dmabuf(from)).unwrap();
        other.name(9, 7, None);
        let mut l = DrawList::default();
        l.push_image(genoma_render::Image {
            key: 9, pixels: Arc::default(), width: w, height: h, origin: [0.0; 2], size: [w as f32, h as f32], uv: [0.0, 0.0, 1.0, 1.0], radius: 0.0, alpha: 1.0,
            clip: Rect::NO_CLIP, fade: [0.0; 4], transform: Rect::IDENTITY, filter: genoma_render::Image::NO_FILTER, mask: None, blend: genoma_render::Image::OPAQUE,
        });
        let px = other.snapshot(w, h, l).unwrap();
        let at = |x: usize, y: usize| &px[(y * w as usize + x) * 4..][..4];
        println!("read back: inside a rectangle {:?}, between two {:?}", at(75, 60), at(160, 130));
    }
    match card.add_planar_framebuffer(&bo, FbCmd2Flags::MODIFIERS) {
        Ok(fb) => {
            println!("a framebuffer the display engine takes: {fb:?}");
            let _ = card.destroy_framebuffer(fb);
        }
        Err(e) => println!("framebuffer refused: {e}"),
    }
}
