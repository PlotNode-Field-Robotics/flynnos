//! FT-1363: an agent scores Kora through plan and apply. Synthetic data
//! only (documentation names, made-up ids).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use kora::batch::{self, Batch};
use kora::model::{Origin, REAL, StoredWouldHave, Verdict, Who};
use kora::score::{Caller, parse_time};
use kora::{DeviceDirectory, DeviceInfo, Kora, KoraConfig, Level};
use kora_core::Event;
use kora_core::wire::{Heartbeat, Severity, Source};
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{Value, json};

const T0: i64 = 1_800_000_000_000;
const DAY: i64 = 86_400_000;

struct Tmp(PathBuf);

impl Tmp {
    fn new(tag: &str) -> Tmp {
        // tests start together, and a Mac's clock counts whole microseconds
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!(
            "kora-score-{tag}-{}-{}-{}",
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
        (id == "DV-13" || id == "DV-4").then(|| DeviceInfo {
            id: id.into(),
            name: "box".into(),
            ready: true,
        })
    }
}

fn open(dir: &Path) -> Kora {
    let log: kora::Log = Arc::new(|_: Level, _: &str| {});
    let cfg = KoraConfig {
        enabled: true,
        ..KoraConfig::default()
    };
    Kora::open(
        cfg,
        &dir.join("kora"),
        Arc::new(Dir),
        Arc::new(kora::store::utc_day),
        log,
        T0,
    )
    .unwrap()
}

fn tentacle() -> Ed25519KeyPair {
    let rng = ring::rand::SystemRandom::new();
    let doc = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    Ed25519KeyPair::from_pkcs8(doc.as_ref()).unwrap()
}

fn post(kora: &Kora, k: &Ed25519KeyPair, b: &Batch, now: i64) -> kora::Reply {
    let body = serde_json::to_vec(b).unwrap();
    kora.ingest(
        &batch::hex(k.public_key().as_ref()),
        &batch::sign(k, &body),
        &body,
        now,
    )
}

fn batch_of(device: &str, id: &str, events: Vec<Event>, now: i64) -> Batch {
    Batch {
        v: batch::BATCH_V,
        device: device.into(),
        batch_id: id.into(),
        sent_ms: now,
        events,
        heartbeats: Vec::<Heartbeat>::new(),
        would_haves: Vec::new(),
    }
}

fn enrol(kora: &Kora, device: &str) -> Ed25519KeyPair {
    let k = tentacle();
    let _ = post(kora, &k, &batch_of(device, "b-hello", vec![], T0), T0);
    let fp = batch::key_fingerprint(&k.public_key().as_ref().try_into().unwrap());
    kora.accept(device, &fp[..8], T0).unwrap();
    k
}

/// Kora with a few real would-haves from one device (an out-of-memory kill
/// and a failed unit), all stored by Kora's own planner.
fn with_rows(t: &Tmp) -> Kora {
    let kora = open(t.path());
    let k = enrol(&kora, "DV-13");
    let oom = Event::new(
        "DV-13",
        Source::Kmsg,
        T0,
        Severity::Error,
        "Out of memory: Killed process 4242 (jellyfin)",
    );
    let usb = Event::new(
        "DV-13",
        Source::Kmsg,
        T0 + 1000,
        Severity::Error,
        "usb 2-1: USB disconnect, device number 3",
    );
    let r = post(&kora, &k, &batch_of("DV-13", "b-1", vec![oom, usb], T0), T0);
    assert_eq!(r.status, 200, "{r:?}");
    kora
}

fn who() -> Caller {
    Caller {
        agent: "remote-claude".into(),
        session: "s-1-aaaa".into(),
        door: "remote".into(),
    }
}

fn kora_rows(kora: &Kora) -> Vec<StoredWouldHave> {
    kora.with_real(|e| {
        e.would_haves()
            .filter(|w| w.origin == Origin::Kora && w.plan.playbook != "open_ticket")
            .cloned()
            .collect()
    })
}

fn view_rows(kora: &Kora) -> Vec<Value> {
    kora.would_haves_view(&Default::default())["would_haves"]
        .as_array()
        .unwrap()
        .clone()
}

fn apply(kora: &Kora, plan: &Value, key: &str, now: i64) -> Result<Value, kora::score::Refusal> {
    apply_as(kora, plan, key, &who(), now)
}

fn apply_as(
    kora: &Kora,
    plan: &Value,
    key: &str,
    caller: &Caller,
    now: i64,
) -> Result<Value, kora::score::Refusal> {
    kora.score_apply(
        plan["plan_id"].as_str().unwrap(),
        key,
        plan["rows"].as_u64(),
        caller,
        now,
    )
}

#[test]
fn an_agent_scores_one_row_as_an_agent_and_flynns_mark_wins() {
    let t = Tmp::new("one");
    let kora = with_rows(&t);
    let id = kora_rows(&kora)[0].plan.id.clone();
    let ops = json!([{"op": "kora_score", "target": id, "verdict": "right",
        "note": "the same fix by hand"}]);
    let plan = kora.score_plan(&ops, &who(), T0).unwrap();
    assert_eq!(plan["rows"], 1);
    assert_eq!(plan["marked_as"]["who"], "agent");
    // nothing is written by a plan
    assert!(kora.with_real(|e| e.marks().is_empty()));
    let done = apply(&kora, &plan, "k-score-one-0001", T0 + 10).unwrap();
    assert_eq!(done["marked"], 1);
    assert_eq!(done["counted"], 1);
    let row = view_rows(&kora)
        .into_iter()
        .find(|r| r["id"] == id.as_str())
        .unwrap();
    assert_eq!(row["score"]["verdict"], "agreed");
    assert_eq!(row["score"]["who"], "agent");
    assert_eq!(row["score"]["by"], "remote-claude");
    assert_eq!(row["score"]["door"], "remote");
    let s = kora.scorecard(REAL, 14);
    assert_eq!(s["totals"]["agreed"], 1);
    assert_eq!(s["totals"]["by_agent"]["agreed"], 1);
    // Flynn marks the same row: his mark wins and is shown as his
    kora.mark(REAL, &id, Verdict::Wrong, "no", "flynn (portal)", T0 + 20)
        .unwrap();
    let row = view_rows(&kora)
        .into_iter()
        .find(|r| r["id"] == id.as_str())
        .unwrap();
    assert_eq!(row["score"]["verdict"], "wrong");
    assert_eq!(row["score"]["who"], "flynn");
    // the agent marks again, later: kept in the history, not counted
    let ops = json!([{"op": "kora_score", "target": id, "verdict": "right",
        "note": "still think so", "where": null}]);
    assert!(
        kora.score_plan(&ops, &who(), T0 + 30).is_err(),
        "null where is a second selector"
    );
    let ops =
        json!([{"op": "kora_score", "target": id, "verdict": "right", "note": "still think so"}]);
    let plan = kora.score_plan(&ops, &who(), T0 + 30).unwrap();
    assert_eq!(plan["ops"][0]["flynn_already_marked"], 1);
    let done = apply(&kora, &plan, "k-score-one-0002", T0 + 40).unwrap();
    assert_eq!(done["marked"], 1);
    assert_eq!(done["counted"], 0);
    assert_eq!(done["kept_as_history_only"], 1);
    let s = kora.scorecard(REAL, 14);
    assert_eq!(s["totals"]["wrong"], 1);
    assert_eq!(s["totals"]["agreed"], 0);
    assert_eq!(
        s["totals"]["by_agent"]["wrong"], 0,
        "never counted as an agent's"
    );
    // history: all three marks are on disk; the right one survives a restart
    let file = t.path().join("kora/real/marks.jsonl");
    assert_eq!(std::fs::read_to_string(file).unwrap().lines().count(), 3);
    drop(kora);
    let kora = open(t.path());
    let row = view_rows(&kora)
        .into_iter()
        .find(|r| r["id"] == id.as_str())
        .unwrap();
    assert_eq!(row["score"]["who"], "flynn");
    assert_eq!(row["score"]["verdict"], "wrong");
}

#[test]
fn a_group_plan_says_how_many_rows_before_anything_is_written() {
    let t = Tmp::new("bulk");
    let kora = with_rows(&t);
    let all = kora_rows(&kora);
    let pb = all[0].plan.playbook.clone();
    let expected = all.iter().filter(|w| w.plan.playbook == pb).count();
    let ops = json!([{"op": "kora_score",
        "where": {"playbook": pb, "device": "DV-13", "day": kora::store::utc_day(T0)},
        "verdict": "noise", "note": "nobody needed it"}]);
    let plan = kora.score_plan(&ops, &who(), T0).unwrap();
    assert_eq!(plan["rows"], expected);
    assert_eq!(plan["ops"][0]["by_playbook"][&pb], expected);
    assert_eq!(plan["ops"][0]["by_device"]["DV-13"], expected);
    // the sample is 5 rows at most: the get that lists all of them is named
    let listing = format!(
        "get {{\"ids\":[\"@kora/would-haves?playbook={pb}&device=DV-13&day={}&unscored\"]}}",
        kora::store::utc_day(T0)
    );
    assert_eq!(plan["ops"][0]["list_all"], listing);
    assert!(
        kora.with_real(|e| e.marks().is_empty()),
        "the plan wrote nothing"
    );
    // a filter that matches nothing is refused, not a silent zero
    let none = json!([{"op": "kora_score", "where": {"device": "DV-4"},
        "verdict": "noise", "note": "x"}]);
    assert_eq!(
        kora.score_plan(&none, &who(), T0).unwrap_err().code,
        "not_found"
    );
    // the apply writes exactly the planned rows
    let done = apply(&kora, &plan, "k-score-bulk-0001", T0 + 1).unwrap();
    assert_eq!(done["marked"], expected);
    assert_eq!(kora.with_real(|e| e.marks().len()), expected);
    // the same key again gives the first result; another key finds no plan
    let again = apply(&kora, &plan, "k-score-bulk-0001", T0 + 2).unwrap();
    assert_eq!(again["replayed"], true);
    assert_eq!(again["marked"], done["marked"]);
    assert_eq!(
        apply(&kora, &plan, "k-score-bulk-0002", T0 + 3)
            .unwrap_err()
            .code,
        "plan_not_found",
    );
    // already scored rows are left out of the next group plan
    assert_eq!(
        kora.score_plan(&ops, &who(), T0 + 4).unwrap_err().code,
        "not_found"
    );
}

#[test]
fn who_marked_comes_from_the_connection_and_not_from_the_call() {
    let t = Tmp::new("who");
    let kora = with_rows(&t);
    let id = kora_rows(&kora)[0].plan.id.clone();
    for key in ["by", "who", "door", "agent"] {
        let mut op = json!({"op": "kora_score", "target": id, "verdict": "right", "note": "n"});
        op[key] = json!("flynn");
        let e = kora.score_plan(&json!([op]), &who(), T0).unwrap_err();
        assert_eq!(e.code, "invalid_argument", "{key}");
    }
    // a plan made by one session is not applied by another
    let ops = json!([{"op": "kora_score", "target": id, "verdict": "right", "note": "n"}]);
    let plan = kora.score_plan(&ops, &who(), T0).unwrap();
    let mut other = who();
    other.session = "s-2-bbbb".into();
    let e = kora
        .score_apply(
            plan["plan_id"].as_str().unwrap(),
            "k-score-who-0001",
            Some(1),
            &other,
            T0,
        )
        .unwrap_err();
    assert_eq!(e.code, "plan_not_found");
    // the mark carries the connection's name and door, as an agent's
    apply(&kora, &plan, "k-score-who-0002", T0 + 1).unwrap();
    let m = kora.with_real(|e| e.marks().values().next().cloned().unwrap());
    assert_eq!(m.who, Who::Agent);
    assert_eq!(m.by, "remote-claude");
    assert_eq!(m.door.as_deref(), Some("remote"));
    // a plan lapses
    let plan = kora
        .score_plan(
            &json!([{"op": "kora_score", "target": id, "verdict": "wrong", "note": "n"}]),
            &who(),
            T0,
        )
        .unwrap();
    let e = kora
        .score_apply(
            plan["plan_id"].as_str().unwrap(),
            "k-score-who-0003",
            Some(1),
            &who(),
            T0 + DAY,
        )
        .unwrap_err();
    assert_eq!(e.code, "plan_expired");
}

#[test]
fn a_miss_needs_no_incident_and_can_be_corrected_or_withdrawn() {
    let t = Tmp::new("miss");
    let kora = open(t.path());
    let ops = json!([{"op": "kora_miss", "device": "DV-13", "time": "2027-01-15 07:30",
        "what": "the fan stopped and I fixed it by hand", "playbook": "fan_stopped"}]);
    let at = parse_time("2027-01-15 07:30").unwrap();
    let plan = kora.score_plan(&ops, &who(), T0).unwrap();
    assert_eq!(plan["ops"][0]["already_recorded"], false);
    let done = apply(&kora, &plan, "k-miss-0001", T0).unwrap();
    assert_eq!(done["missed_records"], 1);
    let s = kora.scorecard(REAL, 14);
    assert_eq!(s["totals"]["missed"], 1);
    assert_eq!(s["totals"]["by_agent"]["missed"], 1);
    // counted on the day it happened
    assert_eq!(s["daily"][0]["day"], kora::store::utc_day(at));
    assert_eq!(s["daily"][0]["missed"], 1);
    let pbs = s["playbooks"].as_array().unwrap();
    assert!(
        pbs.iter()
            .any(|p| p["playbook"] == "fan_stopped" && p["missed"] == 1)
    );
    // the same record again is the same record
    let again = kora.score_plan(&ops, &who(), T0 + 1).unwrap();
    assert_eq!(again["ops"][0]["already_recorded"], true);
    let id = again["ops"][0]["id"].as_str().unwrap().to_string();
    assert!(id.starts_with("miss-"));
    // correct it by id: the new words replace the old ones
    let fix = json!([{"op": "kora_miss", "id": id, "what": "the fan stopped; a reboot fixed it"}]);
    let plan = kora.score_plan(&fix, &who(), T0 + 2).unwrap();
    assert_eq!(plan["ops"][0]["correction"], true);
    apply(&kora, &plan, "k-miss-0002", T0 + 2).unwrap();
    assert_eq!(
        kora.scorecard(REAL, 14)["totals"]["missed"],
        1,
        "still one record"
    );
    // a record in the future, or none that exists, is refused
    let future =
        json!([{"op": "kora_miss", "device": "DV-13", "time": "2999-01-01 00:00", "what": "x"}]);
    assert_eq!(
        kora.score_plan(&future, &who(), T0).unwrap_err().code,
        "invalid_argument"
    );
    let ghost = json!([{"op": "kora_miss", "id": "miss-0000000000000000", "what": "x"}]);
    assert_eq!(
        kora.score_plan(&ghost, &who(), T0).unwrap_err().code,
        "not_found"
    );
    // withdrawn: it is noise, not a miss
    let w = json!([{"op": "kora_score", "target": id, "verdict": "noise", "note": "it was not a miss"}]);
    let plan = kora.score_plan(&w, &who(), T0 + 3).unwrap();
    apply(&kora, &plan, "k-miss-0003", T0 + 3).unwrap();
    assert_eq!(kora.scorecard(REAL, 14)["totals"]["missed"], 0);
    // a miss survives a restart with its device and time
    drop(kora);
    let kora = open(t.path());
    assert_eq!(kora.scorecard(REAL, 14)["totals"]["missed"], 0);
    let marks: Vec<_> = kora.with_real(|e| e.marks().values().cloned().collect());
    assert_eq!(marks.len(), 1);
    assert_eq!(marks[0].device.as_deref(), Some("DV-13"));
    assert_eq!(marks[0].event_ms, Some(at));
}

#[test]
fn the_device_copy_and_kora_copy_of_one_event_count_once() {
    let t = Tmp::new("pair");
    let kora = with_rows(&t);
    let rows = kora_rows(&kora);
    let before = view_rows(&kora).len();
    let first = rows[0].clone();
    let stored = kora.with_real(|e| e.would_haves().count());
    // the device stored the same event under its own id, attempt and time
    let mut copy = first.plan.clone();
    copy.id = "wh-copy000000000001".into();
    copy.attempt = 7;
    copy.at_ms += 5;
    kora.with_real_mut(|e| e.take_tentacle_plan(copy.clone(), T0 + 5));
    assert_eq!(kora.with_real(|e| e.would_haves().count()), stored + 1);
    assert_eq!(view_rows(&kora).len(), before, "one row for one event");
    let s = kora.scorecard(REAL, 14);
    assert_eq!(s["pairing"]["device_copies_merged"], 1);
    assert_eq!(s["totals"]["would_haves"], before);
    // a mark on the device's copy lands on the Kora copy and scores the event
    let m = kora
        .mark(
            REAL,
            &copy.id,
            Verdict::Agreed,
            "ok",
            "flynn (portal)",
            T0 + 6,
        )
        .unwrap();
    assert_eq!(m.target, first.plan.id);
    let row = view_rows(&kora)
        .into_iter()
        .find(|r| r["id"] == first.plan.id.as_str())
        .unwrap();
    assert_eq!(row["copies"], 2);
    assert_eq!(row["score"]["verdict"], "agreed");
    assert_eq!(kora.scorecard(REAL, 14)["totals"]["agreed"], 1);
    // a device row no Kora row matches stays its own row and is counted unpaired
    let mut alone = first.plan.clone();
    alone.id = "wh-alone00000000001".into();
    alone.trigger.time_ms += 123_456;
    kora.with_real_mut(|e| e.take_tentacle_plan(alone, T0 + 7));
    assert_eq!(view_rows(&kora).len(), before + 1);
    let s = kora.scorecard(REAL, 14);
    assert_eq!(s["pairing"]["device_only_unpaired"], 1);
}

#[test]
fn new_log_lines_are_not_stored_as_suggestions_and_old_ones_are_left_out() {
    let t = Tmp::new("notes");
    let kora = with_rows(&t);
    let first = kora_rows(&kora)[0].clone();
    let before = kora.with_real(|e| e.would_haves().count());
    // a note from a device is dropped on the way in
    let mut note = first.plan.clone();
    note.id = "wh-note000000000001".into();
    note.playbook = "new_template".into();
    kora.with_real_mut(|e| e.take_tentacle_plan(note.clone(), T0 + 5));
    assert_eq!(kora.with_real(|e| e.would_haves().count()), before);
    // an old row already on disk stays on disk but is in no count
    let mut old = first.clone();
    old.plan = note;
    old.origin = Origin::Kora;
    old.plan.id = "wh-note000000000002".into();
    drop(kora);
    let file = t.path().join("kora/real/would_haves.jsonl");
    let mut text = std::fs::read_to_string(&file).unwrap();
    text.push_str(&serde_json::to_string(&old).unwrap());
    text.push('\n');
    std::fs::write(&file, text).unwrap();
    let kora = open(t.path());
    assert!(kora.with_real(|e| e.would_have("wh-note000000000002").is_some()));
    let rows = view_rows(&kora);
    assert!(rows.iter().all(|r| r["playbook"] != "new_template"));
    let s = kora.scorecard(REAL, 14);
    assert_eq!(s["pairing"]["old_notes_left_out"], 1);
    assert!(
        s["playbooks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["playbook"] != "new_template")
    );
    // and it is not in the brief's unscored count
    let brief = kora.brief_block(T0);
    assert_eq!(brief["unscored"], rows.len());
    // it cannot be scored as a suggestion
    let ops = json!([{"op": "kora_score", "target": "wh-note000000000002", "verdict": "noise", "note": "x"}]);
    assert_eq!(
        kora.score_plan(&ops, &who(), T0).unwrap_err().code,
        "not_found"
    );
}

/// Device rows of `base`'s playbook on `device`, one per offset (in days
/// from T0), each its own event.
fn add_rows(
    kora: &Kora,
    base: &StoredWouldHave,
    device: &str,
    tag: &str,
    days: &[i64],
) -> Vec<String> {
    let mut ids = Vec::new();
    for (i, d) in days.iter().enumerate() {
        let mut p = base.plan.clone();
        p.id = format!("wh-{tag}{i:03}");
        p.device = device.to_string();
        p.at_ms = T0 + d * DAY;
        p.trigger.time_ms = T0 + d * DAY;
        p.trigger.fingerprint = format!("fp-{tag}-{i}");
        ids.push(p.id.clone());
        kora.with_real_mut(|e| e.take_tentacle_plan(p, T0 + d * DAY));
    }
    ids
}

fn proof_of(kora: &Kora, pb: &str, dev: &str) -> Value {
    kora.scorecard(REAL, 40)["proof"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["playbook"] == pb && p["device"] == dev)
        .cloned()
        .unwrap()
}

fn agent_mark(kora: &Kora, id: &str, v: Verdict, by: &str, at: i64) {
    kora.mark_as(REAL, id, v, "ok", by, Who::Agent, Some("remote"), at)
        .unwrap();
}

#[test]
fn ready_to_discuss_is_ten_right_none_wrong_over_fourteen_days_and_needs_flynns_marks() {
    let t = Tmp::new("proof");
    let kora = with_rows(&t);
    let base = kora_rows(&kora)[0].clone();
    let pb = base.plan.playbook.clone();
    let days: Vec<i64> = (0..10).chain([20, 21]).collect();
    let ids = add_rows(&kora, &base, "DV-13", "proof", &days);
    // ten agent marks over 9 days: progress, short of 14 days
    for id in &ids[..10] {
        agent_mark(&kora, id, Verdict::Agreed, "remote-claude", T0);
    }
    let p = proof_of(&kora, &pb, "DV-13");
    assert_eq!(p["agents_only"]["agreed"], 10);
    assert_eq!(p["agents_only"]["rule_met"], false);
    // twelve over 21 days: the agents' rule is met, but agents alone are
    // never ready to discuss
    for id in &ids[10..] {
        agent_mark(&kora, id, Verdict::Agreed, "remote-claude", T0);
    }
    let p = proof_of(&kora, &pb, "DV-13");
    assert_eq!(p["agents_only"]["rule_met"], true, "{p}");
    assert_eq!(p["with_flynn"]["agreed"], 0);
    assert_eq!(p["ready_to_discuss"], false);
    let sum = kora.score_summary(REAL);
    assert_eq!(sum["ready_to_discuss_with_flynn"], json!([]));
    assert_eq!(sum["agents_only_progress"], json!([format!("{pb}@DV-13")]));
    assert!(sum["proof_note"].as_str().unwrap().contains("Flynn"));
    // Flynn marks them right: his marks win and now it is ready to discuss with him
    for id in &ids {
        kora.mark(REAL, id, Verdict::Agreed, "yes", "flynn (portal)", T0 + 1)
            .unwrap();
    }
    let p = proof_of(&kora, &pb, "DV-13");
    assert_eq!(p["with_flynn"]["agreed"], 12);
    assert_eq!(p["ready_to_discuss"], true, "{p}");
    assert_eq!(
        kora.score_summary(REAL)["ready_to_discuss_with_flynn"],
        json!([format!("{pb}@DV-13")])
    );
    let evidence = |kora: &Kora| {
        kora.scorecard(REAL, 40)["playbooks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["playbook"] == pb.as_str())
            .unwrap()["discuss_with_flynn"]
            .clone()
    };
    assert_eq!(evidence(&kora), true);
    // B1: another device of the same playbook has a wrong: the playbook is
    // no longer evidence, though DV-13 alone still passes
    let other = add_rows(&kora, &base, "DV-14", "proofb", &[0]);
    kora.mark(
        REAL,
        &other[0],
        Verdict::Wrong,
        "no",
        "flynn (portal)",
        T0 + 2,
    )
    .unwrap();
    assert_eq!(proof_of(&kora, &pb, "DV-13")["ready_to_discuss"], true);
    assert_eq!(evidence(&kora), false);
    // one wrong of Flynn's on DV-13 ends that device's proof; marking it
    // right again restores it
    kora.mark(
        REAL,
        &ids[0],
        Verdict::Wrong,
        "no",
        "flynn (portal)",
        T0 + 3,
    )
    .unwrap();
    assert_eq!(proof_of(&kora, &pb, "DV-13")["ready_to_discuss"], false);
    kora.mark(
        REAL,
        &ids[0],
        Verdict::Agreed,
        "ok",
        "flynn (portal)",
        T0 + 4,
    )
    .unwrap();
    assert_eq!(proof_of(&kora, &pb, "DV-13")["ready_to_discuss"], true);
    // two noise rows leave ten right
    kora.mark(REAL, &ids[1], Verdict::Noise, "n", "flynn (portal)", T0 + 5)
        .unwrap();
    kora.mark(REAL, &ids[2], Verdict::Noise, "n", "flynn (portal)", T0 + 5)
        .unwrap();
    assert_eq!(proof_of(&kora, &pb, "DV-13")["with_flynn"]["agreed"], 10);
    // the daily summary names scored, right, wrong, noise, missed per playbook
    let s = kora.score_summary(REAL);
    for k in ["scored", "right", "wrong", "noise", "missed", "unscored"] {
        assert!(s[k].is_u64(), "{k}");
    }
    assert!(s["by_playbook"][0]["playbook"].is_string());
    assert!(kora.brief_block(T0)["score"]["right"].is_u64());
}

#[test]
fn ready_to_discuss_changes_no_mode_or_gate_and_nothing_reads_it() {
    let t = Tmp::new("nogate");
    let kora = with_rows(&t);
    let base = kora_rows(&kora)[0].clone();
    let pb = base.plan.playbook.clone();
    let days: Vec<i64> = (0..10).chain([20, 21]).collect();
    let ids = add_rows(&kora, &base, "DV-13", "gate", &days);
    let before = kora.brief_block(T0 + 1)["mode"].clone();
    let rows_before: Vec<Value> = view_rows(&kora).iter().map(|r| r["mode"].clone()).collect();
    for id in &ids {
        kora.mark(REAL, id, Verdict::Agreed, "yes", "flynn (portal)", T0)
            .unwrap();
    }
    // the proof is there...
    assert_eq!(proof_of(&kora, &pb, "DV-13")["ready_to_discuss"], true);
    assert_eq!(
        kora.score_summary(REAL)["ready_to_discuss_with_flynn"],
        json!([format!("{pb}@DV-13")])
    );
    // ...and nothing else moved: Kora is still in warn mode, every row says
    // so, and the scorecard says the decision is Flynn's
    let after = kora.brief_block(T0 + 2)["mode"].clone();
    assert_eq!(before, json!("warn"));
    assert_eq!(after, before);
    let rows_after: Vec<Value> = view_rows(&kora).iter().map(|r| r["mode"].clone()).collect();
    assert!(
        rows_after.iter().all(|m| *m == rows_before[0]),
        "{rows_after:?}"
    );
    assert!(
        kora.score_summary(REAL)["proof_note"]
            .as_str()
            .unwrap()
            .contains("permits nothing")
    );
    // and no code outside score.rs reads the flag
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut stack = vec![src];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "rs")
                && p.file_name().is_some_and(|n| n != "score.rs")
            {
                let text = std::fs::read_to_string(&p).unwrap();
                assert!(!text.contains("ready_to_discuss"), "{}", p.display());
            }
        }
    }
}

