//! The screens themselves: Stroma as the session on a virtual terminal.
//! libseat gives it the seat (the GPU and the input devices, and the
//! terminal switching), udev finds the GPU, KMS drives a monitor and
//! libinput reads the keyboard and the pointer.
//!
//! Every connected monitor is driven (or `STROMA_OUTPUT` alone, a
//! connector's name: `DP-1`, `HDMI-A-1`), at the mode its config asks
//! (`[[monitor]] mode`) or else its preferred one, on a CRTC of its own; plugged in and out while Stroma runs, it comes and goes.
//! Frames are drawn by Genoma into each monitor's own buffers (GBM, in a
//! format and modifier both the display engine and the renderer take) and
//! flipped at that monitor's vertical blank; its next is drawn once its last
//! is on screen, whatever the others do. Genoma waits for the GPU before
//! the flip (implicit sync).
//!
//! Always there, whatever the configuration: Ctrl+Alt+F1…F12 switch
//! terminals, Ctrl+Alt+Backspace ends Stroma.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    os::fd::OwnedFd,
    path::{Path, PathBuf},
    time::Duration,
};

use smithay::{
    backend::{
        allocator::{
            Buffer as _, Format, Fourcc, Modifier,
            dmabuf::Dmabuf,
            gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
        },
        drm::{DrmDevice, DrmDeviceFd, DrmEvent, GbmBufferedSurface},
        input::{
            AbsolutePositionEvent, Axis, Event as _, GestureBeginEvent, GestureEndEvent, GesturePinchUpdateEvent, GestureSwipeUpdateEvent, TouchEvent, ButtonState, InputEvent, KeyState, KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent,
            PointerMotionEvent,
        },
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        session::{Event as SessionEvent, Session, libseat::LibSeatSession},
        udev,
    },
    reexports::{
        calloop::LoopHandle,
        drm::control::{AtomicCommitFlags, Device as _, ModeTypeFlags, atomic::AtomicModeReq, connector, crtc, property},
        input::{self, Libinput},
        rustix::fs::OFlags,
    },
    utils::DeviceFd,
};
use smithay::backend::renderer::sync::{Fence, Interrupted, SyncPoint};
use smithay::reexports::drm::control::Mode;
use genoma_render::{Encoding, Profile};
use stroma_config::{HdrAsked, ModeAsked};
use stroma_ipc::Input;

use crate::{
    App,
    backend::{Backend, edid, pipeline::{self, Pipeline}},
};

/// What a monitor driven is called and is.
#[derive(Clone)]
pub struct Screen {
    pub name: String,
    pub make: String,
    pub model: String,
    /// Millimetres.
    pub physical: (i32, i32),
    pub size: (u32, u32),
    pub refresh: Duration,
    /// mHz, exactly (`refresh` is its period).
    pub refresh_mhz: i32,
    /// Every mode the monitor has.
    pub modes: Vec<crate::heads::ModeSpec>,
}

impl Screen {
    pub fn spec(&self) -> crate::heads::HeadSpec {
        crate::heads::HeadSpec {
            name: self.name.clone(),
            make: self.make.clone(),
            model: self.model.clone(),
            physical: self.physical,
            size: self.size,
            refresh: self.refresh_mhz,
            modes: self.modes.clone(),
        }
    }
}

/// The seat taken, before anything is drawn: which GPU the renderer must
/// draw on (its PCI slot) and its card.
pub struct Seat {
    session: LibSeatSession,
    notifier: Option<smithay::backend::session::libseat::LibSeatSessionNotifier>,
    card: PathBuf,
    pub pci: Option<String>,
}

impl Seat {
    pub fn take() -> Result<Seat, String> {
        let (session, notifier) = LibSeatSession::new().map_err(|e| format!("no seat to take (run from a virtual terminal): {e}"))?;
        let seat = session.seat();
        // STROMA_GPU (a PCI slot) chooses; else the one the firmware booted
        // with, else the first.
        let wanted = std::env::var("STROMA_GPU").ok();
        let cards: Vec<PathBuf> = udev::all_gpus(&seat).map_err(|e| e.to_string())?;
        // /sys/class/drm/cardN/device links to the PCI device: its name is the slot.
        let pci_of = |p: &Path| -> Option<String> {
            let dev = std::fs::read_link(Path::new("/sys/class/drm").join(p.file_name()?).join("device")).ok()?;
            dev.file_name()?.to_str().map(str::to_owned)
        };
        let card = match &wanted {
            Some(w) => cards.iter().find(|c| pci_of(c).as_deref() == Some(w.as_str())).cloned(),
            None => udev::primary_gpu(&seat).ok().flatten().or_else(|| cards.first().cloned()),
        }
        .ok_or_else(|| format!("no GPU{}", wanted.map(|w| format!(" at {w}")).unwrap_or_default()))?;
        let pci = pci_of(&card);
        log::info!("seat {seat}: {} ({})", card.display(), pci.as_deref().unwrap_or("?"));
        Ok(Seat { session, notifier: Some(notifier), card, pci })
    }
}

/// A monitor's buffers as the renderer keeps them, by the buffer's identity
/// (its dma-buf's device and inode): imported once, not at every frame.
#[derive(Default)]
struct KeptBuffers {
    /// Each one's key, and the frame it was last drawn for.
    by_id: HashMap<(u64, u64), (u64, u64)>,
    frames: u64,
}

impl KeptBuffers {
    /// smithay's swapchain counts a buffer's age in a byte and drops it when
    /// that is full, without saying so: one not drawn for longer is gone.
    const OLDEST: u64 = 255;

    /// Another frame: the keys of the buffers the swapchain has dropped.
    fn next_frame(&mut self) -> Vec<u64> {
        self.frames += 1;
        let now = self.frames;
        self.by_id.extract_if(|_, (_, last)| now - *last > Self::OLDEST).map(|(_, (key, _))| key).collect()
    }

    /// The key of the buffer this frame is drawn into, if it is kept.
    fn key(&mut self, id: (u64, u64)) -> Option<u64> {
        let (key, last) = self.by_id.get_mut(&id)?;
        *last = self.frames;
        Some(*key)
    }

    fn insert(&mut self, id: (u64, u64), key: u64) {
        self.by_id.insert(id, (key, self.frames));
    }

    /// All of them, kept no more.
    fn take(&mut self) -> Vec<u64> {
        self.by_id.drain().map(|(_, (key, _))| key).collect()
    }
}

/// One monitor driven: its CRTC and connector (set back to plain colour
/// each time the seat comes back), its buffers, and where its frame is.
struct Out {
    screen: Screen,
    crtc: crtc::Handle,
    connector: connector::Handle,
    surface: GbmBufferedSurface<GbmAllocator<DrmDeviceFd>, ()>,
    /// A frame queued and not yet on screen.
    waiting: bool,
    /// A frame on the render thread: the buffer it draws into is queued
    /// when the renderer says it is done (`drawn`).
    drawing: bool,
    kept: KeptBuffers,
    /// Its cursor plane's buffer, the shape written into it, and where the
    /// cursor stands (None: hidden).
    cursor: Option<smithay::reexports::gbm::BufferObject<()>>,
    cursor_shape: Option<u64>,
    cursor_at: Option<(i32, i32)>,
    /// Variable refresh: whether the monitor can, whether it is on, and
    /// what was asked, set before its next frame (not while a flip waits).
    vrr_capable: bool,
    vrr_on: bool,
    vrr_wanted: bool,
    /// Powered off (`power-monitors off`): its CRTC disabled, nothing drawn
    /// until the monitors are powered on.
    dark: bool,
    /// Its modes, the one it runs at, and one asked for it, set before its
    /// next frame (not while a flip waits).
    modes: Vec<Mode>,
    mode: Mode,
    mode_wanted: Option<Mode>,
    /// How its frames are encoded (SDR, or PQ in HDR), and what the
    /// renderer was last told of it.
    encoding: Encoding,
    told: Option<Encoding>,
    /// What its EDID says of HDR, while it is driven in HDR.
    caps: Option<edid::Hdr>,
    /// What its EDID says of HDR where it can be driven so, in HDR or not.
    able: Option<edid::Hdr>,
    /// Its panel's own primaries, from its EDID, where they are plausible.
    panel: Option<[[f32; 2]; 4]>,
    /// HDR asked on or off: driven again, with buffers of the other
    /// depth, before its next frame.
    redrive: bool,
    /// Direct scanout: the client's buffer on its way to the screen, the
    /// one on it, the framebuffers of a few lately shown (a game's
    /// swapchain, made once), and the formats its plane took or refused.
    flip: Option<Direct>,
    direct: Option<Direct>,
    fbs: Vec<(u64, Arc<smithay::backend::drm::gbm::GbmFramebuffer>)>,
    took: HashSet<(u32, u64)>,
    refused: HashSet<(u32, u64)>,
    /// Its plane's colour pipeline (crate::backend::pipeline), or why it
    /// has none of use.
    pipeline: Result<Pipeline, String>,
    /// Flips that tear refused one after the other: past `TEARS_REFUSED`
    /// none is asked until Stroma has drawn a frame of its own.
    tears_refused: u8,
    /// The encoding the pipeline does now, on a client's buffer shown
    /// straight: None while it does nothing.
    in_hardware: Option<Encoding>,
    /// The frame that took a client's place on the plane, in the flip that
    /// stopped the pipeline: on its way or on screen, until its buffer is
    /// flipped again as Smithay's own.
    leaving: Option<Leaving>,
}

/// A frame of Stroma's flipped apart from Smithay's swapchain, which must
/// still be told of its buffer (`Tty::leave_hardware`).
struct Leaving {
    /// Held while it is on screen: dropped, the plane goes dark.
    _fb: smithay::backend::drm::gbm::GbmFramebuffer,
    /// Smithay has been given the buffer.
    queued: bool,
}

impl Out {
    fn free(&self) -> bool {
        !self.waiting && !self.drawing
    }

    /// Every client's buffer it holds for direct scanout let go: their
    /// imports, to be given back.
    fn let_go_direct(&mut self) -> Vec<u64> {
        self.fbs.clear();
        [self.flip.take(), self.direct.take()].into_iter().flatten().map(|d| d.import).collect()
    }

