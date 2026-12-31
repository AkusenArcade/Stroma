//! A window for Stroma's tests: one colour in shared memory, still or
//! redrawn at each frame callback, so what Stroma does with a client is
//! measured without depending on any program installed.
//!
//!   stroma-test-client [--app-id ID] [--colour RRGGBB] [--animate SECONDS]
//!                      [--bar HEIGHT] [--popup W H [--grab]] [--lock]
//!                      [--clear] [--blur] [--zone N] [--gamma R G B]
//!                      [--point X Y] [--fixed W H] [--rooms [NAME]]
//!                      [--ime TEXT] [--text] [--keys MODE] [--fullscreen]
//!                      [--drag] [--wallpaper] [--pq] [--icc FILE] [--describe]
//!   stroma-test-client --x11 [--colour RRGGBB] [--override X Y]
//!   stroma-test-client --consume NODE [FRAMES] [--dmabuf] [--save FILE.ppm]
//!   stroma-test-client --displays [NAME on|off]…
//!
//! `--export` exports its window (xdg-foreign) and says `exported <handle>`;
//! `--import HANDLE` names that window its parent before its first commit,
//! `--import-late HANDLE` just after; `--dialog` and `--modal` mark it a
//! dialog (xdg-dialog-v1).
//! `--bar` makes it a layer surface instead of a window: on the top layer,
//! along the screen's top edge, keeping HEIGHT for itself (its exclusive
//! zone), as a shell's bar would. `--popup` opens a popup of W × H once
//! the window is configured, anchored at its right edge 20 down, growing
//! right and down, allowed to flip and slide: it says `popup X Y W H` (its
//! place from the window's corner) at each configure, and `popup done`
//! when the compositor closes it. With `--grab` the popup waits for a press
//! on the window and grabs with it, as a menu does (`pressed` is said).
//! `--lock` locks the session instead (ext-session-lock): `locked` once the
//! compositor says so and its lock surface is drawn, and a press on that
//! surface unlocks (`unlocked`), as typing a password would. `--clear`
//! draws nothing (a transparent surface); `--blur` asks for what is under
//! the whole surface to be blurred (ext-background-effect). `--gamma` sets
//! the output's ramps to straight lines ending at these gains, as a night
//! light would (wlr-gamma-control), and says `gamma`. `--point` moves the
//! pointer there through a virtual pointer (wlr-virtual-pointer), on a
//! 1920 × 1080 extent, and says `pointed`. `--fixed` makes a window of one
//! size only (its minimum and maximum both W × H), as many dialogs are.
//! `--rooms` lists the workspaces as a bar would (ext-workspace): `rooms`
//! and their names in order at each `done`, the shown one marked `*`
//! (`rooms 1*,web`); with a NAME, the first time a workspace of that name is
//! listed it is activated (`activating NAME`). `--ime` is an input
//! method (input-method-v2): each time a field is activated it writes TEXT
//! into it (`ime wrote`). `--text` is a field (text-input-v3), enabled
//! whenever its window has the keyboard: `text enter`, and `text T` for
//! what an input method writes. `--keys` (with `--bar`) asks for the
//! keyboard (`exclusive`, `on_demand` or `none`) after the first configure,
//! in a commit of its own, as a launcher does when its field takes the
//! keys; the keyboard is listened to whatever the shell: `keys` when it
//! enters the surface, `keys gone` when it leaves. `--fullscreen` asks for
//! the window fullscreen before its first commit, as a game does. With
//! `--drag` a press on the window drags text from it, a 48 × 48 square of
//! its colour as the icon, 10 units up and left of the pointer (`dragging`).
//! `--subsurface X Y W H` puts a subsurface of W × H at X, Y of the window
//! once it is configured, coloured 204080, as Chrome draws its download
//! bubble: `subsurface` once shown, `sub entered` and `sub pressed` for the
//! pointer on it. With `--sub-gone` and `--animate`, it is destroyed after
//! 30 frames of the window (`sub gone`).
//!
//! `--inhibit N` holds the session from idleness (idle-inhibit) with N
//! inhibitors on its window; `--release M` takes M of them back at once. It
//! says `inhibiting`. `--idle MS` is told of idleness after MS
//! (ext-idle-notify): `idle`, and `active` when it ends.
//!
//! `--consume` takes a PipeWire video stream (a screen cast) instead,
//! linked to NODE by itself, as linear DMA-BUFs with `--dmabuf`, else in
//! shared memory: it says `format W H WAY`, then `frames N MS R G B` once
//! FRAMES have come (how long they took, the first's middle pixel). At
//! most `--fps N` a second, when it says.
//!
//! `--displays` reads the monitors as a shell's settings do
//! (wlr-output-management), with no window: `displays` and each one at every
//! `done`, sorted by name (`displays DP-1 1920x1080+0+0, HDMI-A-1 off`).
//! With a NAME, it asks that monitor on or off once they are known, the
//! others left as they are, and says `succeeded`, `failed` or `cancelled`.
//!
//! `--x11` is an X11 window instead (on DISPLAY, through Xwayland): one
//! colour, its class `stroma-x11`, closing on WM_DELETE_WINDOW (`closed`).
//! It says `x11 mapped` once mapped, `x11 configured X Y W H` at each
//! configure. With `--override X Y` it is an override-redirect window there
//! (a menu's kind), 200 × 100. With `--menu DX DY` it opens, once placed, a
//! menu of its own (override-redirect, on the same connection, 120 × 60,
//! 40c040) DX, DY from its corner, and says `x11 menu`. With `--transient`
//! it opens, once placed, a dialog of its own (WM_TRANSIENT_FOR, 300 × 200
//! and no other size), and says `x11 dialog`; with `--dialog-fullscreen`
//! the dialog asks to be fullscreen once mapped (_NET_WM_STATE), as
//! Resolve's do over a fullscreen window, and says `x11 dialog configured
//! X Y W H` at each of its configures. `--argb` makes it of
//! depth 32 (an alpha, as Steam's windows). `--leave-after MS` unmaps and
//! destroys it that long after mapping (`x11 left`); with `--emptied`, it is
//! painted clear first.
//!
//! `--soften BLUR` tells the compositor, as a shell would over
//! stroma-scene-v1, to take the windows on the first output BLUR logical
//! units out of focus, at once (a `soften` timing of none), and says
//! `softened`.
//!
//! `--look RRGGBB` tells it, the same way, the windows' look of a theme with
//! that background, and says `looked`; with `--then-look RRGGBB` another's
//! three seconds later, and says `looked again`.
//!
//! `--scene-list RRGGBB` has Stroma draw its surface, one shape of that
//! colour, with no resource sent before or after. `--type MASK KEY` types
//! one key (evdev's code) on a keyboard of its own, the modifiers told
//! before anything else it types.
//! `--scene-resource` sends a picture over stroma-scene-v1, as a shell does
//! before the lists that name it, and says `resource`.
//!
//! It says on stdout what happened, a line each: `configured W H` at each
//! configure, `animated N` when its animation ends (frames drawn in it),
//! `closed` when asked to close, after which it ends. With `--beat MS` its
//! animation draws at the wall clock's multiples of MS, not at every
//! refresh: two clients of one beat draw at the same time, or `--behind US`
//! one after the other.

use std::time::{Duration, Instant};

/// Stroma's own protocol, as a shell speaks it (`--soften`).
#[allow(non_upper_case_globals, non_camel_case_types, unused_imports, missing_docs, dead_code, clippy::all)]
mod scene_protocol {
    use smithay_client_toolkit::reexports::client as wayland_client;
    use smithay_client_toolkit::reexports::client::protocol::*;
    pub mod __interfaces {
        use smithay_client_toolkit::reexports::client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("../../protocol/stroma-scene-v1.xml");
    }
    use self::__interfaces::*;
    wayland_scanner::generate_client_code!("../../protocol/stroma-scene-v1.xml");
}

use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, FrameCallbackData},
    delegate_registry,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    shell::{
        WaylandSurface,
        wlr_layer::{Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface, LayerSurfaceConfigure},
        xdg::{
            XdgPositioner, XdgShell, XdgSurface,
            popup::{Popup, PopupConfigure, PopupHandler},
            window::{Window, WindowConfigure, WindowDecorations, WindowHandler},
        },
    },
    shm::{Shm, ShmHandler, slot::SlotPool},
    session_lock::{SessionLock, SessionLockHandler, SessionLockState, SessionLockSurface, SessionLockSurfaceConfigure},
    seat::{
        Capability, SeatHandler, SeatState,
        pointer::{PointerEvent, PointerEventKind, PointerHandler},
    },
};
use smithay_client_toolkit::reexports::client::{
    Connection, QueueHandle,
    globals::registry_queue_init,
    protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
};

/// What the client is to the compositor.
enum Shell {
    Window(Window),
    Bar(LayerSurface),
    /// The lock, and its surface once the session is locked.
    Lock(SessionLock, Option<SessionLockSurface>),
}

impl Shell {
    fn wl_surface(&self) -> &wl_surface::WlSurface {
        match self {
            Shell::Window(w) => w.wl_surface(),
            Shell::Bar(l) => l.wl_surface(),
            Shell::Lock(_, s) => s.as_ref().expect("a lock surface, once locked").wl_surface(),
        }
    }

    fn commit(&self) {
        self.wl_surface().commit();
    }
}

/// User data for objects whose events say nothing the client needs.
struct Ignore;

use smithay_client_toolkit::reexports::protocols::xdg::activation::v1::client::{
    xdg_activation_token_v1::{self, XdgActivationTokenV1},
    xdg_activation_v1::XdgActivationV1,
};

/// `--activate-after MS`: a token asked with no input's serial, as a
/// program the person is not on asks one (a chat at a message), and that
/// long after it comes its own window asked to be activated with it
/// (`activation asked`).
struct Activation {
    activation: XdgActivationV1,
    surface: wl_surface::WlSurface,
    after: Duration,
}

impl smithay_client_toolkit::dispatch2::Dispatch2<XdgActivationTokenV1, Client> for Activation {
    fn event(&self, _: &mut Client, _: &XdgActivationTokenV1, event: xdg_activation_token_v1::Event, _: &Connection, _: &QueueHandle<Client>) {
        if let xdg_activation_token_v1::Event::Done { token } = event {
            std::thread::sleep(self.after);
            self.activation.activate(token, &self.surface);
            println!("activation asked");
        }
    }
}

use smithay_client_toolkit::reexports::protocols::wp::{
    pointer_constraints::zv1::client::{
        zwp_locked_pointer_v1::{self, ZwpLockedPointerV1},
        zwp_pointer_constraints_v1::{Lifetime, ZwpPointerConstraintsV1},
    },
    relative_pointer::zv1::client::{
        zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1,
        zwp_relative_pointer_v1::{self, ZwpRelativePointerV1},
    },
};

use smithay_client_toolkit::reexports::protocols::wp::presentation_time::client::{
    wp_presentation::WpPresentation,
    wp_presentation_feedback::{self, WpPresentationFeedback},
};

/// `--presentation`: each picture's feedback asked for, and told:
/// `presented SEQ REFRESH_NS FLAGS` or `discarded`.
struct Feedback;

impl smithay_client_toolkit::dispatch2::Dispatch2<WpPresentationFeedback, Client> for Feedback {
    fn event(&self, _: &mut Client, _: &WpPresentationFeedback, event: wp_presentation_feedback::Event, _: &Connection, _: &QueueHandle<Client>) {
        match event {
            wp_presentation_feedback::Event::Presented { seq_hi, seq_lo, refresh, flags, .. } => {
                let seq = (u64::from(seq_hi) << 32) | u64::from(seq_lo);
                println!("presented {seq} {refresh} {}", flags.into_result().map_or(0, |f| f.bits()));
            }
            wp_presentation_feedback::Event::Discarded => println!("discarded"),
            _ => {}
        }
    }
}

/// `--fractional`: the scale the compositor would have it drawn at, told:
/// `preferred scale S`.
struct Fractional;

impl smithay_client_toolkit::dispatch2::Dispatch2<smithay_client_toolkit::reexports::protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::WpFractionalScaleV1, Client> for Fractional {
    fn event(
        &self,
        _: &mut Client,
        _: &smithay_client_toolkit::reexports::protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::WpFractionalScaleV1,
        event: smithay_client_toolkit::reexports::protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::Event,
        _: &Connection,
        _: &QueueHandle<Client>,
    ) {
        let smithay_client_toolkit::reexports::protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::Event::PreferredScale { scale } = event else { return };
        println!("preferred scale {}", f64::from(scale) / 120.0);
    }
}

/// `--icc`: whether Stroma takes the profile.
struct IccTold;

impl smithay_client_toolkit::dispatch2::Dispatch2<smithay_client_toolkit::reexports::protocols::wp::color_management::v1::client::wp_image_description_v1::WpImageDescriptionV1, Client> for IccTold {
    fn event(
        &self,
        client: &mut Client,
        description: &smithay_client_toolkit::reexports::protocols::wp::color_management::v1::client::wp_image_description_v1::WpImageDescriptionV1,
        event: smithay_client_toolkit::reexports::protocols::wp::color_management::v1::client::wp_image_description_v1::Event,
        _: &Connection,
        _: &QueueHandle<Client>,
    ) {
        use smithay_client_toolkit::reexports::protocols::wp::color_management::v1::client::{wp_color_manager_v1::RenderIntent, wp_image_description_v1::Event};
        match event {
            Event::Ready { .. } | Event::Ready2 { .. } => {
                if let Some(colour) = &client.pq {
                    colour.set_image_description(description, RenderIntent::Perceptual);
                    client.shell.wl_surface().commit();
                }
                println!("icc ready");
            }
            Event::Failed { msg, .. } => println!("icc failed {msg}"),
            _ => {}
        }
    }
}

/// `--describe`: what the screen is said to be, told: `screen tf NAME`,
/// `screen reference W` (cd/m²) and `screen target` (its target
/// primaries, millionths).
struct Told;

