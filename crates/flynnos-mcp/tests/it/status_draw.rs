//! The status drawn from the ledger (FT-1913): `get @status`, `@status/SU-n`
//! and `@status/SU-n/body`. Every word here is invented.

use crate::common::{RecordingDoor, agent};
use disc_store_file::MemStore;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::status_draw::{DrawCx, draw};
use flynnos_mcp::{Config, Core};
use flynnos_platform::HomeZone;
use flynnos_tron::{Tron, TronConfig};
use serde_json::{Value, json};
use std::cell::Cell;
use std::sync::Arc;

struct World {
    core: Core<MemStore>,
    keys: Cell<u32>,
    clock: Arc<ManualClock>,
}

fn world() -> World {
    let zone = HomeZone::default();
    let clock = Arc::new(ManualClock::new(1_800_000_000_000));
    let tron = Tron::boot(
        MemStore::new(),
        flynnos_mcp::default_plugins(&zone).expect("the plugins load"),
        TronConfig::default(),
        clock.clone(),
        Arc::new(CounterRng::default()),
    )
    .expect("the kernel boots");
    let core = Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: zone,
        },
    );
    World {
        core,
        keys: Cell::new(0),
        clock,
    }
}

impl World {
    fn door(&self) -> RecordingDoor<'_> {
        RecordingDoor::new(&self.core, agent("a"))
    }

    fn key(&self) -> String {
        self.keys.set(self.keys.get() + 1);
        format!("k-sd-{:05}", self.keys.get())
    }

    fn write(&self, ops: Value) {
        let d = self.door();
        let plan = d.ok("plan", json!({"ops": ops}));
        d.ok(
            "apply",
            json!({"plan_id": plan["plan_id"], "idempotency_key": self.key()}),
        );
    }

    fn make(&self, kind: &str, fields: Value) -> String {
        let key = self.key();
        self.door().make_item(kind, fields, &key)
    }

    /// Closes or reopens `id` at its current version.
    fn turn(&self, op: &str, id: &str) {
        let v = self.door().ok("get", json!({"ids":[id]}))["items"][0]["v"].clone();
        self.write(json!([{"op": op, "id": id, "expected_version": v}]));
    }

    /// A work-order step on `id` at its current version.
    fn step(&self, op: &str, id: &str, args: Value) {
        let v = self.door().ok("get", json!({"ids":[id]}))["items"][0]["v"].clone();
        let mut o = json!({"op": op, "id": id, "expected_version": v});
        for (k, a) in args.as_object().unwrap() {
            o[k] = a.clone();
        }
        self.write(json!([o]));
    }

    fn head(&self) -> u64 {
        self.core.store.read(|v, _| v.last_seq)
    }

    fn get(&self, id: &str) -> Value {
        self.door().ok("get", json!({"ids":[id]}))["items"][0]["fields"].clone()
    }
}

/// The row of ticket `id` in section `key`, or null.
fn row<'a>(drawn: &'a Value, key: &str, id: &str) -> &'a Value {
    drawn["sections"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["key"] == key)
        .filter_map(|s| s["rows"].as_array())
        .flatten()
        .find(|r| r["id"] == id)
        .unwrap_or(&Value::Null)
}

fn texts(row: &Value) -> String {
    row["lines"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|l| l["text"].as_str())
        .collect::<Vec<_>>()
        .join(" | ")
}

fn every_line_names_a_record(drawn: &Value) {
    for s in drawn["sections"].as_array().into_iter().flatten() {
        for r in s["rows"].as_array().into_iter().flatten() {
            for l in r["lines"].as_array().into_iter().flatten() {
                let rf = l["ref"].as_str().unwrap_or("");
                assert!(rf.contains('-'), "no record id: {l} in {r}");
            }
        }
    }
}

fn built(w: &World, subject: &str) -> String {
    w.make(
        "build",
        json!({"subject": subject, "status": "doing", "acceptance": [
            {"text": "lamp lights", "done": true},
            {"text": "switch labelled", "done": false}]}),
    )
}

#[test]
fn done_work_carries_its_pr_and_its_unmet_lines() {
    let w = world();
    let id = built(&w, "shed lamp");
    w.write(json!([{"op":"link","from":id,"type":"references","to":"gh:example-org/widgets#7"}]));
    w.turn("close", &id);
    let s = w.get("@status");
    let done = row(&s, "done", &id);
    assert_eq!(done["title"], "shed lamp", "{s}");
    assert_eq!(texts(done), "done; gh:example-org/widgets#7", "{s}");
    let cut = row(&s, "scope_cuts", &id);
    assert_eq!(
        texts(cut),
        "closed with this line unmet: switch labelled",
        "{s}"
    );
    assert!(row(&s, "in_progress", &id).is_null(), "{s}");
    assert_eq!(s["counts"]["done"], 1, "{s}");
    assert_eq!(s["write"]["to_m"], w.head(), "{s}");
    every_line_names_a_record(&s);
}

