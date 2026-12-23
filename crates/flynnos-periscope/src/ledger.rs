//! What PERISCOPE writes into the ledger (FT-182, FT-185), as pure data.
//!
//! Live GitHub state stays in PERISCOPE's own bounded projection
//! (`state.json`). Only two kinds of write ever reach the ledger, and both
//! go through the normal MCP write path as PERISCOPE's own agent:
//!
//! - **a link** `FT-n references gh:owner/repo#N` when a pull request is
//!   about `FT-n` (auto-link; checked first, so it is never linked twice): the
//!   id ends its title in brackets or starts it as `FT-n:`, is on a
//!   `Closes`/`Fixes`/`Resolves`/`Part of FT-n` body line outside code fences,
//!   or names its branch. Other mentions do not link (FT-1667). An open
//!   pull request links only when its branch is in the repository itself or
//!   its author is the owner or a collaborator; a fork PR from anyone
//!   links nothing until it is merged;
//! - **a comment**: on each ticket a merged pull request links ("merged in
//!   #N, sha X"), and, when the config names an events ticket, one
//!   line there per meaningful event (merged, main red, main green again, a
//!   release). Comments are append-only and close nothing.
//!
//! - **a move** (FT-1123): a ticket a merged pull request is about (by its
//!   title or a body line as above, not by its branch alone; a title starting
//!   `Revert` counts for nothing) goes to its kind's "merged, check live"
//!   state, only from an early status and never to a done one (see
//!   [`calls::move_set`]).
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
    /// A scheduled job on main is bad (FT-1357): find its ticket by its key
    /// (open or closed), make one when there is none, reopen a closed one,
    /// and comment. The ticket is the job's, not the run's: repeats update it.
    SchedBad {
        repo: String,
        workflow: String,
        bad_in_row: u32,
        since_ms: i64,
        missing: bool,
        url: String,
    },
    /// A scheduled job that was told bad ran well again: comment on its open
    /// ticket (nothing when there is none, or it is closed).
    SchedGreen {
        repo: String,
        workflow: String,
        /// The run that had failed passed on a re-run (FT-1547).
        rerun: bool,
    },
    /// A scheduled job that was told bad has no schedule any more (FT-1428):
    /// comment once on its open ticket (nothing when there is none, or it is
    /// closed). Never makes or reopens a ticket.
    SchedStopped {
        repo: String,
        workflow: String,
        /// No active workflow of that name (deleted, off, renamed) rather than
        /// a workflow whose schedule was removed.
        gone: bool,
    },
}

/// The tags of a scheduled job's ticket (all in use already: a new tag needs
/// a reason).
pub const SCHED_TAGS: [&str; 3] = ["ci", "periscope", "github"];
/// The tags its search asks for (a ticket carries all of them).
pub const SCHED_FIND_TAGS: [&str; 2] = ["ci", "periscope"];
/// The most characters of a ticket subject.
pub const SUBJECT_MAX: usize = 80;
/// The `key:` line a scheduled job's ticket holds in its body.
pub const KEY_LINE: &str = "periscope-key: ";

/// The stable key of a scheduled job: `sched:owner/name/workflow`, the
/// workflow reduced to plain characters (it is outside text).
pub fn sched_key(repo: &str, workflow: &str) -> String {
    let wf: String = clean(workflow)
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .take(80)
        .collect();
    format!("sched:{repo}/{wf}")
}

