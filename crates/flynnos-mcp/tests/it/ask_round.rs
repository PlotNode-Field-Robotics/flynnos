//! A round asked, answered and then confirmed or disputed (FT-1913):
//! `ask_round`, `relay_answer` with `to`, `confirm_said`, `dispute_said`.
//! Every word here is invented.

use crate::common::{RecordingDoor, agent, core_of, rich_schema};
use disc_store_file::MemStore;
use flynnos_mcp::Core;
use flynnos_tron::{Done, Principal};
use serde_json::{Value, json};

fn item(d: &RecordingDoor<'_>, key: &str) -> String {
    d.make_item("task", json!({"title":"alpha","status":"todo"}), key)
}

fn said(d: &RecordingDoor<'_>) -> Value {
    d.ok("get", json!({"ids":["@said"]}))["items"][0]["fields"].clone()
}

fn last_body(d: &RecordingDoor<'_>, id: &str) -> String {
    d.ok("get", json!({"ids":[id],"view":"work"}))["items"][0]["comments"]["last"]["body"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn round(about: &[&str]) -> Value {
    json!({"op":"ask_round","about":about,"weight":"small","qs":[
        {"n":1,"q":"Keep the old shed light?","rec":"yes","why":"it still works","gate":"config_change"},
        {"n":2,"q":"Paint the gate?","rec":"no","pos":{"other-ai":"yes"}}]})
}

fn answer(to: &str) -> Value {
    json!({"op":"relay_answer","to":to,
        "answers":[{"n":1,"choice":"yes"},{"n":2,"choice":"yes"}],
        "words":"1 yes 2 yes","said_at":"2026-03-09T17:29"})
}

/// Asks a round on `id` and answers it; the two answer comments.
fn asked_and_answered(a: &RecordingDoor<'_>, id: &str) -> Vec<String> {
    let r = a.ok(
        "apply",
        json!({"ops":[round(&[id])],"idempotency_key":"k-ar-ask-1"}),
    );
    let ask = r["data"]["comments"][0].as_str().unwrap().to_owned();
    let r = a.ok(
        "apply",
        json!({"ops":[answer(&ask)],"idempotency_key":"k-ar-answer-1"}),
    );
    r["data"]["comments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap().to_owned())
        .collect()
}

fn tap(core: &Core<MemStore>, who: &Principal, ops: Value, key: &str) -> bool {
    matches!(
        core.tron.apply_inline(who, &ops, key),
        Ok(Done::Applied(_) | Done::Replay { .. })
    )
}

fn labels(s: &Value) -> Vec<String> {
    s["said"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["label"].as_str().unwrap().to_owned())
        .collect()
}

fn taps(core: &Core<MemStore>) -> usize {
    core.store.read(|v, _| {
        v.journal
            .values()
            .filter(|j| j.blob.get("label_of").is_some())
            .count()
    })
}

#[test]
fn the_text_to_show_is_the_text_stored_and_each_answer_is_a_comment() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let one = item(&a, "k-ar-0001");
    let two = item(&a, "k-ar-0002");
    let r = a.ok(
        "apply",
        json!({"ops":[round(&[&one, &two])],"idempotency_key":"k-ar-0003"}),
    );
    let body = last_body(&a, &one);
    assert_eq!(r["data"]["warnings"][0]["code"], "show_him", "{r}");
    assert_eq!(r["data"]["warnings"][0]["message"], json!(body));
    for part in [
        "1. Keep the old shed light?",
        "Recommended: yes (it still works)",
    ] {
        assert!(body.contains(part), "{part} not in {body}");
    }
    // asking is not an answer
    assert_eq!(said(&a)["count"], 0);
    let ask = r["data"]["comments"][0].as_str().unwrap().to_owned();
    let r = a.ok(
        "apply",
        json!({"ops":[answer(&ask)],"idempotency_key":"k-ar-0004"}),
    );
    assert_eq!(r["data"]["comments"].as_array().unwrap().len(), 2, "{r}");
    let s = said(&a);
    assert_eq!(s["count"], 2, "{s}");
    for row in s["said"].as_array().unwrap() {
        assert_eq!(row["to"], json!(ask), "{s}");
        assert_eq!(row["item"], json!(one));
        assert_eq!(row["qs"].as_array().unwrap().len(), 1, "{s}");
    }
    // newest first: question 2 went against the recommendation
    assert_eq!(s["said"][0]["qs"][0]["followed"], json!(false), "{s}");
    assert_eq!(s["said"][1]["qs"][0]["followed"], json!(true), "{s}");
    // a small round writes no decision record
    let records = core
        .store
        .read(|v, _| v.items.values().filter(|i| i.kind == "decision").count());
    assert_eq!(records, 0);
}

#[test]
fn a_round_that_does_not_hold_together_is_refused() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = item(&a, "k-ar-0011");
    let cases: Vec<(&str, Value, &str)> = vec![
        ("/weight", json!("huge"), "weight is"),
        ("/about", json!([]), "1 to 20 tickets"),
        ("/about", json!([id, "FT-999"]), "does not exist"),
        (
            "/qs/1/pos",
            json!({"other-ai":"maybe"}),
            "each with the choice",
        ),
    ];
    for (at, bad, message) in cases {
        let mut op = round(&[&id]);
        *op.pointer_mut(at).unwrap() = bad;
        let (sc, err) = a.call("plan", json!({"ops":[op]}));
        assert!(err && sc.to_string().contains(message), "{at}: {sc}");
    }
    let mut form = round(&[&id]);
    form["form"] = json!(true);
    let (sc, err) = a.call("plan", json!({"ops":[form.clone()]}));
    assert!(err && sc.to_string().contains("not_supported"), "{sc}");
    let (sc, err) = a.call("apply", json!({"ops":[form],"idempotency_key":"k-ar-0012"}));
    assert!(err && sc.to_string().contains("switched off"), "{sc}");
    // `to` must name a comment that asked
    a.ok(
        "comment",
        json!({"id":id,"body":"plain","idempotency_key":"k-ar-0013"}),
    );
    let (sc, err) = a.call("plan", json!({"ops":[answer("cm-1")]}));
    assert!(
        err && sc.to_string().contains("round that was asked"),
        "{sc}"
    );
    assert_eq!(said(&a)["count"], 0);
}

#[test]
fn an_agent_can_neither_confirm_nor_dispute() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = item(&a, "k-ar-0021");
    let comments = asked_and_answered(&a, &id);
    for (i, op) in ["confirm_said", "dispute_said"].iter().enumerate() {
        let ops = json!([{"op":op,"to":comments[0]}]);
        let (sc, err) = a.call(
            "apply",
            json!({"ops":ops,"idempotency_key":format!("k-ar-0022-{i}")}),
        );
        assert!(err && sc.to_string().contains("not_permitted"), "{sc}");
        let (sc, err) = a.call("plan", json!({"ops":ops}));
        assert!(err && sc.to_string().contains("not_permitted"), "{sc}");
        for who in [
            Principal::mcp("a", "s"),
            Principal::mcp_form("a", "s"),
            Principal::human("p", "s"),
            Principal::web("a", "s"),
        ] {
            assert!(!tap(&core, &who, ops.clone(), "k-ar-0023"), "{who:?}");
        }
    }
    assert_eq!(taps(&core), 0);
    assert_eq!(labels(&said(&a)), ["relayed", "relayed"]);
}

