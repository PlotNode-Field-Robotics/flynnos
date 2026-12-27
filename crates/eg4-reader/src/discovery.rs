//! Home Assistant MQTT discovery payloads and topic names. Pure: no I/O.
//!
//! One HA device per inverter. Live values are sensors with a device class,
//! state class and unit. The settings are diagnostic sensors while writes are
//! off; when `allow_writes` is on they become select, number and button
//! entities, and the remote switch (420) becomes a switch only when
//! `allow_power_control` is on as well.

use crate::registers::{Kind, Policy, REGISTERS, Reg};
use serde_json::{Map, Value, json};

/// Birth/last-will topic of the whole add-on ("online" / "offline", retained).
pub const BRIDGE_STATUS: &str = "eg4_reader/status";

pub struct Topics {
    pub state: String,
    pub availability: String,
    pub health: String,
    command_base: String,
}

impl Topics {
    pub fn new(slug: &str) -> Topics {
        Topics {
            state: format!("eg4_reader/{slug}/state"),
            availability: format!("eg4_reader/{slug}/availability"),
            health: format!("eg4_reader/{slug}/health"),
            command_base: format!("eg4_reader/{slug}/set"),
        }
    }
    pub fn command(&self, key: &str) -> String {
        format!("{}/{key}", self.command_base)
    }
    /// Wildcard for every command of this device.
    pub fn command_filter(&self) -> String {
        format!("{}/+", self.command_base)
    }
    /// The register key at the end of a command topic, if this is one.
    pub fn command_key<'a>(&self, topic: &'a str) -> Option<&'a str> {
        topic
            .strip_prefix(self.command_base.as_str())?
            .strip_prefix('/')
            .filter(|k| !k.is_empty() && !k.contains('/'))
    }
}

struct Sensor {
    key: &'static str,
    name: &'static str,
    unit: Option<&'static str>,
    device_class: Option<&'static str>,
    state_class: Option<&'static str>,
    /// Off by default in HA: rarely useful on this model.
    hidden: bool,
}

const fn s(
    key: &'static str,
    name: &'static str,
    unit: &'static str,
    dc: &'static str,
    hidden: bool,
) -> Sensor {
    Sensor {
        key,
        name,
        unit: Some(unit),
        device_class: if dc.is_empty() { None } else { Some(dc) },
        state_class: Some("measurement"),
        hidden,
    }
}

const SENSORS: &[Sensor] = &[
    s("battery_voltage", "Battery voltage", "V", "voltage", false),
    s("battery_current", "Battery current", "A", "current", false),
    s("battery_power", "Battery power", "W", "power", false),
    s("pv_voltage", "PV voltage", "V", "voltage", false),
    s("pv_current", "PV current", "A", "current", false),
    s("pv_power", "PV power", "W", "power", false),
    s(
        "pv_charging_power",
        "PV charging power",
        "W",
        "power",
        false,
    ),
    s(
        "pv_charging_current",
        "PV charging current",
        "A",
        "current",
        true,
    ),
    s("output_voltage", "Output voltage", "V", "voltage", false),
    s("output_current", "Output current", "A", "current", false),
    s(
        "output_frequency",
        "Output frequency",
        "Hz",
        "frequency",
        false,
    ),
    s("output_power", "Output power", "W", "power", false),
    s(
        "output_apparent_power",
        "Output apparent power",
        "VA",
        "apparent_power",
        false,
    ),
    s("load_percent", "Load", "%", "", false),
    s(
        "dcdc_temperature",
        "DC-DC temperature",
        "\u{b0}C",
        "temperature",
        false,
    ),
    s(
        "inverter_temperature",
        "Inverter temperature",
        "\u{b0}C",
        "temperature",
        false,
    ),
    s("mains_voltage", "Mains voltage", "V", "voltage", false),
    s(
        "mains_frequency",
        "Mains frequency",
        "Hz",
        "frequency",
        false,
    ),
    s("mains_power", "Mains power", "W", "power", false),
    s("inverter_voltage", "Inverter voltage", "V", "voltage", true),
    s("inverter_current", "Inverter current", "A", "current", true),
    s(
        "inverter_frequency",
        "Inverter frequency",
        "Hz",
        "frequency",
        true,
    ),
    s("inverter_power", "Inverter power", "W", "power", true),
    s(
        "inverter_charging_power",
        "Inverter charging power",
        "W",
        "power",
        true,
    ),
    s(
        "inverter_charging_current",
        "Inverter charging current",
        "A",
        "current",
        true,
    ),
];