    /// The colour pipeline stopped now, whatever is on screen: before the
    /// monitor is let go of, turned off or driven another way.
    fn stop_pipeline(&mut self, drm: &DrmDevice) {
        if self.in_hardware.take().is_some() {
            pipeline::bypass(drm, self.surface.plane());
        }
    }

    /// Stroma's frame, drawn into its next buffer, in place of the
    /// client's one the pipeline corrects: the buffer and the pipeline's
    /// end in one flip, so no frame is seen corrected twice or not at all.
    /// Smithay's surface cannot carry the pipeline; it is given the buffer
    /// at the vertical blank (`Leaving`).
    fn leave_hardware(&mut self, drm: &DrmDevice, gbm: &GbmDevice<DrmDeviceFd>, fence: Option<&OwnedFd>) -> Result<(), String> {
        let Ok(p) = &self.pipeline else { return Err("no pipeline".into()) };
        if self.surface.surface().commit_pending() {
            return Err("a mode set waits".into());
        }
        // The one drawn into: the same until it is queued.
        let (buffer, _) = self.surface.next_buffer().map_err(|e| e.to_string())?;
        let fb = smithay::backend::drm::gbm::framebuffer_from_dmabuf(drm.device_fd(), gbm, &buffer, true, false).map_err(|e| e.to_string())?;
        p.flip(drm, self.crtc, *fb.as_ref(), self.mode.size(), fence, None).map_err(|e| e.to_string())?;
        self.in_hardware = None;
        self.leaving = Some(Leaving { _fb: fb, queued: false });
        Ok(())
    }
}

pub struct Tty {
    session: LibSeatSession,
    drm: DrmDevice,
    gbm: GbmDevice<DrmDeviceFd>,
    /// The renderer's formats: what a monitor's buffers may be made in.
    formats: Vec<Format>,
    /// Its device number: udev's events for it.
    device: u64,
    outs: Vec<Out>,
    /// STROMA_OUTPUT: this monitor alone.
    only: Option<String>,
    /// The monitors switched off by a client (`switch`): plugged in, not
    /// driven.
    off: HashSet<String>,
    libinput: Libinput,
    /// The input devices, set up as the config says.
    devices: Vec<input::Device>,
    wanted: bool,
    /// The seat is ours (not switched away from).
    active: bool,
    next_key: u64,
    drawn: smithay::reexports::calloop::channel::Sender<(String, Result<Option<OwnedFd>, String>)>,
    /// The cursor planes' size (the driver's), or None when the pointer is
    /// drawn with the frames (STROMA_SOFTWARE_CURSOR, or a plane refused).
    cursor_size: Option<(u32, u32)>,
    /// The monitors are on (not powered off by `power-monitors off`).
    powered: bool,
    /// Each monitor's mode as its config asks it: what a monitor plugged in
    /// is driven at.
    asked: HashMap<String, ModeAsked>,
    /// The monitors asked to run in HDR, and how.
    hdr_asked: HashMap<String, HdrAsked>,
    /// The monitors' ICC profiles, by name, and whether SDR is decoded
    /// with the piecewise sRGB curve: their encoding while in SDR.
    profiles: HashMap<String, (Arc<Profile>, bool)>,
    /// Clients' buffers shown straight (direct scanout) that no monitor
    /// shows any more, by their import: for Stroma to give back
    /// (`take_off_screen`).
    off_screen: Vec<u64>,
}

/// A client's buffer a monitor shows straight from where it lies (direct
/// scanout): its framebuffer, and the import Stroma holds it by.
struct Direct {
    /// Held while it is flipping or shown: dropped, its framebuffer goes.
    _fb: Arc<smithay::backend::drm::gbm::GbmFramebuffer>,
    import: u64,
    format: (u32, u64),
}

/// A frame's end as the GPU will signal it: a sync_file Genoma exported.
/// Handed to the monitor's flip (`IN_FENCE_FD`), so neither the render
/// thread nor Stroma's loop waits for the GPU.
#[derive(Debug)]
struct FrameFence(OwnedFd);

impl FrameFence {
    fn poll(&self, timeout: Option<&smithay::reexports::rustix::time::Timespec>) -> bool {
        use smithay::reexports::rustix::event::{PollFd, PollFlags, poll};
        let mut p = [PollFd::new(&self.0, PollFlags::IN)];
        poll(&mut p, timeout).is_ok_and(|n| n > 0)
    }
}

impl Fence for FrameFence {
    fn is_signaled(&self) -> bool {
        self.poll(Some(&smithay::reexports::rustix::time::Timespec { tv_sec: 0, tv_nsec: 0 }))
    }
    fn wait(&self) -> Result<(), Interrupted> {
        if self.poll(None) { Ok(()) } else { Err(Interrupted) }
    }
    fn is_exportable(&self) -> bool {
        true
    }
    fn export(&self) -> Option<OwnedFd> {
        self.0.try_clone().ok()
    }
}

impl Drop for Tty {
    /// Stroma leaving: its monitors in HDR set plain for whatever follows.
    fn drop(&mut self) {
        for o in &mut self.outs {
            o.stop_pipeline(&self.drm);
        }
        self.plain_hdr();
    }
}

impl Tty {
    /// The monitors driven in HDR set back to plain colour.
    fn plain_hdr(&self) {
        for o in self.outs.iter().filter(|o| o.caps.is_some()) {
            plain_colour(&self.drm, o.crtc, o.connector);
        }
    }

