//! Bulk writes cost fewer words: a short plan preview (FT-1655) and
//! for_each values that are objects (FT-1659). Synthetic data only.

use crate::common::{RecordingDoor, agent, core_of, rich_schema};
use disc_store_file::MemStore;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core};
use flynnos_platform::HomeZone;
use flynnos_tron::{Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

fn ticket_core() -> Core<MemStore> {
    let zone = HomeZone::default();
    let z = zone.clone();
    let plugins = flynnos_tickets::default_plugins(Arc::new(move |ms| z.date(ms))).unwrap();
    let tron = Tron::boot(
        MemStore::new(),
        plugins,
        TronConfig::default(),
        Arc::new(ManualClock::new(1_796_472_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: zone,
        },
    )
}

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

/// Apply a plan and give back the ids it wrote, in order.
fn write(a: &RecordingDoor, key: &str, ops: Value) -> Vec<Value> {
    let p = a.ok("plan", json!({ "ops": ops }));
    let r = a.ok(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":key}),
    );
    let items = r["mws"]["items"].as_array().expect("items");
    items.iter().map(|i| i["id"].clone()).collect()
}

fn brief_rows(a: &RecordingDoor, ops: Value) -> Vec<Value> {
    let p = a.ok("plan", json!({"ops":ops,"preview":"brief"}));
    p["preview"].as_array().expect("preview").clone()
}

fn rows_of<'a>(rows: &'a [Value], op: &str) -> Vec<&'a Value> {
    rows.iter().filter(|r| r["op"] == op).collect()
}

#[test]
fn a_brief_where_move_says_from_to_and_what_it_carries() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let ids = write(
        &a,
        "k-bulk-0010",
        json!([
            {"op":"create","kind":"epic","as":"$a","fields":{"title":"old home","status":"todo"}},
            {"op":"create","kind":"epic","fields":{"title":"new home","status":"todo"}},
            {"op":"create","kind":"task","parent":"$a","fields":{"title":"one","status":"todo"}},
            {"op":"create","kind":"task","parent":"$a","fields":{"title":"two","status":"todo"}}
        ]),
    );
    let rows = brief_rows(
        &a,
        json!([{"op":"move","where":{"filter":{"parent":ids[0]}},"parent":ids[1]}]),
    );
    let moves = rows_of(&rows, "move");
    assert_eq!(moves.len(), 2, "{rows:?}");
    for m in moves {
        assert_eq!(m["from_parent"], ids[0], "{m}");
        assert_eq!(m["to_parent"], ids[1], "{m}");
        assert!(m.get("carries_descendants").is_some(), "{m}");
    }
}

#[test]
fn a_brief_ask_and_a_question_close_name_every_changed_ticket() {
    let core = ticket_core();
    let a = RecordingDoor::new(&core, agent("a"));
    let task =
        |t: &str| json!({"op":"create","kind":"task","fields":{"subject":t,"status":"todo"}});
    let ids = write(&a, "k-bulk-0011", json!([task("one"), task("two")]));
    let ask = json!([{"op":"ask","fields":{"subject":"which way?"},"on":[ids[0],ids[1]]}]);
    let rows = brief_rows(&a, ask.clone());
    let waiting = rows_of(&rows, "ask")[0]["waiting"].clone();
    for (n, id) in ids.iter().enumerate() {
        assert_eq!(waiting[n]["id"], *id, "{rows:?}");
        assert!(waiting[n]["status"]["to"].is_string(), "{rows:?}");
        assert!(waiting[n].get("text").is_none(), "{rows:?}");
    }
    write(&a, "k-bulk-0012", ask);
    let found = a.ok("find", json!({"queries":[{"kinds":["question"]}]}));
    let q = found["results"][0]["rows"][0]["id"].clone();
    let v = found["results"][0]["rows"][0]["v"].clone();
    let rows = brief_rows(
        &a,
        json!([{"op":"close","id":q,"expected_version":v,"resolution":"wont_do",
                "reason":"no longer needed"}]),
    );
    let close = rows_of(&rows, "close")[0];
    assert_eq!(close["resolution"], "wont_do", "{close}");
    let knock = close["knock_ons"].to_string();
    for id in &ids {
        assert!(knock.contains(id.as_str().unwrap()), "{close}");
    }
}

#[test]
fn a_brief_update_and_tag_say_which_fields_and_tags() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let ids = write(
        &a,
        "k-bulk-0013",
        json!([{"op":"create","kind":"task","fields":{"title":"t","status":"todo"}}]),
    );
    let v = a.ok("get", json!({"ids":[ids[0]]}))["items"][0]["v"].clone();
    let rows = brief_rows(
        &a,
        json!([
            {"op":"update","id":ids[0],"expected_version":v,
             "set":{"status":"doing","description":"words not to echo"}},
            {"op":"tag","id":ids[0],"tags":["shed"]}
        ]),
    );
    let changed = rows[0]["changed"].to_string();
    assert!(
        changed.contains("status") && changed.contains("description"),
        "{rows:?}"
    );
    assert!(!format!("{rows:?}").contains("not to echo"), "{rows:?}");
    assert_eq!(rows[1]["add"], json!(["shed"]), "{rows:?}");
}

#[test]
fn an_object_key_the_template_never_uses_is_refused() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let (sc, err) = a.call(
        "plan",
        json!({"ops":[{"op":"for_each","values":[{"s":"x","bdy":"lost"}],
            "template":{"op":"create","kind":"task",
                "fields":{"title":"{value.s}","status":"todo"}}}]}),
    );
    assert!(err, "{sc}");
    assert!(sc.to_string().contains("never uses {value.bdy}"), "{sc}");
}

#[test]
fn a_key_only_a_split_off_note_could_use_is_still_checked() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let ids = write(
        &a,
        "k-bulk-0014",
        json!([{"op":"create","kind":"task","fields":{"title":"t","status":"todo"}}]),
    );
    let v = a.ok("get", json!({"ids":[ids[0]]}))["items"][0]["v"].clone();
    let (sc, err) = a.call(
        "plan",
        json!({"ops":[{"op":"for_each","values":[{"id":ids[0],"why":"a","wyh":"b"}],
            "template":{"op":"close","id":"{value.id}","expected_version":v,"note":"{value.why}"}}]}),
    );
    assert!(err, "{sc}");
    assert!(sc.to_string().contains("never uses {value.wyh}"), "{sc}");
}