#[test]
fn a_reopened_ticket_is_a_correction_and_not_done() {
    let w = world();
    let id = built(&w, "gate latch");
    w.turn("close", &id);
    w.turn("reopen", &id);
    let s = w.get("@status");
    assert!(row(&s, "done", &id).is_null(), "{s}");
    assert!(
        texts(row(&s, "corrections", &id)).starts_with("reopened"),
        "{s}"
    );
}

#[test]
fn what_waits_on_flynn_says_what_it_frees() {
    let w = world();
    let ask = w.make(
        "task",
        json!({"subject": "pick a colour", "status": "waiting", "waiting_on": "owner: green or blue"}),
    );
    let next = w.make(
        "task",
        json!({"subject": "paint the gate", "status": "todo"}),
    );
    w.write(json!([{"op":"link","from":ask,"type":"blocks","to":next}]));
    let s = w.get("@status");
    let waits = texts(row(&s, "waiting_on_flynn", &ask));
    assert!(waits.contains("green or blue"), "{s}");
    assert!(waits.ends_with("frees 1"), "{s}");
    assert_eq!(
        texts(row(&s, "blocked", &next)),
        format!("blocked by {ask}"),
        "{s}"
    );
    every_line_names_a_record(&s);
}

#[test]
fn work_in_progress_names_its_holder() {
    let w = world();
    let id = built(&w, "pump guard");
    assert!(texts(row(&w.get("@status"), "in_progress", &id)).contains("nobody holds it"));
    let key = w.key();
    w.door()
        .ok("claim", json!({"ids":[id], "idempotency_key": key}));
    let s = w.get("@status");
    assert!(
        texts(row(&s, "in_progress", &id)).contains("held by a (a-conn)"),
        "{s}"
    );
}

#[test]
fn an_unmet_line_of_a_work_order_is_a_scope_cut() {
    let w = world();
    let id = w.make(
        "task",
        json!({"subject": "wire the bench", "status": "todo"}),
    );
    let order = w.make(
        "handoff",
        json!({"objective": "wire it", "remaining": ["fit the fuse", "add the label"],
            "receiver": "any", "item": id}),
    );
    w.step("accept_handoff", &order, json!({"understood": "wire it"}));
    w.step(
        "return_work",
        &order,
        json!({"result": "partial",
            "lines": [{"n": 1, "met": true}, {"n": 2, "met": false, "why": "no label stock"}]}),
    );
    let s = w.get("@status");
    assert_eq!(
        texts(row(&s, "scope_cuts", &id)),
        "not met: add the label (why: no label stock)",
        "{s}"
    );
}

#[test]
fn what_flynn_said_is_under_its_ticket() {
    let w = world();
    let id = w.make("task", json!({"subject": "fence post", "status": "todo"}));
    let key = w.key();
    w.door().ok(
        "comment",
        json!({"id": id, "body": "Flynn 2027-01-15 09:00: \"use the steel post\".",
            "idempotency_key": key}),
    );
    let s = w.get("@status");
    assert_eq!(
        texts(row(&s, "decided", &id)),
        "Flynn (relayed): \"use the steel post\"",
        "{s}"
    );
}

#[test]
fn an_update_keeps_its_typed_body_and_draws_only_its_own_range() {
    let w = world();
    let first = built(&w, "shed lamp");
    w.turn("close", &first);
    let to = w.head();
    let su = w.make(
        "status_update",
        json!({"title": "Lamp in", "body": "Typed by hand.", "judgement": "good",
            "from_m": 0, "to_m": to}),
    );
    let later = built(&w, "gate latch");
    w.turn("close", &later);

    let own = w.get(&format!("@status/{su}/body"));
    assert_eq!(own["body"], "Typed by hand.", "{own}");
    assert_eq!(own["judgement"], "good", "{own}");
    assert!(!row(&own["drawn"], "done", &first).is_null(), "{own}");
    assert!(row(&own["drawn"], "done", &later).is_null(), "{own}");

    // since that update: only what came after it
    for name in ["@status".to_owned(), format!("@status/{su}")] {
        let s = w.get(&name);
        assert_eq!(s["from_m"], to + 1, "{s}");
        assert!(row(&s, "done", &first).is_null(), "{s}");
        assert!(!row(&s, "done", &later).is_null(), "{s}");
        assert_eq!(s["since"]["id"], su.as_str(), "{s}");
        assert_eq!(s["since"]["judgement"], "good", "{s}");
    }
}

#[test]
fn an_update_with_a_range_and_no_body_is_drawn() {
    let w = world();
    let id = built(&w, "shed lamp");
    w.turn("close", &id);
    let su = w.make(
        "status_update",
        json!({"title": "Lamp in", "from_m": 0, "to_m": w.head()}),
    );
    let own = w.get(&format!("@status/{su}/body"));
    assert!(own.get("body").is_none(), "{own}");
    assert!(!row(&own["drawn"], "done", &id).is_null(), "{own}");
}

