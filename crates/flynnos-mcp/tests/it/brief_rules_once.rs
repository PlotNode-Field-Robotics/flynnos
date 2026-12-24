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

/// FT-1879: a brief says when a rule is out of force, over the real records
/// source on a ledger without their CLU rules (an agent can alter a rule).
mod missing {
    use super::*;
    use flynnos_sextant::rules::RuleGaps;
    use flynnos_tron::{Done, OwnerProof, OwnerVerifier, Plugins, Principal};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Verifier;
    impl OwnerVerifier for Verifier {
        fn verify(&self, _session: &str, p: &OwnerProof) -> bool {
            p.signature == b"ok"
        }
    }

    struct Rig {
        core: Core<MemStore>,
        tron: Arc<Tron<MemStore>>,
    }

    impl Rig {
        fn new() -> Rig {
            Rig::with(Arc::new(flynnos_records::RecordRules))
        }

        fn with(rules: Arc<dyn RuleSource + Send + Sync>) -> Rig {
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
                        owner_verifier: Some(Arc::new(Verifier)),
                        exporter: None,
                        devices: None,
                    },
                    clock.clone(),
                    Arc::new(CounterRng::default()),
                )
                .unwrap(),
            );
            let sx = Sextant::open(
                Box::new(MemOpStore::new(clock.clone())),
                clock,
                Arc::new(CounterRng::default()),
                SextantConfig::default(),
            )
            .unwrap();
            let mut cfg = BriefCfg::default();
            cfg.rules = rules;
            let core = Core::new(
                tron.clone(),
                Config {
                    read_only: false,
                    human: false,
                    default_actor: None,
                    time_zone: zone,
                },
            )
            .with_sextant(Arc::new(sx))
            .with_brief_cfg(cfg);
            Rig { core, tron }
        }

        fn owner(&self) -> Principal {
            let proof = OwnerProof {
                key_id: "owner-key".into(),
                signed: b"cli-1".to_vec(),
                signature: b"ok".to_vec(),
            };
            let cli = Principal::cli("owner-cli", "cli-1");
            self.tron.owner(&cli, &proof).unwrap()
        }

        fn write(&self, who: &Principal, op: Value) -> Vec<String> {
            let p = self.tron.plan(who, &json!([op]), None).unwrap();
            let key = format!("k-missing-{:06}", p.n);
            let Ok(Done::Applied(a)) = self.tron.apply(who, p.n, &key) else {
                panic!("not applied");
            };
            a.committed
                .created
                .iter()
                .map(|c| flynnos_items::ids::display(c.0))
                .collect()
        }

        fn propose(&self, code: &str, strength: &str) -> String {
            let agent = Principal::mcp("claude", "s1");
            let fields = json!({"code":code,"group":"S","text":format!("text of {code}"),
                "strength":strength,"scope":"all","decisions":["F-069.3"]});
            self.write(&agent, json!({"op":"create","kind":"rule","fields":fields}))
                .remove(0)
        }

        fn live(&self, code: &str, strength: &str) -> String {
            let r = self.propose(code, strength);
            self.write(&self.owner(), json!({"op":"confirm","id":r}));
            r
        }

        fn set(&self, id: &str, set: Value) {
            self.update(&Principal::mcp("claude", "s1"), id, set);
        }

        fn update(&self, who: &Principal, id: &str, set: Value) {
            let n = flynnos_items::plan::parse_id(&**self.tron.reader().schema(), id).unwrap();
            let v = self
                .tron
                .reader()
                .read(|v, _| format!("v:{}", v.items[&n].version));
            self.write(
                who,
                json!({"op":"update","id":id,"expected_version":v,"set":set,"reason":"test"}),
            );
        }

        fn health(b: &Value) -> (String, Vec<String>) {
            let why = b["health"]["why"].as_array().unwrap();
            (
                b["health"]["rules_missing"]
                    .as_str()
                    .unwrap_or("")
                    .to_owned(),
                why.iter().map(|w| w.as_str().unwrap().to_owned()).collect(),
            )
        }
    }

    #[test]
    fn a_fresh_install_and_a_proposed_or_retired_rule_are_quiet() {
        let t = Rig::new();
        let b = brief(&t.core, json!({}));
        assert_eq!(Rig::health(&b).0, "", "{b}");
        assert!(!Rig::health(&b).1.contains(&"no_safety_rules".to_owned()));
        t.propose("RULE-S-01", "safety");
        t.live("RULE-S-02", "safety");
        let gone = t.live("RULE-W-01", "must");
        t.write(&t.owner(), json!({"op":"retire","id":gone,"by":"F-070"}));
        for args in [json!({}), json!({"mode":"session"})] {
            let b = brief(&t.core, args);
            assert!(!b.to_string().contains("rules_missing"), "{b}");
            assert!(!b.to_string().contains("rule_altered"), "{b}");
            assert!(!b.to_string().contains("no_safety_rules"), "{b}");
        }
    }

    #[test]
    fn an_altered_rule_is_named_and_its_text_is_not_shown() {
        let t = Rig::new();
        t.live("RULE-S-01", "safety");
        let r = t.live("RULE-W-01", "must");
        let before = brief(&t.core, json!({}));
        t.set(&r, json!({"text":"synthetic altered words"}));

        let b = brief(&t.core, json!({"rules_v": before["rules_v"]}));
        assert_ne!(b["rules_v"], before["rules_v"]);
        assert!(b.get("rules_note").is_none(), "{b}");
        let (line, why) = Rig::health(&b);
        assert_eq!(
            line,
            format!(
                "{r} was changed after Flynn confirmed it; it is not in force here. Ask Flynn."
            )
        );
        assert!(why.contains(&"rule_altered".to_owned()), "{why:?}");
        assert_eq!(b["health"]["safe"], "no");
        assert!(!b["rules"].to_string().contains("synthetic altered"));
        assert!(!b["health"].to_string().contains("synthetic altered"));

        // holding the current rules_v is still not told "unchanged"
        let again = brief(&t.core, json!({"rules_v": b["rules_v"]}));
        assert!(again.get("rules_note").is_none(), "{again}");

        // a small budget keeps the line
        let small = brief(&t.core, json!({"budget": 500}));
        assert_eq!(small["health"]["rules_missing"], json!(line), "{small}");

        let s = brief(&t.core, json!({"mode":"session"}));
        assert_eq!(s["health"]["rules_missing"], json!(line), "{s}");
        assert_eq!(s["health"]["safe"], "no");
        assert!(!s.to_string().contains("synthetic altered"), "{s}");
    }

    #[test]
    fn losing_the_last_safety_rule_is_said() {
        let t = Rig::new();
        let r = t.live("RULE-S-01", "safety");
        t.write(&t.owner(), json!({"op":"retire","id":r,"by":"F-070"}));
        for args in [json!({}), json!({"mode":"session"})] {
            let b = brief(&t.core, args);
            let (line, why) = Rig::health(&b);
            assert_eq!(line, "No safety rule is in force. Ask Flynn.");
            assert!(why.contains(&"no_safety_rules".to_owned()));
            assert!(!why.contains(&"rule_altered".to_owned()));
        }
    }

    fn put_back() -> Value {
        json!({"state":"proposed","text":"synthetic altered words"})
    }

    #[test]
    fn a_rule_an_agent_put_back_is_named_with_the_agent() {
        let t = Rig::new();
        t.live("RULE-S-01", "safety");
        let mine = t.live("RULE-W-01", "must");
        let r = t.live("RULE-W-02", "must");
        t.update(&t.owner(), &mine, put_back());
        let before = brief(&t.core, json!({}));
        assert_eq!(Rig::health(&before).0, "", "the owner's own step: {before}");
        t.set(&r, put_back());

        let line = format!(
            "{r} was in force; claude changed it and it now waits for Flynn's yes. It is not in force here."
        );
        let b = brief(&t.core, json!({"rules_v": before["rules_v"]}));
        assert_ne!(b["rules_v"], before["rules_v"]);
        assert_eq!(Rig::health(&b).0, line);
        assert!(Rig::health(&b).1.contains(&"rule_waiting".to_owned()));
        assert_eq!(b["health"]["safe"], before["health"]["safe"]);
        assert!(!b["rules"].to_string().contains("synthetic altered"));
        // the new rules_v is truthfully unchanged, and the line still comes
        let again = brief(&t.core, json!({"rules_v": b["rules_v"]}));
        assert!(again.get("rules_note").is_some(), "{again}");
        assert_eq!(Rig::health(&again).0, line);
        let small = brief(&t.core, json!({"budget": 500}));
        assert_eq!(small["health"]["rules_missing"], json!(line), "{small}");
        let s = brief(&t.core, json!({"mode":"session"}));
        assert_eq!(s["health"]["rules_missing"], json!(line), "{s}");
        assert!(!s.to_string().contains("synthetic altered"), "{s}");

        t.write(&t.owner(), json!({"op":"confirm","id":r}));
        let b = brief(&t.core, json!({}));
        assert_eq!(Rig::health(&b).0, "", "{b}");
    }

    /// The store here has no CLU rules: with them an agent cannot do this.
    #[test]
    fn a_waiting_safety_rule_is_not_safe_and_many_are_counted() {
        let t = Rig::new();
        t.live("RULE-S-01", "safety");
        let safety = t.live("RULE-S-02", "safety");
        t.set(&safety, put_back());
        let b = brief(&t.core, json!({}));
        assert_eq!(b["health"]["safe"], "no", "{b}");
        for n in 1..=6 {
            let r = t.live(&format!("RULE-W-0{n}"), "must");
            t.set(&r, put_back());
        }
        let line = Rig::health(&brief(&t.core, json!({}))).0;
        assert!(line.starts_with("7 rules were in force"), "{line}");
        assert!(line.contains(" and 2 more."), "{line}");
        assert_eq!(line.matches("(changed by claude)").count(), 5, "{line}");
    }

    /// The records source, counting how often the gaps are worked out.
    struct Counting(Arc<AtomicUsize>);

    impl RuleSource for Counting {
        fn rules(&self, view: &View) -> Vec<RuleRow> {
            flynnos_records::RecordRules.rules(view)
        }
        fn gaps(&self, view: &View) -> RuleGaps {
            self.0.fetch_add(1, Ordering::Relaxed);
            flynnos_records::RecordRules.gaps(view)
        }
    }

    #[test]
    fn the_gaps_are_worked_out_again_only_after_a_write() {
        let worked = Arc::new(AtomicUsize::new(0));
        let t = Rig::with(Arc::new(Counting(worked.clone())));
        let r = t.live("RULE-W-01", "must");
        brief(&t.core, json!({}));
        brief(&t.core, json!({}));
        assert_eq!(worked.load(Ordering::Relaxed), 1);
        t.set(&r, put_back());
        let b = brief(&t.core, json!({}));
        assert_eq!(worked.load(Ordering::Relaxed), 2);
        assert!(Rig::health(&b).0.starts_with(&r), "{b}");
    }
}
