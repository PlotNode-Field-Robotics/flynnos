//! `[kora]` in `flynnosd.toml`: Kora on ARCADE.
//!
//! ```toml
//! [kora]
//! enabled = true
//! listen = "127.0.0.1:7841"        # loopback; Caddy proxies /kora/v1/ingest to it
//! retention_days = 30              # raw events; incidents and would-haves are kept
//! heartbeat_misses = 3
//! alert_cooldown_min = 120
//! lab_repo = "owner/kora-proving-ground"
//! lab_token_file = "/etc/flynnos/secrets/kora-lab-token"
//! ```
//!
//! Only a token file's path is ever written here (RL-51): the token is read
//! when the lab pull runs, never logged and never kept.

use std::net::SocketAddr;
use std::path::PathBuf;

/// Every key, with the words the GEM settings page shows (`flynnosd` lists
/// them in its own `KEYS` too; a test checks they match).
pub const KEYS: &[(&str, &str)] = &[
    (
        "kora.enabled",
        "true or false, default false; run Kora: the Tentacle ingest listener, incidents, the warn-mode planner, silence alerts and the scorecard",
    ),
    (
        "kora.listen",
        "loopback address and port, default 127.0.0.1:7841; where the ingest listener takes signed Tentacle batches (Caddy proxies /kora/v1/ingest here over HTTPS)",
    ),
    (
        "kora.retention_days",
        "integer 1 to 365, default 30; days raw events and heartbeats are kept (incidents, would-haves and scores are kept for good)",
    ),
    (
        "kora.heartbeat_misses",
        "integer 1 to 20, default 3; heartbeats a Tentacle may miss before Kora opens a silence incident and alerts",
    ),
    (
        "kora.batches_per_min",
        "integer 1 to 600, default 30; signed batches one device may send per minute (more are answered 429)",
    ),
    (
        "kora.events_per_min",
        "integer 10 to 100000, default 5000; events one device may send per minute (more are answered 429)",
    ),
    (
        "kora.incident_window_min",
        "integer 1 to 1440, default 30; minutes a quiet incident stays open for related events to join it",
    ),
    (
        "kora.cross_min_devices",
        "integer 2 to 64, default 2; devices with the same problem at once that make one cross-device incident",
    ),
    (
        "kora.alerts",
        "true or false, default true; urgent incidents and silences go to the phone through the Home Assistant alert event",
    ),
    (
        "kora.alert_cooldown_min",
        "integer 1 to 10080, default 120; minutes before the same incident fingerprint may alert the phone again",
    ),
    (
        "kora.tickets",
        "true or false, default true; one bug ticket (tag kora) per incident fingerprint, its count updated instead of duplicates",
    ),
    (
        "kora.maps_dir",
        "absolute path, optional; a folder of dependency maps, one <device id>.toml per device (for example DV-13.toml)",
    ),
    (
        "kora.lab_repo",
        "owner/name, optional; the public Proving Ground repository whose bundle-* artifacts the lab pull scores (empty: no lab pull)",
    ),
    (
        "kora.lab_token_file",
        "absolute path, required with lab_repo; a file holding only a read-only GitHub token (artifact downloads need one), not readable by group or others",
    ),
    (
        "kora.lab_every_min",
        "integer 30 to 10080, default 360; minutes between Proving Ground pulls",
    ),
    (
        "kora.lab_max_bundles",
        "integer 1 to 200, default 20; most new bundles scored in one pull",
    ),
];

/// A config value Kora refuses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfigError {
    /// A key Kora does not read.
    Unknown(String),
    /// A key with a value it does not take.
    Invalid { key: String, want: String },
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::Unknown(k) => write!(f, "unknown key {k}"),
            ConfigError::Invalid { key, want } => write!(f, "{key}: want {want}"),
        }
    }
}

