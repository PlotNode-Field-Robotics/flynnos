//! Regression tests for the waits an `ask` sets when its question is dropped
//! or voided (FT-1589), through TRON so that `undo` and claims are real.
//! Every value is made up.

use disc_store_file::MemStore;
use flynnos_items::ManualClock;
use flynnos_items::model::ItemState;
use flynnos_items::plan::Refused;
use flynnos_items::store::{Committed, CounterRng};
use flynnos_tickets::computed::{self, DAY_MS, days_from_civil};
use flynnos_tron::{ApplyErr, Done, OwnerProof, OwnerVerifier, Principal, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

struct TestVerifier;
impl OwnerVerifier for TestVerifier {
    fn verify(&self, session: &str, p: &OwnerProof) -> bool {
        p.key_id == "owner-key" && p.signature == b"ok" && p.signed == session.as_bytes()
    }
}

struct T {
    tron: Tron<MemStore>,
    keys: std::cell::Cell<u32>,
}

fn boot() -> T {
    let noon = days_from_civil(2026, 12, 5) * DAY_MS + 12 * 3_600_000;
    let mut b = flynnos_tron::Plugins::builder();
    b.add(flynnos_tickets::plugin(computed::utc_day())).unwrap();
    let tron = Tron::boot(
        MemStore::new(),
        b.build(),
        TronConfig {
            owner_verifier: Some(Arc::new(TestVerifier)),
            exporter: None,
            devices: None,
        },
        Arc::new(ManualClock::new(noon)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    T {
        tron,
        keys: std::cell::Cell::new(0),
    }
}

fn agent() -> Principal {
    Principal::mcp("claude", "s1")
}

impl T {
    fn owner(&self) -> Principal {
        let cli = Principal::cli("flynn", "cli-1");
        let proof = OwnerProof {
            key_id: "owner-key".into(),
            signed: b"cli-1".to_vec(),
            signature: b"ok".to_vec(),
        };
        self.tron.owner(&cli, &proof).expect("a valid proof")
    }

    fn key(&self) -> String {
        self.keys.set(self.keys.get() + 1);
        format!("k-test-{:06}", self.keys.get())
    }

    fn try_run(&self, who: &Principal, ops: Value) -> Result<Committed, Refused> {
        let p = self.tron.plan(who, &ops, None)?;
        match self.tron.apply(who, p.n, &self.key()) {
            Ok(Done::Applied(a)) => Ok(a.committed),
            Ok(other) => panic!("{other:?}"),
            Err(ApplyErr::Failed { failure, .. }) => Err(Refused {
                problems: failure.problems,
                lead: Some(failure.code),
                ..Default::default()
            }),
            Err(e) => panic!("{e:?}"),
        }
    }

    fn run(&self, who: &Principal, ops: Value) -> Committed {
        self.try_run(who, ops.clone())
            .unwrap_or_else(|r| panic!("{ops} refused: {:?}", r.problems))
    }

    fn num(&self, id: &str) -> u64 {
        let schema = self.tron.reader().schema().clone();
        flynnos_items::plan::parse_id(&*schema, id).unwrap()
    }

    fn item(&self, id: &str) -> ItemState {
        let n = self.num(id);
        self.tron
            .reader()
            .read(|v, _| v.items.get(&n).cloned())
            .unwrap()
    }

    fn field(&self, id: &str, name: &str) -> Option<String> {
        self.item(id).fields.get(name)?.as_str().map(str::to_owned)
    }

    fn create_task(&self, fields: Value) -> String {
        let c = self.run(
            &agent(),
            json!([{"op":"create","kind":"task","fields":fields}]),
        );
        flynnos_items::ids::display(c.created[0].0)
    }

    fn ask(&self, on: &str) -> String {
        let c = self.run(
            &agent(),
            json!([{"op":"ask","on":on,"subject":"which colour?","choices":["a","b"]}]),
        );
        flynnos_items::ids::display(c.created[0].0)
    }

    /// Ask about a task being done, end the question with `op`, undo that,
    /// then answer it.
    fn end_undo_answer(&self, mut op: Value) {
        let task = self.create_task(json!({"subject":"made-up task","status":"doing"}));
        let q = self.ask(&task);
        op["id"] = json!(q);
        op["expected_version"] = json!(format!("v:{}", self.item(&q).version));
        op["reason"] = json!("made-up reason");
        let ended = self.run(&agent(), json!([op]));
        assert_eq!(self.field(&task, "waiting_on"), None);
        // the owner: only they may set a question back to asked
        self.run(
            &self.owner(),
            json!([{"op":"undo","receipt":format!("rc-{}", ended.no)}]),
        );
        assert_eq!(self.field(&task, "waiting_on").as_deref(), Some("owner"));
        let v = format!("v:{}", self.item(&q).version);
        self.run(
            &self.owner(),
            json!([{"op":"answer","id":q,"expected_version":v,"answer":"a"}]),
        );
        assert_eq!(self.field(&task, "status").as_deref(), Some("doing"));
        assert_eq!(self.field(&task, "waiting_on"), None);
    }
}

#[test]
fn ask_drop_undo_answer_ends_the_wait() {
    boot().end_undo_answer(json!({"op":"close","resolution":"wont_do"}));
}

#[test]
fn ask_void_undo_answer_ends_the_wait() {
    boot().end_undo_answer(json!({"op":"void"}));
}

#[test]
fn ft1589_dropping_a_question_leaves_a_hand_set_wait_alone() {
    let t = boot();
    let task =
        t.create_task(json!({"subject":"made-up task","status":"waiting","waiting_on":"owner"}));
    let q = t.ask(&task);
    let v = format!("v:{}", t.item(&q).version);
    t.run(
        &agent(),
        json!([{"op":"close","id":q,"expected_version":v,"resolution":"wont_do","reason":"made-up reason"}]),
    );
    assert_eq!(t.field(&task, "status").as_deref(), Some("waiting"));
    assert_eq!(t.field(&task, "waiting_on").as_deref(), Some("owner"));
}

#[test]
fn ft1589_dropping_a_question_is_refused_while_another_session_holds_the_ticket() {
    let t = boot();
    let task = t.create_task(json!({"subject":"made-up task","status":"doing"}));
    let q = t.ask(&task);
    let holder = Principal::mcp("other", "s2");
    t.tron
        .claim(&holder, &[t.num(&task)], 60_000, None, &t.key())
        .unwrap_or_else(|_| panic!("claim refused"));
    let v = format!("v:{}", t.item(&q).version);
    let drop = json!([{"op":"close","id":q,"expected_version":v,"resolution":"wont_do","reason":"made-up reason"}]);
    let Err(r) = t.try_run(&agent(), drop.clone()) else {
        panic!("not refused");
    };
    assert!(
        r.problems.iter().any(|p| p.code == "locked"),
        "{:?}",
        r.problems
    );
    // the owner beats claims
    t.run(&t.owner(), drop);
    assert_eq!(t.field(&task, "waiting_on"), None);
}