#[test]
fn one_burst_and_one_late_row_is_not_fourteen_days() {
    let t = Tmp::new("burst");
    let kora = with_rows(&t);
    let base = kora_rows(&kora)[0].clone();
    let pb = base.plan.playbook.clone();
    // nine rows on day 0 and one on day 15: ten right, 15 days, two days
    let mut days = vec![0i64; 9];
    days.push(15);
    let ids = add_rows(&kora, &base, "DV-13", "burst", &days);
    for id in &ids {
        kora.mark(REAL, id, Verdict::Agreed, "ok", "flynn (portal)", T0)
            .unwrap();
    }
    let p = proof_of(&kora, &pb, "DV-13");
    assert_eq!(p["with_flynn"]["agreed"], 10);
    assert_eq!(p["with_flynn"]["days_with_rows"], 2);
    assert_eq!(p["ready_to_discuss"], false, "{p}");
}

#[test]
fn another_agents_mark_cannot_wash_out_a_wrong() {
    let t = Tmp::new("launder");
    let kora = with_rows(&t);
    let id = kora_rows(&kora)[0].plan.id.clone();
    let a = who();
    let mut b = who();
    b.agent = "other-claude".into();
    b.session = "s-2-bbbb".into();
    let mark = |c: &Caller, v: &str, key: &str, at: i64| {
        let ops = json!([{"op": "kora_score", "target": id, "verdict": v, "note": "n"}]);
        let plan = kora.score_plan(&ops, c, at).unwrap();
        let done = apply_as(&kora, &plan, key, c, at + 1).unwrap();
        (plan, done)
    };
    mark(&a, "wrong", "k-launder-0001", T0);
    // B says right: A's wrong stays, the plan says so, nothing is laundered
    let ops = json!([{"op": "kora_score", "target": id, "verdict": "right", "note": "n"}]);
    let plan = kora.score_plan(&ops, &b, T0 + 10).unwrap();
    assert_eq!(plan["ops"][0]["other_agents_wrongs_that_stay"], 1);
    assert_eq!(plan["ops"][0]["replaces_your_earlier_mark"], 0);
    apply_as(&kora, &plan, "k-launder-0002", &b, T0 + 11).unwrap();
    let s = kora.scorecard(REAL, 14);
    assert_eq!(s["totals"]["wrong"], 1);
    assert_eq!(s["totals"]["agreed"], 0);
    // the same agent in a different session cannot retire it either
    let mut a2 = who();
    a2.session = "s-9-zzzz".into();
    mark(&a2, "right", "k-launder-0003", T0 + 20);
    assert_eq!(kora.scorecard(REAL, 14)["totals"]["wrong"], 1);
    // the same agent in the same session corrects its own mark
    let (plan, _) = mark(&a, "right", "k-launder-0004", T0 + 30);
    assert_eq!(plan["ops"][0]["replaces_your_earlier_mark"], 1);
    let s = kora.scorecard(REAL, 14);
    assert_eq!(s["totals"]["wrong"], 0);
    assert_eq!(s["totals"]["agreed"], 1);
    // Flynn's mark overrides all of it
    kora.mark(REAL, &id, Verdict::Wrong, "no", "flynn (portal)", T0 + 40)
        .unwrap();
    assert_eq!(kora.scorecard(REAL, 14)["totals"]["wrong"], 1);
}

