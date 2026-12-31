//! Ledger lane 8D (FT-1913): `reverses` on a comment op, the receipt key that
//! names what a comment takes back. Every word here is invented.

use crate::common::{RecordingDoor, agent, core_of, rich_schema};
use disc_store_file::MemStore;
use flynnos_mcp::Core;
use serde_json::{Value, json};

/// The `reverses` of every receipt that has one.
fn reversed(core: &Core<MemStore>) -> Vec<Value> {
    core.store.read(|v, _| {
        v.journal
            .values()
            .filter_map(|j| j.blob.get("reverses").cloned())
            .collect()
    })
}

fn comments(core: &Core<MemStore>) -> Vec<String> {
    core.store.read(|v, _| {
        v.comments
            .values()
            .flatten()
            .map(|c| format!("cm-{}", c.no))
            .collect()
    })
}

/// A ticket with one comment on it; the ticket's id and the comment's.
fn said(core: &Core<MemStore>, a: &RecordingDoor<'_>) -> (String, String) {
    let id = a.make_item(
        "task",
        json!({"title":"alpha","status":"todo"}),
        "k-im-0001",
    );
    a.ok(
        "comment",
        json!({"id":id,"body":"the pump is on the north wall","idempotency_key":"k-im-0002"}),
    );
    (id, comments(core).pop().unwrap())
}

fn fix(id: &str, reverses: &str) -> Value {
    json!({"op":"comment","id":id,"body":"it is on the south wall","reverses":reverses})
}

#[test]
fn an_inline_comment_puts_reverses_on_the_receipt_and_in_the_request_hash() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let (id, cm) = said(&core, &a);
    let args = json!({"ops":[fix(&id, &cm)],"idempotency_key":"k-im-0003"});
    a.ok("apply", args.clone());
    assert_eq!(reversed(&core), [json!(cm)]);
    a.ok("apply", args);
    assert_eq!(comments(&core).len(), 2, "the retry replays");
    // the same key and words without it are another request
    let mut bare = fix(&id, &cm);
    bare.as_object_mut().unwrap().remove("reverses");
    let (r, err) = a.call("apply", json!({"ops":[bare],"idempotency_key":"k-im-0003"}));
    assert!(
        err && r.to_string().contains("idempotency_key_reused"),
        "{r}"
    );
}

#[test]
fn a_comment_beside_another_op_and_a_planned_one_record_it_too() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let (id, cm) = said(&core, &a);
    a.ok(
        "apply",
        json!({"ops":[fix(&id, &cm),{"op":"tag","id":id,"tags":["pump"]}],"idempotency_key":"k-im-0003"}),
    );
    let plan = a.ok("plan", json!({"ops":[fix(&id, &cm)]}));
    a.ok(
        "apply",
        json!({"plan_id":plan["plan_id"],"idempotency_key":"k-im-0004"}),
    );
    assert_eq!(reversed(&core), [json!(cm), json!(cm)]);
}

#[test]
fn a_bad_reverses_is_refused_and_nothing_is_written() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let (id, cm) = said(&core, &a);
    let first: Value = core.store.read(|v, _| json!(v.journal.keys().next()));
    let rc = format!("rc-{first}");
    for (k, ops) in [
        json!([fix(&id, "FT-1")]),
        json!([fix(&id, "cm-999")]),
        json!([fix(&id, "cm-01")]),
        // one write has one receipt: two targets cannot both be kept
        json!([fix(&id, &cm), fix(&id, &rc)]),
    ]
    .into_iter()
    .enumerate()
    {
        let (r, err) = a.call(
            "apply",
            json!({"ops":ops,"idempotency_key":format!("k-im-bad-{k}")}),
        );
        assert!(err && r.to_string().contains("reverses"), "{r}");
    }
    assert_eq!(comments(&core).len(), 1);
    assert!(reversed(&core).is_empty());
}
