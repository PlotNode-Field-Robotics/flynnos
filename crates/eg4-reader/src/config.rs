//! Configuration: a list of devices, the poll intervals and the MQTT broker.
//!
//! The add-on reads Home Assistant's `/data/options.json`; a TOML file with the
//! same keys works too. The MQTT settings may also come from the environment
//! (`EG4_MQTT_HOST`, `_PORT`, `_USER`, `_PASSWORD`), which is how the add-on's
//! run script passes the broker Home Assistant provides.

use serde_json::Value;
use std::fmt;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceCfg {
    /// Shown in Home Assistant as the device name.
    pub name: String,
    /// Lowercase `a-z0-9_` form of the name, used in MQTT topics.
    pub slug: String,
    /// Serial port, for example `/dev/serial/by-id/usb-FTDI_...-if00-port0`.
    pub port: String,
    /// Modbus slave id (the EG4 uses 1).
    pub slave: u8,
}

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
    pub devices: Vec<DeviceCfg>,
    /// How often the live block is read (default 5 s).
    pub poll_interval: Duration,
    /// How often the settings and serial number are read (default 10 min).
    pub slow_interval: Duration,
    /// Time allowed for one Modbus reply (default 1000 ms).
    pub timeout: Duration,
    pub mqtt: Option<MqttCfg>,
}

pub const DEFAULT_POLL_S: u64 = 5;
pub const DEFAULT_SLOW_S: u64 = 600;
pub const DEFAULT_TIMEOUT_MS: u64 = 1000;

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
        Some(Value::String(s)) if s.is_empty() => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("`{key}` must be text")),
    }
}

impl Config {
    /// Parse JSON (Home Assistant options) or TOML, chosen by the first non-space character.
    pub fn parse(src: &str) -> Result<Config, String> {
        let v: Value = if src.trim_start().starts_with('{') {
            serde_json::from_str(src).map_err(|e| format!("config is not valid JSON: {e}"))?
        } else {
            toml::from_str(src).map_err(|e| format!("config is not valid TOML: {e}"))?
        };
        Config::from_value(&v)
    }

    pub fn from_value(v: &Value) -> Result<Config, String> {
        let poll = uint(v, "poll_interval_s", DEFAULT_POLL_S)?;
        let slow = uint(v, "slow_interval_s", DEFAULT_SLOW_S)?;
        let timeout = uint(v, "timeout_ms", DEFAULT_TIMEOUT_MS)?;
        if !(1..=3600).contains(&poll) {
            return Err("`poll_interval_s` must be 1 to 3600".into());
        }
        if slow < poll || slow > 86_400 {
            return Err(
                "`slow_interval_s` must be at least `poll_interval_s` and at most 86400".into(),
            );
        }
        if !(100..=10_000).contains(&timeout) {
            return Err("`timeout_ms` must be 100 to 10000".into());
        }

        let mut devices = Vec::new();
        let list = match v.get("devices") {
            None | Some(Value::Null) => &Vec::new(),
            Some(Value::Array(a)) => a,
            Some(_) => return Err("`devices` must be a list".into()),
        };
        for (i, d) in list.iter().enumerate() {
            let n = i + 1;
            let name = text(d, "name")?.ok_or_else(|| format!("device {n}: `name` is required"))?;
            let port = text(d, "port")?.ok_or_else(|| format!("device {n}: `port` is required"))?;
            let slave = uint(d, "slave", 1)?;
            if !(1..=247).contains(&slave) {
                return Err(format!("device {n}: `slave` must be 1 to 247"));
            }
            let slug = slugify(&name);
            if slug.is_empty() {
                return Err(format!("device {n}: `name` needs a letter or digit"));
            }
            if devices.iter().any(|x: &DeviceCfg| x.slug == slug) {
                return Err(format!("device {n}: name is the same as another device's"));
            }
            if devices.iter().any(|x: &DeviceCfg| x.port == port) {
                return Err(format!("device {n}: port is the same as another device's"));
            }
            devices.push(DeviceCfg {
                name,
                slug,
                port,
                slave: slave as u8,
            });
        }

        let mqtt = match v.get("mqtt") {
            None | Some(Value::Null) => None,
            Some(m @ Value::Object(_)) => match text(m, "host")? {
                None => None,
                Some(host) => {
                    let port = uint(m, "port", 1883)?;
                    if !(1..=65535).contains(&port) {
                        return Err("`mqtt.port` must be 1 to 65535".into());
                    }
                    Some(MqttCfg {
                        host,
                        port: port as u16,
                        username: text(m, "username")?,
                        password: text(m, "password")?,
                        discovery_prefix: text(m, "discovery_prefix")?
                            .unwrap_or_else(|| "homeassistant".into()),
                    })
                }
            },
            Some(_) => return Err("`mqtt` must be a table".into()),
        };

        Ok(Config {
            devices,
            poll_interval: Duration::from_secs(poll),
            slow_interval: Duration::from_secs(slow),
            timeout: Duration::from_millis(timeout),
            mqtt,
        })
    }