impl smithay_client_toolkit::dispatch2::Dispatch2<smithay_client_toolkit::reexports::protocols::wp::color_management::v1::client::wp_image_description_info_v1::WpImageDescriptionInfoV1, Client> for Told {
    fn event(
        &self,
        _: &mut Client,
        _: &smithay_client_toolkit::reexports::protocols::wp::color_management::v1::client::wp_image_description_info_v1::WpImageDescriptionInfoV1,
        event: smithay_client_toolkit::reexports::protocols::wp::color_management::v1::client::wp_image_description_info_v1::Event,
        _: &Connection,
        _: &QueueHandle<Client>,
    ) {
        use smithay_client_toolkit::reexports::protocols::wp::color_management::v1::client::wp_image_description_info_v1::Event;
        match event {
            Event::TfNamed { tf } => println!("screen tf {tf:?}"),
            Event::Luminances { reference_lum, .. } => println!("screen reference {reference_lum}"),
            Event::TargetPrimaries { r_x, r_y, g_x, g_y, b_x, b_y, w_x, w_y } => println!("screen target {r_x} {r_y} {g_x} {g_y} {b_x} {b_y} {w_x} {w_y}"),
            _ => {}
        }
    }
}

use smithay_client_toolkit::reexports::protocols::xdg::foreign::zv2::client::{
    zxdg_exported_v2::{self, ZxdgExportedV2},
    zxdg_exporter_v2::ZxdgExporterV2,
};

/// `--export`: its window exported (xdg-foreign), the handle told
/// (`exported <handle>`) for another client to name it as a parent, as a
/// program does for the portal.
struct Exported;

impl smithay_client_toolkit::dispatch2::Dispatch2<ZxdgExportedV2, Client> for Exported {
    fn event(&self, _: &mut Client, _: &ZxdgExportedV2, event: zxdg_exported_v2::Event, _: &Connection, _: &QueueHandle<Client>) {
        if let zxdg_exported_v2::Event::Handle { handle } = event {
            println!("exported {handle}");
        }
    }
}

/// `--lock-pointer`: the pointer locked on the client's surface once it
/// enters, and every movement told: what a game asks.
struct Held;

impl smithay_client_toolkit::dispatch2::Dispatch2<ZwpLockedPointerV1, Client> for Held {
    fn event(&self, _: &mut Client, _: &ZwpLockedPointerV1, event: zwp_locked_pointer_v1::Event, _: &Connection, _: &QueueHandle<Client>) {
        match event {
            zwp_locked_pointer_v1::Event::Locked => println!("pointer locked"),
            zwp_locked_pointer_v1::Event::Unlocked => println!("pointer unlocked"),
            _ => {}
        }
    }
}

impl smithay_client_toolkit::dispatch2::Dispatch2<ZwpRelativePointerV1, Client> for Held {
    fn event(&self, _: &mut Client, _: &ZwpRelativePointerV1, event: zwp_relative_pointer_v1::Event, _: &Connection, _: &QueueHandle<Client>) {
        if let zwp_relative_pointer_v1::Event::RelativeMotion { dx_unaccel, dy_unaccel, .. } = event {
            println!("relative {dx_unaccel} {dy_unaccel}");
        }
    }
}

impl<I: smithay_client_toolkit::reexports::client::Proxy> smithay_client_toolkit::dispatch2::Dispatch2<I, Client> for Ignore {
    fn event(&self, _: &mut Client, _: &I, _: I::Event, _: &Connection, _: &QueueHandle<Client>) {}
}

use smithay_client_toolkit::reexports::client::protocol::{
    wl_data_device::WlDataDevice, wl_data_device_manager::WlDataDeviceManager, wl_data_offer::WlDataOffer,
};

use smithay_client_toolkit::reexports::protocols::ext::idle_notify::v1::client::{
    ext_idle_notification_v1::{self, ExtIdleNotificationV1},
    ext_idle_notifier_v1::ExtIdleNotifierV1,
};

/// `--idle`: idleness and its end, told.
struct Idleness;

impl smithay_client_toolkit::dispatch2::Dispatch2<ExtIdleNotificationV1, Client> for Idleness {
    fn event(&self, _: &mut Client, _: &ExtIdleNotificationV1, event: ext_idle_notification_v1::Event, _: &Connection, _: &QueueHandle<Client>) {
        match event {
            ext_idle_notification_v1::Event::Idled => println!("idle"),
            ext_idle_notification_v1::Event::Resumed => println!("active"),
            _ => {}
        }
    }
}

use smithay_client_toolkit::reexports::protocols::xdg::toplevel_drag::v1::client::{xdg_toplevel_drag_manager_v1::XdgToplevelDragManagerV1, xdg_toplevel_drag_v1::XdgToplevelDragV1};

/// `--tabs`: how high its strip of tabs is.
const TAB_STRIP: f64 = 40.0;

/// User data for `--drag`'s data device: the offers it is told of are
/// made and let be.
struct Drags;

impl smithay_client_toolkit::dispatch2::Dispatch2<WlDataDevice, Client> for Drags {
    /// `--accept`: as GTK does, nothing accepted as a drag enters, text
    /// accepted as it moves over the window; dropped, the text read and
    /// said (`dropped TEXT`).
    fn event(&self, client: &mut Client, _: &WlDataDevice, event: <WlDataDevice as smithay_client_toolkit::reexports::client::Proxy>::Event, conn: &Connection, qh: &QueueHandle<Client>) {
        use smithay_client_toolkit::reexports::client::protocol::{wl_data_device::Event, wl_data_device_manager::DndAction};
        if let Some(tab) = &client.tab {
            // A browser's window: over its strip, the tab goes back in it;
            // out of it, it is a window again.
            if let Event::Motion { y, .. } = event {
                if y < TAB_STRIP && client.child.is_some() {
                    client.child = None;
                    println!("docked");
                } else if y >= TAB_STRIP && client.child.is_none() {
                    let tab = tab.clone();
                    client.open_child(qh);
                    let child = client.child.as_ref().expect("opened");
                    tab.attach(child.xdg_toplevel(), 100, 10);
                    println!("torn");
                }
            }
            return;
        }
        if !client.accept {
            return;
        }
        match event {
            Event::Enter { serial, id, .. } => {
                if let Some(offer) = &id {
                    offer.accept(serial, None);
                    offer.set_actions(DndAction::empty(), DndAction::empty());
                }
                client.offer = id.map(|o| (o, serial));
            }
            Event::Motion { .. } => {
                if let Some((offer, serial)) = &client.offer {
                    offer.accept(*serial, Some("text/plain".into()));
                    offer.set_actions(DndAction::Copy, DndAction::Copy);
                }
            }
            Event::Drop => {
                let Some((offer, _)) = client.offer.take() else { return };
                let (read, write) = rustix::pipe::pipe().expect("a pipe");
                offer.receive("text/plain".into(), std::os::fd::AsFd::as_fd(&write));
                drop(write);
                let _ = conn.flush();
                let mut text = String::new();
                let _ = std::io::Read::read_to_string(&mut std::fs::File::from(read), &mut text);
                offer.finish();
                println!("dropped {text}");
            }
            Event::Leave => client.offer = None,
            _ => {}
        }
    }

    fn event_created_child(_: u16, qh: &QueueHandle<Client>) -> std::sync::Arc<dyn smithay_client_toolkit::reexports::client::backend::ObjectData> {
        qh.make_data::<WlDataOffer, _>(Ignore)
    }
}

/// `--drag`'s source: gives "stroma" to whoever the drop lands on.
struct Source;

impl smithay_client_toolkit::dispatch2::Dispatch2<smithay_client_toolkit::reexports::client::protocol::wl_data_source::WlDataSource, Client> for Source {
    fn event(&self, _: &mut Client, _: &smithay_client_toolkit::reexports::client::protocol::wl_data_source::WlDataSource, event: smithay_client_toolkit::reexports::client::protocol::wl_data_source::Event, _: &Connection, _: &QueueHandle<Client>) {
        use smithay_client_toolkit::reexports::client::protocol::wl_data_source::Event;
        match event {
            Event::Send { fd, .. } => {
                let _ = std::io::Write::write_all(&mut std::fs::File::from(fd), b"stroma");
            }
            Event::DndDropPerformed => println!("drag dropped"),
            Event::DndFinished => println!("drag finished"),
            Event::Cancelled => println!("drag cancelled"),
            _ => {}
        }
    }
}

/// `--drag`'s icon: a square of this side, in this colour.
const DRAG_ICON: u32 = 48;

struct Client {
    /// `--drag`: a press starts a drag of text carrying a square icon.
    drag: Option<WlDataDeviceManager>,
    /// `--accept`: drops taken (crate's `Drags`), and the offer over it.
    accept: bool,
    offer: Option<(WlDataOffer, u32)>,
    device: Option<WlDataDevice>,
    registry: RegistryState,
    outputs: OutputState,
    shm: Shm,
    pool: SlotPool,
    shell: Shell,
    size: (u32, u32),
    colour: [u8; 3],
    /// How long to animate, from the first picture; then until when, and
    /// the frames drawn in it.
    animate_for: Option<Duration>,
    animate: Option<Instant>,
    /// The beat its animation keeps (`--beat`), instead of every refresh.
    beat: Option<Duration>,
    /// How long after it (`--behind`).
    behind: Duration,
    animated: u64,
    /// `--input-later`: no input region while animating, the whole surface
    /// after (Bioma's input surfaces grow so to find the pointer).
    input_later: bool,
    /// `--remap`: once drawn, the window takes its picture away and comes
    /// back fullscreen, as gamescope does when its game replaces its
    /// launcher: `remapping`, then configured and drawn again.
    remap: bool,
    /// Whether the window was last told it is the active one (xdg
    /// `activated`): each change said (`active yes`, `active no`).
    active: Option<bool>,
    configured: bool,
    exit: bool,
    compositor: CompositorState,
    xdg: XdgShell,
    /// The popup to open, its size; then the popup and the size it got.
    popup_wanted: Option<(u32, u32)>,
    popup: Option<(Popup, (u32, u32))>,
    /// `--grab`: the popup opens on a press and grabs with it.
    grab: bool,
    /// `--title-bar`: a press asks to move the window, as a title bar
    /// drawn by the program does; leaves and releases told.
    title_bar: bool,
    /// `--popup-inside`: the popup over the window's top left, inside it.
    popup_inside: bool,
    seats: SeatState,
    pointer: Option<wl_pointer::WlPointer>,
    clear: bool,
    /// `--opaque`: its whole surface said opaque (its opaque region), as a
    /// game's swapchain does, whatever its alpha holds.
    opaque: bool,
    /// `--stripes N`: black and white stripes N pixels wide across the
    /// picture, for what bends it to show.
    stripes: Option<u32>,
    fixed: Option<(u32, u32)>,
    /// `--title-later`: titled so once its first picture is shown, as a
    /// browser names a window a page opened once the page has loaded.
    title_later: Option<String>,
    /// `--child`: a dialog of its window, once that is drawn.
    child_wanted: bool,
    child: Option<Window>,
    /// `--tabs`: a browser, whose press pulls a tab off its strip
    /// (xdg-toplevel-drag); `--one-tab`, the window itself its only one.
    tabs: Option<XdgToplevelDragManagerV1>,
    one_tab: bool,
    tab: Option<XdgToplevelDragV1>,
    /// `--on-press`: that one opened at a press on its window instead;
    /// `--viewer`: naming no parent and fullscreen, as Telegram's picture
    /// viewer.
    child_on_press: bool,
    viewer: bool,
    /// `--blur`: the effect object, its region set at each new size.
    blur: Option<smithay_client_toolkit::reexports::protocols::ext::background_effect::v1::client::ext_background_effect_surface_v1::ExtBackgroundEffectSurfaceV1>,
    /// `--pq`: its pixels said to be PQ over BT.2020 (color-management-v1).
    pq: Option<smithay_client_toolkit::reexports::protocols::wp::color_management::v1::client::wp_color_management_surface_v1::WpColorManagementSurfaceV1>,
    /// `--viewport S`: drawn as a fractional-scale client draws, a buffer
    /// of round(size × S) pixels shown at its size through wp_viewport
    /// (Chromium, Electron at 1.5).
    viewport: Option<(f64, smithay_client_toolkit::reexports::protocols::wp::viewporter::client::wp_viewport::WpViewport)>,
    /// `--spare N`, with `--viewport`: its buffer N pixels wider than what
    /// it shows of it (the viewport's source), the rest black, as Chromium
    /// and Electron draw while they are resized.
    spare: u32,
    /// `--rooms`: the workspaces as told (handle, name, shown, place), and
    /// the one to activate.
    rooms: Vec<(ExtWorkspaceHandleV1, String, bool, u32)>,
    rooms_want: Option<String>,
    /// `--ime`: what to write, the field active, the `done`s counted.
    ime: Option<(ZwpInputMethodV2, String, bool, u32)>,
    /// `--text`: what the input method has written since the last `done`.
    text: String,
    /// `--keys`: the keyboard interactivity a bar asks for once configured.
    keys_wanted: Option<KeyboardInteractivity>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    touch: Option<smithay_client_toolkit::reexports::client::protocol::wl_touch::WlTouch>,
    /// `--lock-pointer`: the two managers, and whether the lock was asked.
    hold: Option<(ZwpPointerConstraintsV1, ZwpRelativePointerManagerV1, bool)>,
    presentation: Option<WpPresentation>,
    /// `--subsurface`: its place and size, the subcompositor, and the
    /// subsurface once made.
    sub_wanted: Option<(i32, i32, i32, i32)>,
    sub_gone: bool,
    subcompositor: Option<smithay_client_toolkit::subcompositor::SubcompositorState>,
    sub: Option<(
        smithay_client_toolkit::reexports::client::protocol::wl_subsurface::WlSubsurface,
        smithay_client_toolkit::reexports::client::protocol::wl_surface::WlSurface,
    )>,
}

/// User data for the keyboard: says where the keys go, nothing of the keys.
struct Keys;

/// User data for the touch screen: says each finger down on the client's
/// surface, where (surface coordinates), and each lifted.
struct Fingers;

impl smithay_client_toolkit::dispatch2::Dispatch2<smithay_client_toolkit::reexports::client::protocol::wl_touch::WlTouch, Client> for Fingers {
    fn event(&self, _: &mut Client, _: &smithay_client_toolkit::reexports::client::protocol::wl_touch::WlTouch, event: smithay_client_toolkit::reexports::client::protocol::wl_touch::Event, _: &Connection, _: &QueueHandle<Client>) {
        use smithay_client_toolkit::reexports::client::protocol::wl_touch::Event;
        match event {
            Event::Down { id, x, y, .. } => println!("touch down {id} {x} {y}"),
            Event::Motion { id, x, y, .. } => println!("touch motion {id} {x} {y}"),
            Event::Up { id, .. } => println!("touch up {id}"),
            Event::Cancel => println!("touch cancelled"),
            _ => {}
        }
    }
}

