//! Ledger lane 3A: typed waits on `release`, checked against what FlynnOS
//! can see. Synthetic data only.

use disc_store_file::MemStore;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::wait::{On, WaitCx, WaitState, Wake, wait_of};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_sextant::Door;
use flynnos_tron::{Plugins, Tron, TronConfig};
use serde_json::{Value, json};
use std::cell::Cell;
use std::path::PathBuf;
use std::sync::Arc;

const NOW: i64 = 1_796_472_000_000;

struct Rig {
    core: Core<MemStore>,
    keys: Cell<u32>,
    state: PathBuf,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.state);
    }
}

/// A synthetic PERISCOPE state: PR 3 merged and live, PR 4 merged and not
/// live, PR 5 open, one job running on branch `topic-a`.
fn periscope_state() -> Value {
    let merged = |pr: u64| {
        json!({"repo": "example/app", "team": "core", "at": NOW - 1000, "kind": "merged",
               "pr": pr, "title": "glue", "refs": []})
    };
    let track = |pr: u64, live: Value| {
        json!({"ticket": "FT-99", "repo": "example/app", "pr": pr, "sha": "abcdef1",
               "merged": NOW - 1000, "live": live})
    };
    json!({
        "periscope": 2,
        "repos": [{"repo": "example/app", "team": "core", "main": "main"}],
        "state": {"example/app": {
            "polled": NOW,
            "open_prs": [{"pr": 5, "title": "open", "draft": false, "updated": NOW, "refs": []}],
            "jobs": [{"run": 1, "workflow": "ci", "branch": "topic-a", "job": "test",
                      "status": "in_progress"}],
        }},
        "events": [merged(3), merged(4)],
        "tracks": [track(3, json!(NOW)), track(4, Value::Null)],
    })
}

fn rig(name: &str) -> Rig {
    let zone = HomeZone::default();
    let z = zone.clone();
    let mut b = Plugins::builder();
    b.add(flynnos_tickets::plugin(Arc::new(move |ms| z.date(ms))))
        .unwrap();
    b.add(flynnos_tickets::blobs_plugin()).unwrap();
    b.add(flynnos_records::plugin()).unwrap();
    let tron = Tron::boot(
        MemStore::new(),
        b.build(),
        TronConfig::default(),
        Arc::new(ManualClock::new(NOW)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let mut core = Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: zone,
        },
    );
    let state = std::env::temp_dir().join(format!(
        "flynnos-mcp-wait-{name}-{}.json",
        std::process::id()
    ));
    std::fs::write(&state, periscope_state().to_string()).unwrap();
    core.brief_cfg.periscope_state = Some(state.clone());
    Rig {
        core,
        keys: Cell::new(0),
        state,
    }
}

impl Rig {
    fn call(&self, tool: &str, args: Value) -> (Value, bool) {
        let who = Ident {
            actor: Some(Actor {
                agent: "claude".into(),
                session: "s1".into(),
            }),
            door: Door::Local,
            scopes: None,
        };
        let r = self.core.call(tool, args.as_object().cloned(), &who);
        (
            r.structured_content.clone().unwrap_or(Value::Null),
            r.is_error.unwrap_or(false),
        )
    }

    fn ok(&self, tool: &str, args: Value) -> Value {
        let (sc, err) = self.call(tool, args.clone());
        assert!(!err, "{tool} {args} failed: {sc}");
        sc
    }

    fn key(&self) -> String {
        self.keys.set(self.keys.get() + 1);
        format!("k-wait-{:04}", self.keys.get())
    }

    fn write(&self, ops: Value) -> String {
        let p = self.ok("plan", json!({"ops": ops}));
        let r = self.ok(
            "apply",
            json!({"plan_id": p["plan_id"], "idempotency_key": self.key()}),
        );
        r["data"]["created_ids"][0]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }

    fn task(&self) -> String {
        self.write(json!([{"op":"create","kind":"task","fields":{"subject":"alpha"}}]))
    }

    fn claim(&self, id: &str) -> Value {
        let c = self.ok("claim", json!({"ids":[id],"idempotency_key":self.key()}));
        json!({"claim": c["data"]["claim"], "token": c["data"]["token"]})
    }

    fn release(&self, held: &Value, wake: Value) -> (Value, bool) {
        let mut args = held.clone();
        args["disposition"] = json!("waiting");
        args["wake"] = wake;
        args["idempotency_key"] = json!(self.key());
        self.call("release", args)
    }

