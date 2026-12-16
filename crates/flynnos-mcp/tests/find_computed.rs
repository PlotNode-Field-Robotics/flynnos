//! Filters on computed fields are checked like stored ones (FT-984): an
//! unknown lane or group, or a value of the wrong type for ready, overdue,
//! due_soon or urgency, is refused instead of matching nothing. Through the
//! MCP surface with the default plugins. Synthetic data only.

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

fn plan_apply(c: &Core<MemStore>, ops: Value, key: &str) -> Value {
    let p = ok(c, "plan", json!({"ops": ops}));
    ok(
        c,
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": key}),
    )
}

#[test]
fn computed_filters_refuse_values_they_cannot_have() {
    let (c, _) = core();
    plan_apply(
        &c,
        json!([{"op": "create", "kind": "task", "fields": {"subject": "an idea", "status": "backlog"}}]),
        "k-ft984-0001",
    );
    for f in [
        json!({"lane": "needs_triage"}),
        json!({"lane": {"in": ["ideas", "bogus_lane"]}}),
        json!({"group": "nonsense"}),
        json!({"ready": "maybe"}),
        json!({"overdue": "yes"}),
        json!({"due_soon": 1}),
        json!({"urgency": {"gt": "high"}}),
    ] {
        let r = query(&c, json!({"filter": f, "count_only": true}));
        assert_eq!(r["error"]["code"], json!("invalid_argument"), "{f}: {r}");
    }
    let r = query(&c, json!({"filter": {"lane": "bogus"}, "count_only": true}));
    assert!(
        r.to_string().contains("needs_flynn"),
        "names the lanes: {r}"
    );
    for f in [
        json!({"lane": "ideas"}),
        json!({"group": "backlog"}),
        json!({"ready": false}),
        json!({"overdue": false}),
        json!({"urgency": {"gte": 0}}),
    ] {
        let r = query(&c, json!({"filter": f, "count_only": true}));
        assert_eq!(r["counts"]["total"], json!(1), "{f}: {r}");
    }
}
