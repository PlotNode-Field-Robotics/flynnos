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
    assert_eq!(j["updates"], json!({"pending": 7}));
    assert_eq!(j["top_processes"]["total"], 143);
    assert_eq!(j["top_processes"]["by_cpu"][0]["name"], "flynnos-mcp");
    assert_eq!(j["top_processes"]["by_mem"][0]["rss_bytes"], 180u64 << 20);
    assert_eq!(
        j["service_limits"]["tasks"],
        json!({"current": 39, "max": 256, "pct": 15.2})
    );
    assert_eq!(j["service_limits"]["memory"]["high_bytes"], "max");
    assert_eq!(j["backup"]["date"], "2026-12-05");
    assert_eq!(j["backup"]["modified_ms"], T0 + 12_000 - 14 * 3_600_000);
    assert_eq!(j["knowledge"], json!({"built": false}));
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

#[test]
fn names_are_redacted_whatever_the_source() {
    let frame = Frame {
        cpu_pct: 5.0,
        mem_used_bytes: 1 << 30,
        temp_c: 50.0,
        throttle_raw: 0,
        failed_units: vec![
            "media-alice-USBSTICK.mount".into(),
            r"systemd-fsck@dev-disk-by\x2duuid-0000aaaa\x2d1111.service".into(),
            r"dev-disk-by\x2did-usb\x2dSampleVendor_Stick_SERIAL0000\x2d0:0.device".into(),
            "backup.service".into(),
        ],
    };
    let mut fake = FakeSource::new(vec![frame]);
    fake.net = vec![
        flynnos_net("enx0a1b2c3d4e5f", true),
        flynnos_net("wlx0a1b2c3d4e5f", false),
        flynnos_net("end0", true),
    ];
    let mut c = Collector::new(Box::new(fake), every_tick());
    c.tick(T0);
    let j = c.json(false);
    assert_eq!(
        j["net"],
        json!([
            {"name": "eth (usb)", "up": true},
            {"name": "wlan (usb)", "up": false},
            {"name": "end0", "up": true}
        ])
    );
    assert_eq!(
        j["failed_units"],
        json!({"count": 4, "names": ["*.mount", "systemd-fsck@.service", "*.device", "backup.service"]})
    );
    let text = j.to_string();
    for secret in ["0a1b2c3d4e5f", "alice", "USBSTICK", "SERIAL", "0000aaaa"] {
        assert!(!text.contains(secret), "{secret} leaked: {text}");
    }
}

fn flynnos_net(name: &str, up: bool) -> recognizer::model::NetIf {
    recognizer::model::NetIf {
        name: name.into(),
        up,
    }
}

#[test]
fn history_reports_its_sample_window() {
    let mut c = Collector::new(Box::new(FakeSource::arcade()), Schedule::default());
    for i in 0..5u64 {
        c.tick(T0 + i * 2_000);
    }
    let w = &c.json(true)["history"]["window"];
    assert_eq!(w["cpu_pct"]["every_ms"], 2_000);
    assert_eq!(w["cpu_pct"]["samples"], 4);
    assert_eq!(w["cpu_pct"]["span_ms"], 6_000);
    assert_eq!(w["cpu_pct"]["max_span_ms"], 2_000 * (HISTORY as u64 - 1));
    assert_eq!(w["memory_pct"]["every_ms"], 5_000);
    assert_eq!(w["temp_c"]["every_ms"], 5_000);
}

/// A source whose tick blocks until released, like a hung command.
struct Stuck(std::sync::mpsc::Receiver<()>, FakeSource);
impl recognizer::Source for Stuck {
    fn kind(&self) -> &'static str {
        "stuck"
    }
    fn begin(&mut self, now_ms: u64) {
        let _ = self.0.recv();
        self.1.begin(now_ms);
    }
    fn cpu_times(&mut self) -> Option<recognizer::model::CpuTimes> {
        self.1.cpu_times()
    }
    fn load(&mut self) -> Option<[f64; 3]> {
        self.1.load()
    }
    fn memory(&mut self) -> Option<recognizer::model::Memory> {
        self.1.memory()
    }
    fn disk(&mut self) -> Option<recognizer::model::Disk> {
        self.1.disk()
    }
    fn temp_c(&mut self) -> Option<f64> {
        self.1.temp_c()
    }
    fn power(&mut self) -> Option<recognizer::throttle::Throttle> {
        self.1.power()
    }
    fn uptime_s(&mut self) -> Option<u64> {
        self.1.uptime_s()
    }
    fn os(&mut self) -> Option<recognizer::model::OsInfo> {
        self.1.os()
    }
    fn net(&mut self) -> Option<Vec<recognizer::model::NetIf>> {
        self.1.net()
    }
    fn failed_units(&mut self) -> Option<Vec<String>> {
        self.1.failed_units()
    }
    fn clock_synced(&mut self) -> Option<bool> {
        self.1.clock_synced()
    }
}

#[test]
fn readers_never_wait_on_a_stuck_source() {
    let (tx, rx) = std::sync::mpsc::channel();
    let now = Arc::new(AtomicU64::new(T0));
    let n = now.clone();
    let sys = Arc::new(SystemStatus::new(
        Box::new(Stuck(rx, FakeSource::arcade())),
        Schedule::default(),
        Arc::new(move || n.load(Ordering::SeqCst)),
    ));
    // The first tick goes through; it is published.
    tx.send(()).unwrap();
    sys.refresh();
    assert_eq!(sys.json(false)["at_ms"], T0);
    // The next tick hangs in the source, holding the collector.
    now.store(T0 + 2_000, Ordering::SeqCst);
    let poller = {
        let sys = sys.clone();
        std::thread::spawn(move || sys.refresh())
    };
    std::thread::sleep(std::time::Duration::from_millis(100));
    let t = std::time::Instant::now();
    for _ in 0..10 {
        // The last published snapshot, at once.
        assert_eq!(sys.json(true)["at_ms"], T0);
        assert_eq!(sys.refresh_json(false)["at_ms"], T0);
        assert!(sys.try_refresh().is_empty());
    }
    assert!(t.elapsed() < std::time::Duration::from_secs(1));
    tx.send(()).unwrap();
    assert!(poller.join().unwrap().contains(&Metric::Cpu));
    assert_eq!(sys.json(false)["at_ms"], T0 + 2_000);
}

#[test]
fn limits_that_cannot_be_read_are_named_as_not_collected() {
    let mut source = FakeSource::arcade();
    source.limits = None;
    let mut c = Collector::new(Box::new(source), every_tick());
    c.tick(T0);
    let j = c.json(false);
    assert_eq!(j["service_limits"], serde_json::Value::Null);
    assert_eq!(j["not_collected"], json!(["service_limits"]));
}
