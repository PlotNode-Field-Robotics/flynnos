//! MCP friction (FT-336): one shape for capture and create (FT-797), the
//! common status words (FT-798), which door this is (FT-799), a brief at a
//! small budget (FT-800) and the tickets an actor touched today (FT-803).
//! Through the MCP surface on the tickets model. Synthetic data only.

use disc_store_file::MemStore;
use flynnos_devices::reach::{Carry, Raw, Reach};
use flynnos_items::View;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::brief::BriefCfg;
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_sextant::rules::{OwnerToken, Provenance, RuleRow, RuleSource, RuleStrength};
use flynnos_sextant::{Door, MemOpStore, Sextant, SextantConfig};
use flynnos_tron::{Tron, TronConfig};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// 2026-12-05T05:00 in the default home zone.
const T0: i64 = 1_796_472_000_000;

/// One safety rule and two others, synthetic text.
struct ThreeRules;

impl RuleSource for ThreeRules {
    fn rules(&self, _view: &View) -> Vec<RuleRow> {
        let owner = Provenance::Owner(OwnerToken::mint());
        let mk = |id: &str, s: RuleStrength, text: &str| {
            RuleRow::from_owner(&owner, id, s, "all", text, "F-1").expect("an owner rule builds")
        };
        vec![
            mk("RL-1", RuleStrength::Safety, "Never touch the test pump."),
            mk(
                "RL-2",
                RuleStrength::Should,
                "Prefer short names for every test fixture, and keep each one under twenty characters.",
            ),
            mk(
                "RL-3",
                RuleStrength::Must,
                "Close a test ticket when it is done.",
            ),
        ]
    }
}

struct World {
    core: Core<MemStore>,
    clock: Arc<ManualClock>,
}

fn world() -> World {
    world_with(|_| {})
}

fn world_with(tune: impl FnOnce(&mut BriefCfg)) -> World {
    world_with_reach(tune, None)
}

/// Devices that answer when their address is in `up`.
#[derive(Default)]
struct Fake {
    up: Mutex<Vec<String>>,
}

impl Carry for Fake {
    fn answers(&self, address: &str, _: u16) -> bool {
        self.up.lock().unwrap().iter().any(|a| a == address)
    }
    fn ssh(&self, _: &[String], _: &[u8], _: Duration) -> Result<Raw, String> {
        Err("no ssh in this test".into())
    }
}

fn world_with_reach(tune: impl FnOnce(&mut BriefCfg), reach: Option<Arc<Reach>>) -> World {
    let clock = Arc::new(ManualClock::new(T0));
    let zone = HomeZone::default();
    let z = zone.clone();
    let plugins = if reach.is_some() {
        flynnos_mcp::default_plugins(&zone).expect("the plugins load")
    } else {
        flynnos_tickets::default_plugins(Arc::new(move |ms| z.date(ms)))
            .expect("the tickets plugin loads")
    };
    let tron = Arc::new(
        Tron::boot(
            MemStore::new(),
            plugins,
            TronConfig::default(),
            clock.clone(),
            Arc::new(CounterRng::default()),
        )
        .expect("the kernel boots"),
    );
    let sx = Arc::new(
        Sextant::open(
            Box::new(MemOpStore::new(clock.clone())),
            clock.clone(),
            Arc::new(CounterRng::default()),
            SextantConfig::default(),
        )
        .expect("the sextant opens"),
    );
    let mut b = BriefCfg::default();
    b.principals = vec!["desk-a".into(), "desk-b".into()];
    b.rules = Arc::new(ThreeRules);
    tune(&mut b);
    let core = Core::new(
        tron,
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: zone,
        },
    )
    .with_sextant(sx)
    .with_brief_cfg(b);
    let core = match reach {
        Some(r) => core.with_reach(Some(r)),
        None => core,
    };
    World { core, clock }
}

fn who(agent: &str, door: Door) -> Ident {
    Ident {
        actor: Some(Actor {
            agent: agent.into(),
            session: format!("{agent}-conn"),
        }),
        door,
        scopes: None,
    }
}

fn call(c: &Core<MemStore>, w: &Ident, name: &str, args: Value) -> (Value, bool) {
    let r = c.call(name, args.as_object().cloned(), w);
    (
        r.structured_content.clone().unwrap_or(Value::Null),
        r.is_error.unwrap_or(false),
    )
}

fn ok(c: &Core<MemStore>, w: &Ident, name: &str, args: Value) -> Value {
    let (sc, err) = call(c, w, name, args.clone());
    assert!(!err, "{name} {args} failed: {sc}");
    sc
}

fn a() -> Ident {
    who("desk-a", Door::Local)
}

