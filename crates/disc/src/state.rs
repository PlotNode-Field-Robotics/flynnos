//! The ledger state, the chain head, and replay (`verify_chain`).
//!
//! `replay` folds records one by one and checks every rule `append` enforces
//! that can be seen in the records: canonical headers, gap-free `seq`, `prev`,
//! `phash`, monotone `t` and b2 only on a clamp, the stream version count, a
//! seal after every batch that covers it exactly, a canonical seal header, one
//! `t`, b2 and epoch per batch, and a sealed basis for label `owner`. What it
//! cannot see (the ceiling, the caller's `t_src`) it does not check.

use crate::digest::{Digest, payload_hash};
use crate::header::{
    FLAG_BASIS, FLAG_CLAMPED, FLAG_CREDENTIAL, FormatError, Header, LABEL_OUTSIDE, LABEL_OWNER,
    Record,
};
use crate::index::{SeqIndex, Seqs};
use crate::seal::{SEAL_KIND, SEAL_SV, Seal};
use crate::store::PayloadSource;
use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::mem::size_of;

/// The chain head: sequence number and chain hash of the newest record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Head {
    pub seq: u64,
    pub h: [u8; 32],
}

/// Per-stream bookkeeping: the version and the `seq` of every record, in order.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
struct StreamEntry {
    version: u32,
    seqs: Seqs,
}

/// What is held of one header. The rest is not stored because it is fixed:
/// `seq` is the row's place, `prev` is the chain hash of the row before (both
/// are checked before a record is taken), and few records have a basis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Row {
    t: i64,
    stream: u64,
    phash: [u8; 32],
    plen: u32,
    sver: u32,
    /// How many entries of `bases` there are up to and with this record: if
    /// the record has a basis, it is the last of them.
    bases: u32,
    epoch: u16,
    kind: u16,
    sv: u16,
    label: u8,
    flags: u8,
}

/// Where the payloads that left memory are read from. Not part of the
/// ledger's value.
#[derive(Clone, Default)]
struct Source(Option<Arc<dyn PayloadSource>>);

impl PartialEq for Source {
    fn eq(&self, _: &Source) -> bool {
        true
    }
}

impl Eq for Source {}

impl core::fmt::Debug for Source {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Source({})", self.0.is_some())
    }
}

/// Why [`State::payload`] gave no payload. It never gives a wrong one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PayloadError {
    pub seq: u64,
    pub kind: PayloadFault,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PayloadFault {
    /// There is no such record.
    Missing,
    /// The store could not give the record's bytes.
    Read,
    /// The bytes are not this record: header, length or payload hash differ.
    Mismatch,
}

impl core::fmt::Display for PayloadError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let why = match self.kind {
            PayloadFault::Missing => "is not in the ledger",
            PayloadFault::Read => "cannot be read from the store",
            PayloadFault::Mismatch => "does not match its length and hash in the store",
        };
        write!(f, "ledger record {} {why}", self.seq)
    }
}

impl core::error::Error for PayloadError {}

/// Make room for one more, growing by a sixteenth: doubling would leave as
/// much spare room as the ledger itself after the first write.
fn grow<T>(v: &mut Vec<T>) {
    if v.len() == v.capacity() {
        v.reserve_exact(v.len() / 16 + 8);
    }
}

/// The ledger as a value. Always ends on a batch seal (or is empty).
///
/// It holds each header in a compact row and gives it back as a [`Header`];
/// payloads are held only until they are released to the store. Besides the
/// rows the state keeps indexes, all maintained by `push` and undone by
/// `rollback_to`, and all a pure function of the records (so a replayed state
/// equals the state that was appended): the chain hash of every record (`seq`
/// -> hash and hash -> `seq`), the `seq` list of every kind and of every
/// stream, and the first `seq` of every sealed payload hash. Nothing is
/// rebuilt per append.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct State {
    rows: Vec<Row>,
    /// Chain hash of record `i`.
    hashes: Vec<[u8; 32]>,
    /// Every basis in record order, a run of equal ones once.
    bases: Vec<[u8; 32]>,
    /// The payloads of the newest records; the older ones are in the store.
    tail: VecDeque<Box<[u8]>>,
    head: Option<Head>,
    t_prev: Option<i64>,
    epoch: u16,
    streams: BTreeMap<u64, StreamEntry>,
    by_kind: BTreeMap<u16, Vec<u64>>,
    /// Keyed by `hashes`.
    by_hash: SeqIndex,
    /// The first non-seal record of each payload hash in a sealed batch,
    /// keyed by its `phash`.
    sealed: SeqIndex,
    source: Source,
}

impl Default for State {
    fn default() -> Self {
        State::new()
    }
}

/// Where a state stood, so a failed batch can be undone exactly.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Checkpoint {
    len: usize,
    head: Option<Head>,
    t_prev: Option<i64>,
    epoch: u16,
}

impl State {
    /// The empty ledger, writer epoch 1.
    pub fn new() -> State {
        State {
            rows: Vec::new(),
            hashes: Vec::new(),
            bases: Vec::new(),
            tail: VecDeque::new(),
            head: None,
            t_prev: None,
            epoch: 1,
            streams: BTreeMap::new(),
            by_kind: BTreeMap::new(),
            by_hash: SeqIndex::default(),
            sealed: SeqIndex::default(),
            source: Source::default(),
        }
    }

    /// Number of records (the next `seq`).
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Is the ledger empty?
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// How many of the oldest records have left their payload in the store.
    fn released(&self) -> usize {
        self.rows.len() - self.tail.len()
    }

