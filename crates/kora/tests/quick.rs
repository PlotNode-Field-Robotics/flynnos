//! FT-1870: a job on a short timer that fails once and works on its next run
//! is not reported; it is when the next run fails too. Synthetic data.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use kora::batch::{self, Batch};
use kora::{DeviceDirectory, DeviceInfo, Kora, KoraConfig, Level};
use kora_core::Event;
use kora_core::planner::{PlanContext, Planner};
use kora_core::wire::{Heartbeat, Severity, Source, WouldHave};
use ring::signature::{Ed25519KeyPair, KeyPair};

const T0: i64 = 1_800_000_000_000;

struct Tmp(PathBuf);

impl Tmp {
    fn new(tag: &str) -> Tmp {
        // tests start together, and a Mac's clock counts whole microseconds
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!(
            "kora-test-{tag}-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&p).unwrap();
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
        let (name, ready) = match id {
            "DV-13" => ("media box", true),
            "DV-4" => ("bench", true),
            "DV-6" => ("hub", true),
            "DV-12" => ("desk", true),
            "DV-99" => ("new thing", false),
            _ if id.starts_with("DV-2") || id.starts_with("DV-3") => ("node", true),
            _ => return None,
        };
        Some(DeviceInfo {
            id: id.into(),
            name: name.into(),
            ready,
        })
    }
}

fn is_forbidden(r: &kora::Reply) -> bool {
    r.status == 403
}

fn tentacle() -> Ed25519KeyPair {
    let rng = ring::rand::SystemRandom::new();
    let doc = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    Ed25519KeyPair::from_pkcs8(doc.as_ref()).unwrap()
}

fn key_hex(k: &Ed25519KeyPair) -> String {
    batch::hex(k.public_key().as_ref())
}

fn post(kora: &Kora, k: &Ed25519KeyPair, b: &Batch, now: i64) -> kora::Reply {
    let body = serde_json::to_vec(b).unwrap();
    kora.ingest(&key_hex(k), &batch::sign(k, &body), &body, now)
}

fn batch_of(device: &str, id: &str, events: Vec<Event>, hbs: Vec<Heartbeat>, now: i64) -> Batch {
    Batch {
        v: batch::BATCH_V,
        device: device.into(),
        batch_id: id.into(),
        sent_ms: now,
        events,
        heartbeats: hbs,
        would_haves: Vec::new(),
    }
}

fn fingerprint_of(k: &Ed25519KeyPair) -> String {
    batch::key_fingerprint(&k.public_key().as_ref().try_into().unwrap())
}

fn enrol(kora: &Kora, device: &str, now: i64) -> Ed25519KeyPair {
    let k = tentacle();
    let r = post(
        kora,
        &k,
        &batch_of(device, "b-hello", vec![], vec![], now),
        now,
    );
    assert!(is_forbidden(&r), "{r:?}");
    kora.accept(device, &fingerprint_of(&k)[..8], now).unwrap();
    k
}

fn open(dir: &Path, tweak: impl FnOnce(&mut KoraConfig), now: i64) -> Kora {
    let log: kora::Log = Arc::new(|_: Level, _: &str| {});
    let mut c = KoraConfig {
        enabled: true,
        batches_per_min: 100,
        events_per_min: 10_000,
        ..KoraConfig::default()
    };
    tweak(&mut c);
    Kora::open(
        c,
        &dir.join("kora"),
        Arc::new(Dir),
        Arc::new(kora::store::utc_day),
        log,
        now,
    )
    .unwrap()
}

const MIN: i64 = 60_000;
const HOUR: i64 = 60 * MIN;

/// Post these events in a batch of their own.
fn send(kora: &Kora, k: &Ed25519KeyPair, device: &str, events: Vec<Event>, at: i64) {
    let id = format!("b-{at}");
    let r = post(kora, k, &batch_of(device, &id, events, vec![], at), at);
    assert_eq!(r.status, 200, "{r:?}");
}

fn open_at(t: &Tmp, now: i64) -> Kora {
    open(t.path(), |_| {}, now)
}

/// What the device's own Tentacle would suggest for this line.
fn own_copy(e: &Event) -> Vec<WouldHave> {
    let ctx = PlanContext {
        now_ms: e.time_ms,
        ..PlanContext::default()
    };
    let mut plans = Planner::starter().unwrap().plan(e, &ctx).plans;
    for p in &mut plans {
        p.id = format!("wh-device-{}-{}", p.playbook, e.time_ms);
    }
    assert!(!plans.is_empty(), "{e:?}");
    plans
}

/// The rows of one playbook, as the Portal lists them.
fn listed(kora: &Kora, playbook: &str) -> Vec<serde_json::Value> {
    kora.would_haves_view(&kora::views::WouldHaveQuery {
        playbook: Some(playbook.into()),
        ..Default::default()
    })["would_haves"]
        .as_array()
        .unwrap()
        .clone()
}

fn open_incidents(kora: &Kora) -> usize {
    kora.with_real(|e| e.incidents().filter(|r| r.is_open()).count())
}

fn line(at: i64, severity: Severity, message: &str) -> Event {
    Event::new("DV-4", Source::Systemd, at, severity, message)
        .with_unit("fetch.service")
        .with_field("unit_scope", "system")
}

/// A failed run of a unit whose timer fires every `every_s` (none: a unit no
/// short timer starts).
fn failed(at: i64, every_s: Option<u64>) -> Event {
    let e = line(at, Severity::Warning, "Failed with result 'exit-code'.");
    match every_s {
        Some(s) => e.with_field("timer_every_s", s.to_string()),
        None => e,
    }
}

fn good(at: i64) -> Event {
    line(at, Severity::Info, "Finished fetch.service - Fetch a file.")
}

/// A failed run with the device's own suggestion for it, and `after` it in
/// the same batch.
fn fail_with_copy(kora: &Kora, k: &Ed25519KeyPair, at: i64, after: Vec<Event>) {
    let e = failed(at, Some(60));
    let mut events = vec![e.clone()];
    events.extend(after);
    let mut b = batch_of("DV-4", &format!("b-{at}"), events, vec![], at);
    b.would_haves = own_copy(&e);
    assert_eq!(post(kora, k, &b, at).status, 200);
}

fn assert_silent(kora: &Kora) {
    assert!(
        listed(kora, "unit_failed").is_empty(),
        "{:?}",
        listed(kora, "unit_failed")
    );
    assert!(listed(kora, "open_ticket").is_empty());
    assert_eq!(open_incidents(kora), 0);
}

fn assert_told(kora: &Kora) {
    assert_eq!(listed(kora, "unit_failed").len(), 1);
    assert_eq!(listed(kora, "open_ticket").len(), 1);
    assert_eq!(open_incidents(kora), 1);
}

fn start(tag: &str) -> (Tmp, Kora, Ed25519KeyPair) {
    let t = Tmp::new(tag);
    let kora = open_at(&t, T0);
    let k = enrol(&kora, "DV-4", T0);
    (t, kora, k)
}

#[test]
fn one_failed_run_followed_by_a_good_one_says_nothing() {
    let (t, kora, k) = start("quick-once");
    fail_with_copy(&kora, &k, T0, vec![]);
    assert_silent(&kora);
    send(&kora, &k, "DV-4", vec![good(T0 + MIN)], T0 + MIN);
    assert_silent(&kora);
    // both in one batch: the device's copy comes after the good run was read
    fail_with_copy(&kora, &k, T0 + 2 * HOUR, vec![good(T0 + 2 * HOUR + MIN)]);
    assert_silent(&kora);
    drop(kora);
    assert_silent(&open_at(&t, T0 + 3 * HOUR));
}

#[test]
fn a_next_run_that_fails_too_is_reported_with_the_device_copy_even_after_a_restart() {
    let (t, kora, k) = start("quick-twice");
    fail_with_copy(&kora, &k, T0, vec![]);
    drop(kora);
    let kora = open_at(&t, T0 + MIN / 2);
    assert_silent(&kora);
    send(
        &kora,
        &k,
        "DV-4",
        vec![failed(T0 + MIN, Some(60))],
        T0 + MIN,
    );
    assert_told(&kora);
    let rows = listed(&kora, "unit_failed");
    assert_eq!(rows[0]["copies"], 2, "paired with the device's: {rows:?}");
}

#[test]
fn one_run_said_twice_is_not_two_runs() {
    let (_t, kora, k) = start("quick-echo");
    send(&kora, &k, "DV-4", vec![failed(T0, Some(60))], T0);
    // the Tentacle's folded repeat, then its own look at the unit much later
    let again = failed(T0 + 6_000, Some(60));
    send(&kora, &k, "DV-4", vec![again], T0 + 40_000);
    let poll = failed(T0 + 50_000, Some(60)).with_field("seen_by", "systemctl");
    send(&kora, &k, "DV-4", vec![poll], T0 + 50_000);
    assert_silent(&kora);
}

#[test]
fn a_job_that_fails_works_and_fails_again_is_told_at_the_third_failure_in_an_hour() {
    let (_t, kora, k) = start("quick-flaps");
    for n in 0..2 {
        let at = T0 + n * 2 * MIN;
        send(&kora, &k, "DV-4", vec![failed(at, Some(60))], at);
        send(&kora, &k, "DV-4", vec![good(at + MIN)], at + MIN);
        assert_silent(&kora);
    }
    let at = T0 + 4 * MIN;
    send(&kora, &k, "DV-4", vec![failed(at, Some(60))], at);
    assert_told(&kora);
}

#[test]
fn a_failure_long_after_the_last_is_held_like_a_first_one() {
    let (_t, kora, k) = start("quick-apart");
    for n in 0..4 {
        let at = T0 + n * 40 * MIN;
        send(&kora, &k, "DV-4", vec![failed(at, Some(300))], at);
    }
    assert_silent(&kora);
}

#[test]
fn a_unit_with_no_short_timer_is_reported_at_once() {
    for every_s in [None, Some(3600)] {
        let (_t, kora, k) = start("quick-slow");
        send(&kora, &k, "DV-4", vec![failed(T0, every_s)], T0);
        assert_told(&kora);
    }
}