impl smithay_client_toolkit::dispatch2::Dispatch2<wl_keyboard::WlKeyboard, Client> for Keys {
    fn event(&self, client: &mut Client, _: &wl_keyboard::WlKeyboard, event: wl_keyboard::Event, _: &Connection, _: &QueueHandle<Client>) {
        let ours = |s: &wl_surface::WlSurface| !matches!(client.shell, Shell::Lock(_, None)) && s == client.shell.wl_surface();
        match event {
            wl_keyboard::Event::Enter { surface, .. } if ours(&surface) => println!("keys"),
            wl_keyboard::Event::Leave { surface, .. } if ours(&surface) => println!("keys gone"),
            // Each key it is given, evdev's code (`key 30 pressed`).
            wl_keyboard::Event::Key { key, state, .. } => {
                let pressed = matches!(state, smithay_client_toolkit::reexports::client::WEnum::Value(wl_keyboard::KeyState::Pressed));
                println!("key {key} {}", if pressed { "pressed" } else { "released" });
            }
            // The modifiers held (xkb's: 1 shift, 4 ctrl, 8 alt, 64 super).
            wl_keyboard::Event::Modifiers { mods_depressed, .. } => println!("mods {mods_depressed}"),
            _ => {}
        }
    }
}

use smithay_client_toolkit::reexports::protocols::wp::text_input::zv3::client::{
    zwp_text_input_manager_v3::ZwpTextInputManagerV3,
    zwp_text_input_v3::{self, ZwpTextInputV3},
};
use smithay_client_toolkit::reexports::protocols_misc::zwp_input_method_v2::client::{
    zwp_input_method_manager_v2::ZwpInputMethodManagerV2,
    zwp_input_method_v2::{self, ZwpInputMethodV2},
};

/// User data for `--ime` and `--text`'s objects.
struct Typing;

impl smithay_client_toolkit::dispatch2::Dispatch2<ZwpInputMethodV2, Client> for Typing {
    fn event(&self, client: &mut Client, _: &ZwpInputMethodV2, event: zwp_input_method_v2::Event, _: &Connection, _: &QueueHandle<Client>) {
        let Some((im, text, active, dones)) = client.ime.as_mut() else { return };
        match event {
            zwp_input_method_v2::Event::Activate => *active = true,
            zwp_input_method_v2::Event::Deactivate => *active = false,
            zwp_input_method_v2::Event::Done => {
                *dones += 1;
                if *active {
                    im.commit_string(text.clone());
                    im.commit(*dones);
                    println!("ime wrote");
                    *active = false;
                }
            }
            zwp_input_method_v2::Event::Unavailable => println!("ime unavailable"),
            _ => {}
        }
    }
}

impl smithay_client_toolkit::dispatch2::Dispatch2<ZwpTextInputV3, Client> for Typing {
    fn event(&self, client: &mut Client, ti: &ZwpTextInputV3, event: zwp_text_input_v3::Event, _: &Connection, _: &QueueHandle<Client>) {
        match event {
            zwp_text_input_v3::Event::Enter { .. } => {
                ti.enable();
                ti.commit();
                println!("text enter");
            }
            zwp_text_input_v3::Event::CommitString { text } => client.text.push_str(&text.unwrap_or_default()),
            zwp_text_input_v3::Event::Done { .. } if !client.text.is_empty() => {
                println!("text {}", std::mem::take(&mut client.text));
            }
            _ => {}
        }
    }
}

use smithay_client_toolkit::reexports::protocols::ext::workspace::v1::client::{
    ext_workspace_group_handle_v1::ExtWorkspaceGroupHandleV1,
    ext_workspace_handle_v1::{self, ExtWorkspaceHandleV1},
    ext_workspace_manager_v1::{self, ExtWorkspaceManagerV1},
};

/// User data for `--rooms`' objects.
struct Rooms;

impl smithay_client_toolkit::dispatch2::Dispatch2<ExtWorkspaceManagerV1, Client> for Rooms {
    fn event(&self, client: &mut Client, manager: &ExtWorkspaceManagerV1, event: ext_workspace_manager_v1::Event, _: &Connection, _: &QueueHandle<Client>) {
        match event {
            ext_workspace_manager_v1::Event::Workspace { workspace } => client.rooms.push((workspace, String::new(), false, 0)),
            ext_workspace_manager_v1::Event::Done => {
                client.rooms.sort_by_key(|r| r.3);
                let names: Vec<String> = client.rooms.iter().map(|(_, n, shown, _)| format!("{n}{}", if *shown { "*" } else { "" })).collect();
                println!("rooms {}", names.join(","));
                if let Some(want) = client.rooms_want.clone()
                    && let Some((h, ..)) = client.rooms.iter().find(|r| r.1 == want)
                {
                    h.activate();
                    manager.commit();
                    println!("activating {want}");
                    client.rooms_want = None;
                }
            }
            _ => {}
        }
    }

    fn event_created_child(opcode: u16, qh: &QueueHandle<Client>) -> std::sync::Arc<dyn smithay_client_toolkit::reexports::client::backend::ObjectData> {
        if opcode == ext_workspace_manager_v1::EVT_WORKSPACE_GROUP_OPCODE {
            qh.make_data::<ExtWorkspaceGroupHandleV1, _>(Ignore)
        } else {
            qh.make_data::<ExtWorkspaceHandleV1, _>(Rooms)
        }
    }
}

impl smithay_client_toolkit::dispatch2::Dispatch2<ExtWorkspaceHandleV1, Client> for Rooms {
    fn event(&self, client: &mut Client, handle: &ExtWorkspaceHandleV1, event: ext_workspace_handle_v1::Event, _: &Connection, _: &QueueHandle<Client>) {
        let Some(at) = client.rooms.iter().position(|r| r.0 == *handle) else { return };
        match event {
            ext_workspace_handle_v1::Event::Name { name } => client.rooms[at].1 = name,
            ext_workspace_handle_v1::Event::State { state } => {
                client.rooms[at].2 = state.into_result().is_ok_and(|s| s.contains(ext_workspace_handle_v1::State::Active));
            }
            ext_workspace_handle_v1::Event::Coordinates { coordinates } => {
                client.rooms[at].3 = coordinates.get(..4).map_or(0, |b| u32::from_ne_bytes(b.try_into().expect("four bytes")));
            }
            ext_workspace_handle_v1::Event::Removed => {
                client.rooms.remove(at);
            }
            _ => {}
        }
    }
}