    /// `asked`: each monitor's mode as its config asks it.
    pub fn open(
        events: &LoopHandle<'static, App>,
        mut seat: Seat,
        renderer: &genoma_render::Renderer,
        asked: HashMap<String, ModeAsked>,
        hdr_asked: HashMap<String, HdrAsked>,
    ) -> Result<Tty, String> {
        let fd = seat
            .session
            .open(&seat.card, OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK)
            .map_err(|e| format!("{}: {e}", seat.card.display()))?;
        let fd = DrmDeviceFd::new(DeviceFd::from(fd));
        let device = smithay::reexports::rustix::fs::fstat(&fd).map_err(|e| e.to_string())?.st_rdev as u64;
        let (drm, drm_events) = DrmDevice::new(fd.clone(), true).map_err(|e| format!("KMS: {e}"))?;
        pipeline::ask(&fd);
        let gbm = GbmDevice::new(fd.clone()).map_err(|e| format!("GBM: {e}"))?;
        let formats = renderer
            .formats()
            .into_iter()
            .map(|(code, modifier)| Format { code: Fourcc::try_from(code).unwrap_or(Fourcc::Xrgb8888), modifier: Modifier::from(modifier) })
            .collect();

        // A monitor's frame on screen: its next may be drawn.
        events
            .insert_source(drm_events, |event, meta, app: &mut App| match event {
                DrmEvent::VBlank(crtc) => {
                    let mut shown = None;
                    let mut app_gives_back = false;
                    if let Backend::Tty(t) = &mut app.backend
                        && let Some(o) = t.outs.iter_mut().find(|o| o.crtc == crtc)
                    {
                        if let Err(e) = o.surface.frame_submitted() {
                            log::warn!("flip on {}: {e}", o.screen.name);
                        }
                        o.waiting = false;
                        // The frame that stopped the pipeline is on screen:
                        // its buffer flipped once more, by Smithay. Then
                        // that flip is done: the same picture, told already.
                        let again = o.leaving.as_ref().is_some_and(|l| l.queued);
                        if again {
                            o.leaving = None;
                        } else if let Some(l) = &mut o.leaving {
                            l.queued = true;
                            match o.surface.queue_buffer(None, None, ()) {
                                Ok(()) => o.waiting = true,
                                Err(e) => log::warn!("frame on {} not kept: {e}", o.screen.name),
                            }
                        }
                        // A client's buffer flipped onto the screen, or a
                        // frame of Stroma's: the buffer shown before let go.
                        let before = match o.flip.take() {
                            Some(d) => o.direct.replace(d),
                            None => o.direct.take(),
                        };
                        if let Some(d) = before {
                            t.off_screen.push(d.import);
                        }
                        app_gives_back = true;
                        // A head that waited for this one wakes the loop.
                        t.wanted = true;
                        shown = (!again).then(|| (o.screen.name.clone(), o.screen.refresh, o.vrr_on));
                        // Powered off while this frame was on its way.
                        if !t.powered {
                            t.blank_free();
                        }
                    }
                    // What its frame drew told on screen, at the display's
                    // own time and count.
                    if let Some((name, refresh, variable)) = shown {
                        let (time, seq) = match meta.as_ref() {
                            Some(m) => (
                                match m.time {
                                    smithay::backend::drm::DrmEventTime::Monotonic(d) => Some(d),
                                    smithay::backend::drm::DrmEventTime::Realtime(_) => None,
                                },
                                u64::from(m.sequence),
                            ),
                            None => (None, 0),
                        };
                        app.head_presented(&name, time, seq, refresh, variable, time.is_some());
                    }
                    if app_gives_back {
                        app.give_back_off_screen();
                    }
                }
                DrmEvent::Error(e) => log::error!("KMS: {e}"),
            })
            .map_err(|e| e.to_string())?;

        // Monitors plugged in and out.
        let udev = udev::UdevBackend::new(seat.session.seat()).map_err(|e| format!("udev: {e}"))?;
        events
            .insert_source(udev, |event, _, app: &mut App| {
                if let udev::UdevEvent::Changed { device_id } = event
                    && let Backend::Tty(t) = &app.backend
                    && t.device == device_id
                {
                    app.monitors_changed();
                }
            })
            .map_err(|e| e.to_string())?;

        // Input.
        let mut libinput = Libinput::new_with_udev(LibinputSessionInterface::from(seat.session.clone()));
        libinput.udev_assign_seat(&seat.session.seat()).map_err(|()| "libinput: no seat")?;
        events
            .insert_source(LibinputInputBackend::new(libinput.clone()), |event, _, app: &mut App| app.tty_input(event))
            .map_err(|e| e.to_string())?;

        // Switched away from and back.
        let notifier = seat.notifier.take().expect("taken once");
        events
            .insert_source(notifier, |event, _, app: &mut App| {
                let Backend::Tty(t) = &mut app.backend else { return };
                match event {
                    SessionEvent::PauseSession => {
                        log::info!("session paused (another terminal)");
                        t.libinput.suspend();
                        // What comes next (a greeter, niri) may know nothing
                        // of HDR: monitors left in it set plain, if the
                        // device is still ours to.
                        t.plain_hdr();
                        // What comes back draws anew: clients' buffers
                        // shown straight given back, their framebuffers
                        // gone while the device is still ours.
                        for o in &mut t.outs {
                            o.stop_pipeline(&t.drm);
                            let gone = o.let_go_direct();
                            t.off_screen.extend(gone);
                        }
                        t.drm.pause();
                        t.active = false;
                    }
                    SessionEvent::ActivateSession => {
                        log::info!("session back");
                        if t.libinput.resume().is_err() {
                            log::error!("libinput did not resume");
                        }
                        if let Err(e) = t.drm.activate(false) {
                            log::error!("KMS: {e}");
                        }
                        for o in &mut t.outs {
                            // The compositor on the other terminal may have
                            // put the monitor in HDR, or out of it: told
                            // again what this one drives it in. HDR refused
                            // now, it is driven again (in SDR, if refused
                            // again) before its next frame.
                            match o.caps {
                                Some(caps) => {
                                    if let Err(e) = hdr_colour(&t.drm, o.crtc, o.connector, &caps) {
                                        log::warn!("{}: HDR refused coming back ({e}); driven again", o.screen.name);
                                        plain_colour(&t.drm, o.crtc, o.connector);
                                        o.redrive = true;
                                    }
                                }
                                None => plain_colour(&t.drm, o.crtc, o.connector),
                            }
                            pipeline::bypass(&t.drm, o.surface.plane());
                            o.in_hardware = None;
                            o.leaving = None;
                            o.surface.reset_buffers();
                            // Buffers made again: the old ones let go of.
                            for key in o.kept.take() {
                                app.renderer.forget_target(key);
                            }
                            o.waiting = false;
                            // Its cursor plane set again.
                            o.cursor_shape = None;
                            o.cursor_at = None;
                        }
                        t.active = true;
                        t.wanted = true;
                        // Back on this terminal, the person is here: the
                        // monitors were lit again by the switch anyway.
                        t.powered = true;
                        for o in &mut t.outs {
                            o.dark = false;
                        }
                        app.layers_dirty = true;
                        // Monitors may have come or gone meanwhile.
                        app.monitors_changed();
                        app.place_cursor();
                    }
                }
            })
            .map_err(|e| e.to_string())?;

        // A frame the render thread has finished: its buffer to its
        // monitor, at the next vertical blank. The loop went on meanwhile.
        let (drawn, finished) = smithay::reexports::calloop::channel::channel::<(String, Result<Option<OwnedFd>, String>)>();
        events
            .insert_source(finished, |event, _, app: &mut App| {
                let smithay::reexports::calloop::channel::Event::Msg((name, result)) = event else { return };
                let Backend::Tty(t) = &mut app.backend else { return };
                let active = t.active;
                let Some(o) = t.outs.iter_mut().find(|o| o.screen.name == name) else { return };
                o.drawing = false;
                match result {
                    // Switched away meanwhile: the buffers are made again
                    // when the seat comes back.
                    Ok(_) if !active => {}
                    // A client's buffer is on screen, corrected by the
                    // pipeline: this frame, corrected already, stops it.
                    Ok(fence) if o.in_hardware.is_some() => match o.leave_hardware(&t.drm, &t.gbm, fence.as_ref()) {
                        Ok(()) => o.waiting = true,
                        Err(e) => {
                            log::warn!("{name}: the ICC profile's hardware stopped apart from the frame: {e}");
                            o.stop_pipeline(&t.drm);
                            match o.surface.queue_buffer(fence.map(|f| SyncPoint::from(FrameFence(f))), None, ()) {
                                Ok(()) => o.waiting = true,
                                Err(e) => log::error!("frame on {name}: {e}"),
                            }
                        }
                    },
                    Ok(fence) => match o.surface.queue_buffer(fence.map(|f| SyncPoint::from(FrameFence(f))), None, ()) {
                        Ok(()) => o.waiting = true,
                        // Switched to another terminal: logind takes the
                        // device back a moment before the session is told
                        // it is paused, and a frame finishing then cannot
                        // be shown. The buffers are made again when it
                        // comes back.
                        Err(smithay::backend::drm::GbmBufferedSurfaceError::DrmError(smithay::backend::drm::DrmError::Access(a)))
                            if a.source.kind() == std::io::ErrorKind::PermissionDenied =>
                        {
                            log::debug!("frame on {name} not shown: the terminal was switched away");
                        }
                        Err(e) => log::error!("frame on {name}: {e}"),
                    },
                    Err(e) => log::error!("frame on {name}: {e}"),
                }
            })
            .map_err(|e| e.to_string())?;

        let mut tty = Tty {
            session: seat.session,
            drm,
            gbm,
            formats,
            device,
            outs: Vec::new(),
            only: std::env::var("STROMA_OUTPUT").ok(),
            off: HashSet::new(),
            libinput,
            devices: Vec::new(),
            wanted: true,
            active: true,
            next_key: 0,
            off_screen: Vec::new(),
            drawn,
            cursor_size: None,
            powered: true,
            asked,
            hdr_asked,
            profiles: HashMap::new(),
        };
        if std::env::var_os("STROMA_SOFTWARE_CURSOR").is_none() {
            use smithay::reexports::drm::{Device as _, DriverCapability};
            let w = tty.drm.get_driver_capability(DriverCapability::CursorWidth).unwrap_or(64);
            let h = tty.drm.get_driver_capability(DriverCapability::CursorHeight).unwrap_or(64);
            tty.cursor_size = Some((w as u32, h as u32));
            log::info!("cursor planes {w}x{h}");
        }
        let (added, _) = tty.scan();
        if added.is_empty() {
            return Err(format!("no monitor{}", tty.only.as_ref().map(|w| format!(" {w}")).unwrap_or_default()));
        }
        Ok(tty)
    }

    /// The monitors as they are now: every connected one driven (or
    /// STROMA_OUTPUT alone), at its preferred mode, each on a CRTC of its
    /// own; one unplugged or switched off let go. What came, and what went with the keys of
    /// the buffers the renderer kept for it.
    pub fn scan(&mut self) -> (Vec<Screen>, Vec<(String, Vec<u64>)>) {
        let Ok(resources) = self.drm.resource_handles() else { return (Vec::new(), Vec::new()) };
        let connected: Vec<connector::Info> = resources
            .connectors()
            .iter()
            .filter_map(|c| self.drm.get_connector(*c, true).ok())
            .filter(|c| c.state() == connector::State::Connected && !c.modes().is_empty())
            .filter(|c| self.only.as_ref().is_none_or(|w| &name_of(c) == w))
            .collect();
        // One switched off and unplugged comes back on; and with none other
        // plugged in, those switched off are lit: never a session unseen.
        self.off.retain(|n| connected.iter().any(|c| &name_of(c) == n));
        if connected.iter().all(|c| self.off.contains(&name_of(c))) {
            self.off.clear();
        }
        let (off, connected): (Vec<_>, Vec<_>) = connected.into_iter().partition(|c| self.off.contains(&name_of(c)));
        let mut gone = Vec::new();
        let off_screen = &mut self.off_screen;
        self.outs.retain_mut(|o| {
            let keep = connected.iter().any(|c| c.handle() == o.connector);
            if !keep {
                log::info!("{} {}", o.screen.name, if self.off.contains(&o.screen.name) { "let go" } else { "unplugged" });
                gone.push((o.screen.name.clone(), o.kept.take()));
                off_screen.extend(o.let_go_direct());
            }
            keep
        });
        // Lit by what had the screen before (another terminal's compositor).
        if self.active {
            for c in &off {
                self.darken(c.handle());
            }
        }
        let mut added = Vec::new();
        for conn in &connected {
            if self.outs.iter().any(|o| o.connector == conn.handle()) {
                continue;
            }
            match self.drive(conn) {
                Ok(o) => {
                    added.push(o.screen.clone());
                    self.outs.push(o);
                }
                Err(e) => log::error!("{}: {e}", name_of(conn)),
            }
        }
        (added, gone)
    }

    /// A monitor switched off or on, at the next `scan`.
    pub fn switch(&mut self, name: &str, on: bool) {
        if on {
            self.off.remove(name);
        } else {
            self.off.insert(name.to_owned());
        }
    }

    pub fn is_off(&self, name: &str) -> bool {
        self.off.contains(name)
    }

    /// The CRTC a connector not driven is still on, if any, made inactive.
    fn darken(&self, connector: connector::Handle) {
        let Some(id) = property_value(&self.drm, connector, "CRTC_ID").and_then(|v| u32::try_from(v).ok()) else { return };
        let Some(crtc) = smithay::reexports::drm::control::from_u32::<crtc::Handle>(id) else { return };
        if self.outs.iter().any(|o| o.crtc == crtc) || property_value(&self.drm, crtc, "ACTIVE") != Some(1) {
            return;
        }
        let Ok(props) = self.drm.get_properties(crtc) else { return };
        let Some(active) = props.iter().find_map(|(h, _)| self.drm.get_property(*h).ok().filter(|i| i.name().to_bytes() == b"ACTIVE").map(|_| *h)) else { return };
        let mut req = AtomicModeReq::new();
        req.add_raw_property(crtc.into(), active, 0);
        if let Err(e) = self.drm.atomic_commit(AtomicCommitFlags::ALLOW_MODESET, req) {
            log::warn!("a monitor switched off left lit: {e}");
        }
    }

