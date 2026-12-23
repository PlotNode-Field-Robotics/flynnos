//! What Kora does not say twice, or at all, on synthetic data: a device off
//! on purpose and accepted settings (FT-1437), one ticket suggestion per
//! problem (FT-1436), standing lines after an agent restart, and the clock,
//! batch id and playbook window faults of FT-1569.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use kora::batch::{self, Batch};
use kora::model::REAL;
use kora::{DeviceDirectory, DeviceInfo, Kora, KoraConfig, Level, TicketJob, TicketSink};
use kora_core::Event;
use kora_core::wire::{Heartbeat, Severity, Source};
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::json;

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
            "DV-99" => ("new thing", false),
            _ => return None,
        };
        Some(DeviceInfo {
            id: id.into(),
            name: name.into(),
            ready,
        })
    }
}

#[derive(Default)]
struct Sink {
    calls: Mutex<Vec<(Option<String>, TicketJob)>>,
    next: Mutex<u32>,
}

impl TicketSink for Sink {
    fn upsert(&self, existing: Option<&str>, job: &TicketJob) -> Result<String, String> {
        self.calls
            .lock()
            .unwrap()
            .push((existing.map(str::to_string), job.clone()));
        if let Some(id) = existing {
            return Ok(id.to_string());
        }
        let mut n = self.next.lock().unwrap();
        *n += 1;
        Ok(format!("FT-{}", 900 + *n))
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

fn beat(kora: &Kora, k: &Ed25519KeyPair, device: &str, at: i64) {
    let id = format!("h-{at}");
    let b = batch_of(device, &id, vec![], vec![hb(device, 1, at)], at);
    assert_eq!(post(kora, k, &b, at).status, 200);
}

fn plans(kora: &Kora, playbook: &str) -> usize {
    kora.with_real(|e| {
        e.would_haves()
            .filter(|w| w.plan.playbook == playbook)
            .count()
    })
}

fn rows(kora: &Kora) -> Vec<serde_json::Value> {
    kora.would_haves_view(&kora::views::WouldHaveQuery {
        playbook: Some("open_ticket".into()),
        ..Default::default()
    })["would_haves"]
        .as_array()
        .unwrap()
        .clone()
}

fn open_incidents(kora: &Kora) -> usize {
    kora.with_real(|e| e.incidents().filter(|r| r.is_open()).count())
}

fn health(kora: &Kora, device: &str, at: i64) -> serde_json::Value {
    kora.health_view(at)["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["device"] == device)
        .unwrap()
        .clone()
}

fn mac(device: &str, at: i64, sev: Severity, msg: &str) -> Event {
    Event::new(device, Source::Packages, at, sev, msg).with_field("os", "macos")
}

fn setting_off(device: &str, name: &str, at: i64) -> Event {
    let msg = format!("macOS security setting {name} is off");
    mac(device, at, Severity::Warning, &msg)
        .with_field("check", "posture")
        .with_field("state", "off")
        .with_field("setting", name)
}

fn updates(device: &str, msg: &str, at: i64) -> Event {
    mac(device, at, Severity::Info, msg)
        .with_field("check", "softwareupdate")
        .with_field("state", "waiting")
}

fn failed(device: &str, at: i64, result: &str) -> Event {
    let msg = format!("x.service: Failed with result '{result}'.");
    Event::new(device, Source::Systemd, at, Severity::Error, msg).with_unit("x.service")
}

// ---- FT-1437 ----

#[test]
fn a_device_off_on_purpose_raises_nothing_and_counts_again_when_on() {
    let t = Tmp::new("offpurpose");
    // silent before it was marked: an open silence, a plan and an alert
    let kora = open(t.path(), |_| {}, T0);
    let k = enrol(&kora, "DV-4", T0);
    beat(&kora, &k, "DV-4", T0);
    kora.tick(T0 + HOUR, None);
    assert_eq!((open_incidents(&kora), kora.take_alerts()), (1, 1));
    drop(kora);
    let at = T0 + 2 * HOUR;
    let kora = open(t.path(), |c| c.off_on_purpose = vec!["DV-4".into()], at);
    assert_eq!(open_incidents(&kora), 0, "the old silence closed");
    let why = kora.with_real(|e| e.incidents().next().unwrap().cause.message.clone());
    assert!(why.contains("marked off on purpose"), "{why}");
    let before = rows(&kora).len();
    let sink = Sink::default();
    kora.set_act_mode(true);
    kora.tick(at + DAY, Some(&sink));
    assert_eq!(open_incidents(&kora), 0);
    assert_eq!(kora.take_alerts(), 0);
    assert!(sink.calls.lock().unwrap().is_empty());
    assert_eq!(rows(&kora).len(), before);
    let row = health(&kora, "DV-4", at + DAY);
    assert_eq!(row["state"], "off_on_purpose", "{row}");
    assert_eq!(row["note"], "off on purpose");
    // switched on: a device like any other
    let on = at + 2 * DAY;
    beat(&kora, &k, "DV-4", on);
    send(&kora, &k, "DV-4", vec![failed("DV-4", on, "exit-code")], on);
    assert_eq!(open_incidents(&kora), 1);
    assert_eq!(health(&kora, "DV-4", on)["state"], "trouble");
}

#[test]
fn an_accepted_setting_is_no_problem_and_another_one_still_is() {
    let t = Tmp::new("accepted");
    let kora = open(t.path(), |_| {}, T0);
    let k = enrol(&kora, "DV-4", T0);
    send(
        &kora,
        &k,
        "DV-4",
        vec![setting_off("DV-4", "firewall", T0)],
        T0,
    );
    assert_eq!(open_incidents(&kora), 1);
    drop(kora);
    let accept = |c: &mut KoraConfig| {
        c.accepted_settings
            .insert("DV-4".into(), ["firewall".to_string()].into());
    };
    let at = T0 + HOUR;
    let kora = open(t.path(), accept, at);
    assert_eq!(open_incidents(&kora), 0, "closed when the setting was read");
    let why = kora.with_real(|e| e.incidents().next().unwrap().cause.message.clone());
    assert!(why.contains("accepted in the server config"), "{why}");
    let (had, had_rows) = (plans(&kora, "mac_posture_off"), rows(&kora).len());
    // the device's own plan for it is dropped too
    let mut b = batch_of(
        "DV-4",
        "b-own",
        vec![setting_off("DV-4", "firewall", at + DAY)],
        vec![],
        at + DAY,
    );
    let mut own = kora.with_real(|e| e.would_haves().next().unwrap().plan.clone());
    own.id = "wh-own".into();
    own.at_ms = at + DAY;
    own.trigger.time_ms = at + DAY;
    b.would_haves = vec![own];
    assert_eq!(post(&kora, &k, &b, at + DAY).status, 200);
    assert_eq!(open_incidents(&kora), 0);
    assert_eq!(
        (plans(&kora, "mac_posture_off"), rows(&kora).len()),
        (had, had_rows)
    );
    // the raw event is kept
    let raw = kora::store::Store::open(&t.path().join("kora").join(REAL))
        .unwrap()
        .raw_day(&kora::store::utc_day(at + DAY));
    assert!(!raw.is_empty());
    // any other setting still counts
    let later = at + 2 * DAY;
    send(
        &kora,
        &k,
        "DV-4",
        vec![setting_off("DV-4", "filevault", later)],
        later,
    );
    assert_eq!(open_incidents(&kora), 1);
    assert_eq!(rows(&kora).len(), had_rows + 1);
    assert_eq!(
        health(&kora, "DV-4", later)["accepted_settings"],
        json!(["firewall"])
    );
}

#[test]
fn a_config_naming_a_device_with_no_record_says_so() {
    let t = Tmp::new("unknowndevice");
    let kora = open(t.path(), |c| c.off_on_purpose = vec!["DV-404".into()], T0);
    let said = kora.health_view(T0)["config_errors"].to_string();
    assert!(
        said.contains("DV-404") && said.contains("unknown device"),
        "{said}"
    );
}

// ---- FT-1436 ----

fn silence(kora: &Kora, k: &Ed25519KeyPair, at: i64) {
    beat(kora, k, "DV-4", at);
    kora.tick(at + HOUR, None);
}

#[test]
fn a_problem_that_comes_back_counts_on_its_one_suggestion() {
    let t = Tmp::new("oneticket");
    let kora = open(t.path(), |_| {}, T0);
    let k = enrol(&kora, "DV-4", T0);
    // every silence is a new incident, one suggestion
    silence(&kora, &k, T0);
    silence(&kora, &k, T0 + DAY);
    let r = rows(&kora);
    assert_eq!(r.len(), 1, "{r:?}");
    assert_eq!(r[0]["seen_count"], 2);
    assert_eq!(r[0]["last_seen_ms"], T0 + DAY + HOUR);
    // it survives a restart
    drop(kora);
    let at = T0 + 2 * DAY;
    let kora = open(t.path(), |_| {}, at);
    silence(&kora, &k, at);
    assert_eq!(rows(&kora)[0]["seen_count"], 3);
    // over (resolved, and quiet for more than eight days): a new one
    let back = at + 2 * HOUR;
    beat(&kora, &k, "DV-4", back);
    silence(&kora, &k, back + 9 * DAY);
    assert_eq!(rows(&kora).len(), 2);
}

#[test]
fn a_state_file_from_before_still_counts_repeats_on_its_row() {
    let t = Tmp::new("seedproblems");
    let kora = open(t.path(), |_| {}, T0);
    let k = enrol(&kora, "DV-4", T0);
    silence(&kora, &k, T0);
    drop(kora);
    // the present version writes no `problems`
    let path = t.path().join("kora").join(REAL).join("state.json");
    let mut state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(state.as_object_mut().unwrap().remove("problems").is_some());
    std::fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();
    let kora = open(t.path(), |_| {}, T0 + DAY);
    silence(&kora, &k, T0 + DAY);
    let r = rows(&kora);
    assert_eq!(r.len(), 1, "{r:?}");
    assert_eq!(r[0]["seen_count"], 2);
}

#[test]
fn a_failed_unit_the_next_day_and_a_changed_update_list_are_the_same_problem() {
    let t = Tmp::new("sameagain");
    let kora = open(t.path(), |_| {}, T0);
    let k = enrol(&kora, "DV-4", T0);
    send(&kora, &k, "DV-4", vec![failed("DV-4", T0, "exit-code")], T0);
    kora.tick(T0 + HOUR, None);
    let next = T0 + DAY;
    send(
        &kora,
        &k,
        "DV-4",
        vec![failed("DV-4", next, "timeout")],
        next,
    );
    assert_eq!(rows(&kora).len(), 1, "{:?}", rows(&kora));
    assert_eq!(rows(&kora)[0]["seen_count"], 2);
}

#[test]
fn the_copies_of_one_cross_device_incident_are_one_suggestion() {
    let t = Tmp::new("crossone");
    let kora = open(t.path(), |_| {}, T0);
    let a = enrol(&kora, "DV-4", T0);
    let b = enrol(&kora, "DV-13", T0);
    send(&kora, &a, "DV-4", vec![failed("DV-4", T0, "exit-code")], T0);
    let at = T0 + MIN;
    send(
        &kora,
        &b,
        "DV-13",
        vec![failed("DV-13", at, "exit-code")],
        at,
    );
    assert_eq!(rows(&kora).len(), 1, "{:?}", rows(&kora));
}

#[test]
fn a_problem_that_got_more_urgent_gets_a_new_suggestion() {
    let t = Tmp::new("rose");
    let kora = open(t.path(), |_| {}, T0);
    let k = enrol(&kora, "DV-4", T0);
    send(&kora, &k, "DV-4", vec![failed("DV-4", T0, "exit-code")], T0);
    let mut worse = failed("DV-4", T0 + MIN, "exit-code");
    worse.severity = Severity::Critical;
    send(&kora, &k, "DV-4", vec![worse], T0 + MIN);
    assert_eq!(rows(&kora).len(), 2, "{:?}", rows(&kora));
}

#[test]
fn in_act_mode_the_repeat_goes_to_the_existing_ticket() {
    let t = Tmp::new("actrepeat");
    let kora = open(t.path(), |_| {}, T0);
    kora.set_act_mode(true);
    let k = enrol(&kora, "DV-4", T0);
    let sink = Sink::default();
    send(&kora, &k, "DV-4", vec![failed("DV-4", T0, "exit-code")], T0);
    kora.tick(T0 + 1000, Some(&sink));
    kora.tick(T0 + HOUR, Some(&sink));
    // the next day, another result: another fingerprint, the same unit
    let next = T0 + DAY;
    send(
        &kora,
        &k,
        "DV-4",
        vec![failed("DV-4", next, "timeout")],
        next,
    );
    kora.tick(next + 1000, Some(&sink));
    let calls = sink.calls.lock().unwrap();
    let unit: Vec<_> = calls
        .iter()
        .filter(|(_, j)| j.body.contains("x.service"))
        .collect();
    assert_eq!(unit.len(), 2, "{calls:?}");
    assert!(
        unit[1].0.is_some(),
        "an update, not a new ticket: {calls:?}"
    );
    assert_eq!(unit[0].1.fingerprint, unit[1].1.fingerprint);
}

// ---- standing lines after an agent restart ----

#[test]
fn a_restarted_agent_saying_it_all_again_makes_no_new_plan() {
    let t = Tmp::new("restartagent");
    let kora = open(t.path(), |_| {}, T0);
    let k = enrol(&kora, "DV-4", T0);
    let say = |at: i64, waiting: &str| {
        let e = vec![
            setting_off("DV-4", "firewall", at),
            updates("DV-4", waiting, at),
        ];
        send(&kora, &k, "DV-4", e, at);
    };
    say(T0, "2 macOS update(s) waiting");
    let first = (
        plans(&kora, "mac_posture_off"),
        plans(&kora, "mac_updates_waiting"),
        rows(&kora).len(),
    );
    assert_eq!(first, (1, 1, 2));
    // long past the window, the device's agent is updated and says it again
    kora.with_real_mut(|e| e.close_stale(T0 + 3 * HOUR));
    say(T0 + 3 * HOUR, "3 macOS update(s) waiting: A, B, C");
    // the next day's reminder, and one that was not said for three days
    kora.with_real_mut(|e| e.close_stale(T0 + 23 * HOUR));
    say(T0 + 23 * HOUR, "3 macOS update(s) waiting: A, B, C");
    let now = (
        plans(&kora, "mac_posture_off"),
        plans(&kora, "mac_updates_waiting"),
        rows(&kora).len(),
    );
    assert_eq!(now, first);
    assert_eq!(open_incidents(&kora), 2);
    assert!(
        rows(&kora).iter().all(|r| r["seen_count"] == 3),
        "{:?}",
        rows(&kora)
    );
    // the daily samples end them
    let at = T0 + 24 * HOUR;
    let on = mac("DV-4", at, Severity::Info, "security posture sample")
        .with_field("check", "posture")
        .with_field("sample", "posture")
        .with_field("firewall", "on");
    let none = mac("DV-4", at, Severity::Info, "software update sample")
        .with_field("check", "softwareupdate")
        .with_field("sample", "softwareupdate")
        .with_field("available", "0");
    send(&kora, &k, "DV-4", vec![on, none], at);
    assert_eq!(open_incidents(&kora), 0);
}

// ---- FT-1569 ----

#[test]
fn a_clock_days_ahead_does_not_hold_an_incident_open() {
    let t = Tmp::new("ahead");
    let kora = open(t.path(), |_| {}, T0);
    let k = enrol(&kora, "DV-4", T0);
    let e = failed("DV-4", T0 + 5 * DAY, "exit-code");
    send(&kora, &k, "DV-4", vec![e], T0);
    assert_eq!(open_incidents(&kora), 1);
    kora.tick(T0 + 2 * HOUR, None);
    assert_eq!(open_incidents(&kora), 0);
}

#[test]
fn a_batch_whose_work_was_not_written_is_taken_again_after_a_restart() {
    let t = Tmp::new("lostbatch");
    let kora = open(t.path(), |_| {}, T0);
    let k = enrol(&kora, "DV-4", T0);
    // the incidents cannot be written, as if Kora stopped before the flush
    let blocked = t.path().join("kora").join(REAL).join("incidents.jsonl");
    std::fs::create_dir_all(&blocked).unwrap();
    let mut b = batch_of(
        "DV-4",
        "b-lost",
        vec![failed("DV-4", T0, "exit-code")],
        vec![],
        T0,
    );
    assert_eq!(post(&kora, &k, &b, T0).status, 200);
    drop(kora);
    std::fs::remove_dir_all(&blocked).unwrap();
    let at = T0 + MIN;
    let kora = open(t.path(), |_| {}, at);
    // sent again with the same id and a fresh send time
    b.sent_ms = at;
    let r = post(&kora, &k, &b, at);
    assert_eq!(r.body["duplicate"], serde_json::Value::Null, "{r:?}");
    assert_eq!(open_incidents(&kora), 1);
    // and now it is known, also after another restart
    drop(kora);
    let kora = open(t.path(), |_| {}, at + MIN);
    b.sent_ms = at + MIN;
    assert_eq!(post(&kora, &k, &b, at + MIN).body["duplicate"], true);
}

#[test]
fn a_playbooks_longer_window_holds_its_incident_and_takes_the_follow_on() {
    let t = Tmp::new("rulewindow");
    let kora = open(t.path(), |_| {}, T0);
    let k = enrol(&kora, "DV-4", T0);
    let reset = |at: i64, speed: &str| {
        let msg = format!("usb 2-1: reset {speed} USB device number 3 using xhci_hcd");
        Event::new("DV-4", Source::Kmsg, at, Severity::Error, msg).with_field("usb_port", "2-1")
    };
    send(&kora, &k, "DV-4", vec![reset(T0, "high-speed")], T0);
    // "group by usb_port for 1h": still open after the 30 minute window
    kora.with_real_mut(|e| e.close_stale(T0 + 45 * MIN));
    assert_eq!(open_incidents(&kora), 1);
    let at = T0 + 46 * MIN;
    send(&kora, &k, "DV-4", vec![reset(at, "SuperSpeed")], at);
    let all = kora.with_real(|e| e.incidents().map(|r| r.count).collect::<Vec<_>>());
    assert_eq!(all, [2], "one incident for the port");
    kora.with_real_mut(|e| e.close_stale(at + 61 * MIN));
    assert_eq!(open_incidents(&kora), 0);
}
