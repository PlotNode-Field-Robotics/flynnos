//! Topics, Home Assistant discovery and the state payload. Pure: no I/O.

use crate::config::Config;
use crate::pace::{Analog, Status};
use serde_json::{Map, Value, json};

/// Birth and last-will topic of the add-on ("online" / "offline", retained).
pub const BRIDGE: &str = "sok_reader/status";
pub const PREFIX: &str = "homeassistant";
/// Shown when no protection is on. Not "None": Home
/// Assistant reads that word as "no value".
const NOTHING: &str = "OK";

pub fn state_topic(slug: &str) -> String {
    format!("sok_reader/{slug}/state")
}
pub fn availability_topic(slug: &str) -> String {
    format!("sok_reader/{slug}/availability")
}

fn round(v: f64, digits: i32) -> f64 {
    let p = 10f64.powi(digits);
    (v * p).round() / p
}

/// Everything known after one good poll, as one JSON object.
pub fn state(a: &Analog, s: &Status) -> Value {
    let mut m = Map::new();
    let mut put = |k: &str, v: Value| m.insert(k.to_string(), v);
    put("voltage", json!(round(a.voltage_v, 3)));
    put("current", json!(a.current_a));
    put("power", json!(round(a.voltage_v * a.current_a, 0)));
    put("charge", json!(a.charge_percent().map(|c| round(c, 1))));
    put("remaining", json!(a.remaining_ah));
    put("full_capacity", json!(a.full_ah));
    put("cycles", json!(a.cycles));
    if let Some((hi, lo)) = a.extremes() {
        put("cell_high", json!(f64::from(hi.1) / 1000.0));
        put("cell_high_number", json!(hi.0));
        put("cell_low", json!(f64::from(lo.1) / 1000.0));
        put("cell_low_number", json!(lo.0));
        put("cell_gap", json!(hi.1 - lo.1));
    }
    for (i, c) in a.cells_mv.iter().enumerate() {
        put(&format!("cell_{}", i + 1), json!(f64::from(*c) / 1000.0));
    }
    let names = [
        "temp_1",
        "temp_2",
        "temp_3",
        "temp_4",
        "temp_board",
        "temp_air",
    ];
    for (k, t) in names.iter().zip(&a.temps_c) {
        put(k, json!(round(*t, 1)));
    }
    let on = |b: bool| json!(if b { "ON" } else { "OFF" });
    let prot = s.protections();
    put(
        "protection",
        json!(if prot.is_empty() {
            NOTHING.into()
        } else {
            prot.join(", ")
        }),
    );
    put("protection_active", on(!prot.is_empty()));
    put("full", on(s.full()));
    put("charging_allowed", on(s.charging_allowed()));
    put("discharging_allowed", on(s.discharging_allowed()));
    put("fault", on(s.fault() != 0));
    let cells: Vec<String> = s.balancing_cells().iter().map(u8::to_string).collect();
    put("balancing_count", json!(cells.len()));
    put(
        "balancing_cells",
        json!(if cells.is_empty() {
            "No cell".into()
        } else {
            cells.join(", ")
        }),
    );
    Value::Object(m)
}

struct Entity {
    platform: &'static str,
    key: String,
    name: String,
    unit: &'static str,
    class: &'static str,
    /// A reading that Home Assistant should keep long-term statistics for.
    measured: bool,
}

