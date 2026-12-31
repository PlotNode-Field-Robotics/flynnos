//! The seam to the shared write-safety engine.
//!
//! FlynnOS does not carry its own plan/apply/idempotency/journal engine. The
//! S.A.W. team is splitting the generic parts of `sawbones-mvp-host` (`plan`,
//! `journal`, `shape`) into a bench-independent crate. That crate drives any
//! domain through a small trait pair: a read side that validates a batch and
//! says what it relied on, and a commit side that writes it atomically and
//! hands the engine's own record into the same ledger batch.
//!
//! This module is that pair for items. The shapes line up with S.A.W.'s
//! `Planner::plan` (ops in, a record with a digest and the versions relied
//! on out, or every refusal with its place), `Planner::take` plus the
//! journal's intent/outcome (key, fingerprint, replay), and `shape::token`
//! (opaque version tokens that never recur). See
//! `/home/claude/research/saw-shared-crate-ask.md` for the exact mapping.
//!
//! Nothing in here knows about MCP, plan ids (`pl-N`), expiry, idempotency
//! keys or the write-result shape. Those belong to the shared engine.

use crate::model::Actor;
use crate::plan::{Planned, Presented, Refused};
use crate::store::{Committed, Failure, ItemWriter, Stamp};
use serde_json::{Value, json};

/// What a domain tells the engine about a validated batch.
#[derive(Clone, Debug)]
pub struct DomainPlan {
    /// Digest over the canonical ops, the principal and every version read.
    pub digest: String,
    /// subject -> version token it was read at (`FT-12` -> `v:3`).
    pub reads: Vec<(String, String)>,
    /// Compact, per-op "what would change" for the preview.
    pub preview: Vec<Value>,
    /// Non-blocking notes (likely duplicate with score, missing acceptance).
    pub warnings: Vec<Value>,
    /// The guarantee this domain gives: one DISC batch.
    pub guarantee: &'static str,
}

/// The read half: validate, never write.
pub trait PlanSource {
    /// Opaque, domain-defined plan payload the engine hands back to commit.
    type Plan;
    /// Validate `ops` for `principal`. A refused batch yields every problem
    /// with its location and no plan.
    fn plan(&self, principal: &Actor, ops: &Value) -> Result<(Self::Plan, DomainPlan), Refused>;
}

/// The write half: commit atomically, with the engine's record in the same
/// ledger batch, and report conflicts as data.
pub trait Committer {
    type Plan;
    fn commit(
        &self,
        principal: &Actor,
        plan: &Self::Plan,
        engine_record: Value,
    ) -> Result<Committed, Failure>;
    /// Current version token of a subject, for the engine's own re-checks.
    fn version_of(&self, subject: &str) -> Option<String>;
    /// Every engine record stored so far, oldest first, so the engine can
    /// rebuild its key index after a restart.
    fn engine_records(&self) -> Vec<(u64, Value)>;
}

/// Version token of an item as reads return it.
pub fn version_token(version: u32) -> String {
    format!("v:{version}")
}

/// The item store as a [`PlanSource`] and [`Committer`] (no claim presented).
/// It commits through the store's one writer, with the stamp its owner chose.
pub struct ItemsDomain<'a, S: disc::Store> {
    pub store: &'a ItemWriter<S>,
    pub stamp: Stamp,
    pub presented: Option<Presented>,
}

impl<S: disc::Store> PlanSource for ItemsDomain<'_, S>
where
    S::Error: std::fmt::Debug,
{
    type Plan = Planned;
    fn plan(&self, principal: &Actor, ops: &Value) -> Result<(Planned, DomainPlan), Refused> {
        let p = self.store.plan(principal, self.presented.as_ref(), ops)?;
        let reads = self.store.read(|v, _| {
            p.reads
                .iter()
                .map(|(id, ver)| {
                    (
                        crate::plan::fmt_id(&**self.store.schema(), v, *id),
                        version_token(*ver),
                    )
                })
                .collect()
        });
        let d = DomainPlan {
            digest: p.digest.clone(),
            reads,
            preview: p.preview.clone(),
            warnings: p.warnings.iter().map(|w| w.to_json()).collect(),
            guarantee: "all_or_nothing",
        };
        Ok((p, d))
    }
}

impl<S: disc::Store> Committer for ItemsDomain<'_, S>
where
    S::Error: std::fmt::Debug,
{
    type Plan = Planned;
    fn commit(
        &self,
        principal: &Actor,
        plan: &Planned,
        engine_record: Value,
    ) -> Result<Committed, Failure> {
        self.store.commit(
            principal,
            &self.stamp,
            self.presented.as_ref(),
            plan,
            engine_record,
        )
    }
    fn version_of(&self, subject: &str) -> Option<String> {
        let id = crate::plan::parse_id(&**self.store.schema(), subject).ok()?;
        self.store
            .read(|v, _| v.items.get(&id).map(|i| version_token(i.version)))
    }
    fn engine_records(&self) -> Vec<(u64, Value)> {
        self.store.read(|v, _| v.journal.values().map(|j| (j.no, json!({"blob": j.blob.parse(), "meta": {"agent": j.meta.agent, "session": j.meta.session, "t": j.meta.t}}))).collect())
    }
}
