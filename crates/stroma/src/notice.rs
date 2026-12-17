//! A word to the person at the screen when a key asked for what cannot be
//! done here: a desktop notification (org.freedesktop.Notifications), so
//! whatever shell runs with Stroma shows it its own way. Sent from a thread
//! of its own, never waiting in the compositor's loop; a repeat replaces
//! the last instead of piling up. No notification server: only logged.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};

/// The id of the last notice shown, replaced by the next.
static LAST: AtomicU32 = AtomicU32::new(0);

pub(crate) fn tell(summary: &str, body: &str) {
    log::info!("notice: {summary}: {body}");
    let (summary, body) = (summary.to_owned(), body.to_owned());
    let spawned = std::thread::Builder::new().name("stroma-notice".into()).spawn(move || {
        let sent: zbus::Result<u32> = zbus::block_on(async {
            let bus = zbus::Connection::session().await?;
            let hints: HashMap<&str, zbus::Variant> = HashMap::from([("urgency", zbus::Variant::U8(1))]);
            let reply = bus
                .call_method(
                    Some("org.freedesktop.Notifications"),
                    "/org/freedesktop/Notifications",
                    Some("org.freedesktop.Notifications"),
                    "Notify",
                    &("Stroma", LAST.load(Ordering::Relaxed), "", summary.as_str(), body.as_str(), Vec::<&str>::new(), hints, 4000i32),
                )
                .await?;
            reply.body().deserialize::<u32>()
        });
        match sent {
            Ok(id) => LAST.store(id, Ordering::Relaxed),
            Err(e) => log::debug!("notice not shown: {e}"),
        }
    });
    if let Err(e) = spawned {
        log::debug!("notice not shown: {e}");
    }
}

/// A configuration problem said at a glance, on one line: its file by
/// name, where in it, and why (a TOML error's last line), at most
/// [`REASON`] characters. The whole is in the log, and `stroma config
/// check` says it.
///
/// `/home/u/.config/stroma/config.toml: TOML parse error at line 47,
/// column 8` … `unclosed table, expected ]` becomes `config.toml, line
/// 47, column 8: unclosed table, expected ].`
pub(crate) fn reason(e: &str) -> String {
    let lines: Vec<&str> = e.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let Some(first) = lines.first() else { return String::new() };
    // The file by its name.
    let first = match first.split_once(": ") {
        Some((path, rest)) if path.starts_with('/') => format!("{}: {rest}", path.rsplit('/').next().unwrap_or(path)),
        _ => (*first).to_owned(),
    };
    // A TOML parse error: where, then why, its last line (the lines
    // between quote the file).
    let said = match (first.split_once(": TOML parse error at "), lines.last()) {
        (Some((file, at)), Some(why)) if lines.len() > 1 && !why.contains('|') => format!("{file}, {at}: {why}"),
        _ => first,
    };
    let mut out: String = said.chars().take(REASON).collect();
    if said.chars().count() > REASON {
        out.push('…');
    }
    if !out.ends_with(['.', '…']) {
        out.push('.');
    }
    out
}

/// The most characters [`reason`] says.
const REASON: usize = 160;

#[cfg(test)]
mod tests {
    #[test]
    fn a_reason_is_its_file_where_and_why() {
        let toml = "/home/u/.config/stroma/config.toml: TOML parse error at line 47, column 8\n       |\n    47 | [layout\n       |        ^\n    unclosed table, expected `]`\n";
        assert_eq!(super::reason(toml), "config.toml, line 47, column 8: unclosed table, expected `]`.");
        assert_eq!(super::reason("unknown field `gapp`, expected one of `gap`, `column`"), "unknown field `gapp`, expected one of `gap`, `column`.");
        let long = "x".repeat(300);
        assert_eq!(super::reason(&long).chars().count(), 161);
    }
}
