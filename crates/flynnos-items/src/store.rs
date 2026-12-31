//! The item store: one DISC ledger, one TRAIL projection, one lock.
//!
//! Every write is one DISC batch: the item, claim and comment events, then one
//! opaque journal record from the write engine above (see [`crate::engine`]).
//! The batch is all or nothing. The read model ([`View`]) is rebuilt by
//! folding the ledger and updated one batch at a time.
//!
//! This store knows nothing about MCP, plan ids, idempotency keys or result
//! shapes. It validates item operations ([`crate::plan`]), checks versions and
//! claim fences, and commits.
//!
//! Writes append in place (`disc::append_in_place`) and persist only the new
//! tail (`disc::persist_new`): the cost of a write is the size of the batch.
//!
//! ## One writer
//!
//! [`ItemStore::open`] returns the store split in two, once: an
//! [`ItemReader`] (cheap to clone: reads, the head, pure planning) and the one
//! [`ItemWriter`] (not `Clone`; every write method, each taking a [`Stamp`]).
//! There is no other way to make a writer, and `open` takes the kernel's key,
//! which only `flynnos-tron` can construct. The kernel keeps the writer;
//! everything else gets readers.

use crate::canon::{hex, sha256_hex};
use crate::model::{
    Actor, BLOB_BASE, CLAIM_BASE, COMMENT_BASE, DEVICE_BASE, DeviceActionRec, Event,
    ItemsProjection, Meta, Payload, View, kinds,
};
use crate::plan::{self, Conflict, Planned, Presented, Refused, Replanned};
use crate::rec::{WriteRec, events_for};
use crate::schema::{Problem, Schema};
use disc::{Ctx, Draft, LABEL_AI_GUESS, LABEL_DOCUMENT, SEAL_KIND, State, Store};
use disc_sha256::Sha256Digest;
use serde_json::{Value, json};
use std::any::TypeId;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use trail::{Entry, Registry};

pub trait Clock: Send + Sync {
    fn now_ms(&self) -> i64;
}

pub struct SystemClock;
impl Clock for SystemClock {
    fn now_ms(&self) -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    }
}

/// A clock the tests move by hand.
#[derive(Default)]
pub struct ManualClock(std::sync::atomic::AtomicI64);
impl ManualClock {
    pub fn new(t: i64) -> Self {
        ManualClock(std::sync::atomic::AtomicI64::new(t))
    }
    pub fn advance(&self, ms: i64) {
        self.0.fetch_add(ms, std::sync::atomic::Ordering::SeqCst);
    }
}
impl Clock for ManualClock {
    fn now_ms(&self) -> i64 {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// Source of secrets (claim tokens).
pub trait Rng: Send + Sync {
    fn fill(&self, buf: &mut [u8]);
}

/// Reads `/dev/urandom` (Linux and macOS). Fails closed: a short read panics
/// rather than hand out a guessable token.
pub struct OsRng;
impl Rng for OsRng {
    fn fill(&self, buf: &mut [u8]) {
        use std::io::Read;
        std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(buf))
            .expect("the OS random source is readable");
    }
}

/// Predictable bytes, for tests only.
#[derive(Default)]
pub struct CounterRng(std::sync::atomic::AtomicU64);
impl Rng for CounterRng {
    fn fill(&self, buf: &mut [u8]) {
        let n = self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        for (i, b) in buf.iter_mut().enumerate() {
            *b = (n as u8).wrapping_mul(31).wrapping_add(i as u8);
        }
    }
}

/// A refused or failed write. `unknown` is true only when the store could
/// not say whether the batch is durable.
#[derive(Clone, Debug, Default)]
pub struct Failure {
    pub code: &'static str,
    pub message: String,
    pub problems: Vec<Problem>,
    pub conflicts: Vec<Conflict>,
    pub unknown: bool,
    /// extra facts as JSON (held_by, expires, ...)
    pub details: Value,
}

impl Failure {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Failure {
            code,
            message: message.into(),
            ..Default::default()
        }
    }
}

/// Whether `s` has a character a reader can see: not only spaces, control
/// characters and zero-width or other invisible format characters (a
/// comment of zero-width spaces shows as empty, FT-1080).
pub fn has_visible(s: &str) -> bool {
    s.chars().any(|c| {
        !c.is_whitespace()
            && !c.is_control()
            && !matches!(c,
                '\u{00AD}' | '\u{034F}' | '\u{061C}' | '\u{115F}' | '\u{1160}' | '\u{17B4}'
                | '\u{17B5}' | '\u{180B}'..='\u{180F}' | '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{3164}'
                | '\u{2800}' | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}' | '\u{FFA0}'
                | '\u{FFF9}'..='\u{FFFB}' | '\u{1D173}'..='\u{1D17A}'
                | '\u{E0000}'..='\u{E007F}' | '\u{E0100}'..='\u{E01EF}')
    })
}

/// What is wrong with a list of comments (item, body) against `view`: an
/// item that does not exist (named with its prefix, FT-599) or a body of the
/// wrong length, each at `/comments/<i>/...`.
fn comment_problems(view: &View, comments: &[(u64, String)]) -> Vec<Problem> {
    let mut problems = Vec::new();
    for (i, (item, body)) in comments.iter().enumerate() {
        match view.items.get(item) {
            Some(x) if !x.voided => {}
            // one wording for a voided item (FT-1061)
            Some(x) => problems.push(Problem::new(
                format!("/comments/{i}/id"),
                "not_found",
                format!("{}; it takes no comments", x.voided_text()),
            )),
            None => problems.push(Problem::new(
                format!("/comments/{i}/id"),
                "not_found",
                format!("item {} does not exist", crate::ids::display(*item)),
            )),
        }
        let n = body.chars().count();
        if n == 0 || n > MAX_COMMENT_CHARS || !has_visible(body) {
            problems.push(Problem::new(
                format!("/comments/{i}/body"),
                "invalid_argument",
                format!("body must be 1 to {MAX_COMMENT_CHARS} characters and not blank"),
            ));
        }
    }
    problems
}

/// The records of `comments`, numbered from `first`.
fn comment_events(first: u64, comments: &[(u64, String)]) -> Vec<(u64, Event)> {
    comments
        .iter()
        .enumerate()
        .map(|(i, (item, body))| {
            (
                COMMENT_BASE + item,
                Event::Commented {
                    item: *item,
                    no: first + i as u64,
                    body: body.clone(),
                },
            )
        })
        .collect()
}

/// One refusal for a whole batch: the first problem's code leads.
fn batch_failure(problems: Vec<Problem>) -> Failure {
    Failure {
        code: problems[0].code,
        message: format!("{} problem(s); nothing was written", problems.len()),
        problems,
        ..Default::default()
    }
}

impl From<Refused> for Failure {
    fn from(r: Refused) -> Self {
        let code = r
            .lead
            .or_else(|| r.problems.first().map(|p| p.code))
            .unwrap_or("invalid_argument");
        let message = if r.problems.len() == 1 {
            r.problems[0].message.clone()
        } else {
            format!("{} problems; nothing was written", r.problems.len())
        };
        Failure {
            code,
            message,
            problems: r.problems,
            conflicts: r.conflicts,
            ..Default::default()
        }
    }
}

/// Who releases a claim, as TRON decided it from the verified principal.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReleaseAs {
    /// The caller is the owner (a verified owner principal; never from the
    /// request): may release any claim without its token.
    pub owner: bool,
    /// Why, recorded with the release and shown in history.
    pub reason: Option<String>,
}

/// What a committed batch returns.
#[derive(Clone, Debug)]
pub struct Committed {
    /// the journal number of this write
    pub no: u64,
    /// ids of created items in creation order, with their kinds
    pub created: Vec<(u64, String)>,
    /// handle -> id
    pub handles: BTreeMap<String, u64>,
    /// item -> version after the write
    pub touched: BTreeMap<u64, u32>,
    /// the link records (`LK-n`, as internal ids) this write added or
    /// removed, in order; they change no item's version, so they are not in
    /// `touched`
    pub links: Vec<u64>,
    pub first_seq: u64,
    /// records in the batch including the seal
    pub count: u32,
    /// chain hash of the seal, hex
    pub head: String,
    pub t: i64,
    /// stale ops planned again on the current version, at plan time or
    /// under the writer lock (tickets spec §2, F-021 #3)
    pub replanned: Vec<Replanned>,
}

#[derive(Clone, Debug)]
pub struct ClaimGrant {
    pub claim: u64,
    /// shown once; only its hash is stored
    pub token: String,
    pub items: BTreeMap<u64, u32>,
    pub expires_ms: i64,
    pub committed: Committed,
}

/// Whether a claim was made through the engine's hold calls (one item, the
/// engine note) and not with the interim claim tool.
pub fn is_engine_hold(c: &crate::model::ClaimRec) -> bool {
    c.items.len() == 1 && c.note.as_deref() == Some(ENGINE_HOLD_NOTE)
}

/// Why a checked commit wrote nothing.
#[derive(Debug)]
pub enum CommitErr<E> {
    /// The caller's check refused.
    Check(E),
    /// Created ids were chosen before another writer created items.
    IdsMoved { chosen: u64, next_free: u64 },
    /// The store refused or failed.
    Failed(Failure),
}

/// A live hold on one item.
#[derive(Clone, Debug, PartialEq)]
pub struct HoldInfo {
    pub claim: u64,
    pub item: u64,
    pub holder: Actor,
    /// The item's claim generation: never repeats.
    pub fence: u32,
    pub expires_ms: i64,
}

/// Why a hold call was refused.
#[derive(Debug)]
pub enum HoldErr {
    NoSuchItem,
    Locked { held_by: Option<Actor> },
    TooMany,
    BadTtl,
    NoSuchHold,
    Failed(Failure),
}

/// What the service reports about the ledger (`/health`): kept beside the
/// lock, so reading it never waits on a write.
#[derive(Debug)]
pub struct LedgerHealth {
    records: AtomicU64,
    head_seq: AtomicU64,
    stopped: OnceLock<String>,
}

impl LedgerHealth {
    fn new(state: &State) -> LedgerHealth {
        let h = LedgerHealth {
            records: AtomicU64::new(0),
            head_seq: AtomicU64::new(u64::MAX),
            stopped: OnceLock::new(),
        };
        h.note(state);
        h
    }