/// Who the entities belong to.
pub struct DeviceInfo<'a> {
    pub name: &'a str,
    pub slug: &'a str,
    /// Stable id for unique_id and the HA device: the inverter's serial number,
    /// or the slug for an inverter that answers that it has none. A failed read
    /// never picks it. Local only; it is never logged.
    pub id: &'a str,
}

pub struct Options<'a> {
    pub prefix: &'a str,
    pub policy: Policy,
}

fn id_part(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect()
}

const PLATFORMS: [&str; 5] = ["sensor", "select", "number", "switch", "button"];

/// The platform an R/W register gets for this policy.
pub fn platform_for(reg: &Reg, policy: Policy) -> Option<&'static str> {
    if !policy.allow_writes {
        return match reg.kind {
            Kind::Action => None, // write-only trigger: nothing to show
            _ => Some("sensor"),
        };
    }
    Some(match &reg.kind {
        Kind::Enum(_) if reg.power => {
            if policy.allow_power_control {
                "switch"
            } else {
                "sensor"
            }
        }
        Kind::Enum(_) => "select",
        Kind::Number { .. } => "number",
        Kind::Action => "button",
    })
}

/// All discovery messages for one device as (topic, payload). An empty payload
/// removes an entity that an earlier run (with other options) created.
pub fn messages(dev: &DeviceInfo<'_>, opts: &Options<'_>) -> Vec<(String, String)> {
    let topics = Topics::new(dev.slug);
    let uid = id_part(dev.id);
    let device = json!({
        "identifiers": [format!("eg4_{uid}")],
        "name": dev.name,
        "manufacturer": "EG4 Electronics",
        "model": "3000EHV-48",
    });
    let avail = json!([
        {"topic": topics.availability},
        {"topic": BRIDGE_STATUS},
    ]);
    let bridge_only = json!([{"topic": BRIDGE_STATUS}]);

    let mut out = Vec::new();
    let put = |platform: &str, key: &str, mut p: Map<String, Value>, availability: &Value| {
        p.insert("unique_id".into(), json!(format!("eg4_{uid}_{key}")));
        p.insert("device".into(), device.clone());
        p.insert("availability".into(), availability.clone());
        p.insert("availability_mode".into(), json!("all"));
        (
            format!("{}/{platform}/eg4_{}/{key}/config", opts.prefix, dev.slug),
            Value::Object(p).to_string(),
        )
    };
    let tpl = |key: &str| format!("{{{{ value_json.{key} | default('None') }}}}");

    for sn in SENSORS {
        let mut p = Map::new();
        p.insert("name".into(), json!(sn.name));
        p.insert("state_topic".into(), json!(topics.state));
        p.insert("value_template".into(), json!(tpl(sn.key)));
        if let Some(u) = sn.unit {
            p.insert("unit_of_measurement".into(), json!(u));
        }
        if let Some(d) = sn.device_class {
            p.insert("device_class".into(), json!(d));
        }
        if let Some(c) = sn.state_class {
            p.insert("state_class".into(), json!(c));
        }
        if sn.hidden {
            p.insert("enabled_by_default".into(), json!(false));
        }
        out.push(put("sensor", sn.key, p, &avail));
    }

    // Working mode: an enum sensor.
    let mut p = Map::new();
    p.insert("name".into(), json!("Working mode"));
    p.insert("state_topic".into(), json!(topics.state));
    p.insert("value_template".into(), json!(tpl("working_mode")));
    p.insert("device_class".into(), json!("enum"));
    p.insert("options".into(), json!(crate::decode::WORKING_MODES));
    out.push(put("sensor", "working_mode", p, &avail));

    // Fault and warning text, and the fault flag.
    for (key, name) in [("fault", "Fault"), ("warning", "Warning")] {
        let mut p = Map::new();
        p.insert("name".into(), json!(name));
        p.insert("state_topic".into(), json!(topics.state));
        p.insert("value_template".into(), json!(tpl(key)));
        p.insert("entity_category".into(), json!("diagnostic"));
        out.push(put("sensor", key, p, &avail));
    }
    let mut p = Map::new();
    p.insert("name".into(), json!("Fault active"));
    p.insert("state_topic".into(), json!(topics.state));
    p.insert("value_template".into(), json!(tpl("fault_active")));
    p.insert("device_class".into(), json!("problem"));
    p.insert("payload_on".into(), json!("ON"));
    p.insert("payload_off".into(), json!("OFF"));
    out.push(put("binary_sensor", "fault_active", p, &avail));

    // Health ("Up"): stays available while the inverter is unreachable.
    let mut p = Map::new();
    p.insert("name".into(), json!("Up"));
    p.insert("state_topic".into(), json!(topics.health));
    p.insert("value_template".into(), json!(tpl("up")));
    p.insert("device_class".into(), json!("connectivity"));
    p.insert("payload_on".into(), json!("ON"));
    p.insert("payload_off".into(), json!("OFF"));
    out.push(put("binary_sensor", "up", p, &bridge_only));
    let mut p = Map::new();
    p.insert("name".into(), json!("Health"));
    p.insert("state_topic".into(), json!(topics.health));
    p.insert("value_template".into(), json!(tpl("health")));
    p.insert("device_class".into(), json!("enum"));
    p.insert("options".into(), json!(["up", "degraded", "down"]));
    // Carries the note, for example that read cycles are slow.
    p.insert("json_attributes_topic".into(), json!(topics.health));
    p.insert("entity_category".into(), json!("diagnostic"));
    out.push(put("sensor", "health", p, &bridge_only));

    // The stand-in shown while the serial number was still unknown.
    out.push((waiting_topic(opts.prefix, dev.slug), String::new()));

    // Settings.
    for reg in REGISTERS {
        let active = platform_for(reg, opts.policy);
        let skey = format!("cfg_{}", reg.key);
        for platform in PLATFORMS {
            let topic = format!(
                "{}/{platform}/eg4_{}/{}/config",
                opts.prefix, dev.slug, skey
            );
            if Some(platform) != active {
                out.push((topic, String::new()));
                continue;
            }
            let mut p = Map::new();
            p.insert("name".into(), json!(reg.name));
            let readback = tpl(&skey);
            match (platform, &reg.kind) {
                ("sensor", Kind::Enum(_)) => {
                    p.insert("state_topic".into(), json!(topics.state));
                    p.insert("value_template".into(), json!(readback));
                }
                (
                    "sensor",
                    Kind::Number {
                        unit, device_class, ..
                    },
                ) => {
                    p.insert("state_topic".into(), json!(topics.state));
                    p.insert("value_template".into(), json!(readback));
                    p.insert("unit_of_measurement".into(), json!(unit));
                    if let Some(d) = device_class {
                        p.insert("device_class".into(), json!(d));
                    }
                }
                ("select", Kind::Enum(o)) => {
                    p.insert("state_topic".into(), json!(topics.state));
                    p.insert("value_template".into(), json!(readback));
                    p.insert("command_topic".into(), json!(topics.command(reg.key)));
                    let labels: Vec<&str> = o.iter().map(|(_, n)| *n).collect();
                    p.insert("options".into(), json!(labels));
                }
                ("switch", Kind::Enum(_)) => {
                    // Anything but the two known texts, a register that was
                    // not read included, is unknown: never a made-up OFF.
                    p.insert("state_topic".into(), json!(topics.state));
                    p.insert(
                        "value_template".into(),
                        json!(format!(
                            "{{{{ 'ON' if value_json.{skey} == 'Remote turn-on' else 'OFF' if value_json.{skey} == 'Remote shutdown' else 'None' }}}}"
                        )),
                    );
                    p.insert("command_topic".into(), json!(topics.command(reg.key)));
                    p.insert("payload_on".into(), json!("ON"));
                    p.insert("payload_off".into(), json!("OFF"));
                }
                (
                    "number",
                    Kind::Number {
                        min,
                        max,
                        increment,
                        unit,
                        device_class,
                        ..
                    },
                ) => {
                    p.insert("state_topic".into(), json!(topics.state));
                    p.insert("value_template".into(), json!(readback));
                    p.insert("command_topic".into(), json!(topics.command(reg.key)));
                    p.insert("min".into(), json!(min));
                    p.insert("max".into(), json!(max));
                    p.insert("step".into(), json!(increment));
                    p.insert("mode".into(), json!("box"));
                    p.insert("unit_of_measurement".into(), json!(unit));
                    if let Some(d) = device_class {
                        p.insert("device_class".into(), json!(d));
                    }
                }
                ("button", Kind::Action) => {
                    p.insert("command_topic".into(), json!(topics.command(reg.key)));
                    p.insert("payload_press".into(), json!("PRESS"));
                }
                _ => continue,
            }
            if platform == "sensor" {
                p.insert("entity_category".into(), json!("diagnostic"));
            } else {
                p.insert("entity_category".into(), json!("config"));
            }
            out.push(put(platform, &skey, p, &avail));
        }
    }
    out
}

