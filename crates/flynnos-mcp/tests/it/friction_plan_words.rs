//! What plan, find and `@kinds` take and say (FT-1642, FT-1645, FT-1646,
//! FT-1647, FT-1652, FT-1653). Through the MCP surface with the default
//! plugins. Synthetic data only.

use disc_store_file::MemStore;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_tron::{Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

/// 2026-12-05, mid-morning or later in any US zone.
const T0: i64 = 1_796_472_000_000;

fn core() -> Core<MemStore> {
    let zone = HomeZone::default();
    let plugins = flynnos_mcp::default_plugins(&zone).unwrap();
    let tron = Tron::boot(
        MemStore::new(),
        plugins,
        TronConfig::default(),
        Arc::new(ManualClock::new(T0)),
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

fn who() -> Ident {
    Ident {
        actor: Some(Actor {
            agent: "claude".into(),
            session: "s1".into(),
        }),
        door: flynnos_sextant::Door::Local,
        scopes: None,
    }
}

fn ok(c: &Core<MemStore>, name: &str, args: Value) -> Value {
    let r = c.call(name, args.as_object().cloned(), &who());
    let sc = r.structured_content.clone().unwrap_or(Value::Null);
    assert!(!r.is_error.unwrap_or(false), "{name} {args} failed: {sc}");
    sc
}

/// One query's result.
fn query(c: &Core<MemStore>, q: Value) -> Value {
    ok(c, "find", json!({"queries": [q]}))["results"][0].clone()
}

/// Plan then apply; the applied answer and its text.
fn write(c: &Core<MemStore>, ops: Value, key: &str) -> (Value, String) {
    let p = ok(c, "plan", json!({"ops": ops}));
    let args = json!({"plan_id": p["plan_id"], "idempotency_key": key});
    let r = c.call("apply", args.as_object().cloned(), &who());
    let sc = r.structured_content.clone().unwrap_or(Value::Null);
    assert!(!r.is_error.unwrap_or(false), "apply failed: {sc}");
    let text = r.content[0].as_text().map(|t| t.text.clone());
    (sc, text.unwrap_or_default())
}

fn task(c: &Core<MemStore>, subject: &str, key: &str) {
    write(
        c,
        json!([{"op": "create", "kind": "task", "subject": subject}]),
        key,
    );
}

/// FT-1642: `medium` is taken as `normal`, and the preview says so.
#[test]
fn medium_is_normal_and_the_preview_says_so() {
    let c = core();
    let p = ok(
        &c,
        "plan",
        json!({"ops": [{"op": "create", "kind": "bug", "subject": "gauge reads zero",
            "severity": "medium", "fields": {"priority": "Medium"}}]}),
    );
    let mapped = p["preview"][0]["mapped"].to_string();
    assert!(mapped.contains("severity medium → normal"), "{p}");
    assert!(mapped.contains("priority medium → normal"), "{p}");
    ok(
        &c,
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-words-0101"}),
    );
    let g = ok(&c, "get", json!({"ids": ["FT-1"], "view": "full"}));
    let f = &g["items"][0]["fields"];
    assert_eq!(f["severity"], "normal", "{g}");
    assert_eq!(f["priority"], "normal", "{g}");
}

/// FT-1642: a word a for_each fills in is mapped like one sent as it is.
#[test]
fn medium_from_a_for_each_value_is_normal() {
    let c = core();
    let p = ok(
        &c,
        "plan",
        json!({"ops": [{"op": "for_each", "values": ["medium"], "template":
            {"op": "create", "kind": "bug", "subject": "fan stalls", "severity": "{value}"}}]}),
    );
    let mapped = p["preview"][0]["mapped"].to_string();
    assert!(mapped.contains("severity medium → normal"), "{p}");
    ok(
        &c,
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-words-0151"}),
    );
    let g = ok(&c, "get", json!({"ids": ["FT-1"], "view": "full"}));
    assert_eq!(g["items"][0]["fields"]["severity"], "normal", "{g}");
}

/// FT-1642: an update's `set` says the mapping in its preview row.
#[test]
fn an_update_of_medium_says_it_was_mapped() {
    let c = core();
    task(&c, "older work", "k-words-0161");
    let g = ok(&c, "get", json!({"ids": ["FT-1"]}));
    let p = ok(
        &c,
        "plan",
        json!({"ops": [{"op": "update", "id": "FT-1",
            "expected_version": g["items"][0]["v"], "set": {"priority": "medium"}}]}),
    );
    let mapped = p["preview"][0]["mapped"].to_string();
    assert!(mapped.contains("priority medium → normal"), "{p}");
}

/// FT-1645: the syntax guide shows the create handle, and what it shows
/// plans as written.
#[test]
fn the_guide_shows_the_create_handle_and_it_plans() {
    let guide = flynnos_mcp::wake::SYNTAX_GUIDE;
    for shown in [r#""as":"$e""#, r#""parent":"$e""#, r#""from":"$t""#] {
        assert!(guide.contains(shown), "{shown} is not in the guide");
    }
    let c = core();
    task(&c, "older work", "k-words-0201");
    write(
        &c,
        json!([
            {"op": "create", "kind": "epic", "as": "$e", "subject": "outer"},
            {"op": "create", "kind": "task", "parent": "$e", "as": "$t", "subject": "inner"},
            {"op": "link", "from": "$t", "type": "relates", "to": "FT-1"}
        ]),
        "k-words-0202",
    );
}

/// FT-1646: `@kinds` says each field's type, limits and values.
#[test]
fn kinds_says_types_limits_and_values() {
    let c = core();
    let g = ok(&c, "get", json!({"ids": ["@kinds"]}));
    let f = &g["items"][0]["fields"];
    let types = &f["field_types"];
    assert_eq!(types["severity"], "low|normal|high|critical", "{types}");
    assert_eq!(types["priority"], "none|low|normal|high|urgent", "{types}");
    assert_eq!(types["subject"], "text<=80", "{types}");
    assert_eq!(
        types["acceptance"],
        "list<=30 of {text<=200,done:bool,check?:merged|live|ci_green:<n>|kora_quiet:<kind>:<days>,due?:date,how?:said|ran|seen|confirmed,ref?:text<=200}",
        "{types}"
    );
}

/// FT-1647: with several problems `legal_next` names every path.
#[test]
fn legal_next_names_every_refused_path() {
    let c = core();
    let args = json!({"ops": [
        {"op": "create", "kind": "task", "subject": "x".repeat(81)},
        {"op": "create", "kind": "bug", "subject": "ok", "severity": "nonsense"}
    ]});
    let r = c.call("plan", args.as_object().cloned(), &who());
    let sc = r.structured_content.clone().unwrap();
    let why = sc["error"]["legal_next"][0]["why"].as_str().unwrap();
    assert!(why.contains("Fix all 2"), "{sc}");
    for p in sc["error"]["problems"].as_array().unwrap() {
        let path = p["path"].as_str().unwrap();
        assert!(why.contains(path), "{path} is not named: {why}");
    }
}

/// FT-1652: `tag` filters as `tags`, in find and in a plan's where.
#[test]
fn tag_filters_as_tags() {
    let c = core();
    write(
        &c,
        json!([
            {"op": "create", "kind": "task", "subject": "tagged", "tags": ["solar"]},
            {"op": "create", "kind": "task", "subject": "untagged"}
        ]),
        "k-words-0501",
    );
    let r = query(&c, json!({"filter": {"tag": "solar"}}));
    assert_eq!(r["counts"]["total"], json!(1), "{r}");
    let p = ok(
        &c,
        "plan",
        json!({"ops": [{"op": "close", "where": {"filter": {"tag": "solar"}}}]}),
    );
    let rows = p["preview"].as_array().unwrap();
    let bulk = rows.iter().find(|r| r["op"] == "bulk").unwrap();
    assert_eq!(bulk["count"], 1, "{p}");
    assert_eq!(bulk["targets"], json!({"FT-1": "v:1"}), "{p}");
}

/// FT-1653: a two-way link, stored lower id first, is answered as sent.
#[test]
fn a_link_is_answered_in_the_order_sent() {
    let c = core();
    task(&c, "first", "k-words-0601");
    task(&c, "second", "k-words-0602");
    let (_, text) = write(
        &c,
        json!([{"op": "link", "from": "FT-2", "type": "relates", "to": "FT-1"}]),
        "k-words-0603",
    );
    assert!(text.contains("linked FT-2 -> FT-1 (LK-"), "{text}");
    assert!(text.contains(") as relates"), "{text}");
}
