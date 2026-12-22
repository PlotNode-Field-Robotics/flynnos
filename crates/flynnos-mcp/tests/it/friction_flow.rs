//! The plan/apply flow friction batch (FT-395, FT-391, FT-388, FT-385, FT-357)
//! through the MCP surface, on the tickets plugin. Synthetic data only.

use disc_store_file::MemStore;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_tron::{Done, OwnerProof, OwnerVerifier, Principal, Tron, TronConfig};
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

struct Verifier;
impl OwnerVerifier for Verifier {
    fn verify(&self, session: &str, p: &OwnerProof) -> bool {
        p.key_id == "owner-key" && p.signature == b"ok" && p.signed == session.as_bytes()
    }
}

/// A core whose model already has the area `home`, added by the owner (only
/// the owner adds a top-level category, TK-010).
fn core_with_home_area() -> Core<MemStore> {
    let zone = HomeZone::default();
    let z = zone.clone();
    let plugins = flynnos_tickets::default_plugins(Arc::new(move |ms| z.date(ms))).unwrap();
    let tron = Tron::boot(
        MemStore::new(),
        plugins,
        TronConfig {
            owner_verifier: Some(Arc::new(Verifier)),
            exporter: None,
            devices: None,
        },
        Arc::new(ManualClock::new(1_796_472_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let cli = Principal::cli("owner", "cli-1");
    let proof = OwnerProof {
        key_id: "owner-key".into(),
        signed: b"cli-1".to_vec(),
        signature: b"ok".to_vec(),
    };
    let owner = tron.owner(&cli, &proof).expect("a valid proof");
    let p = tron
        .plan(
            &owner,
            &json!([{"op":"add_category","code":"home","label":"Home"}]),
            None,
        )
        .unwrap();
    assert!(matches!(
        tron.apply(&owner, p.n, "k-fl-0090"),
        Ok(Done::Applied(_))
    ));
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
            agent: "claude".into(),
            session: "s1".into(),
        }),
        door: flynnos_sextant::Door::Local,
        scopes: None,
    }
}

fn call(c: &Core<MemStore>, name: &str, args: Value) -> (Value, bool) {
    let r = c.call(name, args.as_object().cloned(), &who());
    (
        r.structured_content.clone().unwrap_or(Value::Null),
        r.is_error.unwrap_or(false),
    )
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

fn status_of(c: &Core<MemStore>, id: &str) -> Value {
    let g = ok(c, "get", json!({"ids":[id]}));
    g["items"][0]["fields"]["status"].clone()
}

fn v_of(c: &Core<MemStore>, id: &str) -> Value {
    ok(c, "get", json!({"ids":[id]}))["items"][0]["v"].clone()
}

/// FT-395: update then close on one item, the close carries no version.
#[test]
fn a_later_op_on_the_same_item_needs_no_version() {
    let c = core();
    ok(
        &c,
        "apply",
        json!({"ops":[{"op":"capture","subject":"one"}],"idempotency_key":"k-fl-0001"}),
    );
    let v = v_of(&c, "FT-1");
    let p = ok(
        &c,
        "plan",
        json!({"ops":[
            {"op":"update","id":"FT-1","expected_version":v,"set":{"priority":"high"}},
            {"op":"close","id":"FT-1","resolution":"dropped"}
        ]}),
    );
    ok(
        &c,
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"k-fl-0002"}),
    );
    assert_eq!(status_of(&c, "FT-1"), json!("dropped"));
    // a wrong version on the later op is refused and names the right one
    ok(
        &c,
        "apply",
        json!({"ops":[{"op":"capture","subject":"two"}],"idempotency_key":"k-fl-0003"}),
    );
    let v = v_of(&c, "FT-2");
    let (r, err) = call(
        &c,
        "plan",
        json!({"ops":[
            {"op":"update","id":"FT-2","expected_version":v,"set":{"priority":"high"}},
            {"op":"close","id":"FT-2","expected_version":"v:99","resolution":"done"}
        ]}),
    );
    assert!(err, "{r}");
    let p = &r["error"]["problems"][0];
    assert_eq!(p["path"], json!("/ops/1/expected_version"), "{r}");
    assert!(p["fix"].as_str().unwrap().contains("omit expected_version"));
}

