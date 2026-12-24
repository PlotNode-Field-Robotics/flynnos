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
"#;

const TYPO: &str = r#"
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
        units: Some(Section::of(names(&["web.service", "ssh.service"]))),
        oneshot: names(&["once.service"]),
        mounts: Some(Section::of(names(&["/", "/mnt/data"]))),
        containers: Some(Section::of(vec![container("proxy", "running")])),
        installed: Some(installed(&[
            "web.service",
            "ssh.service",
            "old.service",
            "once.service",
        ])),
        installed_over: false,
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
    r.units = Some(Section::of(names(&["ssh.service"])));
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
        Box_::with_map(tag, MAP)
    }

    fn with_map(tag: &str, map: &str) -> Box_ {
        let tmp = Tmp::new(tag);
        std::fs::write(tmp.path().join("maps/DV-13.toml"), map).unwrap();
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

    fn web_rows(&self) -> Vec<Value> {
        let mut rows = self.rows();
        rows.retain(|r| r.to_string().contains("web.service"));
        rows
    }

    /// Start the server again, later.
    fn restart(self, at: i64) -> Box_ {
        let Box_ {
            tmp,
            lines,
            kora,
            key,
        } = self;
        drop(kora);
        let kora = open(tmp.path(), &lines, at);
        Box_ {
            tmp,
            lines,
            kora,
            key,
        }
    }

    fn set_map(&self, text: &str) {
        std::fs::write(self.tmp.path().join("maps/DV-13.toml"), text).unwrap();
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
    let b = Box_::with_map("stopped", &format!("{MAP}{TYPO}"));
    b.run(T0, T0 + 4 * MIN, &good());
    assert!(b.rows().is_empty());
    let down = T0 + 6 * MIN;
    b.run(down, down + 8 * MIN, &web_down());
    assert!(b.web_rows().is_empty(), "not ten minutes yet");
    b.run(down + 10 * MIN, down + 30 * MIN, &web_down());
    // the never-installed one in the map is a row too
    let rows = b.web_rows();
    assert_eq!(rows.len(), 1, "{rows:?}");
    let text = rows[0].to_string();
    assert!(text.contains("web.service"), "{text}");
    assert!(text.contains("Kora changes nothing"), "{text}");
    assert!(!text.contains("restart_unit"), "{text}");
    assert_eq!(b.open_incidents().len(), 2);
    let h = b.health(down + 30 * MIN);
    assert_eq!(h["expected"], 5, "{h}");
    assert_eq!(h["off"], 1, "{h}");
    assert_eq!(h["missing"], 1, "{h}");
    assert_eq!(h["running"], 2, "{h}");
    assert_eq!(h["not_installed"], json!(["typo.service"]), "{h}");
    assert_eq!(h["notes"], json!([]), "{h}");
    assert_eq!(h["one_shot_ignored"], json!(["once.service"]), "{h}");
    b.run(down + 32 * MIN, down + 34 * MIN, &good());
    assert_eq!(b.open_incidents().len(), 1, "typo.service stays");
    // said once, not at every report
    assert_eq!(b.said("typo.service is not installed"), 1);
    assert_eq!(b.said("once.service is a one-shot"), 1);
    // down again the same day: the same row, counted
    let again = down + 2 * HOUR;
    b.run(again, again + 12 * MIN, &web_down());
    let rows = b.web_rows();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["seen_count"], 2, "{rows:?}");
}

#[test]
fn an_update_or_a_recreated_container_is_not_reported() {
    let b = Box_::new("update");
    b.run(T0, T0 + 2 * MIN, &good());
    let mut recreating = web_down();
    recreating.containers = Some(Section::of(vec![]));
    b.run(T0 + 4 * MIN, T0 + 12 * MIN, &recreating);
    b.run(T0 + 14 * MIN, T0 + 40 * MIN, &good());
    assert!(b.rows().is_empty(), "{:?}", b.rows());
}