#[test]
fn a_person_on_the_portal_taps_one_or_a_whole_day() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = item(&a, "k-ar-0031");
    let comments = asked_and_answered(&a, &id);
    let me = Principal::web_human("p", "portal-1");
    let day = json!([
        {"op":"confirm_said","to":comments[0]},
        {"op":"confirm_said","to":comments[1]}]);
    assert!(tap(&core, &me, day.clone(), "k-ar-0032"));
    assert_eq!(labels(&said(&a)), ["owner_confirmed", "owner_confirmed"]);
    // the same tap again writes nothing more
    assert!(tap(&core, &me, day, "k-ar-0032"));
    assert_eq!(taps(&core), 2);
    // the later tap wins, for its own comment only
    assert!(tap(
        &core,
        &me,
        json!([{"op":"dispute_said","to":comments[0]}]),
        "k-ar-0033"
    ));
    assert_eq!(labels(&said(&a)), ["owner_confirmed", "disputed"]);
    // one bad line and nothing of the batch is written
    let bad = json!([
        {"op":"confirm_said","to":comments[0]},
        {"op":"confirm_said","to":"cm-999"}]);
    assert!(!tap(&core, &me, bad, "k-ar-0034"));
    assert_eq!(taps(&core), 3);
}

#[test]
fn only_the_forms_write_gets_the_form_label_and_needs_no_words() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = item(&a, "k-ar-0041");
    let ops = json!([{"op":"relay_answer","about":id,
        "qs":[{"n":1,"q":"Keep it?","rec":"yes"}],
        "answers":[{"n":1,"choice":"yes"}],"said_at":"2026-03-09T17:29"}]);
    assert!(!tap(
        &core,
        &Principal::mcp("a", "s"),
        ops.clone(),
        "k-ar-0042"
    ));
    assert_eq!(said(&a)["count"], 0);
    assert!(tap(&core, &Principal::mcp_form("a", "s"), ops, "k-ar-0043"));
    assert_eq!(labels(&said(&a)), ["relayed_form_yes"]);
}
