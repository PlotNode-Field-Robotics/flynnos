//! The config file (TOML). Every key is optional; unknown keys are an error so
//! a typo is never silently ignored. A missing file means all defaults.
//!
//! ```toml
//! # data_dir = "/var/lib/flynnos"   # absolute; flag and env override it
//! # time_zone = "America/Phoenix"   # IANA name; how times are shown to people
//!
//! [log]
//! level = "info"                    # error | warn | info | debug
//! format = "json"                   # json | text
//!
//! [health]
//! enabled = true
//! listen = "127.0.0.1:7870"         # loopback only unless you know why not
//!
//! [store]
//! sync = "always"                   # always (fdatasync per batch) | manual
//! recovery = "truncate"             # torn tail at start: truncate (keeping a copy) | refuse
//! verify_on_start = true            # replay the whole hash chain at start
//! ```

use crate::logging::{Format, Level};
use disc_store_file::{Recovery, SyncPolicy};
use flynnos_platform::HomeZone;
use std::fmt;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

pub const DEFAULT_LISTEN: &str = "127.0.0.1:7870";

/// The commented template written by `flynnosd install` when no config exists.
pub const TEMPLATE: &str = "\
# FlynnOS service config. Every key is optional; these are the defaults.

# Absolute path of the data dir (the thing you copy to move machines).
# The --data-dir flag and FLYNNOS_DATA_DIR override this.
# data_dir = \"/var/lib/flynnos\"

# IANA name of the home time zone: how dates and times are shown to people
# (status, human-readable logs). Stored times stay UTC, so changing this never
# rewrites history. America/Phoenix is UTC-7 all year (no daylight saving).
time_zone = \"America/Phoenix\"

[log]
level = \"info\"      # error | warn | info | debug
format = \"json\"     # json | text

[health]
enabled = true
listen = \"127.0.0.1:7870\"

[store]
sync = \"always\"            # always | manual
recovery = \"truncate\"      # truncate | refuse (what to do with a torn last write at start)
verify_on_start = true     # replay the whole hash chain at start
";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub data_dir: Option<PathBuf>,
    /// The home zone (F-013). Default `America/Phoenix`.
    pub time_zone: HomeZone,
    pub log_level: Level,
    pub log_format: Format,
    pub health_enabled: bool,
    pub health_listen: SocketAddr,
    pub sync: SyncPolicy,
    pub recovery: Recovery,
    pub verify_on_start: bool,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            data_dir: None,
            time_zone: HomeZone::default(),
            log_level: Level::Info,
            log_format: Format::Json,
            health_enabled: true,
            health_listen: DEFAULT_LISTEN.parse().expect("valid default address"),
            sync: SyncPolicy::Always,
            recovery: Recovery::TruncateTornTail,
            verify_on_start: true,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ConfigError {
    Io(String),
    Syntax(String),
    Unknown(String),
    Invalid { key: String, want: String },
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::Io(e) => write!(f, "cannot read the config file: {e}"),
            ConfigError::Syntax(e) => write!(f, "config file is not valid TOML: {e}"),
            ConfigError::Unknown(k) => write!(f, "unknown config key `{k}`"),
            ConfigError::Invalid { key, want } => write!(f, "config key `{key}` must be {want}"),
        }
    }
}

impl std::error::Error for ConfigError {}

fn invalid(key: &str, want: &str) -> ConfigError {
    ConfigError::Invalid {
        key: key.into(),
        want: want.into(),
    }
}

/// Take the table `name` out of `t` (or an empty one), rejecting a non-table.
fn section(t: &mut toml::Table, name: &str) -> Result<toml::Table, ConfigError> {
    match t.remove(name) {
        None => Ok(toml::Table::new()),
        Some(toml::Value::Table(s)) => Ok(s),
        Some(_) => Err(invalid(name, "a table")),
    }
}

fn no_leftovers(t: &toml::Table, prefix: &str) -> Result<(), ConfigError> {
    match t.keys().next() {
        None => Ok(()),
        Some(k) => Err(ConfigError::Unknown(format!("{prefix}{k}"))),
    }
}

