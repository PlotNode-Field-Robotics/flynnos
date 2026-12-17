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