#[test]
fn a_plan_is_capped_cannot_overlap_and_apply_must_expect_its_rows() {
    let t = Tmp::new("caps");
    let kora = with_rows(&t);
    let rows = kora_rows(&kora);
    let id = rows[0].plan.id.clone();
    // two ops on one row
    let ops = json!([
        {"op": "kora_score", "target": id, "verdict": "right", "note": "n"},
        {"op": "kora_score", "target": id, "verdict": "wrong", "note": "n"}
    ]);
    let e = kora.score_plan(&ops, &who(), T0).unwrap_err();
    assert_eq!(e.code, "invalid_argument");
    assert!(e.message.contains("overlap"), "{}", e.message);
    // over 500 rows in one plan
    let base = rows[0].clone();
    let days: Vec<i64> = vec![1; 501];
    add_rows(&kora, &base, "DV-13", "many", &days);
    let ops = json!([{"op": "kora_score",
        "where": {"playbook": base.plan.playbook, "device": "DV-13"},
        "verdict": "noise", "note": "n"}]);
    let e = kora.score_plan(&ops, &who(), T0).unwrap_err();
    assert_eq!(e.code, "too_many");
    // apply must send the plan's own row count
    let ops = json!([{"op": "kora_score", "target": id, "verdict": "right", "note": "n"}]);
    let plan = kora.score_plan(&ops, &who(), T0).unwrap();
    assert_eq!(plan["next_call"]["arguments"]["expect_rows"], 1);
    let pid = plan["plan_id"].as_str().unwrap();
    for wrong in [None, Some(7)] {
        let e = kora
            .score_apply(pid, "k-caps-0001", wrong, &who(), T0 + 1)
            .unwrap_err();
        assert_eq!(e.code, "invalid_argument");
    }
    // the plan is still there for the right number
    kora.score_apply(pid, "k-caps-0002", Some(1), &who(), T0 + 2)
        .unwrap();
}

