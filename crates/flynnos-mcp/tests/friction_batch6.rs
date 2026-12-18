//! Get, history and void fixes (MCP friction batch 6) through the MCP
//! surface, on the test schema. Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::{Value, json};

/// Plan `ops`, then apply the plan under `key`; returns the plan.
fn plan_apply(d: &RecordingDoor<'_>, ops: Value, key: &str) -> Value {
    let p = d.ok("plan", json!({ "ops": ops }));
    d.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": key}),
    );
    p
}

fn v_of(d: &RecordingDoor<'_>, id: &str) -> String {
    d.ok("get", json!({"ids":[id]}))["items"][0]["v"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// An epic FT-1 with tasks FT-2 and FT-3 under it; FT-2 relates to FT-3.
fn seed(d: &RecordingDoor<'_>, key: &str) {
    plan_apply(
        d,
        json!([
            {"op":"create","kind":"epic","as":"$e","fields":{"title":"Shed"}},
            {"op":"create","kind":"task","as":"$a","parent":"$e","fields":{"title":"Roof","status":"todo","description":"d"}},
            {"op":"create","kind":"task","as":"$b","parent":"$e","fields":{"title":"Door","status":"todo","description":"d"}},
            {"op":"link","from":"$a","type":"relates","to":"$b"}
        ]),
        key,
    );
}

fn void(d: &RecordingDoor<'_>, id: &str, key: &str) {
    let v = v_of(d, id);
    plan_apply(d, json!([{"op":"void","id":id,"expected_version":v}]), key);
}

/// FT-559: void with unlink removes the item's links in the same write,
/// each recorded; without it the links stay and are listed as dangling.
#[test]
fn void_with_unlink_drops_the_links_in_the_same_write() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    seed(&a, "k-b6-0001");
    assert_eq!(a.ok("brief", json!({}))["dangling_total"], 0);
    let v = v_of(&a, "FT-3");
    let p = plan_apply(
        &a,
        json!([{"op":"void","id":"FT-3","expected_version":v,"unlink":true}]),
        "k-b6-0002",
    );
    let rows = p["preview"].as_array().unwrap();
    let void_row = rows.iter().find(|r| r["op"] == "void").unwrap();
    assert_eq!(void_row["unlinked"].as_array().unwrap().len(), 1, "{p}");
    assert_eq!(void_row["dangling"], json!([]), "{p}");
    assert!(rows.iter().any(|r| r["op"] == "unlink"), "{p}");
    // nothing left dangling, and the unlink is recorded in history
    assert_eq!(a.ok("brief", json!({}))["dangling_total"], 0);
    let h = a.ok("history", json!({"id":"FT-2"}));
    assert!(
        h["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["op"] == "unlink"),
        "{h}"
    );
    // a plain void keeps the links, and its row says how to drop them
    seed(&a, "k-b6-0003"); // FT-4 .. FT-6
    let v = v_of(&a, "FT-6");
    let p = plan_apply(
        &a,
        json!([{"op":"void","id":"FT-6","expected_version":v}]),
        "k-b6-0004",
    );
    let void_row = &p["preview"][0];
    assert_eq!(void_row["dangling"].as_array().unwrap().len(), 1, "{p}");
    assert!(void_row["note"].as_str().unwrap().contains("unlink:true"));
    assert_eq!(a.ok("brief", json!({}))["dangling_total"], 1);
    // a bad unlink value is refused
    let (r, err) = a.call(
        "plan",
        json!({"ops":[{"op":"void","id":"FT-5","expected_version":"v:1","unlink":"yes"}]}),
    );
    assert!(err, "{r}");
}

/// FT-580: comments are history entries: in full for one item and for
/// `ids`, cut short in the feed.
#[test]
fn history_shows_every_comment() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    seed(&a, "k-b6-0101");
    for i in 0..3 {
        a.ok(
            "comment",
            json!({"id":"FT-2","body":format!("note {i}"),"idempotency_key":format!("k-b6-01c{i}")}),
        );
    }
    let long = "x".repeat(400);
    a.ok(
        "comment",
        json!({"id":"FT-2","body":long,"idempotency_key":"k-b6-0103"}),
    );
    let h = a.ok("history", json!({"id":"FT-2","limit":50}));
    let comments: Vec<&Value> = h["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["op"] == "comment")
        .collect();
    assert_eq!(comments.len(), 4, "{h}");
    assert_eq!(comments[0]["body"].as_str().unwrap().len(), 400);
    assert!(comments.iter().any(|c| c["body"] == "note 0"), "{h}");
    let h = a.ok("history", json!({"ids":["FT-2"],"limit":50}));
    let n = h["items"][0]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["op"] == "comment")
        .count();
    assert_eq!(n, 4, "{h}");
    // the feed carries them too, a long one cut
    let h = a.ok("history", json!({"since":"m:1","limit":100}));
    let feed: Vec<&Value> = h["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["op"] == "comment")
        .collect();
    assert_eq!(feed.len(), 4, "{h}");
    let cut = feed.iter().find(|c| c["body_cut"] == true).unwrap();
    assert_eq!(cut["body"].as_str().unwrap().len(), 300);
}

/// FT-606: `@devices` on a box with no device hub is an empty list that
/// says why, not not_found.
#[test]
fn devices_without_a_hub_is_an_empty_list() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let g = a.ok("get", json!({"ids":["@devices"]}));
    let f = &g["items"][0]["fields"];
    assert_eq!(f["count"], 0, "{g}");
    assert_eq!(f["devices"], json!([]), "{g}");
    assert_eq!(f["configured"], false, "{g}");
    assert!(f["why"].as_str().unwrap().contains("[[device]]"), "{g}");
    assert!(g.get("not_found").is_none(), "{g}");
}

/// FT-631: a voided item is named as voided, with its receipt, and the
/// next step is its history, not a search by title.
#[test]
fn get_of_a_voided_item_says_it_was_voided() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    seed(&a, "k-b6-0301");
    void(&a, "FT-3", "k-b6-0302");
    let (r, err) = a.call("get", json!({"ids":["FT-3"]}));
    assert!(err, "{r}");
    assert_eq!(r["error"]["code"], "not_found", "{r}");
    assert!(
        r["error"]["message"]
            .as_str()
            .unwrap()
            .starts_with("FT-3 was voided"),
        "{r}"
    );
    assert_eq!(r["error"]["voided"][0]["id"], "FT-3", "{r}");
    assert!(
        r["error"]["voided"][0]["receipt"]
            .as_str()
            .unwrap()
            .starts_with("rc-"),
        "{r}"
    );
    assert_eq!(r["error"]["legal_next"][0]["tool"], "history", "{r}");
    assert_eq!(
        r["error"]["legal_next"][0]["arguments"],
        json!({"id":"FT-3"})
    );
    // beside a live item it is listed apart from ids that never were
    let g = a.ok("get", json!({"ids":["FT-2","FT-3","FT-99"]}));
    assert_eq!(g["items"][0]["id"], "FT-2");
    assert_eq!(g["voided"][0]["id"], "FT-3", "{g}");
    assert_eq!(g["not_found"], json!(["FT-99 (no such item)"]), "{g}");
}

