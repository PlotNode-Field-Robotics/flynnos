use disc::Store;
use disc_store_file::{FileStore, MemStore, Recovery, SyncPolicy};
use flynnos_items::engine::{Committer, ItemsDomain, PlanSource};
use flynnos_items::store::{CounterRng, Loaded, ReleaseAs};
use flynnos_items::{
    Actor, ItemStore, ItemWriter, ManualClock, Presented, Schema, Stamp, TestSchema,
};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

fn actor(n: &str) -> Actor {
    Actor {
        agent: n.into(),
        session: format!("{n}-s1"),
    }
}

fn mem() -> (ItemWriter<MemStore>, Arc<ManualClock>) {
    let clock = Arc::new(ManualClock::new(1_000_000));
    let s = ItemStore::open_for_tests(
        MemStore::new(),
        Arc::new(TestSchema::default()),
        clock.clone(),
        Arc::new(CounterRng::default()),
    )
    .unwrap()
    .1;
    (s, clock)
}

fn epic_ops() -> Value {
    json!([
        {"op":"create","kind":"epic","as":"$e","fields":{"title":"Ship it"}},
        {"op":"for_each","values":["alpha","beta","gamma"],"template":{"op":"create","kind":"task","as":"$t{i}","parent":"$e","fields":{"title":"Do {value}","description":"done when green"}}},
        {"op":"link","from":"$t1","type":"blocks","to":"$t2"},
        {"op":"link","from":"$t2","type":"blocks","to":"$t3"}
    ])
}

fn commit(s: &ItemWriter<MemStore>, who: &Actor, ops: &Value) -> flynnos_items::store::Committed {
    let p = s.plan(who, None, ops).expect("plan");
    s.commit(who, &Stamp::AI_GUESS, None, &p, json!({"note":"test"}))
        .expect("commit")
}

#[test]
fn epic_with_children_is_one_atomic_batch() {
    let (s, _) = mem();
    let a = actor("claude");
    let p = s.plan(&a, None, &epic_ops()).unwrap();
    assert_eq!(p.effects.len(), 6);
    assert!(p.reads.is_empty());
    // plan wrote nothing
    assert!(s.read(|v, _| v.items.is_empty()));
    let before = s.head();
    let c = s
        .commit(&a, &Stamp::AI_GUESS, None, &p, json!({"k":1}))
        .unwrap();
    assert_eq!(c.created.len(), 4);
    assert_eq!(c.handles["$e"], 1);
    assert_eq!(c.handles["$t3"], 4);
    // 6 item events + 1 journal record + seal, one batch
    assert_eq!(c.count, 8);
    assert_ne!(before, s.head());
    s.read(|v, _| {
        assert_eq!(v.items[&2].parent, Some(1));
        assert_eq!(v.children[&1].len(), 3);
        assert_eq!(v.items[&2].links.len(), 1);
        assert_eq!(v.open_blockers(3), vec![2]);
        assert_eq!(v.journal[&c.no].blob, json!({"k":1}).into());
        assert_eq!(v.items[&1].version, 1);
        assert_eq!(v.items[&2].version, 1); // a link changes no item's version
        assert_eq!(v.items[&2].history.len(), 2); // created + link
        assert_eq!(v.links.live().count(), 2);
    });
}

#[test]
fn refused_batch_reports_all_problems_and_writes_nothing() {
    let (s, _) = mem();
    let a = actor("claude");
    let r = s
        .plan(
            &a,
            None,
            &json!([
                {"op":"create","kind":"task","fields":{"title":5}},
                {"op":"create","kind":"task","parent":"FT-9","fields":{"title":"x"}},
                {"op":"update","id":"FT-1","expected_version":"v:1","set":{"status":"nope"}}
            ]),
        )
        .unwrap_err();
    assert!(r.problems.len() >= 3);
    assert!(s.read(|v, _| v.items.is_empty() && v.journal.is_empty()));
}