    /// A connected monitor driven: a free CRTC, the mode its config asks
    /// (else its preferred one), plain colour, buffers both the display
    /// engine and the renderer take.
    fn drive(&mut self, conn: &connector::Info) -> Result<Out, String> {
        let used: Vec<crtc::Handle> = self.outs.iter().map(|o| o.crtc).collect();
        let mode = chosen(conn.modes(), self.asked.get(&name_of(conn)).copied());
        let crtc = crtc_for(&self.drm, conn, &used).ok_or("no CRTC free for it")?;
        let name = name_of(conn);
        // HDR where asked and the monitor takes it: PQ over BT.2020 told
        // to the monitor, buffers of ten bits a channel, frames encoded
        // so. Anything refused on the way leaves it in SDR.
        let mut hdr = None;
        let read = edid_of(&self.drm, conn.handle()).as_deref().and_then(edid::hdr);
        let able = read.filter(edid::Hdr::usable);
        if let Some(asked) = self.hdr_asked.get(&name).copied() {
            match read {
                Some(caps) if caps.usable() => match hdr_colour(&self.drm, crtc, conn.handle(), &caps) {
                    Ok(()) => match self.drm.create_surface(crtc, mode, &[conn.handle()]).map_err(|e| e.to_string()).and_then(|s| {
                        let allocator = GbmAllocator::new(self.gbm.clone(), GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT);
                        GbmBufferedSurface::new(s, allocator, &[Fourcc::Xbgr2101010, Fourcc::Abgr2101010], self.formats.iter().copied()).map_err(|e| e.to_string())
                    }) {
                        Ok(s) => {
                            log::info!("{name}: HDR, PQ over BT.2020, SDR white at {} cd/m² (its peak {:.0})", asked.sdr_white, caps.max);
                            hdr = Some((s, Encoding::Pq { sdr_white: asked.sdr_white, srgb: asked.srgb }, Some(caps)));
                        }
                        Err(e) => log::warn!("{name}: no 10-bit buffers for HDR ({e}); SDR"),
                    },
                    Err(e) => log::warn!("{name}: HDR refused ({e}); SDR"),
                },
                Some(_) => log::warn!("{name}: HDR asked, but its EDID says it takes no PQ over BT.2020; SDR"),
                None => log::warn!("{name}: HDR asked, but it has no readable EDID; SDR"),
            }
        }
        let (surface, encoding, caps) = match hdr {
            Some(h) => h,
            None => {
                plain_colour(&self.drm, crtc, conn.handle());
                let drm_surface = self.drm.create_surface(crtc, mode, &[conn.handle()]).map_err(|e| format!("KMS surface: {e}"))?;
                let allocator = GbmAllocator::new(self.gbm.clone(), GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT);
                let surface = GbmBufferedSurface::new(drm_surface, allocator, &[Fourcc::Xrgb8888, Fourcc::Argb8888], self.formats.iter().copied())
                    .map_err(|e| format!("buffers: {e}"))?;
                (surface, self.sdr_encoding(&name), None)
            }
        };
        // What was left on its plane by whoever had it before.
        pipeline::bypass(&self.drm, surface.plane());
        let pipeline = Pipeline::of(&self.drm, surface.plane());
        match &pipeline {
            Ok(_) => log::info!("{name}: its plane can apply an ICC profile"),
            Err(e) => log::info!("{name}: no ICC profile in its plane: {e}"),
        }
        let (w, h) = mode.size();
        let (pw, ph) = conn.size().unwrap_or((0, 0));
        let screen = Screen {
            name: name_of(conn),
            make: "Unknown".into(),
            model: "Unknown".into(),
            physical: (pw as i32, ph as i32),
            size: (u32::from(w), u32::from(h)),
            refresh: period(&mode),
            refresh_mhz: mhz(&mode),
            modes: specs(conn.modes()),
        };
        log::info!("{}: {}x{} at {:.3} Hz", screen.name, w, h, f64::from(mhz(&mode)) / 1000.0);
        let vrr_capable = property_value(&self.drm, conn.handle(), "vrr_capable") == Some(1);
        let vrr_on = property_value(&self.drm, crtc, "VRR_ENABLED") == Some(1);
        log::info!("{}: variable refresh {}", name_of(conn), if vrr_capable { "possible" } else { "not possible" });
        Ok(Out {
            screen,
            crtc,
            connector: conn.handle(),
            surface,
            waiting: false,
            drawing: false,
            kept: KeptBuffers::default(),
            cursor: None,
            cursor_shape: None,
            cursor_at: None,
            vrr_capable,
            vrr_on,
            vrr_wanted: false,
            dark: false,
            modes: conn.modes().to_vec(),
            mode,
            mode_wanted: None,
            encoding,
            told: None,
            caps,
            able,
            panel: read.map(|r| r.primaries).filter(edid::plausible),
            redrive: false,
            flip: None,
            direct: None,
            fbs: Vec::new(),
            took: HashSet::new(),
            refused: HashSet::new(),
            pipeline,
            tears_refused: 0,
            in_hardware: None,
            leaving: None,
        })
    }

    /// A monitor's mode as its config asks it (None: its preferred one);
    /// set before its next frame, by `switch_mode`.
    pub fn want_mode(&mut self, name: &str, asked: Option<ModeAsked>) {
        match asked {
            Some(a) => self.asked.insert(name.to_owned(), a),
            None => self.asked.remove(name),
        };
        let Some(o) = self.outs.iter_mut().find(|o| o.screen.name == name) else { return };
        let mode = chosen(&o.modes, asked);
        o.mode_wanted = (mode != o.mode).then_some(mode);
        if o.mode_wanted.is_some() {
            self.wanted = true;
        }
    }

    /// A monitor driven in HDR: its SDR white and its EDID's HDR.
    pub fn hdr_of(&self, name: &str) -> Option<(f32, edid::Hdr)> {
        let o = self.outs.iter().find(|o| o.screen.name == name)?;
        match (&o.encoding, o.caps) {
            (Encoding::Pq { sdr_white, .. }, Some(caps)) => Some((*sdr_white, caps)),
            _ => None,
        }
    }

    /// A monitor's panel's primaries, as its EDID says.
    pub fn panel(&self, name: &str) -> Option<[[f32; 2]; 4]> {
        self.outs.iter().find(|o| o.screen.name == name)?.panel
    }

    /// A monitor that can be driven in HDR, as its EDID says.
    pub fn hdr_able(&self, name: &str) -> Option<edid::Hdr> {
        self.outs.iter().find(|o| o.screen.name == name)?.able
    }

    /// A monitor's HDR as its config asks it (None: SDR). On or off, it is
    /// driven again before its next frame (`redrive`); a new SDR white or
    /// curve only changes how its frames are encoded.
    pub fn want_hdr(&mut self, name: &str, asked: Option<HdrAsked>) {
        // As it was driven: nothing to do (a monitor that refused HDR is
        // not driven again until the config changes).
        if self.hdr_asked.get(name).copied() == asked {
            return;
        }
        match asked {
            Some(a) => self.hdr_asked.insert(name.to_owned(), a),
            None => self.hdr_asked.remove(name),
        };
        let Some(o) = self.outs.iter_mut().find(|o| o.screen.name == name) else { return };
        match (&o.encoding, asked) {
            (Encoding::Sdr | Encoding::Profile { .. }, None) => {}
            (Encoding::Pq { .. }, Some(a)) => {
                o.encoding = Encoding::Pq { sdr_white: a.sdr_white, srgb: a.srgb };
                o.cursor_shape = None;
            }
            _ => o.redrive = true,
        }
        self.wanted = true;
    }

    /// How a monitor's frames are encoded in SDR: through its ICC profile
    /// where it has one.
    fn sdr_encoding(&self, name: &str) -> Encoding {
        match self.profiles.get(name) {
            Some((p, srgb)) => Encoding::Profile { profile: p.clone(), srgb: *srgb },
            None => Encoding::Sdr,
        }
    }

    /// A monitor's ICC profile (None: none): its frames' from the next
    /// one, or from when it is in SDR again.
    pub fn want_profile(&mut self, name: &str, asked: Option<(Arc<Profile>, bool)>) {
        match asked {
            Some(a) => self.profiles.insert(name.to_owned(), a),
            None => self.profiles.remove(name),
        };
        let encoding = self.sdr_encoding(name);
        let Some(o) = self.outs.iter_mut().find(|o| o.screen.name == name) else { return };
        if matches!(o.encoding, Encoding::Pq { .. }) || o.encoding == encoding {
            return;
        }
        o.encoding = encoding;
        o.cursor_shape = None;
        self.wanted = true;
    }

    /// The first monitor waiting to be driven again (HDR on or off) with
    /// no frame in flight, let go of and driven anew on the same
    /// connector: its buffers' keys, for the renderer to forget. It keeps
    /// its name and size, so its head does not change.
    pub fn redrive(&mut self) -> Option<Vec<u64>> {
        if !self.active {
            return None;
        }
        let i = self.outs.iter().position(|o| o.redrive && o.free() && !o.dark)?;
        let mut old = self.outs.remove(i);
        old.stop_pipeline(&self.drm);
        let kept = old.kept.take();
        self.off_screen.extend(old.let_go_direct());
        let (connector, vrr_wanted, mode_asked) = (old.connector, old.vrr_wanted, old.mode);
        drop(old);
        let conn = match self.drm.get_connector(connector, false) {
            Ok(c) => c,
            Err(e) => {
                log::error!("a monitor driven again: {e}");
                return Some(kept);
            }
        };
        // Failing, tried once more in SDR: a monitor left undriven stays
        // black with its head still there.
        let name = name_of(&conn);
        let driven = self.drive(&conn).or_else(|e| {
            log::error!("{name}: not driven again ({e}); trying SDR");
            let asked = self.hdr_asked.remove(&name);
            let sdr = self.drive(&conn);
            if let Some(a) = asked {
                self.hdr_asked.insert(name.clone(), a);
            }
            sdr
        });
        match driven {
            Ok(mut o) => {
                o.vrr_wanted = vrr_wanted;
                if o.mode != mode_asked {
                    o.mode_wanted = Some(mode_asked);
                }
                self.outs.insert(i, o);
            }
            Err(e) => log::error!("{name}: not driven at all ({e}): black until it is plugged again"),
        }
        self.wanted = true;
        Some(kept)
    }

    /// The first monitor with a mode waiting and no frame in flight
    /// switched to it, its next frame the one that sets it: the monitor as
    /// it now is. Buffers of another size are made again, and the
    /// renderer's copies of the old ones let go.
    pub fn switch_mode(&mut self, renderer: &genoma_render::Renderer) -> Option<Screen> {
        if !self.active {
            return None;
        }
        let o = self.outs.iter_mut().find(|o| o.mode_wanted.is_some() && o.free() && !o.dark)?;
        let mode = o.mode_wanted.take()?;
        if let Err(e) = o.surface.use_mode(mode) {
            log::warn!("{}: mode {}x{} at {:.3} Hz refused ({e})", o.screen.name, mode.size().0, mode.size().1, f64::from(mhz(&mode)) / 1000.0);
            return None;
        }
        let (w, h) = mode.size();
        let size = (u32::from(w), u32::from(h));
        if size != o.screen.size {
            for k in o.kept.take() {
                renderer.forget_target(k);
            }
            o.cursor_shape = None;
        }
        o.mode = mode;
        o.screen.size = size;
        o.screen.refresh = period(&mode);
        o.screen.refresh_mhz = mhz(&mode);
        log::info!("{}: now {}x{} at {:.3} Hz", o.screen.name, w, h, f64::from(o.screen.refresh_mhz) / 1000.0);
        self.wanted = true;
        Some(o.screen.clone())
    }

