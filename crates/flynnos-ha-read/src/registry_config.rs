//! `[ha_registry]`: reading Home Assistant's device, area and floor registries
//! for asset suggestions and the one-time places import.
//!
//! ```toml
//! [ha_registry]
//! enabled = false                 # off by default; nothing connects while false
//! host = "ha.lan"
//! port = 80
//! token_file = "/etc/flynnos/ha-registry-token"  # an administrator's token; 0600
//! places = true                   # import floors and areas as places, once
//! every_min = 360                 # how often to look for new devices
//! ```
//!
//! The registry commands need an administrator's token in Home Assistant, so
//! this section has its own token file, apart from `[ha_read]`'s. Only the
//! path is here (RL-51).

use crate::config::ConfigError;
use std::path::PathBuf;

pub const KEYS: &[(&str, &str)] = &[
    (
        "ha_registry.enabled",
        "true or false, default false; read Home Assistant's device, area and floor registries (read-only) to suggest assets and import places",
    ),
    (
        "ha_registry.host",
        "string, required when enabled; Home Assistant's host name or address (plain ws, LAN only)",
    ),
    (
        "ha_registry.port",
        "integer 1 to 65535, required when enabled, no default; the port Home Assistant serves on",
    ),
    (
        "ha_registry.token_file",
        "absolute path, required when enabled; a file holding only a long-lived token of an administrator user in Home Assistant (the registry lists need it), not readable by group or others",
    ),
    (
        "ha_registry.places",
        "true or false, default true; import Home Assistant's floors and areas as places, once (after that FlynnOS is the source)",
    ),
    (
        "ha_registry.every_min",
        "integer 5 to 10080, default 360; minutes between looks for new Home Assistant devices to suggest",
    ),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HaRegistry {
    pub enabled: bool,
    pub host: String,
    pub port: Option<u16>,
    pub token_file: Option<PathBuf>,
    pub places: bool,
    pub every_min: u32,
}

impl Default for HaRegistry {
    fn default() -> Self {
        HaRegistry {
            enabled: false,
            host: String::new(),
            port: None,
            token_file: None,
            places: true,
            every_min: 360,
        }
    }
}

fn invalid(key: &str, want: &str) -> ConfigError {
    ConfigError::Invalid {
        key: format!("ha_registry.{key}"),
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

/// Parse the `[ha_registry]` table (already taken out of the config file).
pub fn parse(mut t: toml::Table) -> Result<HaRegistry, ConfigError> {
    let mut c = HaRegistry::default();
    boolean(&mut t, "enabled", &mut c.enabled)?;
    boolean(&mut t, "places", &mut c.places)?;
    match t.remove("host") {
        None => {}
        Some(toml::Value::String(h))
            if !h.is_empty()
                && h.len() <= 253
                && h.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':')) =>
        {
            c.host = h;
        }
        Some(_) => {
            return Err(invalid(
                "host",
                "a host name or address (letters, digits, . - _ :)",
            ));
        }
    }
    match t.remove("port") {
        None => {}
        Some(toml::Value::Integer(n)) if (1..=65_535).contains(&n) => c.port = Some(n as u16),
        Some(_) => return Err(invalid("port", "a whole number from 1 to 65535")),
    }
    match t.remove("token_file") {
        None => {}
        Some(toml::Value::String(p)) if PathBuf::from(&p).is_absolute() => {
            c.token_file = Some(PathBuf::from(p));
        }
        Some(_) => return Err(invalid("token_file", "an absolute path")),
    }
    match t.remove("every_min") {
        None => {}
        Some(toml::Value::Integer(n)) if (5..=10_080).contains(&n) => c.every_min = n as u32,
        Some(_) => return Err(invalid("every_min", "a whole number from 5 to 10080")),
    }
    if let Some(k) = t.keys().next() {
        return Err(ConfigError::Unknown(format!("ha_registry.{k}")));
    }
    if c.enabled {
        if c.host.is_empty() {
            return Err(invalid("host", "set when ha_registry is enabled"));
        }
        if c.port.is_none() {
            return Err(invalid(
                "port",
                "set when ha_registry is enabled (no default)",
            ));
        }
        if c.token_file.is_none() {
            return Err(invalid(
                "token_file",
                "set when ha_registry is enabled (the path of the token file)",
            ));
        }
    }
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<HaRegistry, ConfigError> {
        parse(s.parse::<toml::Table>().unwrap())
    }

    #[test]
    fn off_by_default_and_parsed_when_present() {
        let d = p("").unwrap();
        assert!(!d.enabled && d.places && d.every_min == 360);
        let c = p("enabled = true\nhost = \"ha.example\"\nport = 80\ntoken_file = \"/etc/t\"\nplaces = false\nevery_min = 10").unwrap();
        assert!(c.enabled && !c.places);
        assert_eq!((c.port, c.every_min), (Some(80), 10));
    }

    #[test]
    fn bad_values_and_missing_pieces_are_refused() {
        assert!(matches!(p("nope = 1"), Err(ConfigError::Unknown(k)) if k == "ha_registry.nope"));
        assert!(p("every_min = 1").is_err());
        assert!(p("port = 0").is_err());
        assert!(p("token_file = \"rel\"").is_err());
        assert!(p("enabled = true").is_err());
        assert!(p("enabled = true\nhost = \"h\"\nport = 80").is_err());
    }
}
