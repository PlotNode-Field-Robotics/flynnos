//! TRON's settings namespace, and its first setting: the per-user seen
//! marker (tickets spec §11.4, F-021 #1, #114).
//!
//! **Where it is stored.** A setting is a TRON-written, journal-only DISC
//! batch: no item record, only the engine record
//! `{"settings":1,"ns":"seen","user":"<agent>","marks":[["FT-3",5],...]}`
//! and the seal. So:
//! - it is still single-writer: only TRON appends it, under the store's one
//!   lock, like every other write;
//! - it is not in any ticket: writing it never bumps an item's version,
//!   never appears in an item's `history`, and never conflicts with anything;
//! - it survives a restart: TRON folds the namespace from the ledger when it
//!   opens ([`Settings::rebuild`]).
//!
//! The marks of one user merge by maximum: a mark only ever moves a
//! marker forward, so two clients (or a stale one) marking in any order end
//! at the same marker. That is what makes `mark_seen` merge-safe; it takes no
//! version and no idempotency key, and a mark that moves nothing writes
//! nothing.
//!
//! **The Portal's "caught up" mark** (`ns:"portal_seen"`, Portal stage 3) is
//! the same kind of setting: `{"settings":1,"ns":"portal_seen","user":"flynn",
//! "head":N,"at_ms":T,"why":"..."}`. `head` is a ledger position (last seq
//! plus one, 0 for an empty ledger), it merges by maximum per user, and it is
//! rebuilt from the ledger on open, so a restored ledger brings back the mark
//! it had and no side file can point into a history that is gone.
//!
//! Saved views (`VW-n`, spec §8.5) are meant to live in the same namespace
//! (`ns:"views"`) when they are built.

use crate::Tron;
use crate::principal::Principal;
use flynnos_items::ids::display;
use flynnos_items::model::WaitMark;
use flynnos_items::model::{JournalRec, View};
use flynnos_items::store::{Failure, ItemReader};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// The namespace of the seen markers.
pub const SEEN_NS: &str = "seen";

/// The namespace of the Portal's "caught up" marks.
pub const PORTAL_SEEN_NS: &str = "portal_seen";

/// The most items one `mark_seen` call may name.
pub const MAX_SEEN_MARKS: usize = 1000;

/// The most marks one batch may carry when every item is marked at once
/// (`mark_all_seen`, an inline `all:true`): one journal record, so the
/// batch is all or nothing.
pub const MAX_SEEN_BATCH: usize = 100_000;

/// The settings TRON keeps, folded from the ledger.
#[derive(Default)]
pub(crate) struct Settings {
    /// user (agent name) -> item -> the last version that user saw
    seen: BTreeMap<String, BTreeMap<u64, u32>>,
    /// user -> item -> the newest comment number that user saw
    talk: BTreeMap<String, BTreeMap<u64, u64>>,
    /// user -> item -> the newest claim released to Flynn that user saw
    asks: BTreeMap<String, BTreeMap<u64, u64>>,
    /// user -> (ledger position, when it was marked) of the Portal's mark
    portal_seen: BTreeMap<String, (u64, i64)>,
}

impl Settings {
    pub(crate) fn rebuild<S: disc::Store>(store: &ItemReader<S>) -> Self
    where
        S::Error: std::fmt::Debug,
    {
        let mut s = Settings::default();
        let schema = store.schema().clone();
        store.read(|v, _| {
            for j in v.journal.values() {
                s.absorb(&*schema, j);
            }
        });
        s
    }

    fn absorb(&mut self, schema: &dyn flynnos_items::Schema, j: &JournalRec) {
        if j.blob.u64("settings") != Some(1) {
            return;
        }
        let b = &j.blob.parse();
        let Some(user) = b.get("user").and_then(Value::as_str) else {
            return;
        };
        if b.get("ns").and_then(Value::as_str) == Some(PORTAL_SEEN_NS) {
            if let (Some(head), Some(at)) = (
                b.get("head").and_then(Value::as_u64),
                b.get("at_ms").and_then(Value::as_i64),
            ) {
                self.merge_portal(user, head, at);
            }
            return;
        }
        if b.get("ns").and_then(Value::as_str) != Some(SEEN_NS) {
            return;
        }
        let mut marks = Vec::new();
        for m in b
            .get("marks")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let (Some(id), Some(ver)) = (
                m.get(0)
                    .and_then(Value::as_str)
                    .and_then(|s| flynnos_items::plan::parse_id(schema, s).ok()),
                m.get(1)
                    .and_then(Value::as_u64)
                    .and_then(|n| u32::try_from(n).ok()),
            ) else {
                continue;
            };
            marks.push((id, ver));
            if let Some(no) = m.get(2).and_then(Value::as_u64) {
                self.merge_talk(user, id, no);
            }
            if let Some(no) = m.get(3).and_then(Value::as_u64) {
                self.merge_ask(user, id, no);
            }
        }
        self.merge(user, &marks);
    }

    /// Forward only: the larger position wins (the earlier mark on a tie).
    fn merge_portal(&mut self, user: &str, head: u64, at_ms: i64) {
        let e = self
            .portal_seen
            .entry(user.to_owned())
            .or_insert((head, at_ms));
        if head > e.0 {
            *e = (head, at_ms);
        }
    }

    fn merge_ask(&mut self, user: &str, id: u64, no: u64) {
        let m = self.asks.entry(user.to_owned()).or_default();
        let e = m.entry(id).or_insert(0);
        *e = WaitMark::from(*e).max(no.into()).number();
    }

    fn merge_talk(&mut self, user: &str, id: u64, no: u64) {
        let m = self.talk.entry(user.to_owned()).or_default();
        let e = m.entry(id).or_insert(0);
        *e = (*e).max(no);
    }

    fn merge(&mut self, user: &str, marks: &[(u64, u32)]) {
        let m = self.seen.entry(user.to_owned()).or_default();
        for (id, ver) in marks {
            let e = m.entry(*id).or_insert(0);
            *e = (*e).max(*ver);
        }
    }
}

