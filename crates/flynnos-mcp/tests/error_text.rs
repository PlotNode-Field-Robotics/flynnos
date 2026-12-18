//! Error text and hints (FT-353, FT-354, FT-355, FT-358): the closest legal
//! value, one problem per cause, rule codes beside the message, an undo hint
//! only where undo works, and a `legal_next` that names the call. Synthetic
//! data only.

use disc_store_file::MemStore;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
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

fn ident(agent: &str, session: &str) -> Ident {
    Ident {
        actor: Some(Actor {
            agent: agent.into(),
            session: session.into(),
        }),
        door: flynnos_sextant::Door::Local,
        scopes: None,
    }
}

fn call_as(c: &Core<MemStore>, who: &Ident, name: &str, args: Value) -> (Value, bool) {
    let r = c.call(name, args.as_object().cloned(), who);
    (
        r.structured_content.clone().unwrap_or(Value::Null),
        r.is_error.unwrap_or(false),
    )
}

fn call(c: &Core<MemStore>, name: &str, args: Value) -> (Value, bool) {
    call_as(c, &ident("claude", "s1"), name, args)
}

fn ok(c: &Core<MemStore>, name: &str, args: Value) -> Value {
    let (sc, err) = call(c, name, args.clone());
    assert!(!err, "{name} {args} failed: {sc}");
    sc
}

fn plan_apply(c: &Core<MemStore>, ops: Value, key: &str) -> Value {
    let p = ok(c, "plan", json!({"ops": ops}));
    ok(
        c,
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": key}),
    )
}

/// The error object of a refused find: the whole call's, or the first
/// query's.
fn find_error(sc: &Value) -> Value {
    if sc["error"].is_object() {
        sc["error"].clone()
    } else {
        sc["results"][0]["error"].clone()
    }
}

fn seed(c: &Core<MemStore>, n: usize) {
    let ops: Vec<Value> = (0..n)
        .map(|i| json!({"op":"capture","subject":format!("idea {i}")}))
        .collect();
    ok(
        c,
        "apply",
        json!({"ops": ops, "idempotency_key": "k-seed-0001"}),
    );
}

/// FT-353: a bad enum value gets the closest legal value as its fix.
#[test]
fn enum_fixes_name_the_closest_value() {
    let c = core();
    let (r, err) = call(
        &c,
        "plan",
        json!({"ops":[{"op":"create","kind":"bug","fields":{"subject":"x","status":"fixin","priority":"extreme"}}]}),
    );
    assert!(err, "{r}");
    let problems = r["error"]["problems"].as_array().unwrap();
    let fix_at = |end: &str| {
        problems
            .iter()
            .find(|p| p["path"].as_str().is_some_and(|s| s.ends_with(end)))
            .and_then(|p| p["fix"].as_str())
            .unwrap_or_default()
            .to_owned()
    };
    assert!(fix_at("status").contains("fixing"), "{r}");
    assert!(fix_at("priority").contains("urgent"), "{r}");
    // and its legal_next says to send the plan again with that fix
    let next = &r["error"]["legal_next"][0];
    assert_eq!(next["tool"], json!("plan"), "{r}");
    assert!(next["why"].as_str().unwrap().contains("use \""), "{r}");
}

/// FT-353: one bad operator is one problem, not one per item.
#[test]
fn a_bad_filter_operator_is_reported_once() {
    let c = core();
    seed(&c, 5);
    let (sc, err) = call(
        &c,
        "find",
        json!({"queries":[{"filter":{"subject":{"bogus":"x"}}}]}),
    );
    let e = find_error(&sc);
    assert!(err || e.is_object(), "{sc}");
    let errs = e["argument_errors"].as_array().unwrap();
    assert_eq!(errs.len(), 1, "{sc}");
    assert!(
        errs[0]["message"].as_str().unwrap().contains("bogus"),
        "{sc}"
    );
}