#[test]
fn concurrent_agents_second_writer_gets_a_conflict_as_data() {
    let (s, _) = mem();
    let (a, b) = (actor("claude-a"), actor("claude-b"));
    commit(
        &s,
        &a,
        &json!([{"op":"create","kind":"task","fields":{"title":"X","description":"d"}}]),
    );
    let upd = |who: &str, status: &str| json!([{"op":"update","id":"FT-1","expected_version":"v:1","set":{"status":status}, "who": who}]);
    // strip the unknown key: ops are strict
    let mk = |status: &str| json!([{"op":"update","id":"FT-1","expected_version":"v:1","set":{"status":status}}]);
    let _ = upd;
    let pa = s.plan(&a, None, &mk("doing")).unwrap();
    let pb = s.plan(&b, None, &mk("done")).unwrap();
    assert_ne!(pa.digest, pb.digest);
    s.commit(&a, &Stamp::AI_GUESS, None, &pa, Value::Null)
        .unwrap();
    // B's plan is now stale: refused at commit, nothing applied
    let f = s
        .commit(&b, &Stamp::AI_GUESS, None, &pb, Value::Null)
        .unwrap_err();
    assert_eq!(f.code, "conflict");
    assert_eq!(f.conflicts.len(), 1);
    let c = &f.conflicts[0];
    assert_eq!((c.expected, c.current), (1, 2));
    assert_eq!(c.changed_by["agent"], "claude-a");
    assert_eq!(c.changed, vec!["/fields/status".to_string()]);
    s.read(|v, _| assert_eq!(v.items[&1].fields["status"], "doing"));
    // a fresh plan with the stale version is refused up front, with the same data
    let r = s.plan(&b, None, &mk("done")).unwrap_err();
    assert_eq!(r.lead, Some("conflict"));
    assert_eq!(r.conflicts[0].wanted, vec!["/fields/status".to_string()]);
}

#[test]
fn a_dependency_change_that_leaves_the_plan_alone_is_planned_over() {
    let (s, _) = mem();
    let a = actor("a");
    commit(&s, &a, &epic_ops());
    // plan a new child under FT-1 (reads FT-1 at v:1)
    let p = s.plan(&a, None, &json!([{"op":"create","kind":"task","parent":"FT-1","fields":{"title":"late","description":"d"}}])).unwrap();
    assert_eq!(p.reads.len(), 1);
    // someone edits FT-1: the plan made again under the lock does the same
    let c = commit(
        &s,
        &a,
        &json!([{"op":"update","id":"FT-1","expected_version":"v:1","set":{"priority":1}}]),
    );
    assert_eq!(c.touched[&1], 2);
    let c = s
        .commit(&a, &Stamp::AI_GUESS, None, &p, Value::Null)
        .unwrap();
    assert_eq!(c.created.len(), 1);
    assert_eq!(c.replanned.len(), 1);
    let r = &c.replanned[0];
    assert_eq!((r.id, r.from, r.to), (1, 1, 2));
    assert_eq!(r.others_changed, vec!["priority".to_string()]);
}

#[test]
fn a_dependency_change_that_changes_the_plan_refuses_it() {
    let (s, _) = mem();
    let a = actor("a");
    commit(&s, &a, &epic_ops());
    let p = s.plan(&a, None, &json!([{"op":"create","kind":"task","parent":"FT-1","fields":{"title":"late","description":"d"}}])).unwrap();
    // the parent is voided: the plan cannot be made again
    commit(
        &s,
        &a,
        &json!([{"op":"void","id":"FT-1","expected_version":"v:1"}]),
    );
    let f = s
        .commit(&a, &Stamp::AI_GUESS, None, &p, Value::Null)
        .unwrap_err();
    assert_eq!(f.code, "not_found");
    s.read(|v, _| assert_eq!(v.items.len(), 4));
}

