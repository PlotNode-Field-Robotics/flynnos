//! What typed waits and standing checks read (FT-1913): the finished runs of
//! main, and for each open pull request its head commit, that commit's check
//! runs and its review state.
//!
//! A finished "check suite" or workflow is not proof of green: only the
//! conclusion of each check run on the exact head commit counts. A cancelled
//! run is not a failure, and not proof of success either.
//!
//! Check runs and reviews are in no list a poll already reads, so they cost
//! calls of their own. Those come out of [`crate::config::Config::detail_budget`],
//! the headroom under the hourly cap; with no headroom nothing is read and the
//! fields stay absent, which readers take as "cannot say".

use super::*;

/// Finished runs of main that are kept.
pub const KEEP_MAIN_RUNS: usize = 20;
/// Check runs kept per pull request (the verdict counts all that were read).
pub const KEEP_CHECKS: usize = 40;
/// Check runs that have not changed are read again after this long.
pub const CHECKS_REREAD_MS: i64 = 10 * 60 * 1000;
/// Reviews of an unchanged pull request are read again after this long.
pub const REVIEWS_REREAD_MS: i64 = 30 * 60 * 1000;
const PAGE: usize = 100;
const NAME_CHARS: usize = 100;

/// One finished push run of main.
#[derive(Clone, Debug, PartialEq)]
pub struct MainRun {
    pub created_ms: i64,
    /// GitHub's word, or `pending` for a re-run that has not finished.
    pub conclusion: String,
}

/// One check run of a commit.
#[derive(Clone, Debug, PartialEq)]
pub struct CheckRun {
    pub name: String,
    /// `None` while it has not finished.
    pub conclusion: Option<String>,
}

/// What the check runs of one commit say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CiState {
    Green,
    Red,
    Pending,
    /// No check run, not all of them read, or one was cancelled and nothing
    /// of the same name finished in its place.
    Unknown,
}

impl CiState {
    pub fn as_str(self) -> &'static str {
        match self {
            CiState::Green => "green",
            CiState::Red => "red",
            CiState::Pending => "pending",
            CiState::Unknown => "unknown",
        }
    }

    fn parse(s: &str) -> Option<CiState> {
        [
            CiState::Green,
            CiState::Red,
            CiState::Pending,
            CiState::Unknown,
        ]
        .into_iter()
        .find(|c| c.as_str() == s)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Review {
    Approved,
    ChangesRequested,
    None,
}

impl Review {
    pub fn as_str(self) -> &'static str {
        match self {
            Review::Approved => "approved",
            Review::ChangesRequested => "changes_requested",
            Review::None => "none",
        }
    }

    fn parse(s: &str) -> Option<Review> {
        [Review::Approved, Review::ChangesRequested, Review::None]
            .into_iter()
            .find(|r| r.as_str() == s)
    }
}

/// What was read of one open pull request, for one head commit.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PrFacts {
    pub sha: String,
    pub checks: Vec<CheckRun>,
    /// From the check runs alone; see [`PrFacts::shown_ci`].
    pub ci: Option<CiState>,
    /// When the check runs were last read.
    pub checked_ms: i64,
    /// A workflow run of this commit is unfinished, or ended after the check
    /// runs were read.
    pub moving: bool,
    pub review: Option<Review>,
    pub reviewed_ms: i64,
    /// The pull request's `updated` time when the reviews were read.
    pub review_of_ms: i64,
    /// The ETag of the check-run list (not saved).
    etag: Option<String>,
}

impl PrFacts {
    /// The verdict a reader gets. Green never stands while a run of the
    /// commit is still moving.
    pub fn shown_ci(&self) -> Option<CiState> {
        match self.ci {
            Some(CiState::Red) => Some(CiState::Red),
            Some(_) if self.moving => Some(CiState::Pending),
            other => other,
        }
    }
}