    /// Variable refresh asked on or off for a monitor; set before its
    /// next frame, where it can.
    pub fn want_vrr(&mut self, name: &str, on: bool) {
        if let Some(o) = self.outs.iter_mut().find(|o| o.screen.name == name)
            && o.vrr_wanted != on
        {
            o.vrr_wanted = on;
            if o.vrr_capable {
                self.wanted = true;
            }
        }
    }

    pub fn has_cursor_planes(&self) -> bool {
        self.active && self.cursor_size.is_some()
    }

    /// The pointer on a monitor's cursor plane, its corner at `at`. False
    /// when the plane cannot show it (too big, or refused): the frames then
    /// draw it. A plane refused once is given up for good.
    ///
    /// By the legacy cursor ioctls, on purpose: the primary plane's flips
    /// are atomic commits of their own (Smithay's GbmBufferedSurface), and a
    /// second atomic commit for the cursor alone while a flip is pending is
    /// refused (EBUSY). The legacy ioctls are the kernel's asynchronous
    /// cursor update, between flips, which is what a pointer's motion is.
    #[allow(deprecated)]
    pub fn show_cursor(&mut self, name: &str, plane: &crate::cursor::Plane, at: (i32, i32)) -> bool {
        use smithay::reexports::drm::control::Device as _;
        let Some((cw, ch)) = self.cursor_size else { return false };
        if !self.powered {
            return false;
        }
        if plane.size.0 > cw || plane.size.1 > ch {
            return false;
        }
        let Some(o) = self.outs.iter_mut().find(|o| o.screen.name == name) else { return false };
        if o.cursor.is_none() {
            use smithay::reexports::gbm::{BufferObjectFlags, Format};
            match self.gbm.create_buffer_object::<()>(cw, ch, Format::Argb8888, BufferObjectFlags::CURSOR | BufferObjectFlags::WRITE) {
                Ok(bo) => o.cursor = Some(bo),
                Err(e) => {
                    log::warn!("cursor plane buffer: {e}; drawn with the frames");
                    self.cursor_size = None;
                    return false;
                }
            }
        }
        let bo = o.cursor.as_mut().expect("made above");
        if o.cursor_shape != Some(plane.key) || o.cursor_at.is_none() {
            // The shape in the corner of the plane's buffer, clear around.
            let mut pixels = vec![0u8; (cw * ch * 4) as usize];
            for y in 0..plane.size.1 as usize {
                let from = y * plane.size.0 as usize * 4;
                let to = y * cw as usize * 4;
                pixels[to..to + plane.size.0 as usize * 4].copy_from_slice(&plane.bgra[from..from + plane.size.0 as usize * 4]);
            }
            // In HDR the display blends the plane in PQ: its pixels
            // encoded as the frames are.
            // With a profile too: the plane goes straight to the monitor.
            match &o.encoding {
                Encoding::Sdr => {}
                Encoding::Pq { sdr_white, srgb } => pq_pixels(&mut pixels, *sdr_white, *srgb),
                Encoding::Profile { profile, srgb } => profile_pixels(&mut pixels, profile, *srgb),
            }
            let set = bo.write(&pixels).map_err(|e| e.to_string()).and_then(|()| self.drm.set_cursor2(o.crtc, Some(&*bo), plane.hot).map_err(|e| e.to_string()));
            if let Err(e) = set {
                log::warn!("cursor plane on {name}: {e}; drawn with the frames");
                self.cursor_size = None;
                return false;
            }
            o.cursor_shape = Some(plane.key);
        }
        if o.cursor_at != Some(at) {
            if let Err(e) = self.drm.move_cursor(o.crtc, at) {
                log::warn!("cursor plane on {name}: {e}; drawn with the frames");
                self.cursor_size = None;
                return false;
            }
            o.cursor_at = Some(at);
        }
        true
    }

    /// A monitor's cursor plane emptied.
    #[allow(deprecated)]
    pub fn hide_cursor(&mut self, name: &str) {
        use smithay::reexports::drm::control::Device as _;
        let Some(o) = self.outs.iter_mut().find(|o| o.screen.name == name) else { return };
        if o.cursor_at.take().is_some() || o.cursor_shape.is_some() {
            let _ = self.drm.set_cursor2::<smithay::reexports::gbm::BufferObject<()>>(o.crtc, None, (0, 0));
            o.cursor_shape = None;
        }
    }

    /// The monitors driven, in the order they were found.
    pub fn screens(&self) -> Vec<Screen> {
        self.outs.iter().map(|o| o.screen.clone()).collect()
    }

    pub fn redraw(&mut self) {
        self.wanted = true;
    }

    pub fn idle(&mut self) {
        self.wanted = false;
    }

    /// A frame is wanted and some monitor can take one.
    pub fn ready(&self) -> bool {
        self.active && self.powered && self.wanted && self.outs.iter().any(Out::free)
    }

    pub fn head_free(&self, name: &str) -> bool {
        self.active && self.powered && self.outs.iter().any(|o| o.screen.name == name && o.free())
    }

    pub fn powered(&self) -> bool {
        self.powered
    }

    /// No monitor shows a frame of Stroma's: every one is off (dark, not
    /// only asked to be), or another terminal has them.
    pub fn unseen(&self) -> bool {
        !self.active || self.outs.iter().all(|o| o.dark)
    }

    /// The monitors powered off (their CRTCs disabled, as niri's
    /// `power-off-monitors` does: no signal, the monitor sleeps) or on again
    /// (the next frame sets their mode).
    pub fn power(&mut self, on: bool, renderer: &genoma_render::Renderer) {
        if on == self.powered {
            return;
        }
        self.powered = on;
        if on {
            for o in &mut self.outs {
                if o.dark {
                    o.dark = false;
                    o.surface.reset_buffers();
                    // Made again, the old ones let go of: each power cycle
                    // left a screen's worth of them in the GPU's memory.
                    for k in o.kept.take() {
                        renderer.forget_target(k);
                    }
                    o.cursor_shape = None;
                    o.cursor_at = None;
                }
            }
            self.wanted = true;
            log::info!("monitors powered on");
        } else {
            self.blank_free();
            log::info!("monitors powered off");
        }
    }

    /// Every monitor not waiting for a frame turned off; the others are
    /// when their frame is shown.
    fn blank_free(&mut self) {
        if !self.active {
            return;
        }
        for o in &mut self.outs {
            if o.dark || !o.free() {
                continue;
            }
            o.stop_pipeline(&self.drm);
            match o.surface.surface().clear() {
                Ok(()) => o.dark = true,
                Err(e) => log::warn!("{}: not powered off: {e}", o.screen.name),
            }
        }
    }

    pub fn presented(&mut self, _: &[String]) {
        self.wanted = false;
    }

    /// The fastest refresh driven: what a late frame is measured against.
    pub fn fastest(&self) -> Option<Duration> {
        self.outs.iter().map(|o| o.screen.refresh).min()
    }

    /// `list` drawn into the named monitor's next buffer on the render
    /// thread; queued for its next vertical blank as soon as it is
    /// submitted, with a fence of the GPU's end that the flip itself waits
    /// on. Neither Stroma's loop nor the render thread waits for the GPU:
    /// on Akusen's terminal the loop once did, every frame, and with a
    /// large surface opening (the launcher) input fell behind ("your system
    /// is too slow") and the GPU ran out of memory; the render thread did
    /// until explicit sync, holding every other monitor's frame behind it.
    /// Ok: the renderer's owner it was drawn as, for its casts to copy it.
    pub fn draw(&mut self, name: &str, renderer: &genoma_render::Renderer, list: genoma_render::DrawList) -> Result<u32, String> {
        let Some(o) = self.outs.iter_mut().find(|o| o.screen.name == name) else { return Err(format!("no monitor {name}")) };
        // Its last flip is done: a change of refresh goes in now.
        if o.vrr_capable && o.vrr_on != o.vrr_wanted {
            set_vrr(o);
        }
        o.tears_refused = 0;
        let owner = 0x01_0000 | (u32::from(o.crtc) & 0xffff);
        if o.told.as_ref() != Some(&o.encoding) {
            renderer.encode(owner, o.encoding.clone());
            o.told = Some(o.encoding.clone());
        }
        let (buffer, _age) = o.surface.next_buffer().map_err(|e| e.to_string())?;
        let id = {
            let fd = buffer.handles().next().ok_or("a buffer without planes")?;
            let st = smithay::reexports::rustix::fs::fstat(fd).map_err(|e| e.to_string())?;
            (st.st_dev as u64, st.st_ino as u64)
        };
        for k in o.kept.next_frame() {
            renderer.forget_target(k);
        }
        let key = match o.kept.key(id) {
            Some(k) => k,
            None => {
                self.next_key += 1;
                let k = (0x5754 << 48) | self.next_key;
                // Its buffers one owner, apart from the other screens'.
                renderer.keep_target(k, external(&buffer)?, owner)?;
                o.kept.insert(id, k);
                log::debug!("{name}: buffer {k:#x} kept ({} in all)", o.kept.by_id.len());
                k
            }
        };
        o.drawing = true;
        let drawn = self.drawn.clone();
        let name = name.to_owned();
        renderer.draw_kept_fenced(key, list, move |r| {
            let _ = drawn.send((name, r));
        });
        Ok(owner)
    }

