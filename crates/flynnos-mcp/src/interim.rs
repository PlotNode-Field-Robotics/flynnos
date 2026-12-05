//! INTERIM write machinery. Remove when the shared write engine lands.
//!
//! The shared write-safety engine (plan ids, idempotency, journal, version
//! tokens, write-result) is being split out of S.A.W. and will replace this
//! file. Until then this is the smallest thing that is safe to run:
//!
//! - plan records in memory (`pl-N`): single use, bound to the agent, expire
//!   after 10 minutes, void at restart;
//! - an idempotency index `(agent, key) -> (request hash, receipt number)`
//!   rebuilt at start from the engine records stored in the ledger.
//!
//! The ledger batch of every write carries `{"interim":1,"op","key","hash"}`
//! as its engine record. Nothing outside this file and `writes.rs` knows the
//! shapes here.

use flynnos_items::model::JournalRec;
use flynnos_items::plan::{Planned, Presented};
use flynnos_items::store::ItemStore;
use serde_json::Value;
use std::collections::BTreeMap;

pub struct PlanRec {
    pub agent: String,
    pub planned: Planned,
    /// the request as sent, for the re-plan after a conflict
    pub ops: Value,
    pub presented: Option<Presented>,
    pub expires_ms: i64,
}

pub enum KeyState {
    Fresh,
    Replay(u64),
    Reused(u64),
}

#[derive(Default)]
pub struct Interim {
    pub next_plan: u64,
    pub plans: BTreeMap<u64, PlanRec>,
    keys: BTreeMap<(String, String), (String, u64)>,
}

impl Interim {
    pub fn rebuild<S: disc::Store>(store: &ItemStore<S>) -> Self
    where
        S::Error: std::fmt::Debug,
    {
        let now = store.now_ms();
        let mut im = Interim {
            next_plan: ((now / 1000) as u64 % 1_000_000) * 100 + 1,
            ..Default::default()
        };
        store.read(|v, _| {
            for j in v.journal.values() {
                im.absorb(j);
            }
        });
        im
    }

    fn absorb(&mut self, j: &JournalRec) {
        let b = &j.blob;
        if b.get("interim").and_then(Value::as_u64) != Some(1) {
            return;
        }
        if let (Some(k), Some(h)) = (
            b.get("key").and_then(Value::as_str),
            b.get("hash").and_then(Value::as_str),
        ) {
            self.keys
                .insert((j.meta.agent.clone(), k.to_owned()), (h.to_owned(), j.no));
        }
    }

    pub fn check(&self, agent: &str, key: &str, hash: &str) -> KeyState {
        match self.keys.get(&(agent.to_owned(), key.to_owned())) {
            None => KeyState::Fresh,
            Some((h, rc)) if h == hash => KeyState::Replay(*rc),
            Some((_, rc)) => KeyState::Reused(*rc),
        }
    }

    pub fn bind(&mut self, agent: &str, key: &str, hash: &str, rc: u64) {
        self.keys
            .insert((agent.to_owned(), key.to_owned()), (hash.to_owned(), rc));
    }

    pub fn prune(&mut self, now: i64) {
        self.plans.retain(|_, p| p.expires_ms > now);
        // at most 32 live plans per agent: drop the oldest
        let mut per: BTreeMap<String, Vec<u64>> = BTreeMap::new();
        for (n, p) in &self.plans {
            per.entry(p.agent.clone()).or_default().push(*n);
        }
        for (_, ns) in per {
            if ns.len() > 32 {
                for n in &ns[..ns.len() - 32] {
                    self.plans.remove(n);
                }
            }
        }
    }
}
