//! What was told of facts that stand (FT-1393): failed units, updates
//! waiting. A fact counts as told only once its event is in the spool.
//!
//! The collector asks for a [`Receipt`] when it makes the event. The receipt
//! goes with the event, and the agent calls [`Receipt::kept`] once the spool
//! has it on disk. A receipt that is dropped any other way (queue full, over
//! budget, stop, crash) means nothing was told, and the collector says it
//! again. A crash in between can make a fact told twice, never not at all.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

use crate::util::write_atomic;

/// Largest memory file read back.
const MAX_MEMORY: u64 = 256 * 1024;

type Done = Box<dyn FnOnce(bool) + Send>;

struct Slot(Mutex<Option<Done>>);

impl Slot {
    fn settle(&self, kept: bool) {
        let done = self.0.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(done) = done {
            done(kept);
        }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.settle(false);
    }
}

/// Goes with one event until the event is in the spool, or lost.
#[derive(Clone)]
pub struct Receipt(Arc<Slot>);

impl Receipt {
    fn new(done: impl FnOnce(bool) + Send + 'static) -> Receipt {
        Receipt(Arc::new(Slot(Mutex::new(Some(Box::new(done))))))
    }

    /// The event is in the spool, on disk.
    pub fn kept(self) {
        self.0.settle(true);
    }
}

impl std::fmt::Debug for Receipt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Receipt")
    }
}

impl PartialEq for Receipt {
    fn eq(&self, other: &Receipt) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// One told fact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fact {
    /// What was said.
    pub what: String,
    /// When.
    pub at_ms: i64,
}

#[derive(Debug, Default)]
struct Inner {
    /// In the spool: this is what the file holds.
    kept: BTreeMap<String, Fact>,
    /// Said and on its way to the spool: not said again meanwhile.
    pending: BTreeMap<String, Fact>,
    written: BTreeMap<String, Fact>,
    path: Option<PathBuf>,
}

impl Inner {
    fn save(&mut self) {
        let Some(path) = &self.path else { return };
        if self.kept != self.written
            && let Ok(text) = serde_json::to_vec(&self.kept)
            && write_atomic(path, &text, 0o600).is_ok()
        {
            self.written.clone_from(&self.kept);
        }
    }
}

/// What has been told, by key.
#[derive(Debug, Clone, Default)]
pub struct Ledger(Arc<Mutex<Inner>>);

fn lock(inner: &Mutex<Inner>) -> MutexGuard<'_, Inner> {
    inner.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Ledger {
    /// Keep it in `path`. A file that is gone or damaged means nothing was
    /// told.
    pub fn open(path: PathBuf) -> Ledger {
        let mut text = Vec::new();
        let kept: BTreeMap<String, Fact> = if std::fs::File::open(&path)
            .is_ok_and(|f| f.take(MAX_MEMORY).read_to_end(&mut text).is_ok())
        {
            serde_json::from_slice(&text).unwrap_or_default()
        } else {
            BTreeMap::new()
        };
        Ledger(Arc::new(Mutex::new(Inner {
            written: kept.clone(),
            kept,
            pending: BTreeMap::new(),
            path: Some(path),
        })))
    }

    /// The last telling of `key`, on its way or kept.
    pub fn known(&self, key: &str) -> Option<Fact> {
        let i = lock(&self.0);
        i.pending.get(key).or_else(|| i.kept.get(key)).cloned()
    }

    /// The last telling of `key` that reached the spool.
    pub fn kept(&self, key: &str) -> Option<Fact> {
        lock(&self.0).kept.get(key).cloned()
    }

    /// `fact` is being said of `key`: the receipt for its event.
    pub fn tell(&self, key: &str, fact: Fact) -> Receipt {
        lock(&self.0).pending.insert(key.to_string(), fact.clone());
        let inner = Arc::clone(&self.0);
        let key = key.to_string();
        Receipt::new(move |kept| {
            let mut i = lock(&inner);
            // forgotten or said anew since: this one no longer counts
            if i.pending.get(&key) != Some(&fact) {
                return;
            }
            i.pending.remove(&key);
            if kept {
                i.kept.insert(key, fact);
                i.save();
            }
        })
    }

    /// Forget every key `keep` refuses, and write what changed.
    pub fn retain(&self, keep: impl Fn(&str) -> bool) {
        let mut i = lock(&self.0);
        i.kept.retain(|k, _| keep(k));
        i.pending.retain(|k, _| keep(k));
        i.save();
    }

    /// Forget `key`.
    pub fn forget(&self, key: &str) {
        self.retain(|k| k != key);
    }
}