    /// Fill the MQTT settings from the environment through `get`. A set
    /// `EG4_MQTT_HOST` replaces the file's `mqtt` section.
    pub fn apply_env(&mut self, get: impl Fn(&str) -> Option<String>) -> Result<(), String> {
        let Some(host) = get("EG4_MQTT_HOST").filter(|h| !h.is_empty()) else {
            return Ok(());
        };
        let port = match get("EG4_MQTT_PORT").filter(|p| !p.is_empty()) {
            None => 1883,
            Some(p) => p
                .parse::<u16>()
                .map_err(|_| "EG4_MQTT_PORT is not a port number".to_string())?,
        };
        let prefix = self
            .mqtt
            .as_ref()
            .map(|m| m.discovery_prefix.clone())
            .unwrap_or_else(|| "homeassistant".into());
        self.mqtt = Some(MqttCfg {
            host,
            port,
            username: get("EG4_MQTT_USER").filter(|s| !s.is_empty()),
            password: get("EG4_MQTT_PASSWORD").filter(|s| !s.is_empty()),
            discovery_prefix: prefix,
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HA_JSON: &str = r#"{
        "devices": [
            {"name": "Inverter 1", "port": "/dev/serial/by-id/usb-TEST_A-if00-port0"},
            {"name": "Inverter 2", "port": "/dev/serial/by-id/usb-TEST_B-if00-port0", "slave": 2}
        ],
        "poll_interval_s": 5,
        "log_level": "info"
    }"#;

    #[test]
    fn parses_ha_options_json() {
        let c = Config::parse(HA_JSON).unwrap();
        assert_eq!(c.devices.len(), 2);
        assert_eq!(c.devices[0].name, "Inverter 1");
        assert_eq!(c.devices[0].slug, "inverter_1");
        assert_eq!(c.devices[0].slave, 1);
        assert_eq!(c.devices[1].slave, 2);
        assert_eq!(c.poll_interval, Duration::from_secs(5));
        assert_eq!(c.slow_interval, Duration::from_secs(600));
        assert_eq!(c.timeout, Duration::from_millis(1000));
        assert!(c.mqtt.is_none());
    }

    #[test]
    fn parses_toml() {
        let c = Config::parse(
            r#"
poll_interval_s = 10
slow_interval_s = 300

[[devices]]
name = "main"
port = "/dev/ttyUSB0"

[mqtt]
host = "broker.local"
username = "u"
password = "secret"
"#,
        )
        .unwrap();
        assert_eq!(c.poll_interval, Duration::from_secs(10));
        assert_eq!(c.slow_interval, Duration::from_secs(300));
        let m = c.mqtt.unwrap();
        assert_eq!(m.host, "broker.local");
        assert_eq!(m.port, 1883);
        assert_eq!(m.discovery_prefix, "homeassistant");
        assert!(!format!("{m:?}").contains("secret"));
    }

    #[test]
    fn rejects_bad_input() {
        for bad in [
            "{",
            r#"{"devices": 3}"#,
            r#"{"devices": [{"port": "/dev/x"}]}"#,
            r#"{"devices": [{"name": "a"}]}"#,
            r#"{"devices": [{"name": "!!", "port": "/dev/x"}]}"#,
            r#"{"devices": [{"name": "a", "port": "/dev/x", "slave": 0}]}"#,
            r#"{"devices": [{"name": "a", "port": "/dev/x"}, {"name": "A", "port": "/dev/y"}]}"#,
            r#"{"devices": [{"name": "a", "port": "/dev/x"}, {"name": "b", "port": "/dev/x"}]}"#,
            r#"{"poll_interval_s": 0}"#,
            r#"{"poll_interval_s": 60, "slow_interval_s": 30}"#,
            r#"{"timeout_ms": 5}"#,
            r#"{"mqtt": {"host": "h", "port": 70000}}"#,
            r#"{"poll_interval_s": "fast"}"#,
        ] {
            assert!(Config::parse(bad).is_err(), "should reject {bad}");
        }
    }

    #[test]
    fn empty_devices_parse() {
        // The binary refuses to run with none, but the file itself is valid.
        assert!(Config::parse("{}").unwrap().devices.is_empty());
    }

    #[test]
    fn env_replaces_mqtt() {
        let mut c = Config::parse(HA_JSON).unwrap();
        let env = |k: &str| match k {
            "EG4_MQTT_HOST" => Some("core-mosquitto".to_string()),
            "EG4_MQTT_PORT" => Some("1884".to_string()),
            "EG4_MQTT_USER" => Some("addons".to_string()),
            "EG4_MQTT_PASSWORD" => Some("pw".to_string()),
            _ => None,
        };
        c.apply_env(env).unwrap();
        let m = c.mqtt.unwrap();
        assert_eq!((m.host.as_str(), m.port), ("core-mosquitto", 1884));
        assert_eq!(m.username.as_deref(), Some("addons"));
        assert_eq!(m.password.as_deref(), Some("pw"));
    }

    #[test]
    fn env_without_host_changes_nothing_and_bad_port_errors() {
        let mut c = Config::parse(HA_JSON).unwrap();
        c.apply_env(|_| None).unwrap();
        assert!(c.mqtt.is_none());
        let bad = |k: &str| match k {
            "EG4_MQTT_HOST" => Some("h".to_string()),
            "EG4_MQTT_PORT" => Some("x".to_string()),
            _ => None,
        };
        assert!(c.apply_env(bad).is_err());
    }

    #[test]
    fn slugs() {
        assert_eq!(slugify("Inverter 1"), "inverter_1");
        assert_eq!(slugify("  -- Shed / East --"), "shed_east");
        assert_eq!(slugify("***"), "");
    }
}
