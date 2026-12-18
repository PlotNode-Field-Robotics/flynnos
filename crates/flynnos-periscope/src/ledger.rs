//! What PERISCOPE writes into the ledger (FT-182, FT-185), as pure data.
//!
//! Live GitHub state stays in PERISCOPE's own bounded projection
//! (`state.json`). Only two kinds of write ever reach the ledger, and both
//! go through the normal MCP write path as PERISCOPE's own agent:
//!
//! - **a link** `FT-n references gh:owner/repo#N` when a pull request names
//!   `FT-n` (auto-link; checked first, so it is never linked twice). An open
//!   pull request links only when its branch is in the repository itself or
//!   its author is the owner or a collaborator; a fork PR from anyone
//!   links nothing until it is merged;
//! - **a comment**: on each ticket a merged pull request names ("merged in
//!   #N, sha X"), and, when the config names an events ticket, one
//!   line there per meaningful event (merged, main red, main green again, a
//!   release). Comments are append-only and close nothing.
//!
//! - **a move** (FT-1123): a ticket a merged pull request closes (named in its
//!   title or on a `Closes`/`Fixes`/`Resolves FT-n` line; a passing mention
//!   only links) goes to its kind's "merged, check live" state, only from an early status and never
//!   to a done one (see [`calls::move_set`]).
//!
//! PERISCOPE never closes a ticket and edits nothing else: a human or an
//! agent closes it after the live check. Every write has a stable key; the [`Outbox`] remembers which keys
//! are done (bounded) and retries the rest, and the key also makes the MCP
//! idempotency key, so a retry after a lost reply is applied once.
//!
//! Titles are outside text (RL-52): they are cleaned and every comment says
//! where its text comes from.

use crate::{Event, EventKind, Periscope, clean};
use serde_json::{Value, json};
use std::collections::VecDeque;

/// Done keys remembered, oldest dropped first.
pub const KEEP_DONE: usize = 2000;
/// Writes waiting at most; past this the oldest are dropped (logged).
pub const KEEP_PENDING: usize = 200;
/// A write the ledger refuses this many times is dropped.
pub const MAX_TRIES: u32 = 5;
/// The most writes sent in one turn.
pub const PER_TURN: usize = 20;
/// The most tickets one pull request links to or comments on.
pub const MAX_REFS_PER_PR: usize = 10;
/// The link type of an auto-link.
pub const LINK_TYPE: &str = "references";

/// One ledger write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Write {
    /// `ticket references gh:repo#pr`.
    Link {
        ticket: String,
        repo: String,
        pr: u64,
    },
    /// One append-only comment.
    Comment { ticket: String, body: String },
    /// Move the ticket to its kind's "merged, check live" state.
    Move { ticket: String },
}

impl Write {
    /// The `gh:owner/repo#N` end of a link.
    pub fn gh_ref(repo: &str, pr: u64) -> String {
        format!("gh:{repo}#{pr}")
    }

    pub fn ticket(&self) -> &str {
        match self {
            Write::Link { ticket, .. } | Write::Comment { ticket, .. } | Write::Move { ticket } => {
                ticket
            }
        }
    }

    fn to_json(&self) -> Value {
        match self {
            Write::Link { ticket, repo, pr } => {
                json!({"w": "link", "ticket": ticket, "repo": repo, "pr": pr})
            }
            Write::Comment { ticket, body } => {
                json!({"w": "comment", "ticket": ticket, "body": body})
            }
            Write::Move { ticket } => json!({"w": "move", "ticket": ticket}),
        }
    }

    fn from_json(v: &Value) -> Option<Write> {
        let ticket = v["ticket"]
            .as_str()
            .filter(|t| valid_ticket(t))?
            .to_string();
        match v["w"].as_str()? {
            "link" => Some(Write::Link {
                ticket,
                repo: v["repo"]
                    .as_str()
                    .filter(|r| crate::valid_repo(r))?
                    .to_string(),
                pr: v["pr"].as_u64().filter(|n| *n > 0)?,
            }),
            "comment" => Some(Write::Comment {
                ticket,
                body: v["body"].as_str()?.chars().take(4000).collect(),
            }),
            "move" => Some(Write::Move { ticket }),
            _ => None,
        }
    }
}