/// The `[kora]` table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KoraConfig {
    pub enabled: bool,
    pub listen: SocketAddr,
    pub retention_days: u32,
    pub heartbeat_misses: u32,
    pub batches_per_min: u32,
    pub events_per_min: u32,
    pub incident_window_min: u32,
    pub cross_min_devices: u32,
    pub alerts: bool,
    pub alert_cooldown_min: u32,
    pub tickets: bool,
    pub maps_dir: Option<PathBuf>,
    pub lab_repo: Option<String>,
    pub lab_token_file: Option<PathBuf>,
    pub lab_every_min: u32,
    pub lab_max_bundles: u32,
}

/// The default listen address: loopback, so only Caddy (on the same box)
/// reaches it.
pub const DEFAULT_LISTEN: &str = "127.0.0.1:7841";

impl Default for KoraConfig {
    fn default() -> Self {
        KoraConfig {
            enabled: false,
            listen: DEFAULT_LISTEN.parse().expect("a valid address"),
            retention_days: 30,
            heartbeat_misses: 3,
            batches_per_min: 30,
            events_per_min: 5000,
            incident_window_min: 30,
            cross_min_devices: 2,
            alerts: true,
            alert_cooldown_min: 120,
            tickets: true,
            maps_dir: None,
            lab_repo: None,
            lab_token_file: None,
            lab_every_min: 360,
            lab_max_bundles: 20,
        }
    }
}

fn invalid(key: &str, want: &str) -> ConfigError {
    ConfigError::Invalid {
        key: format!("kora.{key}"),
        want: want.into(),
    }
}

fn boolean(t: &mut toml::Table, key: &str, into: &mut bool) -> Result<(), ConfigError> {
    match t.remove(key) {
        None => Ok(()),
        Some(toml::Value::Boolean(b)) => {
            *into = b;
            Ok(())
        }
        Some(_) => Err(invalid(key, "true or false")),
    }
}

fn int(
    t: &mut toml::Table,
    key: &str,
    lo: u32,
    hi: u32,
    into: &mut u32,
) -> Result<(), ConfigError> {
    match t.remove(key) {
        None => Ok(()),
        Some(toml::Value::Integer(n)) if (i64::from(lo)..=i64::from(hi)).contains(&n) => {
            *into = n as u32;
            Ok(())
        }
        Some(_) => Err(invalid(key, &format!("a whole number from {lo} to {hi}"))),
    }
}

fn abs_path(t: &mut toml::Table, key: &str) -> Result<Option<PathBuf>, ConfigError> {
    match t.remove(key) {
        None => Ok(None),
        Some(toml::Value::String(p)) if PathBuf::from(&p).is_absolute() && !p.contains("..") => {
            Ok(Some(PathBuf::from(p)))
        }
        Some(_) => Err(invalid(key, "an absolute path")),
    }
}

