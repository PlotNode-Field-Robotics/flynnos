//! The claim, release and history friction batch (MCP friction batch 2)
//! through the MCP surface, on the test schema. Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

fn v_of(d: &RecordingDoor<'_>, id: &str) -> String {
    d.ok("get", json!({"ids":[id]}))["items"][0]["v"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// One item at v:3: created, then two updates.
fn item_at_v3(d: &RecordingDoor<'_>, key: &str) -> String {
    let id = d.make_item(
        "task",
        json!({"title":"alpha","status":"todo","priority":2}),
        &format!("{key}-mk"),
    );
    for (n, p) in [(1, 3), (2, 4)] {
        let v = v_of(d, &id);
        d.ok(
            "apply",
            json!({"ops":[{"op":"update","id":id,"expected_version":v,"set":{"priority":p}}],
                "idempotency_key":format!("{key}-up{n}")}),
        );
    }
    assert_eq!(v_of(d, &id), "v:3");
    id
}

/// FT-629: a claim's write result shows the item's own version under
/// `version` (the one a later write sends as expected_version), and the
/// claim generation apart, under `generation`.
#[test]
fn a_claim_result_shows_the_item_version_not_the_generation() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = item_at_v3(&a, "k-fc-0001");
    let c1 = a.ok(
        "claim",
        json!({"ids":[id],"ttl_s":60,"idempotency_key":"k-fc-0002"}),
    );
    assert_eq!(c1["mws"]["items"][0]["id"], json!(id));
    assert_eq!(c1["mws"]["items"][0]["version"], "v:3", "{c1}");
    assert_eq!(c1["mws"]["items"][0]["generation"], 1, "{c1}");
    assert_eq!(c1["data"]["generations"][&id], 1);
    // a second claim moves the generation on, never the version
    a.ok(
        "release",
        json!({"disposition":"done","claim":c1["data"]["claim"],"token":c1["data"]["token"],"idempotency_key":"k-fc-0003"}),
    );
    let c2 = a.ok(
        "claim",
        json!({"ids":[id],"ttl_s":60,"idempotency_key":"k-fc-0004"}),
    );
    assert_eq!(c2["mws"]["items"][0]["version"], "v:3", "{c2}");
    assert_eq!(c2["mws"]["items"][0]["generation"], 2, "{c2}");
    // the version it shows is the one a guarded write takes
    a.ok(
        "apply",
        json!({"ops":[{"op":"update","id":id,"expected_version":c2["mws"]["items"][0]["version"],"set":{"priority":1}}],
            "claim":{"id":c2["data"]["claim"],"token":c2["data"]["token"]},
            "idempotency_key":"k-fc-0005"}),
    );
}

/// FT-468: a write that sends the claim generation as expected_version is
/// told so, and pointed at the item's own version.
#[test]
fn a_generation_sent_as_a_version_is_named_in_the_conflict() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = item_at_v3(&a, "k-fc-0101");
    let c1 = a.ok(
        "claim",
        json!({"ids":[id],"ttl_s":60,"idempotency_key":"k-fc-0102"}),
    );
    a.ok(
        "release",
        json!({"disposition":"done","claim":c1["data"]["claim"],"token":c1["data"]["token"],"idempotency_key":"k-fc-0103"}),
    );
    let c2 = a.ok(
        "claim",
        json!({"ids":[id],"ttl_s":60,"idempotency_key":"k-fc-0104"}),
    );
    assert_eq!(c2["data"]["generations"][&id], 2);
    // the mix-up: generation 2 sent as v:2 while the item is at v:3
    let (sc, err) = a.call(
        "plan",
        json!({"ops":[{"op":"update","id":id,"expected_version":"v:2","set":{"priority":1}}],
            "claim":{"id":c2["data"]["claim"],"token":c2["data"]["token"]}}),
    );
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "conflict");
    let hint = sc["error"]["conflicts"][0]["hint"].as_str().unwrap_or("");
    assert!(hint.contains("claim generation"), "{sc}");
    assert!(hint.contains("v:3"), "{sc}");
    let next = &sc["error"]["legal_next"][0];
    assert_eq!(next["tool"], "plan", "{sc}");
    assert!(next["why"].as_str().unwrap().contains("v:3"), "{sc}");
    // an ordinary stale version (not the generation) gets no such hint
    let (sc, _) = a.call(
        "plan",
        json!({"ops":[{"op":"update","id":id,"expected_version":"v:1","set":{"priority":1}}],
            "claim":{"id":c2["data"]["claim"],"token":c2["data"]["token"]}}),
    );
    assert_eq!(sc["error"]["code"], "conflict");
    assert!(sc["error"]["conflicts"][0].get("hint").is_none(), "{sc}");
}