/// `FT-` and 1 to 9 digits, no leading zero.
pub fn valid_ticket(t: &str) -> bool {
    t.strip_prefix("FT-").is_some_and(|d| {
        !d.is_empty()
            && d.len() <= 9
            && !d.starts_with('0')
            && d.bytes().all(|b| b.is_ascii_digit())
    })
}

/// The MCP idempotency key of a write key: `k-periscope-` and its FNV-1a
/// hash (a key may hold any text; this one is short and plain).
pub fn idempotency_key(key: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in key.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("k-periscope-{h:016x}")
}

/// The comment a merged pull request leaves on a ticket it names.
pub fn merged_comment(repo: &str, pr: u64, sha: Option<&str>, title: &str) -> String {
    let sha = sha.map_or(String::new(), |s| {
        format!(", sha {}", s.chars().take(12).collect::<String>())
    });
    format!(
        "merged in {repo}#{pr}{sha} (observed on GitHub by PERISCOPE; the title is outside text): {}",
        clean(title)
    )
}

/// The comment a ticket gets when the deployed build holds its merge.
pub fn live_comment(repo: &str, pr: u64, deployed: Option<&str>) -> String {
    let at = deployed.map_or(String::new(), |s| {
        format!(" at sha {}", s.chars().take(12).collect::<String>())
    });
    format!("live on ARCADE{at} (merged in {repo}#{pr}). Check it, then close it (Bosun, FT-1123).")
}

/// The writes `new` events and the current projection call for, each with
/// its stable key, in a fixed order: links first (every pull request, open
/// or merged, that names tickets), then the merged comments, then the moves
/// to "merged, check live", the "live on ARCADE" comments, then the
/// events-ticket lines.
pub fn writes_for(
    p: &Periscope,
    new: &[Event],
    events_ticket: Option<&str>,
) -> Vec<(String, Write)> {
    let mut out = Vec::new();
    for cfg in p.repos() {
        let Some(st) = p.state.get(&cfg.repo) else {
            continue;
        };
        // an open pull request links only when its branch is the
        // repository's own or its author may write there (a fork PR from
        // anyone must not write into the ledger); a merged one always (a
        // maintainer merged it)
        for pr in st
            .open
            .iter()
            .filter(|p| p.trusted)
            .chain(st.closed.iter().filter(|p| p.merged_ms.is_some()))
        {
            for t in pr
                .refs
                .iter()
                .filter(|t| valid_ticket(t))
                .take(MAX_REFS_PER_PR)
            {
                out.push((
                    format!("link:{t}:{}#{}", cfg.repo, pr.number),
                    Write::Link {
                        ticket: t.clone(),
                        repo: cfg.repo.clone(),
                        pr: pr.number,
                    },
                ));
            }
        }
    }
    for e in new {
        if let EventKind::Merged {
            pr,
            title,
            refs,
            sha,
            ..
        } = &e.kind
        {
            for t in refs
                .iter()
                .filter(|t| valid_ticket(t))
                .take(MAX_REFS_PER_PR)
            {
                out.push((
                    format!("comment:{t}:{}", e.key()),
                    Write::Comment {
                        ticket: t.clone(),
                        body: merged_comment(&e.repo, *pr, sha.as_deref(), title),
                    },
                ));
            }
        }
    }
    for e in new {
        if let EventKind::Merged { closes, .. } = &e.kind {
            for t in closes
                .iter()
                .filter(|t| valid_ticket(t))
                .take(MAX_REFS_PER_PR)
            {
                out.push((
                    format!("move:{t}:{}", e.key()),
                    Write::Move { ticket: t.clone() },
                ));
            }
        }
    }
    // the build on ARCADE holds the merge: said once per ticket and PR
    for t in p.tracks().iter().filter(|t| t.live_ms.is_some()) {
        out.push((
            format!("live:{}:{}#{}", t.ticket, t.repo, t.pr),
            Write::Comment {
                ticket: t.ticket.clone(),
                body: live_comment(&t.repo, t.pr, t.deployed.as_deref()),
            },
        ));
    }
    if let Some(t) = events_ticket.filter(|t| valid_ticket(t)) {
        for e in new {
            let mut body = format!(
                "Observed on GitHub by PERISCOPE (outside text): {}",
                e.line()
            );
            if let EventKind::MainRed { url, .. } = &e.kind
                && url.starts_with("https://")
            {
                body.push_str(&format!(" {}", clean(url)));
            }
            out.push((
                format!("event:{t}:{}", e.key()),
                Write::Comment {
                    ticket: t.to_string(),
                    body,
                },
            ));
        }
    }
    out
}