/// `--x11`: an X11 window, its own loop.
fn x11(args: &[String]) {
    use x11rb::{
        connection::Connection,
        protocol::{Event, xproto::*},
        wrapper::ConnectionExt as _,
    };
    let value = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned();
    let pixel = value("--colour").and_then(|c| u32::from_str_radix(&c, 16).ok()).unwrap_or(0x40_80_c0);
    let at: Option<(i16, i16)> = args.iter().position(|a| a == "--override").map(|i| (args[i + 1].parse().expect("an x"), args[i + 2].parse().expect("a y")));
    let (conn, n) = x11rb::connect(None).expect("an X display");
    let root = conn.setup().roots[n].root;
    // `--size W H`: the size it asks for (a game asks for its monitor's).
    let size: Option<(u16, u16)> = args.iter().position(|a| a == "--size").map(|i| (args[i + 1].parse().expect("a width"), args[i + 2].parse().expect("a height")));
    let (w, h) = size.unwrap_or(if at.is_some() { (200, 100) } else { (400, 300) });
    let (x, y) = at.unwrap_or((0, 0));
    let win = conn.generate_id().expect("an id");
    // `--argb`: a window of depth 32, with an alpha, as Steam's are; its
    // colour opaque.
    let argb = args.iter().any(|a| a == "--argb").then(|| {
        let screen = &conn.setup().roots[n];
        let visual = screen
            .allowed_depths
            .iter()
            .filter(|d| d.depth == 32)
            .flat_map(|d| d.visuals.iter())
            .find(|v| v.class == VisualClass::TRUE_COLOR)
            .expect("a visual of depth 32")
            .visual_id;
        let map = conn.generate_id().expect("an id");
        conn.create_colormap(ColormapAlloc::NONE, map, root, visual).expect("a colormap");
        (visual, map)
    });
    let aux = CreateWindowAux::new()
        .background_pixel(if argb.is_some() { 0xff00_0000 | pixel } else { pixel })
        .override_redirect(u32::from(at.is_some()))
        .event_mask(EventMask::STRUCTURE_NOTIFY | EventMask::EXPOSURE | EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::POINTER_MOTION);
    if let Some((visual, map)) = argb {
        let aux = aux.border_pixel(0).colormap(map);
        conn.create_window(32, win, root, x, y, w, h, 0, WindowClass::INPUT_OUTPUT, visual, &aux).expect("a window");
    } else {
        conn.create_window(x11rb::COPY_DEPTH_FROM_PARENT, win, root, x, y, w, h, 0, WindowClass::INPUT_OUTPUT, 0, &aux).expect("a window");
    }
    conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, b"stroma-x11\0stroma-x11\0").expect("its class");
    conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_NAME, AtomEnum::STRING, b"Stroma X11 test client").expect("its name");
    let protocols = conn.intern_atom(false, b"WM_PROTOCOLS").expect("asked").reply().expect("an atom").atom;
    let delete = conn.intern_atom(false, b"WM_DELETE_WINDOW").expect("asked").reply().expect("an atom").atom;
    conn.change_property32(PropMode::REPLACE, win, protocols, AtomEnum::ATOM, &[delete]).expect("its protocols");
    // `--fullscreen-state`: fullscreen asked before it is mapped, by the
    // state set on it (Wine's way), not by a request.
    if args.iter().any(|a| a == "--fullscreen-state") {
        let state = conn.intern_atom(false, b"_NET_WM_STATE").expect("asked").reply().expect("an atom").atom;
        let full = conn.intern_atom(false, b"_NET_WM_STATE_FULLSCREEN").expect("asked").reply().expect("an atom").atom;
        conn.change_property32(PropMode::REPLACE, win, state, AtomEnum::ATOM, &[full]).expect("its state");
    }
    // `--undecorated`: no decorations asked of the window manager (Motif).
    if args.iter().any(|a| a == "--undecorated") {
        let hints = conn.intern_atom(false, b"_MOTIF_WM_HINTS").expect("asked").reply().expect("an atom").atom;
        conn.change_property32(PropMode::REPLACE, win, hints, hints, &[2, 0, 0, 0, 0]).expect("its hints");
    }
    conn.map_window(win).expect("mapped");
    conn.flush().expect("flushed");
    // `--copy TEXT`: TEXT on the clipboard, offered as UTF8_STRING; `--paste`:
    // the clipboard asked for as UTF8_STRING a moment after mapping, and
    // printed (`pasted TEXT`).
    let atom = |name: &[u8]| conn.intern_atom(false, name).expect("asked").reply().expect("an atom").atom;
    let (clipboard, utf8, targets, into) = (atom(b"CLIPBOARD"), atom(b"UTF8_STRING"), atom(b"TARGETS"), atom(b"STROMA_PASTE"));
    let copy = value("--copy");
    if copy.is_some() {
        conn.set_selection_owner(win, clipboard, x11rb::CURRENT_TIME).expect("owned");
        conn.flush().expect("flushed");
        println!("x11 copied");
    }
    let paste = args.iter().any(|a| a == "--paste");
    // The menu waits for the window to be placed: a configure after it is
    // mapped and away from 0, 0 (the first ones say 0, 0).
    let mut seen_mapped = false;
    let mut menu: Option<(i16, i16)> = args.iter().position(|a| a == "--menu").map(|i| (args[i + 1].parse().expect("an x"), args[i + 2].parse().expect("a y")));
    let mut dialog = args.iter().any(|a| a == "--transient");
    let dialog_full = args.iter().any(|a| a == "--dialog-fullscreen");
    let mut dialog_win: Option<u32> = None;
    // `--xsettings`: what the XSETTINGS manager says, one `xsetting NAME=VALUE`
    // line each, then `xsettings read`.
    if args.iter().any(|a| a == "--xsettings") {
        let owner = conn.get_selection_owner(atom(format!("_XSETTINGS_S{n}").as_bytes())).expect("asked").reply().expect("an owner").owner;
        let got = conn.get_property(false, owner, atom(b"_XSETTINGS_SETTINGS"), AtomEnum::ANY, 0, 1 << 16).expect("asked").reply().expect("the settings");
        let b = got.value;
        let word = |at: usize| u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
        let pad = |n: usize| n.div_ceil(4) * 4;
        let mut at = 12;
        for _ in 0..word(8) {
            let kind = b[at];
            let len = usize::from(u16::from_le_bytes([b[at + 2], b[at + 3]]));
            let name = String::from_utf8_lossy(&b[at + 4..at + 4 + len]).into_owned();
            at += 4 + pad(len) + 4;
            match kind {
                0 => {
                    println!("xsetting {name}={}", word(at) as i32);
                    at += 4;
                }
                1 => {
                    let l = word(at) as usize;
                    println!("xsetting {name}={}", String::from_utf8_lossy(&b[at + 4..at + 4 + l]));
                    at += 4 + pad(l);
                }
                _ => at += 8,
            }
        }
        println!("xsettings read");
    }
    // `--xdnd-target`: XdndAware, any drag accepted as a copy; dropped, its
    // text/plain read and printed (`x11 dropped TEXT`), and the source told.
    let xdnd = args.iter().any(|a| a == "--xdnd-target");
    let [aware, enter, position, status, drop, finished, selection, copy_action, plain, dropped_into, leave] =
        [&b"XdndAware"[..], b"XdndEnter", b"XdndPosition", b"XdndStatus", b"XdndDrop", b"XdndFinished", b"XdndSelection", b"XdndActionCopy", b"text/plain", b"STROMA_DROP", b"XdndLeave"]
            .map(atom);
    // `--xdnd-source TEXT`: a press on the window drags TEXT (text/plain) by
    // XDND, as an X11 toolkit does: the window under the pointer told where
    // it is, the drop told on release; `x11 drag finished` when it is taken.
    let dragged = value("--xdnd-source");
    let text = atom(b"TEXT");
    let mut dragging = false;
    let mut over: u32 = 0;
    if xdnd {
        conn.change_property32(PropMode::REPLACE, win, aware, AtomEnum::ATOM, &[5]).expect("aware");
        conn.flush().expect("flushed");
    }
    let mut dropping_from = 0;
    let tell = |to: u32, kind: u32, data: [u32; 5]| {
        conn.send_event(false, to, EventMask::NO_EVENT, ClientMessageEvent::new(32, to, kind, data)).expect("told");
        conn.flush().expect("flushed");
    };
    loop {
        match conn.wait_for_event().expect("an event") {
            Event::ButtonPress(_) if dragged.is_some() => {
                conn.set_selection_owner(win, selection, x11rb::CURRENT_TIME).expect("owned");
                conn.flush().expect("flushed");
                dragging = true;
                println!("x11 dragging");
            }
            Event::MotionNotify(m) if dragging => {
                let under = conn.query_pointer(root).expect("asked").reply().expect("the pointer").child;
                if under != over {
                    if over != 0 {
                        tell(over, leave, [win, 0, 0, 0, 0]);
                    }
                    over = 0;
                    let is_aware = under != 0
                        && conn.get_property(false, under, aware, AtomEnum::ATOM, 0, 1).expect("asked").reply().is_ok_and(|p| p.value32().and_then(|mut v| v.next()).is_some());
                    if is_aware {
                        over = under;
                        tell(over, enter, [win, 5 << 24, plain, 0, 0]);
                    }
                }
                if over != 0 {
                    tell(over, position, [win, 0, ((m.root_x as u32) << 16) | (m.root_y as u16 as u32), m.time, copy_action]);
                }
            }
            Event::ButtonRelease(r) if dragging => {
                dragging = false;
                if over != 0 {
                    tell(over, drop, [win, 0, r.time, 0, 0]);
                }
            }
            Event::SelectionRequest(r) if r.selection == selection && dragged.is_some() => {
                // Smithay asks text/plain by X's own name for it, TEXT, as
                // X11 toolkits offer it.
                let ok = r.target == plain || r.target == text;
                if ok {
                    conn.change_property8(PropMode::REPLACE, r.requestor, r.property, r.target, dragged.as_deref().unwrap_or_default().as_bytes()).expect("given");
                }
                let notify = SelectionNotifyEvent {
                    response_type: SELECTION_NOTIFY_EVENT,
                    sequence: 0,
                    time: r.time,
                    requestor: r.requestor,
                    selection: r.selection,
                    target: r.target,
                    property: if ok { r.property } else { x11rb::NONE },
                };
                conn.send_event(false, r.requestor, EventMask::NO_EVENT, notify).expect("notified");
                conn.flush().expect("flushed");
            }
            Event::ClientMessage(e) if dragged.is_some() && e.type_ == finished => println!("x11 drag finished"),
            Event::ClientMessage(e) if xdnd && e.type_ == enter => println!("xdnd entered"),
            Event::ClientMessage(e) if xdnd && e.type_ == position => {
                tell(e.data.as_data32()[0], status, [win, 1, 0, 0, copy_action]);
            }
            Event::ClientMessage(e) if xdnd && e.type_ == drop => {
                let d = e.data.as_data32();
                dropping_from = d[0];
                conn.convert_selection(win, selection, plain, dropped_into, d[2]).expect("asked");
                conn.flush().expect("flushed");
            }
            Event::SelectionNotify(n) if xdnd && n.selection == selection => {
                let got = conn.get_property(true, win, dropped_into, AtomEnum::ANY, 0, 1 << 20).expect("asked").reply().expect("the text");
                println!("x11 dropped {}", String::from_utf8_lossy(&got.value));
                tell(dropping_from, finished, [win, 1, copy_action, 0, 0]);
            }
            Event::SelectionRequest(r) => {
                let text = copy.clone().unwrap_or_default();
                let ok = if r.target == targets {
                    conn.change_property32(PropMode::REPLACE, r.requestor, r.property, AtomEnum::ATOM, &[targets, utf8]).expect("told");
                    true
                } else if r.target == utf8 {
                    conn.change_property8(PropMode::REPLACE, r.requestor, r.property, utf8, text.as_bytes()).expect("given");
                    true
                } else {
                    false
                };
                let notify = SelectionNotifyEvent {
                    response_type: SELECTION_NOTIFY_EVENT,
                    sequence: 0,
                    time: r.time,
                    requestor: r.requestor,
                    selection: r.selection,
                    target: r.target,
                    property: if ok { r.property } else { x11rb::NONE },
                };
                conn.send_event(false, r.requestor, EventMask::NO_EVENT, notify).expect("notified");
                conn.flush().expect("flushed");
            }
            Event::SelectionNotify(n) if n.property != x11rb::NONE => {
                let got = conn.get_property(true, win, into, AtomEnum::ANY, 0, 1 << 20).expect("asked").reply().expect("the text");
                println!("pasted {}", String::from_utf8_lossy(&got.value));
            }
            Event::SelectionNotify(_) => println!("pasted nothing"),
            Event::MapNotify(e) if Some(e.window) == dialog_win => {
                if dialog_full {
                    std::thread::sleep(std::time::Duration::from_millis(300));
                    let state = conn.intern_atom(false, b"_NET_WM_STATE").expect("asked").reply().expect("an atom").atom;
                    let full = conn.intern_atom(false, b"_NET_WM_STATE_FULLSCREEN").expect("asked").reply().expect("an atom").atom;
                    let ask = ClientMessageEvent::new(32, e.window, state, [1, full, 0, 1, 0]);
                    conn.send_event(false, root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, ask).expect("asked");
                    conn.flush().expect("flushed");
                    println!("x11 dialog asked fullscreen");
                }
            }
            Event::ConfigureNotify(e) if Some(e.window) == dialog_win => {
                println!("x11 dialog configured {} {} {} {}", e.x, e.y, e.width, e.height);
            }
            Event::MapNotify(_) => {
                seen_mapped = true;
                println!("x11 mapped");
                // `--leave-after MS`: unmapped and destroyed by itself that
                // long after mapping, as a program closes its own window.
                // With `--emptied`, painted clear first, as Steam's windows
                // are a moment before they close.
                if let Some(ms) = value("--leave-after").and_then(|v| v.parse().ok()) {
                    std::thread::sleep(std::time::Duration::from_millis(ms));
                    if args.iter().any(|a| a == "--emptied") {
                        conn.change_window_attributes(win, &ChangeWindowAttributesAux::new().background_pixel(0)).expect("emptied");
                        conn.clear_area(false, win, 0, 0, 0, 0).expect("cleared");
                        conn.flush().expect("flushed");
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    }
                    conn.unmap_window(win).expect("unmapped");
                    conn.destroy_window(win).expect("destroyed");
                    conn.flush().expect("flushed");
                    println!("x11 left");
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    return;
                }
                if paste {
                    std::thread::sleep(std::time::Duration::from_millis(500));
                    conn.convert_selection(win, clipboard, utf8, into, x11rb::CURRENT_TIME).expect("asked");
                    conn.flush().expect("flushed");
                }
                // `--repaint COLOUR`: painted again a moment after, as a
                // menu does when the pointer moves over an item.
                if let Some(c) = value("--repaint").and_then(|c| u32::from_str_radix(&c, 16).ok()) {
                    std::thread::sleep(std::time::Duration::from_millis(500));
                    conn.change_window_attributes(win, &ChangeWindowAttributesAux::new().background_pixel(c)).expect("repainted");
                    conn.clear_area(false, win, 0, 0, 0, 0).expect("cleared");
                    conn.flush().expect("flushed");
                    println!("x11 repainted");
                }
            }
            Event::ConfigureNotify(e) if e.window == win => {
                println!("x11 configured {} {} {} {}", e.x, e.y, e.width, e.height);
                if seen_mapped && (e.x, e.y) != (0, 0) && let Some((dx, dy)) = menu.take() {
                    let m = conn.generate_id().expect("an id");
                    let aux = CreateWindowAux::new().background_pixel(0x40_c0_40).override_redirect(1);
                    conn.create_window(x11rb::COPY_DEPTH_FROM_PARENT, m, root, e.x + dx, e.y + dy, 120, 60, 0, WindowClass::INPUT_OUTPUT, 0, &aux).expect("a menu");
                    conn.map_window(m).expect("mapped");
                    conn.flush().expect("flushed");
                    println!("x11 menu");
                }
                if seen_mapped && (e.x, e.y) != (0, 0) && std::mem::take(&mut dialog) {
                    let d = conn.generate_id().expect("an id");
                    let aux = CreateWindowAux::new().background_pixel(0xc0_40_40).event_mask(EventMask::STRUCTURE_NOTIFY);
                    dialog_win = Some(d);
                    conn.create_window(x11rb::COPY_DEPTH_FROM_PARENT, d, root, 0, 0, 300, 200, 0, WindowClass::INPUT_OUTPUT, 0, &aux).expect("a dialog");
                    conn.change_property8(PropMode::REPLACE, d, AtomEnum::WM_CLASS, AtomEnum::STRING, b"stroma-x11-dialog\0stroma-x11-dialog\0").expect("its class");
                    conn.change_property32(PropMode::REPLACE, d, AtomEnum::WM_TRANSIENT_FOR, AtomEnum::WINDOW, &[win]).expect("its parent");
                    // WM_NORMAL_HINTS: the least and the greatest size one.
                    let mut hints = [0u32; 18];
                    hints[0] = 16 | 32;
                    (hints[5], hints[6], hints[7], hints[8]) = (300, 200, 300, 200);
                    conn.change_property32(PropMode::REPLACE, d, AtomEnum::WM_NORMAL_HINTS, AtomEnum::WM_SIZE_HINTS, &hints).expect("its size");
                    conn.map_window(d).expect("mapped");
                    conn.flush().expect("flushed");
                    println!("x11 dialog");
                }
            }
            Event::ClientMessage(e) if e.data.as_data32()[0] == delete => {
                println!("closed");
                return;
            }
            _ => {}
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--x11") {
        x11(&args);
        return;
    }
    if let Some(i) = args.iter().position(|a| a == "--displays") {
        displays::run(args[i + 1..].chunks_exact(2).map(|c| (c[0].clone(), c[1] == "on")).collect());
        return;
    }
    if let Some(i) = args.iter().position(|a| a == "--consume") {
        let node = args.get(i + 1).and_then(|n| n.parse().ok()).expect("a node");
        let frames = args.get(i + 2).and_then(|n| n.parse().ok()).unwrap_or(60);
        let save = args.iter().position(|a| a == "--save").and_then(|i| args.get(i + 1)).cloned();
        let fps = args.iter().position(|a| a == "--fps").and_then(|i| args.get(i + 1)).and_then(|n| n.parse().ok());
        consume(node, frames, args.iter().any(|a| a == "--dmabuf"), save, args.iter().any(|a| a == "--cursor-meta"), fps);
        return;
    }
    let value = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    // A terminal: each line written to the file is a client of its own
    // started from here, through a shell.
    if let Some(file) = value("--runs") {
        std::thread::spawn(move || {
            let exe = std::env::current_exe().expect("this program");
            let mut done = 0;
            loop {
                let text = std::fs::read_to_string(&file).unwrap_or_default();
                for line in text.lines().skip(done) {
                    let _ = std::process::Command::new("/bin/sh").args(["-c", &format!("{} {line}; true", exe.display())]).spawn();
                    done += 1;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
    }
    let app_id = value("--app-id").unwrap_or_else(|| "stroma.test".into());
    let colour = value("--colour")
        .and_then(|c| u32::from_str_radix(&c, 16).ok())
        .map_or([0x40, 0x80, 0xc0], |c| [(c >> 16) as u8, (c >> 8) as u8, c as u8]);
    let animate = value("--animate").and_then(|s| s.parse::<f64>().ok()).map(Duration::from_secs_f64);

    let conn = Connection::connect_to_env().expect("a Wayland compositor (WAYLAND_DISPLAY)");
    let (globals, mut queue) = registry_queue_init(&conn).expect("a registry");
    let qh = queue.handle();
    let compositor = CompositorState::bind(&globals, &qh).expect("wl_compositor");
    let xdg = XdgShell::bind(&globals, &qh).expect("xdg_wm_base");
    let shm = Shm::bind(&globals, &qh).expect("wl_shm");
    // The seat before the surface, as a toolkit binds it: its pointer is
    // asked for before the surface is first drawn, so a compositor that
    // brings the pointer to it then is heard.
    let seats = SeatState::new(&globals, &qh);
    // `--wallpaper`: a layer surface on the background layer, over the
    // whole screen, as a shell's wallpaper.
    let wallpaper = args.iter().any(|a| a == "--wallpaper");
    let bar = if wallpaper { Some(0) } else { value("--bar").and_then(|h| h.parse::<u32>().ok()) };
    let lock = args.iter().any(|a| a == "--lock").then(|| SessionLockState::new(&globals, &qh));
    let shell = match bar {
        _ if lock.is_some() => Shell::Lock(lock.as_ref().unwrap().lock(&qh).expect("ext_session_lock_manager_v1"), None),
        Some(height) => {
            let layers = LayerShell::bind(&globals, &qh).expect("zwlr_layer_shell_v1");
            let (layer, name) = if wallpaper { (Layer::Background, "stroma-test-wallpaper") } else { (Layer::Top, "stroma-test-bar") };
            let l = layers.create_layer_surface(&qh, compositor.create_surface(&qh), layer, Some(name), None);
            if wallpaper {
                l.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
                l.set_exclusive_zone(-1);
            } else {
                l.set_anchor(Anchor::TOP | Anchor::LEFT | Anchor::RIGHT);
                // `--zone N` keeps N instead of its height (0: over the windows).
                let zone = value("--zone").and_then(|z| z.parse().ok()).unwrap_or(height as i32);
                l.set_exclusive_zone(zone);
            }
            l.set_size(0, height);
            l.commit();
            Shell::Bar(l)
        }
        None => {
            // `--decorated`: decorations asked of the server (xdg-decoration),
            // as most programs that draw none of their own do.
            let decorations = if args.iter().any(|a| a == "--decorated") { WindowDecorations::RequestServer } else { WindowDecorations::None };
            let window = xdg.create_window(compositor.create_surface(&qh), decorations, &qh);
            window.set_title("Stroma test client");
            window.set_app_id(app_id);
            if let Some(i) = args.iter().position(|a| a == "--fixed") {
                let (w, h): (u32, u32) = (args[i + 1].parse().expect("a width"), args[i + 2].parse().expect("a height"));
                window.set_min_size(Some((w, h)));
                window.set_max_size(Some((w, h)));
            }
            if args.iter().any(|a| a == "--fullscreen") {
                window.set_fullscreen(None);
            }
            // Maximized asked before the first commit, as GTK 4 does for a
            // window remembered maximized (Hylki).
            if args.iter().any(|a| a == "--maximized") {
                window.set_maximized();
            }
            // `--dialog`: marked a dialog (xdg-dialog-v1), with no parent;
            // `--modal` also modal.
            let modal = args.iter().any(|a| a == "--modal");
            if modal || args.iter().any(|a| a == "--dialog") {
                use smithay_client_toolkit::reexports::protocols::xdg::dialog::v1::client::xdg_wm_dialog_v1::XdgWmDialogV1;
                let dialogs: XdgWmDialogV1 = globals.bind(&qh, 1..=1, Ignore).expect("xdg_wm_dialog_v1");
                let dialog = dialogs.get_xdg_dialog(window.xdg_toplevel(), &qh, Ignore);
                if modal {
                    dialog.set_modal();
                }
            }
            // `--import HANDLE`: another client's exported window named as
            // its parent before its first commit (as Genoma does);
            // `--import-late HANDLE` just after it (as GTK's portal does).
            let import = |late: bool| {
                use smithay_client_toolkit::reexports::protocols::xdg::foreign::zv2::client::zxdg_importer_v2::ZxdgImporterV2;
                if let Some(handle) = value(if late { "--import-late" } else { "--import" }) {
                    let importer: ZxdgImporterV2 = globals.bind(&qh, 1..=1, Ignore).expect("zxdg_importer_v2");
                    importer.import_toplevel(handle, &qh, Ignore).set_parent_of(window.wl_surface());
                }
            };
            import(false);
            window.commit();
            import(true);
            if args.iter().any(|a| a == "--export") {
                let exporter: ZxdgExporterV2 = globals.bind(&qh, 1..=1, Ignore).expect("zxdg_exporter_v2");
                exporter.export_toplevel(window.wl_surface(), &qh, Exported);
            }
            Shell::Window(window)
        }
    };
    let pool = SlotPool::new(256 * 256 * 4, &shm).expect("a shm pool");
    let popup_wanted = args.iter().position(|a| a == "--popup").and_then(|i| Some((args.get(i + 1)?.parse().ok()?, args.get(i + 2)?.parse().ok()?)));
    let mut client = Client {
        registry: RegistryState::new(&globals),
        outputs: OutputState::new(&globals, &qh),
        sub_wanted: args.iter().position(|a| a == "--subsurface").and_then(|i| {
            let n = |k: usize| args.get(i + k)?.parse::<i32>().ok();
            Some((n(1)?, n(2)?, n(3)?, n(4)?))
        }),
        sub_gone: args.iter().any(|a| a == "--sub-gone"),
        subcompositor: smithay_client_toolkit::subcompositor::SubcompositorState::bind(compositor.wl_compositor().clone(), &globals, &qh).ok(),
        sub: None,
        child_wanted: args.iter().any(|a| a == "--child") && !args.iter().any(|a| a == "--on-press"),
        child_on_press: args.iter().any(|a| a == "--on-press"),
        viewer: args.iter().any(|a| a == "--viewer"),
        child: None,
        tabs: args.iter().any(|a| a == "--tabs" || a == "--one-tab").then(|| globals.bind(&qh, 1..=1, Ignore).expect("xdg_toplevel_drag_manager_v1")),
        one_tab: args.iter().any(|a| a == "--one-tab"),
        tab: None,
        shm,
        pool,
        shell,
        size: (256, 256),
        colour,
        animate_for: animate,
        animate: None,
        beat: value("--beat").and_then(|v| v.parse().ok()).map(Duration::from_millis),
        behind: Duration::from_micros(value("--behind").and_then(|v| v.parse().ok()).unwrap_or(0)),
        animated: 0,
        input_later: args.iter().any(|a| a == "--input-later"),
        remap: args.iter().any(|a| a == "--remap"),
        active: None,
        configured: false,
        exit: false,
        compositor,
        xdg,
        popup_wanted,
        popup: None,
        grab: args.iter().any(|a| a == "--grab"),
        title_bar: args.iter().any(|a| a == "--title-bar"),
        popup_inside: args.iter().any(|a| a == "--popup-inside"),
        seats,
        pointer: None,
        clear: args.iter().any(|a| a == "--clear"),
        opaque: args.iter().any(|a| a == "--opaque"),
        stripes: value("--stripes").and_then(|n| n.parse().ok()),
        title_later: value("--title-later"),
        fixed: args.iter().position(|a| a == "--fixed").map(|i| (args[i + 1].parse().expect("a width"), args[i + 2].parse().expect("a height"))),
        blur: None,
        pq: None,
        viewport: None,
        spare: value("--spare").and_then(|s| s.parse().ok()).unwrap_or(0),
        rooms: Vec::new(),
        rooms_want: None,
        ime: None,
        text: String::new(),
        keys_wanted: value("--keys").map(|m| match m.as_str() {
            "exclusive" => KeyboardInteractivity::Exclusive,
            "on_demand" => KeyboardInteractivity::OnDemand,
            _ => KeyboardInteractivity::None,
        }),
        keyboard: None,
        touch: None,
        presentation: args.iter().any(|a| a == "--presentation").then(|| globals.bind(&qh, 1..=1, Ignore).expect("wp_presentation")),
        drag: args.iter().any(|a| ["--drag", "--accept", "--tabs", "--one-tab"].contains(&a.as_str())).then(|| globals.bind(&qh, 3..=3, Ignore).expect("wl_data_device_manager")),
        accept: args.iter().any(|a| a == "--accept"),
        offer: None,
        device: None,
        hold: args.iter().any(|a| a == "--lock-pointer").then(|| {
            (
                globals.bind(&qh, 1..=1, Ignore).expect("zwp_pointer_constraints_v1"),
                globals.bind(&qh, 1..=1, Ignore).expect("zwp_relative_pointer_manager_v1"),
                false,
            )
        }),
    };
    let gains: Option<Vec<f64>> = args.iter().position(|a| a == "--gamma").map(|i| args[i + 1..i + 4].iter().map(|v| v.parse().expect("a gain")).collect());
    if let Some(gains) = gains {
        use smithay_client_toolkit::reexports::protocols_wlr::gamma_control::v1::client::zwlr_gamma_control_manager_v1::ZwlrGammaControlManagerV1;
        let manager: ZwlrGammaControlManagerV1 = globals.bind(&qh, 1..=1, Ignore).expect("zwlr_gamma_control_manager_v1");
        queue.roundtrip(&mut client).expect("the outputs");
        let nth = value("--gamma-monitor").and_then(|n| n.parse().ok()).unwrap_or(0);
        let output = client.outputs.outputs().nth(nth).expect("an output");
        let control = manager.get_gamma_control(&output, &qh, Ignore);
        let mut ramps = Vec::with_capacity(256 * 6);
        for g in &gains {
            for i in 0..256u32 {
                ramps.extend_from_slice(&((f64::from(i) / 255.0 * g * 65535.0).round() as u16).to_ne_bytes());
            }
        }
        let fd = rustix::fs::memfd_create(c"gamma", rustix::fs::MemfdFlags::CLOEXEC).expect("a memfd");
        rustix::io::write(&fd, &ramps).expect("written");
        rustix::fs::seek(&fd, rustix::fs::SeekFrom::Start(0)).expect("rewound");
        control.set_gamma(std::os::fd::AsFd::as_fd(&fd));
        queue.roundtrip(&mut client).expect("set");
        println!("gamma");
        // Kept while the client lives: the ramps go with it.
        std::mem::forget(control);
    }
    if let Some(blur) = value("--soften").and_then(|b| b.parse::<f64>().ok()) {
        use scene_protocol::stroma_scene_manager_v1::StromaSceneManagerV1;
        let manager: StromaSceneManagerV1 = globals.bind(&qh, 5..=5, Ignore).expect("stroma_scene_manager_v1 version 5");
        queue.roundtrip(&mut client).expect("the outputs");
        let output = client.outputs.outputs().next().expect("an output");
        let name = client.outputs.info(&output).and_then(|i| i.name).unwrap_or_default();
        manager.timing("soften".into(), 0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 0.0);
        manager.soften(name, blur);
        queue.roundtrip(&mut client).expect("told");
        println!("softened");
        std::mem::forget(manager);
    }
    if let Some(ground) = value("--look").and_then(|c| u32::from_str_radix(&c, 16).ok()) {
        use scene_protocol::stroma_scene_manager_v1::StromaSceneManagerV1;
        let manager: StromaSceneManagerV1 = globals.bind(&qh, 5..=5, Ignore).expect("stroma_scene_manager_v1 version 5");
        let look = |m: &StromaSceneManagerV1, ground: u32| m.window_look(0xc0a0_60ff, 0x8060_20ff, ground << 8 | 0xff, 2.0, 180.0, 12.0);
        look(&manager, ground);
        queue.roundtrip(&mut client).expect("told");
        println!("looked");
        if let Some(next) = value("--then-look").and_then(|c| u32::from_str_radix(&c, 16).ok()) {
            let conn = conn.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(3));
                look(&manager, next);
                conn.flush().expect("told");
                println!("looked again");
                std::mem::forget(manager);
            });
        } else {
            std::mem::forget(manager);
        }
    }
    if args.iter().any(|a| a == "--scene-resource") {
        use scene_protocol::stroma_scene_manager_v1::StromaSceneManagerV1;
        let manager: StromaSceneManagerV1 = globals.bind(&qh, 1..=1, Ignore).expect("stroma_scene_manager_v1");
        // One pixel: width, height, RGBA.
        let bytes = [1u32.to_le_bytes(), 1u32.to_le_bytes(), [255; 4]].concat();
        let fd = rustix::fs::memfd_create(c"resource", rustix::fs::MemfdFlags::CLOEXEC).expect("a memfd");
        rustix::io::write(&fd, &bytes).expect("written");
        manager.resource(2, 0, 1, std::os::fd::AsFd::as_fd(&fd), bytes.len() as u32);
        queue.roundtrip(&mut client).expect("sent");
        println!("resource");
        std::mem::forget(manager);
    }
    if let Some(colour) = value("--scene-list").and_then(|c| u32::from_str_radix(&c, 16).ok()) {
        use genoma_scene::{Kind, Prop, Role, Scene, Value};
        use scene_protocol::stroma_scene_manager_v1::StromaSceneManagerV1;
        let fonts = std::sync::Arc::new(std::sync::Mutex::new(genoma_render::cosmic_text::FontSystem::new_with_fonts(std::iter::empty())));
        let mut scene = Scene::new(fonts);
        let (root, shape) = (scene.root(), scene.create(Kind::Capsule, Role::None));
        scene.append(root, shape);
        let part = |shift: u32| ((colour >> shift) & 0xff) as f32 / 255.0;
        for (p, v) in [
            (Prop::Width, Value::Number(300.0)),
            (Prop::Height, Value::Number(40.0)),
            (Prop::Radius, Value::Number(0.0)),
            (Prop::Fill, Value::Color([part(16), part(8), part(0), 1.0])),
        ] {
            scene.set(shape, p, v, None).expect("a shape");
        }
        scene.layout(None, None);
        let (list, resources) = genoma_render::wire::Encoder::default().encode(&scene.draw_list(1.0));
        assert!(resources.is_empty(), "a shape needs no resource");
        // No glass: no shapes, and its five numbers at nothing.
        let bytes = [vec![0u8; 24], list].concat();
        let fd = rustix::fs::memfd_create(c"list", rustix::fs::MemfdFlags::CLOEXEC).expect("a memfd");
        rustix::io::write(&fd, &bytes).expect("written");
        let manager: StromaSceneManagerV1 = globals.bind(&qh, 1..=1, Ignore).expect("stroma_scene_manager_v1");
        let surface = client.shell.wl_surface().clone();
        let drawn = manager.get_scene(&surface, &qh, Ignore);
        drawn.set_list(std::os::fd::AsFd::as_fd(&fd), bytes.len() as u32, 1.0);
        surface.commit();
        queue.roundtrip(&mut client).expect("sent");
        println!("list");
        std::mem::forget((manager, drawn));
    }
    if let Some(i) = args.iter().position(|a| a == "--type") {
        use smithay_client_toolkit::reexports::protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1;
        let (mods, key): (u32, u32) = (args[i + 1].parse().expect("a mask"), args[i + 2].parse().expect("a key"));
        queue.roundtrip(&mut client).expect("the seat");
        let seat = client.seats.seats().next().expect("a seat");
        let manager: ZwpVirtualKeyboardManagerV1 = globals.bind(&qh, 1..=1, Ignore).expect("zwp_virtual_keyboard_manager_v1");
        let keyboard = manager.create_virtual_keyboard(&seat, &qh, Ignore);
        let keymap = b"xkb_keymap { xkb_keycodes { include \"evdev\" }; xkb_types { include \"complete\" }; xkb_compatibility { include \"complete\" }; xkb_symbols { include \"pc+us\" }; };\0";
        let fd = rustix::fs::memfd_create(c"keymap", rustix::fs::MemfdFlags::CLOEXEC).expect("a memfd");
        rustix::io::write(&fd, keymap).expect("written");
        keyboard.keymap(1, std::os::fd::AsFd::as_fd(&fd), keymap.len() as u32);
        keyboard.modifiers(mods, 0, 0, 0);
        keyboard.key(0, key, 1);
        keyboard.key(1, key, 0);
        keyboard.modifiers(0, 0, 0, 0);
        queue.roundtrip(&mut client).expect("typed");
        println!("typed");
        std::mem::forget((manager, keyboard));
    }
    if let Some(i) = args.iter().position(|a| a == "--tissue-look") {
        use scene_protocol::stroma_scene_manager_v1::StromaSceneManagerV1;
        let (opacity, padding): (f64, f64) = (args[i + 1].parse().expect("opacity"), args[i + 2].parse().expect("padding"));
        let manager: StromaSceneManagerV1 = globals.bind(&qh, 6..=6, Ignore).expect("stroma_scene_manager_v1 version 6");
        manager.tissue_look(opacity, padding);
        queue.roundtrip(&mut client).expect("told");
        println!("tissue look");
        std::mem::forget(manager);
    }
    if let Some(i) = args.iter().position(|a| a == "--point") {
        use smithay_client_toolkit::reexports::protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1;
        let (x, y): (u32, u32) = (args[i + 1].parse().expect("x"), args[i + 2].parse().expect("y"));
        let manager: ZwlrVirtualPointerManagerV1 = globals.bind(&qh, 1..=2, Ignore).expect("zwlr_virtual_pointer_manager_v1");
        let pointer = manager.create_virtual_pointer(None, &qh, Ignore);
        pointer.motion_absolute(0, x, y, 1920, 1080);
        pointer.frame();
        queue.roundtrip(&mut client).expect("moved");
        println!("pointed");
    }
    let typing = value("--ime").is_some() || args.iter().any(|a| a == "--text");
    if typing {
        queue.roundtrip(&mut client).expect("the seat");
    }
    if let Some(text) = value("--ime") {
        let manager: ZwpInputMethodManagerV2 = globals.bind(&qh, 1..=1, Ignore).expect("zwp_input_method_manager_v2");
        let seat = client.seats.seats().next().expect("a seat");
        let im = manager.get_input_method(&seat, &qh, Typing);
        client.ime = Some((im, text, false, 0));
    }
    if args.iter().any(|a| a == "--text") {
        let manager: ZwpTextInputManagerV3 = globals.bind(&qh, 1..=1, Ignore).expect("zwp_text_input_manager_v3");
        let seat = client.seats.seats().next().expect("a seat");
        std::mem::forget(manager.get_text_input(&seat, &qh, Typing));
    }
    if let Some(i) = args.iter().position(|a| a == "--rooms") {
        client.rooms_want = args.get(i + 1).filter(|a| !a.starts_with("--")).cloned();
        let _: ExtWorkspaceManagerV1 = globals.bind(&qh, 1..=1, Rooms).expect("ext_workspace_manager_v1");
    }
    if args.iter().any(|a| a == "--fractional") && !matches!(client.shell, Shell::Lock(..)) {
        use smithay_client_toolkit::reexports::protocols::wp::fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1;
        let manager: WpFractionalScaleManagerV1 = globals.bind(&qh, 1..=1, Ignore).expect("wp_fractional_scale_manager_v1");
        let _ = manager.get_fractional_scale(client.shell.wl_surface(), &qh, Fractional);
    }
    if let Some(s) = value("--viewport").and_then(|s| s.parse::<f64>().ok()) {
        use smithay_client_toolkit::reexports::protocols::wp::viewporter::client::wp_viewporter::WpViewporter;
        let viewporter: WpViewporter = globals.bind(&qh, 1..=1, Ignore).expect("wp_viewporter");
        client.viewport = Some((s, viewporter.get_viewport(client.shell.wl_surface(), &qh, Ignore)));
    }
    if args.iter().any(|a| a == "--blur") && !matches!(client.shell, Shell::Lock(..)) {
        use smithay_client_toolkit::reexports::protocols::ext::background_effect::v1::client::ext_background_effect_manager_v1::ExtBackgroundEffectManagerV1;
        let manager: ExtBackgroundEffectManagerV1 = globals.bind(&qh, 1..=1, Ignore).expect("ext_background_effect_manager_v1");
        client.blur = Some(manager.get_background_effect(client.shell.wl_surface(), &qh, Ignore));
    }
    if args.iter().any(|a| a == "--pq") && !matches!(client.shell, Shell::Lock(..)) {
        use smithay_client_toolkit::reexports::protocols::wp::color_management::v1::client::wp_color_manager_v1::{Primaries, RenderIntent, TransferFunction, WpColorManagerV1};
        let manager: WpColorManagerV1 = globals.bind(&qh, 1..=1, Ignore).expect("wp_color_manager_v1");
        let params = manager.create_parametric_creator(&qh, Ignore);
        params.set_tf_named(TransferFunction::St2084Pq);
        params.set_primaries_named(Primaries::Bt2020);
        let description = params.create(&qh, Ignore);
        let colour = manager.get_surface(client.shell.wl_surface(), &qh, Ignore);
        colour.set_image_description(&description, RenderIntent::Perceptual);
        client.pq = Some(colour);
    }
    if let Some(path) = value("--icc") {
        // Its pixels said to be what an ICC profile says; told whether
        // Stroma takes it (`icc ready`) or not (`icc failed`).
        use smithay_client_toolkit::reexports::protocols::wp::color_management::v1::client::wp_color_manager_v1::WpColorManagerV1;
        let manager: WpColorManagerV1 = globals.bind(&qh, 1..=1, Ignore).expect("wp_color_manager_v1");
        let file = std::fs::File::open(&path).expect("--icc FILE");
        let length = file.metadata().expect("its size").len() as u32;
        let creator = manager.create_icc_creator(&qh, Ignore);
        creator.set_icc_file(std::os::fd::AsFd::as_fd(&file), 0, length);
        // Set on the surface once ready, as the protocol asks.
        let _ = creator.create(&qh, IccTold);
        client.pq = Some(manager.get_surface(client.shell.wl_surface(), &qh, Ignore));
    }
    if args.iter().any(|a| a == "--tear") {
        // A game with its vertical sync off.
        use smithay_client_toolkit::reexports::protocols::wp::tearing_control::v1::client::{wp_tearing_control_manager_v1::WpTearingControlManagerV1, wp_tearing_control_v1::PresentationHint};
        let manager: WpTearingControlManagerV1 = globals.bind(&qh, 1..=1, Ignore).expect("wp_tearing_control_manager_v1");
        manager.get_tearing_control(client.shell.wl_surface(), &qh, Ignore).set_presentation_hint(PresentationHint::Async);
    }
    if args.iter().any(|a| a == "--describe") && !matches!(client.shell, Shell::Lock(..)) {
        // What a terminal asks first: what its screen is, field by field.
        use smithay_client_toolkit::reexports::protocols::wp::color_management::v1::client::wp_color_manager_v1::WpColorManagerV1;
        let manager: WpColorManagerV1 = globals.bind(&qh, 1..=1, Ignore).expect("wp_color_manager_v1");
        let feedback = manager.get_surface_feedback(client.shell.wl_surface(), &qh, Ignore);
        let preferred = feedback.get_preferred(&qh, Ignore);
        let _ = preferred.get_information(&qh, Told);
    }
    let number = |name: &str| args.iter().position(|a| a == name).map(|i| args[i + 1].parse::<u32>().expect("a number"));
    if let Some(n) = number("--inhibit") {
        use smithay_client_toolkit::reexports::protocols::wp::idle_inhibit::zv1::client::zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1;
        let manager: ZwpIdleInhibitManagerV1 = globals.bind(&qh, 1..=1, Ignore).expect("zwp_idle_inhibit_manager_v1");
        let held: Vec<_> = (0..n).map(|_| manager.create_inhibitor(client.shell.wl_surface(), &qh, Ignore)).collect();
        for inhibitor in held.iter().take(number("--release").unwrap_or(0) as usize) {
            inhibitor.destroy();
        }
        println!("inhibiting");
    }
    if let Some(ms) = number("--idle") {
        let notifier: ExtIdleNotifierV1 = globals.bind(&qh, 1..=1, Ignore).expect("ext_idle_notifier_v1");
        let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=1, Ignore).expect("wl_seat");
        notifier.get_idle_notification(ms, &seat, &qh, Idleness);
    }
    if let Some(ms) = value("--activate-after") {
        let activation: XdgActivationV1 = globals.bind(&qh, 1..=1, Ignore).expect("xdg_activation_v1");
        let surface = client.shell.wl_surface().clone();
        let after = Duration::from_millis(ms.parse().expect("--activate-after MS"));
        let token = activation.get_activation_token(&qh, Activation { activation: activation.clone(), surface: surface.clone(), after });
        token.set_surface(&surface);
        token.commit();
    }
    while !client.exit {
        if queue.blocking_dispatch(&mut client).is_err() {
            break;
        }
    }
}