fn plan_err(c: &Core<MemStore>, ops: Value) -> Vec<Value> {
    let (sc, err) = call(c, &a(), "plan", json!({"ops": ops}));
    assert!(err, "{sc}");
    sc["error"]["problems"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

fn plan_ok(c: &Core<MemStore>, ops: Value) -> Value {
    ok(c, &a(), "plan", json!({"ops": ops}))
}

fn apply(c: &Core<MemStore>, w: &Ident, ops: Value, key: &str) -> Value {
    let p = ok(c, w, "plan", json!({"ops": ops}));
    ok(
        c,
        w,
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": key}),
    )
}

fn created(r: &Value) -> String {
    r["data"]["created_ids"][0].as_str().unwrap().to_owned()
}

fn v_of(c: &Core<MemStore>, id: &str) -> String {
    ok(c, &a(), "get", json!({"ids":[id]}))["items"][0]["v"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn status_of(c: &Core<MemStore>, id: &str) -> String {
    let g = ok(c, &a(), "get", json!({"ids":[id],"view":"full"}));
    g["items"][0]["fields"]["status"]
        .as_str()
        .unwrap()
        .to_owned()
}

// ---------------------------------------------------------------- FT-797

#[test]
fn capture_takes_a_fields_object_and_create_takes_top_level_fields() {
    let w = world();
    let c = &w.core;
    // capture, in the shape create uses
    let p = plan_ok(
        c,
        json!([{"op":"capture","fields":{"subject":"a light over the shed door","tags":["shed"]}}]),
    );
    let row = &p["preview"][0];
    assert_eq!(
        row["fields"]["subject"], "a light over the shed door",
        "{p}"
    );
    assert_eq!(row["fields"]["tags"], json!(["shed"]), "{p}");
    // create, with its fields at the top level
    let p = plan_ok(
        c,
        json!([{"op":"create","kind":"task","subject":"order brackets","priority":"high"}]),
    );
    let row = &p["preview"][0];
    assert_eq!(row["fields"]["subject"], "order brackets", "{p}");
    assert_eq!(row["fields"]["priority"], "high", "{p}");
    // both places with the same value is fine
    plan_ok(
        c,
        json!([{"op":"create","kind":"task","subject":"same","fields":{"subject":"same"}}]),
    );
    plan_ok(
        c,
        json!([{"op":"capture","subject":"same","fields":{"subject":"same"}}]),
    );
}

#[test]
fn a_field_given_twice_with_different_values_is_refused() {
    let w = world();
    let c = &w.core;
    for ops in [
        json!([{"op":"create","kind":"task","subject":"one","fields":{"subject":"two"}}]),
        json!([{"op":"capture","subject":"one","fields":{"subject":"two"}}]),
    ] {
        let probs = plan_err(c, ops.clone());
        let p = probs
            .iter()
            .find(|p| p["path"] == "/ops/0/fields/subject")
            .unwrap_or_else(|| panic!("{ops}: {probs:?}"));
        let m = p["message"].as_str().unwrap();
        assert!(m.contains("twice") && m.contains("top level"), "{m}");
    }
    // an unknown top-level key on create is still an unknown property
    let probs = plan_err(
        c,
        json!([{"op":"create","kind":"task","subject":"x","colour":"red"}]),
    );
    assert!(
        probs.iter().any(|p| p["path"] == "/ops/0/colour"),
        "{probs:?}"
    );
}

#[test]
fn a_capture_with_a_fields_object_still_goes_straight_to_apply() {
    let w = world();
    let c = &w.core;
    let r = ok(
        c,
        &a(),
        "apply",
        json!({"ops":[{"op":"capture","fields":{"subject":"buy test fuses"}}],"idempotency_key":"k-ft797-cap"}),
    );
    assert_eq!(
        r["data"]["created_ids"].as_array().map(Vec::len),
        Some(1),
        "{r}"
    );
}

// ---------------------------------------------------------------- FT-798

#[test]
fn common_status_words_map_to_each_kinds_own() {
    let w = world();
    let c = &w.core;
    let p = plan_ok(
        c,
        json!([
            {"op":"create","kind":"bug","fields":{"subject":"gauge reads zero","status":"doing"}},
            {"op":"create","kind":"bug","fields":{"subject":"pump hums","status":"in_progress"}},
            {"op":"create","kind":"task","fields":{"subject":"order fuses","status":"in progress"}},
            {"op":"create","kind":"bug","fields":{"subject":"fan rattles","status":"todo"}}
        ]),
    );
    let rows = p["preview"].as_array().unwrap();
    let status = |i: usize| rows[i]["fields"]["status"].as_str().unwrap().to_owned();
    assert_eq!(status(0), "fixing", "{p}");
    assert_eq!(status(1), "fixing", "{p}");
    assert_eq!(status(2), "doing", "{p}");
    assert_eq!(status(3), "confirmed", "{p}");
    assert_eq!(
        rows[0]["mapped"],
        json!(["status doing → fixing for a bug"]),
        "{p}"
    );
    // a word the kind has is its own: nothing is mapped
    let p = plan_ok(
        c,
        json!([{"op":"create","kind":"task","fields":{"subject":"own word","status":"doing"}}]),
    );
    assert!(p["preview"][0].get("mapped").is_none(), "{p}");
}

#[test]
fn update_and_close_map_status_words_too() {
    let w = world();
    let c = &w.core;
    let id = created(&apply(
        c,
        &a(),
        json!([{"op":"create","kind":"bug","fields":{"subject":"heater trips"}}]),
        "k-ft798-mk1",
    ));
    let v = v_of(c, &id);
    let p = plan_ok(
        c,
        json!([{"op":"update","id":id,"expected_version":v,"set":{"status":"active"}}]),
    );
    assert_eq!(
        p["preview"][0]["mapped"],
        json!(["status active → fixing for a bug"]),
        "{p}"
    );
    ok(
        c,
        &a(),
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-ft798-up1"}),
    );
    assert_eq!(status_of(c, &id), "fixing");
    let v = v_of(c, &id);
    apply(
        c,
        &a(),
        json!([{"op":"close","id":id,"expected_version":v,"status":"done"}]),
        "k-ft798-cl1",
    );
    assert_eq!(status_of(c, &id), "fixed");
}

#[test]
fn a_status_that_still_does_not_fit_lists_the_kinds_words() {
    let w = world();
    let c = &w.core;
    let probs = plan_err(
        c,
        json!([{"op":"create","kind":"bug","fields":{"subject":"x","status":"sideways"}}]),
    );
    let p = probs
        .iter()
        .find(|p| p["path"] == "/ops/0/fields/status")
        .unwrap_or_else(|| panic!("{probs:?}"));
    let m = p["message"].as_str().unwrap();
    assert!(m.starts_with("status of a bug must be one of"), "{m}");
    for word in ["new", "confirmed", "fixing", "review", "fixed", "wont_fix"] {
        assert!(m.contains(word), "{m}");
    }
}

#[test]
fn every_field_problem_comes_back_in_one_pass() {
    let w = world();
    let c = &w.core;
    let long = "x".repeat(90);
    let probs = plan_err(
        c,
        json!([{"op":"create","kind":"task","fields":{"subject":long,"status":"sideways","priority":"extreme","category":"Not A Code"}}]),
    );
    let paths: Vec<&str> = probs.iter().filter_map(|p| p["path"].as_str()).collect();
    for want in [
        "/ops/0/fields/subject",
        "/ops/0/fields/status",
        "/ops/0/fields/priority",
        "/ops/0/fields/category",
    ] {
        assert!(paths.contains(&want), "{want} missing: {probs:?}");
    }
    // a capture too: a long subject and an unknown property together
    let probs = plan_err(
        c,
        json!([{"op":"capture","subject":"y".repeat(90),"colour":"red"}]),
    );
    let paths: Vec<&str> = probs.iter().filter_map(|p| p["path"].as_str()).collect();
    assert!(
        paths.contains(&"/ops/0/subject") && paths.contains(&"/ops/0/colour"),
        "{probs:?}"
    );
}

// ---------------------------------------------------------------- FT-799

#[test]
fn the_brief_says_which_door_this_is() {
    let w = world();
    let c = &w.core;
    let local = ok(c, &a(), "brief", json!({}));
    assert_eq!(local["door"]["this"], "local", "{}", local["door"]);
    assert!(
        local["door"]["other"]
            .as_str()
            .unwrap()
            .starts_with("remote:"),
        "{}",
        local["door"]
    );
    let remote = ok(c, &who("desk-b", Door::Remote), "brief", json!({}));
    let d = &remote["door"];
    assert_eq!(d["this"], "remote", "{d}");
    let lacks: Vec<&str> = d["lacks"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(lacks.iter().any(|l| l.starts_with("upload by path")), "{d}");
    let other = d["other"].as_str().unwrap();
    assert!(
        other.starts_with("local:") && other.contains("upload by path"),
        "{other}"
    );
    // FT-902: both doors say the same thing about upload by path
    let shared = flynnos_mcp::brief::PATH_UPLOAD;
    assert!(other.contains(shared), "{other}");
    assert!(lacks.iter().any(|l| l.starts_with(shared)), "{d}");
    // the door comes right after the actor
    let text = serde_json::to_string(&remote).unwrap();
    assert!(text.find("\"actor\"") < text.find("\"door\""), "{text}");
}

// ---------------------------------------------------------------- FT-800

#[test]
fn a_small_budget_keeps_every_rule_and_a_changes_digest() {
    let w = world();
    let c = &w.core;
    // 30 changes on 3 items, by another actor
    let b = who("desk-b", Door::Local);
    let mut ids = Vec::new();
    for i in 0..3 {
        ids.push(created(&apply(
            c,
            &b,
            json!([{"op":"create","kind":"task","fields":{"subject":format!("item {i}")}}]),
            &format!("k-ft800-mk{i}"),
        )));
    }
    for n in 0..9 {
        for (i, id) in ids.iter().enumerate().take(n % 3 + 1) {
            let v = v_of(c, id);
            apply(
                c,
                &b,
                json!([{"op":"update","id":id,"expected_version":v,"set":{"body":format!("note {n} {i}")}}]),
                &format!("k-ft800-up{n}-{i}"),
            );
        }
    }
    let small = ok(c, &a(), "brief", json!({"budget": 500}));
    // the safety rule in full, the others as id and first words
    let rules: Vec<&str> = small["rules"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["id"].as_str())
        .collect();
    assert_eq!(rules, ["RL-1"], "{small}");
    let short: Vec<&str> = small["rules_short"]
        .as_array()
        .unwrap_or_else(|| panic!("{small}"))
        .iter()
        .filter_map(Value::as_str)
        .collect();
    // FT-887: at this budget even the first words do not fit, so the
    // rules after the safety rule come as ids alone, none dropped
    assert_eq!(short, ["RL-3", "RL-2"], "{short:?}");
    assert!(
        small["rules_note"]
            .as_str()
            .unwrap()
            .contains("rules_short"),
        "{small}"
    );
    // FT-887: the never-cut parts are slimmed too: the card carries no
    // rules_top (it still names rules_v), the long door sentence is gone,
    // and the whole answer is well under what it was
    assert_eq!(small["card"]["rules_top"], json!([]), "{small}");
    assert!(small["door"].get("other").is_none(), "{small}");
    assert!(
        small["cut"]
            .as_array()
            .unwrap()
            .contains(&json!("card.rules_top")),
        "{small}"
    );
    assert!(
        small["over_budget"]["tokens_est"].as_u64().unwrap() < 1000,
        "{small}"
    );
    // the changes rows were cut, and the digest says where they went
    let cut = small["cut"].as_array().unwrap();
    assert!(cut.contains(&json!("changes.recent")), "{cut:?}");
    let digest = small["changes"]["digest"]
        .as_array()
        .unwrap_or_else(|| panic!("{}", small["changes"]));
    assert!(!digest.is_empty() && digest.len() <= 10, "{digest:?}");
    let n = |r: &Value| r["n"].as_u64().unwrap();
    assert!(
        digest.windows(2).all(|p| n(&p[0]) >= n(&p[1])),
        "{digest:?}"
    );
    assert_eq!(digest[0]["id"], json!(ids[0]), "{digest:?}");
    // a big budget keeps the full forms and no digest
    let big = ok(c, &a(), "brief", json!({"budget": 50000}));
    assert_eq!(big["rules"].as_array().unwrap().len(), 3, "{big}");
    assert!(big.get("rules_short").is_none());
    assert!(big["changes"].get("digest").is_none());
}

// ---------------------------------------------------------------- FT-803

#[test]
fn touched_by_me_today_lists_what_i_did_and_how() {
    let w = world();
    let c = &w.core;
    let me = a();
    let other = who("desk-b", Door::Local);
    // yesterday: one I made, then left alone
    let old = created(&apply(
        c,
        &me,
        json!([{"op":"create","kind":"task","fields":{"subject":"yesterday's task"}}]),
        "k-ft803-old",
    ));
    w.clock.advance(24 * 3600 * 1000);
    // today: one I made, one the other made that I updated and closed,
    // one the other made that I commented on, one I linked, one untouched
    let mine = created(&apply(
        c,
        &me,
        json!([{"op":"create","kind":"task","fields":{"subject":"today's task"}}]),
        "k-ft803-mine",
    ));
    let theirs: Vec<String> = (0..3)
        .map(|i| {
            created(&apply(
                c,
                &other,
                json!([{"op":"create","kind":"task","fields":{"subject":format!("theirs {i}")}}]),
                &format!("k-ft803-th{i}"),
            ))
        })
        .collect();
    let v = v_of(c, &theirs[0]);
    apply(
        c,
        &me,
        json!([{"op":"update","id":theirs[0],"expected_version":v,"set":{"priority":"high"}}]),
        "k-ft803-up",
    );
    let v = v_of(c, &theirs[0]);
    apply(
        c,
        &me,
        json!([{"op":"close","id":theirs[0],"expected_version":v}]),
        "k-ft803-cl",
    );
    ok(
        c,
        &me,
        "comment",
        json!({"id":theirs[1],"body":"checked this one","idempotency_key":"k-ft803-cm"}),
    );
    apply(
        c,
        &me,
        json!([{"op":"link","from":mine,"type":"relates","to":old}]),
        "k-ft803-ln",
    );
    let r = ok(
        c,
        &me,
        "find",
        json!({"queries":[{"filter":{"touched":"me"}}]}),
    );
    let rows = r["results"][0]["rows"].as_array().unwrap();
    let got: std::collections::BTreeMap<String, Vec<String>> = rows
        .iter()
        .map(|r| {
            (
                r["id"].as_str().unwrap().to_owned(),
                r["touched"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|x| x.as_str().unwrap().to_owned())
                    .collect(),
            )
        })
        .collect();
    assert_eq!(
        got.get(&mine),
        Some(&vec!["created".to_owned(), "linked".to_owned()]),
        "{r}"
    );
    // the closed one is there: touched looks at any state
    assert_eq!(
        got.get(&theirs[0]),
        Some(&vec!["closed".to_owned(), "updated".to_owned()]),
        "{r}"
    );
    assert_eq!(
        got.get(&theirs[1]),
        Some(&vec!["commented".to_owned()]),
        "{r}"
    );
    // the far end of today's link was touched today, though made yesterday
    assert_eq!(got.get(&old), Some(&vec!["linked".to_owned()]), "{r}");
    assert!(!got.contains_key(&theirs[2]), "{r}");
    // since yesterday also brings in yesterday's create
    let r = ok(
        c,
        &me,
        "find",
        json!({"queries":[{"filter":{"touched":{"by":"me","since":"yesterday"}}}]}),
    );
    let old_row = r["results"][0]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == json!(old))
        .cloned()
        .unwrap_or_else(|| panic!("{r}"));
    assert_eq!(old_row["touched"], json!(["created", "linked"]), "{r}");
    // the other actor, by name
    let r = ok(
        c,
        &me,
        "find",
        json!({"queries":[{"filter":{"touched":{"by":"desk-b"}},"count_only":true}]}),
    );
    assert_eq!(r["results"][0]["counts"]["total"], 3, "{r}");
}

#[test]
fn a_bad_touched_filter_is_refused_with_its_shape() {
    let w = world();
    let c = &w.core;
    for (bad, word) in [
        (json!({"by":"me","when":"today"}), "not when"),
        (json!({"since":"someday"}), "touched.since"),
        (json!(7), "touched is"),
    ] {
        let (r, _) = call(
            c,
            &a(),
            "find",
            json!({"queries":[{"filter":{"touched":bad}}]}),
        );
        let e = &r["results"][0]["error"];
        let text = e.to_string();
        assert!(
            text.contains("/filter/touched") && text.contains(word),
            "{bad}: {r}"
        );
    }
    // no known caller: "me" cannot be resolved
    let nobody = Ident {
        actor: None,
        door: Door::Local,
        scopes: None,
    };
    let (r, _) = call(
        c,
        &nobody,
        "find",
        json!({"queries":[{"filter":{"touched":"me"}}]}),
    );
    assert!(r.to_string().contains("known caller"), "{r}");
}

/// FT-887: brief {budget: 800} comes in at the budget (the answer names no
/// overrun), the safety rules in full, the other rules as ids alone.
#[test]
fn a_budget_of_800_gives_a_brief_of_about_800_with_the_safety_rules_whole() {
    let w = world();
    let c = &w.core;
    let b = who("desk-b", Door::Local);
    for i in 0..12 {
        apply(
            c,
            &b,
            json!([{"op":"create","kind":"task","fields":{"subject":format!("item number {i}")}}]),
            &format!("k-ft887-mk{i}"),
        );
    }
    let small = ok(c, &a(), "brief", json!({"budget": 800}));
    assert!(small.get("over_budget").is_none(), "{small}");
    let safety = small["rules"].as_array().unwrap();
    assert!(
        safety.iter().any(|r| r["str"] == "safety"),
        "the safety rules are in full: {small}"
    );
    assert!(
        safety[0]["text"].as_str().unwrap().len() > 10,
        "the safety rule stays in full: {small}"
    );
    let short = small["rules_short"].as_array().unwrap();
    assert!(
        short.iter().all(|s| !s.as_str().unwrap().contains(' ')),
        "ids only: {short:?}"
    );
    let text = serde_json::to_string(&small).unwrap();
    assert!(text.len() < 1800, "{} bytes", text.len());
}

/// FT-887 (live check): the small budget holds with a busy fixture too: ten
/// retractions, stalled work, Kora tickets, items waiting on Flynn. All but
/// the retractions and what waits on Flynn become counts, and what is left
/// beside the retractions (never cut, FT-1661) is about the budget.
#[test]
fn a_budget_of_800_holds_with_a_busy_fixture() {
    let w = world_with(|b| {
        b.kora_read = Some(Arc::new(|path: &str, _now: i64| {
            (path == "open-ticket-would-haves").then(|| {
                let rows: Vec<Value> = (0..17)
                    .map(|i| json!({"id": format!("wh-ticket-{i:016x}"), "playbook": "open_ticket",
                        "device": "DV-1", "time": "2026-12-05 03:40",
                        "issue": format!("Warn mode: Kora would have opened a ticket: Kora: DV-1: synthetic trend {i} reaches the limit in 2.8h")}))
                    .collect();
                json!({"total": 17, "would_haves": rows})
            })
        }));
    });
    let c = &w.core;
    let a = a();
    let b = who("desk-b", Door::Local);
    // ten items desk-b made, that desk-a reads, then desk-b changes
    let ops: Vec<Value> = (0..10)
        .map(|i| {
            // the first two are safety items: their retractions need an ack
            let tags = if i < 2 { json!(["safety"]) } else { json!([]) };
            json!({"op":"create","kind":"task","fields":{"subject":format!("shared item {i}"),"tags":tags}})
        })
        .collect();
    let made = apply(c, &b, json!(ops), "k-ft887-busy-mk");
    let ids: Vec<String> = made["data"]["created_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_owned())
        .collect();
    let first = ok(c, &a, "brief", json!({}));
    let sess = first["session"].as_str().unwrap().to_owned();
    ok(c, &a, "get", json!({"ids": ids, "session": sess}));
    for (i, id) in ids.iter().enumerate() {
        let v = ok(c, &b, "get", json!({"ids":[id]}))["items"][0]["v"]
            .as_str()
            .unwrap()
            .to_owned();
        apply(
            c,
            &b,
            json!([{"op":"update","id":id,"expected_version":v,"set":{"subject":format!("shared item {i} changed")}}]),
            &format!("k-ft887-busy-up{i}"),
        );
    }
    // five items that are doing with a claim that lapsed, four waiting on Flynn
    for i in 0..5 {
        let r = apply(
            c,
            &b,
            json!([{"op":"create","kind":"task","fields":{"subject":format!("stalled item {i}"),"status":"doing"}}]),
            &format!("k-ft887-busy-st{i}"),
        );
        ok(
            c,
            &b,
            "claim",
            json!({"ids":[created(&r)],"ttl_s":60,"idempotency_key":format!("k-ft887-busy-cl{i}")}),
        );
    }
    for i in 0..4 {
        apply(
            c,
            &b,
            json!([{"op":"create","kind":"task","fields":{"subject":format!("needs Flynn {i}"),"status":"waiting","waiting_on":"owner"}}]),
            &format!("k-ft887-busy-nf{i}"),
        );
    }
    w.clock.advance(3600 * 1000);
    let small = ok(c, &a, "brief", json!({"budget": 800, "session": sess}));
    // measured 1008 tokens on CI beside the retraction rows, with 5 stalled,
    // 17 kora, 4 needs_flynn; bound 1050 (the safety rules and the card are
    // never cut)
    assert!(rest_tokens(&small) <= 1050, "{small}");
    assert_total_is_capped(&small, 1050);
    // the safety rule is whole
    let rules = small["rules"].as_array().unwrap();
    assert!(
        rules
            .iter()
            .any(|r| r["id"] == "RL-1" && r["text"].as_str().unwrap().len() > 10),
        "{small}"
    );
    // FT-1661: every retraction comes whole, whatever the budget
    assert_whole_retractions(&small);
    // what waits on Flynn is never cut: its rows stay
    assert_eq!(small["needs_flynn_total"], 4, "{small}");
    assert_eq!(small["needs_flynn"].as_array().unwrap().len(), 4, "{small}");
    // the cut parts are counts, and each says what reads it
    assert_eq!(small["stalled_total"], 5, "{small}");
    assert_eq!(small["kora_would_tickets"]["count"], 17, "{small}");
    assert!(small["kora_would_tickets"].get("top").is_none(), "{small}");
    assert!(small["cut_read"]["sections"].is_object(), "{small}");
}

/// The size of a brief without its retractions (never cut, FT-1661) and the
/// line that reports the overrun, by the service's own estimate.
fn rest_tokens(b: &Value) -> usize {
    let mut b = b.clone();
    let m = b.as_object_mut().unwrap();
    for k in ["retractions", "retractions_note", "over_budget"] {
        m.remove(k);
    }
    tokens(&b)
}

/// The service's own estimate (2.19 characters a token).
fn tokens(b: &Value) -> usize {
    (b.to_string().len() as f64 / 2.19).ceil() as usize
}

// FT-1661: the whole answer, retractions included, has a ceiling too. This is
// the ceiling for these two fixtures, not the largest brief the code can give
// (that has 20 rows, each with up to 8 changed names):
//   rest    what the caller allows beside the retractions (1050 or 1000)
// + ROWS    the fixtures' 10 rows, of 205 at most: the fixtures' ids, names
//           and one changed field at their longest, with `was` and `is` at
//           the code's 120-character clip
// + NOTE    89 for `retractions_note`, a fixed sentence of 171 characters
// + OVER    96 for `over_budget`: a sentence of about 80 characters, four
//           section names with their sizes, and its keys
// = rest + 2235
fn assert_total_is_capped(b: &Value, rest: usize) {
    const ROWS: usize = 10;
    const NOTE: usize = 89;
    const OVER: usize = 96;
    let longest = json!({"id": "r:99999:FT-99", "class": "informational", "item": "FT-99",
        "seen_v": "v:9", "seen_at": "m:99999", "now_v": "v:9", "changed": ["subject"],
        "was": "x".repeat(120), "is": "x".repeat(120), "by": "desk-b", "seq": 99999,
        "ack": false, "state": "shown_once"});
    let ceiling = rest + ROWS * tokens(&longest) + NOTE + OVER;
    assert_eq!(ceiling, rest + 2235, "the sum above is stale");
    let said = b["over_budget"]["tokens_est"].as_u64().unwrap() as usize;
    assert!(said <= ceiling, "{said} > {ceiling}: {b}");
    assert!(tokens(b) <= ceiling, "{} > {ceiling}: {b}", tokens(b));
}

/// FT-1771: a title an outside source wrote into an owner's ticket is
/// labelled on every row that shows it, until someone writes other words.
#[test]
fn a_title_written_from_outside_is_labelled_on_every_row() {
    let w = world();
    let c = &w.core;
    let flynn = flynnos_tron::Principal::web_human("flynn", "portal:test");
    let write = |p: &flynnos_tron::Principal, ops: Value, key: &str| {
        let plan = c.tron.plan(p, &ops, None).expect("plan");
        c.tron.apply(p, plan.n, key).expect("apply");
    };
    write(
        &flynn,
        json!([{"op":"create","kind":"task",
            "fields":{"subject":"synthetic owner title","status":"doing"}}]),
        "k-ft1771-mk",
    );
    c.tron
        .apply_inline(
            &flynn,
            &json!([{"op":"capture","subject":"synthetic note","parent":"FT-1","tags":["handoff"]}]),
            "k-ft1771-hand",
        )
        .expect("the hand-off");
    let retitle = |p: &flynnos_tron::Principal, title: &str, key: &str| {
        let ops = json!([{"op":"update","id":"FT-1","expected_version":v_of(c, "FT-1"),
            "set":{"subject":title},"reason":"synthetic retitle"}]);
        write(p, ops, key);
    };
    fn titled(b: &Value) -> Vec<&Value> {
        let mut rows = Vec::new();
        rows_naming(b, &["FT-1".to_owned()], &mut rows);
        rows.retain(|r| r.get("title").is_some());
        rows
    }
    let outside = flynnos_tron::Principal::connector("conn:synthetic", "c1");
    retitle(&outside, "synthetic outside words", "k-ft1771-out");
    let b = ok(c, &a(), "brief", json!({"focus":"FT-1"}));
    let rows = titled(&b);
    // `working_on` and `focus` at least
    assert!(rows.len() >= 2, "{b}");
    for r in &rows {
        assert_eq!(r["prov"], "outside", "{r} in {b}");
    }
    assert_eq!(b["handed"][0]["about_prov"], "outside", "{b}");

    retitle(&flynn, "synthetic owner words again", "k-ft1771-back");
    let b = ok(c, &a(), "brief", json!({"focus":"FT-1"}));
    let rows = titled(&b);
    assert!(!rows.is_empty(), "{b}");
    for r in &rows {
        assert!(r.get("prov").is_none(), "{r} in {b}");
    }
    assert!(b["handed"][0].get("about_prov").is_none(), "{b}");
}

/// FT-1661: the ten retractions of the busy fixtures are all there as full
/// rows (the two safety ones wait for an ack, the other eight are shown this
/// once), none is named in `cut`, and the overrun they cause is reported.
fn assert_whole_retractions(b: &Value) {
    assert_eq!(b["retractions_total"], 10, "{b}");
    let rows = b["retractions"]
        .as_array()
        .unwrap_or_else(|| panic!("no retractions: {b}"));
    assert_eq!(rows.len(), 10, "{b}");
    for r in rows {
        for k in ["id", "item", "seen_v", "now_v", "changed", "ack", "state"] {
            assert!(r.get(k).is_some(), "{k} is missing: {r}");
        }
    }
    let ack: BTreeSet<&str> = rows
        .iter()
        .filter(|r| r["ack"] == true)
        .filter_map(|r| r["item"].as_str())
        .collect();
    assert_eq!(ack, BTreeSet::from(["FT-1", "FT-2"]), "{b}");
    let cut = b["cut"].as_array().unwrap();
    assert!(!cut.contains(&json!("retractions")), "{cut:?}");
    let over = &b["over_budget"];
    assert!(over["tokens_est"].as_u64().unwrap() > 800, "{b}");
    assert!(
        over["why"].as_str().unwrap().contains("retractions"),
        "{over}"
    );
}

/// 13 ready devices, 4 of them off, with long synthetic descriptions; the
/// service has looked at them. Returns the world's reach too.
fn thirteen_devices(w: &World, reach: &Reach) {
    let me = a();
    let mut up = Vec::new();
    for n in 1..=13u32 {
        let off = [4, 5, 8, 12].contains(&n);
        let host = format!("host-{n}.example");
        apply(
            &w.core,
            &me,
            json!([{"op":"create","kind":"device","fields":{"name":format!("synthetic-device-{n}"),
                "job":"a long synthetic description of what this machine does for the house",
                "system":"Synthetic Linux 12 on a small synthetic board with 8 GB of memory",
                "addresses":[host.clone()]}}]),
            &format!("k-ft887-dev-{n}"),
        );
        let id = format!("DV-{n}");
        let ops = w
            .core
            .tron
            .reader()
            .read(|v, _| flynnos_tron::device_accept::accept_ops(v, &id, None))
            .expect("an accept");
        let p = flynnos_tron::principal::Principal::mcp_accept("desk-a", "s-accept");
        let plan = w
            .core
            .tron
            .plan(&p, &ops.1, None)
            .expect("the accept's plan");
        w.core
            .tron
            .apply(&p, plan.n, &format!("k-ft887-acc-{n}"))
            .expect("the accept");
        if !off {
            up.push(host);
        }
    }
    let _ = up;
    let list = w
        .core
        .tron
        .reader()
        .read(|v, _| flynnos_mcp::reach::ready_machines(v));
    reach.look(&list, w.core.tron.reader().now_ms());
}

fn big_world(items_per_kind: usize) -> (World, String) {
    let fake = Arc::new(Fake::default());
    *fake.up.lock().unwrap() = (1..=13u32)
        .filter(|n| ![4, 5, 8, 12].contains(n))
        .map(|n| format!("host-{n}.example"))
        .collect();
    let reach = Arc::new(Reach::with_carry(std::path::Path::new("/nowhere"), fake));
    let w = world_with_reach(
        |b| {
            b.kora_read = Some(Arc::new(|path: &str, _now: i64| {
                (path == "open-ticket-would-haves").then(|| {
                    let rows: Vec<Value> = (0..23)
                        .map(|i| json!({"id": format!("wh-ticket-{i:016x}"), "playbook": "open_ticket",
                            "device": "DV-1", "time": "2026-12-05 03:40",
                            "issue": format!("Warn mode: synthetic trend {i} reaches the limit in 2.8h")}))
                        .collect();
                    json!({"total": 23, "would_haves": rows})
                })
            }));
        },
        Some(reach.clone()),
    );
    let c = &w.core;
    let me = a();
    // ten items desk-b made (the first two safety-tagged), that desk-a reads,
    // then desk-b changes: ten retractions, two of them wait for an ack
    let b = who("desk-b", Door::Local);
    let ops: Vec<Value> = (0..10)
        .map(|i| {
            let tags = if i < 2 { json!(["safety"]) } else { json!([]) };
            json!({"op":"create","kind":"task","fields":{"subject":format!("shared item {i}"),"tags":tags}})
        })
        .collect();
    let made = apply(c, &b, json!(ops), "k-ft887-real-mk");
    let ids: Vec<String> = made["data"]["created_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_owned())
        .collect();
    let first = ok(c, &me, "brief", json!({}));
    let sess = first["session"].as_str().unwrap().to_owned();
    ok(c, &me, "get", json!({"ids": ids, "session": sess}));
    for (i, id) in ids.iter().enumerate() {
        let v = ok(c, &b, "get", json!({"ids":[id]}))["items"][0]["v"]
            .as_str()
            .unwrap()
            .to_owned();
        apply(
            c,
            &b,
            json!([{"op":"update","id":id,"expected_version":v,"set":{"subject":format!("shared item {i} changed")}}]),
            &format!("k-ft887-real-up{i}"),
        );
    }
    for kind in [
        "idea", "task", "chore", "errand", "build", "bug", "question", "epic",
    ] {
        let ops: Vec<Value> = (0..items_per_kind)
            .map(|i| json!({"op":"create","kind":kind,"fields":{"subject":format!("{kind} number {i}")}}))
            .collect();
        apply(c, &me, json!(ops), &format!("k-ft887-real-{kind}"));
    }
    for i in 0..4 {
        apply(
            c,
            &me,
            json!([{"op":"create","kind":"task","fields":{"subject":format!("needs Flynn {i}"),"status":"waiting","waiting_on":"owner"}}]),
            &format!("k-ft887-real-nf{i}"),
        );
    }
    for i in 0..3 {
        let r = apply(
            c,
            &me,
            json!([{"op":"create","kind":"task","fields":{"subject":format!("stalled {i}"),"status":"doing"}}]),
            &format!("k-ft887-real-st{i}"),
        );
        ok(
            c,
            &me,
            "claim",
            json!({"ids":[created(&r)],"ttl_s":60,"idempotency_key":format!("k-ft887-real-cl{i}")}),
        );
    }
    thirteen_devices(&w, &reach);
    w.clock.advance(3600 * 1000);
    (w, sess)
}

/// FT-887 (live check on a real ledger): 30 items of each of 8 kinds
/// (about 260 open), 13 devices (4 off, long descriptions), Kora tickets,
/// 10 retractions (2 safety ones wait for an ack), items waiting on Flynn
/// and stalled work. A budget of 800 comes in at 1000 tokens or less beside
/// the retractions, by the service's own estimate, with the safety rule, the
/// needs-Flynn rows and the retractions whole, the kind table as open totals
/// and ONE generic read.
#[test]
fn a_budget_of_800_fits_a_ledger_of_270_items() {
    let (w, sess) = big_world(30);
    let small = ok(
        &w.core,
        &a(),
        "brief",
        json!({"budget": 800, "session": sess}),
    );
    assert!(rest_tokens(&small) <= 1000, "{small}");
    assert_total_is_capped(&small, 1000);
    // the safety rule is whole, what waits on Flynn stays
    assert!(
        small["rules"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["id"] == "RL-1" && r["text"].as_str().unwrap().len() > 10),
        "{small}"
    );
    assert_eq!(small["needs_flynn"].as_array().unwrap().len(), 4, "{small}");
    // FT-1661: every retraction comes whole
    assert_whole_retractions(&small);
    // the kind table was shrunk (said in the cut list), and what is left of
    // it is open totals
    assert!(
        small["cut"].as_array().unwrap().contains(&json!("counts")),
        "{small}"
    );
    assert!(
        small.get("counts").is_none_or(|c| c["task"].is_u64()),
        "{small}"
    );
    // one read covers every cut part
    let reads = small["cut_read"].as_object().unwrap();
    assert_eq!(reads.len(), 1, "{small}");
    assert_eq!(reads["all"]["arguments"]["budget"], 50000, "{small}");
}

/// A small ledger (under 100 open items) with the same 13 devices keeps the
/// way it was: the kind table is not shrunk to totals and there is no
/// generic read.
#[test]
fn a_small_ledger_at_800_keeps_its_kind_table_and_per_part_reads() {
    let (w, sess) = big_world(5);
    let small = ok(
        &w.core,
        &a(),
        "brief",
        json!({"budget": 800, "session": sess}),
    );
    if let Some(counts) = small.get("counts") {
        assert!(counts["task"].is_object(), "{small}");
    }
    assert!(
        small.get("cut_read").and_then(|r| r.get("all")).is_none(),
        "{small}"
    );
    assert!(!small["cut"].to_string().contains("\"counts\""), "{small}");
}

/// FT-1481: on a big ledger the smallest budget still names every rule: the
/// safety one in full, the others by id.
/// FT-1479: the changes section is gone there, so the one generic read
/// starts before the changes this brief left out.
#[test]
fn the_smallest_budget_on_a_big_ledger_keeps_every_rule_id_and_the_way_to_the_changes() {
    let (w, sess) = big_world(30);
    let small = ok(
        &w.core,
        &a(),
        "brief",
        json!({"budget": 500, "session": sess}),
    );
    assert_eq!(small["rules"][0]["id"], "RL-1", "{small}");
    assert_eq!(small["rules_short"], json!(["RL-3", "RL-2"]), "{small}");
    assert!(small["over_budget"].is_object(), "{small}");
    assert!(small.get("changes").is_none(), "{small}");
    let mut args = small["cut_read"]["all"]["arguments"].clone();
    assert!(args["since"].is_string(), "{small}");
    args["session"] = json!(sess);
    let full = ok(&w.core, &a(), "brief", args);
    assert!(
        full["changes"]["total"].as_u64().unwrap() > 200,
        "{}",
        full["changes"]
    );
    // and the rules that were cut come in full with it
    assert_eq!(full["rules"].as_array().unwrap().len(), 3, "{full}");
}

/// FT-1479: eight changes, under the ten a brief lists, cut by the budget.
/// The session's cursor moves on, so the answer says there are more and the
/// marker and the call it gives bring every one of them.
#[test]
fn changes_cut_by_the_budget_say_where_to_read_them() {
    let w = world();
    let c = &w.core;
    // one earlier write: a read of the changes then starts at a marker (on an
    // empty ledger it starts at the beginning and has no `since`)
    apply(
        c,
        &a(),
        json!([{"op":"create","kind":"task","fields":{"subject":"seen before"}}]),
        "k-ft1479-seed",
    );
    let first = ok(c, &a(), "brief", json!({}));
    let sess = first["session"].clone();
    let b = who("desk-b", Door::Local);
    let ids: Vec<String> = (0..8)
        .map(|i| {
            created(&apply(
                c,
                &b,
                json!([{"op":"create","kind":"task","fields":{"subject":format!("unseen {i}")}}]),
                &format!("k-ft1479-{i}"),
            ))
        })
        .collect();
    let small = ok(c, &a(), "brief", json!({"budget": 500, "session": sess}));
    let ch = &small["changes"];
    assert!(
        small["cut"]
            .as_array()
            .unwrap()
            .contains(&json!("changes.recent")),
        "{small}"
    );
    assert_eq!(ch["total"], 8, "{ch}");
    assert!(ch["shown"].as_u64().unwrap() < 8, "{ch}");
    assert_eq!(ch["more"], true, "{ch}");
    let read = &small["cut_read"]["changes.recent"];
    assert_eq!(read["tool"], "history", "{small}");
    assert!(read["arguments"]["since"].is_string(), "{small}");
    assert_eq!(read["arguments"]["since"], ch["next_since"], "{small}");
    let h = ok(c, &a(), "history", read["arguments"].clone());
    let got: BTreeSet<&str> = h["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["id"].as_str())
        .collect();
    assert_eq!(got, ids.iter().map(String::as_str).collect(), "{h}");
    // with room for them all nothing is said to be missing
    let big = ok(
        c,
        &a(),
        "brief",
        json!({"budget": 50000, "since": ch["next_since"]}),
    );
    assert_eq!(big["changes"]["more"], false, "{}", big["changes"]);
    assert!(big["changes"].get("next_since").is_none());
}

/// FT-1478: a comment in `changes` carries the label of who wrote it, by the
/// role TRON recorded: outside text never reads as an agent's.
#[test]
fn a_comment_in_changes_is_labelled_by_its_writers_role() {
    use flynnos_tron::Principal;
    let w = world();
    let c = &w.core;
    let made = apply(
        c,
        &a(),
        json!([{"op":"create","kind":"task","fields":{"subject":"commented item"}}]),
        "k-ft1478-mk",
    );
    let id = created(&made);
    let item = c
        .tron
        .reader()
        .read(|v, _| v.items.values().next().expect("the item").id);
    for (n, p) in [
        Principal::connector("conn:synthetic", "c1"),
        Principal::human("flynn", "h1"),
        Principal::cli("desk-b", "b1"),
    ]
    .iter()
    .enumerate()
    {
        c.tron
            .comment(p, item, &format!("note {n}"), &format!("k-ft1478-c{n}"))
            .expect("the comment");
    }
    let b = ok(c, &a(), "brief", json!({"since": "m:none"}));
    let label = |body: &str| {
        b["changes"]["recent"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["body"] == body)
            .unwrap_or_else(|| panic!("no {body} on {id}: {b}"))["prov"]
            .clone()
    };
    assert_eq!(label("note 0"), "outside");
    assert_eq!(label("note 1"), "flynn");
    assert_eq!(label("note 2"), "agent");
}

/// FT-1661: a brief lists 20 retractions. With more waiting, `cut_read` gives
/// the call that brings the next ones when shown-once rows made room. When all
/// 20 wait for an ack there is only a note: the reader acks by its own call.
#[test]
fn more_retractions_than_one_brief_lists_come_with_the_call_for_the_rest() {
    for safety in [false, true] {
        let w = world();
        let c = &w.core;
        let b = who("desk-b", Door::Local);
        let tags = if safety { json!(["safety"]) } else { json!([]) };
        let ops: Vec<Value> = (0..23)
            .map(|i| {
                json!({"op":"create","kind":"task",
                "fields":{"subject":format!("shared {i}"),"tags":tags}})
            })
            .collect();
        let made = apply(c, &b, json!(ops), "k-ft1661-mk");
        let ids: BTreeSet<String> = made["data"]["created_ids"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap().to_owned())
            .collect();
        let sess = ok(c, &a(), "brief", json!({}))["session"].clone();
        let all = json!({"ids": ids, "session": sess, "max_bytes": 200_000});
        ok(c, &a(), "get", all);
        let ops: Vec<Value> = ids
            .iter()
            .map(|id| {
                json!({"op":"update","id":id,"expected_version":"v:1",
                "set":{"subject":format!("{id} changed")}})
            })
            .collect();
        apply(c, &b, json!(ops), "k-ft1661-up");

        let items = |b: &Value| -> Vec<String> {
            b["retractions"]
                .as_array()
                .unwrap_or_else(|| panic!("no retractions: {b}"))
                .iter()
                .map(|r| r["item"].as_str().unwrap().to_owned())
                .collect()
        };
        let one = ok(c, &a(), "brief", json!({"budget": 800, "session": sess}));
        assert_eq!(one["retractions_total"], 23, "{one}");
        let mut seen = items(&one);
        assert_eq!(seen.len(), 20, "{one}");
        // no ready-made call acknowledges anything
        for call in one["cut_read"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(_, c)| c)
        {
            assert!(!call.to_string().contains("reconcile"), "{call}");
        }
        let read = &one["cut_read"]["retractions"];
        let args = if safety {
            assert!(read.is_null(), "{read}");
            let note = one["retractions_note"].as_str().unwrap();
            assert!(note.starts_with("3 more retractions wait"), "{note}");
            assert!(note.contains("reconcile.ack"), "{note}");
            let acks: Vec<&Value> = one["retractions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| &r["id"])
                .collect();
            json!({"session": sess, "budget": 500, "reconcile": {"ack": acks}})
        } else {
            assert_eq!(
                *read,
                json!({"tool": "brief", "arguments": {"session": sess, "budget": 500}})
            );
            read["arguments"].clone()
        };
        let two = ok(c, &a(), "brief", args);
        assert_eq!(items(&two).len(), 3, "{two}");
        assert!(two["cut_read"].get("retractions").is_none(), "{two}");
        seen.extend(items(&two));
        assert_eq!(seen.into_iter().collect::<BTreeSet<_>>(), ids);
    }
}

/// Every object, at any depth, whose `id` is one of `ids`.
fn rows_naming<'a>(x: &'a Value, ids: &[String], out: &mut Vec<&'a Value>) {
    match x {
        Value::Array(a) => a.iter().for_each(|x| rows_naming(x, ids, out)),
        Value::Object(o) => {
            if ids.iter().any(|i| o.get("id") == Some(&json!(i))) {
                out.push(x);
            }
            o.values().for_each(|x| rows_naming(x, ids, out));
        }
        _ => {}
    }
}

/// FT-1484: text an outside source wrote is labelled on every row that names
/// its item, a handoff's objective included.
#[test]
fn every_row_of_an_outside_item_says_prov_outside() {
    let fake = Arc::new(Fake::default());
    let reach = Arc::new(Reach::with_carry(std::path::Path::new("/nowhere"), fake));
    let w = world_with_reach(|_| {}, Some(reach));
    let c = &w.core;
    let p = flynnos_tron::Principal::connector("conn:synthetic", "c1");
    let plan = c
        .tron
        .plan(
            &p,
            &json!([
                {"op":"create","kind":"task","fields":{"subject":"synthetic outside task","status":"todo"}},
                {"op":"create","kind":"handoff","fields":{"objective":"synthetic outside objective","remaining":["x"],"receiver":"any"}}
            ]),
            None,
        )
        .expect("plan");
    c.tron.apply(&p, plan.n, "k-ft1484-mk").expect("apply");
    let b = ok(c, &a(), "brief", json!({"since": "m:none"}));
    let ids: Vec<String> = ["next", "you"]
        .iter()
        .flat_map(|k| b[*k].as_array().into_iter().flatten())
        .filter_map(|r| r["id"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(ids.len(), 2, "the task in next, the handoff in you: {b}");
    let mut rows = Vec::new();
    rows_naming(&b, &ids, &mut rows);
    // the changes digest holds counts only, no item text
    rows.retain(|r| r.get("n").is_none());
    assert!(rows.len() >= 4, "{rows:?}");
    for r in rows {
        assert_eq!(r["prov"], "outside", "{r} in {b}");
    }
}

/// A connector creates one task, so it is an outside item.
fn outside_task(w: &World) -> String {
    let p = flynnos_tron::Principal::connector("conn:synthetic", "c1");
    let ops = json!([{"op":"create","kind":"task",
        "fields":{"subject":"synthetic outside title","status":"todo"}}]);
    let plan = w.core.tron.plan(&p, &ops, None).expect("plan");
    w.core
        .tron
        .apply(&p, plan.n, "k-outside-mk")
        .expect("apply");
    "FT-1".to_owned()
}

/// FT-1484: a `handed` row's title is the `about` item's, its `prov` the
/// note's: an outside title is labelled as such.
#[test]
fn a_handoff_about_an_outside_item_says_so() {
    let w = world();
    let c = &w.core;
    let id = outside_task(&w);
    let flynn = flynnos_tron::Principal::web_human("flynn", "portal:test");
    c.tron
        .apply_inline(
            &flynn,
            &json!([{"op":"capture","subject":"synthetic note","parent":id,"tags":["handoff"]}]),
            "k-ft1484-hand",
        )
        .expect("the hand-off");
    let b = ok(c, &a(), "brief", json!({}));
    let row = &b["handed"][0];
    assert_eq!(row["about"], json!(id), "{b}");
    assert_eq!(row["prov"], "flynn", "{b}");
    assert_eq!(row["about_prov"], "outside", "{b}");
}

/// FT-1484: an agent's change to an outside item keeps the writer's `prov`
/// and says the item is outside.
#[test]
fn a_change_to_an_outside_item_says_the_item_is_outside() {
    let w = world();
    let c = &w.core;
    let id = outside_task(&w);
    let b_agent = who("desk-b", Door::Local);
    apply(
        c,
        &b_agent,
        json!([{"op":"update","id":id,"expected_version":v_of(c, &id),
            "set":{"subject":"synthetic new title"}}]),
        "k-ft1484-patch",
    );
    let b = ok(c, &a(), "brief", json!({"since": "m:none"}));
    let row = b["changes"]["recent"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["agent"] == "desk-b")
        .unwrap_or_else(|| panic!("no desk-b row: {b}"));
    assert_eq!(row["prov"], "agent", "{b}");
    assert_eq!(row["item_prov"], "outside", "{b}");
}