    fn note(&self, state: &State) {
        self.records.store(state.len() as u64, Ordering::SeqCst);
        self.head_seq
            .store(state.head().map_or(u64::MAX, |h| h.seq), Ordering::SeqCst);
    }

    /// Records in the ledger as last stored.
    pub fn records(&self) -> u64 {
        self.records.load(Ordering::SeqCst)
    }

    /// `seq` of the newest record.
    pub fn head_seq(&self) -> Option<u64> {
        Some(self.head_seq.load(Ordering::SeqCst)).filter(|n| *n != u64::MAX)
    }

    /// A record that could not be read back from disk since start, in plain
    /// words (see [`crate::model::read_fault`]).
    pub fn read_fault(&self) -> Option<&'static str> {
        crate::model::read_fault()
    }

    /// Why writes stopped. `Some` until a restart: every write is refused.
    pub fn stopped(&self) -> Option<&str> {
        self.stopped.get().map(String::as_str)
    }
}

struct Inner<S: Store> {
    store: S,
    state: State,
    view: View,
    registry: Registry,
    stream_ver: BTreeMap<u64, u32>,
    poisoned: Option<String>,
}

/// The store's shared core: the ledger, the read model and the one lock.
/// Never handed out: reads go through [`ItemReader`], writes through the one
/// [`ItemWriter`] that [`ItemStore::open`] returns.
struct Shared<S: Store> {
    inner: Mutex<Inner<S>>,
    health: Arc<LedgerHealth>,
    schema: Arc<dyn Schema>,
    clock: Arc<dyn Clock>,
    rng: Arc<dyn Rng>,
}

/// A done close by Flynn (the owner, or a person on the Portal) stores
/// `known.how` as `confirmed`. The planner cannot tell a Portal person from
/// an agent; the write's journal record can, so it is set here, on every
/// write path. Kinds with no `known` are left as they are.
fn confirm_his_closes(view: &View, journal: &Value, recs: &mut [WriteRec]) {
    let get = |k: &str| journal.get(k).and_then(Value::as_str);
    let his = match get("role") {
        Some("owner") => true,
        Some("human") => get("channel") == Some("web"),
        _ => false,
    };
    if !his {
        return;
    }
    let done: Vec<u64> = recs
        .iter()
        .filter_map(|r| match r {
            WriteRec::Close { id, resolution } if resolution.as_deref() == Some("done") => {
                Some(*id)
            }
            _ => None,
        })
        .collect();
    for id in done {
        let fields_of = |r: &'_ WriteRec| match r {
            WriteRec::Create { id: i, fields, .. } if *i == id => {
                Some(fields.get("known").cloned())
            }
            WriteRec::Patch { id: i, set, .. } if *i == id => Some(set.get("known").cloned()),
            _ => None,
        };
        let written = recs
            .iter()
            .rposition(|r| fields_of(r).is_some_and(|k| k.is_some()));
        let held = match written {
            Some(n) => fields_of(&recs[n]).flatten(),
            None => view
                .items
                .get(&id)
                .and_then(|i| i.fields.get("known").cloned()),
        };
        let Some(Value::Object(mut known)) = held else {
            continue;
        };
        known.insert("how".into(), Value::String("confirmed".into()));
        // into the write that carries it, else the item's status patch
        let at = written.or_else(|| recs.iter().position(|r| fields_of(r).is_some()));
        match at.map(|n| &mut recs[n]) {
            Some(WriteRec::Create { fields, .. }) => {
                fields.insert("known".into(), Value::Object(known));
            }
            Some(WriteRec::Patch { set, .. }) => {
                set.insert("known".into(), Value::Object(known));
            }
            _ => {}
        }
    }
}

/// The provenance stamp of a write: the label each record asks for, the
/// ceiling DISC clamps it to (`min(label, ceiling)`), and the fingerprint of
/// the rule set that judged the batch, written into the seal. The kernel
/// decides all three; nothing in this crate does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    /// The label each record of the batch asks for (`disc::LABEL_*`).
    pub label: u8,
    /// The highest label the writer may stamp.
    pub ceiling: u8,
    /// The rule fingerprint stamped into the seal's `rules` field.
    pub rules: [u8; 32],
}

impl Stamp {
    /// `ai_guess` under an `ai_guess` ceiling, no rule fingerprint: what every
    /// write was stamped before the kernel decided labels.
    pub const AI_GUESS: Stamp = Stamp {
        label: LABEL_AI_GUESS,
        ceiling: LABEL_AI_GUESS,
        rules: [0; 32],
    };
}

/// Opens a ledger as an item store. A namespace: the store itself is the
/// pair [`ItemReader`] and [`ItemWriter`] that [`ItemStore::open`] returns.
pub struct ItemStore;

/// A store, with its replayed state if it has already been verified, so a
/// start-up that verifies the whole chain does not replay it a second time to
/// open it. The state can only come from loading this very store.
pub struct Loaded<S> {
    store: S,
    state: Option<State>,
}

impl<S: Store> Loaded<S> {
    /// Replay and verify the whole chain of `store`, and keep the result.
    pub fn verify(store: S) -> Result<Self, disc::StoreFault<S::Error>> {
        let state = disc::load_released(&store, &Sha256Digest)?;
        Ok(Loaded {
            store,
            state: Some(state),
        })
    }

    /// A store that opening still has to load.
    pub fn unverified(store: S) -> Self {
        Loaded { store, state: None }
    }

    /// The verified state; `None` for [`Loaded::unverified`].
    pub fn state(&self) -> Option<&State> {
        self.state.as_ref()
    }

    /// The store itself. Records added through this after [`Loaded::verify`]
    /// make opening refuse the now out-of-date state.
    pub fn store_mut(&mut self) -> &mut S {
        &mut self.store
    }
}

/// The type a caller of [`ItemStore::open`] must hand over: the kernel's key,
/// `flynnos_tron::KernelKey`, which only `flynnos-tron` can construct (its
/// field is private).
///
/// This check is defense in depth, not a seal: a type name is only a string,
/// and another crate whose library is also named `flynnos_tron` could define
/// a type with the same name. So the first key type accepted is also pinned
/// by its `TypeId`, and any other type is refused for the rest of the
/// process. The real guarantee that only the kernel writes is the
/// `one_writer` source scan (no crate outside the kernel names a write path,
/// a test door, a build script, `include!`, or a crate or binary called
/// `flynnos_tron`) together with the data-dir lock (one kernel per ledger).
pub const KERNEL_KEY: &str = "flynnos_tron::KernelKey";

/// The `TypeId` of the first key [`ItemStore::open`] accepted.
static KERNEL_KEY_TYPE: OnceLock<TypeId> = OnceLock::new();

/// Accept `K` only if its type name is `want` and it is the same type as the
/// first key accepted through `seen`.
fn key_gate<K: 'static>(want: &str, seen: &OnceLock<TypeId>) -> Result<(), String> {
    let name = std::any::type_name::<K>();
    if name != want {
        return Err(format!(
            "only the kernel (flynnos-tron) opens an item store for writing; {name} is not its key"
        ));
    }
    if *seen.get_or_init(TypeId::of::<K>) != TypeId::of::<K>() {
        return Err(format!(
            "only the kernel (flynnos-tron) opens an item store for writing; {name} is not the key first accepted in this process"
        ));
    }
    Ok(())
}

impl ItemStore {
    /// Open over `store`, replaying whatever it holds, and split it into its
    /// readers and its one writer. This is the only constructor of an
    /// [`ItemWriter`], and only the kernel can call it: `key` must be the
    /// kernel's key ([`KERNEL_KEY`]).
    #[allow(clippy::new_ret_no_self)]
    pub fn open<S: Store, K: 'static>(
        key: K,
        store: S,
        schema: Arc<dyn Schema>,
        clock: Arc<dyn Clock>,
        rng: Arc<dyn Rng>,
    ) -> Result<(ItemReader<S>, ItemWriter<S>), String>
    where
        S::Error: std::fmt::Debug,
    {
        Self::open_loaded(key, Loaded::unverified(store), schema, clock, rng)
    }

    /// [`ItemStore::open`] for a store that may be verified already: its
    /// state is used as it is instead of replaying the chain again. Refused if
    /// the store no longer holds as many records as the state.
    pub fn open_loaded<S: Store, K: 'static>(
        key: K,
        ledger: Loaded<S>,
        schema: Arc<dyn Schema>,
        clock: Arc<dyn Clock>,
        rng: Arc<dyn Rng>,
    ) -> Result<(ItemReader<S>, ItemWriter<S>), String>
    where
        S::Error: std::fmt::Debug,
    {
        key_gate::<K>(KERNEL_KEY, &KERNEL_KEY_TYPE)?;
        drop(key);
        Self::split(ledger, schema, clock, rng)
    }

    /// [`ItemStore::open`] without the kernel's key, for test code only: the
    /// `test-writer` feature is enabled by dev-dependencies, never by a
    /// crate's normal dependencies (`one_writer` checks).
    #[cfg(feature = "test-writer")]
    pub fn open_for_tests<S: Store>(
        store: S,
        schema: Arc<dyn Schema>,
        clock: Arc<dyn Clock>,
        rng: Arc<dyn Rng>,
    ) -> Result<(ItemReader<S>, ItemWriter<S>), String>
    where
        S::Error: std::fmt::Debug,
    {
        Self::split(Loaded::unverified(store), schema, clock, rng)
    }

    /// [`ItemStore::open_loaded`] without the kernel's key, for test code only.
    #[cfg(feature = "test-writer")]
    pub fn open_loaded_for_tests<S: Store>(
        ledger: Loaded<S>,
        schema: Arc<dyn Schema>,
        clock: Arc<dyn Clock>,
        rng: Arc<dyn Rng>,
    ) -> Result<(ItemReader<S>, ItemWriter<S>), String>
    where
        S::Error: std::fmt::Debug,
    {
        Self::split(ledger, schema, clock, rng)
    }

    fn split<S: Store>(
        ledger: Loaded<S>,
        schema: Arc<dyn Schema>,
        clock: Arc<dyn Clock>,
        rng: Arc<dyn Rng>,
    ) -> Result<(ItemReader<S>, ItemWriter<S>), String>
    where
        S::Error: std::fmt::Debug,
    {
        let shared = Arc::new(Shared::open(ledger, schema, clock, rng)?);
        let reader = ItemReader { s: shared.clone() };
        Ok((reader.clone(), ItemWriter { s: shared, reader }))
    }
}

