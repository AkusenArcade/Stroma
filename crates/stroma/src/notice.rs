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
