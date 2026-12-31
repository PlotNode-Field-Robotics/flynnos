//! INTERIM write machinery, hosted by TRON. Removed at WP-12, when the shared
//! write engine ships `plan` and `invoke_safe`; then this becomes a change
//! inside TRON only and the MCP server does not change.
//!
//! Moved here from `flynnos-mcp` (K-1): the MCP server no longer writes. It
//! calls the [`Tron`] methods below and renders their answers. Until the
//! engine lands, this is the smallest thing that is safe to run:
//!
//! - plan records in memory (`pl-N`): single use, bound to the agent, expire
//!   after 10 minutes, void at restart;
//! - an idempotency index `(agent, key) -> (request hash, receipt number)`
//!   rebuilt at start from the engine records stored in the ledger.
//!
//! The ledger batch of every write carries `{"interim":1,"op","key","hash"}`
//! as its engine record (plus `"reasons"` when ops of the batch gave one).
//! The request hashes are the ones the MCP server used before the move, so
//! keys used before this change still replay.

mod devices;
pub mod forget;
pub mod reach;
mod reverses;
pub mod sent;
pub use devices::{DeviceApplyErr, DeviceApplyOk, DeviceOutcome, DevicePlanOut, StepResult};

use crate::Tron;
use crate::core::{self, Decision, KeyState as Key};
use crate::principal::{Principal, Role};
use crate::said::{self, Relayed};
use crate::settings::Shown;
use flynnos_items::canon::hash_value;
use flynnos_items::model::{JournalRec, View};
use flynnos_items::plan::{Op, Planned, Presented, Refused};
use flynnos_items::schema::Problem;
use flynnos_items::store::{BlobIn, ClaimGrant, Committed, Failure, ItemReader, ReleaseAs};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

// Test builds only: run once by the next `plan` on this thread, after the op
// handlers and before the planner, to land a write in that window.
#[cfg(feature = "conformance")]
thread_local! {
    pub static BEFORE_PLANNER: std::cell::Cell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::Cell::new(None) };
}

/// Text per op index (reasons, plugin op names).
type ByOp = BTreeMap<usize, String>;

/// How long a plan id lives.
pub const PLAN_TTL_MS: i64 = 600_000;
/// The longest `reason` an op may carry.
pub const MAX_REASON_CHARS: usize = 500;

/// How many random draws [`Tron::plan`] makes for a fresh plan number before
/// it refuses with `unavailable`.
pub const PLAN_NUMBER_TRIES: usize = 64;

/// How many refused-and-spent plans are remembered for the plan_not_found
/// answer (FT-945).
const SPENT_KEPT: usize = 256;

pub(crate) struct PlanRec {
    /// The whole principal the plan was made for; apply needs the same one.
    who: Principal,
    planned: Planned,
    /// the request as sent, for the re-plan after a conflict
    ops: Value,
    presented: Option<Presented>,
    /// op index -> the reason the op gave
    reasons: BTreeMap<usize, String>,
    /// op index -> the plugin op it was written as
    plugin_ops: BTreeMap<usize, String>,
    /// the receipts this plan undoes (`undo` ops), for its engine record
    undoes: Vec<u64>,
    /// the earliest undo window end of those receipts: apply checks it
    undo_deadline: Option<i64>,
    /// what the undos put back (item, history pointer, receipt undone),
    /// for its engine record (`restored`, read by KR-001)
    restored: Vec<(u64, String, u64)>,
    /// the links the undos make again (from, type, to, receipt undone)
    relinked: Vec<(String, String, String, u64)>,
    /// comments written in the same batch (FT-467), and where each sat
    comments: Vec<(u64, String)>,
    comment_paths: Vec<String>,
    /// what `relay_answer` and `ask_round` made of `comments`, by their place there
    relayed: Vec<(usize, Relayed)>,
    expires_ms: i64,
    /// creation order ([`Interim::next_made`]), what a full table trims by
    made: u64,
}

/// A request after caps, plugin ops and undo expansion.
struct Expanded {
    /// the core ops the planner sees
    ops: Value,
    reasons: ByOp,
    plugin_ops: ByOp,
    /// when an `undo` expanded into several ops: where each planner op sat
    /// in the request
    paths: Option<Vec<String>>,
    undos: Vec<crate::undo::Expansion>,
    /// comments that ride in the batch (FT-467): `comment` ops beside other
    /// ops, and the `note` of a close or update (FT-561); never planned,
    /// never locked, appended in the same ledger batch
    comments: Vec<(u64, String)>,
    /// where each comment sat in the request (its op, or its op's `note`)
    comment_paths: Vec<String>,
    /// a `for_each` of comments was expanded (FT-1731)
    comment_each: bool,
    /// the request ops that stand for several ops (`add_asset`)
    added: Vec<String>,
    /// what `relay_answer` and `ask_round` made of `comments`, by their place there
    relayed: Vec<(usize, Relayed)>,
    /// which of `ops` the server made (decision records), by place in `ops`
    made: BTreeSet<usize>,
}

pub(crate) enum KeyState {
    Fresh,
    Replay(u64),
    Reused(u64),
}

/// What a keyed write call did.
#[derive(Debug)]
pub enum Done<T> {
    /// Written now.
    Applied(T),
    /// The key was already used for this same request: nothing was written;
    /// `rc` is the first receipt. `token` is a claim's token, kept in memory
    /// while its lease is live and the server has not restarted.
    Replay { rc: u64, token: Option<String> },
    /// The key was already used for a different request: nothing was written.
    Reused { rc: u64 },
}

/// A new plan.
#[derive(Debug)]
pub struct PlanOut {
    /// The plan number (`pl-N`).
    pub n: u64,
    pub planned: Planned,
    /// the items the plan's comments go on: they ride beside `planned`, so a
    /// caller that judges what a plan writes needs them too
    pub commented: Vec<u64>,
    pub ttl_ms: i64,
}

/// An applied plan.
#[derive(Debug)]
pub struct ApplyOk {
    pub committed: Committed,
    /// How many ops of the plan changed something.
    pub ops: usize,
    pub warnings: Vec<Value>,
    /// The ids the plan said it would assign (advisory), in creation order;
    /// empty for a call that had no plan.
    pub would_assign: Vec<u64>,
}

/// Why an apply wrote nothing.
#[derive(Debug)]
pub enum ApplyErr {
    /// Never made, already used, someone else's, or void after a restart.
    NotFound,
    Expired,
    /// The store refused; `ops` and `presented` are the plan's request, for a
    /// re-plan.
    Failed {
        failure: Failure,
        ops: Value,
        presented: Option<Presented>,
    },
    /// An inline batch ([`Tron::apply_inline`]) that could not be planned,
    /// or that is not merge-safe: nothing was written.
    Refused(Refused),
}

/// The most ops one inline batch may carry ([`Tron::apply_inline`]): the
/// plan limit, so a paste of up to 200 ideas is one call.
pub const MAX_INLINE_OPS: usize = flynnos_items::plan::MAX_OPS;
/// The longest comment body in an inline batch.
pub const MAX_INLINE_COMMENT_CHARS: usize = 4000;

/// The receipt number a key is bound to when its call changed nothing
/// (FT-597): no batch was committed, so there is no real receipt (journal
/// numbers start at 1). Kept in memory only, so a retry with the same key
/// answers `no_change` again until the server restarts.
pub const NOTHING_RC: u64 = 0;

/// The ops of a plan that change something: an op the preview marks
/// `no_change` (a link already there, a tag already on) is not counted
/// (FT-1005).
fn acting_ops(planned: &Planned) -> usize {
    let idle = planned
        .preview
        .iter()
        .filter(|r| r["no_change"] == true)
        .count();
    planned.ops.len().saturating_sub(idle)
}

/// Does a planned batch write nothing at all (FT-597): every op was already
/// true (a tag already there, an untag of a tag that is not), with no
/// comment, plugin op or undo riding in it.
fn writes_nothing(planned: &Planned, comments: usize, plugin_ops: usize, undoes: usize) -> bool {
    planned.effects.is_empty() && comments == 0 && plugin_ops == 0 && undoes == 0
}

/// What a step-up's passkey approved, judged again under the writer lock.
fn approved_still(
    schema: &dyn flynnos_items::schema::Schema,
    view: &View,
    who: &Principal,
    n: u64,
    ops: &Value,
    plan_digest: &str,
    approved: &str,
) -> Result<(), Failure> {
    let now = crate::step_up::action_now(schema, view, who.session(), n, ops, plan_digest);
    if now == approved {
        return Ok(());
    }
    let message = "the text changed after the passkey check; nothing was written".to_owned();
    Err(Failure {
        code: "conflict",
        message: message.clone(),
        problems: vec![Problem::new("/plan_id", "conflict", message).fix("read it again")],
        ..Default::default()
    })
}

/// The owner's confirm of a rule, instruction or procedure, judged again
/// under the writer lock: the record must still be at the version the confirm
/// op names, not the one the planner read, which may already be newer. For a
/// rule or instruction that is the version the owner typed; for a procedure
/// it is the one read together with the digest check. The planner and the
/// re-plan here merge a change to a field confirm does not write, and not
/// every field is in the content hash (`goes_live`) or in a procedure's
/// digest (`tags`), so the owner would confirm a record he did not read
/// (FT-1786, FT-1797). It only ever refuses.
fn confirm_still_as_read(view: &View, planned: &Planned, plugin_ops: &ByOp) -> Result<(), Failure> {
    for (i, _) in plugin_ops.iter().filter(|(_, name)| *name == "confirm") {
        let src = format!("/ops/{i}");
        for so in planned.ops.iter().filter(|so| so.src == src) {
            let Op::Update { id, expected, .. } = &so.op else {
                continue;
            };
            let Some(it) = view.items.get(id) else {
                continue;
            };
            if !["rule", "instruction", "procedure"].contains(&it.kind.as_str())
                || *expected == Some(it.version)
            {
                continue;
            }
            let message = format!(
                "{} changed since it was read: it is at v:{} now; nothing was confirmed",
                flynnos_items::ids::display(*id),
                it.version
            );
            return Err(Failure {
                code: "conflict",
                message: message.clone(),
                problems: vec![
                    Problem::new(format!("{src}/expected_version"), "conflict", message)
                        .fix("read the record again, then confirm that version"),
                ],
                ..Default::default()
            });
        }
    }
    Ok(())
}

/// The answer for a batch that was not committed because it changed
/// nothing: no receipt, no records.
fn nothing_committed(planned: &Planned, comments: usize, t: i64) -> ApplyOk {
    ApplyOk {
        committed: Committed {
            no: NOTHING_RC,
            created: Vec::new(),
            handles: BTreeMap::new(),
            touched: BTreeMap::new(),
            links: Vec::new(),
            first_seq: 0,
            count: 0,
            head: String::new(),
            t,
            replanned: Vec::new(),
        },
        ops: acting_ops(planned) + comments,
        warnings: planned.warnings.iter().map(|w| w.to_json()).collect(),
        would_assign: Vec::new(),
    }
}

/// Each comment a relayed round is written as, with what the receipt keeps.
type RelayRows = Vec<((u64, String), Relayed)>;

#[derive(Default)]
pub(crate) struct Interim {
    plans: BTreeMap<u64, PlanRec>,
    /// device plans (docs/design/devices.md), same numbering as `plans`
    device_plans: BTreeMap<u64, devices::DevicePlan>,
    /// planned `forget_file` actions (FT-1554), same numbering as `plans`
    forgets: BTreeMap<u64, forget::ForgetPlan>,
    /// writing device plans that run now or ran, newest last, about
    /// [`SPENT_KEPT`] of them: what a retry is told (FT-1502, FT-1507)
    device_runs: std::collections::VecDeque<devices::DeviceRun>,
    /// plan number -> digest of every plan applied (from the ledger), so a
    /// replay can be checked against the plan it was made for
    applied: BTreeMap<u64, String>,
    /// every plan number drawn since this process started, so that one is
    /// never handed out again after its plan expired, was dropped or was
    /// refused (FT-1792)
    issued: BTreeSet<u64>,
    /// plans made since this process started
    made: u64,
    /// plans spent by an apply (plan number, agent, `applied` or the
    /// refusal code),
    /// newest last and at most [`SPENT_KEPT`]: plan_not_found says why
    /// (FT-945)
    spent: std::collections::VecDeque<(u64, String, &'static str, Option<u64>)>,
    /// claim receipt -> token, in memory only: never in the ledger or a log
    tokens: BTreeMap<u64, String>,
    keys: BTreeMap<(String, String), (String, u64)>,
}

impl Interim {
    pub(crate) fn rebuild<S: disc::Store>(store: &ItemReader<S>) -> Self
    where
        S::Error: std::fmt::Debug,
    {
        let mut im = Interim::default();
        store.read(|v, _| {
            for j in v.journal.values() {
                im.absorb(j);
            }
        });
        im
    }

    fn absorb(&mut self, j: &JournalRec) {
        if j.blob.u64("interim") != Some(1) {
            return;
        }
        let b = &j.blob.parse();
        if let (Some(n), Some(d)) = (
            b.get("plan")
                .and_then(Value::as_str)
                .and_then(|p| p.strip_prefix("pl-"))
                .and_then(|p| p.parse::<u64>().ok()),
            b.get("digest").and_then(Value::as_str),
        ) {
            self.applied.insert(n, d.to_owned());
        }
        if let (Some(k), Some(h)) = (
            b.get("key").and_then(Value::as_str),
            b.get("hash").and_then(Value::as_str),
        ) {
            self.keys
                .insert((j.meta.agent.clone(), k.to_owned()), (h.to_owned(), j.no));
        }
    }

    /// The creation number of the next plan. Unlike its expiry, it does not
    /// follow the wall clock.
    fn next_made(&mut self) -> u64 {
        self.made += 1;
        self.made
    }

    /// The digest of plan `n`, live or already applied.
    fn digest_of(&self, n: u64) -> Option<String> {
        self.plans
            .get(&n)
            .map(|p| p.planned.digest.clone())
            .or_else(|| self.applied.get(&n).cloned())
    }

    fn note_applied(&mut self, n: u64, digest: &str) {
        self.applied.insert(n, digest.to_owned());
    }

    fn note_spent(&mut self, n: u64, agent: &str, code: &'static str) {
        self.note_spent_rc(n, agent, code, None);
    }

    /// As `note_spent`, with the receipt an applied plan wrote (FT-1059).
    fn note_spent_rc(&mut self, n: u64, agent: &str, code: &'static str, rc: Option<u64>) {
        if self.spent.len() >= SPENT_KEPT {
            self.spent.pop_front();
        }
        self.spent.push_back((n, agent.to_owned(), code, rc));
    }

    fn check(&self, agent: &str, key: &str, hash: &str) -> KeyState {
        match self.keys.get(&(agent.to_owned(), key.to_owned())) {
            None => KeyState::Fresh,
            Some((h, rc)) if h == hash => KeyState::Replay(*rc),
            Some((_, rc)) => KeyState::Reused(*rc),
        }
    }

    fn bind(&mut self, agent: &str, key: &str, hash: &str, rc: u64) {
        self.keys
            .insert((agent.to_owned(), key.to_owned()), (hash.to_owned(), rc));
    }

