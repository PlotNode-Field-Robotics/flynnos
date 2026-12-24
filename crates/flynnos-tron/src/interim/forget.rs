//! The owner's forget-a-file (FT-1554, F-103): one stored file, deleted for
//! good, on one fresh passkey check.
//!
//! ```text
//! report  report(hash)   names, size, every place it is used, what blocks it
//! plan    {"op":"forget_file","blob":"blob:sha256:<hex>","uses":[..]}
//! apply   the ledger record `BlobForgotten`, synced; then the caller purges
//! ```
//!
//! Only a step-up owner ([`Principal::web_owner`]) plans or applies it; no
//! other principal has the op at all. `uses` is the report's own list, as it
//! was shown. The action the passkey approves names the op (the hash and the
//! uses), the session, the plan id and a digest of every use, the hidden ones
//! included; apply reads the uses and the blockers again under the writer
//! lock. TRON deletes no bytes: the ledger record is what says they must be
//! gone (`flynnos_mcp::blobs::purge_forgotten`).

use super::{ApplyErr, ApplyOk, Done, Interim, PLAN_TTL_MS, gate};
use crate::Tron;
use crate::principal::{Principal, Role};
use flynnos_items::canon::hash_value;
use flynnos_items::ids::display;
use flynnos_items::model::{ATTACHMENT, Event, ItemState, View, id_of_ref, utc_date};
use flynnos_items::plan::Refused;
use flynnos_items::schema::Problem;
use flynnos_items::store::Failure;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// The op's name.
pub const FORGET_FILE: &str = "forget_file";

/// The kinds whose items a report counts and never names (the Portal's
/// hidden kinds).
pub use flynnos_items::model::HIDDEN_KINDS;

/// Planned forgets held at once; a new one drops the oldest.
const MAX_HELD: usize = 16;

/// Whether `ops` asks to forget a file (alone or not).
pub fn is_forget(ops: &Value) -> bool {
    ops.as_array()
        .is_some_and(|l| l.iter().any(|o| o["op"] == FORGET_FILE))
}

/// One place the file is used, on an item that may be named.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub item: String,
    pub kind: String,
    /// `LK-n` for an attachment (or other link).
    pub link: Option<String>,
    /// The JSON pointer of the field that names the hash.
    pub field: Option<String>,
    /// `cm-n`, for a comment that names the hash.
    pub comment: Option<String>,
    pub live: bool,
    /// The place as one line: what `uses` holds and the passkey approves.
    pub line: String,
}

/// What is true of one stored file now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub size: u64,
    pub mime: String,
    /// The names it is attached under on the items that may be named, and,
    /// unless a hidden item uses it, the names it was uploaded under.
    pub names: Vec<String>,
    /// When the bytes were first sent, and by whom.
    pub uploaded_at: i64,
    pub uploaded_by: String,
    /// Said when a hidden item uses the file, or no name is recorded.
    pub name_note: Option<String>,
    pub places: Vec<Place>,
    /// Places on hidden kinds: a count, no names.
    pub hidden: usize,
    /// Why it may not be forgotten now; empty when it may.
    pub blockers: Vec<String>,
    /// Text pulled out of it is in an article: it stays in the history.
    pub extracted: bool,
    /// When it was forgotten already.
    pub forgotten: Option<i64>,
    /// Digest of every place, hidden ones included.
    digest: String,
}

impl Report {
    /// The list `forget_file` must send back: one line per named place, and
    /// one for the hidden ones.
    pub fn uses(&self) -> Vec<String> {
        let mut out: Vec<String> = self.places.iter().map(|p| p.line.clone()).collect();
        if self.hidden > 0 {
            out.push(format!("hidden {}", self.hidden));
        }
        out
    }
}