fn entities() -> Vec<Entity> {
    let e = |platform, key: &str, name: &str, unit, class, measured| Entity {
        platform,
        key: key.into(),
        name: name.into(),
        unit,
        class,
        measured,
    };
    let mut out = vec![
        e("sensor", "voltage", "Voltage", "V", "voltage", true),
        e("sensor", "current", "Current", "A", "current", true),
        e("sensor", "power", "Power", "W", "power", true),
        e("sensor", "charge", "Charge", "%", "battery", true),
        e("sensor", "remaining", "Remaining capacity", "Ah", "", true),
        e("sensor", "full_capacity", "Full capacity", "Ah", "", true),
        e("sensor", "cycles", "Cycles", "", "", true),
        e("sensor", "cell_high", "Highest cell", "V", "voltage", true),
        e(
            "sensor",
            "cell_high_number",
            "Highest cell number",
            "",
            "",
            false,
        ),
        e("sensor", "cell_low", "Lowest cell", "V", "voltage", true),
        e(
            "sensor",
            "cell_low_number",
            "Lowest cell number",
            "",
            "",
            false,
        ),
        e("sensor", "cell_gap", "Cell gap", "mV", "voltage", true),
        e(
            "sensor",
            "temp_board",
            "Board temperature",
            "\u{b0}C",
            "temperature",
            true,
        ),
        e(
            "sensor",
            "temp_air",
            "Air temperature",
            "\u{b0}C",
            "temperature",
            true,
        ),
        e("sensor", "protection", "Protection", "", "", false),
        e("sensor", "balancing_count", "Cells balancing", "", "", true),
        e(
            "sensor",
            "balancing_cells",
            "Balancing cell numbers",
            "",
            "",
            false,
        ),
        e(
            "binary_sensor",
            "protection_active",
            "Protection active",
            "",
            "problem",
            false,
        ),
        e(
            "binary_sensor",
            "fault",
            "Hardware fault",
            "",
            "problem",
            false,
        ),
        e("binary_sensor", "full", "Full", "", "", false),
        e(
            "binary_sensor",
            "charging_allowed",
            "Charging allowed",
            "",
            "",
            false,
        ),
        e(
            "binary_sensor",
            "discharging_allowed",
            "Discharging allowed",
            "",
            "",
            false,
        ),
    ];
    out.extend((1..=16).map(|i| {
        e(
            "sensor",
            &format!("cell_{i}"),
            &format!("Cell {i}"),
            "V",
            "voltage",
            true,
        )
    }));
    out.extend((1..=4).map(|i| {
        e(
            "sensor",
            &format!("temp_{i}"),
            &format!("Cell temperature {i}"),
            "\u{b0}C",
            "temperature",
            true,
        )
    }));
    out
}

/// Every discovery message: (topic, payload).
pub fn discovery(cfg: &Config) -> Vec<(String, String)> {
    let slug = &cfg.slug;
    let device = json!({
        "identifiers": [format!("sok_reader_{slug}")],
        "name": cfg.name,
        "manufacturer": "SOK",
        "model": "SK48V100",
    });
    entities()
        .into_iter()
        .map(|e| {
            let mut p = json!({
                "name": e.name,
                "unique_id": format!("sok_reader_{slug}_{}", e.key),
                "state_topic": state_topic(slug),
                "value_template": format!("{{{{ value_json.{} | default('None') }}}}", e.key),
                "availability": [{"topic": BRIDGE}, {"topic": availability_topic(slug)}],
                "availability_mode": "all",
                "device": device,
            });
            if !e.unit.is_empty() {
                p["unit_of_measurement"] = json!(e.unit);
            }
            if !e.class.is_empty() {
                p["device_class"] = json!(e.class);
            }
            if e.measured {
                p["state_class"] = json!("measurement");
            }
            (
                format!("{PREFIX}/{}/sok_reader_{slug}/{}/config", e.platform, e.key),
                p.to_string(),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pace::{payload, tests as sample};

    #[test]
    fn every_entity_has_a_value_in_the_state() {
        let a = Analog::decode(&payload(sample::ANALOG).unwrap()).unwrap();
        let s = Status::decode(&payload(sample::STATUS).unwrap()).unwrap();
        let st = state(&a, &s);
        for e in entities() {
            assert!(st.get(&e.key).is_some_and(|v| !v.is_null()), "{}", e.key);
        }
        assert_eq!(st.as_object().unwrap().len(), entities().len());
        assert_eq!(st["cell_gap"], 33);
        assert_eq!(st["balancing_cells"], "No cell");
        // Home Assistant shows a state of "None" as unknown
        assert!(st.as_object().unwrap().values().all(|v| v != "None"));
        let mut calm = payload(sample::STATUS).unwrap();
        calm[29] = 0;
        let calm = Status::decode(&calm).unwrap();
        assert_eq!(state(&a, &calm)["protection"], "OK");
        assert_eq!(st["protection"], "Cell voltage too high");
        assert_eq!(
            (&st["charging_allowed"], &st["full"]),
            (&json!("OFF"), &json!("ON"))
        );
    }

    #[test]
    fn discovery_is_valid_unique_and_read_only() {
        let cfg = Config::parse(r#"{"port": "/dev/x"}"#).unwrap();
        let all = discovery(&cfg);
        let mut topics: Vec<_> = all.iter().map(|m| &m.0).collect();
        topics.sort();
        topics.dedup();
        assert_eq!(topics.len(), all.len());
        for (_, p) in &all {
            let v: Value = serde_json::from_str(p).unwrap();
            assert!(v.get("command_topic").is_none());
        }
    }
}
