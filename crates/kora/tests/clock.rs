//! FT-1865: a device whose clock is wrong, on synthetic data.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kora::batch::{self, Batch};
use kora::{DeviceDirectory, DeviceInfo, Kora, KoraConfig, Level};
use kora_core::Event;
use kora_core::wire::{Heartbeat, Severity, Source};
use ring::signature::{Ed25519KeyPair, KeyPair};

const T0: i64 = 1_800_000_000_000;
const MIN: i64 = 60_000;
const HOUR: i64 = 60 * MIN;

struct Tmp(PathBuf);

impl Tmp {
    fn new(tag: &str) -> Tmp {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!(
            "kora-clock-{tag}-{}-{}-{}",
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
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Dir;

impl DeviceDirectory for Dir {
    fn device(&self, id: &str) -> Option<DeviceInfo> {
        Some(DeviceInfo {
            id: id.into(),
            name: "node".into(),
            ready: true,
        })
    }
}

fn open(dir: &Path, now: i64) -> Kora {
    let log: kora::Log = Arc::new(|_: Level, _: &str| {});
    let c = KoraConfig {
        enabled: true,
        batches_per_min: 1000,
        events_per_min: 10_000,
        ..KoraConfig::default()
    };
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

/// One device and its key; batches are numbered by its posts.
struct Device {
    id: &'static str,
    key: Ed25519KeyPair,
    sent: std::cell::Cell<u64>,
}

impl Device {
    fn enrol(kora: &Kora, id: &'static str) -> Device {
        let rng = ring::rand::SystemRandom::new();
        let doc = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let d = Device {
            id,
            key: Ed25519KeyPair::from_pkcs8(doc.as_ref()).unwrap(),
            sent: std::cell::Cell::new(0),
        };
        assert_eq!(d.post(kora, T0, vec![], vec![], T0).status, 403);
        let print = batch::key_fingerprint(&d.key.public_key().as_ref().try_into().unwrap());
        kora.accept(id, &print[..8], T0).unwrap();
        d
    }

    /// Post a batch sent at `sent` (the device's clock), received at `now`.
    fn post(
        &self,
        kora: &Kora,
        sent: i64,
        events: Vec<Event>,
        heartbeats: Vec<Heartbeat>,
        now: i64,
    ) -> kora::Reply {
        self.sent.set(self.sent.get() + 1);
        let b = Batch {
            v: batch::BATCH_V,
            device: self.id.into(),
            batch_id: format!("b-{}", self.sent.get()),
            sent_ms: sent,
            events,
            heartbeats,
            would_haves: Vec::new(),
        };
        let body = serde_json::to_vec(&b).unwrap();
        kora.ingest_from(
            &batch::hex(self.key.public_key().as_ref()),
            &batch::sign(&self.key, &body),
            &body,
            now,
            Some("tentacle/0.3.53"),
        )
    }

    fn beat(&self, made: i64) -> Heartbeat {
        Heartbeat {
            v: kora_core::wire::HEARTBEAT_V,
            device: self.id.into(),
            time_ms: made,
            seq: self.sent.get() + 1,
            tentacle_version: "0.3.53".into(),
            interval_ms: MIN,
            uptime_s: 10_000,
            spool_depth: 0,
            spool_dropped: 0,
            parked: 0,
            held: 0,
            collectors: BTreeMap::new(),
            units: None,
            state: None,
        }
    }

    /// A live heartbeat each minute for `minutes` from `from`, the clock
    /// `off` milliseconds from Kora's.
    fn beats(&self, kora: &Kora, from: i64, minutes: i64, off: i64) {
        for n in 0..minutes {
            let now = from + n * MIN;
            let r = self.post(kora, now + off, vec![], vec![self.beat(now + off)], now);
            assert_eq!(
                r.status,
                if off.abs() > 24 * HOUR { 409 } else { 200 },
                "{r:?}"
            );
        }
    }

    fn sample(&self, at: i64, field: &str, value: &str) -> Event {
        Event::new(
            self.id,
            Source::Network,
            at,
            Severity::Info,
            "network sample",
        )
        .with_field("sample", "network")
        .with_field(field, value)
    }

    fn samples(&self, kora: &Kora, from: i64, n: i64, field: &str, value: &str) {
        for i in 0..n {
            let now = from + i * 2 * MIN;
            let e = self.sample(now, field, value);
            assert_eq!(self.post(kora, now, vec![e], vec![], now).status, 200);
        }
    }
}

/// The open clock incidents, by device and words.
fn wrong(kora: &Kora) -> Vec<String> {
    kora.with_real(|e| {
        let mut all: Vec<String> = e
            .incidents()
            .filter(|r| {
                r.is_open()
                    && (r.fingerprint == "clock:server" || r.fingerprint.contains(":clock_wrong:"))
            })
            .map(|r| r.title.clone())
            .collect();
        all.sort();
        all
    })
}

fn rows(kora: &Kora) -> usize {
    kora.would_haves_view(&Default::default())["would_haves"]
        .as_array()
        .unwrap()
        .len()
}

#[test]
fn a_slow_clock_for_an_hour_is_one_row_and_closes_when_right() {
    let t = Tmp::new("slow");
    let kora = open(&t.0, T0);
    let d = Device::enrol(&kora, "DV-4");
    d.beats(&kora, T0, 14, -5 * MIN);
    assert!(wrong(&kora).is_empty());
    d.beats(&kora, T0 + 14 * MIN, 6, -5 * MIN);
    assert_eq!(
        wrong(&kora),
        ["DV-4: the clock is more than 2 minutes slow"]
    );
    // the server restarts in the middle
    drop(kora);
    let kora = open(&t.0, T0 + 20 * MIN);
    d.beats(&kora, T0 + 20 * MIN, 40, -5 * MIN);
    assert_eq!(wrong(&kora).len(), 1);
    assert_eq!(rows(&kora), 1);
    d.beats(&kora, T0 + HOUR, 1, 0);
    assert!(wrong(&kora).is_empty());
}

#[test]
fn a_sync_after_waking_and_replayed_heartbeats_say_nothing() {
    let t = Tmp::new("wake");
    let kora = open(&t.0, T0);
    let d = Device::enrol(&kora, "DV-4");
    // wakes three minutes off, syncs after ten
    d.beats(&kora, T0, 10, -3 * MIN);
    d.beats(&kora, T0 + 10 * MIN, 10, 0);
    // back after a day offline: old heartbeats, sent with today's clock
    for n in 0..30 {
        let now = T0 + 25 * HOUR + n * MIN;
        let old = d.beat(T0 + HOUR + n * MIN);
        assert_eq!(d.post(&kora, now, vec![], vec![old], now).status, 200);
    }
    // a gap in the readings starts the count again
    d.beats(&kora, T0 + 30 * HOUR, 10, 4 * MIN);
    d.beats(&kora, T0 + 30 * HOUR + 30 * MIN, 10, 4 * MIN);
    assert!(wrong(&kora).is_empty(), "{:?}", wrong(&kora));
}

#[test]
fn a_clock_more_than_a_day_off_is_said_though_its_batches_are_refused() {
    let t = Tmp::new("dayoff");
    let kora = open(&t.0, T0);
    let d = Device::enrol(&kora, "DV-4");
    d.beats(&kora, T0, 20, 48 * HOUR);
    assert_eq!(
        wrong(&kora),
        ["DV-4: the clock is more than 2 minutes fast"]
    );
}

#[test]
fn most_devices_off_alike_is_the_servers_clock_and_one_row() {
    let t = Tmp::new("server");
    let kora = open(&t.0, T0);
    let all: Vec<Device> = ["DV-4", "DV-6", "DV-12"]
        .into_iter()
        .map(|id| Device::enrol(&kora, id))
        .collect();
    for n in 0..20 {
        for d in &all {
            d.beats(&kora, T0 + n * MIN, 1, 10 * MIN);
        }
    }
    let said = wrong(&kora);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].starts_with("kora: most devices differ"), "{said:?}");
    // kept current while the readings go on
    kora.with_real_mut(|e| e.close_stale(T0 + 20 * MIN));
    assert_eq!(wrong(&kora).len(), 1);
    for d in &all {
        d.beats(&kora, T0 + 20 * MIN, 1, 0);
    }
    assert!(wrong(&kora).is_empty());
}

#[test]
fn not_synchronized_for_a_quarter_hour_is_said_and_chrony_is_not_said_twice() {
    let t = Tmp::new("unsync");
    let kora = open(&t.0, T0);
    let d = Device::enrol(&kora, "DV-4");
    d.samples(&kora, T0, 7, "ntp_synced", "false");
    assert!(wrong(&kora).is_empty());
    d.samples(&kora, T0 + 14 * MIN, 3, "ntp_synced", "false");
    assert_eq!(wrong(&kora).len(), 1);
    assert!(wrong(&kora)[0].contains("not been synchronized"));
    d.samples(&kora, T0 + 20 * MIN, 1, "ntp_synced", "true");
    assert!(wrong(&kora).is_empty());
    // chrony knows the offset: clock_drift's to say
    let chrony = Device::enrol(&kora, "DV-6");
    for n in 0..30 {
        let now = T0 + n * MIN;
        let e = chrony.sample(now - 5 * MIN, "clock_offset_ms", "-300000");
        let r = chrony.post(
            &kora,
            now - 5 * MIN,
            vec![e],
            vec![chrony.beat(now - 5 * MIN)],
            now,
        );
        assert_eq!(r.status, 200);
    }
    assert!(wrong(&kora).is_empty(), "{:?}", wrong(&kora));
}

/// An older Kora cannot close a condition of hers, which gets no heartbeat:
/// the row is not one, so it ends when nothing keeps it current.
#[test]
fn the_servers_row_ends_by_itself_when_nothing_keeps_it() {
    let t = Tmp::new("serverends");
    let kora = open(&t.0, T0);
    let all = [Device::enrol(&kora, "DV-4"), Device::enrol(&kora, "DV-6")];
    for n in 0..20 {
        for d in &all {
            d.beats(&kora, T0 + n * MIN, 1, 10 * MIN);
        }
    }
    assert_eq!(wrong(&kora).len(), 1);
    kora.with_real_mut(|e| e.close_stale(T0 + 3 * HOUR));
    assert!(wrong(&kora).is_empty());
}

#[test]
fn a_not_synchronized_row_closes_when_the_clock_reads_right_and_is_no_longer_said() {
    let t = Tmp::new("unsyncquiet");
    let kora = open(&t.0, T0);
    let d = Device::enrol(&kora, "DV-4");
    d.samples(&kora, T0, 10, "ntp_synced", "false");
    assert_eq!(wrong(&kora).len(), 1);
    // from now on the samples say neither: right heartbeats only
    d.beats(&kora, T0 + 20 * MIN, 5, 0);
    assert_eq!(wrong(&kora).len(), 1, "a short silence is not the end");
    d.beats(&kora, T0 + 25 * MIN, 10, 0);
    assert!(wrong(&kora).is_empty(), "{:?}", wrong(&kora));
}

#[test]
fn refused_batches_within_a_minute_leave_the_state_file_alone() {
    let t = Tmp::new("refused");
    let kora = open(&t.0, T0);
    let d = Device::enrol(&kora, "DV-4");
    d.beats(&kora, T0, 1, 48 * HOUR);
    let state = || std::fs::read(t.0.join("kora").join("real").join("state.json")).unwrap();
    let first = state();
    for n in 1..5 {
        let now = T0 + n * 10_000;
        let r = d.post(&kora, now + 48 * HOUR, vec![], vec![], now);
        assert_eq!(r.status, 409, "{r:?}");
    }
    assert!(state() == first, "rewritten");
    d.beats(&kora, T0 + MIN, 1, 48 * HOUR);
    assert!(state() != first);
}