/// The finished push runs of main, newest first, at most
/// [`KEEP_MAIN_RUNS`]. Runs that say nothing (skipped, neutral, cancelled
/// for a newer run) are left out, so a reader may ask that every one of the
/// newest `n` is `success`.
pub(super) fn main_done(cfg: &RepoCfg, main_runs: &[Run], runs: &[Run]) -> Vec<MainRun> {
    let all: Vec<&Run> = main_runs.iter().chain(runs.iter()).collect();
    let mut own: Vec<&Run> = main_runs.iter().filter(|r| main_push(cfg, r)).collect();
    own.sort_by_key(|r| std::cmp::Reverse((r.created_ms, r.id)));
    own.into_iter()
        .filter_map(|r| {
            let conclusion = if r.status != "completed" {
                // a first run says nothing yet; a re-run must not leave the
                // older successes to speak for the run it is redoing
                (r.attempt > 1).then(|| "pending".to_string())?
            } else {
                match r.conclusion.as_deref()? {
                    "skipped" | "neutral" => return None,
                    "cancelled" if superseded(r, &all) => return None,
                    c => clean(c).chars().take(20).collect(),
                }
            };
            Some(MainRun {
                created_ms: r.created_ms,
                conclusion,
            })
        })
        .take(KEEP_MAIN_RUNS)
        .collect()
}

/// The check runs of `sha` in a `GET /repos/{r}/commits/{sha}/check-runs`
/// reply, and whether that was all of them.
pub fn parse_check_runs(body: &str, sha: &str) -> Result<(Vec<CheckRun>, bool), String> {
    let v: Value = serde_json::from_str(body).map_err(|e| format!("check runs: {e}"))?;
    let arr = v["check_runs"]
        .as_array()
        .ok_or("check runs: no check_runs")?;
    let complete = v["total_count"]
        .as_u64()
        .is_some_and(|t| t <= arr.len() as u64);
    let checks = arr
        .iter()
        .filter(|c| c["head_sha"].as_str() == Some(sha))
        .map(|c| CheckRun {
            name: clean(c["name"].as_str().unwrap_or(""))
                .chars()
                .take(NAME_CHARS)
                .collect(),
            conclusion: (c["status"] == "completed")
                .then(|| c["conclusion"].as_str())
                .flatten()
                .map(|s| clean(s).chars().take(20).collect()),
        })
        .collect();
    Ok((checks, complete))
}

/// What the check runs of one commit say.
pub fn ci_state(checks: &[CheckRun], complete: bool) -> CiState {
    if checks
        .iter()
        .any(|c| c.conclusion.as_deref().is_some_and(red))
    {
        return CiState::Red;
    }
    if checks.iter().any(|c| c.conclusion.is_none()) {
        return CiState::Pending;
    }
    let passed = |c: &CheckRun| matches!(c.conclusion.as_deref(), Some("success"));
    let quiet = |c: &CheckRun| matches!(c.conclusion.as_deref(), Some("skipped" | "neutral"));
    // cancelled, stale and the like: fine only when a run of the same name
    // passed
    let settled = checks
        .iter()
        .all(|c| passed(c) || quiet(c) || checks.iter().any(|o| o.name == c.name && passed(o)));
    if complete && settled && checks.iter().any(passed) {
        CiState::Green
    } else {
        CiState::Unknown
    }
}