    /// Clients' buffers no monitor shows any more, since last asked.
    pub fn take_off_screen(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.off_screen)
    }

    /// A monitor that can take a frame of a client's buffer shown straight
    /// (direct scanout): driven as it is asked (no mode, HDR switch or mode
    /// set waiting), its last frame on screen.
    pub fn may_scan_out(&self, name: &str) -> Result<(), &'static str> {
        let o = self.outs.iter().find(|o| o.screen.name == name).ok_or("no such monitor")?;
        if !self.active || !self.powered || o.dark {
            return Err("not shown");
        }
        if o.mode_wanted.is_some() || o.redrive || o.surface.surface().commit_pending() {
            return Err("a mode set waits");
        }
        if matches!(o.encoding, Encoding::Profile { .. }) && o.pipeline.is_err() {
            return Err("the screen has an ICC profile, and its hardware applies none");
        }
        Ok(())
    }

    /// A client's buffer shown straight on a monitor (direct scanout), at
    /// its next vertical blank, instead of a frame drawn by Stroma: a
    /// framebuffer made of it (once: kept for a few buffers), the plane
    /// asked first whether it takes that format (asked once a format; one
    /// refused, at the test or at the flip, is drawn for good). Its buffer
    /// is held by `import` until another frame replaces it on screen.
    ///
    /// `tear`: now, over the frame the monitor is drawing (crate::tearing),
    /// where the last was a client's buffer of the same format: the kernel
    /// lets such a flip change nothing but the buffer. Refused, it waits
    /// for the vertical blank as any other. Ok: whether it tore.
    pub fn scan_out(&mut self, name: &str, buffer: &Dmabuf, import: u64, tear: bool) -> Result<bool, String> {
        use smithay::backend::drm::{PlaneConfig, PlaneState};
        use smithay::utils::{Rectangle, Transform};
        let drm_fd = self.drm.device_fd().clone();
        let Some(o) = self.outs.iter_mut().find(|o| o.screen.name == name) else { return Err(format!("no monitor {name}")) };
        let format = (buffer.format().code as u32, u64::from(buffer.format().modifier));
        if o.refused.contains(&format) {
            return Err("its format refused before".into());
        }
        let (w, h) = o.mode.size();
        if buffer.size() != (i32::from(w), i32::from(h)).into() {
            return Err("not the screen's size".into());
        }
        let fb = match o.fbs.iter().find(|(k, _)| *k == import) {
            Some((_, f)) => f.clone(),
            None => {
                let f = smithay::backend::drm::gbm::framebuffer_from_dmabuf(&drm_fd, &self.gbm, buffer, true, false).map_err(|e| {
                    o.refused.insert(format);
                    format!("no framebuffer of it: {e}")
                })?;
                let f = Arc::new(f);
                o.fbs.push((import, f.clone()));
                if o.fbs.len() > 4 {
                    o.fbs.remove(0);
                }
                f
            }
        };
        let plane = PlaneState {
            handle: o.surface.plane(),
            config: Some(PlaneConfig {
                src: Rectangle::from_size((f64::from(w), f64::from(h)).into()),
                dst: Rectangle::from_size((i32::from(w), i32::from(h)).into()),
                transform: Transform::Normal,
                alpha: 1.0,
                damage_clips: None,
                fb: *(*fb).as_ref(),
                fence: None,
            }),
        };
        if !o.took.contains(&format) {
            if let Err(e) = o.surface.surface().test_state([plane.clone()], false) {
                o.refused.insert(format);
                return Err(format!("its plane does not take {:?} {:#x}: {e}", buffer.format().code, format.1));
            }
            o.took.insert(format);
            log::info!("{name}: direct scanout of {:?} {:#x} buffers", buffer.format().code, format.1);
        }
        // Its last flip is done: a change of refresh goes in now.
        let refreshed = o.vrr_capable && o.vrr_on != o.vrr_wanted;
        if refreshed {
            set_vrr(o);
        }
        // Its ICC profile, as the frames Stroma draws have it, done by the
        // plane: started (or changed, or stopped) in the flip that needs
        // it, and carried on by the kernel through those that follow.
        let mut tore = false;
        let wanted = match &o.encoding {
            e @ Encoding::Profile { .. } => Some(e.clone()),
            _ => None,
        };
        if o.in_hardware != wanted {
            let p = o.pipeline.as_ref().map_err(String::clone)?;
            let profile = match &wanted {
                Some(Encoding::Profile { profile, srgb }) => Some((&**profile, *srgb)),
                _ => None,
            };
            if let Err(e) = p.flip(&self.drm, o.crtc, *(*fb).as_ref(), o.mode.size(), None, profile) {
                // Busy is only for now; anything else will be so again.
                if e.kind() != std::io::ErrorKind::ResourceBusy {
                    o.pipeline = Err(e.to_string());
                }
                return Err(format!("the ICC profile refused by its plane: {e}"));
            }
            log::info!("{name}: ICC profile {}", if wanted.is_some() { "applied by its plane" } else { "no longer applied by its plane" });
            o.in_hardware = wanted;
        } else if tear && !refreshed && o.tears_refused < TEARS_REFUSED && o.direct.as_ref().is_some_and(|d| d.format == format) && torn(&self.drm, o, *(*fb).as_ref()) {
            tore = true;
        } else if let Err(e) = o.surface.surface().page_flip([plane], true) {
            o.refused.insert(format);
            return Err(format!("flip refused: {e}"));
        }
        o.flip = Some(Direct { _fb: fb, import, format });
        o.waiting = true;
        Ok(tore)
    }

    pub fn change_vt(&mut self, vt: i32) {
        if let Err(e) = self.session.change_vt(vt) {
            log::warn!("terminal {vt}: {e}");
        }
    }
}

impl App {
    /// The monitors connected changed (udev, or back from another
    /// terminal): heads made for those plugged in, dropped for those gone.
    pub fn monitors_changed(&mut self) {
        let Backend::Tty(t) = &mut self.backend else { return };
        let (added, gone) = t.scan();
        let Backend::Tty(t) = &self.backend else { return };
        let lit: Vec<String> = self.output_management.off_names().filter(|n| !t.is_off(n)).map(str::to_owned).collect();
        if !lit.is_empty() {
            self.no_longer_off(&lit);
            self.outputs_changed();
        }
        for s in added {
            // The last monitor is kept while none is plugged in: the same
            // one back takes its head again.
            match self.heads.iter().position(|h| h.name == s.name) {
                Some(i) => self.resize_head(i, s.size),
                None => match self.mirror_wanted(&s.name) {
                    // A mirror from the start: no program sees it come.
                    Some(of) => self.begin_mirror(s.spec(), of),
                    None => {
                        self.add_head(s.spec());
                    }
                },
            }
        }
        // After those that came: the last one left is never let go, and one
        // unplugged as another lights up in its place is not the last.
        for (name, kept) in gone {
            for k in kept {
                self.renderer.forget_target(k);
            }
            if self.end_mirror(&name).is_none() {
                self.mirrors_lose(&name);
                self.remove_head(&name);
            }
        }
        // One that came may be what another was to show.
        self.apply_mirrors();
    }
}

/// The monitor back to plain SDR colour before Stroma draws on it. What the
/// compositor that had the screen before set stays on the connector and the
/// CRTC, and Smithay sets none of it: Umbriel driving DP-1 in HDR left its
/// HDR metadata and BT.2020 colour space there, so Stroma's sRGB frames were
/// shown as HDR10 — far too saturated and contrasted (Akusen's first try on
/// a terminal, 2026-12-01). Cleared here: the connector's
/// `HDR_OUTPUT_METADATA` and `Colorspace` (to "Default"), the CRTC's `CTM`,
/// `DEGAMMA_LUT` and `GAMMA_LUT`. Stroma's own colour (HDR, phase 4) will
/// set them on purpose.
fn plain_colour(drm: &DrmDevice, crtc: crtc::Handle, connector: connector::Handle) {
    let mut req = AtomicModeReq::new();
    let mut cleared: Vec<String> = Vec::new();
    let mut clear = |object: smithay::reexports::drm::control::RawResourceHandle, props: std::io::Result<smithay::reexports::drm::control::PropertyValueSet>| {
        let Ok(props) = props else { return };
        for (handle, value) in props.iter() {
            let Ok(info) = drm.get_property(*handle) else { continue };
            let name = info.name().to_string_lossy().into_owned();
            let plain = match (name.as_str(), info.value_type()) {
                ("HDR_OUTPUT_METADATA" | "CTM" | "DEGAMMA_LUT" | "GAMMA_LUT", _) => 0,
                ("Colorspace", property::ValueType::Enum(values)) => {
                    let (raw, named) = values.values();
                    match named.iter().position(|v| v.name().to_bytes() == b"Default") {
                        Some(i) => raw[i],
                        None => continue,
                    }
                }
                _ => continue,
            };
            if *value != plain {
                req.add_raw_property(object, *handle, plain);
                cleared.push(format!("{name} ({value} → {plain})"));
            }
        }
    };
    clear(connector.into(), drm.get_properties(connector));
    clear(crtc.into(), drm.get_properties(crtc));
    if cleared.is_empty() {
        return;
    }
    match drm.atomic_commit(AtomicCommitFlags::ALLOW_MODESET, req) {
        Ok(()) => log::info!("monitor colour made plain: {}", cleared.join(", ")),
        Err(e) => log::warn!("monitor colour left as found ({}): {e}", cleared.join(", ")),
    }
}

/// A monitor told to take PQ over BT.2020, ten bits a channel: its
/// connector's Colorspace, HDR_OUTPUT_METADATA (`edid::output_metadata`)
/// and max bpc, set as `plain_colour` sets them back, in one commit that
/// may change the mode. Refused when the connector lacks any of them.
fn hdr_colour(drm: &DrmDevice, crtc: crtc::Handle, connector: connector::Handle, caps: &edid::Hdr) -> Result<(), String> {
    let props = drm.get_properties(connector).map_err(|e| e.to_string())?;
    let find = |name: &str| {
        props.iter().find_map(|(h, _)| drm.get_property(*h).ok().filter(|i| i.name().to_bytes() == name.as_bytes()).map(|i| (*h, i)))
    };
    let (colorspace, info) = find("Colorspace").ok_or("no Colorspace property")?;
    let bt2020 = match info.value_type() {
        property::ValueType::Enum(values) => {
            let (raw, named) = values.values();
            named.iter().position(|v| v.name().to_bytes() == b"BT2020_RGB").map(|i| raw[i]).ok_or("no BT2020_RGB colorspace")?
        }
        _ => return Err("Colorspace is not an enum".into()),
    };
    let (metadata, _) = find("HDR_OUTPUT_METADATA").ok_or("no HDR_OUTPUT_METADATA property")?;
    let blob = drm.create_property_blob(&edid::output_metadata(caps)).map_err(|e| format!("metadata blob: {e}"))?;
    let blob = match blob {
        property::Value::Blob(id) => id,
        _ => return Err("metadata blob of no id".into()),
    };
    let mut req = AtomicModeReq::new();
    req.add_raw_property(connector.into(), colorspace, bt2020);
    req.add_raw_property(connector.into(), metadata, blob);
    if let Some((bpc, info)) = find("max bpc") {
        let ten = match info.value_type() {
            property::ValueType::UnsignedRange(lo, hi) => 10u64.clamp(lo, hi),
            _ => 10,
        };
        req.add_raw_property(connector.into(), bpc, ten);
    }
    // The CRTC's own colour left plain, as SDR does.
    let mut cleared = Vec::new();
    if let Ok(props) = drm.get_properties(crtc) {
        for (h, v) in props.iter() {
            let Ok(i) = drm.get_property(*h) else { continue };
            if matches!(i.name().to_bytes(), b"CTM" | b"DEGAMMA_LUT" | b"GAMMA_LUT") && *v != 0 {
                req.add_raw_property(crtc.into(), *h, 0);
                cleared.push(i.name().to_string_lossy().into_owned());
            }
        }
    }
    let committed = drm.atomic_commit(AtomicCommitFlags::ALLOW_MODESET, req).map_err(|e| e.to_string());
    // The connector holds its own reference once committed.
    let _ = drm.destroy_property_blob(blob);
    committed?;
    if !cleared.is_empty() {
        log::info!("monitor colour made plain: {}", cleared.join(", "));
    }
    Ok(())
}

