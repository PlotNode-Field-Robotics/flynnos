//! [`Journal`] in `Atomic` mode on DISC.
//!
//! One engine commit is one DISC batch: the item events, then one journal
//! record whose blob holds the engine's intent, its receipt, the versions the
//! append minted and a format tag ([`ATOMIC_TAG`]), then the seal. The batch
//! is appended in place and only its new tail is persisted. The version and
//! fence compare runs under the store lock immediately before the append, so
//! no other writer can slip in between, and a refusal appends nothing.
//!
//! ## Refusals
//!
//! - a stale read: [`JournalError::Conflict`] (re-plan);
//! - a held target: [`JournalError::Fenced`];
//! - a batch that would close a parent or acyclic-link loop with the live
//!   edges: [`JournalError::Refused`] with code `cycle` (a rule of the store,
//!   not a race);
//! - an id `prepare` chose that another writer took: [`JournalError::IdTaken`]
//!   (the engine prepares again, once);
//! - an effect record that is not an item record: [`JournalError::Invalid`];
//! - a store failure after the batch was handed over: [`JournalError::Unknown`]
//!   (the store stops writing until restart; the restart replays what really
//!   reached the file, and a lookup of the key in [`Journal::records`]
//!   settles it).
//!
//! ## Clock
//!
//! `Expect::now_ms` must be wall-clock epoch milliseconds from the same
//! clock the [`ItemStore`] uses: hold expiries in the ledger are written
//! from it and compared with it.
//!
//! Sequence numbers are the ledger's journal numbers (from 1). Journal
//! records written by the interim server or by holds carry no tag and are
//! skipped by [`Journal::records`].

use super::{actor_of, caller_of, ms, version_of};
use crate::core::{self, Decision, FenceCheck, KeyState, ReadCheck, Refusal, Verdict};
use flynnos_items::Actor;
use flynnos_items::model::View;
use flynnos_items::plan::{fmt_id_kind, parse_id};
use flynnos_items::rec::{
    WriteRec, check_live, first_missing_unlink, link_ids_moved, link_numbers,
};
use flynnos_items::store::{CommitErr, ItemWriter, is_engine_hold};
use mws_engine::hold::Fence;
use mws_engine::journal::{
    AtomicBatch, AtomicResult, Expect, Intent, Journal, JournalError, Mode, Outcome, Record, Seq,
};
use mws_engine::version::Version;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::Arc;

/// The tag on the journal blob of an engine atomic batch.
pub const ATOMIC_TAG: &str = "mws.atomic/1";

/// The item ledger as the engine's journal.
pub struct DiscJournal<S: disc::Store>
where
    S::Error: std::fmt::Debug,
{
    store: Arc<ItemWriter<S>>,
    /// The CLU rules, judged under the lock; their fingerprint goes into
    /// each commit's stamp.
    rules: Arc<clu::RuleSet>,
}

