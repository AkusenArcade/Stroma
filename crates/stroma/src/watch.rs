//! The configuration watched: a file of it saved (the user's, one it
//! includes, the one Bioma's Settings write) and Stroma reads it again, as
//! `reload-config` would. Directories are watched rather than files, so an
//! editor that saves by writing a new file and renaming it is seen too. A
//! file that does not read keeps the last good configuration (the loader's
//! rule); the watch goes on.

use std::{
    collections::HashSet,
    ffi::OsString,
    mem::MaybeUninit,
    os::fd::{AsFd, OwnedFd},
    path::PathBuf,
};

use rustix::fs::inotify::{self, CreateFlags, WatchFlags};
use smithay::reexports::calloop::{Interest, LoopHandle, Mode, PostAction, generic::Generic};

use crate::App;

pub struct Watch {
    fd: OwnedFd,
    /// Watched directories, and the names in them that are the config's.
    dirs: Vec<(i32, PathBuf)>,
    names: HashSet<(PathBuf, OsString)>,
}

impl Watch {
    /// Watching these files; the loop told when one changes.
    pub fn start(events: &LoopHandle<'static, App>, files: &[PathBuf]) -> Result<(), String> {
        let fd = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK).map_err(|e| e.to_string())?;
        let mut watch = Watch { fd, dirs: Vec::new(), names: HashSet::new() };
        watch.set(files);
        let poll = watch.fd.try_clone().map_err(|e| e.to_string())?;
        let mut watch = Some(watch);
        events
            .insert_source(Generic::new(poll, Interest::READ, Mode::Level), move |_, _, app| {
                let Some(w) = watch.as_mut() else { return Ok(PostAction::Remove) };
                let names = w.changed();
                if !names.is_empty() {
                    log::info!("config changed: reading it again");
                    app.config_files_changed = names;
                    app.run(stroma_ipc::Action::ReloadConfig);
                    w.set(&app.config.watched());
                }
                Ok(PostAction::Continue)
            })
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Watching exactly these files' directories (includes may have come or
    /// gone with a reload).
    fn set(&mut self, files: &[PathBuf]) {
        for (wd, _) in self.dirs.drain(..) {
            let _ = inotify::remove_watch(&self.fd, wd);
        }
        self.names.clear();
        let mut dirs: Vec<PathBuf> = Vec::new();
        for f in files {
            let (Some(dir), Some(name)) = (f.parent(), f.file_name()) else { continue };
            self.names.insert((dir.to_owned(), name.to_owned()));
            if !dirs.iter().any(|d| d == dir) {
                dirs.push(dir.to_owned());
            }
        }
        for dir in dirs {
            // The config's own directory, made if it is not there yet: what
            // Bioma's Settings write first goes there, and is seen.
            if !dir.exists()
                && let Err(e) = std::fs::create_dir_all(&dir)
            {
                log::warn!("config: cannot make {}: {e}", dir.display());
            }
            let flags = WatchFlags::CLOSE_WRITE | WatchFlags::MOVED_TO | WatchFlags::CREATE | WatchFlags::DELETE | WatchFlags::MOVED_FROM;
            match inotify::add_watch(&self.fd, &dir, flags) {
                Ok(wd) => self.dirs.push((wd, dir)),
                Err(e) => log::warn!("config: not watching {}: {e}", dir.display()),
            }
        }
    }

    /// The config's files named by the events since the last call, each
    /// once: none, nothing of the config's changed.
    fn changed(&mut self) -> Vec<String> {
        let mut buf = [MaybeUninit::<u8>::uninit(); 4096];
        let mut any: Vec<String> = Vec::new();
        let mut reader = inotify::Reader::new(self.fd.as_fd(), &mut buf);
        while let Ok(event) = reader.next() {
            let Some(dir) = self.dirs.iter().find(|(wd, _)| *wd == event.wd()).map(|(_, d)| d.clone()) else { continue };
            let Some(name) = event.file_name() else { continue };
            let name = <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(name.to_bytes()).to_owned();
            let file = name.to_string_lossy().into_owned();
            if self.names.contains(&(dir, name)) && !any.contains(&file) {
                any.push(file);
            }
        }
        any
    }
}
