//! Per-asset Home Assistant devices (FT-304).
//!
//! An asset Flynn has confirmed and switched **show in HA** on becomes its
//! own HA device, linked to the one FlynnOS device (`via_device`) and put in
//! the area of the place it is in (`suggested_area`), so the HA sidebar can
//! group it. What leaves FlynnOS is an allowlist, nothing else:
//!
//! * the asset's name, make and model (the device card);
//! * its lifecycle word (`in_service`, `stored`, ...);
//! * its numeric meters (odometer, run hours, ...), each with its unit and
//!   the time of the reading, and the text meters named in [`TEXT_METERS`];
//! * the name of the place it is in.
//!
//! Never: serial, plate, VIN, `external_ids`, price, notes, GPS fixes, a
//! place's coordinates or any ticket text. The daemon builds the
//! [`AssetFacts`] (it knows the ledger); this module only maps them.
//!
//! Ids: the device is `arcade_flynnos_<slug of AS-n>` (`arcade_flynnos_as_7`),
//! never the name or handle, so renaming an asset keeps its history in HA.

use crate::config::HaExport;
use crate::entities::{DEVICE_ID, availability};
use crate::model::slug;
use crate::time::iso_utc;
use serde_json::{Map, Value, json};

/// At most this many assets are shown (a runaway switch cannot flood the
/// broker); the first by id win.
pub const MAX_ASSETS: usize = 50;
/// The longest text a text meter may show.
pub const TEXT_MAX: usize = 100;
/// Text meters that may leave: facts about the thing, not about people.
pub const TEXT_METERS: &[&str] = &["firmware", "version"];
/// Units a numeric meter may show (the asset schema's, without `text`).
pub const UNITS: &[&str] = &["mi", "km", "h", "cycles", "°C", "%", "V", "kWh"];
/// The lifecycle words (the asset schema's).
pub const LIFECYCLES: &[&str] = &["in_service", "stored", "broken", "retired", "sold"];
/// How often an asset's state is refreshed (it rides the 60 s status tick).
pub const EVERY_S: u64 = crate::entities::STATUS_EVERY_S;

/// A meter value.
#[derive(Clone, Debug, PartialEq)]
pub enum MeterValue {
    Number(f64),
    Text(String),
}

/// One meter's latest reading.
#[derive(Clone, Debug, PartialEq)]
pub struct MeterFact {
    /// The meter's name (a slug: `odometer`, `run-hours`).
    pub name: String,
    pub unit: Option<String>,
    pub value: MeterValue,
    /// When it was read (epoch s), when known.
    pub at: Option<i64>,
}

/// What may leave about one asset (see the module doc).
#[derive(Clone, Debug, PartialEq)]
pub struct AssetFacts {
    /// `AS-7`.
    pub id: String,
    pub name: String,
    pub make: Option<String>,
    pub model: Option<String>,
    pub lifecycle: Option<String>,
    /// The name of the place it is in.
    pub area: Option<String>,
    pub meters: Vec<MeterFact>,
}

/// An asset made safe to publish: a clean device slug, the meters that pass
/// the allowlist, each with a clean entity key.
#[derive(Clone, Debug, PartialEq)]
pub struct Clean {
    pub slug: String,
    pub facts: AssetFacts,
    /// (object id `m_<slug>`, the meter)
    pub meters: Vec<(String, MeterFact)>,
}

fn short(s: &str, max: usize) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .take(max)
        .collect::<String>()
        .trim()
        .to_string()
}

fn some(s: &Option<String>, max: usize) -> Option<String> {
    s.as_deref()
        .map(|s| short(s, max))
        .filter(|s| !s.is_empty())
}

