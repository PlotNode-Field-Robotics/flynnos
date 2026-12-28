//! FT-1800: a routine line that is only counted and jumps far above the
//! device's usual, for two hours, is one normal-urgency row. No phone alert.
//! Synthetic data only.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use kora::batch::{self, Batch};
use kora::{DeviceDirectory, DeviceInfo, Kora, KoraConfig, Level};
use kora_core::Event;
use kora_core::wire::{Severity, Source, Urgency};
use ring::signature::{Ed25519KeyPair, KeyPair};

const T0: i64 = 1_800_000_000_000;
const MIN: i64 = 60_000;

struct Tmp(PathBuf);

impl Tmp {
    fn new(tag: &str) -> Tmp {
        // tests start together, and a Mac's clock counts whole microseconds
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!(
            "kora-floods-{tag}-{}-{}-{}",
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
        match id {
            "DV-13" => Some(DeviceInfo {
                id: id.into(),
                name: "box".into(),
                ready: true,
            }),
            _ => None,
        }
    }
}

fn open(dir: &Path, now: i64) -> Kora {
    let log: kora::Log = Arc::new(|_: Level, _: &str| {});
    Kora::open(
        KoraConfig {
            enabled: true,
            batches_per_min: 1000,
            events_per_min: 100_000,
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

fn keypair() -> Ed25519KeyPair {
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

fn batch_of(device: &str, id: &str, events: Vec<Event>, now: i64) -> Batch {
    Batch {
        v: batch::BATCH_V,
        device: device.into(),
        batch_id: id.into(),
        sent_ms: now,
        events,
        heartbeats: Vec::new(),
        would_haves: Vec::new(),
    }
}

fn enrol(kora: &Kora, device: &str, now: i64) -> Ed25519KeyPair {
    let k = keypair();
    let r = post(kora, &k, &batch_of(device, "b-hello", vec![], now), now);
    assert_eq!(r.status, 403, "{r:?}");
    let fp = batch::key_fingerprint(&k.public_key().as_ref().try_into().unwrap());
    kora.accept(device, &fp[..8], now).unwrap();
    k
}

const HOUR: i64 = 60 * MIN;

/// One summary of `n` lines each, `repeat` times over, made at `made` and
/// sent at `now`.
fn say_one(kora: &Kora, k: &Ed25519KeyPair, made: i64, now: i64, n: u64, repeat: u64) {
    let message = format!("mac chatter: {n} lines from kernel in 300s (rolled up)");
    let mut e = Event::new("DV-13", Source::Journal, made, Severity::Info, message)
        .with_field("rollup", "mac chatter")
        .with_field("rolled", n.to_string());
    e.count = repeat;
    let b = batch_of("DV-13", &format!("b-{made}-{now}"), vec![e], now);
    let r = post(kora, k, &b, now);
    assert_eq!(r.status, 200, "{r:?}");
}

/// One hour's summary saying `n` lines.
fn say(kora: &Kora, k: &Ed25519KeyPair, hour: i64, n: u64) {
    let now = T0 + hour * HOUR;
    let message = format!("mac chatter: {n} lines from kernel in 3600s (rolled up)");
    let e = Event::new("DV-13", Source::Journal, now, Severity::Info, message)
        .with_field("rollup", "mac chatter")
        .with_field("rolled", n.to_string());
    let b = batch_of("DV-13", &format!("b-{hour}"), vec![e], now);
    let r = post(kora, k, &b, now);
    assert_eq!(r.status, 200, "{r:?}");
}

/// The rows Kora would have made a ticket for.
fn items(kora: &Kora) -> Vec<Urgency> {
    kora.with_real(|e| {
        e.would_haves()
            .filter(|w| w.plan.key.starts_with("flood:DV-13:"))
            .map(|w| w.plan.urgency)
            .collect()
    })
}

fn watched(hours: i64, n: u64) -> (Tmp, Kora, Ed25519KeyPair) {
    let t = Tmp::new("flood");
    let kora = open(t.path(), T0);
    let k = enrol(&kora, "DV-13", T0);
    for h in 0..hours {
        say(&kora, &k, h, n);
    }
    (t, kora, k)
}

#[test]
fn a_steady_count_gives_nothing() {
    let (_t, kora, _k) = watched(100, 30);
    assert_eq!(items(&kora), []);
}

#[test]
fn a_hundredfold_jump_over_two_windows_gives_one_item_and_no_alert() {
    let (_t, kora, k) = watched(72, 30);
    say(&kora, &k, 72, 3000);
    assert_eq!(items(&kora), [], "one window is not lasting");
    say(&kora, &k, 73, 3000);
    assert_eq!(items(&kora), [Urgency::Normal]);
    for h in 74..90 {
        say(&kora, &k, h, 3000);
    }
    assert_eq!(items(&kora), [Urgency::Normal]);
    assert_eq!(kora.take_alerts(), 0);
}

#[test]
fn a_single_spike_gives_nothing() {
    let (_t, kora, k) = watched(72, 30);
    say(&kora, &k, 72, 30_000);
    for h in 73..80 {
        say(&kora, &k, h, 30);
    }
    assert_eq!(items(&kora), []);
}

#[test]
fn a_new_device_gives_nothing() {
    let (_t, kora, k) = watched(3, 3);
    for h in 3..12 {
        say(&kora, &k, h, 30_000);
    }
    assert_eq!(items(&kora), []);
}

#[test]
fn the_usual_count_survives_a_restart() {
    let (t, kora, k) = watched(72, 30);
    say(&kora, &k, 72, 3000);
    drop(kora);
    let kora = open(t.path(), T0 + 72 * HOUR);
    say(&kora, &k, 73, 3000);
    assert_eq!(items(&kora), [Urgency::Normal]);
}

/// The flood incidents: open or not, and what they say.
fn rows(kora: &Kora) -> Vec<(bool, String)> {
    kora.with_real(|e| {
        e.incidents()
            .filter(|r| r.fingerprint.starts_with("flood:DV-13:"))
            .map(|r| (r.is_open(), r.cause.message.clone()))
            .collect()
    })
}

fn is_open(kora: &Kora) -> bool {
    let all = rows(kora);
    assert_eq!(all.len(), 1, "{all:?}");
    all[0].0
}

/// An hour with `n` lines, then Kora's scheduled work.
fn hour(kora: &Kora, k: &Ed25519KeyPair, h: i64, n: u64) {
    say(kora, k, h, n);
    kora.tick(T0 + h * HOUR + MIN, None);
}

#[test]
fn a_flood_stays_open_while_it_lasts_and_closes_hours_after_it() {
    let (_t, kora, k) = watched(72, 30);
    hour(&kora, &k, 72, 30_000);
    for h in 73..=90 {
        hour(&kora, &k, h, 30_000);
        assert!(is_open(&kora), "hour {h}");
    }
    for h in 91..=95 {
        hour(&kora, &k, h, 30);
        assert!(is_open(&kora), "hour {h}");
    }
    hour(&kora, &k, 96, 30);
    kora.tick(T0 + 96 * HOUR + 2 * MIN, None);
    assert!(!is_open(&kora));
    assert_eq!(items(&kora), [Urgency::Normal]);
}

#[test]
fn a_level_that_stays_becomes_usual_and_the_row_says_so() {
    let (_t, kora, k) = watched(72, 30);
    for h in 72..=119 {
        hour(&kora, &k, h, 30_000);
    }
    assert!(is_open(&kora));
    hour(&kora, &k, 120, 30_000);
    assert!(!is_open(&kora));
    let said = rows(&kora)[0].1.clone();
    assert!(said.contains("now taken as usual"), "{said}");
    for h in 121..160 {
        hour(&kora, &k, h, 30_000);
    }
    assert!(!is_open(&kora));
    assert_eq!(items(&kora), [Urgency::Normal]);
}

#[test]
fn a_raised_flood_is_still_open_after_a_restart() {
    let (t, kora, k) = watched(72, 30);
    hour(&kora, &k, 72, 30_000);
    hour(&kora, &k, 73, 30_000);
    drop(kora);
    let kora = open(t.path(), T0 + 73 * HOUR + 2 * MIN);
    for h in 74..=90 {
        hour(&kora, &k, h, 30_000);
        assert!(is_open(&kora), "hour {h}");
    }
    assert_eq!(items(&kora), [Urgency::Normal]);
}

#[test]
fn a_flood_closed_while_its_summaries_were_late_opens_again() {
    let (_t, kora, k) = watched(72, 30);
    hour(&kora, &k, 72, 30_000);
    hour(&kora, &k, 73, 30_000);
    let now = T0 + 82 * HOUR;
    kora.tick(now, None);
    assert!(!is_open(&kora));
    for h in 74..=82 {
        say_one(&kora, &k, T0 + h * HOUR, now + h * MIN, 30_000, 1);
    }
    assert!(is_open(&kora));
    assert_eq!(items(&kora), [Urgency::Normal]);
}

#[test]
fn many_summaries_an_hour_add_up_with_their_repeats() {
    let t = Tmp::new("flood-often");
    let kora = open(t.path(), T0);
    let k = enrol(&kora, "DV-13", T0);
    // as roll-ups come, every five minutes: 120 lines an hour, some folded
    for h in 0..72 {
        for i in 0..9 {
            let at = T0 + h * HOUR + i * 5 * MIN;
            say_one(&kora, &k, at, at, 10, if i == 8 { 4 } else { 1 });
        }
    }
    // 3,000 an hour, and only 300 if repeats were not counted
    let jump = |h: i64, i: i64| {
        let at = T0 + h * HOUR + i * 10 * MIN;
        say_one(&kora, &k, at, at, 50, 10);
    };
    for i in 0..6 {
        jump(72, i);
    }
    assert_eq!(items(&kora), [], "one hour");
    jump(73, 0);
    jump(73, 1);
    assert_eq!(items(&kora), [], "still under the line this hour");
    jump(73, 2);
    assert_eq!(items(&kora), [Urgency::Normal]);
    for i in 3..6 {
        jump(73, i);
    }
    assert_eq!(items(&kora), [Urgency::Normal]);
    assert!(is_open(&kora));
}

#[test]
fn a_slow_devices_flood_stays_one_open_row_between_summaries() {
    const SLOW: i64 = 7 * HOUR;
    let t = Tmp::new("flood-slow");
    let kora = open(t.path(), T0);
    let k = enrol(&kora, "DV-13", T0);
    // made at hour `h` by the device's clock, sent and received seven later
    let said = |h: i64, n: u64| {
        let made = T0 + h * HOUR;
        say_one(&kora, &k, made, made + SLOW, n, 1);
    };
    let snapshots = || {
        std::fs::read_to_string(t.path().join("kora/real/incidents.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter(|l| l.contains("flood:DV-13:"))
            .count()
    };
    for h in 0..72 {
        said(h, 30);
    }
    said(72, 30_000);
    for h in 73..=90 {
        let before = snapshots();
        said(h, 30_000);
        let after = snapshots();
        assert_eq!(after, before + 1, "hour {h}");
        for i in 0..6 {
            kora.tick(T0 + h * HOUR + SLOW + i * 10 * MIN, None);
            assert!(is_open(&kora), "hour {h}, tick {i}");
        }
        // a tick may compact the file (once a day), never add to it
        assert!(snapshots() <= after, "hour {h}: a tick wrote the row");
    }
    assert_eq!(items(&kora), [Urgency::Normal]);
}

#[test]
fn a_flood_that_stopped_at_48_hours_is_not_called_usual() {
    let (_t, kora, k) = watched(72, 30);
    for h in 72..=119 {
        hour(&kora, &k, h, 30_000);
    }
    for h in 120..=127 {
        hour(&kora, &k, h, 30);
    }
    assert!(!is_open(&kora));
    let said = rows(&kora)[0].1.clone();
    assert!(!said.contains("taken as usual"), "{said}");
}
