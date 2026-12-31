//! The `Store` trait: where canonical record bytes live.
//!
//! Byte level on purpose: a store keeps and returns the canonical bytes of a
//! record and knows nothing about hashes or rules. DISC holds the rules
//! (`append`, `replay`); a store holds the bytes. `persist` and `load` join the
//! two. The segment-file and SQLite stores live outside the kernel.
//!
//! TODO: the full trait will also have `head`, `seal_by_idem` and a blob
//! lookup (`Store::blob`, for approval envelopes).

use crate::digest::Digest;
use crate::header::{FormatError, Record};
use crate::state::{State, VerifyError, replay_cows, replay_owned};
use alloc::borrow::Cow;
use alloc::sync::Arc;
use alloc::vec::Vec;

/// Reads stored records back while the store is being written to, so a state
/// need not keep their payloads in memory (FT-1913). Shared by many readers.
/// Nothing it returns is trusted: [`State::payload`] checks every byte.
pub trait PayloadSource: Send + Sync {
    /// The canonical bytes of record `seq`, or `None` if they cannot be read.
    fn record_bytes(&self, seq: u64) -> Option<Vec<u8>>;

    /// Records `0..durable_len()` are synced to stable storage.
    fn durable_len(&self) -> u64;
}

/// A byte store for the ledger's records, in `seq` order.
pub trait Store {
    type Error;

    /// Number of records stored; the next `seq`.
    fn len(&self) -> Result<u64, Self::Error>;

    /// The canonical bytes of record `seq`, or `None` past the end.
    fn read(&self, seq: u64) -> Result<Option<Vec<u8>>, Self::Error>;

    /// Write the canonical bytes of one whole batch (records then seal), all
    /// or nothing as far as readers go: a torn write is never half-kept.
    ///
    /// `Err` normally means the store holds what it held before. A store that
    /// syncs inside `append_batch` can also fail *after* the bytes are written:
    /// then `Err` means "written, not known durable", and under a batching
    /// policy the failed sync can also have lost earlier batches that returned
    /// `Ok`. After any `Err` from a store, reopen it, read `len`, and reconcile
    /// with [`persist_new`], which writes only what is missing and refuses a
    /// store whose content has diverged.
    ///
    /// Caveat: after a failed fsync on Linux, a reopen and `len` can read stale
    /// page cache that is not on disk, so this reconcile step can trust bytes
    /// that are not durable. The only truly safe recovery is to rewrite the
    /// ledger to a new file, or to treat the store as failed.
    fn append_batch(&mut self, batch: &[Vec<u8>]) -> Result<(), Self::Error>;

    /// Make everything written so far durable.
    fn sync(&mut self) -> Result<(), Self::Error>;

    /// A reader of this store's records, if it has one. Without it every
    /// payload stays in memory.
    fn payload_source(&self) -> Option<Arc<dyn PayloadSource>> {
        None
    }

    fn is_empty(&self) -> Result<bool, Self::Error> {
        Ok(self.len()? == 0)
    }
}

/// Why `persist` or `load` failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreFault<E> {
    /// The store itself failed.
    Store(E),
    /// Stored bytes (or records to store) are not canonical.
    Format(FormatError),
    /// The stored history does not verify.
    Verify(VerifyError),
    /// The store does not hold exactly the records of `before`.
    OutOfStep,
    /// The store has as many records as the state expects, but its newest
    /// record is not the state's: the two histories forked.
    Diverged,
}

/// Is the store's newest record (`seq` `n - 1`) the state's? Records commit to
/// their predecessors by `prev`, so equal bytes at `n - 1` mean an equal prefix.
fn same_prefix<S: Store>(store: &S, state: &State, n: usize) -> Result<(), StoreFault<S::Error>> {
    if n == 0 {
        return Ok(());
    }
    let ours = state.records()[n - 1]
        .encode()
        .map_err(StoreFault::Format)?;
    match store.read(n as u64 - 1).map_err(StoreFault::Store)? {
        Some(theirs) if theirs == ours => Ok(()),
        Some(_) => Err(StoreFault::Diverged),
        None => Err(StoreFault::OutOfStep),
    }
}

