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
        state: None,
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

/// There are `n` rows, and one of them names all of `what`.
fn named(kora: &Kora, n: usize, what: &[&str]) {
    let all = rows(kora);
    assert_eq!(all.len(), n, "{all:?}");
    assert!(
        all.iter().any(|r| what.iter().all(|w| said(r).contains(w))),
        "no row names {what:?}: {all:?}"
    );
}

/// What a row says: its line and its evidence.
fn said(row: &serde_json::Value) -> String {
    format!("{}{}", row["issue"], row["evidence"])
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
    let note = row["note"].as_str().unwrap_or_default();
    let heard = format!(
        "listed as off on purpose, last heard at {}",
        kora::utc_time(T0)
    );
    assert!(note.starts_with(&heard), "{note}");
    // switched on: its events count, and the row says both
    let on = at + 2 * DAY;
    beat(&kora, &k, "DV-4", on);
    let note = health(&kora, "DV-4", on)["note"].to_string();
    assert!(
        note.contains("listed as off on purpose (it is on now)")
            && note.contains(&kora::utc_time(on)),
        "{note}"
    );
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
fn the_copies_of_one_cross_device_incident_add_one_row_naming_both() {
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
    named(&kora, 2, &["DV-4 x.service", "DV-13 x.service"]);
    // said again, they count and add nothing
    let later = T0 + 2 * MIN;
    send(
        &kora,
        &b,
        "DV-13",
        vec![failed("DV-13", later, "exit-code")],
        later,
    );
    assert_eq!(rows(&kora).len(), 2, "{:?}", rows(&kora));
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
    // the daily samples end them (the update list is older than a day and a
    // half by then)
    let at = T0 + 60 * HOUR;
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

// ---- review of the first version ----

fn unit_failed(device: &str, unit: &str, at: i64) -> Event {
    let msg = format!("{unit}: Failed with result 'exit-code'.");
    Event::new(device, Source::Systemd, at, Severity::Error, msg).with_unit(unit)
}

fn fail(kora: &Kora, k: &Ed25519KeyPair, device: &str, unit: &str, at: i64) {
    send(kora, k, device, vec![unit_failed(device, unit, at)], at);
}

fn disk_error(device: &str, sev: Severity, at: i64) -> Event {
    let msg = "I/O error, dev sda, sector 2048 op 0x0";
    Event::new(device, Source::Kmsg, at, sev, msg).with_field("device_path", "/dev/sda")
}

#[test]
fn other_units_on_other_devices_are_another_problem() {
    let t = Tmp::new("crosssets");
    let kora = open(t.path(), |_| {}, T0);
    let a = enrol(&kora, "DV-4", T0);
    let b = enrol(&kora, "DV-13", T0);
    let c = enrol(&kora, "DV-6", T0);
    let d = enrol(&kora, "DV-12", T0);
    fail(&kora, &a, "DV-4", "a.service", T0);
    fail(&kora, &b, "DV-13", "a.service", T0 + MIN);
    named(&kora, 2, &["DV-4 a.service", "DV-13 a.service"]);
    let next = T0 + 2 * DAY;
    kora.with_real_mut(|e| e.close_stale(next - HOUR));
    fail(&kora, &c, "DV-6", "b.service", next);
    fail(&kora, &d, "DV-12", "b.service", next + MIN);
    named(&kora, 4, &["DV-6 b.service", "DV-12 b.service"]);
    // the first set again is a repeat
    let again = T0 + 4 * DAY;
    kora.with_real_mut(|e| e.close_stale(again - HOUR));
    fail(&kora, &a, "DV-4", "a.service", again);
    fail(&kora, &b, "DV-13", "a.service", again + MIN);
    assert_eq!(rows(&kora).len(), 4, "{:?}", rows(&kora));
    // one of the second set with another device: that set is new, also when
    // its first member is itself a repeat
    let other = T0 + 6 * DAY;
    kora.with_real_mut(|e| e.close_stale(other - HOUR));
    fail(&kora, &c, "DV-6", "b.service", other);
    fail(&kora, &a, "DV-4", "b.service", other + MIN);
    named(&kora, 5, &["DV-6 b.service", "DV-4 b.service"]);
}

#[test]
fn the_second_member_of_a_cross_incident_is_named_and_counts_there() {
    let t = Tmp::new("secondmember");
    let kora = open(t.path(), |_| {}, T0);
    let a = enrol(&kora, "DV-4", T0);
    let b = enrol(&kora, "DV-13", T0);
    fail(&kora, &a, "DV-4", "a.service", T0);
    fail(&kora, &b, "DV-13", "b.service", T0 + MIN);
    named(&kora, 2, &["DV-4 a.service", "DV-13 b.service"]);
    // later, each alone: one has its own row, the other the cross row
    let next = T0 + 2 * DAY;
    kora.with_real_mut(|e| e.close_stale(next - HOUR));
    fail(&kora, &a, "DV-4", "a.service", next);
    fail(&kora, &b, "DV-13", "b.service", next + HOUR);
    assert_eq!(rows(&kora).len(), 2, "{:?}", rows(&kora));
}

#[test]
fn a_disk_that_starts_failing_beside_a_held_one_is_named() {
    let t = Tmp::new("diskjoins");
    let kora = open(t.path(), |_| {}, T0);
    let a = enrol(&kora, "DV-4", T0);
    let b = enrol(&kora, "DV-13", T0);
    // DV-4's disk since this morning, held open by its playbook's window
    for n in 0..4 {
        let at = T0 + n * 50 * MIN;
        let e = disk_error("DV-4", Severity::Error, at);
        send(&kora, &a, "DV-4", vec![e], at);
    }
    assert_eq!(rows(&kora).len(), 1, "{:?}", rows(&kora));
    let at = T0 + 160 * MIN;
    let e = disk_error("DV-13", Severity::Error, at);
    send(&kora, &b, "DV-13", vec![e], at);
    named(&kora, 2, &["DV-4 ", "DV-13 disk_io_errors"]);
}

#[test]
fn a_third_device_joining_an_open_cross_incident_is_named_once() {
    let t = Tmp::new("thirdjoins");
    let kora = open(t.path(), |_| {}, T0);
    let a = enrol(&kora, "DV-4", T0);
    let b = enrol(&kora, "DV-13", T0);
    let c = enrol(&kora, "DV-6", T0);
    fail(&kora, &a, "DV-4", "a.service", T0);
    fail(&kora, &b, "DV-13", "a.service", T0 + MIN);
    fail(&kora, &c, "DV-6", "c.service", T0 + 5 * MIN);
    named(
        &kora,
        2,
        &["DV-4 a.service", "DV-13 a.service", "DV-6 c.service"],
    );
    fail(&kora, &c, "DV-6", "c.service", T0 + 6 * MIN);
    assert_eq!(rows(&kora).len(), 2, "{:?}", rows(&kora));
}

/// A state file from before standing lines were conditions: the incident
/// was grouped by its line, and its plan was keyed by the setting.
#[test]
fn a_setting_already_off_before_the_update_gets_no_second_row() {
    let t = Tmp::new("oldsetting");
    let kora = open(t.path(), |_| {}, T0);
    let k = enrol(&kora, "DV-4", T0);
    send(
        &kora,
        &k,
        "DV-4",
        vec![setting_off("DV-4", "firewall", T0)],
        T0,
    );
    assert_eq!(rows(&kora).len(), 1);
    drop(kora);
    let dir = t.path().join("kora").join(REAL);
    let incidents = dir.join("incidents.jsonl");
    let old = std::fs::read_to_string(&incidents)
        .unwrap()
        .replace("cond:DV-4:mac_posture_off:firewall", "dev:DV-4:fp-old");
    std::fs::write(&incidents, old).unwrap();
    let path = dir.join("state.json");
    let mut state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(state.as_object_mut().unwrap().remove("problems").is_some());
    std::fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();
    let at = T0 + HOUR;
    let kora = open(t.path(), |_| {}, at);
    send(
        &kora,
        &k,
        "DV-4",
        vec![setting_off("DV-4", "firewall", at)],
        at,
    );
    assert_eq!(rows(&kora).len(), 1, "{:?}", rows(&kora));
}

#[test]
fn a_users_unit_is_not_the_system_unit_of_the_same_name() {
    let t = Tmp::new("unitscope");
    let kora = open(t.path(), |_| {}, T0);
    let k = enrol(&kora, "DV-4", T0);
    let crashed = |scope: &str, at: i64| {
        let msg = "supervise-daemon: x.service crashed";
        Event::new("DV-4", Source::Journal, at, Severity::Error, msg)
            .with_unit("x.service")
            .with_field("unit_scope", scope)
    };
    send(&kora, &k, "DV-4", vec![crashed("system", T0)], T0);
    let next = T0 + DAY;
    kora.with_real_mut(|e| e.close_stale(next - HOUR));
    send(&kora, &k, "DV-4", vec![crashed("user:1000", next)], next);
    assert_eq!(rows(&kora).len(), 2, "{:?}", rows(&kora));
}

#[test]
fn a_member_held_open_speaks_for_itself_once_the_cross_incident_closed() {
    let t = Tmp::new("heldcross");
    let kora = open(t.path(), |_| {}, T0);
    let a = enrol(&kora, "DV-4", T0);
    let b = enrol(&kora, "DV-13", T0);
    let say = |k: &Ed25519KeyPair, device: &str, sev: Severity, at: i64| {
        send(&kora, k, device, vec![disk_error(device, sev, at)], at);
    };
    say(&a, "DV-4", Severity::Error, T0);
    say(&b, "DV-13", Severity::Error, T0 + MIN);
    assert_eq!(rows(&kora).len(), 2, "{:?}", rows(&kora));
    let seen = |kora: &Kora| {
        rows(kora)
            .iter()
            .filter(|r| said(r).contains("DV-13 disk_io_errors"))
            .map(|r| r["seen_count"].as_u64().unwrap_or(0))
            .sum::<u64>()
    };
    // the cross incident closes, the members are held for an hour
    kora.with_real_mut(|e| e.close_stale(T0 + 45 * MIN));
    assert_eq!(open_incidents(&kora), 2);
    let before = seen(&kora);
    say(&b, "DV-13", Severity::Critical, T0 + 46 * MIN);
    assert_eq!(seen(&kora), before + 1, "{:?}", rows(&kora));
}

#[test]
fn an_incident_held_open_keeps_its_highest_severity() {
    let t = Tmp::new("heldseverity");
    let kora = open(t.path(), |_| {}, T0);
    let k = enrol(&kora, "DV-4", T0);
    let e = disk_error("DV-4", Severity::Critical, T0);
    send(&kora, &k, "DV-4", vec![e], T0);
    kora.with_real_mut(|e| e.close_stale(T0 + 45 * MIN));
    let at = T0 + 46 * MIN;
    let e = disk_error("DV-4", Severity::Error, at);
    send(&kora, &k, "DV-4", vec![e], at);
    let all = kora.with_real(|e| e.incidents().map(|r| r.severity).collect::<Vec<_>>());
    assert_eq!(all, [Severity::Critical]);
}

#[test]
fn an_updates_line_the_list_showed_is_not_closed_by_a_count_of_none() {
    let t = Tmp::new("listed");
    let kora = open(t.path(), |_| {}, T0);
    let k = enrol(&kora, "DV-4", T0);
    let list = updates("DV-4", "1 macOS update(s) waiting: A", T0);
    send(&kora, &k, "DV-4", vec![list], T0);
    // the preferences have no count, which the agent sends as 0
    let none = |at: i64| {
        mac("DV-4", at, Severity::Info, "software update sample")
            .with_field("check", "softwareupdate")
            .with_field("sample", "softwareupdate")
            .with_field("available", "0")
    };
    send(&kora, &k, "DV-4", vec![none(T0 + HOUR)], T0 + HOUR);
    assert_eq!(open_incidents(&kora), 1);
    let later = T0 + 40 * HOUR;
    send(&kora, &k, "DV-4", vec![none(later)], later);
    assert_eq!(open_incidents(&kora), 0);
}

#[test]
fn a_server_clock_behind_at_the_start_leaves_stored_times_alone() {
    let t = Tmp::new("behind");
    let kora = open(t.path(), |_| {}, T0);
    let k = enrol(&kora, "DV-4", T0);
    fail(&kora, &k, "DV-4", "a.service", T0);
    drop(kora);
    let kora = open(t.path(), |_| {}, T0 - HOUR);
    let last = kora.with_real(|e| e.incidents().map(|r| r.last_ms).collect::<Vec<_>>());
    assert_eq!(last, [T0]);
}

/// `n` devices from DV-20 on, each failing its unit, `gap` apart from `at`.
fn join(kora: &Kora, keys: &[Ed25519KeyPair], from: usize, to: usize, at: i64, gap: i64) {
    for (n, k) in keys.iter().enumerate().take(to).skip(from) {
        let device = format!("DV-{}", 20 + n);
        fail(kora, k, &device, "x.service", at + n as i64 * gap);
    }
}

fn enrol_nodes(kora: &Kora, n: usize) -> Vec<Ed25519KeyPair> {
    (0..n)
        .map(|n| enrol(kora, &format!("DV-{}", 20 + n), T0))
        .collect()
}

fn cross_row(kora: &Kora) -> serde_json::Value {
    rows(kora)
        .into_iter()
        .find(|r| said(r).contains("devices"))
        .expect("a cross-device row")
}

#[test]
fn eight_devices_joining_one_cause_make_two_rows_across_a_restart() {
    let t = Tmp::new("eightjoin");
    let kora = open(t.path(), |_| {}, T0);
    let keys = enrol_nodes(&kora, 8);
    join(&kora, &keys, 0, 4, T0, 30_000);
    assert_eq!(rows(&kora).len(), 2, "{:?}", rows(&kora));
    drop(kora);
    let kora = open(t.path(), |_| {}, T0 + 2 * MIN);
    join(&kora, &keys, 4, 8, T0, 30_000);
    let all: Vec<String> = (20..28).map(|n| format!("DV-{n} x.service")).collect();
    let all: Vec<&str> = all.iter().map(String::as_str).collect();
    named(&kora, 2, &all);
    let row = cross_row(&kora);
    assert!(said(&row).contains("on 8 devices"), "{row}");
    assert_eq!(row["seen_count"], 7, "{row}");
    // read back from the files, the same
    let before = rows(&kora);
    drop(kora);
    let kora = open(t.path(), |_| {}, T0 + 5 * MIN);
    assert_eq!(rows(&kora), before);
}

#[test]
fn a_scored_cross_row_is_not_changed_by_a_new_member() {
    let t = Tmp::new("scoredcross");
    let kora = open(t.path(), |_| {}, T0);
    let keys = enrol_nodes(&kora, 3);
    join(&kora, &keys, 0, 2, T0, MIN);
    let row = cross_row(&kora);
    let mark: kora::model::Mark = serde_json::from_value(json!({
        "ns": "real", "target": row["id"], "verdict": "noise", "by": "tester", "at_ms": T0 + MIN,
    }))
    .unwrap();
    kora.with_real_mut(|e| e.add_mark(mark)).unwrap();
    join(&kora, &keys, 2, 3, T0, MIN);
    named(&kora, 3, &["DV-20 x.service", "DV-22 x.service"]);
    let old = rows(&kora)
        .into_iter()
        .find(|r| r["id"] == row["id"])
        .unwrap();
    assert!(!said(&old).contains("DV-22"), "{old}");
}

#[test]
fn twenty_members_are_all_in_the_evidence() {
    let t = Tmp::new("twenty");
    let kora = open(t.path(), |_| {}, T0);
    let keys = enrol_nodes(&kora, 20);
    join(&kora, &keys, 0, 20, T0, 5_000);
    assert_eq!(rows(&kora).len(), 2, "{:?}", rows(&kora));
    let row = cross_row(&kora);
    let evidence = row["evidence"].to_string();
    for n in 20..40 {
        assert!(
            evidence.contains(&format!("DV-{n} x.service")),
            "{n}: {row}"
        );
    }
    assert!(row["issue"].to_string().len() < 200, "{row}");
}

#[test]
fn the_same_line_for_another_disk_is_another_problem() {
    let t = Tmp::new("sdasdb");
    let kora = open(t.path(), |_| {}, T0);
    let k = enrol(&kora, "DV-4", T0);
    let on = |disk: &str, at: i64| {
        let msg = "I/O error, dev sdX, sector 2048 op 0x0";
        Event::new("DV-4", Source::Kmsg, at, Severity::Error, msg).with_field("device_path", disk)
    };
    send(&kora, &k, "DV-4", vec![on("/dev/sda", T0)], T0);
    assert_eq!(rows(&kora).len(), 1, "{:?}", rows(&kora));
    let at = T0 + 3 * HOUR;
    kora.with_real_mut(|e| e.close_stale(at - MIN));
    send(&kora, &k, "DV-4", vec![on("/dev/sdb", at)], at);
    assert_eq!(rows(&kora).len(), 2, "{:?}", rows(&kora));
}

#[test]
fn in_act_mode_a_third_device_goes_on_the_tickets_there_are() {
    let t = Tmp::new("actthird");
    let kora = open(t.path(), |_| {}, T0);
    kora.set_act_mode(true);
    let keys = enrol_nodes(&kora, 3);
    let sink = Sink::default();
    join(&kora, &keys, 0, 2, T0, MIN);
    kora.tick(T0 + MIN + 1000, Some(&sink));
    let tickets = |sink: &Sink| {
        sink.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(id, _)| id.is_none())
            .count()
    };
    let before = tickets(&sink);
    join(&kora, &keys, 2, 3, T0, MIN);
    kora.tick(T0 + 2 * MIN + 1000, Some(&sink));
    assert_eq!(tickets(&sink), before, "no second ticket");
    let calls = sink.calls.lock().unwrap();
    assert!(
        calls.iter().any(
            |(id, j)| id.is_some() && j.comment.as_deref().is_some_and(|c| c.contains("DV-22"))
        ),
        "{calls:?}"
    );
}

// ---------- an app that keeps failing (FT-1850) ----------

/// One line of a container, as the Tentacle sends a Home Assistant app's.
fn app_line(at: i64, template: &str, message: &str) -> Event {
    Event::new("DV-6", Source::Journal, at, Severity::Error, message)
        .with_unit("docker.service")
        .with_container("app_example")
        .with_template(template)
}

/// A few lines of one failing app, all their templates together.
fn failing(at: i64) -> Vec<Event> {
    vec![
        app_line(
            at,
            "t-a",
            "17:15:32 ERROR [main] 1 exceptions occurred fetching packs",
        ),
        app_line(
            at,
            "t-b",
            "17:15:32 ERROR [sampling] pack_0 error (#1): TimeoutError",
        ),
        app_line(
            at,
            "t-c",
            "17:15:32 ERROR [sampling] Stack: Traceback (most recent call last):",
        ),
        app_line(at, "t-d", "EOFError"),
    ]
}

/// The suggestions about repeating app errors.
fn repeat_rows(kora: &Kora) -> Vec<(String, u64)> {
    kora.with_real(|e| {
        e.would_haves()
            .filter(|w| w.plan.playbook == "open_ticket" && w.plan.key.starts_with("repeat:"))
            .map(|w| {
                let seen = e.problem_of(&w.plan.id).map_or(0, |p| p.count);
                (w.plan.explain.clone(), seen)
            })
            .collect()
    })
}

fn open_with_prefix(kora: &Kora, prefix: &str) -> usize {
    kora.with_real(|e| {
        e.incidents()
            .filter(|r| r.is_open() && r.fingerprint.starts_with(prefix))
            .count()
    })
}

/// Send `lines(t)` four times an hour in the given hours after `T0`.
fn replay(
    kora: &Kora,
    k: &Ed25519KeyPair,
    hours: impl IntoIterator<Item = i64>,
    lines: impl Fn(i64) -> Vec<Event>,
) {
    for h in hours {
        for m in [5, 20, 35, 50] {
            let at = T0 + h * HOUR + m * MIN;
            send(kora, k, "DV-6", lines(at), at);
        }
    }
}

#[test]
fn an_app_failing_for_31_hours_is_one_suggestion_across_a_restart_and_closes() {
    let dir = Tmp::new("repeat");
    let kora = open(dir.path(), |_| {}, T0);
    let k = enrol(&kora, "DV-6", T0);
    replay(&kora, &k, 1..16, failing);
    assert!(
        repeat_rows(&kora).is_empty(),
        "15 hours are not yet most of a day"
    );
    replay(&kora, &k, 16..21, failing);
    let before = repeat_rows(&kora);
    assert_eq!(before.len(), 1, "{before:?}");
    let since = kora::utc_time(T0 + HOUR + 5 * MIN);
    let words = format!("app_example began logging errors in most hours at {since} UTC");
    assert!(before[0].0.contains(&words), "{before:?}");
    // three lines that call themselves errors, four times an hour, 20 hours
    assert_eq!(before[0].1, 3 * 4 * 20, "the row counts lines");

    drop(kora);
    let kora = open(dir.path(), |_| {}, T0 + 20 * HOUR + 58 * MIN);
    replay(&kora, &k, 21..32, failing);
    let after = repeat_rows(&kora);
    assert_eq!(after.len(), 1, "{after:?}");
    assert!(
        after[0].1 > before[0].1,
        "it counts up: {before:?} {after:?}"
    );
    assert_eq!(open_with_prefix(&kora, "repeat:"), 1);
    // FT-336: the id a list shows (`rinc-...`) opens with get @kora/<id>
    let listed = kora
        .with_real(|e| {
            e.incidents()
                .find(|r| r.fingerprint.starts_with("repeat:"))
                .map(|r| r.id.clone())
        })
        .expect("listed");
    let one = kora.mcp_view(&listed, T0 + 32 * HOUR).expect("opens");
    assert_eq!(one["id"], serde_json::json!(listed));

    assert_eq!(after[0].0, before[0].0, "the words do not change");

    // the last line is in hour 31: three of the last 24 hours at +52, two at +54
    kora.tick(T0 + 52 * HOUR + 50 * MIN, None);
    assert_eq!(open_with_prefix(&kora, "repeat:"), 1, "three hours left");
    kora.tick(T0 + 53 * HOUR + 50 * MIN, None);
    assert_eq!(open_with_prefix(&kora, "repeat:"), 0);
    assert_eq!(repeat_rows(&kora).len(), 1);
}

/// The one repeating incident that is open: since when, and how many lines.
fn open_repeat(kora: &Kora) -> Option<(i64, u64)> {
    kora.with_real(|e| {
        e.incidents()
            .find(|r| r.is_open() && r.fingerprint.starts_with("repeat:"))
            .map(|r| (r.opened_ms, r.count))
    })
}

fn one_error(at: i64) -> Vec<Event> {
    vec![app_line(at, "t-a", "17:15:32 ERROR [main] fetch failed")]
}

#[test]
fn since_when_and_the_count_are_those_of_the_present_run() {
    let dir = Tmp::new("repeat-run");
    let kora = open(dir.path(), |_| {}, T0);
    let k = enrol(&kora, "DV-6", T0);
    // one error every 23 hours for three weeks, then it fails every hour
    for n in 0..22 {
        let at = T0 + HOUR + n * 23 * HOUR;
        let line = if n == 0 {
            vec![app_line(at, "t-old", "17:15:32 ERROR [main] old trouble")]
        } else {
            one_error(at)
        };
        send(&kora, &k, "DV-6", line, at);
    }
    let start = 21 * 24;
    replay(&kora, &k, start..start + 20, one_error);
    let (since, lines) = open_repeat(&kora).expect("open");
    assert!(since >= T0 + 20 * DAY, "not three weeks back: {since}");
    assert!(lines <= 4 * 20 + 1, "{lines}");
    let old = kora.with_real(|e| {
        e.incidents()
            .filter(|r| r.is_open())
            .flat_map(|r| r.events.iter())
            .any(|ev| ev.message.contains("old trouble"))
    });
    assert!(!old, "an example from a run that is over");
}

#[test]
fn a_run_that_never_thinned_is_reported_from_the_window() {
    let dir = Tmp::new("repeat-thrice");
    let kora = open(dir.path(), |_| {}, T0);
    let k = enrol(&kora, "DV-6", T0);
    // three times a day for 30 days, then every hour
    let start = 30 * 24;
    for h in (1..start).step_by(8) {
        let at = T0 + h * HOUR;
        send(&kora, &k, "DV-6", one_error(at), at);
    }
    assert!(repeat_rows(&kora).is_empty());
    replay(&kora, &k, start..start + 20, one_error);
    let (since, lines) = open_repeat(&kora).expect("open");
    assert!(since >= T0 + (start - 24) * HOUR, "{since}");
    assert!(lines <= 4 * 20 + 2, "{lines}");
    let rows = repeat_rows(&kora);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].1, lines, "the row counts the same lines");
    let words = format!("in most hours at {} UTC", kora::utc_time(since));
    assert!(rows[0].0.contains(&words), "{rows:?}");
}