    fn prune(&mut self, now: i64) {
        self.plans.retain(|_, p| p.expires_ms > now);
        // at most 32 live plans per agent: drop the oldest. Plan numbers are
        // random and the clock can step back, so age is the creation number
        let mut per: BTreeMap<String, Vec<(u64, u64)>> = BTreeMap::new();
        for (n, p) in &self.plans {
            per.entry(p.who.agent().to_owned())
                .or_default()
                .push((p.made, *n));
        }
        for (_, mut ns) in per {
            if ns.len() > 32 {
                ns.sort_unstable();
                for (_, n) in &ns[..ns.len() - 32] {
                    self.plans.remove(n);
                }
            }
        }
    }
}

/// The request hash of an upload: the blobs it names, in order.
fn upload_hash(blobs: &[BlobIn], who: &Principal) -> String {
    let list: Vec<Value> = blobs
        .iter()
        .map(|b| json!([b.hash, b.size, b.mime]))
        .collect();
    crate::step_up::request_hash(json!({"op": "upload", "blobs": list}), who)
}

/// For each round just asked, the text to show him, as a note on the answer.
fn to_show<'a>(
    relayed: &'a [(usize, Relayed)],
    at: &'a [String],
) -> impl Iterator<Item = Value> + 'a {
    relayed.iter().filter_map(|(i, r)| {
        Some(json!({"path": at.get(*i), "code": "show_him", "message": r.to_show()?}))
    })
}

/// The idempotency gate, through the kernel's one decision function: `None`
/// when the call should write.
fn gate<T>(im: &Interim, st: KeyState) -> Option<Done<T>> {
    let (key, rc) = match st {
        KeyState::Fresh => (Key::Fresh, 0),
        KeyState::Replay(rc) => (Key::Same, rc),
        KeyState::Reused(rc) => (Key::Other, rc),
    };
    let b = core::Batch {
        key,
        fences: &[],
        reads: &[],
        cycle: false,
        verdicts: &[],
        rights: false,
    };
    match core::decide(&b) {
        Decision::Replay => Some(Done::Replay {
            rc,
            token: im.tokens.get(&rc).cloned(),
        }),
        Decision::Refuse(core::Refusal::KeyReused) => Some(Done::Reused { rc }),
        _ => None,
    }
}

