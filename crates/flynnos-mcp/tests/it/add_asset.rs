//! `add_asset` (FT-2012): one op adds an asset with its fields, ids, place,
//! meters, photos and links. It is left unreviewed: a confirm comes after.
//! Synthetic data only.

use disc_store_file::MemStore;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_tron::{Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

fn core() -> Core<MemStore> {
    let zone = HomeZone::default();
    let plugins = flynnos_mcp::default_plugins(&zone).unwrap();
    let tron = Tron::boot(
        MemStore::new(),
        plugins,
        TronConfig::default(),
        Arc::new(ManualClock::new(1_796_472_000_000)),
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
    .with_portal_origin("https://portal.example")
}

/// (structured, is_error)
fn call(c: &Core<MemStore>, name: &str, args: Value) -> (Value, bool) {
    let who = Ident {
        actor: Some(Actor {
            agent: "claude".into(),
            session: "s1".into(),
        }),
        door: flynnos_sextant::Door::Local,
        scopes: None,
    };
    let r = c.call(name, args.as_object().cloned(), &who);
    (
        r.structured_content.clone().unwrap_or(Value::Null),
        r.is_error.unwrap_or(false),
    )
}

fn ok(c: &Core<MemStore>, name: &str, args: Value) -> Value {
    let (sc, err) = call(c, name, args.clone());
    assert!(!err, "{name} {args} failed: {sc}");
    sc
}

#[test]
fn one_op_adds_an_asset_and_what_belongs_to_it() {
    let c = core();
    let p = ok(
        &c,
        "plan",
        json!({"ops": [{"op":"create","kind":"place","fields":{"name":"Test garage","type":"room"}}]}),
    );
    ok(
        &c,
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-add-0001"}),
    );
    let p = ok(
        &c,
        "plan",
        json!({"ops": [{
            "op": "add_asset",
            "fields": {"name": "Test trailer", "type": "vehicle", "serial": "SN-TEST-SYNTH"},
            "ids": {"mac": "02:00:00:00:00:01"},
            "place": "PL-1",
            "meters": [{"name": "odometer", "unit": "mi", "kind": "counter", "value": 12}]
        }]}),
    );
    let warned = p["warnings"].to_string();
    assert!(warned.contains("waits_for_confirm"), "{p}");
    let a = ok(
        &c,
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-add-0002"}),
    );
    let warned = a["warnings"].to_string();
    assert!(warned.contains("AS-1 is added and unreviewed"), "{a}");
    assert!(warned.contains("https://portal.example/i/AS-1"), "{a}");

    let g = ok(&c, "get", json!({"ids": ["AS-1"], "view": "full"}));
    let item = &g["items"][0];
    assert_eq!(item["fields"]["confirm"], json!("unconfirmed"), "{g}");
    assert_eq!(item["fields"]["meter_defs"][0]["name"], json!("odometer"));
    let g = ok(&c, "get", json!({"ids": ["RD-1", "RD-2"], "view": "full"}));
    assert_eq!(g["items"][0]["fields"]["value"], json!(12), "{g}");
    assert_eq!(g["items"][1]["fields"]["place"], json!("PL-1"), "{g}");
}

#[test]
fn add_asset_never_confirms_and_names_the_field_as_sent() {
    let c = core();
    let (sc, err) = call(
        &c,
        "plan",
        json!({"ops": [{"op":"add_asset","fields":{"name":"Test drone","confirm":"confirmed"}}]}),
    );
    assert!(err, "{sc}");
    assert_eq!(
        sc["problems"][0]["path"],
        json!("/ops/0/fields/confirm"),
        "{sc}"
    );

    let (sc, err) = call(
        &c,
        "plan",
        json!({"ops": [{"op":"add_asset","fields":{"name":"Test drone"},
                        "meters":[{"name":"runtime","unit":"parsec","kind":"counter"}]}]}),
    );
    assert!(err, "{sc}");
    assert_eq!(
        sc["problems"][0]["path"],
        json!("/ops/0/meters/0/unit"),
        "{sc}"
    );
}

#[test]
fn a_later_op_may_name_the_new_asset_by_its_handle() {
    let c = core();
    let p = ok(
        &c,
        "plan",
        json!({"ops": [
            {"op":"add_asset","as":"$pack","fields":{"name":"Test pack","type":"power"}},
            {"op":"add_meter","id":"$pack","name":"charge","unit":"%","kind":"gauge"}
        ]}),
    );
    let a = ok(
        &c,
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-add-0003"}),
    );
    assert_eq!(a["created"]["$pack"], json!("AS-1"), "{a}");
}
