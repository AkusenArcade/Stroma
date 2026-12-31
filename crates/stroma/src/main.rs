//! Stroma: a Wayland compositor whose every frame Genoma's renderer draws.
//!
//!   stroma                        nested in the session around (until phase 2)
//!   stroma --headless[=WxH[+WxH…]] no screen (or several side by side): for tests
//!   stroma --tty                  the screens themselves, from a virtual terminal
//!   stroma --session              the same, as the session a greeter starts:
//!                                 systemd and D-Bus told where it is
//!   stroma --config <file>        another configuration
//!   stroma msg …                  asks a running Stroma (see `stroma msg`)
//!   stroma config …               reads and changes the configuration's files
//!   stroma crash [list]           the last crash report, or all of them

mod access;
mod app;
mod arrival;
mod bars;
mod backend;
mod config_cli;
mod constraints;
mod crash;
mod focus;
mod frames_watched;
mod found;
mod foreign_toplevel;
mod into;
mod ipc;
mod keys_shown;
mod cast;
mod casting;
mod colour;
mod colour_icc;
mod cursor;
mod dividers;
mod dnd;
mod effects;
mod gamma;
mod gestures;
mod glass;
mod halo;
mod heads;
mod icc;
mod layers;
mod mirror;
mod lock;
mod moving;
mod notice;
mod output_management;
mod overview;
mod permissions;
mod pins;
mod probe;
mod popups;
mod portal;
mod presentation;
mod protocols;
mod remote;
mod reshape;
mod restore;
mod resize;
mod scene;
mod scanout;
mod scratchpad;
mod screencopy;
mod server;
mod shortcuts;
mod soften;
mod steam;
mod streaming;
mod surfaces;
mod swallow;
mod switcher;
mod touch;
mod sync;
mod tabs;
mod tearing;
mod tearoff;
mod tissues;
mod watch;
mod window;
mod workspaces;
mod xwayland;
mod virtual_pointer;
mod zones;
mod zoom;

use std::{
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    sync::{Arc, Mutex},
    time::Instant,
};

pub use app::App;
use genoma_render::{Renderer, SurfaceId, cosmic_text::FontSystem};
use smithay::reexports::{
    calloop::{EventLoop, channel},
    wayland_server::Display,
};

/// The renderer's first target: the nested window, or the first head's.
pub const SCREEN: SurfaceId = 1;

struct Options {
    headless: Option<Vec<(u32, u32)>>,
    tty: bool,
    session: bool,
    config: Option<std::path::PathBuf>,
}

fn options(args: &[String]) -> Result<Options, String> {
    let mut o = Options { headless: None, tty: false, session: false, config: None };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--headless" => o.headless = Some(vec![(1920, 1080)]),
            "--tty" => o.tty = true,
            "--session" => {
                o.tty = true;
                o.session = true;
            }
            "--config" => o.config = Some(it.next().ok_or("--config needs a file")?.into()),
            s if s.starts_with("--headless=") => {
                let mut sizes = Vec::new();
                for one in s["--headless=".len()..].split('+') {
                    let (w, h) = one.split_once('x').ok_or("--headless=WIDTHxHEIGHT[+WIDTHxHEIGHT…]")?;
                    sizes.push((w.parse().map_err(|_| "a width")?, h.parse().map_err(|_| "a height")?));
                }
                o.headless = Some(sizes);
            }
            _ => return Err(format!("unknown option {a}")),
        }
    }
    Ok(o)
}