impl<S: disc::Store> Tron<S>
where
    S::Error: std::fmt::Debug,
{
    fn im(&self) -> std::sync::MutexGuard<'_, Interim> {
        self.interim.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The receipt `agent`'s `key` was first used for, when the kernel knows
    /// the key: what a write outside the ledger (Kora's marks) checks, so one
    /// key never stands for two requests (FT-1877).
    pub fn key_used(&self, agent: &str, key: &str) -> Option<u64> {
        self.im()
            .keys
            .get(&(agent.to_owned(), key.to_owned()))
            .map(|(_, rc)| *rc)
    }

    /// The claim (id and token) the plan `n` of `who` was made with, if any
    /// (FT-1062): `apply` with `release_after` releases that claim when the
    /// call names none. Read before the apply, which spends the plan.
    pub fn plan_claim(&self, who: &Principal, n: u64) -> Option<(u64, String)> {
        let im = self.im();
        let rec = im.plans.get(&n).filter(|p| p.who == *who)?;
        rec.presented.as_ref().map(|p| (p.claim, p.token.clone()))
    }

    /// Whether `agent`'s `key` would be known after a restart: the
    /// idempotency index rebuilt from the ledger alone (test builds only).
    #[cfg(feature = "conformance")]
    pub fn key_known_after_restart(&self, agent: &str, key: &str) -> bool {
        let rebuilt = Interim::rebuild(&self.reader);
        rebuilt
            .keys
            .contains_key(&(agent.to_owned(), key.to_owned()))
    }

    /// Drop everything the interim engine keeps only in memory (plans and
    /// claim tokens) and rebuild the rest from the ledger, as a restart does
    /// (test builds only).
    #[cfg(feature = "conformance")]
    pub fn forget_memory(&self) {
        *self.im() = Interim::rebuild(&self.reader);
    }

    /// A fresh plan number: random (48 bits, never 0), so a plan id cannot be
    /// guessed from another, and never one drawn before by this process or
    /// already applied (the ledger keeps those across a restart). Gives
    /// up after [`PLAN_NUMBER_TRIES`] draws (a stuck or broken random source)
    /// instead of looping forever under the kernel's lock.
    fn plan_number(&self, im: &mut Interim) -> Result<u64, Refused> {
        for _ in 0..PLAN_NUMBER_TRIES {
            let mut raw = [0u8; 6];
            self.rng.fill(&mut raw);
            let n = raw.iter().fold(0u64, |a, b| (a << 8) | u64::from(*b));
            if n != 0 && !im.applied.contains_key(&n) && im.issued.insert(n) {
                return Ok(n);
            }
        }
        Err(Refused::one(Problem::new(
            "",
            "unavailable",
            format!(
                "no fresh plan number after {PLAN_NUMBER_TRIES} draws; the random source looks stuck"
            ),
        )))
    }

    /// Refuse a claim or comment that names a mark when the caller is not
    /// Flynn (FT-715); the whole call is refused, nothing is written.
    fn refuse_marks(&self, who: &Principal, ids: &[u64]) -> Result<(), Failure> {
        let problems = self.reader.read(|v, _| {
            crate::rules::portal_only_item_problems(who, v, ids, flynnos_items::MARK_KIND, "/ids")
        });
        if problems.is_empty() {
            return Ok(());
        }
        Err(Failure {
            code: "not_permitted",
            message: problems[0].message.clone(),
            problems,
            ..Default::default()
        })
    }

    /// One comment, one batch. Comments are append-only: never locked, never
    /// versioned.
    pub fn comment(
        &self,
        who: &Principal,
        item: u64,
        body: &str,
        key: &str,
    ) -> Result<Done<Committed>, Failure> {
        self.refuse_marks(who, &[item])?;
        let actor = who.actor();
        let hash =
            crate::step_up::request_hash(json!({"op": "comment", "id": item, "body": body}), who);
        let mut im = self.im();
        if let Some(d) = gate(&im, im.check(&actor.agent, key, &hash)) {
            return Ok(d);
        }
        // role and channel as an apply records them: the Portal reads who wrote
        // a comment (Flynn, agent, outside) from these, never from the writer
        let mut blob = json!({"interim": 1, "op": "comment", "key": key, "hash": hash, "item": item, "role": who.role().as_str(), "channel": who.channel().as_str()});
        said::record(&mut blob, who, &[(item, body.to_owned())], &[]);
        crate::step_up::model_mark(&mut blob, who);
        let c = self
            .writer
            .comment(&actor, &self.stamp(who), item, body, blob)?;
        im.bind(&actor.agent, key, &hash, c.no);
        Ok(Done::Applied(c))
    }

    /// Many comments, one batch, one key: all or nothing.
    pub fn comment_many(
        &self,
        who: &Principal,
        list: &[(u64, String)],
        key: &str,
    ) -> Result<Done<Committed>, Failure> {
        self.comment_many_h(who, list, key, None, &[])
    }

    /// `comment_many`; `hash_of` names the whole request when these comments
    /// are what an inline batch kept after its locked ops were set aside.
    fn comment_many_h(
        &self,
        who: &Principal,
        list: &[(u64, String)],
        key: &str,
        hash_of: Option<&Value>,
        relayed: &[(usize, Relayed)],
    ) -> Result<Done<Committed>, Failure> {
        let ids: Vec<u64> = list.iter().map(|(i, _)| *i).collect();
        self.refuse_marks(who, &ids)?;
        let actor = who.actor();
        let hash = match hash_of {
            Some(o) => crate::step_up::request_hash(json!({"op": "apply", "ops": o}), who),
            None => crate::step_up::request_hash(json!({"op": "comment", "comments": list}), who),
        };
        let mut im = self.im();
        if let Some(d) = gate(&im, im.check(&actor.agent, key, &hash)) {
            return Ok(d);
        }
        let mut blob = json!({"interim": 1, "op": "comment", "key": key, "hash": hash, "items": list.iter().map(|(i, _)| *i).collect::<Vec<_>>(), "role": who.role().as_str(), "channel": who.channel().as_str()});
        said::record(&mut blob, who, list, relayed);
        crate::step_up::model_mark(&mut blob, who);
        let c = self
            .writer
            .comment_many(&actor, &self.stamp(who), list, blob)?;
        im.bind(&actor.agent, key, &hash, c.no);
        Ok(Done::Applied(c))
    }

    /// Has `who` already used `key`? Asked before any bytes are stored, so a
    /// replayed or reused key leaves nothing behind. `None`: go ahead (the
    /// write itself checks again under the lock).
    pub fn upload_seen(
        &self,
        who: &Principal,
        blobs: &[BlobIn],
        key: &str,
    ) -> Option<Done<(Vec<bool>, Committed)>> {
        let im = self.im();
        gate(
            &im,
            im.check(&who.actor().agent, key, &upload_hash(blobs, who)),
        )
    }

    /// Record uploaded blobs (tickets-spec §6, the `upload` tool): the bytes
    /// are already in the blob store; this writes one `BlobRecorded` ledger
    /// record per hash not yet recorded, in one batch under one key. Like a
    /// comment it only appends, so it skips plan then apply (F-012 #1).
    /// Returns, per blob, whether it was recorded before this call.
    pub fn record_blobs(
        &self,
        who: &Principal,
        blobs: &[BlobIn],
        key: &str,
    ) -> Result<Done<(Vec<bool>, Committed)>, Failure> {
        self.record_blobs_named(who, blobs, &[], key)
    }

    /// [`Tron::record_blobs`], keeping the file name each blob was uploaded
    /// under (`names`, by blob index) in the batch's engine record, so an
    /// `attach` with no `filename` can default to it (FT-603).
    pub fn record_blobs_named(
        &self,
        who: &Principal,
        blobs: &[BlobIn],
        names: &[String],
        key: &str,
    ) -> Result<Done<(Vec<bool>, Committed)>, Failure> {
        if !self.plugins.schema().blobs() {
            return Err(Failure {
                code: "not_supported",
                message: "the blob store plugin is not registered on this box".into(),
                ..Default::default()
            });
        }
        let actor = who.actor();
        let hash = upload_hash(blobs, who);
        let mut im = self.im();
        if let Some(d) = gate(&im, im.check(&actor.agent, key, &hash)) {
            return Ok(d);
        }
        let mut blob = json!({"interim": 1, "op": "upload", "key": key, "hash": hash,
            "blobs": blobs.iter().map(|b| format!("blob:sha256:{}", b.hash)).collect::<Vec<_>>()});
        // the same bytes sent twice in one call keep the first name (FT-783)
        let mut named: Map<String, Value> = Map::new();
        for (b, n) in blobs.iter().zip(names).filter(|(_, n)| !n.is_empty()) {
            named
                .entry(format!("blob:sha256:{}", b.hash))
                .or_insert_with(|| json!(n));
        }
        if !named.is_empty() {
            blob["names"] = Value::Object(named);
        }
        crate::step_up::model_mark(&mut blob, who);
        let (existed, c) = self
            .writer
            .record_blobs(&actor, &self.stamp(who), blobs, blob)?;
        im.bind(&actor.agent, key, &hash, c.no);
        Ok(Done::Applied((existed, c)))
    }

    /// Lease items. The token is returned once (and again on a replay while
    /// the lease is live and the process has not restarted).
    pub fn claim(
        &self,
        who: &Principal,
        ids: &[u64],
        ttl_ms: i64,
        note: Option<&Value>,
        key: &str,
    ) -> Result<Done<ClaimGrant>, Failure> {
        self.refuse_marks(who, ids)?;
        let actor = who.actor();
        // the token is a secret: it is not part of the request hash; the note
        // is hashed as sent and stored only when it is a string
        let hash = crate::step_up::request_hash(
            json!({"op": "claim", "ids": ids, "renew": Value::Null, "ttl_ms": ttl_ms, "note": note}),
            who,
        );
        let note = note.and_then(Value::as_str).map(str::to_owned);
        let mut im = self.im();
        if let Some(d) = gate(&im, im.check(&actor.agent, key, &hash)) {
            return Ok(d);
        }
        let mut blob =
            json!({"interim": 1, "op": "claim", "key": key, "hash": hash, "claim": Value::Null});
        crate::step_up::model_mark(&mut blob, who);
        let g = self
            .writer
            .claim(&actor, &self.stamp(who), ids, ttl_ms, note, blob)?;
        im.bind(&actor.agent, key, &hash, g.committed.no);
        // kept in memory only, for a replay of this same call
        im.tokens.insert(g.committed.no, g.token.clone());
        let live: Vec<u64> = self.reader.read(|v, now| {
            v.claims
                .values()
                .filter(|c| c.live(now))
                .map(|c| c.rc)
                .collect()
        });
        im.tokens.retain(|rc, _| live.contains(rc));
        Ok(Done::Applied(g))
    }

    /// Extend a claim held with `token`. `note` is the call's note, part of
    /// the request hash only. Returns the new expiry.
    pub fn renew(
        &self,
        who: &Principal,
        claim: u64,
        token: &str,
        ttl_ms: i64,
        note: Option<&Value>,
        key: &str,
    ) -> Result<Done<(i64, Committed)>, Failure> {
        let actor = who.actor();
        let hash = crate::step_up::request_hash(
            json!({"op": "claim", "ids": Vec::<u64>::new(), "renew": claim, "ttl_ms": ttl_ms, "note": note}),
            who,
        );
        let mut im = self.im();
        if let Some(d) = gate(&im, im.check(&actor.agent, key, &hash)) {
            return Ok(d);
        }
        let mut blob =
            json!({"interim": 1, "op": "claim", "key": key, "hash": hash, "claim": claim});
        crate::step_up::model_mark(&mut blob, who);
        let r = self
            .writer
            .renew(&actor, &self.stamp(who), claim, token, ttl_ms, blob)?;
        im.bind(&actor.agent, key, &hash, r.1.no);
        Ok(Done::Applied(r))
    }

    /// Give a claim back. With its token anyone may; without it only the
    /// owner (a principal TRON verified, never a role named in the request):
    /// owner beats claims (tickets spec §8.2.2, F-015 #2). An owner release
    /// moves each item's generation on, so the holder's next write with the
    /// claim is `stale_generation`, and shows in each item's history with
    /// the holder and `reason`. A non-owner without the token is refused
    /// `not_permitted`.
    pub fn release(
        &self,
        who: &Principal,
        claim: u64,
        token: Option<&str>,
        reason: Option<&str>,
        key: &str,
    ) -> Result<Done<Committed>, Failure> {
        let actor = who.actor();
        let reason = Self::release_reason(reason)?;
        let mut req = json!({"op": "release", "claim": claim});
        if let Some(r) = &reason {
            // only when given, so the hash of a request without one is as before
            req["reason"] = json!(r);
        }
        let hash = crate::step_up::request_hash(req, who);
        let mut im = self.im();
        if let Some(d) = gate(&im, im.check(&actor.agent, key, &hash)) {
            return Ok(d);
        }
        let mut blob = json!({"interim": 1, "op": "release", "key": key, "hash": hash, "claim": claim, "role": who.role().as_str()});
        crate::step_up::model_mark(&mut blob, who);
        let how = Self::release_as(who, reason);
        let c = self
            .writer
            .release(&actor, &self.stamp(who), claim, token, &how, blob)?;
        im.bind(&actor.agent, key, &hash, c.no);
        Ok(Done::Applied(c))
    }

    /// Release many claims, one batch, one key: all or nothing. The same
    /// rules as [`Tron::release`], one `reason` for all.
    pub fn release_many(
        &self,
        who: &Principal,
        list: &[(u64, Option<String>)],
        reason: Option<&str>,
        key: &str,
    ) -> Result<Done<Committed>, Failure> {
        let actor = who.actor();
        let reason = Self::release_reason(reason)?;
        let ids: Vec<u64> = list.iter().map(|(c, _)| *c).collect();
        // tokens are secrets: only the claim ids are part of the request hash
        let mut req = json!({"op": "release", "claims": ids});
        if let Some(r) = &reason {
            req["reason"] = json!(r);
        }
        let hash = crate::step_up::request_hash(req, who);
        let mut im = self.im();
        if let Some(d) = gate(&im, im.check(&actor.agent, key, &hash)) {
            return Ok(d);
        }
        let mut blob = json!({"interim": 1, "op": "release", "key": key, "hash": hash, "claims": ids, "role": who.role().as_str()});
        crate::step_up::model_mark(&mut blob, who);
        let how = Self::release_as(who, reason);
        let c = self
            .writer
            .release_many(&actor, &self.stamp(who), list, &how, blob)?;
        im.bind(&actor.agent, key, &hash, c.no);
        Ok(Done::Applied(c))
    }

    /// A release reason, cleaned like an op's (1 to [`MAX_REASON_CHARS`]).
    fn release_reason(reason: Option<&str>) -> Result<Option<String>, Failure> {
        match reason.map(clean_reason) {
            None => Ok(None),
            Some(t) if !t.trim().is_empty() && t.chars().count() <= MAX_REASON_CHARS => Ok(Some(t)),
            Some(_) => {
                let mut f = Failure {
                    code: "invalid_argument",
                    message: format!(
                        "reason must be 1 to {MAX_REASON_CHARS} characters and not blank"
                    ),
                    ..Default::default()
                };
                f.problems.push(Problem::new(
                    "/reason",
                    "invalid_argument",
                    f.message.clone(),
                ));
                Err(f)
            }
        }
    }

    /// Who releases: the owner only when TRON verified the principal as the
    /// owner; nothing in the request can say so.
    fn release_as(who: &Principal, reason: Option<String>) -> ReleaseAs {
        ReleaseAs {
            // a passkey step-up is the owner for its few ops only (FT-466)
            owner: who.role() == Role::Owner && !who.is_step_up(),
            reason,
        }
    }

    /// Apply ops inline, without a plan, when every op is merge-safe and
    /// needs no preview (F-023: no new tools; spec §8.1 one-call writes).
    /// Today that is `mark_seen` ([`crate::settings`]); any other op is
    /// `not_supported` here and goes through [`Tron::plan`] and
    /// [`Tron::apply`].
    ///
    /// `{"op":"mark_seen","ids":["FT-3"]}` marks at the current version,
    /// `{"op":"mark_seen","items":{"FT-3":"v:4"}}` at the version shown,
    /// `{"op":"mark_seen","all":true}` every item that is not voided. One
    /// batch and one key for the whole request (at most
    /// [`crate::settings::MAX_SEEN_BATCH`] marks), all or nothing. A call
    /// that moves no marker writes nothing (and binds no key: marks are
    /// idempotent by themselves).
    pub fn mark_seen_inline(
        &self,
        who: &Principal,
        ops: &Value,
        key: &str,
    ) -> Result<Done<crate::settings::SeenOut>, Failure> {
        let actor = who.actor();
        let hash = crate::step_up::request_hash(json!({"op": "apply", "ops": ops}), who);
        let (marks, shown) = self.inline_marks(ops)?;
        let mut im = self.im();
        if let Some(d) = gate(&im, im.check(&actor.agent, key, &hash)) {
            return Ok(d);
        }
        // the marks' own members are held while the caller's are added, so
        // none of those can stand in for one of them
        const OWN: [&str; 4] = ["settings", "ns", "user", "marks"];
        let mut blob = json!({"interim": 1, "op": "apply", "key": key, "hash": hash});
        for k in OWN {
            blob[k] = Value::Null;
        }
        crate::step_up::model_mark(&mut blob, who);
        let mut extra = match blob {
            Value::Object(o) => o,
            _ => Map::new(),
        };
        for k in OWN {
            extra.remove(k);
        }
        // One batch for the whole request, so it is all or nothing and the
        // key binds to the one receipt that holds every mark.
        let cap = crate::settings::MAX_SEEN_BATCH;
        let out = self.mark_seen_with(who, &marks, &shown, cap, extra)?;
        if let Some(rc) = out.receipt {
            im.bind(&actor.agent, key, &hash, rc);
        }
        Ok(Done::Applied(out))
    }

    /// Whether an inline batch is only `mark_seen` ops (the settings path,
    /// [`Tron::mark_seen_inline`]); the one `apply {ops}` path sends such a
    /// batch there and every other to [`Tron::apply_inline`].
    pub fn is_seen_batch(ops: &Value) -> bool {
        ops.as_array().is_some_and(|l| {
            !l.is_empty()
                && l.iter()
                    .all(|o| o.get("op").and_then(Value::as_str) == Some("mark_seen"))
        })
    }

    /// The answer an inline `mark_seen` gave, for a replay of the same
    /// request under the same key (`rc` is the receipt the key is bound
    /// to): the requested items' markers as they are now, and how many
    /// markers the request's batches moved.
    pub fn mark_seen_replayed(
        &self,
        who: &Principal,
        ops: &Value,
        key: &str,
        rc: u64,
    ) -> Result<crate::settings::SeenOut, Failure> {
        let (marks, _) = self.inline_marks(ops)?;
        let agent = who.agent().to_owned();
        let moved = self.reader.read(|v, _| {
            v.journal
                .values()
                .filter(|j| j.meta.agent == agent && j.blob.str("key").as_deref() == Some(key))
                .filter_map(|j| j.blob.get("marks")?.as_array().map(Vec::len))
                .sum()
        });
        let now = self.seen(&agent);
        Ok(crate::settings::SeenOut {
            marks: marks
                .iter()
                .map(|(id, _)| (*id, now.get(id).copied().unwrap_or(0)))
                .collect(),
            moved,
            receipt: Some(rc),
        })
    }

    /// The marks an inline batch asks for, or why it cannot be inline.
    /// With `items`, `comments` may say the newest comment number the caller
    /// was shown for an item (`{"FT-3": 12}`).
    #[allow(clippy::type_complexity)]
    fn inline_marks(&self, ops: &Value) -> Result<(Vec<(u64, Option<u32>)>, Shown), Failure> {
        let schema = &**self.plugins.schema();
        let mut problems = Vec::new();
        let mut marks = Vec::new();
        let mut shown = Shown::default();
        let list = ops.as_array().filter(|l| !l.is_empty() && l.len() <= 200);
        let Some(list) = list else {
            return Err(Failure {
                code: "invalid_argument",
                message: "ops must be a list of 1 to 200 operations".into(),
                ..Default::default()
            });
        };
        for (i, op) in list.iter().enumerate() {
            let path = format!("/ops/{i}");
            let name = op.get("op").and_then(Value::as_str).unwrap_or("");
            if name != "mark_seen" {
                problems.push(
                    Problem::new(
                        format!("{path}/op"),
                        "not_supported",
                        format!("op {name:?} is not applied inline; only mark_seen is"),
                    )
                    .fix("plan it, then apply the plan_id"),
                );
                continue;
            }
            let o = op.as_object().cloned().unwrap_or_default();
            if let Some(k) = o.keys().find(|k| {
                !["op", "ids", "items", "all", "comments", "claims"].contains(&k.as_str())
            }) {
                problems.push(Problem::new(
                    format!("{path}/{k}"),
                    "invalid_argument",
                    format!("mark_seen takes ids, items or all, not {k}"),
                ));
                continue;
            }
            let given = ["ids", "items", "all"]
                .iter()
                .filter(|k| o.contains_key(**k))
                .count();
            if given != 1 {
                problems.push(
                    Problem::new(
                        path.clone(),
                        "invalid_argument",
                        "mark_seen takes exactly one of ids, items or all",
                    )
                    .fix("{\"op\":\"mark_seen\",\"ids\":[\"FT-3\"]}"),
                );
                continue;
            }
            for (key, what, map) in [
                ("comments", "comment number", &mut shown.comments),
                ("claims", "claim number", &mut shown.claims),
            ] {
                let Some(c) = o.get(key) else { continue };
                for (k, v) in c.as_object().into_iter().flatten() {
                    match (flynnos_items::plan::parse_id(schema, k), v.as_u64()) {
                        (Ok(n), Some(no)) => {
                            map.insert(n, no);
                        }
                        _ => problems.push(Problem::new(
                            format!("{path}/{key}/{k}"),
                            "invalid_argument",
                            format!("{key} is an object of id to {what}, like {{\"FT-3\":12}}"),
                        )),
                    }
                }
            }
            if let Some(a) = o.get("all") {
                if a == &json!(true) {
                    marks.extend(self.all_items());
                } else {
                    problems.push(Problem::new(
                        format!("{path}/all"),
                        "invalid_argument",
                        "all must be true",
                    ));
                }
            }
            if let Some(ids) = o.get("ids") {
                match ids.as_array().filter(|a| !a.is_empty()) {
                    None => problems.push(Problem::new(
                        format!("{path}/ids"),
                        "invalid_argument",
                        "ids must be a non-empty list of item ids",
                    )),
                    Some(a) => {
                        for (k, x) in a.iter().enumerate() {
                            match flynnos_items::plan::parse_id(schema, x.as_str().unwrap_or("")) {
                                Ok(n) => marks.push((n, None)),
                                Err(m) => problems.push(Problem::new(
                                    format!("{path}/ids/{k}"),
                                    "invalid_argument",
                                    m,
                                )),
                            }
                        }
                    }
                }
            }
            if let Some(items) = o.get("items") {
                match items.as_object().filter(|m| !m.is_empty()) {
                    None => problems.push(Problem::new(
                        format!("{path}/items"),
                        "invalid_argument",
                        "items must be an object of id to version, like {\"FT-3\":\"v:4\"}",
                    )),
                    Some(m) => {
                        for (k, v) in m {
                            let at = format!("{path}/items/{k}");
                            let ver = v
                                .as_str()
                                .and_then(|s| s.strip_prefix("v:"))
                                .and_then(|n| n.parse::<u32>().ok());
                            match (flynnos_items::plan::parse_id(schema, k), ver) {
                                (Ok(n), Some(v)) => marks.push((n, Some(v))),
                                (Err(m), _) => {
                                    problems.push(Problem::new(at, "invalid_argument", m))
                                }
                                (_, None) => problems.push(Problem::new(
                                    at,
                                    "invalid_argument",
                                    "a version looks like \"v:4\"",
                                )),
                            }
                        }
                    }
                }
            }
        }
        if problems.is_empty() {
            Ok((marks, shown))
        } else {
            Err(Failure {
                code: problems[0].code,
                message: format!("{} problem(s); nothing was written", problems.len()),
                problems,
                ..Default::default()
            })
        }
    }

    /// Plan a batch: caps and plugin ops first (§2.4), then the item planner.
    /// Nothing is written; the plan is kept in memory for [`Tron::apply`].
    ///
    /// Each op may carry `reason` (a short text, up to
    /// [`MAX_REASON_CHARS`]): it is taken off before planning and recorded
    /// with the change when the plan is applied (F-015 #5).
    pub fn plan(
        &self,
        who: &Principal,
        ops: &Value,
        presented: Option<Presented>,
    ) -> Result<PlanOut, Refused> {
        self.reverses(ops)?;
        let mut left = None;
        let Expanded {
            ops: expanded,
            reasons,
            plugin_ops,
            paths,
            undos,
            comments,
            comment_paths,
            comment_each,
            added,
            relayed,
            made: _,
        } = match self.expand(who, ops, &mut left) {
            Ok(x) => x,
            Err(r) => {
                return Err(match left {
                    Some(left) => self.with_planner_problems(r, who, presented.as_ref(), left),
                    None => r,
                });
            }
        };
        self.refuse_comment_marks(who, &comments, &comment_paths)
            .map_err(|f| Refused {
                problems: f.problems,
                ..Default::default()
            })?;
        #[cfg(feature = "conformance")]
        if let Some(write) = BEFORE_PLANNER.take() {
            write();
        }
        let mut planned = self
            .reader
            .plan_as(
                &who.actor(),
                who.role() == Role::Owner,
                presented.as_ref(),
                &expanded,
                comments.len(),
            )
            .map_err(|r| {
                let r = name_attach_blob(r, &expanded);
                match &paths {
                    Some(m) => name_link_from(crate::undo::remap_refused(r, m)),
                    None => r,
                }
            })?;
        if let Some(m) = &paths {
            crate::undo::remap_planned(&mut planned, m, &undos);
        }
        if !undos.is_empty() {
            let problems = self
                .reader
                .read(|v, _| crate::undo::unconfirmed_return(v, &planned.effects));
            if !problems.is_empty() {
                return Err(Refused {
                    problems,
                    lead: Some("conflict"),
                    ..Default::default()
                });
            }
        }
        planned.warnings.extend(waits_for_confirm(&added));
        if who.role() == Role::Agent {
            planned.warnings.extend(use_add_asset(ops));
        }
        // the planner counts its own ops against the cap; a for_each of
        // comments is expanded outside it, so both are counted here
        let max = flynnos_items::plan::MAX_OPS;
        if comment_each && planned.ops.len() + comments.len() > max {
            return Err(Refused::one(Problem::new(
                "/ops",
                "invalid_argument",
                format!(
                    "too many operations after expanding templates and where: a plan takes at most {max} ops, comments included; split the batch"
                ),
            )));
        }
        // a plan of only comments (FT-1665) has no item op: its digest must
        // still tell one such plan from another
        if planned.ops.is_empty() {
            planned.digest = hash_value(&json!([planned.digest, comments]));
        }
        self.judge_plan(who, &mut planned, &reasons, &plugin_ops)?;
        voided_comments(&planned, &comments, &comment_paths)?;
        comment_preview(&mut planned, &comments, &comment_paths);
        // an undo that voids what it made is the way back, not a void to
        // warn about (FT-1003)
        planned.warnings.retain(|w| {
            !(w.code == "void_is_final"
                && w.path
                    .strip_prefix("/ops/")
                    .and_then(|r| r.split('/').next())
                    .and_then(|n| n.parse::<usize>().ok())
                    .is_some_and(|n| ops[n]["op"] == "undo"))
        });
        let mut said = false;
        planned.warnings.retain(|w| {
            let again = w.code == "void_is_final" && said;
            said |= w.code == "void_is_final";
            !again
        });
        // a `new_tag` warning asks for a reason: an op that gave one has answered it
        planned.warnings.retain(|w| {
            !(w.code == "new_tag"
                && w.path
                    .strip_prefix("/ops/")
                    .and_then(|r| r.split('/').next())
                    .and_then(|n| n.parse::<usize>().ok())
                    .is_some_and(|n| reasons.contains_key(&n)))
        });
        let now = self.reader.now_ms();
        let mut im = self.im();
        im.prune(now);
        let n = self.plan_number(&mut im)?;
        let made = im.next_made();
        let commented = comments.iter().map(|(i, _)| *i).collect();
        im.plans.insert(
            n,
            PlanRec {
                who: who.clone(),
                planned: planned.clone(),
                ops: ops.clone(),
                presented,
                reasons,
                plugin_ops,
                undoes: undos.iter().map(|u| u.rc).collect(),
                undo_deadline: undos.iter().map(|u| u.deadline).min(),
                restored: undos
                    .iter()
                    .flat_map(|u| u.restored.iter().map(|(i, p)| (*i, p.clone(), u.rc)))
                    .collect(),
                relinked: undos
                    .iter()
                    .flat_map(|u| {
                        u.relinked
                            .iter()
                            .map(|(f, t, to)| (f.clone(), t.clone(), to.clone(), u.rc))
                    })
                    .collect(),
                comments,
                comment_paths,
                relayed,
                expires_ms: now + PLAN_TTL_MS,
                made,
            },
        );
        Ok(PlanOut {
            n,
            planned,
            commented,
            ttl_ms: PLAN_TTL_MS,
        })
    }

    /// Does a live plan `n` exist that the same agent made as another
    /// principal (another session, channel or role)? Asked after `apply`
    /// answered NotFound, so the refusal can name the session mismatch
    /// (FT-628). Another agent learns nothing: plan ids stay unguessable
    /// and their existence is told only to the agent that made them.
    pub fn plan_of_same_agent(&self, who: &Principal, n: u64) -> bool {
        let agent = who.actor().agent;
        let now = self.reader.now_ms();
        self.im()
            .plans
            .get(&n)
            .is_some_and(|p| p.who != *who && p.who.actor().agent == agent && p.expires_ms > now)
    }

    /// Why plan `n` is gone for `who`'s agent, when this server still knows:
    /// `applied`, or the code of the refusal that spent it (FT-945). Another
    /// agent's plan numbers are never answered.
    pub fn plan_spent(&self, who: &Principal, n: u64) -> Option<&'static str> {
        self.plan_spent_rc(who, n).map(|(code, _)| code)
    }

    /// As [`Self::plan_spent`], with the receipt an applied plan wrote
    /// (none when it wrote nothing): what a lost answer is found by (FT-1059).
    pub fn plan_spent_rc(&self, who: &Principal, n: u64) -> Option<(&'static str, Option<u64>)> {
        let im = self.im();
        let agent = who.actor().agent;
        im.spent
            .iter()
            .rev()
            .find(|(m, a, _, _)| *m == n && *a == agent)
            .map(|(_, _, code, rc)| (*code, *rc))
    }

    /// Apply plan `n` once, under `key`: one DISC batch or nothing.
    pub fn apply(&self, who: &Principal, n: u64, key: &str) -> Result<Done<ApplyOk>, ApplyErr> {
        self.apply_plan(who, n, key, None)
    }

    /// [`Tron::apply`] for a step-up: under the writer lock the plan must
    /// still be the action the passkey approved ([`Tron::step_up_action`]),
    /// or it is a conflict and nothing is written. A part attached to a
    /// `words` article moves no version, so only this sees one that landed
    /// after the passkey was checked (FT-1878).
    pub fn apply_step_up(
        &self,
        who: &Principal,
        n: u64,
        key: &str,
        action: &str,
    ) -> Result<Done<ApplyOk>, ApplyErr> {
        self.apply_plan(who, n, key, Some(action))
    }

    fn apply_plan(
        &self,
        who: &Principal,
        n: u64,
        key: &str,
        approved: Option<&str>,
    ) -> Result<Done<ApplyOk>, ApplyErr> {
        let actor = who.actor();
        let now = self.reader.now_ms();
        let mut im = self.im();
        // The request is the plan and what it was made from: its digest covers
        // the ops and the versions it read.
        let hash = crate::step_up::request_hash(
            json!({"op": "apply", "plan_id": n, "digest": im.digest_of(n)}),
            who,
        );
        if let Some(d) = gate(&im, im.check(&actor.agent, key, &hash)) {
            return Ok(d);
        }
        // only the same agent, session, role and channel that planned it may
        // touch it: anyone else gets NotFound and the plan stays (#133)
        if im.plans.get(&n).is_none_or(|p| p.who != *who) {
            return Err(ApplyErr::NotFound);
        }
        // single use: gone after this call, unless it is refused only
        // because an item is locked (FT-945)
        let rec = im.plans.remove(&n).expect("checked just above");
        if rec.expires_ms <= now {
            im.note_spent(n, &actor.agent, "plan_expired");
            return Err(ApplyErr::Expired);
        }
        // the undo window is checked again here, on the same clock
        if let Some(d) = rec.undo_deadline
            && now > d
        {
            let message = format!(
                "the undo window ({} minutes after the write) closed after this plan was made; nothing was written",
                crate::undo::UNDO_WINDOW_MS / 60_000
            );
            return Err(ApplyErr::Failed {
                failure: Failure {
                    code: "illegal_state",
                    message: message.clone(),
                    problems: vec![
                        Problem::new("/plan_id", "illegal_state", message)
                            .fix("plan the change back by hand"),
                    ],
                    ..Default::default()
                },
                ops: rec.ops,
                presented: rec.presented,
            });
        }
        // a pin is of the version that was shown: the apply below would carry
        // it over a later edit of other fields (FT-1557)
        if who.is_step_up()
            && let Some(p) = {
                let schema = &**self.plugins.schema();
                self.reader
                    .read(|v, _| crate::step_up::stale_pin(schema, v, &rec.ops))
            }
        {
            return Err(ApplyErr::Failed {
                failure: Failure {
                    code: "conflict",
                    message: p.message.clone(),
                    problems: vec![p],
                    ..Default::default()
                },
                ops: rec.ops,
                presented: rec.presented,
            });
        }
        // every op already true: commit nothing, so there is no receipt and
        // nothing to undo; the key is held in memory (FT-597)
        if writes_nothing(
            &rec.planned,
            rec.comments.len(),
            rec.plugin_ops.len(),
            rec.undoes.len(),
        ) {
            im.bind(&actor.agent, key, &hash, NOTHING_RC);
            im.note_applied(n, &rec.planned.digest);
            im.note_spent(n, &actor.agent, "applied");
            return Ok(Done::Applied(nothing_committed(
                &rec.planned,
                rec.comments.len(),
                now,
            )));
        }
        // the role is part of the record: a later batch reads it to tell a
        // field the owner set (CLU's KR-001)
        let mut blob = json!({"interim": 1, "op": "apply", "key": key, "hash": hash, "plan": format!("pl-{n}"), "digest": rec.planned.digest, "role": who.role().as_str(), "channel": who.channel().as_str()});
        crate::step_up::marks(&mut blob, who);
        // handle -> index of the created item: a same-key replay answers the
        // handle map the first call answered (FT-584)
        if !rec.planned.handles.is_empty() {
            blob["handles"] = json!(rec.planned.handles);
        }
        if !rec.plugin_ops.is_empty() {
            blob["plugin_ops"] = Value::Object(
                rec.plugin_ops
                    .iter()
                    .map(|(i, o)| (i.to_string(), json!(o)))
                    .collect::<Map<_, _>>(),
            );
        }
        if !rec.undoes.is_empty() {
            blob["undoes"] = json!(
                rec.undoes
                    .iter()
                    .map(|n| format!("rc-{n}"))
                    .collect::<Vec<_>>()
            );
            // fields as [item, pointer, rc]; links made again as
            // ["link", from, type, to, rc]
            blob["restored"] = json!(
                rec.restored
                    .iter()
                    .map(|(i, p, rc)| json!([flynnos_items::ids::display(*i), p, rc]))
                    .chain(
                        rec.relinked
                            .iter()
                            .map(|(f, t, to, rc)| json!(["link", f, t, to, rc]))
                    )
                    .collect::<Vec<_>>()
            );
        }
        if !rec.reasons.is_empty() {
            blob["reasons"] = Value::Object(
                rec.reasons
                    .iter()
                    .map(|(i, r)| (i.to_string(), json!(r)))
                    .collect::<Map<_, _>>(),
            );
        }
        said::record(&mut blob, who, &rec.comments, &rec.relayed);
        if let Some(r) = reverses::named(&rec.ops) {
            blob[reverses::KEY] = json!(r);
        }
        let rules = self.plugins.rules();
        let schema = &**self.plugins.schema();
        let reasons = &rec.reasons;
        let undone = !rec.undoes.is_empty();
        match self.writer.commit_with_comments(
            &actor,
            &self.stamp(who),
            rec.presented.as_ref(),
            &rec.planned,
            &rec.comments,
            blob,
            |view, live, recs| {
                confirm_still_as_read(view, &rec.planned, &rec.plugin_ops)?;
                // a write since the plan may have changed a confirmed field
                // the undo does not touch (FT-2026)
                if undone {
                    let problems = crate::undo::unconfirmed_return(view, &live.effects);
                    if let Some(p) = problems.first() {
                        return Err(Failure {
                            code: "conflict",
                            message: p.message.clone(),
                            problems,
                            ..Default::default()
                        });
                    }
                }
                if let Some(action) = approved {
                    approved_still(schema, view, who, n, &rec.ops, &rec.planned.digest, action)?;
                }
                crate::rules::under_lock(
                    rules,
                    schema,
                    view,
                    live,
                    recs,
                    reasons,
                    &rec.plugin_ops,
                    who,
                    now,
                )
            },
        ) {
            // a lock is someone else's claim, not a fault of the plan: the
            // plan stays usable until it expires, so the same apply works
            // once the claim ends (FT-945)
            Err(failure)
                if failure.conflicts.is_empty()
                    && !failure.problems.is_empty()
                    && failure.problems.iter().all(|p| p.code == "locked") =>
            {
                let (ops, presented) = (rec.ops.clone(), rec.presented.clone());
                im.plans.insert(n, rec);
                Err(ApplyErr::Failed {
                    failure,
                    ops,
                    presented,
                })
            }
            Err(failure) => {
                im.note_spent(n, &actor.agent, failure.code);
                Err(ApplyErr::Failed {
                    failure: comment_failure_at(failure, &rec.comment_paths),
                    ops: rec.ops,
                    presented: rec.presented,
                })
            }
            Ok(c) => {
                im.bind(&actor.agent, key, &hash, c.no);
                im.note_applied(n, &rec.planned.digest);
                im.note_spent_rc(n, &actor.agent, "applied", Some(c.no));
                Ok(Done::Applied(ApplyOk {
                    committed: c,
                    ops: acting_ops(&rec.planned) + rec.comments.len(),
                    warnings: rec
                        .planned
                        .warnings
                        .iter()
                        .map(|w| w.to_json())
                        .chain(to_show(&rec.relayed, &rec.comment_paths))
                        .collect(),
                    would_assign: rec.planned.would_assign.clone(),
                }))
            }
        }
    }

    /// The action digest ([`crate::step_up::action_digest`]) of plan `n`,
    /// when `who` made it, it is still held and unexpired: what the Portal
    /// binds a step-up passkey challenge to (FT-466).
    pub fn step_up_action(&self, who: &Principal, n: u64) -> Option<String> {
        let now = self.reader.now_ms();
        let (ops, plan) = {
            let im = self.im();
            let p = im.plans.get(&n).filter(|p| p.who == *who)?;
            (p.expires_ms > now).then(|| (p.ops.clone(), p.planned.digest.clone()))?
        };
        let schema = &**self.plugins.schema();
        Some(
            self.reader
                .read(|v, _| crate::step_up::action_now(schema, v, who.session(), n, &ops, &plan)),
        )
    }

    /// The ops of plan `n`, when `who` made it and it is still held and
    /// unexpired (FT-747: the Portal re-checks an accept's versions at apply).
    pub fn step_up_ops(&self, who: &Principal, n: u64) -> Option<Value> {
        let now = self.reader.now_ms();
        let im = self.im();
        let p = im.plans.get(&n).filter(|p| p.who == *who)?;
        (p.expires_ms > now).then(|| p.ops.clone())
    }

    /// Apply a batch in one call, with no plan first (F-012 #1, F-023: no
    /// new tool). Only merge-safe ops are taken, the ones that cannot
    /// conflict with any other writer:
    /// - a quick capture: `{"op":"capture",...}` (its required fields, and
    ///   optionally body, tags and an existing parent) or a `create` of the
    ///   schema's capture kind setting only its required fields, with no
    ///   parent, links or handle;
    /// - such a `create` of a kind that stands alone
    ///   ([`flynnos_items::Schema::stands_alone`]: a reading, a status update, a
    ///   handoff);
    /// - `tag` / `untag` of one item by `id`, with no version;
    /// - `link` of `from` to `to` by id, with no version (FT-1654);
    /// - `comment` (`{"op":"comment","id":"FT-3","body":"..."}`); a list of
    ///   only comments is their own append-only batch, and comments beside
    ///   other ops are appended in those ops' batch (FT-467).
    ///
    /// `reason` is taken on any op (recorded, as plan does; KR-001 asks for
    /// one on a tag of an owner-set list). A batch of only `add_asset` is taken
    /// too (FT-2012): it only adds. Anything else is refused `not_supported` at its op, with the fix
    /// "plan, then apply". Inside it is the same engine call as plan then
    /// apply: caps and plugin ops, the planner, CLU at plan and again under
    /// the writer lock, one DISC batch, the same idempotency and journal.
    pub fn apply_inline(
        &self,
        who: &Principal,
        ops: &Value,
        key: &str,
    ) -> Result<Done<ApplyOk>, ApplyErr> {
        self.apply_inline_claimed(who, ops, key, None)
    }

    /// Is `ops` one `update` of one item that apply may plan and commit in
    /// one call (FT-343): `id`, `expected_version` and `set`, and at most a
    /// `reason` and a `note`, with any comment ops beside it. One `close`
    /// (with `resolution`, `status`) or `reopen` (with `status`) of one item
    /// by `id` and `expected_version` is taken the same way (FT-946). No `unset`, `where`, `targets` or template, and no `kind` in
    /// `set`: a kind change moves fields and cannot be undone, so it keeps
    /// its preview (plan, then apply).
    pub fn is_inline_update(ops: &Value) -> bool {
        // comments beside it ride in its batch (FT-467)
        let Some(list) = ops.as_array() else {
            return false;
        };
        let mut core = list.iter().filter(|o| !said::is_comment_op(o));
        let (Some(o), None) = (core.next(), core.next()) else {
            return false;
        };
        let guarded =
            o.get("id").is_some_and(Value::is_string) && o.get("expected_version").is_some();
        let keys = |extra: &[&str]| {
            o.as_object().is_some_and(|m| {
                m.keys().all(|k| {
                    matches!(
                        k.as_str(),
                        "op" | "id" | "expected_version" | "reason" | "note"
                    ) || extra.contains(&k.as_str())
                })
            })
        };
        match o.get("op").and_then(Value::as_str) {
            Some("update") => {
                guarded
                    && o.get("set")
                        .and_then(Value::as_object)
                        .is_some_and(|s| !s.contains_key("kind"))
                    && keys(&["set"])
            }
            // one guarded close or reopen of one item (FT-946): the same
            // version check as an update, and as easy to take back
            Some("close") => guarded && keys(&["resolution", "status"]),
            Some("reopen") => guarded && keys(&["status"]),
            _ => false,
        }
    }

    /// [`Tron::apply_inline`], with the claim the caller holds on the item
    /// when the batch is one inline update of a claimed item. Every guard of
    /// plan then apply still runs: the version and per-field conflict check,
    /// the claim gate, the rules and the sensitive-field checks, once at
    /// planning and again under the writer lock.
    pub fn apply_inline_claimed(
        &self,
        who: &Principal,
        ops: &Value,
        key: &str,
        presented: Option<Presented>,
    ) -> Result<Done<ApplyOk>, ApplyErr> {
        let first = self.apply_inline_with(who, ops, key, presented.clone(), None);
        // FT-1074: a batch with a comment, refused only because some ops hit
        // another session's lock, applies the rest: the comment is never
        // locked, so it is not lost with the locked ops
        let locked = match &first {
            Err(ApplyErr::Refused(r)) => Some(&r.problems),
            Err(ApplyErr::Failed { failure, .. }) if failure.conflicts.is_empty() => {
                Some(&failure.problems)
            }
            _ => None,
        };
        let Some(problems) =
            locked.filter(|p| !p.is_empty() && p.iter().all(|p| p.code == "locked"))
        else {
            return first;
        };
        let Some(list) = ops.as_array() else {
            return first;
        };
        let mut drop_at: Vec<usize> = Vec::new();
        for p in problems {
            let n = p
                .path
                .strip_prefix("/ops/")
                .and_then(|r| r.split('/').next())
                .and_then(|n| n.parse::<usize>().ok());
            match n {
                Some(n) if n < list.len() && !drop_at.contains(&n) => drop_at.push(n),
                Some(_) => {}
                None => return first,
            }
        }
        let is_comment = said::is_comment_op;
        let kept: Vec<Value> = list
            .iter()
            .enumerate()
            .filter(|(i, _)| !drop_at.contains(i))
            .map(|(_, o)| o.clone())
            .collect();
        if drop_at.iter().any(|i| is_comment(&list[*i])) || !kept.iter().any(is_comment) {
            return first;
        }
        let kept = Value::Array(kept);
        match self.apply_inline_with(who, &kept, key, presented, Some(ops)) {
            Ok(Done::Applied(mut a)) => {
                for p in problems {
                    let mut w = p.to_json();
                    w["code"] = json!("op_refused_locked");
                    a.warnings.push(w);
                }
                Ok(Done::Applied(a))
            }
            other => other,
        }
    }

    /// `apply_inline_claimed` on `ops`; `hash_of` is the request the key
    /// stands for when `ops` is what is left of it after locked ops were set
    /// aside, so a retry of the whole request is a replay.
    fn apply_inline_with(
        &self,
        who: &Principal,
        ops: &Value,
        key: &str,
        presented: Option<Presented>,
        hash_of: Option<&Value>,
    ) -> Result<Done<ApplyOk>, ApplyErr> {
        let presented = presented.filter(|_| Self::is_inline_update(ops));
        // on the receipt and in the request hash, only when sent
        let who = &match self.reverses(ops).map_err(ApplyErr::Refused)? {
            Some(r) => who.clone().with_asked(reverses::KEY, json!(r)),
            None => who.clone(),
        };
        let refuse = |path: String, code: &'static str, msg: String, fix: &str| {
            ApplyErr::Refused(Refused::one(Problem::new(path, code, msg).fix(fix)))
        };
        let list = match ops.as_array() {
            Some(l) if !l.is_empty() && l.len() <= MAX_INLINE_OPS => l,
            _ => {
                return Err(refuse(
                    "/ops".into(),
                    "invalid_argument",
                    format!("ops must be a list of 1 to {MAX_INLINE_OPS} merge-safe ops"),
                    "{\"ops\":[{\"op\":\"capture\",\"subject\":\"an idea\"}]}",
                ));
            }
        };
        // the owner's taps are receipts of their own, never part of a batch
        if list.iter().any(said::is_label_op) {
            return self.label_said(who, list, key);
        }
        // seen markers are a settings write, never part of an item batch
        if let Some(i) = list
            .iter()
            .position(|o| o.get("op").and_then(Value::as_str) == Some("mark_seen"))
        {
            return Err(refuse(
                format!("/ops/{i}/op"),
                "not_supported",
                if Self::is_seen_batch(ops) {
                    "a batch of only mark_seen is applied by Tron::mark_seen_inline".into()
                } else {
                    "mark_seen goes in its own inline apply, not with item ops".into()
                },
                "send the mark_seen ops alone: {\"ops\":[{\"op\":\"mark_seen\",\"ids\":[\"FT-3\"]}]}",
            ));
        }
        let is_comment = said::is_comment_op;
        // only comments: their own append-only batch, as before; comments
        // beside merge-safe ops ride in the ops' batch (FT-467)
        // (a design-level answer also creates records, so it goes the long way)
        if list.iter().all(is_comment)
            && !self
                .reader
                .read(|v, _| list.iter().any(|o| said::writes_records(v, o)))
        {
            return self.inline_comments(who, list, key, hash_of);
        }
        let schema = &**self.plugins.schema();
        let actor = who.actor();
        let hash = crate::step_up::request_hash(
            json!({"op": "apply", "ops": hash_of.unwrap_or(ops)}),
            who,
        );
        let mut im = self.im();
        if let Some(d) = gate(&im, im.check(&actor.agent, key, &hash)) {
            return Ok(d);
        }
        // FT-2012: `add_asset` is one call with no plan. It makes a new asset
        // nobody else can be writing to, and expands into the ops checked
        // below by the planner and the rules like any plan's
        let adding = list
            .iter()
            .all(|o| o.get("op").and_then(Value::as_str) == Some("add_asset"));
        // only merge-safe ops: checked on the request, then on what it parses to
        let mut problems = Vec::new();
        for (i, o) in list.iter().enumerate() {
            let name = o.get("op").and_then(Value::as_str).unwrap_or("");
            let has = |k: &str| o.get(k).is_some();
            let ok = match name {
                "capture" | "create" | "comment" | said::RELAY_OP | said::ASK_OP => true,
                // a helper takes or returns its order: one update of the
                // handoff, at the version the op itself reads
                "accept_handoff" | "return_work" => {
                    list.iter().filter(|x| !is_comment(x)).count() == 1
                }
                "add_asset" => adding,
                "tag" | "untag" => !has("expected_version") && !has("targets") && !has("where"),
                // a link takes no version: it commutes with other writers
                // (FT-1654); by id only, never to a `$handle`
                "link" => {
                    !has("expected_version")
                        && !has("targets")
                        && !has("where")
                        && ["from", "to"].iter().all(|k| {
                            o.get(k)
                                .and_then(Value::as_str)
                                .is_some_and(|s| !s.starts_with('$'))
                        })
                }
                // adds one file link and edits nothing (FT-893)
                "attach" => !has("expected_version") && !has("targets") && !has("where"),
                // one guarded field update (FT-343), close or reopen (FT-946)
                "update" | "close" | "reopen" => Self::is_inline_update(ops),
                // a plugin op on append-only kinds only (record_meter):
                // what it stands for is checked again once parsed below
                n => self.append_only_op(n),
            };
            // a kind's name sent as the op (FT-987): the one path is a
            // create of that kind, inline when the kind stands alone
            if !ok && let Some(k) = schema.kind(name) {
                let inline = if schema.stands_alone(&k.name) {
                    "; apply takes it without a plan"
                } else {
                    "; plan it, then apply"
                };
                problems.push(
                    Problem::new(
                        format!("/ops/{i}/op"),
                        "invalid_argument",
                        format!("{name:?} is a kind, not an op: an item of it is made with op create{inline}"),
                    )
                    .fix(format!(
                        "send {{\"op\":\"create\",\"kind\":\"{name}\",\"fields\":{{...}}}}"
                    )),
                );
                continue;
            }
            // an update, close or reopen that does not go inline says which
            // part stops it, not a list that includes the op (FT-1078)
            let why_not = if !ok && matches!(name, "update" | "close" | "reopen") {
                if name == "update"
                    && o.get("set")
                        .and_then(Value::as_object)
                        .is_some_and(|s| s.contains_key("kind"))
                {
                    Some(
                        "a kind change needs a plan; the same update without kind in set goes inline",
                    )
                } else if !has("id") || !has("expected_version") {
                    Some("an inline update, close or reopen needs id and expected_version")
                } else if list.iter().filter(|x| !is_comment(x)).count() > 1 {
                    Some(
                        "an inline update, close or reopen is the only op of the call (comments may ride along)",
                    )
                } else {
                    None
                }
            } else {
                None
            };
            if !ok && let Some(why) = why_not {
                problems.push(
                    Problem::new(
                        format!("/ops/{i}/op"),
                        "not_supported",
                        format!("{name:?} cannot go inline: {why}"),
                    )
                    .fix("send this batch to plan, then apply the plan_id"),
                );
            } else if !ok {
                problems.push(
                    Problem::new(
                        format!("/ops/{i}/op"),
                        "not_supported",
                        format!(
                            "apply without a plan takes only merge-safe ops (capture, a create of the capture kind with only its required fields, a reading, a status_update, a handoff, tag, untag and link by id with no version, attach, comment) or one update, close or reopen of one item (id, expected_version, and set for an update; optional reason); {name:?} needs plan, then apply"
                        ),
                    )
                    .fix("send this batch to plan, then apply the plan_id"),
                );
            }
        }
        if !problems.is_empty() {
            let lead = problems.first().map(|p| p.code);
            return Err(ApplyErr::Refused(Refused {
                problems,
                lead,
                ..Default::default()
            }));
        }
        // inline ops are capture, create, tag, untag, link, attach and plugin
        // ops on append-only kinds, each one create (checked above and again once
        // parsed), so nothing expands into several ops but `add_asset`;
        // comments are taken out, and `paths` points what is left back into
        // the request
        let Expanded {
            ops: expanded,
            reasons,
            plugin_ops,
            paths,
            comments,
            comment_paths,
            added,
            relayed,
            made,
            ..
        } = self
            .expand(who, ops, &mut None)
            .map_err(ApplyErr::Refused)?;
        self.refuse_comment_marks(who, &comments, &comment_paths)
            .map_err(|f| {
                ApplyErr::Refused(Refused {
                    problems: f.problems,
                    ..Default::default()
                })
            })?;
        // a design answer already recorded writes comments only (the key is
        // hashed the same way both ways, so a retry still replays)
        if expanded.as_array().is_some_and(Vec::is_empty) && !comments.is_empty() {
            drop(im);
            return self.inline_comments(who, list, key, hash_of);
        }
        let back = |r: Refused| match &paths {
            Some(m) => crate::undo::remap_refused(r, m),
            None => r,
        };
        // a design-level answer relayed again makes no record: comments are
        // all there is, and the parser takes no empty list
        let parsed = if !comments.is_empty() && expanded.as_array().is_some_and(Vec::is_empty) {
            Vec::new()
        } else {
            flynnos_items::plan::parse_ops(schema, &expanded).map_err(|problems| {
                ApplyErr::Refused(back(Refused {
                    problems,
                    ..Default::default()
                }))
            })?
        };
        for so in parsed.iter().filter(|_| !adding) {
            let safe = match &so.op {
                flynnos_items::plan::Op::Create { .. } => {
                    // a capture op may also carry body, tags and a parent
                    // (it is still a new item nobody else can conflict
                    // with); an explicit create may not
                    let is_capture_op = so
                        .src
                        .strip_prefix("/ops/")
                        .and_then(|n| n.parse::<usize>().ok())
                        .and_then(|n| expanded.get(n))
                        .is_some_and(|o| o.get("op").and_then(Value::as_str) == Some("capture"));
                    flynnos_items::plan::is_merge_safe_create(schema, &so.op)
                        || (is_capture_op && flynnos_items::plan::is_capture_shape(schema, &so.op))
                }
                flynnos_items::plan::Op::Tag { expected, .. } => expected.is_none(),
                // a link, or an attach (a link of type attachment to a
                // blob, FT-893)
                flynnos_items::plan::Op::Link { expected, .. } => expected.is_none(),
                // the one guarded update the request check let through: the
                // planner below still refuses a stale version, a held item,
                // a rule break or a sensitive field exactly as plan does
                flynnos_items::plan::Op::Update { expected, .. }
                | flynnos_items::plan::Op::Close { expected, .. }
                | flynnos_items::plan::Op::Reopen { expected, .. } => expected.is_some(),
                _ => false,
            };
            let server_made = so
                .src
                .strip_prefix("/ops/")
                .and_then(|n| n.parse::<usize>().ok())
                .is_some_and(|n| made.contains(&n));
            if !safe && !server_made {
                problems.push(
                    Problem::new(
                        paths
                            .as_ref()
                            .map_or(so.src.clone(), |m| crate::undo::remap(&so.src, m)),
                        "not_supported",
                        "apply without a plan takes a create only as a quick capture (op capture: the capture kind, its required fields, and optionally body, tags and parent) or of a kind that stands alone (a reading, a status_update, a handoff), with no parent, links or handle",
                    )
                    .fix(
                        if so
                            .src
                            .strip_prefix("/ops/")
                            .and_then(|n| n.parse::<usize>().ok())
                            .and_then(|n| expanded.get(n))
                            .is_some_and(|o| o["op"] == "create" && o["kind"] == "asset")
                        {
                            "for a new asset send op add_asset instead: apply takes it without a plan"
                        } else {
                            "send this batch to plan, then apply the plan_id"
                        },
                    ),
                );
            }
        }
        if !problems.is_empty() {
            return Err(ApplyErr::Refused(Refused {
                problems,
                lead: Some("not_supported"),
                ..Default::default()
            }));
        }
        // Planned for the whole principal, as `plan` does: the actor names
        // the writer and the role TRON verified says whether owner-only
        // checks (F-025, F-026, asked only by ask) apply. MCP callers are
        // never the owner, so for them this is the agent path.
        let mut planned = self
            .reader
            .plan_as(
                &actor,
                who.role() == Role::Owner,
                presented.as_ref(),
                &expanded,
                comments.len(),
            )
            .map_err(|r| ApplyErr::Refused(name_link_from(back(name_attach_blob(r, &expanded)))))?;
        if let Some(m) = &paths {
            crate::undo::remap_planned(&mut planned, m, &[]);
        }
        planned.warnings.extend(waits_for_confirm(&added));
        self.judge_plan(who, &mut planned, &reasons, &plugin_ops)
            .map_err(ApplyErr::Refused)?;
        planned
            .warnings
            .extend(duplicate_comment_warnings(&comments, &comment_paths));
        let now = self.reader.now_ms();
        // every op already true: commit nothing (FT-597)
        if writes_nothing(&planned, comments.len(), plugin_ops.len(), 0) {
            im.bind(&actor.agent, key, &hash, NOTHING_RC);
            return Ok(Done::Applied(nothing_committed(
                &planned,
                comments.len(),
                now,
            )));
        }
        let mut blob = json!({"interim": 1, "op": "apply", "key": key, "hash": hash, "inline": true, "digest": planned.digest, "role": who.role().as_str(), "channel": who.channel().as_str()});
        crate::step_up::marks(&mut blob, who);
        if !planned.handles.is_empty() {
            blob["handles"] = json!(planned.handles);
        }
        if !plugin_ops.is_empty() {
            blob["plugin_ops"] = Value::Object(
                plugin_ops
                    .iter()
                    .map(|(i, o)| (i.to_string(), json!(o)))
                    .collect::<Map<_, _>>(),
            );
        }
        if !reasons.is_empty() {
            blob["reasons"] = Value::Object(
                reasons
                    .iter()
                    .map(|(i, r)| (i.to_string(), json!(r)))
                    .collect::<Map<_, _>>(),
            );
        }
        said::record(&mut blob, who, &comments, &relayed);
        let rules = self.plugins.rules();
        match self.writer.commit_with_comments(
            &actor,
            &self.stamp(who),
            presented.as_ref(),
            &planned,
            &comments,
            blob,
            |view, live, recs| {
                crate::rules::under_lock(
                    rules,
                    schema,
                    view,
                    live,
                    recs,
                    &reasons,
                    &plugin_ops,
                    who,
                    now,
                )
            },
        ) {
            Err(failure) => Err(ApplyErr::Failed {
                failure: comment_failure_at(failure, &comment_paths),
                ops: ops.clone(),
                presented,
            }),
            Ok(c) => {
                im.bind(&actor.agent, key, &hash, c.no);
                Ok(Done::Applied(ApplyOk {
                    committed: c,
                    ops: acting_ops(&planned) + comments.len(),
                    warnings: planned
                        .warnings
                        .iter()
                        .map(|w| w.to_json())
                        .chain(to_show(&relayed, &comment_paths))
                        .collect(),
                    would_assign: Vec::new(),
                }))
            }
        }
    }

    /// The comment form of [`Tron::apply_inline`]: every op a comment, one
    /// append-only batch under the key.
    fn inline_comments(
        &self,
        who: &Principal,
        list: &[Value],
        key: &str,
        hash_of: Option<&Value>,
    ) -> Result<Done<ApplyOk>, ApplyErr> {
        let mut problems = Vec::new();
        let mut out: Vec<(u64, String)> = Vec::new();
        let mut relayed = Vec::new();
        for (i, o) in list.iter().enumerate() {
            let path = format!("/ops/{i}");
            if matches!(
                o.get("op").and_then(Value::as_str),
                Some(said::RELAY_OP | said::ASK_OP)
            ) {
                match self.relay_op(who, o, &path) {
                    Ok(made) => {
                        for (c, r) in made {
                            relayed.push((out.len(), r));
                            out.push(c);
                        }
                    }
                    Err(p) => problems.extend(p),
                }
                continue;
            }
            match self.comment_op(o, &path) {
                Ok(c) => out.push(c),
                Err(p) => problems.push(p),
            }
        }
        if !problems.is_empty() {
            return Err(ApplyErr::Refused(Refused {
                problems,
                ..Default::default()
            }));
        }
        // a relay_answer's text does not hold all it was sent, so its key
        // stands for the ops themselves
        let ops = Value::Array(list.to_vec());
        let hash_of = hash_of.or_else(|| (!relayed.is_empty()).then_some(&ops));
        // each comment's place in the request
        let at: Vec<String> = list
            .iter()
            .enumerate()
            .flat_map(|(i, o)| {
                let n = match o.get("op").and_then(Value::as_str) {
                    Some(said::RELAY_OP) => o["answers"].as_array().map_or(1, Vec::len),
                    _ => 1,
                };
                std::iter::repeat_n(format!("/ops/{i}"), n)
            })
            .collect();
        match self.comment_many_h(who, &out, key, hash_of, &relayed) {
            Ok(Done::Applied(c)) => Ok(Done::Applied(ApplyOk {
                committed: c,
                ops: out.len(),
                warnings: duplicate_comment_warnings(&out, &at)
                    .iter()
                    .map(|w| w.to_json())
                    .chain(to_show(&relayed, &at))
                    .collect(),
                would_assign: Vec::new(),
            })),
            Ok(Done::Replay { rc, token }) => Ok(Done::Replay { rc, token }),
            Ok(Done::Reused { rc }) => Ok(Done::Reused { rc }),
            Err(failure) => Err(ApplyErr::Failed {
                failure,
                ops: Value::Array(list.to_vec()),
                presented: None,
            }),
        }
    }

    /// `confirm_said` and `dispute_said`, one or many (a day at one tap): the
    /// owner's taps, each kept as a receipt of its own that names the comment.
    /// Every op is checked before the first is written. Only the last receipt
    /// keeps the key, so a call cut short is done again whole.
    fn label_said(
        &self,
        who: &Principal,
        list: &[Value],
        key: &str,
    ) -> Result<Done<ApplyOk>, ApplyErr> {
        let refused = |problems: Vec<Problem>| {
            ApplyErr::Refused(Refused {
                problems,
                ..Default::default()
            })
        };
        let mut marks = Vec::new();
        let mut problems = Vec::new();
        self.reader.read(|v, _| {
            for (i, o) in list.iter().enumerate() {
                let path = format!("/ops/{i}");
                if !said::is_label_op(o) {
                    problems.push(Problem::new(
                        format!("{path}/op"),
                        "invalid_argument",
                        "confirm_said and dispute_said go with no other op",
                    ));
                    continue;
                }
                match said::label_op(who, v, o, &path) {
                    Ok(m) => marks.push(m),
                    Err(p) => problems.push(p),
                }
            }
        });
        // an agent is told first that this is not for it
        problems.sort_by_key(|p| p.code != "not_permitted");
        if !problems.is_empty() {
            return Err(refused(problems));
        }
        let actor = who.actor();
        let hash = crate::step_up::request_hash(json!({"op": "apply", "ops": list}), who);
        let mut im = self.im();
        if let Some(d) = gate(&im, im.check(&actor.agent, key, &hash)) {
            return Ok(d);
        }
        let mut last = None;
        for (i, (cm, label)) in marks.iter().enumerate() {
            let mut blob = json!({"interim": 1, "op": "apply",
                "role": who.role().as_str(), "channel": who.channel().as_str(),
                "label_of": {"to": format!("cm-{cm}"), "label": label}});
            if i + 1 == marks.len() {
                blob["key"] = json!(key);
                blob["hash"] = json!(hash);
            }
            crate::step_up::marks(&mut blob, who);
            let c = self
                .writer
                .journal_only(&actor, &self.stamp(who), blob)
                .map_err(|failure| ApplyErr::Failed {
                    failure,
                    ops: Value::Array(list.to_vec()),
                    presented: None,
                })?;
            last = Some(c);
        }
        let Some(c) = last else {
            return Err(refused(vec![Problem::new(
                "/ops",
                "invalid_argument",
                "no op to apply",
            )]));
        };
        im.bind(&actor.agent, key, &hash, c.no);
        Ok(Done::Applied(ApplyOk {
            committed: c,
            ops: marks.len(),
            warnings: Vec::new(),
            would_assign: Vec::new(),
        }))
    }

    /// One `relay_answer` or `ask_round` at `path`: the comments it is written
    /// as, and what the receipt keeps of each.
    fn relay_op(&self, who: &Principal, o: &Value, path: &str) -> Result<RelayRows, Vec<Problem>> {
        let ask = o.get("op").and_then(Value::as_str) == Some(said::ASK_OP);
        let list = if ask {
            vec![said::ask(who, o, path)?]
        } else {
            said::relay(who, o, path, |cm| {
                self.reader.read(|v, _| said::asked(v, cm))
            })?
        };
        let mut out = Vec::with_capacity(list.len());
        for r in list {
            let c = self.comment_op(&r.comment, path).map_err(|mut p| {
                // the comment's `id` is this op's `about`
                p.path = p.path.replace("/id", "/about");
                vec![p]
            })?;
            // every other ticket a round names must be there too
            if ask {
                for (i, id) in r.about.iter().enumerate().skip(1) {
                    let probe = json!({"op": "comment", "id": id, "body": "-"});
                    self.comment_op(&probe, path).map_err(|mut p| {
                        p.path = p.path.replace("/id", &format!("/about/{i}"));
                        vec![p]
                    })?;
                }
            }
            out.push((c, r));
        }
        Ok(out)
    }

    /// One `comment` op (`{op, id, body}`) at `path`: the item it names and
    /// its body, or the first thing wrong with it. The writer checks the
    /// item again under its lock.
    fn comment_op(&self, o: &Value, path: &str) -> Result<(u64, String), Problem> {
        let schema = &**self.plugins.schema();
        if let Some(k) = o.as_object().and_then(|m| {
            m.keys()
                .find(|k| !["op", "id", "body", reverses::KEY].contains(&k.as_str()))
        }) {
            return Err(Problem::new(
                format!("{path}/{k}"),
                "invalid_argument",
                format!("unknown property {k}; a comment is {{op, id, body}}"),
            ));
        }
        let id = o.get("id").and_then(Value::as_str).unwrap_or("");
        if id.starts_with('$') {
            return Err(Problem::new(
                format!("{path}/id"),
                "invalid_argument",
                "a comment goes on an item that exists; a handle made in this batch has no id yet",
            )
            .fix("set the new item's body instead, or comment after the apply"));
        }
        let id = flynnos_items::plan::parse_id(schema, id)
            .map_err(|m| Problem::new(format!("{path}/id"), "invalid_argument", m))?;
        // comments go on listed items (tickets), not on registry records
        // such as categories
        // a voided item says so, as get does, never "does not exist" (FT-1061)
        let voided = self.reader.read(|v, _| {
            v.items
                .get(&id)
                .filter(|i| i.voided)
                .map(|i| i.voided_text())
        });
        if let Some(text) = voided {
            return Err(Problem::new(
                format!("{path}/id"),
                "not_found",
                format!("{text}; it takes no comments"),
            )
            .fix("get it to see why it was voided; comment on a live item instead"));
        }
        let kind = self.reader.read(|v, _| {
            v.items
                .get(&id)
                .filter(|i| !i.voided)
                .map(|i| i.kind.clone())
        });
        let Some(k) = kind else {
            return Err(Problem::new(
                format!("{path}/id"),
                "not_found",
                format!("item {} does not exist", flynnos_items::ids::display(id)),
            ));
        };
        if !schema.listed(&k) {
            return Err(Problem::new(
                format!("{path}/id"),
                "invalid_argument",
                format!("a {k} is a registry record and takes no comments"),
            )
            .fix("comment on a ticket"));
        }
        match o.get("body").and_then(Value::as_str) {
            Some(b)
                if flynnos_items::store::has_visible(b)
                    && b.chars().count() <= MAX_INLINE_COMMENT_CHARS =>
            {
                Ok((id, b.to_owned()))
            }
            _ => Err(Problem::new(
                format!("{path}/body"),
                "invalid_argument",
                format!("body must be 1 to {MAX_INLINE_COMMENT_CHARS} characters"),
            )),
        }
    }

    /// [`Self::refuse_marks`] for the comments that ride in a batch, each
    /// problem at its comment's place in the request.
    fn refuse_comment_marks(
        &self,
        who: &Principal,
        comments: &[(u64, String)],
        at: &[String],
    ) -> Result<(), Failure> {
        if comments.is_empty() {
            return Ok(());
        }
        let ids: Vec<u64> = comments.iter().map(|(i, _)| *i).collect();
        self.refuse_marks(who, &ids).map_err(|mut f| {
            for p in &mut f.problems {
                if let Some(n) = p
                    .path
                    .strip_prefix("/ids/")
                    .and_then(|n| n.parse::<usize>().ok())
                    && let Some(a) = at.get(n)
                {
                    p.path = a.clone();
                }
            }
            f
        })
    }

    /// Judge a fresh plan with CLU over the live state: new violations of
    /// `Enforce` rules refuse it (all of them, each at its step); `Shadow`
    /// rules add warnings.
    fn judge_plan(
        &self,
        who: &Principal,
        planned: &mut Planned,
        reasons: &ByOp,
        plugin_ops: &ByOp,
    ) -> Result<(), Refused> {
        let tag_problems = self.reader.read(|v, now| {
            let mut out = crate::rules::portal_only_tag_problems(
                who,
                planned,
                v,
                flynnos_items::READ_ME_TAG,
                "it is Flynn's request to read a file",
            );
            out.extend(crate::rules::portal_only_tag_problems(
                who,
                planned,
                v,
                flynnos_items::HANDOFF_TAG,
                "it marks Flynn's own hand-off notes",
            ));
            out.extend(crate::rules::portal_only_kind_problems(
                who,
                planned,
                v,
                flynnos_items::MARK_KIND,
                "it is Flynn's own highlight or note on a page",
            ));
            out.extend(crate::rules::unvoid_problems(who, planned, v, now));
            out.extend(crate::rules::handoff_problems(who, planned, v, plugin_ops));
            out
        });
        if !tag_problems.is_empty() {
            return Err(Refused {
                problems: tag_problems,
                lead: Some("not_permitted"),
                ..Default::default()
            });
        }
        let rules = self.plugins.rules();
        let schema = &**self.plugins.schema();
        let steps = crate::rules::steps_of(planned, reasons);
        let j = self.reader.read(|v, now| {
            let r = flynnos_items::rec::resolve(schema, v, planned)?;
            crate::rules::judge(rules, schema, v, &r.recs, &steps, who, now)
        });
        let j = j.map_err(|m| Refused::one(Problem::new("", "internal_error", m)))?;
        let gate = clu::Gate::for_batch(who.role(), false);
        let problems = j.problems(gate);
        if !problems.is_empty() {
            let lead = problems[0].code;
            return Err(Refused {
                problems,
                lead: Some(lead),
                ..Default::default()
            });
        }
        planned.warnings.extend(j.warnings(gate));
        Ok(())
    }

    /// FT-1644: an op refused before planning (a comment or note on a
    /// `$handle`, a plugin op) must not hide what the planner finds in the
    /// others. `left` is what would have been planned, and where each of
    /// its ops sat in the request. A dry run: nothing is kept.
    fn with_planner_problems(
        &self,
        mut r: Refused,
        who: &Principal,
        presented: Option<&Presented>,
        (ops, paths): (Vec<Value>, Vec<String>),
    ) -> Refused {
        if ops.is_empty() {
            return r;
        }
        // a plugin op still under its own name was refused above: the
        // planner does not know it, and it may have written what a later
        // op without a version counts on
        let refused: Vec<bool> = ops
            .iter()
            .map(|o| {
                o.get("op")
                    .and_then(Value::as_str)
                    .is_some_and(|n| self.plugins.is_op(n))
            })
            .collect();
        let any_refused = refused.contains(&true);
        let op_no = |path: &str| {
            path.strip_prefix("/ops/")
                .and_then(|p| p.split('/').next())
                .and_then(|n| n.parse::<usize>().ok())
        };
        let Err(mut more) = self.reader.plan_as(
            &who.actor(),
            who.role() == Role::Owner,
            presented,
            &Value::Array(ops),
            0,
        ) else {
            return r;
        };
        more.problems.retain(|p| {
            !op_no(&p.path).is_some_and(|n| refused.get(n) == Some(&true))
                && !(any_refused && p.code == "version_required")
        });
        more.conflicts
            .retain(|c| !op_no(&c.path).is_some_and(|n| refused.get(n) == Some(&true)));
        let mut more = crate::undo::remap_refused(more, &paths);
        more.problems
            .retain(|p| !r.problems.iter().any(|q| q.path == p.path));
        r.problems.append(&mut more.problems);
        r.conflicts.append(&mut more.conflicts);
        // in op order (stable), and led by `conflict` only if all are
        r.problems
            .sort_by_key(|p| op_no(&p.path).unwrap_or(usize::MAX));
        if r.problems.iter().any(|p| p.code != "conflict") {
            r.lead = None;
        }
        r
    }

    /// Caps and plugin ops, op by op, before the planner sees the batch.
    /// Returns the batch with plugin ops replaced by their core ops and
    /// `reason`s taken off.
    /// A refusal of single ops also fills `left` with the ops that would
    /// have been planned and their request paths.
    fn expand(
        &self,
        who: &Principal,
        ops: &Value,
        left: &mut Option<(Vec<Value>, Vec<String>)>,
    ) -> Result<Expanded, Refused> {
        // a passkey step-up owner runs its few ops and nothing else (FT-466)
        if who.is_step_up() {
            let schema = &**self.plugins.schema();
            self.reader
                .read(|v, _| crate::step_up::check(schema, v, who, ops))?;
        }
        let mut reasons = BTreeMap::new();
        let mut plugin_ops = BTreeMap::new();
        let Some(list) = ops.as_array() else {
            // the planner says what is wrong with it
            return Ok(Expanded {
                ops: ops.clone(),
                reasons,
                plugin_ops,
                paths: None,
                undos: Vec::new(),
                comments: Vec::new(),
                comment_paths: Vec::new(),
                comment_each: false,
                added: Vec::new(),
                relayed: Vec::new(),
                made: BTreeSet::new(),
            });
        };
        let mut comments = Vec::new();
        let mut comment_paths = Vec::new();
        let mut relayed = Vec::new();
        let mut made = BTreeSet::new();
        let mut taken_out = false;
        let mut any_comment_each = false;
        let schema = &**self.plugins.schema();
        let mut problems = Vec::new();
        let mut conflicts = Vec::new();
        let mut out = Vec::with_capacity(list.len());
        // where each op of `out` sat in the request
        let mut paths: Vec<String> = Vec::with_capacity(list.len());
        let mut undos = Vec::new();
        let mut added = Vec::new();
        // the fields each item has had set or unset by earlier ops of this
        // batch: a plugin op builds its update from the state before the
        // batch, so one that sets such a field again would drop the earlier
        // write (two add_claim on one article, FT-939 review)
        let mut written: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (i, op) in list.iter().enumerate() {
            let path = format!("/ops/{i}");
            let mut op = op.clone();
            // FT-1245: a for_each template of a close, reopen or update takes
            // the reason (one for the whole for_each) and the note (one comment
            // per value), as the plain op does
            let mut template_note: Option<Value> = None;
            let o_has_reason = op.get("reason").is_some();
            let o_values = op.get("values").cloned().unwrap_or_default();
            if op.get("op").and_then(Value::as_str) == Some("for_each")
                && let Some(o) = op.as_object_mut()
                && let Some(t) = o.get_mut("template").and_then(Value::as_object_mut)
            {
                if t.get("op").and_then(Value::as_str) == Some("void")
                    && let Some(n) = t.remove("note")
                {
                    let tp = format!("{path}/template/note");
                    if t.contains_key("reason") || o_has_reason {
                        problems.push(note_and_reason(tp));
                    } else if n.as_str().is_some_and(has_placeholder) {
                        // the reason is one for the whole for_each, so a
                        // placeholder would be stored as written
                        problems.push(
                            Problem::new(
                                tp,
                                "invalid_argument",
                                "a void's note is one reason for the whole for_each, so it takes no {i} or {value}",
                            )
                            .fix("write words that fit every item, or send one void op per item"),
                        );
                    } else {
                        t.insert("reason".into(), n);
                    }
                }
                let reason = t.remove("reason");
                if reason.is_some() && o_has_reason {
                    problems.push(
                        Problem::new(
                            format!("{path}/template/reason"),
                            "invalid_argument",
                            "the for_each has a reason already, and a template reason would be dropped",
                        )
                        .fix("give the reason once: on the for_each, or in the template"),
                    );
                }
                // checked here, where the template still has its note
                if let Some(values) = o_values.as_array() {
                    let whole = Value::Object(t.clone());
                    for (k, key) in flynnos_items::plan::unused_value_keys(&whole, values) {
                        problems.push(Problem::new(
                            format!("{path}/values/{k}/{key}"),
                            "invalid_argument",
                            format!(
                                "the template never uses {{value.{key}}}; use it or drop the key"
                            ),
                        ));
                    }
                }
                if matches!(
                    t.get("op").and_then(Value::as_str),
                    Some("close" | "reopen" | "update")
                ) {
                    template_note = t.remove("note");
                }
                if let Some(r) = reason
                    && !o.contains_key("reason")
                {
                    o.insert("reason".into(), r);
                }
            }
            // FT-336: a close's words go in `note`; a void, which has no
            // comment of its own, takes `note` as its reason
            if let Some(o) = op.as_object_mut()
                && o.get("op").and_then(Value::as_str) == Some("void")
                && let Some(n) = o.remove("note")
            {
                if o.contains_key("reason") {
                    problems.push(note_and_reason(format!("{path}/note")));
                } else {
                    o.insert("reason".into(), n);
                }
            }
            if let Some(o) = op.as_object_mut()
                && let Some(r) = o.remove("reason")
            {
                match r.as_str().map(clean_reason) {
                    Some(t) if !t.trim().is_empty() && t.chars().count() <= MAX_REASON_CHARS => {
                        reasons.insert(i, t);
                    }
                    _ => problems.push(Problem::new(
                        format!("{path}/reason"),
                        "invalid_argument",
                        format!("reason must be 1 to {MAX_REASON_CHARS} characters and not blank"),
                    )),
                }
            }
            let name = op
                .get("op")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            if name == "mark_seen" {
                problems.push(
                    Problem::new(
                        format!("{path}/op"),
                        "not_supported",
                        "mark_seen is merge-safe and needs no plan: send it to apply as ops",
                    )
                    .fix("{\"ops\":[{\"op\":\"mark_seen\",\"ids\":[\"FT-3\"]}],\"idempotency_key\":\"k-...\"}"),
                );
                continue;
            }
            // FT-1731: a for_each of comments is expanded here like any
            // other, and its comments ride beside the other ops
            let comment_each = name == "for_each"
                && op
                    .get("template")
                    .and_then(|t| t.get("op"))
                    .and_then(Value::as_str)
                    == Some("comment");
            // the owner's own tap: never part of a plan, never an agent's
            if said::is_label_op(&op) {
                let p = self.reader.read(|v, _| said::label_op(who, v, &op, &path));
                problems.push(match p {
                    Err(p) if p.code == "not_permitted" => p,
                    _ => Problem::new(
                        format!("{path}/op"),
                        "not_supported",
                        format!("{name} needs no plan: send it to apply as ops"),
                    ),
                });
                continue;
            }
            let said_op = name == said::RELAY_OP || name == said::ASK_OP;
            if name == "comment" || said_op || comment_each {
                taken_out = true;
                any_comment_each |= comment_each;
                if reasons.remove(&i).is_some() {
                    problems.push(
                        Problem::new(
                            format!("{path}/reason"),
                            "invalid_argument",
                            "a comment takes no reason: its body says it",
                        )
                        .fix("drop reason, or put it in the body"),
                    );
                    continue;
                }
                let copies = if comment_each {
                    let so_far = out.len() + comments.len();
                    match flynnos_items::plan::expand_for_each(schema, &op, &path, so_far) {
                        Ok(c) => c
                            .into_iter()
                            .map(|(k, o)| (o, format!("{path}/values/{k}")))
                            .collect(),
                        Err(p) => {
                            problems.extend(p);
                            continue;
                        }
                    }
                } else {
                    vec![(op, path.clone())]
                };
                if said_op {
                    match self.relay_op(who, &copies[0].0, &path) {
                        Ok(list) => {
                            for (k, (c, r)) in list.into_iter().enumerate() {
                                if let Some(record) = &r.record {
                                    made.insert(out.len());
                                    out.push(record.clone());
                                    paths.push(format!("{path}/decision/{k}"));
                                }
                                relayed.push((comments.len(), r));
                                comments.push(c);
                                comment_paths.push(path.clone());
                            }
                        }
                        Err(p) => problems.extend(p),
                    }
                    continue;
                }
                for (o, at) in copies {
                    match self.comment_op(&o, &at) {
                        Ok(c) => {
                            comments.push(c);
                            comment_paths.push(at);
                        }
                        Err(p) => problems.push(p),
                    }
                }
                continue;
            }
            // a close, reopen or update may carry a note: a comment on its item in
            // the same batch (FT-561)
            if matches!(name.as_str(), "close" | "reopen" | "update")
                && let Some(note) = op.as_object_mut().and_then(|o| o.remove("note"))
            {
                match op.get("id").filter(|v| v.is_string()) {
                    None => problems.push(
                        Problem::new(
                            format!("{path}/note"),
                            "invalid_argument",
                            "note goes on a close or update of one item by id",
                        )
                        .fix("send one comment op per item beside the ops instead"),
                    ),
                    // FT-1073: a note on an item this plan creates is the
                    // note's problem, not the id's
                    Some(id) if id.as_str().is_some_and(|s| s.starts_with('$')) => problems.push(
                        Problem::new(
                            format!("{path}/note"),
                            "invalid_argument",
                            format!(
                                "note on {name} of {}: the item is made in this plan and has no id to comment on until the apply",
                                id.as_str().unwrap_or_default()
                            ),
                        )
                        .fix(format!(
                            "drop the note here and put its words in the create's body, or send the {name} with its note in a second plan after the apply"
                        )),
                    ),
                    Some(id) => {
                        let c = json!({"op": "comment", "id": id, "body": note});
                        match self.comment_op(&c, &path) {
                            Ok(c) => {
                                comments.push(c);
                                comment_paths.push(format!("{path}/note"));
                            }
                            Err(mut p) => {
                                if p.path.ends_with("/body") {
                                    p.path = format!("{path}/note");
                                    p.message = p.message.replacen("body", "note", 1);
                                }
                                problems.push(p);
                            }
                        }
                    }
                }
            }
            if let Some(note) = template_note {
                // {prev} (the handle of the copy before) has no meaning in a
                // comment: refuse it, never turn it into empty text
                if note.as_str().is_some_and(|n| {
                    n.match_indices("{prev}")
                        .any(|(i, _)| !n[..i].ends_with('{'))
                }) {
                    problems.push(
                        Problem::new(
                            format!("{path}/template/note"),
                            "invalid_argument",
                            "{prev} is not available in a note: a note is a comment, and the copy before has no handle there",
                        )
                        .fix("use {i} or {value} in the note, or write {{prev}} for the literal text"),
                    );
                    continue;
                }
                let tmpl_id = op
                    .get("template")
                    .and_then(|t| t.get("id"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let values = op
                    .get("values")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let np = format!("{path}/template/note");
                match tmpl_id {
                    None => problems.push(
                        Problem::new(
                            np,
                            "invalid_argument",
                            "note goes on a close or update of one item by id",
                        )
                        .fix("send one comment op per item beside the ops instead"),
                    ),
                    Some(tid) if tid.starts_with('$') => problems.push(Problem::new(
                        np,
                        "invalid_argument",
                        "note on a template of an item made in this plan: it has no id to comment on until the apply",
                    )),
                    Some(tid) => {
                        use flynnos_items::plan::{MAX_OPS, subst_template};
                        let (tid, note) = (Value::String(tid), note.clone());
                        for k in 0..values.len().min(MAX_OPS) {
                            // the planner names a value that is bad by itself
                            if subst_template(&Value::Null, &values, k).is_err() {
                                continue;
                            }
                            let filled = subst_template(&tid, &values, k)
                                .and_then(|id| Ok((id, subst_template(&note, &values, k)?)));
                            let (id, body) = match filled {
                                Ok(x) => x,
                                Err(m) => {
                                    problems.push(Problem::new(np.clone(), "invalid_argument", m));
                                    continue;
                                }
                            };
                            let c = json!({"op": "comment", "id": id, "body": body});
                            match self.comment_op(&c, &path) {
                                Ok(c) => {
                                    comments.push(c);
                                    comment_paths.push(np.clone());
                                }
                                Err(mut p) => {
                                    if p.path.ends_with("/body") {
                                        p.path = np.clone();
                                        p.message = p.message.replacen("body", "note", 1);
                                    }
                                    problems.push(p);
                                }
                            }
                        }
                    }
                }
            }
            if name == "undo" {
                // the receipt's inverse ops, read under the store's lock
                let x = self
                    .reader
                    .read(|v, now| crate::undo::expand(schema, v, now, who, &op, &path));
                match x {
                    Ok(x) if undos.iter().any(|u: &crate::undo::Expansion| u.rc == x.rc) => {
                        problems.push(Problem::new(
                            format!("{path}/receipt"),
                            "invalid_argument",
                            format!("rc-{} is undone earlier in this batch already", x.rc),
                        ));
                    }
                    Ok(x) => {
                        for (k, o) in x.ops.iter().enumerate() {
                            note_written(&mut written, o);
                            out.push(o.clone());
                            paths.push(format!("{path}/undo/{k}"));
                        }
                        undos.push(x);
                    }
                    Err(r) => {
                        problems.extend(r.problems);
                        conflicts.extend(r.conflicts);
                    }
                }
                continue;
            }
            paths.push(path.clone());
            if !self.plugins.is_op(&name) {
                // the core `answer` is the owner's (tickets spec §8.2: the
                // owner's words, verbatim); the role is TRON's, never the
                // request's
                if name == "answer" && who.role() != Role::Owner {
                    problems.push(
                        Problem::new(
                            format!("{path}/op"),
                            "not_permitted",
                            format!(
                                "op answer is for the owner; this caller is {} on {}",
                                who.role().as_str(),
                                who.channel().as_str()
                            ),
                        )
                        .fix("only the owner answers a question; comment on it instead"),
                    );
                }
                // an attach with no filename takes the name the blob was
                // uploaded under (FT-603)
                if name == "attach" {
                    self.default_filename(&mut op, who);
                } else if name == "link" {
                    self.default_link_filename(&mut op, who);
                }
                note_written(&mut written, &op);
                out.push(op);
                continue;
            }
            let reason = reasons.get(&i).map(String::as_str);
            match self.plugin_op(who, &name, &op, list, &out, &path, reason) {
                Ok(many) if many["op"] == crate::plugin::EXPAND => {
                    paths.pop();
                    plugin_ops.insert(i, name);
                    for x in many["ops"].as_array().into_iter().flatten() {
                        let at = format!("{path}{}", x[0].as_str().unwrap_or(""));
                        let mut sub = x[1].clone();
                        let sub_name = sub["op"].as_str().unwrap_or("").to_owned();
                        if self.plugins.is_op(&sub_name) {
                            match self.plugin_op(who, &sub_name, &sub, list, &out, &at, reason) {
                                Ok(core) => sub = core,
                                Err(ps) => problems.extend(ps),
                            }
                        } else if sub_name == "attach" {
                            self.default_filename(&mut sub, who);
                        } else if sub_name == "link" {
                            self.default_link_filename(&mut sub, who);
                        }
                        note_written(&mut written, &sub);
                        paths.push(at);
                        out.push(sub);
                    }
                    added.push(path);
                }
                Ok(core) => {
                    if let Some((id, fields)) = update_fields(&core)
                        && let Some(f) = fields
                            .iter()
                            .find(|f| written.get(&id).is_some_and(|w| w.contains(*f)))
                        // FT-959, FT-1584: add_meter builds on the meters
                        // earlier ops left, as updates of a `$handle` item do
                        && !(f == "meter_defs" && (id.starts_with('$') || name == "add_meter"))
                    {
                        problems.push(
                            Problem::new(
                                path.clone(),
                                "illegal_state",
                                format!(
                                    "op {name} rewrites {f} of {id}, which an earlier op of this call already changed; the earlier change would be lost"
                                ),
                            )
                            .fix(format!("send {name} for {id} in its own call, after this one")),
                        );
                    }
                    note_written(&mut written, &core);
                    plugin_ops.insert(i, name);
                    out.push(core);
                }
                Err(ps) => {
                    problems.extend(ps);
                    out.push(op);
                }
            }
        }
        if problems.is_empty() {
            Ok(Expanded {
                ops: Value::Array(out),
                reasons,
                plugin_ops,
                paths: (!undos.is_empty() || taken_out || !added.is_empty()).then_some(paths),
                added,
                undos,
                comments,
                comment_paths,
                comment_each: any_comment_each,
                relayed,
                made,
            })
        } else {
            let lead = (!conflicts.is_empty() && problems.iter().all(|p| p.code == "conflict"))
                .then_some("conflict");
            *left = Some((out, paths));
            Err(Refused {
                problems,
                conflicts,
                lead,
            })
        }
    }

    /// Fill an `attach` op's missing `filename` with the name its blob was
    /// uploaded under (the upload batch's engine record keeps it);
    /// left as it is when the op names one or no upload named the blob.
    fn default_filename(&self, op: &mut Value, who: &Principal) {
        if op.get("filename").is_some_and(|f| !f.is_null()) {
            return;
        }
        let Some(blob) = op.get("blob").and_then(Value::as_str).map(str::to_owned) else {
            return;
        };
        if let (Some(n), Some(o)) = (self.upload_name(&blob, who), op.as_object_mut()) {
            o.insert("filename".into(), json!(n));
        }
    }

    /// The name the blob was uploaded under (FT-783): the first name this
    /// caller uploaded it under (a later upload of the same bytes does not
    /// rename it; name the attach to choose another). A caller that never
    /// uploaded the blob gets no default: another caller's name is not
    /// theirs, so the attach names the file itself.
    fn upload_name(&self, blob: &str, who: &Principal) -> Option<String> {
        let me = who.actor().agent;
        self.reader.read(|v, _| {
            let name_in = |j: &flynnos_items::model::JournalRec| {
                j.blob
                    .get("names")
                    .as_ref()
                    .and_then(|m| m.get(blob))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            };
            v.journal
                .values()
                .filter(|j| j.meta.agent == me)
                .find_map(name_in)
        })
    }

    /// A `link` of type attachment to a blob, with no filename in its meta,
    /// takes the upload name the way `attach` does (FT-1064).
    fn default_link_filename(&self, op: &mut Value, who: &Principal) {
        if op.get("type").and_then(Value::as_str) != Some("attachment") {
            return;
        }
        let Some(blob) = op
            .get("to")
            .and_then(Value::as_str)
            .filter(|t| t.starts_with("blob:"))
            .map(str::to_owned)
        else {
            return;
        };
        if op
            .get("meta")
            .and_then(|m| m.get("filename"))
            .is_some_and(|f| !f.is_null())
        {
            return;
        }
        let (Some(n), Some(o)) = (self.upload_name(&blob, who), op.as_object_mut()) else {
            return;
        };
        let meta = o.entry("meta").or_insert_with(|| json!({}));
        if let Some(m) = meta.as_object_mut() {
            m.insert("filename".into(), json!(n));
        }
    }

    /// Whether `op` is a plugin op registered only for append-only kinds
    /// (`record_meter`, `locate`): it stands for a create that cannot
    /// conflict, so it may go to `apply` without a plan.
    fn append_only_op(&self, op: &str) -> bool {
        let schema = &**self.plugins.schema();
        let mut specs = self.plugins.ops().iter().filter(|o| o.op == op).peekable();
        specs.peek().is_some() && specs.all(|o| o.kinds.iter().all(|k| schema.append_only(k)))
    }

    /// One plugin op: the kind it is about, the caps, then its handler.
    #[allow(clippy::too_many_arguments)]
    fn plugin_op(
        &self,
        who: &Principal,
        name: &str,
        op: &Value,
        all: &[Value],
        done: &[Value],
        path: &str,
        reason: Option<&str>,
    ) -> Result<Value, Vec<Problem>> {
        let schema = &**self.plugins.schema();
        for k in ["targets", "where"] {
            if op.get(k).is_some() {
                return Err(vec![Problem::new(
                    format!("{path}/{k}"),
                    "not_supported",
                    format!("op {name} takes one item; send one op per item"),
                )]);
            }
        }
        // FT-1019: an op that is only about assets may name its item `asset`,
        // as record_meter and locate do
        let alias = if op.get("id").is_none()
            && self
                .plugins
                .ops()
                .iter()
                .any(|o| o.op == name && o.kinds == ["asset"])
        {
            op.get("asset").and_then(Value::as_str)
        } else {
            None
        };
        let kind: Option<String> = match (
            op.get("id").and_then(Value::as_str).or(alias),
            op.get("kind"),
        ) {
            // FT-1019: an append-only op (record_meter, locate) makes a new
            // item; an `id` on it names the asset it is about, not its kind
            (Some(_), _) if op.get("id").is_some() && self.append_only_op(name) => self
                .plugins
                .ops()
                .iter()
                .find(|o| o.op == name)
                .and_then(|o| o.kinds.first())
                .map(|k| (*k).to_owned()),
            // the handle of an asset `add_asset` named itself is only on the
            // create it spelled out, so the ops planned so far count too
            (Some(id), _) if id.starts_with('$') => all
                .iter()
                .chain(done)
                .find(|o| o.get("as").and_then(Value::as_str) == Some(id))
                .and_then(|o| {
                    // an expanding op (add_asset) names no kind: the first
                    // one it is registered for is what it makes
                    o.get("kind").and_then(Value::as_str).or_else(|| {
                        let n = o.get("op")?.as_str()?;
                        let spec = self.plugins.ops().iter().find(|s| s.op == n)?;
                        spec.kinds.first().copied()
                    })
                })
                .map(str::to_owned),
            (Some(id), _) => {
                let n = flynnos_items::plan::parse_id(schema, id)
                    .map_err(|m| vec![Problem::new(format!("{path}/id"), "invalid_argument", m)])?;
                // FT-1061: a voided item is named voided, never "does not exist"
                self.reader
                    .read(|v, _| match v.items.get(&n) {
                        Some(i) if i.voided => Err(i.voided_text()),
                        Some(i) => Ok(i.kind.clone()),
                        None => Err(format!("{id} does not exist")),
                    })
                    .map_err(|m| vec![Problem::new(format!("{path}/id"), "not_found", m)])
                    .map(Some)?
            }
            (None, Some(k)) => k.as_str().map(str::to_owned),
            // an op about no one item (a registry op such as add_category):
            // the first kind its plugin registered it for stands in
            (None, None) => self
                .plugins
                .ops()
                .iter()
                .find(|o| o.op == name)
                .and_then(|o| o.kinds.first())
                .map(|k| (*k).to_owned()),
        };
        let Some(kind) = kind else {
            return Err(vec![Problem::new(
                path.to_owned(),
                "invalid_argument",
                format!("op {name} needs id (an item) or kind"),
            )]);
        };
        let Some(spec) = self.plugins.spec(name, &kind) else {
            let kinds: Vec<&str> = self
                .plugins
                .ops()
                .iter()
                .filter(|o| o.op == name)
                .flat_map(|o| o.kinds.iter().copied())
                .collect();
            return Err(vec![
                Problem::new(
                    format!("{path}/op"),
                    "not_supported",
                    format!("op {name} does not apply to kind {kind}"),
                )
                .fix(format!("op {name} applies to: {}", kinds.join(", "))),
            ]);
        };
        if !spec.roles.contains(&who.role().gate()) {
            return Err(vec![
                Problem::new(
                    format!("{path}/op"),
                    "not_permitted",
                    format!(
                        "op {name} is for {}; this caller is {} on {}",
                        spec.roles
                            .iter()
                            .map(|r| r.as_str())
                            .collect::<Vec<_>>()
                            .join(", "),
                        who.role().as_str(),
                        who.channel().as_str()
                    ),
                )
                .fix("ask the owner (op ask)"),
            ]);
        }
        let core = self.reader.read(|v, now| {
            let ctx = crate::plugin::OpCtx {
                view: v,
                schema,
                who,
                path,
                kind: &kind,
                reason,
                now,
                done,
            };
            (spec.handler)(&ctx, op)
        })?;
        match core.get("op").and_then(Value::as_str) {
            Some(c) if c == crate::plugin::EXPAND || crate::plugin::CORE_OPS.contains(&c) => {
                Ok(core)
            }
            _ => Err(vec![Problem::new(
                path.to_owned(),
                "internal_error",
                format!("the handler of op {name} did not return a core op"),
            )]),
        }
    }
}

/// The item and the fields an `update` op sets or unsets.
fn update_fields(op: &Value) -> Option<(String, Vec<String>)> {
    if op.get("op").and_then(Value::as_str) != Some("update") {
        return None;
    }
    let id = op.get("id").and_then(Value::as_str)?.to_ascii_uppercase();
    let mut f: Vec<String> = op
        .get("set")
        .and_then(Value::as_object)
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    f.extend(
        op.get("unset")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned),
    );
    if op.get("append_body").is_some() {
        f.push("body".to_owned());
    }
    Some((id, f))
}

