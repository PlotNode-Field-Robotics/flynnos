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

use crate::canon::{hex, sha256_hex};
use crate::model::{
    Actor, CLAIM_BASE, COMMENT_BASE, Event, FieldMap, ItemsProjection, Meta, Payload, View, kinds,
};
use crate::plan::{self, Conflict, Effect, Planned, Presented, Refused, Tgt};
use crate::schema::{Problem, Schema};
use disc::{Ctx, Draft, LABEL_AI_GUESS, State, Store};
use disc_sha256::Sha256Digest;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};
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
    pub first_seq: u64,
    /// records in the batch including the seal
    pub count: u32,
    /// chain hash of the seal, hex
    pub head: String,
    pub t: i64,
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

struct Inner<S: Store> {
    store: S,
    state: State,
    view: View,
    registry: Registry,
    stream_ver: BTreeMap<u64, u32>,
    poisoned: Option<String>,
}

pub struct ItemStore<S: Store> {
    inner: Mutex<Inner<S>>,
    schema: Arc<dyn Schema>,
    clock: Arc<dyn Clock>,
    rng: Arc<dyn Rng>,
}

pub const MIN_TTL_MS: i64 = 1_000;
pub const DEFAULT_TTL_MS: i64 = 900_000;
pub const MAX_TTL_MS: i64 = 3_600_000;
pub const MAX_COMMENT_CHARS: usize = 4000;
/// The most targets one batch call takes (comments, releases).
pub const MAX_BATCH: usize = 50;

