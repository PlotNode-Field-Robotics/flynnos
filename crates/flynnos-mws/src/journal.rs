//! [`Journal`] in `Atomic` mode on DISC.
//!
//! One engine commit is one DISC batch: the item events, then one journal
//! record whose blob holds the engine's intent, its receipt, the versions the
//! append minted and a format tag ([`ATOMIC_TAG`]), then the seal. The batch
//! is appended in place and only its new tail is persisted. The version and
//! fence compare runs under the store lock immediately before the append, so
//! no other writer can slip in between, and a refusal appends nothing.
//!
//! ## Outcome unknown
//!
//! If the store fails after the batch was handed to it, it is not known
//! whether the batch is durable. The store then stops writing (it is
//! poisoned) until restart, and the restart replays whatever really reached
//! the file, so a lookup of the idempotency key in [`Journal::records`]
//! after the restart settles it. `JournalError` has no variant for this, so
//! it comes back as `Unavailable` with the message prefix
//! [`OUTCOME_UNKNOWN`]; callers must not treat that one as "not written".
//! An `OutcomeUnknown` variant is asked for upstream.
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

use crate::batch::Batches;
use crate::{actor_of, ms, version_of};
use flynnos_items::model::View;
use flynnos_items::plan::{fmt_id_kind, parse_id};
use flynnos_items::rec::{WriteRec, check_acyclic};
use flynnos_items::store::{CommitErr, is_engine_hold};
use flynnos_items::{Actor, ItemStore};
use mws_engine::hold::Fence;
use mws_engine::journal::{
    AtomicBatch, AtomicResult, Expect, Intent, Journal, JournalError, Mode, Outcome, Record, Seq,
};
use mws_engine::version::Version;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;

/// The message prefix of an `Unavailable` whose outcome is not known.
pub const OUTCOME_UNKNOWN: &str = "outcome unknown:";

/// The `Conflict` target when the effects are not the batch the writer prepared
/// (another batch of the writer was prepared in between, or steps were
/// prepared out of order); the caller re-plans and commits again.
pub const PREPARED_MISMATCH: &str = "prepared batch (re-plan)";

/// The tag on the journal blob of an engine atomic batch.
pub const ATOMIC_TAG: &str = "mws.atomic/1";

/// The item ledger as the engine's journal.
pub struct DiscJournal<S: disc::Store>
where
    S::Error: std::fmt::Debug,
{
    store: Arc<ItemStore<S>>,
    batches: Arc<Batches>,
}

