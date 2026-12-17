//! Conformance-style tests for the FlynnOS implementations of the shared
//! write-safety traits. They drive the traits the way the engine will:
//! validate each step against a staged view, prepare, then hand one atomic
//! batch to the journal.

use disc_store_file::{FileStore, MemStore, Recovery, SyncPolicy};
use flynnos_items::store::{CounterRng, ItemReader};
use flynnos_items::{ManualClock, TestSchema};
use flynnos_tron::mws::{ConfigPrincipals, DiscHolds, DiscJournal, ItemsMws};
use flynnos_tron::{Plugins, Tron, TronConfig};
use mws_engine::domain::{Check, Ctx, Domain, Prepared, Problem, Resolved, StagedMap};
use mws_engine::hold::{Fence, HoldRefusal, HoldStore};
use mws_engine::journal::{
    AtomicBatch, AtomicResult, Expect, FenceExpect, Intent, Journal, JournalError, Mode, Outcome,
    Record,
};
use mws_engine::principal::PrincipalSource;
use mws_engine::principal::{Assurance, Principal};
use mws_engine::step::Step;
use mws_engine::version::Version;
use serde_json::{Map, Value, json};
use std::sync::Arc;

type Mem = MemStore;

fn who(agent: &str) -> Principal {
    Principal {
        agent: agent.into(),
        session: format!("{agent}-s1"),
        assurance: Assurance::SelfAsserted,
    }
}

fn open<S: disc::Store>(s: S) -> Arc<Tron<S>>
where
    S::Error: std::fmt::Debug,
{
    Arc::new(
        Tron::boot(
            s,
            Plugins::schema_only(Arc::new(TestSchema::default())),
            TronConfig::default(),
            Arc::new(ManualClock::new(1_000)),
            Arc::new(CounterRng::default()),
        )
        .unwrap(),
    )
}

fn step(kind: &str, target: Option<&str>, args: Value) -> Step {
    Step {
        kind: kind.into(),
        target: target.map(str::to_owned),
        args: args.as_object().cloned().unwrap_or_default(),
        if_version: None,
        bind: None,
        fences: Default::default(),
        for_each: None,
    }
}

fn create(as_: Option<&str>, kind: &str, fields: Value, parent: Option<&str>) -> Step {
    let mut a = json!({"kind": kind, "fields": fields});
    if let Some(p) = parent {
        a["parent"] = json!(p);
    }
    let mut s = step("item.create", None, a);
    s.bind = as_.map(str::to_owned);
    s
}

fn at(mut s: Step, v: &str) -> Step {
    s.if_version = Some(Version(v.into()));
    s
}

struct Rig<S: disc::Store>
where
    S::Error: std::fmt::Debug,
{
    tron: Arc<Tron<S>>,
    store: ItemReader<S>,
    domain: ItemsMws<S>,
    journal: DiscJournal<S>,
    holds: DiscHolds<S>,
}

impl<S: disc::Store> Rig<S>
where
    S::Error: std::fmt::Debug,
{
    fn new(tron: Arc<Tron<S>>) -> Self {
        Rig {
            journal: tron.mws_journal(),
            domain: tron.mws_domain(),
            holds: tron.mws_holds(900_000, 4),
            store: tron.reader(),
            tron,
        }
    }

    /// What an engine does at plan time: check each step against the staged
    /// view the earlier steps built. Returns the reads, or the problems.
    fn plan(
        &self,
        p: &Principal,
        now: u64,
        steps: &[Step],
    ) -> Result<Vec<(String, Version)>, Vec<Problem>> {
        let ctx = Ctx {
            principal: p,
            now_ms: now,
        };
        let mut staged = StagedMap::default();
        let mut reads: Vec<(String, Version)> = Vec::new();
        let mut problems = Vec::new();
        for (i, s) in steps.iter().enumerate() {
            match self.domain.validate(&ctx, i, s, &staged) {
                Check::WouldApply {
                    reads: r, after, ..
                } => {
                    for x in r {
                        if !reads.contains(&x) {
                            reads.push(x);
                        }
                    }
                    if let Some(k) = s.bind.clone().or_else(|| s.target.clone()) {
                        staged.record(k, after);
                    }
                }
                Check::NoOp => {}
                Check::Refused(ps) => problems.extend(ps),
                _ => unreachable!(),
            }
        }
        if problems.is_empty() {
            problems = self.domain.validate_batch(&ctx, steps, &staged).problems;
        }
        if problems.is_empty() {
            Ok(reads)
        } else {
            Err(problems)
        }
    }

    /// The commit side: resolve handles, prepare each step, one batch.
    fn commit(
        &mut self,
        p: &Principal,
        now: u64,
        key: &str,
        steps: &[Step],
        reads: Vec<(String, Version)>,
    ) -> Result<AtomicResult, JournalError> {
        let ctx = Ctx {
            principal: p,
            now_ms: now,
        };
        let mut staged = StagedMap::default();
        // handle -> the id the step that bound it chose
        let mut ids: std::collections::BTreeMap<String, String> = Default::default();
        let mut earlier: Vec<Prepared> = Vec::new();
        let mut effects = Vec::new();
        let mut befores = Vec::new();
        let mut fences: Vec<FenceExpect> = Vec::new();
        for (i, s) in steps.iter().enumerate() {
            let mut resolved = s.clone();
            // handles -> the ids earlier steps chose
            let sub = |v: &mut Value, ids: &std::collections::BTreeMap<String, String>| {
                if let Some(h) = v.as_str().filter(|h| h.starts_with('$'))
                    && let Some(real) = ids.get(h)
                {
                    *v = json!(real);
                }
            };
            for v in resolved.args.values_mut() {
                sub(v, &ids);
            }
            if let Some(t) = resolved.target.as_mut() {
                let mut v = json!(t.clone());
                sub(&mut v, &ids);
                *t = v.as_str().unwrap().to_owned();
            }
            let prep = self
                .domain
                .prepare(
                    &ctx,
                    &Resolved {
                        index: i,
                        step: resolved.clone(),
                    },
                    &earlier,
                    &staged,
                )
                .expect("prepare");
            // as the engine does: `after` goes into the staged view under the
            // target and the step's handle
            if let (Some(h), Some(t)) = (&s.bind, &prep.target) {
                ids.insert(h.clone(), t.clone());
                staged.record(h.clone(), prep.after.clone());
            }
            if let Some(t) = &prep.target {
                staged.record(t.clone(), prep.after.clone());
                if s.kind != "item.create" {
                    fences.push(FenceExpect {
                        target: t.clone(),
                        presented: s.fences.get(t).copied(),
                        // as the engine does: true only if every write to
                        // the target only tightens it
                        tightens: false,
                    });
                }
            }
            befores.push(prep.before.clone());
            effects.push(prep.records.clone());
            earlier.push(prep);
        }
        let batch = AtomicBatch {
            intent: Intent {
                principal: p.clone(),
                idempotency_key: key.into(),
                request_digest: format!("digest-{key}"),
                plan_id: None,
                steps: steps
                    .iter()
                    .map(|s| serde_json::to_value(s).unwrap())
                    .collect(),
                at_ms: now,
                meta: None,
            },
            effects,
            outcome: Outcome {
                intent: None,
                receipt: json!({"ok": true, "key": key}),
                before: befores,
            },
            expect: Expect {
                principal: p.clone(),
                now_ms: now,
                versions: reads,
                fences,
            },
        };
        self.journal.commit_atomic(&batch)
    }

    fn run(
        &mut self,
        p: &Principal,
        now: u64,
        key: &str,
        steps: &[Step],
    ) -> Result<AtomicResult, JournalError> {
        let reads = self.plan(p, now, steps).expect("plan");
        self.commit(p, now, key, steps, reads)
    }
}

/// An interim claim (the `claim` tool's kind) by agent `a`, through the kernel.
fn interim_claim<S: disc::Store>(r: &Rig<S>, ids: &[u64]) -> flynnos_items::store::ClaimGrant
where
    S::Error: std::fmt::Debug,
{
    let who = flynnos_tron::Principal::mcp("a", "a-s1");
    match r
        .tron
        .claim(&who, ids, 10_000, None, &format!("claim-{ids:?}"))
        .unwrap()
    {
        flynnos_tron::Done::Applied(g) => g,
        other => panic!("{other:?}"),
    }
}

/// An interim comment (a journal record the engine skips), through the kernel.
fn interim_comment<S: disc::Store>(r: &Rig<S>, item: u64)
where
    S::Error: std::fmt::Debug,
{
    let who = flynnos_tron::Principal::mcp("a", "a-s1");
    let d = r.tron.comment(&who, item, "note", "interim-note").unwrap();
    assert!(matches!(d, flynnos_tron::Done::Applied(_)));
}

fn snapshot<S: disc::Store>(
    s: &ItemReader<S>,
) -> (Option<(u64, String)>, flynnos_items::model::View)
where
    S::Error: std::fmt::Debug,
{
    (s.head(), s.read(|v, _| v.clone()))
}

fn seed(r: &mut Rig<Mem>) {
    // FT-1 epic, FT-2 and FT-3 tasks under it
    let a = who("seed");
    r.run(
        &a,
        10,
        "seed",
        &[
            create(Some("$e"), "epic", json!({"title": "Ship"}), None),
            create(Some("$a"), "task", json!({"title": "first"}), Some("$e")),
            create(Some("$b"), "task", json!({"title": "second"}), Some("$e")),
        ],
    )
    .unwrap();
}

// ------------------------------------------------------------------ Domain

#[test]
fn vocabulary_is_sorted_and_versions_come_from_the_ledger() {
    let mut r = Rig::new(open(Mem::new()));
    let v = r.domain.vocabulary();
    let mut sorted = v.kinds.clone();
    sorted.sort();
    assert_eq!(v.kinds, sorted);
    assert!(v.id.starts_with("flynnos-items/1/"));
    assert_eq!(r.domain.current_version("FT-2"), None);
    seed(&mut r);
    assert_eq!(
        r.domain.current_version("FT-1"),
        Some(Version("v:1".into()))
    );
    assert_eq!(
        r.domain.current_version("FT-2"),
        Some(Version("v:1".into()))
    );
    assert_eq!(r.domain.current_version("nonsense"), None);
    let res = r
        .run(
            &who("a"),
            20,
            "u1",
            &[at(
                step(
                    "item.update",
                    Some("FT-2"),
                    json!({"set": {"status": "doing"}}),
                ),
                "v:1",
            )],
        )
        .unwrap();
    assert_eq!(
        res.versions,
        vec![("FT-2".to_owned(), Version("v:2".into()))]
    );
    assert_eq!(
        r.domain.current_version("FT-2"),
        Some(Version("v:2".into()))
    );
}

