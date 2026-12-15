//! `[[monitor]] icc`: the profile a probe made of a monitor, or its maker's,
//! applied to what Stroma draws on it (genoma-render's `Profile`). Read when
//! the configuration is, and again when the file is another.
//!
//! In HDR the monitor is told its colours are BT.2020's and shows them by
//! itself, and a profile says what it does in SDR: while it is in HDR none
//! is applied.

use std::{path::PathBuf, sync::Arc, time::SystemTime};

use genoma_render::Profile;

use crate::app::App;

/// No profile is larger: one that is, is something else.
const LARGEST: u64 = 64 << 20;

/// A monitor's profile as last read.
#[derive(Default)]
pub struct Asked {
    /// The file, its size and when it was written: another, read again.
    from: Option<(PathBuf, Option<(u64, SystemTime)>)>,
    /// The profile, or why there is none of that file.
    pub read: Option<Result<Arc<Profile>, String>>,
}

fn read(path: &std::path::Path) -> Result<Arc<Profile>, String> {
    // Asked first: a pipe or a device would be waited for, and the desktop
    // with it.
    let m = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !m.is_file() || m.len() > LARGEST {
        return Err("not an ICC profile".into());
    }
    Profile::read(&std::fs::read(path).map_err(|e| e.to_string())?).map(Arc::new)
}

impl App {
    /// Each head's profile as its monitor's config names it, read where it
    /// is another and told to the backend.
    pub fn apply_icc(&mut self) {
        for i in 0..self.heads.len() {
            let name = self.heads[i].name.clone();
            let m = self.config.config().monitors.iter().find(|m| m.name == name);
            let srgb = m.is_some_and(|m| m.sdr_transfer == stroma_config::SdrTransfer::Srgb);
            let from = m.and_then(stroma_config::MonitorConfig::icc_path).map(|p| {
                let stamp = std::fs::metadata(&p).ok().and_then(|m| Some((m.len(), m.modified().ok()?)));
                (p, stamp)
            });
            let asked = &mut self.heads[i].icc;
            if asked.from != from {
                asked.read = from.as_ref().map(|(p, _)| read(p));
                match (&asked.read, &from) {
                    (Some(Ok(p)), _) => log::info!("{name}: ICC profile \"{}\"", p.name),
                    (Some(Err(e)), Some((p, _))) => log::warn!("{name}: no ICC profile from {}: {e}", p.display()),
                    _ => log::info!("{name}: no ICC profile"),
                }
                asked.from = from;
            }
            let profile = asked.read.as_ref().and_then(|r| r.as_ref().ok()).cloned();
            self.backend.want_profile(&name, profile.map(|p| (p, srgb)));
        }
    }
}
