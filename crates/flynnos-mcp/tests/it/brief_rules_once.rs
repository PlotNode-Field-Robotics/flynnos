//! FT-442: the full rules block goes once per session while `rules_v` is
//! unchanged; later briefs carry only the safety-strength rules and a note.
//! The signed card keeps every rule it had. FT-412: `changes.more` is a bool.

use disc_store_file::MemStore;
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
use std::sync::Arc;

/// One safety rule and one `should` rule, synthetic text.
struct TwoRules;

impl RuleSource for TwoRules {
    fn rules(&self, _view: &View) -> Vec<RuleRow> {
        let owner = Provenance::Owner(OwnerToken::mint());
        let mk = |id: &str, s: RuleStrength, text: &str| {
            RuleRow::from_owner(&owner, id, s, "all", text, "F-1").expect("an owner rule builds")
        };
        vec![
            mk("RL-1", RuleStrength::Safety, "Never touch the test pump."),
            mk("RL-2", RuleStrength::Should, "Prefer short names."),
        ]
    }
}

fn core() -> Core<MemStore> {
    let clock = Arc::new(ManualClock::new(1_796_472_000_000));
    let zone = HomeZone::default();
    let z = zone.clone();
    let plugins = flynnos_tickets::default_plugins(Arc::new(move |ms| z.date(ms)))
        .expect("the tickets plugin loads");
    let tron = Arc::new(
        Tron::boot(
            MemStore::new(),
            plugins,
            TronConfig {
                owner_verifier: None,
                exporter: None,
                devices: None,
            },
            clock.clone(),
            Arc::new(CounterRng::default()),
        )
        .expect("the kernel boots"),
    );
    let sx = Arc::new(
        Sextant::open(
            Box::new(MemOpStore::new(clock.clone())),
            clock,
            Arc::new(CounterRng::default()),
            SextantConfig::default(),
        )
        .expect("the sextant opens"),
    );
    let mut b = BriefCfg::default();
    b.principals = vec!["desk-a".into()];
    b.rules = Arc::new(TwoRules);
    Core::new(
        tron,
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: zone,
        },
    )
    .with_sextant(sx)
    .with_brief_cfg(b)
}

fn brief(c: &Core<MemStore>, args: Value) -> Value {
    let who = Ident {
        actor: Some(Actor {
            agent: "desk-a".into(),
            session: "desk-a-conn".into(),
        }),
        door: Door::Local,
        scopes: None,
    };
    let r = c.call("brief", args.as_object().cloned(), &who);
    assert_ne!(r.is_error, Some(true));
    r.structured_content.expect("a structured brief")
}

