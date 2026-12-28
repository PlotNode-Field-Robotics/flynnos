//! Kora watcher grants end to end on synthetic data (FT-821 W3): the
//! signed request, Flynn's accept, ingest about subjects with `via`, the
//! scope binding, the per-subject cap, key binding and silence. Device ids
//! and names are invented.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kora::batch::{self, Batch};
use kora::grants::{self, GrantState, SUBJECT_EVENTS_PER_MIN};
use kora::model::REAL;
use kora::store::RawLine;
use kora::{DeviceDirectory, DeviceInfo, Kora, KoraConfig, Level};
use kora_core::Event;
use kora_core::grant::{GRANT_V, Grant};
use kora_core::wire::{
    Evidence, Heartbeat, Mode, Severity, Source, Urgency, WOULD_HAVE_V, WouldHave,
};
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::json;

const T0: i64 = 1_800_000_000_000;
/// The watcher.
const W: &str = "DV-6";

struct Tmp(PathBuf);

impl Tmp {
    fn new(tag: &str) -> Tmp {
        // tests start together, and a Mac's clock counts whole microseconds
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!(
            "kora-grants-{tag}-{}-{}-{}",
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
            "DV-6" => ("hub", true),
            "DV-7" => ("second hub", true),
            "DV-10" => ("screen one", true),
            "DV-11" => ("screen two", true),
            "DV-12" => ("screen three", true),
            "DV-13" => ("media box", true),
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

fn open(dir: &Path) -> Kora {
    let log: kora::Log = Arc::new(|_: Level, _: &str| {});
    Kora::open(
        KoraConfig {
            enabled: true,
            batches_per_min: 100,
            events_per_min: 10_000,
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

fn is_forbidden(r: &kora::Reply) -> bool {
    r.status == 403 && r.body == json!({"error": "forbidden"})
}

fn keypair() -> Ed25519KeyPair {
    let rng = ring::rand::SystemRandom::new();
    let doc = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    Ed25519KeyPair::from_pkcs8(doc.as_ref()).unwrap()
}

fn key_hex(k: &Ed25519KeyPair) -> String {
    batch::hex(k.public_key().as_ref())
}

fn fingerprint_of(k: &Ed25519KeyPair) -> String {
    batch::key_fingerprint(&k.public_key().as_ref().try_into().unwrap())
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

/// Enrol a fresh key for `device`, the way Flynn does.
fn enrol(kora: &Kora, device: &str, now: i64) -> Ed25519KeyPair {
    let k = keypair();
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

fn grant(subjects: &[&str], scopes: &[&str], now: i64) -> Grant {
    Grant {
        v: GRANT_V,
        watcher: W.into(),
        subjects: subjects.iter().map(|s| s.to_string()).collect(),
        scopes: scopes.iter().map(|s| s.to_string()).collect(),
        made_ms: now,
    }
}

fn ask(kora: &Kora, k: &Ed25519KeyPair, g: &Grant, now: i64) -> kora::Reply {
    let body = serde_json::to_vec(g).unwrap();
    kora.grant_request(&key_hex(k), &grants::sign(k, &body), &body, now)
}

/// Ask for and accept a grant of DV-10..12 with every scope.
fn granted(kora: &Kora, now: i64) -> Ed25519KeyPair {
    let k = enrol(kora, W, now);
    let r = ask(
        kora,
        &k,
        &grant(
            &["DV-10", "DV-11", "DV-12"],
            &["probe", "ha_state", "adb"],
            now,
        ),
        now,
    );
    assert_eq!(r.status, 202, "{r:?}");
    let fp = r.body["fingerprint"].as_str().unwrap().to_string();
    kora.grant_accept(W, &fp, now).unwrap();
    k
}

fn about(device: &str, source: Source, now: i64) -> Event {
    Event::new(device, source, now, Severity::Warning, "not answering")
}

#[test]
fn a_grant_waits_until_flynn_accepts_it_then_events_about_subjects_are_taken_with_via() {
    let t = Tmp::new("flow");
    let kora = open(t.path());
    let k = enrol(&kora, W, T0);
    let r = ask(&kora, &k, &grant(&["DV-11", "DV-10"], &["probe"], T0), T0);
    assert_eq!(r.status, 202, "{r:?}");
    assert_eq!(r.body["state"], "waiting");
    let fp = r.body["fingerprint"].as_str().unwrap().to_string();
    assert_eq!(fp.len(), 16);
    // asking again (a later made_ms) is the same grant, still waiting
    let again = ask(
        &kora,
        &k,
        &grant(&["DV-10", "DV-11"], &["probe"], T0 + 5),
        T0 + 5,
    );
    assert_eq!(again.status, 202);
    assert_eq!(again.body["fingerprint"], fp.as_str());
    assert_eq!(kora.grants().len(), 1);

    // waiting widens nothing: an event about a subject is refused
    let sub = batch_of(
        W,
        "b-1",
        vec![about("DV-10", Source::Network, T0)],
        vec![],
        T0,
    );
    let r = post(&kora, &k, &sub, T0);
    assert_eq!(r.status, 400, "{r:?}");
    assert_eq!(r.body["message"], "event 0 is about another device");

    // Flynn accepts: now it is taken, stored with via
    // an owner decision names the whole fingerprint, never a prefix
    for short in ["zz", &fp[..8], &fp[..15]] {
        assert_eq!(
            kora.grant_accept(W, short, T0).unwrap_err(),
            "name the grant by its whole fingerprint (16 hex, from `owner kora grants`)"
        );
    }
    let rec = kora.grant_accept(W, &fp, T0).unwrap();
    assert_eq!(rec.fingerprint, fp);
    assert_eq!(rec.state, GrantState::Active);
    assert_eq!(rec.grant.subjects, vec!["DV-10", "DV-11"]);
    assert_eq!(rec.grant.scopes, vec!["probe"]);
    let r = post(&kora, &k, &sub, T0);
    assert_eq!(r.status, 200, "{r:?}");
    let raw = kora.with_real(|e| e.store.raw_day(&kora::store::utc_day(T0)));
    let vias: Vec<(String, Option<String>)> = raw
        .iter()
        .filter_map(|l| match l {
            RawLine::Event { e, via, .. } => Some((e.device.clone(), via.clone())),
            RawLine::Heartbeat { .. } => None,
        })
        .collect();
    assert_eq!(vias, vec![("DV-10".to_string(), Some(W.to_string()))]);
    // the watcher's own events carry no via
    let own = batch_of(W, "b-2", vec![about(W, Source::Journal, T0)], vec![], T0);
    assert_eq!(post(&kora, &k, &own, T0).status, 200);
    let raw = kora.with_real(|e| e.store.raw_day(&kora::store::utc_day(T0)));
    assert!(matches!(raw.last(), Some(RawLine::Event { via: None, .. })));

    // the health view names the watcher
    let h = kora.health_view(T0);
    let dev = |id: &str| {
        h["devices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["device"] == id)
            .cloned()
            .unwrap()
    };
    assert_eq!(dev("DV-10")["watched_by"], W);
    assert!(
        dev("DV-10")["state"]
            .as_str()
            .unwrap()
            .starts_with("watched")
    );
    assert_eq!(dev("DV-10")["events_today"], 1);
    assert_eq!(dev("DV-11")["state"], "watched");
    assert_eq!(dev(W)["watched_by"], json!(null));

    // a device outside the grant is still refused
    let other = batch_of(
        W,
        "b-3",
        vec![about("DV-12", Source::Network, T0)],
        vec![],
        T0,
    );
    assert_eq!(post(&kora, &k, &other, T0).status, 400);

    // the file is 0600 and survives a restart
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let m = std::fs::metadata(t.path().join("kora/grants.json")).unwrap();
        assert_eq!(m.permissions().mode() & 0o777, 0o600);
    }
    drop(kora);
    let kora = open(t.path());
    let g = kora.grants();
    assert_eq!(g.len(), 1);
    assert_eq!(g[0].state, GrantState::Active);
    assert_eq!(g[0].grant.subjects, vec!["DV-10", "DV-11"]);
    let again = batch_of(
        W,
        "b-4",
        vec![about("DV-11", Source::Network, T0)],
        vec![],
        T0,
    );
    assert_eq!(post(&kora, &k, &again, T0).status, 200);
}

#[test]
fn signatures_need_the_grant_domain() {
    let t = Tmp::new("domain");
    let kora = open(t.path());
    let k = enrol(&kora, W, T0);
    let body = serde_json::to_vec(&grant(&["DV-10"], &["probe"], T0)).unwrap();
    // signed as a batch: a bare 404
    let r = kora.grant_request(&key_hex(&k), &batch::sign(&k, &body), &body, T0);
    assert_eq!((r.status, r.body.clone()), (404, serde_json::Value::Null));
    // and a batch signed with the grant domain is not a batch
    let b = serde_json::to_vec(&batch_of(W, "b-1", vec![], vec![], T0)).unwrap();
    let r = kora.ingest(&key_hex(&k), &grants::sign(&k, &b), &b, T0);
    assert_eq!(r.status, 404);
    assert!(kora.grants().is_empty());
}

#[test]
fn only_the_watchers_enrolled_key_may_ask() {
    let t = Tmp::new("who");
    let kora = open(t.path());
    // an unknown key: forbidden, and it never becomes a waiting key
    let stranger = keypair();
    assert!(is_forbidden(&ask(
        &kora,
        &stranger,
        &grant(&["DV-10"], &["probe"], T0),
        T0
    )));
    assert!(kora.enrolments().is_empty());
    // a waiting key: forbidden
    let waiting = keypair();
    let r = post(&kora, &waiting, &batch_of(W, "b-1", vec![], vec![], T0), T0);
    assert!(is_forbidden(&r));
    assert!(is_forbidden(&ask(
        &kora,
        &waiting,
        &grant(&["DV-10"], &["probe"], T0),
        T0
    )));
    // a key enrolled for another device asking as the watcher: forbidden,
    // even with a bad shape (it learns nothing)
    let media = enrol(&kora, "DV-13", T0);
    assert!(is_forbidden(&ask(
        &kora,
        &media,
        &grant(&["DV-10"], &["probe"], T0),
        T0
    )));
    assert!(is_forbidden(&ask(
        &kora,
        &media,
        &grant(&["DV-10"], &["act"], T0),
        T0
    )));
    // garbage from an unknown key: forbidden; from an enrolled one: 400
    let body = b"{\"v\":1}".to_vec();
    let r = kora.grant_request(
        &key_hex(&stranger),
        &grants::sign(&stranger, &body),
        &body,
        T0,
    );
    assert!(is_forbidden(&r));
    let r = kora.grant_request(&key_hex(&media), &grants::sign(&media, &body), &body, T0);
    assert_eq!(r.status, 400);
    assert!(kora.grants().is_empty());
}

#[test]
fn subjects_kora_wont_take_are_refused() {
    let t = Tmp::new("subjects");
    let kora = open(t.path());
    let k = enrol(&kora, W, T0);
    let msg = |r: kora::Reply| {
        assert_eq!(r.status, 400, "{r:?}");
        r.body["message"].as_str().unwrap().to_string()
    };
    // not a device record, or not ready
    assert_eq!(
        msg(ask(
            &kora,
            &k,
            &grant(&["DV-10", "DV-500"], &["probe"], T0),
            T0
        )),
        "subject 1 is not a ready device record"
    );
    assert_eq!(
        msg(ask(&kora, &k, &grant(&["DV-99"], &["probe"], T0), T0)),
        "subject 0 is not a ready device record"
    );
    // a device that reports for itself
    enrol(&kora, "DV-13", T0);
    assert_eq!(
        msg(ask(&kora, &k, &grant(&["DV-13"], &["probe"], T0), T0)),
        "subject 0 reports for itself (it has an enrolled key)"
    );
    // a leading-zero spelling is not a device id at all
    assert_eq!(
        msg(ask(&kora, &k, &grant(&["DV-010"], &["probe"], T0), T0)),
        "subject 0 is not a FlynnOS device id"
    );
    // a scope off the list
    assert_eq!(
        msg(ask(&kora, &k, &grant(&["DV-10"], &["adb_command"], T0), T0)),
        "scope 0 is not on the scope list"
    );
    assert!(kora.grants().is_empty());

    // one watcher per subject: a second watcher can't take DV-10
    let r = ask(&kora, &k, &grant(&["DV-10"], &["probe"], T0), T0);
    let fp = r.body["fingerprint"].as_str().unwrap().to_string();
    kora.grant_accept(W, &fp, T0).unwrap();
    let k7 = enrol(&kora, "DV-7", T0);
    let mut g7 = grant(&["DV-11", "DV-10"], &["probe"], T0);
    g7.watcher = "DV-7".into();
    assert_eq!(
        msg(ask(&kora, &k7, &g7, T0)),
        "subject 1 is already watched by another device"
    );
    // and if two waiting grants race, the second accept is refused
    let g7 = {
        let mut g = grant(&["DV-11"], &["probe"], T0);
        g.watcher = "DV-7".into();
        g
    };
    let fp7 = ask(&kora, &k7, &g7, T0).body["fingerprint"]
        .as_str()
        .unwrap()
        .to_string();
    let r = ask(&kora, &k, &grant(&["DV-10", "DV-11"], &["probe"], T0), T0);
    let fp6 = r.body["fingerprint"].as_str().unwrap().to_string();
    kora.grant_accept("DV-7", &fp7, T0).unwrap();
    assert_eq!(
        kora.grant_accept(W, &fp6, T0).unwrap_err(),
        "subject 1 is already watched by another device"
    );
}

#[test]
fn event_sources_must_match_the_granted_scopes() {
    let t = Tmp::new("scopes");
    let kora = open(t.path());
    let k = enrol(&kora, W, T0);
    let r = ask(&kora, &k, &grant(&["DV-10"], &["probe"], T0), T0);
    let fp = r.body["fingerprint"].as_str().unwrap().to_string();
    kora.grant_accept(W, &fp, T0).unwrap();
    let ok = batch_of(
        W,
        "b-1",
        vec![about("DV-10", Source::Network, T0)],
        vec![],
        T0,
    );
    assert_eq!(post(&kora, &k, &ok, T0).status, 200);
    for (i, src) in [
        Source::App,
        Source::Metrics,
        Source::Journal,
        Source::Systemd,
    ]
    .into_iter()
    .enumerate()
    {
        let b = batch_of(
            W,
            &format!("b-x{i}"),
            vec![about("DV-10", src, T0)],
            vec![],
            T0,
        );
        let r = post(&kora, &k, &b, T0);
        assert_eq!(r.status, 400, "{src:?}");
        assert_eq!(
            r.body["message"],
            "event 0 has a source its watcher grant does not allow"
        );
    }
}

#[test]
fn a_subject_never_gets_a_heartbeat_or_a_would_have() {
    let t = Tmp::new("no-act");
    let kora = open(t.path());
    let k = granted(&kora, T0);
    let b = batch_of(W, "b-1", vec![], vec![hb("DV-10", 1, T0)], T0);
    let r = post(&kora, &k, &b, T0);
    assert_eq!(r.status, 400);
    assert_eq!(r.body["message"], "heartbeat 0 is about another device");
    let mut b = batch_of(W, "b-2", vec![], vec![], T0);
    let mut w = WouldHave {
        v: WOULD_HAVE_V,
        id: "wh-1".into(),
        device: "DV-10".into(),
        playbook: "test".into(),
        mode: Mode::Warn,
        at_ms: T0,
        key: "k".into(),
        urgency: Urgency::Normal,
        explain: "x".into(),
        trigger: Evidence::of(&about("DV-10", Source::Network, T0)),
        preconditions: vec![],
        actions: vec![],
        expected: "y".into(),
        attempt: 1,
        escalated: false,
        blocked: vec![],
        notes: vec![],
    };
    b.would_haves.push(w.clone());
    let r = post(&kora, &k, &b, T0);
    assert_eq!(r.status, 400);
    assert_eq!(r.body["message"], "would_have 0 is about another device");
    w.device = W.into();
    b.would_haves = vec![w];
    assert_eq!(post(&kora, &k, &b, T0).status, 200);
}

#[test]
fn the_subjects_come_from_the_stored_grant_never_the_body() {
    let t = Tmp::new("body");
    let kora = open(t.path());
    let k = enrol(&kora, W, T0);
    // a batch that names its own subjects doesn't parse
    let mut v = serde_json::to_value(batch_of(
        W,
        "b-1",
        vec![about("DV-10", Source::Network, T0)],
        vec![],
        T0,
    ))
    .unwrap();
    v["subjects"] = json!(["DV-10"]);
    let body = serde_json::to_vec(&v).unwrap();
    let r = kora.ingest(&key_hex(&k), &batch::sign(&k, &body), &body, T0);
    assert_eq!(r.status, 400);
    assert_eq!(r.body["error"], "bad_batch");
    // a grant request (even a waiting one for exactly these subjects)
    // widens nothing until Flynn accepts it
    let r = ask(&kora, &k, &grant(&["DV-10"], &["probe"], T0), T0);
    assert_eq!(r.status, 202);
    let b = batch_of(
        W,
        "b-2",
        vec![about("DV-10", Source::Network, T0)],
        vec![],
        T0,
    );
    assert_eq!(post(&kora, &k, &b, T0).status, 400);
    // a grant accepted for a smaller list doesn't cover what the body adds
    let fp = r.body["fingerprint"].as_str().unwrap().to_string();
    kora.grant_accept(W, &fp, T0).unwrap();
    assert_eq!(post(&kora, &k, &b, T0).status, 200);
    let b = batch_of(
        W,
        "b-3",
        vec![about("DV-11", Source::Network, T0)],
        vec![],
        T0,
    );
    assert_eq!(post(&kora, &k, &b, T0).status, 400);
}

#[test]
fn a_new_or_revoked_watcher_key_ends_the_grant() {
    let t = Tmp::new("bind");
    let kora = open(t.path());
    let old = granted(&kora, T0);
    // a new key for the watcher: the grant ends with the old key
    let new = enrol(&kora, W, T0 + 1);
    assert_eq!(kora.grants()[0].state, GrantState::Ended);
    let b = batch_of(
        W,
        "b-1",
        vec![about("DV-10", Source::Network, T0)],
        vec![],
        T0,
    );
    assert_eq!(post(&kora, &new, &b, T0).status, 400);
    assert!(is_forbidden(&post(&kora, &old, &b, T0)));

    // a fresh grant for the new key, then revoking the key ends it too
    let r = ask(&kora, &new, &grant(&["DV-10"], &["probe"], T0), T0);
    let fp = r.body["fingerprint"].as_str().unwrap().to_string();
    kora.grant_accept(W, &fp, T0).unwrap();
    assert_eq!(post(&kora, &new, &b, T0).status, 200);
    kora.revoke(W, T0 + 2).unwrap();
    assert!(
        kora.grants()
            .iter()
            .all(|g| g.state != GrantState::Active && g.state != GrantState::Waiting)
    );

    // Flynn can also revoke just the grant
    let t = Tmp::new("bind2");
    let kora = open(t.path());
    let k = granted(&kora, T0);
    kora.grant_revoke(W, T0).unwrap();
    assert!(kora.grant_revoke(W, T0).is_err());
    let b = batch_of(
        W,
        "b-1",
        vec![about("DV-10", Source::Network, T0)],
        vec![],
        T0,
    );
    assert_eq!(post(&kora, &k, &b, T0).status, 400);
}

#[test]
fn a_subject_that_enrols_its_own_key_leaves_the_grant() {
    let t = Tmp::new("own-key");
    let kora = open(t.path());
    let k = granted(&kora, T0);
    let own = enrol(&kora, "DV-10", T0);
    let b = batch_of(
        W,
        "b-1",
        vec![about("DV-10", Source::Network, T0)],
        vec![],
        T0,
    );
    assert_eq!(post(&kora, &k, &b, T0).status, 400);
    // the other subjects still work, and DV-10 speaks for itself
    let b = batch_of(
        W,
        "b-2",
        vec![about("DV-11", Source::Network, T0)],
        vec![],
        T0,
    );
    assert_eq!(post(&kora, &k, &b, T0).status, 200);
    let b = batch_of(
        "DV-10",
        "b-3",
        vec![about("DV-10", Source::Journal, T0)],
        vec![],
        T0,
    );
    assert_eq!(post(&kora, &own, &b, T0).status, 200);
}

#[test]
fn a_new_request_replaces_the_waiting_one_and_the_active_one_stays_until_accepted() {
    let t = Tmp::new("replace");
    let kora = open(t.path());
    let k = granted(&kora, T0);
    let r1 = ask(&kora, &k, &grant(&["DV-10"], &["probe"], T0), T0);
    let r2 = ask(&kora, &k, &grant(&["DV-11"], &["probe"], T0), T0);
    let (fp1, fp2) = (
        r1.body["fingerprint"].as_str().unwrap().to_string(),
        r2.body["fingerprint"].as_str().unwrap().to_string(),
    );
    assert_ne!(fp1, fp2);
    assert!(kora.grant_accept(W, &fp1, T0).is_err(), "replaced");
    // the old active grant still covers DV-12
    let b = batch_of(
        W,
        "b-1",
        vec![about("DV-12", Source::Network, T0)],
        vec![],
        T0,
    );
    assert_eq!(post(&kora, &k, &b, T0).status, 200);
    kora.grant_accept(W, &fp2, T0).unwrap();
    let b = batch_of(
        W,
        "b-2",
        vec![about("DV-12", Source::Network, T0)],
        vec![],
        T0,
    );
    assert_eq!(post(&kora, &k, &b, T0).status, 400);
    let active: Vec<_> = kora
        .grants()
        .into_iter()
        .filter(|g| g.state == GrantState::Active)
        .collect();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].grant.subjects, vec!["DV-11"]);
    // asking for the active grant again is a 200
    let r = ask(&kora, &k, &grant(&["DV-11"], &["probe"], T0), T0);
    assert_eq!((r.status, r.body["state"].clone()), (200, json!("active")));
    // refusing a waiting one
    let r = ask(&kora, &k, &grant(&["DV-12"], &["probe"], T0), T0);
    let fp = r.body["fingerprint"].as_str().unwrap().to_string();
    kora.grant_refuse(W, &fp, T0).unwrap();
    assert!(kora.grant_accept(W, &fp, T0).is_err());
}

#[test]
fn each_subject_has_its_own_event_cap() {
    let t = Tmp::new("cap");
    let kora = open(t.path());
    let k = granted(&kora, T0);
    let n = SUBJECT_EVENTS_PER_MIN as usize;
    let many = |dev: &str| -> Vec<Event> {
        (0..n)
            .map(|i| {
                Event::new(
                    dev,
                    Source::Network,
                    T0,
                    Severity::Info,
                    format!("probe {i}"),
                )
            })
            .collect()
    };
    let b = batch_of(W, "b-1", many("DV-10"), vec![], T0);
    assert_eq!(post(&kora, &k, &b, T0).status, 200);
    // one more about DV-10 this minute is too many, and nothing is taken
    let b = batch_of(
        W,
        "b-2",
        vec![
            about("DV-10", Source::Network, T0),
            about(W, Source::Journal, T0),
        ],
        vec![],
        T0,
    );
    let raw_lines = |kora: &Kora| {
        kora.with_real(|e| e.store.raw_day(&kora::store::utc_day(T0)))
            .len()
    };
    let today = |kora: &Kora, d: &str| {
        kora.health_view(T0)["devices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["device"] == d)
            .map_or(0, |x| x["events_today"].as_u64().unwrap())
    };
    let (lines, dv10, own) = (raw_lines(&kora), today(&kora, "DV-10"), today(&kora, W));
    let r = post(&kora, &k, &b, T0);
    assert_eq!(r.status, 429, "{r:?}");
    // nothing of the refused batch was taken: no raw line, no count, and
    // the same batch id is taken later (it was never recorded as seen)
    assert_eq!(raw_lines(&kora), lines);
    assert_eq!(today(&kora, "DV-10"), dv10);
    assert_eq!(today(&kora, W), own);
    // another subject, and the watcher itself, are not held back
    let b = batch_of(W, "b-3", many("DV-11"), vec![], T0);
    assert_eq!(post(&kora, &k, &b, T0).status, 200);
    let b = batch_of(W, "b-4", vec![about(W, Source::Journal, T0)], vec![], T0);
    assert_eq!(post(&kora, &k, &b, T0).status, 200);
    // the next minute DV-10 is taken again
    let next = T0 + 60_000;
    let b = batch_of(
        W,
        "b-5",
        vec![about("DV-10", Source::Network, next)],
        vec![],
        next,
    );
    assert_eq!(post(&kora, &k, &b, next).status, 200);
    let b2 = batch_of(
        W,
        "b-2",
        vec![about("DV-10", Source::Network, next)],
        vec![],
        next,
    );
    let r = post(&kora, &k, &b2, next);
    assert_eq!(r.status, 200, "{r:?}");
    assert_ne!(r.body["duplicate"], true);
}

#[test]
fn one_batch_over_a_subjects_cap_is_refused_for_good() {
    let t = Tmp::new("cap-one");
    let kora = open(t.path());
    let k = granted(&kora, T0);
    let n = SUBJECT_EVENTS_PER_MIN as usize + 1;
    let events: Vec<Event> = (0..n)
        .map(|i| {
            Event::new(
                "DV-10",
                Source::Network,
                T0,
                Severity::Info,
                format!("p {i}"),
            )
        })
        .collect();
    let b = batch_of(W, "b-1", events, vec![], T0);
    let r = post(&kora, &k, &b, T0);
    // a 400 (never taken, so not worth a retry), not a 429
    assert_eq!(r.status, 400, "{r:?}");
    assert_eq!(
        r.body["message"],
        "more than 60 events about one watched device in one batch: split it"
    );
    // a later minute changes nothing
    assert_eq!(post(&kora, &k, &b, T0 + 120_000).status, 400);
}

#[test]
fn grant_requests_are_rate_limited_per_watcher() {
    use kora::grants::REQUESTS_PER_MIN;
    let t = Tmp::new("grant-rate");
    let kora = open(t.path());
    let k = enrol(&kora, W, T0);
    for i in 0..REQUESTS_PER_MIN {
        let r = ask(
            &kora,
            &k,
            &grant(&["DV-10"], &["probe"], T0 + i64::from(i)),
            T0,
        );
        assert_eq!(r.status, 202, "{i}");
    }
    let r = ask(&kora, &k, &grant(&["DV-10"], &["probe"], T0), T0);
    assert_eq!(r.status, 429);
    assert!(r.body["retry_after_s"].as_i64().unwrap() >= 1);
    // another watcher is not held back, and the next minute this one isn't
    let k7 = enrol(&kora, "DV-7", T0);
    let mut g = grant(&["DV-11"], &["probe"], T0);
    g.watcher = "DV-7".into();
    assert_eq!(ask(&kora, &k7, &g, T0).status, 202);
    let next = T0 + 60_000;
    assert_eq!(
        ask(&kora, &k, &grant(&["DV-10"], &["probe"], next), next).status,
        202
    );
    // a stranger is refused before any counting
    let stranger = keypair();
    for _ in 0..20 {
        assert!(is_forbidden(&ask(
            &kora,
            &stranger,
            &grant(&["DV-10"], &["probe"], next),
            next
        )));
    }
}

/// Make the next write of the grant file fail: a non-empty folder where
/// the file goes, so the rename over it is refused.
fn break_grant_file(dir: &Path) {
    let p = dir.join("kora/grants.json");
    let _ = std::fs::remove_file(&p);
    std::fs::create_dir_all(p.join("x")).unwrap();
}

#[test]
fn a_failed_grant_write_changes_nothing() {
    let t = Tmp::new("save-fail");
    let kora = open(t.path());
    let k = enrol(&kora, W, T0);
    let r = ask(&kora, &k, &grant(&["DV-10"], &["probe"], T0), T0);
    let fp = r.body["fingerprint"].as_str().unwrap().to_string();
    break_grant_file(t.path());
    // the accept fails and the grant stays waiting in memory too
    assert!(kora.grant_accept(W, &fp, T0).is_err());
    assert_eq!(kora.grants()[0].state, GrantState::Waiting);
    let b = batch_of(
        W,
        "b-1",
        vec![about("DV-10", Source::Network, T0)],
        vec![],
        T0,
    );
    assert_eq!(post(&kora, &k, &b, T0).status, 400);
    // a new request is not recorded either
    let r = ask(&kora, &k, &grant(&["DV-11"], &["probe"], T0), T0);
    assert_eq!(r.status, 503);
    assert_eq!(kora.grants().len(), 1);
    assert!(kora.grant_refuse(W, &fp, T0).is_err());
    assert_eq!(kora.grants()[0].state, GrantState::Waiting);
}

#[test]
fn a_failed_write_on_a_key_change_is_reported_and_the_grant_still_stops() {
    let t = Tmp::new("end-fail");
    let kora = open(t.path());
    let old = granted(&kora, T0);
    break_grant_file(t.path());
    let new = keypair();
    let r = post(&kora, &new, &batch_of(W, "b-hello", vec![], vec![], T0), T0);
    assert!(is_forbidden(&r));
    let e = kora
        .accept(W, &fingerprint_of(&new)[..8], T0 + 1)
        .unwrap_err();
    assert!(e.contains("could not be marked ended"), "{e}");
    // the write failed, and the grant has ended in memory all the same
    assert_eq!(kora.grants()[0].state, GrantState::Ended);
    let b = batch_of(
        W,
        "b-1",
        vec![about("DV-10", Source::Network, T0)],
        vec![],
        T0,
    );
    assert_eq!(post(&kora, &new, &b, T0).status, 400);
    assert!(is_forbidden(&post(&kora, &old, &b, T0)));
}

#[test]
fn the_grant_list_keeps_at_most_256_and_never_drops_a_live_one() {
    use kora::grants::{Grants, MAX_ENTRIES, Requested};
    let t = Tmp::new("cap256");
    let mut gs = Grants::load(t.path()).unwrap();
    let key = [7u8; 32];
    let g = |watcher: &str, subject: &str| Grant {
        v: GRANT_V,
        watcher: watcher.into(),
        subjects: vec![subject.into()],
        scopes: vec!["probe".into()],
        made_ms: T0,
    };
    // one watcher asking again and again: each new request replaces the
    // last, so all but one are decided
    for i in 0..MAX_ENTRIES {
        let r = gs
            .request(
                &g("DV-6", &format!("DV-{}", 1000 + i)),
                &key,
                None,
                T0 + i as i64,
            )
            .unwrap();
        assert!(matches!(r, Requested::New(_)));
    }
    assert_eq!(gs.all().len(), MAX_ENTRIES);
    let first = gs.all()[0].fingerprint.clone();
    // one more: the oldest decided record goes
    gs.request(&g("DV-6", "DV-2000"), &key, None, T0 + 999)
        .unwrap();
    assert_eq!(gs.all().len(), MAX_ENTRIES);
    assert!(gs.all().iter().all(|r| r.fingerprint != first));
    assert_eq!(
        gs.all()
            .iter()
            .filter(|r| r.state == GrantState::Waiting)
            .count(),
        1
    );
    // the file holds the same
    let back = Grants::load(t.path()).unwrap();
    assert_eq!(back.all(), gs.all());

    // a list full of live grants (one waiting per watcher) refuses more
    let t = Tmp::new("cap256-live");
    let mut gs = Grants::load(t.path()).unwrap();
    for i in 0..MAX_ENTRIES {
        gs.request(&g(&format!("DV-{}", 3000 + i), "DV-10"), &key, None, T0)
            .unwrap();
    }
    assert_eq!(
        gs.request(&g("DV-5000", "DV-10"), &key, None, T0)
            .unwrap_err(),
        "the grant list is full"
    );
    assert_eq!(gs.all().len(), MAX_ENTRIES);
    assert!(gs.all().iter().all(|r| r.state == GrantState::Waiting));
}

#[test]
fn revoked_and_ended_grants_stay_so_across_a_restart() {
    let t = Tmp::new("restart");
    let kora = open(t.path());
    let k = granted(&kora, T0);
    kora.grant_revoke(W, T0).unwrap();
    drop(kora);
    let kora = open(t.path());
    assert_eq!(kora.grants()[0].state, GrantState::Revoked);
    let b = batch_of(
        W,
        "b-1",
        vec![about("DV-10", Source::Network, T0)],
        vec![],
        T0,
    );
    assert_eq!(post(&kora, &k, &b, T0).status, 400);

    // ended with the key
    let r = ask(&kora, &k, &grant(&["DV-10"], &["probe"], T0), T0);
    let fp = r.body["fingerprint"].as_str().unwrap().to_string();
    kora.grant_accept(W, &fp, T0).unwrap();
    kora.revoke(W, T0).unwrap();
    drop(kora);
    let kora = open(t.path());
    let states: Vec<GrantState> = kora.grants().iter().map(|g| g.state).collect();
    assert_eq!(states, vec![GrantState::Revoked, GrantState::Ended]);
    // a new key for the watcher gets nothing from the old grants
    let k2 = enrol(&kora, W, T0 + 1);
    let b = batch_of(
        W,
        "b-2",
        vec![about("DV-10", Source::Network, T0)],
        vec![],
        T0,
    );
    assert_eq!(post(&kora, &k2, &b, T0).status, 400);
}

#[test]
fn the_grants_view_lists_waiting_first_with_names_and_the_accept_command() {
    let t = Tmp::new("view");
    let kora = open(t.path());
    let k = granted(&kora, T0);
    let r = ask(&kora, &k, &grant(&["DV-12"], &["adb"], T0 + 1), T0 + 1);
    let fp = r.body["fingerprint"].as_str().unwrap().to_string();
    let v = kora.grants_view(T0 + 1);
    assert_eq!(v["waiting"], 1);
    let rows = v["grants"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["state"], "waiting");
    assert_eq!(rows[0]["fingerprint"], fp.as_str());
    assert_eq!(rows[0]["watcher_name"], "hub");
    assert_eq!(
        rows[0]["subjects"],
        json!([{"device": "DV-12", "name": "screen three"}])
    );
    assert_eq!(rows[0]["scopes"], json!(["adb"]));
    assert_eq!(
        rows[0]["accept"],
        format!("sudo flynnosd owner kora grant accept DV-6 {fp}")
    );
    assert_eq!(rows[1]["state"], "active");
    assert_eq!(rows[1]["accept"], json!(null));
    assert_eq!(v["provenance"], kora::views::PROVENANCE);
}

#[test]
fn a_silent_watcher_is_one_incident_and_its_subjects_read_unknown() {
    let t = Tmp::new("silence");
    let kora = open(t.path());
    let k = granted(&kora, T0);
    let b = batch_of(
        W,
        "b-1",
        vec![about("DV-10", Source::Network, T0)],
        vec![hb(W, 1, T0)],
        T0,
    );
    assert_eq!(post(&kora, &k, &b, T0).status, 200);
    kora.tick(T0 + 60_000, None);
    let h = kora.health_view(T0 + 60_000);
    let state = |h: &serde_json::Value, id: &str| {
        h["devices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["device"] == id)
            .map(|d| d["state"].clone())
            .unwrap()
    };
    // a watched device is never silent on its own: it has no heartbeat
    assert_eq!(state(&h, "DV-12"), "watched");
    let late = T0 + 4 * 60_000;
    kora.tick(late, None);
    let inc = kora.incidents_view(true, REAL, 10, late);
    let silences: Vec<_> = inc["incidents"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["kind"] == "silence")
        .collect();
    assert_eq!(silences.len(), 1, "{inc}");
    assert_eq!(silences[0]["fingerprint"], format!("silence:{W}"));
    let h = kora.health_view(late);
    assert_eq!(state(&h, W), "silent");
    for s in ["DV-10", "DV-11", "DV-12"] {
        assert_eq!(state(&h, s), "unknown_watcher_silent", "{s}");
    }
}

#[test]
fn a_watcher_silent_for_planned_work_leaves_its_subjects_unknown() {
    use std::os::unix::fs::PermissionsExt;
    let t = Tmp::new("silence-planned");
    let kora = open(t.path());
    let k = granted(&kora, T0);
    let b = batch_of(W, "b-1", vec![], vec![hb(W, 1, T0)], T0);
    assert_eq!(post(&kora, &k, &b, T0).status, 200);
    let w = kora_core::planned::Window {
        who: "fleet-updater".into(),
        what: "update".into(),
        device: W.into(),
        units: vec![],
        start_ms: T0,
        end_ms: T0 + 20 * 60_000,
    };
    let f = kora.dir().join("planned").join("DV-6-update.window");
    std::fs::write(&f, w.to_text()).unwrap();
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
    let now = T0 + 10 * 60_000;
    kora.tick(now, None);
    let h = kora.health_view(now);
    let state = |id: &str| {
        h["devices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["device"] == id)
            .map(|d| d["state"].clone())
            .unwrap()
    };
    assert_eq!(state(W), "silent");
    assert_eq!(state("DV-12"), "unknown_watcher_silent");
}

#[test]
fn the_http_listener_routes_the_grant_path() {
    use kora::http::{GRANT_PATH, Request, route};
    let t = Tmp::new("http");
    let kora = open(t.path());
    let k = enrol(&kora, W, T0);
    let body = serde_json::to_vec(&grant(&["DV-10"], &["probe"], T0)).unwrap();
    let req = |method: &str, target: &str| Request {
        method: method.into(),
        target: target.into(),
        headers: vec![
            ("kora-key".into(), key_hex(&k)),
            ("kora-signature".into(), grants::sign(&k, &body)),
        ],
        body: body.clone(),
    };
    assert_eq!(route(&kora, &req("POST", GRANT_PATH), T0).status, 202);
    assert_eq!(route(&kora, &req("GET", GRANT_PATH), T0).status, 404);
    assert_eq!(
        route(&kora, &req("POST", "/kora/v1/grants"), T0).status,
        404
    );
    // the grant signature is no good on the ingest path
    assert_eq!(
        route(&kora, &req("POST", kora::http::INGEST_PATH), T0).status,
        404
    );
}

/// FT-1437: a watched device marked off on purpose. A watcher saying it
/// cannot be reached is not news; anything else it says about it counts.
#[test]
fn a_watcher_saying_a_device_off_on_purpose_is_unreachable_raises_nothing() {
    let t = Tmp::new("offwatched");
    let log: kora::Log = Arc::new(|_: Level, _: &str| {});
    let kora = Kora::open(
        KoraConfig {
            enabled: true,
            off_on_purpose: vec!["DV-10".into()],
            ..KoraConfig::default()
        },
        &t.path().join("kora"),
        Arc::new(Dir),
        Arc::new(kora::store::utc_day),
        log,
        T0,
    )
    .unwrap();
    let k = granted(&kora, T0);
    let mut off = about("DV-10", Source::App, T0);
    off.severity = Severity::Critical;
    let mut on = about("DV-11", Source::App, T0);
    on.severity = Severity::Critical;
    let other = Event::new(
        "DV-10",
        Source::App,
        T0,
        Severity::Critical,
        "the player app keeps crashing",
    );
    let r = post(
        &kora,
        &k,
        &batch_of(W, "b-1", vec![off, on, other], vec![], T0),
        T0,
    );
    assert_eq!(r.status, 200, "{r:?}");
    let v = kora.unexplained_view(T0);
    let devices: Vec<&str> = v["devices"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["device"].as_str())
        .collect();
    assert!(
        devices.contains(&"DV-11") && devices.contains(&"DV-10"),
        "{v}"
    );
    let text = v.to_string();
    assert!(text.contains("keeps crashing"), "{v}");
    assert_eq!(text.matches("not answering").count(), 1, "{v}");
    // only the device's own reachability is dropped: these are news
    let news = [
        "array offline",
        "battery status unavailable",
        "Offline uncorrectable sector count 8",
        "jellyfin service unavailable",
    ];
    let events = news
        .iter()
        .enumerate()
        .map(|(n, msg)| {
            let source = if n == 0 { Source::Network } else { Source::App };
            Event::new("DV-10", source, T0 + 1, Severity::Critical, *msg)
        })
        .collect();
    let r = post(
        &kora,
        &k,
        &batch_of(W, "b-2", events, vec![], T0 + 1),
        T0 + 1,
    );
    assert_eq!(r.status, 200, "{r:?}");
    let text = kora.unexplained_view(T0 + 1).to_string();
    for msg in news {
        assert!(text.contains(msg), "{msg}: {text}");
    }
    let h = kora.health_view(T0);
    let row = h["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["device"] == "DV-10")
        .unwrap()
        .clone();
    assert_eq!(row["state"], "off_on_purpose", "{row}");
    assert_eq!(
        row["note"],
        "listed as off on purpose, no heartbeat from it"
    );
}

/// Take `key` out of the enrolment file, so it can knock and be accepted
/// again (Kora itself never takes a replaced key back).
fn forget_key(dir: &Path, key: &Ed25519KeyPair) {
    let p = dir.join("kora/enrol.json");
    let mut f: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
    let hex = key_hex(key);
    f["entries"]
        .as_array_mut()
        .unwrap()
        .retain(|e| e["key"] != json!(hex));
    std::fs::write(&p, serde_json::to_vec(&f).unwrap()).unwrap();
}

/// Accept a key that was enrolled before, the way Flynn would.
fn accept_again(kora: &Kora, k: &Ed25519KeyPair, now: i64) {
    let hello = batch_of(W, "b-again", vec![], vec![], now);
    assert!(is_forbidden(&post(kora, k, &hello, now)));
    kora.accept(W, &fingerprint_of(k)[..8], now).unwrap();
}

/// The status of a batch from the watcher about a granted subject.
fn about_subject(kora: &Kora, k: &Ed25519KeyPair, id: &str, now: i64) -> u16 {
    let events = vec![about("DV-10", Source::Network, now)];
    post(kora, k, &batch_of(W, id, events, vec![], now), now).status
}

/// A granted watcher whose key is then replaced while the grant file cannot
/// be written: the old key, and the file as the disk still has it.
fn key_change_with_a_failed_write(t: &Tmp) -> (Ed25519KeyPair, Vec<u8>) {
    let kora = open(t.path());
    let old = granted(&kora, T0);
    let file = t.path().join("kora/grants.json");
    let on_disk = std::fs::read(&file).unwrap();
    break_grant_file(t.path());
    let new = keypair();
    let hello = batch_of(W, "b-new", vec![], vec![], T0);
    assert!(is_forbidden(&post(&kora, &new, &hello, T0)));
    assert!(kora.accept(W, &fingerprint_of(&new)[..8], T0 + 1).is_err());
    drop(kora);
    std::fs::remove_dir_all(&file).unwrap();
    std::fs::write(&file, &on_disk).unwrap();
    (old, on_disk)
}

/// The grant file as one from before `key_since_ms`.
fn without_key_time(file: &[u8]) -> Vec<u8> {
    let mut f: serde_json::Value = serde_json::from_slice(file).unwrap();
    for e in f["entries"].as_array_mut().unwrap() {
        assert!(e.as_object_mut().unwrap().remove("key_since_ms").is_some());
    }
    serde_json::to_vec(&f).unwrap()
}

#[test]
fn a_failed_write_then_a_restart_and_the_old_key_again_gives_no_grant() {
    let t = Tmp::new("revive-restart");
    let (old, _) = key_change_with_a_failed_write(&t);
    // on load the grant of the replaced key ends, and is written
    let kora = open(t.path());
    assert_eq!(kora.grants()[0].state, GrantState::Ended);
    drop(kora);
    forget_key(t.path(), &old);
    let kora = open(t.path());
    accept_again(&kora, &old, T0 + 10);
    assert_eq!(kora.grants()[0].state, GrantState::Ended);
    assert_eq!(about_subject(&kora, &old, "b-1", T0 + 10), 400);
}

#[test]
fn a_key_accepted_again_starts_with_no_grants_even_if_the_disk_says_active() {
    for older_file in [false, true] {
        let t = Tmp::new("revive-epoch");
        let (old, on_disk) = key_change_with_a_failed_write(&t);
        let file = t.path().join("kora/grants.json");
        forget_key(t.path(), &old);
        let kora = open(t.path());
        accept_again(&kora, &old, T0 + 10);
        drop(kora);
        // as if no write since the key change had reached the disk
        let stale = if older_file {
            without_key_time(&on_disk)
        } else {
            on_disk
        };
        std::fs::write(&file, stale).unwrap();
        let kora = open(t.path());
        assert_eq!(kora.grants()[0].state, GrantState::Ended, "{older_file}");
        assert_eq!(about_subject(&kora, &old, "b-1", T0 + 10), 400);
    }
}

#[test]
fn a_grant_of_the_enrolled_key_stays_across_a_restart_in_an_older_file_too() {
    for older_file in [false, true] {
        let t = Tmp::new("keeps");
        let kora = open(t.path());
        let k = granted(&kora, T0);
        drop(kora);
        let file = t.path().join("kora/grants.json");
        if older_file {
            let old = without_key_time(&std::fs::read(&file).unwrap());
            std::fs::write(&file, old).unwrap();
        }
        let kora = open(t.path());
        assert_eq!(kora.grants()[0].state, GrantState::Active, "{older_file}");
        assert_eq!(about_subject(&kora, &k, "b-1", T0), 200, "{older_file}");
    }
}

#[test]
fn the_grant_rate_window_slides_across_a_minute_boundary() {
    use kora::grants::REQUESTS_PER_MIN;
    let t = Tmp::new("grant-slide");
    let kora = open(t.path());
    let k = enrol(&kora, W, T0);
    let ask_at = |now: i64| ask(&kora, &k, &grant(&["DV-10"], &["probe"], now), now);
    // T0 starts a clock minute: these are its last second
    for i in 0..i64::from(REQUESTS_PER_MIN) {
        assert_eq!(ask_at(T0 + 59_000 + i).status, 202, "{i}");
    }
    let r = ask_at(T0 + 60_000);
    assert_eq!(r.status, 429);
    assert_eq!(r.body["retry_after_s"], json!(59));
    // refused requests do not push the window on
    assert_eq!(ask_at(T0 + 118_999).status, 429);
    assert_eq!(ask_at(T0 + 119_000).status, 202);
}

/// Make the next write of the enrolment file fail (a folder where it
/// goes); returns the file as it was.
fn break_enrol_file(dir: &Path) -> Vec<u8> {
    let p = dir.join("kora/enrol.json");
    let was = std::fs::read(&p).unwrap();
    std::fs::remove_file(&p).unwrap();
    std::fs::create_dir_all(p.join("x")).unwrap();
    was
}

/// The disk works again, with `file` as the enrolment file.
fn mend_enrol_file(dir: &Path, file: &[u8]) {
    let p = dir.join("kora/enrol.json");
    std::fs::remove_dir_all(&p).unwrap();
    std::fs::write(p, file).unwrap();
}

#[test]
fn an_accept_that_cannot_be_written_changes_nothing() {
    let t = Tmp::new("accept-fail");
    let kora = open(t.path());
    let k = granted(&kora, T0);
    let new = keypair();
    let hello = batch_of(W, "b-new", vec![], vec![], T0);
    assert!(is_forbidden(&post(&kora, &new, &hello, T0)));
    let before = kora.enrolments();
    let on_disk = break_enrol_file(t.path());

    let fp = fingerprint_of(&new);
    for e in [
        kora.accept(W, &fp[..8], T0 + 1).unwrap_err(),
        kora.accept(W, &fp[..8], T0 + 1).unwrap_err(),
        kora.refuse(W, &fp[..8], T0 + 1).unwrap_err(),
    ] {
        assert!(e.contains("nothing changed, now or after a restart"), "{e}");
    }
    assert_eq!(kora.enrolments(), before);
    assert_eq!(kora.grants()[0].state, GrantState::Active);
    assert_eq!(about_subject(&kora, &k, "b-1", T0 + 1), 200);

    // and that is what is true after a restart
    drop(kora);
    mend_enrol_file(t.path(), &on_disk);
    let kora = open(t.path());
    assert_eq!(about_subject(&kora, &k, "b-2", T0 + 2), 200);
    assert!(is_forbidden(&post(&kora, &new, &hello, T0 + 2)));
}

#[test]
fn a_revoke_that_cannot_be_written_holds_at_once_and_says_to_run_it_again() {
    let t = Tmp::new("revoke-fail");
    let kora = open(t.path());
    let k = granted(&kora, T0);
    let hello = batch_of(W, "b-hi", vec![], vec![], T0 + 5);
    let on_disk = break_enrol_file(t.path());
    // asked twice: it does not claim there is nothing left to revoke
    for _ in 0..2 {
        let e = kora.revoke(W, T0 + 1).unwrap_err();
        assert!(e.contains("not trusted from now"), "{e}");
        assert!(
            e.contains("after a restart the key would be trusted again"),
            "{e}"
        );
        assert!(e.contains("Run `owner kora revoke DV-6` again"), "{e}");
    }
    assert!(is_forbidden(&post(&kora, &k, &hello, T0 + 2)));
    assert_eq!(kora.grants()[0].state, GrantState::Ended);

    // not run again: the restart brings the key back, as the error said, but
    // not the grant, whose ending was written
    drop(kora);
    mend_enrol_file(t.path(), &on_disk);
    let kora = open(t.path());
    assert_eq!(post(&kora, &k, &hello, T0 + 5).status, 200);
    assert_eq!(kora.grants()[0].state, GrantState::Ended);

    // run again once the disk works: written, and it stays
    let on_disk = break_enrol_file(t.path());
    assert!(kora.revoke(W, T0 + 6).is_err());
    mend_enrol_file(t.path(), &on_disk);
    kora.revoke(W, T0 + 7).unwrap();
    drop(kora);
    let kora = open(t.path());
    let again = batch_of(W, "b-again", vec![], vec![], T0 + 8);
    assert!(is_forbidden(&post(&kora, &k, &again, T0 + 8)));
}