#[test]
fn a_stray_line_a_day_cannot_hold_it_open_and_a_return_counts_on_the_row() {
    let dir = Tmp::new("repeat-stray");
    let kora = open(dir.path(), |_| {}, T0);
    let k = enrol(&kora, "DV-6", T0);
    replay(&kora, &k, 1..20, one_error);
    assert_eq!(open_with_prefix(&kora, "repeat:"), 1);
    let first = repeat_rows(&kora);
    // one line every 23 hours is never 24 quiet hours
    for day in 1..5 {
        let at = T0 + 19 * HOUR + day * 23 * HOUR;
        send(&kora, &k, "DV-6", one_error(at), at);
        kora.tick(at + MIN, None);
        assert_eq!(open_with_prefix(&kora, "repeat:"), 0, "day {day}");
    }
    // it takes most of a day again, and it is the same row
    replay(&kora, &k, 120..133, one_error);
    kora.tick(T0 + 133 * HOUR, None);
    assert_eq!(open_with_prefix(&kora, "repeat:"), 0, "14 hours");
    replay(&kora, &k, 133..140, one_error);
    kora.tick(T0 + 140 * HOUR, None);
    assert_eq!(open_with_prefix(&kora, "repeat:"), 1);
    let rows = repeat_rows(&kora);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(rows[0].1 > first[0].1, "{first:?} {rows:?}");
}