fn ids(v: &Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn later_briefs_send_only_safety_rules_and_the_card_keeps_all() {
    let c = core();
    let first = brief(&c, json!({}));
    assert_eq!(ids(&first["rules"]), ["RL-1", "RL-2"]);
    assert!(first.get("rules_note").is_none());
    let rv = first["rules_v"].as_str().unwrap().to_owned();
    let sess = first["session"].as_str().unwrap().to_owned();

    let later = brief(&c, json!({"since": first["marker"], "session": sess}));
    assert_eq!(later["rules_v"], json!(rv));
    // safety is never dropped; the non-safety rule is not repeated
    assert_eq!(ids(&later["rules"]), ["RL-1"]);
    let note = later["rules_note"].as_str().unwrap();
    assert!(
        note.contains("rules unchanged") && note.contains(&rv),
        "{note}"
    );
    // the card is untouched
    assert_eq!(later["card"]["rules_v"], json!(rv));
    assert_eq!(first["card"]["rules_top"], later["card"]["rules_top"]);

    // a brief without `since` (orient) gets the full block again
    let again = brief(&c, json!({"session": sess}));
    assert_eq!(ids(&again["rules"]), ["RL-1", "RL-2"]);
}

#[test]
fn changes_more_is_a_bool_with_next_since() {
    let c = core();
    let b = brief(&c, json!({"since": "m:none", "limit": 1}));
    assert_eq!(b["changes"]["more"], json!(false));
    assert!(b["changes"].get("next_since").is_none());
}

/// FT-565: a repeat brief without `since` that names the `rules_v` it holds
/// gets only the safety rules; a stale `rules_v` gets them all again.
#[test]
fn a_held_rules_v_skips_the_rules_without_since() {
    let c = core();
    let first = brief(&c, json!({}));
    let rv = first["rules_v"].as_str().unwrap().to_owned();
    let sess = first["session"].as_str().unwrap().to_owned();

    let held = brief(&c, json!({"session": sess, "rules_v": rv}));
    assert_eq!(ids(&held["rules"]), ["RL-1"]);
    assert!(held["rules_note"].as_str().unwrap().contains(&rv));

    // a rules_v the caller holds from before a change: the full rules
    let stale = brief(&c, json!({"session": sess, "rules_v": "r-00000000"}));
    assert_eq!(ids(&stale["rules"]), ["RL-1", "RL-2"]);
    assert!(stale.get("rules_note").is_none());
    // no rules_v and no since (orient after a compaction): the full rules
    let orient = brief(&c, json!({"session": sess}));
    assert_eq!(ids(&orient["rules"]), ["RL-1", "RL-2"]);
}

/// FT-567: a budget the caller sets caps the rules too. When they do not
/// fit, only the safety rules come, the note says how to get them all, and
/// they are not counted as sent: the next brief sends them in full.
#[test]
fn a_set_budget_caps_the_rules() {
    let c = core();
    let small = brief(&c, json!({"budget": 500}));
    assert_eq!(ids(&small["rules"]), ["RL-1"]);
    let note = small["rules_note"].as_str().unwrap();
    assert!(
        note.contains("rules cut to fit budget 500") && note.contains("budget 50000"),
        "{note}"
    );
    // the budget it names brings every rule (FT-1486)
    let all = brief(&c, json!({"budget": 50000}));
    assert_eq!(ids(&all["rules"]), ["RL-1", "RL-2"]);
    let cut = small["cut"].as_array().unwrap();
    assert!(cut.contains(&json!("rules")), "{cut:?}");
    // the never-cut part is still over 500 here, and the answer says so
    let over = &small["over_budget"];
    assert!(over["tokens_est"].as_u64().unwrap() > 500, "{over}");
    // the next brief in the session gets them all
    let sess = small["session"].as_str().unwrap().to_owned();
    let next = brief(&c, json!({"session": sess, "since": small["marker"]}));
    assert_eq!(ids(&next["rules"]), ["RL-1", "RL-2"]);
    // a budget with room sends them all and says nothing about cutting
    let big = brief(&c, json!({"budget": 50000}));
    assert_eq!(ids(&big["rules"]), ["RL-1", "RL-2"]);
    assert!(big.get("rules_note").is_none());
    assert!(big.get("over_budget").is_none());
}

/// FT-1791: with rules and a session, two briefs sent the same way share
/// every byte before `goal`, whatever changed in between. What does change
/// those bytes: full rules against short ones (`rules_v`, `since`).
#[test]
fn with_rules_and_a_session_the_bytes_before_goal_repeat() {
    let c = core();
    let who = Ident {
        actor: Some(Actor {
            agent: "desk-a".into(),
            session: "desk-a-conn".into(),
        }),
        door: Door::Local,
        scopes: None,
    };
    let call = |name: &str, args: Value| {
        let r = c.call(name, args.as_object().cloned(), &who);
        assert_ne!(r.is_error, Some(true), "{:?}", r.structured_content);
        r
    };
    let head = |args: Value| {
        let r = call("brief", args);
        let text = serde_json::to_value(&r.content[0]).unwrap()["text"]
            .as_str()
            .unwrap()
            .to_owned();
        text[..text.find("\"goal\":").unwrap()].to_owned()
    };
    let first = brief(&c, json!({}));
    let sess = first["session"].as_str().unwrap();
    let held = json!({"session": sess, "rules_v": first["rules_v"]});

    let a = head(held.clone());
    assert!(
        a.contains("Never touch the test pump.") && a.contains("rules unchanged"),
        "{a}"
    );
    call(
        "apply",
        json!({"session": sess, "idempotency_key": "k-prefix-01",
               "ops":[{"op":"capture","subject":"synthetic item"}]}),
    );
    assert_eq!(head(held), a);

    // the full rules make a different head, itself the same each time
    let full = head(json!({"session": sess}));
    assert_ne!(full, a);
    assert!(full.contains("Prefer short names."), "{full}");
    assert_eq!(head(json!({"session": sess})), full);
}

/// FT-1668: with every ready ticket parked, a backlog idea is not proposed in
/// its place; a later comment un-parks, also a `WAKE:` line in the text.
#[test]
fn parked_ready_work_never_falls_through_to_work_not_ready() {
    let c = core();
    let who = Ident {
        actor: Some(Actor {
            agent: "desk-a".into(),
            session: "desk-a-conn".into(),
        }),
        door: Door::Local,
        scopes: None,
    };
    let call = |name: &str, args: Value| {
        let r = c.call(name, args.as_object().cloned(), &who);
        assert_ne!(r.is_error, Some(true), "{:?}", r.structured_content);
        r.structured_content.unwrap()
    };
    let p = call(
        "plan",
        json!({"ops":[
            {"op":"create","kind":"task","subject":"synthetic task","status":"todo",
             "body":"WAKE: the part arrives -> fit it"},
            {"op":"create","kind":"idea","subject":"synthetic idea"}]}),
    );
    call(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-park-0001"}),
    );
    let parked = brief(&c, json!({}));
    let task = parked["next"][0]["id"].clone();
    // the task is ready work, the idea is not
    assert!(parked["next"][0].get("ready").is_none(), "{parked}");
    assert_eq!(parked["next"][1]["ready"], json!(false), "{parked}");
    assert_eq!(parked["next_action"]["kind"], "wait", "{parked}");
    assert!(parked["next_action"].get("item").is_none(), "{parked}");

    call(
        "apply",
        json!({"idempotency_key": "k-park-0002",
               "ops":[{"op":"comment","id":task,"body":"go ahead"}]}),
    );
    let free = brief(&c, json!({}));
    assert_eq!(free["next_action"]["item"], task, "{free}");
}