    fn header_at(&self, i: usize, r: &Row) -> Header {
        Header {
            seq: i as u64,
            epoch: r.epoch,
            t: r.t,
            kind: r.kind,
            sv: r.sv,
            stream: r.stream,
            sver: r.sver,
            label: r.label,
            flags: r.flags,
            plen: r.plen,
            phash: r.phash,
            prev: match i {
                0 => [0u8; 32],
                _ => self.hashes[i - 1],
            },
            basis: (r.flags & FLAG_BASIS != 0).then(|| self.bases[r.bases as usize - 1]),
        }
    }

    /// The header of the record with this `seq`.
    pub fn header(&self, seq: u64) -> Option<Header> {
        let i = usize::try_from(seq).ok()?;
        self.rows.get(i).map(|r| self.header_at(i, r))
    }

    /// Every header, in `seq` order.
    pub fn headers(&self) -> impl DoubleEndedIterator<Item = Header> + ExactSizeIterator + '_ {
        self.rows
            .iter()
            .enumerate()
            .map(|(i, r)| self.header_at(i, r))
    }

    /// A copy of every record as it is held: a whole copy of the ledger, for
    /// tests and tools. A released record has an empty `payload` (`plen` still
    /// says its length, so it does not encode or replay): read it with
    /// [`State::payload`].
    pub fn to_records(&self) -> Vec<Record> {
        let released = self.released();
        self.headers()
            .enumerate()
            .map(|(i, header)| Record {
                header,
                payload: i
                    .checked_sub(released)
                    .map_or_else(Vec::new, |k| self.tail[k].to_vec()),
            })
            .collect()
    }

    /// Record `i`'s canonical bytes, for the store. A released record is
    /// refused (`PayloadLen`) rather than written short.
    pub(crate) fn encoded(&self, i: usize) -> Result<Vec<u8>, FormatError> {
        let header = self.header(i as u64).ok_or(FormatError::Short)?;
        let payload: &[u8] = i
            .checked_sub(self.released())
            .map_or(&[], |k| &self.tail[k]);
        if usize::try_from(header.plen) != Ok(payload.len()) {
            return Err(FormatError::PayloadLen);
        }
        let mut o = header.encode()?;
        o.extend_from_slice(payload);
        Ok(o)
    }

    /// The bytes of payload held in memory.
    pub fn held_payload_bytes(&self) -> u64 {
        self.tail.iter().map(|p| p.len() as u64).sum()
    }

    /// An estimate of the heap the records and their indexes take: each
    /// block at its `capacity`, rounded as a C allocator rounds it, the map
    /// nodes taken as 7 of 11 full. It reads the state and changes nothing.
    pub fn heap_bytes(&self) -> u64 {
        fn block(n: usize) -> u64 {
            if n == 0 {
                0
            } else {
                ((n + 8 + 15) & !15).max(32) as u64
            }
        }
        fn btree<T>(len: usize) -> u64 {
            len.div_ceil(7) as u64 * block(16 + 11 * size_of::<T>())
        }
        let lists = |n: usize| block(n * size_of::<u64>());
        block(self.rows.capacity() * size_of::<Row>())
            + block(self.hashes.capacity() * size_of::<[u8; 32]>())
            + block(self.bases.capacity() * size_of::<[u8; 32]>())
            + block(self.tail.capacity() * size_of::<Box<[u8]>>())
            + self.tail.iter().map(|p| block(p.len())).sum::<u64>()
            + btree::<(u64, StreamEntry)>(self.streams.len())
            + self
                .streams
                .values()
                .map(|s| lists(s.seqs.block_len()))
                .sum::<u64>()
            + btree::<(u16, Vec<u64>)>(self.by_kind.len())
            + self
                .by_kind
                .values()
                .map(|v| lists(v.capacity()))
                .sum::<u64>()
            + block(self.by_hash.table_bytes())
            + block(self.sealed.table_bytes())
    }

    /// `(seq, h)` of the newest record; `None` for the empty ledger.
    pub fn head(&self) -> Option<Head> {
        self.head
    }

    /// The payload of record `seq`: from memory, or read back from the store
    /// and checked against the header this state holds.
    pub fn payload<D: Digest>(&self, seq: u64, d: &D) -> Result<Cow<'_, [u8]>, PayloadError> {
        let fault = |kind| PayloadError { seq, kind };
        let i = usize::try_from(seq).map_err(|_| fault(PayloadFault::Missing))?;
        let header = self.header(seq).ok_or(fault(PayloadFault::Missing))?;
        if let Some(k) = i.checked_sub(self.released()) {
            return Ok(Cow::Borrowed(&self.tail[k]));
        }
        let bytes = self.source.0.as_ref().and_then(|s| s.record_bytes(seq));
        let bytes = bytes.ok_or(fault(PayloadFault::Read))?;
        match Record::decode(&bytes) {
            Ok((got, used))
                if used == bytes.len()
                    && got.header == header
                    && payload_hash(d, &got.payload) == header.phash =>
            {
                Ok(Cow::Owned(got.payload))
            }
            _ => Err(fault(PayloadFault::Mismatch)),
        }
    }

    /// Drop from memory the payloads of the records `source` has synced; they
    /// are read from it from now on. The newest record always stays (the next
    /// write compares it with the store). `source` must read the store this
    /// state is persisted to. Costs the records newly released.
    pub fn release_payloads(&mut self, source: Arc<dyn PayloadSource>) {
        let durable = usize::try_from(source.durable_len()).unwrap_or(usize::MAX);
        let upto = durable.min(self.rows.len().saturating_sub(1));
        for _ in self.released()..upto {
            self.tail.pop_front();
        }
        // a big batch, or a load without release, leaves a long ring behind
        if self.tail.capacity() > self.tail.len() * 4 + 64 {
            self.tail.shrink_to_fit();
        }
        self.source.0 = Some(source);
    }

    /// Cut the ledger back to its first `len` records, which must end a
    /// batch: for a batch the store did not take. Gives the state a replay of
    /// those records gives, without reading a payload. `false` (nothing
    /// changed) if `len` is past the end or inside a batch.
    pub fn truncate_to_batch(&mut self, len: usize) -> bool {
        let last = match len.checked_sub(1) {
            None => None,
            Some(i) => match self.header(i as u64) {
                Some(h) if h.kind == SEAL_KIND => Some((h, self.hashes[i])),
                _ => return false,
            },
        };
        // newest first, as the index needs, while the rows are still there
        for i in (len..self.rows.len()).rev() {
            self.sealed.remove_newest(i as u64, &self.rows[i].phash);
        }
        self.rollback_to(Checkpoint {
            len,
            head: last.map(|(hd, h)| Head { seq: hd.seq, h }),
            t_prev: last.map(|(hd, _)| hd.t),
            epoch: last.map_or(1, |(hd, _)| hd.epoch),
        });
        true
    }

    /// The chain hash of the record with this `seq`.
    pub fn hash_of(&self, seq: u64) -> Option<&[u8; 32]> {
        self.hashes.get(usize::try_from(seq).ok()?)
    }

    /// The header of the record whose chain hash is `h`.
    pub fn header_by_hash(&self, h: &[u8; 32]) -> Option<Header> {
        self.header(self.by_hash.get(h, |i| &self.hashes[i])?)
    }

    /// The `seq` of every record of this kind, ascending (kind 0 lists the seals).
    pub fn seqs_of_kind(&self, kind: u16) -> &[u64] {
        self.by_kind.get(&kind).map_or(&[], |v| v.as_slice())
    }

    /// The `seq` of every record of this stream, ascending.
    pub fn stream_seqs(&self, stream: u64) -> &[u64] {
        self.streams.get(&stream).map_or(&[], |e| e.seqs.as_slice())
    }

    fn sealed_seq(&self, phash: &[u8; 32]) -> Option<u64> {
        self.sealed.get(phash, |i| &self.rows[i].phash)
    }

    /// The first record, in a sealed batch, whose payload hash is `phash`.
    pub fn sealed_header(&self, phash: &[u8; 32]) -> Option<Header> {
        self.header(self.sealed_seq(phash)?)
    }

    /// The `prev` the next record must carry: zeros for seq 0.
    pub(crate) fn prev_hash(&self) -> [u8; 32] {
        match self.head {
            Some(h) => h.h,
            None => [0u8; 32],
        }
    }

    pub(crate) fn t_prev(&self) -> Option<i64> {
        self.t_prev
    }

    pub(crate) fn epoch(&self) -> u16 {
        self.epoch
    }

    /// The stream's version: the `sver` of its newest record (records are
    /// numbered from 1 within a stream; seals are not counted). 0 if none.
    pub(crate) fn stream_version(&self, stream: u64) -> u32 {
        self.streams.get(&stream).map_or(0, |e| e.version)
    }

    /// Is this payload hash that of a non-seal record in a sealed batch?
    pub(crate) fn is_sealed(&self, phash: &[u8; 32]) -> bool {
        self.sealed_seq(phash).is_some()
    }

    /// Test setup: pretend `stream` already has `v` records.
    #[cfg(test)]
    pub(crate) fn set_stream_version(&mut self, stream: u64, v: u32) {
        self.streams.entry(stream).or_default().version = v;
    }

    /// Add a validated record whose chain hash is `h`.
    pub(crate) fn push(&mut self, r: Record, h: [u8; 32]) {
        let hd = r.header;
        let seq = self.rows.len() as u64;
        // neither is stored, so a wrong one must never get this far
        assert!(
            hd.seq == seq && hd.prev == self.prev_hash(),
            "ledger record {seq} does not follow the chain"
        );
        if hd.kind != SEAL_KIND {
            let e = self.streams.entry(hd.stream).or_default();
            e.version = hd.sver;
            e.seqs.push(seq);
        }
        let kind = self.by_kind.entry(hd.kind).or_default();
        grow(kind);
        kind.push(seq);
        if let Some(b) = hd.basis
            && self.bases.last() != Some(&b)
        {
            grow(&mut self.bases);
            self.bases.push(b);
        }
        grow(&mut self.hashes);
        self.hashes.push(h);
        self.by_hash.insert(seq, |i| &self.hashes[i]);
        self.head = Some(Head { seq: hd.seq, h });
        self.t_prev = Some(hd.t);
        self.epoch = hd.epoch;
        grow(&mut self.rows);
        self.rows.push(Row {
            t: hd.t,
            stream: hd.stream,
            phash: hd.phash,
            plen: hd.plen,
            sver: hd.sver,
            bases: u32::try_from(self.bases.len()).expect("fewer bases than records"),
            epoch: hd.epoch,
            kind: hd.kind,
            sv: hd.sv,
            label: hd.label,
            flags: hd.flags,
        });
        self.tail.push_back(r.payload.into_boxed_slice());
    }

    /// A seal was pushed: the batch from index `first` is now in the ledger.
    pub(crate) fn commit(&mut self, first: usize) {
        for i in first..self.rows.len() {
            let r = &self.rows[i];
            if r.kind != SEAL_KIND && self.sealed_seq(&r.phash).is_none() {
                self.sealed.insert(i as u64, |k| &self.rows[k].phash);
            }
        }
    }

    /// Drop the spare room of the lists a load grew.
    fn compact(&mut self) {
        self.bases.shrink_to_fit();
        self.by_kind.values_mut().for_each(Vec::shrink_to_fit);
    }

    fn reserve(&mut self, n: usize) {
        // room for the writes to come, so the first one copies nothing
        self.rows.reserve_exact(n + n / 16);
        self.hashes.reserve_exact(n + n / 16);
    }

    pub(crate) fn checkpoint(&self) -> Checkpoint {
        Checkpoint {
            len: self.rows.len(),
            head: self.head,
            t_prev: self.t_prev,
            epoch: self.epoch,
        }
    }

    /// Undo every `push` since `cp` (never past a `commit`: a sealed batch is
    /// final). Costs the size of the undone batch, not of the ledger.
    pub(crate) fn rollback_to(&mut self, cp: Checkpoint) {
        while self.rows.len() > cp.len {
            // the payload first: it is there unless the record was released
            self.tail.pop_back();
            let Some(r) = self.rows.pop() else { break };
            let seq = self.rows.len() as u64;
            if let Some(h) = self.hashes.pop() {
                self.by_hash.remove_newest(seq, &h);
            }
            if let Some(v) = self.by_kind.get_mut(&r.kind) {
                v.pop();
                if v.is_empty() {
                    self.by_kind.remove(&r.kind);
                }
            }
            if r.kind != SEAL_KIND
                && let Some(e) = self.streams.get_mut(&r.stream)
            {
                if e.seqs.as_slice().last() == Some(&seq) {
                    e.seqs.pop();
                }
                e.version = r.sver - 1;
                if e.version == 0 && e.seqs.as_slice().is_empty() {
                    self.streams.remove(&r.stream);
                }
            }
        }
        self.bases
            .truncate(self.rows.last().map_or(0, |r| r.bases as usize));
        self.head = cp.head;
        self.t_prev = cp.t_prev;
        self.epoch = cp.epoch;
    }
}

