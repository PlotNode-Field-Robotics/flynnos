//! FT-1013: a refused create is reported once at its own op; later ops
//! that use its handle add no "not defined" echo, and a field rule on a new
//! item points at its create, not at a later link. Synthetic data only.

mod common;

use common::{RecordingDoor, agent};
use disc_store_file::MemStore;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core};
use flynnos_platform::HomeZone;
use flynnos_tron::{Tron, TronConfig};
use serde_json::json;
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

#[test]
fn a_failed_create_is_reported_once() {
    let core = core();
    let a = RecordingDoor::new(&core, agent("a"));
    let (sc, err) = a.call(
        "plan",
        json!({"ops":[
            {"op":"create","kind":"task","as":"$t","fields":{"subject":"alpha","status":"zzqq-not-a-status"}},
            {"op":"tag","id":"$t","tags":["x-fh"]},
            {"op":"create","kind":"task","fields":{"subject":"beta"},"parent":"$t"}
        ]}),
    );
    assert!(err, "{sc}");
    let problems = sc["error"]["problems"].as_array().unwrap();
    assert!(
        problems
            .iter()
            .all(|p| !p.to_string().contains("not defined")),
        "{sc}"
    );
    assert!(
        problems
            .iter()
            .all(|p| p["path"].as_str().unwrap_or("").starts_with("/ops/0")),
        "{sc}"
    );
}

#[test]
fn a_rule_on_a_new_item_points_at_its_create() {
    let core = core();
    let a = RecordingDoor::new(&core, agent("a"));
    let other = a.make_item("task", json!({"subject":"other"}), "k-fh-0001");
    let (sc, err) = a.call(
        "plan",
        json!({"ops":[
            {"op":"create","kind":"task","as":"$w","fields":{"subject":"waits","status":"waiting"}},
            {"op":"link","from":"$w","to":other,"type":"relates"}
        ]}),
    );
    assert!(err, "{sc}");
    let p = sc["error"]["problems"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["message"].as_str().unwrap_or("").contains("waiting_on"))
        .cloned()
        .unwrap_or_else(|| panic!("{sc}"));
    assert!(p["path"].as_str().unwrap().starts_with("/ops/0"), "{sc}");
}

#[test]
fn the_fix_for_a_rule_on_a_create_says_fields_not_set() {
    let core = core();
    let a = RecordingDoor::new(&core, agent("a"));
    let (sc, err) = a.call(
        "plan",
        json!({"ops":[
            {"op":"create","kind":"task","fields":{"subject":"waits","status":"waiting"}}
        ]}),
    );
    assert!(err, "{sc}");
    let p = sc["error"]["problems"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["message"].as_str().unwrap_or("").contains("waiting_on"))
        .cloned()
        .unwrap_or_else(|| panic!("{sc}"));
    let fix = p["fix"].as_str().unwrap_or_default();
    assert!(fix.contains("\"fields\":{"), "{fix}");
    assert!(!fix.contains("\"set\""), "{fix}");
}
