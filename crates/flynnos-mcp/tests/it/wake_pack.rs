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

// ---- every part of the pack, through `brief`, with the parts built

/// One safety rule and `0` more, synthetic text.
struct ManyRules(usize);

impl RuleSource for ManyRules {
    fn rules(&self, _view: &View) -> Vec<RuleRow> {
        let owner = Provenance::Owner(OwnerToken::mint());
        let mk = |id: String, s: RuleStrength, text: &str| {
            RuleRow::from_owner(&owner, &id, s, "all", text, "F-1").expect("an owner rule builds")
        };
        let safety = mk(
            "RL-1".into(),
            RuleStrength::Safety,
            "Never touch the test pump.",
        );
        let others = (0..self.0).map(|i| {
            let text = "Keep every synthetic name short and plain in this test ledger.";
            mk(format!("RL-{}", i + 2), RuleStrength::Should, text)
        });
        std::iter::once(safety).chain(others).collect()
    }
}

/// The parts, in pack order.
const PARTS: [&str; 8] = [
    "rules_scope",
    "work",
    "desk",
    "yours",
    "said",
    "withdrawn",
    "since",
    "waiting_on_flynn",
];

/// A lead with its own order, and others writing around it.
struct Push {
    core: Core<MemStore>,
    sx: Arc<Sextant>,
    lead: String,
    keys: u32,
}

impl Push {
    fn call(&self, tool: &str, args: Value) -> Value {
        let r = self.core.call(tool, args.as_object().cloned(), &who());
        let out = r.structured_content.clone().unwrap_or(Value::Null);
        assert_ne!(r.is_error, Some(true), "{tool}: {out}");
        out
    }

    /// Ops written by another agent, straight to the kernel.
    fn other(&mut self, ops: Value) {
        self.write("other", "s-other", ops);
    }

    /// Ops written by `agent` in `session`, straight to the kernel.
    fn write(&mut self, agent: &str, session: &str, ops: Value) {
        self.keys += 1;
        let p = Principal::mcp(agent, session);
        let plan = self.core.tron.plan(&p, &ops, None).expect("plan");
        let key = format!("k-push-{:04}", self.keys);
        let Ok(Done::Applied(_)) = self.core.tron.apply(&p, plan.n, &key) else {
            panic!("not applied: {ops}");
        };
    }

    fn version(&self, id: &str) -> String {
        let n = flynnos_items::plan::parse_id(&**self.core.store.schema(), id).unwrap();
        self.core
            .store
            .read(|v, _| format!("v:{}", v.items[&n].version))
    }
}

