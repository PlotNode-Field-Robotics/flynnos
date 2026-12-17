//! `get @orientation` (Stage 7, FT-193): each counter from synthetic sessions
//! and records, the windows, and the numbers that must stay null. Synthetic
//! data only.

use disc_store_file::MemStore;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::brief::BriefCfg;
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_sextant::gate::GateMode;
use flynnos_sextant::{Door, MemOpStore, Sextant, SextantConfig};
use flynnos_tron::{Done, Principal, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

const DAY: i64 = 86_400_000;
const T: i64 = 1_796_472_000_000;

struct Rig {
    clock: Arc<ManualClock>,
    tron: Arc<Tron<MemStore>>,
    core: Core<MemStore>,
    keys: u32,
}

fn rig(with_sextant: bool) -> Rig {
    let clock = Arc::new(ManualClock::new(T));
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
            clock.clone(),
            Arc::new(CounterRng::default()),
            SextantConfig::default(),
        )
        .unwrap(),
    );
    let mut cfg = BriefCfg::default();
    cfg.gate = GateMode::Enforce;
    let mut core = Core::new(
        tron.clone(),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: zone,
        },
    )
    .with_brief_cfg(cfg);
    if with_sextant {
        core = core.with_sextant(sx);
    }
    Rig {
        clock,
        tron,
        core,
        keys: 0,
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

impl Rig {
    /// A write straight through TRON (no gate), as a seeding agent.
    fn seed(&mut self, ops: Value) {
        self.seed_as(&Principal::mcp("seeder", "seed-1"), ops);
    }

    fn seed_as(&mut self, p: &Principal, ops: Value) {
        self.keys += 1;
        let plan = self.tron.plan(p, &ops, None).expect("plan");
        let key = format!("orientation-seed-{}", self.keys);
        assert!(matches!(
            self.tron.apply(p, plan.n, &key),
            Ok(Done::Applied(_))
        ));
    }

    fn call(&self, name: &str, args: Value, w: &Ident) -> rmcp::model::CallToolResult {
        self.core.call(name, args.as_object().cloned(), w)
    }

    fn brief(&self, w: &Ident, session: Option<&str>) -> String {
        let mut a = json!({});
        if let Some(s) = session {
            a["session"] = json!(s);
        }
        let r = self.call("brief", a, w);
        r.structured_content.unwrap()["session"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn orientation(&self) -> Value {
        let r = self.call("get", json!({"ids": ["@orientation"]}), &who("reader"));
        assert_ne!(r.is_error, Some(true), "{:?}", r.structured_content);
        r.structured_content.unwrap()["items"][0]["fields"].clone()
    }
}

fn near(v: &Value, want: f64) {
    let got = v.as_f64().unwrap_or_else(|| panic!("not a number: {v}"));
    assert!((got - want).abs() < 0.001, "{got} != {want}");
}

#[test]
fn every_counter_from_synthetic_sessions_and_records() {
    let mut r = rig(true);

    // records, spread over time: T, T+2d, T+3d, then the clock moves to T+8d
    r.seed(json!([
        {"op":"create","kind":"checkpoint","fields":{"summary":"mech one","by_kind":"mechanical"}},
        {"op":"create","kind":"checkpoint","fields":{"summary":"written one","by_kind":"written"}},
        {"op":"create","kind":"open_loop","fields":{"text":"owed A"}}
    ]));
    r.clock.advance(2 * DAY);
    r.seed(json!([{"op":"create","kind":"open_loop","fields":{"text":"owed B"}}]));
    r.clock.advance(DAY);
    r.seed(json!([
        {"op":"create","kind":"open_loop","fields":{"text":"owed C"}},
        {"op":"create","kind":"open_loop","fields":{"text":"owed D","state":"closed"}},
        {"op":"create","kind":"checkpoint","fields":{"summary":"mech two","by_kind":"mechanical"}}
    ]));
    r.clock.advance(5 * DAY);
    // a connector's import, so the seeder may vouch for it (AS-011)
    r.seed_as(
        &Principal::connector("ha-import", "c1"),
        json!([
            {"op":"import_asset","source":"ha","external_id":"dev-0001",
             "fields":{"name":"Test exam board","type":"computer"}}
        ]),
    );
    r.seed(json!([
        {"op":"assess","id":"AS-1","confidence":0.95,"reason":"synthetic test match"},
        {"op":"confirm","id":"AS-1"},
        {"op":"add_meter","id":"AS-1","name":"orient-exam","unit":"cycles","kind":"gauge"}
    ]));
    r.seed(json!([{"op":"record_meter","asset":"AS-1","meter":"orient-exam","value":4}]));

    // sessions: two agents orient first, one writes cold and is refused (its
    // refusal mints a session that must not count as oriented), one re-briefs
    let a = who("desk-a");
    let sa = r.brief(&a, None);
    r.brief(&who("desk-c"), None);
    // desk-a writes under its session: an oriented writer (desk-c only reads)
    let plan = r.call(
        "plan",
        json!({"ops":[{"op":"create","kind":"task","fields":{"subject":"x"}}],"session":sa}),
        &a,
    );
    assert_ne!(plan.is_error, Some(true), "{:?}", plan.structured_content);
    let applied = r.call(
        "apply",
        json!({"plan_id": plan.structured_content.unwrap()["plan_id"],
               "idempotency_key":"orientation-write-1","session":sa}),
        &a,
    );
    assert_ne!(
        applied.is_error,
        Some(true),
        "{:?}",
        applied.structured_content
    );
    let cold = r.call(
        "plan",
        json!({"ops":[{"op":"create","kind":"task","fields":{"subject":"x"}}]}),
        &who("desk-b"),
    );
    // refused by the gate (not by the planner, which would never reach it)
    assert_eq!(cold.is_error, Some(true));
    assert_eq!(
        cold.structured_content.as_ref().unwrap()["error"]["code"],
        json!("orient_required")
    );
    r.brief(&a, Some(&sa));

    let o = r.orientation();
    assert_eq!(o["enabled"], json!(true));
    assert_eq!(o["v"], json!(1));
    let w7 = &o["windows"]["7d"];
    assert_eq!(w7["orient_first"]["oriented"], json!(1));
    assert_eq!(w7["orient_first"]["cold"], json!(1));
    assert_eq!(w7["orient_first"]["cold_writes"], json!(1));
    assert_eq!(w7["orient_first"]["read_only_starts"], json!(1));
    near(&w7["orient_first"]["rate"], 0.5);
    // the sextant opened at T: the 7d window is whole, the 30d one is not,
    // and gate numbers exist only from the day gate recording began
    assert_eq!(w7["partial"], json!(false));
    assert_eq!(o["gate_since_ms"], json!(T));
    assert_eq!(o["capped"], json!(false));
    assert_eq!(o["windows"]["30d"]["partial"], json!(true));
    assert_eq!(
        o["windows"]["30d"]["gate"],
        json!({"refused": null, "warned": null})
    );
    assert_eq!(o["retractions_unacked"]["n"], json!(0));
    assert_eq!(o["retractions_unacked"]["ended_sessions_n"], json!(0));
    assert_eq!(w7["gate"], json!({"refused": 1, "warned": 0}));
    assert_eq!(w7["refusal_sessions"], json!(1));
    assert_eq!(w7["rebriefs"], json!(1));
    assert_eq!(w7["unknown_handle_writes"], json!(0));
    assert_eq!(w7["retraction_ack"]["n"], json!(0));
    assert_eq!(w7["retraction_ack"]["median_s"], Value::Null);

    // checkpoints: the 7d window holds only "mech two"; 30d holds all three;
    // 24h holds none, so its share is null rather than 0
    assert_eq!(w7["checkpoints"]["mechanical"], json!(1));
    assert_eq!(w7["checkpoints"]["written"], json!(0));
    near(&w7["checkpoints"]["mechanical_share"], 1.0);
    let w30 = &o["windows"]["30d"];
    assert_eq!(w30["checkpoints"]["mechanical"], json!(2));
    assert_eq!(w30["checkpoints"]["written"], json!(1));
    near(&w30["checkpoints"]["mechanical_share"], 2.0 / 3.0);
    assert_eq!(
        o["windows"]["24h"]["checkpoints"]["mechanical_share"],
        Value::Null
    );

    // open loops: A (8 days), B (6), C (5); D is closed
    assert_eq!(o["open_loops"]["open"], json!(3));
    assert_eq!(o["open_loops"]["oldest_days"], json!(8));
    assert_eq!(o["open_loops"]["median_days"], json!(6));

    // the exam reading
    assert_eq!(o["exam"]["score"], json!(4.0));
    assert_eq!(o["exam"]["out_of"], json!(5));

    // the one-line score: the exam (dated) and the 7d orient-first rate
    let sc = &o["score"];
    assert_eq!(sc["orient_first"]["window"], json!("7d"));
    assert_eq!(sc["orient_first"]["partial"], json!(false));
    assert_eq!(sc["exam"]["score"], json!(4.0));
    let date = sc["exam"]["date"].as_str().unwrap();
    assert_eq!(date.len(), 10, "{date}");
    assert_eq!(
        sc["line"],
        json!(format!(
            "orient exam 4/5 ({date}) | orient-first 7d 50% (1 of 2)"
        ))
    );

    // the compact line
    let line = o["line"].as_str().unwrap();
    assert!(line.starts_with("orientation 7d: "), "{line}");
    assert!(line.contains("orient-first 50% (1 of 2)"), "{line}");
    assert!(line.contains("gate refused 1"), "{line}");
    assert!(line.contains("ack n/a"), "{line}");
    assert!(line.contains("3 open, oldest 8d"), "{line}");
    assert!(
        line.contains("mechanical checkpoints 100% (1 of 1)"),
        "{line}"
    );
    assert!(line.contains("exam 4/5"), "{line}");

    // what the server cannot see is said, not faked
    let nm: Vec<&str> = o["not_measured"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["counter"].as_str().unwrap())
        .collect();
    assert_eq!(nm, ["orient_word", "lie_detector_hits"]);

    // `fields` picks keys
    let r2 = r.call(
        "get",
        json!({"ids": ["@orientation"], "fields": ["line"]}),
        &who("reader"),
    );
    let f = &r2.structured_content.unwrap()["items"][0]["fields"];
    assert_eq!(f.as_object().unwrap().len(), 1);
}

#[test]
fn with_nothing_recorded_every_rate_is_null() {
    let r = rig(true);
    let o = r.orientation();
    let w = &o["windows"]["7d"];
    assert_eq!(w["orient_first"]["rate"], Value::Null);
    assert_eq!(w["checkpoints"]["mechanical_share"], Value::Null);
    assert_eq!(o["open_loops"]["open"], json!(0));
    assert_eq!(o["open_loops"]["oldest_days"], Value::Null);
    assert_eq!(o["exam"], Value::Null);
    // recording began when the sextant opened, so every window is partial
    // and has no gate numbers
    assert_eq!(o["recording_since_ms"], json!(T));
    assert_eq!(w["partial"], json!(true));
    assert_eq!(w["gate"], json!({"refused": null, "warned": null}));
    assert_eq!(
        o["score"]["line"],
        json!("orient exam n/a (never run) | orient-first 7d n/a")
    );
    assert_eq!(o["score"]["orient_first"]["partial"], json!(true));
    let line = o["line"].as_str().unwrap();
    assert!(line.contains("(partial)"), "{line}");
    assert!(line.contains("gate refused n/a"), "{line}");
    assert!(line.contains("orient-first n/a"), "{line}");
    assert!(line.contains("exam n/a"), "{line}");
}

#[test]
fn without_a_sextant_it_is_off() {
    let r = rig(false);
    let o = r.orientation();
    assert_eq!(o["enabled"], json!(false));
}
