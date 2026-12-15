//! Plan error hints (MCP friction batch 8: FT-586, FT-589, FT-621, FT-639,
//! FT-613, FT-615, FT-701) through the MCP surface, on the test schema.
//! Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::{Value, json};

fn setup() -> (flynnos_mcp::Core<disc_store_file::MemStore>, ()) {
    (core_of(rich_schema()), ())
}

fn item(d: &RecordingDoor<'_>, key: &str) -> (String, String) {
    let id = d.make_item("task", json!({"title":"alpha","status":"todo"}), key);
    let v = d.ok("get", json!({"ids":[id]}))["items"][0]["v"]
        .as_str()
        .unwrap()
        .to_owned();
    (id, v)
}

fn refused(d: &RecordingDoor<'_>, ops: Value) -> Value {
    let (sc, err) = d.call("plan", json!({"ops": ops}));
    assert!(err, "{sc}");
    sc
}

fn tools_of(sc: &Value) -> Vec<String> {
    sc["error"]["legal_next"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["tool"].as_str().unwrap_or("").to_owned())
        .collect()
}

/// FT-613: an unknown receipt gets a history hint; a missing id is named by
/// the problem, never a made-up example id.
#[test]
fn not_found_hints_name_what_is_missing() {
    let (core, ()) = setup();
    let a = RecordingDoor::new(&core, agent("a"));
    let (id, v) = item(&a, "k-ph-0001");
    let sc = refused(&a, json!([{"op":"undo","receipt":"rc-99999"}]));
    assert_eq!(sc["error"]["code"], "not_found", "{sc}");
    assert_eq!(tools_of(&sc), ["history"], "{sc}");
    assert!(!sc.to_string().contains("FT-12\""), "{sc}");
    // a link to an id that does not exist names that id
    let sc = refused(
        &a,
        json!([{"op":"link","from":id,"type":"relates","to":"FT-99999"}]),
    );
    let next = sc["error"]["legal_next"].as_array().unwrap();
    let get: Vec<&Value> = next.iter().filter(|n| n["tool"] == "get").collect();
    assert!(
        get.iter().all(|n| n["args"]["ids"] == json!(["FT-99999"])),
        "{sc}"
    );
    // and so does a move under a missing parent (not the item being moved)
    let sc = refused(
        &a,
        json!([{"op":"move","id":id,"expected_version":v,"parent":"FT-99999"}]),
    );
    let next = sc["error"]["legal_next"].as_array().unwrap();
    assert!(
        next.iter()
            .filter(|n| n["tool"] == "get")
            .all(|n| n["args"]["ids"] == json!(["FT-99999"])),
        "{sc}"
    );
}

/// FT-589: update with `fields` says to use `set`.
#[test]
fn update_with_fields_says_use_set() {
    let (core, ()) = setup();
    let a = RecordingDoor::new(&core, agent("a"));
    let (id, v) = item(&a, "k-ph-0002");
    let sc = refused(
        &a,
        json!([{"op":"update","id":id,"expected_version":v,"fields":{"priority":2}}]),
    );
    let fix = sc["error"]["problems"][0]["fix"].as_str().unwrap();
    assert!(fix.contains("on update use set"), "{fix}");
    let sc = refused(
        &a,
        json!([{"op":"create","kind":"task","set":{"title":"x"}}]),
    );
    let fix = sc["error"]["problems"][0]["fix"].as_str().unwrap();
    assert!(fix.contains("on create use fields"), "{fix}");
}

/// FT-621: a missing expected_version says the item's current v and offers
/// the plan again with it filled in; the guard still holds.
#[test]
fn version_required_says_the_current_version() {
    let (core, ()) = setup();
    let a = RecordingDoor::new(&core, agent("a"));
    let (id, v) = item(&a, "k-ph-0003");
    let sc = refused(
        &a,
        json!([{"op":"update","id":id,"set":{"status":"doing"}}]),
    );
    assert_eq!(sc["error"]["code"], "version_required", "{sc}");
    let p = &sc["error"]["problems"][0];
    assert_eq!(p["have"], json!(v), "{sc}");
    assert_eq!(p["current_state"]["id"], json!(id), "{sc}");
    let next = &sc["error"]["legal_next"][0];
    assert_eq!(next["tool"], "plan");
    assert_eq!(next["args"]["ops"][0]["expected_version"], json!(v));
    // sending the plan again is a normal plan
    a.ok("plan", json!({"ops": next["args"]["ops"]}));
}

/// FT-615: a `where` that picks too many items is counted with its own filter.
#[test]
fn too_many_counts_with_the_where() {
    let (core, ()) = setup();
    let a = RecordingDoor::new(&core, agent("a"));
    for n in 0..3 {
        let ops: Vec<Value> = (0..100)
            .map(|i| json!({"op":"capture","title":format!("c{n}-{i}")}))
            .collect();
        a.ok(
            "apply",
            json!({"ops":ops,"idempotency_key":format!("k-ph-010{n}")}),
        );
    }
    let sc = refused(
        &a,
        json!([{"op":"tag","where":{"state":"any"},"all":true,"tags":["x-qa"]}]),
    );
    assert_eq!(sc["error"]["code"], "too_many", "{sc}");
    let q = &sc["error"]["legal_next"][0]["args"]["queries"][0];
    assert_eq!(q["state"], "any", "{sc}");
    assert_eq!(q["count_only"], true, "{sc}");
}

/// FT-639 and FT-701: a bare web address is a link; a refused link names the
/// handle and says what fits.
#[test]
fn links_take_bare_urls_and_name_handles() {
    let (core, ()) = setup();
    let a = RecordingDoor::new(&core, agent("a"));
    let (id, _) = item(&a, "k-ph-0004");
    let p = a.ok(
        "plan",
        json!({"ops":[
            {"op":"link","from":id,"to":"https://example.com/doc","type":"references"},
            {"op":"link","from":id,"to":"https://github.com/example/repo/pull/7","type":"references"}
        ]}),
    );
    let s = p.to_string();
    assert!(s.contains("url:https://example.com/doc"), "{s}");
    assert!(s.contains("gh:example/repo#7"), "{s}");
    // a link to a new item named by its handle: the refusal says the handle
    let sc = refused(
        &a,
        json!([
            {"op":"create","kind":"task","as":"$a","fields":{"title":"b","status":"todo"}},
            {"op":"link","from":id,"to":"$a","type":"about"}
        ]),
    );
    let p = &sc["error"]["problems"][0];
    let m = p["message"].as_str().unwrap();
    assert!(m.contains("$a") && !m.contains("1000000000"), "{m}");
    assert!(p["fix"].as_str().unwrap().contains("types that fit"), "{p}");
}