/// Is `s` an `owner/name` GitHub repository? Letters, digits, `-`, `_`
/// and `.`, one slash, nothing that could change a request path.
pub fn valid_repo(s: &str) -> bool {
    let ok = |p: &str| {
        !p.is_empty()
            && p.len() <= 100
            && !p.starts_with('.')
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    matches!(s.split_once('/'), Some((o, n)) if ok(o) && ok(n) && !n.contains('/'))
}

/// Parse the `[kora]` table (already taken out of the config file).
pub fn parse(mut t: toml::Table) -> Result<KoraConfig, ConfigError> {
    let mut c = KoraConfig::default();
    boolean(&mut t, "enabled", &mut c.enabled)?;
    boolean(&mut t, "alerts", &mut c.alerts)?;
    boolean(&mut t, "tickets", &mut c.tickets)?;
    match t.remove("listen") {
        None => {}
        Some(toml::Value::String(s)) => match s.parse::<SocketAddr>() {
            Ok(a) if a.ip().is_loopback() && a.port() != 0 => c.listen = a,
            _ => {
                return Err(invalid(
                    "listen",
                    "a loopback address and port, for example 127.0.0.1:7841 (Caddy serves HTTPS in front of it)",
                ));
            }
        },
        Some(_) => return Err(invalid("listen", "a loopback address and port")),
    }
    int(&mut t, "retention_days", 1, 365, &mut c.retention_days)?;
    int(&mut t, "heartbeat_misses", 1, 20, &mut c.heartbeat_misses)?;
    int(&mut t, "batches_per_min", 1, 600, &mut c.batches_per_min)?;
    int(&mut t, "events_per_min", 10, 100_000, &mut c.events_per_min)?;
    int(
        &mut t,
        "incident_window_min",
        1,
        1440,
        &mut c.incident_window_min,
    )?;
    int(&mut t, "cross_min_devices", 2, 64, &mut c.cross_min_devices)?;
    int(
        &mut t,
        "alert_cooldown_min",
        1,
        10_080,
        &mut c.alert_cooldown_min,
    )?;
    int(&mut t, "lab_every_min", 30, 10_080, &mut c.lab_every_min)?;
    int(&mut t, "lab_max_bundles", 1, 200, &mut c.lab_max_bundles)?;
    c.maps_dir = abs_path(&mut t, "maps_dir")?;
    c.lab_token_file = abs_path(&mut t, "lab_token_file")?;
    match t.remove("lab_repo") {
        None => {}
        Some(toml::Value::String(s)) if s.is_empty() => {}
        Some(toml::Value::String(s)) if valid_repo(&s) => c.lab_repo = Some(s),
        Some(_) => return Err(invalid("lab_repo", "owner/name of a GitHub repository")),
    }
    if c.lab_repo.is_some() && c.lab_token_file.is_none() {
        return Err(invalid(
            "lab_token_file",
            "the path of a token file when lab_repo is set",
        ));
    }
    if let Some(k) = t.keys().next() {
        return Err(ConfigError::Unknown(format!("kora.{k}")));
    }
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<KoraConfig, ConfigError> {
        parse(s.parse::<toml::Table>().unwrap())
    }

    #[test]
    fn defaults_and_checks() {
        let c = p("").unwrap();
        assert!(!c.enabled && c.alerts && c.tickets);
        assert_eq!(c.retention_days, 30);
        assert_eq!(c.listen.to_string(), DEFAULT_LISTEN);
        assert!(p("listen = \"0.0.0.0:7841\"").is_err());
        assert!(p("listen = \"192.0.2.1:7841\"").is_err());
        assert!(p("retention_days = 0").is_err());
        assert!(p("nope = 1").is_err());
        assert!(p("lab_repo = \"a/b\"").is_err());
        let c = p("lab_repo = \"a/b\"\nlab_token_file = \"/etc/t\"").unwrap();
        assert_eq!(c.lab_repo.as_deref(), Some("a/b"));
        assert!(p("lab_repo = \"a/../b\"\nlab_token_file = \"/etc/t\"").is_err());
        assert!(p("maps_dir = \"rel\"").is_err());
    }

    #[test]
    fn every_key_is_documented() {
        let all = "enabled = true\nlisten = \"127.0.0.1:1\"\nretention_days = 2\nheartbeat_misses = 2\nbatches_per_min = 2\nevents_per_min = 20\nincident_window_min = 2\ncross_min_devices = 2\nalerts = true\nalert_cooldown_min = 2\ntickets = true\nmaps_dir = \"/m\"\nlab_repo = \"a/b\"\nlab_token_file = \"/t\"\nlab_every_min = 30\nlab_max_bundles = 2\n";
        p(all).unwrap();
        let table: toml::Table = all.parse().unwrap();
        for k in table.keys() {
            assert!(
                KEYS.iter().any(|(kk, _)| *kk == format!("kora.{k}")),
                "{k} is not in KEYS"
            );
        }
        assert_eq!(table.len(), KEYS.len());
    }
}
