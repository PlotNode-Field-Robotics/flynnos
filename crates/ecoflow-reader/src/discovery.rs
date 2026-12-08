//! Home Assistant MQTT discovery payloads and topic names. Pure: no I/O.
//!
//! Two kinds of HA device: the DELTA Pro itself (with the main battery's
//! sensors) and one per extra battery. Controls become switch, number and
//! select entities when `allow_writes` is on; when it is off they are shown as
//! read-only binary sensors and sensors, so the settings stay visible.

use crate::config::Config;
use crate::controls::{CONTROLS, Control, Kind, POWER_OFF, POWER_OFF_PRESS};
use crate::entities::{
    BINARIES, MAX_CELL_TEMPS, MAX_CELLS, PACK_SENSORS, SENSORS, Sensor, cell_key, cell_temp_key,
};
use serde_json::{Map, Value, json};

/// Birth/last-will topic of the whole add-on ("online" / "offline", retained).
pub const BRIDGE_STATUS: &str = "ecoflow_reader/status";

pub struct Topics {
    base: String,
}

impl Topics {
    pub fn new(slug: &str) -> Topics {
        Topics {
            base: format!("ecoflow_reader/{slug}"),
        }
    }
    pub fn state(&self) -> String {
        format!("{}/state", self.base)
    }
    pub fn availability(&self) -> String {
        format!("{}/availability", self.base)
    }
    /// ON/OFF: is the Wi-Fi link up. Unlike availability, it never goes unavailable.
    pub fn link(&self) -> String {
        format!("{}/link", self.base)
    }
    pub fn extra_state(&self, n: u8) -> String {
        format!("{}/extra{n}/state", self.base)
    }
    pub fn extra_availability(&self, n: u8) -> String {
        format!("{}/extra{n}/availability", self.base)
    }
    pub fn command(&self, key: &str) -> String {
        format!("{}/set/{key}", self.base)
    }
    pub fn command_filter(&self) -> String {
        format!("{}/set/+", self.base)
    }
    pub fn command_key<'a>(&self, topic: &'a str) -> Option<&'a str> {
        topic
            .strip_prefix(self.base.as_str())?
            .strip_prefix("/set/")
            .filter(|k| !k.is_empty() && !k.contains('/'))
    }
}

const PLATFORMS: [&str; 5] = ["sensor", "binary_sensor", "switch", "number", "select"];

fn tpl(key: &str) -> String {
    format!("{{{{ value_json.{key} | default('None') }}}}")
}

fn tpl_onoff(key: &str) -> String {
    format!(
        "{{% set v = value_json.{key} %}}{{% if v is none %}}None{{% else %}}{{{{ 'ON' if v else 'OFF' }}}}{{% endif %}}"
    )
}

struct Ctx<'a> {
    prefix: &'a str,
    /// Discovery node id, also the middle of the topic.
    node: String,
    uid: String,
    device: Value,
    availability: Value,
    state_topic: String,
}

impl Ctx<'_> {
    fn put(&self, platform: &str, key: &str, mut p: Map<String, Value>) -> (String, String) {
        p.insert("unique_id".into(), json!(format!("{}_{key}", self.uid)));
        p.insert("device".into(), self.device.clone());
        p.insert("availability".into(), self.availability.clone());
        p.insert("availability_mode".into(), json!("all"));
        (self.topic(platform, key), Value::Object(p).to_string())
    }

    fn topic(&self, platform: &str, key: &str) -> String {
        format!("{}/{platform}/{}/{key}/config", self.prefix, self.node)
    }

    /// Remove the entity from every platform except `keep`.
    fn clear_others(&self, keep: &str, key: &str, out: &mut Vec<(String, String)>) {
        for p in PLATFORMS {
            if p != keep {
                out.push((self.topic(p, key), String::new()));
            }
        }
    }
}

fn sensor_map(s: &Sensor, name: &str, ctx: &Ctx<'_>, key: &str) -> Map<String, Value> {
    let mut p = Map::new();
    p.insert("name".into(), json!(name));
    p.insert("state_topic".into(), json!(ctx.state_topic));
    p.insert("value_template".into(), json!(tpl(key)));
    if !s.unit.is_empty() {
        p.insert("unit_of_measurement".into(), json!(s.unit));
    }
    if !s.dc.is_empty() {
        p.insert("device_class".into(), json!(s.dc));
    }
    if !s.sc.is_empty() {
        p.insert("state_class".into(), json!(s.sc));
    }
    if s.diag {
        p.insert("entity_category".into(), json!("diagnostic"));
    }
    if s.hidden {
        p.insert("enabled_by_default".into(), json!(false));
    }
    if !s.icon.is_empty() {
        p.insert("icon".into(), json!(s.icon));
    }
    p
}