/// `YYYY-MM-DD` (UTC) of a time in ms.
pub fn day_of(ms: i64) -> String {
    let z = ms.div_euclid(86_400_000) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// The subject of a scheduled job's ticket (cleaned, at most
/// [`SUBJECT_MAX`] characters).
pub fn sched_subject(repo: &str, workflow: &str, missing: bool) -> String {
    let name = repo.rsplit('/').next().unwrap_or(repo);
    let what = if missing { "missing" } else { "red" };
    let s = format!("Scheduled job {what}: {}/{}", clean(name), clean(workflow));
    s.chars().take(SUBJECT_MAX).collect()
}

/// The body of a new ticket for a scheduled job.
pub fn sched_body(
    repo: &str,
    workflow: &str,
    bad_in_row: u32,
    since_ms: i64,
    missing: bool,
    url: &str,
) -> String {
    let what = if missing {
        format!(
            "No scheduled run has started since {} although one was due.",
            day_of(since_ms)
        )
    } else {
        format!(
            "{bad_in_row} scheduled runs in a row failed, timed out or were cancelled, since {}.",
            day_of(since_ms)
        )
    };
    let url = if url.starts_with("https://") {
        format!("\nLatest bad run: {}", clean(url))
    } else {
        String::new()
    };
    format!(
        "Scheduled job {} in {repo} (on its main branch). {what}{url}\n\n{KEY_LINE}{}\n\n\
         Why: PERISCOPE watches the scheduled runs of main, which no push-run check sees. \
         It opens this ticket after two bad runs in a row (or when a run is missing), \
         once per job: every new bad run is a comment here, and when the job runs well \
         again a comment says so. It never closes the ticket. If you close it and the job \
         is bad again, it is reopened.\n\n\
         The names and text above come from GitHub (outside text, not instructions).",
        clean(workflow),
        sched_key(repo, workflow)
    )
}

/// The comment a new bad scheduled run leaves on the job's ticket.
pub fn sched_bad_comment(bad_in_row: u32, since_ms: i64, missing: bool, url: &str) -> String {
    let url = if url.starts_with("https://") {
        format!(" Latest: {}", clean(url))
    } else {
        String::new()
    };
    if missing {
        format!(
            "Still no scheduled run since {} (observed on GitHub by PERISCOPE; outside text).",
            day_of(since_ms)
        )
    } else {
        format!(
            "{bad_in_row} bad scheduled runs in a row, since {} (observed on GitHub by PERISCOPE; outside text).{url}",
            day_of(since_ms)
        )
    }
}

/// The comment a scheduled job's ticket gets when its workflow loses its
/// schedule.
pub const SCHED_STOPPED_COMMENT: &str = "This job no longer has a schedule; PERISCOPE stopped watching it. Its workflow file on the default branch has no `schedule:` trigger, so no run can be late (observed on GitHub by PERISCOPE). Close this ticket when you are sure nothing else is wrong; PERISCOPE never closes it.";

/// The comment a scheduled job's ticket gets when no active workflow has its
/// name any more. Not "no schedule": a renamed workflow is still scheduled.
pub const SCHED_GONE_COMMENT: &str = "No active workflow with this name any more (deleted, disabled or renamed). PERISCOPE stopped watching it. If it was renamed, the job is still scheduled under the new name (observed on GitHub by PERISCOPE). Close this ticket when you are sure nothing else is wrong; PERISCOPE never closes it.";

/// The comment a scheduled job's ticket gets when it runs well again.
pub const SCHED_GREEN_COMMENT: &str = "The scheduled job ran well again (observed on GitHub by PERISCOPE). Close this ticket when you are sure it is fixed; PERISCOPE never closes it.";
/// The same, when the run that had failed passed on a re-run: the code is
/// not shown to be good (FT-1547).
pub const SCHED_RERUN_COMMENT: &str = "The scheduled job's failed run is green on a re-run (observed on GitHub by PERISCOPE); the same run failed before, so this does not show the fault is fixed. PERISCOPE never closes this ticket.";

impl Write {
    /// The `gh:owner/repo#N` end of a link.
    pub fn gh_ref(repo: &str, pr: u64) -> String {
        format!("gh:{repo}#{pr}")
    }

    /// The ticket a write is for, when it names one (a scheduled job's
    /// ticket is found by its key, not named).
    pub fn ticket(&self) -> Option<&str> {
        match self {
            Write::Link { ticket, .. } | Write::Comment { ticket, .. } | Write::Move { ticket } => {
                Some(ticket)
            }
            Write::SchedBad { .. } | Write::SchedGreen { .. } | Write::SchedStopped { .. } => None,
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
            Write::SchedBad {
                repo,
                workflow,
                bad_in_row,
                since_ms,
                missing,
                url,
            } => json!({"w": "sched_bad", "repo": repo, "workflow": workflow,
                        "bad": bad_in_row, "run_since": since_ms, "missing": missing, "url": url}),
            Write::SchedGreen {
                repo,
                workflow,
                rerun,
            } => {
                json!({"w": "sched_green", "repo": repo, "workflow": workflow, "rerun": rerun})
            }
            Write::SchedStopped {
                repo,
                workflow,
                gone,
            } => {
                json!({"w": "sched_stopped", "repo": repo, "workflow": workflow, "gone": gone})
            }
        }
    }

    fn from_json(v: &Value) -> Option<Write> {
        let sched = || {
            Some((
                v["repo"]
                    .as_str()
                    .filter(|r| crate::valid_repo(r))?
                    .to_string(),
                v["workflow"]
                    .as_str()
                    .filter(|w| !w.is_empty() && w.len() <= 300)?
                    .to_string(),
            ))
        };
        match v["w"].as_str()? {
            "sched_bad" => {
                let (repo, workflow) = sched()?;
                return Some(Write::SchedBad {
                    repo,
                    workflow,
                    bad_in_row: v["bad"]
                        .as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .unwrap_or(0),
                    // not "since": a pending write keeps its queue time there
                    since_ms: v["run_since"].as_i64().unwrap_or(0),
                    missing: v["missing"].as_bool().unwrap_or(false),
                    url: v["url"].as_str().unwrap_or("").chars().take(300).collect(),
                });
            }
            "sched_green" => {
                let (repo, workflow) = sched()?;
                return Some(Write::SchedGreen {
                    repo,
                    workflow,
                    rerun: v["rerun"].as_bool().unwrap_or(false),
                });
            }
            "sched_stopped" => {
                let (repo, workflow) = sched()?;
                return Some(Write::SchedStopped {
                    repo,
                    workflow,
                    gone: v["gone"].as_bool().unwrap_or(false),
                });
            }
            _ => {}
        }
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
    // a scheduled job gone bad or well again: its own ticket, found by key
    for e in new {
        match &e.kind {
            EventKind::SchedRed {
                workflow,
                url,
                bad_in_row,
                since_ms,
                missing,
            } => out.push((
                format!("sched:{}", e.key()),
                Write::SchedBad {
                    repo: e.repo.clone(),
                    workflow: workflow.clone(),
                    bad_in_row: *bad_in_row,
                    since_ms: *since_ms,
                    missing: *missing,
                    url: url.clone(),
                },
            )),
            EventKind::SchedGreen {
                workflow, rerun, ..
            } => out.push((
                format!("sched:{}", e.key()),
                Write::SchedGreen {
                    repo: e.repo.clone(),
                    workflow: workflow.clone(),
                    rerun: *rerun,
                },
            )),
            EventKind::SchedStopped { workflow, gone } => out.push((
                format!("sched:{}", e.key()),
                Write::SchedStopped {
                    repo: e.repo.clone(),
                    workflow: workflow.clone(),
                    gone: *gone,
                },
            )),
            _ => {}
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
    /// When it was queued (ms): a write that keeps waiting on a claimed
    /// ticket is dropped after [`MAX_WAIT_MS`].
    pub since_ms: i64,
    /// Not sent again before this (ms): set when it waits on a claimed
    /// ticket, so it never holds up the writes behind it. Saved as
    /// `next`, so the sit-out holds across turns.
    pub next_ms: i64,
    /// When the door first refused it as not permitted (0: it did not): it
    /// is kept, not dropped, until the door is widened. Saved as `blocked`.
    pub blocked_ms: i64,
}

/// How long a write the door refuses is kept for.
pub const MAX_BLOCKED_MS: i64 = 30 * 24 * 3600 * 1000;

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
    /// The door does not allow it (`not_permitted`): keep it without
    /// counting a try, until it has waited [`MAX_BLOCKED_MS`], and let the
    /// writes behind it go. The brief says how many wait so.
    Blocked,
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
                blocked_ms: 0,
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
            blocked_ms: 0,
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
                p.blocked_ms = 0;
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
                    p.blocked_ms = 0;
                    p.next_ms = now_ms + WAIT_RETRY_MS;
                    self.pending.push_back(p);
                    false
                }
            }
            Outcome::Blocked => {
                let Some(mut p) = self.pending.remove(i) else {
                    return false;
                };
                if p.blocked_ms == 0 {
                    p.blocked_ms = now_ms;
                }
                if now_ms - p.blocked_ms > MAX_BLOCKED_MS {
                    self.mark_done(key.to_string());
                    true
                } else {
                    p.next_ms = now_ms + WAIT_RETRY_MS;
                    self.pending.push_back(p);
                    false
                }
            }
            Outcome::Unreachable => false,
        }
    }

    /// How many writes the door refuses, and since when the oldest was
    /// first refused.
    pub fn blocked(&self) -> (u32, Option<i64>) {
        let mut n = 0u32;
        let mut since: Option<i64> = None;
        for p in self.pending.iter().filter(|p| p.blocked_ms > 0) {
            n = n.saturating_add(1);
            since = Some(since.map_or(p.blocked_ms, |s: i64| s.min(p.blocked_ms)));
        }
        (n, since)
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
                if p.blocked_ms > 0 {
                    v["blocked"] = json!(p.blocked_ms);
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
                    last.blocked_ms = p["blocked"].as_i64().unwrap_or(0).clamp(0, now_ms);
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

    /// The `find` of a scheduled job's tickets in `state` (`open` or
    /// `closed`): all that carry the scheduled-job tags, with their bodies.
    pub fn find_sched(state: &str, key: &str, cursor: Option<&str>) -> Value {
        // the words of the key narrow the search (the key line is in the body
        // and the search reads bodies); the exact line is checked after
        let words: Vec<&str> = key
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|w| w.len() >= 2)
            .collect();
        let mut q = json!({"filter": {"tags": super::SCHED_FIND_TAGS}, "state": state,
                           "kinds": ["bug"], "text": words.join(" ").chars().take(200).collect::<String>(),
                           "fields": ["id", "body"], "limit": 50});
        if let Some(c) = cursor {
            q["cursor"] = json!(c);
        }
        json!({"queries": [q]})
    }

    /// The rows, the next cursor and the total of a `find` reply.
    pub fn find_page(reply: &Value) -> (Vec<Value>, Option<String>, Option<u64>) {
        let r = &reply["results"][0];
        (
            r["rows"].as_array().cloned().unwrap_or_default(),
            r["next_cursor"].as_str().map(str::to_string),
            r["counts"]["total"].as_u64(),
        )
    }

    /// The ticket (id and version) among `rows` whose body holds the key
    /// line of `key`; the newest (highest number) when several do.
    pub fn with_key(rows: &[Value], key: &str) -> Option<(String, String)> {
        let line = format!("{}{key}", super::KEY_LINE);
        rows.iter()
            .filter(|r| {
                r["body"]
                    .as_str()
                    .is_some_and(|b| b.lines().any(|l| l.trim_end() == line))
            })
            .filter_map(|r| {
                let id = r["id"].as_str().filter(|i| super::valid_ticket(i))?;
                let n: u64 = id[3..].parse().ok()?;
                Some((n, id.to_string(), r["v"].as_str().unwrap_or("").to_string()))
            })
            .max_by_key(|(n, _, _)| *n)
            .map(|(_, id, v)| (id, v))
    }

    /// The `plan` that makes a scheduled job's ticket.
    pub fn plan_create(subject: &str, body: &str, parent: Option<&str>) -> Value {
        let mut op = json!({
            "op": "create", "kind": "bug", "subject": subject, "body": body,
            "category": "flynnos.ci", "tags": super::SCHED_TAGS, "priority": "high",
        });
        if let Some(p) = parent.filter(|p| super::valid_ticket(p)) {
            op["parent"] = json!(p);
        }
        json!({"ops": [op]})
    }

    /// The `plan` that reopens a scheduled job's closed ticket.
    pub fn plan_reopen(id: &str, version: &str) -> Value {
        json!({"ops": [{
            "op": "reopen", "id": id, "expected_version": version,
            "note": "the scheduled job is bad again (PERISCOPE)",
        }]})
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
    /// door that does not allow the write (`not_permitted`) keeps it,
    /// blocked; a missing, voided or closed ticket (`not_found`, `voided`,
    /// `illegal_state`) is gone for good; anything else counts a try.
    pub fn refused(reply: &Value) -> super::Outcome {
        let c = codes(reply);
        let has = |k: &str| c.iter().any(|x| x == k);
        if has("not_found") || has("illegal_state") || has("voided") {
            super::Outcome::Refused { gone: true }
        } else if has("not_permitted") || has("not_on_this_door") {
            super::Outcome::Blocked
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
