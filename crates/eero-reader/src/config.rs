//! Configuration (TOML). Example: `dist/eero-reader.toml.example`.

use crate::secret::Secret;
use crate::session::DEFAULT_PATH;
use serde_json::Value;
use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

pub const DEFAULT_POLL_S: u64 = 60;
pub const MIN_POLL_S: u64 = 30;
pub const DEFAULT_API: &str = "https://api-user.e2ro.com";
pub const DEFAULT_TOPOLOGY_TOPIC: &str = "flynnos/network/topology";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClientMode {
    All,
    Named(Vec<String>),
}

#[derive(Clone, PartialEq, Eq)]
pub struct MqttCfg {
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    /// Read from `password_file` when the service starts.
    pub password_file: Option<PathBuf>,
    pub discovery_prefix: String,
    pub client_id: String,
}

impl fmt::Debug for MqttCfg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MqttCfg")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("password_file", &self.password_file)
            .field("discovery_prefix", &self.discovery_prefix)
            .finish()
    }
}

impl MqttCfg {
    /// The broker password, read from its file. Never logged.
    pub fn password(&self) -> Result<Option<Secret>, String> {
        let Some(p) = &self.password_file else {
            return Ok(None);
        };
        let t = std::fs::read_to_string(p)
            .map_err(|e| format!("mqtt.password_file {}: {:?}", p.display(), e.kind()))?;
        let t = t.trim_end_matches(['\n', '\r']);
        Ok((!t.is_empty()).then(|| Secret::new(t)))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub poll_interval: Duration,
    pub session_file: PathBuf,
    pub api_base: String,
    pub curl: String,
    /// Network name or id; the first network when empty.
    pub network: Option<String>,
    pub clients: ClientMode,
    pub topology_topic: String,
    /// Cap of the retained topology topic.
    pub topology_max_bytes: usize,
    pub mqtt: Option<MqttCfg>,
    pub log_level: String,
}

fn text(v: &Value, key: &str) -> Result<Option<String>, String> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.trim().is_empty() => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.trim().to_string())),
        Some(_) => Err(format!("`{key}` must be text")),
    }
}

fn uint(v: &Value, key: &str, default: u64) -> Result<u64, String> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(x) => x
            .as_u64()
            .ok_or_else(|| format!("`{key}` must be a whole number")),
    }
}

fn absolute(key: &str, p: String) -> Result<PathBuf, String> {
    let p = PathBuf::from(p);
    if p.is_absolute() {
        Ok(p)
    } else {
        Err(format!("`{key}` must be an absolute path"))
    }
}

impl Config {
    pub fn parse(src: &str) -> Result<Config, String> {
        let v: Value = toml::from_str(src).map_err(|e| format!("config is not valid TOML: {e}"))?;
        Config::from_value(&v)
    }

    pub fn from_value(v: &Value) -> Result<Config, String> {
        // Writes are not built. The switch exists so a future write is a
        // deliberate, separate change; turning it on today is a mistake.
        if v.get("allow_writes").and_then(Value::as_bool) == Some(true) {
            return Err("`allow_writes` is not supported yet: eero-reader is read-only".into());
        }
        let poll = uint(v, "poll_interval_s", DEFAULT_POLL_S)?;
        if !(MIN_POLL_S..=3600).contains(&poll) {
            return Err(format!(
                "`poll_interval_s` must be {MIN_POLL_S} to 3600 (eero's cloud is not for hammering)"
            ));
        }
        let session_file = absolute(
            "session_file",
            text(v, "session_file")?.unwrap_or_else(|| DEFAULT_PATH.into()),
        )?;
        let api_base = text(v, "api_base")?.unwrap_or_else(|| DEFAULT_API.into());
        if !api_base.starts_with("https://") {
            return Err("`api_base` must start with https://".into());
        }
        let topology_max_bytes = uint(v, "topology_max_bytes", 262_144)? as usize;
        if !(2_000..=1_000_000).contains(&topology_max_bytes) {
            return Err("`topology_max_bytes` must be 2000 to 1000000".into());
        }
        let topology_topic =
            text(v, "topology_topic")?.unwrap_or_else(|| DEFAULT_TOPOLOGY_TOPIC.into());
        if topology_topic.contains(['+', '#']) || topology_topic.starts_with('/') {
            return Err("`topology_topic` must be a plain topic name".into());
        }

        let clients = match v.get("clients") {
            None | Some(Value::Null) => ClientMode::All,
            Some(c @ Value::Object(_)) => match text(c, "mode")?.as_deref().unwrap_or("all") {
                "all" => ClientMode::All,
                "named" => {
                    let names: Vec<String> = match c.get("names") {
                        Some(Value::Array(a)) => a
                            .iter()
                            .map(|x| {
                                x.as_str()
                                    .map(|s| s.trim().to_string())
                                    .filter(|s| !s.is_empty())
                                    .ok_or("`clients.names` must be a list of text")
                            })
                            .collect::<Result<_, _>>()?,
                        None | Some(Value::Null) => Vec::new(),
                        Some(_) => return Err("`clients.names` must be a list".into()),
                    };
                    if names.is_empty() {
                        return Err("`clients.mode = \"named\"` needs `clients.names`".into());
                    }
                    ClientMode::Named(names)
                }
                other => return Err(format!("`clients.mode` must be all or named, not {other}")),
            },
            Some(_) => return Err("`clients` must be a table".into()),
        };

        let mqtt = match v.get("mqtt") {
            None | Some(Value::Null) => None,
            Some(m @ Value::Object(_)) => match text(m, "host")? {
                None => None,
                Some(host) => {
                    let port = uint(m, "port", 1883)?;
                    if !(1..=65535).contains(&port) {
                        return Err("`mqtt.port` must be 1 to 65535".into());
                    }
                    let username = text(m, "username")?;
                    let password_file = text(m, "password_file")?
                        .map(|p| absolute("mqtt.password_file", p))
                        .transpose()?;
                    if password_file.is_some() && username.is_none() {
                        return Err("`mqtt.password_file` needs `mqtt.username`".into());
                    }
                    Some(MqttCfg {
                        host,
                        port: port as u16,
                        username,
                        password_file,
                        discovery_prefix: text(m, "discovery_prefix")?
                            .unwrap_or_else(|| "homeassistant".into()),
                        client_id: text(m, "client_id")?
                            .unwrap_or_else(|| "flynnos-eero-reader".into()),
                    })
                }
            },
            Some(_) => return Err("`mqtt` must be a table".into()),
        };

        Ok(Config {
            poll_interval: Duration::from_secs(poll),
            session_file,
            api_base,
            curl: text(v, "curl")?.unwrap_or_else(|| "curl".into()),
            network: text(v, "network")?,
            clients,
            topology_topic,
            topology_max_bytes,
            mqtt,
            log_level: text(v, "log_level")?.unwrap_or_else(|| "info".into()),
        })
    }
}

