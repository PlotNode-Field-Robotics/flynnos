//! The fake ARCADE twin through the collector and the shared handle, end to
//! end, with an injected clock.

use recognizer::collector::{HISTORY, NOT_COLLECTED};
use recognizer::fake::Frame;
use recognizer::schedule::Schedule;
use recognizer::{Collector, FakeSource, Metric, SystemStatus};
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

const T0: u64 = 1_800_000_000_000;

fn every_tick() -> Schedule {
    Schedule::new(&Metric::ALL.map(|m| (m, 1000, 0)))
}

#[test]
fn arcade_twin_fills_the_panel() {
    let mut c = Collector::new(Box::new(FakeSource::arcade()), every_tick());
    let first = c.tick(T0);
    assert_eq!(first, Metric::ALL);
    // CPU needs two samples.
    assert_eq!(c.snapshot().cpu_pct, None);
    for i in 1..=12 {
        c.tick(T0 + i * 1000);
    }
    let j = c.json(true);
    assert_eq!(j["component"], "recognizer");
    assert_eq!(j["source"], "fake");
    assert_eq!(j["at_ms"], T0 + 12_000);
    // Frame 12 of 10 wraps to frame 2: 23 %.
    assert_eq!(j["cpu"]["pct"], 23.0);
    assert_eq!(j["memory"]["total_bytes"], 8u64 << 30);
    assert_eq!(j["memory"]["pct"], 41.5);
    assert_eq!(j["disk"]["pct"], 62.3);
    assert_eq!(j["temp"]["soc_c"], 57.0);
    assert_eq!(
        j["power"],
        json!({
            "ok": true,
            "raw": "0x50000",
            "now": {"under_voltage": false, "freq_capped": false, "throttled": false, "soft_temp_limit": false},
            "since_boot": {"under_voltage": true, "freq_capped": false, "throttled": true, "soft_temp_limit": false},
        })
    );
    assert_eq!(j["uptime_s"], 12 * 86_400 + 4 * 3_600 + 12);
    assert_eq!(j["os"]["arch"], "aarch64");
    assert_eq!(
        j["net"],
        json!([{"name": "eth0", "up": true}, {"name": "wlan0", "up": true}])
    );
    assert_eq!(j["failed_units"], json!({"count": 0, "names": []}));
    assert_eq!(j["clock"]["synced"], true);
    assert_eq!(j["not_collected"], json!(NOT_COLLECTED));
    assert_eq!(j["collected_ms"]["os"], T0 + 12_000);
    // 12 CPU samples (the first tick has no baseline), 13 memory samples.
    let h = &j["history"];
    assert_eq!(h["capacity"], HISTORY);
    assert_eq!(h["cpu_pct"].as_array().unwrap().len(), 12);
    assert_eq!(h["memory_pct"].as_array().unwrap().len(), 13);
    assert_eq!(h["cpu_pct"][0], 18.0);
    assert!(c.json(false).get("history").is_none());
}

#[test]
fn history_is_bounded() {
    let mut c = Collector::new(Box::new(FakeSource::arcade()), every_tick());
    for i in 0..(HISTORY as u64 * 3) {
        c.tick(T0 + i * 1000);
    }
    assert_eq!(c.cpu_history().len(), HISTORY);
    assert_eq!(c.mem_history().len(), HISTORY);
    assert_eq!(c.temp_history().len(), HISTORY);
}

#[test]
fn power_trouble_now_is_not_ok() {
    let frame = Frame {
        cpu_pct: 50.0,
        mem_used_bytes: 1 << 30,
        temp_c: 81.5,
        throttle_raw: 0x5_0005,
        failed_units: vec!["backup.service".into()],
    };
    let mut c = Collector::new(Box::new(FakeSource::new(vec![frame])), every_tick());
    c.tick(T0);
    let j = c.json(false);
    assert_eq!(j["power"]["ok"], false);
    assert_eq!(j["power"]["now"]["under_voltage"], true);
    assert_eq!(j["power"]["now"]["throttled"], true);
    assert_eq!(j["temp"]["soc_c"], 81.5);
    assert_eq!(
        j["failed_units"],
        json!({"count": 1, "names": ["backup.service"]})
    );
}

#[test]
fn shared_handle_follows_the_default_schedule() {
    let now = Arc::new(AtomicU64::new(T0));
    let n = now.clone();
    let sys = SystemStatus::new(
        Box::new(FakeSource::arcade()),
        Schedule::default(),
        Arc::new(move || n.load(Ordering::SeqCst)),
    );
    let j = sys.json(false);
    assert_eq!(j["at_ms"], serde_json::Value::Null, "nothing collected yet");
    assert_eq!(j["memory"], serde_json::Value::Null);
    assert_eq!(sys.refresh().len(), Metric::ALL.len());
    assert!(sys.refresh().is_empty(), "nothing due in the same ms");
    // T0 is a multiple of every interval: memory's phase is 1 s, CPU's 0.
    now.store(T0 + 1_000, Ordering::SeqCst);
    assert_eq!(sys.refresh(), [Metric::Memory]);
    now.store(T0 + 2_000, Ordering::SeqCst);
    assert_eq!(sys.refresh(), [Metric::Cpu]);
    let j = sys.refresh_json(true);
    assert!(j["cpu"]["pct"].is_number());
    assert_eq!(j["collected_ms"]["os"], T0);
    assert_eq!(j["collected_ms"]["cpu"], T0 + 2_000);
}