fn note_written(w: &mut BTreeMap<String, BTreeSet<String>>, op: &Value) {
    if let Some((id, f)) = update_fields(op) {
        w.entry(id).or_default().extend(f);
    }
}

/// A reason without control or format characters (C0/C1 controls including
/// ESC, so no terminal escapes; bidi overrides and isolates; zero-width and
/// other invisible format characters).
pub(crate) fn clean_reason(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() && !is_format(*c))
        .collect()
}

/// Unicode general category Cf.
fn is_format(c: char) -> bool {
    matches!(c as u32,
        0x00AD
        | 0x0600..=0x0605
        | 0x061C
        | 0x06DD
        | 0x070F
        | 0x0890..=0x0891
        | 0x08E2
        | 0x180E
        | 0x200B..=0x200F
        | 0x202A..=0x202E
        | 0x2060..=0x2064
        | 0x2066..=0x206F
        | 0xFEFF
        | 0xFFF9..=0xFFFB
        | 0x110BD
        | 0x110CD
        | 0x13430..=0x1343F
        | 0x1BCA0..=0x1BCA3
        | 0x1D173..=0x1D17A
        | 0xE0001
        | 0xE0020..=0xE007F)
}

/// A failure of a batch with comments: the writer locates a comment problem
/// at `/comments/<i>/...`; point it at that comment's place in the request.
fn comment_failure_at(mut f: Failure, at: &[String]) -> Failure {
    for p in &mut f.problems {
        let Some(rest) = p.path.strip_prefix("/comments/") else {
            continue;
        };
        let (n, tail) = rest.split_once('/').unwrap_or((rest, ""));
        if let Some(a) = n.parse::<usize>().ok().and_then(|n| at.get(n)) {
            p.path = if a.ends_with("/note") || tail.is_empty() {
                a.clone()
            } else {
                format!("{a}/{tail}")
            };
        }
    }
    f
}

