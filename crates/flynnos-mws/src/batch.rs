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
//! [`MAX_WRITERS`] entries are kept; when the table is full of live entries a
//! new batch is refused and no live entry is evicted.

use flynnos_items::rec::WriteRec;
use std::collections::BTreeMap;
use std::sync::Mutex;

/// An entry untouched for this long (host milliseconds) is dropped when a new
/// batch starts.
pub const IDLE_MS: u64 = 600_000;
/// Most writers with a batch in preparation.
pub const MAX_WRITERS: usize = 1024;

struct Entry {
    id: u64,
    steps: usize,
    recs: Vec<WriteRec>,
    at_ms: u64,
}

#[derive(Default)]
struct Table {
    next_id: u64,
    by_writer: BTreeMap<(String, String), Entry>,
}

/// See the module docs. Shared by [`crate::ItemsMws`] and [`crate::DiscJournal`].
///
/// Each batch start gets a fresh id. `prepare` reads the id and the earlier
/// records with [`Batches::earlier`] and reports back with [`Batches::done`]
/// under that id; if anything restarted or changed the writer's entry in
/// between, `done` drops the entry, so the commit is refused.
#[derive(Default)]
pub struct Batches {
    table: Mutex<Table>,
}

/// Why a prepare call could not take part in a batch.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum NotBatched {
    /// The call does not continue its writer's batch.
    OutOfOrder,
    /// Too many writers have a live batch.
    Full,
}

impl Batches {
    fn lock(&self) -> std::sync::MutexGuard<'_, Table> {
        self.table.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The batch id and the records of the steps before `index`. Step 0 starts
    /// a new batch: idle entries are dropped first, and when the table is still
    /// full the new batch is refused (live entries are never evicted).
    pub(crate) fn earlier(
        &self,
        key: &(String, String),
        index: usize,
        now_ms: u64,
    ) -> Result<(u64, Vec<WriteRec>), NotBatched> {
        let mut t = self.lock();
        if index == 0 {
            t.by_writer.remove(key);
            t.by_writer
                .retain(|_, e| e.at_ms.saturating_add(IDLE_MS) > now_ms);
            if t.by_writer.len() >= MAX_WRITERS {
                return Err(NotBatched::Full);
            }
            t.next_id += 1;
            let id = t.next_id;
            t.by_writer.insert(
                key.clone(),
                Entry {
                    id,
                    steps: 0,
                    recs: Vec::new(),
                    at_ms: now_ms,
                },
            );
            return Ok((id, Vec::new()));
        }
        match t.by_writer.get(key) {
            Some(e) if e.steps == index => Ok((e.id, e.recs.clone())),
            _ => Err(NotBatched::OutOfOrder),
        }
    }

    /// Step `index` of batch `id` was prepared and wrote `recs`. If the
    /// writer's entry is not that batch at that step any more, the entry is
    /// dropped and `Err` returned.
    pub(crate) fn done(
        &self,
        key: &(String, String),
        id: u64,
        index: usize,
        recs: &[WriteRec],
        now_ms: u64,
    ) -> Result<(), NotBatched> {
        let mut t = self.lock();
        match t.by_writer.get_mut(key) {
            Some(e) if e.id == id && e.steps == index => {
                e.steps = index + 1;
                e.recs.extend_from_slice(recs);
                e.at_ms = now_ms;
                Ok(())
            }
            _ => {
                t.by_writer.remove(key);
                Err(NotBatched::OutOfOrder)
            }
        }
    }

    /// Takes the writer's entry out (a commit, successful or refused, ends it).
    pub(crate) fn take(&self, key: &(String, String)) -> Option<(usize, Vec<WriteRec>)> {
        self.lock().by_writer.remove(key).map(|e| (e.steps, e.recs))
    }

    /// Writers with a batch in preparation.
    pub fn len(&self) -> usize {
        self.lock().by_writer.len()
    }

    /// Whether no writer has a batch in preparation.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(n: &str) -> (String, String) {
        (n.to_owned(), "s".to_owned())
    }
    fn rec(id: u64) -> WriteRec {
        WriteRec::Reopen { id }
    }

    #[test]
    fn a_batch_restarted_between_earlier_and_done_is_dropped() {
        let b = Batches::default();
        let w = k("w");
        // X step 0
        let (x, _) = b.earlier(&w, 0, 1).unwrap();
        b.done(&w, x, 0, &[rec(1)], 1).unwrap();
        // X step 1 reads the entry, then (while it computes) Y and Z restart
        // the writer's batch; Z's first step has the same records as X's
        let (x1, earlier) = b.earlier(&w, 1, 2).unwrap();
        assert_eq!(x1, x);
        assert_eq!(earlier, vec![rec(1)]);
        let (y, _) = b.earlier(&w, 0, 3).unwrap();
        b.done(&w, y, 0, &[rec(9)], 3).unwrap();
        let (z, _) = b.earlier(&w, 0, 4).unwrap();
        b.done(&w, z, 0, &[rec(1)], 4).unwrap();
        // X's done is refused and takes the entry with it: no commit passes
        assert!(b.done(&w, x1, 1, &[rec(2)], 5).is_err());
        assert!(b.take(&w).is_none());
    }

    #[test]
    fn a_full_table_refuses_new_batches_and_keeps_live_ones() {
        let b = Batches::default();
        for n in 0..MAX_WRITERS {
            let w = k(&format!("w{n}"));
            let (id, _) = b.earlier(&w, 0, 100).unwrap();
            b.done(&w, id, 0, &[rec(1)], 100).unwrap();
        }
        assert_eq!(b.earlier(&k("new"), 0, 101), Err(NotBatched::Full));
        assert_eq!(b.len(), MAX_WRITERS);
        // a writer already in the table may start over (its own entry goes)
        assert!(b.earlier(&k("w0"), 0, 101).is_ok());
        // idle entries make room
        assert!(b.earlier(&k("new"), 0, 100 + IDLE_MS + 1).is_ok());
        assert_eq!(b.len(), 1);
    }
}