#[test]
fn a_stopped_container_and_a_lost_mount_are_each_one_record() {
    let b = Box_::new("others");
    let mut r = good();
    r.containers = Some(Section::of(vec![container("proxy", "exited")]));
    r.mounts = Some(Section::of(names(&["/"])));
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
    r.units = Some(Section::of(names(&["web.service", "old.service"])));
    b.run(T0 + 32 * MIN, T0 + 60 * MIN, &r);
    assert!(b.rows().is_empty(), "{:?}", b.rows());
}

#[test]
fn unknown_and_absent_are_never_missing() {
    let b = Box_::new("unknown");
    let unknown = StateReport {
        units: Some(Section::default()),
        mounts: Some(Section::default()),
        containers: Some(Section::default()),
        ..StateReport::default()
    };
    b.run(T0, T0 + 30 * MIN, &unknown);
    b.run(T0 + 32 * MIN, T0 + 60 * MIN, &StateReport::default());
    assert!(b.rows().is_empty(), "{:?}", b.rows());
    let h = b.health(T0 + 60 * MIN);
    assert_eq!(h["unknown"], 4, "{h}");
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
    assert_eq!(b.health(T0 + 2 * HOUR)["unknown"], 4);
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
    let b = Box_::new("restart");
    b.run(T0, T0 + 20 * MIN, &web_down());
    assert_eq!(b.rows().len(), 1);
    let at = T0 + 22 * MIN;
    let b = b.restart(at);
    b.run(at, at + 20 * MIN, &web_down());
    assert_eq!(b.rows().len(), 1, "{:?}", b.rows());
    assert_eq!(b.open_incidents().len(), 1);
    b.run(at + 22 * MIN, at + 24 * MIN, &good());
    assert!(b.open_incidents().is_empty());
}

/// FT-1863: the ten minutes go on across a restart.
#[test]
fn a_restart_does_not_start_the_ten_minutes_again() {
    let b = Box_::new("carry");
    b.run(T0, T0 + 6 * MIN, &web_down());
    let b = b.restart(T0 + 7 * MIN);
    // nothing opens from saved state alone
    assert!(b.rows().is_empty(), "{:?}", b.rows());
    b.run(T0 + 8 * MIN, T0 + 12 * MIN, &web_down());
    assert_eq!(b.rows().len(), 1, "{:?}", b.rows());
    assert_eq!(b.open_incidents().len(), 1);
}

#[test]
fn restarts_every_four_minutes_still_say_it_once() {
    let mut b = Box_::new("deploys");
    for n in 0..8 {
        let from = T0 + n * 4 * MIN;
        b.run(from, from + 2 * MIN, &web_down());
        b = b.restart(from + 3 * MIN);
    }
    assert_eq!(b.rows().len(), 1, "{:?}", b.rows());
    assert_eq!(b.open_incidents().len(), 1);
}

#[test]
fn what_is_back_after_a_restart_is_not_reported() {
    let b = Box_::new("back");
    b.run(T0, T0 + 8 * MIN, &web_down());
    let b = b.restart(T0 + 9 * MIN);
    b.run(T0 + 10 * MIN, T0 + 30 * MIN, &good());
    assert!(b.rows().is_empty(), "{:?}", b.rows());
}

#[test]
fn a_long_gap_over_a_restart_starts_the_timer_again() {
    let b = Box_::new("longgap");
    b.run(T0, T0 + 6 * MIN, &web_down());
    let b = b.restart(T0 + 20 * MIN);
    b.run(T0 + 20 * MIN, T0 + 28 * MIN, &web_down());
    assert!(b.rows().is_empty(), "{:?}", b.rows());
    b.run(T0 + 30 * MIN, T0 + 30 * MIN, &web_down());
    assert_eq!(b.rows().len(), 1, "{:?}", b.rows());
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
        units: Some(Section::of(many.clone())),
        oneshot: names(&["\u{1b}[31m", &"x".repeat(10_000)]),
        mounts: Some(Section::of(many)),
        containers: Some(Section::of(vec![
            container(&"n".repeat(5000), "running\n");
            200
        ])),
        installed: Some(UnitReport {
            digest: "nonsense".into(),
            names: Some(names(&["a b\n.service"])),
        }),
        ..StateReport::default()
    };
    b.run(T0, T0 + 30 * MIN, &hostile);
    assert!(b.rows().is_empty(), "{:?}", b.rows());
    assert_eq!(b.health(T0 + 30 * MIN)["unknown"], 4);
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

