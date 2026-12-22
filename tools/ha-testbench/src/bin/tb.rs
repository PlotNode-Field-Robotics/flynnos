//! The testbench checker. One binary, one subcommand per phase; each prints
//! PASS/FAIL lines and appends rows to $TB_ROWS for the job summary.
//!
//!   tb bootstrap          onboard Home Assistant, add the MQTT integration
//!   tb eg4 ro|rw          assertions on the EG4 entities (writes off / on)
//!   tb eero               assertions on the eero entities and topology topic
//!   tb tentacle DEVICE    the Tentacle app (FT-821 H4): waits for the fakes' logs
//!                         in TB_DIR, then asserts on them
//!   tb canary ROOT...     the token ($TB_SUPERVISOR_TOKEN) is in no file under ROOT
//!   tb summary ROWS       markdown for the job summary; exit 1 on any failure
//!
//! Environment: HA_URL (default http://127.0.0.1:8123), TB_DIR (fake logs, auth
//! file), TB_ROWS, MQTT_HOST/MQTT_PORT/MQTT_USER/MQTT_PASS, HA_TEST_PASSWORD.

use ha_testbench::ha::Ha;
use ha_testbench::report::{Report, summary};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

fn env(k: &str) -> String {
    std::env::var(k).unwrap_or_default()
}

fn dir() -> String {
    let d = env("TB_DIR");
    if d.is_empty() { ".".into() } else { d }
}

fn ha_client() -> Result<Ha, String> {
    let url = std::env::var("HA_URL").unwrap_or_else(|_| "http://127.0.0.1:8123".into());
    Ha::from_file(&url, &format!("{}/ha-auth.json", dir()))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rows = std::env::var("TB_ROWS").ok();
    let mut rep = Report::new(rows);
    let r = match args.first().map(String::as_str) {
        Some("bootstrap") => bootstrap(&mut rep),
        Some("eg4") => eg4(&mut rep, args.get(1).map(String::as_str) == Some("rw")),
        Some("eero") => eero(&mut rep),
        Some("ecoflow") => ecoflow(&mut rep),
        Some("tentacle") => tentacle(&mut rep, args.get(1).map_or("", String::as_str)),
        Some("canary") => canary(&mut rep, &args[1..]),
        Some("summary") => {
            let t = std::fs::read_to_string(args.get(1).map(String::as_str).unwrap_or(""))
                .unwrap_or_default();
            let (md, ok) = summary(&t);
            print!("{md}");
            std::process::exit(if ok { 0 } else { 1 });
        }
        _ => Err(
            "usage: tb bootstrap | eg4 ro|rw | eero | ecoflow | tentacle DEVICE | canary ROOT... | summary ROWS"
                .into(),
        ),
    };
    if let Err(e) = r {
        rep.check("harness", "the phase ran to the end", false, e);
    }
    println!("{} assertions, {} failed", rep.total, rep.failed);
    std::process::exit(if rep.failed == 0 { 0 } else { 1 });
}

// ---------------------------------------------------------------- tentacle

fn docker_logs(name: &str) -> String {
    std::process::Command::new("docker")
        .args(["logs", name])
        .output()
        .map(|o| {
            let mut s = String::from_utf8_lossy(&o.stdout).into_owned();
            s.push_str(&String::from_utf8_lossy(&o.stderr));
            s
        })
        .unwrap_or_default()
}

fn tentacle(rep: &mut Report, device: &str) -> Result<(), String> {
    use ha_testbench::tentacle as t;
    if device.is_empty() {
        return Err("tb tentacle DEVICE".into());
    }
    let d = std::path::PathBuf::from(dir());
    let (sup, kora) = (d.join("fake-supervisor.jsonl"), d.join("fake-kora.jsonl"));
    let start = Instant::now();
    let limit = Duration::from_secs(300);
    loop {
        let done = t::complete(&t::jsonl(&sup), &t::taken(&t::jsonl(&kora)));
        if done || start.elapsed() > limit {
            println!(
                "{} after {}s",
                if done {
                    "everything arrived"
                } else {
                    "gave up waiting"
                },
                start.elapsed().as_secs()
            );
            break;
        }
        std::thread::sleep(Duration::from_secs(3));
    }
    t::assert_run(
        rep,
        device,
        &docker_logs("tentacle"),
        &t::jsonl(&sup),
        &t::jsonl(&kora),
    );
    Ok(())
}