fn string(t: &mut toml::Table, key: &str, full: &str) -> Result<Option<String>, ConfigError> {
    match t.remove(key) {
        None => Ok(None),
        Some(toml::Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(invalid(full, "a string")),
    }
}

fn boolean(t: &mut toml::Table, key: &str, full: &str) -> Result<Option<bool>, ConfigError> {
    match t.remove(key) {
        None => Ok(None),
        Some(toml::Value::Boolean(b)) => Ok(Some(b)),
        Some(_) => Err(invalid(full, "true or false")),
    }
}

impl Config {
    /// Parse config text.
    pub fn parse(text: &str) -> Result<Config, ConfigError> {
        let mut root: toml::Table = text
            .parse()
            .map_err(|e: toml::de::Error| ConfigError::Syntax(e.to_string()))?;
        let mut c = Config::default();

        if let Some(d) = string(&mut root, "data_dir", "data_dir")? {
            let p = PathBuf::from(d);
            if !p.is_absolute() {
                return Err(invalid("data_dir", "an absolute path"));
            }
            c.data_dir = Some(p);
        }

        if let Some(z) = string(&mut root, "time_zone", "time_zone")? {
            c.time_zone = HomeZone::parse(&z)
                .map_err(|_| invalid("time_zone", "an IANA zone name like America/Phoenix"))?;
        }

        let mut log = section(&mut root, "log")?;
        if let Some(s) = string(&mut log, "level", "log.level")? {
            c.log_level = Level::parse(&s)
                .ok_or_else(|| invalid("log.level", "error, warn, info or debug"))?;
        }
        if let Some(s) = string(&mut log, "format", "log.format")? {
            c.log_format =
                Format::parse(&s).ok_or_else(|| invalid("log.format", "json or text"))?;
        }
        no_leftovers(&log, "log.")?;

        let mut health = section(&mut root, "health")?;
        if let Some(b) = boolean(&mut health, "enabled", "health.enabled")? {
            c.health_enabled = b;
        }
        if let Some(s) = string(&mut health, "listen", "health.listen")? {
            c.health_listen = s
                .parse()
                .map_err(|_| invalid("health.listen", "an address like 127.0.0.1:7870"))?;
        }
        no_leftovers(&health, "health.")?;

        let mut store = section(&mut root, "store")?;
        if let Some(s) = string(&mut store, "sync", "store.sync")? {
            c.sync = match s.as_str() {
                "always" => SyncPolicy::Always,
                "manual" => SyncPolicy::Manual,
                _ => return Err(invalid("store.sync", "always or manual")),
            };
        }
        if let Some(s) = string(&mut store, "recovery", "store.recovery")? {
            c.recovery = match s.as_str() {
                "truncate" => Recovery::TruncateTornTail,
                "refuse" => Recovery::Refuse,
                _ => return Err(invalid("store.recovery", "truncate or refuse")),
            };
        }
        if let Some(b) = boolean(&mut store, "verify_on_start", "store.verify_on_start")? {
            c.verify_on_start = b;
        }
        no_leftovers(&store, "store.")?;

        no_leftovers(&root, "")?;
        Ok(c)
    }

    /// Read `path`; a file that does not exist gives the defaults.
    pub fn load(path: &Path) -> Result<Config, ConfigError> {
        match std::fs::read_to_string(path) {
            Ok(text) => Config::parse(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(ConfigError::Io(format!("{}: {e}", path.display()))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_is_defaults() {
        assert_eq!(Config::parse("").unwrap(), Config::default());
    }

    #[test]
    fn the_template_is_the_defaults() {
        let c = Config::parse(TEMPLATE).unwrap();
        assert_eq!(c, Config::default());
    }

    #[test]
    fn full_file() {
        let c = Config::parse(
            r#"
data_dir = "/srv/flynnos"
time_zone = "America/New_York"
[log]
level = "debug"
format = "text"
[health]
enabled = false
listen = "127.0.0.1:9000"
[store]
sync = "manual"
recovery = "refuse"
verify_on_start = false
"#,
        )
        .unwrap();
        assert_eq!(c.data_dir, Some(PathBuf::from("/srv/flynnos")));
        assert_eq!(c.time_zone.name(), "America/New_York");
        assert_eq!(c.log_level, Level::Debug);
        assert_eq!(c.log_format, Format::Text);
        assert!(!c.health_enabled);
        assert_eq!(c.health_listen, "127.0.0.1:9000".parse().unwrap());
        assert_eq!(c.sync, SyncPolicy::Manual);
        assert_eq!(c.recovery, Recovery::Refuse);
        assert!(!c.verify_on_start);
    }

    #[test]
    fn time_zone_default_valid_and_invalid() {
        assert_eq!(
            Config::parse("").unwrap().time_zone.name(),
            "America/Phoenix"
        );
        let c = Config::parse("time_zone = \"Europe/Berlin\"").unwrap();
        assert_eq!(c.time_zone.name(), "Europe/Berlin");
        let err = |t: &str| Config::parse(t).unwrap_err();
        assert_eq!(
            err("time_zone = \"Mars/Olympus\"").to_string(),
            "config key `time_zone` must be an IANA zone name like America/Phoenix"
        );
        assert!(matches!(
            err("time_zone = \"\""),
            ConfigError::Invalid { .. }
        ));
        assert!(matches!(err("time_zone = 7"), ConfigError::Invalid { .. }));
        // Only a top-level key: a typo or a misplaced one is still unknown.
        assert_eq!(
            err("[log]\ntime_zone = \"UTC\""),
            ConfigError::Unknown("log.time_zone".into())
        );
        assert_eq!(
            err("timezone = \"UTC\""),
            ConfigError::Unknown("timezone".into())
        );
    }

    #[test]
    fn bad_input_is_named() {
        let err = |t: &str| Config::parse(t).unwrap_err();
        assert!(matches!(err("= nope"), ConfigError::Syntax(_)));
        assert_eq!(err("bogus = 1"), ConfigError::Unknown("bogus".into()));
        assert_eq!(
            err("[log]\nlvl = \"info\""),
            ConfigError::Unknown("log.lvl".into())
        );
        assert_eq!(err("[mcp]\nx = 1"), ConfigError::Unknown("mcp".into()));
        assert_eq!(
            err("data_dir = \"rel\"").to_string(),
            "config key `data_dir` must be an absolute path"
        );
        assert!(matches!(
            err("[log]\nlevel = \"loud\""),
            ConfigError::Invalid { .. }
        ));
        assert!(matches!(
            err("[health]\nlisten = \"nope\""),
            ConfigError::Invalid { .. }
        ));
        assert!(matches!(
            err("[health]\nenabled = \"yes\""),
            ConfigError::Invalid { .. }
        ));
        assert!(matches!(err("log = 3"), ConfigError::Invalid { .. }));
        assert!(matches!(
            err("[store]\nsync = \"sometimes\""),
            ConfigError::Invalid { .. }
        ));
    }

    #[test]
    fn missing_file_is_defaults() {
        assert_eq!(
            Config::load(Path::new("/nonexistent/flynnosd.toml")).unwrap(),
            Config::default()
        );
    }
}
