//! What PERISCOPE writes into the ledger (FT-182, FT-185), as pure data.
//!
//! Live GitHub state stays in PERISCOPE's own bounded projection
//! (`state.json`). Only two kinds of write ever reach the ledger, and both
//! go through the normal MCP write path as PERISCOPE's own agent:
//!
//! - **a link** `FT-n references gh:owner/repo#N` when a pull request names
//!   `FT-n` (auto-link; checked first, so it is never linked twice);
//! - **a comment**: on each ticket a merged pull request names ("PR
//!   owner/repo#N merged"), and, when the config names an events ticket, one
//!   line there per meaningful event (merged, main red, main green again, a
//!   release). Comments are append-only and close nothing.
//!
//! There is no other kind of write: PERISCOPE never closes, edits or moves a
//! ticket. Every write has a stable key; the [`Outbox`] remembers which keys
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
}

impl Write {
    /// The `gh:owner/repo#N` end of a link.
    pub fn gh_ref(repo: &str, pr: u64) -> String {
        format!("gh:{repo}#{pr}")
    }

    pub fn ticket(&self) -> &str {
        match self {
            Write::Link { ticket, .. } | Write::Comment { ticket, .. } => ticket,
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
pub fn merged_comment(repo: &str, pr: u64, title: &str) -> String {
    format!(
        "PR {repo}#{pr} merged (observed on GitHub by PERISCOPE; the title is outside text): {}",
        clean(title)
    )
}

/// The writes `new` events and the current projection call for, each with
/// its stable key, in a fixed order: links first (every pull request, open
/// or merged, that names tickets), then the merged comments, then the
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
        for pr in st
            .open
            .iter()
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
        if let EventKind::Merged { pr, title, refs } = &e.kind {
            for t in refs
                .iter()
                .filter(|t| valid_ticket(t))
                .take(MAX_REFS_PER_PR)
            {
                out.push((
                    format!("comment:{t}:{}", e.key()),
                    Write::Comment {
                        ticket: t.clone(),
                        body: merged_comment(&e.repo, *pr, title),
                    },
                ));
            }
        }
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
}

/// How one send went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Written, or already there.
    Done,
    /// The ledger refused it; `gone` when it never can succeed (no such
    /// ticket), so it is dropped at once.
    Refused { gone: bool },
    /// The door failed: keep it as it is and stop this turn.
    Unreachable,
}

/// The writes still to send and the keys already done, both bounded.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outbox {
    done: VecDeque<String>,
    pending: VecDeque<Pending>,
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
    /// Returns the key of a write dropped to keep the queue bounded.
    pub fn offer(&mut self, key: String, write: Write) -> Option<String> {
        if self.is_done(&key) || self.pending.iter().any(|p| p.key == key) {
            return None;
        }
        self.pending.push_back(Pending {
            key,
            write,
            tries: 0,
        });
        if self.pending.len() > KEEP_PENDING {
            return self.pending.pop_front().map(|p| p.key);
        }
        None
    }

    pub fn pending(&self) -> impl Iterator<Item = &Pending> {
        self.pending.iter()
    }

    /// The next writes to send, oldest first, at most [`PER_TURN`].
    pub fn batch(&self) -> Vec<Pending> {
        self.pending.iter().take(PER_TURN).cloned().collect()
    }

    /// Record how sending `key` went. Returns true when the write was
    /// dropped after a refusal.
    pub fn settle(&mut self, key: &str, outcome: &Outcome) -> bool {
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
                v
            }).collect::<Vec<_>>(),
        })
    }

    /// Carry on from a saved [`Outbox::to_json`]; anything unreadable
    /// starts empty.
    pub fn from_json(v: &Value) -> Outbox {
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
                o.offer(key.chars().take(400).collect(), write);
                if let Some(last) = o.pending.back_mut() {
                    last.tries = p["tries"]
                        .as_u64()
                        .and_then(|t| u32::try_from(t).ok())
                        .unwrap_or(0)
                        .min(MAX_TRIES);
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

    /// The `comment` call.
    pub fn comment(ticket: &str, body: &str, key: &str) -> Value {
        json!({"id": ticket, "body": body, "idempotency_key": idempotency_key(key)})
    }

    /// Whether an error reply means the ticket is not there (so retrying
    /// cannot help).
    pub fn gone(reply: &Value) -> bool {
        reply["error"]["code"] == "not_found"
    }
}
