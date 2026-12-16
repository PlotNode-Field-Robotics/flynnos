//! Dates out of order warn at plan time (FT-964): start after due, planned
//! before start or after due. Through the MCP surface with the default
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

fn codes(r: &Value) -> Vec<String> {
    r["warnings"]
        .as_array()
        .map(|w| {
            w.iter()
                .filter(|x| x["code"] == "date_order")
                .map(|x| x["path"].as_str().unwrap_or("").to_owned())
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn dates_out_of_order_warn() {
    let (c, _) = core();
    let p = ok(
        &c,
        "plan",
        json!({"ops": [task("odd", json!({"due": "2026-12-16T20:00Z", "start": "2026-12-18", "planned": "2026-12-10"}))]}),
    );
    assert_eq!(
        codes(&p),
        ["/ops/0/fields/start", "/ops/0/fields/planned"],
        "{p}"
    );
    let p = ok(
        &c,
        "plan",
        json!({"ops": [task("fine", json!({"start": "2026-12-10", "planned": "2026-12-12", "due": "2026-12-12T09:00-07:00"}))]}),
    );
    assert!(codes(&p).is_empty(), "{p}");
    // an update that moves due before start warns too, and still applies
    plan_apply(
        &c,
        json!([task("t", json!({"start": "2026-12-10"}))]),
        "k-ft964-0001",
    );
    let p = ok(
        &c,
        "plan",
        json!({"ops": [{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"due": "2026-12-09"}}]}),
    );
    assert_eq!(codes(&p), ["/ops/0/set/start"], "{p}");
}