impl<S: disc::Store> DiscJournal<S>
where
    S::Error: std::fmt::Debug,
{
    /// A journal over `store`, checking each commit against the batches the
    /// domain prepared (`ItemsMws::batches`; `ItemsMws::journal` does this).
    pub fn new(store: Arc<ItemStore<S>>, batches: Arc<Batches>) -> Self {
        Self { store, batches }
    }

    fn id(&self, target: &str) -> Option<u64> {
        parse_id(&**self.store.schema(), target).ok()
    }

    /// The refusal for `expect`, if the live state breaks it. Fences first
    /// (who may write), then versions (what they read).
    fn compare(
        &self,
        view: &View,
        expect: &Expect,
        recs: &[WriteRec],
        name_of: &dyn Fn(u64) -> String,
    ) -> Result<(), JournalError> {
        let now = ms(expect.now_ms);
        let me = actor_of(&expect.principal);
        for f in &expect.fences {
            let Some(id) = self.id(&f.target) else {
                continue; // not an item: nothing can hold it
            };
            let refuse = |held_by: Option<String>| JournalError::Fenced {
                target: f.target.clone(),
                held_by,
            };
            match view.live_claim(id, now) {
                None if f.presented.is_some() => return Err(refuse(None)),
                None => {}
                Some(c) => {
                    let current = c.items.get(&id).map(|g| Fence(u64::from(*g)));
                    // An interim claim is guarded by its token, which the
                    // engine never sees: no principal and fence open it.
                    if !is_engine_hold(c) || c.holder != me || f.presented != current {
                        return Err(refuse(Some(c.holder.agent.clone())));
                    }
                }
            }
        }
        for (target, read) in &expect.versions {
            let item = self
                .id(target)
                .and_then(|id| view.items.get(&id))
                .filter(|i| !i.voided);
            let current = item.map(|i| version_of(i.version));
            if current.as_ref() != Some(read) {
                return Err(JournalError::Conflict {
                    target: target.clone(),
                    current,
                    changed_by: item.map(|i| i.updated.agent.clone()),
                });
            }
        }
        // What the reads cannot show: the planner walks parent and acyclic-link
        // edges of items it never records as reads, so a writer that closed a
        // loop since the plan leaves every read version unchanged. Check the
        // records themselves against the live edges, here under the lock.
        // `Conflict` has no reason field, so the target says what happened and
        // there is no current version to echo.
        // A link's far end may have been voided since the plan: a new link to
        // a hidden item would be dangling from the start.
        for r in recs {
            if let WriteRec::Link { to, extra, .. } = r
                && extra.to_ext.is_none()
                && view.items.get(to).is_some_and(|i| i.voided)
            {
                return Err(JournalError::Conflict {
                    target: format!("{} (voided)", name_of(*to)),
                    current: None,
                    changed_by: None,
                });
            }
        }
        check_acyclic(&**self.store.schema(), view, recs).map_err(|c| JournalError::Conflict {
            target: format!("{} (cycle via {})", name_of(c.item), c.edge),
            current: None,
            changed_by: None,
        })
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
        let mut recs: Vec<WriteRec> = Vec::new();
        for (i, step) in batch.effects.iter().enumerate() {
            for e in step {
                let r = serde_json::from_value::<WriteRec>(e.clone()).map_err(|e| {
                    unavailable(format!("step {i}: not an item effect record: {e}"))
                })?;
                recs.push(r);
            }
        }
        // The effects must be exactly what this writer's prepare calls
        // produced; anything else (another batch of the same writer in
        // between, steps out of order) is refused. The entry ends here.
        let key = (
            batch.expect.principal.agent.clone(),
            batch.expect.principal.session.clone(),
        );
        match self.batches.take(&key) {
            Some((steps, prepared)) if steps == batch.effects.len() && prepared == recs => {}
            _ => {
                // Nothing is wrong with the store: the batch has to be
                // prepared again, so this is a conflict, not an outage.
                // `Conflict` has no reason field (see the feedback notes), so
                // the target says it.
                return Err(JournalError::Conflict {
                    target: PREPARED_MISMATCH.to_owned(),
                    current: None,
                    changed_by: None,
                });
            }
        }
        let names = self.names(&recs);
        let name_of = |id: u64| names.get(&id).cloned().unwrap_or_else(|| format!("?-{id}"));
        let actor: Actor = actor_of(&batch.expect.principal);
        let blob = |no: u64, touched: &BTreeMap<u64, u32>| {
            let versions: Vec<Value> = touched
                .iter()
                .map(|(id, v)| json!([name_of(*id), version_of(*v)]))
                .collect();
            json!({
                "mws": ATOMIC_TAG,
                "seq": no,
                "intent": batch.intent,
                "outcome": batch.outcome,
                "versions": versions,
            })
        };
        let c = self
            .store
            .commit_checked(
                &actor,
                ms(batch.expect.now_ms),
                &recs,
                |view| self.compare(view, &batch.expect, &recs, &name_of),
                blob,
            )
            .map_err(|e| match e {
                CommitErr::Check(e) => e,
                CommitErr::IdsMoved { chosen, .. } => JournalError::Conflict {
                    target: name_of(chosen),
                    current: None,
                    changed_by: None,
                },
                CommitErr::Failed(f) if f.unknown => {
                    unavailable(format!("{OUTCOME_UNKNOWN} {}", f.message))
                }
                CommitErr::Failed(f) => unavailable(f.message),
            })?;
        Ok(AtomicResult {
            seq: c.no,
            versions: c
                .touched
                .iter()
                .map(|(id, v)| (name_of(*id), version_of(*v)))
                .collect(),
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
                let b = &rec.blob;
                if b.get("mws").and_then(Value::as_str) != Some(ATOMIC_TAG) {
                    continue;
                }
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