/// Without `web.service` anywhere on the device.
fn web_removed() -> StateReport {
    let mut r = web_down();
    r.installed = Some(installed(&["ssh.service", "old.service", "once.service"]));
    r
}

#[test]
fn a_removed_package_is_reported_as_not_installed() {
    let b = Box_::new("removed");
    b.run(T0, T0 + 4 * MIN, &good());
    b.run(T0 + 6 * MIN, T0 + 14 * MIN, &web_removed());
    assert!(b.rows().is_empty(), "not ten minutes yet");
    b.run(T0 + 16 * MIN, T0 + 30 * MIN, &web_removed());
    let rows = b.rows();
    assert_eq!(rows.len(), 1, "{rows:?}");
    let text = rows[0].to_string();
    assert!(text.contains("is not installed on this device"), "{text}");
    let h = b.health(T0 + 30 * MIN);
    assert_eq!(h["not_installed"], json!(["web.service"]), "{h}");
    // installed again and running
    b.run(T0 + 32 * MIN, T0 + 34 * MIN, &good());
    assert!(b.open_incidents().is_empty());
}

#[test]
fn a_unit_that_was_never_installed_is_one_record() {
    let b = Box_::with_map("never", TYPO);
    b.run(T0, T0 + HOUR, &good());
    let rows = b.rows();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(
        rows[0]
            .to_string()
            .contains("typo.service is not installed on this device"),
        "{rows:?}"
    );
}

#[test]
fn an_older_row_does_not_hide_a_later_stop() {
    let b = Box_::new("oldrow");
    let failed = Event::new(
        "DV-13",
        Source::Systemd,
        T0,
        Severity::Error,
        "web.service: Failed with result 'exit-code'.",
    )
    .with_unit("web.service");
    let unhealthy = Event::new(
        "DV-13",
        Source::Docker,
        T0,
        Severity::Error,
        "container health_status: unhealthy",
    )
    .with_container("proxy");
    let batch = batch_of("b-old", vec![failed, unhealthy], vec![], T0);
    assert_eq!(post(&b.kora, &b.key, &batch, T0).status, 200);
    // both come back and are seen running, then are stopped cleanly
    b.run(T0 + 2 * MIN, T0 + 6 * MIN, &good());
    let mut r = web_down();
    r.containers = Some(Section::of(vec![container("proxy", "exited")]));
    b.run(T0 + 8 * MIN, T0 + 24 * MIN, &r);
    let text = json!(b.rows()).to_string();
    assert_eq!(b.rows().len(), 2, "{text}");
    assert!(text.contains("unit web.service"), "{text}");
    assert!(text.contains("container proxy"), "{text}");
}

#[test]
fn an_open_item_is_written_at_most_hourly_and_closes_at_once() {
    let b = Box_::new("saves");
    let saved = |b: &Box_| lines_with(&b.tmp.path().join("kora"), "expected_missing:unit");
    b.run(T0, T0 + 20 * MIN, &web_down());
    let first = saved(&b);
    assert!(first >= 1);
    b.run(T0 + 22 * MIN, T0 + 5 * HOUR, &web_down());
    assert!(saved(&b) <= first + 6, "{} then {}", first, saved(&b));
    let before = saved(&b);
    b.send(T0 + 5 * HOUR + 2 * MIN, 100_000, Some(good()));
    assert!(saved(&b) > before, "the close is written");
}

/// Lines holding `what` in every incidents file under `dir`.
fn lines_with(dir: &Path, what: &str) -> usize {
    std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| {
            let p = e.path();
            if p.is_dir() {
                lines_with(&p, what)
            } else if e.file_name() == "incidents.jsonl" {
                std::fs::read_to_string(p)
                    .unwrap()
                    .lines()
                    .filter(|l| l.contains(what))
                    .count()
            } else {
                0
            }
        })
        .sum()
}

