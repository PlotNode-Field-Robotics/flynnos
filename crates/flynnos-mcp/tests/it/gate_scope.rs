//! Tests of ledger lane 2F: a session bound to a work order is judged inside
//! its scope, and its footer says `restarted` once and `rules:changed`. A
//! session with no order is told what it was before.

use disc_store_file::MemStore;
use flynnos_items::TestSchema;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::brief::BriefCfg;
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_sextant::gate::GateMode;
use flynnos_sextant::rules::{OwnerToken, Provenance, RuleRow, RuleSource, RuleStrength};
use flynnos_sextant::{Door, MemOpStore, Sextant, SextantConfig};
use flynnos_tron::{Plugins, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

struct Rules;

impl RuleSource for Rules {
    fn rules(&self, _view: &flynnos_items::View) -> Vec<RuleRow> {
        let owner = Provenance::Owner(OwnerToken::mint());
        vec![
            RuleRow::from_owner(
                &owner,
                "RL-1",
                RuleStrength::Safety,
                "all",
                "Never touch the test pump.",
                "F-1",
            )
            .expect("an owner rule builds"),
        ]
    }
}

struct T {
    core: Core<MemStore>,
    sx: Arc<Sextant>,
    tron: Arc<Tron<MemStore>>,
    clock: Arc<ManualClock>,
    ops: MemOpStore,
    keys: std::cell::Cell<u32>,
}

fn sextant(ops: &MemOpStore, clock: &Arc<ManualClock>) -> Arc<Sextant> {
    Arc::new(
        Sextant::open(
            Box::new(ops.clone()),
            clock.clone(),
            Arc::new(CounterRng::default()),
            SextantConfig::default(),
        )
        .unwrap(),
    )
}

fn core(tron: &Arc<Tron<MemStore>>, sx: &Arc<Sextant>, stale_after_events: u64) -> Core<MemStore> {
    let mut cfg = BriefCfg::default();
    cfg.gate = GateMode::Warn;
    cfg.stale_after_events = stale_after_events;
    cfg.rules = Arc::new(Rules);
    Core::new(
        tron.clone(),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: HomeZone::default(),
        },
    )
    .with_sextant(sx.clone())
    .with_brief_cfg(cfg)
}

fn t(stale_after_events: u64) -> T {
    let clock = Arc::new(ManualClock::new(10_000_000));
    let tron = Arc::new(
        Tron::boot(
            MemStore::new(),
            Plugins::schema_only(Arc::new(TestSchema::default())),
            TronConfig::default(),
            clock.clone(),
            Arc::new(CounterRng::default()),
        )
        .unwrap(),
    );
    let ops = MemOpStore::new(clock.clone());
    let sx = sextant(&ops, &clock);
    T {
        core: core(&tron, &sx, stale_after_events),
        sx,
        tron,
        clock,
        ops,
        keys: std::cell::Cell::new(0),
    }
}

fn who(n: &str) -> Ident {
    Ident {
        actor: Some(Actor {
            agent: n.into(),
            session: format!("{n}-conn"),
        }),
        door: Door::Local,
        scopes: None,
    }
}

fn footer_of(r: &rmcp::model::CallToolResult) -> String {
    let c = serde_json::to_value(&r.content).unwrap();
    c.as_array().unwrap().last().unwrap()["text"]
        .as_str()
        .unwrap()
        .to_owned()
}

impl T {
    fn ok(&self, name: &str, args: Value, w: &Ident) -> rmcp::model::CallToolResult {
        let r = self.core.call(name, args.as_object().cloned(), w);
        assert_ne!(r.is_error, Some(true), "{name}: {:?}", r.structured_content);
        r
    }

    fn key(&self) -> String {
        self.keys.set(self.keys.get() + 1);
        format!("k-scope-{:04}", self.keys.get())
    }

    /// The session handle and the rules version a full brief served.
    fn brief(&self, w: &Ident) -> (String, String) {
        let b = self.ok("brief", json!({}), w).structured_content.unwrap();
        let text = |k: &str| b[k].as_str().unwrap().to_owned();
        (text("session"), text("rules_v"))
    }

    fn create(&self, w: &Ident, sid: &str, n: usize) {
        let ops: Vec<Value> = (0..n)
            .map(|i| json!({"op":"create","kind":"task","fields":{"title":format!("toy {i}")}}))
            .collect();
        let p = self.ok("plan", json!({"ops":ops,"session":sid}), w);
        let pid = p.structured_content.unwrap()["plan_id"].clone();
        let args = json!({"plan_id":pid,"session":sid,"idempotency_key":self.key()});
        self.ok("apply", args, w);
    }