/// The report of the stored file `hash` (64 hex); `None` when the ledger
/// never recorded it.
pub fn report(view: &View, hash: &str) -> Option<Report> {
    let blob = view.blobs.get(hash)?;
    let mut places = Vec::new();
    let mut all = Vec::new();
    let mut names = BTreeSet::new();
    let mut hidden = 0;
    let mut needed: BTreeMap<u64, String> = BTreeMap::new();
    let mut extracted = false;
    for u in view.blob_uses(hash) {
        let item = view.items.get(&u.item);
        let kind = item.map_or("", |i| i.kind.as_str()).to_owned();
        let id = display(u.item);
        let link = u.link.and_then(|no| view.links.get(no));
        let how = match (&u.link, &u.comment, &u.field) {
            (Some(no), ..) => format!("{} LK-{no}", link.map_or(ATTACHMENT, |r| r.ty.as_str())),
            (None, Some(no), _) => format!("comment cm-{no}"),
            (None, None, f) => format!("field {}", f.as_deref().unwrap_or("")),
        };
        let line = format!("{id} {how}{}", if u.live { "" } else { " (removed)" });
        all.push(line.clone());
        extracted |= u
            .field
            .as_deref()
            .is_some_and(|f| f.starts_with("/extracted/"));
        if let Some(it) = item
            && u.live
            && u.comment.is_none()
            && it.closed.is_none()
            && matches!(it.kind.as_str(), "rule" | "procedure")
        {
            let state = it.fields.get("state").and_then(Value::as_str).unwrap_or("");
            if matches!(state, "confirmed" | "live") {
                let name = ["name", "title"]
                    .iter()
                    .find_map(|k| it.fields.get(*k).and_then(Value::as_str))
                    .map_or_else(String::new, |n| format!(" {n}"));
                needed.insert(
                    u.item,
                    format!("{id} ({state} {kind}{name}) needs this file"),
                );
            }
        }
        if HIDDEN_KINDS.contains(&kind.as_str()) {
            hidden += 1;
            continue;
        }
        if let Some(n) = link
            .and_then(|r| r.meta.as_ref())
            .and_then(|m| m.get("filename"))
            .and_then(Value::as_str)
        {
            names.insert(n.to_owned());
        }
        places.push(Place {
            item: id,
            kind,
            link: u.link.map(|no| format!("LK-{no}")),
            field: u.field,
            comment: u.comment.map(|no| format!("cm-{no}")),
            live: u.live,
            line,
        });
    }
    all.sort();
    // an upload's name may say what a hidden item is about
    if hidden == 0 {
        let key = format!("blob:sha256:{hash}");
        names.extend(view.journal.values().filter_map(|j| {
            let name = j.blob.get("names")?.get(&key)?.as_str()?;
            Some(name.to_owned())
        }));
    }
    let facts = format!(
        "{}, {} bytes, uploaded {} (UTC) by {}",
        blob.mime,
        blob.size,
        utc_date(blob.meta.t),
        blob.meta.agent
    );
    let name_note = if hidden > 0 {
        Some(format!(
            "A hidden item uses this file, so its upload name is not shown. It is {facts}."
        ))
    } else {
        names
            .is_empty()
            .then(|| format!("No name is recorded for this file. It is {facts}."))
    };
    Some(Report {
        size: blob.size,
        mime: blob.mime.clone(),
        names: names.into_iter().collect(),
        uploaded_at: blob.meta.t,
        uploaded_by: blob.meta.agent.clone(),
        name_note,
        places,
        hidden,
        blockers: needed.into_values().collect(),
        extracted,
        forgotten: view.forgotten_at(hash),
        digest: hash_value(&json!(all)),
    })
}

/// A stored file that is on nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loose {
    pub hash: String,
    pub size: u64,
    pub mime: String,
    pub uploaded_at: i64,
    pub uploaded_by: String,
    /// Its names, as [`report`] gives them; none when `private`.
    pub names: Vec<String>,
    /// A hidden kind once used it: its name is not said and its bytes are
    /// not given out.
    pub private: bool,
    /// The Codex articles an older version of which names it.
    pub older: Vec<String>,
    /// No item ever held it ([`View::never_used_blobs`]).
    pub never_used: bool,
    /// What it was taken off, when that may be named.
    pub from: Option<WasOn>,
}

/// Where a file that is now on nothing was last.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WasOn {
    pub item: String,
    /// When that item was removed (voided); `None`: the item is still there
    /// and the file was taken off it.
    pub removed_at: Option<i64>,
}

