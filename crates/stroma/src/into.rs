//! STROMA_HEADLESS_INTO: headless frames drawn as a terminal draws them,
//! for what only the terminal shows. Three linear GBM buffers on the
//! renderer's GPU, kept by the renderer as targets and drawn into in turn
//! without waiting (Genoma's `draw_kept`), as the monitor's are; `stroma
//! msg screenshot` reads the last one finished.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use genoma_render::{DrawList, Renderer};
use smithay::backend::allocator::{
    Allocator, Fourcc, Modifier,
    dmabuf::AsDmabuf,
    gbm::{GbmAllocator, GbmBuffer, GbmBufferFlags, GbmDevice},
};

/// The render node of the renderer's GPU, opened.
pub fn allocator(renderer: &Renderer) -> Result<GbmAllocator<std::os::fd::OwnedFd>, String> {
    let pci = renderer.adapter_info().device_pci_bus_id.clone();
    let node = std::fs::read_dir(format!("/sys/bus/pci/devices/{pci}/drm"))
        .map_err(|e| format!("{pci}: {e}"))?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .find(|n| n.starts_with("renderD"))
        .ok_or("no render node")?;
    let fd: std::os::fd::OwnedFd = std::fs::OpenOptions::new().read(true).write(true).open(format!("/dev/dri/{node}")).map_err(|e| e.to_string())?.into();
    Ok(GbmAllocator::new(GbmDevice::new(fd).map_err(|e| e.to_string())?, GbmBufferFlags::RENDERING))
}

/// A linear buffer's pixels as RGBA.
pub fn read(buffer: &mut GbmBuffer, w: u32, h: u32) -> Result<Vec<u8>, String> {
    let stride = buffer.export().map_err(|e| e.to_string())?.strides().next().unwrap_or(w * 4) as usize;
    let bo: &mut smithay::reexports::gbm::BufferObject<()> = buffer;
    bo.map(0, 0, w, h, |m| {
        let b = m.buffer();
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h as usize {
            for px in b[y * stride..y * stride + w as usize * 4].chunks_exact(4) {
                rgba.extend_from_slice(&[px[2], px[1], px[0], 255]);
            }
        }
        rgba
    })
    .map_err(|e| e.to_string())
}

pub struct Into {
    size: (u32, u32),
    /// Whose its buffers are to the renderer.
    pub owner: u32,
    buffers: Vec<(GbmBuffer, u64)>,
    next: usize,
    /// The last buffer finished, plus one (0: none yet).
    last: Arc<AtomicUsize>,
}

impl Into {
    pub fn new(renderer: &Renderer, size: (u32, u32)) -> Result<Into, String> {
        let mut allocator = allocator(renderer)?;
        // STROMA_INTO_SCANOUT: buffers as a monitor's are made, with the
        // renderer's modifiers (tiled, compressed) instead of linear ones;
        // then they cannot be read back for a screenshot.
        let scanout = std::env::var_os("STROMA_INTO_SCANOUT").is_some();
        let modifiers: Vec<Modifier> = if scanout {
            renderer.formats().into_iter().filter(|(c, _)| *c == Fourcc::Xrgb8888 as u32).map(|(_, m)| Modifier::from(m)).collect()
        } else {
            vec![Modifier::Linear]
        };
        let mut buffers = Vec::new();
        // Keys apart from every other head's buffers; its three one owner.
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        static OWNERS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let owner = 0x03_0000 | (OWNERS.fetch_add(1, Ordering::Relaxed) & 0xffff);
        for n in 0..3u64 {
            let buffer = allocator.create_buffer(size.0, size.1, Fourcc::Xrgb8888, &modifiers).map_err(|e| e.to_string())?;
            if n == 0 {
                log::info!("drawing into {:?} buffers", smithay::backend::allocator::Buffer::format(&buffer).modifier);
            }
            let key = (0x5755 << 48) | NEXT.fetch_add(1, Ordering::Relaxed);
            let _ = n;
            renderer.keep_target(key, crate::backend::tty::external(&buffer.export().map_err(|e| e.to_string())?)?, owner)?;
            buffers.push((buffer, key));
        }
        Ok(Into { size, owner, buffers, next: 0, last: Arc::new(AtomicUsize::new(0)) })
    }

    /// `list` into the next buffer; `done` once the GPU has drawn it.
    pub fn draw(&mut self, renderer: &Renderer, list: DrawList, done: impl FnOnce() + Send + 'static) {
        let n = self.next;
        self.next = (n + 1) % self.buffers.len();
        let last = self.last.clone();
        renderer.draw_kept(self.buffers[n].1, list, move |r| {
            if let Err(e) = r {
                log::error!("frame into a buffer: {e}");
            }
            last.store(n + 1, Ordering::Release);
            done();
        });
    }

    /// Its buffers let go by the renderer (the head resized or gone).
    pub fn forget(&self, renderer: &Renderer) {
        for (_, key) in &self.buffers {
            renderer.forget_target(*key);
        }
    }

    /// The last frame finished, as RGBA.
    pub fn last_frame(&mut self) -> Option<Vec<u8>> {
        let n = self.last.load(Ordering::Acquire).checked_sub(1)?;
        let (w, h) = self.size;
        read(&mut self.buffers[n].0, w, h).ok()
    }
}
