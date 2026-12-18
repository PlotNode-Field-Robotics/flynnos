//! FT-976: the rule a refusal names (gem "rules/<id>") can be read, by
//! @rule/<id> or by the gem pointer itself. Synthetic data only.

mod common;

use common::{RecordingDoor, agent};
use disc_store_file::MemStore;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core};
use flynnos_platform::HomeZone;
use flynnos_tron::{Tron, TronConfig};
use serde_json::json;
use std::sync::Arc;

/// The tickets plugins, so the ticket rules (TK-...) are live.
fn core() -> Core<MemStore> {
    let zone = HomeZone::default();
    let z = zone.clone();
    let plugins = flynnos_tickets::default_plugins(Arc::new(move |ms| z.date(ms))).unwrap();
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
}

#[test]
fn a_rule_reads_by_its_id_and_its_gem_pointer() {
    let core = core();
    let a = RecordingDoor::new(&core, agent("a"));
    let ids = ["@rule/TK-001", "@gem/rules/TK-001"];
    let g = a.ok("get", json!({"ids": ids}));
    let items = g["items"].as_array().unwrap();
    assert_eq!(items.len(), 2, "{g}");
    for it in items {
        assert_eq!(it["fields"]["rule"], "TK-001", "{g}");
        assert!(
            it["fields"]["says"].as_str().is_some_and(|s| !s.is_empty()),
            "{g}"
        );
    }
    // a bare rule id says how to read it
    let (sc, err) = a.call("get", json!({"ids":["TK-001"]}));
    assert!(err, "{sc}");
    assert!(sc.to_string().contains("@rule/TK-001"), "{sc}");
}

/// FT-976: a rule that is not a CLU rule reads too, by its item id or its
/// code; an id that is neither stays not found.
#[test]
fn a_rule_record_reads_by_item_id_and_by_code() {
    let zone = HomeZone::default();
    let tron = Tron::boot(
        MemStore::new(),
        flynnos_mcp::default_plugins(&zone).unwrap(),
        TronConfig::default(),
        Arc::new(ManualClock::new(1_796_472_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let core = Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: zone,
        },
    );
    let a = RecordingDoor::new(&core, agent("a"));
    let p = a.ok(
        "plan",
        json!({"ops":[{"op":"create","kind":"rule","fields":{
            "code":"RULE-Z-01","group":"S","text":"synthetic rule text",
            "strength":"must","scope":"all","decisions":["F-069.3"]}}]}),
    );
    let pid = p["plan_id"].as_str().unwrap().to_owned();
    let ap = a.ok(
        "apply",
        json!({"plan_id": pid, "idempotency_key": "k-rule-0001"}),
    );
    let id = ap["mws"]["items"][0]["id"].as_str().unwrap().to_owned();
    for want in [id.as_str(), "RULE-Z-01"] {
        let g = a.ok("get", json!({"ids": [format!("@rule/{want}")]}));
        let it = &g["items"][0];
        assert_eq!(it["id"], json!(id), "{g}");
        assert_eq!(it["fields"]["code"], json!("RULE-Z-01"), "{g}");
    }
    let (g, _) = a.call("get", json!({"ids": ["@rule/RULE-Z-99"]}));
    assert!(g.to_string().contains("not_found"), "{g}");
}
