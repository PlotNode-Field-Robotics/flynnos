//! Ledger lane 2G: `brief` for a session bound to a work order. The parts have
//! their own tests; these cover the frame around them.

use disc_store_file::MemStore;
use flynnos_items::View;
use flynnos_items::canon::sha256_hex;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::brief::BriefCfg;
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_sextant::rules::{OwnerToken, Provenance, RuleRow, RuleSource, RuleStrength};
use flynnos_sextant::{Door, MemOpStore, Sextant, SextantConfig};
use flynnos_tron::{Done, Plugins, Principal, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

/// One safety rule and one other, synthetic text.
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

struct Rig {
    core: Core<MemStore>,
    sx: Arc<Sextant>,
    clock: Arc<ManualClock>,
}

/// A core with one ticket, FT-1, and one open work order for it, CP-1.
fn rig() -> Rig {
    let clock = Arc::new(ManualClock::new(1_796_472_000_000));
    let zone = HomeZone::default();
    let z = zone.clone();
    let mut b = Plugins::builder();
    b.add(flynnos_tickets::plugin(Arc::new(move |ms| z.date(ms))))
        .unwrap();
    b.add(flynnos_assets::plugin(flynnos_assets::computed::utc()))
        .unwrap();
    b.add(flynnos_tickets::blobs_plugin()).unwrap();
    b.add(flynnos_codex::plugin()).unwrap();
    b.add(flynnos_projects::plugin()).unwrap();
    let mut records = flynnos_records::plugin();
    records.rules.rules.clear();
    b.add(records).unwrap();
    let tron = Arc::new(
        Tron::boot(
            MemStore::new(),
            b.build(),
            TronConfig {
                owner_verifier: None,
                exporter: None,
                devices: None,
            },
            clock.clone(),
            Arc::new(CounterRng::default()),
        )
        .unwrap(),
    );
    let sx = Arc::new(
        Sextant::open(
            Box::new(MemOpStore::new(clock.clone())),
            clock.clone(),
            Arc::new(CounterRng::default()),
            SextantConfig::default(),
        )
        .unwrap(),
    );
    let setup = Principal::mcp("setup", "s0");
    let ops = json!([
        {"op":"create","kind":"task","fields":{"subject":"synthetic pump ticket","status":"todo"}},
        {"op":"create","kind":"handoff","fields":{"objective":"synthetic job",
            "remaining":["first line"],"receiver":"any","item":"FT-1","role":"builder"}}
    ]);
    let p = tron.plan(&setup, &ops, None).expect("plan");
    let Ok(Done::Applied(_)) = tron.apply(&setup, p.n, "k-wake-setup") else {
        panic!("not applied");
    };
    let mut cfg = BriefCfg::default();
    cfg.rules = Arc::new(TwoRules);
    let core = Core::new(
        tron,
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: zone,
        },
    )
    .with_sextant(sx.clone())
    .with_brief_cfg(cfg);
    Rig { core, sx, clock }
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

impl Rig {
    /// The structured answer, the brief's own text, and whether it is an
    /// error.
    fn brief(&self, args: Value) -> (Value, String, bool) {
        let r = self.core.call("brief", args.as_object().cloned(), &who());
        let text = r
            .content
            .first()
            .and_then(|c| c.as_text())
            .map(|t| t.text.clone())
            .unwrap_or_default();
        (
            r.structured_content.clone().unwrap_or(Value::Null),
            text,
            r.is_error.unwrap_or(false),
        )
    }

    fn ok(&self, args: Value) -> (Value, String) {
        let (v, text, err) = self.brief(args);
        assert!(!err, "{v}");
        (v, text)
    }
}

/// Where each of `keys` starts in `text`.
fn places(text: &str, keys: &[&str]) -> Vec<usize> {
    keys.iter()
        .map(|k| {
            text.find(&format!("\"{k}\":"))
                .unwrap_or_else(|| panic!("{k} is missing: {text}"))
        })
        .collect()
}

#[test]
fn a_brief_with_work_binds_the_session_and_answers_with_the_pack() {
    let t = rig();
    let (v, text) = t.ok(json!({"work":"CP-1"}));
    let at = places(
        &text,
        &[
            "v", "session", "marker", "health", "card", "rules", "next", "as_of",
        ],
    );
    assert!(at.windows(2).all(|w| w[0] < w[1]), "{text}");
    assert_eq!(v["card"]["work"], "CP-1", "{v}");
    assert_eq!(v["card"]["ticket"], "FT-1", "{v}");
    assert_eq!(v["card"]["role"], "builder", "{v}");
    assert_eq!(v["next"]["ops"][0]["op"], "accept_handoff", "{v}");
    assert_eq!(v["rules"].as_array().unwrap().len(), 1, "{v}");
    assert_eq!(v["rules"][0]["id"], "RL-1", "{v}");
    assert!(v.get("model").is_none(), "{v}");
    assert!(text.len() as f64 / 2.19 <= 1500.0, "{}", text.len());

    let s = t.sx.session(v["session"].as_str().unwrap()).unwrap();
    assert_eq!(s.work, Some(1));
    assert_eq!(s.briefs, 1);
    let hash = sha256_hex(text.as_bytes());
    assert_eq!(s.brief_hash.as_deref(), Some(&hash[..16]));
}

#[test]
fn a_bound_session_gets_the_pack_again_and_can_be_found_by_the_harness_id() {
    let t = rig();
    let (v, _) = t.ok(json!({"work":"CP-1","client_session":"harness-1"}));
    let sid = v["session"].clone();
    for args in [
        json!({"session":sid}),
        json!({"client_session":"harness-1","lost_context":true}),
    ] {
        let (again, _) = t.ok(args);
        assert_eq!(again["session"], sid, "{again}");
        assert_eq!(again["card"]["resumed"], true, "{again}");
        assert_eq!(again["rules"][0]["id"], "RL-1", "{again}");
    }
}

#[test]
fn a_session_with_no_order_gets_the_plain_brief() {
    let t = rig();
    let (first, _) = t.ok(json!({}));
    assert!(first.get("as_of").is_none(), "{first}");
    assert!(first.get("cut").is_some(), "{first}");
    // a harness id nobody has seen is a cold start, not an error
    let (named, _) = t.ok(json!({"client_session":"harness-2","lost_context":true}));
    let sid = named["session"].as_str().unwrap().to_owned();
    assert!(named.get("as_of").is_none(), "{named}");
    let s = t.sx.session(&sid).unwrap();
    assert_eq!((s.work, s.client.as_deref()), (None, Some("harness-2")));
    let (found, _) = t.ok(json!({"client_session":"harness-2","lost_context":true}));
    assert_eq!(found["session"], sid.as_str(), "{found}");
}

#[test]
fn a_silent_session_is_taken_over_and_an_awake_one_is_only_named() {
    let t = rig();
    let (a, _) = t.ok(json!({"work":"CP-1"}));
    let (b, _) = t.ok(json!({"work":"CP-1"}));
    assert!(b["card"].get("takeover").is_none(), "{b}");
    assert_eq!(b["card"]["also_on_it"], a["session"], "{b}");

    t.clock.advance(16 * 60_000);
    let (c, _) = t.ok(json!({"work":"CP-1"}));
    assert_eq!(c["card"]["takeover"], true, "{c}");
    assert_eq!(c["card"]["resumed"], true, "{c}");
    let from = c["card"]["from"].as_str().unwrap();
    assert_eq!(c["card"]["sheet"], format!("get @session/{from}"), "{c}");
}

#[test]
fn the_smallest_budget_keeps_the_safety_rules() {
    let t = rig();
    let (v, _) = t.ok(json!({"work":"CP-1","budget":500}));
    assert_eq!(v["rules"][0]["text"], "Never touch the test pump.", "{v}");
    assert!(v.get("next").is_some(), "{v}");
}

#[test]
fn what_is_not_a_work_order_is_refused_and_nothing_is_bound() {
    let t = rig();
    for work in ["CP-9", "FT-1", "nothing"] {
        let (v, _, err) = t.brief(json!({"work":work}));
        assert!(err, "{v}");
        assert_eq!(v["error"]["argument"], "/work", "{v}");
    }
    assert!(t.sx.registry().is_empty());
    let (v, _, err) = t.brief(json!({"work":"CP-1","mode":"session"}));
    assert!(err, "{v}");
    assert_eq!(v["error"]["argument"], "/work", "{v}");
    let (v, _, err) = t.brief(json!({"client_session":"two words"}));
    assert!(err, "{v}");
    assert_eq!(v["error"]["argument"], "/client_session", "{v}");
}

#[test]
fn reconcile_is_answered_in_the_pack() {
    let t = rig();
    let (v, _) = t.ok(json!({"work":"CP-1","reconcile":{"wake":"wake-1","check":["FT-1@v:1"]}}));
    assert_eq!(v["reconcile"]["wake"], "ok", "{v}");
    assert_eq!(v["reconcile"]["current"][0], "FT-1@v:1", "{v}");
}
