//! Date fields in find filters (FT-937). Through the MCP surface with the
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

/// FT-937: due, start and planned compare as instants, whatever offset they
/// were written with; a bare date is a whole home-zone day; an impossible
/// date is refused.
#[test]
fn date_fields_compare_as_instants() {
    let (c, _) = core();
    plan_apply(
        &c,
        json!([
            // 2026-12-19 18:00 in the home zone (Phoenix, -07:00)
            task("tokyo", json!({"due": "2026-12-20T10:00:00+09:00"})),
            task("day 20", json!({"due": "2026-12-20"})),
            task("day 19", json!({"due": "2026-12-19"})),
            task("no due", json!({})),
            task("start", json!({"start": "2026-12-18T02:00Z"})),
        ]),
        "k-ft937-0001",
    );
    let r = find(
        &c,
        json!({"filter": {"due": {"lte": "2026-12-19T23:59-07:00"}}}),
    );
    assert_eq!(ids(&r), ["FT-1", "FT-3"], "{r}");
    let r = find(&c, json!({"filter": {"due": {"lt": "2026-12-20"}}}));
    assert_eq!(ids(&r), ["FT-1", "FT-3"], "{r}");
    let r = find(&c, json!({"filter": {"due": {"gte": "2026-12-20"}}}));
    assert_eq!(ids(&r), ["FT-2"], "{r}");
    let r = find(&c, json!({"filter": {"due": "2026-12-19"}}));
    assert_eq!(ids(&r), ["FT-1", "FT-3"], "{r}");
    let r = find(
        &c,
        json!({"filter": {"due": {"exists": false}, "kind": "task"}}),
    );
    assert_eq!(ids(&r), ["FT-4", "FT-5"], "{r}");
    let r = find(&c, json!({"filter": {"due": {"in": ["2026-12-20", null]}}}));
    assert_eq!(ids(&r), ["FT-2", "FT-4", "FT-5"], "{r}");
    // 2026-12-18T02:00Z is the 17th at home
    let r = find(&c, json!({"filter": {"start": "2026-12-17"}}));
    assert_eq!(ids(&r), ["FT-5"], "{r}");
    // a text operator still reads the date as written
    let r = find(&c, json!({"filter": {"due": {"contains": "2026-12-20"}}}));
    assert_eq!(ids(&r), ["FT-1", "FT-2"], "{r}");
    for bad in ["2026-13-45", "2026-02-30", "2026-11-31", "soon"] {
        let r = query(&c, json!({"filter": {"due": {"lt": bad}}}));
        assert_eq!(r["error"]["code"], json!("invalid_argument"), "{bad}: {r}");
    }
}

/// FT-1586: a plan's `where` took any text as a date bound and compared it as
/// text, so `due lt "next week"` picked every dated item.
#[test]
fn a_where_refuses_a_date_bound_that_find_refuses() {
    let (c, _clock) = core();
    let p = ok(
        &c,
        "plan",
        json!({"ops":[{"op":"create","kind":"task",
            "fields":{"subject":"dated","due":"2026-12-10"}}]}),
    );
    ok(
        &c,
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-fd-where"}),
    );
    let r = c.call(
        "plan",
        json!({"ops":[{"op":"tag","where":{"filter":{"due":{"lt":"next week"}}},"tags":["x-fd"]}]})
            .as_object()
            .cloned(),
        &who(),
    );
    let sc = r.structured_content.clone().unwrap_or(Value::Null);
    assert_eq!(r.is_error, Some(true), "{sc}");
    assert!(sc.to_string().contains("/ops/0/where/filter/due"), "{sc}");
    // nor inside a for_each template
    let r = c.call(
        "plan",
        json!({"ops":[{"op":"for_each","values":["next week"],
            "template":{"op":"tag","where":{"filter":{"due":{"lt":"{value}"}}},"tags":["x-fd"]}}]})
        .as_object()
        .cloned(),
        &who(),
    );
    let sc = r.structured_content.clone().unwrap_or(Value::Null);
    assert_eq!(r.is_error, Some(true), "{sc}");
    assert!(
        sc.to_string().contains("/ops/0/template/where/filter/due"),
        "{sc}"
    );
    // a real date still selects
    ok(
        &c,
        "plan",
        json!({"ops":[{"op":"tag","where":{"filter":{"due":{"lt":"2026-12-25"}}},"tags":["x-fd"]}]}),
    );
}
