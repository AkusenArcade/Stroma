//! The screens themselves: Stroma as the session on a virtual terminal.
//! libseat gives it the seat (the GPU and the input devices, and the
//! terminal switching), udev finds the GPU, KMS drives a monitor and
//! libinput reads the keyboard and the pointer.
//!
//! Frames are drawn by Genoma into the monitor's own buffers (GBM, in a
//! format and modifier both the display engine and the renderer take) and
//! flipped at the monitor's vertical blank; the next is drawn once the last
//! is on screen. Phase 2, first step: one monitor, the first connected one
//! (or `STROMA_OUTPUT`, a connector's name: `DP-1`, `HDMI-A-1`), at its
//! preferred mode; Genoma waits for the GPU before the flip (implicit sync).
//!
//! Always there, whatever the configuration: Ctrl+Alt+F1…F12 switch
//! terminals, Ctrl+Alt+Backspace ends Stroma.

use std::{
    collections::HashMap,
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
            AbsolutePositionEvent, Axis, ButtonState, InputEvent, KeyState, KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent,
            PointerMotionEvent,
        },
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        session::{Event as SessionEvent, Session, libseat::LibSeatSession},
        udev,
    },
    reexports::{
        calloop::LoopHandle,
        drm::control::{AtomicCommitFlags, Device as _, ModeTypeFlags, atomic::AtomicModeReq, connector, crtc, property},
        input::Libinput,
        rustix::fs::OFlags,
    },
    utils::DeviceFd,
};
use stroma_ipc::Input;

use crate::{App, backend::Backend};