impl Client {
    fn open_child(&mut self, qh: &QueueHandle<Client>) {
        let Shell::Window(parent) = &self.shell else { return };
        let child = self.xdg.create_window(self.compositor.create_surface(qh), WindowDecorations::None, qh);
        child.set_title("Stroma test child");
        child.set_app_id("stroma.test");
        if self.viewer {
            child.set_fullscreen(None);
        } else if self.tabs.is_none() {
            child.set_parent(Some(parent));
        }
        child.commit();
        self.child = Some(child);
    }

    fn draw(&mut self, qh: &QueueHandle<Client>) {
        if self.sub_gone
            && self.animated > 30
            && let Some((subsurface, surface)) = self.sub.take()
        {
            subsurface.destroy();
            surface.destroy();
            println!("sub gone");
        }
        let (w, h) = self.size;
        // Through a viewport, the buffer is the size times its scale, in
        // pixels; the surface stays the size.
        let (bw, bh) = self.viewport.as_ref().map_or((w, h), |(s, _)| ((f64::from(w) * s).round() as u32, (f64::from(h) * s).round() as u32));
        let (shown, bw) = (bw, bw + if self.viewport.is_some() { self.spare } else { 0 });
        let stride = bw as i32 * 4;
        let (buffer, canvas) = self.pool.create_buffer(bw as i32, bh as i32, stride, wl_shm::Format::Argb8888).expect("a buffer");
        // Animating, the colour's brightness steps each frame: every frame
        // is a different picture.
        let step = (self.animated % 64) as u8;
        let [r, g, b] = self.colour.map(|c| c.saturating_add(step));
        let pixel = if self.clear { [0, 0, 0, 0] } else { [b, g, r, 0xff] };
        // One pixel, then copied onto twice as many each time: a few
        // copies, fast even unoptimised, so the client never paces the test.
        canvas[..4].copy_from_slice(&pixel);
        let mut filled = 4;
        while filled < canvas.len() {
            let n = filled.min(canvas.len() - filled);
            canvas.copy_within(..n, filled);
            filled += n;
        }
        if let Some(n) = self.stripes.filter(|n| *n > 0) {
            for (i, px) in canvas.chunks_exact_mut(4).enumerate() {
                let x = i as u32 % bw;
                let v = if (x / n).is_multiple_of(2) { 0 } else { 0xff };
                px.copy_from_slice(&[v, v, v, 0xff]);
            }
        }
        if bw > shown {
            for (i, px) in canvas.chunks_exact_mut(4).enumerate() {
                if i as u32 % bw >= shown {
                    px.copy_from_slice(&[0, 0, 0, 0xff]);
                }
            }
        }
        let surface = self.shell.wl_surface();
        if let Some(effect) = &self.blur {
            let region = smithay_client_toolkit::compositor::Region::new(&self.compositor).expect("a region");
            region.add(0, 0, w as i32, h as i32);
            effect.set_blur_region(Some(region.wl_region()));
        }
        if self.opaque {
            let region = smithay_client_toolkit::compositor::Region::new(&self.compositor).expect("a region");
            region.add(0, 0, w as i32, h as i32);
            surface.set_opaque_region(Some(region.wl_region()));
        }
        if self.input_later && self.animate.is_some() {
            let none = smithay_client_toolkit::compositor::Region::new(&self.compositor).expect("a region");
            surface.set_input_region(Some(none.wl_region()));
        }
        if let Some((_, viewport)) = &self.viewport {
            viewport.set_destination(w as i32, h as i32);
            if bw > shown {
                viewport.set_source(0.0, 0.0, f64::from(shown), f64::from(bh));
            }
        }
        surface.damage_buffer(0, 0, bw as i32, bh as i32);
        // Animating, the next callback is asked for even past the end: its
        // coming is what says the animation is over.
        if self.animate.is_some() || self.remap {
            surface.frame(qh, FrameCallbackData(surface.clone()));
        }
        if let Some(p) = &self.presentation {
            p.feedback(surface, qh, Feedback);
        }
        buffer.attach_to(surface).expect("attached");
        self.shell.commit();
    }
}