/// Apply the allowlist: slug the ids, drop duplicates, cap the count, keep
/// only the meters that may leave. Pure; the order of `assets` is kept.
pub fn clean(assets: &[AssetFacts]) -> Vec<Clean> {
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for a in assets {
        let s = slug(&a.id);
        if s.is_empty() || !seen.insert(s.clone()) {
            continue;
        }
        let mut keys = std::collections::BTreeSet::new();
        let mut meters = Vec::new();
        for m in &a.meters {
            let ms = slug(&m.name);
            let ok = match &m.value {
                // a number leaves only with a unit on the list ("text" is the
                // unit of a text meter, never of a number)
                MeterValue::Number(n) => {
                    n.is_finite()
                        && m.unit
                            .as_deref()
                            .is_some_and(|u| u != "text" && UNITS.contains(&u))
                }
                MeterValue::Text(_) => TEXT_METERS.contains(&m.name.as_str()),
            };
            if ms.is_empty() || !ok || !keys.insert(ms.clone()) {
                continue;
            }
            let unit = match (&m.value, m.unit.as_deref()) {
                (MeterValue::Number(_), Some(u)) => Some(u.to_string()),
                _ => None,
            };
            let value = match &m.value {
                MeterValue::Text(t) => MeterValue::Text(short(t, TEXT_MAX)),
                v => v.clone(),
            };
            meters.push((
                format!("m_{ms}"),
                MeterFact {
                    name: m.name.clone(),
                    unit,
                    value,
                    at: m.at,
                },
            ));
        }
        out.push(Clean {
            slug: s,
            facts: AssetFacts {
                id: a.id.clone(),
                name: short(&a.name, 80),
                make: some(&a.make, 60),
                model: some(&a.model, 60),
                lifecycle: a
                    .lifecycle
                    .clone()
                    .filter(|l| LIFECYCLES.contains(&l.as_str())),
                area: some(&a.area, 60),
                meters: Vec::new(),
            },
            meters,
        });
        if out.len() >= MAX_ASSETS {
            break;
        }
    }
    out
}

/// The HA device id of an asset.
pub fn node(c: &Clean) -> String {
    format!("{DEVICE_ID}_{}", c.slug)
}

pub fn state_topic(cfg: &HaExport, c: &Clean) -> String {
    format!("{}/asset/{}/state", cfg.topic_prefix, c.slug)
}

fn config_topic(cfg: &HaExport, c: &Clean, object: &str) -> String {
    format!(
        "{}/sensor/{}/{object}/config",
        cfg.discovery_prefix,
        node(c)
    )
}

fn pretty(name: &str) -> String {
    let t = name.replace(['-', '_'], " ");
    let mut cs = t.chars();
    cs.next()
        .map(|f| f.to_uppercase().collect::<String>() + cs.as_str())
        .unwrap_or_default()
}

/// Every discovery config of one asset: (topic, payload), the lifecycle
/// sensor first, then one per meter. Retained like every config here.
pub fn discovery(cfg: &HaExport, c: &Clean, version: &str) -> Vec<(String, Value)> {
    let mut device = Map::new();
    device.insert("identifiers".into(), json!([node(c)]));
    device.insert("name".into(), json!(c.facts.name));
    device.insert("via_device".into(), json!(DEVICE_ID));
    device.insert(
        "manufacturer".into(),
        json!(c.facts.make.clone().unwrap_or_else(|| "FlynnOS".into())),
    );
    if let Some(m) = &c.facts.model {
        device.insert("model".into(), json!(m));
    }
    if let Some(a) = &c.facts.area {
        device.insert("suggested_area".into(), json!(a));
    }
    let base = |object: &str, name: &str| {
        let mut p = Map::new();
        p.insert("name".into(), json!(name));
        p.insert("unique_id".into(), json!(format!("{}_{object}", node(c))));
        p.insert("has_entity_name".into(), json!(true));
        p.insert("state_topic".into(), json!(state_topic(cfg, c)));
        p.insert(
            "value_template".into(),
            json!(format!("{{{{ value_json.{object} }}}}")),
        );
        p.insert("availability_topic".into(), json!(availability(cfg)));
        p.insert("payload_available".into(), json!("online"));
        p.insert("payload_not_available".into(), json!("offline"));
        p.insert("expire_after".into(), json!(EVERY_S * 5));
        p.insert("device".into(), Value::Object(device.clone()));
        p.insert(
            "origin".into(),
            json!({"name": "flynnos-ha-export", "sw_version": version}),
        );
        p
    };
    let mut out = Vec::new();
    let mut life = base("lifecycle", "Lifecycle");
    life.insert("device_class".into(), json!("enum"));
    life.insert("options".into(), json!(LIFECYCLES));
    life.insert("icon".into(), json!("mdi:clipboard-pulse-outline"));
    out.push((config_topic(cfg, c, "lifecycle"), Value::Object(life)));
    for (object, m) in &c.meters {
        let mut p = base(object, &pretty(&m.name));
        if let Some(u) = &m.unit {
            p.insert("unit_of_measurement".into(), json!(u));
        }
        if matches!(m.value, MeterValue::Number(_)) {
            p.insert("state_class".into(), json!("measurement"));
        }
        // when the reading was taken, so an old value never looks fresh
        p.insert("json_attributes_topic".into(), json!(state_topic(cfg, c)));
        p.insert(
            "json_attributes_template".into(),
            json!(format!(
                "{{{{ {{'read_at': value_json.{object}_at}} | tojson }}}}"
            )),
        );
        out.push((config_topic(cfg, c, object), Value::Object(p)));
    }
    out
}

