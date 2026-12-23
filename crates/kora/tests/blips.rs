//! FT-1864, three false or repeated suggestions seen live, and the examples of
//! a repeating app's row, replayed on synthetic data: a board's first time
//! sync, a short network blip, one unit failing again and again.

use std::collections::BTreeMap;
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

fn hb(device: &str, seq: u64, now: i64) -> Heartbeat {
    Heartbeat {
        v: kora_core::wire::HEARTBEAT_V,
        device: device.into(),
        time_ms: now,
        seq,
        tentacle_version: "0.1.0".into(),
        interval_ms: 60_000,
        uptime_s: 100,
        spool_depth: 0,
        spool_dropped: 0,
        parked: 0,
        held: 0,
        collectors: BTreeMap::new(),
        units: None,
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
const DAY: i64 = 24 * HOUR;

/// Post these events in a batch of their own.
fn send(kora: &Kora, k: &Ed25519KeyPair, device: &str, events: Vec<Event>, at: i64) {
    let id = format!("b-{at}");
    let r = post(kora, k, &batch_of(device, &id, events, vec![], at), at);
    assert_eq!(r.status, 200, "{r:?}");
}

fn open_at(t: &Tmp, now: i64) -> Kora {
    open(t.path(), |_| {}, now)
}

/// Post events and the device's own suggestions, with a heartbeat that says
/// the device has been up for `up_ms`.
fn post_up(
    kora: &Kora,
    k: &Ed25519KeyPair,
    events: Vec<Event>,
    copies: Vec<WouldHave>,
    up_ms: i64,
    at: i64,
) {
    let mut beat = hb("DV-4", (up_ms / MIN) as u64 + 1, at);
    beat.uptime_s = (up_ms / 1000) as u64;
    let mut b = batch_of("DV-4", &format!("b-{at}"), events, vec![beat], at);
    b.would_haves = copies;
    let r = post(kora, k, &b, at);
    assert_eq!(r.status, 200, "{r:?}");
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

// ---- 1: the first time sync after a boot ----

fn clock_changed(at: i64) -> Event {
    Event::new(
        "DV-4",
        Source::Journal,
        at,
        Severity::Info,
        "Clock change detected. Flushing caches.",
    )
    .with_unit("systemd-resolved.service")
}

#[test]
fn a_clock_jump_right_after_boot_says_nothing_and_a_later_one_speaks() {
    let t = Tmp::new("bootclock");
    let kora = open_at(&t, T0);
    let k = enrol(&kora, "DV-4", T0);
    let e = clock_changed(T0);
    post_up(&kora, &k, vec![e.clone()], own_copy(&e), MIN, T0);
    assert!(listed(&kora, "clock_jump").is_empty());
    assert!(listed(&kora, "open_ticket").is_empty());
    assert_eq!(open_incidents(&kora), 0);
    // the boot time is kept across a restart of the server
    drop(kora);
    let kora = open_at(&t, T0 + MIN);
    let e = clock_changed(T0 + 2 * MIN);
    send(&kora, &k, "DV-4", vec![e.clone()], T0 + 2 * MIN);
    assert!(listed(&kora, "clock_jump").is_empty());
    // a heartbeat delivered late does not move the boot time later
    let mut late = hb("DV-4", 3, T0 + 2 * MIN);
    late.uptime_s = 150;
    let at = T0 + 40 * MIN;
    let b = batch_of("DV-4", "h-late", vec![], vec![late], at);
    assert_eq!(post(&kora, &k, &b, at).status, 200);
    send(&kora, &k, "DV-4", vec![clock_changed(T0 + 3 * MIN)], at + 1);
    assert!(listed(&kora, "clock_jump").is_empty());
    // hours after the boot it is a real jump
    let later = T0 + 6 * HOUR;
    let e = clock_changed(later);
    post_up(
        &kora,
        &k,
        vec![e.clone()],
        own_copy(&e),
        6 * HOUR + MIN,
        later,
    );
    let rows = listed(&kora, "clock_jump");
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["copies"], 2, "{rows:?}");
}

// ---- 2: DNS and the gateway ----

fn net(at: i64, sev: Severity, message: &str) -> Event {
    Event::new("DV-4", Source::Network, at, sev, message)
}

fn net_sample(at: i64, gateway: bool, dns: bool) -> Event {
    net(at, Severity::Info, "network sample")
        .with_field("sample", "network")
        .with_field("gateway_ok", gateway.to_string())
        .with_field("dns_ok", dns.to_string())
}

fn dns_line(at: i64) -> Event {
    net(at, Severity::Error, "dns probe failed for example.org").with_field("name", "example.org")
}

fn gateway_line(at: i64) -> Event {
    net(at, Severity::Error, "gateway probe failed: no answer")
}

#[test]
fn a_blip_with_the_gateway_down_blames_nothing_on_dns() {
    let t = Tmp::new("blip");
    let kora = open_at(&t, T0);
    let k = enrol(&kora, "DV-4", T0);
    send(&kora, &k, "DV-4", vec![net_sample(T0, true, true)], T0);
    let at = T0 + 2 * MIN;
    let dns = dns_line(at);
    let mut b = batch_of(
        "DV-4",
        "b-blip",
        vec![gateway_line(at), dns.clone(), net_sample(at, false, false)],
        vec![],
        at,
    );
    b.would_haves = own_copy(&dns);
    assert_eq!(post(&kora, &k, &b, at).status, 200);
    let back = at + 2 * MIN;
    send(&kora, &k, "DV-4", vec![net_sample(back, true, true)], back);
    assert!(listed(&kora, "dns_failing").is_empty());
    assert!(listed(&kora, "open_ticket").is_empty());
    assert_eq!(open_incidents(&kora), 0);
    // one failed sample with the gateway up is not two
    let one = back + 2 * MIN;
    let dns = dns_line(one);
    let mut b = batch_of(
        "DV-4",
        "b-one",
        vec![dns.clone(), net_sample(one, true, false)],
        vec![],
        one,
    );
    b.would_haves = own_copy(&dns);
    assert_eq!(post(&kora, &k, &b, one).status, 200);
    let ok = one + 2 * MIN;
    send(&kora, &k, "DV-4", vec![net_sample(ok, true, true)], ok);
    assert!(listed(&kora, "dns_failing").is_empty());
}

#[test]
fn dns_down_for_ten_minutes_with_the_gateway_up_speaks_once() {
    let t = Tmp::new("dnsdown");
    let kora = open_at(&t, T0);
    let k = enrol(&kora, "DV-4", T0);
    let dns = dns_line(T0);
    let mut b = batch_of(
        "DV-4",
        "b-first",
        vec![dns.clone(), net_sample(T0, true, false)],
        vec![],
        T0,
    );
    b.would_haves = own_copy(&dns);
    assert_eq!(post(&kora, &k, &b, T0).status, 200);
    assert!(listed(&kora, "dns_failing").is_empty(), "one sample");
    // the server restarts in the middle: the line and the count are kept
    drop(kora);
    let kora = open_at(&t, T0 + MIN);
    for n in 1..6 {
        let at = T0 + n * 2 * MIN;
        send(&kora, &k, "DV-4", vec![net_sample(at, true, false)], at);
    }
    let rows = listed(&kora, "dns_failing");
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["copies"], 2, "paired with the device's: {rows:?}");
    assert_eq!(listed(&kora, "open_ticket").len(), 1);
}

#[test]
fn a_gateway_and_dns_down_for_ten_minutes_is_said_as_the_gateway() {
    let t = Tmp::new("gwdown");
    let kora = open_at(&t, T0);
    let k = enrol(&kora, "DV-4", T0);
    send(
        &kora,
        &k,
        "DV-4",
        vec![gateway_line(T0), dns_line(T0), net_sample(T0, false, false)],
        T0,
    );
    for n in 1..4 {
        let at = T0 + n * 2 * MIN;
        send(&kora, &k, "DV-4", vec![net_sample(at, false, false)], at);
    }
    assert!(listed(&kora, "open_ticket").is_empty());
    drop(kora);
    let kora = open_at(&t, T0 + 7 * MIN);
    for n in 4..8 {
        let at = T0 + n * 2 * MIN;
        send(&kora, &k, "DV-4", vec![net_sample(at, false, false)], at);
    }
    // long past the grouping window it is still the one open problem
    kora.with_real_mut(|e| e.close_stale(T0 + 2 * HOUR));
    assert_eq!(open_incidents(&kora), 1);
    let rows = listed(&kora, "open_ticket");
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(said(&rows[0]).contains("gateway does not answer"));
    assert!(listed(&kora, "dns_failing").is_empty());
    let back = T0 + 2 * HOUR + MIN;
    send(&kora, &k, "DV-4", vec![net_sample(back, true, true)], back);
    assert_eq!(open_incidents(&kora), 0);
}

// ---- 3: one unit failing again and again ----

const UPDATER: &str = "flynnos-tentacle-fleet.service";

fn unit_line(unit: &str, at: i64) -> Event {
    let msg = format!("{unit}: Failed with result 'exit-code'.");
    Event::new("DV-4", Source::Systemd, at, Severity::Error, msg).with_unit(unit)
}

/// The unit fails at each run, and the device suggests for it each time too.
fn runs(kora: &Kora, k: &Ed25519KeyPair, unit: &str, from: i64, n: i64) {
    for i in 0..n {
        let at = from + i * 30 * MIN;
        let e = unit_line(unit, at);
        let mut b = batch_of("DV-4", &format!("b-{at}"), vec![e.clone()], vec![], at);
        b.would_haves = own_copy(&e);
        assert_eq!(post(kora, k, &b, at).status, 200);
        kora.tick(at + 20 * MIN, None);
    }
}

#[test]
fn a_unit_failing_every_half_hour_is_one_row_that_counts_up() {
    for unit in [UPDATER, "nightly-report.service"] {
        let t = Tmp::new("unitrows");
        let kora = open_at(&t, T0);
        let k = enrol(&kora, "DV-4", T0);
        runs(&kora, &k, unit, T0, 2);
        let first = listed(&kora, "unit_failed");
        assert_eq!(first.len(), 1, "{unit}: {first:?}");
        assert_eq!(first[0]["copies"], 2, "{unit}: {first:?}");
        drop(kora);
        let kora = open_at(&t, T0 + HOUR);
        runs(&kora, &k, unit, T0 + HOUR, 4);
        let rows = listed(&kora, "unit_failed");
        assert_eq!(rows.len(), 1, "{unit}: {rows:?}");
        assert_eq!(rows[0]["id"], first[0]["id"]);
        assert_eq!(rows[0]["seen_count"], 6, "{unit}: {rows:?}");
        // over (closed, then nothing for more than eight days): a new row
        kora.tick(T0 + 4 * HOUR, None);
        runs(&kora, &k, unit, T0 + 10 * DAY, 1);
        assert_eq!(listed(&kora, "unit_failed").len(), 2, "{unit}");
    }
}

#[test]
fn with_tickets_on_every_plan_keeps_its_own_row() {
    let t = Tmp::new("actrows");
    let kora = open_at(&t, T0);
    kora.set_act_mode(true);
    let k = enrol(&kora, "DV-4", T0);
    runs(&kora, &k, UPDATER, T0, 3);
    assert_eq!(listed(&kora, "unit_failed").len(), 3);
}

// ---- 4: the examples of a repeating app ----

fn app_line(at: i64, template: &str, message: &str) -> Event {
    Event::new("DV-6", Source::Journal, at, Severity::Error, message)
        .with_unit("docker.service")
        .with_container("app_example")
        .with_template(template)
}

#[test]
fn the_examples_are_from_the_last_day_and_hold_the_error_failing_now() {
    let t = Tmp::new("examples");
    let kora = open_at(&t, T0);
    let k = enrol(&kora, "DV-6", T0);
    // five old errors, three a day in turn, for a month
    for (i, h) in (1..30 * 24).step_by(8).enumerate() {
        let at = T0 + h * HOUR;
        let n = i % 5;
        let line = app_line(at, &format!("t-{n}"), &format!("ERROR old trouble {n}"));
        send(&kora, &k, "DV-6", vec![line], at);
    }
    // then a new one every hour for a day
    for h in 30 * 24..31 * 24 {
        let at = T0 + h * HOUR;
        let line = app_line(at, "t-new", "ERROR new trouble");
        send(&kora, &k, "DV-6", vec![line], at);
    }
    let (lines, examples) = kora.with_real(|e| {
        let r = e
            .incidents()
            .find(|r| r.is_open() && r.fingerprint.starts_with("repeat:"))
            .expect("open");
        (r.count, r.events.clone())
    });
    assert_eq!(examples[0].message, "ERROR new trouble", "{examples:?}");
    let counted: u64 = examples.iter().map(|e| e.count).sum();
    assert!(counted <= lines, "{counted} of {lines}: {examples:?}");
    assert!(examples.len() <= 5);
    let rows = listed(&kora, "open_ticket");
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(said(&rows[0]).contains("ERROR new trouble"), "{rows:?}");
}

/// What a row says: its line and its evidence.
fn said(row: &serde_json::Value) -> String {
    format!("{}{}", row["issue"], row["evidence"])
}

fn open_incidents(kora: &Kora) -> usize {
    kora.with_real(|e| e.incidents().filter(|r| r.is_open()).count())
}
