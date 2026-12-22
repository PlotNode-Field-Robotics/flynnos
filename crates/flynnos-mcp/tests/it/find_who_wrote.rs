//! find says who wrote an item: created_by, updated_by and prov filter and
//! show, and an empty touched says why (FT-1071). Through the MCP surface
//! with the default plugins. Synthetic data only.

use disc_store_file::MemStore;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_tron::{Principal, Tron, TronConfig};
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
fn who_wrote_it_filters_and_an_empty_touched_says_why() {
    let (c, clock) = core();
    plan_apply(&c, json!([task("agent made", json!({}))]), "k-ft1071-0001");
    let me = Principal::web_human("flynn", "portal:s-test-1");
    let ops = json!([task("owner made", json!({}))]);
    let p = c.tron.plan(&me, &ops, None).unwrap();
    c.tron.apply(&me, p.n, "k-ft1071-0002").unwrap();
    let r = find(
        &c,
        json!({"filter": {"created_by": "flynn"}, "fields": ["created_by", "prov"]}),
    );
    assert_eq!(ids(&r), ["FT-2"], "{r}");
    assert_eq!(r["rows"][0]["created_by"], "flynn", "{r}");
    let flynn_prov = r["rows"][0]["prov"].clone();
    assert!(flynn_prov.is_string(), "{r}");
    let r = find(&c, json!({"filter": {"prov": flynn_prov}}));
    assert_eq!(ids(&r), ["FT-2"], "{r}");
    let r = find(&c, json!({"filter": {"updated_by": "claude"}}));
    assert_eq!(ids(&r), ["FT-1"], "{r}");
    // two days on, a bare touched name looks at today only: it says so
    clock.advance(2 * 86_400_000);
    let r = find(&c, json!({"filter": {"touched": "flynn"}}));
    assert!(ids(&r).is_empty(), "{r}");
    assert!(r["touched_note"].as_str().unwrap().contains("since"), "{r}");
    let r = find(
        &c,
        json!({"filter": {"touched": {"by": "flynn", "since": "2026-12-01"}}}),
    );
    assert_eq!(ids(&r), ["FT-2"], "{r}");
    // another filter narrowed it: no note blaming the window
    let r = find(
        &c,
        json!({"filter": {"touched": "flynn", "status": "done"}}),
    );
    assert!(r.get("touched_note").is_none(), "{r}");
    // a name nobody writes under is named as unknown
    let r = find(&c, json!({"filter": {"touched": "flyn"}}));
    assert!(
        r["touched_note"]
            .as_str()
            .unwrap()
            .contains("no change by flyn"),
        "{r}"
    );
}
