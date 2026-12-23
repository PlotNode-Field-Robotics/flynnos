//! FT-1367 in Kora: the unit list a Tentacle tells her, the check answers
//! on its events, and the words of a ticket for a plan with no step.
//! Synthetic data only.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kora::batch::{self, Batch};
use kora::store::RawLine;
use kora::{DeviceDirectory, DeviceInfo, Kora, KoraConfig, Level};
use kora_core::Event;
use kora_core::grant::{GRANT_V, Grant};
use kora_core::reality::{FIELD_CHECKS, UnitReport, encode_checks, units_digest};
use kora_core::wire::{CheckOutcome, Heartbeat, Severity, Source, WouldHave};
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::json;

const T0: i64 = 1_800_000_000_000;
const MIN: i64 = 60_000;

struct Tmp(PathBuf);

impl Tmp {
    fn new(tag: &str) -> Tmp {
        // tests start together, and a Mac's clock counts whole microseconds
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!(
            "kora-reality-{tag}-{}-{}-{}",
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
            "DV-6" | "DV-10" | "DV-13" => Some(DeviceInfo {
                id: id.into(),
                name: "box".into(),
                ready: true,
            }),
            _ => None,
        }
    }
}

fn open(dir: &Path) -> Kora {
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
        T0,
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

fn hb(device: &str, seq: u64, now: i64, units: Option<UnitReport>) -> Heartbeat {
    Heartbeat {
        v: kora_core::wire::HEARTBEAT_V,
        device: device.into(),
        time_ms: now,
        seq,
        tentacle_version: "0.3.30".into(),
        interval_ms: 60_000,
        uptime_s: 100,
        spool_depth: 0,
        spool_dropped: 0,
        parked: 0,
        held: 0,
        collectors: BTreeMap::new(),
        units,
        state: None,
    }
}

fn enrol(kora: &Kora, device: &str, now: i64) -> Ed25519KeyPair {
    let k = keypair();
    let r = post(
        kora,
        &k,
        &batch_of(device, "b-hello", vec![], vec![], now),
        now,
    );
    assert_eq!(r.status, 403, "{r:?}");
    let fp = batch::key_fingerprint(&k.public_key().as_ref().try_into().unwrap());
    kora.accept(device, &fp[..8], now).unwrap();
    k
}

fn report(names: &[&str], full: bool) -> UnitReport {
    let set: std::collections::BTreeSet<String> = names.iter().map(|s| s.to_string()).collect();
    UnitReport {
        digest: units_digest(&set),
        names: full.then(|| set.into_iter().collect()),
    }
}

fn failed(unit: &str, t: i64) -> Event {
    Event::new(
        "DV-13",
        Source::Systemd,
        t,
        Severity::Error,
        format!("{unit}: Failed with result 'exit-code'."),
    )
    .with_unit(unit)
}

fn last_plan(kora: &Kora, unit: &str) -> WouldHave {
    kora.with_real(|e| {
        e.would_haves()
            .rev()
            .find(|w| {
                w.plan.playbook == "unit_failed" && w.plan.trigger.unit.as_deref() == Some(unit)
            })
            .map(|w| w.plan.clone())
            .expect("a plan")
    })
}

fn restarts(p: &WouldHave) -> bool {
    p.actions.iter().any(|a| a.verb == "restart_unit")
}

#[test]
fn the_unit_list_in_a_heartbeat_gives_her_own_plans_their_restart() {
    let t = Tmp::new("units");
    let kora = open(t.path());
    let k = enrol(&kora, "DV-13", T0);
    // before any list: no restart step
    post(
        &kora,
        &k,
        &batch_of("DV-13", "b-1", vec![failed("a.service", T0)], vec![], T0),
        T0,
    );
    assert!(!restarts(&last_plan(&kora, "a.service")));
    // the device tells her its units
    let now = T0 + 20 * MIN;
    post(
        &kora,
        &k,
        &batch_of(
            "DV-13",
            "b-2",
            vec![failed("b.service", now)],
            vec![hb(
                "DV-13",
                1,
                now,
                Some(report(&["b.service", "c.timer"], true)),
            )],
            now,
        ),
        now,
    );
    assert!(restarts(&last_plan(&kora, "b.service")));
    // a unit not in the list still gets none
    let now = T0 + 21 * MIN;
    post(
        &kora,
        &k,
        &batch_of(
            "DV-13",
            "b-3",
            vec![failed("zzz.service", now)],
            vec![hb(
                "DV-13",
                2,
                now,
                Some(report(&["b.service", "c.timer"], false)),
            )],
            now,
        ),
        now,
    );
    assert!(!restarts(&last_plan(&kora, "zzz.service")));
}

#[test]
fn a_digest_alone_keeps_the_list_alive_and_silence_ages_it_out() {
    let t = Tmp::new("age");
    let kora = open(t.path());
    // every plan kept as its own row, to read each one (FT-1864 folds repeats)
    kora.set_act_mode(true);
    let k = enrol(&kora, "DV-13", T0);
    let r = report(&["b.service"], true);
    post(
        &kora,
        &k,
        &batch_of(
            "DV-13",
            "b-1",
            vec![],
            vec![hb("DV-13", 1, T0, Some(r))],
            T0,
        ),
        T0,
    );
    // heartbeats with only the digest, for an hour: still known
    for i in 1..=60 {
        let now = T0 + i * MIN;
        post(
            &kora,
            &k,
            &batch_of(
                "DV-13",
                &format!("b-{}", i + 1),
                vec![],
                vec![hb(
                    "DV-13",
                    1 + i as u64,
                    now,
                    Some(report(&["b.service"], false)),
                )],
                now,
            ),
            now,
        );
    }
    let now = T0 + 61 * MIN;
    post(
        &kora,
        &k,
        &batch_of("DV-13", "b-x", vec![failed("b.service", now)], vec![], now),
        now,
    );
    assert!(restarts(&last_plan(&kora, "b.service")));
    // nothing for 20 minutes: she no longer knows
    let late = now + 20 * MIN;
    post(
        &kora,
        &k,
        &batch_of(
            "DV-13",
            "b-y",
            vec![failed("b.service", late)],
            vec![],
            late,
        ),
        late,
    );
    // (an event with no heartbeat leaves the list to age: 20 min is past 15)
    assert!(!restarts(&last_plan(&kora, "b.service")));
}

#[test]
fn a_heartbeat_without_a_unit_list_is_an_old_tentacle_or_a_rollback() {
    let t = Tmp::new("rollback");
    let kora = open(t.path());
    let k = enrol(&kora, "DV-13", T0);
    post(
        &kora,
        &k,
        &batch_of(
            "DV-13",
            "b-1",
            vec![],
            vec![hb("DV-13", 1, T0, Some(report(&["b.service"], true)))],
            T0,
        ),
        T0,
    );
    // the Tentacle is rolled back: its next heartbeat has no list
    let now = T0 + MIN;
    post(
        &kora,
        &k,
        &batch_of(
            "DV-13",
            "b-2",
            vec![failed("b.service", now)],
            vec![hb("DV-13", 2, now, None)],
            now,
        ),
        now,
    );
    let p = last_plan(&kora, "b.service");
    assert!(!restarts(&p), "{:?}", p.actions);
    assert!(p.blocked.iter().any(|b| b.contains("missing or stale")));
}

#[test]
fn a_changed_digest_without_the_new_list_drops_the_old_one() {
    let t = Tmp::new("digest");
    let kora = open(t.path());
    let k = enrol(&kora, "DV-13", T0);
    post(
        &kora,
        &k,
        &batch_of(
            "DV-13",
            "b-1",
            vec![],
            vec![hb("DV-13", 1, T0, Some(report(&["b.service"], true)))],
            T0,
        ),
        T0,
    );
    let now = T0 + MIN;
    post(
        &kora,
        &k,
        &batch_of(
            "DV-13",
            "b-2",
            vec![failed("b.service", now)],
            vec![hb(
                "DV-13",
                2,
                now,
                Some(report(&["b.service", "new.service"], false)),
            )],
            now,
        ),
        now,
    );
    assert!(!restarts(&last_plan(&kora, "b.service")));
}

#[test]
fn the_unit_list_survives_a_restart_of_kora() {
    let t = Tmp::new("persist");
    {
        let kora = open(t.path());
        let k = enrol(&kora, "DV-13", T0);
        post(
            &kora,
            &k,
            &batch_of(
                "DV-13",
                "b-1",
                vec![failed("b.service", T0)],
                vec![hb(
                    "DV-13",
                    1,
                    T0,
                    Some(report(&["b.service", "c.service", "e.service"], true)),
                )],
                T0,
            ),
            T0,
        );
        assert!(restarts(&last_plan(&kora, "b.service")));
        kora.with_real_mut(|e| e.flush().unwrap());
    }
    // a new Kora over the same folder still has the list (it ages by the
    // clock, not by the restart); another unit, as b.service is in its
    // cooldown, which is kept across the restart too
    let kora = open(t.path());
    let plan_id = kora.with_real_mut(|e| {
        e.process(&failed("c.service", T0 + MIN), T0 + MIN)
            .plans
            .into_iter()
            .next()
            .expect("a plan")
    });
    let p = kora.with_real(|e| e.would_have(&plan_id).unwrap().plan.clone());
    assert!(restarts(&p), "{:?}", p.actions);
    // ... and after a quarter of an hour of nothing she has let it go
    let plan_id = kora.with_real_mut(|e| {
        e.process(&failed("e.service", T0 + 40 * MIN), T0 + 40 * MIN)
            .plans
            .into_iter()
            .next()
            .expect("a plan")
    });
    let p = kora.with_real(|e| e.would_have(&plan_id).unwrap().plan.clone());
    assert!(!restarts(&p));
}

// ---------- the check answers on an event ----------

fn with_known_unit(kora: &Kora, k: &Ed25519KeyPair, now: i64) {
    post(
        kora,
        k,
        &batch_of(
            "DV-13",
            "b-units",
            vec![],
            vec![hb("DV-13", 1, now, Some(report(&["b.service"], true)))],
            now,
        ),
        now,
    );
}

#[test]
fn the_answers_a_tentacle_stamped_show_as_passed_or_failed() {
    let t = Tmp::new("answers");
    let kora = open(t.path());
    let k = enrol(&kora, "DV-13", T0);
    with_known_unit(&kora, &k, T0);
    // passed
    let e = failed("b.service", T0 + 1000).with_field(
        FIELD_CHECKS,
        encode_checks(T0 + 1000, &[("unit_failed:b.service".into(), true)]),
    );
    post(
        &kora,
        &k,
        &batch_of("DV-13", "b-1", vec![e], vec![], T0 + 1000),
        T0 + 1000,
    );
    let p = last_plan(&kora, "b.service");
    assert_eq!(p.preconditions[0].outcome, CheckOutcome::Passed);
    assert!(restarts(&p));
    // failed: the problem is gone, a record and no fix
    let now = T0 + 20 * MIN;
    let e = failed("b.service", now).with_field(
        FIELD_CHECKS,
        encode_checks(now, &[("unit_failed:b.service".into(), false)]),
    );
    post(
        &kora,
        &k,
        &batch_of(
            "DV-13",
            "b-2",
            vec![e],
            vec![hb("DV-13", 2, now, Some(report(&["b.service"], false)))],
            now,
        ),
        now,
    );
    let p = last_plan(&kora, "b.service");
    assert_eq!(p.preconditions[0].outcome, CheckOutcome::Failed);
    assert!(!restarts(&p));
    assert_eq!(p.actions.len(), 1);
    assert_eq!(p.actions[0].verb, "record");
}

#[test]
fn an_answer_that_is_old_or_missing_is_not_run_never_yes() {
    let t = Tmp::new("stale");
    let kora = open(t.path());
    let k = enrol(&kora, "DV-13", T0);
    with_known_unit(&kora, &k, T0);
    // stamped half an hour before it arrives (it sat in a spool)
    let now = T0 + 40 * MIN;
    let e = failed("b.service", now).with_field(
        FIELD_CHECKS,
        encode_checks(T0 + 10 * MIN, &[("unit_failed:b.service".into(), true)]),
    );
    post(
        &kora,
        &k,
        &batch_of(
            "DV-13",
            "b-1",
            vec![e],
            vec![hb("DV-13", 2, now, Some(report(&["b.service"], false)))],
            now,
        ),
        now,
    );
    let p = last_plan(&kora, "b.service");
    assert_eq!(p.preconditions[0].outcome, CheckOutcome::NotRun);
    assert!(!p.ready());
}

fn watcher_grant(now: i64) -> Grant {
    Grant {
        v: GRANT_V,
        watcher: "DV-6".into(),
        subjects: vec!["DV-10".into()],
        scopes: vec!["probe".into()],
        made_ms: now,
    }
}

#[test]
fn a_watcher_cannot_hand_kora_check_answers_about_another_device() {
    let t = Tmp::new("watcher");
    let kora = open(t.path());
    let k = enrol(&kora, "DV-6", T0);
    let g = watcher_grant(T0);
    let body = serde_json::to_vec(&g).unwrap();
    let r = kora.grant_request(&key_hex(&k), &kora::grants::sign(&k, &body), &body, T0);
    assert_eq!(r.status, 202, "{r:?}");
    let fp = r.body["fingerprint"].as_str().unwrap().to_string();
    kora.grant_accept("DV-6", &fp, T0).unwrap();
    let about = Event::new(
        "DV-10",
        Source::Network,
        T0,
        Severity::Warning,
        "not answering",
    )
    .with_field(
        FIELD_CHECKS,
        encode_checks(T0, &[("unit_failed:x.service".into(), false)]),
    );
    let r = post(
        &kora,
        &k,
        &batch_of("DV-6", "b-1", vec![about], vec![], T0),
        T0,
    );
    assert_eq!(r.status, 200, "{r:?}");
    let raw = kora.with_real(|e| e.store.raw_day(&kora::store::utc_day(T0)));
    let seen: Vec<bool> = raw
        .iter()
        .filter_map(|l| match l {
            RawLine::Event {
                e, via: Some(_), ..
            } => Some(e.fields.contains_key(FIELD_CHECKS)),
            _ => None,
        })
        .collect();
    assert_eq!(seen, vec![false]);
    let _ = json!(null);
}

// ---------- the ticket text ----------

#[test]
fn a_plan_with_no_step_says_why_in_the_ticket_text() {
    use kora::plan_text::no_action_text;
    let t = Tmp::new("text");
    let kora = open(t.path());
    let k = enrol(&kora, "DV-13", T0);
    // no unit list: the restart is out and the reason is in the plan
    post(
        &kora,
        &k,
        &batch_of("DV-13", "b-1", vec![failed("a.service", T0)], vec![], T0),
        T0,
    );
    let mut p = last_plan(&kora, "a.service");
    p.actions.clear();
    let text = no_action_text(&p);
    assert!(text.starts_with("no action: "), "{text}");
    assert!(text.contains("missing or stale"), "{text}");
    // a plan with nothing to say still does not say a bare "no action"
    p.blocked.clear();
    p.notes.clear();
    assert!(no_action_text(&p).contains("nothing to do"));
}