/// For each file in `of`, the item it was last on, never one of a hidden
/// kind.
fn was_on<'a>(view: &'a View, of: &BTreeSet<&'a str>) -> BTreeMap<&'a str, (i64, WasOn)> {
    let mut out: BTreeMap<&str, (i64, WasOn)> = BTreeMap::new();
    let named = |id: u64| {
        view.items
            .get(&id)
            .filter(|i| !HIDDEN_KINDS.contains(&i.kind.as_str()))
    };
    let mut note = |hash: &'a str, it: &ItemState, t: i64| {
        let removed_at = it.voided.then(|| {
            let voided = it.history.iter().rev();
            voided
                .filter(|h| matches!(h.ev, Event::Voided {}))
                .map(|h| h.meta.t)
                .next()
                .unwrap_or(it.updated.t)
        });
        let t = removed_at.unwrap_or(t);
        if of.contains(hash) && out.get(hash).is_none_or(|(was, _)| *was < t) {
            let item = display(it.id);
            out.insert(hash, (t, WasOn { item, removed_at }));
        }
    };
    for r in view.links.records() {
        if let flynnos_links::Ref::Blob(h) = &r.to
            && let Some((hash, _)) = view.blobs.get_key_value(h)
            && let Some(it) = id_of_ref(&r.from).and_then(named)
        {
            note(hash, it, r.removed.as_ref().map_or(0, |x| x.at));
        }
    }
    for it in view.items.keys().copied().filter_map(named) {
        for hash in view.blobs_ever_held(it) {
            note(hash, it, it.updated.t);
        }
    }
    out
}

/// The files on nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unattached {
    /// Never used ones first, then the rest; newest upload first in each.
    pub files: Vec<Loose>,
    /// How many there are, also past the cap on `files`.
    pub total: usize,
    /// How many of `total` no item ever held.
    pub never: usize,
    /// Stored files that only hidden kinds use: a count, never listed.
    pub hidden: usize,
}

/// For each file, the Codex articles that named it in an older version and no
/// longer use it: rolling one back would want the file again. It reads every
/// article's history, so only the owner's reads call it.
pub fn older_versions(view: &View) -> BTreeMap<&str, Vec<String>> {
    let users = view.blob_users();
    let mut out: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for it in view.items.values() {
        if it.kind != "article" || it.voided {
            continue;
        }
        for hash in view.blobs_ever_named(it) {
            if !users.get(hash).is_some_and(|u| u.contains(&(it.id, true))) {
                out.entry(hash).or_default().push(display(it.id));
            }
        }
    }
    out
}

/// [`View::unused_blobs`], the never used first and then newest first, at
/// most `cap`, with what may be said of each.
pub fn unattached(view: &View, cap: usize) -> Unattached {
    let users = view.blob_users();
    let secret = |item: &u64| {
        view.items
            .get(item)
            .is_some_and(|i| HIDDEN_KINDS.contains(&i.kind.as_str()))
    };
    let hidden = users
        .iter()
        .filter(|(h, u)| {
            let mut live = u.iter().filter(|(_, live)| *live).peekable();
            view.forgotten_at(h).is_none()
                && view.blobs.get(**h).is_some_and(|b| b.size > 0)
                && live.peek().is_some()
                && live.all(|(item, _)| secret(item))
        })
        .count();
    let mut found = view.unused_blobs();
    let total = found.len();
    let never: BTreeSet<&str> = view.never_used_blobs().iter().map(|(h, _)| *h).collect();
    found.sort_by_key(|(h, b)| (!never.contains(h), std::cmp::Reverse((b.meta.t, b.no))));
    found.truncate(cap);
    let removed = found.iter().map(|(h, _)| *h);
    let mut from = was_on(view, &removed.filter(|h| !never.contains(h)).collect());
    let private = view.hidden_blobs();
    let mut older = older_versions(view);
    let mut names: BTreeMap<&str, BTreeSet<String>> = found
        .iter()
        .filter(|(h, _)| !private.contains(h))
        .map(|(h, _)| (*h, BTreeSet::new()))
        .collect();
    for r in view.links.records() {
        if let flynnos_links::Ref::Blob(h) = &r.to
            && let Some(set) = names.get_mut(h.as_str())
            && let Some(n) = r
                .meta
                .as_ref()
                .and_then(|m| m.get("filename"))
                .and_then(Value::as_str)
        {
            set.insert(n.to_owned());
        }
    }
    let uploads = view
        .journal
        .values()
        .filter_map(|j| j.blob.get("names")?.as_object());
    for (key, name) in uploads.flatten() {
        if let Some(set) = key
            .strip_prefix("blob:sha256:")
            .and_then(|h| names.get_mut(h))
            && let Some(n) = name.as_str()
        {
            set.insert(n.to_owned());
        }
    }
    let files = found
        .into_iter()
        .map(|(hash, b)| {
            let said = names.remove(hash);
            Loose {
                hash: hash.to_owned(),
                size: b.size,
                mime: b.mime.clone(),
                uploaded_at: b.meta.t,
                uploaded_by: b.meta.agent.clone(),
                private: said.is_none(),
                older: older.remove(hash).unwrap_or_default(),
                never_used: never.contains(hash),
                from: from.remove(hash).map(|(_, f)| f),
                names: said.unwrap_or_default().into_iter().collect(),
            }
        })
        .collect();
    Unattached {
        files,
        total,
        never: never.len(),
        hidden,
    }
}