#[test]
fn claims_fence_writes_lease_expiry_and_generation() {
    let (s, clock) = mem();
    let (a, b) = (actor("a"), actor("b"));
    commit(
        &s,
        &a,
        &json!([{"op":"create","kind":"task","fields":{"title":"X","description":"d"}}]),
    );
    let g1 = s
        .claim(&a, &Stamp::AI_GUESS, &[1], 60_000, None, Value::Null)
        .unwrap();
    assert_eq!(g1.items[&1], 1);
    let upd = |v: u32| json!([{"op":"update","id":"FT-1","expected_version":format!("v:{v}"),"set":{"priority":2}}]);
    // B is locked out, and told who holds it
    let r = s.plan(&b, None, &upd(1)).unwrap_err();
    assert_eq!(r.problems[0].code, "locked");
    assert!(r.problems[0].message.contains("a "));
    // A writes with its token
    let mine = Presented {
        claim: g1.claim,
        token: g1.token.clone(),
    };
    let p = s.plan(&a, Some(&mine), &upd(1)).unwrap();
    s.commit(&a, &Stamp::AI_GUESS, Some(&mine), &p, Value::Null)
        .unwrap();
    // a wrong token is not permitted
    let bad = Presented {
        claim: g1.claim,
        token: "nope".into(),
    };
    assert_eq!(
        s.plan(&a, Some(&bad), &upd(2)).unwrap_err().problems[0].code,
        "not_permitted"
    );
    // the lease runs out: B can write; A's old token is refused as expired... until B claims
    clock.advance(61_000);
    assert_eq!(
        s.plan(&a, Some(&mine), &upd(2)).unwrap_err().problems[0].code,
        "claim_expired"
    );
    let g2 = s
        .claim(&b, &Stamp::AI_GUESS, &[1], 60_000, None, Value::Null)
        .unwrap();
    assert_eq!(g2.items[&1], 2, "generation rises on each claim");
    // now A's token names a stale generation
    let r = s.plan(&a, Some(&mine), &upd(2)).unwrap_err();
    assert!(
        r.problems
            .iter()
            .any(|p| p.code == "stale_generation" || p.code == "locked")
    );
    // A cannot renew either
    let f = s
        .renew(
            &a,
            &Stamp::AI_GUESS,
            g1.claim,
            &g1.token,
            60_000,
            Value::Null,
        )
        .unwrap_err();
    assert_eq!(f.code, "stale_generation");
    // B releases; the item is free again
    s.release(
        &b,
        &Stamp::AI_GUESS,
        g2.claim,
        Some(&g2.token),
        &ReleaseAs::default(),
        Value::Null,
    )
    .unwrap();
    let p = s.plan(&a, None, &upd(2)).unwrap();
    s.commit(&a, &Stamp::AI_GUESS, None, &p, Value::Null)
        .unwrap();
    // the token is stored only as a hash
    s.read(|v, _| {
        assert!(
            v.claims
                .values()
                .all(|c| c.token_hash.len() == 64 && c.token_hash != g1.token)
        )
    });
}

#[test]
fn renew_extends_a_live_lease_and_comments_are_never_locked() {
    let (s, clock) = mem();
    let (a, b) = (actor("a"), actor("b"));
    commit(
        &s,
        &a,
        &json!([{"op":"create","kind":"task","fields":{"title":"X","description":"d"}}]),
    );
    let g = s
        .claim(&a, &Stamp::AI_GUESS, &[1], 10_000, None, Value::Null)
        .unwrap();
    clock.advance(9_000);
    let (exp, _) = s
        .renew(&a, &Stamp::AI_GUESS, g.claim, &g.token, 10_000, Value::Null)
        .unwrap();
    clock.advance(5_000);
    assert!(s.read(|v, now| v.live_claim(1, now).is_some() && exp > now));
    s.comment(&b, &Stamp::AI_GUESS, 1, "looks fine", Value::Null)
        .unwrap();
    s.comment(&a, &Stamp::AI_GUESS, 1, "thanks", Value::Null)
        .unwrap();
    s.read(|v, _| assert_eq!(v.comments[&1].len(), 2));
    assert_eq!(
        s.comment(&b, &Stamp::AI_GUESS, 1, "  ", Value::Null)
            .unwrap_err()
            .code,
        "invalid_argument"
    );
    assert_eq!(
        s.comment(&b, &Stamp::AI_GUESS, 99, "x", Value::Null)
            .unwrap_err()
            .code,
        "not_found"
    );
    // claiming a claimed item is refused with the holder named
    let f = s
        .claim(&b, &Stamp::AI_GUESS, &[1], 10_000, None, Value::Null)
        .unwrap_err();
    assert_eq!(f.code, "locked");
    assert_eq!(f.details["held_by"], "a");
    // the locked problem itself names the holder and the expiry (FT-386)
    let pj = f.problems[0].to_json();
    assert_eq!(pj["holder"], "a", "{pj}");
    assert!(pj["claim"].as_str().unwrap().starts_with("cl-"), "{pj}");
    assert!(pj["expires_ms"].is_i64(), "{pj}");
}

#[test]
fn a_warning_has_a_constructor_with_no_rule() {
    let w = flynnos_items::schema::Warning::new("/ops/0", "w_code", "msg");
    assert_eq!(
        w.to_json(),
        json!({"path": "/ops/0", "code": "w_code", "message": "msg"})
    );
}