/// The read side of an item store. Cheap to clone; never writes.
pub struct ItemReader<S: Store> {
    s: Arc<Shared<S>>,
}

impl<S: Store> Clone for ItemReader<S> {
    fn clone(&self) -> Self {
        ItemReader { s: self.s.clone() }
    }
}

impl<S: Store> ItemReader<S>
where
    S::Error: std::fmt::Debug,
{
    pub fn schema(&self) -> &Arc<dyn Schema> {
        &self.s.schema
    }

    pub fn now_ms(&self) -> i64 {
        self.s.clock.now_ms()
    }

    /// Run `f` over the current read model and the current time.
    pub fn read<R>(&self, f: impl FnOnce(&View, i64) -> R) -> R {
        self.s.read(f)
    }

    /// The ledger's size and whether writes have stopped, live.
    pub fn ledger_health(&self) -> Arc<LedgerHealth> {
        self.s.health.clone()
    }

    /// The chain head `(seq, hash hex)`, if the ledger has records.
    pub fn head(&self) -> Option<(u64, String)> {
        self.s.head()
    }

    /// Run `f` over the read model and the DISC chain state under one lock,
    /// so both are at the same head. Read-only (the custody checkpoints,
    /// FT-201, take the record hashes from it).
    pub fn read_chain<R>(&self, f: impl FnOnce(&View, &State) -> R) -> R {
        self.s.read_chain(f)
    }

    /// The write receipt of journal entry `rc`, rebuilt from the ledger.
    pub fn receipt_for(&self, rc: u64) -> Option<crate::receipt::WriteReceipt> {
        self.s.receipt_for(rc)
    }

    /// Validate a batch of item operations against the current state. Changes
    /// nothing.
    pub fn plan(
        &self,
        actor: &Actor,
        presented: Option<&Presented>,
        ops: &Value,
    ) -> Result<Planned, Refused> {
        self.s.plan(actor, false, presented, ops, 0)
    }

    /// [`ItemReader::plan`] for a caller TRON verified as the owner
    /// (`owner`), or not; the planner refuses owner-only ops otherwise.
    /// `comments` is how many comments will be committed with the plan: they
    /// count against the size of the batch (FT-1503).
    pub fn plan_as(
        &self,
        actor: &Actor,
        owner: bool,
        presented: Option<&Presented>,
        ops: &Value,
        comments: usize,
    ) -> Result<Planned, Refused> {
        self.s.plan(actor, owner, presented, ops, comments)
    }

    /// Whether `other` reads the same store as this reader.
    pub fn same_store(&self, other: &ItemReader<S>) -> bool {
        Arc::ptr_eq(&self.s, &other.s)
    }
}

/// The one write side of an item store. Not `Clone`; made only by
/// [`ItemStore::open`]. Every method appends at most one DISC batch, stamped
/// with the caller's [`Stamp`]. Derefs to its [`ItemReader`] for reads.
#[must_use = "the store's only writer; dropping it leaves the store read-only"]
pub struct ItemWriter<S: Store> {
    s: Arc<Shared<S>>,
    reader: ItemReader<S>,
}

impl<S: Store> std::ops::Deref for ItemWriter<S> {
    type Target = ItemReader<S>;
    fn deref(&self) -> &ItemReader<S> {
        &self.reader
    }
}

/// The label a batch is written with and its basis. DISC wants a basis for a
/// label of `document` or above (and for `owner`, one in an earlier sealed
/// batch): the payload hash of the newest record already in the ledger. A
/// ledger with no record yet has none, so the first write cannot carry such
/// a label and is written `ai_guess` instead.
fn label_and_basis(state: &State, stamp: &Stamp) -> (u8, Option<[u8; 32]>) {
    if stamp.label.min(stamp.ceiling) < LABEL_DOCUMENT {
        return (stamp.label, None);
    }
    match state.headers().rev().find(|h| h.kind != SEAL_KIND) {
        Some(h) => (stamp.label, Some(h.phash)),
        None => (LABEL_AI_GUESS, None),
    }
}

impl<S: Store> ItemWriter<S>
where
    S::Error: std::fmt::Debug,
{
    /// A reader of the same store.
    pub fn reader(&self) -> ItemReader<S> {
        self.reader.clone()
    }

    /// Commit a planned batch. The batch is checked again against the live
    /// state under the lock: if anything the plan read has changed, nothing
    /// is written and the conflict comes back as data.
    pub fn commit(
        &self,
        actor: &Actor,
        stamp: &Stamp,
        presented: Option<&Presented>,
        planned: &Planned,
        journal: Value,
    ) -> Result<Committed, Failure> {
        self.s
            .commit(actor, stamp, presented, planned, journal, |_, _, _| Ok(()))
    }

    /// [`ItemWriter::commit`] with one more check under the lock, after the
    /// version check: `check` gets the live state (before the batch), the
    /// batch as planned again against it, and its resolved records. An error
    /// from `check` is returned as is and nothing is written. The kernel runs
    /// its rules here.
    pub fn commit_with(
        &self,
        actor: &Actor,
        stamp: &Stamp,
        presented: Option<&Presented>,
        planned: &Planned,
        journal: Value,
        check: impl FnOnce(&View, &Planned, &[WriteRec]) -> Result<(), Failure>,
    ) -> Result<Committed, Failure> {
        self.s
            .commit(actor, stamp, presented, planned, journal, check)
    }

    /// [`ItemWriter::commit_with`], and `comments` (item, body) appended in
    /// the same ledger batch (FT-467). Comments are never locked or
    /// versioned: they are checked only for an item that exists and a body
    /// of the right length, located as `/comments/<i>/...`.
    #[allow(clippy::too_many_arguments)]
    pub fn commit_with_comments(
        &self,
        actor: &Actor,
        stamp: &Stamp,
        presented: Option<&Presented>,
        planned: &Planned,
        comments: &[(u64, String)],
        journal: Value,
        check: impl FnOnce(&View, &Planned, &[WriteRec]) -> Result<(), Failure>,
    ) -> Result<Committed, Failure> {
        self.s
            .commit_full(actor, stamp, presented, planned, comments, journal, check)
    }

    /// Append a comment. Never locked, never versioned.
    pub fn comment(
        &self,
        actor: &Actor,
        stamp: &Stamp,
        item: u64,
        body: &str,
        journal: Value,
    ) -> Result<Committed, Failure> {
        self.s.comment(actor, stamp, item, body, journal)
    }

    /// Append many comments in one ledger batch: all or nothing.
    pub fn comment_many(
        &self,
        actor: &Actor,
        stamp: &Stamp,
        comments: &[(u64, String)],
        journal: Value,
    ) -> Result<Committed, Failure> {
        self.s.comment_many(actor, stamp, comments, journal)
    }

    /// Lease `items` to `actor` for `ttl_ms`. All or nothing.
    pub fn claim(
        &self,
        actor: &Actor,
        stamp: &Stamp,
        items: &[u64],
        ttl_ms: i64,
        note: Option<String>,
        journal: Value,
    ) -> Result<ClaimGrant, Failure> {
        self.s.claim(actor, stamp, items, ttl_ms, note, journal)
    }

    /// Extend a claim.
    pub fn renew(
        &self,
        actor: &Actor,
        stamp: &Stamp,
        claim: u64,
        token: &str,
        ttl_ms: i64,
        journal: Value,
    ) -> Result<(i64, Committed), Failure> {
        self.s.renew(actor, stamp, claim, token, ttl_ms, journal)
    }

    /// Give a claim back. Without a token only the owner may (`how.owner`,
    /// which only TRON sets, from a verified principal).
    pub fn release(
        &self,
        actor: &Actor,
        stamp: &Stamp,
        claim: u64,
        token: Option<&str>,
        how: &ReleaseAs,
        journal: Value,
    ) -> Result<Committed, Failure> {
        self.s.release(actor, stamp, claim, token, how, journal)
    }

    /// Release many claims in one ledger batch: all or nothing.
    pub fn release_many(
        &self,
        actor: &Actor,
        stamp: &Stamp,
        claims: &[(u64, Option<String>)],
        how: &ReleaseAs,
        journal: Value,
    ) -> Result<Committed, Failure> {
        self.s.release_many(actor, stamp, claims, how, journal)
    }

    /// Append a journal-only record with no item writes.
    pub fn journal_only(
        &self,
        actor: &Actor,
        stamp: &Stamp,
        journal: Value,
    ) -> Result<Committed, Failure> {
        self.s.journal_only(actor, stamp, journal)
    }

    /// Record uploaded blobs (tickets-spec §6) with the engine's journal note,
    /// as one DISC batch: one `BlobRecorded` per hash not yet recorded (a hash
    /// already recorded, or named twice in the call, adds nothing). Returns,
    /// per input, whether it was already recorded, with the commit.
    pub fn record_blobs(
        &self,
        actor: &Actor,
        stamp: &Stamp,
        blobs: &[BlobIn],
        journal: Value,
    ) -> Result<(Vec<bool>, Committed), Failure> {
        self.s.record_blobs(actor, stamp, blobs, journal)
    }

    /// Append the record that says the file `hash` is forgotten (F-103), if
    /// `check` still passes under the writer lock. The bytes are not touched
    /// here: the caller deletes them only after this has been synced.
    pub fn forget_blob(
        &self,
        actor: &Actor,
        stamp: &Stamp,
        hash: &str,
        check: impl FnOnce(&View) -> Result<(), Failure>,
        journal: Value,
    ) -> Result<Committed, Failure> {
        self.s.forget_blob(actor, stamp, hash, check, journal)
    }

    /// [`ItemWriter::forget_blob`] for several files at once: under the writer
    /// lock `pick` names the ones that may still go, and a record for each and
    /// the journal blob are appended as one DISC batch. `None`: it named none,
    /// and nothing was written.
    pub fn forget_blobs(
        &self,
        actor: &Actor,
        stamp: &Stamp,
        pick: impl FnOnce(&View) -> Vec<String>,
        journal: impl FnOnce(&[String]) -> Value,
    ) -> Result<Option<Committed>, Failure> {
        self.s.forget_blobs(actor, stamp, pick, journal)
    }

    /// Append one device-action record (docs/design/devices.md §5.2) with the
    /// engine's journal note, as one DISC batch. Returns its number (`DA-n`)
    /// with the commit.
    pub fn device_action(
        &self,
        actor: &Actor,
        stamp: &Stamp,
        rec: DeviceActionRec,
        journal: impl FnOnce(u64) -> Value,
    ) -> Result<(u64, Committed), Failure> {
        self.s.device_action(actor, stamp, rec, journal)
    }

    /// The shared engine's commit: under the store lock, run `check` against
    /// the live state, then append `recs` and the journal blob as one DISC
    /// batch, or append nothing.
    pub fn commit_checked<E>(
        &self,
        actor: &Actor,
        stamp: &Stamp,
        now_ms: i64,
        recs: &[WriteRec],
        check: impl FnOnce(&View) -> Result<(), E>,
        blob: impl FnOnce(u64, &BTreeMap<u64, u32>) -> Value,
    ) -> Result<Committed, CommitErr<E>> {
        self.s
            .commit_checked(actor, stamp, now_ms, recs, check, blob)
    }

    /// Take a hold on one item for the shared engine, or renew the caller's own.
    #[allow(clippy::too_many_arguments)]
    pub fn hold_acquire(
        &self,
        who: &Actor,
        stamp: &Stamp,
        item: u64,
        ttl_ms: i64,
        now_ms: i64,
        max_ttl_ms: i64,
        max_per_holder: usize,
    ) -> Result<HoldInfo, HoldErr> {
        self.s
            .hold_acquire(who, stamp, item, ttl_ms, now_ms, max_ttl_ms, max_per_holder)
    }

    /// Give back a hold the caller has and that is still live.
    pub fn hold_release(
        &self,
        who: &Actor,
        stamp: &Stamp,
        claim: u64,
        now_ms: i64,
    ) -> Result<(), HoldErr> {
        self.s.hold_release(who, stamp, claim, now_ms)
    }

    /// Flush everything appended so far to stable storage.
    pub fn sync(&self) -> Result<(), String> {
        self.s.sync()
    }
}