impl Default for Config {
    fn default() -> Config {
        Config::parse("").expect("empty config is valid")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults() {
        let c = Config::parse("").unwrap();
        assert_eq!(c.poll_interval, Duration::from_secs(60));
        assert_eq!(
            c.session_file,
            PathBuf::from("/etc/flynnos/keys/eero-session")
        );
        assert_eq!(c.clients, ClientMode::All);
        assert_eq!(c.topology_topic, "flynnos/network/topology");
        assert!(c.mqtt.is_none());
    }

    #[test]
    fn full_example() {
        let c = Config::parse(
            r#"
poll_interval_s = 120
session_file = "/var/lib/x/eero-session"
network = "Test Mesh"
[clients]
mode = "named"
names = ["Test Laptop", "00:00:5e:00:53:02"]
[mqtt]
host = "mqtt.example.test"
username = "u"
password_file = "/etc/flynnos/keys/mqtt-password"
"#,
        )
        .unwrap();
        assert_eq!(c.poll_interval.as_secs(), 120);
        assert_eq!(
            c.clients,
            ClientMode::Named(vec!["Test Laptop".into(), "00:00:5e:00:53:02".into()])
        );
        let m = c.mqtt.unwrap();
        assert_eq!((m.host.as_str(), m.port), ("mqtt.example.test", 1883));
        assert_eq!(m.discovery_prefix, "homeassistant");
    }

    #[test]
    fn rejects_bad_values() {
        for bad in [
            "poll_interval_s = 5",
            "poll_interval_s = \"x\"",
            "session_file = \"relative\"",
            "api_base = \"http://x.test\"",
            "[clients]\nmode = \"named\"",
            "[clients]\nmode = \"some\"",
            "[mqtt]\nhost = \"h\"\npassword_file = \"/p\"",
            "[mqtt]\nhost = \"h\"\nusername = \"u\"\npassword_file = \"p\"",
            "topology_topic = \"a/#\"",
            "allow_writes = true",
        ] {
            assert!(Config::parse(bad).is_err(), "{bad}");
        }
        assert!(Config::parse("allow_writes = false").is_ok());
    }

    #[test]
    fn mqtt_debug_has_no_password_and_file_is_read_trimmed() {
        let p = std::env::temp_dir().join(format!("eero-reader-pw-{}", std::process::id()));
        std::fs::write(&p, "pw-SYNTHETIC\n").unwrap();
        let m = MqttCfg {
            host: "h".into(),
            port: 1883,
            username: Some("u".into()),
            password_file: Some(p.clone()),
            discovery_prefix: "homeassistant".into(),
            client_id: "c".into(),
        };
        let pw = m.password().unwrap().unwrap();
        assert_eq!(pw.expose(), "pw-SYNTHETIC");
        assert!(!format!("{m:?}{pw:?}").contains("SYNTHETIC"));
        let _ = std::fs::remove_file(p);
    }
}