fn main() {
    bound_malloc();
    cursor_path();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("msg") {
        std::process::exit(ipc::client(&args[1..]));
    }
    if args.first().map(String::as_str) == Some("config") {
        std::process::exit(config_cli::run(&args[1..]));
    }
    if args.first().map(String::as_str) == Some("crash") {
        if let Err(e) = genoma_crash::command(&args[1..], Some("stroma")) {
            eprintln!("stroma crash: {e}");
            std::process::exit(1);
        }
        return;
    }
    let logger = env_logger::Builder::from_env(env_logger::Env::new().default_filter_or("info,wgpu_core=warn,wgpu_hal=warn,naga=warn")).build();
    log::set_max_level(logger.filter());
    // The last lines are kept for a crash report. For as long as the program.
    let _ = log::set_logger(Box::leak(Box::new(genoma_crash::Tee(logger))));
    let o = match options(&args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    if let Err(e) = run(o) {
        log::error!("{e}");
        std::process::exit(1);
    }
}

/// Memory freed goes back to the system, as Genoma does for the shell
/// (`bound_malloc` there). Left alone, glibc takes the first large block
/// freed as a sign of more to come and makes the next ones, up to 32 MB, in
/// the heap, which keeps them: a wallpaper the shell sends is 19 MB, and a
/// session of three hours held 1.2 GB of heap, most of it in swap
/// (2026-12-28). And two arenas, not up to eight a core. Set before any
/// thread starts, unless the environment already says.
fn bound_malloc() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        // SAFETY: mallopt changes the allocator's settings; no other thread
        // runs yet, so no allocation is under way in one.
        if std::env::var_os("MALLOC_MMAP_THRESHOLD_").is_none() {
            unsafe {
                libc::mallopt(libc::M_MMAP_THRESHOLD, 1 << 20);
                libc::mallopt(libc::M_TRIM_THRESHOLD, 4 << 20);
            }
        }
        if std::env::var_os("MALLOC_ARENA_MAX").is_none() {
            unsafe {
                libc::mallopt(libc::M_ARENA_MAX, 2);
            }
        }
    }
}

