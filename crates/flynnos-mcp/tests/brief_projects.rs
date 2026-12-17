//! FT-472: the brief's `projects` list shows open, confirmed projects. The
//! projects plugin lists no kind in the ticket views, so a filter on
//! `listed` left the list always empty.

use disc_store_file::MemStore;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_sextant::Door;
use flynnos_tron::{Done, OwnerProof, OwnerVerifier, Principal, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

mod common;

struct Verifier;
impl OwnerVerifier for Verifier {
    fn verify(&self, session: &str, p: &OwnerProof) -> bool {
        p.key_id == "owner-key" && p.signature == b"ok" && p.signed == session.as_bytes()
    }
}

fn owner(core: &Core<MemStore>) -> Principal {
    let cli = Principal::cli("owner", "cli:local-root:01");
    let proof = OwnerProof {
        key_id: "owner-key".into(),
        signed: b"cli:local-root:01".to_vec(),
        signature: b"ok".to_vec(),
    };
    core.tron.owner(&cli, &proof).unwrap()
}

fn core() -> Core<MemStore> {
    let zone = HomeZone::default();
    let tron = Tron::boot(
        MemStore::new(),
        flynnos_mcp::default_plugins(&zone).expect("the plugins load"),
        TronConfig {
            owner_verifier: Some(Arc::new(Verifier)),
            exporter: None,
            devices: None,
        },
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

/// Creates a project as the agent (always unconfirmed: only the owner
/// confirms), then, when `fields` asks for `confirm: confirmed`, confirms it
/// as the owner.
fn make(core: &Core<MemStore>, mut fields: Value, key: &str) -> String {
    let confirm = fields
        .as_object_mut()
        .unwrap()
        .remove("confirm")
        .is_some_and(|c| c == json!("confirmed"));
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
    let id = common::first_created(&r);
    if confirm {
        let got = call(core, "get", json!({"ids":[id]}));
        let v = got["items"][0]["v"].clone();
        let o = owner(core);
        let ops =
            json!([{"op":"update","id":id,"expected_version":v,"set":{"confirm":"confirmed"}}]);
        let p = core
            .tron
            .plan(&o, &ops, None)
            .unwrap_or_else(|r| panic!("{:?}", r.problems));
        assert!(matches!(
            core.tron.apply(&o, p.n, &format!("{key}-confirm")),
            Ok(Done::Applied(_))
        ));
    }
    id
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
