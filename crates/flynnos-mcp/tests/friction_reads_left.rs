//! Get and find answer size and field fixes (MCP friction, FT-336): the
//! leftovers of the read batches, on the tickets plugin. Synthetic data only.

mod common;

use common::{RecordingDoor, agent, first_created};
use disc_store_file::MemStore;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core};
use flynnos_platform::HomeZone;
use flynnos_tron::{Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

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

fn cap(d: &RecordingDoor<'_>, subject: &str, key: &str) -> String {
    first_created(&d.ok(
        "apply",
        json!({"ops":[{"op":"capture","subject":subject}],"idempotency_key":key}),
    ))
}

fn len(v: &Value) -> usize {
    v.to_string().len()
}

/// FT-577: `get @gem` over its budget trims the page list to fit and says
/// how many were shown of how many, instead of sending 100 KB.
#[test]
fn the_gem_index_is_cut_to_the_budget() {
    let c = core();
    let d = RecordingDoor::new(&c, agent("desk"));
    let r = d.ok("get", json!({"ids": ["@gem"], "max_bytes": 2000}));
    assert!(len(&r) <= 2000 + 400, "{} bytes", len(&r));
    let it = &r["items"][0];
    let pages = it["fields"]["pages"].as_array().unwrap();
    assert!(!pages.is_empty(), "some pages are still shown");
    let total = it["fields"]["count"].as_u64().unwrap() as usize;
    assert_eq!(it["cut"]["pages"]["shown"], json!(pages.len()));
    assert_eq!(it["cut"]["pages"]["total"], json!(total));
    assert!(pages.len() < total);
    assert_eq!(r["truncated"], true);
    assert_eq!(r["partial_ids"], json!(["@gem"]));
    assert_eq!(r["omitted_ids"], json!([]));
    let hint = r["narrow"]["hint"].as_str().unwrap();
    assert!(!hint.contains("omitted_ids"), "{hint}");
    // with room for it all, nothing is cut
    let r = d.ok("get", json!({"ids": ["@gem"], "max_bytes": 200_000}));
    assert!(r["items"][0].get("cut").is_none());
    assert!(r.get("truncated").is_none());
}