    fn set(&self, id: &str, set: Value) {
        let v = self.ok("get", json!({"ids":[id]}))["items"][0]["v"].clone();
        self.write(json!([{"op":"update","id":id,"expected_version":v,"set":set}]));
    }

    fn released(&self, id: &str, on: &str, reff: &str) {
        let held = self.claim(id);
        let (r, err) = self.release(&held, json!({"on":on,"ref":reff,"then":"go on"}));
        assert!(!err, "{r}");
    }

    fn says(&self, id: &str, body: &str) {
        self.ok(
            "comment",
            json!({"id":id,"body":body,"idempotency_key":self.key()}),
        );
    }

    fn now_waits(&self, id: &str) -> Option<(On, WaitState)> {
        self.wait(id).map(|(w, state, _)| (w.on, state))
    }

    fn wait(&self, id: &str) -> Option<(Wake, WaitState, i64)> {
        let n: u64 = id.strip_prefix("FT-").unwrap().parse().unwrap();
        self.core
            .store
            .read(|v, now| wait_of(v, &WaitCx::of(&self.core, now), n))
    }

    /// A fresh ticket, released waiting on `on` `reff`; how it then stands.
    fn state(&self, on: &str, reff: &str) -> WaitState {
        let id = self.task();
        let held = self.claim(&id);
        let (r, err) = self.release(&held, json!({"on":on,"ref":reff,"then":"go on"}));
        assert!(!err, "{r}");
        let (w, state, since) = self.wait(&id).expect("a wait");
        assert_eq!((w.on.as_str(), w.reff.as_str()), (on, reff));
        assert_eq!(since, NOW);
        state
    }
}

use WaitState::{Met, Unknown, Waiting};

#[test]
fn the_github_waits_are_checked_against_the_watcher() {
    let r = rig("github");
    for (on, reff, want) in [
        ("merge", "#3", Met),
        ("merge", "app#5", Waiting),
        ("merge", "#77", Unknown),
        ("review", "example/app#4", Met),
        ("review", "#5", Waiting),
        ("review", "other#5", Unknown),
        ("live", "#3", Met),
        ("live", "#4", Waiting),
        ("live", "#77", Unknown),
        ("ci", "#3", Met),
        ("ci", "topic-a", Waiting),
        ("ci", "#5", Unknown),
    ] {
        assert_eq!(r.state(on, reff), want, "{on} {reff}");
    }
}

#[test]
fn without_a_watcher_a_github_wait_is_unknown() {
    let mut r = rig("none");
    r.core.brief_cfg.periscope_state = None;
    for on in ["ci", "review", "merge", "live"] {
        assert_eq!(r.state(on, "#3"), Unknown, "{on}");
    }
}

#[test]
fn item_and_flynn_waits_follow_the_item() {
    let r = rig("item");
    let other = r.task();
    assert_eq!(r.state("item", &other), Waiting);
    assert_eq!(r.state("item", "FT-999"), Unknown);
    let done = r.task();
    let v = r.ok("get", json!({"ids":[done]}))["items"][0]["v"].clone();
    r.write(json!([{"op":"close","id":done,"expected_version":v}]));
    assert_eq!(r.state("item", &done), Met);
    // no question named, none blocking: cannot be said
    assert_eq!(r.state("flynn", "the colour"), Unknown);
    assert_eq!(r.state("flynn", &done), Unknown);
}

#[test]
fn an_open_question_is_a_wait_on_flynn() {
    let r = rig("ask");
    let id = r.task();
    assert_eq!(r.wait(&id), None);
    r.write(json!([{"op":"ask","fields":{"subject":"which way?","choices":["a","b"]},"on":[id]}]));
    let (w, state, _) = r.wait(&id).expect("a wait");
    assert_eq!((w.on, state), (On::Flynn, Waiting));
    // named on a release, the question is the thing checked
    assert_eq!(r.state("flynn", &w.reff), Waiting);
}

#[test]
fn work_order_and_date_waits() {
    let r = rig("order");
    let order = |state: &str| {
        r.write(json!([{"op":"create","kind":"handoff","fields":{
            "objective":"do it","remaining":["one"],"receiver":"any","state":state}}]))
    };
    assert_eq!(r.state("returned", &order("open")), Waiting);
    assert_eq!(r.state("returned", &order("returned")), Met);
    assert_eq!(r.state("returned", "CP-999"), Unknown);
    assert_eq!(r.state("time", "2027-01-01"), Waiting);
    assert_eq!(r.state("time", "2026-11-01"), Met);
}