/// The note on a claim made through the shared write engine's hold calls. It
/// tells an engine hold from a claim made with the interim `claim` tool; the
/// interim tool refuses notes that start with it.
pub const ENGINE_HOLD_NOTE: &str = "mws.hold";

pub const MIN_TTL_MS: i64 = 1_000;
pub const DEFAULT_TTL_MS: i64 = 900_000;
pub const MAX_TTL_MS: i64 = 3_600_000;
pub const MAX_COMMENT_CHARS: usize = 4000;
/// The most targets one batch call takes (comments, releases).
pub const MAX_BATCH: usize = 50;

/// One blob to record: its SHA-256 (64 lowercase hex digits), size and the
/// media type sniffed from its bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlobIn {
    pub hash: String,
    pub size: u64,
    pub mime: String,
}

impl BlobIn {
    fn check(&self) -> Result<(), String> {
        if self.hash.len() != 64
            || !self
                .hash
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err("hash is 64 lowercase hex digits (SHA-256)".into());
        }
        if self.mime.is_empty()
            || self.mime.len() > 100
            || !self.mime.bytes().all(|b| b.is_ascii_graphic())
            || !self.mime.contains('/')
        {
            return Err("mime is a media type like image/png".into());
        }
        Ok(())
    }
}

impl<S: Store> Shared<S>
where
    S::Error: std::fmt::Debug,
{
    /// Open over `ledger`, replaying whatever its store holds unless that
    /// was done already.
    fn open(
        ledger: Loaded<S>,
        schema: Arc<dyn Schema>,
        clock: Arc<dyn Clock>,
        rng: Arc<dyn Rng>,
    ) -> Result<Self, String> {
        for k in schema.kinds() {
            if !crate::ids::valid_prefix(&k.prefix) {
                return Err(format!(
                    "kind {} has id prefix {:?}; a prefix is one to three capital letters",
                    k.name, k.prefix
                ));
            }
        }
        let Loaded { store, state } = ledger;
        let state = match state {
            Some(state) => {
                let n = store
                    .len()
                    .map_err(|e| format!("ledger does not load: {e:?}"))?;
                if n != state.len() as u64 {
                    return Err(format!(
                        "ledger does not load: the verified state holds {} records, the store {n}",
                        state.len()
                    ));
                }
                state
            }
            None => disc::load_released(&store, &Sha256Digest)
                .map_err(|e| format!("ledger does not load: {e:?}"))?,
        };
        let mut registry = Registry::new();
        for k in kinds::ALL {
            registry.set_current(k, 1).map_err(|e| format!("{e:?}"))?;
        }
        // Created records written before per-prefix numbering carry no prefix
        registry
            .add_step(kinds::CREATED, 1, 2, crate::model::upcast_created_v1)
            .map_err(|e| format!("{e:?}"))?;
        // Link records written before links had their own `LK-n` stream sat
        // on the source item's stream and named the far end by number
        registry
            .add_step(kinds::LINK_ADDED, 1, 2, crate::model::upcast_link_added_v1)
            .map_err(|e| format!("{e:?}"))?;
        registry
            .add_step(
                kinds::LINK_REMOVED,
                1,
                2,
                crate::model::upcast_link_removed_v1,
            )
            .map_err(|e| format!("{e:?}"))?;
        let mut stream_ver = BTreeMap::new();
        // one entry at a time: a list of them all would be a second copy of
        // every payload while the read model is built (FT-1913)
        // the projection's own start, not a default: numbers begin at 1
        let mut view = <ItemsProjection as trail::Projection>::empty();
        for h in state.headers() {
            if h.kind == disc::SEAL_KIND {
                continue;
            }
            stream_ver.insert(h.stream, h.sver);
            let payload = state
                .payload(h.seq, &Sha256Digest)
                .map_err(|e| format!("ledger does not load: {e}"))?;
            let entry = entry_with(&h, payload.into_owned());
            trail::fold_into::<ItemsProjection>(&registry, &mut view, &[entry])
                .map_err(|e| format!("ledger does not read: {e:?}"))?;
        }
        view.compact();
        if !view.bad.is_empty() {
            return Err(format!(
                "ledger has {} records this version cannot read (first at seq {})",
                view.bad.len(),
                view.bad[0]
            ));
        }
        // the read model is built: the payloads can stay on disk (FT-1913)
        let mut state = state;
        if let Some(source) = store.payload_source() {
            state.release_payloads(source);
        }
        Ok(Shared {
            health: Arc::new(LedgerHealth::new(&state)),
            inner: Mutex::new(Inner {
                store,
                state,
                view,
                registry,
                stream_ver,
                poisoned: None,
            }),
            schema,
            clock,
            rng,
        })
    }

    fn lock(&self) -> MutexGuard<'_, Inner<S>> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Run `f` over the current read model and the current time.
    pub fn read<R>(&self, f: impl FnOnce(&View, i64) -> R) -> R {
        let g = self.lock();
        f(&g.view, self.clock.now_ms())
    }

    /// The chain head `(seq, hash hex)`, if the ledger has records.
    pub fn head(&self) -> Option<(u64, String)> {
        self.lock().state.head().map(|h| (h.seq, hex(&h.h)))
    }

    /// Run `f` over the read model and the chain state under one lock.
    pub fn read_chain<R>(&self, f: impl FnOnce(&View, &State) -> R) -> R {
        let g = self.lock();
        f(&g.view, &g.state)
    }

    /// The write receipt of journal entry `rc`: its seqs from the journal,
    /// the hash of its last record from the chain. None if `rc` is unknown.
    pub fn receipt_for(&self, rc: u64) -> Option<crate::receipt::WriteReceipt> {
        let g = self.lock();
        let j = g.view.journal.get(&rc)?;
        let last = j.first_seq + u64::from(j.count.max(1)) - 1;
        let h = g.state.hash_of(last)?;
        Some(crate::receipt::WriteReceipt::new(
            j.first_seq,
            j.count,
            &hex(h),
        ))
    }

    /// Validate a batch of item operations against the current state, and that
    /// it fits in one ledger batch with `comments` comments. Changes nothing.
    pub fn plan(
        &self,
        actor: &Actor,
        owner: bool,
        presented: Option<&Presented>,
        ops: &Value,
        comments: usize,
    ) -> Result<Planned, Refused> {
        // Only a `where` needs the live state to parse; everything else is
        // parsed and expanded before the lock is taken. Shape problems do not
        // stop the semantic checks on the ops that parsed: one call returns
        // both (FT-350).
        // a plan of only comments (FT-1665): the kernel has taken them out,
        // so there is no item op to parse
        let early = if comments > 0 && ops.as_array().is_some_and(Vec::is_empty) {
            Some((Vec::new(), Vec::new()))
        } else if plan::needs_view(ops) {
            None
        } else {
            Some(plan::parse_ops_partial(&*self.schema, None, ops))
        };
        let g = self.lock();
        let now = self.clock.now_ms();
        let parsed = match early {
            Some(p) => p,
            None => plan::parse_ops_partial(&*self.schema, Some((&g.view, now)), ops),
        };
        let planned = plan::plan_partial(
            &*self.schema,
            &g.view,
            now,
            actor,
            owner,
            presented,
            ops,
            parsed,
        )?;
        crate::size::check(&*self.schema, &g.view, &planned, comments, ops)
            .map_err(Refused::one)?;
        Ok(planned)
    }

    /// Commit a planned batch. The batch is checked again against the live
    /// state under the lock: if anything the plan read has changed, nothing
    /// is written and the conflict comes back as data. Then `check` sees the
    /// live state, the batch as planned again under the lock and its resolved
    /// records; an error from it appends nothing.
    pub fn commit(
        &self,
        actor: &Actor,
        stamp: &Stamp,
        presented: Option<&Presented>,
        planned: &Planned,
        journal: Value,
        check: impl FnOnce(&View, &Planned, &[WriteRec]) -> Result<(), Failure>,
    ) -> Result<Committed, Failure> {
        self.commit_full(actor, stamp, presented, planned, &[], journal, check)
    }

    /// [`Self::commit`], with `comments` (item, body) appended to the same
    /// batch after the item records (FT-467); their numbers go into the
    /// journal record as `comments`, as a comment batch's do.
    #[allow(clippy::too_many_arguments)]
    pub fn commit_full(
        &self,
        actor: &Actor,
        stamp: &Stamp,
        presented: Option<&Presented>,
        planned: &Planned,
        comments: &[(u64, String)],
        journal: Value,
        check: impl FnOnce(&View, &Planned, &[WriteRec]) -> Result<(), Failure>,
    ) -> Result<Committed, Failure> {
        let mut g = self.lock();
        let now = self.clock.now_ms();
        if !comments.is_empty() {
            let problems = comment_problems(&g.view, comments);
            if !problems.is_empty() {
                return Err(batch_failure(problems));
            }
        }
        // a `where` picks its items when planned; if the live state would
        // pick others now, the plan is stale
        plan::recheck_bound(&*self.schema, &g.view, now, &planned.ops)?;
        let live = plan::plan_parsed_as(
            &*self.schema,
            &g.view,
            now,
            actor,
            planned.owner,
            presented,
            planned.ops.clone(),
        )?;
        // The same per-field rule as at plan time (tickets spec §2): the
        // live plan above already re-planned every stale op whose fields
        // nobody touched, and refused a real overlap. What is left to check
        // is that what moved since the plan changes nothing the caller was
        // shown: if the live plan's effects (the knock-ons included) differ
        // from the previewed ones, nothing is written and the fresh plan
        // comes back, so nobody applies a preview they did not see.
        let mut replanned = live.replanned.clone();
        {
            let moved: Vec<(u64, u32, u32)> = planned
                .reads
                .keys()
                .chain(live.reads.keys())
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .filter_map(|id| {
                    let (a, b) = (planned.reads.get(id), live.reads.get(id));
                    (a != b).then(|| {
                        let cur = b
                            .copied()
                            .or_else(|| g.view.items.get(id).map(|i| i.version))
                            .unwrap_or(0);
                        (*id, a.copied().unwrap_or(0), cur)
                    })
                })
                .collect();
            // a tag, untag or link by id another writer did first merges
            // (FT-1666)
            if live.effects != planned.effects
                && live.effects != plan::effects_still_to_do(&*self.schema, &g.view, planned)
            {
                let conflicts: Vec<Conflict> = moved
                    .iter()
                    .map(|(id, v0, cur)| drift_conflict(&g.view, *id, *v0, *cur))
                    .collect();
                let problems: Vec<Problem> = conflicts
                    .iter()
                    .map(|c| {
                        Problem::new(
                            c.path.clone(),
                            "conflict",
                            if c.expected == 0 {
                                format!("{} was not read by the plan, but the plan made again now depends on it (v:{} now) and would do something else than the preview showed; nothing was written", plan::fmt_id(&*self.schema, &g.view, c.id), c.current)
                            } else {
                                format!("{} changed since the plan read it (v:{} then, v:{} now), and the plan made again now would do something else than the preview showed; nothing was written", plan::fmt_id(&*self.schema, &g.view, c.id), c.expected, c.current)
                            },
                        )
                        .fix("look at fresh_plan (what it would do now) and plan again")
                    })
                    .collect();
                let mut problems = problems;
                if problems.is_empty() {
                    // nothing the plan read moved, but something it looked
                    // at (another question, a blocker) did
                    problems.push(
                        Problem::new(
                            "",
                            "conflict",
                            "the plan made again now would do something else than the preview showed; nothing was written",
                        )
                        .fix("look at fresh_plan (what it would do now) and plan again"),
                    );
                }
                return Err(Failure {
                    code: "conflict",
                    message: "the state changed since the plan was made and the plan would now do something else; nothing was written".to_owned(),
                    problems,
                    conflicts,
                    details: serde_json::json!({"fresh_plan": {
                        "preview": live.preview,
                        "replanned": live.replanned.iter().map(Replanned::to_json).collect::<Vec<_>>(),
                        "warnings": live.warnings.iter().map(|w| w.to_json()).collect::<Vec<_>>(),
                    }}),
                    ..Default::default()
                });
            }
            // the same effects: what moved is only re-planned over
            for (id, v0, cur) in moved {
                if v0 == 0 || replanned.iter().any(|r| r.id == id) {
                    continue;
                }
                let others: Vec<String> = g
                    .view
                    .items
                    .get(&id)
                    .map(|it| {
                        let mut ch: Vec<String> = it
                            .history
                            .iter()
                            .filter(|h| h.version > v0 && plan::is_change(h))
                            .flat_map(|h| plan::changes_of(&h.ev))
                            .map(|c| plan::field_name(&c))
                            .collect();
                        ch.sort();
                        ch.dedup();
                        ch
                    })
                    .unwrap_or_default();
                replanned.push(Replanned {
                    id,
                    from: v0,
                    to: cur,
                    others_changed: others,
                });
            }
        }
        let crate::rec::Resolved {
            mut recs,
            created,
            handles,
        } = crate::rec::resolve(&*self.schema, &g.view, &live)
            .map_err(|m| Failure::new("internal_error", m))?;
        confirm_his_closes(&g.view, &journal, &mut recs);
        check(&g.view, &live, &recs)?;
        let mut evs = events_for(&g.view, &self.schema.link_table(), &recs)
            .map_err(|m| Failure::new("internal_error", m))?;
        let mut journal = journal;
        note_reasons_at(&mut journal, &live, &recs);
        if !comments.is_empty() {
            let first = g.view.next_comment;
            if let Some(o) = journal.as_object_mut() {
                o.insert(
                    "comments".into(),
                    (first..first + comments.len() as u64)
                        .collect::<Vec<_>>()
                        .into(),
                );
            }
            evs.extend(comment_events(first, comments));
        }
        let mut c = self.write(&mut g, actor, stamp, now, evs, journal)?;
        c.created = created;
        c.handles = handles;
        c.replanned = replanned;
        Ok(c)
    }

    /// Append a comment. Never locked, never versioned: comments are
    /// append-only and merge with any other writer.
    pub fn comment(
        &self,
        actor: &Actor,
        stamp: &Stamp,
        item: u64,
        body: &str,
        journal: Value,
    ) -> Result<Committed, Failure> {
        let mut g = self.lock();
        let now = self.clock.now_ms();
        match g.view.items.get(&item) {
            Some(i) if !i.voided => {}
            // one wording for a voided item (FT-1061)
            Some(i) => {
                return Err(Failure::new(
                    "not_found",
                    format!("{}; it takes no comments", i.voided_text()),
                ));
            }
            None => {
                return Err(Failure::new(
                    "not_found",
                    format!("item {} does not exist", crate::ids::display(item)),
                ));
            }
        }
        let n = body.chars().count();
        if n == 0 || n > MAX_COMMENT_CHARS || !has_visible(body) {
            return Err(Failure::new(
                "invalid_argument",
                format!("body must be 1 to {MAX_COMMENT_CHARS} characters and not blank"),
            ));
        }
        let no = g.view.next_comment;
        let ev = Event::Commented {
            item,
            no,
            body: body.to_owned(),
        };
        self.write_streams(
            &mut g,
            actor,
            stamp,
            now,
            vec![(COMMENT_BASE + item, ev)],
            journal,
        )
    }

    /// Append many comments in one ledger batch: all or nothing. Every
    /// problem is reported at once, located as `/comments/<i>/...`.
    pub fn comment_many(
        &self,
        actor: &Actor,
        stamp: &Stamp,
        comments: &[(u64, String)],
        journal: Value,
    ) -> Result<Committed, Failure> {
        let mut g = self.lock();
        let now = self.clock.now_ms();
        if comments.is_empty() || comments.len() > MAX_BATCH {
            return Err(Failure::new(
                "invalid_argument",
                format!("comment on 1 to {MAX_BATCH} items per call"),
            ));
        }
        let problems = comment_problems(&g.view, comments);
        if !problems.is_empty() {
            return Err(batch_failure(problems));
        }
        let first = g.view.next_comment;
        // the comment numbers go into the journal record, so a replay can name them
        let mut journal = journal;
        if let Some(o) = journal.as_object_mut() {
            o.insert(
                "comments".into(),
                (first..first + comments.len() as u64)
                    .collect::<Vec<_>>()
                    .into(),
            );
        }
        let evs = comment_events(first, comments);
        self.write_streams(&mut g, actor, stamp, now, evs, journal)
    }

    /// Lease `items` to `actor` for `ttl_ms`. All or nothing. The token is
    /// returned once; only its hash is stored.
    pub fn claim(
        &self,
        actor: &Actor,
        stamp: &Stamp,
        items: &[u64],
        ttl_ms: i64,
        note: Option<String>,
        journal: Value,
    ) -> Result<ClaimGrant, Failure> {
        let mut g = self.lock();
        let now = self.clock.now_ms();
        if note
            .as_deref()
            .is_some_and(|n| n.starts_with(ENGINE_HOLD_NOTE))
        {
            return Err(Failure::new(
                "invalid_argument",
                format!("a claim note cannot start with {ENGINE_HOLD_NOTE}"),
            ));
        }
        if items.is_empty() || items.len() > 50 {
            return Err(Failure::new("invalid_argument", "claim 1 to 50 items"));
        }
        if !(MIN_TTL_MS..=MAX_TTL_MS).contains(&ttl_ms) {
            return Err(Failure::new(
                "invalid_argument",
                format!(
                    "ttl must be between {} and {} seconds",
                    MIN_TTL_MS / 1000,
                    MAX_TTL_MS / 1000
                ),
            ));
        }
        let mut gens = BTreeMap::new();
        let mut problems = Vec::new();
        let mut first_locked: Option<Value> = None;
        for (i, id) in items.iter().enumerate() {
            let p = format!("/ids/{i}");
            match g.view.items.get(id) {
                None => problems.push(Problem::new(
                    p,
                    "not_found",
                    format!("item {} does not exist", crate::ids::display(*id)),
                )),
                Some(it) if it.voided => {
                    problems.push(Problem::new(p, "not_found", it.voided_text()))
                }
                Some(it) if it.closed.is_some() => problems.push(Problem::new(
                    p,
                    "illegal_state",
                    format!("item {} is closed", crate::ids::display(*id)),
                )),
                Some(_) => {
                    // FT-1062: an item the same caller already holds can come
                    // into a new claim with others: the new claim holds it at
                    // the next generation, and the older one is superseded
                    let own = |c: &crate::model::ClaimRec| {
                        c.holder.agent == actor.agent && c.holder.session == actor.session
                    };
                    if let Some(c) = g.view.live_claim(*id, now).filter(|c| !own(c)) {
                        first_locked.get_or_insert(serde_json::json!({"held_by": c.holder.agent, "session": c.holder.session, "claim": format!("cl-{}", c.no), "expires_ms": c.expires_ms}));
                        problems.push(
                            Problem::new(
                                p,
                                "locked",
                                format!(
                                    "item {} is held by {} until t={} ms (cl-{})",
                                    crate::ids::display(*id),
                                    c.holder.agent,
                                    c.expires_ms,
                                    c.no
                                ),
                            )
                            .fix("renew your own claim with its token, or wait for expiry")
                            .extra(serde_json::json!({"holder": c.holder.agent, "session": c.holder.session, "claim": format!("cl-{}", c.no), "expires_ms": c.expires_ms})),
                        );
                    } else {
                        gens.insert(*id, g.view.item_gen.get(id).copied().unwrap_or(0) + 1);
                    }
                }
            }
        }
        if !problems.is_empty() {
            let code = if first_locked.is_some() {
                "locked"
            } else {
                problems[0].code
            };
            return Err(Failure {
                code,
                message: format!("{} problem(s); nothing was claimed", problems.len()),
                problems,
                details: first_locked.unwrap_or(Value::Null),
                ..Default::default()
            });
        }
        let mut raw = [0u8; 32];
        self.rng.fill(&mut raw);
        let token = hex(&raw);
        let no = g.view.next_claim;
        let expires = now + ttl_ms;
        let ev = Event::ClaimAcquired {
            claim: no,
            items: gens.iter().map(|(a, b)| (*a, *b)).collect(),
            token_hash: sha256_hex(token.as_bytes()),
            ttl_ms,
            expires_ms: expires,
            note,
        };
        let committed = self.write_streams(
            &mut g,
            actor,
            stamp,
            now,
            vec![(CLAIM_BASE + no, ev)],
            journal,
        )?;
        Ok(ClaimGrant {
            claim: no,
            token,
            items: gens,
            expires_ms: expires,
            committed,
        })
    }

    fn own_claim<'a>(
        &self,
        g: &'a Inner<S>,
        claim: u64,
        token: &str,
    ) -> Result<&'a crate::model::ClaimRec, Failure> {
        let c = g.view.claims.get(&claim).ok_or_else(|| {
            Failure::new(
                "claim_not_found",
                format!("claim cl-{claim} does not exist"),
            )
        })?;
        if c.token_hash != sha256_hex(token.as_bytes()) {
            return Err(Failure::new(
                "not_permitted",
                "the claim token does not match",
            ));
        }
        Ok(c)
    }

    /// Extend a claim. Allowed after expiry only while no item of it has been
    /// claimed again (its generations still stand).
    pub fn renew(
        &self,
        actor: &Actor,
        stamp: &Stamp,
        claim: u64,
        token: &str,
        ttl_ms: i64,
        journal: Value,
    ) -> Result<(i64, Committed), Failure> {
        let mut g = self.lock();
        let now = self.clock.now_ms();
        if !(MIN_TTL_MS..=MAX_TTL_MS).contains(&ttl_ms) {
            return Err(Failure::new(
                "invalid_argument",
                format!(
                    "ttl must be between {} and {} seconds",
                    MIN_TTL_MS / 1000,
                    MAX_TTL_MS / 1000
                ),
            ));
        }
        let c = self.own_claim(&g, claim, token)?;
        if c.released {
            return Err(Failure::new(
                "claim_expired",
                format!("cl-{claim} was released; claim again"),
            ));
        }
        for (id, gen_no) in &c.items {
            if g.view.item_gen.get(id) != Some(gen_no) {
                return Err(Failure::new(
                    "stale_generation",
                    format!(
                        "item {} was claimed again since; cl-{claim} no longer holds it",
                        crate::ids::display(*id)
                    ),
                ));
            }
        }
        let expires = now + ttl_ms;
        let ev = Event::ClaimRenewed {
            claim,
            expires_ms: expires,
        };
        let committed = self.write_streams(
            &mut g,
            actor,
            stamp,
            now,
            vec![(CLAIM_BASE + claim, ev)],
            journal,
        )?;
        Ok((expires, committed))
    }

    /// Is the caller allowed to release `claim`? With the token anyone
    /// holding it may; without it only the owner (tickets spec §8.2.2:
    /// owner beats claims). A non-owner without the token is refused
    /// `not_permitted`, the holder included: its identity is self-asserted.
    fn release_check(
        &self,
        g: &Inner<S>,
        claim: u64,
        token: Option<&str>,
        how: &ReleaseAs,
    ) -> Result<(), Failure> {
        let c = match token {
            Some(t) if !how.owner => self.own_claim(g, claim, t)?,
            // the owner needs no token; one sent along is not checked
            _ if how.owner => g.view.claims.get(&claim).ok_or_else(|| {
                Failure::new(
                    "claim_not_found",
                    format!("claim cl-{claim} does not exist"),
                )
            })?,
            _ => {
                if !g.view.claims.contains_key(&claim) {
                    return Err(Failure::new(
                        "claim_not_found",
                        format!("claim cl-{claim} does not exist"),
                    ));
                }
                return Err(Failure::new(
                    "not_permitted",
                    "a claim is released with its token; only the owner may release one without it",
                ));
            }
        };
        if c.released {
            return Err(Failure::new(
                "illegal_state",
                format!("cl-{claim} is already released"),
            ));
        }
        Ok(())
    }

    /// The ledger record of a release: an owner release is marked, so the
    /// generation moves on and each item's history shows it.
    fn release_event(claim: u64, how: &ReleaseAs) -> Event {
        Event::ClaimReleased {
            claim,
            owner: how.owner,
            reason: how.reason.clone(),
        }
    }

    pub fn release(
        &self,
        actor: &Actor,
        stamp: &Stamp,
        claim: u64,
        token: Option<&str>,
        how: &ReleaseAs,
        journal: Value,
    ) -> Result<Committed, Failure> {
        let mut g = self.lock();
        let now = self.clock.now_ms();
        self.release_check(&g, claim, token, how)?;
        let ev = Self::release_event(claim, how);
        self.write_streams(
            &mut g,
            actor,
            stamp,
            now,
            vec![(CLAIM_BASE + claim, ev)],
            journal,
        )
    }

    /// Release many claims in one ledger batch: all or nothing. Every problem
    /// is reported at once, located as `/claims/<i>`.
    pub fn release_many(
        &self,
        actor: &Actor,
        stamp: &Stamp,
        claims: &[(u64, Option<String>)],
        how: &ReleaseAs,
        journal: Value,
    ) -> Result<Committed, Failure> {
        let mut g = self.lock();
        let now = self.clock.now_ms();
        if claims.is_empty() || claims.len() > MAX_BATCH {
            return Err(Failure::new(
                "invalid_argument",
                format!("release 1 to {MAX_BATCH} claims per call"),
            ));
        }
        let mut problems = Vec::new();
        // FT-1062: a claim already released is not a fault of the batch (a
        // single release of it answers no_change): it is left out, once its
        // token has been checked like any other
        let mut already = Vec::new();
        for (i, (claim, token)) in claims.iter().enumerate() {
            if claims[..i].iter().any(|(c, _)| c == claim) {
                problems.push(Problem::new(
                    format!("/claims/{i}"),
                    "invalid_argument",
                    format!("cl-{claim} appears twice in this call"),
                ));
            } else if let Err(f) = self.release_check(&g, *claim, token.as_deref(), how) {
                if f.code == "illegal_state" && f.message.ends_with("is already released") {
                    already.push(*claim);
                } else {
                    problems.push(Problem::new(format!("/claims/{i}"), f.code, f.message));
                }
            }
        }
        if !problems.is_empty() {
            return Err(batch_failure(problems));
        }
        let evs: Vec<_> = claims
            .iter()
            .filter(|(c, _)| !already.contains(c))
            .map(|(c, _)| (CLAIM_BASE + c, Self::release_event(*c, how)))
            .collect();
        if evs.is_empty() {
            return Err(Failure::new(
                "illegal_state",
                "every claim named is already released",
            ));
        }
        self.write_streams(&mut g, actor, stamp, now, evs, journal)
    }

    /// Append a journal-only record (the write engine's refusal or outcome
    /// note) with no item writes.
    pub fn journal_only(
        &self,
        actor: &Actor,
        stamp: &Stamp,
        journal: Value,
    ) -> Result<Committed, Failure> {
        let mut g = self.lock();
        let now = self.clock.now_ms();
        self.write_streams(&mut g, actor, stamp, now, vec![], journal)
    }

    /// See [`ItemWriter::record_blobs`].
    pub fn record_blobs(
        &self,
        actor: &Actor,
        stamp: &Stamp,
        blobs: &[BlobIn],
        journal: Value,
    ) -> Result<(Vec<bool>, Committed), Failure> {
        let mut g = self.lock();
        let now = self.clock.now_ms();
        if blobs.is_empty() || blobs.len() > MAX_BATCH {
            return Err(Failure::new(
                "invalid_argument",
                format!("record 1 to {MAX_BATCH} blobs per call"),
            ));
        }
        let mut problems = Vec::new();
        for (i, b) in blobs.iter().enumerate() {
            if let Err(m) = b.check() {
                problems.push(Problem::new(format!("/blobs/{i}"), "invalid_argument", m));
            }
        }
        if !problems.is_empty() {
            return Err(batch_failure(problems));
        }
        let mut no = g.view.next_blob;
        let mut existed = Vec::with_capacity(blobs.len());
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        let mut evs = Vec::new();
        for b in blobs {
            if let Some(m) = g.view.forgotten_refusal(&b.hash) {
                return Err(Failure::new("invalid_argument", m));
            }
            let had = g.view.blobs.contains_key(&b.hash) || seen.contains(b.hash.as_str());
            existed.push(had);
            if !had {
                seen.insert(&b.hash);
                evs.push((
                    BLOB_BASE + no,
                    Event::BlobRecorded {
                        no,
                        hash: b.hash.clone(),
                        size: b.size,
                        mime: b.mime.clone(),
                    },
                ));
                no += 1;
            }
        }
        let c = self.write_streams(&mut g, actor, stamp, now, evs, journal)?;
        Ok((existed, c))
    }

    /// See [`ItemWriter::forget_blob`].
    pub fn forget_blob(
        &self,
        actor: &Actor,
        stamp: &Stamp,
        hash: &str,
        check: impl FnOnce(&View) -> Result<(), Failure>,
        journal: Value,
    ) -> Result<Committed, Failure> {
        let mut g = self.lock();
        let now = self.clock.now_ms();
        check(&g.view)?;
        let Some(no) = g.view.blobs.get(hash).map(|b| b.no) else {
            return Err(Failure::new("not_found", "no such stored file"));
        };
        let ev = Event::BlobForgotten {
            hash: hash.to_owned(),
        };
        self.write_streams(
            &mut g,
            actor,
            stamp,
            now,
            vec![(BLOB_BASE + no, ev)],
            journal,
        )
    }

    /// See [`ItemWriter::forget_blobs`].
    pub fn forget_blobs(
        &self,
        actor: &Actor,
        stamp: &Stamp,
        pick: impl FnOnce(&View) -> Vec<String>,
        journal: impl FnOnce(&[String]) -> Value,
    ) -> Result<Option<Committed>, Failure> {
        let mut g = self.lock();
        let now = self.clock.now_ms();
        let hashes = pick(&g.view);
        if hashes.is_empty() {
            return Ok(None);
        }
        let mut evs = Vec::with_capacity(hashes.len());
        for hash in &hashes {
            let Some(no) = g.view.blobs.get(hash).map(|b| b.no) else {
                return Err(Failure::new("not_found", "no such stored file"));
            };
            let ev = Event::BlobForgotten { hash: hash.clone() };
            evs.push((BLOB_BASE + no, ev));
        }
        let blob = journal(&hashes);
        self.write_streams(&mut g, actor, stamp, now, evs, blob)
            .map(Some)
    }

    /// Append one device-action record and the journal note (see
    /// [`ItemWriter::device_action`]). `journal` gets the record's number.
    pub fn device_action(
        &self,
        actor: &Actor,
        stamp: &Stamp,
        rec: DeviceActionRec,
        journal: impl FnOnce(u64) -> Value,
    ) -> Result<(u64, Committed), Failure> {
        let mut g = self.lock();
        let now = self.clock.now_ms();
        let no = g.view.next_da;
        let blob = journal(no);
        let c = self.write_streams(
            &mut g,
            actor,
            stamp,
            now,
            vec![(
                DEVICE_BASE + no,
                Event::DeviceAction {
                    no,
                    rec: Box::new(rec),
                },
            )],
            blob,
        )?;
        Ok((no, c))
    }

    /// The shared engine's commit: under the store lock, run `check` against
    /// the live state, then append `recs` and the journal blob as one DISC
    /// batch, or append nothing. `blob` is made once the write's number and the
    /// versions it leaves are known. Created ids must be the next free ids in
    /// order; if another writer took them since the caller chose them, nothing
    /// is written and [`CommitErr::IdsMoved`] says so.
    pub fn commit_checked<E>(
        &self,
        actor: &Actor,
        stamp: &Stamp,
        now_ms: i64,
        recs: &[WriteRec],
        check: impl FnOnce(&View) -> Result<(), E>,
        blob: impl FnOnce(u64, &BTreeMap<u64, u32>) -> Value,
    ) -> Result<Committed, CommitErr<E>> {
        let mut g = self.lock();
        check(&g.view).map_err(CommitErr::Check)?;
        let mut created = Vec::new();
        // per prefix, the next number the store would hand out
        let mut want: BTreeMap<String, u64> = BTreeMap::new();
        for r in recs {
            if let WriteRec::Create { id, kind, .. } = r {
                let prefix = crate::ids::split_id(*id)
                    .map(|(p, _)| p)
                    .unwrap_or_default();
                // the kind decides the prefix; an id of another prefix is a bug
                // or a forged record
                if self.schema.kind(kind).map(|k| k.prefix.as_str()) != Some(prefix.as_str()) {
                    return Err(CommitErr::Failed(Failure::new(
                        "invalid_argument",
                        format!(
                            "{} is not an id of kind {kind}; nothing was written",
                            crate::ids::display(*id)
                        ),
                    )));
                }
                let n = want
                    .entry(prefix.clone())
                    .or_insert_with(|| g.view.next_number(&prefix));
                let next = crate::ids::make_id(&prefix, *n).unwrap_or(0);
                if *id != next {
                    return Err(CommitErr::IdsMoved {
                        chosen: *id,
                        next_free: next,
                    });
                }
                created.push((*id, kind.clone()));
                *n += 1;
            }
        }
        let evs = events_for(&g.view, &self.schema.link_table(), recs)
            .map_err(|m| CommitErr::Failed(Failure::new("invalid_argument", m)))?;
        let mut c = self
            .write_streams_with(&mut g, actor, stamp, now_ms, evs, blob)
            .map_err(CommitErr::Failed)?;
        c.created = created;
        Ok(c)
    }

    /// Take a hold on one item for the shared engine, or renew the caller's
    /// own (same fence). The fence is the item's claim generation: it rises
    /// with every acquire and lives in the ledger, so it never repeats.
    #[allow(clippy::too_many_arguments)]
    pub fn hold_acquire(
        &self,
        who: &Actor,
        stamp: &Stamp,
        item: u64,
        ttl_ms: i64,
        now_ms: i64,
        max_ttl_ms: i64,
        max_per_holder: usize,
    ) -> Result<HoldInfo, HoldErr> {
        let mut g = self.lock();
        if ttl_ms <= 0 || ttl_ms > max_ttl_ms {
            return Err(HoldErr::BadTtl);
        }
        match g.view.items.get(&item) {
            Some(i) if !i.voided => {}
            _ => return Err(HoldErr::NoSuchItem),
        }
        let expires = now_ms.saturating_add(ttl_ms);
        if let Some(c) = g.view.live_claim(item, now_ms) {
            // An interim claim is never renewed or taken over here, not even
            // by its own holder: it keeps its token rules.
            if !is_engine_hold(c) || c.holder != *who {
                return Err(HoldErr::Locked {
                    held_by: Some(c.holder.clone()),
                });
            }
            let claim = c.no;
            let fence = c.items[&item];
            let ev = Event::ClaimRenewed {
                claim,
                expires_ms: expires,
            };
            self.write_streams(
                &mut g,
                who,
                stamp,
                now_ms,
                vec![(CLAIM_BASE + claim, ev)],
                serde_json::json!({"mws": "hold.renew", "claim": claim}),
            )
            .map_err(HoldErr::Failed)?;
            return Ok(HoldInfo {
                claim,
                item,
                holder: who.clone(),
                fence,
                expires_ms: expires,
            });
        }
        let mine = g
            .view
            .claims
            .values()
            .filter(|c| is_engine_hold(c) && c.live(now_ms) && c.holder == *who)
            .count();
        if mine >= max_per_holder {
            return Err(HoldErr::TooMany);
        }
        let fence = g.view.item_gen.get(&item).copied().unwrap_or(0) + 1;
        let mut raw = [0u8; 32];
        self.rng.fill(&mut raw);
        let no = g.view.next_claim;
        let ev = Event::ClaimAcquired {
            claim: no,
            items: vec![(item, fence)],
            token_hash: sha256_hex(hex(&raw).as_bytes()),
            ttl_ms,
            expires_ms: expires,
            note: Some(ENGINE_HOLD_NOTE.to_owned()),
        };
        self.write_streams(
            &mut g,
            who,
            stamp,
            now_ms,
            vec![(CLAIM_BASE + no, ev)],
            serde_json::json!({"mws": "hold.acquire", "claim": no}),
        )
        .map_err(HoldErr::Failed)?;
        Ok(HoldInfo {
            claim: no,
            item,
            holder: who.clone(),
            fence,
            expires_ms: expires,
        })
    }

    /// Give back a hold the caller has and that is still live.
    pub fn hold_release(
        &self,
        who: &Actor,
        stamp: &Stamp,
        claim: u64,
        now_ms: i64,
    ) -> Result<(), HoldErr> {
        let mut g = self.lock();
        match g.view.claims.get(&claim) {
            Some(c) if is_engine_hold(c) && c.live(now_ms) && c.holder == *who => {}
            _ => return Err(HoldErr::NoSuchHold),
        }
        self.write_streams(
            &mut g,
            who,
            stamp,
            now_ms,
            vec![(
                CLAIM_BASE + claim,
                Event::ClaimReleased {
                    claim,
                    owner: false,
                    reason: None,
                },
            )],
            serde_json::json!({"mws": "hold.release", "claim": claim}),
        )
        .map_err(HoldErr::Failed)?;
        Ok(())
    }

    /// Flush everything appended so far to stable storage.
    fn sync(&self) -> Result<(), String> {
        let mut g = self.lock();
        g.store.sync().map_err(|e| format!("{e:?}"))
    }

    fn write(
        &self,
        g: &mut Inner<S>,
        actor: &Actor,
        stamp: &Stamp,
        now: i64,
        evs: Vec<(u64, Event)>,
        journal: Value,
    ) -> Result<Committed, Failure> {
        self.write_streams(g, actor, stamp, now, evs, journal)
    }

    fn write_streams(
        &self,
        g: &mut Inner<S>,
        actor: &Actor,
        stamp: &Stamp,
        now: i64,
        evs: Vec<(u64, Event)>,
        blob: Value,
    ) -> Result<Committed, Failure> {
        self.write_streams_with(g, actor, stamp, now, evs, |_, _| blob)
    }

    /// As `write_streams`, with the journal blob made once the write's number
    /// and the versions it leaves are known (so the blob can record them).
    fn write_streams_with(
        &self,
        g: &mut Inner<S>,
        actor: &Actor,
        stamp: &Stamp,
        now: i64,
        evs: Vec<(u64, Event)>,
        blob: impl FnOnce(u64, &BTreeMap<u64, u32>) -> Value,
    ) -> Result<Committed, Failure> {
        if let Some(why) = &g.poisoned {
            return Err(Failure::new(
                "unavailable",
                format!(
                    "the store stopped after an earlier storage failure ({why}); restart the server to replay the ledger"
                ),
            ));
        }
        // no write links to a forgotten file again, whichever door it took
        // (plan refuses it earlier; an undo of a detach comes here too)
        for (_, ev) in &evs {
            if let Event::LinkAdded { link } = ev
                && let Some(hash) = link.to.strip_prefix("blob:sha256:")
                && let Some(m) = g.view.forgotten_refusal(hash)
            {
                return Err(Failure::new("invalid_argument", m));
            }
        }
        let no = g.view.next_jn;
        let first_seq = g.state.len() as u64;
        let meta = Meta {
            rc: no,
            t: now,
            agent: actor.agent.clone(),
            session: actor.session.clone(),
            wv: 1,
        };
        // only the streams this batch touches: copying the whole map would
        // make every write grow with the ledger
        let mut ver: BTreeMap<u64, u32> = BTreeMap::new();
        let mut touched = BTreeMap::new();
        let mut drafts = Vec::new();
        let (label, basis) = label_and_basis(&g.state, stamp);
        let push =
            |stream: u64, ev: Event, ver: &mut BTreeMap<u64, u32>, drafts: &mut Vec<Draft>| {
                let v = ver
                    .entry(stream)
                    .or_insert_with(|| g.stream_ver.get(&stream).copied().unwrap_or(0));
                *v += 1;
                let kind = ev.kind_no();
                let payload = Payload {
                    m: meta.clone(),
                    ev,
                }
                .encode();
                drafts.push(Draft {
                    kind,
                    sv: kinds::current_sv(kind),
                    stream,
                    sver: *v,
                    label,
                    credential: false,
                    basis,
                    payload,
                });
            };
        let mut link_streams: Vec<u64> = Vec::new();
        // the version each item is left at, as the projection folds it (a
        // status with its close or reopen is one version, FT-1063); the raw
        // per-event stream numbers in `ver` count both
        let mut shown: BTreeMap<u64, u32> = BTreeMap::new();
        let mut prev: BTreeMap<u64, Event> = BTreeMap::new();
        for (stream, ev) in evs {
            let is_link =
                crate::ids::split_id(stream).is_some_and(|(p, _)| p == flynnos_links::LINK_PREFIX);
            let is_item = stream < CLAIM_BASE && !is_link;
            if is_item {
                let at = shown
                    .entry(stream)
                    .or_insert_with(|| g.view.items.get(&stream).map_or(0, |it| it.version));
                let rides = prev
                    .get(&stream)
                    .is_some_and(|p| crate::model::rides_with(p, &ev));
                if !rides {
                    *at += 1;
                }
                prev.insert(stream, ev.clone());
            } else if is_link && let Some(from) = crate::model::link_source(&ev) {
                // as the projection folds it: the link is now the last thing
                // in its source's history, so a close after it is its own
                // version
                prev.insert(from, ev.clone());
            }
            push(stream, ev, &mut ver, &mut drafts);
            if is_item {
                touched.insert(stream, shown[&stream]);
            } else if is_link && !link_streams.contains(&stream) {
                // a link record changes neither end's version; it is listed
                // on its own
                link_streams.push(stream);
            }
        }
        let count = drafts.len() as u32 + 2; // + journal record + seal
        let blob = blob(no, &touched);
        push(
            crate::model::JOURNAL_BASE + no,
            Event::Journal {
                no,
                blob,
                touched: touched.iter().map(|(a, b)| (*a, *b)).collect(),
                first_seq,
                count,
            },
            &mut ver,
            &mut drafts,
        );
        if drafts.len() > crate::size::MAX_BATCH_RECORDS {
            // a plan this big is refused when it is made (`size::check`); this
            // is the last guard, for a batch that came another way
            return Err(Failure::new(
                "too_many",
                format!(
                    "a batch of {} records is over the {}-record limit; nothing was written. Split it into smaller batches",
                    drafts.len(),
                    crate::size::MAX_BATCH_RECORDS
                ),
            ));
        }
        let ctx = Ctx {
            t_src: now,
            // 0 = unknown: nothing here checks where the clock gets its time.
            tsrc: 0,
            ceiling: stamp.ceiling,
            rules: stamp.rules,
            steps: drafts.len() as u8,
            signer: 0,
        };
        if let Err(r) = disc::append_in_place(&mut g.state, &drafts, &ctx, &Sha256Digest) {
            // a refused append leaves the state exactly as it was
            return Err(Failure::new(
                "internal_error",
                format!("the ledger refused the batch: {r:?}; nothing was written"),
            ));
        }
        if let Err(e) = disc::persist_new(&mut g.store, &g.state) {
            use disc::StoreFault::*;
            let why = format!("{e:?}");
            // The in-memory ledger now holds a batch the store may not. Stop
            // writing; a restart replays what the store really has. Until
            // then readers get the chain as last stored: a checkpoint signed
            // over the lost batch would make `verify` report tampering
            // (FT-1501). If the batch did reach the store, the shorter chain
            // is still a true prefix of it.
            g.poisoned = Some(why.clone());
            let _ = self.health.stopped.set(why.clone());
            // the batch starts where a batch ended; if it ever did not, an
            // empty chain gives a checkpoint nothing to sign
            if !g.state.truncate_to_batch(first_seq as usize) {
                g.state = State::default();
            }
            return Err(match e {
                OutOfStep | Diverged | Format(_) | Verify(_) => Failure::new(
                    "internal_error",
                    format!("storage out of step ({why}); nothing was written"),
                ),
                Store(_) => Failure {
                    code: "unavailable",
                    message: format!(
                        "storage failed ({why}); it is not known whether this write is durable. Restart the server, then look the key up"
                    ),
                    unknown: true,
                    ..Default::default()
                },
            });
        }
        // the batch just written is still in memory
        let entries: Result<Vec<Entry>, disc::PayloadError> = (first_seq..g.state.len() as u64)
            .filter_map(|seq| g.state.header(seq))
            .filter(|h| h.kind != disc::SEAL_KIND)
            .map(|h| {
                let payload = g.state.payload(h.seq, &Sha256Digest)?;
                Ok(entry_with(&h, payload.into_owned()))
            })
            .collect();
        let entries = match entries {
            Ok(entries) => entries,
            Err(e) => {
                g.poisoned = Some(e.to_string());
                let _ = self.health.stopped.set(e.to_string());
                self.health.note(&g.state);
                return Err(Failure {
                    code: "internal_error",
                    message: format!("the write is stored but {e}; restart the server"),
                    unknown: true,
                    ..Default::default()
                });
            }
        };
        if let Err(e) = trail::fold_into::<ItemsProjection>(&g.registry, &mut g.view, &entries) {
            g.poisoned = Some(format!("{e:?}"));
            let _ = self.health.stopped.set(format!("{e:?}"));
            self.health.note(&g.state);
            return Err(Failure {
                code: "internal_error",
                message:
                    "the write is stored but the read model could not take it; restart the server"
                        .into(),
                unknown: true,
                ..Default::default()
            });
        }
        g.stream_ver.extend(ver);
        if let Some(source) = g.store.payload_source() {
            g.state.release_payloads(source);
        }
        self.health.note(&g.state);
        let head = g.state.head().map(|h| hex(&h.h)).unwrap_or_default();
        Ok(Committed {
            no,
            created: vec![],
            handles: BTreeMap::new(),
            touched,
            links: link_streams,
            first_seq,
            count,
            head,
            t: now,
            replanned: vec![],
        })
    }
}

