//! Filter ids and codes in any case (FT-940): id and parent as get takes
//! them, category in any case. Through the MCP surface with the default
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

fn task(subject: &str, extra: Value) -> Value {
    let mut f = json!({"subject": subject, "status": "todo"});
    for (k, v) in extra.as_object().unwrap() {
        f[k] = v.clone();
    }
    json!({"op": "create", "kind": "task", "fields": f})
}

#[test]
fn ids_and_categories_filter_in_any_case() {
    let (c, _) = core();
    plan_apply(
        &c,
        json!([
            {"op": "create", "kind": "epic", "fields": {"subject": "parent", "status": "todo"}},
            task("one", json!({})),
            task("two", json!({})),
        ]),
        "k-ft940-0001",
    );
    plan_apply(
        &c,
        json!([{"op": "move", "id": "FT-2", "parent": "FT-1", "expected_version": "v:1"}]),
        "k-ft940-0002",
    );
    let got = |f: Value| ids(&find(&c, json!({"filter": f})));
    assert_eq!(got(json!({"id": "ft-2"})), ["FT-2"]);
    assert_eq!(got(json!({"id": " Ft-3 "})), ["FT-3"]);
    assert_eq!(
        got(json!({"id": {"in": ["ft-1", "fT-3"]}})),
        ["FT-1", "FT-3"]
    );
    assert_eq!(got(json!({"parent": "ft-1"})), ["FT-2"]);
    // contains is a part of an id, never rewritten as a whole one
    assert_eq!(
        got(json!({"id": {"contains": "t-"}})),
        ["FT-1", "FT-2", "FT-3"]
    );
    assert_eq!(
        got(json!({"category": "UNSORTED", "id": {"lte": "ft-2"}})),
        ["FT-1", "FT-2"]
    );
}