/// What the monitor driven is called and is.
pub struct Screen {
    pub name: String,
    pub make: String,
    pub model: String,
    /// Millimetres.
    pub physical: (i32, i32),
    pub size: (u32, u32),
    pub refresh: Duration,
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

pub struct Tty {
    session: LibSeatSession,
    drm: DrmDevice,
    /// The monitor's CRTC and connector, set back to plain colour each time
    /// the seat comes back (`plain_colour`).
    crtc: crtc::Handle,
    connector: connector::Handle,
    surface: GbmBufferedSurface<GbmAllocator<DrmDeviceFd>, ()>,
    libinput: Libinput,
    pub screen: Screen,
    /// Where the pointer is, kept here: libinput gives motion, not places.
    pointer: (f64, f64),
    wanted: bool,
    /// A frame queued and not yet on screen.
    waiting: bool,
    /// The seat is ours (not switched away from).
    active: bool,
    /// The monitor's buffers as the renderer keeps them, by the buffer's
    /// identity (its dma-buf's device and inode): imported once, not at
    /// every frame.
    kept: HashMap<(u64, u64), u64>,
    next_key: u64,
    /// A frame on the render thread: the buffer it draws into is queued
    /// when the renderer says it is done (`drawn`).
    drawing: bool,
    drawn: smithay::reexports::calloop::channel::Sender<Result<Duration, String>>,
}

impl Tty {
    pub fn open(events: &LoopHandle<'static, App>, mut seat: Seat, renderer: &genoma_render::Renderer) -> Result<Tty, String> {
        let fd = seat
            .session
            .open(&seat.card, OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK)
            .map_err(|e| format!("{}: {e}", seat.card.display()))?;
        let fd = DrmDeviceFd::new(DeviceFd::from(fd));
        let (mut drm, drm_events) = DrmDevice::new(fd.clone(), true).map_err(|e| format!("KMS: {e}"))?;
        let gbm = GbmDevice::new(fd.clone()).map_err(|e| format!("GBM: {e}"))?;

        // The monitor: STROMA_OUTPUT, else the first connected.
        let wanted = std::env::var("STROMA_OUTPUT").ok();
        let resources = drm.resource_handles().map_err(|e| e.to_string())?;
        let connected: Vec<connector::Info> = resources
            .connectors()
            .iter()
            .filter_map(|c| drm.get_connector(*c, true).ok())
            .filter(|c| c.state() == connector::State::Connected && !c.modes().is_empty())
            .collect();
        for c in &connected {
            log::info!("monitor {}: {} modes", name_of(c), c.modes().len());
        }
        let conn = match &wanted {
            Some(w) => connected.iter().find(|c| &name_of(c) == w),
            None => connected.first(),
        }
        .ok_or_else(|| format!("no monitor{}", wanted.map(|w| format!(" {w}")).unwrap_or_default()))?
        .clone();
        let mode = *conn.modes().iter().find(|m| m.mode_type().contains(ModeTypeFlags::PREFERRED)).unwrap_or(&conn.modes()[0]);
        let crtc = crtc_for(&drm, &conn).ok_or("no CRTC free for the monitor")?;
        plain_colour(&drm, crtc, conn.handle());
        let drm_surface = drm.create_surface(crtc, mode, &[conn.handle()]).map_err(|e| format!("KMS surface: {e}"))?;
        let allocator = GbmAllocator::new(gbm, GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT);
        let formats = renderer.formats().into_iter().map(|(code, modifier)| Format {
            code: Fourcc::try_from(code).unwrap_or(Fourcc::Xrgb8888),
            modifier: Modifier::from(modifier),
        });
        let surface = GbmBufferedSurface::new(drm_surface, allocator, &[Fourcc::Xrgb8888, Fourcc::Argb8888], formats)
            .map_err(|e| format!("buffers for the monitor: {e}"))?;
        let (w, h) = mode.size();
        let refresh = Duration::from_secs_f64(1.0 / f64::from(mode.vrefresh().max(1)));
        let (pw, ph) = conn.size().unwrap_or((0, 0));
        let screen = Screen {
            name: name_of(&conn),
            make: "Unknown".into(),
            model: "Unknown".into(),
            physical: (pw as i32, ph as i32),
            size: (u32::from(w), u32::from(h)),
            refresh,
        };
        log::info!("{}: {}x{} at {} Hz", screen.name, w, h, mode.vrefresh());

        // The frame on screen: the next may be drawn.
        events
            .insert_source(drm_events, |event, _, app: &mut App| match event {
                DrmEvent::VBlank(_) => {
                    if let Backend::Tty(t) = &mut app.backend {
                        if let Err(e) = t.surface.frame_submitted() {
                            log::warn!("flip: {e}");
                        }
                        t.waiting = false;
                    }
                }
                DrmEvent::Error(e) => log::error!("KMS: {e}"),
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
                        // The compositor on the other terminal may have put
                        // the monitor in HDR again.
                        plain_colour(&t.drm, t.crtc, t.connector);
                        t.surface.reset_buffers();
                        // Buffers made again: the old ones let go of.
                        for (_, key) in t.kept.drain() {
                            app.renderer.forget_target(key);
                        }
                        t.active = true;
                        t.waiting = false;
                        t.wanted = true;
                        app.layers_dirty = true;
                    }
                }
            })
            .map_err(|e| e.to_string())?;

        // A frame the render thread has finished: its buffer to the monitor,
        // at the next vertical blank. The loop went on meanwhile.
        let (drawn, finished) = smithay::reexports::calloop::channel::channel::<Result<Duration, String>>();
        events
            .insert_source(finished, |event, _, app: &mut App| {
                let smithay::reexports::calloop::channel::Event::Msg(result) = event else { return };
                let Backend::Tty(t) = &mut app.backend else { return };
                t.drawing = false;
                match result {
                    // Switched away meanwhile: the buffers are made again
                    // when the seat comes back.
                    Ok(_) if !t.active => {}
                    Ok(_) => match t.surface.queue_buffer(None, None, ()) {
                        Ok(()) => t.waiting = true,
                        Err(e) => log::error!("frame: {e}"),
                    },
                    Err(e) => log::error!("frame: {e}"),
                }
            })
            .map_err(|e| e.to_string())?;