#[test]
fn lines_held_back_for_days_raise_nothing_about_the_past() {
    let dir = Tmp::new("repeat-late");
    let kora = open(dir.path(), |_| {}, T0);
    let k = enrol(&kora, "DV-6", T0);
    // 20 hours of errors, all sent two days later
    let late = T0 + 68 * HOUR;
    for h in 1..21 {
        send(&kora, &k, "DV-6", one_error(T0 + h * HOUR), late + h * MIN);
    }
    assert!(repeat_rows(&kora).is_empty());
    assert_eq!(open_with_prefix(&kora, "repeat:"), 0);
}

#[test]
fn a_burst_or_a_few_scattered_hours_say_nothing() {
    let dir = Tmp::new("repeat-none");
    let kora = open(dir.path(), |_| {}, T0);
    let k = enrol(&kora, "DV-6", T0);
    for i in 0..50 {
        let at = T0 + HOUR + i * MIN;
        send(&kora, &k, "DV-6", failing(at), at);
    }
    replay(&kora, &k, [5, 9, 14, 20, 26], failing);
    assert!(repeat_rows(&kora).is_empty());
    assert_eq!(open_with_prefix(&kora, "repeat:"), 0);
}

#[test]
fn lines_that_are_errors_only_by_their_stream_never_count() {
    let dir = Tmp::new("repeat-noise");
    let kora = open(dir.path(), |_| {}, T0);
    let k = enrol(&kora, "DV-6", T0);
    replay(&kora, &k, 1..32, |at| {
        let mac = Event::new(
            "DV-6",
            Source::Journal,
            at,
            Severity::Error,
            "[ERROR] sandbox: deny file-read-data",
        )
        .with_unit("com.example.cache")
        .with_field("os", "macos");
        let planned = app_line(at, "t-p", "ERROR during the update")
            .with_field(kora_core::planned::FIELD_PLANNED, "anything");
        let nameless = Event::new("DV-6", Source::Journal, at, Severity::Error, "ERROR no app")
            .with_unit("docker.service");
        vec![
            app_line(
                at,
                "t-s",
                "/package/admin/s6-overlay/libexec/preinit: info: container permissions: uid=0",
            ),
            app_line(
                at,
                "t-h",
                "Accepted publickey for root from <ip4:1> port 1 ssh2",
            ),
            mac,
            planned,
            nameless,
        ]
    });
    assert!(repeat_rows(&kora).is_empty(), "{:?}", repeat_rows(&kora));
}