/// FT-353: the unknown-key error lists the fields of the queried kinds, or
/// the ticket fields without a kind, not every model's (a key near none:
/// a near one is named alone, FT-573).
#[test]
fn unknown_filter_key_lists_only_the_queried_fields() {
    let c = core();
    let keys_of = |q: Value| -> Vec<String> {
        let (sc, _) = call(&c, "find", json!({"queries":[q]}));
        let e = find_error(&sc);
        let m = e["argument_errors"][0]["message"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(m.contains("unknown filter key qqqqqqq"), "{sc}");
        m.split("keys: ")
            .nth(1)
            .unwrap()
            .split(", ")
            .map(str::to_owned)
            .collect()
    };
    let bug = keys_of(json!({"kinds":["bug"],"filter":{"qqqqqqq":1}}));
    assert!(bug.contains(&"severity".to_owned()), "{bug:?}");
    assert!(bug.contains(&"status".to_owned()), "{bug:?}");
    assert!(!bug.contains(&"vendor".to_owned()), "{bug:?}");
    let any = keys_of(json!({"filter":{"qqqqqqq":1}}));
    assert!(any.contains(&"vendor".to_owned()), "{any:?}");
    assert!(!any.contains(&"label".to_owned()), "{any:?}");
    assert!(any.len() > bug.len(), "{} vs {}", any.len(), bug.len());
}

/// FT-353: a missing label is one error.
#[test]
fn add_category_without_a_label_is_one_problem() {
    let c = core();
    let (r, err) = call(
        &c,
        "plan",
        json!({"ops":[{"op":"add_category","code":"home.solar"}]}),
    );
    assert!(err, "{r}");
    let problems = r["error"]["problems"].as_array().unwrap();
    assert_eq!(problems.len(), 1, "{r}");
    assert!(
        problems[0]["path"].as_str().unwrap().ends_with("/label"),
        "{r}"
    );
}

/// FT-353: the rule id and its GEM page are fields, not part of the message.
#[test]
fn rule_codes_are_beside_the_message_not_in_it() {
    let c = core();
    let (r, err) = call(
        &c,
        "plan",
        json!({"ops":[{"op":"add_category","code":"home","label":"Home"}]}),
    );
    assert!(err, "{r}");
    assert_eq!(r["error"]["code"], json!("not_permitted"), "{r}");
    let p = &r["error"]["problems"][0];
    assert_eq!(p["rule"], json!("TK-010"), "{r}");
    assert_eq!(p["gem"], json!("rules/TK-010"), "{r}");
    let message = p["message"].as_str().unwrap();
    assert!(
        !message.contains("CLU") && !message.contains("TK-010"),
        "{message}"
    );
    assert!(!p["fix"].as_str().unwrap_or("").contains("GEM"), "{r}");
    assert!(
        !r["error"]["message"].as_str().unwrap().contains("CLU"),
        "{r}"
    );
    // a hint is always there
    assert!(r["error"]["legal_next"][0]["why"].is_string(), "{r}");
}

/// FT-354: undo is offered only where it can work; an undo's history rows
/// name the receipt they undid.
#[test]
fn undo_is_offered_only_where_it_works() {
    let c = core();
    let made = plan_apply(
        &c,
        json!([{"op":"capture","subject":"a thing"}]),
        "k-undo-0001",
    );
    // FT-1063: undo voids what a receipt created, so a create offers it
    assert_eq!(made["data"]["undo"]["op"], json!("undo"), "{made}");
    let upd = plan_apply(
        &c,
        json!([{"op":"update","id":"FT-1","expected_version":"v:1","set":{"priority":"high"}}]),
        "k-undo-0002",
    );
    let hint = upd["data"]["undo"].clone();
    assert_eq!(hint["op"], json!("undo"), "{upd}");
    let rc = hint["receipt"].as_str().unwrap().to_owned();
    plan_apply(&c, json!([{"op":"undo","receipt":rc}]), "k-undo-0003");
    let h = ok(&c, "history", json!({"id":"FT-1"}));
    let text = h.to_string();
    assert!(text.contains(&format!("\"undoes\":\"{rc}\"")), "{h}");
    // the create's own undo works: it voids the item
    let second = plan_apply(
        &c,
        json!([{"op":"capture","subject":"another thing"}]),
        "k-undo-0005",
    );
    let made_rc = second["data"]["undo"]["receipt"]
        .as_str()
        .unwrap()
        .to_owned();
    plan_apply(&c, json!([{"op":"undo","receipt":made_rc}]), "k-undo-0006");
    // a void is offered undo now (FT-1003)
    let v = ok(&c, "get", json!({"ids":["FT-1"]}))["items"][0]["v"].clone();
    let gone = plan_apply(
        &c,
        json!([{"op":"void","id":"FT-1","expected_version":v,"reason":"test"}]),
        "k-undo-0004",
    );
    assert!(gone["data"].get("undo").is_some(), "{gone}");
}

/// FT-355: a refusal's `legal_next` names a tool and does not send a
/// comment to `plan`.
#[test]
fn refusals_name_the_call_that_fixes_them() {
    let c = core();
    let (r, err) = call(
        &c,
        "comment",
        json!({"id":"FT-99","body":"hi","idempotency_key":"k-cmt-00001"}),
    );
    assert!(err, "{r}");
    let next = r["error"]["legal_next"].as_array().unwrap();
    assert!(!next.is_empty(), "{r}");
    assert!(next.iter().all(|n| n["why"].is_string()), "{r}");
    assert!(next.iter().all(|n| n["tool"] != json!("plan")), "{r}");
    // an invalid argument is no longer an empty list
    let (r, err) = call(
        &c,
        "comment",
        json!({"id":"FT-1","idempotency_key":"k-cmt-00002"}),
    );
    assert!(err, "{r}");
    assert_eq!(r["error"]["legal_next"][0]["tool"], json!("comment"), "{r}");
}

/// FT-358: `not_found` keeps the prefix, a lock says when it ends in the
/// home zone and in seconds, a claim's version is `v:1`.
#[test]
fn output_nits_are_fixed() {
    let c = core();
    let (r, err) = call(&c, "get", json!({"ids":["FT-999"]}));
    assert!(err, "{r}");
    assert_eq!(
        r["error"]["not_found"][0],
        json!("FT-999 (no such item)"),
        "{r}"
    );
    seed(&c, 1);
    let claimed = ok(
        &c,
        "claim",
        json!({"ids":["FT-1"],"idempotency_key":"k-claim-0001"}),
    );
    assert_eq!(
        claimed["mws"]["items"][0]["version"],
        json!("v:1"),
        "{claimed}"
    );
    let other = ident("grok", "s2");
    let (r, err) = call_as(
        &c,
        &other,
        "claim",
        json!({"ids":["FT-1"],"idempotency_key":"k-claim-0002"}),
    );
    assert!(err, "{r}");
    let held = &r["error"]["held_by"];
    assert!(held["t_local"].is_string(), "{r}");
    let left = held["seconds_left"].as_i64().unwrap();
    assert!(left > 0 && left <= 900, "{r}");
    assert!(held["expires_ms"].is_i64(), "{r}");
    let p0 = &r["error"]["problems"][0];
    assert_eq!(p0["holder"], json!("claude"), "{r}");
    assert!(p0["seconds_left"].is_i64(), "{r}");
    let (r, err) = call_as(
        &c,
        &other,
        "plan",
        json!({"ops":[{"op":"update","id":"FT-1","expected_version":"v:1","set":{"priority":"high"}}]}),
    );
    assert!(err, "{r}");
    let m = r["error"]["problems"][0]["message"].as_str().unwrap();
    assert!(m.contains(" s left)") && !m.contains(" ms ("), "{m}");
}

/// FT-1078: a kind with the wrong case or a stray space names the kind it
/// meant, and the flat fields are not reported as a second problem.
#[test]
fn a_kind_slip_of_case_or_space_points_at_the_kind() {
    let c = core();
    for bad in ["Task", "task ", " TASK"] {
        let (r, err) = call(
            &c,
            "plan",
            json!({"ops":[{"op":"create","kind":bad,"subject":"synthetic"}]}),
        );
        assert!(err, "{r}");
        let ps = r["error"]["problems"].as_array().unwrap();
        assert_eq!(ps.len(), 1, "{r}");
        assert_eq!(ps[0]["path"], json!("/ops/0/kind"), "{r}");
        assert!(
            ps[0]["fix"].as_str().unwrap().contains("use \"task\""),
            "{r}"
        );
    }
}