/// One write waiting to be sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pending {
    pub key: String,
    pub write: Write,
    /// Refusals so far.
    pub tries: u32,
    /// When it was queued (ms): a write that keeps waiting on a claimed
    /// ticket is dropped after [`MAX_WAIT_MS`].
    pub since_ms: i64,
    /// Not sent again before this (ms): set when it waits on a claimed
    /// ticket, so it never holds up the writes behind it. Saved as
    /// `next`, so the sit-out holds across turns.
    pub next_ms: i64,
}

/// How long a write may wait on a claimed ticket.
pub const MAX_WAIT_MS: i64 = 7 * 24 * 3600 * 1000;
/// How long a write that waits on a claimed ticket sits out before it is
/// tried again.
pub const WAIT_RETRY_MS: i64 = 10 * 60 * 1000;

/// How one send went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Written, or already there.
    Done,
    /// The ledger refused it; `gone` when it never can succeed (no such
    /// ticket, or a closed one), so it is dropped at once.
    Refused { gone: bool },
    /// The ticket is claimed by someone else: keep it without counting a
    /// try, until it has waited [`MAX_WAIT_MS`].
    Wait,
    /// The door failed: keep it as it is and stop this turn.
    Unreachable,
}

/// The writes still to send and the keys already done, both bounded.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outbox {
    done: VecDeque<String>,
    pending: VecDeque<Pending>,
}

/// What [`Outbox::offer`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Offered {
    pub queued: bool,
    /// A write dropped to keep the queue bounded (its key).
    pub dropped: Option<String>,
}

impl Offered {
    /// Whether the outbox changed (and must be saved).
    pub fn changed(&self) -> bool {
        self.queued || self.dropped.is_some()
    }
}

impl Outbox {
    pub fn is_done(&self, key: &str) -> bool {
        self.done.iter().any(|k| k == key)
    }

    fn mark_done(&mut self, key: String) {
        if !self.is_done(&key) {
            self.done.push_back(key);
            while self.done.len() > KEEP_DONE {
                self.done.pop_front();
            }
        }
    }

    /// Queue `write` under `key` unless it is done or already waiting.
    ///
    /// The queue is bounded, and a comment is never evicted for a link: a
    /// link is derived again on every poll, a merge comment only once. So a
    /// full queue refuses a new link; a new comment evicts the oldest link,
    /// or, when only comments wait, the oldest comment.
    pub fn offer(&mut self, key: String, write: Write, now_ms: i64) -> Offered {
        if self.is_done(&key) || self.pending.iter().any(|p| p.key == key) {
            return Offered::default();
        }
        let is_link = matches!(write, Write::Link { .. });
        if self.pending.len() >= KEEP_PENDING {
            if is_link {
                return Offered {
                    queued: false,
                    dropped: Some(key),
                };
            }
            let i = self
                .pending
                .iter()
                .position(|p| matches!(p.write, Write::Link { .. }))
                .unwrap_or(0);
            let dropped = self.pending.remove(i).map(|p| p.key);
            self.pending.push_back(Pending {
                key,
                write,
                tries: 0,
                since_ms: now_ms,
                next_ms: 0,
            });
            return Offered {
                queued: true,
                dropped,
            };
        }
        self.pending.push_back(Pending {
            key,
            write,
            tries: 0,
            since_ms: now_ms,
            next_ms: 0,
        });
        Offered {
            queued: true,
            dropped: None,
        }
    }