#[test]
fn errors_around_a_server_start_do_not_count() {
    let dir = Tmp::new("repeat-start");
    let mut kora = open(dir.path(), |_| {}, T0);
    let k = enrol(&kora, "DV-6", T0);
    for h in 1..32 {
        let at = T0 + h * HOUR;
        drop(kora);
        kora = open(dir.path(), |_| {}, at);
        send(&kora, &k, "DV-6", failing(at - MIN), at + MIN);
    }
    assert!(repeat_rows(&kora).is_empty());
}

// ---------- Home Assistant Supervisor issues (FT-1851) ----------

fn supervisor_sample(at: i64, issues: &str, unhealthy: &str) -> Event {
    Event::new("DV-6", Source::App, at, Severity::Info, "supervisor sample")
        .with_field("sample", "supervisor")
        .with_field("open_issues", issues)
        .with_field("open_unhealthy", unhealthy)
        .with_field("open_unsupported", "")
}

fn supervisor_rows(kora: &Kora) -> Vec<String> {
    kora.with_real(|e| {
        e.would_haves()
            .filter(|w| w.plan.playbook == "open_ticket" && w.plan.key.contains(":ha_supervisor:"))
            .map(|w| w.plan.explain.clone())
            .collect()
    })
}

#[test]
fn home_assistant_updates_waiting_are_one_line_until_there_are_none() {
    let dir = Tmp::new("haupdates");
    let kora = open(dir.path(), |_| {}, T0);
    let k = enrol(&kora, "DV-6", T0);
    let say = |n: i64, updates: &str, healthy: bool| {
        let mut e = supervisor_sample(T0 + n * HOUR, "", "").with_field("updates", updates);
        if healthy {
            e = e.with_field("healthy", "true");
        }
        send(&kora, &k, "DV-6", vec![e], T0 + n * HOUR);
    };
    let titles = || {
        kora.with_real(|e| {
            e.incidents()
                .filter(|r| r.is_open())
                .map(|r| r.title.clone())
                .collect::<Vec<_>>()
        })
    };
    say(0, "0", true);
    assert!(titles().is_empty());
    say(1, "2", true);
    say(2, "2", true);
    assert_eq!(titles(), ["DV-6: 2 Home Assistant updates waiting"]);
    say(3, "1", true);
    assert_eq!(titles(), ["DV-6: 1 Home Assistant update waiting"]);
    // nothing read: the count of none proves nothing
    say(4, "0", false);
    assert_eq!(titles().len(), 1);
    say(5, "0", true);
    assert!(titles().is_empty());
}

#[test]
fn a_stale_update_count_keeps_the_line_and_says_so() {
    let dir = Tmp::new("haupstale");
    let kora = open(dir.path(), |_| {}, T0);
    let k = enrol(&kora, "DV-6", T0);
    let say = |n: i64, updates: Option<&str>, stale: bool| {
        let mut e = supervisor_sample(T0 + n * HOUR, "", "").with_field("healthy", "true");
        if let Some(u) = updates {
            e = e.with_field("updates", u);
        }
        if stale {
            e = e.with_field("updates_stale", "true");
        }
        send(&kora, &k, "DV-6", vec![e], T0 + n * HOUR);
    };
    let titles = || {
        kora.with_real(|e| {
            e.incidents()
                .filter(|r| r.is_open())
                .map(|r| r.title.clone())
                .collect::<Vec<_>>()
        })
    };
    let marked = "DV-6: 2 Home Assistant updates waiting (last known; not read this time)";
    say(1, Some("2"), false);
    // a partial read sends the last known count, marked
    say(2, Some("2"), true);
    assert_eq!(titles(), [marked]);
    say(3, Some("2"), false);
    assert_eq!(titles(), ["DV-6: 2 Home Assistant updates waiting"]);
    // no count at all, or a stale none: the line stays, marked once
    say(4, None, true);
    say(5, Some("0"), true);
    assert_eq!(titles(), [marked]);
    // a real drop to none
    say(6, Some("0"), false);
    assert!(titles().is_empty());
}

/// A read that keeps failing is still a report: the line is not closed as
/// "no longer reported" after a day and a half of the device's heartbeats.
#[test]
fn regression_2014_an_unread_update_count_never_closes_the_line() {
    let dir = Tmp::new("haupunread");
    let kora = open(dir.path(), |_| {}, T0);
    let k = enrol(&kora, "DV-6", T0);
    let say = |at: i64, updates: Option<&str>, stale: bool| {
        let mut e = supervisor_sample(at, "", "");
        if let Some(u) = updates {
            e = e.with_field("updates", u);
        }
        if stale {
            e = e.with_field("updates_stale", "true");
        }
        send(&kora, &k, "DV-6", vec![e], at);
    };
    say(T0, Some("2"), false);
    // 40 hours of heartbeats, every ten minutes; no count is ever read again:
    // first no count at all, then an older Tentacle's 0 without "healthy"
    for i in 1..=240 {
        let at = T0 + i * HOUR / 6;
        beat(&kora, &k, "DV-6", at);
        if i % 6 == 0 {
            if i <= 120 {
                say(at + 1, None, true);
            } else {
                say(at + 1, Some("0"), false);
            }
        }
    }
    let open = kora.with_real(|e| e.incidents().filter(|r| r.is_open()).count());
    assert_eq!(open, 1);
}

const SUPERVISOR_PREFIX: &str = "cond:DV-6:ha_supervisor:";
const RPI: &str = "rpi_firmware_update_blocked";

#[test]
fn a_supervisor_issue_is_one_row_until_the_supervisor_drops_it() {
    let dir = Tmp::new("supervisor");
    let kora = open(dir.path(), |_| {}, T0);
    let k = enrol(&kora, "DV-6", T0);
    let at = |n: i64| T0 + n * HOUR;
    send(
        &kora,
        &k,
        "DV-6",
        vec![supervisor_sample(at(1), RPI, "")],
        at(1),
    );
    send(
        &kora,
        &k,
        "DV-6",
        vec![supervisor_sample(at(2), RPI, "")],
        at(2),
    );
    // the agent (and the server) start again and it is still there
    drop(kora);
    let kora = open(dir.path(), |_| {}, at(3));
    send(
        &kora,
        &k,
        "DV-6",
        vec![supervisor_sample(at(3), RPI, "")],
        at(3),
    );
    let rows = supervisor_rows(&kora);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(
        rows[0].contains("cannot update the Raspberry Pi firmware"),
        "{rows:?}"
    );
    assert_eq!(open_with_prefix(&kora, SUPERVISOR_PREFIX), 1);

    // an older Tentacle's sample has no list: nothing changes
    let old = Event::new(
        "DV-6",
        Source::App,
        at(4),
        Severity::Info,
        "supervisor sample",
    )
    .with_field("sample", "supervisor");
    send(&kora, &k, "DV-6", vec![old], at(4));
    assert_eq!(open_with_prefix(&kora, SUPERVISOR_PREFIX), 1);

    send(
        &kora,
        &k,
        "DV-6",
        vec![supervisor_sample(at(5), "", "")],
        at(5),
    );
    assert_eq!(open_with_prefix(&kora, SUPERVISOR_PREFIX), 0);
    assert_eq!(supervisor_rows(&kora).len(), 1);
}