/// Premultiplied BGRA, SDR, encoded as an HDR screen's frames are
/// (genoma-render's `encode`): decoded, BT.709 to BT.2020, SDR white at
/// `sdr_white` cd/m², PQ; premultiplied again. For a cursor plane.
fn pq_pixels(bgra: &mut [u8], sdr_white: f32, srgb: bool) {
    let decode: Vec<f64> = (0..256)
        .map(|v| {
            let e = f64::from(v) / 255.0;
            if srgb {
                if e <= 0.04045 { e / 12.92 } else { ((e + 0.055) / 1.055).powf(2.4) }
            } else {
                e.powf(2.2)
            }
        })
        .collect();
    let white = f64::from(sdr_white) / 10_000.0;
    // BT.709 to BT.2020 (ITU-R BT.2087), by rows.
    const M: [[f64; 3]; 3] = [[0.627404, 0.329283, 0.043313], [0.069097, 0.919540, 0.011362], [0.016391, 0.088013, 0.895595]];
    for px in bgra.chunks_exact_mut(4) {
        let a = px[3];
        if a == 0 {
            continue;
        }
        let straight = |c: u8| decode[usize::from(((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8)];
        let rgb = [straight(px[2]), straight(px[1]), straight(px[0])];
        let out: Vec<u8> =
            M.iter().map(|row| (genoma_render::pq((row[0] * rgb[0] + row[1] * rgb[1] + row[2] * rgb[2]) * white) * f64::from(a)).round() as u8).collect();
        (px[2], px[1], px[0]) = (out[0], out[1], out[2]);
    }
}

/// Premultiplied BGRA, SDR, as a monitor with an ICC profile is sent it. For
/// a cursor plane.
fn profile_pixels(bgra: &mut [u8], profile: &Profile, srgb: bool) {
    // A pointer is a few colours: each worked out once.
    let mut known: HashMap<[u8; 4], [u8; 3]> = HashMap::new();
    for px in bgra.chunks_exact_mut(4) {
        let a = px[3];
        if a == 0 {
            continue;
        }
        let out = *known.entry([px[0], px[1], px[2], a]).or_insert_with(|| {
            let a = f32::from(a);
            let sent = profile.apply([px[2], px[1], px[0]].map(|c| (f32::from(c) / a).min(1.0)), srgb);
            sent.map(|v| (v * a).round() as u8)
        });
        (px[2], px[1], px[0]) = (out[0], out[1], out[2]);
    }
}

/// A connector's EDID, as its monitor gave it.
fn edid_of(drm: &DrmDevice, connector: connector::Handle) -> Option<Vec<u8>> {
    let id = property_value(drm, connector, "EDID").filter(|v| *v != 0)?;
    drm.get_property_blob(id).ok()
}

/// A property's value on a KMS object, by its name.
fn property_value<T: smithay::reexports::drm::control::ResourceHandle>(drm: &DrmDevice, object: T, name: &str) -> Option<u64> {
    let props = drm.get_properties(object).ok()?;
    props.iter().find_map(|(h, v)| drm.get_property(*h).ok().filter(|i| i.name().to_bytes() == name.as_bytes()).map(|_| *v))
}

/// A monitor's CRTC told to vary its refresh, or not, through Smithay's
/// surface: every flip it commits carries VRR_ENABLED as it holds it, so a
/// commit of Stroma's own beside it was undone at the next frame (Akusen's
/// first game on the terminal, 2026-12-01: "variable refresh on" in the
/// log, a fixed 165 Hz on the monitor).
fn set_vrr(o: &mut Out) {
    match o.surface.use_vrr(o.vrr_wanted) {
        Ok(()) => {
            o.vrr_on = o.vrr_wanted;
            log::info!("{}: variable refresh {}", o.screen.name, if o.vrr_on { "on" } else { "off" });
        }
        Err(e) => {
            log::warn!("{}: variable refresh left {} ({e})", o.screen.name, if o.vrr_on { "on" } else { "off" });
            o.vrr_capable = false;
            o.vrr_wanted = o.vrr_on;
        }
    }
}

/// How many flips that tear are refused in a row before no more are asked.
const TEARS_REFUSED: u8 = 8;

/// `fb` on the monitor now, not at its vertical blank: the legacy ioctl,
/// which asks for this alone of every driver that can tear (the atomic one
/// does since Linux 6.8). It waits for the buffer's own fences, and its end
/// is told as any other flip's.
fn torn(drm: &DrmDevice, o: &mut Out, fb: smithay::reexports::drm::control::framebuffer::Handle) -> bool {
    use smithay::reexports::drm::control::PageFlipFlags;
    match drm.page_flip(o.crtc, fb, PageFlipFlags::EVENT | PageFlipFlags::ASYNC, None) {
        Ok(()) => {
            o.tears_refused = 0;
            true
        }
        Err(e) => {
            o.tears_refused += 1;
            if o.tears_refused == TEARS_REFUSED {
                log::info!("{}: no tearing, its flips are refused ({e})", o.screen.name);
            }
            false
        }
    }
}

/// A connector's name as the kernel and the other compositors say it:
/// `DP-1`, `HDMI-A-1`, `eDP-1`.
/// A mode's refresh in mHz, exactly (DRM's own `vrefresh` is whole Hz).
fn mhz(mode: &Mode) -> i32 {
    smithay::output::Mode::from(*mode).refresh
}

fn period(mode: &Mode) -> Duration {
    Duration::from_secs_f64(1000.0 / f64::from(mhz(mode).max(1)))
}

fn specs(modes: &[Mode]) -> Vec<crate::heads::ModeSpec> {
    modes
        .iter()
        .map(|m| crate::heads::ModeSpec {
            size: (u32::from(m.size().0), u32::from(m.size().1)),
            refresh: mhz(m),
            preferred: m.mode_type().contains(ModeTypeFlags::PREFERRED),
        })
        .collect()
}

/// The mode to drive: of those of the size asked, the one nearest the
/// refresh asked, else the fastest (the preferred one when it is of that
/// size and no refresh is asked); else the preferred mode.
fn chosen(modes: &[Mode], asked: Option<ModeAsked>) -> Mode {
    let preferred = *modes.iter().find(|m| m.mode_type().contains(ModeTypeFlags::PREFERRED)).unwrap_or(&modes[0]);
    let Some(a) = asked else { return preferred };
    let sized: Vec<&Mode> = modes.iter().filter(|m| (u32::from(m.size().0), u32::from(m.size().1)) == a.size).collect();
    if sized.is_empty() {
        log::warn!("no {}x{} mode: the preferred one instead", a.size.0, a.size.1);
        return preferred;
    }
    match a.refresh {
        Some(r) => **sized.iter().min_by_key(|m| (mhz(m) - r).abs()).unwrap_or(&sized[0]),
        None if sized.contains(&&preferred) => preferred,
        None => **sized.iter().max_by_key(|m| mhz(m)).unwrap_or(&sized[0]),
    }
}

fn name_of(c: &connector::Info) -> String {
    format!("{}-{}", c.interface().as_str(), c.interface_id())
}

/// A CRTC one of the connector's encoders can drive, and no other monitor
/// uses.
fn crtc_for(drm: &DrmDevice, conn: &connector::Info, used: &[crtc::Handle]) -> Option<crtc::Handle> {
    let resources = drm.resource_handles().ok()?;
    conn.encoders()
        .iter()
        .filter_map(|e| drm.get_encoder(*e).ok())
        .flat_map(|e| resources.filter_crtcs(e.possible_crtcs()))
        .find(|c| !used.contains(c))
}

/// The monitor's buffer as Genoma's renderer takes it: one plane.
pub(crate) fn external(b: &Dmabuf) -> Result<genoma_render::external::Dmabuf, String> {
    let fd: OwnedFd = b.handles().next().ok_or("a buffer without planes")?.try_clone_to_owned().map_err(|e| e.to_string())?;
    let format = b.format();
    Ok(genoma_render::external::Dmabuf {
        fd,
        width: b.width(),
        height: b.height(),
        fourcc: format.code as u32,
        modifier: format.modifier.into(),
        stride: b.strides().next().unwrap_or(0),
        offset: b.offsets().next().unwrap_or(0),
    })
}

/// A touchpad, not a mouse.
fn is_touchpad(d: &input::Device) -> bool {
    d.config_tap_finger_count() > 0
}

/// A device set up as the config says; what it does not say, as libinput
/// has it for the device. A setting the device does not have is passed
/// over.
fn set_up(d: &mut input::Device, c: &stroma_config::Input) {
    use input::{AccelProfile, ClickMethod, DeviceCapability};
    use stroma_config as config;
    if !d.has_capability(DeviceCapability::Pointer) {
        return;
    }
    let touchpad = is_touchpad(d);
    let (speed, profile, natural, left) = if touchpad {
        let t = &c.touchpad;
        let _ = d.config_tap_set_enabled(t.tap);
        let _ = d.config_dwt_set_enabled(t.disable_while_typing);
        let click = t.click_method.map(|m| match m {
            config::ClickMethod::ButtonAreas => ClickMethod::ButtonAreas,
            config::ClickMethod::Clickfinger => ClickMethod::Clickfinger,
        });
        if let Some(m) = click.or_else(|| d.config_click_default_method()) {
            let _ = d.config_click_set_method(m);
        }
        (t.accel_speed, t.accel_profile, Some(t.natural_scroll), t.left_handed)
    } else {
        let m = &c.mouse;
        let middle = m.middle_emulation.unwrap_or_else(|| d.config_middle_emulation_default_enabled());
        let _ = d.config_middle_emulation_set_enabled(middle);
        (m.accel_speed, m.accel_profile, m.natural_scroll, m.left_handed)
    };
    if d.config_accel_is_available() {
        let speed = speed.map_or_else(|| d.config_accel_default_speed(), |s| s.clamp(-1.0, 1.0));
        let _ = d.config_accel_set_speed(speed);
        let profile = profile.map(|p| match p {
            config::AccelProfile::Adaptive => AccelProfile::Adaptive,
            config::AccelProfile::Flat => AccelProfile::Flat,
        });
        if let Some(p) = profile.or_else(|| d.config_accel_default_profile()) {
            let _ = d.config_accel_set_profile(p);
        }
    }
    let natural = natural.unwrap_or_else(|| d.config_scroll_default_natural_scroll_enabled());
    let _ = d.config_scroll_set_natural_scroll_enabled(natural);
    let left = left.unwrap_or_else(|| d.config_left_handed_default());
    let _ = d.config_left_handed_set(left);
    log::debug!("{}: {}, set up", d.name(), if touchpad { "a touchpad" } else { "a mouse" });
}

impl Tty {
    /// Every input device set up as the config now says.
    pub fn set_up_devices(&mut self, c: &stroma_config::Input) {
        for d in &mut self.devices {
            set_up(d, c);
        }
    }

    /// Every keyboard's lights (Caps, Num and Scroll Lock) as the keymap
    /// says: libinput lights them only when told, and Caps Lock worked
    /// with its light off (Akusen 2026-12-17).
    pub fn set_leds(&mut self, leds: smithay::input::keyboard::LedState) {
        for d in &mut self.devices {
            light(d, leds);
        }
    }
}

/// A keyboard's lights as the keymap says; nothing on other devices.
fn light(d: &mut input::Device, leds: smithay::input::keyboard::LedState) {
    if d.has_capability(input::DeviceCapability::Keyboard) {
        d.led_update(leds.into());
    }
}

/// A touch slot as a number: libinput's, or 0 for a device without slots.
fn touch_slot(slot: smithay::backend::input::TouchSlot) -> u32 {
    i32::from(slot).max(0) as u32
}

impl App {
    /// A point of a touch screen (0 to 2¹⁶ either way, across the panel
    /// as it stands) on its head: turned upright, then over its layout.
    fn on_touch_head(&self, x: f64, y: f64) -> (f64, f64) {
        let wanted = self.config.config().input.touch.map_to_output.as_deref();
        if let Some(at) = wanted.and_then(|n| self.on_mirror(n, (x / 65536.0, y / 65536.0))) {
            return at;
        }
        let h = &self.heads[self.touch_head()];
        let (w, ht) = (f64::from(h.size.0), f64::from(h.size.1));
        let (u, v) = crate::heads::upright_point(h.turn(), (x / 65536.0, y / 65536.0));
        if h.matched.is_some() {
            return crate::mirror::on_fitted(h, crate::heads::turned(h.mode, h.transform), (u, v));
        }
        (f64::from(h.at.0) + u * w, f64::from(h.at.1) + v * ht)
    }

    /// An event of libinput's, as Stroma's own input.
    fn tty_input(&mut self, event: InputEvent<LibinputInputBackend>) {
        if !matches!(self.backend, Backend::Tty(_)) {
            return;
        }
        let (w, h) = self.extent();
        let input = match event {
            InputEvent::Keyboard { event } => {
                let code = event.key_code().raw().saturating_sub(8);
                Input::Key { code, pressed: event.state() == KeyState::Pressed }
            }
            InputEvent::PointerMotion { event } => Input::Relative { dx: event.delta_x(), dy: event.delta_y(), ux: event.delta_x_unaccel(), uy: event.delta_y_unaccel() },
            InputEvent::PointerMotionAbsolute { event } => {
                let (x, y) = self.onto_heads(event.x_transformed(w as i32), event.y_transformed(h as i32));
                Input::Motion { x, y }
            }
            InputEvent::DeviceAdded { mut device } => {
                set_up(&mut device, &self.config.config().input);
                // A keyboard plugged in lit as the others are.
                if let Some(k) = self.server.seat.get_keyboard() {
                    light(&mut device, k.led_state());
                }
                if let Backend::Tty(t) = &mut self.backend {
                    t.devices.push(device);
                }
                return;
            }
            InputEvent::DeviceRemoved { device } => {
                if let Backend::Tty(t) = &mut self.backend {
                    t.devices.retain(|d| *d != device);
                }
                return;
            }
            // A touchpad's middle button is three fingers: tapped, pressed
            // with a whole pad's press, or its bottom's middle (libinput
            // tells them alike).
            InputEvent::PointerButton { event } if event.button_code() == 0x112 && is_touchpad(&event.device()) => {
                if event.state() == ButtonState::Released {
                    return;
                }
                Input::Tap { fingers: 3 }
            }
            InputEvent::GestureSwipeBegin { event } => Input::SwipeBegin { fingers: event.fingers() },
            InputEvent::GestureSwipeUpdate { event } => {
                use input::event::gesture::GestureEventCoordinates as Raw;
                Input::SwipeUpdate { dx: event.delta_x(), dy: event.delta_y(), ux: Raw::dx_unaccelerated(&event), uy: Raw::dy_unaccelerated(&event) }
            }
            InputEvent::GestureSwipeEnd { event } => Input::SwipeEnd { cancelled: event.cancelled() },
            InputEvent::GesturePinchBegin { event } => Input::PinchBegin { fingers: event.fingers() },
            InputEvent::GesturePinchUpdate { event } => Input::PinchUpdate { dx: event.delta_x(), dy: event.delta_y(), scale: event.scale(), rotation: event.rotation() },
            InputEvent::GesturePinchEnd { event } => Input::PinchEnd { cancelled: event.cancelled() },
            InputEvent::GestureHoldBegin { event } => Input::HoldBegin { fingers: event.fingers() },
            InputEvent::GestureHoldEnd { event } => Input::HoldEnd { cancelled: event.cancelled() },
            // Two fingers on a touchpad: told as fingers, and when they
            // lift (0), so what they scroll goes on by itself.
            InputEvent::PointerAxis { event } if event.source() == smithay::backend::input::AxisSource::Finger => {
                Input::Scroll { dx: event.amount(Axis::Horizontal), dy: event.amount(Axis::Vertical) }
            }
            InputEvent::PointerButton { event } => Input::Button { button: event.button_code(), pressed: event.state() == ButtonState::Pressed },
            // A touch screen's finger, on the head it lies on.
            InputEvent::TouchDown { event } => {
                let (x, y) = self.on_touch_head(event.x_transformed(1 << 16), event.y_transformed(1 << 16));
                Input::TouchDown { slot: touch_slot(event.slot()), x, y }
            }
            InputEvent::TouchMotion { event } => {
                let (x, y) = self.on_touch_head(event.x_transformed(1 << 16), event.y_transformed(1 << 16));
                Input::TouchMotion { slot: touch_slot(event.slot()), x, y }
            }
            InputEvent::TouchUp { event } => Input::TouchUp { slot: touch_slot(event.slot()) },
            // A pen, on the head the touch screen lies on, as the pointer:
            // its tip the left button (tablet-v2 for the clients that draw
            // with pressure is phase 6's).
            InputEvent::TabletToolAxis { event } => {
                let (x, y) = self.on_touch_head(event.x_transformed(1 << 16), event.y_transformed(1 << 16));
                Input::Motion { x, y }
            }
            InputEvent::TabletToolProximity { event } => {
                let (x, y) = self.on_touch_head(event.x_transformed(1 << 16), event.y_transformed(1 << 16));
                Input::Motion { x, y }
            }
            InputEvent::TabletToolTip { event } => {
                let (x, y) = self.on_touch_head(event.x_transformed(1 << 16), event.y_transformed(1 << 16));
                self.input(Input::Motion { x, y });
                Input::Button { button: 0x110, pressed: event.tip_state() == smithay::reexports::input::event::tablet_tool::TipState::Down }
            }
            InputEvent::TouchFrame { .. } => Input::TouchFrame,
            InputEvent::TouchCancel { .. } => Input::TouchCancel,
            InputEvent::PointerAxis { event } => {
                // Across first, then along: a touchpad scrolls both ways in
                // one event.
                let dx = event.amount(Axis::Horizontal).unwrap_or(0.0);
                let hsteps = event.amount_v120(Axis::Horizontal).unwrap_or(0.0) as i32;
                if dx != 0.0 || hsteps != 0 {
                    self.input(Input::HAxis { dx, steps: hsteps });
                }
                let dy = event.amount(Axis::Vertical).unwrap_or(0.0);
                let steps = event.amount_v120(Axis::Vertical).unwrap_or(0.0) as i32;
                if dy == 0.0 && steps == 0 {
                    return;
                }
                Input::Axis { dy, steps }
            }
            _ => return,
        };
        self.input(input);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The buffers in use stay; one the swapchain has dropped is let go of.
    #[test]
    fn a_buffer_not_drawn_for_long_is_let_go() {
        let mut kept = KeptBuffers::default();
        for id in 0..3 {
            assert!(kept.next_frame().is_empty());
            assert_eq!(kept.key((1, id)), None);
            kept.insert((1, id), 100 + id);
        }
        let mut gone = Vec::new();
        for n in 0..1000u64 {
            gone.extend(kept.next_frame().into_iter().map(|k| (n, k)));
            assert_eq!(kept.key((1, n % 2)), Some(100 + n % 2));
        }
        assert_eq!(gone, [(255, 102)]);
        let mut rest = kept.take();
        rest.sort_unstable();
        assert_eq!(rest, [100, 101]);
        assert!(kept.by_id.is_empty());
    }
}
