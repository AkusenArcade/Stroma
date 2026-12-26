//! Screen casts: what the portal (crate::portal) starts, as PipeWire video
//! streams Stroma drives. A monitor's stream takes a frame each time the
//! monitor draws one (at most as often as its consumer asked); a window's,
//! each time the window shows a new picture, at its own size, hidden or
//! not: a window being cast is told to draw at the stream's pace even when
//! no monitor shows it (questions.md, round 7: hidden windows at 60 fps).
//!
//! A monitor's frame is copied from the one its screen was just sent, and
//! several casts of one source share one drawing: what OBS does with a
//! monitor in four scenes costs four copies, not the desktop drawn five
//! times over (crate::casting). What has no frame to copy is drawn.
//!
//! Frames go into linear GBM buffers kept as the renderer's targets, as a
//! terminal's monitor's are (crate::into), and are handed to PipeWire once
//! the GPU has finished them: as DMA-BUFs to who takes them
//! (OBS, browsers), else copied into shared memory.

use std::{
    cell::RefCell,
    collections::HashMap,
    io::Cursor,
    os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd},
    rc::Rc,
    time::{Duration, Instant},
};

use genoma_render::DrawList;
use pipewire::{
    context::ContextRc,
    core::CoreRc,
    main_loop::MainLoopRc,
    properties::PropertiesBox,
    spa::{
        self,
        buffer::DataType,
        param::{
            ParamType,
            format::{FormatProperties, MediaSubtype, MediaType},
            format_utils::parse_format,
            video::{VideoFormat, VideoInfoRaw},
        },
        pod::{self, ChoiceValue, Pod, Property, PropertyFlags, serialize::PodSerializer},
        sys::*,
        utils::{Choice, ChoiceEnum, ChoiceFlags, Direction, Fraction, Rectangle, SpaTypes},
    },
    stream::{StreamFlags, StreamListener, StreamRc, StreamState},
    sys::pw_buffer,
};
use smithay::{
    backend::allocator::{
        Allocator, Fourcc, Modifier,
        dmabuf::AsDmabuf,
        gbm::{GbmAllocator, GbmBuffer},
    },
    reexports::calloop::{
        self, Interest, LoopHandle, Mode, PostAction,
        channel::{Channel, Sender},
        generic::Generic,
    },
};
use stroma_space::WindowId;

use crate::App;

/// What a cast shows.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// A monitor, by its head's name.
    Monitor(String),
    Window(WindowId),
    /// A room, shown or not: its monitor's wallpaper and its windows.
    Room(stroma_space::RoomId),
}

/// What the PipeWire side tells Stroma's loop.
pub enum Event {
    /// A stream has its node: its Start can be answered.
    Node { cast: u64, node: u32 },
    /// Streaming: its first frame wanted now.
    Streaming { cast: u64 },
    /// Its consumer went, or it broke.
    Stop { cast: u64 },
    /// A frame drawn on the render thread: queued once the GPU has done
    /// (`fence`), or copied first (shared memory). `copied`: from a frame
    /// drawn for somebody else, not drawn for it.
    Drawn { cast: u64, key: u64, fence: Option<OwnedFd>, copied: bool },
}

/// PipeWire, connected once the first cast starts, its loop run inside
/// Stroma's.
pub struct PipeWire {
    _context: ContextRc,
    core: CoreRc,
    pub(crate) events: Sender<Event>,
}

struct LoopFd(MainLoopRc);

impl AsFd for LoopFd {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.loop_().fd()
    }
}

