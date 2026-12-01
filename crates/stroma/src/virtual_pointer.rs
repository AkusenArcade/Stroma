//! `wlr-virtual-pointer`: a pointer driven by a program (lan-mouse bringing
//! the pointer over from another machine, a remote desktop). Its motion,
//! buttons and wheel go in as a device's would, through the same path as
//! the backend's input, recordings included.

use smithay::reexports::{
    wayland_protocols_wlr::virtual_pointer::v1::server::{
        zwlr_virtual_pointer_manager_v1::{self, ZwlrVirtualPointerManagerV1},
        zwlr_virtual_pointer_v1::{self, ZwlrVirtualPointerV1},
    },
    wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, WEnum, protocol::wl_pointer},
};
use stroma_ipc::Input;

use crate::App;

pub fn global(dh: &DisplayHandle) {
    dh.create_global::<App, ZwlrVirtualPointerManagerV1, _>(2, ());
}

impl GlobalDispatch<ZwlrVirtualPointerManagerV1, ()> for App {
    fn bind(_: &mut App, _: &DisplayHandle, _: &Client, resource: New<ZwlrVirtualPointerManagerV1>, _: &(), data: &mut DataInit<'_, App>) {
        data.init(resource, ());
    }
}

impl Dispatch<ZwlrVirtualPointerManagerV1, ()> for App {
    fn request(_: &mut App, _: &Client, _: &ZwlrVirtualPointerManagerV1, request: zwlr_virtual_pointer_manager_v1::Request, _: &(), _: &DisplayHandle, data: &mut DataInit<'_, App>) {
        match request {
            zwlr_virtual_pointer_manager_v1::Request::CreateVirtualPointer { id, .. } | zwlr_virtual_pointer_manager_v1::Request::CreateVirtualPointerWithOutput { id, .. } => {
                data.init(id, ());
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrVirtualPointerV1, ()> for App {
    fn request(app: &mut App, _: &Client, _: &ZwlrVirtualPointerV1, request: zwlr_virtual_pointer_v1::Request, _: &(), _: &DisplayHandle, _: &mut DataInit<'_, App>) {
        use zwlr_virtual_pointer_v1::Request;
        let (w, h) = (app.size.0 as f64, app.size.1 as f64);
        let vertical = |a: &WEnum<wl_pointer::Axis>| matches!(a, WEnum::Value(wl_pointer::Axis::VerticalScroll));
        match request {
            Request::Motion { dx, dy, .. } => {
                let (x, y) = app.pointer_position();
                app.input(Input::Motion { x: (x + dx).clamp(0.0, w - 1.0), y: (y + dy).clamp(0.0, h - 1.0) });
            }
            Request::MotionAbsolute { x, y, x_extent, y_extent, .. } => {
                if x_extent > 0 && y_extent > 0 {
                    app.input(Input::Motion { x: f64::from(x) / f64::from(x_extent) * w, y: f64::from(y) / f64::from(y_extent) * h });
                }
            }
            Request::Button { button, state, .. } => {
                app.input(Input::Button { button, pressed: matches!(state, WEnum::Value(wl_pointer::ButtonState::Pressed)) });
            }
            Request::Axis { axis, value, .. } if vertical(&axis) => app.input(Input::Axis { dy: value, steps: 0 }),
            Request::AxisDiscrete { axis, value, discrete, .. } if vertical(&axis) => app.input(Input::Axis { dy: value, steps: discrete * 120 }),
            _ => {}
        }
    }
}