/// Why a history does not verify, and at which record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VerifyError {
    pub seq: u64,
    pub kind: VerifyKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerifyKind {
    Format(FormatError),
    /// `seq` is not the record's index.
    Seq,
    /// `prev` is not the chain hash of the record before.
    Prev,
    /// `phash` does not match the payload.
    Phash,
    /// `t` went backwards.
    Time,
    /// Flag b2 set, but `t` is not the previous `t`.
    Clamp,
    /// The epoch went down.
    Epoch,
    /// `sver` is not the stream's version plus one.
    Sver,
    /// Label `owner` with a basis that is in no sealed batch.
    Basis,
    /// A seal's `first` or `count` does not match its batch.
    SealCoverage,
    /// A seal header is not label 0, stream 0, sver 0, `sv` 1, no basis, no b1.
    SealHeader,
    /// A record of a batch has another `t`, b2 or epoch than the one before it.
    BatchShape,
    /// The history ends before a batch's seal.
    Incomplete,
}

/// The per-record checks of `replay` that need no state beyond five plain
/// values, as a pure function (no `State`, no maps), so a model checker can
/// prove it (see `crates/disc/kani/disc_kani.rs`). In order: canonical header,
/// `plen` equals the payload length, `seq`, `prev`, `phash`, `t` not backwards,
/// b2 only when `t` equals the previous `t`, epoch not backwards.
///
/// `payload_hash` is the hash of the payload, `prev` the chain hash of the
/// record before (zeros for seq 0), `t_prev` and `epoch` the ledger's current
/// values. Returns the first failing check.
#[doc(hidden)]
pub fn step_checks(
    hd: &Header,
    payload_len: usize,
    payload_hash: &[u8; 32],
    seq: u64,
    prev: &[u8; 32],
    t_prev: Option<i64>,
    epoch: u16,
) -> Result<(), VerifyKind> {
    hd.check().map_err(VerifyKind::Format)?;
    if usize::try_from(hd.plen) != Ok(payload_len) {
        return Err(VerifyKind::Format(FormatError::PayloadLen));
    }
    if hd.seq != seq {
        return Err(VerifyKind::Seq);
    }
    if hd.prev != *prev {
        return Err(VerifyKind::Prev);
    }
    if hd.phash != *payload_hash {
        return Err(VerifyKind::Phash);
    }
    if matches!(t_prev, Some(p) if hd.t < p) {
        return Err(VerifyKind::Time);
    }
    if hd.flags & FLAG_CLAMPED != 0 && t_prev != Some(hd.t) {
        return Err(VerifyKind::Clamp);
    }
    if hd.epoch < epoch {
        return Err(VerifyKind::Epoch);
    }
    Ok(())
}