        let connector = conn.handle();
        Ok(Tty {
            session: seat.session,
            drm,
            crtc,
            connector,
            surface,
            libinput,
            pointer: (f64::from(w) / 2.0, f64::from(h) / 2.0),
            screen,
            wanted: true,
            waiting: false,
            active: true,
            kept: HashMap::new(),
            next_key: 0,
            drawing: false,
            drawn,
        })
    }

    pub fn redraw(&mut self) {
        self.wanted = true;
    }

    pub fn idle(&mut self) {
        self.wanted = false;
    }

    pub fn ready(&self) -> bool {
        self.active && self.wanted && !self.waiting && !self.drawing
    }

    pub fn presented(&mut self) {
        self.wanted = false;
    }

    /// `list` drawn into the monitor's next buffer on the render thread;
    /// queued for the next vertical blank once drawn. Stroma's loop does
    /// not wait for the GPU: on Akusen's terminal it did, every frame, and
    /// with a large surface opening (the launcher) input fell behind
    /// ("your system is too slow") and the GPU ran out of memory.
    pub fn draw(&mut self, renderer: &genoma_render::Renderer, list: genoma_render::DrawList) -> Result<(), String> {
        let (buffer, _age) = self.surface.next_buffer().map_err(|e| e.to_string())?;
        let id = {
            let fd = buffer.handles().next().ok_or("a buffer without planes")?;
            let st = smithay::reexports::rustix::fs::fstat(fd).map_err(|e| e.to_string())?;
            (st.st_dev as u64, st.st_ino as u64)
        };
        let key = match self.kept.get(&id) {
            Some(k) => *k,
            None => {
                self.next_key += 1;
                let k = (0x5754 << 48) | self.next_key;
                renderer.keep_target(k, external(&buffer)?)?;
                self.kept.insert(id, k);
                log::debug!("monitor buffer {k:#x} kept ({} in all)", self.kept.len());
                k
            }
        };
        self.drawing = true;
        let drawn = self.drawn.clone();
        renderer.draw_kept(key, list, move |r| {
            let _ = drawn.send(r);
        });
        Ok(())
    }

    pub fn change_vt(&mut self, vt: i32) {
        if let Err(e) = self.session.change_vt(vt) {
            log::warn!("terminal {vt}: {e}");
        }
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

/// A connector's name as the kernel and the other compositors say it:
/// `DP-1`, `HDMI-A-1`, `eDP-1`.
fn name_of(c: &connector::Info) -> String {
    format!("{}-{}", c.interface().as_str(), c.interface_id())
}

/// A CRTC one of the connector's encoders can drive.
fn crtc_for(drm: &DrmDevice, conn: &connector::Info) -> Option<crtc::Handle> {
    let resources = drm.resource_handles().ok()?;
    conn.encoders()
        .iter()
        .filter_map(|e| drm.get_encoder(*e).ok())
        .flat_map(|e| resources.filter_crtcs(e.possible_crtcs()))
        .next()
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

impl App {
    /// An event of libinput's, as Stroma's own input.
    fn tty_input(&mut self, event: InputEvent<LibinputInputBackend>) {
        let Backend::Tty(t) = &mut self.backend else { return };
        let (w, h) = (f64::from(t.screen.size.0), f64::from(t.screen.size.1));
        let input = match event {
            InputEvent::Keyboard { event } => {
                let code = event.key_code().raw().saturating_sub(8);
                Input::Key { code, pressed: event.state() == KeyState::Pressed }
            }
            InputEvent::PointerMotion { event } => {
                t.pointer = ((t.pointer.0 + event.delta_x()).clamp(0.0, w - 1.0), (t.pointer.1 + event.delta_y()).clamp(0.0, h - 1.0));
                Input::Motion { x: t.pointer.0, y: t.pointer.1 }
            }
            InputEvent::PointerMotionAbsolute { event } => {
                t.pointer = (event.x_transformed(w as i32), event.y_transformed(h as i32));
                Input::Motion { x: t.pointer.0, y: t.pointer.1 }
            }
            InputEvent::PointerButton { event } => Input::Button { button: event.button_code(), pressed: event.state() == ButtonState::Pressed },
            InputEvent::PointerAxis { event } => {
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