impl CompositorHandler for Client {
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, scale: i32) {
        println!("buffer scale {scale}");
    }
    fn transform_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: wl_output::Transform) {}
    fn frame(&mut self, _: &Connection, qh: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {
        // Shown once: the picture taken away (an unmap, which resets the
        // window), then an empty commit and fullscreen asked, as gamescope
        // does; the next configure draws it again.
        if self.remap {
            self.remap = false;
            if let Shell::Window(window) = &self.shell {
                println!("remapping");
                let surface = window.wl_surface();
                surface.attach(None, 0, 0);
                surface.commit();
                self.configured = false;
                surface.commit();
                window.set_fullscreen(None);
            }
            return;
        }
        let Some(until) = self.animate else { return };
        if Instant::now() >= until {
            self.animate = None;
            println!("animated {}", self.animated);
            if self.input_later {
                let surface = self.shell.wl_surface();
                surface.set_input_region(None);
                surface.commit();
            }
            return;
        }
        // Drawn when the clock on the wall says, as everything else that
        // keeps the same beat.
        if let Some(beat) = self.beat {
            let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
            std::thread::sleep(Duration::from_nanos((beat.as_nanos() - t % beat.as_nanos()) as u64) + self.behind);
        }
        self.animated += 1;
        self.draw(qh);
    }
    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, output: &wl_output::WlOutput) {
        let name = self.outputs.info(output).and_then(|i| i.name).unwrap_or_default();
        println!("on output {name}");
    }
    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
}

impl OutputHandler for Client {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl WindowHandler for Client {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, w: &Window) {
        if self.child.as_ref().is_some_and(|c| c.wl_surface() == w.wl_surface()) {
            self.child = None;
            return;
        }
        println!("closed");
        self.exit = true;
    }

