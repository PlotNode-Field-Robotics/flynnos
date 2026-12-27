//! FT-472: the brief's `projects` list shows open, confirmed projects. The
//! projects plugin lists no kind in the ticket views, so a filter on
//! `listed` left the list always empty.

use crate::common;
use disc_store_file::MemStore;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_sextant::Door;
use flynnos_tron::{Done, OwnerProof, OwnerVerifier, Principal, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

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

fn other() -> Ident {
    Ident {
        actor: Some(Actor {
            agent: "desk-b".into(),
            session: "desk-b-conn".into(),
        }),
        door: Door::Local,
        scopes: None,
    }
}

/// One checkpoint on `project`, written by `by`: its id.
fn checkpoint(core: &Core<MemStore>, by: &Ident, project: &str, key: &str) -> String {
    let p = core.call(
        "plan",
        json!({"ops":[{"op":"create","kind":"checkpoint",
            "fields":{"project":project,"summary":"synthetic checkpoint"}}]})
        .as_object()
        .cloned(),
        by,
    );
    assert!(!p.is_error.unwrap_or(false), "{p:?}");
    let plan = p.structured_content.unwrap();
    let r = core.call(
        "apply",
        json!({"plan_id":plan["plan_id"],"idempotency_key":key})
            .as_object()
            .cloned(),
        by,
    );
    assert!(!r.is_error.unwrap_or(false), "{r:?}");
    common::first_created(&r.structured_content.unwrap())
}

/// FT-1023: the signed card's checkpoint is the caller's own chain. Another
/// agent's checkpoint on the focus project never reaches it; the caller's own
/// does.
#[test]
fn the_card_checkpoint_is_the_callers_own_chain_not_another_agents() {
    let core = core();
    let pj = make(
        &core,
        json!({"name":"Synthetic Barn","confirm":"confirmed"}),
        "k-proj-cp1",
    );
    // desk-b's checkpoint on the project: not desk-a's
    let theirs = checkpoint(&core, &other(), &pj, "k-cp-theirs");
    let brief = call(&core, "brief", json!({"focus": pj}));
    assert_eq!(brief["card"]["focus"], json!(pj), "{brief}");
    assert!(
        brief["card"]["checkpoint"].is_null(),
        "another agent's checkpoint is on desk-a's card: {brief}"
    );
    // desk-b's own card does hold it
    let r = core.call("brief", json!({"focus": pj}).as_object().cloned(), &other());
    let theirs_card = r.structured_content.unwrap();
    assert_eq!(
        theirs_card["card"]["checkpoint"],
        json!(theirs),
        "{theirs_card}"
    );
    // desk-a's own checkpoint on the project is on its card, and is the one
    // that shows even though desk-b's is newer
    let mine = checkpoint(&core, &who(), &pj, "k-cp-mine");
    checkpoint(&core, &other(), &pj, "k-cp-theirs-2");
    let brief = call(&core, "brief", json!({"focus": pj}));
    assert_eq!(brief["card"]["checkpoint"], json!(mine), "{brief}");
}

/// FT-1023: a caller with no agent name has no chain of its own, so the
/// signed card carries no checkpoint, even when an agent wrote one on the
/// focus project.
#[test]
fn a_caller_with_no_agent_name_gets_no_checkpoint_on_the_card() {
    let core = core();
    let pj = make(
        &core,
        json!({"name":"Synthetic Barn","confirm":"confirmed"}),
        "k-proj-cp2",
    );
    let written = checkpoint(&core, &who(), &pj, "k-cp-written");
    let unnamed = Ident {
        actor: None,
        door: Door::Local,
        scopes: None,
    };
    let r = core.call("brief", json!({"focus": pj}).as_object().cloned(), &unnamed);
    assert!(!r.is_error.unwrap_or(false), "brief failed: {r:?}");
    let brief = r.structured_content.unwrap();
    assert_eq!(brief["card"]["focus"], json!(pj), "{brief}");
    assert!(
        brief["card"]["checkpoint"].is_null(),
        "an unnamed caller got a checkpoint ({written}) on its card: {brief}"
    );
}

/// FT-1677: the daemon files its mechanical checkpoints under a project now;
/// a newer one must not push a hand-written one off the focus project's row.
#[test]
fn a_hand_written_checkpoint_keeps_the_focus_row() {
    let core = core();
    let p = make(&core, json!({"name":"Synthetic shed"}), "k-proj-d1");
    let write = |agent: &str, by_kind: &str, key: &str| {
        let who = Ident {
            actor: Some(Actor {
                agent: agent.into(),
                session: format!("{agent}-conn"),
            }),
            ..who()
        };
        let run = |name: &str, args: Value| {
            let r = core.call(name, args.as_object().cloned(), &who);
            assert!(!r.is_error.unwrap_or(false), "{name} failed: {r:?}");
            r.structured_content.clone().unwrap_or(Value::Null)
        };
        let fields = json!({"summary": by_kind, "project": p, "by_kind": by_kind});
        let ops = json!({"ops":[{"op":"create","kind":"checkpoint","fields":fields}]});
        let plan = run("plan", ops);
        let args = json!({"plan_id":plan["plan_id"],"idempotency_key":key});
        common::first_created(&run("apply", args))
    };
    let by_hand = write("code", "written", "k-cp-hand1");
    write("bot-a", "mechanical", "k-cp-mech1");
    let brief = call(&core, "brief", json!({"focus": p}));
    let got: Vec<&Value> = brief["you"]
        .as_array()
        .expect("you is a list")
        .iter()
        .filter(|r| r["type"] == "checkpoint")
        .map(|r| &r["id"])
        .collect();
    assert_eq!(got, [&json!(by_hand)], "{brief}");
}
