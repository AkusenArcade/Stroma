//! `wlr-screencopy`: the screen, or part of it, copied into a client's
//! shared-memory buffer (grim, Genoma's capture, a colour picker). The frame
//! is drawn again as it stands and read back; locked, that is the locked
//! frame, so nothing of the session leaves through a capture. A program
//! asks first (crate::permissions, `capture`): its frame is offered a
//! buffer once it is allowed, and fails when it is not.
//!
//! A whole screen is offered a dmabuf too (version 3): a recorder
//! (wl-screenrec) takes only that, and the frame is drawn straight into it
//! on the GPU, nothing read back. A part of the screen stays in shared
//! memory.

use std::sync::atomic::{AtomicBool, Ordering};

use smithay::{
    reexports::{
        wayland_protocols_wlr::screencopy::v1::server::{
            zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1},
            zwlr_screencopy_manager_v1::{self, ZwlrScreencopyManagerV1},
        },
        wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, protocol::wl_buffer::WlBuffer, protocol::wl_shm},
    },
    backend::allocator::{Buffer, Fourcc},
    wayland::{dmabuf::get_dmabuf, shm::with_buffer_contents_mut},
};

use crate::App;

/// What a frame captures: a rectangle of the screen, physical pixels.
pub struct FrameData {
    rect: [u32; 4],
    /// The pointer drawn in the capture.
    cursor: bool,
    /// The head captured, by its index when asked.
    head: usize,
    /// All of the screen: a dmabuf is offered too.
    whole: bool,
    copied: AtomicBool,
}

pub fn global(dh: &DisplayHandle) {
    dh.create_global::<App, ZwlrScreencopyManagerV1, _>(3, ());
}

impl GlobalDispatch<ZwlrScreencopyManagerV1, ()> for App {
    fn bind(_: &mut App, _: &DisplayHandle, _: &Client, resource: New<ZwlrScreencopyManagerV1>, _: &(), data: &mut DataInit<'_, App>) {
        data.init(resource, ());
    }
}

impl Dispatch<ZwlrScreencopyManagerV1, ()> for App {
    fn request(app: &mut App, client: &Client, _: &ZwlrScreencopyManagerV1, request: zwlr_screencopy_manager_v1::Request, _: &(), _: &DisplayHandle, data: &mut DataInit<'_, App>) {
        let (frame, rect, cursor, output, whole) = match request {
            zwlr_screencopy_manager_v1::Request::CaptureOutput { frame, overlay_cursor, output } => {
                let head = app.head_of_wl_output(&output).unwrap_or(0);
                // The panel's buffer, as it stands: a client turns it by
                // the output's transform (grim does).
                let (w, h) = app.heads[head].told_mode();
                (frame, [0, 0, w, h], overlay_cursor != 0, head, true)
            }
            zwlr_screencopy_manager_v1::Request::CaptureOutputRegion { frame, x, y, width, height, overlay_cursor, output } => {
                let head = app.head_of_wl_output(&output).unwrap_or(0);
                let (w, h) = app.heads[head].told_mode();
                // Asked in logical units, copied in the panel's pixels:
                // scaled, then turned as the panel stands.
                let s = app.heads[head].scale;
                let px = |v: i32| (f64::from(v) * s).round() as f32;
                let (up_w, up_h) = app.heads[head].pixels();
                let m = genoma_render::turn_matrix(app.heads[head].turn(), [up_w as f32, up_h as f32]);
                let at = |p: [f32; 2]| [m[0][0] * p[0] + m[0][1] * p[1] + m[0][3], m[1][0] * p[0] + m[1][1] * p[1] + m[1][3]];
                let (a, b) = (at([px(x), px(y)]), at([px(x + width), px(y + height)]));
                let (x, y) = (a[0].min(b[0]).round() as i32, a[1].min(b[1]).round() as i32);
                let (width, height) = ((a[0] - b[0]).abs().round() as i32, (a[1] - b[1]).abs().round() as i32);
                // Inside the screen, whatever was asked.
                let (x0, y0) = (x.clamp(0, w as i32) as u32, y.clamp(0, h as i32) as u32);
                let (x1, y1) = ((x + width).clamp(0, w as i32) as u32, (y + height).clamp(0, h as i32) as u32);
                (frame, [x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0)], overlay_cursor != 0, head, false)
            }
            _ => return,
        };
        let frame = data.init(frame, FrameData { rect, cursor, head: output, whole, copied: AtomicBool::new(false) });
        if rect[2] == 0 || rect[3] == 0 {
            frame.failed();
            return;
        }
        match app.may(client, stroma_ipc::Power::Capture) {
            crate::permissions::May::Yes => offer(&frame),
            crate::permissions::May::No => frame.failed(),
            crate::permissions::May::Wait(id) => app.hold(id, crate::permissions::Held::Frame(frame)),
        }
    }
}