/// FT-391: capture takes a kind; an idea closes as done or dropped.
#[test]
fn capture_takes_a_kind_and_an_idea_closes_done_or_dropped() {
    let c = core();
    let r = ok(
        &c,
        "apply",
        json!({"ops":[
            {"op":"capture","subject":"crash on save","kind":"bug"},
            {"op":"capture","subject":"plain idea"},
            {"op":"capture","subject":"a chore","kind":"chore"},
            {"op":"capture","subject":"idea two","kind":"idea"}
        ],"idempotency_key":"k-fl-0010"}),
    );
    assert_eq!(r["data"]["created_ids"].as_array().unwrap().len(), 4);
    let g = ok(&c, "get", json!({"ids":["FT-1","FT-2","FT-3","FT-4"]}));
    let kinds: Vec<&str> = g["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["bug", "idea", "chore", "idea"], "{g}");
    // a kind a capture cannot make is refused, naming the choices
    let (r, err) = call(
        &c,
        "apply",
        json!({"ops":[{"op":"capture","subject":"x","kind":"epic"}],"idempotency_key":"k-fl-0011"}),
    );
    assert!(err);
    let fix = r["error"]["problems"][0]["fix"].as_str().unwrap_or("");
    assert!(fix.contains("bug") && fix.contains("idea"), "{r}");
    // close: a bug is fixed, an idea done (promoted) or dropped
    let (v1, v2, v4) = (v_of(&c, "FT-1"), v_of(&c, "FT-2"), v_of(&c, "FT-4"));
    plan_apply(
        &c,
        json!([
            {"op":"close","id":"FT-1","expected_version":v1,"resolution":"done"},
            {"op":"close","id":"FT-2","expected_version":v2,"resolution":"done"},
            {"op":"close","id":"FT-4","expected_version":v4,"resolution":"dropped"}
        ]),
        "k-fl-0012",
    );
    assert_eq!(status_of(&c, "FT-1"), json!("fixed"));
    assert_eq!(status_of(&c, "FT-2"), json!("promoted"));
    assert_eq!(status_of(&c, "FT-4"), json!("dropped"));
}

/// FT-447: capture takes category and priority, validated like create
/// (the category must be a live one, TK-005), and still applies without a
/// plan.
#[test]
fn capture_takes_category_and_priority() {
    let c = core_with_home_area();
    ok(
        &c,
        "apply",
        json!({"ops":[{"op":"capture","subject":"a","category":"home","priority":"high"}],"idempotency_key":"k-fl-0020"}),
    );
    // the summary view shows only subject and status; full shows every field
    let g = ok(&c, "get", json!({"ids":["FT-1"],"view":"full"}));
    assert_eq!(g["items"][0]["fields"]["category"], json!("home"), "{g}");
    assert_eq!(g["items"][0]["fields"]["priority"], json!("high"), "{g}");
    let (r, err) = call(
        &c,
        "apply",
        json!({"ops":[{"op":"capture","subject":"b","priority":"urgentish"}],"idempotency_key":"k-fl-0021"}),
    );
    assert!(err, "{r}");
    let (r, err) = call(
        &c,
        "apply",
        json!({"ops":[{"op":"capture","subject":"c","category":"Not A Code"}],"idempotency_key":"k-fl-0022"}),
    );
    assert!(err, "{r}");
    // a well-formed code that is not in @categories is refused too
    let (r, err) = call(
        &c,
        "apply",
        json!({"ops":[{"op":"capture","subject":"d","category":"garden"}],"idempotency_key":"k-fl-0023"}),
    );
    assert!(err, "{r}");
}

/// FT-388: the refusal of an inline create carries the exact plan call.
#[test]
fn an_inline_create_refusal_carries_the_plan_call() {
    let c = core();
    let ops = json!([{"op":"create","kind":"task","fields":{"subject":"a task"}}]);
    let (r, err) = call(
        &c,
        "apply",
        json!({"ops": ops, "idempotency_key": "k-fl-0020"}),
    );
    assert!(err);
    assert_eq!(r["error"]["code"], json!("not_supported"), "{r}");
    let next = &r["error"]["legal_next"][0];
    assert_eq!(next["tool"], json!("plan"), "{r}");
    assert_eq!(next["args"]["ops"], ops);
    // the call it names works as sent
    ok(&c, "plan", next["args"].clone());
}

/// FT-385: an integer argument sent as digits is read; other strings say
/// "a number" and name the argument.
#[test]
fn integer_arguments_may_be_digit_strings() {
    let c = core();
    let (b, err) = call(&c, "brief", json!({"limit":"3"}));
    assert!(!err, "{b}");
    let (r, err) = call(&c, "history", json!({"limit":"5"}));
    assert!(!err, "{r}");
    let (r, err) = call(&c, "history", json!({"limit":"five"}));
    assert!(err);
    let e = &r["error"]["argument_errors"][0];
    assert_eq!(e["argument"], json!("/limit"), "{r}");
    assert!(e["message"].as_str().unwrap().contains("a number"), "{r}");
}

/// FT-357: a claimed edit is claim, plan with the claim, apply and release.
#[test]
fn apply_can_release_the_claim_it_was_planned_under() {
    let c = core();
    ok(
        &c,
        "apply",
        json!({"ops":[{"op":"capture","subject":"held"}],"idempotency_key":"k-fl-0030"}),
    );
    let cl = ok(
        &c,
        "claim",
        json!({"ids":["FT-1"],"idempotency_key":"k-fl-0031"}),
    );
    let token = cl["data"]["token"].as_str().unwrap().to_owned();
    let claim = json!({"id":"cl-1","token":token});
    let v = v_of(&c, "FT-1");
    let p = ok(
        &c,
        "plan",
        json!({"ops":[{"op":"update","id":"FT-1","expected_version":v,"set":{"priority":"high"}}],"claim":claim}),
    );
    // release_after with a plan made without a claim is refused before
    // anything is written
    ok(
        &c,
        "apply",
        json!({"ops":[{"op":"capture","subject":"free"}],"idempotency_key":"k-fl-0034"}),
    );
    let v2 = v_of(&c, "FT-2");
    let free = ok(
        &c,
        "plan",
        json!({"ops":[{"op":"update","id":"FT-2","expected_version":v2,"set":{"priority":"high"}}]}),
    );
    let (_, err) = call(
        &c,
        "apply",
        json!({"plan_id":free["plan_id"],"release_after":true,"idempotency_key":"k-fl-0032"}),
    );
    assert!(err);
    // FT-1062: a plan made with a claim carries it; the call names none
    let r = ok(
        &c,
        "apply",
        json!({"plan_id":p["plan_id"],"release_after":true,"idempotency_key":"k-fl-0033"}),
    );
    assert_eq!(r["data"]["released"]["claim"], json!("cl-1"), "{r}");
    // the claim is gone: another agent can write the item now
    let other = Ident {
        actor: Some(Actor {
            agent: "other".into(),
            session: "s2".into(),
        }),
        door: flynnos_sextant::Door::Local,
        scopes: None,
    };
    let v = v_of(&c, "FT-1");
    let r = c.call(
        "plan",
        json!({"ops":[{"op":"update","id":"FT-1","expected_version":v,"set":{"priority":"low"}}]})
            .as_object()
            .cloned(),
        &other,
    );
    assert_ne!(r.is_error, Some(true), "{:?}", r.structured_content);
}

/// FT-992: a category is its code and label in find rows; get @categories
/// narrows each row to the fields asked for.
#[test]
fn a_category_summary_is_its_code_and_label() {
    let c = core_with_home_area();
    let g = ok(
        &c,
        "get",
        json!({"ids":["@categories"],"fields":["code","label"]}),
    );
    let rows = g["items"][0]["fields"]["categories"].as_array().unwrap();
    assert!(!rows.is_empty(), "{g}");
    for r in rows {
        let keys: Vec<&String> = r.as_object().unwrap().keys().collect();
        assert!(keys.iter().all(|k| *k == "code" || *k == "label"), "{r}");
        assert!(keys.len() == 2, "{r}");
    }
    let f = ok(&c, "find", json!({"queries":[{"kinds":["category"]}]}));
    let rows = f["results"][0]["rows"].as_array().unwrap();
    assert!(!rows.is_empty(), "{f}");
    for r in rows {
        assert_eq!(r["code"], "home", "{r}");
        assert_eq!(r["label"], "Home", "{r}");
    }
}