fn control_entity(
    c: &Control,
    ctx: &Ctx<'_>,
    topics: &Topics,
    writes: bool,
    out: &mut Vec<(String, String)>,
) {
    let mut p = Map::new();
    p.insert("name".into(), json!(c.name));
    p.insert("state_topic".into(), json!(ctx.state_topic));
    p.insert("icon".into(), json!(c.icon));
    let platform = if writes {
        p.insert("entity_category".into(), json!("config"));
        p.insert("command_topic".into(), json!(topics.command(c.key)));
        match c.kind {
            Kind::Switch => {
                p.insert("value_template".into(), json!(tpl_onoff(c.key)));
                p.insert("payload_on".into(), json!("ON"));
                p.insert("payload_off".into(), json!("OFF"));
                p.insert("state_on".into(), json!("ON"));
                p.insert("state_off".into(), json!("OFF"));
                "switch"
            }
            Kind::Number {
                min,
                max,
                step,
                unit,
            } => {
                p.insert("value_template".into(), json!(tpl(c.key)));
                p.insert("min".into(), json!(min));
                p.insert("max".into(), json!(max));
                p.insert("step".into(), json!(step));
                p.insert("mode".into(), json!("box"));
                p.insert("unit_of_measurement".into(), json!(unit));
                "number"
            }
            Kind::Select(o) => {
                p.insert("value_template".into(), json!(tpl(c.key)));
                p.insert(
                    "options".into(),
                    json!(o.iter().map(|(l, _)| *l).collect::<Vec<_>>()),
                );
                "select"
            }
        }
    } else {
        p.insert("entity_category".into(), json!("diagnostic"));
        match c.kind {
            Kind::Switch => {
                p.insert("value_template".into(), json!(tpl_onoff(c.key)));
                "binary_sensor"
            }
            Kind::Number { unit, .. } => {
                p.insert("value_template".into(), json!(tpl(c.key)));
                p.insert("unit_of_measurement".into(), json!(unit));
                "sensor"
            }
            Kind::Select(_) => {
                p.insert("value_template".into(), json!(tpl(c.key)));
                "sensor"
            }
        }
    };
    ctx.clear_others(platform, c.key, out);
    out.push(ctx.put(platform, c.key, p));
}

fn main_ctx<'a>(cfg: &Config, prefix: &'a str, topics: &Topics) -> Ctx<'a> {
    let id = format!("ecoflow_{}", cfg.slug);
    Ctx {
        prefix,
        node: id.clone(),
        uid: id.clone(),
        device: json!({
            "identifiers": [id],
            "name": cfg.name,
            "manufacturer": "EcoFlow",
            "model": "DELTA Pro",
        }),
        availability: json!([{"topic": topics.availability()}, {"topic": BRIDGE_STATUS}]),
        state_topic: topics.state(),
    }
}