#[test]
fn an_update_that_is_not_there_is_not_drawn() {
    let w = world();
    for id in ["@status/SU-9", "@status/nonsense"] {
        let (r, err) = w.door().call("get", json!({"ids":[id]}));
        assert!(err, "{r}");
        assert_eq!(r["error"]["code"], "not_found", "{r}");
    }
}

/// A PERISCOPE state in which PR 3 of a made-up repository is merged.
fn merged_pr_three() -> Value {
    json!({"periscope": 2,
        "repos": [{"repo": "example/app", "team": "core", "main": "main"}],
        "state": {"example/app": {"polled": 1_800_000_000_000i64}},
        "events": [{"repo": "example/app", "team": "core", "at": 1_800_000_000_000i64,
            "kind": "merged", "pr": 3, "title": "glue", "refs": []}],
        "tracks": []})
}

#[test]
fn regression_review_a_met_wait_is_not_drawn_as_waiting() {
    let mut w = world();
    let state = std::env::temp_dir().join(format!(
        "flynnos-mcp-status-met-{}.json",
        std::process::id()
    ));
    std::fs::write(&state, merged_pr_three().to_string()).unwrap();
    w.core.brief_cfg.periscope_state = Some(state.clone());
    let id = built(&w, "pump guard");
    let key = w.key();
    let held = w
        .door()
        .ok("claim", json!({"ids":[id], "idempotency_key": key}));
    let key = w.key();
    w.door().ok(
        "release",
        json!({"claim": held["data"]["claim"], "token": held["data"]["token"],
            "disposition": "waiting", "wake": {"on":"merge","ref":"#3","then":"go on"},
            "idempotency_key": key}),
    );
    let s = w.get("@status");
    let line = texts(row(&s, "in_progress", &id));
    let _ = std::fs::remove_file(&state);
    assert!(line.contains("the wait on merge #3 is over"), "{s}");
    assert!(!line.contains("waits on"), "{s}");
}

#[test]
fn regression_review_a_lapsed_claim_holds_nothing_at_the_head() {
    let w = world();
    let id = built(&w, "pump guard");
    let key = w.key();
    w.door().ok(
        "claim",
        json!({"ids":[id], "ttl_s": 60, "idempotency_key": key}),
    );
    // a quiet night: no record after the claim
    w.clock.advance(3_600_000);
    let s = w.get("@status");
    assert!(
        texts(row(&s, "in_progress", &id)).contains("nobody holds it"),
        "{s}"
    );
}

#[test]
fn regression_review_disputed_words_are_not_listed_as_decided() {
    let w = world();
    let id = w.make("task", json!({"subject": "fence post", "status": "todo"}));
    let key = w.key();
    w.door().ok(
        "comment",
        json!({"id": id, "body": "Flynn 2027-01-15 09:00: \"use the steel post\".",
            "idempotency_key": key}),
    );
    // the label the owner's dispute leaves, set on a copy of the read model
    let mut v = w.core.store.read(|v, _| v.clone());
    let receipt = v
        .journal
        .values_mut()
        .find(|j| j.blob.has("said"))
        .expect("his words were kept");
    let mut blob = receipt.blob.parse();
    blob["said"][0]["label"] = json!("disputed");
    receipt.blob = blob.into();
    let schema = w.core.store.schema().clone();
    let cx = DrawCx {
        now: 1_800_000_000_000,
        local: &|t| t.to_string(),
        wait: &|_| None,
    };
    let s = draw(&v, &*schema, 0, v.last_seq, &cx);
    assert!(row(&s, "decided", &id).is_null(), "{s}");
}

#[test]
fn regression_review_an_asked_question_waits_on_flynn() {
    let w = world();
    w.write(json!([{"op": "ask",
        "fields": {"subject": "which colour", "choices": ["green", "blue"]}}]));
    let found = w
        .door()
        .ok("find", json!({"queries":[{"kinds":["question"]}]}));
    let q = found["results"][0]["rows"][0]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("no question: {found}"))
        .to_owned();
    let s = w.get("@status");
    assert!(
        texts(row(&s, "waiting_on_flynn", &q)).starts_with("an open question"),
        "{s}"
    );
}

#[test]
fn regression_review_an_answered_ticket_no_longer_waits_on_flynn() {
    let w = world();
    let id = w.make(
        "task",
        json!({"subject": "pick a colour", "status": "waiting", "waiting_on": "owner: green or blue"}),
    );
    assert!(!row(&w.get("@status"), "waiting_on_flynn", &id).is_null());
    let key = w.key();
    w.door().ok(
        "comment",
        json!({"id": id, "body": "Flynn 2027-01-15 09:00: \"green\".", "idempotency_key": key}),
    );
    let s = w.get("@status");
    assert!(row(&s, "waiting_on_flynn", &id).is_null(), "{s}");
}

#[test]
fn all_draws_from_the_first_record() {
    let w = world();
    built(&w, "shed lamp");
    let s = w.get("@status/all");
    assert_eq!(s["from_m"], 0, "{s}");
    assert!(s.get("left_out").is_none(), "{s}");
}