fn canary(rep: &mut Report, roots: &[String]) -> Result<(), String> {
    let token = env("TB_SUPERVISOR_TOKEN");
    if token.len() < 16 || roots.is_empty() {
        return Err("tb canary ROOT... with $TB_SUPERVISOR_TOKEN (16+ characters)".into());
    }
    let roots: Vec<std::path::PathBuf> = roots.iter().map(Into::into).collect();
    let (hits, n) = ha_testbench::tentacle::canary_hits(&roots, token.as_bytes());
    rep.check(
        "tentacle app",
        "the token canary is in no output (container log, /data, spool, Kora, fakes)",
        hits.is_empty() && n > 0,
        format!(
            "{n} files scanned; holding it: {:?}",
            hits.iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
        ),
    );
    Ok(())
}

// ---------------------------------------------------------------- bootstrap

fn bootstrap(rep: &mut Report) -> Result<(), String> {
    let url = std::env::var("HA_URL").unwrap_or_else(|_| "http://127.0.0.1:8123".into());
    let mut ha = Ha::anonymous(&url);
    ha.wait_up(Duration::from_secs(300))?;
    rep.check(
        "bootstrap",
        "Home Assistant Core answers on its API",
        true,
        &url,
    );
    ha.onboard(&env("HA_TEST_PASSWORD"))?;
    ha.save(&format!("{}/ha-auth.json", dir()))?;
    rep.check(
        "bootstrap",
        "onboarding through the API gives an owner token",
        !ha.access.is_empty(),
        "owner created, tokens saved (mode 0600)",
    );
    let v = ha.json("GET", "/api/config", None)?;
    let ver = v["version"].as_str().unwrap_or("").to_string();
    rep.check(
        "bootstrap",
        "Home Assistant is the pinned release",
        ver.starts_with("2026.12."),
        format!("version {ver}"),
    );
    let port: u16 = env("MQTT_PORT").parse().unwrap_or(1883);
    let host = if env("MQTT_HOST").is_empty() {
        "127.0.0.1".to_string()
    } else {
        env("MQTT_HOST")
    };
    ha.add_mqtt(&host, port, &env("MQTT_USER"), &env("MQTT_PASS"))?;
    let end = Instant::now() + Duration::from_secs(60);
    let mut state = String::new();
    while Instant::now() < end {
        let e = ha.json("GET", "/api/config/config_entries/entry", None)?;
        state = e
            .as_array()
            .and_then(|a| a.iter().find(|x| x["domain"] == "mqtt"))
            .and_then(|x| x["state"].as_str())
            .unwrap_or("missing")
            .to_string();
        if state == "loaded" {
            break;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    rep.check(
        "bootstrap",
        "the MQTT integration is loaded against Mosquitto",
        state == "loaded",
        format!("state {state}"),
    );
    ha.save(&format!("{}/ha-auth.json", dir()))?;
    Ok(())
}

// ---------------------------------------------------------------------- eg4

fn log_lines(name: &str) -> Vec<String> {
    std::fs::read_to_string(format!("{}/{name}", dir()))
        .unwrap_or_default()
        .lines()
        .map(String::from)
        .collect()
}

fn num(v: &Value) -> Option<f64> {
    v["state"].as_str().and_then(|s| s.parse().ok())
}

struct Sensor {
    entity: &'static str,
    value: f64,
    unit: &'static str,
    device_class: Option<&'static str>,
}

const fn sn(entity: &'static str, value: f64, unit: &'static str, dc: &'static str) -> Sensor {
    Sensor {
        entity,
        value,
        unit,
        device_class: if dc.is_empty() { None } else { Some(dc) },
    }
}

fn eg4(rep: &mut Report, writes: bool) -> Result<(), String> {
    let mut ha = ha_client()?;
    let g = if writes {
        "eg4 (allow_writes on)"
    } else {
        "eg4 (allow_writes off)"
    };
    let a = [
        sn("sensor.eg4_1_battery_voltage", 53.8, "V", "voltage"),
        sn("sensor.eg4_1_battery_current", -12.5, "A", "current"),
        sn("sensor.eg4_1_battery_power", -673.0, "W", "power"),
        sn("sensor.eg4_1_pv_voltage", 145.0, "V", "voltage"),
        sn("sensor.eg4_1_pv_current", 8.0, "A", "current"),
        sn("sensor.eg4_1_pv_power", 1160.0, "W", "power"),
        sn("sensor.eg4_1_pv_charging_power", 1100.0, "W", "power"),
        sn("sensor.eg4_1_output_voltage", 120.0, "V", "voltage"),
        sn("sensor.eg4_1_output_current", 5.2, "A", "current"),
        sn("sensor.eg4_1_output_frequency", 60.0, "Hz", "frequency"),
        sn("sensor.eg4_1_output_power", 612.0, "W", "power"),
        sn(
            "sensor.eg4_1_output_apparent_power",
            640.0,
            "VA",
            "apparent_power",
        ),
        sn("sensor.eg4_1_load", 21.0, "%", ""),
        sn(
            "sensor.eg4_1_inverter_temperature",
            38.0,
            "\u{b0}C",
            "temperature",
        ),
        sn("sensor.eg4_1_mains_voltage", 0.0, "V", "voltage"),
        sn("sensor.eg4_2_battery_voltage", 52.9, "V", "voltage"),
        sn("sensor.eg4_2_battery_current", -9.4, "A", "current"),
        sn("sensor.eg4_2_pv_power", 0.0, "W", "power"),
        sn("sensor.eg4_2_output_power", 498.0, "W", "power"),
        sn("sensor.eg4_2_load", 17.0, "%", ""),
    ];
    for s in &a {
        let v = ha.wait_state(s.entity, Duration::from_secs(45));
        let name = format!("{} reads {} {}", s.entity, s.value, s.unit);
        match v {
            None => {
                rep.check(g, &name, false, "entity does not exist");
            }
            Some(v) => {
                let got = num(&v);
                let unit = v["attributes"]["unit_of_measurement"]
                    .as_str()
                    .unwrap_or("");
                let dc = v["attributes"]["device_class"].as_str();
                let ok = got.is_some_and(|x| (x - s.value).abs() < 1e-6)
                    && unit == s.unit
                    && dc == s.device_class;
                rep.check(
                    g,
                    &name,
                    ok,
                    format!(
                        "state {:?}, unit {unit:?}, device_class {dc:?} (want {:?})",
                        v["state"], s.device_class
                    ),
                );
            }
        }
    }
    // The measurements are state_class measurement (long-term statistics).
    if let Some(v) = ha.state("sensor.eg4_1_battery_voltage")? {
        rep.check(
            g,
            "live sensors have state_class measurement",
            v["attributes"]["state_class"] == "measurement",
            format!("{}", v["attributes"]["state_class"]),
        );
    }
    // Text and flag entities.
    let text = [
        ("sensor.eg4_1_working_mode", "Off-Grid"),
        ("sensor.eg4_1_warning", "Mains zero crossing lost"),
        ("binary_sensor.eg4_1_fault_active", "off"),
        ("binary_sensor.eg4_1_up", "on"),
        ("binary_sensor.eg4_2_up", "on"),
        (
            "sensor.eg4_1_output_priority",
            if writes { "" } else { "PV-Battery-Utility" },
        ),
    ];
    for (e, want) in text {
        if want.is_empty() {
            continue;
        }
        let v = ha.wait_state(e, Duration::from_secs(30));
        let got = v
            .as_ref()
            .and_then(|v| v["state"].as_str())
            .unwrap_or("(missing)")
            .to_string();
        rep.check(
            g,
            &format!("{e} is {want:?}"),
            got == want,
            format!("got {got:?}"),
        );
    }
    // Finding: the reader publishes the text "None" for no fault, and Home
    // Assistant reads a payload of "None" as no value, so the sensor shows
    // "unknown" rather than "None". Pinned here as it is today; if the reader
    // changes its wording this must change with it.
    if let Some(v) = ha.state("sensor.eg4_1_fault")? {
        let s = v["state"].as_str().unwrap_or("");
        rep.check(
            g,
            "sensor.eg4_1_fault shows no fault text (HA turns the payload None into unknown)",
            s == "unknown" || s == "None",
            format!("state {s:?}"),
        );
    }
    if let Some(v) = ha.state("binary_sensor.eg4_1_fault_active")? {
        rep.check(
            g,
            "fault flag has device_class problem",
            v["attributes"]["device_class"] == "problem",
            format!("{}", v["attributes"]["device_class"]),
        );
    }
    if let Some(v) = ha.state("binary_sensor.eg4_1_up")? {
        rep.check(
            g,
            "up flag has device_class connectivity",
            v["attributes"]["device_class"] == "connectivity",
            format!("{}", v["attributes"]["device_class"]),
        );
    }
    // Device registry.
    let dev = ha
        .template("{% set d = device_id('sensor.eg4_1_battery_voltage') %}{{ device_attr(d,'manufacturer') }}|{{ device_attr(d,'model') }}|{{ device_attr(d,'name') }}|{{ device_entities(d) | length }}")
        .unwrap_or_default();
    let p: Vec<&str> = dev.trim().split('|').collect();
    rep.check(
        g,
        "device registry: EG4 Electronics 3000EHV-48 named EG4 1 with many entities",
        p.len() == 4
            && p[0] == "EG4 Electronics"
            && p[1] == "3000EHV-48"
            && p[2] == "EG4 1"
            && p[3].parse::<u32>().unwrap_or(0) > 20,
        dev.trim(),
    );
    // Each inverter is its own device.
    let two = ha
        .template("{{ device_id('sensor.eg4_1_battery_voltage') != device_id('sensor.eg4_2_battery_voltage') }}")
        .unwrap_or_default();
    rep.check(
        g,
        "the two inverters are two devices",
        two.trim() == "True",
        two.trim(),
    );

    let eq_sensor = "sensor.eg4_1_equalization_time";
    let eq_number = "number.eg4_1_equalization_time";
    if !writes {
        let v = ha.wait_state(eq_sensor, Duration::from_secs(45));
        let ok = v.as_ref().and_then(num) == Some(30.0)
            && v.as_ref()
                .is_some_and(|v| v["attributes"]["unit_of_measurement"] == "min");
        let mut detail = format!("{:?}", v.as_ref().map(|v| v["state"].clone()));
        if !ok {
            let all = ha.states().unwrap_or_default();
            let ids: Vec<String> = all
                .iter()
                .filter_map(|s| s["entity_id"].as_str())
                .filter(|e| e.contains("eg4_1_"))
                .map(|e| e.to_string())
                .collect();
            detail = format!(
                "{detail}; eg4_1 entities: {ids:?}; {} states in total",
                all.len()
            );
        }
        rep.check(
            g,
            "settings show as read-only diagnostic sensors (equalization time 30 min)",
            ok,
            detail,
        );
        rep.check(
            g,
            "no number/select/switch/button entity exists with writes off",
            ha.state(eq_number)?.is_none() && ha.state("switch.eg4_1_remote_switch")?.is_none(),
            "checked number.eg4_1_equalization_time, switch.eg4_1_remote_switch",
        );
        // Ask for a write anyway, straight on the command topic.
        let before = log_lines("fake-eg4.log")
            .iter()
            .filter(|l| l.contains(" W"))
            .count();
        ha.service(
            "mqtt",
            "publish",
            &json!({"topic": "eg4_reader/eg4_1/set/eq_time", "payload": "600"}),
        )?;
        ha.service(
            "mqtt",
            "publish",
            &json!({"topic": "eg4_reader/eg4_1/set/remote_switch", "payload": "OFF"}),
        )?;
        std::thread::sleep(Duration::from_secs(6));
        let lines = log_lines("fake-eg4.log");
        let writes_seen: Vec<&String> = lines
            .iter()
            .filter(|l| l.contains(" W") || l.contains(" X"))
            .collect();
        rep.check(
            g,
            "a write command is refused: no write frame reached the inverter",
            writes_seen.is_empty() && before == 0,
            format!("{} write frames in the fake's log", writes_seen.len()),
        );
        let reads = lines.iter().filter(|l| l.contains(" R03 200 35")).count();
        rep.check(
            g,
            "the reader did read the live block (R03 200 35)",
            reads > 2,
            format!("{reads} reads"),
        );
        let v = ha.state(eq_sensor)?;
        rep.check(
            g,
            "equalization time is still 30 after the refused write",
            v.as_ref().and_then(num) == Some(30.0),
            format!("{:?}", v.map(|v| v["state"].clone())),
        );
        let only_reads = lines.iter().all(|l| {
            l.split_whitespace()
                .nth(1)
                .is_some_and(|f| f == "R03" || f == "R04")
        });
        rep.check(
            g,
            "only read frames (03/04) were ever sent",
            only_reads,
            format!("{} frames", lines.len()),
        );
    } else {
        let v = ha.wait_state(eq_number, Duration::from_secs(30));
        let at = v.as_ref().map(|v| &v["attributes"]);
        let ok = at.is_some_and(|a| {
            a["min"].as_f64() == Some(5.0)
                && a["max"].as_f64() == Some(900.0)
                && a["step"].as_f64() == Some(5.0)
                && a["unit_of_measurement"] == "min"
        });
        let mut detail = format!("{:?}", at);
        if !ok {
            let all = ha.states().unwrap_or_default();
            let ids: Vec<String> = all
                .iter()
                .filter_map(|s| s["entity_id"].as_str())
                .filter(|e| e.contains("eg4_1_") && !e.starts_with("sensor.eg4_1_cfg"))
                .filter(|e| {
                    e.contains("equal") || e.starts_with("number.") || e.starts_with("select.")
                })
                .map(|e| e.to_string())
                .collect();
            detail = format!(
                "{detail}; number/select/equal entities: {ids:?}; {} states",
                all.len()
            );
        }
        rep.check(
            g,
            "equalization time is a number entity (min 5, max 900, step 5, min)",
            ok,
            detail,
        );
        rep.check(
            g,
            "the read-only sensor twin is gone",
            ha.state(eq_sensor)?.is_none()
                || matches!(
                    ha.state(eq_sensor)?
                        .map(|v| v["state"].as_str().unwrap_or("").to_string())
                        .as_deref(),
                    Some("unavailable")
                ),
            "sensor.eg4_1_equalization_time removed or unavailable",
        );
        rep.check(
            g,
            "remote switch (420) is not a switch without allow_power_control",
            ha.state("switch.eg4_1_remote_switch")?.is_none(),
            "no switch.eg4_1_remote_switch",
        );
        let n_before = log_lines("fake-eg4.log").len();
        ha.service(
            "number",
            "set_value",
            &json!({"entity_id": eq_number, "value": 600}),
        )?;
        let end = Instant::now() + Duration::from_secs(20);
        let mut state = None;
        while Instant::now() < end {
            let s = ha.state(eq_number)?.and_then(|v| num(&v));
            if s == Some(600.0) {
                state = s;
                break;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        let lines = log_lines("fake-eg4.log");
        let new: Vec<&String> = lines.iter().skip(n_before).collect();
        let w = new.iter().position(|l| l.trim() == "a W06 335 600");
        rep.check(
            g,
            "set_value 600 reached the inverter as one FC06 frame on register 335",
            w.is_some(),
            format!("{} new frames", new.len()),
        );
        let rb = w.is_some_and(|i| {
            new.iter().skip(i + 1).any(|l| {
                let f: Vec<&str> = l.split_whitespace().collect();
                f.len() == 4
                    && f[1] == "R03"
                    && f[2]
                        .parse::<u32>()
                        .is_ok_and(|s| s <= 335 && s + f[3].parse::<u32>().unwrap_or(0) > 335)
            })
        });
        rep.check(
            g,
            "the reader read register 335 back after writing",
            rb,
            "an R03 covering 335 follows the write",
        );
        rep.check(
            g,
            "Home Assistant shows 600 after the read-back",
            state == Some(600.0),
            format!("{state:?}"),
        );
        // A value off the 5-minute grid is refused by the reader.
        let m = log_lines("fake-eg4.log").len();
        ha.service(
            "mqtt",
            "publish",
            &json!({"topic": "eg4_reader/eg4_1/set/eq_time", "payload": "7"}),
        )?;
        ha.service(
            "mqtt",
            "publish",
            &json!({"topic": "eg4_reader/eg4_1/set/remote_switch", "payload": "OFF"}),
        )?;
        std::thread::sleep(Duration::from_secs(5));
        let lines = log_lines("fake-eg4.log");
        let bad = lines
            .iter()
            .skip(m)
            .filter(|l| l.contains(" W") || l.contains(" X"))
            .count();
        rep.check(
            g,
            "an off-grid value (7) and a power-off (420) are refused: no new write frame",
            bad == 0,
            format!("{bad} write frames"),
        );
        let v = ha.state(eq_number)?;
        rep.check(
            g,
            "equalization time is still 600",
            v.as_ref().and_then(num) == Some(600.0),
            format!("{:?}", v.map(|v| v["state"].clone())),
        );
    }
    Ok(())
}

// ------------------------------------------------------------------ ecoflow

/// True when the fake unit recorded at least one request and every one is the
/// plain read request. An empty or missing record proves nothing.
fn only_read_requests(rec: &str) -> bool {
    !rec.is_empty()
        && rec
            .lines()
            .all(|l| l.starts_with("control dst=5 set=32 id=72 data= "))
}

/// The EcoFlow reader (writes off) against `ecoflow-fake`, which replays
/// synthetic frames. Values come from the fixture file, so this checks shape
/// (entities, units, device classes, ranges), not exact numbers.
fn ecoflow(rep: &mut Report) -> Result<(), String> {
    let mut ha = ha_client()?;
    let g = "ecoflow";
    let live = |ha: &mut Ha, e: &str| ha.wait_state(e, Duration::from_secs(60));
    for (e, unit, dc) in [
        ("sensor.ecoflow_delta_pro_battery_level", "%", "battery"),
        ("sensor.ecoflow_delta_pro_total_input_power", "W", "power"),
        ("sensor.ecoflow_delta_pro_total_output_power", "W", "power"),
        ("sensor.ecoflow_delta_pro_battery_power", "W", "power"),
        ("sensor.ecoflow_delta_pro_ac_output_power", "W", "power"),
    ] {
        let v = live(&mut ha, e);
        let n = v.as_ref().and_then(num);
        let a = v.as_ref().map(|v| &v["attributes"]);
        let ok = n.is_some()
            && a.is_some_and(|a| a["unit_of_measurement"] == unit && a["device_class"] == dc)
            && (unit != "%" || n.is_some_and(|x| (0.0..=100.0).contains(&x)));
        rep.check(
            g,
            &format!("{e} has a number, unit {unit}, class {dc}"),
            ok,
            format!("state {:?}, attributes {:?}", n, a),
        );
    }
    let all = ha.states().unwrap_or_default();
    let ids: Vec<&str> = all
        .iter()
        .filter_map(|s| s["entity_id"].as_str())
        .filter(|e| e.contains("ecoflow_delta_pro"))
        .collect();
    rep.check(
        g,
        "the reader published many entities for one device",
        ids.len() >= 10,
        format!("{} entities", ids.len()),
    );
    let writable: Vec<&&str> = ids
        .iter()
        .filter(|e| {
            ["number.", "switch.", "select.", "button."]
                .iter()
                .any(|p| e.starts_with(p))
        })
        .collect();
    rep.check(
        g,
        "no number/switch/select/button entity exists with writes off",
        writable.is_empty(),
        format!("{writable:?}"),
    );
    let dev = ha
        .template("{{ device_attr(device_id('sensor.ecoflow_delta_pro_battery_level'), 'name') }}")
        .unwrap_or_default();
    rep.check(
        g,
        "the device is named EcoFlow DELTA Pro",
        dev.trim() == "EcoFlow DELTA Pro",
        dev.trim(),
    );
    let rec = std::fs::read_to_string(format!(
        "{}/fake-ecoflow.rec",
        std::env::var("TB_DIR").unwrap_or_default()
    ))
    .unwrap_or_default();
    rep.check(
        g,
        "only the one plain read request (5/32/72, no data) ever reached the unit",
        only_read_requests(&rec),
        format!(
            "{} recorded requests: {:?}",
            rec.lines().count(),
            rec.lines().next()
        ),
    );
    Ok(())
}

// --------------------------------------------------------------------- eero

fn eero(rep: &mut Report) -> Result<(), String> {
    let mut ha = ha_client()?;
    let g = "eero";
    let st = |ha: &mut Ha, e: &str| ha.wait_state(e, Duration::from_secs(60));
    let want = |rep: &mut Report,
                ha: &mut Ha,
                e: &str,
                val: &str,
                unit: Option<&str>,
                dc: Option<&str>| {
        let v = st(ha, e);
        let (s, u, d) = match &v {
            Some(v) => (
                v["state"].as_str().unwrap_or("").to_string(),
                v["attributes"]["unit_of_measurement"]
                    .as_str()
                    .map(String::from),
                v["attributes"]["device_class"].as_str().map(String::from),
            ),
            None => ("(missing)".into(), None, None),
        };
        let same = s == val
            || (s
                .parse::<f64>()
                .ok()
                .zip(val.parse::<f64>().ok())
                .is_some_and(|(a, b)| (a - b).abs() < 1e-6));
        rep.check(
            g,
            &format!("{e} is {val}"),
            same && u.as_deref() == unit && d.as_deref() == dc,
            format!("state {s:?}, unit {u:?}, device_class {d:?}"),
        );
    };
    want(
        rep,
        &mut ha,
        "sensor.eero_network_wan_status",
        "connected",
        None,
        None,
    );
    want(
        rep,
        &mut ha,
        "binary_sensor.eero_network_wan_up",
        "on",
        None,
        Some("connectivity"),
    );
    want(
        rep,
        &mut ha,
        "sensor.eero_network_mesh_status",
        "connected",
        None,
        None,
    );
    want(rep, &mut ha, "sensor.eero_network_clients", "4", None, None);
    want(
        rep,
        &mut ha,
        "sensor.eero_network_speed_test_download",
        "910",
        Some("Mbit/s"),
        Some("data_rate"),
    );
    want(
        rep,
        &mut ha,
        "sensor.eero_network_speed_test_upload",
        "38.4",
        Some("Mbit/s"),
        Some("data_rate"),
    );
    want(
        rep,
        &mut ha,
        "sensor.eero_hall_test_status",
        "green",
        None,
        None,
    );
    want(
        rep,
        &mut ha,
        "sensor.eero_hall_test_backhaul",
        "wired",
        None,
        None,
    );
    want(
        rep,
        &mut ha,
        "sensor.eero_hall_test_mesh_quality",
        "5",
        Some("bars"),
        None,
    );
    want(
        rep,
        &mut ha,
        "sensor.eero_hall_test_clients",
        "3",
        None,
        None,
    );
    want(
        rep,
        &mut ha,
        "sensor.eero_shed_test_backhaul",
        "wireless",
        None,
        None,
    );
    want(
        rep,
        &mut ha,
        "sensor.eero_shed_test_mesh_quality",
        "3",
        Some("bars"),
        None,
    );
    want(
        rep,
        &mut ha,
        "sensor.eero_shed_test_firmware",
        "v9.9.9-1",
        None,
        None,
    );
    want(
        rep,
        &mut ha,
        "sensor.eero_office_test_backhaul",
        "wired",
        None,
        None,
    );

    // Devices: three nodes under the network device.
    let t = ha
        .template("{% set n = device_id('sensor.eero_shed_test_status') %}{{ device_attr(n,'name') }}|{{ device_attr(n,'model') }}|{{ device_attr(n,'manufacturer') }}|{{ device_attr(n,'sw_version') }}|{{ device_attr(n,'via_device_id') == device_id('sensor.eero_network_wan_status') }}")
        .unwrap_or_default();
    rep.check(
        g,
        "node device: eero Shed Test, eero Test 6, firmware, sits under the network device",
        t.trim() == "eero Shed Test|eero Test 6|eero|v9.9.9-1|True",
        t.trim(),
    );
    let nodes = ha
        .template("{{ ['sensor.eero_hall_test_status','sensor.eero_shed_test_status','sensor.eero_office_test_status'] | map('device_id') | unique | list | length }}")
        .unwrap_or_default();
    rep.check(g, "three node devices", nodes.trim() == "3", nodes.trim());

    // Device trackers: one per known client with a valid MAC (the bad one is skipped).
    let all = ha.states()?;
    let trackers: Vec<&Value> = all
        .iter()
        .filter(|s| {
            s["entity_id"]
                .as_str()
                .is_some_and(|e| e.starts_with("device_tracker."))
        })
        .collect();
    rep.check(
        g,
        "five device_trackers (the entry with a bad MAC is skipped)",
        trackers.len() == 5,
        format!("{} found", trackers.len()),
    );
    for (e, s) in [
        ("device_tracker.test_laptop", "home"),
        ("device_tracker.test_cam", "home"),
        ("device_tracker.test_desktop", "home"),
        ("device_tracker.test_plug", "home"),
        ("device_tracker.test_phone", "not_home"),
    ] {
        let v = st(&mut ha, e);
        let got = v
            .as_ref()
            .and_then(|v| v["state"].as_str())
            .unwrap_or("(missing)")
            .to_string();
        let src = v
            .as_ref()
            .map(|v| v["attributes"]["source_type"].clone())
            .unwrap_or(Value::Null);
        rep.check(
            g,
            &format!("{e} is {s}"),
            got == s && src == "router",
            format!("state {got:?}, source_type {src}"),
        );
    }
    if let Some(v) = ha.state("device_tracker.test_laptop")? {
        let a = &v["attributes"];
        rep.check(
            g,
            "tracker attributes: node Hall Test, 5 GHz, -52 dBm, wifi",
            a["node"] == "Hall Test"
                && a["band"] == "5 GHz"
                && a["signal_dbm"] == -52
                && a["connection_type"] == "wireless",
            format!("{a}"),
        );
    }
    // The topology sensor and the retained topic.
    let v = st(&mut ha, "sensor.eero_network_topology");
    let a = v
        .as_ref()
        .map(|v| v["attributes"].clone())
        .unwrap_or(Value::Null);
    rep.check(
        g,
        "topology sensor: state 4 clients, 3 nodes in its attributes",
        v.as_ref().and_then(num) == Some(4.0)
            && a["nodes"].as_array().is_some_and(|n| n.len() == 3),
        format!("state {:?}", v.map(|v| v["state"].clone())),
    );
    let topic = read_retained("flynnos/network/topology")?;
    let j: Value = serde_json::from_str(&topic).unwrap_or(Value::Null);
    let n_nodes = j["nodes"].as_array().map_or(0, Vec::len);
    let n_clients = j["clients"].as_array().map_or(0, Vec::len);
    let internet = j["edges"]
        .as_array()
        .is_some_and(|e| e.iter().any(|x| x["to"] == "internet"));
    rep.check(g, "topology topic flynnos/network/topology: 3 nodes, 4 connected clients, a gateway-to-internet edge", n_nodes == 3 && n_clients == 4 && internet, format!("{n_nodes} nodes, {n_clients} clients, {} bytes", topic.len()));
    let inferred = j["edges"]
        .as_array()
        .map_or(0, |e| e.iter().filter(|x| x["inferred"] == true).count());
    rep.check(
        g,
        "satellite nodes are drawn to the gateway as inferred edges (eero gives no parent)",
        inferred == 2,
        format!("{inferred} inferred"),
    );
    // Privacy: the node serials never leave the reader.
    let leaked = topic.contains("SYNTH05") || all.iter().any(|s| s.to_string().contains("SYNTH05"));
    rep.check(
        g,
        "node serial numbers are not published anywhere",
        !leaked,
        "searched the topology topic and every HA state",
    );
    // Read-only: only GETs, with the session cookie, and no refresh or login.
    let lines = log_lines("fake-eero.log");
    let mut paths: Vec<String> = lines
        .iter()
        .map(|l| l.split_whitespace().take(2).collect::<Vec<_>>().join(" "))
        .collect();
    paths.sort();
    paths.dedup();
    rep.check(
        g,
        "eero-reader made only authenticated GETs: account, network, devices",
        lines
            .iter()
            .all(|l| l.starts_with("GET ") && l.ends_with(" 200"))
            && paths
                == [
                    "GET /2.2/account",
                    "GET /2.2/networks/1001",
                    "GET /2.2/networks/1001/devices",
                ],
        format!("{} requests: {}", lines.len(), paths.join(", ")),
    );
    let rs = st(&mut ha, "sensor.eero_reader_reader_status")
        .or_else(|| st(&mut ha, "sensor.flynnos_eero_reader_reader_status"));
    rep.check(
        g,
        "reader status sensor says ok",
        rs.as_ref().and_then(|v| v["state"].as_str()) == Some("ok"),
        format!("{:?}", rs.map(|v| v["state"].clone())),
    );
    Ok(())
}

/// The retained message on `topic`, read straight from Mosquitto.
fn read_retained(topic: &str) -> Result<String, String> {
    use rumqttc::{Client, Event, MqttOptions, Packet, QoS};
    let host = if env("MQTT_HOST").is_empty() {
        "127.0.0.1".to_string()
    } else {
        env("MQTT_HOST")
    };
    let port: u16 = env("MQTT_PORT").parse().unwrap_or(1883);
    let mut o = MqttOptions::new("tb-checker", host, port);
    o.set_credentials(env("MQTT_USER"), env("MQTT_PASS"));
    o.set_max_packet_size(2_000_000, 2_000_000);
    let (c, mut conn) = Client::new(o, 10);
    c.subscribe(topic, QoS::AtLeastOnce)
        .map_err(|e| e.to_string())?;
    let end = Instant::now() + Duration::from_secs(20);
    for ev in conn.iter() {
        match ev {
            Ok(Event::Incoming(Packet::Publish(p))) if p.topic == topic => {
                return Ok(String::from_utf8_lossy(&p.payload).into_owned());
            }
            Err(e) => return Err(format!("mqtt: {e}")),
            _ => {}
        }
        if Instant::now() > end {
            break;
        }
    }
    Err(format!("no retained message on {topic}"))
}

#[cfg(test)]
mod tests {
    use super::only_read_requests;

    #[test]
    fn an_empty_or_written_to_record_fails() {
        let read = "control dst=5 set=32 id=72 data= known=false\n";
        assert!(only_read_requests(read));
        assert!(!only_read_requests(""));
        let write = "control dst=5 set=32 id=73 data=01 known=true\n";
        assert!(!only_read_requests(&format!("{read}{write}")));
    }
}