#[test]
fn notes_are_scrubbed_labelled_and_an_agent_has_a_daily_limit() {
    let t = Tmp::new("scrub");
    let kora = with_rows(&t);
    let id = kora_rows(&kora)[0].plan.id.clone();
    let ops = json!([{"op": "kora_score", "target": id, "verdict": "noise",
        "note": "token was Bearer abcdefghijklmnopqrstuvwxyz0123456789 in the log"}]);
    let plan = kora.score_plan(&ops, &who(), T0).unwrap();
    let done = apply(&kora, &plan, "k-scrub-0001", T0 + 1).unwrap();
    assert_eq!(done["audit"]["session"], "s-1-aaaa");
    let row = view_rows(&kora)
        .into_iter()
        .find(|r| r["id"] == id.as_str())
        .unwrap();
    let note = row["score"]["note"].as_str().unwrap();
    assert!(!note.contains("abcdefghijklmnop"), "{note}");
    assert!(
        row["score"]["note_source"]
            .as_str()
            .unwrap()
            .contains("agent")
    );
    assert_eq!(row["score"]["session"], "s-1-aaaa");
    // 51 missed records in a day is over the limit (20 ops per plan, so
    // three plans); the plan that crosses it writes nothing
    let miss_plan = |from: i64, n: i64, at: i64| {
        let ops: Vec<Value> = (from..from + n)
            .map(|i| {
                json!({"op": "kora_miss", "device": "DV-13", "time_ms": T0 + i * 60_000,
                "what": format!("thing {i}")})
            })
            .collect();
        kora.score_plan(&json!(ops), &who(), at).unwrap()
    };
    apply(&kora, &miss_plan(0, 20, T0 + 5), "k-scrub-0002", T0 + 6).unwrap();
    apply(&kora, &miss_plan(20, 20, T0 + 7), "k-scrub-0003", T0 + 8).unwrap();
    let before = kora.with_real(|e| e.marks().len());
    let e = apply(&kora, &miss_plan(40, 11, T0 + 9), "k-scrub-0004", T0 + 10).unwrap_err();
    assert_eq!(e.code, "too_many");
    assert_eq!(kora.with_real(|e| e.marks().len()), before);
}

#[test]
fn time_text_is_utc_and_checked() {
    assert_eq!(parse_time("1970-01-02 00:00"), Some(DAY));
    assert_eq!(parse_time("1970-01-01T01:02:03Z"), Some(3_723_000));
    assert_eq!(parse_time("1970-01-01 25:00"), None);
    assert_eq!(parse_time("1970-13-01 00:00"), None);
    assert_eq!(parse_time("yesterday"), None);
}