/// `n` of everything a part lists: orders out, superseded tickets, tickets
/// waiting on the owner and writes of the lead's own.
fn push_of(n: usize, rules: usize) -> Push {
    let clock = Arc::new(ManualClock::new(1_796_472_000_000));
    let zone = HomeZone::default();
    let tron = Arc::new(
        Tron::boot(
            MemStore::new(),
            flynnos_mcp::default_plugins(&zone).unwrap(),
            TronConfig::default(),
            clock.clone(),
            Arc::new(CounterRng::default()),
        )
        .unwrap(),
    );
    let sx = Arc::new(
        Sextant::open(
            Box::new(MemOpStore::new(clock.clone())),
            clock,
            Arc::new(CounterRng::default()),
            SextantConfig::default(),
        )
        .unwrap(),
    );
    let mut cfg = BriefCfg::default();
    cfg.rules = Arc::new(ManyRules(rules));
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
    let mut p = Push {
        core,
        sx,
        lead: String::new(),
        keys: 0,
    };

    // FT-1 is the lead's ticket; FT-2 to FT-(n+1) are superseded later
    let task = |title: String| json!({"op":"create","kind":"task","fields":{"subject":title,"status":"todo"}});
    let mut ops = vec![task("synthetic push".into())];
    ops.extend((0..n).map(|i| task(format!("synthetic old way {i}"))));
    ops.push(
        json!({"op":"create","kind":"handoff","fields":{"objective":"run the synthetic push",
        "remaining":["all lines answered"],"receiver":"any","item":"FT-1","role":"pm"}}),
    );
    p.other(Value::Array(ops));
    // linked to the lead's ticket, so inside its scope
    for i in 0..n {
        p.other(json!([{"op":"link","from":"FT-1","type":"relates",
            "to":format!("FT-{}", i + 2)}]));
    }
    let first = p.call("brief", json!({"work":"CP-1","budget":50000}));
    p.lead = first["session"].as_str().unwrap().to_owned();

    for i in 0..n {
        // an order the lead has out: only its issuer is its parent
        let lead = p.lead.clone();
        p.write(
            "other",
            &lead,
            json!([{"op":"create","kind":"handoff","fields":{"objective":"synthetic help",
            "remaining":["one line"],"receiver":"any","item":"FT-1","role":"builder",
            "parent":lead}}]),
        );
        // a ticket that waits on the owner
        p.other(json!([{"op":"create","kind":"task","fields":{
            "subject":format!("synthetic question {i}"),"status":"todo","waiting_on":"flynn"}}]));
        // the old way is superseded
        let new = format!("synthetic new way {i}");
        p.other(
            json!([{"op":"create","kind":"task","fields":{"subject":new,"status":"todo"},
            "links":[{"type":"supersedes","to":format!("FT-{}", i + 2)}]}]),
        );
        // and it changed, by another session
        let id = format!("FT-{}", i + 2);
        p.other(
            json!([{"op":"update","id":id,"expected_version":p.version(&id),
            "set":{"status":"doing"},"reason":"synthetic"}]),
        );
        // the lead writes down what the owner said
        p.call(
            "comment",
            json!({"session":p.lead,"id":"FT-1",
                "body":format!("Flynn 2026-03-09 17:{i:02}: \"paint synthetic gate {i} green\""),
                "idempotency_key":format!("k-said-{i:04}")}),
        );
    }
    p
}

#[test]
fn every_part_appears_in_pack_order() {
    let p = push_of(2, 2);
    let r = p.core.call(
        "brief",
        json!({"session":p.lead,"budget":50000})
            .as_object()
            .cloned(),
        &who(),
    );
    let text = r.content[0].as_text().unwrap().text.clone();
    // each key with the bracket that opens its value, so that a field of the
    // same name inside another part is not taken for it
    let mut keys = vec![("card", '{'), ("rules", '[')];
    keys.extend(PARTS.map(|k| (k, '{')));
    keys.extend([("next", '{'), ("as_of", '{')]);
    let at: Vec<usize> = keys
        .iter()
        .map(|(k, open)| {
            text.find(&format!(",\"{k}\":{open}"))
                .unwrap_or_else(|| panic!("{k} is missing: {text}"))
        })
        .collect();
    assert!(at.windows(2).all(|w| w[0] < w[1]), "{text}");
    let v = r.structured_content.unwrap();
    assert!(v.get("cut").is_none(), "{v}");
    assert_eq!(v["rules"][0]["id"], "RL-1", "{v}");
    // the session is told what it was served, for the footer
    let s = p.sx.session(&p.lead).unwrap();
    assert_eq!(s.rules_v.as_deref(), v["card"]["rules_v"].as_str());
}

#[test]
fn a_small_budget_cuts_every_part_but_the_job_and_the_withdrawn() {
    let p = push_of(8, 20);
    let v = p.call("brief", json!({"session":p.lead,"budget":500}));
    for part in [
        "rules_scope",
        "desk",
        "yours",
        "said",
        "since",
        "waiting_on_flynn",
    ] {
        assert!(v.get(part).is_none(), "{part}: {v}");
        assert!(v["cut"][part].is_string(), "{part}: {v}");
    }
    assert!(v["work"].is_object(), "{v}");
    assert_eq!(v["withdrawn"]["rows"].as_array().unwrap().len(), 1, "{v}");
    assert!(v["cut"]["withdrawn"].is_string(), "{v}");
    assert_eq!(v["rules"][0]["text"], "Never touch the test pump.", "{v}");
    assert!(v["next"].is_object(), "{v}");
}

// ---- regressions: nothing is lost without a word