/// The retained state JSON of one asset. An unknown is `null`.
pub fn state_json(c: &Clean) -> Value {
    let mut m = Map::new();
    m.insert("lifecycle".into(), json!(c.facts.lifecycle));
    for (object, f) in &c.meters {
        m.insert(
            object.clone(),
            match &f.value {
                MeterValue::Number(n) => json!(n),
                MeterValue::Text(t) => json!(t),
            },
        );
        m.insert(format!("{object}_at"), json!(f.at.map(iso_utc)));
    }
    Value::Object(m)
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

    fn num(name: &str, unit: &str, v: f64) -> MeterFact {
        MeterFact {
            name: name.into(),
            unit: Some(unit.into()),
            value: MeterValue::Number(v),
            at: Some(1_700_000_000),
        }
    }

    pub(crate) fn generator() -> AssetFacts {
        AssetFacts {
            id: "AS-7".into(),
            name: "Test generator".into(),
            make: Some("Acme".into()),
            model: Some("G-2000".into()),
            lifecycle: Some("in_service".into()),
            area: Some("Shed".into()),
            meters: vec![num("run-hours", "h", 41.5)],
        }
    }

    #[test]
    fn device_is_keyed_by_the_asset_id_and_linked_to_the_flynnos_device() {
        let c = clean(&[generator()]);
        assert_eq!(c.len(), 1);
        assert_eq!(node(&c[0]), "arcade_flynnos_as_7");
        let cfgs = discovery(&cfg(), &c[0], "0.1.0");
        assert_eq!(cfgs.len(), 2, "lifecycle and one meter");
        let (t, p) = &cfgs[0];
        assert_eq!(
            t,
            "homeassistant/sensor/arcade_flynnos_as_7/lifecycle/config"
        );
        assert_eq!(p["unique_id"], "arcade_flynnos_as_7_lifecycle");
        assert_eq!(p["device"]["identifiers"], json!(["arcade_flynnos_as_7"]));
        assert_eq!(p["device"]["via_device"], "arcade_flynnos");
        assert_eq!(p["device"]["name"], "Test generator");
        assert_eq!(p["device"]["manufacturer"], "Acme");
        assert_eq!(p["device"]["model"], "G-2000");
        assert_eq!(p["device"]["suggested_area"], "Shed");
        assert_eq!(p["state_topic"], "flynnos/arcade/asset/as_7/state");
        assert_eq!(p["availability_topic"], "flynnos/arcade/availability");
        assert_eq!(p["options"], json!(LIFECYCLES));
        let (t, p) = &cfgs[1];
        assert_eq!(
            t,
            "homeassistant/sensor/arcade_flynnos_as_7/m_run_hours/config"
        );
        assert_eq!(p["name"], "Run hours");
        assert_eq!(p["unit_of_measurement"], "h");
        assert_eq!(p["value_template"], "{{ value_json.m_run_hours }}");
        assert!(
            p["json_attributes_template"]
                .as_str()
                .unwrap()
                .contains("m_run_hours_at")
        );
    }

    #[test]
    fn state_carries_the_reading_time_and_unknowns_are_null() {
        let c = clean(&[generator()]);
        let j = state_json(&c[0]);
        assert_eq!(j["lifecycle"], "in_service");
        assert_eq!(j["m_run_hours"], 41.5);
        assert_eq!(j["m_run_hours_at"], "2023-11-14T22:13:20+00:00");
        let mut a = generator();
        a.lifecycle = None;
        a.meters[0].at = None;
        let j = state_json(&clean(&[a])[0]);
        assert_eq!(j["lifecycle"], Value::Null);
        assert_eq!(j["m_run_hours_at"], Value::Null);
    }

    #[test]
    fn only_allowlisted_values_leave() {
        let mut a = generator();
        a.meters = vec![
            num("odometer", "mi", 12_000.0),
            num("bad", "mi", f64::NAN),
            MeterFact {
                name: "hostname".into(),
                unit: None,
                value: MeterValue::Text("pi5.example.test".into()),
                at: None,
            },
            MeterFact {
                name: "firmware".into(),
                unit: None,
                value: MeterValue::Text("1.2.3\u{7}".into()),
                at: None,
            },
            num("weird", "furlongs", 3.0),
            num("odometer", "km", 5.0),
        ];
        a.lifecycle = Some("stolen".into());
        let c = &clean(&[a])[0];
        let names: Vec<&str> = c.meters.iter().map(|(_, m)| m.name.as_str()).collect();
        assert_eq!(names, ["odometer", "firmware"]);
        assert_eq!(c.meters[0].1.unit.as_deref(), Some("mi"), "first wins");
        assert_eq!(
            c.meters[1].1.value,
            MeterValue::Text("1.2.3".into()),
            "control characters are dropped"
        );
        assert!(
            !format!("{:?}{}", discovery(&cfg(), c, "x"), state_json(c)).contains("furlongs"),
            "a number with an unknown unit is dropped, not sent without it"
        );
        assert_eq!(
            c.facts.lifecycle, None,
            "an unknown lifecycle is not passed on"
        );
        // nothing outside the allowlist appears anywhere in what is sent
        let all = format!("{:?}{}", discovery(&cfg(), c, "x"), state_json(c));
        assert!(!all.contains("hostname") && !all.contains("pi5"));
    }

    #[test]
    fn a_number_never_leaves_as_text_or_with_the_text_unit() {
        let mut a = generator();
        a.meters = vec![
            // a text meter's name on a number, and "text" as its unit
            MeterFact {
                name: "firmware".into(),
                unit: Some("text".into()),
                value: MeterValue::Number(4821.0),
                at: None,
            },
            // a number with no unit at all
            MeterFact {
                name: "alarm_code".into(),
                unit: None,
                value: MeterValue::Number(4821.0),
                at: None,
            },
            // free text under a name that is not allowlisted
            MeterFact {
                name: "alarm_code2".into(),
                unit: Some("text".into()),
                value: MeterValue::Text("4821".into()),
                at: None,
            },
            num("odometer", "mi", 1.0),
        ];
        let c = &clean(&[a])[0];
        let names: Vec<&str> = c.meters.iter().map(|(_, m)| m.name.as_str()).collect();
        assert_eq!(names, ["odometer"]);
        assert!(!state_json(c).to_string().contains("4821"));
    }

    #[test]
    fn ids_are_clean_unique_and_capped() {
        let mk = |id: &str| AssetFacts {
            id: id.into(),
            ..generator()
        };
        let c = clean(&[mk("AS-1"), mk("AS-1"), mk("+"), mk("A}}{{S-2")]);
        let slugs: Vec<&str> = c.iter().map(|c| c.slug.as_str()).collect();
        assert_eq!(slugs, ["as_1", "a_s_2"]);
        let many: Vec<AssetFacts> = (1..=MAX_ASSETS as u32 + 20)
            .map(|n| mk(&format!("AS-{n}")))
            .collect();
        assert_eq!(clean(&many).len(), MAX_ASSETS);
        for c in &c {
            for (t, _) in discovery(&cfg(), c, "x") {
                assert!(
                    t.chars().all(|ch| ch.is_ascii_lowercase()
                        || ch.is_ascii_digit()
                        || ch == '_'
                        || ch == '/'),
                    "{t}"
                );
            }
        }
    }

    #[test]
    fn the_name_is_text_only_and_the_area_is_optional() {
        let mut a = generator();
        a.name = "Gen\n\"set\" {{ x }}".into();
        a.area = None;
        a.make = None;
        let c = clean(&[a]);
        let p = &discovery(&cfg(), &c[0], "x")[0].1;
        assert!(p["device"].get("suggested_area").is_none());
        assert_eq!(p["device"]["manufacturer"], "FlynnOS");
        // the name only ever sits in a JSON string value
        assert!(!p["device"]["name"].as_str().unwrap().contains('\n'));
        assert!(!p["unique_id"].as_str().unwrap().contains('{'));
    }

    #[test]
    fn no_command_topic_anywhere() {
        let c = clean(&[generator()]);
        for (_, p) in discovery(&cfg(), &c[0], "x") {
            for k in p.as_object().unwrap().keys() {
                assert!(!k.contains("command") && !k.contains("set_topic"), "{k}");
            }
        }
    }
}
