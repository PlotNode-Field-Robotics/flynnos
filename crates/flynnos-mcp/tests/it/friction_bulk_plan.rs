//! Bulk writes cost fewer words: a short plan preview (FT-1655) and
//! for_each values that are objects (FT-1659). Synthetic data only.

use crate::common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::{Value, json};

fn get_fields(a: &RecordingDoor, id: &Value) -> Value {
    a.ok("get", json!({"ids":[id],"view":"full"}))["items"][0]["fields"].clone()
}

#[test]
fn a_brief_preview_keeps_only_what_names_each_op() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let ops = json!([
        {"op":"create","kind":"epic","as":"$e","fields":{"title":"an epic","status":"todo"}},
        {"op":"create","kind":"task","parent":"$e","as":"$t",
         "fields":{"title":"a child","status":"todo","description":"a body not to echo"}},
        {"op":"link","from":"$t","type":"relates","to":"$e"}
    ]);
    let p = a.ok("plan", json!({"ops":ops,"preview":"brief"}));
    let rows = p["preview"].as_array().expect("preview");
    assert_eq!(rows.len(), 3, "{p}");
    assert_eq!(rows[1]["kind"], "task", "{p}");
    assert_eq!(rows[1]["subject"], "a child", "{p}");
    assert!(rows[1].get("parent").is_some(), "{p}");
    for row in rows {
        for k in ["fields", "chars", "at", "i", "would_assign", "changes"] {
            assert!(row.get(k).is_none(), "{k} in {p}");
        }
    }
    assert!(!p["preview"].to_string().contains("not to echo"), "{p}");
    assert_eq!(rows[2]["type"], "relates", "{p}");
    assert!(p["counts"].is_object() && p["next_call"].is_object(), "{p}");

    // the default still echoes the fields
    let full = a.ok("plan", json!({"ops":ops}));
    assert_eq!(full["preview"][1]["fields"]["title"], "a child", "{full}");
}

#[test]
fn for_each_fills_several_fields_from_an_object() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let long = "word ".repeat(100);
    let p = a.ok(
        "plan",
        json!({"ops":[{"op":"for_each",
            "values":[{"subject":"first","body":long},{"subject":"second","body":"<b> {value}"}],
            "template":{"op":"create","kind":"task",
                "fields":{"title":"{i}: {value.subject}","status":"todo","description":"{value.body}"}}}]}),
    );
    let r = a.ok(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"k-bulk-0001"}),
    );
    let one = get_fields(&a, &r["mws"]["items"][0]["id"]);
    assert_eq!(one["title"], "1: first", "{one}");
    assert_eq!(one["description"], long.as_str(), "{one}");
    // one pass: braces inside a value are its own text
    let two = get_fields(&a, &r["mws"]["items"][1]["id"]);
    assert_eq!(two["description"], "<b> {value}", "{two}");
}

#[test]
fn a_note_of_a_for_each_close_takes_object_values() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let p = a.ok(
        "plan",
        json!({"ops":[{"op":"create","kind":"task","fields":{"title":"t","status":"todo"}}]}),
    );
    let r = a.ok(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"k-bulk-0002"}),
    );
    let id = r["mws"]["items"][0]["id"].clone();
    let v = a.ok("get", json!({"ids":[id]}))["items"][0]["v"].clone();
    let close = |note: &str| {
        json!({"ops":[{"op":"for_each","values":[{"id":id,"why":"shipped"}],
            "template":{"op":"close","id":"{value.id}","expected_version":v,"note":note}}]})
    };
    let (sc, err) = a.call("plan", close("{value.missing}"));
    assert!(err, "{sc}");
    assert!(sc.to_string().contains("no such key"), "{sc}");
    let p = a.ok("plan", close("done: {value.why}"));
    a.ok(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"k-bulk-0003"}),
    );
    let g = a.ok("get", json!({"ids":[id],"view":"work"}));
    assert_eq!(
        g["items"][0]["comments"]["last"]["body"], "done: shipped",
        "{g}"
    );
}

#[test]
fn object_values_loosen_no_limit() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let refused = |values: Value, title: &str, description: &str| {
        let (sc, err) = a.call(
            "plan",
            json!({"ops":[{"op":"for_each","values":values,
                "template":{"op":"create","kind":"task",
                    "fields":{"title":title,"status":"todo","description":description}}}]}),
        );
        assert!(err, "{sc}");
        sc.to_string()
    };
    let one = |k: &str, v: String| json!([{ k: v }]);
    // the field's own limit still holds
    let sc = refused(one("s", "x".repeat(201)), "{value.s}", "d");
    assert!(sc.contains("200"), "{sc}");
    let sc = refused(one("s", "x".repeat(9000)), "t", "{value.s}");
    assert!(sc.contains("larger than"), "{sc}");
    let sc = refused(one("s", "x".repeat(3000)), "t", &"{value.s}".repeat(3));
    assert!(sc.contains("use each key once"), "{sc}");
    let sc = refused(one("s", "x".into()), "{value.t}", "d");
    assert!(sc.contains("no such key"), "{sc}");
    let sc = refused(one("s", "x".into()), "{value}", "d");
    assert!(sc.contains("cannot take an object"), "{sc}");
    let sc = refused(one("s", "<sensitive>".into()), "{value.s}", "d");
    assert!(sc.contains("placeholder"), "{sc}");
    let many: Vec<Value> = (0..51).map(|n| json!({"s":format!("n{n}")})).collect();
    let sc = refused(json!(many), "{value.s}", "d");
    assert!(sc.contains("50"), "{sc}");
}

#[test]
fn without_objects_a_dotted_brace_stays_text() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let p = a.ok(
        "plan",
        json!({"ops":[{"op":"for_each","values":["a"],
            "template":{"op":"create","kind":"task",
                "fields":{"title":"{value} {value.key}","status":"todo"}}}]}),
    );
    assert_eq!(p["preview"][0]["fields"]["title"], "a {value.key}", "{p}");
}
