//! Friction batch B8 pins (FT-1245, FT-1164, FT-953).
//! Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn a_for_each_close_template_takes_a_note_as_a_plain_close_does() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let one = a.make_item("task", json!({"title":"one","status":"todo"}), "k-b8-0001");
    let two = a.make_item("task", json!({"title":"two","status":"todo"}), "k-b8-0002");
    let v1 = a.ok("get", json!({"ids":[one]}))["items"][0]["v"].clone();
    let v2 = a.ok("get", json!({"ids":[two]}))["items"][0]["v"].clone();
    assert_eq!(v1, v2, "both are fresh items");
    let p = a.ok(
        "plan",
        json!({"ops":[{"op":"for_each","values":[one, two],
            "template":{"op":"close","id":"{value}","expected_version":v1,"note":"closed {value} in PR 9"}}]}),
    );
    let r = a.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-b8-0003"}),
    );
    assert_eq!(r["data"]["comments"].as_array().unwrap().len(), 2, "{r}");
    let w = a.ok("get", json!({"ids":[one], "view":"work"}));
    assert_eq!(w["items"][0]["state"], "closed", "{w}");
    assert!(
        w["items"][0]["comments"]["last"]["body"]
            .as_str()
            .unwrap()
            .starts_with("closed "),
        "{w}"
    );
}

fn two(a: &RecordingDoor<'_>, k: &str) -> (String, String, serde_json::Value) {
    let one = a.make_item(
        "task",
        json!({"title":"one","status":"todo"}),
        &format!("{k}1"),
    );
    let two = a.make_item(
        "task",
        json!({"title":"two","status":"todo"}),
        &format!("{k}2"),
    );
    let v = a.ok("get", json!({"ids":[one]}))["items"][0]["v"].clone();
    (one, two, v)
}

/// FT-1245: a template reason is taken; with a reason on the for_each too it
/// is refused, not dropped; {prev} in a note is refused, not emptied.
#[test]
fn for_each_template_reason_and_prev() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let (one, two, v) = two(&a, "k-b8-01");
    let ops = |extra: serde_json::Value| {
        let mut o = json!({"op":"for_each","values":[one, two],
            "template":{"op":"close","id":"{value}","expected_version":v,"reason":"tidy"}});
        for (k, x) in extra.as_object().unwrap() {
            o[k] = x.clone();
        }
        json!({"ops":[o]})
    };
    a.ok("plan", ops(json!({})));
    let (sc, err) = a.call("plan", ops(json!({"reason":"also"})));
    assert!(err, "{sc}");
    assert!(sc.to_string().contains("/ops/0/template/reason"), "{sc}");
    let (sc, err) = a.call(
        "plan",
        json!({"ops":[{"op":"for_each","values":[one, two],
            "template":{"op":"close","id":"{value}","expected_version":v,"note":"after {prev}"}}]}),
    );
    assert!(err, "{sc}");
    assert!(sc.to_string().contains("/ops/0/template/note"), "{sc}");
}

/// FT-1245: update and reopen templates take a note as well.
#[test]
fn for_each_update_and_reopen_templates_take_a_note() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let (one, two, v) = two(&a, "k-b8-02");
    let p = a.ok(
        "plan",
        json!({"ops":[{"op":"for_each","values":[one, two],
            "template":{"op":"update","id":"{value}","expected_version":v,"set":{"status":"doing"},"note":"started {i}"}}]}),
    );
    let r = a.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-b8-0203"}),
    );
    assert_eq!(r["data"]["comments"].as_array().unwrap().len(), 2, "{r}");
    let v1 = a.ok("get", json!({"ids":[one]}))["items"][0]["v"].clone();
    let v2 = a.ok("get", json!({"ids":[two]}))["items"][0]["v"].clone();
    let p = a.ok(
        "plan",
        json!({"ops":[
            {"op":"close","id":one,"expected_version":v1},
            {"op":"close","id":two,"expected_version":v2}]}),
    );
    a.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-b8-0204"}),
    );
    let v1 = a.ok("get", json!({"ids":[one]}))["items"][0]["v"].clone();
    let v2 = a.ok("get", json!({"ids":[two]}))["items"][0]["v"].clone();
    assert_eq!(v1, v2, "closed together, same version");
    let p = a.ok(
        "plan",
        json!({"ops":[{"op":"for_each","values":[one, two],
            "template":{"op":"reopen","id":"{value}","expected_version":v1,"note":"back {value}"}}]}),
    );
    let r = a.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-b8-0205"}),
    );
    assert_eq!(r["data"]["comments"].as_array().unwrap().len(), 2, "{r}");
}

/// FT-953 item 5: a get over items of two kinds lists each kind's fields.
#[test]
fn an_unknown_field_on_a_mixed_get_lists_fields_per_kind() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let t = a.make_item("task", json!({"title":"t","status":"todo"}), "k-b8-0301");
    let e = a.make_item("epic", json!({"title":"e","status":"todo"}), "k-b8-0302");
    let g = a.ok("get", json!({"ids":[t, e],"fields":["zzz"]}));
    let w = g["warnings"].to_string();
    assert!(
        w.contains("fields of task:") && w.contains("fields of epic:"),
        "{g}"
    );
}