#[test]
fn a_compacted_lead_gets_the_owners_words_again() {
    let p = push_of(2, 2);
    let ask = |extra: bool| {
        let mut args = json!({"session":p.lead,"budget":50000});
        if extra {
            args["lost_context"] = json!(true);
        }
        p.call("brief", args)
    };
    let said = |v: &Value| v["said"]["rows"].as_array().map_or(0, Vec::len);
    assert_eq!(said(&ask(false)), 2);
    // delivered once, so not repeated
    assert_eq!(said(&ask(false)), 0);
    let back = ask(true);
    assert_eq!(said(&back), 2, "{back}");
    assert!(back["withdrawn"]["rows"].is_array(), "{back}");
}

#[test]
fn the_call_named_for_cut_withdrawals_returns_them() {
    let p = push_of(8, 20);
    let small = p.call("brief", json!({"session":p.lead,"budget":500}));
    assert_eq!(small["withdrawn"]["rows"].as_array().unwrap().len(), 1);
    let named = small["cut"]["withdrawn"].as_str().unwrap();
    let args = named.strip_prefix("brief ").expect("a brief call");
    let args: Value = serde_json::from_str(args).expect("its arguments");
    let whole = p.call("brief", args);
    let rows = whole["withdrawn"]["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 8, "{whole}");
}

#[test]
fn a_voided_order_says_who_voided_it_and_to_stop() {
    let t = rig();
    let (first, _) = t.ok(json!({"work":"CP-1"}));
    let who = Principal::mcp("setup", "s0");
    let ops = json!([{"op":"void","id":"CP-1","expected_version":"v:1","reason":"synthetic"}]);
    let p = t.core.tron.plan(&who, &ops, None).expect("plan");
    let Ok(Done::Applied(_)) = t.core.tron.apply(&who, p.n, "k-wake-void") else {
        panic!("not applied");
    };
    for args in [json!({"session":first["session"]}), json!({"work":"CP-1"})] {
        let (v, _) = t.ok(args);
        assert_eq!(v["next"]["do"], "stop", "{v}");
        let why = v["next"]["why"].as_str().unwrap();
        assert!(why.contains("CP-1 was voided by setup"), "{why}");
        assert!(v["card"]["voided"]["at"].is_string(), "{v}");
        assert!(v.get("work").is_none(), "{v}");
        assert_eq!(v["rules"][0]["id"], "RL-1", "{v}");
    }
}

#[test]
fn an_answer_an_agent_takes_back_is_disputed_and_stays_in_force_everywhere() {
    let t = rig();
    let call = |tool: &str, args: Value| {
        let r = t.core.call(tool, args.as_object().cloned(), &who());
        let out = r.structured_content.clone().unwrap_or(Value::Null);
        assert_ne!(r.is_error, Some(true), "{tool} {args}: {out}");
        out
    };
    call(
        "apply",
        json!({"ops":[{"op":"relay_answer","about":"FT-1",
            "qs":[{"n":1,"q":"Keep the old light?","rec":"yes"}],
            "answers":[{"n":1,"choice":"yes"}],
            "words":"yes keep it","said_at":"2026-03-09T17:29"}],
            "idempotency_key":"k-wake-answer-1"}),
    );
    let answer = t.core.store.read(|v, _| {
        let no = v.comments.values().flatten().map(|c| c.no).max();
        format!("cm-{}", no.expect("the answer is a comment"))
    });
    call(
        "apply",
        json!({"ops":[{"op":"comment","id":"FT-1","body":"I think that was wrong",
            "reverses":answer}],"idempotency_key":"k-wake-takeback-1"}),
    );

    let (pack, _) = t.ok(json!({"work":"CP-1"}));
    let reached = &pack["withdrawn"]["reached"];
    assert_eq!(
        reached["disputed"][0]["disputed"],
        answer.as_str(),
        "{pack}"
    );
    assert!(pack["withdrawn"].get("rows").is_none(), "{pack}");

    let status = call("get", json!({"ids":["@status"]})).to_string();
    let disputed = format!("{answer} is disputed, still in force");
    assert!(status.contains(&disputed), "{status}");
    assert!(!status.contains("was withdrawn"), "{status}");

    // the board and `get` list nothing as withdrawn
    for args in [
        json!({"ids":["@now"]}),
        json!({"ids":["FT-1"],"view":"full"}),
    ] {
        let got = call("get", args).to_string();
        assert!(!got.contains("withdrawn"), "{got}");
    }
}