/// What one `mark_seen` did.
#[derive(Clone, Debug, PartialEq)]
pub struct SeenOut {
    /// item -> the user's marker after the call (moved or not)
    pub marks: BTreeMap<u64, u32>,
    /// how many markers moved forward
    pub moved: usize,
    /// the write's journal number, `None` when nothing moved (nothing written)
    pub receipt: Option<u64>,
}

/// One change after a user's marker (one history entry of the item).
#[derive(Clone, Debug, PartialEq)]
pub struct SeenChange {
    /// the item version this change made
    pub version: u32,
    /// its write (`rc-N`)
    pub rc: u64,
    pub agent: String,
    pub session: String,
    /// the role TRON stamped on the write, when it did
    pub role: Option<String>,
    pub t: i64,
    /// the op (`update`, `close`, ...)
    pub op: &'static str,
    /// what it changed (history pointers such as `/fields/status`)
    pub fields: Vec<String>,
    /// the reasons the write's ops gave (F-015 #5)
    pub reasons: Vec<String>,
    /// written by the same user the marker is for
    pub mine: bool,
}

/// One item as one user last saw it.
#[derive(Clone, Debug, PartialEq)]
pub struct SeenRow {
    pub id: u64,
    /// its version now
    pub version: u32,
    /// the user's marker, `None` if the user never marked it
    pub seen: Option<u32>,
    /// someone else changed it after the marker, or it was never marked
    pub unseen: bool,
    /// the changes after the marker, oldest first (empty with no marker)
    pub changes: Vec<SeenChange>,
}

impl SeenRow {
    /// The fields changed since the marker (union, sorted).
    pub fn fields(&self) -> Vec<String> {
        let mut f: Vec<String> = self
            .changes
            .iter()
            .flat_map(|c| c.fields.iter().cloned())
            .collect();
        f.sort();
        f.dedup();
        f
    }
}

fn seen_row(view: &View, user: &str, id: u64, seen: Option<u32>) -> Option<SeenRow> {
    let it = view.items.get(&id)?;
    let mut changes = Vec::new();
    if let Some(m) = seen {
        for h in it.history.iter().filter(|h| h.version > m) {
            let j = view.journal.get(&h.meta.rc);
            let mut reasons: Vec<String> = j
                .map(|j| flynnos_items::store::reasons_of(&j.blob.parse(), id))
                .unwrap_or_default();
            reasons.sort();
            reasons.dedup();
            changes.push(SeenChange {
                version: h.version,
                rc: h.meta.rc,
                agent: h.meta.agent.clone(),
                session: h.meta.session.clone(),
                role: j
                    .and_then(|j| j.blob.str("role"))
                    .map(std::borrow::Cow::into_owned),
                t: h.meta.t,
                op: h.ev.name(),
                fields: h.ev.changed(),
                reasons,
                mine: h.meta.agent == user,
            });
        }
    }
    let unseen = match seen {
        None => true,
        Some(_) => changes.iter().any(|c| !c.mine),
    };
    Some(SeenRow {
        id,
        version: it.version,
        seen,
        unseen,
        changes,
    })
}

/// What the caller was shown of an item, when it says: a mark covers no more
/// than that. `comments`: the newest comment number; `claims`: the item's
/// [`wait_no`](flynnos_items::model::View::wait_no).
#[derive(Default)]
pub(crate) struct Shown {
    pub(crate) comments: BTreeMap<u64, u64>,
    pub(crate) claims: BTreeMap<u64, u64>,
}

