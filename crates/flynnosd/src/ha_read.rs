//! `[ha_read]`: the Home Assistant read path for the Portal tiles, wired into
//! the service. The reader and the allowlist are the `flynnos-ha-read` crate;
//! this file gives it the shutdown, the clock and the log, and hands the
//! Portal's tiles route a snapshot ([`TileView`]). Read-only: nothing here
//! writes to the ledger or to Home Assistant, and the token is read from its
//! file by the reader and never passes through here. (The run-time counters
//! of `[[ha_read.meter]]` start from here but are `ha_meters`, which is the
//! one part that writes, readings to the ledger.)

use crate::daemon::Runtime;
use crate::logging;
use flynnos_ha_read::{Host, Level, Tiles};
use flynnos_platform::Shutdown;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

struct DaemonHost {
    shutdown: Shutdown,
}

impl Host for DaemonHost {
    fn sleep(&self, d: Duration) -> bool {
        self.shutdown.sleep(d)
    }

    fn stopping(&self) -> bool {
        self.shutdown.is_requested()
    }

    fn now_ms(&self) -> i64 {
        crate::up::now_ms()
    }

    fn log(&self, level: Level, msg: &str) {
        match level {
            Level::Info => logging::info(msg, &[]),
            Level::Warn => logging::warn(msg, &[]),
            Level::Error => logging::error(msg, &[]),
        }
    }
}

/// Start the reader if `[ha_read]` is enabled with entities listed. An empty
/// list when it is off: nothing connects and no thread runs.
pub fn start(rt: &Runtime) -> Result<Vec<JoinHandle<()>>, String> {
    let cfg = &rt.config.ha_read;
    if !cfg.active() {
        return Ok(Vec::new());
    }
    let host = Arc::new(DaemonHost {
        shutdown: rt.shutdown.clone(),
    });
    let mut handles = flynnos_ha_read::start(cfg, Arc::clone(&rt.tiles), host)?;
    // the run-time counters that become maintenance readings (their own thread)
    handles.extend(crate::ha_meters::start(rt));
    logging::info(
        "home assistant read on",
        &[
            ("host", &format!("{}:{}", cfg.host, cfg.port.unwrap_or(0))),
            ("entities", &cfg.entity_ids().len().to_string()),
        ],
    );
    Ok(handles)
}

/// The Portal's tiles route reads the snapshot through this.
pub struct TileView(pub Arc<Tiles>);

impl flynnos_portal_api::TileSource for TileView {
    fn view(&self) -> serde_json::Value {
        self.0.view(crate::up::now_ms())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flynnos_portal_api::TileSource;

    #[test]
    fn an_unconfigured_daemon_serves_not_configured_and_no_tiles() {
        let t = Arc::new(Tiles::new(&flynnos_ha_read::HaRead::default()));
        let v = TileView(t).view();
        assert_eq!(v["configured"], false);
        assert_eq!(v["tiles"], serde_json::json!([]));
        assert_eq!(v["link"], "off");
    }
}