/// One preview row per comment that rides in the plan.
/// FT-779: a comment on an item the same plan voids would sit on a hidden
/// item; it is refused where it sits, naming the op that voids it.
fn voided_comments(p: &Planned, comments: &[(u64, String)], at: &[String]) -> Result<(), Refused> {
    let mut problems = Vec::new();
    for ((id, _), a) in comments.iter().zip(at) {
        let Some(k) = p
            .effects
            .iter()
            .position(|e| matches!(e, flynnos_items::plan::Effect::Void { id: v } if v == id))
        else {
            continue;
        };
        let by = p
            .effect_op
            .get(k)
            .and_then(|o| p.ops.get(*o))
            .map_or_else(|| "this plan".to_owned(), |o| o.src.clone());
        let name = flynnos_items::ids::display(*id);
        problems.push(
            Problem::new(
                a.clone(),
                "illegal_state",
                format!("{name} is voided by {by} in this plan; a comment on it would sit on a hidden item"),
            )
            .fix(format!(
                "drop the comment; to record why {name} goes, give the void op a reason (\"reason\":\"...\")"
            )),
        );
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(Refused {
            problems,
            lead: Some("illegal_state"),
            ..Default::default()
        })
    }
}

/// The planner checks an `attach` as the link it makes; a refusal of its
/// far end names `blob`, the field the caller sent.
fn name_attach_blob(mut r: Refused, ops: &Value) -> Refused {
    for p in &mut r.problems {
        let attach = p
            .path
            .strip_prefix("/ops/")
            .and_then(|x| x.strip_suffix("/to"))
            .and_then(|n| n.parse::<usize>().ok())
            .and_then(|n| ops.get(n))
            .is_some_and(|o| o["op"] == "attach");
        if attach {
            p.path = format!("{}blob", p.path.trim_end_matches("to"));
        }
    }
    r
}