/// The review state in a `GET /repos/{r}/pulls/{n}/reviews` reply (oldest
/// first). Only the owner's and collaborators' reviews count: anyone can
/// review a public repository. An approval counts only for `sha`; a request
/// for changes stands until its author approves or it is dismissed. `None`
/// when the page was full, so the newest reviews may be missing. No review
/// text is kept.
pub fn parse_reviews(body: &str, sha: &str) -> Result<Option<Review>, String> {
    let v: Value = serde_json::from_str(body).map_err(|e| format!("reviews: {e}"))?;
    let arr = v.as_array().ok_or("reviews: not a list")?;
    if arr.len() >= PAGE {
        return Ok(None);
    }
    // reviewer -> their standing verdict
    let mut by: BTreeMap<&str, (Review, bool)> = BTreeMap::new();
    for r in arr {
        let assoc = r["author_association"].as_str().unwrap_or("");
        let Some(who) = r["user"]["login"].as_str() else {
            continue;
        };
        if !trusted_author(assoc) {
            continue;
        }
        match r["state"].as_str() {
            Some("APPROVED") => {
                by.insert(
                    who,
                    (Review::Approved, r["commit_id"].as_str() == Some(sha)),
                );
            }
            Some("CHANGES_REQUESTED") => {
                by.insert(who, (Review::ChangesRequested, true));
            }
            Some("DISMISSED") => {
                by.remove(who);
            }
            // a comment leaves the reviewer's verdict as it was
            _ => {}
        }
    }
    Ok(Some(
        if by.values().any(|(r, _)| *r == Review::ChangesRequested) {
            Review::ChangesRequested
        } else if by.values().any(|(r, now)| *r == Review::Approved && *now) {
            Review::Approved
        } else {
            Review::None
        },
    ))
}

#[derive(Clone, Copy)]
enum Read {
    Checks,
    Reviews,
}

impl Periscope {
    /// How many check-run and review lists one poll may read in all
    /// (default 0: none).
    pub fn set_detail_budget(&mut self, n: usize) {
        self.detail_budget = n;
    }

    /// Bring `facts` up to date for the open pull requests of `st`: closed
    /// ones and old head commits are dropped, then at most `budget` lists are
    /// read, trusted pull requests first and the longest unread first. A
    /// failed read keeps what was known.
    pub(super) fn read_pr_facts(
        &mut self,
        http: &mut dyn Http,
        cfg: &RepoCfg,
        st: &mut RepoState,
        budget: usize,
        now_ms: i64,
    ) -> usize {
        let mut facts = std::mem::take(&mut st.pr_facts);
        facts.retain(|n, f| {
            st.open
                .iter()
                .any(|p| p.number == *n && p.head_sha.as_deref() == Some(f.sha.as_str()))
        });
        let moving = |f: &PrFacts| {
            st.runs.iter().any(|r| {
                r.head_sha == f.sha && (r.status != "completed" || r.updated_ms > f.checked_ms)
            })
        };
        let mut due: Vec<(bool, i64, u64, u8)> = Vec::new();
        for p in &st.open {
            if p.head_sha.is_none() {
                continue;
            }
            let f = facts.get(&p.number);
            let checks = f.is_none_or(|f| {
                f.ci.is_none()
                    || f.ci == Some(CiState::Pending)
                    || moving(f)
                    || now_ms - f.checked_ms >= CHECKS_REREAD_MS
            });
            if checks {
                let at = f.map_or(0, |f| f.checked_ms);
                due.push((!p.trusted, at, p.number, 0));
            }
            let reviews = f.is_none_or(|f| {
                f.review.is_none()
                    || f.review_of_ms != p.updated_ms
                    || now_ms - f.reviewed_ms >= REVIEWS_REREAD_MS
            });
            if reviews {
                let at = f.map_or(0, |f| f.reviewed_ms);
                due.push((!p.trusted, at, p.number, 1));
            }
        }
        due.sort_unstable();
        let mut used = 0;
        for (_, _, n, kind) in due.into_iter().take(budget) {
            let Some((sha, updated)) = st
                .open
                .iter()
                .find(|p| p.number == n)
                .and_then(|p| Some((p.head_sha.clone()?, p.updated_ms)))
            else {
                continue;
            };
            used += 1;
            let f = facts.entry(n).or_insert_with(|| PrFacts {
                sha: sha.clone(),
                ..PrFacts::default()
            });
            let kind = if kind == 0 {
                Read::Checks
            } else {
                Read::Reviews
            };
            self.read_fact(http, cfg, n, f, kind, updated, now_ms);
        }
        for f in facts.values_mut() {
            f.moving = moving(f);
        }
        st.pr_facts = facts;
        used
    }