/// All discovery messages for the main device.
pub fn main_messages(cfg: &Config, prefix: &str) -> Vec<(String, String)> {
    let topics = Topics::new(&cfg.slug);
    let ctx = main_ctx(cfg, prefix, &topics);
    let mut out = Vec::new();
    for s in SENSORS {
        ctx.clear_others("sensor", s.key, &mut out);
        out.push(ctx.put("sensor", s.key, sensor_map(s, s.name, &ctx, s.key)));
    }
    for b in BINARIES {
        let mut p = Map::new();
        p.insert("name".into(), json!(b.name));
        p.insert("state_topic".into(), json!(ctx.state_topic));
        p.insert("value_template".into(), json!(tpl_onoff(b.key)));
        p.insert("device_class".into(), json!(b.dc));
        if b.diag {
            p.insert("entity_category".into(), json!("diagnostic"));
        }
        ctx.clear_others("binary_sensor", b.key, &mut out);
        out.push(ctx.put("binary_sensor", b.key, p));
    }
    // Last write result, filled in by the program.
    let lw = Sensor {
        sc: "",
        diag: true,
        ..SENSORS[0]
    };
    let mut p = sensor_map(&lw, "Last write", &ctx, "last_write");
    for k in ["unit_of_measurement", "device_class"] {
        p.remove(k);
    }
    ctx.clear_others("sensor", "last_write", &mut out);
    out.push(ctx.put("sensor", "last_write", p));
    // Messages the add-on could not hand to the broker (should stay 0).
    let mut p = sensor_map(&lw, "MQTT drops", &ctx, "mqtt_drops");
    for k in ["unit_of_measurement", "device_class"] {
        p.remove(k);
    }
    p.insert("state_class".into(), json!("total_increasing"));
    ctx.clear_others("sensor", "mqtt_drops", &mut out);
    out.push(ctx.put("sensor", "mqtt_drops", p));
    out.extend(link_messages(cfg, prefix));
    for c in CONTROLS {
        control_entity(c, &ctx, &topics, cfg.allow_writes, &mut out);
    }
    power_off_entity(&ctx, &topics, cfg.allow_writes, &mut out);
    pack_entities(&ctx, "main_battery_", "Main battery ", 15, 4, &mut out);
    out
}

/// The Wi-Fi link binary sensor. It only depends on the add-on being up (not
/// on the unit), so it stays available and shows OFF when the unit is
/// unreachable; an automation can fail over to Bluetooth on it. Published at
/// start-up even before the unit has ever answered.
pub fn link_messages(cfg: &Config, prefix: &str) -> Vec<(String, String)> {
    let topics = Topics::new(&cfg.slug);
    let ctx = main_ctx(cfg, prefix, &topics);
    let mut out = Vec::new();
    let mut p = Map::new();
    p.insert("name".into(), json!("Wi-Fi link"));
    p.insert("state_topic".into(), json!(topics.link()));
    p.insert("device_class".into(), json!("connectivity"));
    p.insert("entity_category".into(), json!("diagnostic"));
    let mut link = ctx.put("binary_sensor", "wifi_link", p);
    let mut v: Value = serde_json::from_str(&link.1).unwrap_or(Value::Null);
    v["availability"] = json!([{"topic": BRIDGE_STATUS}]);
    if let Some(o) = v.as_object_mut() {
        o.remove("availability_mode");
    }
    link.1 = v.to_string();
    ctx.clear_others("binary_sensor", "wifi_link", &mut out);
    out.push(link);
    out
}

/// The power-off button exists only with `allow_writes` on. With it off, its
/// discovery topic is cleared so a button left from an earlier run disappears.
fn power_off_entity(ctx: &Ctx<'_>, topics: &Topics, writes: bool, out: &mut Vec<(String, String)>) {
    if !writes {
        out.push((ctx.topic("button", POWER_OFF), String::new()));
        return;
    }
    let mut p = Map::new();
    p.insert("name".into(), json!("Power off"));
    p.insert("command_topic".into(), json!(topics.command(POWER_OFF)));
    p.insert("payload_press".into(), json!(POWER_OFF_PRESS));
    p.insert("entity_category".into(), json!("config"));
    p.insert("icon".into(), json!("mdi:power"));
    out.push(ctx.put("button", POWER_OFF, p));
}

fn pack_entities(
    ctx: &Ctx<'_>,
    kp: &str,
    np: &str,
    cells: usize,
    temps: usize,
    out: &mut Vec<(String, String)>,
) {
    for s in PACK_SENSORS {
        let key = format!("{kp}{}", s.key);
        let name = format!("{np}{}", s.name);
        ctx.clear_others("sensor", &key, out);
        out.push(ctx.put("sensor", &key, sensor_map(s, &name, ctx, &key)));
    }
    let v = Sensor {
        hidden: true,
        diag: true,
        ..PACK_SENSORS[1]
    };
    for n in 1..=MAX_CELLS.min(cells) {
        let key = format!("{kp}{}", cell_key(n));
        let name = format!("{np}Cell {n} voltage");
        ctx.clear_others("sensor", &key, out);
        out.push(ctx.put("sensor", &key, sensor_map(&v, &name, ctx, &key)));
    }
    let t = Sensor {
        hidden: true,
        diag: true,
        ..PACK_SENSORS[6]
    };
    for n in 1..=MAX_CELL_TEMPS.min(temps) {
        let key = format!("{kp}{}", cell_temp_key(n));
        let name = format!("{np}Cell temperature {n}");
        ctx.clear_others("sensor", &key, out);
        out.push(ctx.put("sensor", &key, sensor_map(&t, &name, ctx, &key)));
    }
}