/// Where cursor themes are looked for, said once in `XCURSOR_PATH` when
/// nothing says it: the xcursor crate takes `XDG_DATA_HOME` itself for a
/// folder of themes instead of `XDG_DATA_HOME/icons`, so with it set (as
/// scripts/try-bioma sets it) a theme in ~/.local/share/icons — Bioma's
/// cursors — was not found and the pointer was not drawn. The order is
/// libwayland-cursor's; Stroma's children inherit it.
fn cursor_path() {
    if std::env::var_os("XCURSOR_PATH").is_some_and(|p| !p.is_empty()) {
        return;
    }
    let home = std::env::var("HOME").ok().filter(|h| !h.is_empty());
    let data_home = std::env::var("XDG_DATA_HOME").ok().filter(|d| !d.is_empty()).or_else(|| home.as_ref().map(|h| format!("{h}/.local/share")));
    let mut paths: Vec<String> = Vec::new();
    paths.extend(data_home.map(|d| format!("{d}/icons")));
    paths.extend(home.as_ref().map(|h| format!("{h}/.icons")));
    let dirs = std::env::var("XDG_DATA_DIRS").ok().filter(|d| !d.is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    paths.extend(dirs.split(':').filter(|d| !d.is_empty()).map(|d| format!("{d}/icons")));
    paths.push("/usr/share/pixmaps".into());
    // SAFETY: the first thing main does, before any thread exists.
    unsafe { std::env::set_var("XCURSOR_PATH", paths.join(":")) };
}

fn run(o: Options) -> Result<(), String> {
    let panics = crash::watch();
    // None where it is looked for: the default one written, the person's
    // from then on. A file named on the command line is never written.
    let path = match o.config {
        Some(p) => p,
        None => {
            let p = stroma_config::default_path();
            match stroma_config::write_default(&p) {
                Ok(true) => log::info!("config: none, the default written to {}", p.display()),
                Ok(false) => {}
                Err(e) => log::warn!("config: the default not written: {e}"),
            }
            p
        }
    };
    let (config, problem) = stroma_config::Keeper::open(path);
    if let Some(p) = &problem {
        log::error!("config: {p}; the defaults instead");
    }
    let mut events: EventLoop<'static, App> = EventLoop::try_new().map_err(|e| e.to_string())?;
    // Asked to stop, Stroma stops as it would by `quit`: its socket goes.
    // Blocked here, before any thread starts, so every thread inherits it
    // and the loop is the one to hear it.
    let signals = calloop::signals::Signals::new(&[calloop::signals::Signal::SIGTERM, calloop::signals::Signal::SIGINT]).map_err(|e| e.to_string())?;
    events.handle().insert_source(signals, |_, _, app: &mut App| app.exit = true).map_err(|e| e.to_string())?;
    // On a terminal the seat comes first: it says which GPU drives the
    // monitors, and the renderer must draw on that one.
    let seat = if o.tty { Some(backend::tty::Seat::take()?) } else { None };
    let gpu = seat.as_ref().and_then(|s| s.pci.clone()).or_else(|| std::env::var("STROMA_GPU").ok());
    let fonts = Arc::new(Mutex::new(FontSystem::new()));
    let renderer = Renderer::spawn(gpu, fonts.clone()).map_err(|e| format!("renderer: {e}"))?;
    let card = renderer.adapter_info();
    log::info!("{} ({})", card.name, card.device_pci_bus_id);
    genoma_crash::fact("gpu", &format!("{}, {} {}", card.name, card.driver, card.driver_info));
    panics.follow(&events.handle())?;

    let display: Display<App> = Display::new().map_err(|e| e.to_string())?;
    let headless = o.headless.is_some();
    let (backend, heads) = match (o.headless, seat) {
        (_, Some(seat)) => {
            let asked = config.config().monitors.iter().filter_map(|m| Some((m.name.clone(), m.mode_asked()?))).collect();
            let hdr = config.config().monitors.iter().filter_map(|m| Some((m.name.clone(), m.hdr_asked()?))).collect();
            let tty = backend::tty::Tty::open(&events.handle(), seat, &renderer, asked, hdr)?;
            let specs = tty.screens().iter().map(backend::tty::Screen::spec).collect();
            (backend::Backend::Tty(Box::new(tty)), specs)
        }
        (Some(sizes), None) => {
            // A faster refresh than any frame can keep: how the tests make
            // sure a late frame is seen.
            let hz = std::env::var("STROMA_HEADLESS_HZ").ok().and_then(|v| v.parse().ok()).unwrap_or(60.0);
            // Their rate told as it is, so what is paced by it is.
            let refresh = (hz * 1000.0f64).round().max(1000.0) as i32;
            let heads = sizes.iter().enumerate().map(|(i, s)| heads::HeadSpec { refresh, ..heads::HeadSpec::virtual_screen(i + 1, *s) }).collect();
            (backend::Backend::Headless(backend::headless::Headless::new(sizes, hz)), heads)
        }
        (None, None) => (backend::Backend::Nested(Box::new(backend::nested::Nested::open(events.handle(), &renderer)?)), vec![heads::HeadSpec::virtual_screen(1, (1280, 720))]),
    };
    let server = server::Server::start(display, events.handle(), &renderer, &config.config().input.keyboard)?;

    let (done, given_back) = channel::channel::<surfaces::Given>();
    events
        .handle()
        .insert_source(given_back, |e, _, _| {
            if let channel::Event::Msg((b, release)) = e {
                surfaces::give(&b, release.as_ref());
            }
        })
        .map_err(|e| e.to_string())?;
    let socket_path = stroma_ipc::socket_path(&server.socket);
    let startup = config.config().startup.clone();
    let protocols = protocols::Protocols::new(&server.handle, events.handle());
    let mut app = App::new(server, backend, renderer, fonts, surfaces::Surfaces::new(done), config, socket_path.clone(), heads, protocols);
    if let Some(p) = &problem {
        app.config_unread_at_start(p);
    }
    let (rendered_tx, rendered) = channel::channel::<Instant>();
    events
        .handle()
        .insert_source(rendered, |e, _, app: &mut App| {
            if let channel::Event::Msg(started) = e {
                app.rendered(started);
            }
        })
        .map_err(|e| e.to_string())?;
    app.rendered_tx = Some(rendered_tx);
    // A program's icon for its tab, looked up on a thread.
    let (icons_found, icon_found) = channel::channel::<(String, Option<std::path::PathBuf>)>();
    events
        .handle()
        .insert_source(icon_found, |e, _, app: &mut App| {
            if let channel::Event::Msg((id, found)) = e {
                app.tab_icon_found(id, found);
            }
        })
        .map_err(|e| e.to_string())?;
    app.tabs.icons_found = Some(icons_found);
    ipc::listen(&events.handle(), &socket_path)?;
    if let Err(e) = watch::Watch::start(&events.handle(), &app.config.watched()) {
        log::warn!("config not watched: {e}");
    }
    // Before the portal: Steam's log followed, for its streams.
    app.follow_steam(false);
    // The portal backend (screen casts), on the session bus: not headless
    // unless asked, as tests run many Stromas at once.
    if !headless || std::env::var_os("STROMA_PORTAL").is_some() {
        let (calls, received) = channel::channel::<portal::Call>();
        events
            .handle()
            .insert_source(received, |e, _, app: &mut App| {
                if let channel::Event::Msg(call) = e {
                    app.portal_call(call);
                }
            })
            .map_err(|e| e.to_string())?;
        app.portal = portal::Portal::start(calls);
    }
    genoma_crash::fact("screens", app.backend.name());
    log::info!("{}: WAYLAND_DISPLAY={} {}={}", app.backend.name(), app.server.socket, stroma_ipc::SOCKET_ENV, socket_path.display());
    // A session: what systemd and D-Bus start (portals, the programs a
    // notification or a link opens) finds Stroma, before the startup
    // programs come.
    // X11 programs: on the screens and nested; headless only when asked
    // (tests run many Stromas, each would make its X11 display). Before the
    // session's environment and the startup programs: they get DISPLAY.
    if !headless || std::env::var_os("STROMA_XWAYLAND").is_some() {
        app.start_xwayland();
    }
    if o.session {
        app.session = true;
        app.tell_session(true);
    }
    // From the greeter: the heads arrive (crate::arrival), on the screens.
    if (o.session && !headless) || std::env::var_os("STROMA_ARRIVAL").is_some() {
        app.begin_arrival();
    }
    for cmd in &startup {
        app.spawn(cmd);
    }
    // The last session's programs, after startup's (crate::restore).
    app.restore_session(&startup);

    // Asleep until a client, the compositor around or a due frame wakes it:
    // at rest, no wake-ups at all.
    let ended = catch_unwind(AssertUnwindSafe(|| {
        while !app.exit {
            let timeout = app.backend.timeout(Instant::now());
            if let Err(e) = events.dispatch(timeout, &mut app) {
                log::error!("event loop: {e}");
                genoma_crash::failed(&format!("the event loop broke: {e}"));
                app.failed = true;
                break;
            }
            // A request on the socket is the asker's wake-up, not Stroma's.
            if !std::mem::take(&mut app.asked) {
                app.wakeups += 1;
            }
            if app.backend.ready(Instant::now()) {
                app.frame();
            }
        app.lock_unseen();
            app.tell();
            app.tell_toplevels();
            app.tell_workspaces();
            let _ = app.server.handle.flush_clients();
            app.backend.flush();
        }
    }));
    if let Err(panic) = ended {
        crash::attach(&app);
        // What unwinds from here on may panic again, and is not news.
        genoma_crash::close();
        resume_unwind(panic);
    }
    app.stop_xwayland();
    if o.session {
        app.tell_session(false);
    }
    let _ = std::fs::remove_file(&socket_path);
    log::info!("{} frames", app.frames);
    if app.failed { Err("ended by a fault, see `stroma crash`".into()) } else { Ok(()) }
}