#[test]
fn close_move_reopen_and_cycles() {
    let (s, _) = mem();
    let a = actor("a");
    commit(&s, &a, &epic_ops());
    // a blocks cycle is refused, located
    let r = s.plan(&a, None, &json!([{"op":"link","from":"FT-4","expected_version":"v:1","type":"blocks","to":"FT-2"}])).unwrap_err();
    assert!(r.problems.iter().any(|p| p.code == "cycle"));
    // closing FT-2 shows what it unblocks and the epic warns about open children
    let p = s
        .plan(
            &a,
            None,
            &json!([
                {"op":"close","id":"FT-1","expected_version":"v:1","resolution":"cut"},
                {"op":"close","id":"FT-2","expected_version":"v:1","resolution":"done"}
            ]),
        )
        .unwrap();
    assert!(p.warnings.iter().any(|w| w.code == "open_children"));
    assert_eq!(p.preview[1]["unblocks"], json!(["FT-3"]));
    s.commit(&a, &Stamp::AI_GUESS, None, &p, Value::Null)
        .unwrap();
    // closed items are frozen until reopened
    let r = s
        .plan(
            &a,
            None,
            &json!([{"op":"update","id":"FT-2","expected_version":"v:2","set":{"priority":1}}]),
        )
        .unwrap_err();
    assert_eq!(r.problems[0].code, "illegal_state");
    commit(
        &s,
        &a,
        &json!([{"op":"reopen","id":"FT-2","expected_version":"v:2"},{"op":"move","id":"FT-3","expected_version":"v:1","parent":null}]),
    );
    s.read(|v, _| {
        assert!(v.items[&2].closed.is_none());
        assert_eq!(v.items[&3].parent, None);
        assert!(!v.children[&1].contains(&3));
    });
    // history says who and what
    s.read(|v, _| {
        let h = &v.items[&2].history;
        assert_eq!(h.last().unwrap().ev.name(), "reopen");
        assert_eq!(h.last().unwrap().meta.agent, "a");
    });
}