    pub fn pending(&self) -> impl Iterator<Item = &Pending> {
        self.pending.iter()
    }

    /// The next writes to send at `now_ms`, oldest first, at most
    /// [`PER_TURN`]; a write sitting out after a claimed ticket is skipped,
    /// so the writes behind it still go.
    pub fn batch(&self, now_ms: i64) -> Vec<Pending> {
        self.pending
            .iter()
            .filter(|p| p.next_ms <= now_ms)
            .take(PER_TURN)
            .cloned()
            .collect()
    }

    /// Record how sending `key` went. Returns true when the write was
    /// dropped (refused for good, or waited too long).
    pub fn settle(&mut self, key: &str, outcome: &Outcome, now_ms: i64) -> bool {
        let Some(i) = self.pending.iter().position(|p| p.key == key) else {
            return false;
        };
        match outcome {
            Outcome::Done => {
                self.pending.remove(i);
                self.mark_done(key.to_string());
                false
            }
            Outcome::Refused { gone } => {
                let p = &mut self.pending[i];
                p.tries += 1;
                if *gone || p.tries >= MAX_TRIES {
                    self.pending.remove(i);
                    // never offered again: a refused link would be refused again
                    self.mark_done(key.to_string());
                    true
                } else {
                    false
                }
            }
            Outcome::Wait => {
                let Some(mut p) = self.pending.remove(i) else {
                    return false;
                };
                if now_ms - p.since_ms > MAX_WAIT_MS {
                    self.mark_done(key.to_string());
                    true
                } else {
                    // to the back, and sit out a while: never a head-of-line block
                    p.next_ms = now_ms + WAIT_RETRY_MS;
                    self.pending.push_back(p);
                    false
                }
            }
            Outcome::Unreachable => false,
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "outbox": 1,
            "done": self.done,
            "pending": self.pending.iter().map(|p| {
                let mut v = p.write.to_json();
                v["key"] = json!(p.key);
                v["tries"] = json!(p.tries);
                v["since"] = json!(p.since_ms);
                if p.next_ms > 0 {
                    v["next"] = json!(p.next_ms);
                }
                v
            }).collect::<Vec<_>>(),
        })
    }

    /// Carry on from a saved [`Outbox::to_json`] at `now_ms` (a write saved
    /// without its queue time counts as queued now); anything unreadable
    /// starts empty.
    pub fn from_json(v: &Value, now_ms: i64) -> Outbox {
        let mut o = Outbox::default();
        if v["outbox"] != 1 {
            return o;
        }
        for k in v["done"].as_array().into_iter().flatten() {
            if let Some(k) = k.as_str() {
                o.mark_done(k.chars().take(400).collect());
            }
        }
        for p in v["pending"].as_array().into_iter().flatten() {
            if let (Some(key), Some(write)) = (p["key"].as_str(), Write::from_json(p)) {
                let since = p["since"].as_i64().unwrap_or(now_ms);
                // only the write just queued takes the saved tries
                if o.offer(key.chars().take(400).collect(), write, since)
                    .queued
                    && let Some(last) = o.pending.back_mut()
                {
                    last.tries = p["tries"]
                        .as_u64()
                        .and_then(|t| u32::try_from(t).ok())
                        .unwrap_or(0)
                        .min(MAX_TRIES);
                    // a sit-out never reaches past one wait from now (a
                    // clock that jumped back cannot park a write for long)
                    last.next_ms = p["next"]
                        .as_i64()
                        .unwrap_or(0)
                        .clamp(0, now_ms.saturating_add(WAIT_RETRY_MS));
                }
            }
        }
        o
    }
}