impl<S: Store> ItemStore<S>
where
    S::Error: std::fmt::Debug,
{
    /// Open over `store`, replaying whatever it holds.
    pub fn open(
        store: S,
        schema: Arc<dyn Schema>,
        clock: Arc<dyn Clock>,
        rng: Arc<dyn Rng>,
    ) -> Result<Self, String> {
        let state = disc::load(&store, &Sha256Digest)
            .map_err(|e| format!("ledger does not load: {e:?}"))?;
        let mut registry = Registry::new();
        for k in kinds::ALL {
            registry.set_current(k, 1).map_err(|e| format!("{e:?}"))?;
        }
        let mut stream_ver = BTreeMap::new();
        let mut entries = Vec::new();
        for r in state.records() {
            if r.header.kind == disc::SEAL_KIND {
                continue;
            }
            stream_ver.insert(r.header.stream, r.header.sver);
            entries.push(entry_of(r));
        }
        let view = trail::rebuild::<ItemsProjection>(&registry, &entries)
            .map_err(|e| format!("ledger does not read: {e:?}"))?;
        if !view.bad.is_empty() {
            return Err(format!(
                "ledger has {} records this version cannot read (first at seq {})",
                view.bad.len(),
                view.bad[0]
            ));
        }
        Ok(ItemStore {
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

    pub fn schema(&self) -> &Arc<dyn Schema> {
        &self.schema
    }

    pub fn now_ms(&self) -> i64 {
        self.clock.now_ms()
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

    /// Validate a batch of item operations against the current state. Changes
    /// nothing.
    pub fn plan(
        &self,
        actor: &Actor,
        presented: Option<&Presented>,
        ops: &Value,
    ) -> Result<Planned, Refused> {
        // Parse and expand templates first, without the lock: only the
        // simulation needs the read model.
        let parsed = plan::parse_ops(&*self.schema, ops).map_err(|problems| Refused {
            problems,
            ..Default::default()
        })?;
        let g = self.lock();
        plan::plan_parsed(
            &*self.schema,
            &g.view,
            self.clock.now_ms(),
            actor,
            presented,
            parsed,
        )
    }

    /// Commit a planned batch. The batch is checked again against the live
    /// state under the lock: if anything the plan read has changed, nothing
    /// is written and the conflict comes back as data.
    pub fn commit(
        &self,
        actor: &Actor,
        presented: Option<&Presented>,
        planned: &Planned,
        journal: Value,
    ) -> Result<Committed, Failure> {
        let mut g = self.lock();
        let now = self.clock.now_ms();
        let live = plan::plan_parsed(
            &*self.schema,
            &g.view,
            now,
            actor,
            presented,
            planned.ops.clone(),
        )?;
        if live.reads != planned.reads {
            let mut conflicts = Vec::new();
            for (id, v0) in &planned.reads {
                let cur = live
                    .reads
                    .get(id)
                    .copied()
                    .or_else(|| g.view.items.get(id).map(|i| i.version))
                    .unwrap_or(0);
                if cur != *v0 {
                    conflicts.push(drift_conflict(&g.view, *id, *v0, cur));
                }
            }
            if conflicts.is_empty() {
                // the read sets differ but no item moved: that is our bug, not
                // the caller's conflict
                return Err(Failure::new(
                    "internal_error",
                    "the plan and the live check disagree about what was read, but no item changed; nothing was written",
                ));
            }
            let problems: Vec<Problem> = conflicts
                .iter()
                .map(|c| {
                    Problem::new(
                        c.path.clone(),
                        "conflict",
                        format!("{} changed since the plan read it (v:{} then, v:{} now); nothing was written", plan::fmt_id(&*self.schema, &g.view, c.id), c.expected, c.current),
                    )
                })
                .collect();
            return Err(Failure {
                code: "conflict",
                message: format!(
                    "{} item(s) changed since the plan was made; nothing was written",
                    conflicts.len()
                ),
                problems,
                conflicts,
                ..Default::default()
            });
        }
        let first_id = g.view.next_item;
        let mut evs: Vec<(u64, Event)> = Vec::new();
        let mut fields: BTreeMap<u64, FieldMap> = BTreeMap::new();
        let mut parents: BTreeMap<u64, Option<u64>> = BTreeMap::new();
        let mut closed: BTreeMap<u64, Option<String>> = BTreeMap::new();
        let id_of = |t: Tgt| match t {
            Tgt::Item(i) => i,
            Tgt::New(n) => first_id + n as u64,
        };
        let mut created = Vec::new();
        for e in &live.effects {
            match e {
                Effect::Create {
                    idx,
                    kind,
                    fields: f,
                    parent,
                    links,
                } => {
                    let id = first_id + *idx as u64;
                    created.push((id, kind.clone()));
                    evs.push((
                        id,
                        Event::Created {
                            kind: kind.clone(),
                            fields: f.clone(),
                            parent: parent.map(id_of),
                            links: links
                                .iter()
                                .map(|(t, to)| crate::model::Link {
                                    ty: t.clone(),
                                    to: id_of(*to),
                                })
                                .collect(),
                        },
                    ));
                }
                Effect::Patch { id, set, unset } => {
                    let cur = fields
                        .entry(*id)
                        .or_insert_with(|| g.view.items[id].fields.clone());
                    let mut before = FieldMap::new();
                    for k in set.keys().chain(unset.iter()) {
                        if let Some(v) = cur.get(k) {
                            before.insert(k.clone(), v.clone());
                        }
                    }
                    for (k, v) in set {
                        cur.insert(k.clone(), v.clone());
                    }
                    for k in unset {
                        cur.remove(k);
                    }
                    evs.push((
                        *id,
                        Event::Patched {
                            set: set.clone(),
                            unset: unset.clone(),
                            before,
                        },
                    ));
                }
                Effect::Move { id, to } => {
                    let from = *parents.entry(*id).or_insert(g.view.items[id].parent);
                    let to = to.map(id_of);
                    parents.insert(*id, to);
                    evs.push((*id, Event::Moved { from, to }));
                }
                Effect::Link { from, ty, to } => {
                    evs.push((
                        id_of(*from),
                        Event::LinkAdded {
                            link: crate::model::Link {
                                ty: ty.clone(),
                                to: id_of(*to),
                            },
                        },
                    ));
                }
                Effect::Unlink { id, ty, to } => {
                    evs.push((
                        *id,
                        Event::LinkRemoved {
                            link: crate::model::Link {
                                ty: ty.clone(),
                                to: *to,
                            },
                        },
                    ));
                }
                Effect::Close { id, resolution } => {
                    closed.insert(*id, resolution.clone());
                    evs.push((
                        *id,
                        Event::Closed {
                            resolution: resolution.clone(),
                        },
                    ));
                }
                Effect::Reopen { id } => {
                    let was = closed.get(id).cloned().unwrap_or_else(|| {
                        g.view.items[id]
                            .closed
                            .as_ref()
                            .and_then(|c| c.resolution.clone())
                    });
                    closed.remove(id);
                    evs.push((*id, Event::Reopened { was }));
                }
            }
        }
        let handles = live
            .handles
            .iter()
            .map(|(h, i)| (h.clone(), first_id + *i as u64))
            .collect();
        let mut c = self.write(&mut g, actor, now, evs, journal)?;
        c.created = created;
        c.handles = handles;
        Ok(c)
    }

    /// Append a comment. Never locked, never versioned: comments are
    /// append-only and merge with any other writer.
    pub fn comment(
        &self,
        actor: &Actor,
        item: u64,
        body: &str,
        journal: Value,
    ) -> Result<Committed, Failure> {
        let mut g = self.lock();
        let now = self.clock.now_ms();
        match g.view.items.get(&item) {
            Some(i) if !i.voided => {}
            _ => {
                return Err(Failure::new(
                    "not_found",
                    format!("item {item} does not exist"),
                ));
            }
        }
        let n = body.chars().count();
        if n == 0 || n > MAX_COMMENT_CHARS || body.trim().is_empty() {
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
        self.write_streams(&mut g, actor, now, vec![(COMMENT_BASE + item, ev)], journal)
    }

    /// Append many comments in one ledger batch: all or nothing. Every
    /// problem is reported at once, located as `/comments/<i>/...`.
    pub fn comment_many(
        &self,
        actor: &Actor,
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
        let mut problems = Vec::new();
        for (i, (item, body)) in comments.iter().enumerate() {
            if !g.view.items.get(item).is_some_and(|x| !x.voided) {
                problems.push(Problem::new(
                    format!("/comments/{i}/id"),
                    "not_found",
                    format!("item {item} does not exist"),
                ));
            }
            let n = body.chars().count();
            if n == 0 || n > MAX_COMMENT_CHARS || body.trim().is_empty() {
                problems.push(Problem::new(
                    format!("/comments/{i}/body"),
                    "invalid_argument",
                    format!("body must be 1 to {MAX_COMMENT_CHARS} characters and not blank"),
                ));
            }
        }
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
        let evs: Vec<(u64, Event)> = comments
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
            .collect();
        self.write_streams(&mut g, actor, now, evs, journal)
    }

    /// Lease `items` to `actor` for `ttl_ms`. All or nothing. The token is
    /// returned once; only its hash is stored.
    pub fn claim(
        &self,
        actor: &Actor,
        items: &[u64],
        ttl_ms: i64,
        note: Option<String>,
        journal: Value,
    ) -> Result<ClaimGrant, Failure> {
        let mut g = self.lock();
        let now = self.clock.now_ms();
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
                    format!("item {id} does not exist"),
                )),
                Some(it) if it.voided => problems.push(Problem::new(
                    p,
                    "not_found",
                    format!("item {id} was undone"),
                )),
                Some(it) if it.closed.is_some() => problems.push(Problem::new(
                    p,
                    "illegal_state",
                    format!("item {id} is closed"),
                )),
                Some(_) => {
                    if let Some(c) = g.view.live_claim(*id, now) {
                        first_locked.get_or_insert(serde_json::json!({"held_by": c.holder.agent, "session": c.holder.session, "claim": format!("cl-{}", c.no), "expires_ms": c.expires_ms}));
                        problems.push(
                            Problem::new(
                                p,
                                "locked",
                                format!(
                                    "item {id} is held by {} until t={} ms (cl-{})",
                                    c.holder.agent, c.expires_ms, c.no
                                ),
                            )
                            .fix("renew your own claim with its token, or wait for expiry"),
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
        let committed =
            self.write_streams(&mut g, actor, now, vec![(CLAIM_BASE + no, ev)], journal)?;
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
                    format!("item {id} was claimed again since; cl-{claim} no longer holds it"),
                ));
            }
        }
        let expires = now + ttl_ms;
        let ev = Event::ClaimRenewed {
            claim,
            expires_ms: expires,
        };
        let committed =
            self.write_streams(&mut g, actor, now, vec![(CLAIM_BASE + claim, ev)], journal)?;
        Ok((expires, committed))
    }

    /// Is `actor` allowed to release `claim` (with `token` if it has one)?
    fn release_check(
        &self,
        g: &Inner<S>,
        actor: &Actor,
        claim: u64,
        token: Option<&str>,
    ) -> Result<(), Failure> {
        let c = match token {
            Some(t) => self.own_claim(g, claim, t)?,
            // No token (it was lost, e.g. at a restart): the holder may still
            // give its own lease back. Identity is self-asserted until there
            // is per-agent auth, so this is as strong as the token is not.
            None => {
                let c = g.view.claims.get(&claim).ok_or_else(|| {
                    Failure::new(
                        "claim_not_found",
                        format!("claim cl-{claim} does not exist"),
                    )
                })?;
                if c.holder.agent != actor.agent {
                    return Err(Failure::new(
                        "not_permitted",
                        "without the token only the agent that took the claim may release it",
                    ));
                }
                c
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

    pub fn release(
        &self,
        actor: &Actor,
        claim: u64,
        token: Option<&str>,
        journal: Value,
    ) -> Result<Committed, Failure> {
        let mut g = self.lock();
        let now = self.clock.now_ms();
        self.release_check(&g, actor, claim, token)?;
        let ev = Event::ClaimReleased { claim };
        self.write_streams(&mut g, actor, now, vec![(CLAIM_BASE + claim, ev)], journal)
    }

    /// Release many claims in one ledger batch: all or nothing. Every problem
    /// is reported at once, located as `/claims/<i>`.
    pub fn release_many(
        &self,
        actor: &Actor,
        claims: &[(u64, Option<String>)],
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
        for (i, (claim, token)) in claims.iter().enumerate() {
            if claims[..i].iter().any(|(c, _)| c == claim) {
                problems.push(Problem::new(
                    format!("/claims/{i}"),
                    "invalid_argument",
                    format!("cl-{claim} appears twice in this call"),
                ));
            } else if let Err(f) = self.release_check(&g, actor, *claim, token.as_deref()) {
                problems.push(Problem::new(format!("/claims/{i}"), f.code, f.message));
            }
        }
        if !problems.is_empty() {
            return Err(batch_failure(problems));
        }
        let evs = claims
            .iter()
            .map(|(c, _)| (CLAIM_BASE + c, Event::ClaimReleased { claim: *c }))
            .collect();
        self.write_streams(&mut g, actor, now, evs, journal)
    }

    /// Append a journal-only record (the write engine's refusal or outcome
    /// note) with no item writes.
    pub fn journal_only(&self, actor: &Actor, journal: Value) -> Result<Committed, Failure> {
        let mut g = self.lock();
        let now = self.clock.now_ms();
        self.write_streams(&mut g, actor, now, vec![], journal)
    }

    fn write(
        &self,
        g: &mut Inner<S>,
        actor: &Actor,
        now: i64,
        evs: Vec<(u64, Event)>,
        journal: Value,
    ) -> Result<Committed, Failure> {
        self.write_streams(g, actor, now, evs, journal)
    }

    fn write_streams(
        &self,
        g: &mut Inner<S>,
        actor: &Actor,
        now: i64,
        evs: Vec<(u64, Event)>,
        blob: Value,
    ) -> Result<Committed, Failure> {
        if let Some(why) = &g.poisoned {
            return Err(Failure::new(
                "unavailable",
                format!(
                    "the store stopped after an earlier storage failure ({why}); restart the server to replay the ledger"
                ),
            ));
        }
        let no = g.view.next_jn;
        let first_seq = g.state.records().len() as u64;
        let meta = Meta {
            rc: no,
            t: now,
            agent: actor.agent.clone(),
            session: actor.session.clone(),
        };
        let mut ver = g.stream_ver.clone();
        let mut touched = BTreeMap::new();
        let mut drafts = Vec::new();
        let push =
            |stream: u64, ev: Event, ver: &mut BTreeMap<u64, u32>, drafts: &mut Vec<Draft>| {
                let v = ver.entry(stream).or_insert(0);
                *v += 1;
                let kind = ev.kind_no();
                let payload = Payload {
                    m: meta.clone(),
                    ev,
                }
                .encode();
                drafts.push(Draft {
                    kind,
                    sv: 1,
                    stream,
                    sver: *v,
                    label: LABEL_AI_GUESS,
                    credential: false,
                    basis: None,
                    payload,
                });
            };
        for (stream, ev) in evs {
            let is_item = stream < CLAIM_BASE;
            push(stream, ev, &mut ver, &mut drafts);
            if is_item {
                touched.insert(stream, ver[&stream]);
            }
        }
        let count = drafts.len() as u32 + 2; // + journal record + seal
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
        if drafts.len() > 255 {
            // `Ctx::steps` is a u8; the plan limits keep real batches far below this
            return Err(Failure::new(
                "internal_error",
                format!(
                    "a batch of {} records is over the 255-record limit; nothing was written",
                    drafts.len()
                ),
            ));
        }
        let ctx = Ctx {
            t_src: now,
            tsrc: 1,
            ceiling: LABEL_AI_GUESS,
            rules: [0; 32],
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
            // writing; a restart replays what the store really has.
            g.poisoned = Some(why.clone());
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
        let entries: Vec<Entry> = g.state.records()[first_seq as usize..]
            .iter()
            .filter(|r| r.header.kind != disc::SEAL_KIND)
            .map(entry_of)
            .collect();
        if let Err(e) = trail::fold_into::<ItemsProjection>(&g.registry, &mut g.view, &entries) {
            g.poisoned = Some(format!("{e:?}"));
            return Err(Failure {
                code: "internal_error",
                message:
                    "the write is stored but the read model could not take it; restart the server"
                        .into(),
                unknown: true,
                ..Default::default()
            });
        }
        g.stream_ver = ver;
        let head = g.state.head().map(|h| hex(&h.h)).unwrap_or_default();
        Ok(Committed {
            no,
            created: vec![],
            handles: BTreeMap::new(),
            touched,
            first_seq,
            count,
            head,
            t: now,
        })
    }
}

fn entry_of(r: &disc::Record) -> Entry {
    Entry {
        seq: r.header.seq,
        kind: r.header.kind,
        sv: r.header.sv,
        stream: r.header.stream,
        payload: r.payload.clone(),
    }
}

fn drift_conflict(view: &View, id: u64, expected: u32, current: u32) -> Conflict {
    let (changed_by, changed) = match view.items.get(&id) {
        Some(it) => {
            let newer: Vec<_> = it.history.iter().filter(|h| h.version > expected).collect();
            let last = newer.last().map(|h| &h.meta).unwrap_or(&it.updated);
            let mut ch: Vec<String> = newer.iter().flat_map(|h| h.ev.changed()).collect();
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
        path: format!("/reads/{id}"),
        expected,
        current,
        changed_by,
        changed,
        wanted: vec![],
    }
}