/// A link of `add_asset` names its source `from`, but the planner refuses a
/// missing or closed source as `id`; only `add_asset` has `links/` paths.
fn name_link_from(mut r: Refused) -> Refused {
    for p in &mut r.problems {
        if p.path.contains("/links/") && p.path.ends_with("/id") {
            p.path = format!("{}from", p.path.trim_end_matches("id"));
        }
    }
    r
}

/// An agent's plain `create` of an asset is told, once a plan, of the one
/// call that does it (FT-2012).
fn use_add_asset(ops: &Value) -> Option<flynnos_items::schema::Warning> {
    let at = ops
        .as_array()?
        .iter()
        .position(|o| o["op"] == "create" && o["kind"] == "asset")?;
    Some(flynnos_items::schema::Warning::new(
        format!("/ops/{at}"),
        "use_add_asset",
        "next time use op add_asset: one apply call, no plan, with photos and links (get @gem/add_asset)",
    ))
}

/// The plan's note on each asset `add_asset` adds: it is not confirmed yet.
fn waits_for_confirm(added: &[String]) -> Vec<flynnos_items::schema::Warning> {
    added
        .iter()
        .map(|path| {
            flynnos_items::schema::Warning::new(
                path.clone(),
                "waits_for_confirm",
                "added as unreviewed until Flynn (Face ID or Touch ID) or another agent under AS-002 confirms it; apply gives its id and page link",
            )
        })
        .collect()
}