/// Discovery for extra battery `n` (1 or 2): its own HA device, linked to the main one.
pub fn extra_messages(
    cfg: &Config,
    prefix: &str,
    n: u8,
    cells: usize,
    temps: usize,
) -> Vec<(String, String)> {
    let topics = Topics::new(&cfg.slug);
    let main_id = format!("ecoflow_{}", cfg.slug);
    let id = format!("{main_id}_extra{n}");
    let label = if n == 1 {
        "Extra Battery".to_string()
    } else {
        format!("Extra Battery {n}")
    };
    let ctx = Ctx {
        prefix,
        node: id.clone(),
        uid: id.clone(),
        device: json!({
            "identifiers": [id],
            "name": format!("{} {label}", cfg.name),
            "manufacturer": "EcoFlow",
            "model": "DELTA Pro Extra Battery",
            "via_device": main_id,
        }),
        availability: json!([
            {"topic": topics.extra_availability(n)},
            {"topic": topics.availability()},
            {"topic": BRIDGE_STATUS}
        ]),
        state_topic: topics.extra_state(n),
    };
    let mut out = Vec::new();
    pack_entities(&ctx, "", "", cells, temps, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::{main_state, pack_state};
    use crate::snapshot::testutil::loaded;
    use std::collections::HashSet;

    fn cfg(writes: bool) -> Config {
        Config::parse(&format!(
            r#"{{"host": "unit.example", "allow_writes": {writes}}}"#
        ))
        .unwrap()
    }

    fn live(msgs: &[(String, String)]) -> Vec<(String, Value)> {
        msgs.iter()
            .filter(|(_, p)| !p.is_empty())
            .map(|(t, p)| (t.clone(), serde_json::from_str(p).unwrap()))
            .collect()
    }

    #[test]
    fn topics_roundtrip() {
        let t = Topics::new("x");
        assert_eq!(t.command_key(&t.command("ac_out")), Some("ac_out"));
        assert_eq!(t.command_key("ecoflow_reader/x/set/a/b"), None);
        assert_eq!(t.command_key("ecoflow_reader/y/set/a"), None);
        assert_eq!(t.command_filter(), "ecoflow_reader/x/set/+");
    }

    #[test]
    fn unique_ids_and_topics_and_valid_json() {
        for writes in [false, true] {
            let mut msgs = main_messages(&cfg(writes), "homeassistant");
            msgs.extend(extra_messages(&cfg(writes), "homeassistant", 1, 15, 4));
            let mut uids = HashSet::new();
            let mut topics = HashSet::new();
            for (t, p) in live(&msgs) {
                assert!(topics.insert(t.clone()), "duplicate topic {t}");
                assert!(
                    uids.insert(p["unique_id"].as_str().unwrap().to_string()),
                    "dup uid {t}"
                );
                if t.ends_with("/wifi_link/config") {
                    // only the add-on's own status: shows OFF, never unavailable,
                    // when the unit is away
                    assert_eq!(p["availability"], json!([{"topic": BRIDGE_STATUS}]));
                } else {
                    assert_eq!(p["availability_mode"], "all");
                }
            }
            let all: HashSet<_> = msgs.iter().map(|(t, _)| t).collect();
            assert_eq!(
                all.len(),
                msgs.len(),
                "a topic is used twice, empties included"
            );
        }
    }

    #[test]
    fn controls_follow_allow_writes() {
        let off = live(&main_messages(&cfg(false), "homeassistant"));
        assert!(off.iter().all(|(t, p)| !t.contains("/switch/")
            && !t.contains("/number/")
            && !t.contains("/select/")
            && p.get("command_topic").is_none()));
        let on = live(&main_messages(&cfg(true), "homeassistant"));
        let n = |plat: &str| {
            on.iter()
                .filter(|(t, _)| t.contains(&format!("/{plat}/")))
                .count()
        };
        assert_eq!(n("switch"), 8);
        assert_eq!(n("number"), 9);
        assert_eq!(n("select"), 5);
        for (t, p) in &on {
            if t.contains("/switch/") {
                assert!(
                    p["command_topic"]
                        .as_str()
                        .unwrap()
                        .starts_with("ecoflow_reader/ecoflow_delta_pro/set/")
                );
            }
            if t.contains("/select/") {
                assert!(p["options"].as_array().unwrap().len() >= 2);
            }
        }
        // the power-off button exists only with writes on
        let btn = "homeassistant/button/ecoflow_ecoflow_delta_pro/power_off/config";
        assert!(!off.iter().any(|(t, _)| t.contains("/button/")));
        assert!(
            main_messages(&cfg(false), "homeassistant")
                .iter()
                .any(|(t, p)| t == btn && p.is_empty()),
            "writes off clears any old button"
        );
        let b = &on.iter().find(|(t, _)| t == btn).expect("button").1;
        assert_eq!(
            b["command_topic"],
            "ecoflow_reader/ecoflow_delta_pro/set/power_off"
        );
        assert_eq!(b["payload_press"], "PRESS");
        assert_eq!(on.iter().filter(|(t, _)| t.contains("/button/")).count(), 1);
        // switching platforms removes the old entity
        let msgs = main_messages(&cfg(true), "homeassistant");
        assert!(
            msgs.iter().any(|(t, p)| t.contains("/binary_sensor/")
                && t.contains("/ac_out/")
                && p.is_empty())
        );
    }

    #[test]
    fn every_entity_reads_a_key_that_the_state_has() {
        let s = loaded();
        let main = main_state(&s);
        let mut msgs = main_messages(&cfg(true), "homeassistant");
        let extra = pack_state(s.packs[1].as_ref().unwrap());
        msgs.extend(extra_messages(&cfg(true), "homeassistant", 1, 15, 4));
        for (t, p) in live(&msgs) {
            let tpl = p["value_template"].as_str();
            let Some(tpl) = tpl else { continue };
            let key = tpl
                .split("value_json.")
                .nth(1)
                .unwrap()
                .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .next()
                .unwrap();
            let st = if t.contains("_extra1/") {
                &extra
            } else {
                &main
            };
            if key == "last_write" || key == "mqtt_drops" {
                continue;
            }
            assert!(st.contains_key(key), "{t}: state has no `{key}`");
        }
    }

    #[test]
    fn units_and_classes_make_energy_work() {
        let msgs = live(&main_messages(&cfg(false), "homeassistant"));
        let e = msgs
            .iter()
            .find(|(t, _)| t.ends_with("/energy_ac_out/config"))
            .unwrap();
        assert_eq!(e.1["device_class"], "energy");
        assert_eq!(e.1["state_class"], "total_increasing");
        assert_eq!(e.1["unit_of_measurement"], "Wh");
        let w = msgs
            .iter()
            .find(|(t, _)| t.ends_with("/ac_out_power/config"))
            .unwrap();
        assert_eq!(w.1["device_class"], "power");
        assert_eq!(w.1["state_class"], "measurement");
        let b = msgs
            .iter()
            .find(|(t, _)| t.ends_with("/battery_level/config"))
            .unwrap();
        assert_eq!(b.1["device_class"], "battery");
    }

    #[test]
    fn extra_battery_is_its_own_device_linked_to_the_main_one() {
        let msgs = live(&extra_messages(&cfg(true), "homeassistant", 1, 15, 4));
        let (_, p) = &msgs[0];
        assert_eq!(p["device"]["via_device"], "ecoflow_ecoflow_delta_pro");
        assert_eq!(
            p["device"]["identifiers"][0],
            "ecoflow_ecoflow_delta_pro_extra1"
        );
        assert!(p["availability"].as_array().unwrap().len() == 3);
        assert!(
            msgs.iter()
                .any(|(t, _)| t.ends_with("/cell_15_voltage/config"))
        );
        assert!(
            !msgs
                .iter()
                .any(|(t, _)| t.ends_with("/cell_16_voltage/config"))
        );
    }

    #[test]
    fn no_serial_or_address_in_any_payload() {
        let all: String = main_messages(&cfg(true), "homeassistant")
            .iter()
            .map(|(_, p)| p.clone())
            .collect();
        assert!(!all.contains("unit.example"));
    }
}
