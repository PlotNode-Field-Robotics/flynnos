//! The records of the batch each writer is preparing.
//!
//! `Domain::prepare` is called once per step and sees only one step, so the
//! domain keeps the records of the steps before it (per agent and session) to
//! fold them over the live state. The journal shares this table and, at
//! commit, requires the effects it is handed to be exactly those records: a
//! second batch from the same writer prepared in between, or steps prepared
//! out of order, shows up as a mismatch and the commit is refused. An entry
//! is dropped when its batch commits or is refused, when its writer starts a
//! new batch, and when it has been idle for [`IDLE_MS`]; at most
//! [`MAX_WRITERS`] entries are kept.

use flynnos_items::rec::WriteRec;
use std::collections::BTreeMap;
use std::sync::Mutex;

/// An entry untouched for this long (host milliseconds) is dropped when a new
/// batch starts.
pub const IDLE_MS: u64 = 600_000;
/// Most writers with a batch in preparation.
pub const MAX_WRITERS: usize = 1024;

struct Entry {
    steps: usize,
    recs: Vec<WriteRec>,
    at_ms: u64,
}

/// See the module docs. Shared by [`crate::ItemsMws`] and [`crate::DiscJournal`].
#[derive(Default)]
pub struct Batches {
    by_writer: Mutex<BTreeMap<(String, String), Entry>>,
}

/// A prepare call that does not continue its writer's batch.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct OutOfOrder;

impl Batches {
    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<(String, String), Entry>> {
        self.by_writer.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The records of the steps before `index`. Step 0 starts a new batch.
    pub(crate) fn earlier(
        &self,
        key: &(String, String),
        index: usize,
        now_ms: u64,
    ) -> Result<Vec<WriteRec>, OutOfOrder> {
        let mut m = self.lock();
        if index == 0 {
            m.retain(|_, e| e.at_ms.saturating_add(IDLE_MS) > now_ms);
            while m.len() >= MAX_WRITERS {
                let oldest = m
                    .iter()
                    .min_by_key(|(_, e)| e.at_ms)
                    .map(|(k, _)| k.clone());
                match oldest {
                    Some(k) => m.remove(&k),
                    None => break,
                };
            }
            m.remove(key);
            return Ok(Vec::new());
        }
        match m.get(key) {
            Some(e) if e.steps == index => Ok(e.recs.clone()),
            _ => Err(OutOfOrder),
        }
    }

    /// Step `index` was prepared and wrote `recs`.
    pub(crate) fn done(
        &self,
        key: &(String, String),
        index: usize,
        recs: &[WriteRec],
        now_ms: u64,
    ) {
        let mut m = self.lock();
        let e = m.entry(key.clone()).or_insert(Entry {
            steps: 0,
            recs: Vec::new(),
            at_ms: now_ms,
        });
        if index == 0 {
            e.steps = 0;
            e.recs.clear();
        }
        e.steps = index + 1;
        e.recs.extend_from_slice(recs);
        e.at_ms = now_ms;
    }

    /// Takes the writer's entry out (a commit, successful or refused, ends it).
    pub(crate) fn take(&self, key: &(String, String)) -> Option<(usize, Vec<WriteRec>)> {
        self.lock().remove(key).map(|e| (e.steps, e.recs))
    }

    /// Writers with a batch in preparation.
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    /// Whether no writer has a batch in preparation.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
