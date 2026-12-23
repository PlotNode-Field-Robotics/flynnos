//! A stage done or deferred by its status counts as closed for find's
//! state (FT-904). Through the MCP surface with the default plugins.
//! Synthetic data only.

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

fn core() -> (Core<MemStore>, Arc<ManualClock>) {
    let zone = HomeZone::default();
    let plugins = flynnos_mcp::default_plugins(&zone).unwrap();
    let clock = Arc::new(ManualClock::new(T0));
    let tron = Tron::boot(
        MemStore::new(),
        plugins,
        TronConfig::default(),
        clock.clone(),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let c = Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: zone,
        },
    );
    (c, clock)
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

/// One query's result (it may hold `error`).
fn query(c: &Core<MemStore>, q: Value) -> Value {
    ok(c, "find", json!({"queries": [q]}))["results"][0].clone()
}

fn find(c: &Core<MemStore>, q: Value) -> Value {
    let one = query(c, q.clone());
    assert!(one.get("error").is_none(), "{q}: {one}");
    one
}

fn ids(r: &Value) -> Vec<String> {
    r["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["id"].as_str().unwrap().to_owned())
        .collect()
}

fn plan_apply(c: &Core<MemStore>, ops: Value, key: &str) -> Value {
    let p = ok(c, "plan", json!({"ops": ops}));
    ok(
        c,
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": key}),
    )
}

#[test]
fn done_stages_are_closed_for_state() {
    let (c, _) = core();
    plan_apply(
        &c,
        json!([{"op": "create", "kind": "project", "fields": {"name": "rover"}}]),
        "k-ft904-0001",
    );
    let st = |name: &str, status: &str| {
        json!({"op": "create", "kind": "stage", "parent": "PJ-1",
            "fields": {"name": name, "status": status}})
    };
    plan_apply(
        &c,
        json!([
            st("one", "done"),
            st("two", "in_progress"),
            st("three", "deferred"),
        ]),
        "k-ft904-0002",
    );
    let open = find(&c, json!({"kinds": ["stage"]}));
    assert_eq!(ids(&open), ["ST-2"], "{open}");
    let closed = find(&c, json!({"kinds": ["stage"], "state": "closed"}));
    assert_eq!(ids(&closed), ["ST-1", "ST-3"], "{closed}");
    let all = find(
        &c,
        json!({"kinds": ["stage"], "state": "any", "filter": {"closed": true}}),
    );
    assert_eq!(ids(&all), ["ST-1", "ST-3"], "{all}");
    // a decision query says what open means for it
    let d = find(&c, json!({"kinds": ["decision"]}));
    assert!(d["state_note"].as_str().is_some(), "{d}");
}

/// FT-1592: a step finished or dropped by the ticket it tracks is closed for
/// state, whatever its own done flag says; one whose ticket is open is not.
#[test]
fn a_step_finished_by_its_ticket_is_closed_for_state() {
    let (c, _) = core();
    let step = |text: &str, done: bool| {
        json!({"op": "create", "kind": "step", "parent": "$s",
            "as": format!("${text}"), "fields": {"text": text, "done": done}})
    };
    let task = |name: &str| {
        json!({"op": "create", "kind": "task", "as": format!("${name}"),
            "fields": {"subject": name}})
    };
    plan_apply(
        &c,
        json!([
            {"op": "create", "kind": "project", "as": "$p", "fields": {"name": "rover"}},
            {"op": "create", "kind": "stage", "as": "$s", "parent": "$p",
                "fields": {"name": "one"}},
            step("shipped", false),
            step("waiting", true),
            step("scrapped", false),
            task("a"),
            task("b"),
            task("z"),
            {"op": "track", "step": "$shipped", "item": "$a"},
            {"op": "track", "step": "$waiting", "item": "$b"},
            {"op": "track", "step": "$scrapped", "item": "$z"},
        ]),
        "k-ft1592-0001",
    );
    let v = |id: &str| ok(&c, "get", json!({"ids": [id]}))["items"][0]["v"].clone();
    plan_apply(
        &c,
        json!([
            {"op": "close", "id": "FT-1", "expected_version": v("FT-1"), "resolution": "done"},
            {"op": "close", "id": "FT-3", "expected_version": v("FT-3"), "resolution": "wont_do"},
        ]),
        "k-ft1592-0002",
    );
    let closed = find(&c, json!({"kinds": ["step"], "state": "closed"}));
    assert_eq!(ids(&closed), ["SP-1", "SP-3"], "{closed}");
    let open = find(&c, json!({"kinds": ["step"]}));
    assert_eq!(ids(&open), ["SP-2"], "{open}");
}
