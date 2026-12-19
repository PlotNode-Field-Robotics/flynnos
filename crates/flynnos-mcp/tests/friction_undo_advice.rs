//! FT-1004: an undo refused for a later change gives advice undo can take:
//! no expected_version, no "same ops with a new version". Synthetic data.

mod common;

use common::{RecordingDoor, agent, core_of, first_created, rich_schema};
use serde_json::json;

#[test]
fn an_undo_conflict_gives_undo_advice() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let plan = a.ok(
        "plan",
        json!({"ops":[{"op":"create","kind":"task","fields":{"title":"alpha","status":"todo"}}]}),
    );
    let made = a.ok(
        "apply",
        json!({"plan_id":plan["plan_id"],"idempotency_key":"k-ua-0001"}),
    );
    let id = first_created(&made);
    let rc = made["data"]["ledger"]["receipt"]
        .as_str()
        .unwrap()
        .to_owned();
    // someone changes it after
    let b = RecordingDoor::new(&core, agent("b"));
    b.ok(
        "apply",
        json!({"ops":[{"op":"update","id":id,"expected_version":"v:1","set":{"title":"beta"}}],"idempotency_key":"k-ua-0002"}),
    );
    let (sc, err) = a.call("plan", json!({"ops":[{"op":"undo","receipt":rc}]}));
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "conflict", "{sc}");
    let text = sc["error"]["legal_next"].to_string();
    assert!(!text.contains("expected_version as"), "{sc}");
    assert!(!text.contains("new expected_version"), "{sc}");
    assert_eq!(sc["error"]["legal_next"][0]["tool"], "history", "{sc}");
    assert!(!text.contains("<ordinary"), "{sc}");
    for c in sc["error"]["conflicts"].as_array().unwrap() {
        assert!(c.get("expected_version").is_none(), "{sc}");
    }
}

/// FT-1004: a claim taken on a created item afterwards leaves it as made, so
/// the undo of its create still plans.
#[test]
fn a_claim_after_a_create_does_not_block_its_undo() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let plan = a.ok(
        "plan",
        json!({"ops":[{"op":"create","kind":"task","fields":{"title":"alpha","status":"todo"}}]}),
    );
    let made = a.ok(
        "apply",
        json!({"plan_id":plan["plan_id"],"idempotency_key":"k-ub-0001"}),
    );
    let id = first_created(&made);
    let rc = made["data"]["ledger"]["receipt"]
        .as_str()
        .unwrap()
        .to_owned();
    let c = a.ok(
        "claim",
        json!({"ids":[id],"ttl_s":60,"idempotency_key":"k-ub-0002"}),
    );
    a.ok(
        "release",
        json!({"disposition":"done","claim":c["data"]["claim"],"token":c["data"]["token"],"reason":"done","idempotency_key":"k-ub-0003"}),
    );
    let (sc, err) = a.call("plan", json!({"ops":[{"op":"undo","receipt":rc}]}));
    assert!(!err, "{sc}");
}

/// FT-1004: a link someone already removed does not block the undo of the
/// rest of the receipt; it is named under `skipped`.
#[test]
fn a_link_already_removed_does_not_block_the_rest_of_an_undo() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let x = a.make_item(
        "task",
        json!({"title":"alpha","status":"todo"}),
        "k-uc-0001",
    );
    let y = a.make_item("task", json!({"title":"beta","status":"todo"}), "k-uc-0002");
    let z = a.make_item(
        "task",
        json!({"title":"gamma","status":"todo"}),
        "k-uc-0003",
    );
    let plan = a.ok(
        "plan",
        json!({"ops":[
            {"op":"link","from":x,"type":"blocks","to":y},
            {"op":"link","from":x,"type":"relates","to":z}]}),
    );
    let made = a.ok(
        "apply",
        json!({"plan_id":plan["plan_id"],"idempotency_key":"k-uc-0004"}),
    );
    let rc = made["data"]["ledger"]["receipt"]
        .as_str()
        .unwrap()
        .to_owned();
    let first_link = made["data"]["links"][0].as_str().unwrap().to_owned();
    // someone else removes the first link before the undo
    let b = RecordingDoor::new(&core, agent("b"));
    let p = b.ok("plan", json!({"ops":[{"op":"unlink","link":first_link}]}));
    b.ok(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"k-uc-0005"}),
    );
    let (sc, err) = a.call("plan", json!({"ops":[{"op":"undo","receipt":rc}]}));
    assert!(!err, "{sc}");
    let row = sc["preview"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["op"] == "undo")
        .cloned()
        .unwrap_or_else(|| panic!("no undo row: {sc}"));
    assert_eq!(row["skipped"].as_array().unwrap().len(), 1, "{sc}");
    assert_eq!(row["skipped"][0]["link"], json!(first_link), "{sc}");
    assert_eq!(row["inverse"].as_array().unwrap().len(), 1, "{sc}");
}

