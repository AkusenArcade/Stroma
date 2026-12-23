//! `wlr-gamma-control`: Bioma's night light, gammastep, wlsunset. Nested or
//! headless Stroma has no screen's ramps to set, so it applies them itself:
//! each channel's ramp read as the gain at its top (what a colour
//! temperature and a brightness make), multiplied over the whole frame,
//! the lock screen too, as a monitor would show it. One client at a time;
//! a second is told it failed. Its ramps go when it does.

use std::{io::Read, sync::Arc};

use genoma_render::{DrawList, Image, Rect};
use smithay::reexports::{
    wayland_protocols_wlr::gamma_control::v1::server::{
        zwlr_gamma_control_manager_v1::{self, ZwlrGammaControlManagerV1},
        zwlr_gamma_control_v1::{self, ZwlrGammaControlV1},
    },
    wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, backend::ClientId},
};

use crate::App;

/// Entries in each channel's ramp.
const SIZE: usize = 256;

#[derive(Default)]
pub struct Gamma {
    /// The control in force, and the gains its ramps make.
    holder: Option<ZwlrGammaControlV1>,
    pub gains: Option<[f32; 3]>,
}

pub fn global(dh: &DisplayHandle) {
    dh.create_global::<App, ZwlrGammaControlManagerV1, _>(1, ());
}

/// The gains the ramps make: each channel's last entry. Native-endian u16,
/// red, then green, then blue.
pub fn gains(bytes: &[u8]) -> Option<[f32; 3]> {
    if bytes.len() != SIZE * 3 * 2 {
        return None;
    }
    let top = |c: usize| {
        let i = (c * SIZE + SIZE - 1) * 2;
        u16::from_ne_bytes([bytes[i], bytes[i + 1]]) as f32 / 65535.0
    };
    Some([top(0), top(1), top(2)])
}

impl Gamma {
    /// The colour every pixel is multiplied by, where the ramps change any.
    pub(crate) fn multiplier(&self) -> Option<[u8; 3]> {
        let gains = self.gains?;
        if gains.iter().all(|v| (v - 1.0).abs() < 1.0 / 255.0) {
            return None;
        }
        Some(gains.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8))
    }
}

impl App {
    /// The ramps over a head's frame, if any change it.
    pub fn draw_gamma(&self, list: &mut DrawList, head: usize) {
        let size = self.heads[head].size;
        let Some(px) = self.gamma.multiplier() else { return };
        let key = 0x0047_414d_0000_0000 | (u64::from(px[0]) << 16) | (u64::from(px[1]) << 8) | u64::from(px[2]);
        list.split();
        list.push_image(Image {
            key,
            pixels: Arc::new(vec![px[0], px[1], px[2], 255]),
            width: 1,
            height: 1,
            origin: [0.0, 0.0],
            size: [size.0 as f32, size.1 as f32],
            uv: [0.0, 0.0, 1.0, 1.0],
            radius: 0.0,
            alpha: 1.0,
            clip: Rect::NO_CLIP,
            fade: [0.0; 4],
            transform: Rect::IDENTITY,
            filter: Image::NO_FILTER,
            mask: None,
            // Multiply.
            blend: 1,
        });
    }

    fn gamma_released(&mut self, control: &ZwlrGammaControlV1) {
        if self.gamma.holder.as_ref() == Some(control) {
            self.gamma = Gamma::default();
            self.layers_dirty = true;
            self.backend.redraw();
        }
    }
}

impl GlobalDispatch<ZwlrGammaControlManagerV1, ()> for App {
    fn bind(_: &mut App, _: &DisplayHandle, _: &Client, resource: New<ZwlrGammaControlManagerV1>, _: &(), data: &mut DataInit<'_, App>) {
        data.init(resource, ());
    }
}

impl Dispatch<ZwlrGammaControlManagerV1, ()> for App {
    fn request(app: &mut App, _: &Client, _: &ZwlrGammaControlManagerV1, request: zwlr_gamma_control_manager_v1::Request, _: &(), _: &DisplayHandle, data: &mut DataInit<'_, App>) {
        if let zwlr_gamma_control_manager_v1::Request::GetGammaControl { id, .. } = request {
            let control = data.init(id, ());
            if app.gamma.holder.as_ref().is_some_and(|h| h.is_alive()) {
                control.failed();
                return;
            }
            control.gamma_size(SIZE as u32);
            app.gamma.holder = Some(control);
        }
    }
}

impl Dispatch<ZwlrGammaControlV1, ()> for App {
    fn request(app: &mut App, _: &Client, control: &ZwlrGammaControlV1, request: zwlr_gamma_control_v1::Request, _: &(), _: &DisplayHandle, _: &mut DataInit<'_, App>) {
        match request {
            zwlr_gamma_control_v1::Request::SetGamma { fd } => {
                if app.gamma.holder.as_ref() != Some(control) {
                    return;
                }
                let mut bytes = Vec::with_capacity(SIZE * 6);
                let read = std::fs::File::from(fd).take((SIZE * 6) as u64).read_to_end(&mut bytes);
                match read.ok().and_then(|_| gains(&bytes)) {
                    Some(g) => {
                        app.gamma.gains = Some(g);
                        app.layers_dirty = true;
                        app.backend.redraw();
                    }
                    None => {
                        control.post_error(zwlr_gamma_control_v1::Error::InvalidGamma, "ramps of 256 entries for each channel");
                    }
                }
            }
            zwlr_gamma_control_v1::Request::Destroy => app.gamma_released(control),
            _ => {}
        }
    }

    fn destroyed(app: &mut App, _: ClientId, control: &ZwlrGammaControlV1, _: &()) {
        app.gamma_released(control);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_gains_are_each_ramps_top() {
        let mut bytes = Vec::new();
        for top in [65535u16, 52428, 26214] {
            for i in 0..256u32 {
                bytes.extend_from_slice(&((u32::from(top) * i / 255) as u16).to_ne_bytes());
            }
        }
        let g = super::gains(&bytes).unwrap();
        assert!((g[0] - 1.0).abs() < 1e-4 && (g[1] - 0.8).abs() < 1e-4 && (g[2] - 0.4).abs() < 1e-4, "{g:?}");
        assert_eq!(super::gains(&bytes[..10]), None);
    }
}
