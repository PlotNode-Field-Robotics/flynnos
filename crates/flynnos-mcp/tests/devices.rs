//! The device hub through MCP: `get @devices`, `get @device/<id>` (devices.md
//! §5.1) and the `devices:read` scope on them.

use disc_store_file::MemStore;
use flynnos_auth::ScopeSet;
use flynnos_devices::fake::FakeDevice;
use flynnos_devices::{Hub, NoCredentials, parse_devices};
use flynnos_items::TestSchema;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_tron::{Plugins, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

const CFG: &str = r#"
[[device]]
id = "lab"
plugin = "fake"
[device.native]
credential = "fake.token"
[device.ssh]
host = "lab.example"
"#;

fn core(with_devices: bool) -> Core<MemStore> {
    let tron = Tron::boot(
        MemStore::new(),
        Plugins::schema_only(Arc::new(TestSchema::default())),
        TronConfig::default(),
        Arc::new(ManualClock::new(10_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let c = Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            default_actor: None,
            time_zone: HomeZone::default(),
        },
    );
    if !with_devices {
        return c;
    }
    let hub = Hub::new(
        vec![Arc::new(FakeDevice::new())],
        parse_devices(CFG).unwrap(),
        Arc::new(NoCredentials),
    )
    .unwrap();
    c.with_devices(Arc::new(hub))
}

fn get(c: &Core<MemStore>, ids: Value, who: &Ident) -> (Value, bool) {
    let r = c.call("get", json!({"ids": ids}).as_object().cloned(), who);
    (
        r.structured_content.unwrap_or(Value::Null),
        r.is_error.unwrap_or(false),
    )
}

fn remote(scopes: &str) -> Ident {
    Ident {
        actor: Some(Actor {
            agent: "remote-claude".into(),
            session: "g0123456789ab.s1".into(),
        }),
        scopes: Some(ScopeSet::parse(scopes).unwrap()),
    }
}

#[test]
fn the_registries_are_read_with_get() {
    let c = core(true);
    let local = Ident::default();
    let (sc, err) = get(
        &c,
        json!(["@devices", "@device/lab", "@device/lab/ops/fake.config.set"]),
        &local,
    );
    assert!(!err, "{sc}");
    assert_eq!(sc["items"][0]["id"], "@devices");
    assert_eq!(sc["items"][0]["kind"], "registry");
    assert_eq!(sc["items"][0]["fields"]["devices"][0]["id"], "lab");
    assert_eq!(sc["items"][1]["fields"]["plugin"], "fake");
    assert_eq!(sc["items"][2]["fields"]["risk"], "R1");
    // fields picks top-level keys, as for @system
    let r = c.call(
        "get",
        json!({"ids": ["@devices"], "fields": ["count"]})
            .as_object()
            .cloned(),
        &local,
    );
    let f = &r.structured_content.unwrap()["items"][0]["fields"];
    assert_eq!(f.as_object().unwrap().len(), 1);
}

#[test]
fn a_box_with_no_hub_and_an_unknown_device_say_missing() {
    let (sc, _) = get(&core(false), json!(["@devices"]), &Ident::default());
    assert_eq!(sc["error"]["not_found"][0], "@devices");
    let (sc, _) = get(&core(true), json!(["@device/zzz"]), &Ident::default());
    assert_eq!(sc["error"]["not_found"][0], "@device/zzz");
}

#[test]
fn a_remote_caller_needs_devices_read_to_read_the_registry() {
    let c = core(true);
    let (sc, err) = get(&c, json!(["@devices"]), &remote("flynnos:read"));
    assert!(err);
    assert_eq!(sc["error"]["code"], "not_permitted");
    assert_eq!(sc["error"]["needs_scope"], "devices:read");
    let (sc, err) = get(
        &c,
        json!(["@device/lab"]),
        &remote("flynnos:read devices:read"),
    );
    assert!(!err, "{sc}");
    // ordinary reads are unaffected
    let (_, err) = get(&c, json!(["@logs"]), &remote("flynnos:read"));
    assert!(!err);
}