impl PipeWire {
    pub fn connect(handle: &LoopHandle<'static, App>) -> Result<PipeWire, String> {
        let main_loop = MainLoopRc::new(None).map_err(|e| format!("PipeWire's loop: {e}"))?;
        let context = ContextRc::new(&main_loop, None).map_err(|e| format!("PipeWire's context: {e}"))?;
        let core = context.connect_rc(None).map_err(|e| format!("PipeWire: {e}"))?;
        handle
            .insert_source(Generic::new(LoopFd(main_loop), Interest::READ, Mode::Level), |_, l, _| {
                l.0.loop_().iterate(pipewire::loop_::Timeout::Finite(Duration::ZERO));
                Ok(PostAction::Continue)
            })
            .map_err(|e| e.to_string())?;
        let (events, received): (Sender<Event>, Channel<Event>) = calloop::channel::channel();
        handle
            .insert_source(received, |e, _, app: &mut App| {
                if let calloop::channel::Event::Msg(e) = e {
                    app.cast_event(e);
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(PipeWire { _context: context, core, events })
    }
}

/// How the frames are handed over, as negotiated.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    Dmabuf,
    Shm,
}

/// A buffer of the stream's: the GBM buffer drawn into, kept by the
/// renderer under `key`; and, for shared memory, the memory it is copied
/// into.
struct Buf {
    gbm: GbmBuffer,
    key: u64,
    /// Its own size: the stream's when it was made, which the source may
    /// have left since.
    size: (u32, u32),
    /// Kept by the renderer: done by Stroma's loop, at its first frame.
    kept: bool,
    /// The DMA-BUF handed to PipeWire, held open as long as the buffer.
    _dmabuf: Option<smithay::backend::allocator::dmabuf::Dmabuf>,
    shm: Option<Shm>,
}

struct Shm {
    _fd: OwnedFd,
    map: *mut u8,
    len: usize,
}

impl Drop for Shm {
    fn drop(&mut self) {
        // SAFETY: the mapping made in `add_buffer`, of this length.
        unsafe { libc::munmap(self.map.cast(), self.len) };
    }
}

/// What the PipeWire callbacks share with the cast.
struct Inner {
    /// The source's size, offered to the consumer.
    size: (u32, u32),
    /// The size the consumer took last: its buffers'. Until it is the
    /// source's no frame is drawn.
    agreed: (u32, u32),
    way: Option<Way>,
    streaming: bool,
    node: Option<u32>,
    /// The least time between two frames the consumer wants.
    interval: Duration,
    buffers: HashMap<usize, Buf>,
    allocator: GbmAllocator<OwnedFd>,
    /// Renderer targets of buffers the stream dropped, let go of by
    /// Stroma's loop.
    forget: Vec<u64>,
}

pub struct Cast {
    pub id: u64,
    pub session: String,
    pub source: Source,
    pub cursor: bool,
    /// The pointer sent beside the picture (cursor mode 4), and where it
    /// is now.
    pub meta_cursor: bool,
    pub pointer: Option<CursorMeta>,
    // The listener goes before the stream.
    _listener: StreamListener<()>,
    stream: StreamRc,
    inner: Rc<RefCell<Inner>>,
    /// When its next frame is due, at the pace its consumer asked; none:
    /// now.
    due: Option<Instant>,
    sequence: u64,
    /// Frames handed over that were copied (`Event::Drawn`).
    pub copied: u64,
    /// Frames drawn and not yet handed over.
    in_flight: usize,
    /// A new picture of its window waits to be cast.
    pub dirty: bool,
    /// Times in a row its consumer held every buffer.
    starved: u32,
}

/// The renderer's owner (`keep_target`) a cast's buffers draw as.
pub fn owner(cast: u64) -> u32 {
    0x02_0000 | (cast as u32 & 0xffff)
}

/// When the frame after one drawn `now` is due. The beat is kept, not
/// counted from each frame: a screen at 165 Hz cast at 60 takes a frame
/// each third refresh, or each second one, 60 in a second; counted from
/// the last it was always the third, 55 of them, and a recording at 60
/// showed one twice every few.
fn next_due(due: Option<Instant>, now: Instant, interval: Duration) -> Instant {
    due.map(|d| d + interval).filter(|d| *d > now).unwrap_or(now + interval)
}

/// How long to leave a consumer that holds every buffer, the `times`-th
/// time in a row: its own pace at first, then twice as long each time, to
/// half a second. A screen is drawn again to ask, and one at rest is not to
/// be at every refresh for a program that has stopped taking frames.
fn starved_for(times: u32, interval: Duration) -> Duration {
    (interval.max(Duration::from_millis(16)) * (1 << times.saturating_sub(1).min(5))).min(Duration::from_millis(500))
}

/// What the consumer is offered: BGRx (the renderer's XRGB8888) at this
/// size, as DMA-BUFs (linear) or, failing that, shared memory; at most at
/// `max_hz`, as often as frames come.
fn formats(size: (u32, u32), max_hz: u32) -> Vec<Vec<u8>> {
    let object = |modifier: bool| {
        let mut props = vec![
            pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
            pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
            pod::property!(FormatProperties::VideoFormat, Id, VideoFormat::BGRx),
            pod::property!(FormatProperties::VideoSize, Rectangle, Rectangle { width: size.0, height: size.1 }),
            pod::property!(FormatProperties::VideoFramerate, Fraction, Fraction { num: 0, denom: 1 }),
            pod::property!(
                FormatProperties::VideoMaxFramerate,
                Choice,
                Range,
                Fraction,
                Fraction { num: max_hz, denom: 1 },
                Fraction { num: 1, denom: 1 },
                Fraction { num: max_hz, denom: 1 }
            ),
        ];
        if modifier {
            props.push(Property {
                key: FormatProperties::VideoModifier.as_raw(),
                flags: PropertyFlags::MANDATORY,
                value: pod::Value::Choice(ChoiceValue::Long(Choice(ChoiceFlags::empty(), ChoiceEnum::Enum { default: 0, alternatives: vec![0] }))),
            });
        }
        pod::Object { type_: SpaTypes::ObjectParamFormat.as_raw(), id: ParamType::EnumFormat.as_raw(), properties: props }
    };
    [object(true), object(false)].into_iter().map(serialize).collect()
}

fn serialize(object: pod::Object) -> Vec<u8> {
    let mut bytes = Vec::new();
    PodSerializer::serialize(Cursor::new(&mut bytes), &pod::Value::Object(object)).expect("a pod");
    bytes
}

fn pods(bytes: &[Vec<u8>]) -> Vec<&Pod> {
    bytes.iter().map(|b| Pod::from_bytes(b).expect("a pod")).collect()
}

/// The largest pointer picture sent as metadata, a side.
pub const CURSOR_MAX: u32 = 128;
/// The cursor metadata's room: where it is, then its picture.
const CURSOR_META: usize = std::mem::size_of::<spa_meta_cursor>() + std::mem::size_of::<spa_meta_bitmap>() + (CURSOR_MAX * CURSOR_MAX * 4) as usize;

/// The pointer as a cast's metadata (the portal's cursor mode 4): where
/// it is from the source's corner, its hotspot and its picture (straight
/// RGBA, at most CURSOR_MAX a side); None when it is not over the source.
#[derive(Clone)]
pub struct CursorMeta {
    pub at: (i32, i32),
    pub hot: (i32, i32),
    pub size: (u32, u32),
    pub pixels: std::sync::Arc<Vec<u8>>,
}

/// The buffers and the header the stream wants, for this way; the
/// pointer's room when it goes as metadata.
fn buffer_params(way: Way, size: (u32, u32), meta_cursor: bool) -> Vec<Vec<u8>> {
    let stride = size.0 as i32 * 4;
    let data = match way {
        Way::Dmabuf => 1 << DataType::DmaBuf.as_raw(),
        Way::Shm => 1 << DataType::MemFd.as_raw(),
    };
    let buffers = pod::object!(
        SpaTypes::ObjectParamBuffers,
        ParamType::Buffers,
        Property::new(SPA_PARAM_BUFFERS_buffers, pod::Value::Choice(ChoiceValue::Int(Choice(ChoiceFlags::empty(), ChoiceEnum::Range { default: 4, min: 2, max: 8 })))),
        Property::new(SPA_PARAM_BUFFERS_blocks, pod::Value::Int(1)),
        Property::new(SPA_PARAM_BUFFERS_size, pod::Value::Int(stride * size.1 as i32)),
        Property::new(SPA_PARAM_BUFFERS_stride, pod::Value::Int(stride)),
        Property::new(SPA_PARAM_BUFFERS_dataType, pod::Value::Choice(ChoiceValue::Int(Choice(ChoiceFlags::empty(), ChoiceEnum::Flags { default: data, flags: vec![data] })))),
    );
    let header = pod::object!(
        SpaTypes::ObjectParamMeta,
        ParamType::Meta,
        Property::new(SPA_PARAM_META_type, pod::Value::Id(spa::utils::Id(SPA_META_Header))),
        Property::new(SPA_PARAM_META_size, pod::Value::Int(std::mem::size_of::<spa_meta_header>() as i32)),
    );
    let mut params = vec![serialize(buffers), serialize(header)];
    if meta_cursor {
        params.push(serialize(pod::object!(
            SpaTypes::ObjectParamMeta,
            ParamType::Meta,
            Property::new(SPA_PARAM_META_type, pod::Value::Id(spa::utils::Id(SPA_META_Cursor))),
            Property::new(SPA_PARAM_META_size, pod::Value::Int(CURSOR_META as i32)),
        )));
    }
    params
}

static NEXT_KEY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

impl Cast {
    /// A stream of `size`, connected and waiting for its consumer.
    #[allow(clippy::too_many_arguments)]
    pub fn start(pw: &PipeWire, renderer: &genoma_render::Renderer, id: u64, session: String, source: Source, cursor: bool, meta_cursor: bool, size: (u32, u32), max_hz: u32) -> Result<Cast, String> {
        let allocator = crate::into::allocator(renderer)?;
        let mut props = PropertiesBox::new();
        props.insert("media.class", "Video/Source");
        props.insert("node.name", "stroma-cast");
        let stream = StreamRc::new(pw.core.clone(), "stroma-cast", props).map_err(|e| format!("a stream: {e}"))?;
        let inner = Rc::new(RefCell::new(Inner {
            size,
            agreed: size,
            way: None,
            streaming: false,
            node: None,
            interval: Duration::ZERO,
            buffers: HashMap::new(),
            allocator,
            forget: Vec::new(),
        }));
        let events = pw.events.clone();
        let listener = stream
            .add_local_listener_with_user_data(())
            .state_changed({
                let inner = inner.clone();
                let events = events.clone();
                move |stream, (), old, new| {
                    log::debug!("cast {id}: {old:?} → {new:?}");
                    let mut inner = inner.borrow_mut();
                    match new {
                        StreamState::Paused => {
                            if inner.node.is_none() {
                                let node = stream.node_id();
                                inner.node = Some(node);
                                let _ = events.send(Event::Node { cast: id, node });
                            }
                            inner.streaming = false;
                        }
                        StreamState::Streaming => {
                            inner.streaming = true;
                            let _ = events.send(Event::Streaming { cast: id });
                        }
                        StreamState::Error(e) => {
                            log::warn!("cast {id}: {e}");
                            let _ = events.send(Event::Stop { cast: id });
                        }
                        StreamState::Unconnected => {
                            if inner.node.is_some() {
                                let _ = events.send(Event::Stop { cast: id });
                            }
                        }
                        StreamState::Connecting => {}
                    }
                }
            })
            .param_changed({
                let inner = inner.clone();
                move |stream, (), kind, pod| {
                    if ParamType::from_raw(kind) != ParamType::Format {
                        return;
                    }
                    let Some(pod) = pod else { return };
                    let Ok((MediaType::Video, MediaSubtype::Raw)) = parse_format(pod) else { return };
                    let mut format = VideoInfoRaw::new();
                    if format.parse(pod).is_err() {
                        return;
                    }
                    let has_modifier = pod.as_object().is_ok_and(|o| o.find_prop(spa::utils::Id(FormatProperties::VideoModifier.as_raw())).is_some());
                    let way = if has_modifier { Way::Dmabuf } else { Way::Shm };
                    let max = format.max_framerate();
                    let mut inner = inner.borrow_mut();
                    inner.interval = if max.num > 0 { Duration::from_secs_f64(f64::from(max.denom) / f64::from(max.num)) } else { Duration::ZERO };
                    inner.way = Some(way);
                    let size = (format.size().width, format.size().height);
                    log::info!("cast {id}: {}×{} as {way:?}, at most {}/{} a second", size.0, size.1, max.num, max.denom);
                    inner.agreed = size;
                    let params = buffer_params(way, size, meta_cursor);
                    let mut params = pods(&params);
                    if let Err(e) = stream.update_params(&mut params) {
                        log::warn!("cast {id}: buffers not asked: {e}");
                    }
                }
            })
            .add_buffer({
                let inner = inner.clone();
                let events = events.clone();
                move |_, (), buffer| {
                    let mut inner = inner.borrow_mut();
                    let (Some(way), size) = (inner.way, inner.agreed) else { return };
                    let made = (|| -> Result<Buf, String> {
                        let gbm = inner.allocator.create_buffer(size.0, size.1, Fourcc::Xrgb8888, &[Modifier::Linear]).map_err(|e| e.to_string())?;
                        let dmabuf = gbm.export().map_err(|e| e.to_string())?;
                        let key = (0x5756 << 48) | NEXT_KEY.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let stride = smithay::backend::allocator::dmabuf::Dmabuf::strides(&dmabuf).next().unwrap_or(size.0 * 4);
                        // SAFETY: the buffer PipeWire made for this stream,
                        // one data block (blocks = 1), filled in here.
                        unsafe {
                            let spa = (*buffer).buffer;
                            let data = &mut *(*spa).datas;
                            let chunk = &mut *data.chunk;
                            match way {
                                Way::Dmabuf => {
                                    let fd = smithay::backend::allocator::dmabuf::Dmabuf::handles(&dmabuf).next().ok_or("no plane")?;
                                    data.type_ = DataType::DmaBuf.as_raw();
                                    data.fd = i64::from(fd.as_raw_fd());
                                    // Linear: who reads it on the CPU maps it.
                                    data.flags = SPA_DATA_FLAG_READABLE | SPA_DATA_FLAG_MAPPABLE;
                                    data.mapoffset = 0;
                                    data.maxsize = stride * size.1;
                                    chunk.offset = 0;
                                    chunk.stride = stride as i32;
                                    chunk.size = 0;
                                    Ok(Buf { gbm, key, size, kept: false, _dmabuf: Some(dmabuf), shm: None })
                                }
                                Way::Shm => {
                                    let len = (size.0 * 4 * size.1) as usize;
                                    let fd = rustix::fs::memfd_create(c"stroma-cast", rustix::fs::MemfdFlags::CLOEXEC).map_err(|e| e.to_string())?;
                                    rustix::fs::ftruncate(&fd, len as u64).map_err(|e| e.to_string())?;
                                    let map = libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, fd.as_raw_fd(), 0);
                                    if map == libc::MAP_FAILED {
                                        return Err("mmap".into());
                                    }
                                    data.type_ = DataType::MemFd.as_raw();
                                    data.fd = i64::from(fd.as_raw_fd());
                                    data.flags = SPA_DATA_FLAG_READABLE | SPA_DATA_FLAG_MAPPABLE;
                                    data.mapoffset = 0;
                                    data.maxsize = len as u32;
                                    data.data = std::ptr::null_mut();
                                    chunk.offset = 0;
                                    chunk.stride = (size.0 * 4) as i32;
                                    chunk.size = 0;
                                    Ok(Buf { gbm, key, size, kept: false, _dmabuf: None, shm: Some(Shm { _fd: fd, map: map.cast(), len }) })
                                }
                            }
                        }
                    })();
                    match made {
                        Ok(b) => {
                            log::debug!("cast {id}: buffer {} made ({way:?})", inner.buffers.len() + 1);
                            inner.buffers.insert(buffer as usize, b);
                        }
                        Err(e) => {
                            log::warn!("cast {id}: a buffer not made: {e}");
                            let _ = events.send(Event::Stop { cast: id });
                        }
                    }
                }
            })
            .remove_buffer({
                let inner = inner.clone();
                move |_, (), buffer| {
                    let mut inner = inner.borrow_mut();
                    if let Some(b) = inner.buffers.remove(&(buffer as usize))
                        && b.kept
                    {
                        inner.forget.push(b.key);
                    }
                }
            })
            .register()
            .map_err(|e| format!("the stream's listener: {e}"))?;
        let params = formats(size, max_hz.max(1));
        let mut params = pods(&params);
        stream
            .connect(Direction::Output, None, StreamFlags::DRIVER | StreamFlags::ALLOC_BUFFERS, &mut params)
            .map_err(|e| format!("the stream not connected: {e}"))?;
        Ok(Cast { id, session, source, cursor, meta_cursor, pointer: None, _listener: listener, stream, inner, due: None, sequence: 0, copied: 0, in_flight: 0, dirty: true, starved: 0 })
    }

    pub fn size(&self) -> (u32, u32) {
        self.inner.borrow().size
    }

    /// Whether its consumer takes frames now: not while it has yet to take
    /// the size its source has become.
    pub fn streaming(&self) -> bool {
        let inner = self.inner.borrow();
        inner.streaming && inner.way.is_some() && inner.agreed == inner.size
    }

    /// Whether a frame may be drawn now: streaming, a buffer to spare, and
    /// due at the consumer's pace.
    pub fn wants_frame(&self, now: Instant) -> bool {
        self.streaming() && self.in_flight < 2 && self.due.is_none_or(|d| now + Duration::from_micros(500) >= d)
    }

    /// How long until a frame it could not take may be drawn.
    pub fn wait(&self, now: Instant) -> Duration {
        self.due.map_or(Duration::ZERO, |d| d.saturating_duration_since(now)).max(Duration::from_millis(2))
    }

    /// Whether its last frame found no buffer free, and when to try again.
    pub fn starved(&self) -> Option<Duration> {
        (self.starved > 0).then(|| starved_for(self.starved, self.inner.borrow().interval))
    }

    /// Frames handed over so far.
    pub fn frames(&self) -> u64 {
        self.sequence
    }

    /// Its stream begins again: a frame wanted at once.
    pub fn start_over(&mut self) {
        self.dirty = true;
        self.due = None;
    }

    /// `list` put into a free buffer of the stream's: copied from the last
    /// frame of the first of the owners `from` that has it, drawn if none
    /// does (`Renderer::copy_kept`). Told back to Stroma's loop once
    /// submitted (crate::cast::Event::Drawn).
    pub fn draw(&mut self, renderer: &genoma_render::Renderer, list: DrawList, from: Vec<u32>, events: &Sender<Event>, now: Instant) -> bool {
        self.let_go(renderer);
        // SAFETY: the stream's own buffer, given back by queueing it.
        let buffer = unsafe { self.stream.dequeue_raw_buffer() };
        if buffer.is_null() {
            // Still owed this picture: it may be the last before a rest.
            self.dirty = true;
            self.starved += 1;
            return false;
        }
        self.starved = 0;
        let mut inner = self.inner.borrow_mut();
        let Some(b) = inner.buffers.get_mut(&(buffer as usize)) else {
            drop(inner);
            // SAFETY: dequeued above, unused: given back as it is.
            unsafe { self.stream.queue_raw_buffer(buffer) };
            return false;
        };
        if !b.kept {
            let kept = b.gbm.export().map_err(|e| e.to_string()).and_then(|d| crate::backend::tty::external(&d)).and_then(|d| renderer.keep_target(b.key, d, owner(self.id)));
            if let Err(e) = kept {
                log::warn!("cast {}: a buffer not drawn into: {e}", self.id);
                drop(inner);
                // SAFETY: as above.
                unsafe { self.stream.queue_raw_buffer(buffer) };
                return false;
            }
            b.kept = true;
        }
        let (key, way) = (b.key, inner.way);
        let (cast, events) = (self.id, events.clone());
        renderer.copy_kept(key, from, list, way == Some(Way::Dmabuf), move |r| {
            let (fence, copied) = r.unwrap_or_else(|e| {
                log::warn!("cast {cast}: {e}");
                (None, false)
            });
            let _ = events.send(Event::Drawn { cast, key, fence, copied });
        });
        self.due = Some(next_due(self.due, now, inner.interval));
        drop(inner);
        self.in_flight += 1;
        self.dirty = false;
        true
    }

    /// A frame drawn: copied if it goes by shared memory, stamped and
    /// handed over. A buffer the stream has dropped meanwhile is not: known
    /// by its key, as the stream uses the same places again for its next
    /// buffers.
    pub fn hand_over(&mut self, key: u64) {
        self.in_flight = self.in_flight.saturating_sub(1);
        let mut inner = self.inner.borrow_mut();
        let Some((buffer, b)) = inner.buffers.iter_mut().find(|(_, b)| b.key == key) else { return };
        // The source may have another size since it was drawn.
        let size = b.size;
        let ptr = *buffer as *mut pw_buffer;
        // SAFETY: a buffer of this stream's, still held (it is in
        // `buffers`), dequeued by `draw`.
        unsafe {
            let spa = (*ptr).buffer;
            let data = &mut *(*spa).datas;
            let chunk = &mut *data.chunk;
            match &b.shm {
                Some(shm) => {
                    let len = shm.len;
                    let dst = std::slice::from_raw_parts_mut(shm.map, len);
                    let copied = b
                        .gbm
                        .export()
                        .ok()
                        .map(|d| smithay::backend::allocator::dmabuf::Dmabuf::strides(&d).next().unwrap_or(size.0 * 4) as usize)
                        .and_then(|stride| {
                            let bo: &mut smithay::reexports::gbm::BufferObject<()> = &mut b.gbm;
                            bo.map(0, 0, size.0, size.1, |m| {
                                let src = m.buffer();
                                let row = size.0 as usize * 4;
                                for y in 0..size.1 as usize {
                                    dst[y * row..(y + 1) * row].copy_from_slice(&src[y * stride..y * stride + row]);
                                }
                            })
                            .ok()
                        });
                    chunk.size = if copied.is_some() { len as u32 } else { 0 };
                    chunk.stride = (size.0 * 4) as i32;
                }
                // OBS takes a size of 0 for no frame.
                None => chunk.size = 1,
            }
            chunk.offset = 0;
            chunk.flags = SPA_CHUNK_FLAG_NONE as i32;
            self.sequence = self.sequence.wrapping_add(1);
            let header = spa_buffer_find_meta_data(spa, SPA_META_Header, std::mem::size_of::<spa_meta_header>()).cast::<spa_meta_header>();
            if !header.is_null() {
                let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
                libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts);
                (*header).pts = ts.tv_sec * 1_000_000_000 + ts.tv_nsec;
                (*header).flags = 0;
                (*header).seq = self.sequence;
                (*header).dts_offset = 0;
            }
            if self.meta_cursor {
                write_cursor(spa, self.pointer.as_ref());
            }
        }
        drop(inner);
        // SAFETY: as above.
        unsafe { self.stream.queue_raw_buffer(ptr) };
        if self.sequence % 100 == 0 {
            log::debug!("cast {}: frame {}, {} copied", self.id, self.sequence, self.copied);
        }
    }