impl<S: disc::Store> DiscJournal<S>
where
    S::Error: std::fmt::Debug,
{
    /// A journal over the kernel's writer (built by [`crate::Tron::mws_journal`]).
    #[allow(dead_code)]
    pub(crate) fn new(store: Arc<ItemWriter<S>>, rules: Arc<clu::RuleSet>) -> Self {
        Self { store, rules }
    }

    fn id(&self, target: &str) -> Option<u64> {
        parse_id(&**self.store.schema(), target).ok()
    }

    /// The refusal for `expect`, if the live state breaks it: the facts are
    /// gathered here, under the store lock, and [`core::decide`] judges them
    /// (fences first, then versions, then loops).
    fn compare(
        &self,
        view: &View,
        expect: &Expect,
        recs: &[WriteRec],
        steps: &[clu::Step],
        name_of: &dyn Fn(u64) -> String,
    ) -> Result<(), JournalError> {
        let now = ms(expect.now_ms);
        let me = actor_of(&expect.principal);
        let mut fences = Vec::with_capacity(expect.fences.len());
        let mut holders: Vec<Option<String>> = Vec::with_capacity(expect.fences.len());
        for f in &expect.fences {
            // A target the batch only tightens is listed so its version is
            // minted, but a hold never blocks it (mws-engine 0.1.0). The
            // item domain tightens nothing today (`only_tightens` is false).
            if f.tightens {
                fences.push(FenceCheck::Free);
                holders.push(None);
                continue;
            }
            let Some(id) = self.id(&f.target) else {
                // not an item: nothing can hold it
                fences.push(FenceCheck::Free);
                holders.push(None);
                continue;
            };
            match view.live_claim(id, now) {
                None if f.presented.is_some() => {
                    fences.push(FenceCheck::Lapsed);
                    holders.push(None);
                }
                None => {
                    fences.push(FenceCheck::Free);
                    holders.push(None);
                }
                Some(c) => {
                    let current = c.items.get(&id).map(|g| Fence(u64::from(*g)));
                    // An interim claim is guarded by its token, which the
                    // engine never sees: no principal and fence open it.
                    let mine = is_engine_hold(c) && c.holder == me && f.presented == current;
                    fences.push(if mine {
                        FenceCheck::Mine
                    } else {
                        FenceCheck::Other
                    });
                    holders.push(Some(c.holder.agent.clone()));
                }
            }
        }
        let mut reads = Vec::with_capacity(expect.versions.len());
        let mut currents = Vec::with_capacity(expect.versions.len());
        for (target, read) in &expect.versions {
            let item = self
                .id(target)
                .and_then(|id| view.items.get(&id))
                .filter(|i| !i.voided);
            let current = item.map(|i| version_of(i.version));
            // a token this store never minted cannot match any version
            let expected = read
                .0
                .strip_prefix("v:")
                .and_then(|n| n.parse::<u32>().ok());
            reads.push(ReadCheck {
                expected: expected.unwrap_or(u32::MAX),
                current: match (item, expected) {
                    (Some(i), Some(_)) => Some(i.version),
                    (Some(_), None) => Some(0),
                    (None, _) => None,
                },
                merge_safe_only: false,
            });
            currents.push((current, item.map(|i| i.updated.agent.clone())));
        }
        // What the reads cannot show: the planner walks parent and acyclic-link
        // edges of items it never records as reads, so a writer that closed a
        // loop since the plan leaves every read version unchanged. Check the
        // records themselves against the live edges, here under the lock.
        // What has gone since the plan, judged after fences and versions and
        // before loops and limits: a link's far end voided (a new link to a
        // hidden item would be dangling from the start), or a link an unlink
        // names already removed by another writer. Either is a conflict:
        // `Conflict` has no reason field, so the target says what happened
        // and there is no current version to echo.
        let schema = &**self.store.schema();
        let gone = recs
            .iter()
            .find_map(|r| match r {
                WriteRec::Link { to, extra, .. }
                    if extra.to_ext.is_none() && view.items.get(to).is_some_and(|i| i.voided) =>
                {
                    Some(format!("{} (voided)", name_of(*to)))
                }
                _ => None,
            })
            .or_else(|| {
                first_missing_unlink(view, &schema.link_table(), recs).map(|i| match &recs[i] {
                    WriteRec::Unlink {
                        id,
                        ty,
                        lk: Some(l),
                        ..
                    } => format!(
                        "{} ({ty} link {} already removed)",
                        name_of(*id),
                        flynnos_items::ids::display(*l)
                    ),
                    WriteRec::Unlink { id, ty, to, .. } => format!(
                        "{} ({ty} link to {} already removed)",
                        name_of(*id),
                        name_of(*to)
                    ),
                    r => format!("{} (link already removed)", name_of(r.stream())),
                })
            });
        // The batch checks of `flynnos-links` (loops, and the before/after
        // cardinality of each link type) run here, over the live state under
        // the lock, not only at plan time: a concurrent writer can fill a
        // limit or close a loop without changing any version this plan read.
        let live = check_live(schema, view, recs);
        // `check_live` reports only new violations, so each limit is a rule
        // that holds before the batch and fails after it. Note the inverted
        // wording: `Verdict` fields say whether the rule is *violated*, so
        // "holds before, fails after" is `before: false, after: true`.
        let mut verdicts: Vec<Verdict> = live
            .limits
            .iter()
            .map(|_| Verdict {
                before: false,
                after: true,
            })
            .collect();
        // CLU's rules on the same live state, after the link limits. The
        // engine's caller is an agent until owner proof reaches it (K-6).
        let who = caller_of(&expect.principal);
        let judged = crate::rules::judge(&self.rules, schema, view, recs, steps, &who, now)
            .map_err(JournalError::Invalid)?;
        verdicts.extend(judged.verdicts().into_iter().map(|v| Verdict {
            before: v.before,
            after: v.after,
        }));
        // A link record whose chosen LK-n another writer has taken since
        // prepare (perhaps by making this very link): nothing is written and
        // the engine prepares again, as for a taken create id.
        let moved = link_ids_moved(view, &schema.link_table(), recs);
        let b = core::Batch {
            key: KeyState::Fresh,
            fences: &fences,
            reads: &reads,
            cycle: live.cycle.is_some(),
            verdicts: &verdicts,
            rights: false,
        };
        match core::decide(&b) {
            Decision::Commit
            | Decision::Replay
            | Decision::Refuse(Refusal::Cycle)
            | Decision::Refuse(Refusal::Rule(_))
                if gone.is_some() =>
            {
                Err(JournalError::Conflict {
                    target: gone.expect("checked"),
                    current: None,
                    changed_by: None,
                })
            }
            Decision::Commit
            | Decision::Replay
            | Decision::Refuse(Refusal::Cycle)
            | Decision::Refuse(Refusal::Rule(_))
                if moved.is_some() =>
            {
                Err(JournalError::IdTaken {
                    target: flynnos_items::ids::display(moved.expect("checked")),
                })
            }
            Decision::Commit | Decision::Replay => Ok(()),
            Decision::Refuse(Refusal::Fenced(i)) => Err(JournalError::Fenced {
                target: expect.fences[i].target.clone(),
                held_by: holders[i].clone(),
            }),
            Decision::Refuse(Refusal::Conflict(i)) => Err(JournalError::Conflict {
                target: expect.versions[i].0.clone(),
                current: currents[i].0.clone(),
                changed_by: currents[i].1.clone(),
            }),
            Decision::Refuse(Refusal::Cycle) => {
                let c = live.cycle.expect("a cycle was found");
                let name = name_of(c.item);
                Err(JournalError::Refused {
                    message: format!(
                        "{name} would become its own ancestor via {}; nothing was written",
                        c.edge
                    ),
                    target: Some(name),
                    code: "cycle".into(),
                })
            }
            Decision::Refuse(Refusal::Rule(i)) if i >= live.limits.len() => {
                let gate = clu::Gate::for_batch(who.role(), false);
                let f = crate::rules::refusal(&judged, gate);
                Err(JournalError::Refused {
                    message: f.message,
                    target: judged.refusals(gate).first().map(|x| name_of(x.item)),
                    code: f.code.into(),
                })
            }
            Decision::Refuse(Refusal::Rule(i)) => {
                let l = &live.limits[i];
                Err(JournalError::Refused {
                    message: format!("{}; nothing was written", l.message),
                    target: Some(name_of(l.item)),
                    code: l.code.into(),
                })
            }
            Decision::Refuse(r) => Err(JournalError::Invalid(format!(
                "unexpected refusal {r:?} under the lock"
            ))),
        }
    }

    /// `FT-12` for each id a batch writes (kinds of new items come from the
    /// records, the rest from the ledger).
    fn names(&self, recs: &[WriteRec]) -> BTreeMap<u64, String> {
        let schema = self.store.schema();
        let mut out = BTreeMap::new();
        self.store.read(|v, _| {
            for r in recs {
                if let WriteRec::Create { id, kind, .. } = r {
                    out.insert(*id, fmt_id_kind(&**schema, kind, *id));
                }
            }
            for r in recs {
                let id = r.stream();
                if let Some(i) = v.items.get(&id) {
                    out.entry(id)
                        .or_insert_with(|| fmt_id_kind(&**schema, &i.kind, id));
                }
            }
        });
        out
    }
}