    #[allow(clippy::too_many_arguments)]
    fn read_fact(
        &self,
        http: &mut dyn Http,
        cfg: &RepoCfg,
        n: u64,
        f: &mut PrFacts,
        kind: Read,
        updated_ms: i64,
        now_ms: i64,
    ) {
        match kind {
            Read::Checks => {
                // the ETag lives with the pull request, not in the page
                // cache: that one is keyed by path and would grow with every
                // head commit
                let Ok(r) = http.get(&cfg.check_runs_path(&f.sha), f.etag.as_deref()) else {
                    return;
                };
                match r.status {
                    304 => f.checked_ms = now_ms,
                    // not allowed to read them: cannot say, and not asked
                    // again for a while
                    403 if r.retry_after_s.is_none() => {
                        f.ci = Some(CiState::Unknown);
                        f.checked_ms = now_ms;
                    }
                    200 => {
                        if let Ok((mut checks, complete)) = parse_check_runs(&r.body, &f.sha) {
                            f.ci = Some(ci_state(&checks, complete));
                            checks.retain(|c| c.conclusion.is_some());
                            checks.truncate(KEEP_CHECKS);
                            f.checks = checks;
                            f.checked_ms = now_ms;
                            f.etag = r.etag;
                        }
                    }
                    _ => {}
                }
            }
            Read::Reviews => {
                let Ok(r) = http.get(&cfg.reviews_path(n), None) else {
                    return;
                };
                if r.status == 200
                    && let Ok(review) = parse_reviews(&r.body, &f.sha)
                {
                    f.review = review;
                    f.reviewed_ms = now_ms;
                    f.review_of_ms = updated_ms;
                }
            }
        }
    }
}

/// The saved fields of one open pull request's facts, added to its row. A
/// field that is absent was not read.
pub(super) fn save_facts(row: &mut Value, f: &PrFacts, trusted: bool) {
    if let Some(ci) = f.shown_ci() {
        row["ci"] = json!(ci.as_str());
        row["checked"] = json!(f.checked_ms);
        row["checks"] = f
            .checks
            .iter()
            .filter(|_| trusted)
            .map(|c| json!({"name": c.name, "conclusion": c.conclusion}))
            .collect();
    }
    if let Some(r) = f.review {
        row["review"] = json!(r.as_str());
        row["reviewed"] = json!(f.reviewed_ms);
        row["review_of"] = json!(f.review_of_ms);
    }
}

/// The facts in a saved row, when it holds any. An older file holds none.
pub(super) fn load_facts(row: &Value) -> Option<PrFacts> {
    let sha = row["sha"].as_str().filter(|s| valid_sha(s))?.to_string();
    let ci = row["ci"].as_str().and_then(CiState::parse);
    let review = row["review"].as_str().and_then(Review::parse);
    if ci.is_none() && review.is_none() {
        return None;
    }
    let checks = row["checks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            Some(CheckRun {
                name: clean(c["name"].as_str()?)
                    .chars()
                    .take(NAME_CHARS)
                    .collect(),
                conclusion: Some(clean(c["conclusion"].as_str()?).chars().take(20).collect()),
            })
        })
        .take(KEEP_CHECKS)
        .collect();
    Some(PrFacts {
        sha,
        checks,
        ci,
        checked_ms: row["checked"].as_i64().unwrap_or(0),
        review,
        reviewed_ms: row["reviewed"].as_i64().unwrap_or(0),
        review_of_ms: row["review_of"].as_i64().unwrap_or(0),
        ..PrFacts::default()
    })
}

/// The saved runs of main.
pub(super) fn load_main_runs(v: &Value) -> Vec<MainRun> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            Some(MainRun {
                created_ms: r["created"].as_i64()?,
                conclusion: clean(r["conclusion"].as_str()?).chars().take(20).collect(),
            })
        })
        .take(KEEP_MAIN_RUNS)
        .collect()
}