#[test]
fn two_supervisor_types_are_two_rows_and_one_gone_while_off_closes() {
    let dir = Tmp::new("supervisor-two");
    let kora = open(dir.path(), |_| {}, T0);
    let k = enrol(&kora, "DV-6", T0);
    let both = format!("free_space {RPI}");
    let at = T0 + HOUR;
    send(
        &kora,
        &k,
        "DV-6",
        vec![supervisor_sample(at, &both, "docker")],
        at,
    );
    let rows = supervisor_rows(&kora);
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert!(
        rows.iter()
            .any(|r| r.contains("free_space (Kora does not know")),
        "{rows:?}"
    );
    assert!(
        rows.iter().any(|r| r.contains("unhealthy: docker")),
        "{rows:?}"
    );

    // days later the agent is back: only one issue is listed, and no
    // "cleared" line was ever sent for the rest
    let later = T0 + 72 * HOUR;
    send(
        &kora,
        &k,
        "DV-6",
        vec![supervisor_sample(later, RPI, "")],
        later,
    );
    assert_eq!(open_with_prefix(&kora, SUPERVISOR_PREFIX), 1);
}

#[test]
fn a_held_supervisor_sample_neither_closes_nor_reopens() {
    let dir = Tmp::new("supervisor-late");
    let kora = open(dir.path(), |_| {}, T0);
    let k = enrol(&kora, "DV-6", T0);
    let at = |n: i64| T0 + n * HOUR;
    let sample = |kora: &Kora, time: i64, issues: &str, sent: i64| {
        send(
            kora,
            &k,
            "DV-6",
            vec![supervisor_sample(time, issues, "")],
            sent,
        );
    };
    sample(&kora, at(5), RPI, at(5));
    // an older one with nothing open arrives late, also after a restart
    sample(&kora, at(4), "", at(6));
    assert_eq!(open_with_prefix(&kora, SUPERVISOR_PREFIX), 1);
    drop(kora);
    let kora = open(dir.path(), |_| {}, at(7));
    sample(&kora, at(3), "", at(7));
    assert_eq!(open_with_prefix(&kora, SUPERVISOR_PREFIX), 1);
    // and an older one cannot bring back what is closed
    sample(&kora, at(8), "", at(8));
    sample(&kora, at(6), RPI, at(9));
    assert_eq!(open_with_prefix(&kora, SUPERVISOR_PREFIX), 0);
}

#[test]
fn a_clock_that_ran_ahead_once_does_not_block_later_samples() {
    let dir = Tmp::new("supervisor-ahead");
    let kora = open(dir.path(), |_| {}, T0);
    let k = enrol(&kora, "DV-6", T0);
    let at = T0 + HOUR;
    // a year ahead: taken as the time it arrived
    let ahead = supervisor_sample(at + 365 * DAY, RPI, "");
    send(&kora, &k, "DV-6", vec![ahead], at);
    assert_eq!(open_with_prefix(&kora, SUPERVISOR_PREFIX), 1);
    let next = at + MIN;
    send(
        &kora,
        &k,
        "DV-6",
        vec![supervisor_sample(next, "", "")],
        next,
    );
    assert_eq!(open_with_prefix(&kora, SUPERVISOR_PREFIX), 0);
}

// ---- FT-2014: phone notices, through `phone_tick` and a made-up phone ----

#[derive(Default)]
struct Phone {
    got: Mutex<Vec<serde_json::Value>>,
    down: std::sync::atomic::AtomicBool,
    calls: std::sync::atomic::AtomicUsize,
}

impl kora::phone::PhoneSink for Phone {
    fn send(&self, service: &str, data: &serde_json::Value) -> Result<(), String> {
        assert_eq!(service, "notify.mobile_app_test");
        self.calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if self.down.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("made-up outage".into());
        }
        self.got.lock().unwrap().push(data.clone());
        Ok(())
    }
}

impl Phone {
    fn titles(&self) -> Vec<String> {
        let got = self.got.lock().unwrap();
        got.iter()
            .map(|n| n["title"].as_str().unwrap().to_string())
            .collect()
    }
    fn calls(&self) -> usize {
        self.calls.load(std::sync::atomic::Ordering::Relaxed)
    }
}

fn phone_on(c: &mut KoraConfig) {
    c.phone = true;
    c.phone_service = Some("notify.mobile_app_test".into());
}

/// A day boundary after `T0`, so local hours are easy to say.
const MIDNIGHT: i64 = (T0 / DAY + 1) * DAY;

fn alerted(kora: &Kora) -> Vec<Option<i64>> {
    kora.with_real(|e| e.incidents().map(|r| r.alerted_ms).collect())
}

fn disk_trouble(kora: &Kora, at: i64) {
    let k = enrol(kora, "DV-4", at);
    send(
        kora,
        &k,
        "DV-4",
        vec![disk_error("DV-4", Severity::Error, at)],
        at,
    );
}

#[test]
fn with_the_phone_off_nothing_is_sent() {
    let t = Tmp::new("phoneoff");
    let kora = open(t.path(), |_| {}, MIDNIGHT);
    let noon = MIDNIGHT + 12 * HOUR;
    disk_trouble(&kora, noon);
    let phone = Phone::default();
    kora.phone_tick(noon, &phone);
    assert_eq!(phone.calls(), 0);
    assert_eq!(alerted(&kora), [None]);
}

#[test]
fn a_notice_taken_is_marked_and_not_sent_again_after_a_restart() {
    let t = Tmp::new("phonerestart");
    let kora = open(t.path(), phone_on, MIDNIGHT);
    let noon = MIDNIGHT + 12 * HOUR;
    disk_trouble(&kora, noon);
    let phone = Phone::default();
    kora.phone_tick(noon, &phone);
    assert_eq!(phone.titles(), ["bench: disk trouble"]);
    assert_eq!(alerted(&kora), [Some(noon)]);
    drop(kora);
    let kora = open(t.path(), phone_on, noon + MIN);
    kora.phone_tick(noon + 2 * MIN, &phone);
    assert_eq!(phone.calls(), 1);
}

#[test]
fn an_unconfirmed_send_marks_nothing_and_is_tried_again_later() {
    let t = Tmp::new("phonefail");
    let kora = open(t.path(), phone_on, MIDNIGHT);
    let noon = MIDNIGHT + 12 * HOUR;
    disk_trouble(&kora, noon);
    let phone = Phone::default();
    phone.down.store(true, std::sync::atomic::Ordering::Relaxed);
    kora.phone_tick(noon, &phone);
    assert_eq!((phone.calls(), alerted(&kora)), (1, vec![None]));
    kora.phone_tick(noon + MIN, &phone);
    assert_eq!(phone.calls(), 1, "waits before the next try");
    phone
        .down
        .store(false, std::sync::atomic::Ordering::Relaxed);
    kora.phone_tick(noon + 5 * MIN, &phone);
    assert_eq!(phone.titles(), ["bench: disk trouble"]);
    assert_eq!(alerted(&kora), [Some(noon + 5 * MIN)]);
}

#[test]
fn quiet_hours_follow_the_clock_when_it_changes_for_summer() {
    let t = Tmp::new("phonedst");
    let kora = open(t.path(), phone_on, MIDNIGHT);
    // the clocks go forward at 13:15 UTC: -7 h before, -6 h after
    let change = MIDNIGHT + 13 * HOUR + 15 * MIN;
    kora.set_home_offset(Arc::new(
        move |at| {
            if at < change { -7 * 3600 } else { -6 * 3600 }
        },
    ));
    let at = MIDNIGHT + 12 * HOUR + 50 * MIN;
    let k = enrol(&kora, "DV-4", at);
    let full = Event::new("DV-4", Source::Metrics, at, Severity::Warning, "/ 95% full")
        .with_field("condition", "disk_full")
        .with_field("state", "over")
        .with_field("subject", "/");
    send(&kora, &k, "DV-4", vec![full], at);
    let phone = Phone::default();
    // 06:00 local: quiet
    kora.phone_tick(MIDNIGHT + 13 * HOUR, &phone);
    assert_eq!(phone.calls(), 0);
    // 07:30 local; without the change it would be 06:30
    kora.phone_tick(MIDNIGHT + 13 * HOUR + 30 * MIN, &phone);
    assert_eq!(phone.titles(), ["bench: a disk is nearly full"]);
}