/// Fold `records` into a state, checking every rule. Fails at the first bad
/// record.
pub fn replay<D: Digest>(records: &[Record], d: &D) -> Result<State, VerifyError> {
    replay_cows(records.iter().map(Cow::Borrowed), records.len(), d, None)
}

/// Like [`replay`], but takes the records by value, so none is copied.
pub fn replay_owned<D: Digest>(records: Vec<Record>, d: &D) -> Result<State, VerifyError> {
    let n = records.len();
    replay_cows(records.into_iter().map(Cow::Owned), n, d, None)
}

/// `n` is how many records to expect (room is made for them). With a
/// `source`, each payload it has synced is released as soon as it was checked.
pub(crate) fn replay_cows<'a, D: Digest>(
    records: impl Iterator<Item = Cow<'a, Record>>,
    n: usize,
    d: &D,
    source: Option<Arc<dyn PayloadSource>>,
) -> Result<State, VerifyError> {
    let mut st = State::new();
    st.reserve(n);
    let mut first = 0usize;
    let mut prev_hd: Option<Header> = None;
    for (i, r) in records.enumerate() {
        let seq = i as u64;
        let fail = |kind| VerifyError { seq, kind };
        let hd = &r.header;
        let ph = payload_hash(d, &r.payload);
        step_checks(
            hd,
            r.payload.len(),
            &ph,
            seq,
            &st.prev_hash(),
            st.t_prev(),
            st.epoch(),
        )
        .map_err(fail)?;
        if i > first {
            let p = prev_hd
                .as_ref()
                .expect("i > first implies a previous record");
            if hd.t != p.t || (hd.flags ^ p.flags) & FLAG_CLAMPED != 0 || hd.epoch != p.epoch {
                return Err(fail(VerifyKind::BatchShape));
            }
        }
        let is_seal = hd.kind == SEAL_KIND;
        if is_seal {
            let plain = hd.label == LABEL_OUTSIDE
                && hd.stream == 0
                && hd.sver == 0
                && hd.sv == SEAL_SV
                && hd.basis.is_none()
                && hd.flags & FLAG_CREDENTIAL == 0;
            if !plain {
                return Err(fail(VerifyKind::SealHeader));
            }
            let s = Seal::decode(&r.payload).map_err(|e| fail(VerifyKind::Format(e)))?;
            let count = i - first;
            if s.first != first as u64 || count == 0 || usize::from(s.count) != count {
                return Err(fail(VerifyKind::SealCoverage));
            }
        } else {
            if st.stream_version(hd.stream).checked_add(1) != Some(hd.sver) {
                return Err(fail(VerifyKind::Sver));
            }
            if hd.label == LABEL_OWNER && !hd.basis.is_some_and(|b| st.is_sealed(&b)) {
                return Err(fail(VerifyKind::Basis));
            }
        }
        let h = hd.chain_hash(d).map_err(|e| fail(VerifyKind::Format(e)))?;
        prev_hd = Some(*hd);
        st.push(r.into_owned(), h);
        if is_seal {
            st.commit(first);
            first = i + 1;
        }
        if let Some(s) = &source {
            st.release_payloads(s.clone());
        }
    }
    if first != st.len() {
        return Err(VerifyError {
            seq: st.len() as u64,
            kind: VerifyKind::Incomplete,
        });
    }
    st.compact();
    Ok(st)
}