#[test]
fn a_link_made_again_after_an_unlink_does_not_block_the_rest_of_an_undo() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let x = a.make_item(
        "task",
        json!({"title":"alpha","status":"todo"}),
        "k-ul-0001",
    );
    let y = a.make_item("task", json!({"title":"beta","status":"todo"}), "k-ul-0002");
    let z = a.make_item(
        "task",
        json!({"title":"gamma","status":"todo"}),
        "k-ul-0003",
    );
    let plan = a.ok(
        "plan",
        json!({"ops":[
            {"op":"link","from":x,"type":"blocks","to":y},
            {"op":"link","from":x,"type":"relates","to":z}]}),
    );
    let made = a.ok(
        "apply",
        json!({"plan_id":plan["plan_id"],"idempotency_key":"k-ul-0004"}),
    );
    let l1 = made["data"]["links"][0].as_str().unwrap().to_owned();
    let l2 = made["data"]["links"][1].as_str().unwrap().to_owned();
    let plan = a.ok(
        "plan",
        json!({"ops":[{"op":"unlink","link":l1},{"op":"unlink","link":l2}]}),
    );
    let gone = a.ok(
        "apply",
        json!({"plan_id":plan["plan_id"],"idempotency_key":"k-ul-0005"}),
    );
    let rc = gone["data"]["ledger"]["receipt"]
        .as_str()
        .unwrap()
        .to_owned();
    // someone else makes the first link again
    let b = RecordingDoor::new(&core, agent("b"));
    let p = b.ok(
        "plan",
        json!({"ops":[{"op":"link","from":x,"type":"blocks","to":y}]}),
    );
    b.ok(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"k-ul-0006"}),
    );
    let (sc, err) = a.call("plan", json!({"ops":[{"op":"undo","receipt":rc}]}));
    assert!(!err, "{sc}");
    let row = sc["preview"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["op"] == "undo")
        .cloned()
        .unwrap_or_else(|| panic!("no undo row: {sc}"));
    assert_eq!(row["skipped"].as_array().unwrap().len(), 1, "{sc}");
    assert!(
        row["skipped"][0]["why"]
            .as_str()
            .unwrap()
            .contains("live again"),
        "{sc}"
    );
    assert_eq!(row["inverse"].as_array().unwrap().len(), 1, "{sc}");
}

/// FT-1004: when only some parts of an undo conflict, the refusal gives the
/// rest as ready ops (a real plan call), not a placeholder.
#[test]
fn an_undo_conflict_gives_ready_ops_for_what_can_still_go_back() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let x = a.make_item(
        "task",
        json!({"title":"alpha","status":"todo"}),
        "k-up-0001",
    );
    let y = a.make_item("task", json!({"title":"beta","status":"todo"}), "k-up-0002");
    let plan = a.ok(
        "plan",
        json!({"ops":[
            {"op":"update","id":x,"expected_version":"v:1","set":{"title":"alpha 2"}},
            {"op":"update","id":y,"expected_version":"v:1","set":{"title":"beta 2"}}]}),
    );
    let made = a.ok(
        "apply",
        json!({"plan_id":plan["plan_id"],"idempotency_key":"k-up-0003"}),
    );
    let rc = made["data"]["ledger"]["receipt"]
        .as_str()
        .unwrap()
        .to_owned();
    // someone else changes only the second one afterwards
    let b = RecordingDoor::new(&core, agent("b"));
    b.ok(
        "apply",
        json!({"ops":[{"op":"update","id":y,"expected_version":"v:2","set":{"title":"beta 3"}}],"idempotency_key":"k-up-0004"}),
    );
    let (sc, err) = a.call("plan", json!({"ops":[{"op":"undo","receipt":rc}]}));
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "conflict", "{sc}");
    assert_eq!(sc["error"]["partial"], true, "{sc}");
    let next = &sc["error"]["legal_next"][1];
    assert_eq!(next["tool"], "plan", "{sc}");
    let ops = next["args"]["ops"].as_array().expect("ready ops");
    assert_eq!(ops.len(), 1, "{sc}");
    assert_eq!(ops[0]["op"], "update", "{sc}");
    assert_eq!(ops[0]["id"], json!(x), "{sc}");
    assert_eq!(ops[0]["set"]["title"], "alpha", "{sc}");
    assert!(
        !sc["error"]["legal_next"].to_string().contains("<ordinary"),
        "{sc}"
    );
}

