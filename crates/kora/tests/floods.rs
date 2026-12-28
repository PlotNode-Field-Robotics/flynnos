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
