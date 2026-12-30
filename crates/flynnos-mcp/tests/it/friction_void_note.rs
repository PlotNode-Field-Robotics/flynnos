//! FT-894: a plan voiding several items says the void note once, not on
//! every row. Synthetic data only.

use crate::common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn the_void_note_is_said_once() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let x = a.make_item("task", json!({"title":"one","status":"todo"}), "k-vn-0001");
    let y = a.make_item("task", json!({"title":"two","status":"todo"}), "k-vn-0002");
    let p = a.ok(
        "plan",
        json!({"ops":[
            {"op":"void","id":x,"expected_version":"v:1","reason":"test"},
            {"op":"void","id":y,"expected_version":"v:1","reason":"test"}
        ],"preview":"full"}),
    );
    let notes = p["preview"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| {
            r.get("note")
                .is_some_and(|n| n.as_str().is_some_and(|s| s.starts_with("hidden")))
        })
        .count();
    assert_eq!(notes, 1, "{p}");
}

/// FT-336: the words of a void may be sent as `note`, as a close's are, and
/// an unlink may name its source `from`, as a link does.
#[test]
fn void_takes_note_and_unlink_takes_from() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let x = a.make_item("task", json!({"title":"one","status":"todo"}), "k-vn-0011");
    let y = a.make_item("task", json!({"title":"two","status":"todo"}), "k-vn-0012");
    a.ok(
        "apply",
        json!({"ops":[{"op":"link","from":x,"type":"blocks","to":y}],"idempotency_key":"k-vn-0013"}),
    );
    let u = a.ok(
        "plan",
        json!({"ops":[{"op":"unlink","from":x,"type":"blocks","to":y}]}),
    );
    a.ok(
        "apply",
        json!({"plan_id":u["plan_id"],"idempotency_key":"k-vn-0015"}),
    );
    let got = a.ok("get", json!({"ids":[x],"view":"full"}));
    assert!(!got.to_string().contains("blocks"), "{got}");
    let (sc, err) = a.call(
        "plan",
        json!({"ops":[{"op":"void","id":y,"expected_version":"v:1","note":"a","reason":"b"}]}),
    );
    assert!(
        err && sc.to_string().contains("name the same thing"),
        "{sc}"
    );
    let (sc, err) = a.call(
        "plan",
        json!({"ops":[{"op":"for_each","values":[y.clone()],"template":{"op":"void","id":"{value}","expected_version":"v:1","note":"twin of {value}"}}]}),
    );
    assert!(err && sc.to_string().contains("takes no {i}"), "{sc}");
    let p = a.ok(
        "plan",
        json!({"ops":[{"op":"void","id":y,"expected_version":"v:1","note":"made twice"}]}),
    );
    a.ok(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"k-vn-0014"}),
    );
    let h = a.ok("history", json!({"id":y}));
    assert!(h.to_string().contains("made twice"), "{h}");
}