    /// The footer of a gated write that changes nothing.
    fn dry_run(&self, w: &Ident, sid: &str) -> String {
        let ops = json!([{"op":"create","kind":"task","fields":{"title":"probe"}}]);
        footer_of(&self.ok("plan", json!({"ops":ops,"session":sid}), w))
    }

    fn find_footer(&self, w: &Ident, sid: &str) -> String {
        let args = json!({"queries":[{"kinds":["task"],"count_only":true}],"session":sid});
        footer_of(&self.ok("find", args, w))
    }

    fn restart(&mut self, stale_after_events: u64) {
        self.clock.advance(60_000);
        self.sx = sextant(&self.ops, &self.clock);
        self.core = core(&self.tron, &self.sx, stale_after_events);
    }
}

#[test]
fn foreign_changes_outside_the_scope_do_not_make_a_bound_session_stale() {
    let t = t(200);
    let (a, b, c) = (who("desk-a"), who("desk-b"), who("desk-c"));
    let (bound, _) = t.brief(&a);
    let (plain, _) = t.brief(&c);
    assert!(t.sx.bind(&bound, Some(900), None, None));
    let (other, _) = t.brief(&b);
    for _ in 0..5 {
        t.create(&b, &other, 50);
    }
    let f = t.dry_run(&a, &bound);
    assert!(!f.contains("gate:") && !f.contains("drift:"), "{f}");
    // the same changes, seen by a session with no order: as before
    let f = t.dry_run(&c, &plain);
    assert!(f.contains("gate:warn(stale_drift)"), "{f}");
    assert!(f.contains("drift:"), "{f}");
}

#[test]
fn changes_inside_the_scope_still_count() {
    let t = t(10);
    let (a, b) = (who("desk-a"), who("desk-b"));
    let (bound, _) = t.brief(&a);
    t.create(&a, &bound, 1);
    let claim = json!({"ids":["FT-1"],"ttl_s":600,"session":bound,"idempotency_key":t.key()});
    t.ok("claim", claim, &a);
    assert!(t.sx.bind(&bound, Some(900), None, None));
    let (other, _) = t.brief(&b);
    for i in 0..25 {
        let args = json!({"id":"FT-1","body":format!("note {i}"),"session":other,
            "idempotency_key":t.key()});
        t.ok("comment", args, &b);
    }
    let f = t.dry_run(&a, &bound);
    assert!(f.contains("gate:warn(stale_drift)"), "{f}");
    assert!(f.contains("drift:") || f.contains("changed:"), "{f}");
}

#[test]
fn a_restart_is_said_once_and_only_to_a_bound_session() {
    let mut t = t(200);
    let (a, c) = (who("desk-a"), who("desk-c"));
    let (bound, _) = t.brief(&a);
    let (plain, _) = t.brief(&c);
    assert!(t.sx.bind(&bound, Some(900), None, None));
    let before = t.find_footer(&a, &bound);
    assert!(!before.contains("restarted"), "{before}");
    let plain_before = t.find_footer(&c, &plain);
    t.restart(200);
    // 10_060_000 ms is 19:47 in the default zone
    let f = t.find_footer(&a, &bound);
    assert!(f.ends_with(" · restarted 19:47 · call brief"), "{f}");
    assert_eq!(t.find_footer(&a, &bound), before);
    assert_eq!(t.find_footer(&c, &plain), plain_before);
    // a session minted after the start has lived through no restart
    let (late, _) = t.brief(&a);
    assert!(t.sx.bind(&late, Some(900), None, None));
    let f = t.find_footer(&a, &late);
    assert!(!f.contains("restarted"), "{f}");
}

#[test]
fn rules_changed_is_said_when_the_served_version_is_not_the_current_one() {
    let t = t(200);
    let (a, c) = (who("desk-a"), who("desk-c"));
    let (bound, rules_v) = t.brief(&a);
    let (plain, _) = t.brief(&c);
    assert!(t.sx.bind(&bound, Some(900), None, None));
    assert!(t.sx.set_served(&bound, Some(&rules_v), None));
    let f = t.find_footer(&a, &bound);
    assert!(!f.contains("rules:changed"), "{f}");
    for sid in [&bound, &plain] {
        assert!(t.sx.set_served(sid, Some("r-00000000"), None));
    }
    let f = t.find_footer(&a, &bound);
    assert!(f.ends_with(" · rules:changed · call brief"), "{f}");
    // no order: nothing is added
    let f = t.find_footer(&c, &plain);
    assert!(!f.contains("rules:changed"), "{f}");
}