#[test]
fn the_digest_leaves_out_what_is_over() {
    let t = Tmp::new("phonedigest");
    let kora = open(t.path(), phone_on, MIDNIGHT);
    let k = enrol(&kora, "DV-4", MIDNIGHT);
    let at = MIDNIGHT + 8 * HOUR;
    let waiting = updates("DV-4", "1 macOS update(s) waiting: A", at);
    send(&kora, &k, "DV-4", vec![waiting], at);
    // while it is open, the digest says it
    let phone = Phone::default();
    kora.phone_tick(MIDNIGHT + 9 * HOUR, &phone);
    assert_eq!(phone.titles(), ["Kora today"]);
    kora.with_real_mut(|e| {
        let ids: Vec<String> = e.incidents().map(|r| r.id.clone()).collect();
        for id in ids {
            e.incident_mut(&id).unwrap().closed_ms = Some(at);
        }
    });
    // the next morning it is over, and is not said again
    kora.phone_tick(MIDNIGHT + DAY + 9 * HOUR, &phone);
    assert_eq!(phone.calls(), 1, "{:?}", phone.titles());
}

#[test]
fn with_the_phone_on_the_old_alert_count_stays_at_none() {
    for (on, want) in [(false, 1), (true, 0)] {
        let t = Tmp::new("phonealerts");
        let kora = open(
            t.path(),
            |c| {
                if on {
                    phone_on(c)
                }
            },
            T0,
        );
        let k = enrol(&kora, "DV-4", T0);
        beat(&kora, &k, "DV-4", T0);
        kora.tick(T0 + 10 * MIN, None);
        assert_eq!(kora.take_alerts(), want, "phone on: {on}");
    }
}

#[test]
fn a_reopened_incident_stands_on_its_own_again() {
    let t = Tmp::new("phonecross");
    let kora = open(t.path(), |_| {}, T0);
    let a = enrol(&kora, "DV-4", T0);
    let b = enrol(&kora, "DV-13", T0);
    fail(&kora, &a, "DV-4", "a.service", T0);
    fail(&kora, &b, "DV-13", "a.service", T0 + MIN);
    let next = T0 + 2 * DAY;
    kora.with_real_mut(|e| e.close_stale(next - HOUR));
    fail(&kora, &a, "DV-4", "a.service", next);
    let again: Vec<(u32, Option<String>)> = kora.with_real(|e| {
        e.incidents()
            .filter(|r| r.is_open())
            .map(|r| (r.reopens, r.cross.clone()))
            .collect()
    });
    assert_eq!(again, [(1, None)]);
}

#[test]
fn notices_cannot_be_stopped_while_the_phone_is_off() {
    let t = Tmp::new("snoozeoff");
    let kora = open(t.path(), |_| {}, MIDNIGHT);
    disk_trouble(&kora, MIDNIGHT);
    let id = kora.with_real(|e| e.incidents().next().unwrap().id.clone());
    assert!(kora.phone_snooze(&id, None, MIDNIGHT).is_err());
}

#[test]
fn a_stop_has_an_end_and_getting_worse_ends_it() {
    let t = Tmp::new("snooze");
    let kora = open(t.path(), phone_on, MIDNIGHT);
    let noon = MIDNIGHT + 12 * HOUR;
    disk_trouble(&kora, noon);
    let id = kora.with_real(|e| e.incidents().next().unwrap().id.clone());
    assert!(kora.phone_snooze("sinc-none", Some(1), noon).is_err());
    let cap = noon + 30 * DAY;
    assert_eq!(kora.phone_snooze(&id, None, noon), Ok(cap));
    assert_eq!(kora.phone_snooze(&id, Some(10_000), noon), Ok(cap));
    let phone = Phone::default();
    kora.phone_tick(noon, &phone);
    assert_eq!(phone.calls(), 0);
    // tell me again, then stop for an hour: it goes after the hour
    kora.phone_snooze(&id, Some(0), noon).unwrap();
    kora.phone_snooze(&id, Some(1), noon).unwrap();
    kora.phone_tick(noon + 30 * MIN, &phone);
    assert_eq!(phone.calls(), 0);
    kora.phone_tick(noon + HOUR, &phone);
    assert_eq!(phone.calls(), 1);
    // stopped again, then it gets worse
    kora.phone_snooze(&id, None, noon + HOUR).unwrap();
    kora.with_real_mut(|e| {
        e.incident_mut(&id).unwrap().urgency = kora_core::wire::Urgency::Urgent;
    });
    kora.phone_tick(noon + HOUR + MIN, &phone);
    assert_eq!(phone.calls(), 2, "{:?}", phone.titles());
}

#[test]
fn an_urgent_problem_off_the_list_still_reaches_the_phone() {
    let t = Tmp::new("phoneurgent");
    let kora = open(t.path(), phone_on, MIDNIGHT);
    let noon = MIDNIGHT + 12 * HOUR;
    let k = enrol(&kora, "DV-4", noon);
    fail(&kora, &k, "DV-4", "a.service", noon);
    let phone = Phone::default();
    // a failed unit alone is not on the list
    kora.phone_tick(noon, &phone);
    kora.phone_tick(noon + 10 * MIN, &phone);
    assert_eq!(phone.calls(), 0, "{:?}", phone.titles());
    kora.with_real_mut(|e| {
        let ids: Vec<String> = e.incidents().map(|r| r.id.clone()).collect();
        for id in ids {
            e.incident_mut(&id).unwrap().urgency = kora_core::wire::Urgency::Urgent;
        }
    });
    kora.phone_tick(noon + 20 * MIN, &phone);
    kora.phone_tick(noon + 30 * MIN, &phone);
    assert_eq!(phone.titles(), ["bench: urgent problem"]);
}

#[test]
fn the_flynnos_service_looping_wakes_at_night_and_another_service_waits() {
    for (unit, told) in [("flynnosd.service", true), ("a.service", false)] {
        let t = Tmp::new("phonecore");
        let kora = open(t.path(), phone_on, MIDNIGHT);
        let night = MIDNIGHT + 23 * HOUR;
        let k = enrol(&kora, "DV-4", night);
        let msg = format!("{unit}: Start request repeated too quickly.");
        let e = Event::new("DV-4", Source::Systemd, night, Severity::Error, msg).with_unit(unit);
        send(&kora, &k, "DV-4", vec![e], night);
        let phone = Phone::default();
        kora.phone_tick(night, &phone);
        kora.phone_tick(night + 10 * MIN, &phone);
        let want: &[&str] = if told {
            &["bench: FlynnOS may be out of reach"]
        } else {
            &[]
        };
        assert_eq!(phone.titles(), want, "{unit}");
    }
}

/// The Tentacle's own poll line: the unit is not in its words.
fn loop_line(unit: &str, at: i64) -> Event {
    let msg = "restart loop: 3 restarts in 600s";
    Event::new("DV-4", Source::Systemd, at, Severity::Warning, msg).with_unit(unit)
}

#[test]
fn a_polled_loop_wakes_for_the_listed_units_only() {
    for (unit, told) in [
        ("flynnosd.service", true),
        ("caddy.service", true),
        ("flynnos-resolver.service", true),
        ("flynnos-periscope.service", false),
        ("flynnos-preview.service", false),
    ] {
        let t = Tmp::new("phonepoll");
        let kora = open(t.path(), phone_on, MIDNIGHT);
        let night = MIDNIGHT + 23 * HOUR;
        let k = enrol(&kora, "DV-4", night);
        send(&kora, &k, "DV-4", vec![loop_line(unit, night)], night);
        let phone = Phone::default();
        kora.phone_tick(night, &phone);
        kora.phone_tick(night + 10 * MIN, &phone);
        assert_eq!(phone.calls(), usize::from(told), "{unit}");
    }
}

/// What systemd writes at each turn of a loop.
fn died(unit: &str, at: i64) -> Event {
    let msg = format!("{unit}: Failed with result 'exit-code'.");
    Event::new("DV-4", Source::Systemd, at, Severity::Error, msg).with_unit(unit)
}

/// A state report: these units are active, and no other.
fn active(kora: &Kora, k: &Ed25519KeyPair, units: &[&str], at: i64) {
    let mut h = hb("DV-4", (at / MIN) as u64, at);
    h.uptime_s = 3600;
    let names: Vec<String> = units.iter().map(|u| u.to_string()).collect();
    let installed: std::collections::BTreeSet<String> = kora::phone::WAKING_UNITS
        .iter()
        .chain(&["other.service"])
        .map(|u| u.to_string())
        .collect();
    h.state = Some(kora_core::expect::StateReport {
        units: Some(kora_core::expect::Section::of(names)),
        installed: Some(kora_core::reality::UnitReport {
            digest: kora_core::reality::units_digest(&installed),
            names: Some(installed.into_iter().collect()),
        }),
        ..Default::default()
    });
    let b = batch_of("DV-4", &format!("s-{at}"), vec![], vec![h], at);
    assert_eq!(post(kora, k, &b, at).status, 200);
}

