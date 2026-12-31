//! PERISCOPE core (orientation Stage 5): GitHub as observed facts.
//!
//! Agents should never need to check GitHub themselves. A small task on
//! ARCADE calls [`Periscope::poll`] about once a minute with a read-only
//! token behind an [`Http`] transport. Per repository it reads six REST
//! lists: open pull requests, recently updated pull requests (for merges),
//! main's own push runs (for main's colour), all recent runs (for the
//! queue), releases and main's scheduled runs (nightly jobs, FT-1357). Each carries its ETag, so an unchanged list costs a
//! `304` and no rate limit.
//!
//! What comes back is kept two ways:
//!
//! - **the projection** ([`RepoState`]): live state, replaced every poll,
//!   never authority and never chained;
//! - **events** ([`Event`]): the few meaningful changes worth a line in
//!   `brief` and a ledger record: a merge, main going red or green again, a
//!   release. Each event is emitted once ([`Periscope`] remembers what it has
//!   seen, and never reaches further back than its last good poll).
//!
//! [`closing_refs`] finds the `FT-n` tickets a pull request is about
//! (auto-link and move), and
//! [`Periscope::brief_section`] is the `github` block of `brief`. Titles are
//! outside text (RL-52): [`clean`] strips control characters and caps them,
//! and the block says where its text comes from.
//!
//! The crate does no I/O: the transport, the clock and the file the state is
//! saved to belong to the caller. Tests use synthetic repositories only.

use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, VecDeque};

/// How far back a repository's first poll may report events from.
pub const FIRST_LOOK_MS: i64 = 24 * 3600 * 1000;
/// Slack before the last good poll: events stamped up to this much earlier
/// (GitHub's clocks, slow merges) are still reported if not seen.
pub const SLACK_MS: i64 = 3600 * 1000;
/// Events kept for `brief` (oldest dropped first).
pub const KEEP_EVENTS: usize = 200;
/// A seen key is forgotten once its repository was read and nothing there
/// called for it for this long. A key still in GitHub's lists is sighted on
/// every poll, so it never expires, however many there are.
pub const SEEN_KEEP_MS: i64 = 30 * 24 * 3600 * 1000;
/// Backstop on seen keys (all repositories together), far above what
/// GitHub's lists can hold; the longest unsighted are dropped first.
pub const KEEP_SEEN: usize = 5000;
/// The most lines one `brief` section lists.
pub const BRIEF_LINES: usize = 10;
/// A workflow with no run on main for this long drops out of main's colour.
pub const WORKFLOW_GONE_MS: i64 = 14 * 24 * 3600 * 1000;
/// A scheduled job opens a ticket after this many bad runs in a row.
pub const SCHED_TICKET_AFTER: u32 = 2;
/// GitHub starts scheduled runs late, often by hours: a job is only called
/// missing once it is this much later than one and a half of its usual gaps.
pub const SCHED_SLACK_MS: i64 = 6 * 3600 * 1000;
/// A run cancelled this long (or less) after a newer run of the same
/// workflow was created counts as replaced by it, not as a failure.
pub const SUPERSEDE_SLACK_MS: i64 = 2 * 60 * 1000;
/// A scheduled job whose usual gap is longer than this is never judged
/// missing: too few runs to say when the next one is due.
pub const SCHED_MAX_PERIOD_MS: i64 = 8 * 24 * 3600 * 1000;
/// Scheduled workflows kept per repository.
pub const KEEP_SCHED: usize = 40;
/// Runs one page of the scheduled list holds: a list this long may have
/// crowded some workflow out of it, which is then read on its own.
pub const SCHED_PAGE: usize = 100;
/// The workflow list of a repository is read again, and a workflow that
/// the scheduled list left out is read on its own, at most this often.
pub const WF_REREAD_MS: i64 = 3_600_000;
/// A workflow list that failed to read is tried again after this long (the
/// hourly request cap counts the lists a poll reads, not a failing extra).
pub const WF_RETRY_MS: i64 = 30 * 60 * 1000;
/// The most workflows read on their own in one poll of one repository.
pub const WF_READS_PER_POLL: usize = 4;
/// The brief says PERISCOPE is not reading when its oldest good read is
/// older than this (it reads every minute; a rate-limit back-off ends at
/// fifteen).
pub const WATCHER_STALE_S: i64 = 1800;
/// Titles are outside text: at most this many characters reach `brief`.
pub const TITLE_CHARS: usize = 120;
/// The most unfinished runs of one repository whose jobs are read per poll
/// (newest first), within the poll's job budget.
pub const MAX_JOB_RUNS: usize = 5;
/// The most jobs kept per repository.
pub const MAX_JOBS: usize = 30;
/// The most open pull requests (newest first) and building jobs the Portal
/// lists per repository.
pub const PORTAL_PRS: usize = 50;
pub const PORTAL_JOBS: usize = 10;

/// Characters that can hide or disguise text: bidi controls, zero-width and
/// other default-ignorable characters (variation selectors and tag
/// characters can carry unseen instructions), line and paragraph separators.
fn invisible(c: char) -> bool {
    matches!(c,
        '\u{00ad}' | '\u{034f}' | '\u{061c}' | '\u{115f}'..='\u{1160}'
        | '\u{17b4}'..='\u{17b5}' | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}'
        | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{3164}'
        | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}'
        | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}'
        | '\u{e0000}'..='\u{e0fff}')
}

