//! PERISCOPE core (orientation Stage 5): GitHub as observed facts.
//!
//! Agents should never need to check GitHub themselves. A small task on
//! ARCADE calls [`Periscope::poll`] about once a minute with a read-only
//! token behind an [`Http`] transport. Per repository it reads three REST
//! lists (recent pull requests, workflow runs, releases), each with its
//! ETag, so an unchanged list costs a `304` and no rate limit.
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
//! [`ft_refs`] finds the `FT-n` tickets a pull request names (auto-link), and
//! [`Periscope::brief_section`] is the `github` block of `brief`.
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
/// Events kept for `brief` (newest last).
pub const KEEP_EVENTS: usize = 200;
/// Seen keys remembered per kind, oldest dropped first.
pub const KEEP_SEEN: usize = 500;
/// The most lines one `brief` section lists.
pub const BRIEF_LINES: usize = 10;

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
}

/// A transport reply.
#[derive(Clone, Debug, PartialEq)]
pub struct Resp {
    pub status: u16,
    pub etag: Option<String>,
    pub body: String,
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
    pub draft: bool,
    /// `open`, `merged` or `closed`.
    pub state: &'static str,
    pub updated_ms: i64,
    pub merged_ms: Option<i64>,
    /// The `FT-n` tickets named in the title, branch or body.
    pub refs: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub id: u64,
    pub workflow: String,
    pub branch: String,
    /// `queued`, `in_progress`, `completed`, …
    pub status: String,
    pub conclusion: Option<String>,
    pub updated_ms: i64,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub tag: String,
    pub published_ms: i64,
}

/// The live projection of one repository.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RepoState {
    pub prs: Vec<Pr>,
    pub runs: Vec<Run>,
    pub releases: Vec<Release>,
    /// When the last poll that read everything finished.
    pub polled_ms: Option<i64>,
    /// The last poll's problem, if it had one.
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum EventKind {
    Merged {
        pr: u64,
        title: String,
        refs: Vec<String>,
    },
    MainRed {
        workflow: String,
        url: String,
    },
    MainGreen {
        workflow: String,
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
    pub kind: EventKind,
}

impl Event {
    /// The plain line `brief` shows.
    pub fn line(&self) -> String {
        let name = self.repo.rsplit('/').next().unwrap_or(&self.repo);
        match &self.kind {
            EventKind::Merged { pr, title, .. } => {
                format!("PR #{pr} merged in {name} ({}): {title}", self.team)
            }
            EventKind::MainRed { workflow, .. } => {
                format!("CI red on {name}'s main ({workflow})")
            }
            EventKind::MainGreen { workflow } => {
                format!("CI green again on {name}'s main ({workflow})")
            }
            EventKind::Release { tag } => format!("{name} released {tag}"),
        }
    }

    /// A stable key: the same change always has the same key.
    pub fn key(&self) -> String {
        match &self.kind {
            EventKind::Merged { pr, .. } => format!("{}#{pr}:merged", self.repo),
            EventKind::MainRed { workflow, .. } => {
                format!("{}:{workflow}:red@{}", self.repo, self.at_ms)
            }
            EventKind::MainGreen { workflow } => {
                format!("{}:{workflow}:green@{}", self.repo, self.at_ms)
            }
            EventKind::Release { tag } => format!("{}@{tag}", self.repo),
        }
    }

    pub fn to_json(&self) -> Value {
        let mut v = json!({"repo": self.repo, "team": self.team, "at": self.at_ms,
                           "line": self.line()});
        match &self.kind {
            EventKind::Merged { pr, title, refs } => {
                v["kind"] = json!("merged");
                v["pr"] = json!(pr);
                v["title"] = json!(title);
                v["refs"] = json!(refs);
            }
            EventKind::MainRed { workflow, url } => {
                v["kind"] = json!("main_red");
                v["workflow"] = json!(workflow);
                v["url"] = json!(url);
            }
            EventKind::MainGreen { workflow } => {
                v["kind"] = json!("main_green");
                v["workflow"] = json!(workflow);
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
                refs: v["refs"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|r| r.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default(),
            },
            "main_red" => EventKind::MainRed {
                workflow: s("workflow")?,
                url: s("url").unwrap_or_default(),
            },
            "main_green" => EventKind::MainGreen {
                workflow: s("workflow")?,
            },
            "release" => EventKind::Release { tag: s("tag")? },
            _ => return None,
        };
        Some(Event {
            repo: s("repo")?,
            team: s("team")?,
            at_ms: v["at"].as_i64()?,
            kind,
        })
    }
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
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || sec > 60 {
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

/// The `FT-n` ticket ids named in `text`, in order, without repeats.
/// `FT-12` counts; `XFT-12`, `FT-` and `FT-12a` do not.
pub fn ft_refs(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let b = text.as_bytes();
    let mut i = 0;
    while let Some(off) = text[i..].find("FT-") {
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

fn str_of(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or("").to_string()
}

fn time_of(v: &Value, k: &str) -> Option<i64> {
    v[k].as_str().and_then(parse_time)
}

/// The pull requests in a `GET /repos/{r}/pulls?state=all` reply.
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
            let refs = ft_refs(&format!("{title}\n{branch}\n{}", str_of(p, "body")));
            Some(Pr {
                number: p["number"].as_u64()?,
                title,
                author: p["user"]["login"].as_str().unwrap_or("").to_string(),
                branch,
                draft: p["draft"].as_bool().unwrap_or(false),
                state,
                updated_ms: time_of(p, "updated_at").unwrap_or(0),
                merged_ms,
                refs,
            })
        })
        .collect())
}

/// The runs in a `GET /repos/{r}/actions/runs` reply, newest first.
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
                workflow: str_of(r, "name"),
                branch: str_of(r, "head_branch"),
                status: str_of(r, "status"),
                conclusion: r["conclusion"].as_str().map(str::to_string),
                updated_ms: time_of(r, "updated_at").unwrap_or(0),
                url: str_of(r, "html_url"),
            })
        })
        .collect())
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

