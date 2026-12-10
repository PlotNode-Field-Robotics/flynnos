//! `[notify]`: the two config keys. flynnosd reads the TOML and hands the
//! raw strings to [`Config::from_values`], which checks them (this crate
//! stays free of a TOML parser).
//!
//! ```toml
//! [notify]
//! ha_service = "notify.mobile_app_example_phone"   # none = the HA path is off
//! ha_event_entity = "event.arcade_flynnos_alert"   # the FlynnOS alert event in HA
//! ```
//!
//! The service name is whatever Home Assistant calls the phone's Companion
//! app (`notify.mobile_app_<device name>`); it is kept in the owner's own
//! config and is never in the repository.

use std::fmt;

pub const DEFAULT_EVENT_ENTITY: &str = "event.arcade_flynnos_alert";
const SERVICE_PREFIX: &str = "notify.mobile_app_";

/// Every key of `[notify]`, for GEM and the flynnosd key list. A test in
/// flynnosd keeps it in step with its own table.
pub const KEYS: &[(&str, &str)] = &[
    (
        "notify.ha_service",
        "string like notify.mobile_app_example_phone, default none; the Home Assistant notify service of the iPhone's Companion app (none = the iPhone gets nothing from the HA path)",
    ),
    (
        "notify.ha_event_entity",
        "string, default event.arcade_flynnos_alert; the entity id of the FlynnOS alert event in Home Assistant that the iPhone automation listens to",
    ),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// `notify.mobile_app_*`, or none.
    pub ha_service: Option<String>,
    pub ha_event_entity: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            ha_service: None,
            ha_event_entity: DEFAULT_EVENT_ENTITY.into(),
        }
    }
}

/// A refused value: the full key and what it must be.
#[derive(Debug, PartialEq, Eq)]
pub struct Invalid {
    pub key: &'static str,
    pub want: &'static str,
}

impl fmt::Display for Invalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "config key `{}` must be {}", self.key, self.want)
    }
}

impl std::error::Error for Invalid {}

/// `notify.mobile_app_` and then 1 to 48 of a-z, 0-9, `_`. Only the
/// Companion app's services are accepted: this is not a way to call any
/// other HA service.
pub fn valid_service(s: &str) -> bool {
    s.strip_prefix(SERVICE_PREFIX).is_some_and(|rest| {
        (1..=48).contains(&rest.len())
            && rest
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    })
}

/// `event.` and then 1 to 64 of a-z, 0-9, `_`.
pub fn valid_event_entity(s: &str) -> bool {
    s.strip_prefix("event.").is_some_and(|rest| {
        (1..=64).contains(&rest.len())
            && rest
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    })
}

impl Config {
    pub fn from_values(
        ha_service: Option<String>,
        ha_event_entity: Option<String>,
    ) -> Result<Config, Invalid> {
        let mut c = Config::default();
        if let Some(s) = ha_service {
            if !valid_service(&s) {
                return Err(Invalid {
                    key: "notify.ha_service",
                    want: "notify.mobile_app_ and then letters a-z, digits and _ (up to 48)",
                });
            }
            c.ha_service = Some(s);
        }
        if let Some(e) = ha_event_entity {
            if !valid_event_entity(&e) {
                return Err(Invalid {
                    key: "notify.ha_event_entity",
                    want: "event. and then letters a-z, digits and _ (up to 64)",
                });
            }
            c.ha_event_entity = e;
        }
        Ok(c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_has_no_service() {
        let c = Config::default();
        assert_eq!(c.ha_service, None);
        assert_eq!(c.ha_event_entity, "event.arcade_flynnos_alert");
        assert_eq!(Config::from_values(None, None).unwrap(), c);
    }

    #[test]
    fn service_must_be_a_companion_app_service() {
        for ok in ["notify.mobile_app_example_phone", "notify.mobile_app_a1"] {
            assert!(valid_service(ok), "{ok}");
        }
        for bad in [
            "",
            "notify.mobile_app_",
            "notify.persistent_notification",
            "notify.mobile_app_Phone",
            "notify.mobile_app_a b",
            "mobile_app_x",
            "notify.mobile_app_x\nservice: shell_command.x",
            &format!("notify.mobile_app_{}", "a".repeat(49)),
        ] {
            assert!(!valid_service(bad), "{bad:?}");
        }
        let e = Config::from_values(Some("notify.x".into()), None).unwrap_err();
        assert_eq!(e.key, "notify.ha_service");
    }

    #[test]
    fn event_entity_is_checked() {
        assert!(Config::from_values(None, Some("event.my_alert".into())).is_ok());
        for bad in [
            "",
            "event.",
            "sensor.x",
            "event.A",
            "event.a-b",
            "event.a:\n",
        ] {
            let e = Config::from_values(None, Some(bad.into())).unwrap_err();
            assert_eq!(e.key, "notify.ha_event_entity", "{bad:?}");
        }
    }
}