    fn configure(&mut self, _: &Connection, qh: &QueueHandle<Self>, window: &Window, configure: WindowConfigure, _: u32) {
        if self.child.as_ref().is_some_and(|c| c.wl_surface() == window.wl_surface()) {
            let (w, h) = (configure.new_size.0.map_or(200, |v| v.get()) as i32, configure.new_size.1.map_or(150, |v| v.get()) as i32);
            let (buffer, canvas) = self.pool.create_buffer(w, h, w * 4, wl_shm::Format::Xrgb8888).expect("a buffer");
            canvas.fill(0x90);
            buffer.attach_to(window.wl_surface()).expect("attached");
            window.wl_surface().damage_buffer(0, 0, w, h);
            window.commit();
            println!("child {w} {h}");
            return;
        }
        if std::mem::take(&mut self.child_wanted) {
            self.open_child(qh);
        }
        // Told no size, it chooses: its fixed one, or 256 square.
        let own = self.fixed.unwrap_or((256, 256));
        let w = configure.new_size.0.map_or(own.0, |v| v.get());
        let h = configure.new_size.1.map_or(own.1, |v| v.get());
        self.configured(qh, w, h);
        if let Some(t) = self.title_later.take() {
            window.set_title(t);
            window.commit();
            println!("retitled");
        }
        if let (Some((x, y, sw, sh)), Some(sub)) = (self.sub_wanted.take(), &self.subcompositor) {
            let (subsurface, surface) = sub.create_subsurface(window.wl_surface().clone(), qh);
            let (buffer, canvas) = self.pool.create_buffer(sw, sh, sw * 4, wl_shm::Format::Xrgb8888).expect("a buffer");
            for px in canvas.chunks_exact_mut(4) {
                px.copy_from_slice(&[0x80, 0x40, 0x20, 0xff]);
            }
            buffer.attach_to(&surface).expect("attached");
            surface.damage_buffer(0, 0, sw, sh);
            subsurface.set_position(x, y);
            subsurface.set_desync();
            surface.commit();
            window.commit();
            self.sub = Some((subsurface, surface));
            println!("subsurface");
        }
        let active = configure.is_activated();
        if self.active != Some(active) {
            self.active = Some(active);
            println!("active {}", if active { "yes" } else { "no" });
        }
    }
}

impl LayerShellHandler for Client {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface) {
        println!("closed");
        self.exit = true;
    }

    fn configure(&mut self, _: &Connection, qh: &QueueHandle<Self>, _: &LayerSurface, configure: LayerSurfaceConfigure, _: u32) {
        let (w, h) = configure.new_size;
        self.configured(qh, w.max(1), h.max(1));
    }
}

impl Client {
    fn configured(&mut self, qh: &QueueHandle<Client>, w: u32, h: u32) {
        println!("configured {w} {h}");
        let first = !self.configured;
        self.configured = true;
        if first || (w, h) != self.size {
            self.size = (w, h);
            if first {
                self.animate = self.animate_for.map(|d| Instant::now() + d);
            }
            self.draw(qh);
            if first && !self.grab {
                self.open_popup(qh, None);
            }
            if first
                && let (Some(mode), Shell::Bar(l)) = (self.keys_wanted, &self.shell)
            {
                l.set_keyboard_interactivity(mode);
                l.commit();
            }
        }
    }
}

impl Client {
    /// `--drag`: text dragged from the window, a square in the window's
    /// colour as its icon, its corner 10 units left of and above the
    /// pointer (`wl_surface.offset`). Says `dragging`.
    fn start_drag(&mut self, qh: &QueueHandle<Client>, serial: u32) {
        let (Some(manager), Some(seat)) = (self.drag.as_ref(), self.seats.seats().find(|s| self.seats.info(s).is_some_and(|i| i.has_pointer))) else { return };
        let device = manager.get_data_device(&seat, qh, Drags);
        let source = manager.create_data_source(qh, Source);
        source.offer("text/plain".into());
        source.set_actions(smithay_client_toolkit::reexports::client::protocol::wl_data_device_manager::DndAction::Copy);
        if let Some(tabs) = &self.tabs {
            let tab = tabs.get_xdg_toplevel_drag(&source, qh, Ignore);
            if self.one_tab
                && let Shell::Window(w) = &self.shell
            {
                tab.attach(w.xdg_toplevel(), 100, 10);
            } else {
                self.tab = Some(tab);
            }
            device.start_drag(Some(&source), self.shell.wl_surface(), None, serial);
            println!("dragging");
            return;
        }
        let icon = self.compositor.create_surface(qh);
        let side = DRAG_ICON as i32;
        let (buffer, canvas) = self.pool.create_buffer(side, side, side * 4, wl_shm::Format::Argb8888).expect("a buffer");
        for px in canvas.chunks_exact_mut(4) {
            px.copy_from_slice(&[self.colour[2], self.colour[1], self.colour[0], 0xff]);
        }
        buffer.attach_to(&icon).expect("attached");
        icon.offset(-10, -10);
        icon.damage_buffer(0, 0, side, side);
        device.start_drag(Some(&source), self.shell.wl_surface(), Some(&icon), serial);
        icon.commit();
        println!("dragging");
    }

    fn open_popup(&mut self, qh: &QueueHandle<Client>, grab: Option<(&wl_seat::WlSeat, u32)>) {
        use smithay_client_toolkit::reexports::protocols::xdg::shell::client::xdg_positioner::{Anchor as A, ConstraintAdjustment as C, Gravity};
        let (Some((w, h)), Shell::Window(window)) = (self.popup_wanted.take(), &self.shell) else { return };
        let p = XdgPositioner::new(&self.xdg).expect("a positioner");
        p.set_size(w as i32, h as i32);
        if self.popup_inside {
            p.set_anchor_rect(20, 20, 1, 1);
            p.set_anchor(A::TopLeft);
        } else {
            p.set_anchor_rect(self.size.0 as i32 - 1, 20, 1, 1);
            p.set_anchor(A::TopRight);
        }
        p.set_gravity(Gravity::BottomRight);
        p.set_constraint_adjustment(C::FlipX | C::SlideY | C::SlideX);
        // The grab goes before the first commit, as the protocol wants.
        let surface = smithay_client_toolkit::compositor::Surface::new(&self.compositor, qh).expect("a surface");
        let popup = Popup::from_surface(Some(window.xdg_surface()), &p, qh, surface, &self.xdg).expect("a popup");
        if let Some((seat, serial)) = grab {
            popup.xdg_popup().grab(seat, serial);
        }
        popup.wl_surface().commit();
        self.popup = Some((popup, (w, h)));
    }

    fn draw_popup(&mut self) {
        let Some((popup, (w, h))) = &self.popup else { return };
        let (w, h) = (*w, *h);
        let (buffer, canvas) = self.pool.create_buffer(w as i32, h as i32, w as i32 * 4, wl_shm::Format::Argb8888).expect("a buffer");
        canvas[..4].copy_from_slice(&[0x40, 0xc0, 0x40, 0xff]);
        let mut filled = 4;
        while filled < canvas.len() {
            let n = filled.min(canvas.len() - filled);
            canvas.copy_within(..n, filled);
            filled += n;
        }
        let surface = popup.wl_surface();
        surface.damage_buffer(0, 0, w as i32, h as i32);
        buffer.attach_to(surface).expect("attached");
        surface.commit();
    }
}

impl SeatHandler for Client {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seats
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
    fn new_capability(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat, c: Capability) {
        if c == Capability::Pointer && self.pointer.is_none() {
            self.pointer = self.seats.get_pointer(qh, &seat).ok();
            if self.accept
                && self.device.is_none()
                && let Some(m) = &self.drag
            {
                self.device = Some(m.get_data_device(&seat, qh, Drags));
            }
        }
        if c == Capability::Keyboard && self.keyboard.is_none() {
            self.keyboard = Some(seat.get_keyboard(qh, Keys));
        }
        if c == Capability::Touch && self.touch.is_none() {
            self.touch = Some(seat.get_touch(qh, Fingers));
        }
    }
    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat, _: Capability) {}
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl PointerHandler for Client {
    fn pointer_frame(&mut self, _: &Connection, qh: &QueueHandle<Self>, pointer: &wl_pointer::WlPointer, events: &[PointerEvent]) {
        for e in events {
            if self.sub.as_ref().is_some_and(|(_, s)| *s == e.surface) {
                match e.kind {
                    PointerEventKind::Enter { .. } => println!("sub entered"),
                    PointerEventKind::Press { .. } => println!("sub pressed"),
                    _ => {}
                }
            }
            if let PointerEventKind::Enter { .. } = e.kind
                && !matches!(self.shell, Shell::Lock(..))
                && &e.surface == self.shell.wl_surface()
            {
                println!("entered {} {}", e.position.0, e.position.1);
            }
            if let (PointerEventKind::Enter { .. }, Some((constraints, relative, asked))) = (&e.kind, &mut self.hold)
                && !*asked
                && &e.surface == self.shell.wl_surface()
            {
                *asked = true;
                constraints.lock_pointer(&e.surface, pointer, None, Lifetime::Persistent, qh, Held);
                relative.get_relative_pointer(pointer, qh, Held);
            }
            if let (PointerEventKind::Motion { .. }, Some(_)) = (&e.kind, &self.hold)
                && &e.surface == self.shell.wl_surface()
            {
                println!("motion {} {}", e.position.0, e.position.1);
            }
            if let (PointerEventKind::Leave { .. }, Some(_)) = (&e.kind, &self.hold)
                && &e.surface == self.shell.wl_surface()
            {
                println!("pointer left");
            }
            if let (PointerEventKind::Press { .. }, Shell::Lock(lock, Some(s))) = (&e.kind, &self.shell)
                && &e.surface == s.wl_surface()
            {
                lock.unlock();
                println!("unlocked");
                continue;
            }
            if let PointerEventKind::Axis { vertical, source, .. } = &e.kind
                && !matches!(self.shell, Shell::Lock(..))
                && &e.surface == self.shell.wl_surface()
            {
                let by = if *source == Some(wl_pointer::AxisSource::Finger) { "fingers" } else { "a wheel" };
                // A wheel's 120ths after, where it sent any.
                let notches = if vertical.value120 != 0 { format!(" in 120ths {}", vertical.value120) } else { String::new() };
                println!("{} by {by}{notches}", if vertical.stop { "scroll stopped".to_owned() } else { format!("scrolled {}", vertical.absolute) });
            }
            if let PointerEventKind::Press { button: 0x111, .. } = e.kind
                && !matches!(self.shell, Shell::Lock(..))
                && &e.surface == self.shell.wl_surface()
            {
                println!("right pressed {} {}", e.position.0, e.position.1);
            }
            if self.title_bar && &e.surface == self.shell.wl_surface() {
                match e.kind {
                    PointerEventKind::Leave { .. } => println!("left"),
                    PointerEventKind::Release { .. } => println!("released"),
                    _ => {}
                }
            }
            if let PointerEventKind::Press { serial, .. } = e.kind
                && !matches!(self.shell, Shell::Lock(..))
                && &e.surface == self.shell.wl_surface()
            {
                println!("pressed");
                if std::mem::take(&mut self.child_on_press) {
                    self.open_child(qh);
                }
                if self.title_bar
                    && let Shell::Window(w) = &self.shell
                    && let Some(seat) = self.seats.seats().find(|s| self.seats.info(s).is_some_and(|i| i.has_pointer))
                {
                    w.move_(&seat, serial);
                }
                if self.drag.is_some() && !self.accept {
                    self.start_drag(qh, serial);
                }
                if self.grab && self.popup.is_none() && self.popup_wanted.is_some() {
                    let seat = self.seats.seats().find(|s| self.seats.info(s).is_some_and(|i| i.has_pointer));
                    let _ = pointer;
                    if let Some(seat) = seat {
                        self.open_popup(qh, Some((&seat, serial)));
                    }
                }
            }
        }
    }
}

impl SessionLockHandler for Client {
    fn locked(&mut self, _: &Connection, qh: &QueueHandle<Self>, lock: SessionLock) {
        let output = self.outputs.outputs().next().expect("an output");
        let surface = self.compositor.create_surface(qh);
        let on = lock.create_lock_surface(surface, &output, qh);
        if let Shell::Lock(_, s) = &mut self.shell {
            *s = Some(on);
        }
    }
    fn finished(&mut self, _: &Connection, _: &QueueHandle<Self>, _: SessionLock) {
        println!("refused");
        self.exit = true;
    }
    fn configure(&mut self, _: &Connection, qh: &QueueHandle<Self>, _: SessionLockSurface, c: SessionLockSurfaceConfigure, _: u32) {
        let first = !self.configured;
        self.configured(qh, c.new_size.0.max(1), c.new_size.1.max(1));
        if first {
            println!("locked");
        }
    }
}

impl PopupHandler for Client {
    fn configure(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Popup, c: PopupConfigure) {
        println!("popup {} {} {} {}", c.position.0, c.position.1, c.width, c.height);
        if let Some((_, size)) = &mut self.popup {
            *size = (c.width.max(1) as u32, c.height.max(1) as u32);
        }
        self.draw_popup();
    }

    fn done(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Popup) {
        println!("popup done");
        self.popup = None;
    }
}

impl ShmHandler for Client {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

delegate_registry!(Client);
impl ProvidesRegistryState for Client {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}
smithay_client_toolkit::delegate_dispatch2!(Client);

/// `--displays`: the monitors read, and switched, over
/// wlr-output-management.
mod displays {
    use smithay_client_toolkit::reexports::{
        client::{
            Connection, Dispatch, Proxy, QueueHandle, event_created_child,
            globals::{GlobalListContents, registry_queue_init},
            protocol::wl_registry::{self, WlRegistry},
        },
        protocols_wlr::output_management::v1::client::{
            zwlr_output_configuration_head_v1::{self, ZwlrOutputConfigurationHeadV1},
            zwlr_output_configuration_v1::{self, ZwlrOutputConfigurationV1},
            zwlr_output_head_v1::{self, ZwlrOutputHeadV1},
            zwlr_output_manager_v1::{self, ZwlrOutputManagerV1},
            zwlr_output_mode_v1::{self, ZwlrOutputModeV1},
        },
    };