fn write_tail<S: Store>(
    store: &mut S,
    state: &State,
    n: usize,
    sync: bool,
) -> Result<(), StoreFault<S::Error>> {
    if n < state.records().len() {
        let mut batch = Vec::with_capacity(state.records().len() - n);
        for r in &state.records()[n..] {
            batch.push(r.encode().map_err(StoreFault::Format)?);
        }
        store.append_batch(&batch).map_err(StoreFault::Store)?;
    }
    if sync {
        store.sync().map_err(StoreFault::Store)?;
    }
    Ok(())
}

/// Write the batch that turned `before` into `after`, then sync.
///
/// Refuses (`OutOfStep`, `Diverged`) a store that does not hold exactly
/// `before`: same length, and the same newest record.
pub fn persist<S: Store>(
    store: &mut S,
    before: &State,
    after: &State,
) -> Result<(), StoreFault<S::Error>> {
    let n = before.records().len();
    let have = store.len().map_err(StoreFault::Store)?;
    if have != n as u64 || after.records().len() < n {
        return Err(StoreFault::OutOfStep);
    }
    same_prefix(store, after, n)?;
    write_tail(store, after, n, true)
}

/// Write whatever `state` holds beyond what `store` already has, then sync.
///
/// For a writer that appends in place (`append_in_place`) and so has no
/// "before" state: the store must hold a whole number of batches that are a
/// prefix of `state` (`OutOfStep` if it is longer or stops inside a batch,
/// `Diverged` if its newest record is not the state's). `sync` is called even
/// when there is nothing new to write, so a retry after a failed sync is
/// confirmed. Durability contract: `Ok` means everything in `state` is in the
/// store and the store reported its sync done.
pub fn persist_new<S: Store>(store: &mut S, state: &State) -> Result<(), StoreFault<S::Error>> {
    persist_new_with(store, state, true)
}

/// Like [`persist_new`] but never calls `Store::sync`: durability is left to
/// the store's own policy (`FileStore` with `SyncPolicy::Batched` or `Manual`)
/// and to the caller's explicit `Store::sync`. `Ok` means only that the store
/// accepted the batches; they may be lost to a power cut until synced. If the
/// store reports an error, reopen it and call this again to reconcile.
pub fn persist_new_deferred<S: Store>(
    store: &mut S,
    state: &State,
) -> Result<(), StoreFault<S::Error>> {
    persist_new_with(store, state, false)
}

fn persist_new_with<S: Store>(
    store: &mut S,
    state: &State,
    sync: bool,
) -> Result<(), StoreFault<S::Error>> {
    let have = store.len().map_err(StoreFault::Store)?;
    let n = usize::try_from(have).map_err(|_| StoreFault::OutOfStep)?;
    if n > state.records().len() {
        return Err(StoreFault::OutOfStep);
    }
    if n > 0 && state.records()[n - 1].header.kind != crate::seal::SEAL_KIND {
        return Err(StoreFault::OutOfStep);
    }
    same_prefix(store, state, n)?;
    write_tail(store, state, n, sync)
}

/// Read every record back and replay it into a state.
pub fn load<S: Store, D: Digest>(store: &S, d: &D) -> Result<State, StoreFault<S::Error>> {
    let n = store.len().map_err(StoreFault::Store)?;
    let mut records = Vec::with_capacity(usize::try_from(n).unwrap_or(0).min(1 << 20));
    for seq in 0..n {
        records.push(read_record(store, seq)?);
    }
    replay_owned(records, d).map_err(StoreFault::Verify)
}

