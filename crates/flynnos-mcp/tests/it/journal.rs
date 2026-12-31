//! Tests of ledger lane 5D: what the journal is told, and the day hash.

use crate::common::{agent, first_created};
use disc_store_file::MemStore;
use flynnos_items::TestSchema;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::journal::{Journal, Kind, Note, PlanWatch};
use flynnos_mcp::{Config, Core};
use flynnos_platform::HomeZone;
use flynnos_sextant::{MemOpStore, Sextant, SextantConfig};
use flynnos_tron::day_hash::DayHash;
use flynnos_tron::{Plugins, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const SECRET: &str = "zebra-umbrella-words";

#[derive(Default)]
struct Kept {
    lines: Mutex<Vec<Note>>,
    plans: PlanWatch,
}

impl Journal for Kept {
    fn note(&self, line: Note) {
        self.plans.saw(&line);
        self.lines.lock().unwrap().push(line);
    }

    fn plans(&self) -> Option<&PlanWatch> {
        Some(&self.plans)
    }
}

struct T {
    core: Core<MemStore>,
    sx: Arc<Sextant>,
    tron: Arc<Tron<MemStore>>,
    clock: Arc<ManualClock>,
    kept: Arc<Kept>,
}

fn t() -> T {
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
    let sx = Arc::new(
        Sextant::open(
            Box::new(MemOpStore::new(clock.clone())),
            clock.clone(),
            Arc::new(CounterRng::default()),
            SextantConfig::default(),
        )
        .unwrap(),
    );
    let kept = Arc::new(Kept::default());
    let core = Core::new(
        Arc::clone(&tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: HomeZone::default(),
        },
    )
    .with_sextant(sx.clone())
    .with_journal(kept.clone());
    T {
        core,
        sx,
        tron,
        clock,
        kept,
    }
}

impl T {
    fn call(&self, tool: &str, args: Value) -> (Value, bool) {
        let r = self
            .core
            .call(tool, args.as_object().cloned(), &agent("builder"));
        (
            r.structured_content.clone().unwrap_or(Value::Null),
            r.is_error == Some(true),
        )
    }

    fn lines(&self) -> Vec<Note> {
        self.kept.lines.lock().unwrap().clone()
    }

    fn of(&self, kind: Kind) -> Vec<Note> {
        let mut l = self.lines();
        l.retain(|n| n.kind == kind);
        l
    }

    fn plan(&self, extra: Value) -> Value {
        let mut args = json!({"ops":[{"op":"create","kind":"task","fields":{"title":SECRET}}]});
        for (k, v) in extra.as_object().into_iter().flatten() {
            args[k] = v.clone();
        }
        let (out, err) = self.call("plan", args);
        assert!(!err, "{out}");
        out
    }

    /// Past every plan's life, then any call.
    fn later(&self) {
        self.clock.advance(flynnos_tron::PLAN_TTL_MS + 1_000);
        self.call("find", json!({"queries":[{}]}));
    }
}

#[test]
fn a_refusal_is_noted_by_shape_and_never_by_what_was_sent() {
    let t = t();
    let (_, err) = t.call("get", json!({"ids":[SECRET], "view": SECRET}));
    assert!(err);
    t.call(SECRET, json!({}));
    t.call(
        "plan",
        json!({"ops":[{"op":SECRET, "id":SECRET, "kind":SECRET}], "session":SECRET}),
    );
    let lines = t.of(Kind::Refused);
    assert!(lines.len() >= 3, "{lines:?}");
    assert!(lines.iter().all(|n| n.code.is_some()));
    assert!(!format!("{lines:?}").contains(SECRET), "{lines:?}");
}

#[test]
fn a_call_that_worked_writes_no_line() {
    let t = t();
    let (out, err) = t.call("find", json!({"queries":[{}]}));
    assert!(!err, "{out}");
    assert_eq!(t.lines(), Vec::new());
}

#[test]
fn a_plan_never_applied_is_noted_and_an_applied_one_is_not() {
    let t = t();
    let done = t.plan(json!({}));
    let (out, err) = t.call(
        "apply",
        json!({"plan_id":done["plan_id"], "idempotency_key":"key-journal-1"}),
    );
    assert!(!err, "{out}");
    let id = first_created(&out);
    t.later();
    assert_eq!(t.of(Kind::PlanUnused), Vec::new(), "{id} was applied");

    t.plan(json!({}));
    t.later();
    assert_eq!(t.of(Kind::PlanUnused).len(), 1);
    // and only once
    t.later();
    assert_eq!(t.of(Kind::PlanUnused).len(), 1);
}

#[test]
fn a_full_length_plan_number_is_an_id() {
    let line = Note {
        t: 1,
        s: None,
        w: None,
        tool: "apply".into(),
        ms: 1,
        code: Some("conflict".into()),
        ids: vec!["pl-281474976710655".into()],
        kind: Kind::Refused,
    };
    assert_eq!(flynnos_mcp::journal::shape(line.clone()), line);
}

#[test]
fn what_followed_advice_is_noted() {
    let t = t();
    let (brief, _) = t.call("brief", json!({}));
    let sid = brief["session"].as_str().expect("a session").to_owned();
    // as the advice engine does, during the plan call
    t.kept.note(Note {
        t: 0,
        s: Some(sid.clone()),
        w: None,
        tool: "plan".into(),
        ms: 0,
        code: None,
        ids: vec!["RL-1".into()],
        kind: Kind::Advice,
    });
    t.plan(json!({"session": sid}));
    t.later();
    let then = t.of(Kind::AdviceThen);
    assert_eq!(then.len(), 1, "{then:?}");
    assert_eq!(then[0].code.as_deref(), Some("dropped"));
    assert_eq!(then[0].s.as_deref(), Some(sid.as_str()));
}

#[test]
fn a_line_names_the_work_order_as_cp_and_keeps_only_read_ids() {
    let t = t();
    let (brief, _) = t.call("brief", json!({}));
    let sid = brief["session"].as_str().expect("a session").to_owned();
    assert!(t.sx.bind(&sid, Some(812), None, None));
    let (_, err) = t.call(
        "get",
        json!({"ids":["ft-999999", "QQ-1", SECRET], "view": SECRET, "session": sid}),
    );
    assert!(err);
    let line = t.of(Kind::Refused).pop().expect("a line");
    assert_eq!(line.w.as_deref(), Some("CP-812"));
    // read as the schema reads it; an unknown prefix and free text are dropped
    assert_eq!(line.ids, vec!["FT-999999".to_owned()]);
}

#[test]
fn an_advice_line_keeps_its_code_and_ids() {
    let line = Note {
        t: 1,
        s: Some("s-1-ab12".into()),
        w: Some("CP-812".into()),
        tool: "plan".into(),
        ms: 2,
        code: Some("cites+dead_ends+rules".into()),
        ids: (1..=40).map(|n| format!("RL-{n}")).collect(),
        kind: Kind::Advice,
    };
    assert_eq!(flynnos_mcp::journal::shape(line.clone()), line);
}

#[test]
fn a_day_and_file_are_hashed_once() {
    let t = t();
    let h = DayHash {
        day: "2026-01-02".into(),
        file: "journal".into(),
        sha256: "0".repeat(64),
        lines: 7,
    };
    let count = || t.tron.reader().read(|v, _| v.journal.len());
    let before = count();
    assert!(t.tron.record_day_hash(&h).unwrap().is_some());
    assert_eq!(t.tron.record_day_hash(&h).unwrap(), None);
    assert_eq!(count(), before + 1);
    assert_eq!(t.tron.day_hash("2026-01-02", "journal"), Some(h.clone()));
    // the other file of the same day has its own
    let reads = DayHash {
        file: "reads".into(),
        ..h.clone()
    };
    assert!(t.tron.record_day_hash(&reads).unwrap().is_some());
    let bad = DayHash {
        file: SECRET.into(),
        ..h
    };
    assert!(t.tron.record_day_hash(&bad).is_err());
}