/// FT-595: an inline apply to a claimed item says when the lock ends in the
/// home zone and in seconds, as plan does, not in epoch milliseconds.
#[test]
fn an_inline_apply_lock_says_t_local_and_seconds_left() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let b = RecordingDoor::new(&core, agent("b"));
    let id = item_at_v3(&a, "k-fc-0201");
    a.ok(
        "claim",
        json!({"ids":[id],"ttl_s":600,"idempotency_key":"k-fc-0202"}),
    );
    let op = json!([{"op":"update","id":id,"expected_version":"v:3","set":{"priority":1}}]);
    let (pl, err) = b.call("plan", json!({"ops":op}));
    assert!(err);
    let (ap, err) = b.call("apply", json!({"ops":op,"idempotency_key":"k-fc-0203"}));
    assert!(err, "{ap}");
    assert_eq!(ap["error"]["code"], "locked", "{ap}");
    let p = &ap["error"]["problems"][0];
    assert!(p["t_local"].is_string(), "{ap}");
    assert_eq!(p["seconds_left"], 600, "{ap}");
    let m = p["message"].as_str().unwrap();
    assert!(!m.contains(" ms "), "{m}");
    assert!(m.contains("600 s left"), "{m}");
    // the same words as plan
    assert_eq!(pl["error"]["problems"][0]["message"], p["message"]);
}

/// FT-596: writing to an item your own session holds, without the claim,
/// says "pass your claim", not "wait or ask the holder". Someone else's
/// lock keeps the old advice.
#[test]
fn your_own_lock_says_pass_your_claim() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let b = RecordingDoor::new(&core, agent("b"));
    let id = item_at_v3(&a, "k-fc-0301");
    let c = a.ok(
        "claim",
        json!({"ids":[id],"ttl_s":600,"idempotency_key":"k-fc-0302"}),
    );
    let cl = c["data"]["claim"].as_str().unwrap().to_owned();
    let op = json!([{"op":"update","id":id,"expected_version":"v:3","set":{"priority":1}}]);
    // plan without the claim
    let (sc, err) = a.call("plan", json!({"ops":op}));
    assert!(err);
    assert_eq!(sc["error"]["code"], "locked");
    let p = &sc["error"]["problems"][0];
    assert_eq!(p["yours"], true, "{sc}");
    assert!(p["fix"].as_str().unwrap().contains(&cl), "{sc}");
    let next = &sc["error"]["legal_next"][0];
    assert_eq!(next["tool"], "plan", "{sc}");
    assert_eq!(next["args"]["claim"]["id"], json!(cl), "{sc}");
    assert!(
        !sc["error"]["legal_next"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["owner_only"] == true),
        "{sc}"
    );
    // one inline update takes the claim on apply itself
    let (sc, err) = a.call("apply", json!({"ops":op,"idempotency_key":"k-fc-0303"}));
    assert!(err);
    assert_eq!(sc["error"]["legal_next"][0]["tool"], "apply", "{sc}");
    assert_eq!(
        sc["error"]["legal_next"][0]["args"]["claim"]["id"],
        json!(cl),
        "{sc}"
    );
    // the advice works: the same update with the claim goes through
    a.ok(
        "apply",
        json!({"ops":op,"claim":{"id":cl,"token":c["data"]["token"]},"idempotency_key":"k-fc-0304"}),
    );
    // someone else's lock: no "yours", the wait-or-ask advice stays
    let op = json!([{"op":"update","id":id,"expected_version":"v:4","set":{"priority":2}}]);
    let (sc, err) = b.call("plan", json!({"ops":op}));
    assert!(err);
    assert_eq!(sc["error"]["code"], "locked");
    assert!(sc["error"]["problems"][0].get("yours").is_none(), "{sc}");
    assert_eq!(sc["error"]["legal_next"][0]["tool"], "get", "{sc}");
}

/// FT-594: a release of your own claim with a wrong or missing token says
/// how the holder fixes it itself, owner last; one problem shape for one
/// claim and for many.
#[test]
fn a_bad_token_on_your_own_release_says_how_to_fix_it() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let b = RecordingDoor::new(&core, agent("b"));
    let id = item_at_v3(&a, "k-fc-0401");
    let claim_args = json!({"ids":[id],"ttl_s":600,"idempotency_key":"k-fc-0402"});
    let c = a.ok("claim", claim_args.clone());
    let cl = c["data"]["claim"].as_str().unwrap().to_owned();
    for (args, path) in [
        (
            json!({"claim":cl,"token":"deadbeef","disposition":"done","idempotency_key":"k-fc-0403"}),
            "/token",
        ),
        (
            json!({"claim":cl,"disposition":"done","idempotency_key":"k-fc-0404"}),
            "/token",
        ),
        (
            json!({"claims":[{"claim":cl,"token":""}],"disposition":"done","idempotency_key":"k-fc-0405"}),
            "/claims/0",
        ),
    ] {
        let (sc, err) = a.call("release", args);
        assert!(err, "{sc}");
        assert_eq!(sc["error"]["code"], "not_permitted", "{sc}");
        let p = &sc["error"]["problems"][0];
        assert!(
            p["path"].as_str().unwrap().starts_with(path),
            "{path}: {sc}"
        );
        let next = sc["error"]["legal_next"].as_array().unwrap();
        assert_eq!(next[0]["tool"], "release", "{sc}");
        assert_eq!(next[0]["args"]["claim"], json!(cl), "{sc}");
        assert_eq!(next[1]["tool"], "claim", "{sc}");
        assert_eq!(next[1]["args"]["ids"], json!([id]), "{sc}");
        assert_eq!(next.last().unwrap()["owner_only"], true, "{sc}");
    }
    // the advice works: the claim call again returns the token
    let again = a.ok("claim", claim_args);
    assert_eq!(again["data"]["token"], c["data"]["token"], "{again}");
    // someone else's claim: only the owner can help
    let (sc, err) = b.call(
        "release",
        json!({"disposition":"done","claim":cl,"token":"deadbeef","idempotency_key":"k-fc-0406"}),
    );
    assert!(err);
    assert!(sc["error"].get("yours").is_none(), "{sc}");
    assert_eq!(sc["error"]["legal_next"][0]["owner_only"], true, "{sc}");
    a.ok(
        "release",
        json!({"disposition":"done","claim":cl,"token":c["data"]["token"],"idempotency_key":"k-fc-0407"}),
    );
}