/// The same words twice on one item in one batch are both written; say so
/// (FT-995), naming the repeat and the one it repeats.
fn duplicate_comment_warnings(
    comments: &[(u64, String)],
    at: &[String],
) -> Vec<flynnos_items::schema::Warning> {
    let mut out = Vec::new();
    for (k, (item, body)) in comments.iter().enumerate() {
        if let Some(first) = comments[..k]
            .iter()
            .position(|(i2, b2)| i2 == item && b2 == body)
        {
            let name = |n: usize| at.get(n).cloned().unwrap_or_else(|| format!("/ops/{n}"));
            out.push(flynnos_items::schema::Warning::new(
                name(k),
                "duplicate_comment",
                format!(
                    "the comment at {} repeats the one at {} on {}: both are written",
                    name(k),
                    name(first),
                    flynnos_items::ids::display(*item)
                ),
            ));
        }
    }
    out
}

fn comment_preview(p: &mut Planned, comments: &[(u64, String)], at: &[String]) {
    p.warnings.extend(duplicate_comment_warnings(comments, at));
    if !comments.is_empty() {
        *p.counts.entry("comment").or_default() += comments.len();
    }
    for ((id, body), a) in comments.iter().zip(at) {
        p.preview.push(json!({
            "at": a,
            "op": "comment",
            "id": flynnos_items::ids::display(*id),
            "body_chars": body.chars().count(),
        }));
    }
}

/// A void sent both `note` and `reason`: one field under two names (FT-336).
fn note_and_reason(path: String) -> Problem {
    Problem::new(
        path,
        "invalid_argument",
        "note and reason name the same thing on a void; send one",
    )
}

/// `{i}`, `{value}`, `{value.key}` or `{prev}` not written as `{{..}}`.
fn has_placeholder(text: &str) -> bool {
    ["{i}", "{value}", "{value.", "{prev}"].iter().any(|p| {
        text.match_indices(p)
            .any(|(i, _)| !text[..i].ends_with('{'))
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn reasons_lose_controls_bidi_and_invisible_characters() {
        let r = super::clean_reason("ok\u{1b}[31m red\u{202E}evil\u{200B}\u{0007}\nend");
        assert_eq!(r, "ok[31m redevilend");
    }
}