impl<S: disc::Store> Tron<S>
where
    S::Error: std::fmt::Debug,
{
    fn settings(&self) -> std::sync::MutexGuard<'_, Settings> {
        self.settings.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Mark items seen by `who` (per user: the principal's agent name). Each
    /// mark is `(item, version)`; `None` marks the item's current version. A
    /// marker only moves forward (merge by maximum); marks that move nothing
    /// write nothing. One journal-only batch, never an item record.
    pub fn mark_seen(
        &self,
        who: &Principal,
        marks: &[(u64, Option<u32>)],
    ) -> Result<SeenOut, Failure> {
        let shown = Shown::default();
        self.mark_seen_with(who, marks, &shown, MAX_SEEN_MARKS, serde_json::Map::new())
    }

    /// [`Tron::mark_seen`] with more members for the batch's engine record
    /// (the inline apply's key and request hash).
    pub(crate) fn mark_seen_with(
        &self,
        who: &Principal,
        marks: &[(u64, Option<u32>)],
        shown: &Shown,
        cap: usize,
        extra: serde_json::Map<String, Value>,
    ) -> Result<SeenOut, Failure> {
        if marks.is_empty() || marks.len() > cap {
            return Err(Failure {
                code: if marks.is_empty() {
                    "invalid_argument"
                } else {
                    "too_many"
                },
                message: format!("mark 1 to {cap} items at a time"),
                ..Default::default()
            });
        }
        let user = who.agent().to_owned();
        // one mark_seen at a time, so the index and the ledger agree
        let mut st = self.settings();
        let mut problems = Vec::new();
        // per item, the newest comment the mark covers: the one the caller was
        // shown, else the newest there is now
        let mut talk: BTreeMap<u64, u64> = BTreeMap::new();
        // and the newest release to Flynn it covers, the same way
        let mut asks: BTreeMap<u64, u64> = BTreeMap::new();
        let wanted: Vec<(u64, u32)> = self.reader.read(|v, _| {
            for (id, _) in marks {
                let newest = v
                    .comments
                    .get(id)
                    .and_then(|c| c.last())
                    .map_or(0, |c| c.no);
                let no = shown.comments.get(id).map_or(newest, |n| (*n).min(newest));
                if no > 0 {
                    talk.insert(*id, no);
                }
                let newest = v.wait_no(*id);
                let no = shown
                    .claims
                    .get(id)
                    .map_or(newest, |n| WaitMark::from(*n).min(newest.into()).number());
                if no > 0 {
                    asks.insert(*id, no);
                }
            }
            let mut out = Vec::new();
            for (i, (id, ver)) in marks.iter().enumerate() {
                let at = format!("/marks/{i}");
                match v.items.get(id).filter(|it| !it.voided) {
                    None => problems.push(flynnos_items::schema::Problem::new(
                        at,
                        "not_found",
                        format!("{} does not exist", display(*id)),
                    )),
                    Some(it) => match ver {
                        Some(n) if *n == 0 || *n > it.version => {
                            problems.push(flynnos_items::schema::Problem::new(
                                at,
                                "invalid_argument",
                                format!(
                                    "{} is at v:{}; v:{n} cannot have been seen",
                                    display(*id),
                                    it.version
                                ),
                            ))
                        }
                        Some(n) => out.push((*id, *n)),
                        None => out.push((*id, it.version)),
                    },
                }
            }
            out
        });
        if !problems.is_empty() {
            return Err(Failure {
                code: problems[0].code,
                message: format!("{} problem(s); nothing was marked", problems.len()),
                problems,
                ..Default::default()
            });
        }
        let have = st.seen.get(&user);
        let heard = st.talk.get(&user);
        let waited = st.asks.get(&user);
        let mut moving: BTreeMap<u64, u32> = BTreeMap::new();
        for (id, ver) in &wanted {
            let cur = have.and_then(|m| m.get(id)).copied().unwrap_or(0);
            let new_talk = talk.get(id) > heard.and_then(|m| m.get(id));
            let had = waited.and_then(|m| m.get(id)).copied().unwrap_or(0);
            let new_ask = asks
                .get(id)
                .is_some_and(|no| !WaitMark::from(had).covers((*no).into()));
            if *ver > cur || new_talk || new_ask {
                let e = moving.entry(*id).or_insert(0);
                *e = (*e).max(*ver);
            }
        }
        let mut receipt = None;
        if !moving.is_empty() {
            let mut blob = json!({
                "settings": 1,
                "ns": SEEN_NS,
                "user": user,
                "marks": moving
                    .iter()
                    .map(|(id, v)| match (talk.get(id), asks.get(id)) {
                        (talk, Some(ask)) => json!([display(*id), v, talk, ask]),
                        (Some(no), None) => json!([display(*id), v, no]),
                        (None, None) => json!([display(*id), v]),
                    })
                    .collect::<Vec<_>>(),
            });
            if let Some(b) = blob.as_object_mut() {
                b.extend(extra);
            }
            let c = self
                .writer
                .journal_only(&who.actor(), &self.stamp(who), blob)?;
            receipt = Some(c.no);
            let list: Vec<(u64, u32)> = moving.iter().map(|(a, b)| (*a, *b)).collect();
            for (id, _) in &list {
                if let Some(no) = talk.get(id) {
                    st.merge_talk(&user, *id, *no);
                }
                if let Some(no) = asks.get(id) {
                    st.merge_ask(&user, *id, *no);
                }
            }
            st.merge(&user, &list);
        }
        let now = st.seen.get(&user);
        Ok(SeenOut {
            marks: wanted
                .iter()
                .map(|(id, _)| (*id, now.and_then(|m| m.get(id)).copied().unwrap_or(0)))
                .collect(),
            moved: moving.len(),
            receipt,
        })
    }

    /// The Portal's "caught up" mark of `user`: `(ledger position, when)`.
    pub fn portal_seen(&self, user: &str) -> Option<(u64, i64)> {
        self.settings().portal_seen.get(user).copied()
    }

    /// Move `who`'s Portal "caught up" mark to `head` (a ledger position: last
    /// seq plus one, 0 for an empty ledger) and say why. Forward only: a
    /// position at or before the mark writes nothing. A position ahead of the
    /// ledger is refused (`ahead_of_ledger`). One journal-only batch, written
    /// by TRON under the store's one lock, with who and when in the stamp.
    /// Returns the mark after the call.
    pub fn mark_portal_seen(
        &self,
        who: &Principal,
        head: u64,
        why: &str,
    ) -> Result<(u64, i64), Failure> {
        let user = who.agent().to_owned();
        let mut st = self.settings();
        let ledger = self
            .reader
            .read(|v, _| if v.any_entry { v.last_seq + 1 } else { 0 });
        if head > ledger {
            return Err(Failure {
                code: "ahead_of_ledger",
                message: format!("position {head} is ahead of the ledger ({ledger})"),
                ..Default::default()
            });
        }
        if let Some(cur) = st.portal_seen.get(&user).filter(|c| c.0 >= head) {
            return Ok(*cur);
        }
        let at = self.reader.now_ms();
        let blob = json!({
            "settings": 1,
            "ns": PORTAL_SEEN_NS,
            "user": user,
            "head": head,
            "at_ms": at,
            "why": why,
        });
        self.writer
            .journal_only(&who.actor(), &self.stamp(who), blob)?;
        st.merge_portal(&user, head, at);
        Ok((head, at))
    }

    /// Every item that is not voided, unmarked (at its current version).
    pub(crate) fn all_items(&self) -> Vec<(u64, Option<u32>)> {
        self.reader.read(|v, _| {
            v.items
                .values()
                .filter(|i| !i.voided)
                .map(|i| (i.id, None))
                .collect()
        })
    }

    /// "Mark all seen": every item that is not voided, at its current
    /// version, in one batch (at most [`MAX_SEEN_BATCH`] items).
    pub fn mark_all_seen(&self, who: &Principal) -> Result<SeenOut, Failure> {
        let ids = self.all_items();
        if ids.is_empty() {
            return Ok(SeenOut {
                marks: BTreeMap::new(),
                moved: 0,
                receipt: None,
            });
        }
        // one batch, all or nothing
        let shown = Shown::default();
        self.mark_seen_with(who, &ids, &shown, MAX_SEEN_BATCH, serde_json::Map::new())
    }

    /// The newest comment number `user` has seen, per item (FT-2022: a
    /// cleared notice returns on a later comment).
    pub fn seen_comments(&self, user: &str) -> BTreeMap<u64, u64> {
        self.settings().talk.get(user).cloned().unwrap_or_default()
    }

    /// The newest release to Flynn `user` has seen, per item, as its claim
    /// number: a cleared notice returns on a later one.
    pub fn seen_waits(&self, user: &str) -> BTreeMap<u64, u64> {
        self.settings().asks.get(user).cloned().unwrap_or_default()
    }

    /// `user`'s seen markers (item -> version).
    pub fn seen(&self, user: &str) -> BTreeMap<u64, u32> {
        self.settings().seen.get(user).cloned().unwrap_or_default()
    }

    /// The "since you last looked" rows for `user` over `ids` (ids that do
    /// not exist are skipped): each item's marker, whether it is unseen, and
    /// the changes after the marker with who made them and why.
    pub fn since_seen(&self, user: &str, ids: &[u64]) -> Vec<SeenRow> {
        let marks = self.seen(user);
        self.reader.read(|v, _| {
            ids.iter()
                .filter_map(|id| seen_row(v, user, *id, marks.get(id).copied()))
                .collect()
        })
    }
}