fn entry_with(h: &disc::Header, payload: Vec<u8>) -> Entry {
    Entry {
        seq: h.seq,
        kind: h.kind,
        sv: h.sv,
        stream: h.stream,
        payload,
    }
}

fn drift_conflict(view: &View, id: u64, expected: u32, current: u32) -> Conflict {
    let (changed_by, changed) = match view.items.get(&id) {
        Some(it) => {
            let newer: Vec<_> = it
                .history
                .iter()
                .filter(|h| h.version > expected && plan::is_change(h))
                .collect();
            let last = newer.last().map(|h| &h.meta).unwrap_or(&it.updated);
            let mut ch: Vec<String> = newer.iter().flat_map(|h| plan::changes_of(&h.ev)).collect();
            ch.sort();
            ch.dedup();
            (
                serde_json::json!({"agent": last.agent, "session": last.session, "t": last.t, "receipt": format!("rc-{}", last.rc)}),
                ch,
            )
        }
        None => (Value::Null, vec![]),
    };
    Conflict {
        id,
        path: format!("/reads/{}", crate::ids::display(id)),
        expected,
        current,
        changed_by,
        changed,
        wanted: vec![],
        overlap: vec![],
    }
}

/// Which items each op's reason belongs to (FT-347). The engine's journal
/// record keeps `reasons` as request-op index -> text. This adds
/// `reasons_at`: item id -> the op indexes whose write records touched that
/// item, so history shows an op's reason on that op's items only. A record
/// without `reasons_at` (written before this) is read the old way, see
/// [`reasons_of`].
fn note_reasons_at(journal: &mut Value, planned: &Planned, recs: &[WriteRec]) {
    let Some(obj) = journal.as_object_mut() else {
        return;
    };
    let Some(reasons) = obj.get("reasons").and_then(Value::as_object) else {
        return;
    };
    let mut at: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    for (i, rec) in recs.iter().enumerate() {
        let top = planned
            .effect_op
            .get(i)
            .and_then(|n| planned.ops.get(*n))
            .and_then(|op| op.src.strip_prefix("/ops/"))
            .and_then(|r| r.split('/').next())
            .and_then(|n| n.parse::<u64>().ok());
        let Some(top) = top else { continue };
        if !reasons.contains_key(&top.to_string()) {
            continue;
        }
        let ops = at.entry(crate::ids::display(rec.stream())).or_default();
        if !ops.contains(&top) {
            ops.push(top);
        }
    }
    obj.insert("reasons_at".into(), json!(at));
}

