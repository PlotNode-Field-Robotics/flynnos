//! `[ci_mqtt]`: live CI in Home Assistant (FT-184), wired into the service.
//! The publisher is `flynnos_ha_export::ci`; this file only picks where
//! PERISCOPE's saved state is and gives the publisher the shutdown and the
//! log. Read-only: it reads one file and writes nothing to the ledger.

use crate::config::Config;
use crate::daemon::Runtime;
use crate::ha_export::DaemonHost;
use crate::logging;
use flynnos_ha_export::ci::FileSource;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread::JoinHandle;

/// The saved PERISCOPE state to read: `[ci_mqtt].state_file`, else
/// `[sextant].periscope_state` (the file `brief` already reads).
pub fn state_file(c: &Config) -> Result<PathBuf, String> {
    c.ci_mqtt
        .state_file
        .clone()
        .or_else(|| c.sextant.periscope_state.clone())
        .ok_or_else(|| {
            "ci_mqtt is enabled but names no PERISCOPE state: set ci_mqtt.state_file or sextant.periscope_state"
                .to_string()
        })
}

/// Start the publisher if `[ci_mqtt]` is enabled. An empty list when it is
/// off: nothing connects, nothing is read and no thread runs.
pub fn start(rt: &Runtime) -> Result<Vec<JoinHandle<()>>, String> {
    let cfg = &rt.config.ci_mqtt;
    if !cfg.enabled {
        return Ok(Vec::new());
    }
    let path = state_file(&rt.config)?;
    let host = Arc::new(DaemonHost {
        shutdown: rt.shutdown.clone(),
    });
    let handles = flynnos_ha_export::ci::start(
        cfg.clone(),
        Box::new(FileSource(path)),
        env!("CARGO_PKG_VERSION"),
        host,
    )?;
    logging::info(
        "ci mqtt on",
        &[("broker", &format!("{}:{}", cfg.host, cfg.port))],
    );
    Ok(handles)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_file_prefers_its_own_key_then_the_brief_one() {
        let c = Config::parse("").unwrap();
        assert!(!c.ci_mqtt.enabled, "off by default");
        assert!(state_file(&c).is_err());
        let c = Config::parse("[sextant]\nperiscope_state = \"/var/s/state.json\"\n").unwrap();
        assert_eq!(state_file(&c), Ok(PathBuf::from("/var/s/state.json")));
        let c = Config::parse(
            "[sextant]\nperiscope_state = \"/var/s/state.json\"\n[ci_mqtt]\nstate_file = \"/var/c/state.json\"\n",
        )
        .unwrap();
        assert_eq!(state_file(&c), Ok(PathBuf::from("/var/c/state.json")));
    }
}