    struct Head {
        handle: ZwlrOutputHeadV1,
        name: String,
        on: bool,
        /// What was told since it was last switched on.
        mode: Option<ZwlrOutputModeV1>,
        at: Option<(i32, i32)>,
    }

    struct State {
        heads: Vec<Head>,
        sizes: Vec<(ZwlrOutputModeV1, (i32, i32))>,
        asked: Vec<(String, bool)>,
        configured: bool,
    }

    pub fn run(asked: Vec<(String, bool)>) {
        let conn = Connection::connect_to_env().expect("a Wayland compositor (WAYLAND_DISPLAY)");
        let (globals, mut queue) = registry_queue_init::<State>(&conn).expect("a registry");
        let _manager: ZwlrOutputManagerV1 = globals.bind(&queue.handle(), 4..=4, ()).expect("zwlr_output_manager_v1");
        let mut state = State { heads: Vec::new(), sizes: Vec::new(), asked, configured: false };
        while queue.blocking_dispatch(&mut state).is_ok() {}
    }

    impl Dispatch<WlRegistry, GlobalListContents> for State {
        fn event(_: &mut State, _: &WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<State>) {}
    }

    impl Dispatch<ZwlrOutputManagerV1, ()> for State {
        fn event(state: &mut State, manager: &ZwlrOutputManagerV1, event: zwlr_output_manager_v1::Event, _: &(), _: &Connection, qh: &QueueHandle<State>) {
            match event {
                zwlr_output_manager_v1::Event::Head { head } => state.heads.push(Head { handle: head, name: String::new(), on: false, mode: None, at: None }),
                zwlr_output_manager_v1::Event::Done { serial } => {
                    let mut said: Vec<String> = state
                        .heads
                        .iter()
                        .map(|h| {
                            if !h.on {
                                return format!("{} off", h.name);
                            }
                            let size = h.mode.as_ref().and_then(|m| state.sizes.iter().find(|(s, _)| s == m)).map(|(_, s)| *s);
                            match (size, h.at) {
                                (Some((w, t)), Some((x, y))) => format!("{} {w}x{t}+{x}+{y}", h.name),
                                _ => format!("{} on, half told", h.name),
                            }
                        })
                        .collect();
                    said.sort();
                    if !std::mem::replace(&mut state.configured, true) {
                        println!("configured");
                    }
                    println!("displays {}", said.join(", "));
                    let asked = std::mem::take(&mut state.asked);
                    if !asked.is_empty() {
                        let config = manager.create_configuration(serial, qh, ());
                        for h in &state.heads {
                            if asked.iter().find(|(n, _)| *n == h.name).map_or(h.on, |(_, on)| *on) {
                                config.enable_head(&h.handle, qh, ());
                            } else {
                                config.disable_head(&h.handle);
                            }
                        }
                        config.apply();
                    }
                }
                _ => {}
            }
        }
        event_created_child!(State, ZwlrOutputManagerV1, [zwlr_output_manager_v1::EVT_HEAD_OPCODE => (ZwlrOutputHeadV1, ())]);
    }

    impl Dispatch<ZwlrOutputHeadV1, ()> for State {
        fn event(state: &mut State, head: &ZwlrOutputHeadV1, event: zwlr_output_head_v1::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {
            let Some(i) = state.heads.iter().position(|h| &h.handle == head) else { return };
            let h = &mut state.heads[i];
            match event {
                zwlr_output_head_v1::Event::Name { name } => h.name = name,
                zwlr_output_head_v1::Event::Enabled { enabled } => {
                    h.on = enabled != 0;
                    (h.mode, h.at) = (None, None);
                }
                zwlr_output_head_v1::Event::CurrentMode { mode } => h.mode = Some(mode),
                zwlr_output_head_v1::Event::Position { x, y } => h.at = Some((x, y)),
                zwlr_output_head_v1::Event::Finished => {
                    state.heads.remove(i);
                }
                _ => {}
            }
        }
        event_created_child!(State, ZwlrOutputHeadV1, [zwlr_output_head_v1::EVT_MODE_OPCODE => (ZwlrOutputModeV1, ())]);
    }

    impl Dispatch<ZwlrOutputModeV1, ()> for State {
        fn event(state: &mut State, mode: &ZwlrOutputModeV1, event: zwlr_output_mode_v1::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {
            if let zwlr_output_mode_v1::Event::Size { width, height } = event {
                state.sizes.push((mode.clone(), (width, height)));
            }
        }
    }

    impl Dispatch<ZwlrOutputConfigurationV1, ()> for State {
        fn event(_: &mut State, config: &ZwlrOutputConfigurationV1, event: zwlr_output_configuration_v1::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {
            println!(
                "{}",
                match event {
                    zwlr_output_configuration_v1::Event::Succeeded => "succeeded",
                    zwlr_output_configuration_v1::Event::Failed => "failed",
                    _ => "cancelled",
                }
            );
            debug_assert!(config.is_alive());
            config.destroy();
        }
    }

    impl Dispatch<ZwlrOutputConfigurationHeadV1, ()> for State {
        fn event(_: &mut State, _: &ZwlrOutputConfigurationHeadV1, _: zwlr_output_configuration_head_v1::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {}
    }
}

/// `--consume`: a screen cast's frames taken and counted.
fn consume(node: u32, frames: u32, dmabuf: bool, save: Option<String>, cursor_meta: bool, fps: Option<u32>) {
    use pipewire as pw;
    use pw::spa::{
        param::{
            ParamType,
            format::{FormatProperties, MediaSubtype, MediaType},
            format_utils::parse_format,
            video::{VideoFormat, VideoInfoRaw},
        },
        pod::{self, ChoiceValue, Pod, Property, PropertyFlags, serialize::PodSerializer},
        utils::{Choice, ChoiceEnum, ChoiceFlags, Direction, Fraction, Rectangle, SpaTypes},
    };
    use std::{cell::RefCell, io::Cursor, rc::Rc};
    pw::init();
    let main_loop = pw::main_loop::MainLoopRc::new(None).expect("a loop");
    let context = pw::context::ContextRc::new(&main_loop, None).expect("a context");
    let core = context.connect_rc(None).expect("PipeWire");
    let mut props = pw::properties::PropertiesBox::new();
    props.insert("media.type", "Video");
    props.insert("media.category", "Capture");
    props.insert("media.role", "Screen");
    let stream = pw::stream::StreamRc::new(core.clone(), "stroma-consume", props).expect("a stream");
    let serialize = |o: pod::Object| {
        let mut b = Vec::new();
        PodSerializer::serialize(Cursor::new(&mut b), &pod::Value::Object(o)).expect("a pod");
        b
    };
    // (frames seen, the first's middle pixel, when the first came, size,
    // frames whose middle was black)
    let seen = Rc::new(RefCell::new((0u32, [0u8; 3], None::<Instant>, (0u32, 0u32), 0u32)));
    let link = Rc::new(RefCell::new(None::<pw::link::Link>));
    // The pointer's last metadata: where, and its picture's size.
    let pointer = Rc::new(RefCell::new(None::<(i32, i32, u32, u32)>));
    let ml = main_loop.clone();
    let _listener = stream
        .add_local_listener_with_user_data(())
        .state_changed(move |s, (), _, new| {
            if std::env::var_os("STROMA_CONSUME_DEBUG").is_some() {
                println!("state {new:?} node {}", s.node_id());
            }
        })
        .param_changed({
            let seen = seen.clone();
            move |s, (), id, p| {
                let (Some(p), ParamType::Format) = (p, ParamType::from_raw(id)) else { return };
                let Ok((MediaType::Video, MediaSubtype::Raw)) = parse_format(p) else { return };
                let mut info = VideoInfoRaw::new();
                info.parse(p).expect("a format");
                let size = (info.size().width, info.size().height);
                seen.borrow_mut().3 = size;
                println!("format {} {} {}", size.0, size.1, if dmabuf { "dmabuf" } else { "shm" });
                let data = if dmabuf { 1 << pw::spa::buffer::DataType::DmaBuf.as_raw() } else { (1 << pw::spa::buffer::DataType::MemFd.as_raw()) | (1 << pw::spa::buffer::DataType::MemPtr.as_raw()) };
                let buffers = pod::object!(
                    SpaTypes::ObjectParamBuffers,
                    ParamType::Buffers,
                    Property::new(pw::spa::sys::SPA_PARAM_BUFFERS_dataType, pod::Value::Choice(ChoiceValue::Int(Choice(ChoiceFlags::empty(), ChoiceEnum::Flags { default: data, flags: vec![data] })))),
                );
                let b = serialize(buffers);
                // `--cursor-meta`: the pointer asked for as metadata.
                let m = serialize(pod::object!(
                    SpaTypes::ObjectParamMeta,
                    ParamType::Meta,
                    Property::new(pw::spa::sys::SPA_PARAM_META_type, pod::Value::Id(pw::spa::utils::Id(pw::spa::sys::SPA_META_Cursor))),
                    Property::new(pw::spa::sys::SPA_PARAM_META_size, pod::Value::Int((std::mem::size_of::<pw::spa::sys::spa_meta_cursor>() + std::mem::size_of::<pw::spa::sys::spa_meta_bitmap>() + 128 * 128 * 4) as i32)),
                ));
                if cursor_meta {
                    let _ = s.update_params(&mut [Pod::from_bytes(&b).expect("a pod"), Pod::from_bytes(&m).expect("a pod")]);
                } else {
                    let _ = s.update_params(&mut [Pod::from_bytes(&b).expect("a pod")]);
                }
            }
        })
        .process({
            let seen = seen.clone();
            let pointer = pointer.clone();
            let save = save.clone();
            let ml = ml.clone();
            move |s, ()| {
                let Some(mut buffer) = s.dequeue_buffer() else { return };
                if cursor_meta && let Some(c) = buffer.find_meta::<pw::spa::buffer::meta::MetaCursor>() {
                    let size = c.bitmap().map_or((0, 0), |b| (b.size().width, b.size().height));
                    *pointer.borrow_mut() = Some((c.position().x, c.position().y, size.0, size.1));
                }
                let mut seen = seen.borrow_mut();
                let size = seen.3;
                let d = &mut buffer.datas_mut()[0];
                if d.chunk().size() == 0 {
                    return;
                }
                let stride = d.chunk().stride().max(size.0 as i32 * 4) as usize;
                let offset = d.chunk().offset() as usize;
                let middle = d.data().and_then(|bytes| {
                    let at = offset + (size.1 as usize / 2) * stride + (size.0 as usize / 2) * 4;
                    bytes.get(at..at + 4).map(|px| [px[2], px[1], px[0]])
                });
                if middle == Some([0, 0, 0]) {
                    seen.4 += 1;
                }
                if seen.0 == 0 {
                    if let Some(px) = middle {
                        seen.1 = px;
                    }
                    seen.2 = Some(Instant::now());
                }
                seen.0 += 1;
                if seen.0 == frames
                    && let Some(path) = &save
                    && let Some(bytes) = d.data()
                {
                    let mut ppm = format!("P6\n{} {}\n255\n", size.0, size.1).into_bytes();
                    for y in 0..size.1 as usize {
                        for x in 0..size.0 as usize {
                            let at = offset + y * stride + x * 4;
                            ppm.extend_from_slice(&[bytes[at + 2], bytes[at + 1], bytes[at]]);
                        }
                    }
                    let _ = std::fs::write(path, ppm);
                }
                if seen.0 == frames {
                    let ms = seen.2.map_or(0, |t| t.elapsed().as_millis());
                    if let Some((x, y, w, h)) = *pointer.borrow() {
                        println!("cursor {x} {y} {w} {h}");
                    }
                    println!("frames {} {ms} {} {} {} {}", seen.0, seen.1[0], seen.1[1], seen.1[2], seen.4);
                    ml.quit();
                }
            }
        })
        .register()
        .expect("a listener");
    let format = |modifier: bool| {
        let mut props = vec![
            pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
            pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
            pod::property!(FormatProperties::VideoFormat, Id, VideoFormat::BGRx),
            pod::property!(FormatProperties::VideoSize, Choice, Range, Rectangle, Rectangle { width: 1, height: 1 }, Rectangle { width: 1, height: 1 }, Rectangle { width: 8192, height: 8192 }),
            pod::property!(FormatProperties::VideoFramerate, Choice, Range, Fraction, Fraction { num: 0, denom: 1 }, Fraction { num: 0, denom: 1 }, Fraction { num: 1000, denom: 1 }),
        ];
        if let Some(num) = fps {
            props.push(pod::property!(FormatProperties::VideoMaxFramerate, Fraction, Fraction { num, denom: 1 }));
        }
        if modifier {
            props.push(Property {
                key: FormatProperties::VideoModifier.as_raw(),
                flags: PropertyFlags::MANDATORY,
                value: pod::Value::Choice(ChoiceValue::Long(Choice(ChoiceFlags::empty(), ChoiceEnum::Enum { default: 0, alternatives: vec![0] }))),
            });
        }
        serialize(pod::Object { type_: SpaTypes::ObjectParamFormat.as_raw(), id: ParamType::EnumFormat.as_raw(), properties: props })
    };
    let f = format(dmabuf);
    stream
        .connect(Direction::Input, None, pw::stream::StreamFlags::MAP_BUFFERS, &mut [Pod::from_bytes(&f).expect("a pod")])
        .expect("connected");
    // Linked to the cast by itself, a moment after its port exists (the
    // session manager is not asked: a direct target is refused here).
    let linker = main_loop.loop_().add_timer({
        let (core, link, stream) = (core.clone(), link.clone(), stream.clone());
        move |_| {
            if link.borrow().is_some() {
                return;
            }
            let mut p = pw::properties::PropertiesBox::new();
            p.insert("link.output.node", node.to_string());
            p.insert("link.input.node", stream.node_id().to_string());
            p.insert("object.linger", "false");
            match core.create_object::<pw::link::Link>("link-factory", &p) {
                Ok(l) => *link.borrow_mut() = Some(l),
                Err(e) => println!("no link: {e}"),
            }
        }
    });
    let _ = linker.update_timer(Some(Duration::from_millis(300)), None);
    let ml = main_loop.clone();
    let timer = main_loop.loop_().add_timer(move |_| {
        println!("timed out");
        ml.quit();
    });
    let _ = timer.update_timer(Some(Duration::from_secs(20)), None);
    main_loop.run();
}