fn unavailable(why: impl Into<String>) -> JournalError {
    JournalError::Unavailable(why.into())
}

impl<S: disc::Store> Journal for DiscJournal<S>
where
    S::Error: std::fmt::Debug,
{
    fn mode(&self) -> Mode {
        Mode::Atomic
    }

    fn append_intent(&mut self, _intent: &Intent) -> Result<Seq, JournalError> {
        Err(JournalError::WrongMode)
    }

    fn append_outcome(&mut self, _outcome: &Outcome) -> Result<Seq, JournalError> {
        Err(JournalError::WrongMode)
    }

    fn commit_atomic(&mut self, batch: &AtomicBatch) -> Result<AtomicResult, JournalError> {
        // Fences are checked for `expect.principal` and the write is stamped
        // for it, so it must be the intent's principal (mws-engine 0.1.0).
        if batch.expect.principal != batch.intent.principal {
            return Err(JournalError::Invalid(
                "the fences were checked for a different principal than the intent's".into(),
            ));
        }
        let mut recs: Vec<WriteRec> = Vec::new();
        let mut steps: Vec<clu::Step> = Vec::new();
        // the reason each step gave, from the intent's steps (KR-001)
        let reasons: BTreeMap<usize, String> = batch
            .intent
            .steps
            .iter()
            .enumerate()
            .filter_map(|(i, st)| {
                st.get("args")
                    .and_then(|a| a.get("reason"))
                    .and_then(Value::as_str)
                    .map(|r| (i, crate::interim::clean_reason(r)))
            })
            .collect();
        for (i, step) in batch.effects.iter().enumerate() {
            for e in step {
                let r = serde_json::from_value::<WriteRec>(e.clone()).map_err(|e| {
                    JournalError::Invalid(format!("step {i}: not an item effect record: {e}"))
                })?;
                recs.push(r);
                steps.push(clu::Step {
                    at: format!("/steps/{i}"),
                    fields: None,
                    reason: reasons.get(&i).cloned(),
                });
            }
        }
        let names = self.names(&recs);
        let name_of = |id: u64| names.get(&id).cloned().unwrap_or_else(|| format!("?-{id}"));
        let actor: Actor = actor_of(&batch.expect.principal);
        // The link numbers the store really gives this batch's link records,
        // worked out under the writer lock (in the check, over the same view
        // the append uses). A step's receipt was written at prepare with the
        // numbers it expected; the stored copy says what was minted.
        let minted: RefCell<BTreeMap<String, (String, u32)>> = RefCell::new(BTreeMap::new());
        let blob = |no: u64, touched: &BTreeMap<u64, u32>| {
            let mut outcome = serde_json::to_value(&batch.outcome).unwrap_or(Value::Null);
            let names: BTreeMap<String, String> = minted
                .borrow()
                .iter()
                .map(|(p, (n, _))| (p.clone(), n.clone()))
                .collect();
            renumber_links(&mut outcome, &names);
            // the same entries the commit returns: the items touched, then
            // the link records minted, so a replay reads what the first
            // commit returned
            let versions: Vec<Value> = touched
                .iter()
                .map(|(id, v)| json!([name_of(*id), version_of(*v)]))
                .chain(
                    minted
                        .borrow()
                        .values()
                        .map(|(n, v)| json!([n, version_of(*v)])),
                )
                .collect();
            json!({
                "mws": ATOMIC_TAG,
                // the writer's role, so a later batch can tell a field the
                // owner set (CLU's KR-001)
                "role": caller_of(&batch.expect.principal).role().as_str(),
                // where it came from: the hand-off list needs to tell a
                // Portal person from the same role on another door
                "channel": caller_of(&batch.expect.principal).channel().as_str(),
                "seq": no,
                "intent": batch.intent,
                "outcome": outcome,
                "versions": versions,
            })
        };
        let c = self
            .store
            .commit_checked(
                &actor,
                &crate::stamp_for(
                    &caller_of(&batch.expect.principal),
                    self.rules.fingerprint(),
                ),
                ms(batch.expect.now_ms),
                &recs,
                |view| {
                    let table = self.store.schema().link_table();
                    *minted.borrow_mut() = link_numbers(view, &table, &recs)
                        .into_iter()
                        .map(|(p, (n, v))| {
                            (
                                flynnos_items::ids::display(p),
                                (flynnos_items::ids::display(n), v),
                            )
                        })
                        .collect();
                    self.compare(view, &batch.expect, &recs, &steps, &name_of)
                },
                blob,
            )
            .map_err(|e| match e {
                CommitErr::Check(e) => e,
                CommitErr::IdsMoved { chosen, .. } => JournalError::IdTaken {
                    target: name_of(chosen),
                },
                CommitErr::Failed(f) if f.unknown => JournalError::Unknown(f.message),
                CommitErr::Failed(f) if ["invalid_argument", "too_many"].contains(&f.code) => {
                    JournalError::Invalid(f.message)
                }
                CommitErr::Failed(f) => unavailable(f.message),
            })?;
        // the link records this batch made are reported under their real
        // numbers, like the items it touched
        let made = minted.into_inner();
        let mut versions: Vec<(String, Version)> = c
            .touched
            .iter()
            .map(|(id, v)| (name_of(*id), version_of(*v)))
            .collect();
        versions.extend(made.values().map(|(n, v)| (n.clone(), version_of(*v))));
        Ok(AtomicResult {
            seq: c.no,
            versions,
        })
    }

    fn unsettled(&self) -> Result<Vec<(Seq, Intent)>, JournalError> {
        Ok(Vec::new())
    }

    fn records(&self, from: Seq, limit: usize) -> Result<Vec<Record>, JournalError> {
        self.store.read(|v, _| {
            let mut out = Vec::new();
            for (no, rec) in v.journal.range(from.max(1)..) {
                if out.len() >= limit.max(1) {
                    break;
                }
                if rec.blob.str("mws").as_deref() != Some(ATOMIC_TAG) {
                    continue;
                }
                let b = rec.blob.parse();
                let part = |k: &str| {
                    b.get(k)
                        .cloned()
                        .ok_or_else(|| unavailable(format!("journal {no}: no {k}")))
                };
                let intent: Intent = serde_json::from_value(part("intent")?)
                    .map_err(|e| unavailable(format!("journal {no}: intent: {e}")))?;
                let outcome: Outcome = serde_json::from_value(part("outcome")?)
                    .map_err(|e| unavailable(format!("journal {no}: outcome: {e}")))?;
                let versions: Vec<(String, Version)> = serde_json::from_value(part("versions")?)
                    .map_err(|e| unavailable(format!("journal {no}: versions: {e}")))?;
                out.push(Record::Atomic(*no, intent, outcome, versions));
            }
            Ok(out)
        })
    }
}