/// Outside text made safe to show on one line: control characters become
/// spaces, and it is cut to [`TITLE_CHARS`].
pub fn clean(text: &str) -> String {
    let t: String = text
        .chars()
        .map(|c| {
            if c.is_control() || invisible(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let t = t.trim();
    if t.chars().count() <= TITLE_CHARS {
        return t.to_string();
    }
    let mut cut: String = t.chars().take(TITLE_CHARS - 1).collect();
    cut.push('…');
    cut
}

/// An open pull request's title in a `brief` row, or, for an outside
/// author, only the fact that it is one.
fn name_pr(row: &mut Value, p: &Pr) {
    if p.titled {
        row["title"] = json!(clean(&p.title));
    } else {
        row["author"] = json!("outside");
    }
}

/// `owner/name` as GitHub allows it: an owner of letters, digits and inner
/// hyphens (up to 39), a name of letters, digits, `.`, `_`, `-` (up to 100,
/// not `.`, and no `..` anywhere). Used for the config and for every saved
/// file read back, so a repository name is always safe in a request path.
pub fn valid_repo(s: &str) -> bool {
    if s.contains("..") {
        return false;
    }
    let Some((owner, name)) = s.split_once('/') else {
        return false;
    };
    let owner_ok = valid_owner(owner);
    let name_ok = !name.is_empty()
        && name.len() <= 100
        && name != "."
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    owner_ok && name_ok
}

/// A GitHub owner (user or organisation login): letters, digits and inner
/// hyphens, up to 39.
pub fn valid_owner(owner: &str) -> bool {
    !owner.is_empty()
        && owner.len() <= 39
        && !owner.starts_with('-')
        && !owner.ends_with('-')
        && owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// The owner part of `owner/name`.
pub fn owner_of(repo: &str) -> &str {
    repo.split_once('/').map_or(repo, |(o, _)| o)
}

/// A team name: letters, digits, `.`, `_`, `-`, up to 32.
pub fn valid_team(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 32
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// The most repositories a saved file may name (the config allows 20).
pub const MAX_SAVED_REPOS: usize = 100;

/// One repository to watch.
#[derive(Clone, Debug, PartialEq)]
pub struct RepoCfg {
    /// `owner/name`.
    pub repo: String,
    /// Which team works there (for "the other team's open PRs").
    pub team: String,
    /// The default branch, whose CI colour counts.
    pub main: String,
}

impl RepoCfg {
    pub fn new(repo: &str, team: &str) -> RepoCfg {
        RepoCfg {
            repo: repo.to_string(),
            team: team.to_string(),
            main: "main".to_string(),
        }
    }

    /// The short name (`flynnos` for `org/flynnos`).
    pub fn name(&self) -> &str {
        self.repo.rsplit('/').next().unwrap_or(&self.repo)
    }

    /// The jobs of one run (read only for unfinished runs).
    pub fn jobs_path(&self, run_id: u64) -> String {
        format!(
            "/repos/{}/actions/runs/{run_id}/jobs?per_page=30",
            self.repo
        )
    }

    /// The scheduled runs of the default branch (FT-1357): the sixth list a
    /// poll reads. Scheduled runs are never push runs, so the push list never
    /// shows them. One call, read with an ETag like the others.
    pub fn sched_path(&self) -> String {
        format!(
            "/repos/{}/actions/runs?branch={}&event=schedule&per_page=100",
            self.repo, self.main
        )
    }

    /// The workflows of the repository (FT-1357): which are deleted or
    /// switched off, so a renamed or removed one is not called missing. Read
    /// at most hourly, with an ETag.
    pub fn workflows_path(&self) -> String {
        format!("/repos/{}/actions/workflows?per_page=100", self.repo)
    }

    /// The workflow file `path` on the default branch (FT-1428): read to see
    /// whether the workflow still has a `schedule:` trigger. `path` must have
    /// passed [`workflow_file_path`].
    pub fn contents_path(&self, path: &str) -> String {
        format!("/repos/{}/contents/{path}?ref={}", self.repo, self.main)
    }

    /// The scheduled runs of one workflow, for a workflow the full
    /// [`RepoCfg::sched_path`] list left out.
    pub fn wf_runs_path(&self, id: u64) -> String {
        format!(
            "/repos/{}/actions/workflows/{id}/runs?branch={}&event=schedule&per_page=20",
            self.repo, self.main
        )
    }

    /// The first five lists one poll reads, in order (the sixth is [`RepoCfg::sched_path`]).
    pub fn paths(&self) -> [String; 5] {
        let r = &self.repo;
        [
            format!("/repos/{r}/pulls?state=open&per_page=100"),
            format!("/repos/{r}/pulls?state=closed&sort=updated&direction=desc&per_page=30"),
            format!(
                "/repos/{r}/actions/runs?branch={}&event=push&per_page=30",
                self.main
            ),
            format!("/repos/{r}/actions/runs?per_page=30"),
            format!("/repos/{r}/releases?per_page=5"),
        ]
    }

    /// The check runs of one commit, the latest of each.
    pub fn check_runs_path(&self, sha: &str) -> String {
        format!("/repos/{}/commits/{sha}/check-runs?per_page=100", self.repo)
    }

    /// The reviews of one pull request, oldest first.
    pub fn reviews_path(&self, n: u64) -> String {
        format!("/repos/{}/pulls/{n}/reviews?per_page=100", self.repo)
    }
}

/// A transport reply.
#[derive(Clone, Debug, PartialEq)]
pub struct Resp {
    pub status: u16,
    pub etag: Option<String>,
    pub body: String,
    /// The `Retry-After` header in whole seconds, when the reply had one.
    pub retry_after_s: Option<u64>,
}

/// The caller's HTTP: GET `path` (from `/repos/…`) on the GitHub API with
/// `If-None-Match: etag` when given.
pub trait Http {
    fn get(&mut self, path: &str, etag: Option<&str>) -> Result<Resp, String>;
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pr {
    pub number: u64,
    pub title: String,
    pub author: String,
    pub branch: String,
    /// The head commit: hex only, `None` when GitHub did not say.
    pub head_sha: Option<String>,
    pub draft: bool,
    /// `open`, `merged` or `closed`.
    pub state: &'static str,
    pub updated_ms: i64,
    /// When it was opened (0 when GitHub did not say).
    pub created_ms: i64,
    pub merged_ms: Option<i64>,
    /// The `FT-n` tickets this pull request links to: `closes` and those its
    /// branch is named for.
    pub refs: Vec<String>,
    /// The subset of `refs` that may move a ticket when this merges (see
    /// [`closing_refs`]). A passing mention neither links nor moves.
    pub closes: Vec<String>,
    /// The commit a merge made on the base branch (GitHub's
    /// `merge_commit_sha`; for a squash merge, the squash commit): hex only.
    pub merge_sha: Option<String>,
    /// Whether its branch lives in the repository itself, or its author is
    /// the owner or a collaborator: only then may an open pull
    /// request link tickets (anyone can open a fork PR naming FT-n).
    pub trusted: bool,
    /// Whether `brief` may show its title (FT-1552): the branch lives in the
    /// repository itself, or the author is the owner. Anyone else's title is
    /// text a stranger chose, and is left out of what agents read.
    pub titled: bool,
}

/// GitHub's `author_association` values that can write to the repository.
fn trusted_author(assoc: &str) -> bool {
    // not MEMBER: an organisation member need not have write access here
    matches!(assoc, "OWNER" | "COLLABORATOR")
}

#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub id: u64,
    pub workflow: String,
    /// GitHub's number of the workflow (0 when it did not say).
    pub workflow_id: u64,
    pub branch: String,
    /// `push`, `pull_request`, `schedule`, …
    pub event: String,
    /// The repository the run's code came from (`owner/name`).
    pub head_repo: String,
    /// `queued`, `in_progress`, `completed`, …
    pub status: String,
    pub conclusion: Option<String>,
    pub created_ms: i64,
    pub updated_ms: i64,
    pub url: String,
    /// The commit it ran on (empty when GitHub did not say).
    pub head_sha: String,
    /// 1 for the first run, more for a re-run.
    pub attempt: u64,
}

/// One job of an unfinished run: what is building, and on which runner.
#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    pub run_id: u64,
    pub workflow: String,
    pub branch: String,
    pub name: String,
    /// `queued`, `in_progress`, `waiting`, `completed`, …
    pub status: String,
    /// The runner it was given (empty while queued).
    pub runner: String,
    /// The runner labels it asked for (`ubuntu-latest`, `self-hosted`, …).
    pub labels: Vec<String>,
    pub started_ms: Option<i64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub tag: String,
    pub published_ms: i64,
}

/// The live projection of one repository.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RepoState {
    /// Open pull requests (all of them, up to 100).
    pub open: Vec<Pr>,
    /// Recently updated closed pull requests (merged or not).
    pub closed: Vec<Pr>,
    /// Main's own push runs, newest first.
    pub main_runs: Vec<Run>,
    /// All recent runs, for the queue.
    pub runs: Vec<Run>,
    pub releases: Vec<Release>,
    /// Main's finished push runs, the part of `main_runs` that is saved.
    pub main_done: Vec<MainRun>,
    /// Open pull request number -> what was read of its head commit.
    pub pr_facts: BTreeMap<u64, PrFacts>,
    /// The jobs of the newest unfinished runs (as far as the job budget
    /// reached): live state only.
    pub jobs: Vec<Job>,
    /// Whether `jobs` is the complete picture: the jobs of every unfinished
    /// run were read in the last full poll (none skipped for the job budget
    /// or the run cap, none failed, none cut). When false, an empty or short
    /// `jobs` means "not read", never "nothing is running".
    pub jobs_read: bool,
    /// When the last poll that read everything finished.
    pub polled_ms: Option<i64>,
    /// The last poll's problem, if it had one.
    pub error: Option<String>,
}

/// How many merged-and-not-yet-checked tickets are tracked (oldest dropped).
pub const KEEP_TRACKS: usize = 100;
/// The most compare calls one deploy check makes.
pub const MAX_COMPARES: usize = 10;
/// A tracked merge is forgotten this long after it was seen (live or not).
pub const TRACK_KEEP_MS: i64 = 30 * 24 * 3600 * 1000;

/// A ticket a merged pull request named, followed until the deployed build
/// holds the merge (Bosun, FT-1123). Closing the ticket after the live check
/// is for an agent or Flynn: the brief's `check_live` lists the live ones
/// that are still open.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub ticket: String,
    pub repo: String,
    pub pr: u64,
    /// The merge commit.
    pub sha: String,
    pub merged_ms: i64,
    /// When the deployed build was seen to hold the merge.
    pub live_ms: Option<i64>,
    /// The deployed commit that showed it (or the one last compared).
    pub deployed: Option<String>,
}

/// An open pull request must be this old before it can be called stale.
pub const STALE_PR_MS: i64 = 24 * 3600 * 1000;
/// A pull request's merge state is read again after this long.
pub const MERGE_STATE_MS: i64 = 15 * 60 * 1000;
/// A pull request whose merge state came back `unknown` (GitHub still
/// computing it) is read again after this long, not on every poll.
pub const MERGE_UNKNOWN_MS: i64 = 30 * 60 * 1000;
/// The most merge states read per repository per poll.
pub const MERGE_READS: usize = 5;

/// The merge state of a pull request in a `GET /repos/{r}/pulls/{n}` reply:
/// `dirty` (conflicts with the base), `behind`, `clean`, `blocked`,
/// `unstable`, `has_hooks`, `draft`. `None` while GitHub still computes it
/// (`unknown`, or no value).
pub fn parse_merge_state(body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    let s = v["mergeable_state"].as_str()?;
    (s != "unknown"
        && !s.is_empty()
        && s.len() <= 16
        && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'))
    .then(|| s.to_string())
}

/// The deployed commit in an `arcade-build` stamp (`<sha> <epoch>`), when it
/// reads as one.
pub fn parse_stamp(text: &str) -> Option<String> {
    let sha = text.split_whitespace().next()?;
    valid_sha(sha).then(|| sha.to_ascii_lowercase())
}

/// Whether a `GET /repos/{r}/compare/{merge}...{deployed}` reply says the
/// merge is in the deployed build (`deployed` is ahead of it, or equal).
pub fn compare_holds(body: &str) -> Option<bool> {
    let v: Value = serde_json::from_str(body).ok()?;
    match v["status"].as_str()? {
        "ahead" | "identical" => Some(true),
        _ => Some(false),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum EventKind {
    Merged {
        pr: u64,
        title: String,
        refs: Vec<String>,
        /// The tickets this merge may move (see [`closing_refs`]).
        closes: Vec<String>,
        /// The merge commit, when GitHub named one.
        sha: Option<String>,
    },
    MainRed {
        workflow: String,
        url: String,
    },
    MainGreen {
        workflow: String,
        /// The run that turned it green (0: not known).
        run: u64,
        /// The same run had been red: a re-run passed, which says less than
        /// a new run passing (FT-1547).
        rerun: bool,
    },
    /// A scheduled job on main is bad: its last `bad_in_row` runs failed,
    /// timed out or were cancelled (since `since_ms`), or no run came when
    /// one was due (`missing`). Told for each new bad run once it has
    /// [`SCHED_TICKET_AFTER`] in a row, and once per stretch of missing.
    SchedRed {
        workflow: String,
        url: String,
        bad_in_row: u32,
        since_ms: i64,
        missing: bool,
    },
    /// A scheduled job that was told bad ran well again.
    SchedGreen {
        workflow: String,
        /// The run that passed (0: not known).
        run: u64,
        /// The same run had failed before: it passed on a re-run (FT-1547).
        rerun: bool,
    },
    /// A scheduled job that was told bad no longer has a schedule: its
    /// workflow file on the default branch has no `schedule:` trigger, so
    /// there is no run to be late for (FT-1428). Told once; PERISCOPE stops
    /// watching the job.
    ///
    /// `gone`: there is no active workflow of that name any more (deleted,
    /// switched off, or renamed), which is not the same as a workflow whose
    /// schedule was removed: a renamed one is still scheduled under its new
    /// name.
    SchedStopped {
        workflow: String,
        gone: bool,
    },
    Release {
        tag: String,
    },
}

/// One meaningful change.
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub repo: String,
    pub team: String,
    /// When it happened on GitHub (ms).
    pub at_ms: i64,
    /// When PERISCOPE noticed it (ms): what "since you looked" compares, so
    /// poll lag never hides an event.
    pub seen_ms: i64,
    pub kind: EventKind,
}

impl Event {
    /// The plain line `brief` shows (titles cleaned).
    pub fn line(&self) -> String {
        let name = clean(self.repo.rsplit('/').next().unwrap_or(&self.repo));
        match &self.kind {
            EventKind::Merged { pr, title, .. } => {
                format!(
                    "PR #{pr} merged in {name} ({}): {}",
                    clean(&self.team),
                    clean(title)
                )
            }
            EventKind::MainRed { workflow, .. } => {
                format!("CI red on {name}'s main ({})", clean(workflow))
            }
            EventKind::MainGreen {
                workflow, rerun, ..
            } => {
                if *rerun {
                    format!(
                        "CI green on a re-run on {name}'s main ({}): the same run was red before",
                        clean(workflow)
                    )
                } else {
                    format!("CI green again on {name}'s main ({})", clean(workflow))
                }
            }
            EventKind::SchedRed {
                workflow,
                bad_in_row,
                missing,
                ..
            } => {
                if *missing {
                    format!(
                        "Scheduled job {} on {name}'s main did not run when due",
                        clean(workflow)
                    )
                } else {
                    format!(
                        "Scheduled job {} on {name}'s main: {bad_in_row} bad runs in a row",
                        clean(workflow)
                    )
                }
            }
            EventKind::SchedGreen {
                workflow, rerun, ..
            } => {
                if *rerun {
                    format!(
                        "Scheduled job {} on {name}'s main: green on a re-run (the same run failed before)",
                        clean(workflow)
                    )
                } else {
                    format!(
                        "Scheduled job {} on {name}'s main is running well again",
                        clean(workflow)
                    )
                }
            }
            EventKind::SchedStopped { workflow, gone } => {
                if *gone {
                    format!(
                        "Scheduled job {} on {name}'s main: no active workflow with this name any more; PERISCOPE stopped watching it",
                        clean(workflow)
                    )
                } else {
                    format!(
                        "Scheduled job {} on {name}'s main no longer has a schedule; PERISCOPE stopped watching it",
                        clean(workflow)
                    )
                }
            }
            EventKind::Release { tag } => format!("{name} released {}", clean(tag)),
        }
    }

    /// A stable key: the same change always has the same key.
    pub fn key(&self) -> String {
        match &self.kind {
            EventKind::Merged { pr, .. } => format!("{}#{pr}:merged", self.repo),
            EventKind::MainRed { workflow, .. } => {
                format!("{}:{workflow}:red@{}", self.repo, self.at_ms)
            }
            // by the run, so one run is told green once, however often it
            // is re-run
            EventKind::MainGreen { workflow, run, .. } => match run {
                0 => format!("{}:{workflow}:green@{}", self.repo, self.at_ms),
                id => format!("{}:{workflow}:green#{id}", self.repo),
            },
            EventKind::SchedRed {
                workflow, missing, ..
            } => format!(
                "{}:{workflow}:sched_{}@{}",
                self.repo,
                if *missing { "missing" } else { "red" },
                self.at_ms
            ),
            EventKind::SchedGreen { workflow, run, .. } => match run {
                0 => format!("{}:{workflow}:sched_green@{}", self.repo, self.at_ms),
                id => format!("{}:{workflow}:sched_green#{id}", self.repo),
            },
            EventKind::SchedStopped { workflow, gone } => format!(
                "{}:{workflow}:sched_{}@{}",
                self.repo,
                if *gone { "gone" } else { "stopped" },
                self.at_ms
            ),
            EventKind::Release { tag } => format!("{}@{tag}", self.repo),
        }
    }

    pub fn to_json(&self) -> Value {
        let mut v = json!({"repo": self.repo, "team": self.team, "at": self.at_ms,
                           "seen": self.seen_ms, "line": self.line(), "key": self.key()});
        match &self.kind {
            EventKind::Merged {
                pr,
                title,
                refs,
                closes,
                sha,
            } => {
                v["kind"] = json!("merged");
                v["pr"] = json!(pr);
                v["title"] = json!(title);
                v["refs"] = json!(refs);
                v["closes"] = json!(closes);
                if let Some(sha) = sha {
                    v["sha"] = json!(sha);
                }
            }
            EventKind::MainRed { workflow, url } => {
                v["kind"] = json!("main_red");
                v["workflow"] = json!(workflow);
                v["url"] = json!(url);
            }
            EventKind::MainGreen {
                workflow,
                run,
                rerun,
            } => {
                v["kind"] = json!("main_green");
                v["workflow"] = json!(workflow);
                v["run"] = json!(run);
                v["rerun"] = json!(rerun);
            }
            EventKind::SchedRed {
                workflow,
                url,
                bad_in_row,
                since_ms,
                missing,
            } => {
                v["kind"] = json!("sched_red");
                v["workflow"] = json!(workflow);
                v["url"] = json!(url);
                v["bad"] = json!(bad_in_row);
                v["since"] = json!(since_ms);
                v["missing"] = json!(missing);
            }
            EventKind::SchedGreen {
                workflow,
                run,
                rerun,
            } => {
                v["kind"] = json!("sched_green");
                v["workflow"] = json!(workflow);
                v["run"] = json!(run);
                v["rerun"] = json!(rerun);
            }
            EventKind::SchedStopped { workflow, gone } => {
                v["kind"] = json!("sched_stopped");
                v["workflow"] = json!(workflow);
                v["gone"] = json!(gone);
            }
            EventKind::Release { tag } => {
                v["kind"] = json!("release");
                v["tag"] = json!(tag);
            }
        }
        v
    }

    pub fn from_json(v: &Value) -> Option<Event> {
        let s = |k: &str| v[k].as_str().map(str::to_string);
        let kind = match v["kind"].as_str()? {
            "merged" => EventKind::Merged {
                pr: v["pr"].as_u64()?,
                title: s("title")?,
                refs: strings(&v["refs"]),
                // an event saved before this field moves nothing
                closes: strings(&v["closes"]),
                sha: v["sha"]
                    .as_str()
                    .filter(|s| valid_sha(s))
                    .map(str::to_string),
            },
            "main_red" => EventKind::MainRed {
                workflow: s("workflow")?,
                url: s("url").unwrap_or_default(),
            },
            "main_green" => EventKind::MainGreen {
                workflow: s("workflow")?,
                run: v["run"].as_u64().unwrap_or(0),
                rerun: v["rerun"].as_bool().unwrap_or(false),
            },
            "sched_red" => EventKind::SchedRed {
                workflow: s("workflow")?,
                url: s("url").unwrap_or_default(),
                bad_in_row: v["bad"]
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .unwrap_or(0),
                since_ms: v["since"].as_i64().unwrap_or(0),
                missing: v["missing"].as_bool().unwrap_or(false),
            },
            "sched_green" => EventKind::SchedGreen {
                workflow: s("workflow")?,
                run: v["run"].as_u64().unwrap_or(0),
                rerun: v["rerun"].as_bool().unwrap_or(false),
            },
            "sched_stopped" => EventKind::SchedStopped {
                workflow: s("workflow")?,
                gone: v["gone"].as_bool().unwrap_or(false),
            },
            "release" => EventKind::Release { tag: s("tag")? },
            _ => return None,
        };
        let at_ms = v["at"].as_i64()?;
        Some(Event {
            repo: s("repo")?,
            team: s("team")?,
            at_ms,
            seen_ms: v["seen"].as_i64().unwrap_or(at_ms),
            kind,
        })
    }
}

/// A commit id fit to keep from outside text: 7 to 40 hex digits.
pub fn valid_sha(s: &str) -> bool {
    (7..=40).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A branch name fit to keep from a saved file: visible ASCII, short.
fn valid_branch(m: &str) -> bool {
    !m.is_empty()
        && m.len() <= 100
        && m.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/'))
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r.as_str().map(str::to_string))
        .collect()
}

/// `2026-12-09T17:42:09Z` (or with `.sss`, or `+00:00`) as ms since the epoch.
pub fn parse_time(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' {
        return None;
    }
    let n = |r: std::ops::Range<usize>| -> Option<i64> { s.get(r)?.parse().ok() };
    let (y, mo, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let (h, mi, sec) = (n(11..13)?, n(14..16)?, n(17..19)?);
    let rest = &s[19..];
    let rest = rest
        .strip_prefix('.')
        .map_or(rest, |r| r.trim_start_matches(|c: char| c.is_ascii_digit()));
    if rest != "Z" && rest != "+00:00" {
        return None;
    }
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let month_days = [
        31,
        28 + i64::from(leap),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if !(1..=12).contains(&mo) || d < 1 || h > 23 || mi > 59 || sec > 60 {
        return None;
    }
    if d > month_days[usize::try_from(mo - 1).ok()?] {
        return None;
    }
    // days from civil (Howard Hinnant)
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let mp = (mo + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(((days * 24 + h) * 60 + mi) * 60_000 + sec * 1000)
}

/// The `FT-n` ticket ids named in `text`, in any letter case, in order,
/// without repeats. `FT-12` and `ft-12` count; `XFT-12`, `FT-` and `FT-12a`
/// do not.
pub fn ft_refs(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let b = text.as_bytes();
    let lower = text.to_ascii_lowercase();
    let mut i = 0;
    while let Some(off) = lower[i..].find("ft-") {
        let at = i + off;
        i = at + 3;
        if at > 0 && (b[at - 1].is_ascii_alphanumeric() || b[at - 1] == b'_') {
            continue;
        }
        let digits = text[i..].bytes().take_while(u8::is_ascii_digit).count();
        let end = i + digits;
        if digits == 0 || digits > 9 {
            continue;
        }
        if end < b.len() && (b[end].is_ascii_alphanumeric() || b[end] == b'_') {
            continue;
        }
        let id = format!("FT-{}", text[i..end].trim_start_matches('0'));
        if id != "FT-" && !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

fn add_ids(out: &mut Vec<String>, ids: Vec<String>) {
    for id in ids {
        if !out.contains(&id) {
            out.push(id);
        }
    }
}

/// The ticket id a single token is (`FT-5`, `ft-5:`), if it is one.
fn id_token(tok: &str) -> Option<String> {
    let tok = tok.trim_end_matches(['.', ':', ';']);
    if !tok.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("ft-")) {
        return None;
    }
    match ft_refs(tok).as_slice() {
        [id] => Some(id.clone()),
        _ => None,
    }
}

/// What follows a `Close(s|d)`, `Fix(es|ed)`, `Resolve(s|d)` or `Part of`
/// (an optional colon) that `text` starts with.
fn after_closing_word(text: &str) -> Option<&str> {
    let (word, rest) = text.split_once(char::is_whitespace)?;
    match word.trim_end_matches(':').to_ascii_lowercase().as_str() {
        "close" | "closes" | "closed" | "fix" | "fixes" | "fixed" | "resolve" | "resolves"
        | "resolved" => Some(rest),
        "part" => {
            let (of, after) = rest.trim_start().split_once(char::is_whitespace)?;
            of.trim_end_matches(':')
                .eq_ignore_ascii_case("of")
                .then_some(after)
        }
        _ => None,
    }
}

/// The ids of a line that starts (after a list marker) with a closing word
/// ([`after_closing_word`]) and then ids split by commas, `and` or `&`, each
/// with an optional remark in brackets. A full stop or semicolon ends the
/// list; only another closing word carries on after it.
fn line_ids(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let l = line.trim().trim_start_matches(['-', '*', '>']).trim_start();
    let Some(mut rest) = after_closing_word(l) else {
        return out;
    };
    let mut ended = false;
    loop {
        rest = rest.trim_start_matches([',', ' ', '\t', '&']);
        if rest.is_empty() {
            break;
        }
        if let Some(remark) = rest.strip_prefix('(') {
            let Some((_, after)) = remark.split_once(')') else {
                break;
            };
            let stop = after.strip_prefix(['.', ';']);
            ended |= stop.is_some();
            rest = stop.unwrap_or(after);
            continue;
        }
        if ended {
            let Some(after) = after_closing_word(rest) else {
                break;
            };
            rest = after;
            ended = false;
            continue;
        }
        let end = rest.find([',', ' ', '\t', '&', '(']).unwrap_or(rest.len());
        let (tok, after) = rest.split_at(end);
        rest = after;
        if tok.eq_ignore_ascii_case("and") {
            continue;
        }
        let Some(id) = id_token(tok) else { break };
        add_ids(&mut out, vec![id]);
        ended = tok.ends_with(['.', ';']);
    }
    out
}

/// The ids a title is about: a leading `FT-n:` (or `FT-a, FT-b:`), a leading
/// closing word, and the ids in the bracket groups it ends with
/// (`(FT-1, FT-2) (#9)`).
/// A title that starts with `Revert` names none.
fn title_ids(title: &str) -> Vec<String> {
    let title = title.trim();
    let mut out = Vec::new();
    if title
        .get(..6)
        .is_some_and(|w| w.eq_ignore_ascii_case("revert"))
    {
        return out;
    }
    if let Some((head, _)) = title.split_once(':') {
        let ids: Option<Vec<String>> = head
            .split([',', ' ', '&'])
            .filter(|t| !t.is_empty() && !t.eq_ignore_ascii_case("and"))
            .map(id_token)
            .collect();
        add_ids(&mut out, ids.unwrap_or_default());
    }
    add_ids(&mut out, line_ids(title));
    let mut t = title.trim_end_matches([' ', '.']);
    let mut groups = Vec::new();
    while let Some(cut) = t.strip_suffix(')') {
        let Some(open) = cut.rfind('(') else { break };
        let inner = cut[open + 1..].trim();
        // the `(#12)` a squash merge adds is stepped over
        let pr_number = inner
            .strip_prefix('#')
            .is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()));
        if !pr_number {
            // other words may sit beside the ids: `(Codex C8, FT-1035)`
            let ids = ft_refs(inner);
            if ids.is_empty() {
                break;
            }
            groups.push(ids);
        }
        t = cut[..open].trim_end();
    }
    for ids in groups.into_iter().rev() {
        add_ids(&mut out, ids);
    }
    out
}

/// The `FT-n` ids a pull request is about, which link it and, once it is
/// merged, may move the ticket: those [`title_ids`] finds in its title, and
/// those on a body line [`line_ids`] reads, outside code fences. Any other
/// mention counts for nothing (FT-1667).
pub fn closing_refs(title: &str, body: &str) -> Vec<String> {
    let mut out = title_ids(title);
    // the mark and length of the code fence we are inside
    let mut fence: Option<(char, usize)> = None;
    for line in body.lines() {
        let t = line.trim().trim_start_matches(['>', '-', '*', ' ']);
        let mark = t.chars().next().filter(|c| matches!(c, '`' | '~'));
        if let Some(c) = mark {
            let n = t.chars().take_while(|x| *x == c).count();
            // marks are one byte, so `n` is also where the rest starts
            let rest = &t[n..];
            match fence {
                None if n >= 3 && !(c == '`' && rest.contains('`')) => {
                    fence = Some((c, n));
                    continue;
                }
                Some((open, len)) if c == open && n >= len && rest.trim().is_empty() => {
                    fence = None;
                    continue;
                }
                _ => {}
            }
        }
        if fence.is_none() {
            add_ids(&mut out, line_ids(line));
        }
    }
    out
}

fn str_of(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or("").to_string()
}

fn time_of(v: &Value, k: &str) -> Option<i64> {
    v[k].as_str().and_then(parse_time)
}

/// The pull requests in a `GET /repos/{r}/pulls` reply.
pub fn parse_pulls(body: &str) -> Result<Vec<Pr>, String> {
    let v: Value = serde_json::from_str(body).map_err(|e| format!("pulls: {e}"))?;
    let arr = v.as_array().ok_or("pulls: not a list")?;
    Ok(arr
        .iter()
        .filter_map(|p| {
            let merged_ms = time_of(p, "merged_at");
            let state = match (p["state"].as_str()?, merged_ms) {
                (_, Some(_)) => "merged",
                ("open", None) => "open",
                _ => "closed",
            };
            let title = str_of(p, "title");
            let branch = p["head"]["ref"].as_str().unwrap_or("").to_string();
            let body = str_of(p, "body");
            let closes = closing_refs(&title, &body);
            // a branch named for a ticket links it but never moves it
            let mut refs = closes.clone();
            add_ids(&mut refs, ft_refs(&branch));
            let base = p["base"]["repo"]["full_name"].as_str().unwrap_or("");
            let head = p["head"]["repo"]["full_name"].as_str().unwrap_or("");
            let own = !base.is_empty() && head.eq_ignore_ascii_case(base);
            let assoc = p["author_association"].as_str().unwrap_or("");
            let trusted = own || trusted_author(assoc);
            let titled = own || assoc == "OWNER";
            Some(Pr {
                number: p["number"].as_u64()?,
                title,
                author: p["user"]["login"].as_str().unwrap_or("").to_string(),
                branch,
                head_sha: p["head"]["sha"]
                    .as_str()
                    .filter(|s| valid_sha(s))
                    .map(str::to_string),
                draft: p["draft"].as_bool().unwrap_or(false),
                state,
                updated_ms: time_of(p, "updated_at").unwrap_or(0),
                created_ms: time_of(p, "created_at").unwrap_or(0),
                merged_ms,
                refs,
                closes,
                merge_sha: p["merge_commit_sha"]
                    .as_str()
                    .filter(|s| valid_sha(s))
                    .map(str::to_string),
                trusted,
                titled,
            })
        })
        .collect())
}

/// The runs in a `GET /repos/{r}/actions/runs` reply.
pub fn parse_runs(body: &str) -> Result<Vec<Run>, String> {
    let v: Value = serde_json::from_str(body).map_err(|e| format!("runs: {e}"))?;
    let arr = v["workflow_runs"]
        .as_array()
        .ok_or("runs: no workflow_runs")?;
    Ok(arr
        .iter()
        .filter_map(|r| {
            Some(Run {
                id: r["id"].as_u64()?,
                workflow: r["name"]
                    .as_str()
                    .filter(|n| !n.is_empty())
                    .or_else(|| r["path"].as_str())
                    .unwrap_or("workflow")
                    .to_string(),
                workflow_id: r["workflow_id"].as_u64().unwrap_or(0),
                branch: str_of(r, "head_branch"),
                event: str_of(r, "event"),
                head_repo: r["head_repository"]["full_name"]
                    .as_str()
                    .unwrap_or("")
                    .to_string(),
                status: str_of(r, "status"),
                conclusion: r["conclusion"].as_str().map(str::to_string),
                created_ms: time_of(r, "created_at").unwrap_or(0),
                updated_ms: time_of(r, "updated_at").unwrap_or(0),
                url: str_of(r, "html_url"),
                head_sha: str_of(r, "head_sha"),
                attempt: r["run_attempt"].as_u64().unwrap_or(1),
            })
        })
        .collect())
}

/// One workflow of a repository as GitHub lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Wf {
    pub id: u64,
    pub name: String,
    /// `active`, `deleted`, `disabled_manually`, `disabled_inactivity`,
    /// `disabled_fork`.
    pub state: String,
    /// The workflow file's path in the repository (`.github/workflows/x.yml`),
    /// empty when GitHub did not say.
    pub path: String,
}

/// The workflows in a `GET /repos/{r}/actions/workflows` reply, and
/// whether the list holds them all.
pub fn parse_workflows(body: &str) -> Result<(Vec<Wf>, bool), String> {
    let v: Value = serde_json::from_str(body).map_err(|e| format!("workflows: {e}"))?;
    let arr = v["workflows"].as_array().ok_or("workflows: no workflows")?;
    let items: Vec<Wf> = arr
        .iter()
        .filter_map(|w| {
            Some(Wf {
                id: w["id"].as_u64()?,
                name: w["name"]
                    .as_str()
                    .filter(|n| !n.is_empty())
                    .or_else(|| w["path"].as_str())?
                    .to_string(),
                state: str_of(w, "state"),
                path: str_of(w, "path"),
            })
        })
        .collect();
    let complete = v["total_count"]
        .as_u64()
        .is_some_and(|t| t <= items.len() as u64);
    Ok((items, complete))
}

/// A workflow file path fit to put in a request (FT-1428): under
/// `.github/workflows/`, a `.yml` or `.yaml` file, plain characters only. The
/// path comes from GitHub's list (outside text), so anything else is not read.
pub fn workflow_file_path(path: &str) -> Option<&str> {
    let ok = path.starts_with(".github/workflows/")
        && path.len() <= 200
        && (path.ends_with(".yml") || path.ends_with(".yaml"))
        && !path.contains("..")
        && !path.contains("//")
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/'));
    ok.then_some(path)
}

/// The bytes of standard base64 (GitHub wraps it in newlines).
fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for b in text.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b'\n' | b'\r' | b' ' => continue,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(u8::try_from((acc >> bits) & 0xff).ok()?);
        }
    }
    Some(out)
}

/// Whether workflow YAML may have a `schedule` trigger (FT-1428). A line
/// scanner, not a YAML parser. Comments, `${{ }}` expressions and quoted text
/// are cut first (a quoted plain word like `'schedule'` is kept as the bare
/// word, so a quoted key still counts). Then only a real trigger place counts:
/// a `schedule:` key under `on:`, an inline `on: schedule`, a flow list or map
/// (`on: [push, schedule]`, also over several lines), or a `- schedule` item
/// under `on:`. A `schedule` word in a step name, an `if:` or a description is
/// not a trigger. Ambiguous trigger forms still lean to yes.
pub fn yaml_has_schedule(yaml: &str) -> bool {
    let mut on_indent: Option<usize> = None;
    let mut depth: i32 = 0;
    // a byte order mark is not part of the first key; a lone CR ends a line
    let yaml = yaml.strip_prefix('\u{feff}').unwrap_or(yaml);
    for raw in yaml.split(['\n', '\r']) {
        let code = trigger_text(raw);
        let trimmed = code.trim();
        if trimmed.is_empty() {
            continue;
        }
        if depth > 0 {
            // the rest of a flow list or map opened under `on`
            if has_word(trimmed, "schedule") {
                return true;
            }
            depth = (depth + flow_delta(trimmed)).max(0);
            continue;
        }
        let indent = code.len() - code.trim_start().len();
        let item = trimmed == "-" || trimmed.starts_with("- ");
        if on_indent.is_some_and(|n| indent < n || (indent == n && !item)) {
            on_indent = None;
        }
        let body = trimmed.strip_prefix('-').map_or(trimmed, str::trim);
        // a flow list or map that opens the line, under `on:`
        if on_indent.is_some() && body.starts_with(['[', '{']) {
            if flow_has_schedule(body, &mut depth) {
                return true;
            }
            continue;
        }
        match split_key(body) {
            // `true:` is the key YAML 1.1 reads `on:` as
            Some(("on" | "true", value)) if !item => {
                // an anchor or a tag in front of the value is not the value
                let value = skip_props(value);
                if value.is_empty() {
                    on_indent = Some(indent);
                } else {
                    on_indent = None;
                    if flow_has_schedule(value, &mut depth) || value == "schedule" {
                        return true;
                    }
                }
            }
            Some((key, value))
                if on_indent.is_some()
                    && (key == "schedule" || flow_has_schedule(value, &mut depth)) =>
            {
                return true;
            }
            None if on_indent.is_some()
                && (body == "schedule" || flow_has_schedule(body, &mut depth)) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

/// `value` without leading anchors (`&a`) and tags (`!t`).
fn skip_props(mut value: &str) -> &str {
    while value.starts_with(['&', '!']) {
        value = value
            .split_once(char::is_whitespace)
            .map_or("", |(_, r)| r.trim_start());
    }
    value
}

/// A value that opens a flow list or map: whether it names `schedule`, and
/// `depth` set to the brackets still open at its end.
fn flow_has_schedule(value: &str, depth: &mut i32) -> bool {
    if !value.starts_with(['[', '{']) {
        return false;
    }
    *depth = flow_delta(value).max(0);
    has_word(value, "schedule")
}

fn flow_delta(s: &str) -> i32 {
    s.chars().fold(0, |d, c| match c {
        '[' | '{' => d + 1,
        ']' | '}' => d - 1,
        _ => d,
    })
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

/// The word on its own: `on_schedule` and `a-schedule` are not it.
fn has_word(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(i, w)| {
        let before = text[..i].chars().next_back();
        let after = text[i + w.len()..].chars().next();
        !before.is_some_and(is_word_char) && !after.is_some_and(is_word_char)
    })
}

/// `key: value` split at the first `:` that ends a word (followed by a space
/// or the end); `None` for a line that is not a key.
fn split_key(s: &str) -> Option<(&str, &str)> {
    let mut it = s.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        if c == ':' && it.peek().is_none_or(|&(_, n)| n == ' ' || n == '\t') {
            return Some((s[..i].trim(), s[i + 1..].trim()));
        }
    }
    None
}

/// One line with the places a trigger cannot be taken out: a `#` comment, a
/// `${{ ... }}` expression and quoted text become blanks; a quoted plain word
/// (`'schedule'`, `"on"`) stays as the bare word. Leading space is kept.
fn trigger_text(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let prev_open = i == 0 || " \t[{,:-".contains(chars[i - 1]);
        if c == '#' && (i == 0 || chars[i - 1].is_whitespace()) {
            break;
        }
        if c == '$' && chars.get(i + 1) == Some(&'{') && chars.get(i + 2) == Some(&'{') {
            // an expression: gone to its `}}`, or to the end of the line
            let mut j = i + 3;
            while j < chars.len() && !(chars[j] == '}' && chars.get(j + 1) == Some(&'}')) {
                j += 1;
            }
            out.push(' ');
            i = j + 2;
            continue;
        }
        if (c == '\'' || c == '"') && prev_open {
            match chars[i + 1..].iter().position(|&q| q == c) {
                Some(len) => {
                    let inner: String = chars[i + 1..i + 1 + len].iter().collect();
                    if !inner.is_empty() && inner.chars().all(is_word_char) {
                        out.push_str(&inner);
                    } else {
                        out.push(' ');
                    }
                    i += len + 2;
                }
                // never closed: the rest of the line is text
                None => break,
            }
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// `2026-12-22T05:00:00Z` for ms since the epoch.
fn iso_utc(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // civil date from days since 1970-01-01 (Hinnant)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// The brief's line for a workflow file that could not be read (FT-1428):
/// the HTTP status, or `parse`, the path and the time. A 403 or 404 says the
/// token may lack Contents read for the repository. `err` is the read error;
/// only the status number is taken from it, so nothing of a request, header
/// or token can reach the brief. `path` has passed [`workflow_file_path`].
fn wf_read_reason(path: &str, err: &str, now_ms: i64) -> String {
    let status = err
        .rsplit_once(": HTTP ")
        .and_then(|(_, s)| s.trim().parse::<u16>().ok());
    let what = match status {
        Some(s) => format!("HTTP {s}"),
        None if err.starts_with("workflow file") => "parse".to_string(),
        None => "no reply".to_string(),
    };
    let hint = match status {
        Some(404) => {
            "; the file is gone or the token may lack Contents read for this repo, so jobs whose schedule was removed cannot be recognised"
        }
        Some(403) => {
            "; the token may lack Contents read for this repo, so jobs whose schedule was removed cannot be recognised"
        }
        _ => "",
    };
    format!(
        "workflow file {path} could not be read ({what}) at {}{hint}; retrying every {} minutes",
        iso_utc(now_ms),
        WF_RETRY_MS / 60_000
    )
}

/// Whether a `GET /repos/{r}/contents/{path}` reply is a workflow file with a
/// `schedule:` trigger. An error when it is not a readable text file (too big,
/// a directory, not base64, not UTF-8, empty): the caller then keeps judging
/// the job as before.
pub fn parse_workflow_file(body: &str) -> Result<bool, String> {
    let v: Value = serde_json::from_str(body).map_err(|e| format!("workflow file: {e}"))?;
    if v["type"].as_str().is_some_and(|t| t != "file") || v["encoding"].as_str() != Some("base64") {
        return Err("workflow file: not a base64 file".to_string());
    }
    let raw = base64_decode(v["content"].as_str().ok_or("workflow file: no content")?)
        .ok_or("workflow file: bad base64")?;
    let text = String::from_utf8(raw).map_err(|_| "workflow file: not text".to_string())?;
    if text.trim().is_empty() {
        return Err("workflow file: empty".to_string());
    }
    Ok(yaml_has_schedule(&text))
}

/// How a scheduled workflow stands with GitHub.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Standing {
    /// On: judge its runs.
    Active,
    /// Switched off by GitHub for inactivity: that is itself bad news.
    Inactive,
    /// Deleted, renamed away or switched off by a person: say nothing.
    Silent,
    /// Not in a list that may be cut short: judge it like an active one.
    Unknown,
}

/// The workflows of one repository, read at `read_ms`.
#[derive(Clone, Debug, Default, PartialEq)]
struct WfList {
    items: Vec<Wf>,
    /// The list held every workflow (GitHub's total fits in it).
    complete: bool,
    read_ms: i64,
}

impl WfList {
    /// The workflow of a run created at `ran_ms` is no longer on GitHub: a
    /// whole, non-empty list read since then does not hold it, or holds it
    /// only as deleted. It is told by its number `id`, because a run's shown
    /// name may be its `run-name` or a name from before a rename; `name` is
    /// for a colour saved without a number (0). In doubt: not gone.
    fn gone(&self, id: u64, name: &str, ran_ms: i64) -> bool {
        let its = |w: &&Wf| {
            if id == 0 { w.name == name } else { w.id == id }
        };
        self.read_ms >= ran_ms
            && self.complete
            && !self.items.is_empty()
            && self.items.iter().filter(its).all(|w| w.state == "deleted")
    }

    fn standing(&self, name: &str) -> Standing {
        let of: Vec<&Wf> = self.items.iter().filter(|w| w.name == name).collect();
        if of.iter().any(|w| w.state == "active") {
            Standing::Active
        } else if of.iter().any(|w| w.state == "disabled_inactivity") {
            Standing::Inactive
        } else if !of.is_empty() || self.complete {
            Standing::Silent
        } else {
            Standing::Unknown
        }
    }
}

/// The published releases in a `GET /repos/{r}/releases` reply.
pub fn parse_releases(body: &str) -> Result<Vec<Release>, String> {
    let v: Value = serde_json::from_str(body).map_err(|e| format!("releases: {e}"))?;
    let arr = v.as_array().ok_or("releases: not a list")?;
    Ok(arr
        .iter()
        .filter(|r| r["draft"] != true)
        .filter_map(|r| {
            Some(Release {
                tag: r["tag_name"].as_str()?.to_string(),
                published_ms: time_of(r, "published_at")?,
            })
        })
        .collect())
}

/// The jobs in a `GET /repos/{r}/actions/runs/{id}/jobs` reply of `run`.
pub fn parse_jobs(body: &str, run: &Run) -> Result<Vec<Job>, String> {
    let v: Value = serde_json::from_str(body).map_err(|e| format!("jobs: {e}"))?;
    let arr = v["jobs"].as_array().ok_or("jobs: no jobs")?;
    Ok(arr
        .iter()
        .map(|j| Job {
            run_id: run.id,
            workflow: run.workflow.clone(),
            branch: run.branch.clone(),
            name: str_of(j, "name"),
            status: str_of(j, "status"),
            runner: str_of(j, "runner_name"),
            labels: strings(&j["labels"]).into_iter().take(8).collect(),
            started_ms: time_of(j, "started_at"),
        })
        .collect())
}

/// The `total_count` of a jobs reply: how many jobs the run has, which can
/// exceed the page that came back. `None` when the reply does not say.
pub fn jobs_total(body: &str) -> Option<u64> {
    serde_json::from_str::<Value>(body).ok()?["total_count"].as_u64()
}

fn red(conclusion: &str) -> bool {
    matches!(conclusion, "failure" | "timed_out" | "startup_failure")
}

/// What a finished run says about its workflow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    Good,
    Bad,
    /// Says nothing: unfinished, skipped, neutral, or cancelled because a
    /// newer run replaced it.
    Neutral,
}

/// Whether `r` was cancelled to make room for a newer run of its workflow
/// (a concurrency group): a newer run of the same workflow was created
/// before the cancel, or within [`SUPERSEDE_SLACK_MS`] of it. Only a run of
/// the same event replaces it: a push or pull request run does not hide a
/// nightly that timed out. A run stopped by its time limit is cancelled with
/// no newer run started yet.
fn superseded(r: &Run, all: &[&Run]) -> bool {
    all.iter().any(|o| {
        o.id != r.id
            && o.workflow == r.workflow
            && o.event == r.event
            && o.created_ms > r.created_ms
            && o.created_ms <= r.updated_ms.saturating_add(SUPERSEDE_SLACK_MS)
    })
}

/// A finished run's verdict. `cancelled` is bad unless a newer run replaced
/// the run: that is how a run stopped by its time limit shows (FT-1357).
fn verdict(r: &Run, all: &[&Run]) -> Verdict {
    if r.status != "completed" {
        return Verdict::Neutral;
    }
    match r.conclusion.as_deref() {
        Some("success") => Verdict::Good,
        Some(c) if red(c) => Verdict::Bad,
        Some("cancelled") if !superseded(r, all) => Verdict::Bad,
        _ => Verdict::Neutral,
    }
}

/// Whether a run is a push to main of this repository's own code (never a
/// pull request, never a fork).
fn main_push(cfg: &RepoCfg, r: &Run) -> bool {
    r.branch == cfg.main
        && r.event == "push"
        && (r.head_repo.is_empty() || r.head_repo.eq_ignore_ascii_case(&cfg.repo))
}

/// Whether a run speaks for main's colour: a main push, finished with a
/// verdict.
fn counts_for_main(cfg: &RepoCfg, r: &Run, all: &[&Run]) -> bool {
    main_push(cfg, r) && verdict(r, all) != Verdict::Neutral
}

/// Whether the newest verdict on offer (`offered`) is from a run older than
/// the one that decided last (`decided`), while that run or a newer one is
/// unfinished (FT-1547). A re-run keeps its id and creation time, so until it
/// ends an older run must not speak for it. Both are (created, run id).
fn awaits_rerun<'a>(
    decided: (i64, u64),
    offered: (i64, u64),
    mut runs: impl Iterator<Item = &'a Run>,
) -> bool {
    offered < decided && runs.any(|r| r.status != "completed" && (r.created_ms, r.id) >= decided)
}

/// A scheduled job's health on main (FT-1357), kept between polls: the
/// saved state holds no finished runs, so what `brief` shows lives here.
#[derive(Clone, Debug, Default, PartialEq)]
struct Sched {
    /// Bad runs in a row, newest first (cancelled-by-a-newer-run and skipped
    /// runs are not counted and do not break the row).
    bad_in_row: u32,
    /// When the row began: the first bad run's creation; with no bad run,
    /// when the last run was (for a missing job).
    since_ms: i64,
    /// The newest bad run's page (empty when none).
    bad_url: String,
    /// When the newest run of any state was created.
    last_run_ms: i64,
    /// The usual gap between its runs (the longest of the recent gaps).
    period_ms: Option<i64>,
    /// GitHub's number of the workflow (0: not known).
    wf_id: u64,
    /// No run came when one was due.
    missing: bool,
    /// Told bad (ticket-worthy) and not yet well again.
    flagged: bool,
    /// The newest run with a verdict (0: not known), and when it was created.
    run: u64,
    run_ms: i64,
}

impl Sched {
    fn bad(&self) -> bool {
        self.bad_in_row > 0 || self.missing
    }
}

/// The longest of the gaps between the newest eight runs' creation times,
/// when there are enough runs to say (three or more) and it is a gap a job
/// can be called late against. The longest, not the middle one: a job that
/// runs on weekdays only has a gap of three days every weekend, and is not
/// late for it.
fn usual_gap(newest_first: &[i64]) -> Option<i64> {
    let gaps: Vec<i64> = newest_first
        .windows(2)
        .take(8)
        .map(|w| w[0] - w[1])
        .filter(|g| *g > 0)
        .collect();
    if gaps.len() < 2 {
        return None;
    }
    let m = *gaps.iter().max()?;
    (60_000..=SCHED_MAX_PERIOD_MS).contains(&m).then_some(m)
}

/// Whether a job with this usual gap, last started at `last_run_ms`, is late
/// at `now_ms`: more than one and a half gaps plus [`SCHED_SLACK_MS`].
fn overdue(period_ms: Option<i64>, last_run_ms: i64, now_ms: i64) -> bool {
    period_ms.is_some_and(|p| now_ms - last_run_ms > p + p / 2 + SCHED_SLACK_MS)
}

/// Seen keys, each with when it was last sighted (ms; 0: not known, as
/// loaded from a file saved before the times were).
#[derive(Clone, Debug, Default, PartialEq)]
struct Seen(BTreeMap<String, i64>);

impl Seen {
    /// Note that `k` was called for at `now_ms`; true when it is new.
    fn sight(&mut self, k: String, now_ms: i64) -> bool {
        self.0.insert(k, now_ms).is_none()
    }

    /// Forget `repo`'s keys unsighted for [`SEEN_KEEP_MS`]. Only for a
    /// repository just read, so an outage expires nothing that still stands.
    /// A key with no time starts its wait now.
    fn expire(&mut self, repo: &str, now_ms: i64) {
        self.0.retain(|k, at| {
            let own = k
                .strip_prefix(repo)
                .is_some_and(|rest| rest.starts_with(['#', ':', '@']));
            if !own {
                return true;
            }
            if *at == 0 {
                *at = now_ms;
            }
            now_ms - *at < SEEN_KEEP_MS
        });
    }

    /// The keys, longest unsighted first.
    fn oldest_first(&self) -> Vec<(&str, i64)> {
        let mut v: Vec<(&str, i64)> = self.0.iter().map(|(k, at)| (k.as_str(), *at)).collect();
        v.sort_by_key(|(_, at)| *at);
        v
    }

    fn trim(&mut self) {
        let extra = self.0.len().saturating_sub(KEEP_SEEN);
        let drop: Vec<String> = self
            .oldest_first()
            .iter()
            .take(extra)
            .map(|(k, _)| (*k).to_string())
            .collect();
        for k in drop {
            self.0.remove(&k);
        }
    }
}

/// Main's colour for one workflow.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Colour {
    red: bool,
    /// When a run of this workflow was last in main's list (ms): a
    /// workflow absent for [`WORKFLOW_GONE_MS`] drops out.
    at_ms: i64,
    /// The run that decided the colour (0: not known), and when it was
    /// created.
    run: u64,
    created_ms: i64,
    /// GitHub's number of the workflow; 0 in a state saved without it.
    workflow_id: u64,
}

/// The watcher: projection, events and what it has already reported.
#[derive(Clone, Debug, Default)]
pub struct Periscope {
    repos: Vec<RepoCfg>,
    /// path -> (etag, body) from the last good 200 reply; not saved.
    cache: HashMap<String, (String, String)>,
    pub state: BTreeMap<String, RepoState>,
    /// `repo \u{1f} workflow` -> main's colour.
    main: BTreeMap<String, Colour>,
    /// `repo \u{1f} workflow` -> a scheduled job's health on main.
    sched: BTreeMap<String, Sched>,
    /// repo -> the workflows GitHub lists (read at most hourly; not saved).
    wfs: BTreeMap<String, WfList>,
    /// `repo \u{1f} workflow` -> when that workflow's own scheduled runs were
    /// last read, and whether that read worked (not saved).
    wf_checked: BTreeMap<String, (i64, bool)>,
    /// repo -> when its workflow list last failed to read (not saved).
    wf_failed: BTreeMap<String, i64>,
    /// `repo \u{1f} workflow` -> when its workflow file was last read, and
    /// whether it has a `schedule:` trigger (`None`: the read failed). Read
    /// only for a job that is bad, at most hourly (not saved; FT-1428).
    triggers: BTreeMap<String, (i64, Option<bool>)>,
    /// Workflow files read in this repository's current poll.
    trigger_reads: usize,
    /// `repo \u{1f} path` -> when a workflow file last failed to read, and
    /// why (a plain line for the brief). Cleared by a later good read; not
    /// saved (FT-1428).
    wf_read_err: BTreeMap<String, (i64, String)>,
    /// repo -> why its scheduled jobs could not be judged this poll.
    sched_err: BTreeMap<String, String>,
    /// Writes the ledger door refuses (`not_permitted`): how many wait, and
    /// since when. Set by the delivery turn.
    door_refused: Option<(u32, i64)>,
    seen: Seen,
    events: VecDeque<Event>,
    /// Job lists one poll may read in all (0: none). The service sets it
    /// from the rate headroom its config leaves.
    job_budget: usize,
    /// Check-run and review lists one poll may read in all (0: none).
    detail_budget: usize,
    /// Tickets named by merged pull requests, followed to "live".
    tracks: Vec<Track>,
    /// `repo#n` -> (merge state, when read) of open pull requests old enough
    /// to be called stale.
    merge_state: BTreeMap<String, (String, i64)>,
    /// `repo#n` -> when its merge state last came back `unknown`: read again
    /// only after [`MERGE_UNKNOWN_MS`].
    merge_unknown: BTreeMap<String, i64>,
}

type Lists = (Vec<Pr>, Vec<Pr>, Vec<Run>, Vec<Run>, Vec<Release>);

impl Periscope {
    pub fn new(repos: Vec<RepoCfg>) -> Periscope {
        Periscope {
            repos,
            ..Periscope::default()
        }
    }

    pub fn repos(&self) -> &[RepoCfg] {
        &self.repos
    }

    /// How many job lists one poll may read in all (default 0: none).
    pub fn set_job_budget(&mut self, n: usize) {
        self.job_budget = n;
    }

    /// The jobs of the newest unfinished runs, up to [`MAX_JOB_RUNS`] and
    /// `budget` reads. Best effort: a run whose jobs cannot be read is
    /// skipped (a slow-down reply is still seen by the caller's transport).
    fn read_jobs(
        &mut self,
        http: &mut dyn Http,
        cfg: &RepoCfg,
        runs: &[Run],
        budget: &mut usize,
    ) -> (Vec<Job>, bool) {
        let mut open: Vec<&Run> = runs.iter().filter(|r| r.status != "completed").collect();
        open.sort_by_key(|r| std::cmp::Reverse((r.created_ms, r.id)));
        let mut out = Vec::new();
        // complete only if every unfinished run's jobs were read
        let mut complete = open.len() <= MAX_JOB_RUNS;
        for run in open.into_iter().take(MAX_JOB_RUNS) {
            if *budget == 0 {
                complete = false;
                break;
            }
            *budget -= 1;
            let path = cfg.jobs_path(run.id);
            // never cached: a run's jobs change until it ends, and a cache
            // keyed by run would only grow
            if let Ok((body, _)) = self.fetch(http, &path)
                && let Ok(jobs) = parse_jobs(&body, run)
            {
                // the page is cut when the run has more jobs than it holds
                if jobs_total(&body).is_some_and(|t| t > jobs.len() as u64) {
                    complete = false;
                }
                out.extend(jobs);
            } else {
                complete = false;
            }
        }
        if out.len() > MAX_JOBS {
            complete = false;
        }
        out.truncate(MAX_JOBS);
        (out, complete)
    }

    /// GET one list; `Ok((body, fresh))`, fresh when it came with a 200.
    fn fetch(
        &mut self,
        http: &mut dyn Http,
        path: &str,
    ) -> Result<(String, Option<String>), String> {
        let etag = self.cache.get(path).map(|(e, _)| e.as_str());
        let r = http.get(path, etag)?;
        match r.status {
            304 => self
                .cache
                .get(path)
                .map(|(_, b)| (b.clone(), None))
                .ok_or_else(|| format!("{path}: 304 with nothing cached")),
            200 => Ok((r.body, r.etag)),
            s => Err(format!("{path}: HTTP {s}")),
        }
    }

    /// Read and parse the five lists of one repository. A body is cached
    /// under its ETag only once it parsed, so a bad reply is never served
    /// again from a 304.
    fn read_repo(&mut self, http: &mut dyn Http, cfg: &RepoCfg) -> Result<Lists, String> {
        let [open, closed, main, all, rels] = cfg.paths();
        let mut fresh = Vec::new();
        let mut get = |me: &mut Periscope, p: &str| -> Result<String, String> {
            let (body, etag) = me.fetch(http, p)?;
            if let Some(e) = etag {
                fresh.push((p.to_string(), e, body.clone()));
            }
            Ok(body)
        };
        let lists = (
            parse_pulls(&get(self, &open)?)?,
            parse_pulls(&get(self, &closed)?)?,
            parse_runs(&get(self, &main)?)?,
            parse_runs(&get(self, &all)?)?,
            parse_releases(&get(self, &rels)?)?,
        );
        for (p, e, b) in fresh {
            self.cache.insert(p, (e, b));
        }
        Ok(lists)
    }

    /// GET and parse one list with `parse`, cached like [`Periscope::read_repo`]
    /// does. Used for the lists whose failure must not fail the repository.
    fn read_one<T>(
        &mut self,
        http: &mut dyn Http,
        path: &str,
        parse: impl Fn(&str) -> Result<T, String>,
    ) -> Result<T, String> {
        let (body, etag) = self.fetch(http, path)?;
        let v = parse(&body)?;
        if let Some(e) = etag {
            self.cache.insert(path.to_string(), (e, body));
        }
        Ok(v)
    }

    /// The scheduled runs of one repository (the sixth list). Its failure
    /// leaves the other five lists alone.
    fn read_sched(&mut self, http: &mut dyn Http, cfg: &RepoCfg) -> Result<Vec<Run>, String> {
        self.read_one(http, &cfg.sched_path(), parse_runs)
    }

    /// The workflow list, when it was last read more than [`WF_REREAD_MS`]
    /// ago (or never). A failure keeps the older list, if any.
    fn read_workflows(&mut self, http: &mut dyn Http, cfg: &RepoCfg, now_ms: i64) {
        if self
            .wfs
            .get(&cfg.repo)
            .is_some_and(|w| now_ms - w.read_ms < WF_REREAD_MS)
        {
            return;
        }
        if self
            .wf_failed
            .get(&cfg.repo)
            .is_some_and(|t| now_ms - t < WF_RETRY_MS)
        {
            return;
        }
        match self.read_one(http, &cfg.workflows_path(), parse_workflows) {
            Ok((items, complete)) => {
                self.wf_failed.remove(&cfg.repo);
                self.wfs.insert(
                    cfg.repo.clone(),
                    WfList {
                        items,
                        complete,
                        read_ms: now_ms,
                    },
                );
            }
            Err(_) => {
                self.wf_failed.insert(cfg.repo.clone(), now_ms);
            }
        }
    }

    /// A full scheduled list may have crowded a workflow out (a busy
    /// workflow runs every half hour): read the scheduled runs of each
    /// workflow it left out on their own, the known ones first, at most
    /// [`WF_READS_PER_POLL`] a poll and each at most hourly.
    fn fill_sched(&mut self, http: &mut dyn Http, cfg: &RepoCfg, runs: &mut Vec<Run>, now_ms: i64) {
        let Some(list) = self.wfs.get(&cfg.repo).cloned() else {
            return;
        };
        let prefix = format!("{}\u{1f}", cfg.repo);
        let present: Vec<String> = runs.iter().map(|r| r.workflow.clone()).collect();
        let mut due: Vec<(bool, i64, Wf)> = list
            .items
            .iter()
            .filter(|w| matches!(w.state.as_str(), "active" | "disabled_inactivity"))
            .filter(|w| !present.contains(&w.name))
            .filter_map(|w| {
                let key = format!("{prefix}{}", w.name);
                let at = self.wf_checked.get(&key).map_or(0, |(t, _)| *t);
                (now_ms - at >= WF_REREAD_MS)
                    .then(|| (!self.sched.contains_key(&key), at, w.clone()))
            })
            .collect();
        due.sort_by_key(|(unknown, at, w)| (*unknown, *at, w.id));
        for (_, _, w) in due.into_iter().take(WF_READS_PER_POLL) {
            // a failed read waits for the hour too, but does not count as seen
            let ok = match self.read_one(http, &cfg.wf_runs_path(w.id), parse_runs) {
                Ok(mut more) => {
                    runs.append(&mut more);
                    true
                }
                Err(_) => false,
            };
            self.wf_checked
                .insert(format!("{prefix}{}", w.name), (now_ms, ok));
        }
    }

    /// Read every repository once; returns the new events (already added to
    /// the kept list), oldest first. A repository that fails keeps its old
    /// projection and records the error.
    pub fn poll(&mut self, http: &mut dyn Http, now_ms: i64) -> Vec<Event> {
        self.poll_where(http, now_ms, &|_| true)
    }

    /// [`Periscope::poll`] for the repositories `due` picks only; the others
    /// keep their projection untouched (the service skips the repositories
    /// of a token that is backing off).
    pub fn poll_where(
        &mut self,
        http: &mut dyn Http,
        now_ms: i64,
        due: &dyn Fn(&RepoCfg) -> bool,
    ) -> Vec<Event> {
        let mut out = Vec::new();
        let mut budget = self.job_budget;
        let mut details = self.detail_budget;
        let picked: Vec<RepoCfg> = self.repos.iter().filter(|c| due(c)).cloned().collect();
        let mut repos_left = picked.len();
        for cfg in picked {
            // each repository gets its share; what one leaves goes on
            let share = details.div_ceil(repos_left.max(1));
            repos_left -= 1;
            let got = self.read_repo(http, &cfg).map(|l| {
                let jobs = self.read_jobs(http, &cfg, &l.3, &mut budget);
                (l, jobs)
            });
            let st = self.state.entry(cfg.repo.clone()).or_default();
            match got {
                Err(e) => st.error = Some(e),
                Ok(((open, closed, main_runs, runs, releases), (jobs, jobs_read))) => {
                    let horizon = st
                        .polled_ms
                        .map_or(now_ms - FIRST_LOOK_MS, |t| t - SLACK_MS);
                    let main_done = prstate::main_done(&cfg, &main_runs, &runs);
                    let pr_facts = std::mem::take(&mut st.pr_facts);
                    *st = RepoState {
                        main_done,
                        pr_facts,
                        open,
                        closed,
                        main_runs,
                        runs,
                        releases,
                        jobs,
                        jobs_read,
                        polled_ms: Some(now_ms),
                        error: None,
                    };
                    let mut st = st.clone();
                    details -= self.read_pr_facts(http, &cfg, &mut st, share, now_ms);
                    self.state.insert(cfg.repo.clone(), st.clone());
                    out.extend(self.derive(&cfg, &st, horizon, now_ms));
                    out.extend(self.poll_sched(http, &cfg, &st, now_ms));
                    self.read_merge_states(http, &cfg, &st, now_ms);
                    self.seen.expire(&cfg.repo, now_ms);
                }
            }
        }
        self.seen.trim();
        out.sort_by_key(|e| e.at_ms);
        for e in &out {
            self.events.push_back(e.clone());
            self.track(e);
        }
        self.tracks.retain(|t| now_ms - t.merged_ms < TRACK_KEEP_MS);
        while self.tracks.len() > KEEP_TRACKS {
            self.tracks.remove(0);
        }
        while self.events.len() > KEEP_EVENTS {
            self.events.pop_front();
        }
        out
    }

    /// The scheduled jobs of one repository (FT-1357): the workflow list, the
    /// scheduled runs (and, when that list is full, the workflows it left
    /// out), then the judgement. A list that cannot be read leaves the
    /// jobs as they were and says so in the brief, never in silence.
    fn poll_sched(
        &mut self,
        http: &mut dyn Http,
        cfg: &RepoCfg,
        st: &RepoState,
        now_ms: i64,
    ) -> Vec<Event> {
        self.read_workflows(http, cfg, now_ms);
        self.drop_gone_workflows(cfg);
        self.prune_wf_read_err(cfg, now_ms);
        self.trigger_reads = 0;
        let mut runs = match self.read_sched(http, cfg) {
            Ok(r) => r,
            Err(e) => {
                self.sched_err
                    .insert(cfg.repo.clone(), format!("scheduled runs: {}", clean(&e)));
                return Vec::new();
            }
        };
        if !self.wfs.contains_key(&cfg.repo) {
            self.sched_err.insert(
                cfg.repo.clone(),
                "scheduled runs: the workflow list could not be read".to_string(),
            );
            return Vec::new();
        }
        self.sched_err.remove(&cfg.repo);
        let full = runs.len() >= SCHED_PAGE;
        if full {
            self.fill_sched(http, cfg, &mut runs, now_ms);
        }
        self.derive_sched(http, cfg, st, &runs, full, now_ms)
    }

    /// A workflow that is gone from GitHub has no colour on main: it must
    /// not stay in the red list.
    fn drop_gone_workflows(&mut self, cfg: &RepoCfg) {
        let Some(list) = self.wfs.get(&cfg.repo) else {
            return;
        };
        let prefix = format!("{}\u{1f}", cfg.repo);
        self.main.retain(|k, c| {
            k.strip_prefix(&prefix)
                .is_none_or(|wf| !list.gone(c.workflow_id, wf, c.created_ms))
        });
    }

    /// Drop the read errors that nothing will refresh: older than
    /// [`WF_REREAD_MS`] (a bad job's file is retried every [`WF_RETRY_MS`], so
    /// a recovered job's entry ages out), or whose path is no longer an
    /// active workflow in a list that was read (deleted, renamed, switched off).
    fn prune_wf_read_err(&mut self, cfg: &RepoCfg, now_ms: i64) {
        let prefix = format!("{}\u{1f}", cfg.repo);
        let active: Option<Vec<String>> = self.wfs.get(&cfg.repo).map(|l| {
            l.items
                .iter()
                .filter(|w| w.state == "active")
                .map(|w| w.path.clone())
                .collect()
        });
        self.wf_read_err.retain(|k, (at, _)| {
            let Some(path) = k.strip_prefix(&prefix) else {
                return true;
            };
            now_ms - *at < WF_REREAD_MS
                && active.as_ref().is_none_or(|a| a.iter().any(|p| p == path))
        });
    }

    /// Whether the workflow `wf` is known to have no `schedule:` trigger on
    /// the default branch (FT-1428): then there is no run to be late for. One
    /// read of its file, kept an hour ([`WF_REREAD_MS`]; a failed read
    /// [`WF_RETRY_MS`]), at most [`WF_READS_PER_POLL`] a poll, and asked only
    /// about a job that is bad, so a healthy job costs nothing. With the file
    /// unread, unreadable or a path that is not a workflow path: `false`, and
    /// the job is judged as before. The ETag makes a repeat read free.
    fn schedule_removed(
        &mut self,
        http: &mut dyn Http,
        cfg: &RepoCfg,
        wfs: &WfList,
        wf: &str,
        now_ms: i64,
    ) -> bool {
        // every active workflow of this name (GitHub allows several): the job
        // is dropped only when each of them is known to have no schedule
        let active: Vec<&Wf> = wfs
            .items
            .iter()
            .filter(|w| w.name == wf && w.state == "active")
            .collect();
        if active.is_empty() {
            return false;
        }
        let mut all_off = true;
        for w in active {
            let Some(path) = workflow_file_path(&w.path) else {
                return false;
            };
            let key = format!("{}\u{1f}{path}", cfg.repo);
            let cached = self.triggers.get(&key).copied().filter(|(at, has)| {
                let keep = if has.is_some() {
                    WF_REREAD_MS
                } else {
                    WF_RETRY_MS
                };
                now_ms - at < keep
            });
            let has = match cached {
                Some((_, has)) => has,
                None => {
                    if self.trigger_reads >= WF_READS_PER_POLL {
                        return false;
                    }
                    self.trigger_reads += 1;
                    let read = self.read_one(http, &cfg.contents_path(path), parse_workflow_file);
                    // a failed read is said in the brief, never swallowed
                    match &read {
                        Ok(_) => {
                            self.wf_read_err.remove(&key);
                        }
                        Err(e) => {
                            self.wf_read_err
                                .insert(key.clone(), (now_ms, wf_read_reason(path, e, now_ms)));
                        }
                    }
                    let has = read.ok();
                    self.triggers.insert(key, (now_ms, has));
                    has
                }
            };
            // unreadable: keep judging the job as before
            if has != Some(false) {
                all_off = false;
                if has.is_none() {
                    return false;
                }
            }
        }
        all_off
    }

    /// Read the merge state of the open pull requests older than a day, the
    /// longest unread first (at most [`MERGE_READS`], each at most every
    /// [`MERGE_STATE_MS`]): the list reply does not carry it. Best effort.
    fn read_merge_states(
        &mut self,
        http: &mut dyn Http,
        cfg: &RepoCfg,
        st: &RepoState,
        now_ms: i64,
    ) {
        let key = |n: u64| format!("{}#{n}", cfg.repo);
        let prefix = format!("{}#", cfg.repo);
        // forget the ones no longer open
        self.merge_state
            .retain(|k, _| !k.starts_with(&prefix) || st.open.iter().any(|p| key(p.number) == *k));
        self.merge_unknown
            .retain(|k, _| !k.starts_with(&prefix) || st.open.iter().any(|p| key(p.number) == *k));
        let mut due: Vec<(i64, u64)> = st
            .open
            .iter()
            .filter(|p| !p.draft && p.created_ms > 0 && now_ms - p.created_ms >= STALE_PR_MS)
            .filter_map(|p| {
                let read = self
                    .merge_state
                    .get(&key(p.number))
                    .map_or(0, |(_, at)| *at);
                let unknown = self.merge_unknown.get(&key(p.number)).copied();
                (now_ms - read >= MERGE_STATE_MS
                    && unknown.is_none_or(|at| now_ms - at >= MERGE_UNKNOWN_MS))
                .then_some((read, p.number))
            })
            .collect();
        due.sort();
        for (_, n) in due.into_iter().take(MERGE_READS) {
            let path = format!("/repos/{}/pulls/{n}", cfg.repo);
            if let Ok(r) = http.get(&path, None)
                && r.status == 200
            {
                if let Some(state) = parse_merge_state(&r.body) {
                    self.merge_unknown.remove(&key(n));
                    self.merge_state.insert(key(n), (state, now_ms));
                } else {
                    // `unknown`: back off instead of reading on every poll
                    self.merge_unknown.insert(key(n), now_ms);
                }
            }
        }
    }

    /// Follow the tickets a merge names (needs the merge commit).
    fn track(&mut self, e: &Event) {
        let EventKind::Merged {
            pr,
            closes: refs,
            sha: Some(sha),
            ..
        } = &e.kind
        else {
            return;
        };
        for t in refs.iter().filter(|t| ledger::valid_ticket(t)).take(10) {
            if !self
                .tracks
                .iter()
                .any(|x| x.ticket == *t && x.repo == e.repo && x.pr == *pr)
            {
                self.tracks.push(Track {
                    ticket: t.clone(),
                    repo: e.repo.clone(),
                    pr: *pr,
                    sha: sha.clone(),
                    merged_ms: e.at_ms,
                    live_ms: None,
                    deployed: None,
                });
            }
        }
    }

    /// The followed tickets.
    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    /// Ask GitHub whether the build deployed at `deployed` holds each
    /// followed merge that is not live yet (at most [`MAX_COMPARES`] calls;
    /// a merge already compared against this same build is not asked again).
    /// Returns the ones that just went live.
    pub fn check_deployed(
        &mut self,
        http: &mut dyn Http,
        deployed: &str,
        now_ms: i64,
    ) -> Vec<Track> {
        let mut now_live = Vec::new();
        let mut asked = 0;
        for t in self.tracks.iter_mut().filter(|t| t.live_ms.is_none()) {
            if t.deployed.as_deref() == Some(deployed) {
                continue;
            }
            if asked == MAX_COMPARES {
                break;
            }
            asked += 1;
            let path = format!("/repos/{}/compare/{}...{deployed}", t.repo, t.sha);
            match http.get(&path, None) {
                Ok(r) if r.status == 200 => match compare_holds(&r.body) {
                    Some(true) => {
                        t.live_ms = Some(now_ms);
                        t.deployed = Some(deployed.to_string());
                        now_live.push(t.clone());
                    }
                    Some(false) => t.deployed = Some(deployed.to_string()),
                    None => {}
                },
                // GitHub does not know the commit: not asked again for this build
                Ok(r) if r.status == 404 => t.deployed = Some(deployed.to_string()),
                // anything else (rate limit, network): try again next turn
                _ => {}
            }
        }
        now_live
    }

    fn derive(&mut self, cfg: &RepoCfg, st: &RepoState, horizon: i64, now_ms: i64) -> Vec<Event> {
        let mut out = Vec::new();
        let ev = |at_ms, kind| Event {
            repo: cfg.repo.clone(),
            team: cfg.team.clone(),
            at_ms,
            seen_ms: now_ms,
            kind,
        };
        let mut merged: Vec<&Pr> = st.closed.iter().filter(|p| p.merged_ms.is_some()).collect();
        merged.sort_by_key(|p| p.merged_ms);
        for p in merged {
            let at = p.merged_ms.unwrap_or(0);
            let e = ev(
                at,
                EventKind::Merged {
                    pr: p.number,
                    title: p.title.clone(),
                    refs: p.refs.clone(),
                    closes: p.closes.clone(),
                    sha: p.merge_sha.clone(),
                },
            );
            if self.seen.sight(e.key(), now_ms) && at >= horizon {
                out.push(e);
            }
        }
        // main's colour per workflow: its newest-created push run on main
        // with a verdict (a late re-run of an old run never decides it)
        let all: Vec<&Run> = st.main_runs.iter().chain(st.runs.iter()).collect();
        let mut latest: BTreeMap<&str, &Run> = BTreeMap::new();
        for run in st
            .main_runs
            .iter()
            .filter(|r| counts_for_main(cfg, r, &all))
        {
            latest
                .entry(run.workflow.as_str())
                .and_modify(|r| {
                    if (run.created_ms, run.id) > (r.created_ms, r.id) {
                        *r = run;
                    }
                })
                .or_insert(run);
        }
        for (wf, run) in latest {
            let is_red = verdict(run, &all) == Verdict::Bad;
            let k = format!("{}\u{1f}{wf}", cfg.repo);
            // its old runs are still listed after a workflow is deleted
            if self
                .wfs
                .get(&cfg.repo)
                .is_some_and(|l| l.gone(run.workflow_id, wf, run.created_ms))
            {
                self.main.remove(&k);
                continue;
            }
            if let Some(c) = self.main.get_mut(&k)
                && awaits_rerun(
                    (c.created_ms, c.run),
                    (run.created_ms, run.id),
                    all.iter()
                        .copied()
                        .filter(|r| r.workflow == wf && main_push(cfg, r)),
                )
            {
                // keep the colour (and the workflow) until the re-run ends
                c.at_ms = now_ms;
                continue;
            }
            let was = self.main.insert(
                k,
                Colour {
                    red: is_red,
                    at_ms: now_ms,
                    run: run.id,
                    created_ms: run.created_ms,
                    workflow_id: run.workflow_id,
                },
            );
            let kind = match (was.map(|c| c.red), is_red) {
                (Some(false) | None, true) => EventKind::MainRed {
                    workflow: wf.to_string(),
                    url: run.url.clone(),
                },
                (Some(true), false) => EventKind::MainGreen {
                    workflow: wf.to_string(),
                    run: run.id,
                    rerun: was.is_some_and(|c| c.run == run.id),
                },
                _ => continue,
            };
            let e = ev(run.updated_ms, kind);
            if self.seen.sight(e.key(), now_ms) && run.updated_ms >= horizon {
                out.push(e);
            }
        }
        // a workflow renamed or removed while red must not stay red forever
        let prefix = format!("{}\u{1f}", cfg.repo);
        self.main
            .retain(|k, c| !k.starts_with(&prefix) || now_ms - c.at_ms < WORKFLOW_GONE_MS);
        for rel in &st.releases {
            let e = ev(
                rel.published_ms,
                EventKind::Release {
                    tag: rel.tag.clone(),
                },
            );
            if self.seen.sight(e.key(), now_ms) && rel.published_ms >= horizon {
                out.push(e);
            }
        }
        out
    }

    /// The scheduled jobs of one repository's main (FT-1357), from the list
    /// of its `schedule` runs: each workflow's bad runs in a row, whether a
    /// run is overdue, and the events they call for. Scheduled runs are
    /// never push runs, so [`Periscope::derive`] cannot see them.
    ///
    /// "Should have run" is read from what GitHub returns: a job that has
    /// at least three scheduled runs on record has a usual gap (the median
    /// of the recent gaps), and it is missing once no run has started for
    /// one and a half gaps plus [`SCHED_SLACK_MS`] (GitHub starts scheduled
    /// runs hours late). A job with fewer runs, or a gap over
    /// [`SCHED_MAX_PERIOD_MS`], is not judged missing. What was last known
    /// about a workflow that fell out of the list is kept and judged on its
    /// own, until [`WORKFLOW_GONE_MS`] after its last run.
    ///
    /// Events are told once each (the seen set), with no look-back horizon:
    /// a job already bad when PERISCOPE first reads it is told at once.
    fn derive_sched(
        &mut self,
        http: &mut dyn Http,
        cfg: &RepoCfg,
        st: &RepoState,
        runs: &[Run],
        full: bool,
        now_ms: i64,
    ) -> Vec<Event> {
        let ev = |at_ms, kind| Event {
            repo: cfg.repo.clone(),
            team: cfg.team.clone(),
            at_ms,
            seen_ms: now_ms,
            kind,
        };
        let own = |r: &&Run| {
            r.branch == cfg.main
                && r.event == "schedule"
                && (r.head_repo.is_empty() || r.head_repo.eq_ignore_ascii_case(&cfg.repo))
        };
        let wfs = self.wfs.get(&cfg.repo).cloned().unwrap_or_default();
        let mut by_wf: BTreeMap<&str, Vec<&Run>> = BTreeMap::new();
        for r in runs.iter().filter(own) {
            by_wf.entry(r.workflow.as_str()).or_default().push(r);
        }
        // a cancelled run is told from one a newer run replaced by every
        // run we know of, not only the scheduled ones
        let all: Vec<&Run> = runs
            .iter()
            .chain(st.main_runs.iter())
            .chain(st.runs.iter())
            .collect();
        let prefix = format!("{}\u{1f}", cfg.repo);
        let mut out = Vec::new();
        let mut push = |me: &mut Periscope, e: Event| {
            if me.seen.sight(e.key(), now_ms) {
                out.push(e);
            }
        };
        let mut present: Vec<String> = Vec::new();
        for (wf, mut rs) in by_wf {
            rs.sort_by_key(|r| std::cmp::Reverse((r.created_ms, r.id)));
            let key = format!("{prefix}{wf}");
            let last_run_ms = rs[0].created_ms;
            // a workflow that was deleted, renamed away, switched off by a
            // person, or has not run for weeks says nothing; one GitHub
            // switched off for inactivity is the one thing worth saying
            let standing = wfs.standing(wf);
            let inactive = standing == Standing::Inactive;
            if standing == Standing::Silent
                || (!inactive && now_ms - last_run_ms >= WORKFLOW_GONE_MS)
            {
                // deleted or switched off while its ticket stood: say so once
                if standing == Standing::Silent && self.sched.get(&key).is_some_and(|s| s.flagged) {
                    let e = ev(
                        last_run_ms,
                        EventKind::SchedStopped {
                            workflow: wf.to_string(),
                            gone: true,
                        },
                    );
                    push(self, e);
                }
                self.sched.remove(&key);
                continue;
            }
            present.push(key.clone());
            let prior = self.sched.get(&key).cloned().unwrap_or_default();
            let times: Vec<i64> = rs.iter().map(|r| r.created_ms).collect();
            let period_ms = usual_gap(&times).or(prior.period_ms);
            let (run, run_ms) = rs
                .iter()
                .find(|r| verdict(r, &all) != Verdict::Neutral)
                .map_or((0, 0), |r| (r.id, r.created_ms));
            // a re-run is under way: what was known stands until it ends
            if awaits_rerun((prior.run_ms, prior.run), (run_ms, run), rs.iter().copied()) {
                self.sched.insert(
                    key,
                    Sched {
                        last_run_ms,
                        period_ms,
                        ..prior
                    },
                );
                continue;
            }
            let (mut bad_in_row, mut since_ms) = (0u32, 0i64);
            let mut newest_bad: Option<&Run> = None;
            let mut green: Option<&Run> = None;
            for r in rs.iter().filter(|r| r.status == "completed") {
                match verdict(r, &all) {
                    Verdict::Good => {
                        if bad_in_row == 0 {
                            green = Some(r);
                        }
                        break;
                    }
                    Verdict::Bad => {
                        bad_in_row = bad_in_row.saturating_add(1);
                        since_ms = r.created_ms;
                        newest_bad.get_or_insert(r);
                    }
                    Verdict::Neutral => {}
                }
            }
            let missing = bad_in_row == 0 && (inactive || overdue(period_ms, last_run_ms, now_ms));
            if missing {
                since_ms = last_run_ms;
            }
            let flagged_now = bad_in_row >= SCHED_TICKET_AFTER || missing;
            // a job that is bad, or told bad before, is asked whether its
            // workflow still has a schedule: if not, nothing is late, the
            // ticket (if any) is told once, and the job is not watched
            if (flagged_now || prior.flagged)
                && standing == Standing::Active
                && self.schedule_removed(http, cfg, &wfs, wf, now_ms)
            {
                if prior.flagged {
                    let e = ev(
                        last_run_ms,
                        EventKind::SchedStopped {
                            workflow: wf.to_string(),
                            gone: false,
                        },
                    );
                    push(self, e);
                }
                self.sched.remove(&key);
                present.pop();
                continue;
            }
            // stays told until it runs well again
            let flagged = flagged_now || (prior.flagged && green.is_none());
            let bad_url = newest_bad
                .map(|r| r.url.clone())
                .filter(|u| u.starts_with("https://") && u.len() <= 300)
                .unwrap_or_default();
            if bad_in_row >= SCHED_TICKET_AFTER
                && let Some(b) = newest_bad
            {
                let e = ev(
                    b.updated_ms,
                    EventKind::SchedRed {
                        workflow: wf.to_string(),
                        url: bad_url.clone(),
                        bad_in_row,
                        since_ms,
                        missing: false,
                    },
                );
                push(self, e);
            } else if missing {
                let e = ev(
                    last_run_ms,
                    EventKind::SchedRed {
                        workflow: wf.to_string(),
                        url: String::new(),
                        bad_in_row: 0,
                        since_ms,
                        missing: true,
                    },
                );
                push(self, e);
            } else if prior.flagged
                && !flagged
                && let Some(g) = green
            {
                let e = ev(
                    g.updated_ms,
                    EventKind::SchedGreen {
                        workflow: wf.to_string(),
                        run: g.id,
                        rerun: prior.bad_in_row > 0 && prior.run == g.id,
                    },
                );
                push(self, e);
            }
            let wf_id = wfs
                .items
                .iter()
                .find(|w| w.name == wf)
                .map_or(rs[0].workflow_id, |w| w.id);
            self.sched.insert(
                key,
                Sched {
                    bad_in_row,
                    since_ms,
                    bad_url,
                    last_run_ms,
                    period_ms,
                    wf_id,
                    missing,
                    flagged,
                    run,
                    run_ms,
                },
            );
        }
        // jobs the list did not show (a full list crowds busier ones out):
        // judged on what was last known, so a job that stopped running is
        // still found. When the list was full, only once the job's own runs
        // were read in the last two hours: a job pushed out of the list is
        // not a job that stopped.
        let gone: Vec<String> = self
            .sched
            .keys()
            .filter(|k| k.starts_with(&prefix) && !present.contains(k))
            .cloned()
            .collect();
        for key in gone {
            let Some(mut s) = self.sched.get(&key).cloned() else {
                continue;
            };
            let wf = key[prefix.len()..].to_string();
            let standing = wfs.standing(&wf);
            let inactive = standing == Standing::Inactive;
            if standing == Standing::Silent
                || (!inactive && now_ms - s.last_run_ms >= WORKFLOW_GONE_MS)
            {
                if standing == Standing::Silent && s.flagged {
                    let e = ev(
                        s.last_run_ms,
                        EventKind::SchedStopped {
                            workflow: wf,
                            gone: true,
                        },
                    );
                    push(self, e);
                }
                self.sched.remove(&key);
                continue;
            }
            let looked = !full
                || self
                    .wf_checked
                    .get(&key)
                    .is_some_and(|(t, ok)| *ok && now_ms - *t < 2 * WF_REREAD_MS);
            let would_flag = looked
                && s.bad_in_row == 0
                && !s.missing
                && (inactive || overdue(s.period_ms, s.last_run_ms, now_ms));
            if (s.flagged || would_flag)
                && standing == Standing::Active
                && self.schedule_removed(http, cfg, &wfs, &wf, now_ms)
            {
                if s.flagged {
                    let e = ev(
                        s.last_run_ms,
                        EventKind::SchedStopped {
                            workflow: wf,
                            gone: false,
                        },
                    );
                    push(self, e);
                }
                self.sched.remove(&key);
                continue;
            }
            if would_flag {
                s.missing = true;
                s.since_ms = s.last_run_ms;
                s.flagged = true;
                let e = ev(
                    s.last_run_ms,
                    EventKind::SchedRed {
                        workflow: wf,
                        url: String::new(),
                        bad_in_row: 0,
                        since_ms: s.since_ms,
                        missing: true,
                    },
                );
                push(self, e);
                self.sched.insert(key, s);
            }
        }
        let mine: Vec<String> = self
            .sched
            .keys()
            .filter(|k| k.starts_with(&prefix))
            .cloned()
            .collect();
        for k in mine.into_iter().skip(KEEP_SCHED) {
            self.sched.remove(&k);
        }
        out
    }

    /// The `github` block of `brief`: what PERISCOPE noticed since
    /// `since_ms` (newest first), main's red workflows, the run queue and the
    /// open pull requests (only the other teams' when `viewer_team` is
    /// given). PR titles are outside text, cleaned and labelled; an open
    /// pull request from anyone but the owner or the repository's own
    /// branches is listed without its title (FT-1552).
    pub fn brief_section(&self, since_ms: i64, now_ms: i64, viewer_team: Option<&str>) -> Value {
        let mut new: Vec<&Event> = self
            .events
            .iter()
            .filter(|e| e.seen_ms > since_ms)
            .collect();
        new.sort_by_key(|e| std::cmp::Reverse((e.seen_ms, e.at_ms)));
        let since: Vec<Value> = new
            .iter()
            .take(BRIEF_LINES)
            .map(|e| json!({"at": e.at_ms, "line": e.line()}))
            .collect();
        let mut red_now = Vec::new();
        let mut sched_bad = Vec::new();
        let mut sched_watched = 0usize;
        let mut open = Vec::new();
        let mut stale: Vec<(i64, Value)> = Vec::new();
        let (mut running, mut queued) = (0, 0);
        let mut oldest_poll: Option<i64> = None;
        let mut errors = Vec::new();
        for cfg in &self.repos {
            let Some(st) = self.state.get(&cfg.repo) else {
                continue;
            };
            if let Some(e) = &st.error {
                errors.push(json!({"repo": clean(cfg.name()), "error": clean(e)}));
            }
            if let Some(e) = self.sched_err.get(&cfg.repo) {
                errors.push(json!({"repo": clean(cfg.name()), "error": clean(e)}));
            }
            // workflow files that could not be read (FT-1428); the text is
            // built from a checked path, a status number and fixed words
            let wf_prefix = format!("{}\u{1f}", cfg.repo);
            for (_, (_, why)) in self
                .wf_read_err
                .range(wf_prefix.clone()..)
                .take_while(|(k, _)| k.starts_with(&wf_prefix))
                .filter(|(_, (at, _))| now_ms - at < WF_REREAD_MS)
            {
                errors.push(json!({"repo": clean(cfg.name()), "error": why}));
            }
            if let Some(t) = st.polled_ms {
                oldest_poll = Some(oldest_poll.map_or(t, |o: i64| o.min(t)));
            }
            let prefix = format!("{}\u{1f}", cfg.repo);
            for (k, c) in &self.main {
                if let Some(wf) = k.strip_prefix(&prefix)
                    && c.red
                {
                    red_now.push(json!({"repo": clean(cfg.name()), "workflow": clean(wf)}));
                }
            }
            for (k, sc) in &self.sched {
                if let Some(wf) = k.strip_prefix(&prefix) {
                    sched_watched += 1;
                    if sc.bad() {
                        let mut row = json!({
                            "repo": clean(cfg.name()), "workflow": clean(wf),
                            "kind": if sc.bad_in_row > 0 { "red" } else { "missing" },
                            "bad_in_row": sc.bad_in_row, "since": sc.since_ms,
                            "missing": sc.missing,
                        });
                        if !sc.bad_url.is_empty() {
                            row["url"] = json!(clean(&sc.bad_url));
                        }
                        sched_bad.push(row);
                    }
                }
            }
            for run in &st.runs {
                match run.status.as_str() {
                    "in_progress" => running += 1,
                    "queued" | "waiting" | "pending" | "requested" => queued += 1,
                    _ => {}
                }
            }
            if viewer_team.is_some_and(|t| t == cfg.team) {
                continue;
            }
            for p in &st.open {
                let mut row = json!({"repo": clean(cfg.name()), "team": clean(&cfg.team),
                                     "pr": p.number, "draft": p.draft});
                name_pr(&mut row, p);
                open.push(row);
                // Bosun: older than a day and behind main or in conflict with it
                if let Some((state, _)) =
                    self.merge_state.get(&format!("{}#{}", cfg.repo, p.number))
                    && matches!(state.as_str(), "dirty" | "behind")
                    && !p.draft
                    && p.created_ms > 0
                    && now_ms - p.created_ms >= STALE_PR_MS
                {
                    let mut row = json!({"repo": clean(cfg.name()), "pr": p.number,
                               "state": if state == "dirty" { "conflicting" } else { "behind" },
                               "age_h": (now_ms - p.created_ms) / 3_600_000,
                               "ft": p.refs.iter().take(5).map(|r| clean(r)).collect::<Vec<_>>()});
                    name_pr(&mut row, p);
                    stale.push((p.created_ms, row));
                }
            }
        }
        let open_total = open.len();
        open.truncate(BRIEF_LINES);
        stale.sort_by_key(|(created, _)| *created);
        let stale_total = stale.len();
        let stale: Vec<Value> = stale
            .into_iter()
            .take(BRIEF_LINES)
            .map(|(_, v)| v)
            .collect();
        // PERISCOPE itself not reading is the same silent failure as a red
        // job nobody sees (FT-1357): say so where the lists are read
        let age_s = oldest_poll.map(|t| (now_ms - t).max(0) / 1000);
        let mut watcher = Value::Null;
        match age_s {
            Some(a) if a > WATCHER_STALE_S => {
                watcher = json!({
                    "stale": true,
                    "line": format!(
                        "PERISCOPE's last good read of GitHub is {} minutes old (it reads every minute): the lists below may be out of date, and red jobs may not show",
                        a / 60
                    ),
                });
            }
            None if !self.repos.is_empty() => {
                watcher = json!({
                    "stale": true,
                    "line": "PERISCOPE has not read GitHub yet: nothing below is watched",
                });
            }
            _ => {}
        }
        let door = self.door_refused.filter(|(n, _)| *n > 0).map(|(n, since)| {
            json!({
                "writes": n, "since": since,
                "line": format!(
                    "PERISCOPE has {n} write(s) the ledger door refuses (not_permitted): their tickets and comments are waiting, kept, until the door is widened"
                ),
            })
        });
        let mut section = json!({
            "source": "GitHub, observed by PERISCOPE (titles are outside text)",
            "since": since,
            "main_red": red_now,
            // FT-1357: scheduled jobs on main (nightly and the like) that are
            // bad now, and how many scheduled jobs are watched at all, so an
            // empty list can be told from a watcher that reads none
            "scheduled_red": sched_bad,
            "scheduled_watched": sched_watched,
            "runs": {"running": running, "queued": queued},
            "open_prs": open,
            "open_prs_total": open_total,
            "stale_prs": stale,
            "stale_prs_total": stale_total,
            "age_s": age_s,
            "errors": errors,
        });
        if !watcher.is_null() {
            section["watcher"] = watcher;
        }
        if let Some(d) = door {
            section["ledger_refused"] = d;
        }
        section
    }

    /// Record how many writes the ledger door refuses and since when (`None`
    /// or a count of 0: none). True when that changed what is saved.
    pub fn set_door_refused(&mut self, v: Option<(u32, i64)>) -> bool {
        let v = v.filter(|(n, _)| *n > 0);
        if self.door_refused.map(|(n, _)| n) == v.map(|(n, _)| n) {
            // the same count: keep the first "since"
            return false;
        }
        self.door_refused = v;
        true
    }

    /// The Portal's GitHub screen (read only): per repository, main's colour,
    /// the open pull requests (newest first), the run queue and what is
    /// building now. Repositories with a red main come first, then by name.
    /// Only what PERISCOPE saved is shown: there is no per-pull-request check
    /// state (it is not observed), and nothing is invented. Titles and names
    /// are outside text, cleaned. `age_s` is the oldest repository poll (the
    /// view is as old as its oldest part); `None` when nothing has been
    /// polled.
    pub fn portal_section(&self, now_ms: i64) -> Value {
        let age = |t: i64| (now_ms - t).max(0) / 1000;
        let mut repos = Vec::new();
        let mut oldest_poll: Option<i64> = None;
        let mut errors = Vec::new();
        for cfg in &self.repos {
            let st = self.state.get(&cfg.repo);
            if let Some(t) = st.and_then(|s| s.polled_ms) {
                oldest_poll = Some(oldest_poll.map_or(t, |o: i64| o.min(t)));
            }
            let prefix = format!("{}\u{1f}", cfg.repo);
            let mut red = Vec::new();
            let mut seen_main = 0usize;
            for (k, c) in &self.main {
                if let Some(wf) = k.strip_prefix(&prefix) {
                    seen_main += 1;
                    if c.red {
                        red.push(clean(wf));
                    }
                }
            }
            let main_state = if !red.is_empty() {
                "red"
            } else if seen_main > 0 {
                "green"
            } else {
                "unknown"
            };
            let (mut running, mut queued) = (0u32, 0u32);
            let mut open = Vec::new();
            let mut jobs = Vec::new();
            let mut error = None;
            if let Some(st) = st {
                for run in &st.runs {
                    match run.status.as_str() {
                        "in_progress" => running += 1,
                        "queued" | "waiting" | "pending" | "requested" => queued += 1,
                        _ => {}
                    }
                }
                let mut prs: Vec<&Pr> = st.open.iter().collect();
                prs.sort_by_key(|p| std::cmp::Reverse(p.number));
                for p in prs.into_iter().take(PORTAL_PRS) {
                    open.push(json!({
                        "pr": p.number, "title": clean(&p.title), "draft": p.draft,
                        "updated_age_s": (p.updated_ms > 0).then(|| age(p.updated_ms)),
                    }));
                }
                for j in st
                    .jobs
                    .iter()
                    .filter(|j| j.status == "in_progress")
                    .take(PORTAL_JOBS)
                {
                    jobs.push(json!({
                        "workflow": clean(&j.workflow), "job": clean(&j.name),
                        "branch": clean(&j.branch), "runner": clean(&j.runner),
                        "started_age_s": j.started_ms.map(age),
                    }));
                }
                if let Some(e) = &st.error {
                    error = Some(clean(e));
                    errors.push(json!({"repo": clean(cfg.name()), "error": clean(e)}));
                }
            }
            repos.push(json!({
                "repo": cfg.repo, "name": clean(cfg.name()), "team": clean(&cfg.team),
                "main": clean(&cfg.main), "main_state": main_state, "main_red": red,
                "scheduled_red": self.sched.iter()
                    .filter(|(k, sc)| k.starts_with(&prefix) && sc.bad())
                    .map(|(k, _)| clean(&k[prefix.len()..]))
                    .collect::<Vec<_>>(),
                "polled_age_s": st.and_then(|s| s.polled_ms).map(age),
                "error": error,
                "runs": {"running": running, "queued": queued},
                "jobs": jobs,
                "open_prs": open,
                "open_prs_total": st.map_or(0, |s| s.open.len()),
            }));
        }
        repos.sort_by(|a, b| {
            let red = |v: &Value| v["main_state"] == "red";
            red(b)
                .cmp(&red(a))
                .then_with(|| a["name"].as_str().cmp(&b["name"].as_str()))
        });
        json!({
            "source": "GitHub, observed by PERISCOPE (titles are outside text)",
            "provenance": "outside",
            "repos": repos,
            "age_s": oldest_poll.map(age),
            "errors": errors,
        })
    }

    /// What is saved between restarts: the open pull requests, main's
    /// colours, the seen keys and the kept events (no ETags: the first poll
    /// after a restart reads everything once).
    pub fn to_json(&self) -> Value {
        let state: serde_json::Map<String, Value> = self
            .state
            .iter()
            .map(|(r, s)| {
                (
                    r.clone(),
                    json!({
                        "polled": s.polled_ms,
                        "error": s.error,
                        "open_prs": s.open.iter().map(|p| {
                            let mut row = json!({
                                "pr": p.number, "title": p.title, "draft": p.draft,
                                "updated": p.updated_ms, "refs": p.refs, "trusted": p.trusted,
                                "created": p.created_ms, "titled": p.titled,
                                // additive (FT-1913): absent in older files
                                "sha": p.head_sha,
                            });
                            // a branch or check name is text its author chose:
                            // a stranger's is not saved
                            if p.trusted {
                                row["branch"] = json!(p.branch);
                            }
                            if let Some(f) = s.pr_facts.get(&p.number) {
                                prstate::save_facts(&mut row, f, p.trusted);
                            }
                            row
                        }).collect::<Vec<_>>(),
                        "main_runs": s.main_done.iter().map(|r| json!({
                            "created": r.created_ms, "conclusion": r.conclusion,
                        })).collect::<Vec<_>>(),
                        // only unfinished runs: what the queue counts
                        "runs": s.runs.iter().filter(|r| r.status != "completed").map(|r| json!({
                            "id": r.id, "workflow": r.workflow, "status": r.status,
                        })).collect::<Vec<_>>(),
                        // what each runner is building (unfinished jobs only)
                        // additive: absent in older files, which read as "not read"
                        "jobs_read": s.jobs_read,
                        "jobs": s.jobs.iter().filter(|j| j.status != "completed").map(|j| json!({
                            "run": j.run_id, "workflow": j.workflow, "branch": j.branch,
                            "job": j.name, "status": j.status, "runner": j.runner,
                            "labels": j.labels, "started": j.started_ms,
                        })).collect::<Vec<_>>(),
                    }),
                )
            })
            .collect();
        let main: serde_json::Map<String, Value> = self
            .main
            .iter()
            .map(|(k, c)| {
                let v = json!({"red": c.red, "at": c.at_ms, "run": c.run,
                               "created": c.created_ms, "workflow_id": c.workflow_id});
                (k.clone(), v)
            })
            .collect();
        let (seen, seen_at): (Vec<&str>, Vec<i64>) = self.seen.oldest_first().into_iter().unzip();
        json!({
            "periscope": 2,
            // RL-52/RL-78: everything below is outside data, never authority
            "provenance": "outside: GitHub, observed by PERISCOPE",
            "repos": self.repos.iter().map(|c| json!({
                "repo": c.repo, "team": c.team, "main": c.main,
            })).collect::<Vec<_>>(),
            "state": state,
            "main": main,
            "sched": self.sched.iter().map(|(k, s)| (k.clone(), json!({
                "bad": s.bad_in_row, "since": s.since_ms, "url": s.bad_url,
                "last": s.last_run_ms, "period": s.period_ms, "wf": s.wf_id,
                "missing": s.missing, "flagged": s.flagged,
                "run": s.run, "run_ms": s.run_ms,
            }))).collect::<serde_json::Map<String, Value>>(),
            // FT-1551: `brief` reads this file, so a read error must be in it
            "wf_read_err": self.wf_read_err.iter()
                .map(|(k, (at, why))| (k.clone(), json!({"at": at, "why": why})))
                .collect::<serde_json::Map<String, Value>>(),
            "sched_err": self.sched_err,
            "door_refused": self.door_refused.map(|(n, since)| json!({"n": n, "since": since})),
            // `seen` stays a list of strings, longest unsighted first, so an
            // older build reads it and keeps the newest of them
            "seen": seen,
            "seen_at": seen_at,
            "events": self.events.iter().map(Event::to_json).collect::<Vec<_>>(),
            "merge_state": self.merge_state.iter()
                .map(|(k, (s, at))| (k.clone(), json!({"s": s, "at": at})))
                .collect::<serde_json::Map<String, Value>>(),
            "merge_unknown": self.merge_unknown,
            "tracks": self.tracks.iter().map(|t| json!({
                "ticket": t.ticket, "repo": t.repo, "pr": t.pr, "sha": t.sha,
                "merged": t.merged_ms, "live": t.live_ms, "deployed": t.deployed,
            })).collect::<Vec<_>>(),
        })
    }

    /// A watcher for `repos` that carries on from a saved [`to_json`]
    /// (anything unreadable starts fresh). Repositories no longer configured
    /// are dropped.
    ///
    /// [`to_json`]: Periscope::to_json
    pub fn from_json(repos: Vec<RepoCfg>, v: &Value) -> Periscope {
        let mut p = Periscope::new(repos);
        if v["periscope"] != 2 {
            return p;
        }
        let names: Vec<String> = p.repos.iter().map(|c| c.repo.clone()).collect();
        let known = |r: &str| names.iter().any(|n| n == r);
        for (k, c) in v["main"].as_object().into_iter().flatten() {
            if let (Some((repo, _)), Some(red), Some(at_ms)) =
                (k.split_once('\u{1f}'), c["red"].as_bool(), c["at"].as_i64())
                && known(repo)
            {
                p.main.insert(
                    k.clone(),
                    Colour {
                        red,
                        at_ms,
                        run: c["run"].as_u64().unwrap_or(0),
                        created_ms: c["created"].as_i64().unwrap_or(0),
                        workflow_id: c["workflow_id"].as_u64().unwrap_or(0),
                    },
                );
            }
        }
        for (k, x) in v["sched"].as_object().into_iter().flatten() {
            if let (Some((repo, wf)), Some(last)) = (k.split_once('\u{1f}'), x["last"].as_i64())
                && known(repo)
                && !wf.is_empty()
                && wf.len() <= 200
                && p.sched.len() < MAX_SAVED_REPOS * KEEP_SCHED
            {
                p.sched.insert(
                    k.clone(),
                    Sched {
                        bad_in_row: x["bad"]
                            .as_u64()
                            .and_then(|n| u32::try_from(n).ok())
                            .unwrap_or(0),
                        since_ms: x["since"].as_i64().unwrap_or(0),
                        bad_url: x["url"]
                            .as_str()
                            .filter(|u| u.starts_with("https://") && u.len() <= 300)
                            .unwrap_or("")
                            .to_string(),
                        last_run_ms: last,
                        period_ms: x["period"].as_i64().filter(|g| *g > 0),
                        wf_id: x["wf"].as_u64().unwrap_or(0),
                        missing: x["missing"].as_bool().unwrap_or(false),
                        flagged: x["flagged"].as_bool().unwrap_or(false),
                        run: x["run"].as_u64().unwrap_or(0),
                        run_ms: x["run_ms"].as_i64().unwrap_or(0),
                    },
                );
            }
        }
        for (k, x) in v["wf_read_err"].as_object().into_iter().flatten() {
            if let (Some((repo, path)), Some(at), Some(why)) =
                (k.split_once('\u{1f}'), x["at"].as_i64(), x["why"].as_str())
                && known(repo)
                && workflow_file_path(path) == Some(path)
                && why.starts_with(&format!("workflow file {path} could not be read ("))
                && p.wf_read_err.len() < MAX_SAVED_REPOS * KEEP_SCHED
            {
                let why = why.chars().filter(|c| !c.is_control() && !invisible(*c));
                p.wf_read_err
                    .insert(k.clone(), (at, why.take(400).collect()));
            }
        }
        for (repo, e) in v["sched_err"].as_object().into_iter().flatten() {
            if let Some(e) = e.as_str()
                && known(repo)
            {
                p.sched_err
                    .insert(repo.clone(), e.chars().take(200).collect());
            }
        }
        if let (Some(n), Some(since)) = (
            v["door_refused"]["n"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok()),
            v["door_refused"]["since"].as_i64(),
        ) {
            p.set_door_refused(Some((n, since)));
        }
        for (i, k) in v["seen"].as_array().into_iter().flatten().enumerate() {
            if let Some(k) = k.as_str() {
                p.seen
                    .sight(k.to_string(), v["seen_at"][i].as_i64().unwrap_or(0));
            }
        }
        p.seen.trim();
        for e in v["events"].as_array().into_iter().flatten() {
            if let Some(e) = Event::from_json(e)
                && known(&e.repo)
            {
                p.events.push_back(e);
            }
        }
        while p.events.len() > KEEP_EVENTS {
            p.events.pop_front();
        }
        for x in v["tracks"].as_array().into_iter().flatten() {
            if let (Some(ticket), Some(repo), Some(pr), Some(sha), Some(merged_ms)) = (
                x["ticket"].as_str().filter(|t| ledger::valid_ticket(t)),
                x["repo"].as_str().filter(|r| known(r)),
                x["pr"].as_u64(),
                x["sha"].as_str().filter(|s| valid_sha(s)),
                x["merged"].as_i64(),
            ) {
                p.tracks.push(Track {
                    ticket: ticket.to_string(),
                    repo: repo.to_string(),
                    pr,
                    sha: sha.to_string(),
                    merged_ms,
                    live_ms: x["live"].as_i64(),
                    deployed: x["deployed"]
                        .as_str()
                        .filter(|s| valid_sha(s))
                        .map(str::to_string),
                });
            }
        }
        p.tracks.truncate(KEEP_TRACKS);
        for (k, x) in v["merge_state"].as_object().into_iter().flatten() {
            if let (Some((repo, _)), Some(state), Some(at)) =
                (k.split_once('#'), x["s"].as_str(), x["at"].as_i64())
                && known(repo)
                && state.len() <= 16
                && state.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
            {
                p.merge_state.insert(k.clone(), (state.to_string(), at));
            }
        }
        for (k, at) in v["merge_unknown"].as_object().into_iter().flatten() {
            if let (Some((repo, _)), Some(at)) = (k.split_once('#'), at.as_i64())
                && known(repo)
            {
                p.merge_unknown.insert(k.clone(), at);
            }
        }
        for (r, s) in v["state"].as_object().into_iter().flatten() {
            if !known(r) {
                continue;
            }
            let pr_facts = s["open_prs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| Some((x["pr"].as_u64()?, prstate::load_facts(x)?)))
                .collect();
            let open = s["open_prs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| {
                    Some(Pr {
                        number: x["pr"].as_u64()?,
                        title: str_of(x, "title"),
                        author: String::new(),
                        branch: str_of(x, "branch").chars().take(255).collect(),
                        head_sha: x["sha"]
                            .as_str()
                            .filter(|s| valid_sha(s))
                            .map(str::to_string),
                        draft: x["draft"].as_bool().unwrap_or(false),
                        state: "open",
                        updated_ms: x["updated"].as_i64().unwrap_or(0),
                        created_ms: x["created"].as_i64().unwrap_or(0),
                        merged_ms: None,
                        refs: strings(&x["refs"]),
                        closes: Vec::new(),
                        merge_sha: None,
                        trusted: x["trusted"].as_bool().unwrap_or(false),
                        // an older file: no titles until the next poll
                        titled: x["titled"].as_bool().unwrap_or(false),
                    })
                })
                .collect();
            let runs = s["runs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| {
                    Some(Run {
                        id: x["id"].as_u64()?,
                        workflow: str_of(x, "workflow"),
                        workflow_id: 0,
                        branch: String::new(),
                        event: String::new(),
                        head_repo: String::new(),
                        status: str_of(x, "status"),
                        conclusion: None,
                        created_ms: 0,
                        updated_ms: 0,
                        url: String::new(),
                        head_sha: String::new(),
                        attempt: 1,
                    })
                })
                .collect();
            let jobs = s["jobs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| {
                    Some(Job {
                        run_id: x["run"].as_u64()?,
                        workflow: str_of(x, "workflow"),
                        branch: str_of(x, "branch"),
                        name: str_of(x, "job"),
                        status: str_of(x, "status"),
                        runner: str_of(x, "runner"),
                        labels: strings(&x["labels"]).into_iter().take(8).collect(),
                        started_ms: x["started"].as_i64(),
                    })
                })
                .take(MAX_JOBS)
                .collect();
            p.state.insert(
                r.clone(),
                RepoState {
                    open,
                    pr_facts,
                    main_done: prstate::load_main_runs(&s["main_runs"]),
                    runs,
                    jobs,
                    jobs_read: s["jobs_read"].as_bool().unwrap_or(false),
                    polled_ms: s["polled"].as_i64(),
                    error: s["error"].as_str().map(clean),
                    ..RepoState::default()
                },
            );
        }
        p
    }

    /// A read-only view of a saved [`to_json`] with no configuration at
    /// hand (`brief` uses it): the repositories come from the saved
    /// `"repos"` list, or, for an older file without it, from the saved
    /// state's keys with each one's team taken from its events.
    ///
    /// [`to_json`]: Periscope::to_json
    pub fn from_saved(v: &Value) -> Periscope {
        let mut repos: Vec<RepoCfg> = v["repos"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| {
                let repo = c["repo"].as_str().filter(|r| valid_repo(r))?;
                let mut cfg = RepoCfg::new(repo, &clean(c["team"].as_str().unwrap_or("")));
                if let Some(m) = c["main"].as_str().filter(|m| valid_branch(m)) {
                    cfg.main = m.to_string();
                }
                Some(cfg)
            })
            .take(MAX_SAVED_REPOS)
            .collect();
        if repos.is_empty() {
            for r in v["state"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(r, _)| r)
                .filter(|r| valid_repo(r))
                .take(MAX_SAVED_REPOS)
            {
                let team = v["events"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|e| e["repo"].as_str() == Some(r))
                    .and_then(|e| e["team"].as_str())
                    .unwrap_or("");
                repos.push(RepoCfg::new(r, &clean(team)));
            }
        }
        Periscope::from_json(repos, v)
    }

    /// The kept events, in the order they were noticed.
    pub fn events(&self) -> impl Iterator<Item = &Event> {
        self.events.iter()
    }
}