#[test]
fn a_child_can_name_a_parent_made_two_steps_before() {
    let r = Rig::new(open(Mem::new()));
    let p = who("a");
    let steps = [
        create(Some("$e"), "epic", json!({"title": "Epic"}), None),
        create(Some("$t"), "task", json!({"title": "Task"}), Some("$e")),
        step(
            "item.link",
            Some("$t"),
            json!({"type": "relates", "to": "$e"}),
        ),
    ];
    assert!(r.plan(&p, 5, &steps).is_ok());
    // Without the staged view the handle is unknown: the problem is located.
    let ctx = Ctx {
        principal: &p,
        now_ms: 5,
    };
    match r.domain.validate(&ctx, 1, &steps[1], &StagedMap::default()) {
        Check::Refused(ps) => {
            assert_eq!(ps[0].step, Some(1));
            assert_eq!(ps[0].at, "/args/parent");
            assert_eq!(ps[0].code, "invalid_argument");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn problems_carry_step_and_location_and_nothing_is_written() {
    let r = Rig::new(open(Mem::new()));
    let before = snapshot(&r.store);
    let steps = [
        create(None, "task", json!({"title": 5}), None),
        step("item.bogus", None, json!({})),
        {
            let mut s = step("item.update", Some("FT-9"), json!({"set": {"title": "x"}}));
            s.for_each = Some(json!([1]));
            s
        },
    ];
    let p = who("a");
    let ctx = Ctx {
        principal: &p,
        now_ms: 1,
    };
    let st = StagedMap::default();
    let mut codes = Vec::new();
    for (i, s) in steps.iter().enumerate() {
        match r.domain.validate(&ctx, i, s, &st) {
            Check::Refused(ps) => codes.extend(ps.into_iter().map(|p| (p.step, p.at, p.code))),
            other => panic!("{other:?}"),
        }
    }
    assert!(
        codes.contains(&(
            Some(0),
            "/args/fields/title".into(),
            "invalid_argument".into()
        )),
        "{codes:?}"
    );
    assert!(
        codes.contains(&(Some(1), "/kind".into(), "invalid_argument".into())),
        "{codes:?}"
    );
    assert!(
        codes.contains(&(Some(2), "/for_each".into(), "not_supported".into())),
        "{codes:?}"
    );
    assert_eq!(before, snapshot(&r.store));
}

#[test]
fn stale_if_version_is_a_conflict_at_plan_time_and_reads_are_reported() {
    let mut r = Rig::new(open(Mem::new()));
    seed(&mut r);
    let p = who("a");
    let ok = at(
        step(
            "item.update",
            Some("FT-2"),
            json!({"set": {"status": "doing"}}),
        ),
        "v:1",
    );
    let reads = r.plan(&p, 30, std::slice::from_ref(&ok)).unwrap();
    assert_eq!(reads, vec![("FT-2".to_owned(), Version("v:1".into()))]);
    // a version the item never reached is the caller's mistake (FT-622)
    let ahead = at(ok.clone(), "v:7");
    let ps = r.plan(&p, 30, &[ahead]).unwrap_err();
    assert_eq!(ps[0].code, "invalid_argument");
    assert_eq!(ps[0].at, "/if_version");
    // another writer changes the same field: v:1 is now stale
    r.run(
        &who("b"),
        20,
        "other",
        &[at(
            step(
                "item.update",
                Some("FT-2"),
                json!({"set": {"status": "done"}}),
            ),
            "v:1",
        )],
    )
    .unwrap();
    let ps = r.plan(&p, 30, &[ok]).unwrap_err();
    assert_eq!(ps[0].code, "conflict");
    assert_eq!(ps[0].at, "/if_version");
    assert_eq!(ps[0].step, Some(0));
}

#[test]
fn no_change_is_a_noop_and_warnings_are_text() {
    let mut r = Rig::new(open(Mem::new()));
    seed(&mut r);
    let p = who("a");
    let ctx = Ctx {
        principal: &p,
        now_ms: 1,
    };
    let same = at(
        step(
            "item.update",
            Some("FT-2"),
            json!({"set": {"title": "first"}}),
        ),
        "v:1",
    );
    assert_eq!(
        r.domain.validate(&ctx, 0, &same, &StagedMap::default()),
        Check::NoOp
    );
    let dup = create(None, "task", json!({"title": "first"}), Some("FT-1"));
    match r.domain.validate(&ctx, 0, &dup, &StagedMap::default()) {
        Check::WouldApply { warnings, .. } => {
            assert!(
                warnings.iter().any(|w| w.starts_with("[likely_duplicate]")),
                "{warnings:?}"
            );
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn validate_batch_catches_a_cycle_no_single_step_shows() {
    let mut r = Rig::new(open(Mem::new()));
    seed(&mut r);
    let p = who("a");
    let steps = [
        at(
            step(
                "item.link",
                Some("FT-2"),
                json!({"type": "blocks", "to": "FT-3"}),
            ),
            "v:1",
        ),
        at(
            step(
                "item.link",
                Some("FT-3"),
                json!({"type": "blocks", "to": "FT-2"}),
            ),
            "v:1",
        ),
    ];
    let ctx = Ctx {
        principal: &p,
        now_ms: 1,
    };
    let empty = StagedMap::default();
    for (i, s) in steps.iter().enumerate() {
        assert!(matches!(
            r.domain.validate(&ctx, i, s, &empty),
            Check::WouldApply { .. }
        ));
    }
    // the loop is judged on the net effect of the batch, so each link that
    // closes it is reported at its own step (WP-2)
    let ps = r.domain.validate_batch(&ctx, &steps, &empty);
    let ps = ps.problems;
    assert_eq!(ps.len(), 2, "{ps:?}");
    assert_eq!((ps[0].step, ps[0].code.as_str()), (Some(0), "cycle"));
    assert_eq!((ps[1].step, ps[1].code.as_str()), (Some(1), "cycle"));
    // and plan() with the staged view sees it at step 1 already
    assert!(r.plan(&p, 1, &steps).is_err());
}

#[test]
fn only_tightens_is_false_for_every_kind() {
    let r = Rig::new(open(Mem::new()));
    for k in r.domain.vocabulary().kinds {
        assert!(
            !r.domain.only_tightens(&step(&k, Some("FT-1"), json!({}))),
            "{k}"
        );
    }
    assert!(!r.domain.only_tightens(&step("nope", None, json!({}))));
}

#[test]
fn create_has_no_inverse_even_with_the_minted_target() {
    // The engine now passes the applied step with `target` set to the id the
    // create minted; the vocabulary still has no step that removes an item.
    let r = Rig::new(open(Mem::new()));
    let c = step("item.create", Some("FT-5"), json!({"kind": "task"}));
    assert!(r.domain.inverse(&c, None, None).is_none());
}

#[test]
fn inverses_use_before_values() {
    let r = Rig::new(open(Mem::new()));
    let before = json!({"kind": "task", "fields": {"title": "old", "priority": 1}, "parent": "FT-1",
        "links": [], "closed": {"resolution": "done"}});
    let u = step(
        "item.update",
        Some("FT-2"),
        json!({"set": {"title": "new", "status": "doing"}, "unset": ["priority"]}),
    );
    let inv = r.domain.inverse(&u, Some(&before), None).unwrap();
    assert_eq!(inv.kind, "item.update");
    assert_eq!(inv.target.as_deref(), Some("FT-2"));
    assert_eq!(inv.args["set"], json!({"title": "old", "priority": 1}));
    assert_eq!(inv.args["unset"], json!(["status"]));
    let m = step("item.move", Some("FT-2"), json!({"parent": "FT-9"}));
    assert_eq!(
        r.domain.inverse(&m, Some(&before), None).unwrap().args["parent"],
        json!("FT-1")
    );
    let l = step(
        "item.link",
        Some("FT-2"),
        json!({"type": "blocks", "to": "FT-3"}),
    );
    // a link's inverse removes the record it made. The number in `before`
    // is only what the step expected, so a link between two items is undone
    // by its ends; a link to an outside end, which has none to name, by number
    assert!(r.domain.inverse(&l, None, None).is_none());
    let made = json!({"link_made": "LK-4", "link_made_by": {"by": "a", "session": "a-s1"}});
    let il = r.domain.inverse(&l, Some(&made), None).unwrap();
    assert_eq!(il.kind, "item.unlink");
    assert_eq!(
        Value::Object(il.args.clone()),
        json!({"type": "blocks", "to": "FT-3",
            "made": {"floor": "LK-4", "by": "a", "session": "a-s1"}})
    );
    // no record of who made it: no undo to offer
    assert!(
        r.domain
            .inverse(&l, Some(&json!({"link_made": "LK-4"})), None)
            .is_none()
    );
    let ext = step(
        "item.link",
        Some("FT-2"),
        json!({"type": "references", "to": "url:https://example.com/x"}),
    );
    let il = r.domain.inverse(&ext, Some(&made), None).unwrap();
    assert_eq!(il.args["link"], json!("LK-4"));
    // neither an item nor a real outside end: nothing to undo by
    let odd = step(
        "item.link",
        Some("FT-2"),
        json!({"type": "blocks", "to": "nonsense"}),
    );
    assert!(r.domain.inverse(&odd, Some(&made), None).is_none());
    // an unlink's inverse puts the link back whole
    let gone = json!({"link_removed": {"link": "LK-4", "from": "FT-2", "type": "blocks",
        "to": "FT-3", "note": "n"}});
    let ul = step(
        "item.unlink",
        Some("FT-2"),
        json!({"type": "blocks", "to": "FT-3"}),
    );
    let back = r.domain.inverse(&ul, Some(&gone), None).unwrap();
    assert_eq!(back.kind, "item.link");
    assert_eq!(back.args["note"], json!("n"));
    assert!(r.domain.inverse(&ul, None, None).is_none());
    let c = step("item.close", Some("FT-2"), json!({"resolution": "x"}));
    assert_eq!(
        r.domain.inverse(&c, None, None).unwrap().kind,
        "item.reopen"
    );
    let ro = step("item.reopen", Some("FT-2"), json!({}));
    let back = r.domain.inverse(&ro, Some(&before), None).unwrap();
    assert_eq!(
        (back.kind.as_str(), back.args["resolution"].clone()),
        ("item.close", json!("done"))
    );
    // not enough to build one
    assert!(
        r.domain
            .inverse(
                &create(None, "task", json!({"title": "x"}), None),
                None,
                None
            )
            .is_none()
    );
    assert!(
        r.domain
            .inverse(
                &step(
                    "item.link",
                    Some("$h"),
                    json!({"type": "blocks", "to": "FT-3"})
                ),
                None,
                None
            )
            .is_none()
    );
    assert!(
        r.domain
            .inverse(
                &step(
                    "item.link",
                    Some("FT-2"),
                    json!({"type": "blocks", "to": "$h"})
                ),
                None,
                None
            )
            .is_none()
    );
    assert!(r.domain.inverse(&u, None, None).is_none());
}

// ----------------------------------------------------------------- Journal

#[test]
fn a_batch_is_one_disc_append_with_versions_echoed() {
    let mut r = Rig::new(open(Mem::new()));
    assert_eq!(r.journal.mode(), Mode::Atomic);
    let p = who("a");
    let steps = [
        create(Some("$e"), "epic", json!({"title": "Epic"}), None),
        create(Some("$t1"), "task", json!({"title": "one"}), Some("$e")),
        create(Some("$t2"), "task", json!({"title": "two"}), Some("$e")),
        step(
            "item.link",
            Some("$t1"),
            json!({"type": "blocks", "to": "$t2"}),
        ),
    ];
    let res = r.run(&p, 50, "k1", &steps).unwrap();
    assert_eq!(res.seq, 1);
    // creates (3) + link (1) events, one journal record and the seal: one batch.
    r.store.read(|v, _| {
        assert_eq!((v.journal[&1].first_seq, v.journal[&1].count), (0, 6));
    });
    assert_eq!(r.store.head().unwrap().0, 5);
    assert_eq!(
        res.versions,
        vec![
            ("FT-1".to_owned(), Version("v:1".into())),
            ("FT-2".to_owned(), Version("v:1".into())),
            ("FT-3".to_owned(), Version("v:1".into())),
            // the link record the batch minted, under its real number
            ("LK-1".to_owned(), Version("v:1".into())),
        ]
    );
    r.store.read(|v, _| {
        assert_eq!(v.items[&2].parent, Some(1));
        assert_eq!(v.items[&2].links.len(), 1);
        assert_eq!(v.journal.len(), 1);
        assert_eq!(v.items[&2].created.agent, "a");
    });
}

#[test]
fn a_failing_compare_leaves_disc_unchanged() {
    let mut r = Rig::new(open(Mem::new()));
    seed(&mut r);
    let p = who("a");
    let before = snapshot(&r.store);
    // A batch whose first step is fine and whose second read a stale version.
    let steps = [
        create(None, "task", json!({"title": "extra"}), Some("FT-1")),
        at(
            step(
                "item.update",
                Some("FT-2"),
                json!({"set": {"status": "doing"}}),
            ),
            "v:1",
        ),
    ];
    let reads = r.plan(&p, 60, &steps).unwrap();
    // someone else changes FT-2 after the plan
    r.run(
        &who("b"),
        61,
        "other",
        &[at(
            step("item.update", Some("FT-2"), json!({"set": {"priority": 2}})),
            "v:1",
        )],
    )
    .unwrap();
    let mid = snapshot(&r.store);
    assert_ne!(before, mid);
    let err = r.commit(&p, 62, "k2", &steps, reads).unwrap_err();
    assert_eq!(
        err,
        JournalError::Conflict {
            target: "FT-2".into(),
            current: Some(Version("v:2".into())),
            changed_by: Some("b".into()),
        }
    );
    assert_eq!(mid, snapshot(&r.store), "nothing of the batch may land");
    // a deleted or unknown target is a conflict with no current version
    let err = r
        .commit(
            &p,
            63,
            "k3",
            &[create(None, "task", json!({"title": "y"}), Some("FT-1"))],
            vec![("FT-99".into(), Version("v:1".into()))],
        )
        .unwrap_err();
    assert_eq!(
        err,
        JournalError::Conflict {
            target: "FT-99".into(),
            current: None,
            changed_by: None
        }
    );
    assert_eq!(mid, snapshot(&r.store));
}

#[test]
fn ids_chosen_before_another_create_are_refused_not_renumbered() {
    let mut r = Rig::new(open(Mem::new()));
    let p = who("a");
    let steps = [create(None, "epic", json!({"title": "mine"}), None)];
    // prepare (ids chosen) ...
    let ctx = Ctx {
        principal: &p,
        now_ms: 1,
    };
    let prep = r
        .domain
        .prepare(
            &ctx,
            &Resolved {
                index: 0,
                step: steps[0].clone(),
            },
            &[],
            &StagedMap::default(),
        )
        .unwrap();
    assert_eq!(prep.target.as_deref(), Some("FT-1"));
    // ... another writer creates first ...
    r.run(
        &who("b"),
        2,
        "b1",
        &[create(None, "epic", json!({"title": "theirs"}), None)],
    )
    .unwrap();
    let mid = snapshot(&r.store);
    // ... and the late commit is refused whole.
    let batch = AtomicBatch {
        intent: Intent {
            principal: p.clone(),
            idempotency_key: "k".into(),
            request_digest: "d".into(),
            plan_id: None,
            steps: vec![],
            at_ms: 3,
            meta: None,
        },
        effects: vec![prep.records],
        outcome: Outcome {
            intent: None,
            receipt: json!({}),
            before: vec![None],
        },
        expect: Expect {
            principal: p,
            now_ms: 3,
            versions: vec![],
            fences: vec![],
        },
    };
    assert!(matches!(
        r.journal.commit_atomic(&batch),
        Err(JournalError::IdTaken { ref target }) if target == "FT-1"
    ));
    assert_eq!(mid, snapshot(&r.store));
}

#[test]
fn ordered_calls_and_garbage_effects_are_refused() {
    let mut r = Rig::new(open(Mem::new()));
    let p = who("a");
    let intent = Intent {
        principal: p.clone(),
        idempotency_key: "k".into(),
        request_digest: "d".into(),
        plan_id: None,
        steps: vec![],
        at_ms: 1,
        meta: None,
    };
    assert_eq!(
        r.journal.append_intent(&intent),
        Err(JournalError::WrongMode)
    );
    assert_eq!(
        r.journal.append_outcome(&Outcome {
            intent: None,
            receipt: json!({}),
            before: vec![]
        }),
        Err(JournalError::WrongMode)
    );
    assert_eq!(r.journal.unsettled(), Ok(vec![]));
    let before = snapshot(&r.store);
    let batch = AtomicBatch {
        intent,
        effects: vec![vec![json!({"w": "teleport"})]],
        outcome: Outcome {
            intent: None,
            receipt: json!({}),
            before: vec![None],
        },
        expect: Expect {
            principal: p,
            now_ms: 1,
            versions: vec![],
            fences: vec![],
        },
    };
    assert!(matches!(
        r.journal.commit_atomic(&batch),
        Err(JournalError::Invalid(_))
    ));
    assert_eq!(before, snapshot(&r.store));
}

#[test]
fn fences_are_checked_inside_the_commit() {
    let mut r = Rig::new(open(Mem::new()));
    seed(&mut r);
    let a = who("a");
    let b = who("b");
    let before = snapshot(&r.store);
    let hold = r.holds.acquire(&a, "FT-2", 1_000, 100).unwrap();
    let upd = |v: &str| {
        at(
            step(
                "item.update",
                Some("FT-2"),
                json!({"set": {"status": "doing"}}),
            ),
            v,
        )
    };

    // another principal, no fence
    let reads = r.plan(&b, 200, &[upd("v:1")]).unwrap();
    let err = r
        .commit(&b, 200, "k-b", &[upd("v:1")], reads.clone())
        .unwrap_err();
    assert_eq!(
        err,
        JournalError::Fenced {
            target: "FT-2".into(),
            held_by: Some("a".into())
        }
    );
    // the holder's own agent in another session is another principal
    let a2 = Principal {
        session: "a-s2".into(),
        ..a.clone()
    };
    let err = r
        .commit(&a2, 200, "k-a2", &[upd("v:1")], reads.clone())
        .unwrap_err();
    assert!(matches!(err, JournalError::Fenced { .. }));
    // the holder with the wrong fence
    let mut wrong = upd("v:1");
    wrong.fences.insert("FT-2".into(), Fence(hold.fence.0 + 1));
    let err = r
        .commit(&a, 200, "k-a-wrong", &[wrong], reads.clone())
        .unwrap_err();
    assert!(matches!(
        err,
        JournalError::Fenced {
            held_by: Some(_),
            ..
        }
    ));
    // the holder without a fence
    let err = r
        .commit(&a, 200, "k-a-none", &[upd("v:1")], reads.clone())
        .unwrap_err();
    assert!(matches!(err, JournalError::Fenced { .. }));
    // hold writes (acquire) are ledger records; the refusals wrote nothing more
    let held = snapshot(&r.store);
    assert_ne!(before, held);

    // the holder with the right fence
    let mut good = upd("v:1");
    good.fences.insert("FT-2".into(), hold.fence);
    let res = r
        .commit(&a, 200, "k-a-good", &[good], reads.clone())
        .unwrap();
    assert_eq!(
        res.versions,
        vec![("FT-2".to_owned(), Version("v:2".into()))]
    );
    let after_good = snapshot(&r.store);

    // the lease lapses and nobody takes it: the stale fence is still refused,
    // and a write with no fence goes through
    let mut stale = upd("v:2");
    stale.fences.insert("FT-2".into(), hold.fence);
    let reads2 = vec![("FT-2".to_owned(), Version("v:2".into()))];
    let err = r
        .commit(&a, 5_000, "k-a-lapsed", &[stale], reads2.clone())
        .unwrap_err();
    assert_eq!(
        err,
        JournalError::Fenced {
            target: "FT-2".into(),
            held_by: None
        }
    );
    assert_eq!(after_good, snapshot(&r.store));
    r.commit(&b, 5_000, "k-b-free", &[upd("v:2")], reads2)
        .unwrap();
}

#[test]
fn the_idempotency_index_can_be_rebuilt_from_records_after_reopen() {
    let dir = std::env::temp_dir().join(format!("flynnos-mws-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("ledger.disc");
    let _ = std::fs::remove_file(&path);
    let file = || {
        let fs = FileStore::open(&path, SyncPolicy::Always, Recovery::Refuse).unwrap();
        open(fs)
    };
    let a = who("a");
    let first;
    {
        let mut r = Rig::new(file());
        r.holds.acquire(&a, "FT-1", 1_000, 5).unwrap_err(); // no such item yet
        first = r
            .run(
                &a,
                10,
                "key-1",
                &[create(Some("$e"), "epic", json!({"title": "Epic"}), None)],
            )
            .unwrap();
        // an interim-style journal record and a hold sit in the same ledger
        interim_comment(&r, 1);
        r.holds.acquire(&a, "FT-1", 1_000, 11).unwrap();
        r.run(
            &a,
            12,
            "key-2",
            &[create(None, "epic", json!({"title": "Two"}), None)],
        )
        .unwrap();
    }
    let r = Rig::new(file());
    let recs = r.journal.records(1, 10).unwrap();
    assert_eq!(recs.len(), 2);
    let Record::Atomic(seq, intent, outcome, versions) = &recs[0] else {
        panic!("{recs:?}")
    };
    assert_eq!(*seq, first.seq);
    assert_eq!(intent.idempotency_key, "key-1");
    assert_eq!(intent.request_digest, "digest-key-1");
    assert_eq!(intent.principal, a);
    assert_eq!(outcome.receipt, json!({"ok": true, "key": "key-1"}));
    assert_eq!(versions, &first.versions);
    // paging: from the last sequence plus one; an empty page is the end
    let page1 = r.journal.records(1, 1).unwrap();
    assert_eq!(page1.len(), 1);
    let Record::Atomic(s1, ..) = &page1[0] else {
        panic!()
    };
    let page2 = r.journal.records(s1 + 1, 1).unwrap();
    let Record::Atomic(s2, intent2, ..) = &page2[0] else {
        panic!()
    };
    assert!(s2 > s1);
    assert_eq!(intent2.idempotency_key, "key-2");
    assert!(r.journal.records(s2 + 1, 1).unwrap().is_empty());
    // the ledger replayed whole
    assert_eq!(r.store.read(|v, _| v.items.len()), 2);
    let _ = std::fs::remove_file(&path);
}

// ------------------------------------------------------------------- Holds

#[test]
fn an_expired_holder_cannot_write_after_another_takes_the_target() {
    let mut r = Rig::new(open(Mem::new()));
    seed(&mut r);
    let a = who("a");
    let b = who("b");
    let ha = r.holds.acquire(&a, "FT-2", 1_000, 0).unwrap();
    assert_eq!(
        r.holds.acquire(&b, "FT-2", 1_000, 10),
        Err(HoldRefusal::Locked {
            held_by: Some("a".into())
        })
    );
    let hb = r.holds.acquire(&b, "FT-2", 1_000, 2_000).unwrap();
    assert!(hb.fence > ha.fence);
    assert!(r.holds.check(&a, "FT-2", Some(ha.fence), 2_001).is_err());
    assert!(r.holds.check(&b, "FT-2", Some(hb.fence), 2_001).is_ok());
    assert!(r.holds.check(&b, "FT-2", Some(hb.fence), 9_999).is_err());
    assert!(r.holds.check(&b, "FT-2", None, 9_999).is_ok());
    assert_eq!(r.holds.on("FT-2", 2_001).unwrap().holder.agent, "b");
    assert_eq!(r.holds.on("FT-2", 9_999), None);
}

#[test]
fn fences_never_repeat_not_after_release_and_not_after_reopen() {
    let dir = std::env::temp_dir().join(format!("flynnos-mws-fence-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("ledger.disc");
    let _ = std::fs::remove_file(&path);
    let file = || open(FileStore::open(&path, SyncPolicy::Always, Recovery::Refuse).unwrap());
    let a = who("a");
    let (f1, f2);
    {
        let mut r = Rig::new(file());
        r.run(
            &a,
            1,
            "e",
            &[create(None, "epic", json!({"title": "E"}), None)],
        )
        .unwrap();
        let h1 = r.holds.acquire(&a, "FT-1", 1_000, 2).unwrap();
        f1 = h1.fence;
        // renewal by the holder keeps the fence and moves the expiry
        let renewed = r.holds.acquire(&a, "FT-1", 5_000, 3).unwrap();
        assert_eq!(
            (renewed.fence, renewed.id.clone()),
            (h1.fence, h1.id.clone())
        );
        assert_eq!(renewed.expires_ms, 5_003);
        r.holds.release(&a, &h1.id, 4).unwrap();
        assert_eq!(r.holds.release(&a, &h1.id, 4), Err(HoldRefusal::NoSuchHold));
        f2 = r.holds.acquire(&a, "FT-1", 1_000, 5).unwrap().fence;
        assert!(f2 > f1);
    }
    let mut r = Rig::new(file());
    // the live hold survived the restart, with its fence
    assert_eq!(r.holds.on("FT-1", 6).unwrap().fence, f2);
    let h = r.holds.acquire(&a, "FT-1", 1_000, 5_000).unwrap(); // lapsed: a fresh one
    assert!(h.fence > f2);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn hold_limits_and_bad_targets() {
    let mut r = Rig::new(open(Mem::new()));
    seed(&mut r);
    r.holds = r.tron.mws_holds(900_000, 1);
    let a = who("a");
    let b = who("b");
    assert_eq!(r.holds.acquire(&a, "FT-2", 0, 0), Err(HoldRefusal::BadTtl));
    assert_eq!(
        r.holds.acquire(&a, "FT-2", 900_001, 0),
        Err(HoldRefusal::BadTtl)
    );
    r.holds.acquire(&a, "FT-2", 1_000, 0).unwrap();
    assert_eq!(
        r.holds.acquire(&a, "FT-3", 1_000, 0),
        Err(HoldRefusal::TooMany)
    );
    // another principal has its own allowance
    r.holds.acquire(&b, "FT-3", 1_000, 0).unwrap();
    // an id that is not an item, and an item that does not exist
    assert_eq!(
        r.holds.acquire(&b, "banana", 1_000, 0),
        Err(HoldRefusal::NoSuchTarget)
    );
    assert_eq!(
        r.holds.acquire(&b, "FT-99", 1_000, 0),
        Err(HoldRefusal::NoSuchTarget)
    );
    // release needs the holder
    let h = r.holds.on("FT-2", 1).unwrap();
    assert_eq!(r.holds.release(&b, &h.id, 1), Err(HoldRefusal::NoSuchHold));
    assert_eq!(r.holds.release(&a, "nope", 1), Err(HoldRefusal::NoSuchHold));
    r.holds.release(&a, &h.id, 1).unwrap();
    assert_eq!(r.holds.on("FT-2", 1), None);
}

#[test]
fn a_legacy_claim_blocks_the_engine_and_the_other_way_round() {
    let mut r = Rig::new(open(Mem::new()));
    seed(&mut r);
    let b = who("b");
    // interim claim by a on FT-2
    interim_claim(&r, &[2]);
    let now = r.store.now_ms() as u64;
    assert_eq!(
        r.holds.acquire(&b, "FT-2", 1_000, now),
        Err(HoldRefusal::Locked {
            held_by: Some("a".into())
        })
    );
    let u = at(
        step(
            "item.update",
            Some("FT-2"),
            json!({"set": {"status": "doing"}}),
        ),
        "v:1",
    );
    let reads = r.plan(&b, now, std::slice::from_ref(&u)).unwrap();
    assert!(matches!(
        r.commit(&b, now, "k", &[u], reads),
        Err(JournalError::Fenced {
            held_by: Some(_),
            ..
        })
    ));
}

// --------------------------------------------------------------- Principal

#[test]
fn principals_come_from_meta_config_or_the_connection_and_are_self_asserted() {
    let meta = |v: Value| -> Map<String, Value> { v.as_object().cloned().unwrap() };
    let none = Map::new();
    let cfg = ConfigPrincipals {
        default_agent: Some("claude-main".into()),
        default_session: Some("fallback".into()),
    };

    let p = cfg
        .principal(
            Some("conn-7"),
            &meta(json!({"io.mws/principal": {"agent": "builder", "session": "s9"}})),
        )
        .unwrap();
    assert_eq!(
        (p.agent.as_str(), p.session.as_str(), p.assurance),
        ("builder", "s9", Assurance::SelfAsserted)
    );
    // agent from config, session from the connection
    let p = cfg.principal(Some("conn-7"), &none).unwrap();
    assert_eq!(
        (p.agent.as_str(), p.session.as_str()),
        ("claude-main", "conn-7")
    );
    // session from config when nothing else
    assert_eq!(cfg.principal(None, &none).unwrap().session, "fallback");
    // no agent anywhere: refused
    let bare = ConfigPrincipals::default();
    assert!(bare.principal(Some("conn"), &none).is_none());
    // agent but no session anywhere: refused
    let half = ConfigPrincipals {
        default_agent: Some("x".into()),
        default_session: None,
    };
    assert!(half.principal(None, &none).is_none());
    // a stated value that is overlong, empty or not a string refuses the
    // request; it does not fall back to the defaults
    let long = "x".repeat(129);
    for bad in [
        json!({"agent": long, "session": "s"}),
        json!({"agent": "a", "session": ""}),
        json!({"agent": 7, "session": "s"}),
    ] {
        assert!(
            cfg.principal(Some("c"), &meta(json!({"io.mws/principal": bad})))
                .is_none()
        );
    }
    // never authenticated
    assert_eq!(
        cfg.principal(Some("c"), &none).unwrap().assurance,
        Assurance::SelfAsserted
    );
}

// ------------------------------------------------- review fixes (PR #30)

struct NestSchema {
    kinds: Vec<flynnos_items::schema::KindSpec>,
    links: Vec<flynnos_items::schema::LinkType>,
}

impl NestSchema {
    fn new() -> Self {
        use flynnos_items::schema::{FieldSpec, FieldType, KindSpec, LinkType};
        NestSchema {
            kinds: vec![KindSpec {
                name: "task".into(),
                prefix: "FT".into(),
                parent_kinds: vec!["task".into()],
                fields: vec![FieldSpec::new(
                    "title",
                    FieldType::Text { max: 100 },
                    true,
                    "t",
                )],
            }],
            links: vec![LinkType {
                name: "blocks".into(),
                acyclic: true,
                description: "b".into(),
            }],
        }
    }
}

impl flynnos_items::Schema for NestSchema {
    fn name(&self) -> &str {
        "nest/1"
    }
    fn kinds(&self) -> &[flynnos_items::schema::KindSpec] {
        &self.kinds
    }
    fn link_types(&self) -> &[flynnos_items::schema::LinkType] {
        &self.links
    }
    fn summary_fields(&self) -> &[&str] {
        &["title"]
    }
}

fn open_nest() -> Arc<Tron<Mem>> {
    Arc::new(
        Tron::boot(
            Mem::new(),
            Plugins::schema_only(Arc::new(NestSchema::new())),
            TronConfig::default(),
            Arc::new(ManualClock::new(1_000)),
            Arc::new(CounterRng::default()),
        )
        .unwrap(),
    )
}

#[test]
fn a_concurrent_link_that_closes_a_loop_is_refused_though_every_read_is_unchanged() {
    let mut r = Rig::new(open(Mem::new()));
    seed(&mut r); // FT-1, FT-2, FT-3
    r.run(
        &who("s"),
        11,
        "t4",
        &[create(
            None,
            "task",
            json!({"title": "fourth"}),
            Some("FT-1"),
        )],
    )
    .unwrap();
    // FT-3 blocks FT-4
    r.run(
        &who("s"),
        12,
        "l34",
        &[at(
            step(
                "item.link",
                Some("FT-3"),
                json!({"type": "blocks", "to": "FT-4"}),
            ),
            "v:1",
        )],
    )
    .unwrap();
    // A plans FT-2 blocks FT-3 (reads FT-2 and FT-3)
    let a = who("a");
    let a_steps = [at(
        step(
            "item.link",
            Some("FT-2"),
            json!({"type": "blocks", "to": "FT-3"}),
        ),
        "v:1",
    )];
    let reads = r.plan(&a, 20, &a_steps).unwrap();
    // B commits FT-4 blocks FT-2: FT-2 and FT-3 keep their versions
    r.run(
        &who("b"),
        21,
        "l42",
        &[at(
            step(
                "item.link",
                Some("FT-4"),
                json!({"type": "blocks", "to": "FT-2"}),
            ),
            "v:1",
        )],
    )
    .unwrap();
    assert_eq!(
        r.domain.current_version("FT-2"),
        Some(Version("v:1".into()))
    );
    // a link changes neither end's version
    assert_eq!(
        r.domain.current_version("FT-3"),
        Some(Version("v:1".into()))
    );
    let mid = snapshot(&r.store);
    let err = r.commit(&a, 22, "ka", &a_steps, reads).unwrap_err();
    assert!(
        matches!(err, JournalError::Refused { target: Some(ref t), ref code, ref message } if t == "FT-2" && code == "cycle" && message.contains("via blocks")),
        "{err:?}"
    );
    assert_eq!(mid, snapshot(&r.store));
    // re-planned against the new state, the planner refuses it as a cycle
    let ps = r.plan(&a, 23, &a_steps).unwrap_err();
    assert_eq!(ps[0].code, "cycle");
}

#[test]
fn a_concurrent_move_that_closes_a_parent_loop_is_refused_too() {
    let mut r = Rig::new(open_nest());
    let s = who("s");
    // FT-1 top; FT-2 under FT-1; FT-3 top; FT-4 under FT-3
    r.run(
        &s,
        1,
        "seed",
        &[
            create(Some("$a"), "task", json!({"title": "a"}), None),
            create(None, "task", json!({"title": "b"}), Some("$a")),
            create(Some("$c"), "task", json!({"title": "c"}), None),
            create(None, "task", json!({"title": "d"}), Some("$c")),
        ],
    )
    .unwrap();
    // A: move FT-1 under FT-4 (reads FT-1 and FT-4)
    let a = who("a");
    let a_steps = [at(
        step("item.move", Some("FT-1"), json!({"parent": "FT-4"})),
        "v:1",
    )];
    let reads = r.plan(&a, 5, &a_steps).unwrap();
    // B: move FT-3 under FT-2 (only FT-3 changes)
    r.run(
        &who("b"),
        6,
        "mv",
        &[at(
            step("item.move", Some("FT-3"), json!({"parent": "FT-2"})),
            "v:1",
        )],
    )
    .unwrap();
    assert_eq!(
        r.domain.current_version("FT-1"),
        Some(Version("v:1".into()))
    );
    assert_eq!(
        r.domain.current_version("FT-4"),
        Some(Version("v:1".into()))
    );
    let mid = snapshot(&r.store);
    let err = r.commit(&a, 7, "ka", &a_steps, reads).unwrap_err();
    assert!(
        matches!(err, JournalError::Refused { target: Some(ref t), ref code, ref message } if t == "FT-1" && code == "cycle" && message.contains("via parent")),
        "{err:?}"
    );
    assert_eq!(mid, snapshot(&r.store));
    assert_eq!(r.plan(&a, 8, &a_steps).unwrap_err()[0].code, "cycle");
}

#[test]
fn prepare_folds_earlier_records_so_before_is_right_for_two_updates_to_one_item() {
    let mut r = Rig::new(open(Mem::new()));
    seed(&mut r);
    let p = who("a");
    let ctx = Ctx {
        principal: &p,
        now_ms: 9,
    };
    // an empty staged view: prepare must not depend on it
    let empty = StagedMap::default();
    let u1 = at(
        step(
            "item.update",
            Some("FT-2"),
            json!({"set": {"title": "one", "priority": 2}}),
        ),
        "v:1",
    );
    let u2 = at(
        step(
            "item.update",
            Some("FT-2"),
            json!({"set": {"title": "two"}, "unset": ["priority"]}),
        ),
        "v:1",
    );
    let p1 = r
        .domain
        .prepare(
            &ctx,
            &Resolved {
                index: 0,
                step: u1.clone(),
            },
            &[],
            &empty,
        )
        .unwrap();
    let p2 = r
        .domain
        .prepare(
            &ctx,
            &Resolved {
                index: 1,
                step: u2.clone(),
            },
            std::slice::from_ref(&p1),
            &empty,
        )
        .unwrap();
    assert_eq!(
        p1.before.as_ref().unwrap()["fields"],
        json!({"title": "first"})
    );
    assert_eq!(
        p2.before.as_ref().unwrap()["fields"],
        json!({"title": "one", "priority": 2})
    );
    // and the ledger's own undo data agrees
    let steps = [u1, u2.clone()];
    let reads = vec![("FT-2".to_owned(), Version("v:1".into()))];
    let res = r.commit(&p, 10, "two-updates", &steps, reads).unwrap();
    assert_eq!(
        res.versions,
        vec![("FT-2".to_owned(), Version("v:3".into()))]
    );
    r.store.read(|v, _| {
        let h = &v.items[&2].history;
        let flynnos_items::model::Event::Patched { before, .. } = &h[2].ev else {
            panic!()
        };
        assert_eq!(before["title"], json!("one"));
        assert_eq!(before["priority"], json!(2));
        assert_eq!(
            v.items[&2].fields,
            json!({"title": "two"}).as_object().unwrap().clone()
        );
    });
    // out-of-order prepare is refused, not guessed
    let late = r
        .domain
        .prepare(&ctx, &Resolved { index: 5, step: u2 }, &[], &empty);
    assert_eq!(late.unwrap_err().code, "internal_error");
}

#[test]
fn created_ids_are_tracked_by_prepare_not_taken_from_the_staged_view() {
    let r = Rig::new(open(Mem::new()));
    let p = who("a");
    let ctx = Ctx {
        principal: &p,
        now_ms: 1,
    };
    let empty = StagedMap::default();
    let mut ids = Vec::new();
    let mut earlier: Vec<Prepared> = Vec::new();
    for (i, k) in ["epic", "epic", "task"].iter().enumerate() {
        let parent = (*k == "task").then_some("FT-2");
        let prep = r
            .domain
            .prepare(
                &ctx,
                &Resolved {
                    index: i,
                    step: create(None, k, json!({"title": "x"}), parent),
                },
                &earlier,
                &empty,
            )
            .unwrap();
        ids.push(prep.target.clone().unwrap());
        earlier.push(prep);
    }
    assert_eq!(ids, ["FT-1", "FT-2", "FT-3"]);
    // a second batch starts over from the ledger
    let again = r
        .domain
        .prepare(
            &ctx,
            &Resolved {
                index: 0,
                step: create(None, "epic", json!({"title": "y"}), None),
            },
            &[],
            &empty,
        )
        .unwrap();
    assert_eq!(again.target.as_deref(), Some("FT-1"));
}

#[test]
fn engine_holds_never_touch_interim_claims() {
    let mut r = Rig::new(open(Mem::new()));
    seed(&mut r);
    let a = who("a");
    let now = r.store.now_ms() as u64;
    let grant = interim_claim(&r, &[2, 3]);
    // not even its own holder can take, renew or release it through the engine
    assert_eq!(
        r.holds.acquire(&a, "FT-2", 1_000, now),
        Err(HoldRefusal::Locked {
            held_by: Some("a".into())
        })
    );
    assert_eq!(
        r.holds.release(&a, &format!("cl-{}", grant.claim), now),
        Err(HoldRefusal::NoSuchHold)
    );
    assert!(
        r.store.read(|v, _| v.live_claim(2, now as i64).is_some()),
        "still held"
    );
    // it still blocks engine writes
    assert!(r.holds.on("FT-2", now).is_some());
    // interim claims cannot pose as engine holds
    let sneaky = r.tron.claim(
        &flynnos_tron::Principal::mcp("a", "a-s1"),
        &[1],
        10_000,
        Some(&json!("mws.hold")),
        "sneaky",
    );
    assert_eq!(sneaky.unwrap_err().code, "invalid_argument");
    // the per-holder limit counts holds, not items, and ignores interim claims
    r.holds = r.tron.mws_holds(900_000, 1);
    let e1 = r.holds.acquire(&a, "FT-1", 1_000, now).unwrap();
    assert_eq!(
        r.holds.acquire(&a, "FT-99", 1_000, now),
        Err(HoldRefusal::NoSuchTarget)
    );
    assert_eq!(
        r.holds.acquire(&a, "FT-3", 1_000, now),
        Err(HoldRefusal::Locked {
            held_by: Some("a".into())
        }) // FT-3 is in the interim claim
    );
    r.holds.release(&a, &e1.id, now).unwrap();
}

#[test]
fn records_with_a_zero_limit_return_one() {
    let mut r = Rig::new(open(Mem::new()));
    r.run(
        &who("a"),
        1,
        "k",
        &[create(None, "epic", json!({"title": "E"}), None)],
    )
    .unwrap();
    assert_eq!(r.journal.records(1, 0).unwrap().len(), 1);
}

#[test]
fn interleaved_batches_from_one_writer_prepare_independently_and_both_commit() {
    // prepare is stateless (#564): it sees only what the engine hands it
    // (`earlier`), so two batches of one writer prepared in turns do not mix.
    let mut r = Rig::new(open(Mem::new()));
    seed(&mut r);
    let p = who("a");
    let ctx = Ctx {
        principal: &p,
        now_ms: 50,
    };
    let empty = StagedMap::default();
    let prep = |r: &Rig<Mem>, index: usize, s: &Step, earlier: &[Prepared]| {
        r.domain
            .prepare(
                &ctx,
                &Resolved {
                    index,
                    step: s.clone(),
                },
                earlier,
                &empty,
            )
            .unwrap()
    };
    let x0 = at(
        step("item.update", Some("FT-2"), json!({"set": {"title": "x0"}})),
        "v:1",
    );
    let x1 = step("item.update", Some("FT-2"), json!({"set": {"title": "x1"}}));
    let y0 = at(
        step("item.update", Some("FT-3"), json!({"set": {"title": "y0"}})),
        "v:1",
    );
    let px0 = prep(&r, 0, &x0, &[]);
    let py0 = prep(&r, 0, &y0, &[]);
    let px1 = prep(&r, 1, &x1, std::slice::from_ref(&px0));
    // x1's before is x0's after: the batch sees its own first write
    assert_eq!(px1.before.as_ref().unwrap()["fields"]["title"], "x0");
    assert_eq!(px1.after.as_ref().unwrap()["fields"]["title"], "x1");
    assert_eq!(py0.before.as_ref().unwrap()["fields"]["title"], "second");
    // a wrong `earlier` is refused, never guessed
    let bad = r.domain.prepare(
        &ctx,
        &Resolved {
            index: 1,
            step: x1.clone(),
        },
        &[],
        &empty,
    );
    assert_eq!(bad.unwrap_err().code, "internal_error");
    // both batches commit, each with its own records
    r.commit(
        &p,
        60,
        "x",
        &[x0, x1],
        vec![("FT-2".into(), Version("v:1".into()))],
    )
    .unwrap();
    r.commit(
        &p,
        61,
        "y",
        &[y0],
        vec![("FT-3".into(), Version("v:1".into()))],
    )
    .unwrap();
    r.store.read(|v, _| {
        assert_eq!(v.items[&2].fields["title"], "x1");
        assert_eq!(v.items[&3].fields["title"], "y0");
    });
}

#[test]
fn disc_holds_pass_the_shared_hold_conformance_check() {
    let mut r = Rig::new(open(Mem::new()));
    seed(&mut r);
    let now = r.store.now_ms() as u64;
    // FT-1 exists (seeded); the check takes and lapses holds on it
    mws_engine::conformance::holds(&mut r.holds, "FT-", now).unwrap();
}

#[test]
fn disc_holds_list_engine_holds_only() {
    let mut r = Rig::new(open(Mem::new()));
    seed(&mut r);
    let now = r.store.now_ms() as u64;
    assert_eq!(r.holds.list(now), Ok(vec![]));
    let hold = r.holds.acquire(&who("a"), "FT-2", 1_000, now).unwrap();
    // an interim claim shares the ledger but is not an engine hold
    interim_claim(&r, &[3]);
    let listed = r.holds.list(now).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, hold.id);
    assert_eq!(listed[0].target, "FT-2");
    assert_eq!(listed[0].fence, hold.fence);
    // a lapsed hold is not listed
    assert_eq!(
        r.holds
            .list(now + 2_000)
            .unwrap()
            .iter()
            .filter(|h| h.target == "FT-2")
            .count(),
        0
    );
}

#[test]
fn a_target_only_tightened_skips_the_hold_check() {
    let mut r = Rig::new(open(Mem::new()));
    seed(&mut r);
    let now = r.store.now_ms() as u64;
    r.holds.acquire(&who("a"), "FT-2", 1_000, now).unwrap();
    let b = who("b");
    let u = step(
        "item.update",
        Some("FT-2"),
        json!({"set": {"status": "doing"}}),
    );
    let prep = prepare_one(&r, &b, now, &u).unwrap();
    let fenced = |tightens: bool| {
        let mut batch = atomic(&b, now, vec![prep.records.clone()]);
        batch.expect.fences.push(FenceExpect {
            target: "FT-2".into(),
            presented: None,
            tightens,
        });
        batch
    };
    let before = snapshot(&r.store);
    assert!(matches!(
        r.journal.commit_atomic(&fenced(false)),
        Err(JournalError::Fenced { .. })
    ));
    assert_eq!(before, snapshot(&r.store));
    // listed as only tightened: the hold does not block it
    let res = r.journal.commit_atomic(&fenced(true)).unwrap();
    assert_eq!(
        res.versions,
        vec![("FT-2".to_owned(), Version("v:2".into()))]
    );
}

#[test]
fn a_batch_whose_fences_name_another_principal_is_invalid() {
    let mut r = Rig::new(open(Mem::new()));
    seed(&mut r);
    let now = r.store.now_ms() as u64;
    let a = who("a");
    let u = step(
        "item.update",
        Some("FT-2"),
        json!({"set": {"status": "doing"}}),
    );
    let prep = prepare_one(&r, &a, now, &u).unwrap();
    let mut batch = atomic(&a, now, vec![prep.records]);
    // the same batch commits for its own principal ...
    let mut other = batch.clone();
    // ... but not when the fences were checked for someone else
    other.expect.principal = who("b");
    let before = snapshot(&r.store);
    assert!(matches!(
        r.journal.commit_atomic(&other),
        Err(JournalError::Invalid(_))
    ));
    assert_eq!(before, snapshot(&r.store));
    batch.intent.idempotency_key = "k-own".into();
    r.journal.commit_atomic(&batch).unwrap();
}

#[test]
fn inverse_binds_the_version_the_step_left() {
    let r = Rig::new(open(Mem::new()));
    let u = step("item.close", Some("FT-2"), json!({}));
    let v = Version("v:7".into());
    let inv = r.domain.inverse(&u, None, Some(&v)).unwrap();
    assert_eq!(inv.if_version, Some(v));
}

#[test]
fn an_interim_claim_is_not_opened_by_principal_and_fence() {
    let mut r = Rig::new(open(Mem::new()));
    seed(&mut r);
    let a = who("a");
    interim_claim(&r, &[2]);
    let now = r.store.now_ms() as u64;
    // the holder's own principal, presenting the claim's generation, no token
    let hold = r.holds.on("FT-2", now).unwrap();
    assert_eq!(hold.holder.plan_scope(), a.plan_scope());
    assert_eq!(
        r.holds.check(&a, "FT-2", Some(hold.fence), now),
        Err(HoldRefusal::Locked {
            held_by: Some("a".into())
        })
    );
    let mut u = at(
        step(
            "item.update",
            Some("FT-2"),
            json!({"set": {"status": "doing"}}),
        ),
        "v:1",
    );
    u.fences.insert("FT-2".into(), hold.fence);
    let reads = r.plan(&a, now, std::slice::from_ref(&u)).unwrap();
    let before = snapshot(&r.store);
    let err = r.commit(&a, now, "k", &[u], reads).unwrap_err();
    assert_eq!(
        err,
        JournalError::Fenced {
            target: "FT-2".into(),
            held_by: Some("a".into())
        }
    );
    assert_eq!(before, snapshot(&r.store));
}

/// A store whose appends fail on demand, after the batch was handed over.
struct Flaky {
    inner: Mem,
    fail: Arc<std::sync::atomic::AtomicBool>,
}

impl disc::Store for Flaky {
    type Error = disc_store_file::StoreError;
    fn len(&self) -> Result<u64, Self::Error> {
        self.inner.len()
    }
    fn read(&self, seq: u64) -> Result<Option<Vec<u8>>, Self::Error> {
        self.inner.read(seq)
    }
    fn append_batch(&mut self, batch: &[Vec<u8>]) -> Result<(), Self::Error> {
        if self.fail.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(disc_store_file::StoreError::Poisoned);
        }
        self.inner.append_batch(batch)
    }
    fn sync(&mut self) -> Result<(), Self::Error> {
        self.inner.sync()
    }
}

#[test]
fn a_store_failure_after_hand_over_is_unknown_not_unavailable() {
    let fail = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut r = Rig::new(open(Flaky {
        inner: Mem::new(),
        fail: fail.clone(),
    }));
    let a = who("a");
    r.run(
        &a,
        1,
        "ok",
        &[create(None, "epic", json!({"title": "E"}), None)],
    )
    .unwrap();
    fail.store(true, std::sync::atomic::Ordering::SeqCst);
    let err = r
        .run(
            &a,
            2,
            "lost",
            &[create(None, "epic", json!({"title": "F"}), None)],
        )
        .unwrap_err();
    assert!(matches!(err, JournalError::Unknown(_)), "{err:?}");
}

// ------------------------------------------------- WP-2 review: links

/// One atomic batch of hand-made effects with no reads or fences, as the
/// engine hands it to the journal after prepare.
fn atomic(p: &Principal, now: u64, effects: Vec<Vec<Value>>) -> AtomicBatch {
    let n = effects.len();
    AtomicBatch {
        intent: Intent {
            principal: p.clone(),
            idempotency_key: format!("k-{now}"),
            request_digest: format!("d-{now}"),
            plan_id: None,
            steps: vec![],
            at_ms: now,
            meta: None,
        },
        effects,
        outcome: Outcome {
            intent: None,
            receipt: json!({}),
            before: vec![None; n],
        },
        expect: Expect {
            principal: p.clone(),
            now_ms: now,
            versions: vec![],
            fences: vec![],
        },
    }
}

fn prepare_one<S: disc::Store>(
    r: &Rig<S>,
    p: &Principal,
    now: u64,
    s: &Step,
) -> Result<Prepared, Problem>
where
    S::Error: std::fmt::Debug,
{
    r.domain.prepare(
        &Ctx {
            principal: p,
            now_ms: now,
        },
        &Resolved {
            index: 0,
            step: s.clone(),
        },
        &[],
        &StagedMap::default(),
    )
}

#[test]
fn a_link_that_is_already_there_is_a_no_change_step_with_no_inverse() {
    let mut r = Rig::new(open(Mem::new()));
    seed(&mut r);
    let p = who("a");
    let blocks = step(
        "item.link",
        Some("FT-2"),
        json!({"type": "blocks", "to": "FT-3"}),
    );
    r.run(&p, 11, "l1", std::slice::from_ref(&blocks)).unwrap();
    let ctx = Ctx {
        principal: &p,
        now_ms: 12,
    };
    // the plan sees nothing to do ...
    assert!(matches!(
        r.domain.validate(&ctx, 0, &blocks, &StagedMap::default()),
        Check::NoOp
    ));
    // ... prepare writes nothing and says so ...
    let prep = prepare_one(&r, &p, 12, &blocks).unwrap();
    assert!(prep.records.is_empty(), "{:?}", prep.records);
    assert!(prep.summary.starts_with("no change"), "{}", prep.summary);
    assert_eq!(
        prep.before,
        prep.after.map(|mut a| {
            a["no_change"] = json!(true);
            a
        })
    );
    // ... and there is no inverse: undoing it would remove the first link
    assert!(
        r.domain
            .inverse(&blocks, prep.before.as_ref(), None)
            .is_none()
    );
    // a link that was made still has its inverse
    let fresh = step(
        "item.link",
        Some("FT-1"),
        json!({"type": "blocks", "to": "FT-3"}),
    );
    let made = prepare_one(&r, &p, 12, &fresh).unwrap();
    assert_eq!(made.records.len(), 1);
    assert_eq!(
        r.domain
            .inverse(&fresh, made.before.as_ref(), None)
            .unwrap()
            .kind,
        "item.unlink"
    );

    // A symmetric link is stored once, on the lower end: asking for it from
    // the other end is a no-op too, with no inverse.
    let rel = step(
        "item.link",
        Some("FT-2"),
        json!({"type": "relates", "to": "FT-3"}),
    );
    r.run(&p, 13, "l2", std::slice::from_ref(&rel)).unwrap();
    let back = step(
        "item.link",
        Some("FT-3"),
        json!({"type": "relates", "to": "FT-2"}),
    );
    let prep = prepare_one(&r, &p, 14, &back).unwrap();
    assert!(prep.records.is_empty(), "{:?}", prep.records);
    assert!(
        r.domain
            .inverse(&back, prep.before.as_ref(), None)
            .is_none()
    );
    // committing the no-op batch leaves the link in place
    r.run(&p, 15, "l3", std::slice::from_ref(&back)).unwrap();
    r.store.read(|v, _| {
        assert_eq!(v.links.live().filter(|l| l.ty == "relates").count(), 1);
    });
}

#[test]
fn an_unlink_of_a_link_already_removed_is_a_conflict() {
    let mut r = Rig::new(open(Mem::new()));
    seed(&mut r);
    let p = who("a");
    let link = step(
        "item.link",
        Some("FT-2"),
        json!({"type": "blocks", "to": "FT-3"}),
    );
    r.run(&p, 11, "l1", &[link]).unwrap();
    let unlink = step(
        "item.unlink",
        Some("FT-2"),
        json!({"type": "blocks", "to": "FT-3"}),
    );
    // A prepares the unlink while the link is live ...
    let prep = prepare_one(&r, &p, 12, &unlink).unwrap();
    assert_eq!(prep.records.len(), 1);
    // ... B removes it first ...
    r.run(&who("b"), 13, "u-b", std::slice::from_ref(&unlink))
        .unwrap();
    let mid = snapshot(&r.store);
    // ... so A's commit, checked under the lock, is a conflict, not
    // `Unavailable` or `Invalid`, and writes nothing.
    match r.journal.commit_atomic(&atomic(&p, 14, vec![prep.records])) {
        Err(JournalError::Conflict { target, .. }) => {
            assert!(target.contains("already removed"), "{target}");
            assert!(target.starts_with("FT-2"), "{target}");
        }
        other => panic!("expected a conflict, got {other:?}"),
    }
    assert_eq!(mid, snapshot(&r.store));
    // and a prepare after the removal says the same
    let e = prepare_one(&r, &p, 15, &unlink).unwrap_err();
    assert_eq!(e.code, "conflict", "{e:?}");
    assert_eq!(mid, snapshot(&r.store));
}

/// Tickets (FT) and projects (PJ): the standard `in_project` type allows one
/// project per ticket.
struct ProjSchema {
    kinds: Vec<flynnos_items::schema::KindSpec>,
}

impl ProjSchema {
    fn new() -> Self {
        use flynnos_items::schema::{FieldSpec, FieldType, KindSpec};
        let k = |name: &str, prefix: &str| KindSpec {
            name: name.into(),
            prefix: prefix.into(),
            parent_kinds: vec![],
            fields: vec![FieldSpec::new(
                "title",
                FieldType::Text { max: 100 },
                true,
                "t",
            )],
        };
        ProjSchema {
            kinds: vec![k("task", "FT"), k("project", "PJ")],
        }
    }
}

impl flynnos_items::Schema for ProjSchema {
    fn name(&self) -> &str {
        "proj/1"
    }
    fn kinds(&self) -> &[flynnos_items::schema::KindSpec] {
        &self.kinds
    }
    fn link_types(&self) -> &[flynnos_items::schema::LinkType] {
        &[]
    }
    fn summary_fields(&self) -> &[&str] {
        &["title"]
    }
}

#[test]
fn cardinality_is_checked_under_the_lock_though_every_read_is_unchanged() {
    let mut r = Rig::new(Arc::new(
        Tron::boot(
            Mem::new(),
            Plugins::schema_only(Arc::new(ProjSchema::new())),
            TronConfig::default(),
            Arc::new(ManualClock::new(1_000)),
            Arc::new(CounterRng::default()),
        )
        .unwrap(),
    ));
    r.run(
        &who("s"),
        10,
        "seed",
        &[
            create(None, "task", json!({"title": "t"}), None),
            create(None, "project", json!({"title": "one"}), None),
            create(None, "project", json!({"title": "two"}), None),
        ],
    )
    .unwrap();
    let in_pj = |pj: &str| {
        at(
            step(
                "item.link",
                Some("FT-1"),
                json!({"type": "in_project", "to": pj}),
            ),
            "v:1",
        )
    };
    // A plans FT-1 in PJ-1: fine at plan time
    let a = who("a");
    let a_steps = [in_pj("PJ-1")];
    let reads = r.plan(&a, 20, &a_steps).unwrap();
    // B puts FT-1 in PJ-2 first; a link changes no version
    r.run(&who("b"), 21, "b", &[in_pj("PJ-2")]).unwrap();
    assert_eq!(
        r.domain.current_version("FT-1"),
        Some(Version("v:1".into()))
    );
    let mid = snapshot(&r.store);
    // A's commit is judged on the live links under the lock
    match r.commit(&a, 22, "a", &a_steps, reads) {
        Err(JournalError::Refused {
            code,
            target,
            message,
        }) => {
            assert_eq!(code, "illegal_state", "{message}");
            assert_eq!(target.as_deref(), Some("FT-1"));
            assert!(message.contains("at most 1 in_project"), "{message}");
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert_eq!(mid, snapshot(&r.store));
    // swapping the project in one batch is still fine under the lock
    let unlink = step(
        "item.unlink",
        Some("FT-1"),
        json!({"type": "in_project", "to": "PJ-2"}),
    );
    r.run(&a, 23, "swap", &[unlink, in_pj("PJ-1")]).unwrap();
    r.store.read(|v, _| {
        let l: Vec<String> = v.links.live().map(|l| l.to.to_string()).collect();
        assert_eq!(l, ["PJ-1"]);
    });
}

#[test]
fn unlink_then_relink_of_a_symmetric_link_in_one_batch_leaves_one_link() {
    let mut r = Rig::new(open(Mem::new()));
    seed(&mut r);
    let p = who("a");
    // FT-2 relates FT-3: stored once, on FT-2 (the lower end)
    let rel = step(
        "item.link",
        Some("FT-2"),
        json!({"type": "relates", "to": "FT-3"}),
    );
    r.run(&p, 11, "l1", std::slice::from_ref(&rel)).unwrap();
    // remove it from the other end, then add it back, in one batch
    let steps = [
        step(
            "item.unlink",
            Some("FT-3"),
            json!({"type": "relates", "to": "FT-2"}),
        ),
        rel.clone(),
    ];
    // prepare sees the unlink on both ends' snapshots: the link is made again
    let first = prepare_one(&r, &p, 12, &steps[0]).unwrap();
    let second = r
        .domain
        .prepare(
            &Ctx {
                principal: &p,
                now_ms: 12,
            },
            &Resolved {
                index: 1,
                step: steps[1].clone(),
            },
            std::slice::from_ref(&first),
            &StagedMap::default(),
        )
        .unwrap();
    assert_eq!(second.records.len(), 1, "{}", second.summary);
    assert!(
        !second.summary.starts_with("no change"),
        "{}",
        second.summary
    );
    assert!(
        !second.after.as_ref().unwrap()["links"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    // An unlink record that names the far end (FT-3, where the link is not
    // stored) drops the link from FT-2's snapshot too: FT-2 has no relates
    // link before the relink and exactly one after it.
    let far_end = Prepared {
        records: vec![json!({"w": "unlink", "id": 3, "ty": "relates", "to": 2})],
        ..first.clone()
    };
    let relink = r
        .domain
        .prepare(
            &Ctx {
                principal: &p,
                now_ms: 12,
            },
            &Resolved {
                index: 1,
                step: steps[1].clone(),
            },
            std::slice::from_ref(&far_end),
            &StagedMap::default(),
        )
        .unwrap();
    assert_eq!(relink.records.len(), 1, "{}", relink.summary);
    assert_eq!(relink.before.as_ref().unwrap()["links"], json!([]));
    assert_eq!(
        relink.after.as_ref().unwrap()["links"],
        json!([["relates", "FT-3"]])
    );
    r.run(&p, 13, "swap", &steps).unwrap();
    r.store.read(|v, _| {
        let live: Vec<String> = v
            .links
            .live()
            .filter(|l| l.ty == "relates")
            .map(|l| format!("{} {}", l.from, l.to))
            .collect();
        assert_eq!(live, ["FT-2 FT-3"]);
    });
}

#[test]
fn a_link_made_by_another_writer_before_the_lock_is_retaken_and_shows_as_no_change() {
    let mut r = Rig::new(open(Mem::new()));
    seed(&mut r);
    let (a, b) = (who("a"), who("b"));
    let blocks = step(
        "item.link",
        Some("FT-2"),
        json!({"type": "blocks", "to": "FT-3"}),
    );
    // A prepares the link: it chooses LK-1
    let prep = prepare_one(&r, &a, 11, &blocks).unwrap();
    assert_eq!(prep.before.as_ref().unwrap()["link_made"], json!("LK-1"));
    // B makes the same link first
    r.run(&b, 12, "b", std::slice::from_ref(&blocks)).unwrap();
    let mid = snapshot(&r.store);
    // A's commit: LK-1 is taken, nothing is written (as for a taken create
    // id) and the engine prepares again; no conflict
    assert_eq!(
        r.journal.commit_atomic(&atomic(&a, 13, vec![prep.records])),
        Err(JournalError::IdTaken {
            target: "LK-1".into()
        })
    );
    assert_eq!(mid, snapshot(&r.store));
    // prepared again, the step changes nothing and has no inverse, so an
    // undo of A's batch can never remove B's link
    let again = prepare_one(&r, &a, 14, &blocks).unwrap();
    assert!(again.records.is_empty());
    assert!(again.summary.starts_with("no change"), "{}", again.summary);
    assert!(
        r.domain
            .inverse(&blocks, again.before.as_ref(), None)
            .is_none()
    );
    r.journal
        .commit_atomic(&atomic(&a, 15, vec![again.records]))
        .unwrap();
    r.store.read(|v, _| assert_eq!(v.links.live().count(), 1));

    // A different link taken in between does not refuse A's: the store
    // numbers A's record itself, and A's inverse removes that record only.
    let mine = step(
        "item.link",
        Some("FT-1"),
        json!({"type": "relates", "to": "FT-3"}),
    );
    let prep = prepare_one(&r, &a, 16, &mine).unwrap();
    assert_eq!(prep.before.as_ref().unwrap()["link_made"], json!("LK-2"));
    r.run(
        &b,
        17,
        "b2",
        &[step(
            "item.link",
            Some("FT-1"),
            json!({"type": "blocks", "to": "FT-3"}),
        )],
    )
    .unwrap();
    r.journal
        .commit_atomic(&atomic(&a, 18, vec![prep.records.clone()]))
        .unwrap();
    r.store.read(|v, _| {
        let live: Vec<(u64, String)> = v
            .links
            .live()
            .map(|l| (l.no, format!("{} {}", l.ty, l.from)))
            .collect();
        // B's link took LK-2 first; A's record is LK-3
        assert_eq!(live.len(), 3, "{live:?}");
        assert_eq!(live[2].0, 3);
        assert_eq!(live[2].1, "relates FT-1");
    });
    let undo = r.domain.inverse(&mine, prep.before.as_ref(), None).unwrap();
    assert_eq!(undo.kind, "item.unlink");
    r.run(&a, 19, "undo", &[undo]).unwrap();
    r.store.read(|v, _| {
        let live: Vec<u64> = v.links.live().map(|l| l.no).collect();
        assert_eq!(live, [1, 2]);
    });
}

#[test]
fn unrelated_links_prepared_together_all_commit() {
    let mut r = Rig::new(open(Mem::new()));
    seed(&mut r);
    let (a, b, c) = (who("a"), who("b"), who("c"));
    let links = [
        step(
            "item.link",
            Some("FT-1"),
            json!({"type": "blocks", "to": "FT-2"}),
        ),
        step(
            "item.link",
            Some("FT-1"),
            json!({"type": "blocks", "to": "FT-3"}),
        ),
        step(
            "item.link",
            Some("FT-2"),
            json!({"type": "blocks", "to": "FT-3"}),
        ),
    ];
    // all three prepare over the same live state: each expects LK-1
    let preps: Vec<_> = [&a, &b, &c]
        .iter()
        .zip(&links)
        .map(|(p, st)| prepare_one(&r, p, 11, st).unwrap())
        .collect();
    for p in &preps {
        assert_eq!(p.before.as_ref().unwrap()["link_made"], json!("LK-1"));
    }
    for (n, (p, prep)) in [&a, &b, &c].iter().zip(&preps).enumerate() {
        let done = r
            .journal
            .commit_atomic(&atomic(p, 12 + n as u64, vec![prep.records.clone()]))
            .unwrap_or_else(|e| panic!("writer {n}: {e:?}"));
        // the minted number is reported, not the expected LK-1
        let lk = format!("LK-{}", n + 1);
        assert!(
            done.versions.iter().any(|(t, _)| *t == lk),
            "{lk} in {:?}",
            done.versions
        );
    }
    r.store.read(|v, _| {
        let live: Vec<(u64, String, String)> = v
            .links
            .live()
            .map(|l| (l.no, l.from.to_string(), l.to.to_string()))
            .collect();
        assert_eq!(live.len(), 3, "{live:?}");
        assert_eq!(live.iter().map(|l| l.0).collect::<Vec<_>>(), [1, 2, 3]);
    });
    // each undo removes its own link only
    for (n, st) in links.iter().enumerate().rev() {
        let undo = r
            .domain
            .inverse(st, preps[n].before.as_ref(), None)
            .unwrap();
        r.run(&a, 20 + n as u64, "undo", &[undo]).unwrap();
        r.store.read(|v, _| assert_eq!(v.links.live().count(), n));
    }
}

#[test]
fn the_same_link_made_concurrently_is_one_link_and_the_loser_has_no_inverse() {
    let mut r = Rig::new(open(Mem::new()));
    seed(&mut r);
    let (a, b) = (who("a"), who("b"));
    let blocks = step(
        "item.link",
        Some("FT-2"),
        json!({"type": "blocks", "to": "FT-3"}),
    );
    let pa = prepare_one(&r, &a, 11, &blocks).unwrap();
    let pb = prepare_one(&r, &b, 11, &blocks).unwrap();
    r.journal
        .commit_atomic(&atomic(&a, 12, vec![pa.records.clone()]))
        .unwrap();
    // B's link is live now: refused, nothing written, prepared again
    assert!(matches!(
        r.journal.commit_atomic(&atomic(&b, 13, vec![pb.records])),
        Err(JournalError::IdTaken { .. })
    ));
    let again = prepare_one(&r, &b, 14, &blocks).unwrap();
    assert!(again.records.is_empty());
    assert!(again.summary.starts_with("no change"), "{}", again.summary);
    assert!(
        r.domain
            .inverse(&blocks, again.before.as_ref(), None)
            .is_none()
    );
    r.journal
        .commit_atomic(&atomic(&b, 15, vec![again.records]))
        .unwrap();
    r.store.read(|v, _| assert_eq!(v.links.live().count(), 1));
    // A's undo removes the one link it made
    let undo = r.domain.inverse(&blocks, pa.before.as_ref(), None).unwrap();
    r.run(&a, 16, "undo", &[undo]).unwrap();
    r.store.read(|v, _| assert_eq!(v.links.live().count(), 0));
}

#[test]
fn an_undo_refuses_a_link_that_is_not_the_one_it_made() {
    let mut r = Rig::new(open(Mem::new()));
    seed(&mut r);
    let (a, b) = (who("a"), who("b"));
    let blocks = step(
        "item.link",
        Some("FT-2"),
        json!({"type": "blocks", "to": "FT-3"}),
    );
    let prep = prepare_one(&r, &a, 11, &blocks).unwrap();
    r.journal
        .commit_atomic(&atomic(&a, 12, vec![prep.records.clone()]))
        .unwrap();
    // B removes it and makes the same pair again
    let unlink = step(
        "item.unlink",
        Some("FT-2"),
        json!({"type": "blocks", "to": "FT-3"}),
    );
    r.run(&b, 13, "b-unlink", &[unlink]).unwrap();
    r.run(&b, 14, "b-link", std::slice::from_ref(&blocks))
        .unwrap();
    let undo = r
        .domain
        .inverse(&blocks, prep.before.as_ref(), None)
        .unwrap();
    let refused = r.domain.prepare(
        &Ctx {
            principal: &a,
            now_ms: 15,
        },
        &Resolved {
            index: 0,
            step: undo,
        },
        &[],
        &StagedMap::default(),
    );
    let p = refused.unwrap_err();
    assert_eq!(p.code, "conflict", "{p:?}");
    // B's link survives
    r.store.read(|v, _| {
        let live: Vec<_> = v.links.live().map(|l| (l.no, l.by.clone())).collect();
        assert_eq!(live, [(2, "b".to_string())]);
    });
}

#[test]
fn minted_links_are_replayed_as_committed_and_a_made_then_removed_link_has_its_final_version() {
    let mut r = Rig::new(open(Mem::new()));
    seed(&mut r);
    let p = who("a");
    // a link made, and another made and removed in the same batch
    let res = r
        .run(
            &p,
            11,
            "k-links",
            &[
                step(
                    "item.link",
                    Some("FT-1"),
                    json!({"type": "blocks", "to": "FT-2"}),
                ),
                step(
                    "item.link",
                    Some("FT-2"),
                    json!({"type": "blocks", "to": "FT-3"}),
                ),
                step(
                    "item.unlink",
                    Some("FT-2"),
                    json!({"type": "blocks", "to": "FT-3"}),
                ),
            ],
        )
        .unwrap();
    let lk = |n: &str| {
        res.versions
            .iter()
            .find(|(t, _)| t == n)
            .map(|(_, v)| v.0.clone())
    };
    assert_eq!(lk("LK-1").as_deref(), Some("v:1"), "{:?}", res.versions);
    assert_eq!(lk("LK-2").as_deref(), Some("v:2"), "{:?}", res.versions);
    // records() gives back what the commit returned
    let recs = r.journal.records(res.seq, 1).unwrap();
    let Record::Atomic(seq, _, _, versions) = &recs[0] else {
        panic!("not atomic")
    };
    assert_eq!(*seq, res.seq);
    assert_eq!(*versions, res.versions);
}

#[test]
fn a_malformed_made_is_an_invalid_argument_at_plan_and_at_prepare() {
    let mut r = Rig::new(open(Mem::new()));
    seed(&mut r);
    let p = who("a");
    let ctx = Ctx {
        principal: &p,
        now_ms: 11,
    };
    for bad in [
        json!("LK-1"),
        json!({"floor": "LK-1"}),
        json!({"floor": "x", "by": "a", "session": "s"}),
    ] {
        let st = step(
            "item.unlink",
            Some("FT-2"),
            json!({"type": "blocks", "to": "FT-3", "made": bad}),
        );
        match r.domain.validate(&ctx, 0, &st, &StagedMap::default()) {
            Check::Refused(ps) => assert_eq!(ps[0].code, "invalid_argument", "{ps:?}"),
            _ => panic!("planned a malformed made"),
        }
        let e = prepare_one(&r, &p, 11, &st).unwrap_err();
        assert_eq!(e.code, "invalid_argument", "{e:?}");
    }
}

#[test]
fn a_link_to_an_outside_end_still_names_its_number_exactly() {
    let mut r = Rig::new(open(Mem::new()));
    seed(&mut r);
    let (a, b) = (who("a"), who("b"));
    let url = step(
        "item.link",
        Some("FT-2"),
        json!({"type": "references", "to": "url:https://example.com/a"}),
    );
    let prep = prepare_one(&r, &a, 11, &url).unwrap();
    r.run(
        &b,
        12,
        "b",
        &[step(
            "item.link",
            Some("FT-1"),
            json!({"type": "blocks", "to": "FT-3"}),
        )],
    )
    .unwrap();
    // its undo can name only a number, so a moved number is refused (and
    // prepared again), never written under another number
    assert!(matches!(
        r.journal.commit_atomic(&atomic(&a, 13, vec![prep.records])),
        Err(JournalError::IdTaken { .. })
    ));
}

#[test]
fn an_unlink_inverse_puts_back_note_anchor_and_far_end() {
    let mut r = Rig::new(open(Mem::new()));
    seed(&mut r);
    let p = who("a");
    let link = step(
        "item.link",
        Some("FT-2"),
        json!({"type": "references", "to": "url:https://example.com/spec", "note": "the spec",
            "anchor": {"page": 3}}),
    );
    r.run(&p, 11, "l1", &[link]).unwrap();
    // a link to an end outside the store is removed by its record
    let unlink = step("item.unlink", Some("FT-2"), json!({"link": "LK-1"}));
    let prep = prepare_one(&r, &p, 12, &unlink).unwrap();
    let gone = &prep.before.as_ref().unwrap()["link_removed"];
    assert_eq!(gone["link"], json!("LK-1"));
    assert_eq!(gone["note"], json!("the spec"));
    r.run(&p, 13, "u1", std::slice::from_ref(&unlink)).unwrap();
    r.store.read(|v, _| assert_eq!(v.links.live().count(), 0));
    let back = r
        .domain
        .inverse(&unlink, prep.before.as_ref(), None)
        .unwrap();
    assert_eq!(back.kind, "item.link");
    r.run(&p, 14, "back", &[back]).unwrap();
    r.store.read(|v, _| {
        let l: Vec<_> = v.links.live().collect();
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].from.to_string(), "FT-2");
        assert_eq!(l[0].to.to_string(), "url:https://example.com/spec");
        assert_eq!(l[0].note.as_deref(), Some("the spec"));
        assert_eq!(l[0].anchor, Some(json!({"page": 3})));
    });
}

#[test]
fn a_second_unlink_of_the_same_link_in_one_batch_is_a_conflict() {
    let mut r = Rig::new(open(Mem::new()));
    seed(&mut r);
    let p = who("a");
    let link = step(
        "item.link",
        Some("FT-2"),
        json!({"type": "blocks", "to": "FT-3"}),
    );
    r.run(&p, 11, "l1", &[link]).unwrap();
    let unlink = step(
        "item.unlink",
        Some("FT-2"),
        json!({"type": "blocks", "to": "FT-3"}),
    );
    // prepare: the second sees the first's removal
    let first = prepare_one(&r, &p, 12, &unlink).unwrap();
    let second = r.domain.prepare(
        &Ctx {
            principal: &p,
            now_ms: 12,
        },
        &Resolved {
            index: 1,
            step: unlink.clone(),
        },
        std::slice::from_ref(&first),
        &StagedMap::default(),
    );
    assert_eq!(second.unwrap_err().code, "conflict");
    // under the lock: the same record twice is caught too
    let mid = snapshot(&r.store);
    let twice = vec![first.records.clone(), first.records];
    assert!(matches!(
        r.journal.commit_atomic(&atomic(&p, 13, twice)),
        Err(JournalError::Conflict { ref target, .. }) if target.contains("already removed")
    ));
    assert_eq!(mid, snapshot(&r.store));
}

/// The engine path runs CLU too: `validate_batch` at plan time and the
/// journal under the lock; a step's `args.reason` satisfies KR-001, and the
/// journal record carries the writer's role and the intent with the reason.
#[test]
fn the_engine_path_runs_clu_with_reasons_and_records_the_role() {
    struct V;
    impl flynnos_tron::OwnerVerifier for V {
        fn verify(&self, session: &str, p: &flynnos_tron::OwnerProof) -> bool {
            p.signature == b"ok" && p.signed == session.as_bytes()
        }
    }
    let t = Arc::new(
        Tron::boot(
            Mem::new(),
            Plugins::schema_only(Arc::new(TestSchema::default())),
            TronConfig {
                owner_verifier: Some(Arc::new(V)),
                exporter: None,
                devices: None,
            },
            Arc::new(ManualClock::new(1_000)),
            Arc::new(CounterRng::default()),
        )
        .unwrap(),
    );
    let owner = t
        .owner(
            &flynnos_tron::Principal::cli("o", "cli-1"),
            &flynnos_tron::OwnerProof {
                key_id: "k".into(),
                signed: b"cli-1".to_vec(),
                signature: b"ok".to_vec(),
            },
        )
        .unwrap();
    let p = t
        .plan(
            &owner,
            &json!([{"op": "create", "kind": "task", "fields": {"title": "Owner words", "description": "d"}}]),
            None,
        )
        .unwrap();
    assert!(matches!(
        t.apply(&owner, p.n, "o").unwrap(),
        flynnos_tron::Done::Applied(_)
    ));
    let mut r = Rig::new(t.clone());
    let a = who("a");
    let upd = |args: Value| at(step("item.update", Some("FT-1"), args), "v:1");
    let ctx = Ctx {
        principal: &a,
        now_ms: 1,
    };
    let bc = r.domain.validate_batch(
        &ctx,
        &[upd(json!({"set": {"title": "x"}}))],
        &StagedMap::default(),
    );
    assert_eq!(bc.problems.len(), 1, "{bc:?}");
    assert_eq!(bc.problems[0].code, "not_permitted");
    assert!(
        bc.problems[0].fix.contains("rule KR-001") && !bc.problems[0].message.contains("CLU"),
        "{bc:?}"
    );
    assert_eq!(bc.problems[0].step, Some(0));
    // a caller that skips the plan is refused under the lock as well
    let head = t.reader().head();
    let e = r
        .commit(
            &a,
            2,
            "k0",
            &[upd(json!({"set": {"title": "x"}}))],
            vec![("FT-1".into(), Version("v:1".into()))],
        )
        .unwrap_err();
    match e {
        JournalError::Refused { code, message, .. } => {
            assert_eq!(code, "not_permitted");
            assert!(
                message.contains("FT-1") && !message.contains("CLU"),
                "{message}"
            );
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(t.reader().head(), head, "nothing was written");
    // with a reason it plans and commits
    r.run(
        &a,
        3,
        "k1",
        &[upd(
            json!({"set": {"title": "x"}, "reason": "typo in the part name"}),
        )],
    )
    .unwrap();
    let blob = t
        .reader()
        .read(|v, _| v.journal.values().last().unwrap().blob.clone());
    assert_eq!(blob["role"], "agent");
    assert_eq!(
        blob["intent"]["steps"][0]["args"]["reason"],
        "typo in the part name"
    );
}