/// The same agent as `agent(n)`, on another session.
fn other_session(n: &str) -> flynnos_mcp::Ident {
    let mut w = agent(n);
    if let Some(a) = w.actor.as_mut() {
        a.session = format!("{n}-other");
    }
    w
}

/// FT-628: a plan applied from another session of the same agent says the
/// session does not match (and that the plan is still there), not "never
/// made, already used, or the server restarted". Another agent is told
/// nothing new.
#[test]
fn a_plan_from_another_session_names_the_mismatch() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let a2 = RecordingDoor::new(&core, other_session("a"));
    let b = RecordingDoor::new(&core, agent("b"));
    let id = item_at_v3(&a, "k-fc-0501");
    let p = a.ok(
        "plan",
        json!({"ops":[{"op":"update","id":id,"expected_version":"v:3","set":{"priority":1}}]}),
    );
    let (sc, err) = a2.call(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"k-fc-0502"}),
    );
    assert!(err);
    assert_eq!(sc["error"]["code"], "plan_not_found");
    assert_eq!(sc["error"]["cause"], "other_session", "{sc}");
    let m = sc["error"]["message"].as_str().unwrap();
    assert!(m.contains("another session"), "{m}");
    assert!(!m.contains("restarted"), "{m}");
    assert_eq!(sc["error"]["legal_next"][0]["tool"], "apply", "{sc}");
    // another agent: the plain answer, nothing about the plan
    let (sc, err) = b.call(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"k-fc-0503"}),
    );
    assert!(err);
    assert_eq!(sc["error"]["code"], "plan_not_found");
    assert!(sc["error"].get("cause").is_none(), "{sc}");
    // the plan was alive the whole time: its own session applies it
    a.ok(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"k-fc-0504"}),
    );
    // used up: its own agent is told it was applied (FT-945), never that
    // it is in another session
    let (sc, _) = a2.call(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"k-fc-0505"}),
    );
    assert_eq!(sc["error"]["cause"], "applied", "{sc}");
    // another agent still gets the plain answer
    let (sc, _) = b.call(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"k-fc-0506"}),
    );
    assert!(sc["error"].get("cause").is_none(), "{sc}");
}

/// FT-598, then FT-767: history shows claims and releases, and a holder's
/// release reason is read back there; the tool text says so.
#[test]
fn history_and_release_say_what_history_shows() {
    let defs = flynnos_mcp::tools::catalog();
    let def = |n: &str| defs.iter().find(|d| d.name == n).unwrap();
    let reason = def("release").schema["properties"]["reason"]["description"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(reason.contains("history"), "{reason}");
    assert!(
        def("history")
            .description
            .contains("Claims and releases show with their notes and reasons"),
    );
    // and it is so: a claim and a release with a reason add two rows
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = item_at_v3(&a, "k-fc-0601");
    let before = a.ok("history", json!({"id":id}))["total"].as_u64().unwrap();
    let c = a.ok(
        "claim",
        json!({"ids":[id],"ttl_s":60,"idempotency_key":"k-fc-0602"}),
    );
    a.ok(
        "release",
        json!({"disposition":"done","claim":c["data"]["claim"],"token":c["data"]["token"],"reason":"done","idempotency_key":"k-fc-0603"}),
    );
    let h = a.ok("history", json!({"id":id}));
    assert_eq!(h["total"].as_u64().unwrap(), before + 2, "{h}");
    assert_eq!(h["entries"][0]["op"], "release", "{h}");
    assert_eq!(h["entries"][0]["reasons"], json!(["[done] done"]), "{h}");
    assert_eq!(h["entries"][1]["op"], "claim", "{h}");
}