/// The `flynnos-periscope` commands (name, synopsis, help), for the GEM
/// pages. The binary is built with the `service` feature.
pub const COMMANDS: &[(&str, &str, &str)] = &[
    (
        "run",
        "run --config FILE",
        "poll the configured GitHub repositories every interval_s seconds, each with its owner's read-only token, keep state.json (pull requests, runs, scheduled runs on main, jobs and runners as outside facts) and append new events to events.jsonl in state_dir; with [ledger], link each ticket a pull request names, comment merges on it and move it to its merged, check live state (never close it), and keep one ticket per bad scheduled job (opened after two bad runs in a row or a missing run, reopened if closed and bad again, commented when it is well again, never closed; a workflow GitHub lists as deleted, switched off by a person or renamed away is never called missing, and a write the door refuses is kept and counted in the brief) through the MCP door as agent periscope; with [webhook], take GitHub's HMAC-signed webhook deliveries on a loopback port (behind Caddy's one path /hooks/github) and poll the named repository's token early, never closer than min_gap_s to its last poll",
    ),
    (
        "check-config",
        "check-config --config FILE",
        "check the config file and every token file's owner and mode, print a one-line summary, never a token",
    ),
];

/// The one path GitHub posts webhook deliveries to (Caddy proxies exactly
/// this path, every method, to `[webhook] listen`).
pub const WEBHOOK_PATH: &str = "/hooks/github";