#[test]
fn file_store_survives_reopen_and_rebuild_equals_incremental() {
    let dir = std::env::temp_dir().join(format!("flynnos-items-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("ledger.disc");
    let _ = std::fs::remove_file(&path);
    let open = || {
        let fs = FileStore::open(&path, SyncPolicy::Always, Recovery::Refuse).unwrap();
        ItemStore::open_for_tests(
            fs,
            Arc::new(TestSchema::default()),
            Arc::new(ManualClock::new(5)),
            Arc::new(CounterRng::default()),
        )
        .unwrap()
        .1
    };
    let a = actor("a");
    let s = open();
    let p = s.plan(&a, None, &epic_ops()).unwrap();
    s.commit(&a, &Stamp::AI_GUESS, None, &p, json!({"x":1}))
        .unwrap();
    let p = s
        .plan(
            &a,
            None,
            &json!([{"op":"update","id":"FT-2","expected_version":"v:1","set":{"status":"done"}}]),
        )
        .unwrap();
    s.commit(&a, &Stamp::AI_GUESS, None, &p, Value::Null)
        .unwrap();
    s.comment(&a, &Stamp::AI_GUESS, 2, "hi", Value::Null)
        .unwrap();
    let g = s
        .claim(
            &a,
            &Stamp::AI_GUESS,
            &[3],
            60_000,
            Some("n".into()),
            Value::Null,
        )
        .unwrap();
    let head = s.head();
    let snap = s.read(|v, _| v.clone());
    drop(s);
    let s2 = open();
    assert_eq!(s2.head(), head);
    assert_eq!(s2.read(|v, _| v.clone()), snap);
    // writes continue with the right ids and versions
    let p = s2
        .plan(
            &a,
            None,
            &json!([{"op":"create","kind":"task","fields":{"title":"later","description":"d"}}]),
        )
        .unwrap();
    let c = s2
        .commit(&a, &Stamp::AI_GUESS, None, &p, Value::Null)
        .unwrap();
    assert_eq!(c.created[0].0, 5);
    assert_eq!(s2.read(|v, _| v.next_claim), g.claim + 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn engine_seam_round_trips() {
    let (s, _) = mem();
    let a = actor("a");
    let d = ItemsDomain {
        store: &s,
        stamp: Stamp::AI_GUESS,
        presented: None,
    };
    let (plan, dp) = d.plan(&a, &epic_ops()).unwrap();
    assert_eq!(dp.guarantee, "all_or_nothing");
    assert_eq!(dp.digest.len(), 64);
    d.commit(&a, &plan, json!({"intent":"i-1","key":"k"}))
        .unwrap();
    assert_eq!(d.version_of("FT-2"), Some("v:1".into()));
    assert_eq!(d.engine_records().len(), 1);
    // reads are named like the caller sees them
    let (_, dp) = d
        .plan(
            &a,
            &json!([{"op":"update","id":"FT-2","expected_version":"v:1","set":{"priority":1}}]),
        )
        .unwrap();
    assert_eq!(dp.reads, vec![("FT-2".to_string(), "v:1".to_string())]);
    let _ = TestSchema::default().describe();
}

/// A [`MemStore`] that stays with the test while a store owns a handle to it,
/// counting the records read.
#[derive(Clone, Default)]
struct Counting {
    mem: Arc<Mutex<MemStore>>,
    reads: Arc<AtomicU64>,
}

impl Store for Counting {
    type Error = <MemStore as Store>::Error;

    fn len(&self) -> Result<u64, Self::Error> {
        self.mem.lock().unwrap().len()
    }

    fn read(&self, seq: u64) -> Result<Option<Vec<u8>>, Self::Error> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        self.mem.lock().unwrap().read(seq)
    }

    fn append_batch(&mut self, batch: &[Vec<u8>]) -> Result<(), Self::Error> {
        self.mem.lock().unwrap().append_batch(batch)
    }

    fn sync(&mut self) -> Result<(), Self::Error> {
        self.mem.lock().unwrap().sync()
    }
}

fn open_loaded(ledger: Loaded<Counting>) -> Result<ItemWriter<Counting>, String> {
    ItemStore::open_loaded_for_tests(
        ledger,
        Arc::new(TestSchema::default()),
        Arc::new(ManualClock::new(2_000_000)),
        Arc::new(CounterRng::default()),
    )
    .map(|s| s.1)
}

/// A ledger of one batch, sealed as writes were before FT-1779: `tsrc` 1.
fn ledger_with_rtc_seal() -> Counting {
    let payload = json!({
        "m": {"rc": 1, "t": 1000, "agent": "owner", "session": "s"},
        "e": "blob_forgotten", "hash": "0".repeat(64),
    });
    let draft = disc::Draft {
        kind: flynnos_items::model::kinds::BLOB_FORGOTTEN,
        sv: 1,
        stream: 7,
        sver: 1,
        label: 1,
        credential: false,
        basis: None,
        payload: serde_json::to_vec(&payload).unwrap(),
    };
    let ctx = disc::Ctx {
        t_src: 1_000,
        tsrc: 1,
        ceiling: 4,
        rules: [0; 32],
        steps: 1,
        signer: 0,
    };
    let empty = disc::State::new();
    let next = disc::append(&empty, &[draft], &ctx, &disc_sha256::Sha256Digest).unwrap();
    let mut store = Counting::default();
    disc::persist(&mut store, &empty, &next).unwrap();
    store
}

fn seal_sources(store: &Counting) -> Vec<u8> {
    let state = disc::load(store, &disc_sha256::Sha256Digest).unwrap();
    state
        .seqs_of_kind(disc::SEAL_KIND)
        .iter()
        .map(|&seq| {
            let payload = state.payload(seq, &disc_sha256::Sha256Digest).unwrap();
            disc::Seal::decode(&payload).unwrap().tsrc
        })
        .collect()
}

/// FT-1779: a new write's seal says the time source is unknown, and the old
/// seals that say RTC still load beside it.
#[test]
fn new_seals_say_the_time_source_is_unknown_and_old_ones_still_load() {
    let store = ledger_with_rtc_seal();
    let s = open_loaded(Loaded::unverified(store.clone())).unwrap();
    let a = actor("claude");
    let p = s.plan(&a, None, &epic_ops()).expect("plan");
    s.commit(&a, &Stamp::AI_GUESS, None, &p, json!({"note":"test"}))
        .expect("commit");
    assert_eq!(seal_sources(&store), [1, 0]);
    let _writer = open_loaded(Loaded::verify(store).unwrap()).unwrap();
}

/// FT-1779: verifying and then opening reads each record once.
#[test]
fn opening_a_verified_store_reads_each_record_once() {
    let store = ledger_with_rtc_seal();
    let n = store.len().unwrap();
    store.reads.store(0, Ordering::SeqCst);
    let s = open_loaded(Loaded::verify(store.clone()).unwrap()).unwrap();
    assert_eq!(store.reads.load(Ordering::SeqCst), n);
    assert!(s.head().is_some());
}

#[test]
fn a_state_that_is_behind_its_store_is_refused() {
    let mut ledger = Loaded::verify(ledger_with_rtc_seal()).unwrap();
    ledger.store_mut().append_batch(&[b"x".to_vec()]).unwrap();
    let why = open_loaded(ledger).err().unwrap();
    assert!(why.contains("holds 2 records, the store 3"), "{why}");
}