#[test]
fn a_loop_wakes_only_if_it_is_still_failing_when_the_hold_ends() {
    for still in [false, true] {
        let t = Tmp::new("phonerecovered");
        let kora = open(t.path(), phone_on, MIDNIGHT);
        let night = MIDNIGHT + 23 * HOUR;
        let k = enrol(&kora, "DV-4", night);
        let unit = "flynnosd.service";
        // the Tentacle says its poll line once; systemd's lines repeat
        send(&kora, &k, "DV-4", vec![loop_line(unit, night)], night);
        let at = night + MIN;
        send(&kora, &k, "DV-4", vec![died(unit, at)], at);
        let phone = Phone::default();
        kora.phone_tick(night + MIN, &phone);
        if still {
            let at = night + 9 * MIN;
            send(&kora, &k, "DV-4", vec![died(unit, at)], at);
        }
        kora.phone_tick(night + 11 * MIN, &phone);
        assert_eq!(phone.calls(), usize::from(still), "still failing: {still}");
    }
}

#[test]
fn one_polled_line_and_a_unit_that_stays_active_is_recovered() {
    let t = Tmp::new("phoneback");
    let kora = open(t.path(), phone_on, MIDNIGHT);
    let night = MIDNIGHT + 23 * HOUR;
    let k = enrol(&kora, "DV-4", night);
    let unit = "flynnosd.service";
    send(&kora, &k, "DV-4", vec![loop_line(unit, night)], night);
    let phone = Phone::default();
    kora.phone_tick(night, &phone);
    for m in [2, 4, 6, 8, 10] {
        active(&kora, &k, &[unit], night + m * MIN);
    }
    kora.phone_tick(night + 10 * MIN, &phone);
    assert_eq!(phone.calls(), 0, "{:?}", phone.titles());
}

#[test]
fn a_loop_that_cannot_be_told_is_said_once_and_cleared_only_when_shown_back() {
    let t = Tmp::new("phoneunsure");
    let kora = open(t.path(), phone_on, MIDNIGHT);
    let night = MIDNIGHT + 23 * HOUR;
    let k = enrol(&kora, "DV-4", night);
    let unit = "flynnosd.service";
    send(&kora, &k, "DV-4", vec![loop_line(unit, night)], night);
    let phone = Phone::default();
    kora.phone_tick(night, &phone);
    kora.phone_tick(night + 10 * MIN, &phone);
    // its incident closes: no "Cleared" from that, and no reminder
    kora.with_real_mut(|e| e.close_stale(night + 2 * HOUR));
    kora.phone_tick(night + 5 * HOUR, &phone);
    assert_eq!(phone.titles(), ["bench: FlynnOS may be out of reach"]);
    let back = night + 6 * HOUR;
    for m in [0, 2, 4] {
        active(&kora, &k, &[unit], back + m * MIN);
    }
    kora.phone_tick(back + 4 * MIN, &phone);
    assert_eq!(
        phone.titles(),
        [
            "bench: FlynnOS may be out of reach",
            "Cleared: bench: FlynnOS may be out of reach"
        ]
    );
}

#[test]
fn one_loop_is_one_notice_however_many_lines_tell_it() {
    let t = Tmp::new("phoneonce");
    let kora = open(t.path(), phone_on, MIDNIGHT);
    let noon = MIDNIGHT + 12 * HOUR;
    let k = enrol(&kora, "DV-4", noon);
    let unit = "flynnosd.service";
    let gave_up = format!("{unit}: Start request repeated too quickly.");
    let gave_up = Event::new("DV-4", Source::Systemd, noon, Severity::Error, gave_up);
    let lines = vec![
        loop_line(unit, noon),
        died(unit, noon),
        gave_up.with_unit(unit),
    ];
    send(&kora, &k, "DV-4", lines, noon);
    let phone = Phone::default();
    kora.phone_tick(noon, &phone);
    kora.phone_tick(noon + 10 * MIN, &phone);
    kora.phone_tick(noon + 11 * MIN, &phone);
    assert_eq!(phone.titles(), ["bench: FlynnOS may be out of reach"]);
}

#[test]
fn a_crash_loop_is_told_at_the_start_that_finds_it() {
    let t = Tmp::new("phonecrash");
    let night = MIDNIGHT + 23 * HOUR;
    let phone = Phone::default();
    for n in 0..5 {
        // each process is opened afresh and dies without stopping
        let kora = open(t.path(), phone_on, night + n * MIN);
        kora.phone_started(night + n * MIN);
        kora.phone_tick(night + n * MIN, &phone);
        assert_eq!(phone.calls(), usize::from(n >= 3), "start {n}");
    }
    assert_eq!(phone.titles(), ["The server: FlynnOS may be out of reach"]);
}

#[test]
fn orderly_restarts_are_not_a_crash_loop() {
    let t = Tmp::new("phonerestarts");
    let night = MIDNIGHT + 23 * HOUR;
    let phone = Phone::default();
    for n in 0..6 {
        let kora = open(t.path(), phone_on, night + n * MIN);
        kora.phone_started(night + n * MIN);
        kora.phone_tick(night + n * MIN, &phone);
        kora.phone_stopped();
    }
    assert_eq!(phone.calls(), 0, "{:?}", phone.titles());
}

#[test]
fn a_notice_that_could_not_be_sent_is_owed_and_shown() {
    let t = Tmp::new("phoneowed");
    let kora = open(t.path(), phone_on, MIDNIGHT);
    let night = MIDNIGHT + 23 * HOUR;
    let k = enrol(&kora, "DV-4", night);
    let unit = "flynnosd.service";
    send(&kora, &k, "DV-4", vec![loop_line(unit, night)], night);
    let phone = Phone::default();
    phone.down.store(true, std::sync::atomic::Ordering::Relaxed);
    kora.phone_tick(night, &phone);
    kora.phone_tick(night + 10 * MIN, &phone);
    let view = kora.incidents_view(true, kora::model::REAL, 10, night + 10 * MIN);
    assert_eq!(
        view["undelivered"].as_array().map(Vec::len),
        Some(1),
        "{view}"
    );
    // it is over before Home Assistant is back
    for m in [12, 14, 16] {
        active(&kora, &k, &[unit], night + m * MIN);
    }
    kora.phone_tick(night + 16 * MIN, &phone);
    phone
        .down
        .store(false, std::sync::atomic::Ordering::Relaxed);
    // after 07:00
    kora.phone_tick(MIDNIGHT + 32 * HOUR, &phone);
    assert_eq!(
        phone.titles(),
        ["Earlier: bench: FlynnOS may be out of reach"]
    );
}

#[test]
fn a_unit_systemd_gave_up_on_wakes_however_quiet_it_is() {
    let t = Tmp::new("phonegaveup");
    let kora = open(t.path(), phone_on, MIDNIGHT);
    let night = MIDNIGHT + 23 * HOUR;
    let k = enrol(&kora, "DV-4", night);
    let unit = "caddy.service";
    let msg = format!("{unit}: Start request repeated too quickly.");
    for at in [night, night + MIN] {
        let e = Event::new("DV-4", Source::Systemd, at, Severity::Error, msg.clone());
        send(&kora, &k, "DV-4", vec![e.with_unit(unit)], at);
    }
    let phone = Phone::default();
    kora.phone_tick(night + MIN, &phone);
    kora.phone_tick(night + 11 * MIN, &phone);
    assert_eq!(phone.calls(), 1, "{:?}", phone.titles());
}

#[test]
fn a_listed_unit_that_is_expected_and_down_wakes_at_once() {
    let t = Tmp::new("phonedown");
    let maps = t.path().join("maps");
    std::fs::create_dir_all(&maps).unwrap();
    let map = "[node.door]\nkind = \"service\"\nmatch = [\"unit=caddy.service\"]\n\
               expect = \"running\"\n";
    std::fs::write(maps.join("DV-4.toml"), map).unwrap();
    let night = MIDNIGHT + 23 * HOUR;
    let tweak = |c: &mut KoraConfig| {
        phone_on(c);
        c.maps_dir = Some(maps.clone());
    };
    let kora = open(t.path(), tweak, night);
    let k = enrol(&kora, "DV-4", night);
    kora.tick(night, None);
    let phone = Phone::default();
    for m in [0, 2, 4, 6, 8, 10, 12] {
        active(&kora, &k, &["other.service"], night + m * MIN);
        kora.phone_tick(night + m * MIN, &phone);
    }
    assert_eq!(phone.titles(), ["bench: FlynnOS may be out of reach"]);
}