fn read_record<S: Store>(store: &S, seq: u64) -> Result<Record, StoreFault<S::Error>> {
    let bytes = store.read(seq).map_err(StoreFault::Store)?;
    let bytes = bytes.ok_or(StoreFault::OutOfStep)?;
    let (r, used) = Record::decode(&bytes).map_err(StoreFault::Format)?;
    if used != bytes.len() {
        return Err(StoreFault::Format(FormatError::Short));
    }
    Ok(r)
}

/// [`load`] for a store with a [`PayloadSource`]: each record is read, checked
/// and its payload released before the next, so the payloads are never in
/// memory together. Without a source it is `load`.
pub fn load_released<S: Store, D: Digest>(store: &S, d: &D) -> Result<State, StoreFault<S::Error>> {
    let Some(source) = store.payload_source() else {
        return load(store, d);
    };
    let n = store.len().map_err(StoreFault::Store)?;
    let mut bad = None;
    let records = (0..n).map_while(|seq| match read_record(store, seq) {
        Ok(r) => Some(Cow::Owned(r)),
        Err(e) => {
            bad = Some(e);
            None
        }
    });
    let room = usize::try_from(n).unwrap_or(0).min(1 << 20);
    let state = replay_cows(records, room, d, Some(source));
    match bad {
        Some(e) => Err(e),
        None => state.map_err(StoreFault::Verify),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::append::append;
    use crate::state::encode_all;
    use crate::testutil::{Sha, ctx, draft};

    /// An in-memory byte store that can be told to fail.
    #[derive(Default)]
    struct Mem {
        recs: Vec<Vec<u8>>,
        fail_append: bool,
        fail_sync: bool,
        syncs: u32,
    }

    impl Store for Mem {
        type Error = &'static str;
        fn len(&self) -> Result<u64, &'static str> {
            Ok(self.recs.len() as u64)
        }
        fn read(&self, seq: u64) -> Result<Option<Vec<u8>>, &'static str> {
            Ok(usize::try_from(seq)
                .ok()
                .and_then(|i| self.recs.get(i))
                .cloned())
        }
        fn append_batch(&mut self, batch: &[Vec<u8>]) -> Result<(), &'static str> {
            if self.fail_append {
                return Err("disk full");
            }
            // Like the shipped file store: an empty batch is an error.
            if batch.is_empty() {
                return Err("empty batch");
            }
            self.recs.extend_from_slice(batch);
            Ok(())
        }
        fn sync(&mut self) -> Result<(), &'static str> {
            if self.fail_sync {
                return Err("sync failed");
            }
            self.syncs += 1;
            Ok(())
        }
    }

    fn two_batches() -> (State, State, State) {
        let s0 = State::new();
        let s1 = append(&s0, &[draft(1, 7, 1, 1, b"hello")], &ctx(10), &Sha).unwrap();
        let s2 = append(
            &s1,
            &[draft(1, 7, 2, 1, b"again"), draft(2, 8, 1, 1, b"x")],
            &ctx(20),
            &Sha,
        )
        .unwrap();
        (s0, s1, s2)
    }

    #[test]
    fn persist_then_load_gives_the_same_state_and_bytes() {
        let (s0, s1, s2) = two_batches();
        let mut m = Mem::default();
        assert_eq!(m.is_empty(), Ok(true));
        persist(&mut m, &s0, &s1).unwrap();
        assert_eq!(m.len(), Ok(2));
        assert_eq!(m.is_empty(), Ok(false));
        persist(&mut m, &s1, &s2).unwrap();
        assert_eq!(m.len(), Ok(5));
        assert_eq!(m.syncs, 2);
        assert_eq!(m.read(5), Ok(None));
        let flat: Vec<u8> = m.recs.concat();
        assert_eq!(flat, encode_all(s2.records()).unwrap());
        let back = load(&m, &Sha).unwrap();
        assert_eq!(back, s2);
        assert_eq!(back.head(), s2.head());
    }

    #[test]
    fn persisting_nothing_new_only_syncs() {
        let (_, s1, _) = two_batches();
        let mut m = Mem::default();
        persist(&mut m, &State::new(), &s1).unwrap();
        // `before` and `after` are the same: no empty batch is written, but
        // the store is still synced.
        persist(&mut m, &s1, &s1).unwrap();
        assert_eq!(m.len(), Ok(2));
        assert_eq!(m.syncs, 2);
        // The same for a writer with no "before" state.
        persist_new(&mut m, &s1).unwrap();
        assert_eq!(m.len(), Ok(2));
        assert_eq!(m.syncs, 3);
    }

    #[test]
    fn persist_refuses_a_store_out_of_step() {
        let (s0, s1, s2) = two_batches();
        let mut m = Mem::default();
        // the store is empty but `before` holds two records
        assert_eq!(persist(&mut m, &s1, &s2), Err(StoreFault::OutOfStep));
        persist(&mut m, &s0, &s1).unwrap();
        // writing batch 1 twice
        assert_eq!(persist(&mut m, &s0, &s1), Err(StoreFault::OutOfStep));
        // `after` shorter than `before`
        assert_eq!(persist(&mut m, &s1, &s0), Err(StoreFault::OutOfStep));
        assert_eq!(m.len(), Ok(2));
        assert_eq!(m.syncs, 1);
    }

    #[test]
    fn a_failed_write_leaves_the_store_unchanged_and_is_not_synced() {
        let (s0, s1, _) = two_batches();
        let mut m = Mem {
            fail_append: true,
            ..Mem::default()
        };
        assert_eq!(
            persist(&mut m, &s0, &s1),
            Err(StoreFault::Store("disk full"))
        );
        assert_eq!(m.len(), Ok(0));
        assert_eq!(m.syncs, 0);
    }

    #[test]
    fn load_refuses_a_torn_or_tampered_store() {
        let (s0, _, s2) = two_batches();
        let mut m = Mem::default();
        persist(&mut m, &s0, &s2).unwrap();
        assert!(load(&m, &Sha).is_ok());
        // a half batch (seal missing)
        let mut torn = Mem {
            recs: m.recs[..4].to_vec(),
            ..Mem::default()
        };
        let e = load(&torn, &Sha).unwrap_err();
        assert!(
            matches!(e, StoreFault::Verify(v) if v.kind == crate::state::VerifyKind::Incomplete)
        );
        // a record cut short
        torn = Mem {
            recs: m.recs.clone(),
            ..Mem::default()
        };
        torn.recs[1].pop();
        assert_eq!(
            load(&torn, &Sha),
            Err(StoreFault::Format(FormatError::Short))
        );
        // a record with bytes after it
        torn = Mem {
            recs: m.recs.clone(),
            ..Mem::default()
        };
        torn.recs[1].push(0);
        assert_eq!(
            load(&torn, &Sha),
            Err(StoreFault::Format(FormatError::Short))
        );
        // a flipped payload byte
        torn = Mem {
            recs: m.recs.clone(),
            ..Mem::default()
        };
        let last = torn.recs[0].len() - 1;
        torn.recs[0][last] ^= 1;
        let e = load(&torn, &Sha).unwrap_err();
        assert!(matches!(e, StoreFault::Verify(v) if v.kind == crate::state::VerifyKind::Phash));
        // an empty store loads as the empty ledger
        assert_eq!(load(&Mem::default(), &Sha), Ok(State::new()));
    }

    #[test]
    fn persist_new_writes_only_the_missing_tail() {
        let (_, s1, s2) = two_batches();
        let mut m = Mem::default();
        persist_new(&mut m, &s1).unwrap();
        assert_eq!((m.len(), m.syncs), (Ok(2), 1));
        // nothing new: no write, but it still syncs (a retry after a failed sync)
        persist_new(&mut m, &s1).unwrap();
        assert_eq!((m.len(), m.syncs), (Ok(2), 2));
        persist_new(&mut m, &s2).unwrap();
        assert_eq!((m.len(), m.syncs), (Ok(5), 3));
        assert_eq!(load(&m, &Sha).unwrap(), s2);
        // the deferred form writes but never syncs
        let mut d = Mem::default();
        persist_new_deferred(&mut d, &s2).unwrap();
        assert_eq!((d.len(), d.syncs), (Ok(5), 0));
        // the store is ahead of the state, or stops inside a batch
        assert_eq!(persist_new(&mut m, &s1), Err(StoreFault::OutOfStep));
        let mut mid = Mem {
            recs: m.recs[..3].to_vec(),
            ..Mem::default()
        };
        assert_eq!(persist_new(&mut mid, &s2), Err(StoreFault::OutOfStep));
        // a failed write changes nothing
        let mut f = Mem {
            fail_append: true,
            ..Mem::default()
        };
        assert_eq!(
            persist_new(&mut f, &s1),
            Err(StoreFault::Store("disk full"))
        );
        assert_eq!(f.len(), Ok(0));
    }

    #[test]
    fn a_failed_sync_is_an_error_even_with_nothing_new_to_write() {
        let (_, s1, _) = two_batches();
        let mut m = Mem::default();
        persist_new(&mut m, &s1).unwrap();
        m.fail_sync = true;
        assert_eq!(
            persist_new(&mut m, &s1),
            Err(StoreFault::Store("sync failed"))
        );
        assert_eq!(persist_new_deferred(&mut m, &s1), Ok(()));
        m.fail_sync = false;
        assert_eq!(persist_new(&mut m, &s1), Ok(()));
    }

    /// A different history with the same length, and a longer one.
    fn fork() -> (State, State) {
        let s0 = State::new();
        let a = append(&s0, &[draft(1, 7, 1, 1, b"hello")], &ctx(10), &Sha).unwrap();
        let b = append(&s0, &[draft(1, 7, 1, 1, b"HELLO")], &ctx(10), &Sha).unwrap();
        (a, b)
    }

    #[test]
    fn a_forked_store_of_the_same_length_is_refused() {
        let (a, b) = fork();
        let mut m = Mem::default();
        persist_new(&mut m, &a).unwrap();
        // b has the same length but other content; extend b by a batch
        let b2 = append(&b, &[draft(1, 7, 2, 1, b"more")], &ctx(20), &Sha).unwrap();
        assert_eq!(persist_new(&mut m, &b2), Err(StoreFault::Diverged));
        assert_eq!(persist_new(&mut m, &b), Err(StoreFault::Diverged));
        assert_eq!(persist_new_deferred(&mut m, &b2), Err(StoreFault::Diverged));
        assert_eq!(persist(&mut m, &b, &b2), Err(StoreFault::Diverged));
        assert_eq!(m.len(), Ok(2));
        assert_eq!(load(&m, &Sha).unwrap(), a);
    }

    #[test]
    fn a_store_that_forked_and_grew_is_refused_too() {
        let (a, b) = fork();
        let a2 = append(&a, &[draft(1, 7, 2, 1, b"x")], &ctx(20), &Sha).unwrap();
        let mut m = Mem::default();
        persist_new(&mut m, &a2).unwrap();
        // the state is the shorter fork: the store is longer
        assert_eq!(persist_new(&mut m, &b), Err(StoreFault::OutOfStep));
        // the state is a longer fork of a prefix the store has
        let b3 = append(&b, &[draft(1, 7, 2, 1, b"x")], &ctx(20), &Sha).unwrap();
        let b4 = append(&b3, &[draft(1, 7, 3, 1, b"y")], &ctx(30), &Sha).unwrap();
        assert_eq!(persist_new(&mut m, &b4), Err(StoreFault::Diverged));
        assert_eq!(m.len(), Ok(4));
        // the true history still extends fine
        let a3 = append(&a2, &[draft(1, 7, 3, 1, b"y")], &ctx(30), &Sha).unwrap();
        persist_new(&mut m, &a3).unwrap();
        assert_eq!(load(&m, &Sha).unwrap(), a3);
    }
}