/// The buffer a frame is to be copied into, told: the capture goes on.
pub fn offer(frame: &ZwlrScreencopyFrameV1) {
    if !frame.is_alive() {
        return;
    }
    let Some(data) = frame.data::<FrameData>() else { return };
    let rect = data.rect;
    frame.buffer(wl_shm::Format::Xrgb8888, rect[2], rect[3], rect[2] * 4);
    if frame.version() >= 3 {
        if data.whole {
            frame.linux_dmabuf(Fourcc::Xrgb8888 as u32, rect[2], rect[3]);
        }
        frame.buffer_done();
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, FrameData> for App {
    fn request(app: &mut App, _: &Client, frame: &ZwlrScreencopyFrameV1, request: zwlr_screencopy_frame_v1::Request, data: &FrameData, _: &DisplayHandle, _: &mut DataInit<'_, App>) {
        let (buffer, damage) = match request {
            zwlr_screencopy_frame_v1::Request::Copy { buffer } => (buffer, false),
            zwlr_screencopy_frame_v1::Request::CopyWithDamage { buffer } => (buffer, true),
            _ => return,
        };
        if data.copied.swap(true, Ordering::SeqCst) {
            frame.post_error(zwlr_screencopy_frame_v1::Error::AlreadyUsed, "this frame was copied already");
            return;
        }
        let copied = if get_dmabuf(&buffer).is_ok() {
            app.draw_screen_into(&buffer, data.head, data.rect, data.whole, data.cursor)
        } else {
            app.copy_screen(&buffer, data.head, data.rect, data.cursor)
        };
        match copied {
            Ok(()) => {
                frame.flags(zwlr_screencopy_frame_v1::Flags::empty());
                if damage {
                    frame.damage(0, 0, data.rect[2], data.rect[3]);
                }
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
                frame.ready((now.as_secs() >> 32) as u32, now.as_secs() as u32, now.subsec_nanos());
            }
            Err(e) => {
                log::warn!("screencopy: {e}");
                frame.failed();
            }
        }
    }
}

impl App {
    /// The screen as it stands now, to be drawn at the size programs are
    /// told, without the monitor's gamma ramps (crate::gamma).
    fn screen_now(&mut self, head: usize, cursor: bool) -> genoma_render::DrawList {
        self.lay_out_windows();
        self.scene.begin_parts();
        let scale = self.heads[head].scale as f32;
        let mut list = self.composed_logical(head, cursor, false).scaled(scale);
        list.turn = self.heads[head].turn();
        self.scene.end_parts();
        list
    }

    /// The whole screen drawn now straight into a client's dmabuf, and
    /// waited for: the client reads it once told the frame is ready.
    fn draw_screen_into(&mut self, buffer: &WlBuffer, head: usize, rect: [u32; 4], whole: bool, cursor: bool) -> Result<(), String> {
        let head = head.min(self.heads.len() - 1);
        let (w, h) = self.heads[head].told_mode();
        let d = get_dmabuf(buffer).map_err(|_| "not a dmabuf")?;
        if !whole {
            return Err("a dmabuf for a part of the screen, offered shared memory only".into());
        }
        if d.width() != w || d.height() != h || rect != [0, 0, w, h] {
            return Err(format!("a {}×{} dmabuf for a {w}×{h} screen", d.width(), d.height()));
        }
        let code = d.format().code;
        if code != Fourcc::Xrgb8888 && code != Fourcc::Argb8888 {
            return Err(format!("a {code:?} dmabuf, not XRGB"));
        }
        let target = crate::backend::tty::external(d)?;
        let list = self.screen_now(head, cursor);
        self.renderer.draw_into(target, list).map(|_| ())
    }

    /// The screen drawn now, its `rect` written into a client's buffer as
    /// XRGB (BGRX bytes).
    fn copy_screen(&mut self, buffer: &WlBuffer, head: usize, rect: [u32; 4], cursor: bool) -> Result<(), String> {
        let head = head.min(self.heads.len() - 1);
        let (w, h) = self.heads[head].told_mode();
        // Asked before the screen changed its mode: it may lie outside it.
        if rect[0] + rect[2] > w || rect[1] + rect[3] > h {
            return Err(format!("{rect:?} of a screen now {w}×{h}"));
        }
        let list = self.screen_now(head, cursor);
        let rgba = self.renderer.snapshot(w, h, list)?;
        with_buffer_contents_mut(buffer, |ptr, len, b| {
            let [rx, ry, rw, rh] = rect;
            if b.format != wl_shm::Format::Xrgb8888 && b.format != wl_shm::Format::Argb8888 {
                return Err(format!("a {:?} buffer, not XRGB", b.format));
            }
            if b.width as u32 != rw || b.height as u32 != rh || (b.stride as u32) < rw * 4 {
                return Err(format!("a {}×{} buffer for a {rw}×{rh} capture", b.width, b.height));
            }
            let end = b.offset as usize + b.stride as usize * rh as usize;
            if end > len {
                return Err("the buffer is shorter than it says".into());
            }
            // SAFETY: the pool is mapped for `len` bytes and the rows written
            // end inside it, as checked above.
            let out = unsafe { std::slice::from_raw_parts_mut(ptr.add(b.offset as usize), end - b.offset as usize) };
            for row in 0..rh as usize {
                let src = ((ry as usize + row) * w as usize + rx as usize) * 4;
                let dst = row * b.stride as usize;
                for col in 0..rw as usize {
                    let p = &rgba[src + col * 4..src + col * 4 + 4];
                    out[dst + col * 4..dst + col * 4 + 4].copy_from_slice(&[p[2], p[1], p[0], 0xff]);
                }
            }
            Ok(())
        })
        .map_err(|e| format!("{e:?}"))?
    }
}
