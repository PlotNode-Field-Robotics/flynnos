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
        let p = std::env::temp_dir().join(format!(
            "kora-score-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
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
    kora.score_apply(plan["plan_id"].as_str().unwrap(), key, &who(), now)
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

#[test]
fn enough_proof_is_ten_right_none_wrong_over_fourteen_days_per_playbook_and_device() {
    let t = Tmp::new("proof");
    let kora = with_rows(&t);
    let base = kora_rows(&kora)[0].clone();
    let pb = base.plan.playbook.clone();
    // 12 device rows, a day apart, each its own event
    let mut ids = Vec::new();
    for i in 0..12i64 {
        let mut p = base.plan.clone();
        p.id = format!("wh-proof00000000{i:02}");
        p.at_ms = T0 + i * DAY;
        p.trigger.time_ms = T0 + i * DAY;
        p.trigger.fingerprint = format!("fp-proof-{i}");
        ids.push(p.id.clone());
        kora.with_real_mut(|e| e.take_tentacle_plan(p, T0 + i * DAY));
    }
    let proof = |kora: &Kora| -> Value {
        let s = kora.scorecard(REAL, 30);
        s["proof"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["playbook"] == pb.as_str() && p["device"] == "DV-13")
            .cloned()
            .unwrap()
    };
    // ten right over 9 days: not enough
    for id in &ids[..10] {
        kora.mark_as(
            REAL,
            id,
            Verdict::Agreed,
            "ok",
            "remote-claude",
            Who::Agent,
            Some("remote"),
            T0,
        )
        .unwrap();
    }
    let p = proof(&kora);
    assert_eq!(p["agreed"], 10);
    assert_eq!(p["agreed_by_agent"], 10);
    assert_eq!(p["enough"], false, "only {} days", p["span_days"]);
    // the 11th is 11 days after the first: still short of 14
    // (12 rows only reach day 11), so push two later events out
    for (n, i) in [(10usize, 20i64), (11, 21)] {
        let mut p = base.plan.clone();
        p.id = format!("wh-proofx0000000{n:02}");
        p.at_ms = T0 + i * DAY;
        p.trigger.time_ms = T0 + i * DAY;
        p.trigger.fingerprint = format!("fp-proof-x{n}");
        kora.with_real_mut(|e| e.take_tentacle_plan(p.clone(), T0 + i * DAY));
        kora.mark_as(
            REAL,
            &p.id,
            Verdict::Agreed,
            "ok",
            "remote-claude",
            Who::Agent,
            Some("remote"),
            T0,
        )
        .unwrap();
    }
    let p = proof(&kora);
    assert_eq!(p["agreed"], 12);
    assert_eq!(p["enough"], true, "{p}");
    assert_eq!(
        kora.score_summary(REAL)["proof_ready"],
        json!([format!("{pb}@DV-13")])
    );
    let pbs = kora.scorecard(REAL, 30)["playbooks"]
        .as_array()
        .unwrap()
        .clone();
    assert!(
        pbs.iter()
            .any(|x| x["playbook"] == pb.as_str() && x["enforce_evidence"] == true)
    );
    // one wrong ends it
    kora.mark_as(
        REAL,
        &ids[0],
        Verdict::Wrong,
        "no",
        "remote-claude",
        Who::Agent,
        Some("remote"),
        T0 + 1,
    )
    .unwrap();
    assert_eq!(proof(&kora)["enough"], false);
    // nine right is not ten
    kora.mark_as(
        REAL,
        &ids[0],
        Verdict::Agreed,
        "ok",
        "remote-claude",
        Who::Agent,
        Some("remote"),
        T0 + 2,
    )
    .unwrap();
    kora.mark_as(
        REAL,
        &ids[1],
        Verdict::Noise,
        "n",
        "remote-claude",
        Who::Agent,
        Some("remote"),
        T0 + 2,
    )
    .unwrap();
    kora.mark_as(
        REAL,
        &ids[2],
        Verdict::Noise,
        "n",
        "remote-claude",
        Who::Agent,
        Some("remote"),
        T0 + 2,
    )
    .unwrap();
    assert_eq!(proof(&kora)["agreed"], 10);
    // the daily summary names scored, right, wrong, noise, missed per playbook
    let s = kora.score_summary(REAL);
    for k in ["scored", "right", "wrong", "noise", "missed", "unscored"] {
        assert!(s[k].is_u64(), "{k}");
    }
    assert!(s["by_playbook"][0]["playbook"].is_string());
    let b = kora.brief_block(T0);
    assert_eq!(b["score"]["right"], 10);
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