#[test]
fn a_miss_about_a_digest_row_or_an_incident_belongs_to_one_occurrence() {
    let t = Tmp::new("occ");
    let kora = with_rows(&t);
    // a digest row (no incident): device + template + the row's own time
    let a = json!([{"op": "kora_miss", "device": "DV-13", "template": "fp-aaaa1111",
        "time_ms": T0, "what": "error line no playbook explains; the service was down"}]);
    let b = json!([{"op": "kora_miss", "device": "DV-13", "template": "fp-bbbb2222",
        "time_ms": T0, "what": "error line no playbook explains; the service was down"}]);
    let pa = kora.score_plan(&a, &who(), T0 + 5).unwrap();
    let pb = kora.score_plan(&b, &who(), T0 + 5).unwrap();
    assert_eq!(pa["ops"][0]["template"], "fp-aaaa1111");
    assert_ne!(
        pa["ops"][0]["id"], pb["ops"][0]["id"],
        "two templates at one minute are two records"
    );
    apply(&kora, &pa, "k-occ-0001", T0 + 5).unwrap();
    // an incident: the plan names the occurrence the mark covers
    let inc = kora.incidents_view(true, REAL, 10, T0 + 10)["incidents"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let ops = json!([{"op": "kora_score", "target": inc, "verdict": "missed",
        "note": "she planned for it but missed the real cause"}]);
    let p1 = kora.score_plan(&ops, &who(), T0 + 10).unwrap();
    let occ = &p1["ops"][0]["occurrences"][0];
    assert_eq!(occ["incident"], inc.as_str());
    assert!(occ["record"].as_str().unwrap().starts_with("miss-"));
    apply(&kora, &p1, "k-occ-0002", T0 + 10).unwrap();
    // the same occurrence again is the same record, not a second one
    let p2 = kora.score_plan(&ops, &who(), T0 + 20).unwrap();
    assert_eq!(p2["ops"][0]["occurrences"][0]["record"], occ["record"]);
    apply(&kora, &p2, "k-occ-0003", T0 + 20).unwrap();
    assert_eq!(kora.scorecard(REAL, 14)["totals"]["missed"], 2);
}

#[test]
fn after_a_restart_a_new_plan_has_a_new_id_and_key_and_a_used_key_stays_used() {
    let t = Tmp::new("restart");
    let kora = with_rows(&t);
    let base = kora_rows(&kora)[0].clone();
    let more = add_rows(&kora, &base, "DV-13", "again", &[1, 2]);
    let ops =
        |id: &str, v: &str| json!([{"op": "kora_score", "target": id, "verdict": v, "note": "n"}]);
    let first = kora
        .score_plan(&ops(&more[0], "right"), &who(), T0)
        .unwrap();
    let key = first["next_call"]["arguments"]["idempotency_key"]
        .as_str()
        .unwrap()
        .to_string();
    let done = apply(&kora, &first, &key, T0 + 1).unwrap();
    assert_eq!(done["marked"], 1);
    drop(kora);

    // the restarted server, and the same agent on a new session
    let kora = open(t.path());
    let mut again = who();
    again.session = "s-2-bbbb".into();
    let second = kora
        .score_plan(&ops(&more[1], "right"), &again, T0 + 2)
        .unwrap();
    assert_ne!(second["plan_id"], first["plan_id"]);
    let new_key = second["next_call"]["arguments"]["idempotency_key"]
        .as_str()
        .unwrap();
    assert_ne!(new_key, key);
    // the used key with another plan is refused, and nothing is written
    let e = apply_as(&kora, &second, &key, &again, T0 + 3).unwrap_err();
    assert_eq!(e.code, "idempotency_key_reused");
    assert!(kora.with_real(|e| !e.marks().contains_key(&more[1])));
    // a true retry of the first call still answers its result
    let retry = apply_as(&kora, &first, &key, &again, T0 + 4).unwrap();
    assert_eq!(retry["replayed"], true);
    assert_eq!(retry["marked"], 1);
    // and the new plan's mark lands under its own key
    let done = apply_as(&kora, &second, new_key, &again, T0 + 5).unwrap();
    assert_eq!(done["marked"], 1);
    assert!(done["replayed"] != true);
    assert!(kora.with_real(|e| e.marks().contains_key(&more[1])));
}

/// FT-1877: the server stopped between the marks and the saved result. The
/// state it leaves is taken from a real apply, held while it writes the marks
/// (FT-1880): the marks file is a pipe nobody reads yet, so the key file read
/// then holds what was saved before any mark.
#[test]
fn a_retry_after_a_cut_off_apply_says_it_cannot_tell() {
    let t = Tmp::new("cutoff");
    let kora = with_rows(&t);
    let base = kora_rows(&kora)[0].clone();
    let row = add_rows(&kora, &base, "DV-13", "cut", &[1]).remove(0);
    let ops = json!([{"op": "kora_score", "target": row, "verdict": "right", "note": "n"}]);
    let plan = kora.score_plan(&ops, &who(), T0).unwrap();
    let marks = t.path().join("kora/real/marks.jsonl");
    let _ = std::fs::remove_file(&marks);
    let made = std::process::Command::new("mkfifo")
        .arg(&marks)
        .status()
        .unwrap();
    assert!(made.success());
    let file = t.path().join("kora/score_keys.json");
    let cut = std::thread::scope(|s| {
        let call = s.spawn(|| apply(&kora, &plan, "k-cut-0001", T0 + 1));
        let mut cut = None;
        for _ in 0..1000 {
            let saved = std::fs::read_to_string(&file).unwrap_or_default();
            if saved.contains("k-cut-0001") {
                cut = Some(saved);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let held = !call.is_finished();
        assert!(held, "the apply was still writing its marks");
        // read the marks, so that the call ends whatever was seen
        std::io::copy(
            &mut std::fs::File::open(&marks).unwrap(),
            &mut std::io::sink(),
        )
        .unwrap();
        call.join().unwrap().unwrap();
        cut.expect("the key is saved before the marks")
    });
    drop(kora);
    std::fs::remove_file(&marks).unwrap();
    std::fs::write(&file, cut).unwrap();

    let kora = open(t.path());
    // the kernel is told, so no item write takes the key (FT-1880)
    assert!(kora.score_key_used(&who().agent, "k-cut-0001"));
    assert!(!kora.score_key_used(&who().agent, "k-cut-0002"));
    let r = apply(&kora, &plan, "k-cut-0001", T0 + 2).unwrap();
    assert_eq!(r["unknown"], true, "{r}");
    assert_eq!(r["in_progress"], false, "{r}");
    assert!(
        r["note"].as_str().unwrap().contains("cannot be told"),
        "{r}"
    );
}

#[test]
fn two_calls_at_once_with_one_key_write_once() {
    for round in 0..8 {
        let t = Tmp::new("atonce");
        let kora = with_rows(&t);
        let base = kora_rows(&kora)[0].clone();
        let more = add_rows(&kora, &base, "DV-13", "two", &[1, 2]);
        let plan = |id: &str| {
            let ops = json!([{"op": "kora_score", "target": id, "verdict": "right", "note": "n"}]);
            kora.score_plan(&ops, &who(), T0).unwrap()
        };
        let plans = [plan(&more[0]), plan(&more[1])];
        let gate = std::sync::Barrier::new(2);
        let key = format!("k-once-{round:04}");
        let done: Vec<_> = std::thread::scope(|s| {
            let calls: Vec<_> = plans
                .iter()
                .map(|p| {
                    s.spawn(|| {
                        gate.wait();
                        apply(&kora, p, &key, T0 + 1)
                    })
                })
                .collect();
            calls.into_iter().map(|c| c.join().unwrap()).collect()
        });
        assert_eq!(done.iter().filter(|r| r.is_ok()).count(), 1, "{done:?}");
        assert!(
            done.iter()
                .any(|r| matches!(r, Err(e) if e.code == "idempotency_key_reused")),
            "{done:?}"
        );
        let marked =
            kora.with_real(|e| more.iter().filter(|id| e.marks().contains_key(*id)).count());
        assert_eq!(marked, 1);
    }
}

#[test]
fn a_damaged_key_file_is_kept_aside_and_said_in_health() {
    let t = Tmp::new("damaged");
    drop(with_rows(&t));
    std::fs::write(t.path().join("kora/score_keys.json"), "{not json").unwrap();
    let kora = open(t.path());
    let h = kora.health_view(T0);
    assert!(
        h["score_keys_error"]
            .as_str()
            .unwrap()
            .contains("score_keys.json not read"),
        "{h}"
    );
    assert!(t.path().join("kora/score_keys.json.bad").exists());
    // deleting the file clears it at once (FT-1880)
    let aside = t.path().join("kora/score_keys.json.bad");
    let bytes = std::fs::read(&aside).unwrap();
    std::fs::remove_file(&aside).unwrap();
    let h = kora.health_view(T0);
    assert!(h["score_keys_error"].is_null(), "{h}");
    std::fs::write(&aside, bytes).unwrap();
    drop(kora);
    // still said after the next restart
    let h = open(t.path()).health_view(T0);
    assert!(h["score_keys_error"].is_string(), "{h}");
}

// ---- FT-1402: each occurrence of an incident is scored apart ----

const MIN: i64 = 60_000;

/// A full disk on DV-13, said or cleared at `t`.
fn disk(kora: &Kora, k: &Ed25519KeyPair, state: &str, t: i64) {
    let e = Event::new(
        "DV-13",
        Source::Metrics,
        t,
        Severity::Warning,
        "disk / is 91% full",
    )
    .with_field("condition", "disk_full")
    .with_field("subject", "/")
    .with_field("state", state);
    let id = format!("b-disk-{t}");
    let r = post(kora, k, &batch_of("DV-13", &id, vec![e], t), t);
    assert_eq!(r.status, 200, "{r:?}");
}

fn disk_incident(kora: &Kora, now: i64) -> Value {
    let v = kora.incidents_view(false, REAL, 10, now);
    let all = v["incidents"].as_array().unwrap();
    assert_eq!(all.len(), 1, "{all:?}");
    all[0].clone()
}

/// Score `target` through plan and apply, and give the plan.
fn score(kora: &Kora, target: &str, verdict: &str, key: &str, now: i64) -> Value {
    let ops = json!([{"op": "kora_score", "target": target, "verdict": verdict, "note": "n"}]);
    let plan = kora.score_plan(&ops, &who(), now).unwrap();
    apply(kora, &plan, key, now).unwrap();
    plan
}

#[test]
fn two_returns_of_one_incident_are_two_misses_and_one_marked_twice_is_one() {
    let t = Tmp::new("returns");
    let kora = open(t.path());
    let k = enrol(&kora, "DV-13");
    disk(&kora, &k, "over", T0);
    let inc = disk_incident(&kora, T0)["id"].as_str().unwrap().to_string();

    let mut records = Vec::new();
    for (n, at) in [(2, T0 + 20 * MIN), (3, T0 + 40 * MIN)] {
        disk(&kora, &k, "cleared", at - 10 * MIN);
        disk(&kora, &k, "over", at);
        assert_eq!(disk_incident(&kora, at)["reopens"], n - 1);
        let plan = score(&kora, &inc, "missed", &format!("k-ret-{n}-a"), at + 1);
        let occ = &plan["ops"][0]["occurrences"][0];
        assert_eq!(occ["occurrence"], n, "{occ}");
        assert!(occ["already_marked"].is_null(), "{occ}");
        assert!(occ["came_back"].is_string(), "{occ}");
        records.push(occ["record"].as_str().unwrap().to_string());
        // the same return again: the same record
        let again = score(&kora, &inc, "missed", &format!("k-ret-{n}-b"), at + 2);
        let occ = &again["ops"][0]["occurrences"][0];
        assert_eq!(occ["record"], records.last().unwrap().as_str());
        assert_eq!(occ["already_marked"], "missed");
        if n == 3 {
            assert_eq!(occ["recorded_earlier"][0]["occurrence"], 2, "{occ}");
            assert_eq!(occ["recorded_earlier"][0]["record"], records[0].as_str());
        }
    }
    assert_ne!(records[0], records[1]);
    assert_eq!(kora.scorecard(REAL, 14)["totals"]["missed"], 2);
    // a record withdrawn by its id keeps the occurrence it named
    score(&kora, &records[0], "noise", "k-ret-off", T0 + 45 * MIN);
    let kept = kora.with_real(|e| e.marks()[&records[0]].clone());
    assert_eq!(kept.occurrence, Some(2));
    assert_eq!(kept.incident.as_deref(), Some(inc.as_str()));
}

#[test]
fn flynns_miss_on_an_incident_is_of_the_occurrence_it_is_in() {
    let t = Tmp::new("portal-miss");
    let kora = open(t.path());
    let k = enrol(&kora, "DV-13");
    disk(&kora, &k, "over", T0);
    let inc = disk_incident(&kora, T0)["id"].as_str().unwrap().to_string();
    let flynn = |now: i64| {
        kora.mark(REAL, &inc, Verdict::Missed, "no", "flynn (portal)", now)
            .unwrap()
    };
    // the first occurrence is stored as before, and an agent's mark of it
    // is the same record
    assert_eq!(flynn(T0 + 1).target, inc);
    let plan = score(&kora, &inc, "missed", "k-portal-1", T0 + 2);
    assert_eq!(plan["ops"][0]["occurrences"][0]["record"], inc.as_str());
    assert_eq!(kora.scorecard(REAL, 14)["totals"]["missed"], 1);

    disk(&kora, &k, "cleared", T0 + 10 * MIN);
    disk(&kora, &k, "over", T0 + 20 * MIN);
    let second = flynn(T0 + 21 * MIN);
    assert!(second.target.starts_with("miss-"), "{}", second.target);
    assert_eq!(second.occurrence, Some(2));
    assert_eq!(flynn(T0 + 22 * MIN).target, second.target);
    assert_eq!(kora.scorecard(REAL, 14)["totals"]["missed"], 2);
}

/// Score `target` through plan and apply, and give what apply said.
fn applied(kora: &Kora, target: &str, verdict: &str, key: &str, now: i64) -> Value {
    let ops = json!([{"op": "kora_score", "target": target, "verdict": verdict, "note": "n"}]);
    let plan = kora.score_plan(&ops, &who(), now).unwrap();
    apply(kora, &plan, key, now).unwrap()
}

fn disk_rows(kora: &Kora, unscored: bool) -> Vec<Value> {
    kora.would_haves_view(&kora::views::WouldHaveQuery {
        playbook: Some("disk_full".into()),
        unscored,
        ..Default::default()
    })["would_haves"]
        .as_array()
        .unwrap()
        .clone()
}

fn disk_score(kora: &Kora) -> Value {
    kora.scorecard(REAL, 14)["playbooks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["playbook"] == "disk_full")
        .cloned()
        .unwrap()
}

/// The scorecard's and the brief's `unscored` are one number.
fn same_unscored(kora: &Kora, now: i64) {
    assert_eq!(
        kora.scorecard(REAL, 14)["totals"]["unscored"],
        kora.brief_block(now)["unscored"]
    );
}

/// One full disk, and its row's id.
fn disk_row(t: &Tmp) -> (Kora, Ed25519KeyPair, String) {
    let kora = open(t.path());
    let k = enrol(&kora, "DV-13");
    disk(&kora, &k, "over", T0);
    let id = disk_rows(&kora, false)[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    (kora, k, id)
}

/// Cleared and back within the plan's cooldown: no new row.
fn comes_back(kora: &Kora, k: &Ed25519KeyPair, at: i64) {
    disk(kora, k, "cleared", at - MIN);
    disk(kora, k, "over", at);
    assert_eq!(disk_rows(kora, false).len(), 1);
}

fn flynn(kora: &Kora, id: &str, v: Verdict, now: i64) {
    kora.mark(REAL, id, v, "n", "flynn (portal)", now).unwrap();
}

#[test]
fn a_return_is_scored_beside_the_first_time_and_flynn_overrules_only_it() {
    let t = Tmp::new("row-back");
    let (kora, k, id) = disk_row(&t);
    flynn(&kora, &id, Verdict::Agreed, T0 + MIN);
    assert!(disk_rows(&kora, true).is_empty());
    assert_eq!(disk_score(&kora)["would_haves"], 1);

    comes_back(&kora, &k, T0 + 20 * MIN);
    let back = disk_rows(&kora, true);
    assert_eq!(back.len(), 1, "{back:?}");
    assert_eq!(back[0]["returned_since_score"], 1);
    assert!(back[0]["score"].is_null(), "{back:?}");
    assert_eq!(back[0]["earlier_scores"][0]["who"], "flynn");
    let s = disk_score(&kora);
    assert_eq!(
        (&s["would_haves"], &s["agreed"], &s["unscored"]),
        (&json!(2), &json!(1), &json!(1))
    );
    assert_eq!(s["returned_since_score"], 1, "{s}");

    // the agent's wrong is of the return: Flynn's right still counts
    let new = applied(&kora, &id, "wrong", "k-back-1", T0 + 30 * MIN);
    assert_eq!(new["counted"], 1, "{new}");
    let s = disk_score(&kora);
    assert_eq!(
        (&s["agreed"], &s["wrong"], &s["unscored"]),
        (&json!(1), &json!(1), &json!(0))
    );
    assert_eq!(s["by_agent"]["wrong"], 1);
    let row = &disk_rows(&kora, false)[0];
    assert_eq!(row["score"]["who"], "agent");
    assert_eq!(row["earlier_scores"][0]["verdict"], "agreed");

    // Flynn overrules that one only, and an agent after him changes neither
    flynn(&kora, &id, Verdict::Noise, T0 + 40 * MIN);
    let late = applied(&kora, &id, "wrong", "k-back-2", T0 + 41 * MIN);
    assert_eq!(late["kept_as_history_only"], 1, "{late}");
    let s = disk_score(&kora);
    assert_eq!(
        (&s["agreed"], &s["noise"], &s["wrong"]),
        (&json!(1), &json!(1), &json!(0))
    );
    assert_eq!(s["would_haves"], 2);

    // a second return: a third occurrence, the two before stay
    comes_back(&kora, &k, T0 + 60 * MIN);
    let s = disk_score(&kora);
    assert_eq!(
        (&s["would_haves"], &s["agreed"], &s["noise"]),
        (&json!(3), &json!(1), &json!(1))
    );
}

#[test]
fn a_where_picks_up_a_row_that_came_back() {
    let t = Tmp::new("row-where");
    let (kora, k, id) = disk_row(&t);
    score(&kora, &id, "right", "k-where-1", T0 + MIN);
    comes_back(&kora, &k, T0 + 20 * MIN);
    let ops = json!([{"op": "kora_score", "where": {"playbook": "disk_full"},
        "verdict": "right", "note": "n"}]);
    let plan = kora.score_plan(&ops, &who(), T0 + 30 * MIN).unwrap();
    assert_eq!(plan["ops"][0]["rows"], 1, "{plan}");
    assert_eq!(plan["ops"][0]["rows_back_since_scored"], 1, "{plan}");
    apply(&kora, &plan, "k-where-2", T0 + 30 * MIN).unwrap();
    assert!(disk_rows(&kora, true).is_empty());
    assert_eq!(disk_score(&kora)["agreed"], 2);
    same_unscored(&kora, T0 + 31 * MIN);
}

#[test]
fn a_return_between_plan_and_apply_is_not_covered_unseen() {
    let t = Tmp::new("row-race");
    let (kora, k, id) = disk_row(&t);
    let inc = disk_incident(&kora, T0)["id"].as_str().unwrap().to_string();
    for (n, target, v) in [(1, &id, "right"), (2, &inc, "missed")] {
        let ops = json!([{"op": "kora_score", "target": target, "verdict": v, "note": "n"}]);
        let at = T0 + n * 20 * MIN;
        let plan = kora.score_plan(&ops, &who(), at - 2 * MIN).unwrap();
        comes_back(&kora, &k, at);
        let e = apply(&kora, &plan, &format!("k-race-{n}"), at + MIN).unwrap_err();
        assert_eq!(e.code, "conflict", "{}", e.message);
        assert!(
            e.message.contains("came back since the plan"),
            "{}",
            e.message
        );
        assert!(kora.with_real(|e| e.marks().is_empty()));
    }
}

#[test]
fn a_miss_flynn_taps_between_plan_and_apply_counts_once() {
    let t = Tmp::new("miss-race");
    let (kora, _, _) = disk_row(&t);
    let inc = disk_incident(&kora, T0)["id"].as_str().unwrap().to_string();
    let ops = json!([{"op": "kora_score", "target": inc, "verdict": "missed", "note": "n"}]);
    let plan = kora.score_plan(&ops, &who(), T0 + MIN).unwrap();
    flynn(&kora, &inc, Verdict::Missed, T0 + 2 * MIN);
    apply(&kora, &plan, "k-miss-race", T0 + 3 * MIN).unwrap();
    assert_eq!(kora.scorecard(REAL, 14)["totals"]["missed"], 1);
}

/// Take `keys` out of every line of a store file, as one written before
/// them would read.
fn as_stored_before(path: &Path, keys: &[&str]) {
    let text = std::fs::read_to_string(path).unwrap();
    let lines: String = text
        .lines()
        .map(|l| {
            let mut v: Value = serde_json::from_str(l).unwrap();
            for k in keys {
                v.as_object_mut().unwrap().remove(*k);
            }
            format!("{v}\n")
        })
        .collect();
    std::fs::write(path, lines).unwrap();
}

fn old_store(t: &Tmp) {
    let dir = t.path().join("kora/real");
    as_stored_before(
        &dir.join("marks.jsonl"),
        &["incident", "occurrence", "of_return_ms"],
    );
    as_stored_before(&dir.join("incidents.jsonl"), &["returned_ms"]);
}

#[test]
fn a_whole_store_from_before_gives_the_same_totals() {
    let t = Tmp::new("old-store");
    let (kora, k, id) = disk_row(&t);
    let inc = disk_incident(&kora, T0)["id"].as_str().unwrap().to_string();
    // it came back before anything was marked
    comes_back(&kora, &k, T0 + 20 * MIN);
    flynn(&kora, &id, Verdict::Agreed, T0 + 21 * MIN);
    score(&kora, &id, "wrong", "k-old-1", T0 + 22 * MIN);
    score(&kora, &inc, "missed", "k-old-2", T0 + 23 * MIN);
    let totals = |kora: &Kora| kora.scorecard(REAL, 14)["totals"].clone();
    let before = totals(&kora);
    assert_eq!(
        (&before["agreed"], &before["wrong"]),
        (&json!(1), &json!(0))
    );
    assert_eq!(before["missed"], 1);
    drop(kora);
    old_store(&t);
    let kora = open(t.path());
    assert_eq!(totals(&kora), before);
    same_unscored(&kora, T0 + 30 * MIN);
}

#[test]
fn a_miss_stored_before_of_an_incident_that_had_come_back_counts_once() {
    let t = Tmp::new("old-miss");
    let (kora, k, _) = disk_row(&t);
    let inc = disk_incident(&kora, T0)["id"].as_str().unwrap().to_string();
    // marked, then back: before, nothing said when a return was
    flynn(&kora, &inc, Verdict::Missed, T0 + MIN);
    comes_back(&kora, &k, T0 + 20 * MIN);
    drop(kora);
    old_store(&t);
    let kora = open(t.path());
    // seen again, no new return
    disk(&kora, &k, "over", T0 + 30 * MIN);
    assert_eq!(disk_incident(&kora, T0 + 30 * MIN)["reopens"], 1);
    score(&kora, &inc, "missed", "k-oldm-2", T0 + 31 * MIN);
    assert_eq!(kora.scorecard(REAL, 14)["totals"]["missed"], 1);
}

/// The number that names the occurrence a row is in.
fn occurrence_of(kora: &Kora) -> i64 {
    disk_rows(kora, false)[0]["occurrence"]
        .as_i64()
        .unwrap_or(0)
}

fn shown(
    kora: &Kora,
    id: &str,
    v: Verdict,
    occurrence: Option<i64>,
    now: i64,
) -> Result<(), String> {
    kora.mark_shown(REAL, id, v, "n", "flynn (portal)", occurrence, now)
        .map(|_| ())
}

#[test]
fn an_earlier_occurrence_can_be_corrected_by_naming_it() {
    let t = Tmp::new("row-earlier");
    let (kora, k, id) = disk_row(&t);
    score(&kora, &id, "wrong", "k-early-1", T0 + MIN);
    comes_back(&kora, &k, T0 + 20 * MIN);
    flynn(&kora, &id, Verdict::Agreed, T0 + 21 * MIN);
    let row = &disk_rows(&kora, false)[0];
    let first = row["earlier_scores"][0]["occurrence"].as_i64().unwrap();
    assert_eq!(first, 0, "{row}");
    assert_eq!(occurrence_of(&kora), T0 + 20 * MIN);
    assert_eq!(disk_score(&kora)["wrong"], 1);

    // the mistaken wrong of the first one, from the page
    shown(&kora, &id, Verdict::Agreed, Some(first), T0 + 22 * MIN).unwrap();
    let s = disk_score(&kora);
    assert_eq!((&s["agreed"], &s["wrong"]), (&json!(2), &json!(0)), "{s}");
    assert!(shown(&kora, &id, Verdict::Noise, Some(7), T0 + 23 * MIN).is_err());

    // and by an agent, through plan and apply
    comes_back(&kora, &k, T0 + 40 * MIN);
    let second = T0 + 20 * MIN;
    score(&kora, &id, "wrong", "k-early-2", T0 + 41 * MIN);
    for (n, target) in [
        json!({"target": id, "occurrence": T0 + 40 * MIN}),
        json!({"targets": [{"id": id, "occurrence": second}]}),
    ]
    .into_iter()
    .enumerate()
    {
        let mut op = target;
        op["op"] = json!("kora_score");
        op["verdict"] = json!("noise");
        op["note"] = json!("n");
        let now = T0 + 42 * MIN + n as i64;
        let plan = kora.score_plan(&json!([op]), &who(), now).unwrap();
        apply(&kora, &plan, &format!("k-early-n{n}"), now).unwrap();
    }
    // Flynn's mark of the second occurrence still wins over the agent's
    let s = disk_score(&kora);
    assert_eq!(
        (&s["agreed"], &s["noise"], &s["wrong"]),
        (&json!(2), &json!(1), &json!(0)),
        "{s}"
    );
    let ops = json!([{"op": "kora_score", "target": id, "occurrence": 7,
        "verdict": "noise", "note": "n"}]);
    let e = kora.score_plan(&ops, &who(), T0 + 45 * MIN).unwrap_err();
    assert_eq!(e.code, "not_found", "{}", e.message);
}

#[test]
fn an_earlier_miss_can_be_corrected_by_naming_it() {
    let t = Tmp::new("miss-earlier");
    let (kora, k, _) = disk_row(&t);
    let inc = disk_incident(&kora, T0)["id"].as_str().unwrap().to_string();
    score(&kora, &inc, "missed", "k-em-1", T0 + MIN);
    comes_back(&kora, &k, T0 + 20 * MIN);
    let ops = json!([{"op": "kora_score", "target": inc, "occurrence": 1,
        "verdict": "missed", "note": "again"}]);
    let plan = kora.score_plan(&ops, &who(), T0 + 21 * MIN).unwrap();
    apply(&kora, &plan, "k-em-2", T0 + 21 * MIN).unwrap();
    // the same record again, not a second miss
    assert_eq!(kora.scorecard(REAL, 14)["totals"]["missed"], 1);
    shown(&kora, &inc, Verdict::Missed, Some(1), T0 + 22 * MIN).unwrap();
    assert_eq!(kora.scorecard(REAL, 14)["totals"]["missed"], 1);
}

#[test]
fn a_page_that_names_no_occurrence_is_told_the_row_came_back() {
    let t = Tmp::new("row-stale");
    let (kora, k, id) = disk_row(&t);
    // never back: no occurrence is needed
    shown(&kora, &id, Verdict::Noise, None, T0 + MIN).unwrap();
    comes_back(&kora, &k, T0 + 20 * MIN);
    let e = shown(&kora, &id, Verdict::Agreed, None, T0 + 21 * MIN).unwrap_err();
    assert!(e.contains("this came back, reload"), "{e}");
    assert_eq!(disk_score(&kora)["agreed"], 0);
    let now = Some(occurrence_of(&kora));
    shown(&kora, &id, Verdict::Agreed, now, T0 + 22 * MIN).unwrap();
    // scored since: a mark that names none is of that one
    shown(&kora, &id, Verdict::Wrong, None, T0 + 23 * MIN).unwrap();
    let s = disk_score(&kora);
    assert_eq!((&s["noise"], &s["wrong"]), (&json!(1), &json!(1)), "{s}");
}

#[test]
fn an_unscored_return_stays_when_its_incident_leaves_memory() {
    let t = Tmp::new("row-gone");
    let (kora, k, id) = disk_row(&t);
    let inc = disk_incident(&kora, T0)["id"].as_str().unwrap().to_string();
    flynn(&kora, &id, Verdict::Agreed, T0 + MIN);
    comes_back(&kora, &k, T0 + 20 * MIN);
    // planned for the current occurrence, then the incident is dropped
    let ops = json!([{"op": "kora_score", "target": id, "verdict": "right", "note": "n"}]);
    let plan = kora.score_plan(&ops, &who(), T0 + 21 * MIN).unwrap();
    kora.with_real_mut(|e| e.forget_incident(&inc));
    let back = disk_rows(&kora, true);
    assert_eq!(back.len(), 1, "{back:?}");
    assert_eq!(back[0]["returned_since_score"], 1, "{back:?}");
    apply(&kora, &plan, "k-gone-1", T0 + 22 * MIN).unwrap();
    drop(kora);
    // and over a restart
    let kora = open(t.path());
    kora.with_real_mut(|e| e.forget_incident(&inc));
    assert_eq!(disk_score(&kora)["would_haves"], 2);
}

#[test]
fn marks_stored_before_occurrences_still_load() {
    let old = r#"{"ns":"real","target":"miss-0000000000000000","verdict":"missed",
        "by":"remote-claude","at_ms":1,"who":"agent"}"#;
    let m: kora::model::Mark = serde_json::from_str(old).unwrap();
    assert_eq!((m.incident, m.occurrence), (None, None));
}

// ---- FT-1911 ----

#[test]
fn occurrences_past_the_twenty_shown_are_still_named() {
    let t = Tmp::new("row-many");
    let (kora, k, id) = disk_row(&t);
    flynn(&kora, &id, Verdict::Agreed, T0 + MIN);
    for n in 1..=24 {
        comes_back(&kora, &k, T0 + n * 20 * MIN);
        flynn(&kora, &id, Verdict::Agreed, T0 + n * 20 * MIN + MIN);
    }
    let row = &disk_rows(&kora, false)[0];
    assert_eq!(row["earlier_scores"].as_array().unwrap().len(), 20);
    assert_eq!(row["earlier_scores_left_out"], 4, "{row}");
    assert_eq!(
        row["earlier_occurrences_left_out"],
        json!([T0 + 60 * MIN, T0 + 40 * MIN, T0 + 20 * MIN, 0]),
        "{row}"
    );
    shown(&kora, &id, Verdict::Wrong, Some(0), T0 + 600 * MIN).unwrap();
    assert_eq!(disk_score(&kora)["wrong"], 1);
}

#[test]
fn an_occurrence_sent_with_a_missed_record_is_refused() {
    let t = Tmp::new("miss-occ");
    let (kora, _, _) = disk_row(&t);
    let inc = disk_incident(&kora, T0)["id"].as_str().unwrap().to_string();
    let plan = score(&kora, &inc, "missed", "k-mo-1", T0 + MIN);
    let record = plan["ops"][0]["occurrences"][0]["record"]
        .as_str()
        .unwrap()
        .to_string();
    let e = shown(&kora, &record, Verdict::Noise, Some(1), T0 + 2 * MIN).unwrap_err();
    assert!(e.contains("send no occurrence"), "{e}");
    let ops = json!([{"op": "kora_score", "target": record, "occurrence": 1,
        "verdict": "noise", "note": "n"}]);
    let e = kora.score_plan(&ops, &who(), T0 + 3 * MIN).unwrap_err();
    assert!(e.message.contains("send no occurrence"), "{}", e.message);
    assert_eq!(kora.scorecard(REAL, 14)["totals"]["missed"], 1);
    shown(&kora, &record, Verdict::Noise, None, T0 + 4 * MIN).unwrap();
    assert_eq!(kora.scorecard(REAL, 14)["totals"]["missed"], 0);
}

#[test]
fn the_owner_can_undo_a_mark_and_what_stood_before_counts_again() {
    let t = Tmp::new("undo");
    let (kora, _, id) = disk_row(&t);
    let now_is = |kora: &Kora| {
        let row = disk_rows(kora, false)[0].clone();
        (row["score"]["who"].clone(), row["score"]["verdict"].clone())
    };
    let undo = |kora: &Kora, at: i64| kora.unmark(REAL, &id, "flynn (portal)", None, at);
    // nothing of his yet: an agent's mark is not his to undo
    score(&kora, &id, "wrong", "k-undo-1", T0 + MIN);
    assert!(undo(&kora, T0 + 2 * MIN).is_err());

    shown(&kora, &id, Verdict::Agreed, None, T0 + 3 * MIN).unwrap();
    shown(&kora, &id, Verdict::Noise, None, T0 + 4 * MIN).unwrap();
    assert_eq!(now_is(&kora), (json!("flynn"), json!("noise")));
    undo(&kora, T0 + 5 * MIN).unwrap();
    assert_eq!(now_is(&kora), (json!("flynn"), json!("agreed")));
    undo(&kora, T0 + 6 * MIN).unwrap();
    assert_eq!(now_is(&kora), (json!("agent"), json!("wrong")));
    assert!(undo(&kora, T0 + 7 * MIN).is_err());

    // and it stays undone after a restart
    drop(kora);
    let kora = open(t.path());
    assert_eq!(now_is(&kora), (json!("agent"), json!("wrong")));
    let s = disk_score(&kora);
    assert_eq!((&s["agreed"], &s["wrong"]), (&json!(0), &json!(1)), "{s}");
}

#[test]
fn the_rows_for_the_owner_are_the_ones_named_in_the_file() {
    let t = Tmp::new("for-you");
    let kora = with_rows(&t);
    assert_eq!(kora.for_you_view()["chosen"], 0);
    let all = view_rows(&kora);
    assert!(!all.is_empty());
    let id = all[0]["id"].clone();
    std::fs::write(
        t.path().join("kora").join(REAL).join("for_you.json"),
        json!([id, "wh-gone"]).to_string(),
    )
    .unwrap();
    let v = kora.for_you_view();
    assert_eq!(v["chosen"], 2);
    let rows = v["would_haves"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["id"], id);
}
