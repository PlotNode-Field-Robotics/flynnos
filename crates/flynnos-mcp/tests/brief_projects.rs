//! FT-472: the brief's `projects` list shows open, confirmed projects. The
//! projects plugin lists no kind in the ticket views, so a filter on
//! `listed` left the list always empty.

use disc_store_file::MemStore;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_sextant::Door;
use flynnos_tron::{Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

mod common;

fn core() -> Core<MemStore> {
    let zone = HomeZone::default();
    let tron = Tron::boot(
        MemStore::new(),
        flynnos_mcp::default_plugins(&zone).expect("the plugins load"),
        TronConfig::default(),
        Arc::new(ManualClock::new(10_000_000)),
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

fn who() -> Ident {
    Ident {
        actor: Some(Actor {
            agent: "desk-a".into(),
            session: "desk-a-conn".into(),
        }),
        door: Door::Local,
        scopes: None,
    }
}

fn call(core: &Core<MemStore>, name: &str, args: Value) -> Value {
    let r = core.call(name, args.as_object().cloned(), &who());
    assert!(!r.is_error.unwrap_or(false), "{name} failed: {r:?}");
    r.structured_content.clone().unwrap_or(Value::Null)
}

fn make(core: &Core<MemStore>, fields: Value, key: &str) -> String {
    let plan = call(
        core,
        "plan",
        json!({"ops":[{"op":"create","kind":"project","fields":fields}]}),
    );
    let r = call(
        core,
        "apply",
        json!({"plan_id":plan["plan_id"],"idempotency_key":key}),
    );
    common::first_created(&r)
}

#[test]
fn the_brief_lists_open_confirmed_projects_only() {
    let core = core();
    let a = make(
        &core,
        json!({"name":"Synthetic shed","confirm":"confirmed"}),
        "k-proj-a1",
    );
    make(&core, json!({"name":"Synthetic idea"}), "k-proj-b1"); // unconfirmed
    make(
        &core,
        json!({"name":"Synthetic finished","confirm":"confirmed","status":"done"}),
        "k-proj-c1",
    );
    let brief = call(&core, "brief", json!({}));
    let rows = brief["projects"].as_array().expect("projects is a list");
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["id"], json!(a));
    assert_eq!(rows[0]["name"], json!("Synthetic shed"));
    assert_eq!(rows[0]["status"], json!("active"));
}

#[test]
fn the_projects_list_keeps_its_row_cap() {
    let core = core();
    for i in 0..25 {
        make(
            &core,
            json!({"name": format!("Synthetic project {i}"), "confirm":"confirmed"}),
            &format!("k-proj-cap-{i}"),
        );
    }
    let brief = call(&core, "brief", json!({}));
    assert_eq!(
        brief["projects"].as_array().unwrap().len(),
        flynnos_mcp::brief::LIST_ROWS
    );
    assert_eq!(brief["projects_total"], json!(25));
}

#[test]
fn focus_by_name_finds_a_project() {
    let core = core();
    let id = make(
        &core,
        json!({"name":"Synthetic Rover","confirm":"confirmed"}),
        "k-proj-f1",
    );
    let brief = call(&core, "brief", json!({"focus":"synthetic rover"}));
    assert_eq!(brief["focus"]["id"], json!(id));
    assert_eq!(brief["focus"]["kind"], json!("project"));
}