    /// The renderer's targets of the buffers the stream dropped let go of.
    fn let_go(&self, renderer: &genoma_render::Renderer) {
        for key in self.inner.borrow_mut().forget.drain(..) {
            renderer.forget_target(key);
        }
    }

    /// The stream ended, every target it had let go of.
    pub fn stop(self, renderer: &genoma_render::Renderer) {
        let _ = self.stream.disconnect();
        self.let_go(renderer);
        for b in self.inner.borrow().buffers.values().filter(|b| b.kept) {
            renderer.forget_target(b.key);
        }
    }

    /// The source's size changed (a window resized, a monitor's mode or
    /// transform): the stream offered
    /// the new one, its buffers made again once the consumer takes it.
    pub fn resize(&mut self, size: (u32, u32), max_hz: u32) {
        if self.inner.borrow().size == size {
            return;
        }
        self.inner.borrow_mut().size = size;
        let params = formats(size, max_hz.max(1));
        let mut params = pods(&params);
        if let Err(e) = self.stream.update_params(&mut params) {
            log::warn!("cast {}: not resized: {e}", self.id);
        }
    }
}

/// Waits for a frame's fence, then hands it over.
pub fn after_fence(handle: &LoopHandle<'static, App>, fence: OwnedFd, cast: u64, key: u64) {
    let r = handle.insert_source(Generic::new(fence, Interest::READ, Mode::OneShot), move |_, _, app: &mut App| {
        app.cast_handed(cast, key);
        Ok(PostAction::Remove)
    });
    if let Err(e) = r {
        log::warn!("cast {cast}: the fence not waited for: {e}");
    }
}