#[test]
fn a_job_that_is_not_on_record_is_unknown() {
    let r = rig("job");
    assert_eq!(r.state("job", "J-41"), Unknown);
}

#[test]
fn other_needs_a_date_and_a_refusal_keeps_the_claim() {
    let r = rig("other");
    let id = r.task();
    let held = r.claim(&id);
    for (wake, at) in [
        (
            json!({"on":"other","ref":"a part","then":"fit it"}),
            "/wake/by",
        ),
        (json!({"on":"soon","ref":"x","then":"y"}), "/wake/on"),
        (json!({"on":"time","ref":"later","then":"y"}), "/wake/ref"),
        (json!({"on":"item","ref":"FT-1"}), "/wake/then"),
    ] {
        let (sc, err) = r.release(&held, wake);
        assert!(err, "{sc}");
        assert_eq!(sc["error"]["code"], "invalid_argument", "{sc}");
        assert!(sc.to_string().contains(at), "{at}: {sc}");
    }
    let wake = json!({"on":"other","ref":"a part","then":"fit it","by":"2027-01-01"});
    let (sc, err) = r.release(&held, wake);
    assert!(!err, "{sc}");
    let (w, state, _) = r.wait(&id).expect("a wait");
    assert_eq!((w.by.as_deref(), state), (Some("2027-01-01"), Waiting));
    // older readers get the line they know, in the reason
    let h = r.ok("history", json!({"id":id}));
    assert_eq!(
        h["entries"][0]["reasons"],
        json!(["[waiting] WAKE: a part (look again 2027-01-01) -> fit it"]),
        "{h}"
    );
    // taking the work up again ends the wait
    r.claim(&id);
    assert_eq!(r.wait(&id), None);
}

#[test]
fn an_old_wake_line_reads_as_other_and_cannot_be_judged() {
    let r = rig("old");
    let id = r.task();
    let mut args = r.claim(&id);
    args["disposition"] = json!("waiting");
    args["reason"] = json!("WAKE: the part arrives -> fit it");
    args["idempotency_key"] = json!(r.key());
    r.ok("release", args);
    let (w, state, _) = r.wait(&id).expect("a wait");
    assert_eq!(
        (w.on, w.reff.as_str(), w.then.as_str(), state),
        (On::Other, "the part arrives", "fit it", Unknown)
    );
}

const HIS_WORDS: &str = "Flynn 2026-12-05 05:00: \"blue\"";

#[test]
fn regression_1913_the_newest_statement_of_a_wait_wins() {
    let r = rig("newest");
    let on_flynn = json!({"status":"waiting","waiting_on":"flynn"});
    // released, then said to wait on him
    let id = r.task();
    r.released(&id, "merge", "#3");
    assert_eq!(r.now_waits(&id), Some((On::Merge, Met)));
    r.set(&id, on_flynn.clone());
    assert_eq!(r.now_waits(&id), Some((On::Flynn, Waiting)));
    // said to wait on him, then released on something else
    let id = r.task();
    r.set(&id, on_flynn);
    r.released(&id, "merge", "#3");
    assert_eq!(r.now_waits(&id), Some((On::Merge, Met)));
    // a question asked after the release
    let id = r.task();
    r.released(&id, "merge", "#3");
    r.write(json!([{"op":"ask","fields":{"subject":"which way?","body":"b","choices":["a","b"]},"on":[id]}]));
    assert_eq!(r.now_waits(&id), Some((On::Flynn, Waiting)));
}

#[test]
fn regression_1913_his_answer_ends_a_wait_on_him() {
    let r = rig("answer");
    // waiting, then answered
    let id = r.task();
    r.released(&id, "flynn", "the colour");
    assert_eq!(r.now_waits(&id), Some((On::Flynn, Unknown)));
    r.says(&id, "a note of no weight");
    assert_eq!(r.now_waits(&id), Some((On::Flynn, Unknown)));
    r.says(&id, HIS_WORDS);
    assert_eq!(r.now_waits(&id), Some((On::Flynn, Met)));
    // an answer from before the wait does not end it
    let id = r.task();
    r.says(&id, HIS_WORDS);
    r.released(&id, "flynn", "the size");
    assert_eq!(r.now_waits(&id), Some((On::Flynn, Unknown)));
    // and a wait on him that the ticket no longer states is gone
    r.set(&id, json!({"status":"doing"}));
    assert_eq!(r.now_waits(&id), None);
}
