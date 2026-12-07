//! Options: the add-on's `/data/options.json`, plus the MQTT broker from the
//! environment (`ECOFLOW_MQTT_HOST`, `_PORT`, `_USER`, `_PASSWORD`), which is
//! how the add-on's run script passes the broker Home Assistant provides.

use serde_json::Value;
use std::fmt;
use std::time::Duration;

#[derive(Clone, PartialEq, Eq)]
pub struct MqttCfg {
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<String>,
    pub discovery_prefix: String,
}

// The password never prints.
impl fmt::Debug for MqttCfg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MqttCfg")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "<hidden>"))
            .field("discovery_prefix", &self.discovery_prefix)
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// The unit's address. Required: there is no default.
    pub host: String,
    pub port: u16,
    /// Shown in Home Assistant as the device name.
    pub name: String,
    /// Lowercase `a-z0-9_` form of the name, used in topics and ids.
    pub slug: String,
    pub allow_writes: bool,
    /// How often the state is published.
    pub poll_interval: Duration,
    /// How often the two GET requests (DC input current and type) are repeated.
    pub slow_interval: Duration,
    /// No frames for this long: drop the connection and reconnect.
    pub stale_timeout: Duration,
    /// How long a write waits for the unit to report the new value.
    pub write_timeout: Duration,
    pub log_level: String,
    pub mqtt: Option<MqttCfg>,
}

pub const DEFAULT_PORT: u16 = 8055;
pub const DEFAULT_NAME: &str = "EcoFlow DELTA Pro";

pub fn slugify(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    out.trim_matches('_').to_string()
}

fn uint(v: &Value, key: &str, default: u64) -> Result<u64, String> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(x) => x
            .as_u64()
            .ok_or_else(|| format!("`{key}` must be a whole number")),
    }
}

fn text(v: &Value, key: &str) -> Result<Option<String>, String> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.trim().is_empty() => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.trim().to_string())),
        Some(_) => Err(format!("`{key}` must be text")),
    }
}

fn range(name: &str, v: u64, lo: u64, hi: u64) -> Result<u64, String> {
    if (lo..=hi).contains(&v) {
        Ok(v)
    } else {
        Err(format!("`{name}` must be {lo} to {hi}"))
    }
}

impl Config {
    pub fn parse(src: &str) -> Result<Config, String> {
        let v: Value =
            serde_json::from_str(src).map_err(|e| format!("options are not valid JSON: {e}"))?;
        Config::from_value(&v)
    }

    pub fn from_value(v: &Value) -> Result<Config, String> {
        let host = text(v, "host")?
            .ok_or("`host` is required: the address of the EcoFlow unit on your network")?;
        if host.contains(char::is_whitespace) || host.contains('/') || host.contains(':') {
            return Err("`host` must be a bare address or name (no port, no slashes)".into());
        }
        let port = range("port", uint(v, "port", u64::from(DEFAULT_PORT))?, 1, 65535)?;
        let name = text(v, "name")?.unwrap_or_else(|| DEFAULT_NAME.into());
        let slug = slugify(&name);
        if slug.is_empty() {
            return Err("`name` needs a letter or digit".into());
        }
        let poll = range("poll_interval_s", uint(v, "poll_interval_s", 5)?, 1, 3600)?;
        let slow = range(
            "slow_interval_s",
            uint(v, "slow_interval_s", 300)?,
            5,
            86_400,
        )?;
        let stale = range("stale_timeout_s", uint(v, "stale_timeout_s", 20)?, 5, 600)?;
        let wto = range("write_timeout_s", uint(v, "write_timeout_s", 10)?, 2, 60)?;
        let allow_writes = match v.get("allow_writes") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err("`allow_writes` must be true or false".into()),
        };
        Ok(Config {
            host,
            port: port as u16,
            name,
            slug,
            allow_writes,
            poll_interval: Duration::from_secs(poll),
            slow_interval: Duration::from_secs(slow),
            stale_timeout: Duration::from_secs(stale),
            write_timeout: Duration::from_secs(wto),
            log_level: text(v, "log_level")?.unwrap_or_else(|| "info".into()),
            mqtt: None,
        })
    }

    pub fn apply_env(&mut self, get: impl Fn(&str) -> Option<String>) -> Result<(), String> {
        let Some(host) = get("ECOFLOW_MQTT_HOST").filter(|h| !h.is_empty()) else {
            return Ok(());
        };
        let port = match get("ECOFLOW_MQTT_PORT").filter(|p| !p.is_empty()) {
            None => 1883,
            Some(p) => p
                .parse::<u16>()
                .map_err(|_| "ECOFLOW_MQTT_PORT is not a port number".to_string())?,
        };
        self.mqtt = Some(MqttCfg {
            host,
            port,
            username: get("ECOFLOW_MQTT_USER").filter(|u| !u.is_empty()),
            password: get("ECOFLOW_MQTT_PASSWORD").filter(|u| !u.is_empty()),
            discovery_prefix: "homeassistant".into(),
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_is_required_and_has_no_default() {
        assert!(Config::parse("{}").unwrap_err().contains("host"));
        assert!(Config::parse(r#"{"host": ""}"#).is_err());
        assert!(Config::parse(r#"{"host": "   "}"#).is_err());
    }

    #[test]
    fn defaults() {
        let c = Config::parse(r#"{"host": "unit.example"}"#).unwrap();
        assert_eq!(c.port, 8055);
        assert_eq!(c.name, "EcoFlow DELTA Pro");
        assert_eq!(c.slug, "ecoflow_delta_pro");
        assert!(!c.allow_writes, "writes are off unless enabled");
        assert_eq!(c.poll_interval, Duration::from_secs(5));
        assert_eq!(c.stale_timeout, Duration::from_secs(20));
        assert!(c.mqtt.is_none());
    }

    #[test]
    fn bad_values() {
        for bad in [
            r#"{"host": "a b"}"#,
            r#"{"host": "a:8055"}"#,
            r#"{"host": "http://a"}"#,
            r#"{"host": "a", "port": 0}"#,
            r#"{"host": "a", "port": 70000}"#,
            r#"{"host": "a", "poll_interval_s": 0}"#,
            r#"{"host": "a", "stale_timeout_s": 1}"#,
            r#"{"host": "a", "allow_writes": "yes"}"#,
            r#"{"host": "a", "name": "!!!"}"#,
            "not json",
        ] {
            assert!(Config::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn env_and_hidden_password() {
        let mut c = Config::parse(r#"{"host": "a", "allow_writes": true}"#).unwrap();
        assert!(c.allow_writes);
        c.apply_env(|k| match k {
            "ECOFLOW_MQTT_HOST" => Some("broker".into()),
            "ECOFLOW_MQTT_PASSWORD" => Some("hunter2".into()),
            _ => None,
        })
        .unwrap();
        let m = c.mqtt.clone().unwrap();
        assert_eq!(m.port, 1883);
        assert!(!format!("{m:?}").contains("hunter2"));
        assert!(
            c.apply_env(|k| (k == "ECOFLOW_MQTT_HOST")
                .then(|| "b".into())
                .or_else(|| (k == "ECOFLOW_MQTT_PORT").then(|| "x".into())))
                .is_err()
        );
    }
}