#[test]
fn an_item_the_map_drops_is_closed_at_the_next_start() {
    let turned_off = MAP.replacen("expect = \"running\"", "expect = \"off\"", 1);
    let gone = "[node.plain]\nkind = \"service\"\nmatch = [\"unit=web.service\"]\n";
    for (tag, map) in [
        ("turnedoff", Some(turned_off.as_str())),
        ("entrygone", Some(gone)),
        ("mapgone", None),
    ] {
        let b = Box_::new(tag);
        b.run(T0, T0 + 20 * MIN, &web_down());
        assert_eq!(b.open_incidents().len(), 1, "{tag}");
        match map {
            Some(m) => b.set_map(m),
            None => std::fs::remove_file(b.tmp.path().join("maps/DV-13.toml")).unwrap(),
        }
        // no report needed
        let b = b.restart(T0 + 22 * MIN);
        assert!(b.open_incidents().is_empty(), "{tag}");
    }
    // a refused map is still there: nothing closes
    let b = Box_::new("refusedlater");
    b.run(T0, T0 + 20 * MIN, &web_down());
    b.set_map("[node.a]\nkind = \"service\"\nexpect = \"maybe\"\n");
    let b = b.restart(T0 + 22 * MIN);
    assert_eq!(b.open_incidents().len(), 1);
}

#[test]
fn too_many_is_said_once_and_in_health() {
    let b = Box_::new("over");
    let mut r = good();
    r.mounts = Some(Section::over());
    r.installed = None;
    r.installed_over = true;
    b.run(T0, T0 + 30 * MIN, &r);
    let notes = b.health(T0 + 30 * MIN)["notes"].to_string();
    assert!(notes.contains("unknown: too many mounts"), "{notes}");
    assert!(notes.contains("too many unit files"), "{notes}");
    assert_eq!(b.said("too many mounts"), 1);
    assert!(b.rows().is_empty(), "{:?}", b.rows());
    b.send(T0 + 32 * MIN, 100_000, Some(good()));
    assert_eq!(b.health(T0 + 32 * MIN)["notes"], json!([]));
}

#[test]
fn a_part_unknown_for_six_hours_is_said_in_health() {
    let b = Box_::new("blind");
    let mut r = good();
    r.containers = Some(Section::default());
    b.run(T0, T0 + 5 * HOUR, &r);
    assert_eq!(b.health(T0 + 5 * HOUR)["notes"], json!([]));
    // a server restart does not start the six hours again (FT-1863)
    let b = b.restart(T0 + 5 * HOUR + MIN);
    b.run(T0 + 5 * HOUR + 2 * MIN, T0 + 6 * HOUR + 2 * MIN, &r);
    let notes = b.health(T0 + 6 * HOUR + 2 * MIN)["notes"].to_string();
    assert!(
        notes.contains("containers have been unknown for 6 hours"),
        "{notes}"
    );
    assert!(b.rows().is_empty(), "{:?}", b.rows());
}

/// FT-1880: a map that is removed takes its saved timers with it; one that is
/// only refused keeps them.
#[test]
fn a_removed_map_forgets_its_saved_timers() {
    let b = Box_::new("unmapped");
    b.run(T0, T0 + 6 * MIN, &web_down());
    let state = b.tmp.path().join("kora/real/state.json");
    let watched = || {
        let v: Value = serde_json::from_slice(&std::fs::read(&state).unwrap()).unwrap();
        v["watch"].get("DV-13").is_some()
    };
    let b = b.restart(T0 + 7 * MIN);
    assert!(watched());
    b.set_map("not a map [");
    let b = b.restart(T0 + 8 * MIN);
    assert!(watched(), "a refused map forgets nothing");
    std::fs::remove_file(b.tmp.path().join("maps/DV-13.toml")).unwrap();
    let _b = b.restart(T0 + 9 * MIN);
    assert!(!watched());
}