/// The webhook events that hurry the poll. `ping` (sent when the hook is
/// made) is answered too; every other event is refused like a stranger.
pub const WEBHOOK_EVENTS: &[&str] = &[
    "pull_request",
    "workflow_run",
    "workflow_job",
    "check_suite",
    "push",
    "release",
];

/// The `[webhook]` keys of the `flynnos-periscope` config (name, help), for
/// the GEM pages. The parser refuses any other key (a test keeps the two
/// equal).
pub const WEBHOOK_KEYS: &[(&str, &str)] = &[
    (
        "listen",
        "string, required: a loopback address and port such as 127.0.0.1:8790 where PERISCOPE takes GitHub webhook deliveries; Caddy proxies the one path /hooks/github on the Portal host to it, and any address beyond loopback is refused",
    ),
    (
        "secret_file",
        "absolute path, required: the file holding the webhook secret GitHub signs each delivery with (HMAC-SHA256, X-Hub-Signature-256); one word of at least 20 characters, mode 0600 or 0400, owned by the service user; never logged",
    ),
    (
        "min_gap_s",
        "whole seconds, default 30 (10 to interval_s): the closest a delivery may bring a token's next poll to its last one; the rate cap and the job budget count with it",
    ),
];

pub mod ledger;
mod prstate;
pub use prstate::{
    CheckRun, CiState, KEEP_MAIN_RUNS, MainRun, PrFacts, Review, ci_state, parse_check_runs,
    parse_reviews,
};

#[cfg(feature = "service")]
pub mod config;
#[cfg(feature = "service")]
pub mod deliver;
#[cfg(feature = "service")]
pub mod https;
#[cfg(feature = "service")]
pub mod service;
#[cfg(feature = "service")]
pub mod webhook;

#[cfg(test)]
mod tests;