/// The pointer written into a buffer's cursor metadata: where it is and
/// its picture each time (a consumer may have missed the last), or no
/// picture when it is not over the source.
///
/// # Safety
/// `spa` is a buffer of the stream's, held while it is written.
unsafe fn write_cursor(spa: *mut spa_buffer, pointer: Option<&CursorMeta>) {
    // SAFETY: the caller's; the metadata found is CURSOR_META long at least.
    unsafe {
        let m = spa_buffer_find_meta_data(spa, SPA_META_Cursor, CURSOR_META).cast::<spa_meta_cursor>();
        if m.is_null() {
            return;
        }
        let head = std::mem::size_of::<spa_meta_cursor>();
        let bitmap = m.cast::<u8>().add(head).cast::<spa_meta_bitmap>();
        (*m).id = 1;
        (*m).flags = 0;
        (*m).bitmap_offset = head as u32;
        match pointer {
            Some(p) if p.size.0 > 0 && p.size.1 > 0 && p.size.0 <= CURSOR_MAX && p.size.1 <= CURSOR_MAX && p.pixels.len() >= (p.size.0 * p.size.1 * 4) as usize => {
                (*m).position = spa_point { x: p.at.0, y: p.at.1 };
                (*m).hotspot = spa_point { x: p.hot.0, y: p.hot.1 };
                let offset = std::mem::size_of::<spa_meta_bitmap>();
                (*bitmap).format = SPA_VIDEO_FORMAT_RGBA;
                (*bitmap).size = spa_rectangle { width: p.size.0, height: p.size.1 };
                (*bitmap).stride = (p.size.0 * 4) as i32;
                (*bitmap).offset = offset as u32;
                let len = (p.size.0 * p.size.1 * 4) as usize;
                std::ptr::copy_nonoverlapping(p.pixels.as_ptr(), bitmap.cast::<u8>().add(offset), len);
            }
            _ => {
                // Not over the source: a picture of none.
                (*m).position = spa_point { x: 0, y: 0 };
                (*m).hotspot = spa_point { x: 0, y: 0 };
                (*bitmap).format = SPA_VIDEO_FORMAT_RGBA;
                (*bitmap).size = spa_rectangle { width: 0, height: 0 };
                (*bitmap).stride = 0;
                (*bitmap).offset = 0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A consumer with no buffer free is asked at its own pace first, then
    /// ever less often, and never less than twice a second.
    #[test]
    fn a_consumer_that_takes_no_frames_is_asked_less_and_less() {
        let ms = Duration::from_millis;
        let waits: Vec<Duration> = (1..=7).map(|n| starved_for(n, ms(20))).collect();
        assert_eq!(waits, [20, 40, 80, 160, 320, 500, 500].map(ms));
        assert_eq!(starved_for(1, ms(4)), ms(16));
        assert_eq!((starved_for(u32::MAX, ms(16)), starved_for(u32::MAX, Duration::from_secs(1))), (ms(500), ms(500)));
    }

    /// A screen's refreshes taken at a slower pace: as many a second as
    /// asked, whatever the two rates are; and after a rest, no burst.
    #[test]
    fn a_slower_pace_is_kept_on_a_fast_screen() {
        for (hz, asked) in [(165.0, 60.0), (165.0, 120.0), (144.0, 60.0), (120.0, 30.0), (60.0, 60.0)] {
            let start = Instant::now();
            let interval = Duration::from_secs_f64(1.0 / asked);
            let (mut due, mut taken) = (None::<Instant>, 0);
            for n in 0..(hz as u32 * 10) {
                let now = start + Duration::from_secs_f64(f64::from(n) / hz);
                if due.is_none_or(|d| now + Duration::from_micros(500) >= d) {
                    due = Some(next_due(due, now, interval));
                    taken += 1;
                }
            }
            assert!((f64::from(taken) - asked * 10.0).abs() <= 2.0, "{taken} in 10 s at {asked} of {hz}");
        }
        let now = Instant::now();
        let rested = now + Duration::from_secs(5);
        assert_eq!(next_due(Some(now), rested, Duration::from_millis(16)), rested + Duration::from_millis(16));
    }
}