/// FT-579: spaces and a lower-case prefix are read as the id; one id that
/// is not understood is listed, and the rest are answered.
#[test]
fn one_bad_id_does_not_refuse_the_batch() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    seed(&a, "k-b6-0401");
    let g = a.ok("get", json!({"ids":["ft-1"," FT-2 ","FT-#"]}));
    let ids: Vec<&str> = g["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["FT-1", "FT-2"], "{g}");
    assert_eq!(g["invalid_ids"][0]["id"], "FT-#", "{g}");
    assert_eq!(g["invalid_ids"][0]["argument"], "/ids/2", "{g}");
    // nothing understood at all is still refused
    let (r, err) = a.call("get", json!({"ids":["FT-#"]}));
    assert!(err, "{r}");
    assert_eq!(r["error"]["code"], "invalid_argument", "{r}");
}

/// FT-632: history with ids reads a voided item as history with id does.
#[test]
fn history_ids_reads_a_voided_item() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    seed(&a, "k-b6-0501");
    void(&a, "FT-3", "k-b6-0502");
    let one = a.ok("history", json!({"id":"FT-3"}));
    let many = a.ok("history", json!({"ids":["FT-3","FT-99"]}));
    let it = &many["items"][0];
    assert_eq!(it["id"], "FT-3", "{many}");
    assert_eq!(it["voided"], true, "{many}");
    assert_eq!(it["total"], one["total"], "{many} {one}");
    assert_eq!(it["entries"][0]["op"], "void", "{many}");
    assert_eq!(many["not_found"], json!(["FT-99 (no such item)"]));
}

/// FT-642: a voided child never holds back a kind change of its parent.
#[test]
fn a_voided_child_does_not_block_a_kind_change() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    seed(&a, "k-b6-0601");
    let v = v_of(&a, "FT-1");
    // with live task children an epic cannot become a task
    let (r, err) = a.call(
        "plan",
        json!({"ops":[{"op":"update","id":"FT-1","expected_version":v,"set":{"kind":"task"}}]}),
    );
    assert!(err, "{r}");
    assert!(r.to_string().contains("cannot sit under a task"), "{r}");
    void(&a, "FT-2", "k-b6-0602");
    void(&a, "FT-3", "k-b6-0603");
    let v = v_of(&a, "FT-1");
    a.ok(
        "plan",
        json!({"ops":[{"op":"update","id":"FT-1","expected_version":v,"set":{"kind":"task","status":"todo"}}]}),
    );
}
