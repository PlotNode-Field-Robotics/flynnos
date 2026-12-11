//! FlynnOS fires an HA event when something needs Flynn (FT-307).
//!
//! One MQTT **event entity** on the FlynnOS device, so HA automations can
//! react (a lamp, a phone notification). Two event types, the two kinds of
//! message Flynn is meant to get:
//!
//! * `needs_you`: the count of tickets waiting on Flynn went **up**;
//! * `something_down`: the count of Up-list targets that are a problem
//!   (down, key failed, stale) went **up**.
//!
//! The payload is the type and a count, never a ticket's text or a target's
//! name (HA keeps events in its history, and the iPhone shows them away from
//! home, F-063.5). Events are published **not retained**, so a restart of HA
//! or a reconnect never replays one. The first reading after FlynnOS starts
//! only sets the baseline: starting up is not an event. An unknown never
//! resets the baseline and never fires.

use crate::config::HaExport;
use crate::entities::{DEVICE_ID, DEVICE_NAME, availability};
use serde_json::{Value, json};

pub const NEEDS_YOU: &str = "needs_you";
pub const SOMETHING_DOWN: &str = "something_down";
pub const EVENT_TYPES: [&str; 2] = [NEEDS_YOU, SOMETHING_DOWN];
/// The entity's id fragment: fixed for good (HA keys history by it).
pub const OBJECT: &str = "alert";

pub fn topic(cfg: &HaExport) -> String {
    format!("{}/event", cfg.topic_prefix)
}

pub fn discovery_topic(cfg: &HaExport) -> String {
    format!("{}/event/{DEVICE_ID}/{OBJECT}/config", cfg.discovery_prefix)
}

pub fn discovery_payload(cfg: &HaExport, version: &str) -> Value {
    let mut device = json!({
        "identifiers": [DEVICE_ID],
        "name": DEVICE_NAME,
        "manufacturer": "FlynnOS",
        "model": "flynnosd on Raspberry Pi CM4",
        "sw_version": version,
    });
    if let Some(url) = &cfg.portal_url {
        device["configuration_url"] = json!(url);
    }
    json!({
        "name": "Alert",
        "unique_id": format!("{DEVICE_ID}_{OBJECT}"),
        "has_entity_name": true,
        "state_topic": topic(cfg),
        "event_types": EVENT_TYPES,
        "icon": "mdi:bell-alert-outline",
        "availability_topic": availability(cfg),
        "payload_available": "online",
        "payload_not_available": "offline",
        "device": device,
        "origin": {"name": "flynnos-ha-export", "sw_version": version},
    })
}

/// One event to fire.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    pub kind: &'static str,
    /// How many now (tickets waiting, targets in trouble).
    pub count: u32,
}

impl Event {
    /// The message: the type and the count, nothing else.
    pub fn payload(&self) -> String {
        json!({"event_type": self.kind, "count": self.count}).to_string()
    }
}

/// Remembers the last counts and says when one rose.
#[derive(Clone, Debug, Default)]
pub struct Watch {
    needs: Option<u32>,
    down: Option<u32>,
}

impl Watch {
    /// Feed the latest counts (`None` = not known now); the events to fire.
    pub fn observe(&mut self, needs: Option<u32>, down: Option<u32>) -> Vec<Event> {
        let mut out = Vec::new();
        for (kind, prev, now) in [
            (NEEDS_YOU, &mut self.needs, needs),
            (SOMETHING_DOWN, &mut self.down, down),
        ] {
            if let Some(n) = now {
                if prev.is_some_and(|p| n > p) {
                    out.push(Event { kind, count: n });
                }
                *prev = Some(n);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> HaExport {
        HaExport {
            enabled: true,
            host: "mqtt.example".into(),
            ..HaExport::default()
        }
    }

    #[test]
    fn the_event_entity_is_on_the_one_device_with_both_types() {
        let c = cfg();
        assert_eq!(
            discovery_topic(&c),
            "homeassistant/event/arcade_flynnos/alert/config"
        );
        let p = discovery_payload(&c, "0.1.0");
        assert_eq!(p["unique_id"], "arcade_flynnos_alert");
        assert_eq!(p["state_topic"], "flynnos/arcade/event");
        assert_eq!(p["event_types"], json!(["needs_you", "something_down"]));
        assert_eq!(p["device"]["identifiers"], json!(["arcade_flynnos"]));
        assert_eq!(p["availability_topic"], "flynnos/arcade/availability");
        for k in p.as_object().unwrap().keys() {
            assert!(!k.contains("command") && !k.contains("set_topic"), "{k}");
        }
    }

    #[test]
    fn the_payload_is_a_type_and_a_count_only() {
        let e = Event {
            kind: NEEDS_YOU,
            count: 3,
        };
        let v: Value = serde_json::from_str(&e.payload()).unwrap();
        assert_eq!(v, json!({"event_type": "needs_you", "count": 3}));
        assert_eq!(v.as_object().unwrap().len(), 2);
    }

    #[test]
    fn only_a_rise_fires_and_the_first_reading_is_the_baseline() {
        let mut w = Watch::default();
        assert!(w.observe(Some(5), Some(0)).is_empty(), "starting up");
        assert!(w.observe(Some(5), Some(0)).is_empty(), "no change");
        assert!(w.observe(Some(4), Some(0)).is_empty(), "a fall is quiet");
        assert_eq!(
            w.observe(Some(5), Some(0)),
            [Event {
                kind: NEEDS_YOU,
                count: 5
            }],
            "back up after a fall is a new one"
        );
        assert_eq!(
            w.observe(Some(5), Some(2)),
            [Event {
                kind: SOMETHING_DOWN,
                count: 2
            }]
        );
        assert_eq!(
            w.observe(Some(6), Some(3)).len(),
            2,
            "both can fire together"
        );
    }

    #[test]
    fn unknown_never_fires_and_never_resets() {
        let mut w = Watch::default();
        assert!(w.observe(None, None).is_empty());
        w.observe(Some(2), Some(1));
        assert!(w.observe(None, None).is_empty(), "unknown is quiet");
        assert!(
            w.observe(Some(2), Some(1)).is_empty(),
            "coming back at the same count is not a rise"
        );
        assert_eq!(w.observe(Some(3), None).len(), 1);
    }
}
