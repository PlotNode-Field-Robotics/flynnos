//! Options: the battery's name, port and address, and the MQTT broker.
//!
//! The add-on reads Home Assistant's `/data/options.json`. Its run script
//! passes the broker in the environment (`SOK_MQTT_HOST`, `_PORT`, `_USER`,
//! `_PASSWORD`).

use eg4_reader::config::slugify;
use serde_json::Value;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub name: String,
    /// Lowercase `a-z0-9_` form of the name, used in topics and ids.
    pub slug: String,
    pub port: String,
    pub address: u8,
    pub poll: Duration,
}

impl Config {
    pub fn parse(src: &str) -> Result<Config, String> {
        let v: Value =
            serde_json::from_str(src).map_err(|e| format!("options are not valid JSON: {e}"))?;
        let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").trim();
        let number = |k: &str, default: u64, max: u64| match v.get(k) {
            None | Some(Value::Null) => Ok(default),
            Some(n) => n
                .as_u64()
                .filter(|n| *n <= max)
                .ok_or(format!("`{k}` must be a whole number up to {max}")),
        };
        let name = match text("name") {
            "" => "SOK battery",
            n => n,
        };
        let slug = slugify(name);
        if slug.is_empty() {
            return Err("`name` needs a letter or digit".into());
        }
        if text("port").is_empty() {
            return Err("`port` is required: the /dev/serial/by-id/... path of the cable".into());
        }
        let poll = number("poll_interval_s", 10, 3600)?;
        if poll < 5 {
            return Err("`poll_interval_s` must be at least 5".into());
        }
        Ok(Config {
            name: name.into(),
            slug,
            port: text("port").into(),
            address: number("address", 15, 15)? as u8,
            poll: Duration::from_secs(poll),
        })
    }
}

/// The broker. No `Debug`, so the password cannot be printed by accident.
pub struct Broker {
    pub host: String,
    pub port: u16,
    pub login: Option<(String, String)>,
}

impl Broker {
    pub fn from_env(get: impl Fn(&str) -> Option<String>) -> Result<Broker, String> {
        let get = |k: &str| get(k).filter(|v| !v.is_empty());
        Ok(Broker {
            host: get("SOK_MQTT_HOST").ok_or("no MQTT broker: SOK_MQTT_HOST is not set")?,
            port: match get("SOK_MQTT_PORT") {
                None => 1883,
                Some(p) => p
                    .parse()
                    .map_err(|_| "SOK_MQTT_PORT is not a port number")?,
            },
            login: get("SOK_MQTT_USER").map(|u| (u, get("SOK_MQTT_PASSWORD").unwrap_or_default())),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_options_with_defaults() {
        let c = Config::parse(r#"{"port": "/dev/x"}"#).unwrap();
        assert_eq!(
            (c.name.as_str(), c.slug.as_str()),
            ("SOK battery", "sok_battery")
        );
        assert_eq!((c.address, c.poll), (15, Duration::from_secs(10)));
        let c = Config::parse(
            r#"{"name": "Spare 2", "port": "/dev/x", "address": 1, "poll_interval_s": 30}"#,
        )
        .unwrap();
        assert_eq!((c.slug.as_str(), c.address), ("spare_2", 1));
    }

    #[test]
    fn refuses_bad_options() {
        for bad in [
            "{",
            "{}",
            r#"{"port": ""}"#,
            r#"{"port": "/dev/x", "address": 16}"#,
            r#"{"port": "/dev/x", "address": "one"}"#,
            r#"{"port": "/dev/x", "poll_interval_s": 1}"#,
            r#"{"port": "/dev/x", "name": "!!"}"#,
        ] {
            assert!(Config::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn broker_comes_from_the_environment() {
        assert!(Broker::from_env(|_| None).is_err());
        let b = Broker::from_env(|k| match k {
            "SOK_MQTT_HOST" => Some("h".into()),
            "SOK_MQTT_USER" => Some("u".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!((b.host.as_str(), b.port), ("h", 1883));
        assert_eq!(b.login, Some(("u".into(), String::new())));
        assert!(Broker::from_env(|_| Some("x".into())).is_err(), "bad port");
    }
}
