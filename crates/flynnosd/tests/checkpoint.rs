//! T10 (Stage 3 WP-D): the mechanical checkpoint. A session that wrote and
//! went quiet gets exactly one checkpoint, built from its own writes only; a
//! reader gets none; a restart writes nothing twice. Synthetic data only.

use disc_store_file::MemStore;
use flynnos_items::ManualClock;
use flynnos_items::store::CounterRng;
use flynnos_sextant::{Door, MemOpStore, Sextant, SextantConfig};
use flynnos_tron::{Done, OwnerProof, OwnerVerifier, Principal, Tron, TronConfig};
use flynnosd::checkpoint::{self, Task};
use serde_json::{Value, json};
use std::sync::Arc;

const MIN: i64 = 60_000;

struct Verifier;
impl OwnerVerifier for Verifier {
    fn verify(&self, session: &str, p: &OwnerProof) -> bool {
        p.signed == session.as_bytes()
    }
}

struct Rig {
    clock: Arc<ManualClock>,
    tron: Arc<Tron<MemStore>>,
    mem: MemOpStore,
    sx: Arc<Sextant>,
    keys: u32,
}

fn open_sextant(clock: &Arc<ManualClock>, mem: &MemOpStore) -> Arc<Sextant> {
    Arc::new(
        Sextant::open(
            Box::new(mem.clone()),
            clock.clone(),
            Arc::new(CounterRng::default()),
            SextantConfig::default(),
        )
        .unwrap(),
    )
}

fn rig() -> Rig {
    let clock = Arc::new(ManualClock::new(1_796_558_400_000));
    let zone = flynnos_platform::HomeZone::default();
    let tron = Arc::new(
        Tron::boot(
            MemStore::new(),
            flynnos_mcp::default_plugins(&zone).unwrap(),
            TronConfig {
                owner_verifier: Some(Arc::new(Verifier)),
                ..TronConfig::default()
            },
            clock.clone(),
            Arc::new(CounterRng::default()),
        )
        .unwrap(),
    );
    let mem = MemOpStore::new(clock.clone());
    let sx = open_sextant(&clock, &mem);
    Rig {
        clock,
        tron,
        mem,
        sx,
        keys: 0,
    }
}

impl Rig {
    /// A write by `agent` under a minted session; counts as a write call.
    fn write(&mut self, sid: &str, agent: &str, ops: Value) {
        self.sx.touch(sid, true);
        self.keys += 1;
        let who = Principal::mcp(agent, sid);
        let p = self.tron.plan(&who, &ops, None).expect("plan");
        let key = format!("test-write-{}", self.keys);
        assert!(matches!(
            self.tron.apply(&who, p.n, &key),
            Ok(Done::Applied(_))
        ));
    }

    /// A top-level category is the owner's to add (TK-010).
    fn owner_adds_area(&self, code: &str, label: &str) {
        let cli = Principal::cli("owner", "cli:local-root:01");
        let proof = OwnerProof {
            key_id: "owner-key".into(),
            signed: b"cli:local-root:01".to_vec(),
            signature: b"ok".to_vec(),
        };
        let owner = self.tron.owner(&cli, &proof).unwrap();
        let ops = json!([{"op":"add_category","code":code,"label":label}]);
        let p = self.tron.plan(&owner, &ops, None).expect("plan");
        assert!(matches!(
            self.tron.apply(&owner, p.n, "test-owner-area"),
            Ok(Done::Applied(_))
        ));
    }

    fn version(&self, id: &str) -> String {
        self.tron.reader().read(|v, _| {
            let n = v
                .items
                .values()
                .find(|i| flynnos_items::ids::display(i.id) == id)
                .unwrap()
                .version;
            format!("v:{n}")
        })
    }