fn waiting_topic(prefix: &str, slug: &str) -> String {
    format!("{prefix}/sensor/eg4_{slug}/serial_status/config")
}

/// The one entity announced before the serial number is known. It belongs to no
/// device and has its own unique id, so it cannot change or double the ids that
/// [`messages`] uses; [`messages`] removes it.
pub fn waiting_message(name: &str, slug: &str, prefix: &str) -> (String, String) {
    let topics = Topics::new(slug);
    let payload = json!({
        "name": format!("{name} status"),
        "unique_id": format!("eg4_reader_{slug}_serial_status"),
        "state_topic": topics.health,
        "value_template": "{{ value_json.note | default('ok') | truncate(255) }}",
        "entity_category": "diagnostic",
        "availability": [{"topic": BRIDGE_STATUS}],
    });
    (waiting_topic(prefix, slug), payload.to_string())
}

/// Turn what an HA entity sent into text `Reg::parse` understands.
pub fn command_text(reg: &Reg, payload: &str) -> String {
    let p = payload.trim();
    match (&reg.kind, reg.power) {
        (Kind::Enum(_), true) => match p {
            "ON" => "Remote turn-on".into(),
            "OFF" => "Remote shutdown".into(),
            other => other.into(),
        },
        (Kind::Action, _) if p == "PRESS" => "1".into(),
        _ => p.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev() -> DeviceInfo<'static> {
        DeviceInfo {
            name: "Inverter 1",
            slug: "inverter_1",
            id: "TEST0000000001",
        }
    }

    fn msgs(policy: Policy) -> Vec<(String, Value)> {
        messages(
            &dev(),
            &Options {
                prefix: "homeassistant",
                policy,
            },
        )
        .into_iter()
        .map(|(t, p)| {
            let v = if p.is_empty() {
                Value::Null
            } else {
                serde_json::from_str(&p).unwrap()
            };
            (t, v)
        })
        .collect()
    }

    fn find<'a>(m: &'a [(String, Value)], topic: &str) -> &'a Value {
        &m.iter()
            .find(|(t, _)| t == topic)
            .unwrap_or_else(|| panic!("no {topic}"))
            .1
    }

    #[test]
    fn live_sensors_have_classes_and_units() {
        let m = msgs(Policy::default());
        let v = find(
            &m,
            "homeassistant/sensor/eg4_inverter_1/battery_voltage/config",
        );
        assert_eq!(v["device_class"], "voltage");
        assert_eq!(v["state_class"], "measurement");
        assert_eq!(v["unit_of_measurement"], "V");
        assert_eq!(v["state_topic"], "eg4_reader/inverter_1/state");
        assert_eq!(v["unique_id"], "eg4_test0000000001_battery_voltage");
        assert_eq!(v["device"]["name"], "Inverter 1");
        assert_eq!(v["device"]["identifiers"][0], "eg4_test0000000001");
        assert_eq!(v["availability_mode"], "all");
        assert_eq!(
            v["availability"][0]["topic"],
            "eg4_reader/inverter_1/availability"
        );
        assert_eq!(v["availability"][1]["topic"], BRIDGE_STATUS);
        let pv = find(&m, "homeassistant/sensor/eg4_inverter_1/pv_power/config");
        assert_eq!(
            (
                pv["device_class"].as_str(),
                pv["unit_of_measurement"].as_str()
            ),
            (Some("power"), Some("W"))
        );
        let t = find(
            &m,
            "homeassistant/sensor/eg4_inverter_1/dcdc_temperature/config",
        );
        assert_eq!(t["device_class"], "temperature");
        assert_eq!(t["unit_of_measurement"], "\u{b0}C");
    }

    #[test]
    fn every_sensor_has_a_class_and_unit_pair() {
        for sn in SENSORS {
            assert!(
                sn.unit.is_some() && sn.state_class == Some("measurement"),
                "{}",
                sn.key
            );
        }
    }

    #[test]
    fn sensor_keys_exist_in_state_json() {
        use crate::decode::{Snapshot, decode_live, fixtures::inverter_one};
        let snap = Snapshot {
            live: decode_live(&inverter_one()),
            faults: Some(0),
            warnings: Some(0),
            ..Snapshot::default()
        };
        let j = snap.to_json();
        for sn in SENSORS {
            assert!(j.get(sn.key).is_some(), "state has no `{}`", sn.key);
        }
        for k in ["working_mode", "fault", "warning", "fault_active"] {
            assert!(j.get(k).is_some(), "{k}");
        }
    }

    #[test]
    fn health_is_available_when_the_inverter_is_not() {
        let m = msgs(Policy::default());
        let up = find(&m, "homeassistant/binary_sensor/eg4_inverter_1/up/config");
        assert_eq!(up["device_class"], "connectivity");
        assert_eq!(up["state_topic"], "eg4_reader/inverter_1/health");
        assert_eq!(up["availability"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn writes_off_means_no_command_topics() {
        let m = msgs(Policy::default());
        for (t, v) in &m {
            assert!(
                v.is_null() || v.get("command_topic").is_none(),
                "{t} has a command topic"
            );
        }
        let s = find(
            &m,
            "homeassistant/sensor/eg4_inverter_1/cfg_max_charging_voltage/config",
        );
        assert_eq!(s["unit_of_measurement"], "V");
        assert_eq!(s["entity_category"], "diagnostic");
        // Every writable entity platform other than sensor is cleared.
        assert!(
            find(
                &m,
                "homeassistant/number/eg4_inverter_1/cfg_max_charging_voltage/config"
            )
            .is_null()
        );
        assert!(
            find(
                &m,
                "homeassistant/select/eg4_inverter_1/cfg_output_priority/config"
            )
            .is_null()
        );
        // The trigger has no read-only form at all.
        assert!(
            find(
                &m,
                "homeassistant/sensor/eg4_inverter_1/cfg_exit_fault/config"
            )
            .is_null()
        );
    }

    #[test]
    fn writes_on_makes_select_number_button() {
        let m = msgs(Policy {
            allow_writes: true,
            allow_power_control: false,
        });
        let sel = find(
            &m,
            "homeassistant/select/eg4_inverter_1/cfg_output_priority/config",
        );
        assert_eq!(sel["options"].as_array().unwrap().len(), 3);
        assert_eq!(
            sel["command_topic"],
            "eg4_reader/inverter_1/set/output_priority"
        );
        assert_eq!(
            sel["value_template"],
            "{{ value_json.cfg_output_priority | default('None') }}"
        );
        let num = find(
            &m,
            "homeassistant/number/eg4_inverter_1/cfg_eq_interval/config",
        );
        assert_eq!(
            (
                num["min"].as_f64(),
                num["max"].as_f64(),
                num["step"].as_f64()
            ),
            (Some(1.0), Some(90.0), Some(1.0))
        );
        assert_eq!(num["unit_of_measurement"], "d");
        let volts = find(
            &m,
            "homeassistant/number/eg4_inverter_1/cfg_max_charging_voltage/config",
        );
        assert_eq!(volts["device_class"], "voltage");
        assert_eq!(volts["step"].as_f64(), Some(0.1));
        let btn = find(
            &m,
            "homeassistant/button/eg4_inverter_1/cfg_exit_fault/config",
        );
        assert_eq!(btn["payload_press"], "PRESS");
        // The read-only sensor for the same setting is removed.
        assert!(
            find(
                &m,
                "homeassistant/sensor/eg4_inverter_1/cfg_max_charging_voltage/config"
            )
            .is_null()
        );
    }

    #[test]
    fn power_switch_needs_its_own_option() {
        let w = msgs(Policy {
            allow_writes: true,
            allow_power_control: false,
        });
        assert!(
            find(
                &w,
                "homeassistant/switch/eg4_inverter_1/cfg_remote_switch/config"
            )
            .is_null()
        );
        let s = find(
            &w,
            "homeassistant/sensor/eg4_inverter_1/cfg_remote_switch/config",
        );
        assert!(s.get("command_topic").is_none());
        let p = msgs(Policy {
            allow_writes: true,
            allow_power_control: true,
        });
        let sw = find(
            &p,
            "homeassistant/switch/eg4_inverter_1/cfg_remote_switch/config",
        );
        assert_eq!(
            sw["command_topic"],
            "eg4_reader/inverter_1/set/remote_switch"
        );
        assert!(
            find(
                &p,
                "homeassistant/sensor/eg4_inverter_1/cfg_remote_switch/config"
            )
            .is_null()
        );
        // power control without writes: still read-only.
        let only = msgs(Policy {
            allow_writes: false,
            allow_power_control: true,
        });
        for (_, v) in &only {
            assert!(v.is_null() || v.get("command_topic").is_none());
        }
    }

    /// Work out a template of the form `{{ 'A' if value_json.k == 'X' else 'B' }}`
    /// (any number of conditions) or `{{ value_json.k | default('B') }}` (text
    /// values only) for one state, as Home Assistant would.
    fn render(template: &str, state: &Value) -> String {
        let body = template
            .strip_prefix("{{ ")
            .and_then(|t| t.strip_suffix(" }}"))
            .unwrap();
        if let Some((var, fallback)) = body.split_once(" | default(") {
            let key = var.strip_prefix("value_json.").unwrap();
            let fallback = fallback.strip_suffix(')').unwrap().trim_matches('\'');
            let value = state.get(key).and_then(Value::as_str);
            return value.unwrap_or(fallback).to_string();
        }
        for part in body.split(" else ") {
            let Some((out, cond)) = part.split_once(" if ") else {
                return part.trim_matches('\'').to_string();
            };
            let (var, want) = cond.split_once(" == ").unwrap();
            let key = var.strip_prefix("value_json.").unwrap();
            if state.get(key).and_then(Value::as_str) == Some(want.trim_matches('\'')) {
                return out.trim_matches('\'').to_string();
            }
        }
        panic!("no final else in {template}");
    }

    #[test]
    fn the_remote_switch_is_unknown_until_its_register_is_read() {
        let m = msgs(Policy {
            allow_writes: true,
            allow_power_control: true,
        });
        let sw = find(
            &m,
            "homeassistant/switch/eg4_inverter_1/cfg_remote_switch/config",
        );
        let t = sw["value_template"].as_str().unwrap();
        assert_eq!(render(t, &json!({"battery_voltage": 53.8})), "None");
        // What the state really says for each register value, known or not.
        let shown = |raw: u16| {
            let snap = crate::decode::Snapshot {
                settings: [(420, raw)].into(),
                ..Default::default()
            };
            render(t, &snap.to_json())
        };
        assert_eq!(shown(1), "ON");
        assert_eq!(shown(0), "OFF");
        assert_eq!(shown(7), "None");
    }

    #[test]
    fn fault_and_warning_read_ok_with_no_bits_set() {
        use crate::decode::Snapshot;
        let m = msgs(Policy::default());
        // What Home Assistant gets for each register word; "None" is unknown.
        for (key, bit, name) in [
            ("fault", 6, "Output over load"),
            ("warning", 10, "Overload"),
        ] {
            let topic = format!("homeassistant/sensor/eg4_inverter_1/{key}/config");
            let t = find(&m, &topic)["value_template"].as_str().unwrap();
            let shown = |word: Option<u32>| {
                let snap = Snapshot {
                    faults: word,
                    warnings: word,
                    ..Default::default()
                };
                render(t, &snap.to_json())
            };
            assert_eq!(shown(Some(0)), "OK");
            assert_eq!(shown(Some(1 << bit)), name);
            // Not read, or only a bit that has no name: never a made-up OK.
            assert_eq!(shown(None), "None");
            assert_eq!(shown(Some(1 << 31)), "None");
        }
    }

    #[test]
    fn unique_ids_never_collide() {
        for policy in [
            Policy::default(),
            Policy {
                allow_writes: true,
                allow_power_control: true,
            },
        ] {
            let mut seen = std::collections::HashSet::new();
            for (t, v) in msgs(policy) {
                if let Some(id) = v.get("unique_id").and_then(|x| x.as_str()) {
                    assert!(seen.insert(id.to_string()), "duplicate unique_id at {t}");
                }
            }
        }
    }

    #[test]
    fn two_devices_do_not_share_topics_or_ids() {
        let other = DeviceInfo {
            name: "Inverter 2",
            slug: "inverter_2",
            id: "TEST0000000002",
        };
        let o = Options {
            prefix: "homeassistant",
            policy: Policy::default(),
        };
        let a = messages(&dev(), &o);
        let b = messages(&other, &o);
        for (t, _) in &a {
            assert!(b.iter().all(|(u, _)| u != t));
        }
    }

    #[test]
    fn command_topics_round_trip() {
        let t = Topics::new("inv");
        assert_eq!(t.command_key(&t.command("eq_time")), Some("eq_time"));
        assert_eq!(t.command_key("eg4_reader/inv/set/"), None);
        assert_eq!(t.command_key("eg4_reader/inv/set/a/b"), None);
        assert_eq!(t.command_key("eg4_reader/other/set/eq_time"), None);
    }

    #[test]
    fn command_text_maps_ha_payloads() {
        let remote = crate::registers::by_key("remote_switch").unwrap();
        assert_eq!(command_text(remote, "OFF"), "Remote shutdown");
        assert_eq!(command_text(remote, "ON"), "Remote turn-on");
        let fault = crate::registers::by_key("exit_fault").unwrap();
        assert_eq!(command_text(fault, "PRESS"), "1");
        let n = crate::registers::by_key("eq_time").unwrap();
        assert_eq!(command_text(n, " 30 "), "30");
    }
}