fn red(conclusion: &str) -> bool {
    matches!(conclusion, "failure" | "timed_out" | "startup_failure")
}

/// A bounded set of seen keys, oldest dropped first.
#[derive(Clone, Debug, Default, PartialEq)]
struct Seen(VecDeque<String>);

impl Seen {
    fn has(&self, k: &str) -> bool {
        self.0.iter().any(|x| x == k)
    }
    fn add(&mut self, k: String) {
        if !self.has(&k) {
            self.0.push_back(k);
            while self.0.len() > KEEP_SEEN {
                self.0.pop_front();
            }
        }
    }
}

/// The watcher: projection, events and what it has already reported.
#[derive(Clone, Debug, Default)]
pub struct Periscope {
    repos: Vec<RepoCfg>,
    /// path -> (etag, body) from the last 200 reply; not saved.
    cache: HashMap<String, (String, String)>,
    pub state: BTreeMap<String, RepoState>,
    /// `(repo, workflow)` -> was main red at its last completed run.
    main_red: BTreeMap<String, bool>,
    seen: Seen,
    events: VecDeque<Event>,
}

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

    fn fetch(&mut self, http: &mut dyn Http, path: &str) -> Result<String, String> {
        let etag = self.cache.get(path).map(|(e, _)| e.as_str());
        let r = http.get(path, etag)?;
        match r.status {
            304 => self
                .cache
                .get(path)
                .map(|(_, b)| b.clone())
                .ok_or_else(|| format!("{path}: 304 with nothing cached")),
            200 => {
                if let Some(e) = r.etag {
                    self.cache.insert(path.to_string(), (e, r.body.clone()));
                }
                Ok(r.body)
            }
            s => Err(format!("{path}: HTTP {s}")),
        }
    }

    /// Read every repository once; returns the new events (already added to
    /// the kept list). A repository that fails keeps its old projection and
    /// records the error.
    pub fn poll(&mut self, http: &mut dyn Http, now_ms: i64) -> Vec<Event> {
        let mut out = Vec::new();
        for cfg in self.repos.clone() {
            let r = &cfg.repo;
            let got = (|| {
                let pulls = self.fetch(
                    http,
                    &format!("/repos/{r}/pulls?state=all&sort=updated&direction=desc&per_page=30"),
                )?;
                let runs = self.fetch(http, &format!("/repos/{r}/actions/runs?per_page=30"))?;
                let rels = self.fetch(http, &format!("/repos/{r}/releases?per_page=5"))?;
                Ok::<_, String>((
                    parse_pulls(&pulls)?,
                    parse_runs(&runs)?,
                    parse_releases(&rels)?,
                ))
            })();
            let st = self.state.entry(r.clone()).or_default();
            match got {
                Err(e) => st.error = Some(e),
                Ok((prs, runs, releases)) => {
                    let horizon = st
                        .polled_ms
                        .map_or(now_ms - FIRST_LOOK_MS, |t| t - SLACK_MS);
                    *st = RepoState {
                        prs,
                        runs,
                        releases,
                        polled_ms: Some(now_ms),
                        error: None,
                    };
                    let st = st.clone();
                    out.extend(self.derive(&cfg, &st, horizon));
                }
            }
        }
        for e in &out {
            self.events.push_back(e.clone());
        }
        while self.events.len() > KEEP_EVENTS {
            self.events.pop_front();
        }
        out
    }

    fn derive(&mut self, cfg: &RepoCfg, st: &RepoState, horizon: i64) -> Vec<Event> {
        let mut out = Vec::new();
        let ev = |at_ms, kind| Event {
            repo: cfg.repo.clone(),
            team: cfg.team.clone(),
            at_ms,
            kind,
        };
        let mut merged: Vec<&Pr> = st.prs.iter().filter(|p| p.merged_ms.is_some()).collect();
        merged.sort_by_key(|p| p.merged_ms);
        for p in merged {
            let at = p.merged_ms.unwrap_or(0);
            let e = ev(
                at,
                EventKind::Merged {
                    pr: p.number,
                    title: p.title.clone(),
                    refs: p.refs.clone(),
                },
            );
            if !self.seen.has(&e.key()) {
                self.seen.add(e.key());
                if at >= horizon {
                    out.push(e);
                }
            }
        }
        // main's colour per workflow: its newest completed run with a verdict
        let mut latest: BTreeMap<&str, &Run> = BTreeMap::new();
        for run in &st.runs {
            let decided = run
                .conclusion
                .as_deref()
                .is_some_and(|c| c == "success" || red(c));
            if run.branch == cfg.main && run.status == "completed" && decided {
                latest
                    .entry(run.workflow.as_str())
                    .and_modify(|r| {
                        if run.updated_ms > r.updated_ms {
                            *r = run;
                        }
                    })
                    .or_insert(run);
            }
        }
        for (wf, run) in latest {
            let is_red = run.conclusion.as_deref().is_some_and(red);
            let k = format!("{}\u{1f}{wf}", cfg.repo);
            let was = self.main_red.insert(k, is_red);
            let kind = match (was, is_red) {
                (Some(false) | None, true) => EventKind::MainRed {
                    workflow: wf.to_string(),
                    url: run.url.clone(),
                },
                (Some(true), false) => EventKind::MainGreen {
                    workflow: wf.to_string(),
                },
                _ => continue,
            };
            let e = ev(run.updated_ms, kind);
            if !self.seen.has(&e.key()) {
                self.seen.add(e.key());
                if run.updated_ms >= horizon {
                    out.push(e);
                }
            }
        }
        for rel in &st.releases {
            let e = ev(
                rel.published_ms,
                EventKind::Release {
                    tag: rel.tag.clone(),
                },
            );
            if !self.seen.has(&e.key()) {
                self.seen.add(e.key());
                if rel.published_ms >= horizon {
                    out.push(e);
                }
            }
        }
        out.sort_by_key(|e| e.at_ms);
        out
    }

    /// The `github` block of `brief`: what happened since `since_ms`, main's
    /// red workflows, the run queue and the open pull requests (only the
    /// other teams' when `viewer_team` is given).
    pub fn brief_section(&self, since_ms: i64, now_ms: i64, viewer_team: Option<&str>) -> Value {
        let since: Vec<Value> = self
            .events
            .iter()
            .rev()
            .filter(|e| e.at_ms > since_ms)
            .take(BRIEF_LINES)
            .map(|e| json!({"at": e.at_ms, "line": e.line()}))
            .collect();
        let mut red_now = Vec::new();
        let mut open = Vec::new();
        let (mut running, mut queued) = (0, 0);
        let mut oldest_poll: Option<i64> = None;
        let mut errors = Vec::new();
        for cfg in &self.repos {
            let Some(st) = self.state.get(&cfg.repo) else {
                continue;
            };
            if let Some(e) = &st.error {
                errors.push(json!({"repo": cfg.name(), "error": e}));
            }
            if let Some(t) = st.polled_ms {
                oldest_poll = Some(oldest_poll.map_or(t, |o: i64| o.min(t)));
            }
            for (k, r) in &self.main_red {
                if let Some((repo, wf)) = k.split_once('\u{1f}')
                    && repo == cfg.repo
                    && *r
                {
                    red_now.push(json!({"repo": cfg.name(), "workflow": wf}));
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
            for p in st.prs.iter().filter(|p| p.state == "open") {
                open.push(json!({"repo": cfg.name(), "team": cfg.team, "pr": p.number,
                                 "title": p.title, "draft": p.draft}));
            }
        }
        let open_total = open.len();
        open.truncate(BRIEF_LINES);
        json!({
            "since": since,
            "main_red": red_now,
            "runs": {"running": running, "queued": queued},
            "open_prs": open,
            "open_prs_total": open_total,
            "age_s": oldest_poll.map(|t| (now_ms - t).max(0) / 1000),
            "errors": errors,
        })
    }

    /// What is saved between restarts: the projection, main's colours, the
    /// seen keys and the kept events (no ETags: the first poll after a
    /// restart reads everything once).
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
                        "open_prs": s.prs.iter().filter(|p| p.state == "open").map(|p| json!({
                            "pr": p.number, "title": p.title, "author": p.author,
                            "branch": p.branch, "draft": p.draft, "updated": p.updated_ms,
                            "refs": p.refs,
                        })).collect::<Vec<_>>(),
                        "runs": s.runs.iter().filter(|r| r.status != "completed").map(|r| json!({
                            "id": r.id, "workflow": r.workflow, "branch": r.branch,
                            "status": r.status, "updated": r.updated_ms,
                        })).collect::<Vec<_>>(),
                    }),
                )
            })
            .collect();
        json!({
            "periscope": 1,
            "state": state,
            "main_red": self.main_red,
            "seen": self.seen.0,
            "events": self.events.iter().map(Event::to_json).collect::<Vec<_>>(),
        })
    }

    /// A watcher for `repos` that carries on from a saved [`to_json`]
    /// (anything unreadable starts fresh). Repositories no longer configured
    /// are dropped.
    ///
    /// [`to_json`]: Periscope::to_json
    pub fn from_json(repos: Vec<RepoCfg>, v: &Value) -> Periscope {
        let mut p = Periscope::new(repos);
        if v["periscope"] != 1 {
            return p;
        }
        let names: Vec<String> = p.repos.iter().map(|c| c.repo.clone()).collect();
        let known = |r: &str| names.iter().any(|n| n == r);
        if let Some(m) = v["main_red"].as_object() {
            for (k, r) in m {
                if let (Some((repo, _)), Some(r)) = (k.split_once('\u{1f}'), r.as_bool())
                    && known(repo)
                {
                    p.main_red.insert(k.clone(), r);
                }
            }
        }
        for k in v["seen"].as_array().into_iter().flatten() {
            if let Some(k) = k.as_str() {
                p.seen.add(k.to_string());
            }
        }
        for e in v["events"].as_array().into_iter().flatten() {
            if let Some(e) = Event::from_json(e)
                && known(&e.repo)
            {
                p.events.push_back(e);
            }
        }
        if let Some(m) = v["state"].as_object() {
            for (r, s) in m {
                if !known(r) {
                    continue;
                }
                let prs = s["open_prs"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|x| {
                        Some(Pr {
                            number: x["pr"].as_u64()?,
                            title: str_of(x, "title"),
                            author: str_of(x, "author"),
                            branch: str_of(x, "branch"),
                            draft: x["draft"].as_bool().unwrap_or(false),
                            state: "open",
                            updated_ms: x["updated"].as_i64().unwrap_or(0),
                            merged_ms: None,
                            refs: x["refs"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|r| r.as_str().map(str::to_string))
                                .collect(),
                        })
                    })
                    .collect();
                p.state.insert(
                    r.clone(),
                    RepoState {
                        prs,
                        runs: Vec::new(),
                        releases: Vec::new(),
                        polled_ms: s["polled"].as_i64(),
                        error: s["error"].as_str().map(str::to_string),
                    },
                );
            }
        }
        p
    }

    /// The kept events, oldest first.
    pub fn events(&self) -> impl Iterator<Item = &Event> {
        self.events.iter()
    }
}

#[cfg(test)]
mod tests;