/// A planned forget, in memory like every plan.
pub(crate) struct ForgetPlan {
    who: Principal,
    hash: String,
    ops: Value,
    digest: String,
    expires_ms: i64,
}

/// A new forget plan.
#[derive(Debug)]
pub struct ForgetOut {
    pub n: u64,
    /// What the passkey approves.
    pub action: String,
    pub ttl_ms: i64,
    pub report: Report,
}

fn refused(path: &str, code: &'static str, message: impl Into<String>) -> Refused {
    Refused {
        problems: vec![Problem::new(path, code, message.into())],
        lead: Some(code),
        ..Default::default()
    }
}

/// The hash and the uses of `[{"op":"forget_file",..}]`, by shape alone.
fn shape(ops: &Value) -> Option<(String, Vec<String>)> {
    let [op] = ops.as_array()?.as_slice() else {
        return None;
    };
    let o = op.as_object()?;
    let keys = ["op", "blob", "uses", "reason"];
    if o.get("op")?.as_str()? != FORGET_FILE || o.keys().any(|k| !keys.contains(&k.as_str())) {
        return None;
    }
    let hash = o.get("blob")?.as_str()?.strip_prefix("blob:sha256:")?;
    let hex = hash.len() == 64 && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    let uses = o
        .get("uses")?
        .as_array()?
        .iter()
        .map(|u| u.as_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>()?;
    hex.then(|| (hash.to_owned(), uses))
}

/// Why `r` may not be forgotten, if it may not.
fn blocked(r: &Report) -> Option<(&'static str, String)> {
    if r.forgotten.is_some() {
        return Some(("illegal_state", "that file is already forgotten".into()));
    }
    (!r.blockers.is_empty()).then(|| {
        (
            "illegal_state",
            format!("it cannot be forgotten: {}", r.blockers.join("; ")),
        )
    })
}

impl<S: disc::Store> Tron<S>
where
    S::Error: std::fmt::Debug,
{
    /// Plan one forget as the step-up owner `who`. Writes nothing.
    pub fn forget_plan(&self, who: &Principal, ops: &Value) -> Result<ForgetOut, Refused> {
        if !who.is_step_up() || who.role() != Role::Owner {
            return Err(refused(
                "/ops",
                "not_permitted",
                "only Flynn forgets a file, from the Portal with a passkey",
            ));
        }
        let Some((hash, uses)) = shape(ops) else {
            return Err(refused(
                "/ops",
                "invalid_argument",
                "one op: {\"op\":\"forget_file\",\"blob\":\"blob:sha256:<64 hex>\",\"uses\":[..]}",
            ));
        };
        let Some(report) = self.reader.read(|v, _| report(v, &hash)) else {
            return Err(refused("/ops/0/blob", "not_found", "no such stored file"));
        };
        if let Some((code, message)) = blocked(&report) {
            return Err(refused("/ops/0/blob", code, message));
        }
        if report.uses() != uses {
            return Err(refused(
                "/ops/0/uses",
                "conflict",
                "where the file is used is not what was shown; look again",
            ));
        }
        let now = self.reader.now_ms();
        let mut im = self.im();
        im.forgets.retain(|_, p| p.expires_ms > now);
        while im.forgets.len() >= MAX_HELD {
            let oldest = im
                .forgets
                .iter()
                .min_by_key(|(_, p)| p.expires_ms)
                .map(|(n, _)| *n);
            let Some(oldest) = oldest else { break };
            im.forgets.remove(&oldest);
        }
        let n = self.plan_number(&mut im)?;
        let action = action(who, n, ops, &report.digest);
        im.forgets.insert(
            n,
            ForgetPlan {
                who: who.clone(),
                hash,
                ops: ops.clone(),
                digest: report.digest.clone(),
                expires_ms: now + PLAN_TTL_MS,
            },
        );
        Ok(ForgetOut {
            n,
            action,
            ttl_ms: PLAN_TTL_MS,
            report,
        })
    }

    /// The action digest of forget plan `n`, when `who` made it and it is
    /// still held: [`Tron::step_up_action`] for a forget.
    pub fn forget_action(&self, who: &Principal, n: u64) -> Option<String> {
        let now = self.reader.now_ms();
        let im = self.im();
        let p = im.forgets.get(&n).filter(|p| p.who == *who)?;
        (p.expires_ms > now).then(|| action(who, n, &p.ops, &p.digest))
    }

    /// Commit forget plan `n` once, under `key`, and sync it. The caller then
    /// deletes the bytes.
    pub fn forget_apply(
        &self,
        who: &Principal,
        n: u64,
        key: &str,
    ) -> Result<Done<ApplyOk>, ApplyErr> {
        let actor = who.actor();
        let now = self.reader.now_ms();
        let mut im: std::sync::MutexGuard<'_, Interim> = self.im();
        let request = hash_value(&json!({"op": FORGET_FILE, "plan_id": n}));
        if let Some(d) = gate(&im, im.check(&actor.agent, key, &request)) {
            return Ok(d);
        }
        if im.forgets.get(&n).is_none_or(|p| p.who != *who) {
            return Err(ApplyErr::NotFound);
        }
        // single use: gone after this call, whatever it answers
        let Some(p) = im.forgets.remove(&n) else {
            return Err(ApplyErr::NotFound);
        };
        if p.expires_ms <= now {
            return Err(ApplyErr::Expired);
        }
        let mut blob = json!({"interim": 1, "op": "apply", "key": key, "hash": request,
            "plan": format!("pl-{n}"), "digest": p.digest, "role": who.role().as_str(),
            "channel": who.channel().as_str(), "forgot": format!("blob:sha256:{}", p.hash)});
        crate::step_up::marks(&mut blob, who);
        let failed = |failure: Failure| ApplyErr::Failed {
            failure,
            ops: p.ops.clone(),
            presented: None,
        };
        let committed = self
            .writer
            .forget_blob(
                &actor,
                &self.stamp(who),
                &p.hash,
                |v| {
                    let no = |code, message: String| Err(failure(code, message));
                    let Some(r) = report(v, &p.hash) else {
                        return no("not_found", "no such stored file".into());
                    };
                    if let Some((code, message)) = blocked(&r) {
                        return no(code, message);
                    }
                    if r.digest != p.digest {
                        return no(
                            "conflict",
                            "where the file is used changed; nothing was deleted".into(),
                        );
                    }
                    Ok(())
                },
                blob,
            )
            .map_err(failed)?;
        im.bind(&actor.agent, key, &request, committed.no);
        im.note_applied(n, &p.digest);
        // the record is on stable storage before any byte is deleted
        self.writer.sync().map_err(|e| {
            failed(failure(
                "unavailable",
                format!("the record was not synced; nothing was deleted: {e}"),
            ))
        })?;
        Ok(Done::Applied(ApplyOk {
            committed,
            ops: 1,
            warnings: Vec::new(),
            would_assign: Default::default(),
        }))
    }
}

fn failure(code: &'static str, message: String) -> Failure {
    Failure {
        code,
        message,
        ..Default::default()
    }
}

fn action(who: &Principal, n: u64, ops: &Value, digest: &str) -> String {
    // `forget_file` is none of the step-up's item ops, so the digest takes
    // the whole op: the hash and the uses
    crate::step_up::action_digest(who.session(), n, ops, digest)
}