/// Replaces the expected link numbers a step's receipt names with the ones
/// the store minted. Only the places the domain wrote a number are touched:
/// the `link_made` value, the `link` of `link_removed`, and a step summary's
/// trailing ` (LK-n)`; never a caller's own text (a note, a `url:`).
fn renumber_links(v: &mut Value, minted: &BTreeMap<String, String>) {
    let exact = |t: &mut String| {
        if let Some(n) = minted.get(t.as_str()) {
            *t = n.clone();
        }
    };
    match v {
        Value::Object(m) => {
            for (k, x) in m.iter_mut() {
                match (k.as_str(), x) {
                    ("link_made", Value::String(t)) => exact(t),
                    ("link_removed", Value::Object(o)) => {
                        if let Some(Value::String(t)) = o.get_mut("link") {
                            exact(t);
                        }
                    }
                    ("summary", Value::String(t)) => {
                        if let Some(at) = t.rfind(" (LK-")
                            && t.ends_with(')')
                        {
                            let mut tok = t[at + 2..t.len() - 1].to_owned();
                            exact(&mut tok);
                            t.truncate(at + 2);
                            t.push_str(&tok);
                            t.push(')');
                        }
                    }
                    (_, x) => renumber_links(x, minted),
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|x| renumber_links(x, minted)),
        _ => {}
    }
}

#[cfg(test)]
mod renumber_tests {
    use super::*;

    #[test]
    fn only_link_made_and_summaries_are_renumbered() {
        let minted = BTreeMap::from([("LK-1".to_owned(), "LK-3".to_owned())]);
        let mut v = json!({"items": [{
            "summary": "linked FT-2 blocks FT-3 (LK-1)",
            "before": {"link_made": "LK-1", "link_removed": {"link": "LK-1"},
                "fields": {"note": "see LK-1"}},
        }, {"summary": "linked FT-2 references url:https://x/LK-1 (LK-1)"}]});
        renumber_links(&mut v, &minted);
        assert_eq!(v["items"][0]["summary"], "linked FT-2 blocks FT-3 (LK-3)");
        assert_eq!(v["items"][0]["before"]["link_made"], "LK-3");
        assert_eq!(v["items"][0]["before"]["fields"]["note"], "see LK-1");
        assert_eq!(v["items"][0]["before"]["link_removed"]["link"], "LK-3");
        assert_eq!(
            v["items"][1]["summary"],
            "linked FT-2 references url:https://x/LK-1 (LK-3)"
        );
    }
}