    fn dump(&self) -> String {
        self.tron.reader().read(|v, _| {
            v.items
                .values()
                .map(|i| {
                    format!(
                        "{} {:?} {:?}",
                        flynnos_items::ids::display(i.id),
                        i.fields,
                        i.history
                            .iter()
                            .map(|h| (h.seq, h.meta.session.clone()))
                            .collect::<Vec<_>>()
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
    }

    fn checkpoints(&self) -> Vec<Value> {
        self.tron.reader().read(|v, _| {
            v.items
                .values()
                .filter(|i| i.kind == "checkpoint")
                .map(|i| Value::Object(i.fields.clone()))
                .collect()
        })
    }

    fn task(&self) -> Task<MemStore> {
        Task::new(self.tron.clone(), self.sx.clone(), 30 * MIN)
    }
}

/// Session A creates a doing task, closes another, and makes a decision;
/// session B writes its own unrelated ticket.
fn work(r: &mut Rig) -> (String, String) {
    let a = r.sx.mint("desk-a", Door::Ssh, "stdio").id;
    let b = r.sx.mint("code", Door::Ssh, "stdio").id;
    r.write(
        &a,
        "desk-a",
        json!([
            {"op":"create","kind":"task","fields":{"subject":"alpha work","status":"doing"}},
            {"op":"create","kind":"task","fields":{"subject":"alpha chore"}},
            {"op":"create","kind":"decision","fields":{"title":"alpha choice","status":"decided","decided_at":"2026-12-09","source":"synthetic test"}},
        ]),
    );
    let v = r.version("FT-2");
    r.write(
        &a,
        "desk-a",
        json!([{"op":"close","id":"FT-2","expected_version":v}]),
    );
    r.write(
        &b,
        "code",
        json!([{"op":"create","kind":"task","fields":{"subject":"bravo secret","status":"doing"}}]),
    );
    (a, b)
}

#[test]
fn a_quiet_writer_gets_exactly_one_checkpoint_from_its_own_writes() {
    let mut r = rig();
    let (a, _b) = work(&mut r);
    // 29 minutes: not quiet yet
    r.clock.advance(29 * MIN);
    assert_eq!(r.task().pass().written, 0);
    r.clock.advance(2 * MIN);
    let mut t = r.task();
    let p = t.pass();
    // both sessions wrote and are quiet; each gets one
    assert_eq!(p.written, 2, "{p:?}");
    let cps = r.checkpoints();
    assert_eq!(cps.len(), 2);
    let mine = cps.iter().find(|c| c["session"] == a.as_str()).unwrap();
    assert_eq!(mine["by_kind"], "mechanical");
    assert_eq!(mine["done"], json!(["FT-2 alpha chore"]));
    assert_eq!(mine["decided"], json!(["F-001"]));
    assert_eq!(
        mine["next"],
        json!(["FT-1 alpha work"]),
        "{mine} {}",
        r.dump()
    );
    assert!(
        mine["summary"]
            .as_str()
            .unwrap()
            .starts_with("mechanical: 2 writes, 3 items")
    );
    assert!(mine["from_m"].as_u64().unwrap() <= mine["to_m"].as_u64().unwrap());
    // never another session's text
    let all = serde_json::to_string(mine).unwrap();
    assert!(!all.contains("bravo"), "{all}");
    // a second pass, then a pass by a fresh task: still two
    assert_eq!(t.pass().written, 0);
    assert_eq!(r.task().pass().written, 0);
    assert_eq!(r.checkpoints().len(), 2);
    // the writer is the service agent
    let who: Vec<String> = r.tron.reader().read(|v, _| {
        v.items
            .values()
            .filter(|i| i.kind == "checkpoint")
            .map(|i| i.created.agent.clone())
            .collect()
    });
    assert!(who.iter().all(|w| w == checkpoint::AGENT), "{who:?}");
}

#[test]
fn a_reader_only_session_gets_none() {
    let r = rig();
    let reader = r.sx.mint("desk-b", Door::Ssh, "stdio").id;
    r.sx.touch(&reader, false);
    r.clock.advance(45 * MIN);
    assert_eq!(r.task().pass().written, 0);
    assert!(r.checkpoints().is_empty());
}

#[test]
fn a_restart_does_not_duplicate() {
    let mut r = rig();
    let (_a, _b) = work(&mut r);
    r.clock.advance(31 * MIN);
    assert_eq!(r.task().pass().written, 2);
    // restart: the sextant replays its store, the task starts fresh
    r.sx = open_sextant(&r.clock, &r.mem);
    assert_eq!(r.task().pass().written, 0);
    assert_eq!(r.checkpoints().len(), 2);
}

#[test]
fn a_session_that_wrote_its_own_checkpoint_gets_none() {
    let mut r = rig();
    let (a, b) = work(&mut r);
    // B writes a checkpoint itself after its last write
    r.write(
        &b,
        "code",
        json!([{"op":"create","kind":"checkpoint","fields":{"summary":"by hand","session":b,"by_kind":"written"}}]),
    );
    r.clock.advance(31 * MIN);
    assert_eq!(r.task().pass().written, 1);
    let cps = r.checkpoints();
    assert!(
        cps.iter()
            .any(|c| c["session"] == a.as_str() && c["by_kind"] == "mechanical")
    );
    assert!(
        !cps.iter()
            .any(|c| c["session"] == b.as_str() && c["by_kind"] == "mechanical")
    );
}

#[test]
fn new_writes_after_a_checkpoint_get_the_next_one() {
    let mut r = rig();
    let (a, _b) = work(&mut r);
    r.clock.advance(31 * MIN);
    assert_eq!(r.task().pass().written, 2);
    r.write(
        &a,
        "desk-a",
        json!([{"op":"create","kind":"task","fields":{"subject":"later work","status":"doing"}}]),
    );
    r.clock.advance(31 * MIN);
    assert_eq!(r.task().pass().written, 1);
    let later: Vec<Value> = r
        .checkpoints()
        .into_iter()
        .filter(|c| c["session"] == a.as_str())
        .collect();
    assert_eq!(later.len(), 2);
    let second = later
        .iter()
        .find(|c| c["next"] == json!(["FT-4 later work"]))
        .unwrap();
    // it covers only what came after the first
    assert!(second["done"].is_null());
}

/// FT-1677: work on the tickets of an area is filed under the project of that
/// name; work elsewhere names no project.
#[test]
fn a_checkpoint_is_filed_under_the_project_its_work_was_for() {
    let mut r = rig();
    let a = r.sx.mint("desk-a", Door::Ssh, "stdio").id;
    let b = r.sx.mint("code", Door::Ssh, "stdio").id;
    r.owner_adds_area("synthetic", "Synthetic");
    r.write(
        &a,
        "desk-a",
        json!([{"op":"create","kind":"project","fields":{"name":"Synthetic"}}]),
    );
    r.write(
        &a,
        "desk-a",
        json!([{"op":"create","kind":"task","fields":{"subject":"alpha work","status":"doing","category":"synthetic"}}]),
    );
    r.write(
        &b,
        "code",
        json!([{"op":"create","kind":"task","fields":{"subject":"bravo work","status":"doing"}}]),
    );
    r.clock.advance(31 * MIN);
    assert_eq!(r.task().pass().written, 2);
    let cps = r.checkpoints();
    let of = |sid: &str| cps.iter().find(|c| c["session"] == sid).unwrap();
    assert_eq!(of(&a)["project"], "PJ-1", "{} {}", of(&a), r.dump());
    assert!(of(&b).get("project").is_none(), "{}", of(&b));
}