#[test]
fn an_urgent_problem_off_the_list_waits_at_night() {
    let t = Tmp::new("phoneurgentnight");
    let kora = open(t.path(), phone_on, MIDNIGHT);
    let night = MIDNIGHT + 23 * HOUR;
    let k = enrol(&kora, "DV-4", night);
    fail(&kora, &k, "DV-4", "a.service", night);
    kora.with_real_mut(|e| {
        let ids: Vec<String> = e.incidents().map(|r| r.id.clone()).collect();
        for id in ids {
            e.incident_mut(&id).unwrap().urgency = kora_core::wire::Urgency::Urgent;
        }
    });
    let phone = Phone::default();
    kora.phone_tick(night, &phone);
    kora.phone_tick(night + 10 * MIN, &phone);
    assert_eq!(phone.calls(), 0, "{:?}", phone.titles());
    // 07:00
    kora.phone_tick(MIDNIGHT + 31 * HOUR, &phone);
    assert_eq!(phone.titles(), ["bench: urgent problem"]);
}

#[test]
fn the_same_unit_on_a_device_that_is_not_the_server_does_not_wake() {
    for (units, told) in [
        (["caddy.service", "flynnosd.service"], true),
        (["caddy.service", "other.service"], false),
    ] {
        let t = Tmp::new("phoneserver");
        let kora = open(t.path(), phone_on, MIDNIGHT);
        let night = MIDNIGHT + 23 * HOUR;
        let k = enrol(&kora, "DV-4", night);
        let names: std::collections::BTreeSet<String> =
            units.iter().map(|u| u.to_string()).collect();
        let mut h = hb("DV-4", 1, night);
        h.units = Some(kora_core::reality::UnitReport {
            digest: kora_core::reality::units_digest(&names),
            names: Some(names.into_iter().collect()),
        });
        let events = vec![loop_line("caddy.service", night)];
        let b = batch_of("DV-4", "u-1", events, vec![h], night);
        assert_eq!(post(&kora, &k, &b, night).status, 200);
        let phone = Phone::default();
        kora.phone_tick(night, &phone);
        kora.phone_tick(night + 10 * MIN, &phone);
        assert_eq!(phone.calls(), usize::from(told), "{units:?}");
    }
}

#[test]
fn a_crash_loop_seen_both_ways_wakes_once() {
    for lines_first in [false, true] {
        let t = Tmp::new("phoneboth");
        let night = MIDNIGHT + 23 * HOUR;
        let phone = Phone::default();
        let unit = "flynnosd.service";
        let k = {
            let kora = open(t.path(), phone_on, night);
            kora.phone_started(night);
            enrol(&kora, "DV-4", night)
        };
        for n in 1..6 {
            // each process is opened afresh and dies without stopping
            let at = night + n * MIN;
            let kora = open(t.path(), phone_on, at);
            if lines_first {
                send(&kora, &k, "DV-4", vec![loop_line(unit, at)], at);
                kora.phone_tick(at, &phone);
                kora.phone_started(at);
            } else {
                kora.phone_started(at);
                send(&kora, &k, "DV-4", vec![died(unit, at)], at);
                send(&kora, &k, "DV-4", vec![loop_line(unit, at)], at + 1);
            }
            kora.phone_tick(at + 1, &phone);
        }
        let kora = open(t.path(), phone_on, night + 20 * MIN);
        for m in [10, 15, 20] {
            let at = night + m * MIN;
            send(&kora, &k, "DV-4", vec![died(unit, at)], at);
            kora.phone_tick(at, &phone);
        }
        assert_eq!(phone.calls(), 1, "{lines_first}: {:?}", phone.titles());
    }
}

#[test]
fn an_urgent_incident_is_not_hidden_by_a_loop() {
    let t = Tmp::new("phoneurgentloop");
    let kora = open(t.path(), phone_on, MIDNIGHT);
    let noon = MIDNIGHT + 12 * HOUR;
    let k = enrol(&kora, "DV-4", noon);
    let unit = "flynnosd.service";
    send(&kora, &k, "DV-4", vec![loop_line(unit, noon)], noon);
    kora.with_real_mut(|e| {
        let ids: Vec<String> = e.incidents().map(|r| r.id.clone()).collect();
        for id in ids {
            let r = e.incident_mut(&id).unwrap();
            r.urgency = kora_core::wire::Urgency::Urgent;
            // a line of the same incident that names no unit
            let mut other = r.events[0].clone();
            other.fingerprint = "fp-other".into();
            other.message = "a made-up error".into();
            r.events.push(other);
        }
    });
    let phone = Phone::default();
    kora.phone_tick(noon, &phone);
    kora.phone_tick(noon + 10 * MIN, &phone);
    let mut titles = phone.titles();
    titles.sort();
    assert_eq!(
        titles,
        [
            "bench: FlynnOS may be out of reach",
            "bench: urgent problem"
        ]
    );
}

fn whats(page: &serde_json::Value, list: &str) -> Vec<String> {
    page[list]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            format!(
                "{}: {}",
                r["who"].as_str().unwrap(),
                r["what"].as_str().unwrap()
            )
        })
        .collect()
}

#[test]
fn the_page_shows_what_may_go_to_the_phone_and_nothing_else() {
    let t = Tmp::new("pagesame");
    let kora = open(t.path(), phone_on, MIDNIGHT);
    let noon = MIDNIGHT + 12 * HOUR;
    let k = enrol(&kora, "DV-4", noon);
    let update = Event::new(
        "DV-4",
        Source::Metrics,
        noon,
        Severity::Warning,
        "5 updates",
    )
    .with_field("condition", "security_updates_waiting")
    .with_field("state", "over");
    let events = vec![disk_error("DV-4", Severity::Error, noon), update];
    send(&kora, &k, "DV-4", events, noon);
    // on the page before anything was sent, and reading it changes nothing
    let page = kora.page_view(noon);
    assert_eq!(whats(&page, "wrong"), ["bench: Disk trouble"]);
    assert_eq!(page["alerts"], serde_json::json!([]));
    assert_eq!(page, kora.page_view(noon));
    assert!(page["heard_ms"].is_null() || page["heard_ms"].is_i64());
    let phone = Phone::default();
    kora.phone_tick(noon, &phone);
    assert_eq!(phone.titles(), ["bench: disk trouble"]);
    assert_eq!(
        whats(&kora.page_view(noon), "alerts"),
        ["bench: Disk trouble"]
    );
}

#[test]
fn only_a_notice_home_assistant_took_is_an_alert_and_the_mark_is_kept() {
    let t = Tmp::new("pagemark");
    let kora = open(t.path(), phone_on, MIDNIGHT);
    let noon = MIDNIGHT + 12 * HOUR;
    disk_trouble(&kora, noon);
    let phone = Phone::default();
    phone.down.store(true, std::sync::atomic::Ordering::Relaxed);
    kora.phone_tick(noon, &phone);
    assert_eq!(kora.page_view(noon)["alerts"], serde_json::json!([]));
    phone
        .down
        .store(false, std::sync::atomic::Ordering::Relaxed);
    kora.phone_tick(noon + 5 * MIN, &phone);
    let page = kora.page_view(noon + 5 * MIN);
    let id = page["alerts"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(page["alerts"][0]["at_ms"], noon + 5 * MIN);
    assert!(page["alerts"][0]["worth"].is_null());
    assert_eq!(page["alerts"][0]["incident"], page["wrong"][0]["incident"]);
    assert!(kora.phone_mark("al-999", Some(true)).is_err());
    kora.phone_mark(&id, Some(false)).unwrap();
    drop(kora);
    let kora = open(t.path(), phone_on, noon + 6 * MIN);
    assert_eq!(kora.page_view(noon + 6 * MIN)["alerts"][0]["worth"], false);
    // a reminder is not a second alert
    kora.phone_tick(noon + 6 * HOUR, &phone);
    let page = kora.page_view(noon + 6 * HOUR);
    assert_eq!(page["alerts"].as_array().unwrap().len(), 1);
    kora.phone_mark(&id, None).unwrap();
    assert!(kora.page_view(noon + 6 * HOUR)["alerts"][0]["worth"].is_null());
}

#[test]
fn a_mark_lands_on_its_own_alert() {
    let t = Tmp::new("pagetwo");
    let kora = open(t.path(), phone_on, MIDNIGHT);
    let noon = MIDNIGHT + 12 * HOUR;
    disk_trouble(&kora, noon);
    let k = enrol(&kora, "DV-6", noon);
    send(
        &kora,
        &k,
        "DV-6",
        vec![disk_error("DV-6", Severity::Error, noon)],
        noon,
    );
    let phone = Phone::default();
    kora.phone_tick(noon, &phone);
    let alerts = kora.page_view(noon)["alerts"].as_array().unwrap().clone();
    assert_eq!(alerts.len(), 2);
    kora.phone_mark(alerts[1]["id"].as_str().unwrap(), Some(true))
        .unwrap();
    let after = kora.page_view(noon)["alerts"].clone();
    assert!(after[0]["worth"].is_null());
    assert_eq!(after[1]["worth"], true);
}
