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
    let warned = a["data"]["warnings"].to_string();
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
        sc["error"]["problems"][0]["path"],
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
        sc["error"]["problems"][0]["path"],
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
    assert_eq!(a["data"]["created"]["$pack"], json!("AS-1"), "{a}");
}

/// The call an agent makes (FT-2012): `apply` with no plan, photo and links
/// in the same op. Sent again, it answers with the same asset.
#[test]
fn one_apply_call_adds_an_asset_and_again_adds_no_second_one() {
    let dir = std::env::temp_dir().join(format!("fd-add-asset-{}", std::process::id()));
    let c = core().with_uploads(
        flynnos_mcp::blobs::Uploads::new(dir.join("blobs"), &[], None, 1 << 20).unwrap(),
    );
    let p = ok(
        &c,
        "plan",
        json!({"ops": [{"op":"create","kind":"task","fields":{"subject":"Synthetic fix the trailer"}}]}),
    );
    ok(
        &c,
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-one-0001"}),
    );
    let photo = ok(
        &c,
        "upload",
        json!({"files": [{"filename": "trailer.jpg", "base64": "c3ludGhldGlj"}],
               "idempotency_key": "k-one-0002"}),
    )["data"]["blobs"][0]["blob"]
        .clone();
    let call = json!({"ops": [{
            "op": "add_asset",
            "fields": {"name": "Synthetic trailer", "type": "trailer", "vin": "TEST0000000000000"},
            "meters": [{"name": "odometer", "unit": "mi", "kind": "counter", "value": 12}],
            "photos": [{"blob": photo, "filename": "trailer.jpg"}],
            "links": [{"type": "about", "from": "FT-1"}]
        }], "idempotency_key": "k-one-0003"});
    let first = ok(&c, "apply", call.clone());
    assert_eq!(first["data"]["created_ids"][0], json!("AS-1"), "{first}");
    assert!(first["data"].get("created").is_none(), "{first}");
    assert!(
        first["data"]["warnings"]
            .to_string()
            .contains("waits_for_confirm"),
        "{first}"
    );
    assert!(!first.to_string().contains("TEST0000000000000"), "{first}");

    let again = ok(&c, "apply", call);
    assert_eq!(again["mws"]["replayed"], json!(true), "{again}");
    assert_eq!(
        again["data"]["created_ids"], first["data"]["created_ids"],
        "{again}"
    );
    let g = ok(
        &c,
        "find",
        json!({"queries": [{"kinds": ["asset"], "filter": {"confirm": "unconfirmed"}, "count_only": true}]}),
    );
    assert!(g["results"][0]["counts"]["total"] == json!(1), "{g}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Agents find the one-call op from the plain one (FT-2012).
#[test]
fn a_plain_create_of_an_asset_points_at_add_asset() {
    let c = core();
    let ops = json!([{"op":"create","kind":"asset","fields":{"name":"Test jack"}}]);
    let p = ok(&c, "plan", json!({"ops": ops}));
    assert!(p["warnings"].to_string().contains("use_add_asset"), "{p}");
    let (sc, err) = call(
        &c,
        "apply",
        json!({"ops": ops, "idempotency_key": "k-hint-0001"}),
    );
    assert!(err, "{sc}");
    assert!(
        sc["error"]["problems"].to_string().contains("add_asset"),
        "{sc}"
    );
}

/// All or nothing (FT-2012): a part that is not there is named as sent, and
/// no asset is left behind.
#[test]
fn a_bad_part_is_named_as_sent_and_nothing_is_added() {
    let c = core();
    let missing = format!("blob:sha256:{}", "0".repeat(64));
    for (part, value, at) in [
        (
            "photos",
            json!([{"blob": missing, "filename": "gone.jpg"}]),
            "/ops/0/photos/0/blob",
        ),
        (
            "links",
            json!([{"type": "about", "from": "FT-99"}]),
            "/ops/0/links/0/from",
        ),
        ("place", json!("PL-99"), "/ops/0/place"),
    ] {
        let mut op = json!({"op": "add_asset", "fields": {"name": "Test crane"}});
        op[part] = value;
        let (sc, err) = call(
            &c,
            "apply",
            json!({"ops": [op], "idempotency_key": format!("k-bad-{part}")}),
        );
        assert!(err, "{part}: {sc}");
        assert_eq!(sc["error"]["problems"][0]["path"], json!(at), "{sc}");
    }
    let (sc, err) = call(
        &c,
        "plan",
        json!({"ops": [{"op": "add_asset", "fields": {"name": "Test crane", "external_ids": "x"},
                        "ids": {"mac": "02:00:00:00:00:02"}}]}),
    );
    assert!(err, "{sc}");
    assert_eq!(
        sc["error"]["problems"][0]["path"],
        json!("/ops/0/fields/external_ids"),
        "{sc}"
    );
    let g = ok(
        &c,
        "find",
        json!({"queries": [{"kinds": ["asset"], "filter": {"confirm": "unconfirmed"}, "count_only": true}]}),
    );
    assert_eq!(g["results"][0]["counts"]["total"], json!(0), "{g}");
}
