//! The registry of signed-in devices: each registers its kind. A plain JSON
//! file the Portal's registration step will write; this module owns the
//! format and the rules, not the file I/O.
//!
//! ```json
//! {"devices":[{"id":"desk-1","kind":"desktop_browser","registered_ms":1700000000000}]}
//! ```
//!
//! A device id is opaque (a short id made by the Portal), never a person's
//! name. Web Push endpoints and keys are not here: they belong to the Web
//! Push sender's own store.

use crate::kinds::DeviceKind;
use serde::{Deserialize, Serialize};

pub const MAX_DEVICES: usize = 32;
pub const MAX_ID: usize = 48;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    pub id: String,
    pub kind: DeviceKind,
    pub registered_ms: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Registry {
    #[serde(default)]
    pub devices: Vec<Device>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum RegistryError {
    /// The id is empty, too long, or has anything outside a-z, 0-9, `-`, `_`.
    BadId,
    /// The registry is full.
    Full,
    /// The file did not parse or breaks a rule.
    Parse(String),
}

impl std::fmt::Display for RegistryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RegistryError::BadId => {
                write!(f, "device id must be 1 to {MAX_ID} of a-z, 0-9, - and _")
            }
            RegistryError::Full => write!(f, "at most {MAX_DEVICES} devices"),
            RegistryError::Parse(e) => write!(f, "device registry: {e}"),
        }
    }
}

impl std::error::Error for RegistryError {}

pub fn valid_id(s: &str) -> bool {
    (1..=MAX_ID).contains(&s.len())
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

impl Registry {
    /// Register a device. The same id again replaces its kind (a device that
    /// changed what it is, say an iPhone browser that installed the app).
    pub fn register(
        &mut self,
        id: &str,
        kind: DeviceKind,
        now_ms: u64,
    ) -> Result<(), RegistryError> {
        if !valid_id(id) {
            return Err(RegistryError::BadId);
        }
        if let Some(d) = self.devices.iter_mut().find(|d| d.id == id) {
            d.kind = kind;
            d.registered_ms = now_ms;
            return Ok(());
        }
        if self.devices.len() >= MAX_DEVICES {
            return Err(RegistryError::Full);
        }
        self.devices.push(Device {
            id: id.into(),
            kind,
            registered_ms: now_ms,
        });
        Ok(())
    }

    /// Remove a device (signed out, or revoked). True if it was there.
    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.devices.len();
        self.devices.retain(|d| d.id != id);
        self.devices.len() != before
    }

    pub fn of_kind(&self, kind: DeviceKind) -> impl Iterator<Item = &Device> {
        self.devices.iter().filter(move |d| d.kind == kind)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("a registry always serialises")
    }

    /// Parse and check a registry file (unknown fields, bad ids, duplicates
    /// and too many devices are refused).
    pub fn from_json(s: &str) -> Result<Registry, RegistryError> {
        let r: Registry =
            serde_json::from_str(s).map_err(|e| RegistryError::Parse(e.to_string()))?;
        if r.devices.len() > MAX_DEVICES {
            return Err(RegistryError::Full);
        }
        for (i, d) in r.devices.iter().enumerate() {
            if !valid_id(&d.id) {
                return Err(RegistryError::BadId);
            }
            if r.devices[..i].iter().any(|o| o.id == d.id) {
                return Err(RegistryError::Parse(format!("duplicate id {}", d.id)));
            }
        }
        Ok(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_replace_remove() {
        let mut r = Registry::default();
        r.register("desk-1", DeviceKind::DesktopBrowser, 10)
            .unwrap();
        r.register("phone_1", DeviceKind::IphoneBrowser, 11)
            .unwrap();
        r.register("phone_1", DeviceKind::Iphone, 12).unwrap();
        assert_eq!(r.devices.len(), 2);
        assert_eq!(r.of_kind(DeviceKind::Iphone).count(), 1);
        assert_eq!(r.of_kind(DeviceKind::IphoneBrowser).count(), 0);
        assert!(r.remove("desk-1"));
        assert!(!r.remove("desk-1"));
    }

    #[test]
    fn ids_are_opaque_and_checked() {
        let mut r = Registry::default();
        for bad in ["", "Desk", "a b", "a/b", &"a".repeat(49)] {
            assert_eq!(
                r.register(bad, DeviceKind::Iphone, 0),
                Err(RegistryError::BadId),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn full_registry_refuses_a_new_device_but_not_a_replacement() {
        let mut r = Registry::default();
        for i in 0..MAX_DEVICES {
            r.register(&format!("d{i}"), DeviceKind::DesktopBrowser, 0)
                .unwrap();
        }
        assert_eq!(
            r.register("extra", DeviceKind::Iphone, 0),
            Err(RegistryError::Full)
        );
        r.register("d0", DeviceKind::Iphone, 1).unwrap();
    }

    #[test]
    fn json_round_trips_and_refuses_bad_files() {
        let mut r = Registry::default();
        r.register("desk-1", DeviceKind::DesktopBrowser, 5).unwrap();
        r.register("phone-1", DeviceKind::Iphone, 6).unwrap();
        assert_eq!(Registry::from_json(&r.to_json()).unwrap(), r);
        assert_eq!(Registry::from_json("{}").unwrap(), Registry::default());
        assert!(Registry::from_json("{\"devices\":[],\"x\":1}").is_err());
        assert!(
            Registry::from_json(
                "{\"devices\":[{\"id\":\"a\",\"kind\":\"tv\",\"registered_ms\":1}]}"
            )
            .is_err(),
            "unknown kind"
        );
        let dup = "{\"devices\":[{\"id\":\"a\",\"kind\":\"iphone\",\"registered_ms\":1},{\"id\":\"a\",\"kind\":\"iphone\",\"registered_ms\":2}]}";
        assert!(matches!(
            Registry::from_json(dup),
            Err(RegistryError::Parse(_))
        ));
        let bad = "{\"devices\":[{\"id\":\"A B\",\"kind\":\"iphone\",\"registered_ms\":1}]}";
        assert_eq!(Registry::from_json(bad), Err(RegistryError::BadId));
    }
}
