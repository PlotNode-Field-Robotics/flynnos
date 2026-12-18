//! FT-1129 (Bosun): a release says how the holder leaves the work.
//! Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::{Value, json};

fn claimed(a: &RecordingDoor, n: u32) -> (Value, Value) {
    let id = a.make_item(
        "task",
        json!({"title":"alpha","status":"todo","priority":2}),
        &format!("k-rd-make-{n}"),
    );
    let c = a.ok(
        "claim",
        json!({"ids":[id],"ttl_s":60,"idempotency_key":format!("k-rd-claim-{n}")}),
    );
    (json!(id), c)
}

#[test]
fn a_disposition_is_written_in_front_of_the_reason() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let (id, c) = claimed(&a, 1);
    let rel = |extra: Value, k: &str| {
        let mut args =
            json!({"claim":c["data"]["claim"],"token":c["data"]["token"],"idempotency_key":k});
        for (key, v) in extra.as_object().unwrap() {
            args[key] = v.clone();
        }
        a.call("release", args)
    };
    // not one of the four
    let (sc, err) = rel(json!({"disposition":"parked"}), "k-rd-0001");
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "invalid_argument", "{sc}");
    // waiting needs a wake note
    let (sc, err) = rel(
        json!({"disposition":"waiting","reason":"CI is slow"}),
        "k-rd-0002",
    );
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "invalid_argument", "{sc}");
    // blocked and yielded need a reason; waiting needs one too
    for (d, k) in [
        ("blocked", "k-rd-0003"),
        ("yielded", "k-rd-0004"),
        ("waiting", "k-rd-0005"),
    ] {
        let (sc, err) = rel(json!({"disposition":d}), k);
        assert!(err, "{d}: {sc}");
    }
    // nothing was released by any refusal
    let h = a.ok("history", json!({"id":id}));
    assert_eq!(h["entries"][0]["op"], "claim", "{h}");
    // a wake note passes and shows in the history
    let r = "WAKE: PR 7 green -> merge it";
    let (sc, err) = rel(json!({"disposition":"waiting","reason":r}), "k-rd-0006");
    assert!(!err, "{sc}");
    let h = a.ok("history", json!({"id":id}));
    assert_eq!(h["entries"][0]["op"], "release", "{h}");
    assert_eq!(
        h["entries"][0]["reasons"],
        json!([format!("[waiting] {r}")]),
        "{h}"
    );
}

#[test]
fn done_needs_no_reason_and_an_old_release_still_works() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let (id, c) = claimed(&a, 2);
    a.ok(
        "release",
        json!({"claim":c["data"]["claim"],"token":c["data"]["token"],"disposition":"done","idempotency_key":"k-rd-0010"}),
    );
    let h = a.ok("history", json!({"id":id}));
    assert_eq!(h["entries"][0]["reasons"], json!(["[done]"]), "{h}");
    // no disposition at all: as before
    let (id, c) = claimed(&a, 3);
    a.ok(
        "release",
        json!({"claim":c["data"]["claim"],"token":c["data"]["token"],"reason":"done","idempotency_key":"k-rd-0011"}),
    );
    let h = a.ok("history", json!({"id":id}));
    assert_eq!(h["entries"][0]["reasons"], json!(["done"]), "{h}");
}