/// The reasons a write gave for `item`: those of the ops that touched it when
/// the record has `reasons_at`, else (a record from before FT-347) every
/// reason of the write, as it was always shown.
pub fn reasons_of(blob: &Value, item: u64) -> Vec<String> {
    let Some(all) = blob.get("reasons").and_then(Value::as_object) else {
        return Vec::new();
    };
    let text = |k: &str| all.get(k).and_then(Value::as_str).map(str::to_owned);
    match blob.get("reasons_at").and_then(Value::as_object) {
        Some(at) => at
            .get(&crate::ids::display(item))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_u64)
            .filter_map(|n| text(&n.to_string()))
            .collect(),
        None => all
            .values()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
    }
}

#[cfg(test)]
mod key_tests {
    use super::{OnceLock, TypeId, key_gate};

    struct First;
    struct Second;

    #[test]
    fn the_first_accepted_key_type_is_pinned() {
        let seen = OnceLock::<TypeId>::new();
        let first = std::any::type_name::<First>();
        let second = std::any::type_name::<Second>();
        // a wrong name is refused before anything is pinned
        assert!(key_gate::<Second>(first, &seen).is_err());
        assert!(seen.get().is_none());
        assert!(key_gate::<First>(first, &seen).is_ok());
        assert!(key_gate::<First>(first, &seen).is_ok());
        // another type is refused afterwards even when its name passes
        assert!(key_gate::<Second>(second, &seen).is_err());
    }
}
