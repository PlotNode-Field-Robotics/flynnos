//! `get @health` and the `up` field of `@system` (docs/design/plugins.md):
//! the Up list read by Claude and Grok, behind `devices:read`.

use disc_store_file::MemStore;
use flynnos_auth::ScopeSet;
use flynnos_devices::health::{Board, Monitor, Reach, TargetConfig, UpConfig, evaluate};
use flynnos_items::TestSchema;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_tron::{Plugins, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

struct Fixed(Result<u64, String>);
impl Reach for Fixed {
    fn reach(&self, _: &str, _: u16, _: Duration) -> Result<u64, String> {
        self.0.clone()
    }
}

fn target(id: &str, name: &str, enabled: bool) -> TargetConfig {
    TargetConfig {
        id: id.into(),
        name: name.into(),
        host: "h.example".into(),
        port: 1,
        device: None,
        enabled,
        important: false,
        stale_after_s: None,
        down_alert_s: None,
        asset: None,
    }
}

fn board() -> Board {
    let t = [
        target("ha-yellow", "HA Yellow", true),
        target("nuc", "NUC", true),
        target("pikvm", "PiKVM", false),
    ];
    let mut m = Monitor::new(UpConfig::default(), t.to_vec(), 0);
    let now = 1_000;
    let ok = evaluate(&t[0], Duration::from_millis(10), &Fixed(Ok(18)), None);
    m.record(0, ok, now);
    let bad = evaluate(
        &t[1],
        Duration::from_millis(10),
        &Fixed(Err("connection refused".into())),
        None,
    );
    m.record(1, bad, now);
    let b = Board::new();
    b.publish(m.status());
    b
}

fn core(b: Option<Board>) -> Core<MemStore> {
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
            human: false,
            default_actor: None,
            time_zone: HomeZone::default(),
        },
    );
    match b {
        Some(b) => c.with_up(b),
        None => c,
    }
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
        door: flynnos_sextant::Door::Local,
        scopes: Some(ScopeSet::parse(scopes).unwrap()),
    }
}

#[test]
fn health_lists_every_target_worst_first() {
    let c = core(Some(board()));
    let (sc, err) = get(&c, json!(["@health"]), &Ident::default());
    assert!(!err, "{sc}");
    let f = &sc["items"][0]["fields"];
    assert_eq!(sc["items"][0]["kind"], "registry");
    assert_eq!(f["worst"], "down");
    // FT-882: a target switched off is never checked, so it is counted,
    // not listed as "Off"
    assert_eq!(
        (f["checked"].as_u64(), f["not_watched"].as_u64()),
        (Some(2), Some(1))
    );
    assert!(f.get("off").is_none(), "{sc}");
    let ids: Vec<&str> = f["targets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["nuc", "ha-yellow"]);
    assert_eq!(f["targets"][0]["why"], "connection refused");
    assert_eq!(f["targets"][1]["word"], "Up");
    assert_eq!(f["targets"][1]["latency_ms"], 18);
}

#[test]
fn one_target_and_a_field_pick() {
    let c = core(Some(board()));
    // one target by id; the unknown one is reported as missing, not listed
    let (sc, err) = get(
        &c,
        json!(["@health/ha-yellow", "@health/nope"]),
        &Ident::default(),
    );
    assert!(!err, "{sc}");
    let items = sc["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{sc}");
    assert_eq!(items[0]["id"], "@health/ha-yellow");
    assert_eq!(items[0]["fields"]["name"], "HA Yellow");
    assert_eq!(sc["not_found"], json!(["@health/nope"]), "{sc}");

    // `fields` keeps exactly the keys asked for, on one target and on the list
    let r = c.call(
        "get",
        json!({"ids": ["@health/ha-yellow"], "fields": ["state", "latency_ms"]})
            .as_object()
            .cloned(),
        &Ident::default(),
    );
    let sc = r.structured_content.unwrap();
    let f = sc["items"][0]["fields"].as_object().unwrap();
    let mut keys: Vec<&str> = f.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["latency_ms", "state"], "{sc}");
    assert_eq!(f["state"], "up");
    assert_eq!(f["latency_ms"], 18);

    let r = c.call(
        "get",
        json!({"ids": ["@health"], "fields": ["worst"]})
            .as_object()
            .cloned(),
        &Ident::default(),
    );
    let sc = r.structured_content.unwrap();
    assert_eq!(sc["items"][0]["fields"], json!({"worst": "down"}), "{sc}");
}

#[test]
fn without_a_checker_the_list_is_empty() {
    let c = core(None);
    let (sc, err) = get(&c, json!(["@health"]), &Ident::default());
    assert!(!err, "{sc}");
    assert_eq!(sc["items"][0]["fields"]["targets"], json!([]));
    assert_eq!(sc["items"][0]["fields"]["worst"], Value::Null);
}

#[test]
fn it_needs_devices_read_and_system_carries_the_same_list() {
    let c = core(Some(board()));
    let (sc, err) = get(&c, json!(["@health"]), &remote("flynnos:read"));
    assert!(err, "{sc}");
    assert_eq!(
        sc["error"]["code"].as_str().or(sc["code"].as_str()),
        Some("not_permitted")
    );
    let ok = remote("flynnos:read devices:read");
    let (sc, err) = get(&c, json!(["@health"]), &ok);
    assert!(!err, "{sc}");
    // @system: the list for a caller who may read devices, null for one who may not
    let (sc, _) = get(&c, json!(["@system"]), &Ident::default());
    assert_eq!(sc["items"][0]["fields"]["up"]["worst"], "down");
    let (sc, _) = get(&c, json!(["@system"]), &remote("flynnos:read"));
    assert_eq!(sc["items"][0]["fields"]["up"], Value::Null);
}
