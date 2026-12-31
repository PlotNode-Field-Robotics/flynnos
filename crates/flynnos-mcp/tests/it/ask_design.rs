//! Design-weight rounds write decision records (FT-1913); small ones write
//! none; `form: true` is switched off. Every word here is invented.

use crate::common::first_created;
use disc_store_file::MemStore;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_sextant::Door;
use flynnos_tron::{Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// A core with the real plugins, which have the decision kind.
struct T {
    core: Core<MemStore>,
    keys: AtomicU64,
}

fn boot() -> T {
    let tron = Tron::boot(
        MemStore::new(),
        flynnos_mcp::default_plugins(&HomeZone::default()).unwrap(),
        TronConfig::default(),
        Arc::new(ManualClock::new(1_800_000_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let core = Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: HomeZone::default(),
        },
    );
    T {
        core,
        keys: AtomicU64::new(1),
    }
}

impl T {
    fn call(&self, tool: &str, mut args: Value) -> (Value, bool) {
        if tool == "apply" {
            let n = self.keys.fetch_add(1, Ordering::Relaxed);
            args["idempotency_key"] = json!(format!("k-design-{n}"));
        }
        let who = Ident {
            actor: Some(Actor {
                agent: "a".into(),
                session: "a-conn".into(),
            }),
            door: Door::Local,
            scopes: None,
        };
        let r = self.core.call(tool, args.as_object().cloned(), &who);
        (
            r.structured_content.unwrap_or(Value::Null),
            r.is_error.unwrap_or(false),
        )
    }

    fn ok(&self, tool: &str, args: Value) -> Value {
        let (sc, err) = self.call(tool, args);
        assert!(!err, "{tool} failed: {sc}");
        sc
    }

    fn ticket(&self) -> String {
        first_created(&self.ok(
            "apply",
            json!({"ops":[{"op":"capture","subject":"a synthetic ticket"}]}),
        ))
    }

    /// Asks `weight` questions on a new ticket; the round's comment.
    fn ask(&self, weight: &str) -> String {
        let id = self.ticket();
        let r = self.ok(
            "apply",
            json!({"ops":[{"op":"ask_round","about":[id],"weight":weight,"qs":[
                {"n":1,"q":"One box or two?","choices":["one","two"],"rec":"one"},
                {"n":2,"q":"Keep the log?","rec":"yes"}]}]}),
        );
        r["data"]["comments"][0].as_str().unwrap().to_owned()
    }

    fn decisions(&self) -> Vec<Value> {
        self.core.store.read(|v, _| {
            v.items
                .values()
                .filter(|i| i.kind == "decision")
                .map(|i| Value::Object(i.fields.clone()))
                .collect()
        })
    }
}

fn answer(to: &str, answers: Value) -> Value {
    json!({"ops":[{"op":"relay_answer","to":to,"answers":answers,
        "words":"two, and keep it","said_at":"2026-03-09T17:29"}]})
}

#[test]
fn each_answered_design_question_gets_one_decision_record() {
    let t = boot();
    let round = t.ask("design");
    assert!(t.decisions().is_empty(), "asking decides nothing");
    let r = t.ok("apply", answer(&round, json!([{"n":1,"choice":"two"}])));
    assert_eq!(r["data"]["created_ids"].as_array().unwrap().len(), 1, "{r}");
    let d = t.decisions();
    assert_eq!(d.len(), 1, "{d:?}");
    assert_eq!(d[0]["title"], "One box or two?");
    assert_eq!(d[0]["question"], "One box or two?");
    assert_eq!(d[0]["options"], json!(["one", "two"]));
    assert_eq!(d[0]["outcome"], "two");
    assert_eq!(d[0]["status"], "decided");
    assert_eq!(d[0]["decided_at"], "2026-03-09");
    assert_eq!(d[0]["words"], "two, and keep it");
    assert_eq!(d[0]["words_label"], "relayed");
    assert!(d[0]["source"].as_str().unwrap().contains(&round), "{d:?}");
    // the same answer again writes no second record; the other question does
    t.ok("apply", answer(&round, json!([{"n":1,"choice":"two"}])));
    assert_eq!(t.decisions().len(), 1);
    t.ok("apply", answer(&round, json!([{"n":2,"choice":"other"}])));
    let d = t.decisions();
    assert_eq!(d.len(), 2, "{d:?}");
    let open = d.iter().find(|d| d["title"] == "Keep the log?").unwrap();
    assert_eq!(open["status"], "discussing");
    assert!(open.get("outcome").is_none(), "{open}");
}

#[test]
fn a_design_answer_with_its_questions_inline_writes_records_through_a_plan() {
    let t = boot();
    let id = t.ticket();
    let op = json!({"op":"relay_answer","about":id,"weight":"design",
        "qs":[{"n":1,"q":"One box or two?","choices":["one","two"],"rec":"one"}],
        "answers":[{"n":1,"choice":"one"}],"words":"one","said_at":"2026-03-09T17:29"});
    let p = t.ok("plan", json!({"ops":[op]}));
    t.ok("apply", json!({"plan_id":p["plan_id"]}));
    let d = t.decisions();
    assert_eq!(d.len(), 1, "{d:?}");
    assert_eq!(d[0]["outcome"], "one");
}

#[test]
fn a_small_round_writes_no_record() {
    let t = boot();
    let round = t.ask("small");
    t.ok(
        "apply",
        answer(
            &round,
            json!([{"n":1,"choice":"two"},{"n":2,"choice":"yes"}]),
        ),
    );
    assert!(t.decisions().is_empty(), "{:?}", t.decisions());
}

#[test]
fn a_form_is_switched_off_and_writes_nothing() {
    let t = boot();
    let id = t.ticket();
    let (sc, err) = t.call(
        "apply",
        json!({"ops":[{"op":"ask_round","about":[id],"weight":"design","form":true,
            "qs":[{"n":1,"q":"Keep the log?","rec":"yes"}]}]}),
    );
    assert!(err && sc.to_string().contains("switched off"), "{sc}");
    let comments = t
        .core
        .store
        .read(|v, _| v.comments.values().flatten().count());
    assert_eq!(comments, 0);
}

#[test]
fn a_question_past_a_decisions_title_is_whole_in_its_body() {
    for n in [200, 201, 2000] {
        let t = boot();
        let id = t.ticket();
        let q = "q".repeat(n);
        let r = t.ok(
            "apply",
            json!({"ops":[{"op":"ask_round","about":[id],"weight":"design",
                "qs":[{"n":1,"q":q,"rec":"yes"}]}]}),
        );
        let to = r["data"]["comments"][0].as_str().unwrap().to_owned();
        t.ok("apply", answer(&to, json!([{"n":1,"choice":"yes"}])));
        let d = t.decisions().pop().expect("a decision record");
        if n == 200 {
            assert_eq!(d["title"], json!(q), "{d}");
            assert!(d.get("body").is_none(), "{d}");
        } else {
            assert!(d["title"].as_str().unwrap().ends_with(" [cut]"), "{d}");
            assert_eq!(d["title"].as_str().unwrap().len(), 200, "{d}");
            assert!(d["body"].as_str().unwrap().contains(&q), "{d}");
        }
        assert!(d["question"].as_str().unwrap().len() <= 1000, "{d}");
    }
}