/// FT-1004: a link the caller itself made on a created item afterwards is
/// taken away by the undo of the create.
#[test]
fn the_callers_own_later_link_is_taken_away_by_the_undo_of_a_create() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let other = a.make_item("task", json!({"title":"beta","status":"todo"}), "k-ud-0001");
    let id = a.make_item(
        "task",
        json!({"title":"alpha","status":"todo"}),
        "k-ud-0002",
    );
    let _ = id;
    let plan = a.ok(
        "plan",
        json!({"ops":[{"op":"create","kind":"task","fields":{"title":"gamma","status":"todo"}}]}),
    );
    let made = a.ok(
        "apply",
        json!({"plan_id":plan["plan_id"],"idempotency_key":"k-ud-0003"}),
    );
    let id = first_created(&made);
    let rc = made["data"]["ledger"]["receipt"]
        .as_str()
        .unwrap()
        .to_owned();
    let lp = a.ok(
        "plan",
        json!({"ops":[{"op":"link","from":other,"type":"relates","to":id}]}),
    );
    a.ok(
        "apply",
        json!({"plan_id":lp["plan_id"],"idempotency_key":"k-ud-0004"}),
    );
    let p = a.ok("plan", json!({"ops":[{"op":"undo","receipt":rc}]}));
    assert!(p.to_string().contains("unlink"), "{p}");
    let done = a.ok(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"k-ud-0005"}),
    );
    assert!(done.to_string().contains(&id), "{done}");
}

/// FT-1004: a link someone else made on a created item afterwards is never
/// detached by the undo: it is refused naming the LK id and who made it,
/// with ready ops, and the link is still there.
#[test]
fn another_agents_later_link_refuses_the_undo_of_a_create_and_stays() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let other = a.make_item("task", json!({"title":"beta","status":"todo"}), "k-ue-0001");
    let plan = a.ok(
        "plan",
        json!({"ops":[{"op":"create","kind":"task","fields":{"title":"alpha","status":"todo"}}]}),
    );
    let made = a.ok(
        "apply",
        json!({"plan_id":plan["plan_id"],"idempotency_key":"k-ue-0002"}),
    );
    let id = first_created(&made);
    let rc = made["data"]["ledger"]["receipt"]
        .as_str()
        .unwrap()
        .to_owned();
    let b = RecordingDoor::new(&core, agent("b"));
    let lp = b.ok(
        "plan",
        json!({"ops":[{"op":"link","from":other,"type":"relates","to":id}]}),
    );
    let lk = b.ok(
        "apply",
        json!({"plan_id":lp["plan_id"],"idempotency_key":"k-ue-0003"}),
    )["data"]["links_added"][0]
        .as_str()
        .unwrap()
        .to_owned();
    let (sc, err) = a.call("plan", json!({"ops":[{"op":"undo","receipt":rc}]}));
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "conflict", "{sc}");
    let text = sc.to_string();
    assert!(text.contains(&lk), "{sc}");
    assert!(text.contains("by b"), "{sc}");
    let next = sc["error"]["legal_next"].to_string();
    assert!(next.contains("unlink") && next.contains("undo"), "{sc}");
    // the link is still live and the item is not voided
    let g = a.ok("get", json!({"ids":[other], "view":"work"}));
    assert!(g.to_string().contains(&lk), "{g}");
}

/// FT-1004: the later-link check judges the session as well as the agent:
/// the same agent in another session made the link, so the undo of the
/// create is refused naming that link, and the link stays.
#[test]
fn the_same_agents_other_session_link_refuses_the_undo_of_a_create() {
    let core = core_of(rich_schema());
    let session = |n: &str| flynnos_mcp::Ident {
        actor: Some(flynnos_items::model::Actor {
            agent: "a".into(),
            session: n.into(),
        }),
        door: flynnos_sextant::Door::Local,
        scopes: None,
    };
    let s1 = RecordingDoor::new(&core, session("a-s1"));
    let s2 = RecordingDoor::new(&core, session("a-s2"));
    let other = s1.make_item("task", json!({"title":"beta","status":"todo"}), "k-uf-0001");
    let plan = s1.ok(
        "plan",
        json!({"ops":[{"op":"create","kind":"task","fields":{"title":"alpha","status":"todo"}}]}),
    );
    let made = s1.ok(
        "apply",
        json!({"plan_id":plan["plan_id"],"idempotency_key":"k-uf-0002"}),
    );
    let id = first_created(&made);
    let rc = made["data"]["ledger"]["receipt"]
        .as_str()
        .unwrap()
        .to_owned();
    let lp = s2.ok(
        "plan",
        json!({"ops":[{"op":"link","from":other,"type":"relates","to":id}]}),
    );
    let lk = s2.ok(
        "apply",
        json!({"plan_id":lp["plan_id"],"idempotency_key":"k-uf-0003"}),
    )["data"]["links_added"][0]
        .as_str()
        .unwrap()
        .to_owned();
    let (sc, err) = s1.call("plan", json!({"ops":[{"op":"undo","receipt":rc}]}));
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "conflict", "{sc}");
    assert!(sc.to_string().contains(&lk), "{sc}");
    let g = s1.ok("get", json!({"ids":[other], "view":"work"}));
    assert!(g.to_string().contains(&lk), "{g}");
}
