//! FT-1374: Kora notices when something that should be running is not.
//! Synthetic data only.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use kora::batch::{self, Batch};
use kora::{DeviceDirectory, DeviceInfo, Kora, KoraConfig, Level};
use kora_core::Event;
use kora_core::expect::{ContainerState, Section, StateReport};
use kora_core::planned::Window;
use kora_core::reality::{UnitReport, units_digest};
use kora_core::wire::{Heartbeat, Severity, Source, WouldHave};
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{Value, json};

const T0: i64 = 1_800_000_000_000;
const MIN: i64 = 60_000;
const HOUR: i64 = 60 * MIN;

const MAP: &str = r#"
[node.web]
kind = "service"
match = ["unit=web.service"]
expect = "running"
why = "the test site"

[node.proxy]
kind = "service"
match = ["container=proxy"]
expect = "running"

[node.data]
kind = "mount"
match = ["mount=/mnt/data"]
expect = "running"

[node.old]
kind = "service"
match = ["unit=old.service"]
expect = "off"

[node.once]
kind = "service"
match = ["unit=once.service"]
expect = "running"

[node.gone]
kind = "service"
match = ["unit=typo.service"]
expect = "running"
"#;

struct Tmp(PathBuf);

impl Tmp {
    fn new(tag: &str) -> Tmp {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!(
            "kora-expected-{tag}-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(p.join("maps")).unwrap();
        std::fs::write(p.join("maps/DV-13.toml"), MAP).unwrap();
        Tmp(p)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Dir;

impl DeviceDirectory for Dir {
    fn device(&self, id: &str) -> Option<DeviceInfo> {
        (id == "DV-13").then(|| DeviceInfo {
            id: id.into(),
            name: "box".into(),
            ready: true,
        })
    }
}

type Lines = Arc<Mutex<Vec<String>>>;

fn open(dir: &Path, lines: &Lines, now: i64) -> Kora {
    let lines = lines.clone();
    let log: kora::Log = Arc::new(move |_: Level, m: &str| lines.lock().unwrap().push(m.into()));
    Kora::open(
        KoraConfig {
            enabled: true,
            batches_per_min: 100_000,
            events_per_min: 100_000,
            maps_dir: Some(dir.join("maps")),
            ..KoraConfig::default()
        },
        &dir.join("kora"),
        Arc::new(Dir),
        Arc::new(kora::store::utc_day),
        log,
        now,
    )
    .unwrap()
}

fn post(kora: &Kora, k: &Ed25519KeyPair, b: &Batch, now: i64) -> kora::Reply {
    let body = serde_json::to_vec(b).unwrap();
    let key = batch::hex(k.public_key().as_ref());
    kora.ingest(&key, &batch::sign(k, &body), &body, now)
}

fn enrol(kora: &Kora) -> Ed25519KeyPair {
    let rng = ring::rand::SystemRandom::new();
    let doc = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    let k = Ed25519KeyPair::from_pkcs8(doc.as_ref()).unwrap();
    let hello = batch_of("b-hello", vec![], vec![], T0);
    assert_eq!(post(kora, &k, &hello, T0).status, 403);
    let fp = batch::key_fingerprint(&k.public_key().as_ref().try_into().unwrap());
    kora.accept("DV-13", &fp[..8], T0).unwrap();
    k
}

fn batch_of(id: &str, events: Vec<Event>, hbs: Vec<Heartbeat>, now: i64) -> Batch {
    Batch {
        v: batch::BATCH_V,
        device: "DV-13".into(),
        batch_id: id.into(),
        sent_ms: now,
        events,
        heartbeats: hbs,
        would_haves: Vec::new(),
    }
}

fn hb(now: i64, uptime_s: u64, state: Option<StateReport>) -> Heartbeat {
    Heartbeat {
        v: kora_core::wire::HEARTBEAT_V,
        device: "DV-13".into(),
        time_ms: now,
        seq: u64::try_from((now - T0) / 1000).unwrap() + 1,
        tentacle_version: "0.3.59".into(),
        interval_ms: 60_000,
        uptime_s,
        spool_depth: 0,
        spool_dropped: 0,
        parked: 0,
        held: 0,
        collectors: BTreeMap::new(),
        units: None,
        state,
    }
}

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

fn installed(list: &[&str]) -> UnitReport {
    let set: BTreeSet<String> = names(list).into_iter().collect();
    UnitReport {
        digest: units_digest(&set),
        names: Some(set.into_iter().collect()),
    }
}

/// Everything the map expects running is running.
fn good() -> StateReport {
    StateReport {
        units: Some(Section {
            items: Some(names(&["web.service", "ssh.service"])),
        }),
        oneshot: names(&["once.service"]),
        mounts: Some(Section {
            items: Some(names(&["/", "/mnt/data"])),
        }),
        containers: Some(Section {
            items: Some(vec![container("proxy", "running")]),
        }),
        installed: Some(installed(&[
            "web.service",
            "ssh.service",
            "old.service",
            "once.service",
        ])),
    }
}

fn container(name: &str, state: &str) -> ContainerState {
    ContainerState {
        name: name.into(),
        state: state.into(),
        health: String::new(),
    }
}

/// `good()` with the web service stopped.
fn web_down() -> StateReport {
    let mut r = good();
    r.units = Some(Section {
        items: Some(names(&["ssh.service"])),
    });
    r
}

struct Box_ {
    tmp: Tmp,
    lines: Lines,
    kora: Kora,
    key: Ed25519KeyPair,
}

impl Box_ {
    fn new(tag: &str) -> Box_ {
        let tmp = Tmp::new(tag);
        let lines = Lines::default();
        let kora = open(tmp.path(), &lines, T0);
        let key = enrol(&kora);
        Box_ {
            tmp,
            lines,
            kora,
            key,
        }
    }

    fn send(&self, at: i64, uptime_s: u64, state: Option<StateReport>) {
        let b = batch_of(
            &format!("b-{at}"),
            vec![],
            vec![hb(at, uptime_s, state)],
            at,
        );
        let r = post(&self.kora, &self.key, &b, at);
        assert_eq!(r.status, 200, "{r:?}");
    }

    /// A report every two minutes from `from` to `to`, inclusive.
    fn run(&self, from: i64, to: i64, state: &StateReport) {
        let mut at = from;
        while at <= to {
            self.send(at, 100_000, Some(state.clone()));
            at += 2 * MIN;
        }
    }

    fn rows(&self) -> Vec<Value> {
        let q = kora::views::WouldHaveQuery {
            playbook: Some("expected_missing".into()),
            ..Default::default()
        };
        self.kora.would_haves_view(&q)["would_haves"]
            .as_array()
            .unwrap()
            .clone()
    }

    fn open_incidents(&self) -> Vec<String> {
        self.kora.with_real(|e| {
            e.incidents()
                .filter(|r| r.is_open() && r.fingerprint.contains("expected_missing"))
                .map(|r| r.title.clone())
                .collect()
        })
    }

    fn health(&self, at: i64) -> Value {
        self.kora.health_view(at)["devices"][0]["expected"].clone()
    }

    fn said(&self, what: &str) -> usize {
        self.lines
            .lock()
            .unwrap()
            .iter()
            .filter(|l| l.contains(what))
            .count()
    }
}

#[test]
fn a_stopped_service_is_one_record_after_ten_minutes_and_closes_when_back() {
    let b = Box_::new("stopped");
    b.run(T0, T0 + 4 * MIN, &good());
    assert!(b.rows().is_empty());
    let down = T0 + 6 * MIN;
    b.run(down, down + 8 * MIN, &web_down());
    assert!(b.rows().is_empty(), "not ten minutes yet");
    b.run(down + 10 * MIN, down + 30 * MIN, &web_down());
    let rows = b.rows();
    assert_eq!(rows.len(), 1, "{rows:?}");
    let text = rows[0].to_string();
    assert!(text.contains("web.service"), "{text}");
    assert!(text.contains("Kora changes nothing"), "{text}");
    assert!(!text.contains("restart_unit"), "{text}");
    assert_eq!(b.open_incidents().len(), 1);
    let h = b.health(down + 30 * MIN);
    assert_eq!(h["expected"], 5, "{h}");
    assert_eq!(h["off"], 1, "{h}");
    assert_eq!(h["missing"], 1, "{h}");
    assert_eq!(h["running"], 2, "{h}");
    assert_eq!(h["not_installed"], json!(["typo.service"]), "{h}");
    assert_eq!(h["one_shot_ignored"], json!(["once.service"]), "{h}");
    b.run(down + 32 * MIN, down + 34 * MIN, &good());
    assert!(b.open_incidents().is_empty());
    // said once, not at every report
    assert_eq!(b.said("typo.service is not installed"), 1);
    assert_eq!(b.said("once.service is a one-shot"), 1);
    // down again the same day: the same row, counted
    let again = down + 2 * HOUR;
    b.run(again, again + 12 * MIN, &web_down());
    let rows = b.rows();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["seen_count"], 2, "{rows:?}");
}

#[test]
fn an_update_or_a_recreated_container_is_not_reported() {
    let b = Box_::new("update");
    b.run(T0, T0 + 2 * MIN, &good());
    let mut recreating = web_down();
    recreating.containers = Some(Section {
        items: Some(vec![]),
    });
    b.run(T0 + 4 * MIN, T0 + 12 * MIN, &recreating);
    b.run(T0 + 14 * MIN, T0 + 40 * MIN, &good());
    assert!(b.rows().is_empty(), "{:?}", b.rows());
}

#[test]
fn a_stopped_container_and_a_lost_mount_are_each_one_record() {
    let b = Box_::new("others");
    let mut r = good();
    r.containers = Some(Section {
        items: Some(vec![container("proxy", "exited")]),
    });
    r.mounts = Some(Section {
        items: Some(names(&["/"])),
    });
    b.run(T0, T0 + 30 * MIN, &r);
    let rows = b.rows();
    assert_eq!(rows.len(), 2, "{rows:?}");
    let text = json!(rows).to_string();
    assert!(text.contains("container proxy"), "{text}");
    assert!(text.contains("mount /mnt/data"), "{text}");
}

#[test]
fn what_is_off_on_purpose_is_never_reported() {
    let b = Box_::new("off");
    b.run(T0, T0 + 30 * MIN, &good());
    let mut r = good();
    r.units = Some(Section {
        items: Some(names(&["web.service", "old.service"])),
    });
    b.run(T0 + 32 * MIN, T0 + 60 * MIN, &r);
    assert!(b.rows().is_empty(), "{:?}", b.rows());
}

#[test]
fn unknown_and_absent_are_never_missing() {
    let b = Box_::new("unknown");
    let unknown = StateReport {
        units: Some(Section { items: None }),
        mounts: Some(Section { items: None }),
        containers: Some(Section { items: None }),
        ..StateReport::default()
    };
    b.run(T0, T0 + 30 * MIN, &unknown);
    b.run(T0 + 32 * MIN, T0 + 60 * MIN, &StateReport::default());
    assert!(b.rows().is_empty(), "{:?}", b.rows());
    let h = b.health(T0 + 60 * MIN);
    assert_eq!(h["unknown"], 5, "{h}");
    // unknown starts the ten minutes again
    let at = T0 + 62 * MIN;
    b.run(at, at + 8 * MIN, &web_down());
    b.send(at + 10 * MIN, 100_000, Some(unknown));
    b.run(at + 12 * MIN, at + 20 * MIN, &web_down());
    assert!(b.rows().is_empty(), "{:?}", b.rows());
}

#[test]
fn a_silent_device_is_judged_only_by_what_it_reports() {
    let b = Box_::new("silent");
    b.run(T0, T0 + 6 * MIN, &web_down());
    // asleep for an hour: the ten minutes start again
    b.run(T0 + HOUR, T0 + HOUR + 8 * MIN, &web_down());
    b.kora.tick(T0 + 2 * HOUR, None);
    assert!(b.rows().is_empty(), "{:?}", b.rows());
    assert_eq!(b.health(T0 + 2 * HOUR)["unknown"], 5);
}

#[test]
fn a_device_that_just_booted_has_ten_minutes() {
    let b = Box_::new("boot");
    for i in 0..5 {
        b.send(T0 + i * 2 * MIN, 60 + 120 * i as u64, Some(web_down()));
    }
    assert!(b.rows().is_empty(), "{:?}", b.rows());
    b.run(T0 + 10 * MIN, T0 + 30 * MIN, &web_down());
    assert_eq!(b.rows().len(), 1);
}

#[test]
fn a_report_that_waited_judges_nothing() {
    let b = Box_::new("late");
    for i in 0..15 {
        let made = T0 + i * 2 * MIN;
        let sent = made + 5 * MIN;
        let batch = batch_of(
            &format!("b-{made}"),
            vec![],
            vec![hb(made, 100_000, Some(web_down()))],
            sent,
        );
        assert_eq!(post(&b.kora, &b.key, &batch, sent).status, 200);
    }
    assert!(b.rows().is_empty(), "{:?}", b.rows());
}

#[test]
fn a_restart_of_the_server_makes_no_burst_and_loses_nothing() {
    let mut b = Box_::new("restart");
    b.run(T0, T0 + 20 * MIN, &web_down());
    assert_eq!(b.rows().len(), 1);
    let at = T0 + 22 * MIN;
    drop(b.kora);
    b.kora = open(b.tmp.path(), &b.lines, at);
    b.run(at, at + 20 * MIN, &web_down());
    assert_eq!(b.rows().len(), 1, "{:?}", b.rows());
    assert_eq!(b.open_incidents().len(), 1);
    b.run(at + 22 * MIN, at + 24 * MIN, &good());
    assert!(b.open_incidents().is_empty());
}

#[test]
fn planned_work_holds_and_never_closes_or_loses() {
    let b = Box_::new("window");
    let window = |start: i64, end: i64| {
        let w = Window {
            who: "install".into(),
            what: "update".into(),
            device: "DV-13".into(),
            units: vec![],
            start_ms: start,
            end_ms: end,
        };
        let dir = b.tmp.path().join("kora");
        kora::windows::ensure(&dir).unwrap();
        let f = dir.join("planned").join("DV-13-update.window");
        std::fs::write(&f, w.to_text()).unwrap();
        std::fs::set_permissions(&f, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    };
    window(T0, T0 + 30 * MIN);
    b.run(T0, T0 + 30 * MIN - 2 * MIN, &web_down());
    assert!(b.rows().is_empty(), "held");
    // judged again from fresh reports after its end
    b.run(T0 + 30 * MIN, T0 + 38 * MIN, &web_down());
    assert!(b.rows().is_empty(), "the ten minutes start at the end");
    b.run(T0 + 40 * MIN, T0 + 44 * MIN, &web_down());
    assert_eq!(b.rows().len(), 1);
    // a window over a real one: still open, even while a report has it
    window(T0 + 46 * MIN, T0 + 60 * MIN);
    b.run(T0 + 46 * MIN, T0 + 58 * MIN, &good());
    assert_eq!(b.open_incidents().len(), 1);
    b.run(T0 + 60 * MIN, T0 + 62 * MIN, &good());
    assert!(b.open_incidents().is_empty());
}

#[test]
fn a_units_own_row_speaks_for_it() {
    let b = Box_::new("covered");
    b.run(T0, T0 + 4 * MIN, &good());
    let at = T0 + 5 * MIN;
    let e = Event::new(
        "DV-13",
        Source::Systemd,
        at,
        Severity::Error,
        "web.service: Failed with result 'exit-code'.",
    )
    .with_unit("web.service");
    let batch = batch_of("b-failed", vec![e], vec![], at);
    assert_eq!(post(&b.kora, &b.key, &batch, at).status, 200);
    b.run(T0 + 6 * MIN, T0 + 40 * MIN, &web_down());
    assert!(b.rows().is_empty(), "{:?}", b.rows());
    assert_eq!(b.health(T0 + 40 * MIN)["missing"], 1);
}

#[test]
fn a_device_cannot_say_it_itself() {
    let b = Box_::new("forged");
    let e = Event::new("DV-13", Source::App, T0, Severity::Warning, "made up")
        .with_field("expected", "missing")
        .with_field("item", "unit web.service");
    let mut batch = batch_of("b-forged", vec![e], vec![], T0);
    batch.would_haves = vec![forged_plan()];
    assert_eq!(post(&b.kora, &b.key, &batch, T0).status, 200);
    assert!(b.rows().is_empty(), "{:?}", b.rows());
}

/// A device's own suggestion under this playbook's name.
fn forged_plan() -> WouldHave {
    let e = Event::new("DV-13", Source::App, T0, Severity::Warning, "made up")
        .with_field("expected", "missing");
    let mut plans = kora_core::Planner::starter()
        .unwrap()
        .plan(&e, &kora_core::PlanContext::default())
        .plans;
    plans.retain(|p| p.playbook == "expected_missing");
    plans.remove(0)
}

#[test]
fn a_hostile_report_is_taken_and_believed_in_nothing() {
    let b = Box_::new("hostile");
    let many: Vec<String> = (0..5000).map(|i| format!("u{i}.service")).collect();
    let hostile = StateReport {
        units: Some(Section {
            items: Some(many.clone()),
        }),
        oneshot: names(&["\u{1b}[31m", &"x".repeat(10_000)]),
        mounts: Some(Section { items: Some(many) }),
        containers: Some(Section {
            items: Some(vec![container(&"n".repeat(5000), "running\n"); 2000]),
        }),
        installed: Some(UnitReport {
            digest: "nonsense".into(),
            names: Some(names(&["a b\n.service"])),
        }),
    };
    b.run(T0, T0 + 30 * MIN, &hostile);
    assert!(b.rows().is_empty(), "{:?}", b.rows());
    assert_eq!(b.health(T0 + 30 * MIN)["unknown"], 5);
    // and the raw store does not keep the reports
    let size: u64 = walk(&b.tmp.path().join("kora"));
    assert!(size < 1 << 20, "{size}");
}

fn walk(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| {
            let m = e.metadata().unwrap();
            if m.is_dir() { walk(&e.path()) } else { m.len() }
        })
        .sum()
}

#[test]
fn a_map_that_is_refused_judges_nothing_and_says_why() {
    let tmp = Tmp::new("refused");
    std::fs::write(
        tmp.path().join("maps/DV-13.toml"),
        "[node.a]\nkind = \"service\"\nmatch = [\"unit=a\"]\nexpect = \"maybe\"\n",
    )
    .unwrap();
    let lines = Lines::default();
    let kora = open(tmp.path(), &lines, T0);
    let key = enrol(&kora);
    let b = Box_ {
        tmp,
        lines,
        kora,
        key,
    };
    b.run(T0, T0 + 30 * MIN, &web_down());
    assert!(b.rows().is_empty());
    assert_eq!(b.said("dependency map DV-13.toml refused"), 1);
    assert_eq!(b.health(T0 + 30 * MIN), Value::Null);
}
