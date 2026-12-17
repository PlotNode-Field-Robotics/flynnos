//! Absent and empty values in filters (FT-950, FT-943): an unset priority
//! is none; an empty list does not exist. Through the MCP surface with the
//! default plugins. Synthetic data only.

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

/// FT-950: priority none finds the tickets with no priority too.
#[test]
fn an_unset_priority_is_none() {
    let (c, _) = core();
    plan_apply(
        &c,
        json!([
            task("said none", json!({"priority": "none"})),
            task("never set", json!({})),
            task("high", json!({"priority": "high"})),
        ]),
        "k-ft950-0001",
    );
    let got = |f: Value| ids(&find(&c, json!({"filter": f, "kinds": ["task"]})));
    assert_eq!(got(json!({"priority": "none"})), ["FT-1", "FT-2"]);
    assert_eq!(
        got(json!({"priority": {"in": ["none", "low"]}})),
        ["FT-1", "FT-2"]
    );
    assert_eq!(got(json!({"priority": {"lt": "low"}})), ["FT-1", "FT-2"]);
    assert_eq!(got(json!({"priority": {"ne": "none"}})), ["FT-3"]);
    // null and exists still say whether it was set
    assert_eq!(got(json!({"priority": null})), ["FT-2"]);
    assert_eq!(got(json!({"priority": {"ne": null}})), ["FT-1", "FT-3"]);
    assert_eq!(got(json!({"priority": {"exists": false}})), ["FT-2"]);
    assert_eq!(got(json!({"priority": {"exists": true}})), ["FT-1", "FT-3"]);
}

/// FT-943: exists true on a list means a non-empty list.
#[test]
fn an_empty_list_does_not_exist() {
    use flynnos_items::query::op_holds;
    let t = json!(true);
    let f = json!(false);
    assert_eq!(op_holds("exists", Some(&json!([])), &t, None), Some(false));
    assert_eq!(op_holds("exists", Some(&json!([])), &f, None), Some(true));
    assert_eq!(
        op_holds("exists", Some(&json!(["a"])), &t, None),
        Some(true)
    );
    assert_eq!(op_holds("exists", Some(&json!("")), &t, None), Some(true));
    assert_eq!(op_holds("exists", None, &f, None), Some(true));
}