/// The MCP calls of one write. A link is read first (`get`, view `work`):
/// when the ticket already references the pull request nothing is sent.
/// These are the only shapes PERISCOPE ever sends: `get`, `comment`, and a
/// `plan` whose only op is `link`, then its `apply`.
pub mod calls {
    use super::{LINK_TYPE, Write, idempotency_key};
    use serde_json::{Value, json};

    /// `get` of the ticket a link starts at.
    pub fn read_ticket(ticket: &str) -> Value {
        json!({"ids": [ticket], "view": "work"})
    }

    /// Whether a `get` reply shows the ticket already references `to`.
    pub fn already_linked(reply: &Value, to: &str) -> bool {
        reply["items"][0]["links"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|l| l["type"] == LINK_TYPE && l["to"] == to)
    }

    /// Whether a `get` reply found the ticket at all.
    pub fn found(reply: &Value) -> bool {
        reply["items"][0]["id"].is_string()
    }

    /// The `plan` of a link (one op, `link`, nothing else).
    pub fn plan_link(ticket: &str, repo: &str, pr: u64) -> Value {
        json!({"ops": [{
            "op": "link", "from": ticket, "type": LINK_TYPE, "to": Write::gh_ref(repo, pr),
            "note": "auto-link by PERISCOPE: the pull request names this ticket",
        }]})
    }

    /// The `apply` of a plan.
    pub fn apply(plan_id: &str, key: &str) -> Value {
        json!({"plan_id": plan_id, "idempotency_key": idempotency_key(key)})
    }

    /// The waiting note a ticket without a review status gets.
    pub const CHECK_LIVE_NOTE: &str = "merged, check live";

    /// What a merge does to a ticket, from a `get` reply (`view` work): the
    /// `plan` of one `update` op, or `None` when nothing should change (the
    /// ticket is closed, past the early statuses, or its kind has no state
    /// for it). Prefers an existing status and never a done one: `review` for
    /// a build or a bug, `waiting` (with a note) for a task.
    pub fn move_set(reply: &Value) -> Option<Value> {
        let it = &reply["items"][0];
        if it["state"] != "open" {
            return None;
        }
        let status = it["fields"]["status"].as_str()?;
        let set = match (it["kind"].as_str()?, status) {
            ("build", "backlog" | "todo" | "doing") | ("bug", "new" | "confirmed" | "fixing") => {
                json!({"status": "review"})
            }
            ("task", "backlog" | "todo" | "doing") => {
                json!({"status": "waiting", "waiting_on": CHECK_LIVE_NOTE})
            }
            _ => return None,
        };
        Some(json!({"ops": [{
            "op": "update", "id": it["id"], "expected_version": it["v"], "set": set,
            "note": "merged on GitHub, not yet checked live (PERISCOPE)",
        }]}))
    }

    /// The `comment` call.
    pub fn comment(ticket: &str, body: &str, key: &str) -> Value {
        json!({"id": ticket, "body": body, "idempotency_key": idempotency_key(key)})
    }

    /// The error codes of a reply: the error's own and each problem's.
    pub fn codes(reply: &Value) -> Vec<String> {
        let e = &reply["error"];
        let mut out: Vec<String> = e["code"].as_str().map(str::to_string).into_iter().collect();
        for p in e["problems"].as_array().into_iter().flatten() {
            if let Some(c) = p["code"].as_str() {
                out.push(c.to_string());
            }
        }
        out
    }

    /// How a refused reply is settled: a claimed (locked) ticket waits; a
    /// missing or closed one (`not_found`, `illegal_state`) is gone for
    /// good; anything else counts a try.
    pub fn refused(reply: &Value) -> super::Outcome {
        let c = codes(reply);
        let has = |k: &str| c.iter().any(|x| x == k);
        if has("not_found") || has("illegal_state") {
            super::Outcome::Refused { gone: true }
        } else if has("locked") {
            super::Outcome::Wait
        } else {
            super::Outcome::Refused { gone: false }
        }
    }

    /// Whether an error reply means the ticket is not there (so retrying
    /// cannot help).
    pub fn gone(reply: &Value) -> bool {
        reply["error"]["code"] == "not_found"
    }
}
