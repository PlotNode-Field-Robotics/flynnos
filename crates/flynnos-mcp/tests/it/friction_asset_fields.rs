//! Adding an asset as an agent (FT-2012): `vin` is a plain field of a create,
//! refusals name the field as sent, and the apply answer says the new asset
//! is unreviewed. Synthetic data only.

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

fn create(fields: Value) -> Value {
    json!({"ops": [{"op":"create","kind":"asset","fields":fields}]})
}

#[test]
fn vin_is_a_plain_field_and_the_answer_says_it_is_unreviewed() {
    let c = core();
    let (p, err) = call(
        &c,
        "plan",
        create(
            json!({"name":"Test truck","type":"vehicle","vin":"TEST0000000000000",
                      "external_ids":{"mac":"02:00:00:00:00:01"}}),
        ),
    );
    assert!(!err, "{p}");
    assert!(!p.to_string().contains("TEST0000000000000"), "{p}");
    let (a, err) = call(
        &c,
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-vin-0001"}),
    );
    assert!(!err, "{a}");
    let warned = a["data"]["warnings"].to_string();
    assert!(warned.contains("waits_for_confirm"), "{a}");
    assert!(warned.contains("https://portal.example/i/AS-1"), "{a}");
}

#[test]
fn a_second_different_vin_is_refused_at_vin() {
    let c = core();
    let (sc, err) = call(
        &c,
        "plan",
        create(json!({"name":"Test truck","vin":"TEST0000000000000",
                      "external_ids":{"vin":"TEST1111111111111"}})),
    );
    assert!(err, "{sc}");
    assert_eq!(
        sc["error"]["problems"][0]["path"],
        json!("/ops/0/fields/vin"),
        "{sc}"
    );
}

#[test]
fn an_attach_of_a_file_never_uploaded_names_blob() {
    let c = core();
    let (sc, err) = call(
        &c,
        "plan",
        json!({"ops": [
            {"op":"create","kind":"asset","as":"$a","fields":{"name":"Test pack"}},
            {"op":"attach","id":"$a","filename":"a.jpg",
             "blob": format!("blob:sha256:{}", "0".repeat(64))}
        ]}),
    );
    assert!(err, "{sc}");
    assert_eq!(
        sc["error"]["problems"][0]["path"],
        json!("/ops/1/blob"),
        "{sc}"
    );
}