/// Check a whole history and return its head (`None` when empty).
pub fn verify_chain<D: Digest>(records: &[Record], d: &D) -> Result<Option<Head>, VerifyError> {
    replay(records, d).map(|s| s.head())
}

/// The exported history: every record's canonical bytes, back to back.
pub fn encode_all(records: &[Record]) -> Result<Vec<u8>, FormatError> {
    let mut out = Vec::new();
    for r in records {
        out.extend_from_slice(&r.encode()?);
    }
    Ok(out)
}

/// Read an exported history; refuses non-canonical bytes and trailing junk.
pub fn decode_all(mut b: &[u8]) -> Result<Vec<Record>, FormatError> {
    let mut out = Vec::new();
    while !b.is_empty() {
        let (r, n) = Record::decode(b)?;
        out.push(r);
        b = &b[n..];
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::append::{Ctx, append};
    use crate::header::{FLAG_BASIS, Header};
    use crate::testutil::{Sha, ctx, draft, rechain};

    /// Three batches: two records, then one clamped, then one `owner` record
    /// whose basis is the phash of record 0. Seven records, seqs 0..=6.
    fn history() -> State {
        let s = append(
            &State::new(),
            &[draft(1, 7, 1, 1, b"hello"), draft(2, 8, 1, 2, b"world")],
            &ctx(1000),
            &Sha,
        )
        .unwrap();
        let mut cred = draft(1, 7, 2, 1, b"again");
        cred.credential = true;
        let s = append(&s, &[cred], &ctx(500), &Sha).unwrap();
        let mut j = draft(3, 9, 1, 4, b"ok");
        j.basis = Some(s.header(0).unwrap().phash);
        append(&s, &[j], &ctx(3000), &Sha).unwrap()
    }

    fn err(rs: &[Record]) -> VerifyError {
        verify_chain(rs, &Sha).unwrap_err()
    }

    fn at(seq: u64, kind: VerifyKind) -> VerifyError {
        VerifyError { seq, kind }
    }

    #[test]
    fn the_empty_history_verifies_with_no_head() {
        assert_eq!(verify_chain(&[], &Sha), Ok(None));
        assert_eq!(replay(&[], &Sha), Ok(State::new()));
        assert_eq!(State::default(), State::new());
        assert_eq!(State::new().head(), None);
        assert_eq!(State::new().prev_hash(), [0u8; 32]);
        assert_eq!(State::new().epoch(), 1);
        assert_eq!(State::new().t_prev(), None);
    }

    #[test]
    fn is_empty_tells_empty_from_not() {
        assert!(State::new().is_empty());
        assert_eq!(State::new().len(), 0);
        let s = history();
        assert!(!s.is_empty());
        assert_eq!(s.len(), 7);
    }

    #[test]
    fn rollback_keeps_a_stream_whose_version_is_above_zero() {
        use crate::append::append_in_place;
        let mut st = State::new();
        st.set_stream_version(7, 5);
        // The first draft is fine (version 6), the second is stale: the whole
        // batch is undone. The stream was at version 5 before it, and still is.
        let r = append_in_place(
            &mut st,
            &[draft(1, 7, 6, 1, b"ok"), draft(1, 7, 9, 1, b"stale")],
            &ctx(10),
            &Sha,
        );
        assert!(r.is_err());
        assert_eq!(st.len(), 0);
        assert_eq!(st.stream_version(7), 5);
    }

    #[test]
    fn replay_rebuilds_the_exact_state_and_head() {
        let s = history();
        assert_eq!(s.len(), 7);
        let r = replay(&s.to_records(), &Sha).unwrap();
        assert_eq!(r, s);
        assert_eq!(verify_chain(&s.to_records(), &Sha), Ok(s.head()));
        assert_eq!(s.head().unwrap().seq, 6);
        assert_eq!(r.t_prev(), Some(3000));
    }

    #[test]
    fn history_replays_byte_identical() {
        let s = history();
        let bytes = encode_all(&s.to_records()).unwrap();
        let decoded = decode_all(&bytes).unwrap();
        assert_eq!(decoded, s.to_records());
        let r = replay(&decoded, &Sha).unwrap();
        assert_eq!(encode_all(&r.to_records()).unwrap(), bytes);
        assert_eq!(r.head(), s.head());
        // every prefix that ends on a seal also verifies, with its own head
        for n in [3usize, 5, 7] {
            let p = replay(&s.to_records()[..n], &Sha).unwrap();
            assert_eq!(p.head().unwrap().seq, (n - 1) as u64);
        }
        // appending after a replay equals appending to the original
        let next = [draft(1, 7, 3, 1, b"more")];
        let a = append(&s, &next, &ctx(4000), &Sha).unwrap();
        let b = append(&r, &next, &ctx(4000), &Sha).unwrap();
        assert_eq!(encode_all(&a.to_records()), encode_all(&b.to_records()));
        assert_eq!(a.head(), b.head());
    }

    #[test]
    fn state_accessors() {
        let s = history();
        assert_eq!(s.stream_version(7), 2);
        assert_eq!(s.stream_version(8), 1);
        assert_eq!(s.stream_version(1234), 0);
        assert_eq!(s.prev_hash(), s.head().unwrap().h);
        assert_eq!(s.epoch(), 1);
        // sealed phashes are queryable; unknown ones are not
        assert!(s.is_sealed(&s.header(0).unwrap().phash));
        assert!(!s.is_sealed(&[0xee; 32]));
    }

    #[test]
    fn decode_all_refuses_junk_and_truncation() {
        let bytes = encode_all(&history().to_records()).unwrap();
        assert_eq!(decode_all(&[]), Ok(Vec::new()));
        assert_eq!(
            decode_all(&bytes[..bytes.len() - 1]),
            Err(FormatError::Short)
        );
        let mut junk = bytes.clone();
        junk.push(0);
        assert_eq!(decode_all(&junk), Err(FormatError::Short));
        let mut v2 = bytes;
        v2[0] = 2;
        assert_eq!(decode_all(&v2), Err(FormatError::Version));
    }

    #[test]
    fn encode_all_refuses_a_bad_record() {
        let mut rs = history().to_records();
        rs[1].header.epoch = 0;
        assert_eq!(encode_all(&rs), Err(FormatError::Epoch));
        assert_eq!(encode_all(&[]), Ok(Vec::new()));
    }

    /// Flip every byte of every payload: the payload hash catches it.
    #[test]
    fn payload_tamper_is_caught_at_that_record() {
        let good = history().to_records();
        for i in 0..good.len() {
            for p in 0..good[i].payload.len() {
                let mut rs = good.clone();
                rs[i].payload[p] ^= 1;
                assert_eq!(err(&rs), at(i as u64, VerifyKind::Phash));
            }
        }
    }

    /// Change each header field of each record, without repairing the chain:
    /// history either fails to verify (at that record or the next) or, for the
    /// last record, ends in a different head.
    #[test]
    fn every_header_field_tamper_is_detected() {
        let good = history().to_records();
        let head = verify_chain(&good, &Sha).unwrap();
        for i in 0..good.len() {
            let h = good[i].header;
            let mut variants = alloc::vec![
                Header {
                    seq: h.seq + 1,
                    ..h
                },
                Header {
                    epoch: h.epoch + 1,
                    ..h
                },
                Header { t: h.t + 1, ..h },
                Header {
                    kind: h.kind + 1,
                    ..h
                },
                Header { sv: h.sv + 1, ..h },
                Header {
                    stream: h.stream + 1,
                    ..h
                },
                Header {
                    sver: h.sver + 1,
                    ..h
                },
                Header {
                    label: if h.label == 0 { 1 } else { h.label - 1 },
                    ..h
                },
                Header {
                    flags: h.flags ^ crate::header::FLAG_CREDENTIAL,
                    ..h
                },
                Header {
                    plen: h.plen + 1,
                    ..h
                },
                Header {
                    phash: flip(h.phash),
                    ..h
                },
                Header {
                    prev: flip(h.prev),
                    ..h
                },
            ];
            if let Some(b) = h.basis {
                variants.push(Header {
                    basis: Some(flip(b)),
                    ..h
                });
            }
            for v in variants {
                let mut rs = good.clone();
                rs[i].header = v;
                match verify_chain(&rs, &Sha) {
                    Err(e) => assert!(e.seq == i as u64 || e.seq == i as u64 + 1, "{e:?}"),
                    Ok(hd) => {
                        assert_eq!(i, good.len() - 1);
                        assert_ne!(hd, head);
                    }
                }
            }
        }
    }

    fn flip(mut x: [u8; 32]) -> [u8; 32] {
        x[0] ^= 1;
        x
    }

    #[test]
    fn dropped_reordered_and_foreign_records_are_refused() {
        let good = history().to_records();
        // drop the first record
        assert_eq!(err(&good[1..]), at(0, VerifyKind::Seq));
        // drop a middle record
        let mut gap = good.clone();
        gap.remove(1);
        assert_eq!(err(&gap), at(1, VerifyKind::Seq));
        // swap two records
        let mut sw = good.clone();
        sw.swap(0, 1);
        assert_eq!(err(&sw), at(0, VerifyKind::Seq));
        // a record repeated
        let mut rep = good.clone();
        rep.insert(2, good[1].clone());
        assert_eq!(err(&rep), at(2, VerifyKind::Seq));
        // right seq, wrong prev
        let mut p = good.clone();
        p[3].header.prev = [1u8; 32];
        assert_eq!(err(&p), at(3, VerifyKind::Prev));
        let mut p0 = good.clone();
        p0[0].header.prev = [1u8; 32];
        assert_eq!(err(&p0), at(0, VerifyKind::Prev));
    }

    #[test]
    fn a_batch_without_its_seal_is_incomplete() {
        let good = history().to_records();
        assert_eq!(err(&good[..6]), at(6, VerifyKind::Incomplete));
        assert_eq!(err(&good[..1]), at(1, VerifyKind::Incomplete));
        assert_eq!(err(&good[..4]), at(4, VerifyKind::Incomplete));
        assert!(verify_chain(&good[..5], &Sha).is_ok());
    }

    #[test]
    fn seal_coverage_must_match_the_batch() {
        let good = history().to_records();
        let forge = |f: &dyn Fn(&mut Seal)| {
            let mut rs = good.clone();
            let mut s = Seal::decode(&rs[2].payload).unwrap();
            f(&mut s);
            rs[2].payload = s.encode().to_vec();
            rechain(&mut rs);
            rs
        };
        let c = VerifyKind::SealCoverage;
        assert_eq!(err(&forge(&|s| s.first = 1)), at(2, c));
        assert_eq!(err(&forge(&|s| s.count = 1)), at(2, c));
        assert_eq!(err(&forge(&|s| s.count = 3)), at(2, c));
        assert_eq!(err(&forge(&|s| s.count = 0)), at(2, c));
        // untouched fields do not matter
        assert!(verify_chain(&forge(&|s| s.rules = [9u8; 32]), &Sha).is_ok());
        assert!(verify_chain(&forge(&|s| s.signer = 9), &Sha).is_ok());
        // an empty batch: a seal straight after a seal, whose first is right
        let mut rs = good.clone();
        let mut empty = good[2].clone();
        empty.payload = Seal {
            first: 3,
            count: 0,
            rules: [0u8; 32],
            steps: 1,
            tsrc: 1,
            signer: 0,
        }
        .encode()
        .to_vec();
        rs.insert(3, empty);
        rechain(&mut rs);
        assert_eq!(err(&rs), at(3, c));
    }

    #[test]
    fn a_malformed_seal_payload_is_refused() {
        let mut rs = history().to_records();
        rs[2].payload.pop();
        rechain(&mut rs);
        assert_eq!(
            err(&rs),
            at(2, VerifyKind::Format(FormatError::SealPayload))
        );
        let mut rs = history().to_records();
        rs[2].payload[43] = 5;
        rechain(&mut rs);
        assert_eq!(
            err(&rs),
            at(2, VerifyKind::Format(FormatError::SealPayload))
        );
    }

    #[test]
    fn non_canonical_headers_are_refused_before_anything_else() {
        let good = history().to_records();
        let f = |c: &dyn Fn(&mut Header)| {
            let mut rs = good.clone();
            c(&mut rs[1].header);
            rs
        };
        let fmt = |e| at(1, VerifyKind::Format(e));
        assert_eq!(err(&f(&|h| h.flags |= 8)), fmt(FormatError::ReservedFlags));
        assert_eq!(err(&f(&|h| h.label = 5)), fmt(FormatError::Label));
        assert_eq!(err(&f(&|h| h.epoch = 0)), fmt(FormatError::Epoch));
        assert_eq!(
            err(&f(&|h| h.flags |= FLAG_BASIS)),
            fmt(FormatError::BasisFlag)
        );
        assert_eq!(err(&f(&|h| h.label = 3)), fmt(FormatError::BasisRequired));
        assert_eq!(err(&f(&|h| h.plen += 1)), fmt(FormatError::PayloadLen));
        assert_eq!(err(&f(&|h| h.plen -= 1)), fmt(FormatError::PayloadLen));
    }

    #[test]
    fn time_may_not_go_backwards_and_b2_needs_a_clamp() {
        let good = history().to_records();
        // record 3 is the clamped batch (t 1000 kept); lower it below record 2
        let mut rs = good.clone();
        rs[3].header.t = 999;
        rs[3].header.flags &= !FLAG_CLAMPED;
        rechain(&mut rs);
        assert_eq!(err(&rs), at(3, VerifyKind::Time));
        // same t is fine
        let mut rs = good.clone();
        rs[3].header.flags &= !FLAG_CLAMPED;
        rs[4].header.flags &= !FLAG_CLAMPED;
        rechain(&mut rs);
        assert!(verify_chain(&rs, &Sha).is_ok());
        // b2 on a record whose t differs from the one before
        let mut rs = good.clone();
        rs[5].header.flags |= FLAG_CLAMPED;
        rechain(&mut rs);
        assert_eq!(err(&rs), at(5, VerifyKind::Clamp));
    }

    #[test]
    fn seal_headers_must_be_plain() {
        let good = history().to_records();
        let forge = |f: &dyn Fn(&mut Header)| {
            let mut rs = good.clone();
            f(&mut rs[2].header);
            rechain(&mut rs);
            rs
        };
        let k = VerifyKind::SealHeader;
        assert_eq!(err(&forge(&|h| h.label = 1)), at(2, k));
        assert_eq!(err(&forge(&|h| h.stream = 1)), at(2, k));
        assert_eq!(err(&forge(&|h| h.sver = 1)), at(2, k));
        assert_eq!(err(&forge(&|h| h.sv = 2)), at(2, k));
        assert_eq!(
            err(&forge(&|h| h.flags |= crate::header::FLAG_CREDENTIAL)),
            at(2, k)
        );
        assert_eq!(
            err(&forge(&|h| {
                h.flags |= FLAG_BASIS;
                h.basis = Some([1u8; 32]);
            })),
            at(2, k)
        );
    }

    #[test]
    fn a_batch_shares_one_time_clamp_flag_and_epoch() {
        let good = history().to_records();
        // record 1 and the seal 2 share record 0's t
        let mut rs = good.clone();
        rs[1].header.t += 1;
        rechain(&mut rs);
        assert_eq!(err(&rs), at(1, VerifyKind::BatchShape));
        let mut rs = good.clone();
        rs[2].header.t += 1;
        rechain(&mut rs);
        assert_eq!(err(&rs), at(2, VerifyKind::BatchShape));
        // b2 must agree inside the batch (batch 2 is clamped, records 3 and 4)
        let mut rs = good.clone();
        rs[4].header.flags &= !FLAG_CLAMPED;
        rechain(&mut rs);
        assert_eq!(err(&rs), at(4, VerifyKind::BatchShape));
        // another credential bit does not matter
        let mut rs = good.clone();
        rs[1].header.flags |= crate::header::FLAG_CREDENTIAL;
        rechain(&mut rs);
        assert!(verify_chain(&rs, &Sha).is_ok());
        // a different t in the next batch is fine
        assert_ne!(good[2].header.t, good[5].header.t);
    }

    #[test]
    fn epoch_may_rise_but_never_fall() {
        let good = history().to_records();
        let mut up = good.clone();
        for r in up[3..].iter_mut() {
            r.header.epoch = 2;
        }
        rechain(&mut up);
        let s = verify_chain(&up, &Sha);
        assert!(s.is_ok());
        assert_eq!(replay(&up, &Sha).unwrap().epoch(), 2);
        let mut down = good.clone();
        down[3].header.epoch = 2;
        down[4].header.epoch = 2;
        rechain(&mut down);
        assert_eq!(err(&down), at(5, VerifyKind::Epoch));
        // the epoch may not change inside a batch
        let mut mid = good.clone();
        mid[4].header.epoch = 2;
        rechain(&mut mid);
        assert_eq!(err(&mid), at(4, VerifyKind::BatchShape));
    }

    #[test]
    fn stream_versions_must_count_up() {
        let good = history().to_records();
        for (i, v) in [(0usize, 0u32), (0, 2), (1, 2), (3, 1), (3, 3), (5, 2)] {
            let mut rs = good.clone();
            rs[i].header.sver = v;
            rechain(&mut rs);
            assert_eq!(err(&rs), at(i as u64, VerifyKind::Sver));
        }
    }

    #[test]
    fn owner_needs_a_basis_in_an_earlier_sealed_batch() {
        let good = history().to_records();
        assert_eq!(good[5].header.label, 4);
        // a basis nobody sealed
        let mut rs = good.clone();
        rs[5].header.basis = Some([1u8; 32]);
        rechain(&mut rs);
        assert_eq!(err(&rs), at(5, VerifyKind::Basis));
        // a basis from the same open batch (record 4 is the seal; use a new batch)
        let mut two = good[..5].to_vec();
        let mut first = good[5].clone();
        first.header.label = 1;
        first.header.flags = 0;
        first.header.basis = None;
        first.header.stream = 11;
        let mut second = good[5].clone();
        second.header.stream = 11;
        second.header.sver = 2;
        second.header.basis = Some(payload_hash(&Sha, &first.payload));
        two.push(first);
        two.push(second);
        let mut seal = good[6].clone();
        seal.payload = Seal {
            first: 5,
            count: 2,
            rules: [0u8; 32],
            steps: 1,
            tsrc: 1,
            signer: 0,
        }
        .encode()
        .to_vec();
        two.push(seal);
        rechain(&mut two);
        assert_eq!(err(&two), at(6, VerifyKind::Basis));
        // the real history is fine
        assert!(verify_chain(&good, &Sha).is_ok());
    }

    #[test]
    fn replay_accepts_what_append_makes_across_many_shapes() {
        let mut s = State::new();
        let mut t = 100i64;
        for round in 0..6u32 {
            let c = Ctx {
                t_src: t,
                tsrc: (round % 5) as u8,
                ceiling: 2,
                rules: [round as u8; 32],
                steps: round as u8,
                signer: 0,
            };
            let mut batch = Vec::new();
            for k in 0..=(round % 3) {
                let stream = u64::from(k);
                batch.push(draft(
                    1 + k as u16,
                    stream,
                    s.stream_version(stream) + 1,
                    3,
                    b"x",
                ));
            }
            s = append(&s, &batch, &c, &Sha).unwrap();
            t += if round % 2 == 0 { 50 } else { -80 };
            assert_eq!(replay(&s.to_records(), &Sha).unwrap(), s);
        }
        assert_eq!(s.head().unwrap().seq as usize, s.len() - 1);
    }
}
