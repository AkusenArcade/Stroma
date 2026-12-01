//! When a client's picture is ready, and when Stroma is done with it.
//!
//! A client's GPU may still be drawing a buffer when it commits it. Its
//! commit is held back (a blocker on the surface) until the buffer is
//! ready, without the loop waiting: under explicit sync
//! (`linux-drm-syncobj-v1`) until its acquire point is signalled; else
//! until the dma-buf's own fence says it can be read (implicit sync). The
//! loop sleeps meanwhile, and every other client and the frames go on.
//! Before, Stroma waited for the dma-buf on the loop, up to 50 ms a commit.
//!
//! Done with a buffer (its successor drawn, the GPU finished with it),
//! Stroma gives it back (`wl_buffer.release`) and signals its release
//! point, if the client gave one (`surfaces::give_back`).
//!
//! The protocol is offered only when the kernel can wait on a timeline
//! point by an eventfd (`syncobj_eventfd`), on the render node of the GPU
//! Stroma draws on.

use smithay::{
    backend::{allocator::dmabuf::Dmabuf, drm::DrmDeviceFd},
    delegate_drm_syncobj,
    reexports::{
        calloop::Interest,
        wayland_server::{DisplayHandle, Resource, protocol::wl_surface::WlSurface},
    },
    utils::DeviceFd,
    wayland::{
        compositor::{BufferAssignment, CompositorHandler, SurfaceAttributes, add_blocker, add_pre_commit_hook, with_states},
        dmabuf::get_dmabuf,
        drm_syncobj::{DrmSyncobjCachedState, DrmSyncobjHandler, DrmSyncobjState, supports_syncobj_eventfd},
    },
};

use crate::App;

/// The render node of the GPU Stroma draws on, opened.
fn render_node(renderer: &genoma_render::Renderer) -> Option<DrmDeviceFd> {
    let pci = renderer.adapter_info().device_pci_bus_id.clone();
    let node = std::fs::read_dir(format!("/sys/bus/pci/devices/{pci}/drm")).ok()?.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).find(|n| n.starts_with("renderD"))?;
    let fd: std::os::fd::OwnedFd = std::fs::OpenOptions::new().read(true).write(true).open(format!("/dev/dri/{node}")).ok()?.into();
    Some(DrmDeviceFd::new(DeviceFd::from(fd)))
}

/// `linux-drm-syncobj-v1`, where the kernel can wait on its points.
pub fn global(dh: &DisplayHandle, renderer: &genoma_render::Renderer) -> Option<DrmSyncobjState> {
    let Some(device) = render_node(renderer) else {
        log::warn!("explicit sync: no render node for the renderer's GPU");
        return None;
    };
    if !supports_syncobj_eventfd(&device) {
        log::warn!("explicit sync: the kernel cannot wait on a timeline point by eventfd; implicit sync only");
        return None;
    }
    log::info!("explicit sync offered (linux-drm-syncobj-v1)");
    Some(DrmSyncobjState::new::<App>(dh, device))
}

impl DrmSyncobjHandler for App {
    fn drm_syncobj_state(&mut self) -> Option<&mut DrmSyncobjState> {
        self.syncobj.as_mut()
    }
}

delegate_drm_syncobj!(App);

/// Every commit of a new surface held back until its buffer is ready.
pub fn watch(surface: &WlSurface) {
    hold_until_its_time(surface);
    add_pre_commit_hook::<App, _>(surface, |app, _, surface| {
        let (dmabuf, acquire) = with_states(surface, |s| {
            let acquire = s.cached_state.get::<DrmSyncobjCachedState>().pending().acquire_point.clone();
            let dmabuf: Option<Dmabuf> = s.cached_state.get::<SurfaceAttributes>().pending().buffer.as_ref().and_then(|b| match b {
                BufferAssignment::NewBuffer(buffer) => get_dmabuf(buffer).ok().cloned(),
                _ => None,
            });
            (dmabuf, acquire)
        });
        // Shared memory is copied at the commit: nothing to wait for.
        let Some(dmabuf) = dmabuf else { return };
        let Some(client) = surface.client() else { return };
        let events = app.server.events.clone();
        let cleared = move |app: &mut App| {
            let dh = app.server.handle.clone();
            app.client_compositor_state(&client).blocker_cleared(app, &dh);
        };
        // Explicit: the client's acquire point.
        if let Some(point) = acquire {
            match point.generate_blocker() {
                Ok((blocker, source)) => {
                    let cleared = cleared.clone();
                    if events.insert_source(source, move |_, _, app| {
                        cleared(app);
                        Ok(())
                    })
                    .is_ok()
                    {
                        add_blocker(surface, blocker);
                    }
                    return;
                }
                Err(e) => log::warn!("acquire point: {e}"),
            }
        }
        // Implicit: the dma-buf's fence, readable once its writes are done.
        // Already readable, or a driver without the fence: taken as it is.
        if let Ok((blocker, source)) = dmabuf.generate_blocker(Interest::READ)
            && events
                .insert_source(source, move |_, _, app| {
                    cleared(app);
                    Ok(())
                })
                .is_ok()
        {
            add_blocker(surface, blocker);
        }
    });
}

/// wp-commit-timing: a commit with a time set is held until that time
/// (CLOCK_MONOTONIC), by a timer on the loop: drawn at the first vertical
/// blank after it, never before. Held by Stroma itself rather than at the
/// frames (Smithay's managed way), so a commit to a monitor at rest is not
/// held for ever.
fn hold_until_its_time(surface: &WlSurface) {
    use smithay::{
        reexports::calloop::timer::{TimeoutAction, Timer},
        utils::{Clock, Monotonic, Time},
        wayland::{
            commit_timing::CommitTimerStateUserData,
            compositor::Barrier,
        },
    };
    add_pre_commit_hook::<App, _>(surface, |app, _, surface| {
        let at = with_states(surface, |s| s.data_map.get::<CommitTimerStateUserData>().and_then(|t| t.borrow_mut().timestamp.take()));
        let Some(at) = at else { return };
        let at: std::time::Duration = Time::<Monotonic>::from(at).into();
        let now: std::time::Duration = Clock::<Monotonic>::new().now().into();
        let Some(wait) = at.checked_sub(now).filter(|w| !w.is_zero()) else { return };
        let Some(client) = surface.client() else { return };
        let barrier = Barrier::new(false);
        let signal = barrier.clone();
        let timer = app.server.events.insert_source(Timer::from_duration(wait), move |_, _, app: &mut App| {
            signal.signal();
            let dh = app.server.handle.clone();
            app.client_compositor_state(&client).blocker_cleared(app, &dh);
            TimeoutAction::Drop
        });
        if timer.is_ok() {
            add_blocker(surface, barrier);
        }
    });
}
