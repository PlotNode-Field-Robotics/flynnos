//! The Home Assistant Supervisor, for a Tentacle that runs as an HA app
//! (add-on). Kora coverage brief, part 3, PR H1 (epic FT-821).
//!
//! It reads the Supervisor API with the app's own token, which the
//! Supervisor puts in the app's environment (`SUPERVISOR_TOKEN`; the
//! config names the variable, never the value). The app asks for the
//! lowest role, `hassio_role: default`, which may read the `info`
//! endpoints and nothing else.
//!
//! Hard rules, held by the types and proved by `tests/supervisor.rs`:
//!
//! * Only `GET`, and only the paths in [`Endpoint::ALL`]: `/info`,
//!   `/host/info`, `/os/info`, `/core/info`, `/supervisor/info`,
//!   `/resolution/info` and `/backups/info`. The transport takes an
//!   [`Endpoint`], not a path, so no other request can be built.
//! * Never a service call, a `POST`, or anything that changes state. HA
//!   also runs power equipment (RL-60); this collector only reads.
//! * The only host is the compiled-in [`SUPERVISOR_URL`]
//!   (`http://supervisor`, the plain-http exception for this collector
//!   only; `config::url_ok` is unchanged). Tests may point the client at
//!   a loopback port, nothing else. No proxy, no redirects.
//! * The token is sent only in the `Authorization` header to that host.
//!   It is never logged, put in an error, an event or a collector state.
//!   Errors carry the path and the HTTP status, never a reply body.
//! * Each poll has one total deadline ([`POLL_DEADLINE`], or the interval
//!   when that is shorter, never under [`MIN_POLL_DEADLINE`]): every
//!   request gets only the time left, and an endpoint not reached in time
//!   is skipped and reported. A slow or hung Supervisor can't make a poll
//!   outlast its interval.
//!
//! Only parsed fields leave: versions, flags, counts, issue types and
//! app slugs. Host names, IP addresses and disk ids in the replies are
//! never read. Every event goes through the normal pipeline, so the
//! scrubber runs on it like on any log line.
//!
//! Each change becomes one event, on the change: an update that appears,
//! an "unhealthy" or "unsupported" reason, a Supervisor issue added or
//! cleared, an app in the `error` state, and "no backup in N days"
//! (reminded once a day while it lasts). A sample with the numbers goes
//! out on every poll.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use kora_core::wire::MAX_FIELD_VALUE;
use kora_core::{Event, Severity, Source};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::{Poll, cut};
use crate::util::Edge;

/// The Supervisor, as an app sees it. The only host the token goes to.
pub const SUPERVISOR_URL: &str = "http://supervisor";

/// The environment variable the Supervisor puts the app's token in.
pub const DEFAULT_TOKEN_ENV: &str = "SUPERVISOR_TOKEN";

/// The longest one poll (all seven reads together) may take.
pub const POLL_DEADLINE: Duration = Duration::from_secs(30);

/// The shortest deadline a poll gets, whatever the interval (an interval
/// of 0 must not skip every endpoint).
pub const MIN_POLL_DEADLINE: Duration = Duration::from_secs(1);

/// The longest one request may take, within the poll's deadline.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// One endpoint the collector may read. There is no other way to make a
/// request: the transport takes one of these.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Endpoint {
    /// `/info`: the overall state and whether the system is supported.
    Info,
    /// `/host/info`: disk total and used, boot time, kernel.
    HostInfo,
    /// `/os/info`: the OS version and update.
    OsInfo,
    /// `/core/info`: HA Core's version and update.
    CoreInfo,
    /// `/supervisor/info`: the Supervisor's version and update, health,
    /// and the installed apps with their updates and states.
    SupervisorInfo,
    /// `/resolution/info`: issues, suggestions, unhealthy and unsupported.
    ResolutionInfo,
    /// `/backups/info`: the backups, for the newest one's date.
    BackupsInfo,
}

impl Endpoint {
    /// The whole allowlist, in the order a poll reads it.
    pub const ALL: [Endpoint; 7] = [
        Endpoint::Info,
        Endpoint::HostInfo,
        Endpoint::OsInfo,
        Endpoint::CoreInfo,
        Endpoint::SupervisorInfo,
        Endpoint::ResolutionInfo,
        Endpoint::BackupsInfo,
    ];

    /// The path (always read with `GET`).
    pub fn path(self) -> &'static str {
        match self {
            Endpoint::Info => "/info",
            Endpoint::HostInfo => "/host/info",
            Endpoint::OsInfo => "/os/info",
            Endpoint::CoreInfo => "/core/info",
            Endpoint::SupervisorInfo => "/supervisor/info",
            Endpoint::ResolutionInfo => "/resolution/info",
            Endpoint::BackupsInfo => "/backups/info",
        }
    }
}

/// A read-only Supervisor client, behind a trait for tests.
pub trait Transport: Send {
    /// `GET` one allowlisted endpoint with the bearer token, within
    /// `timeout` in all: (status, body). An error says what failed
    /// without the token or a body.
    fn get(&self, ep: Endpoint, token: &str, timeout: Duration) -> Result<(u16, String), String>;
}

/// The real client: ureq, plain http to [`SUPERVISOR_URL`], short time
/// limits, no redirects, no proxy.
pub struct Http {
    agent: ureq::Agent,
    base: String,
}

impl Http {
    fn with(base: String) -> Http {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(REQUEST_TIMEOUT))
            .http_status_as_error(false)
            .max_redirects(0)
            .proxy(None)
            .user_agent(concat!("tentacle/", env!("CARGO_PKG_VERSION")))
            .build()
            .into();
        Http { agent, base }
    }

    /// A client for a fake Supervisor on a loopback port (tests only;
    /// the token can still go nowhere but this machine).
    pub fn loopback(port: u16) -> Http {
        Http::with(format!("http://127.0.0.1:{port}"))
    }
}

impl Default for Http {
    fn default() -> Self {
        Http::with(SUPERVISOR_URL.to_string())
    }
}

impl Transport for Http {
    fn get(&self, ep: Endpoint, token: &str, timeout: Duration) -> Result<(u16, String), String> {
        let url = format!("{}{}", self.base, ep.path());
        let mut resp = self
            .agent
            .get(&url)
            .config()
            .timeout_global(Some(timeout.min(REQUEST_TIMEOUT)))
            .build()
            .header("Accept", "application/json")
            .header("Authorization", format!("Bearer {token}"))
            .call()
            .map_err(|e| match e {
                ureq::Error::Timeout(_) => "timed out".to_string(),
                ureq::Error::ConnectionFailed => "connection failed".to_string(),
                ureq::Error::HostNotFound => "host not found".to_string(),
                ureq::Error::Io(e) => format!("network error ({:?})", e.kind()),
                _ => "request failed".to_string(),
            })?;
        let status = resp.status().as_u16();
        let body = resp
            .body_mut()
            .with_config()
            .limit(4 * 1024 * 1024)
            .read_to_string()
            .map_err(|_| "reply unreadable".to_string())?;
        Ok((status, body))
    }
}

// ---------- the replies (only the fields used; the rest is ignored) ----------

#[derive(Deserialize)]
struct Envelope<T> {
    result: String,
    data: Option<T>,
}

/// `/info`.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Info {
    /// `running`, `freeze`, `startup`, `shutdown`...
    #[serde(default)]
    pub state: Option<String>,
    /// Whether the installation is supported.
    #[serde(default)]
    pub supported: Option<bool>,
}

/// `/host/info`.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct HostInfo {
    /// Disk size, GB.
    #[serde(default)]
    pub disk_total: Option<f64>,
    /// Disk used, GB.
    #[serde(default)]
    pub disk_used: Option<f64>,
    /// The kernel version.
    #[serde(default)]
    pub kernel: Option<String>,
    /// Boot time, microseconds since the epoch.
    #[serde(default)]
    pub boot_timestamp: Option<i64>,
}

/// A version with its newest release (`/os/info`, `/core/info`,
/// `/supervisor/info`, each app).
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Versioned {
    /// Installed version.
    #[serde(default)]
    pub version: Option<String>,
    /// Newest version.
    #[serde(default)]
    pub version_latest: Option<String>,
    /// Whether an update waits.
    #[serde(default)]
    pub update_available: bool,
}

/// One installed app in `/supervisor/info`.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct App {
    /// Its slug.
    pub slug: String,
    /// `started`, `stopped`, `error`, `unknown`.
    #[serde(default)]
    pub state: Option<String>,
    /// Versions.
    #[serde(flatten)]
    pub v: Versioned,
}

/// `/supervisor/info`.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct SupervisorInfo {
    /// Versions.
    #[serde(flatten)]
    pub v: Versioned,
    /// Whether the Supervisor calls itself healthy.
    #[serde(default)]
    pub healthy: Option<bool>,
    /// The installed apps.
    #[serde(default)]
    pub addons: Vec<App>,
}

/// One Supervisor issue or suggestion.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Issue {
    /// The issue type (`free_space`, `corrupt_repository`...).
    #[serde(rename = "type")]
    pub kind: String,
    /// What it is about (`system`, `addon`, `mount`...).
    #[serde(default)]
    pub context: String,
    /// The thing it names, if any (an app slug...).
    #[serde(default)]
    pub reference: Option<String>,
    /// Its id.
    pub uuid: String,
}

/// `/resolution/info`.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Resolution {
    /// Reasons the system is unsupported.
    #[serde(default)]
    pub unsupported: Vec<String>,
    /// Reasons the system is unhealthy.
    #[serde(default)]
    pub unhealthy: Vec<String>,
    /// Open issues.
    #[serde(default)]
    pub issues: Vec<Issue>,
    /// Suggested fixes (counted only; never run).
    #[serde(default)]
    pub suggestions: Vec<serde_json::Value>,
}

/// One backup in `/backups/info`.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Backup {
    /// When it was made (ISO 8601).
    pub date: String,
}

/// `/backups/info`.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Backups {
    /// The backups.
    #[serde(default)]
    pub backups: Vec<Backup>,
}

/// Everything one poll read; `None` where the endpoint failed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    /// `/info`.
    pub info: Option<Info>,
    /// `/host/info`.
    pub host: Option<HostInfo>,
    /// `/os/info`.
    pub os: Option<Versioned>,
    /// `/core/info`.
    pub core: Option<Versioned>,
    /// `/supervisor/info`.
    pub supervisor: Option<SupervisorInfo>,
    /// `/resolution/info`.
    pub resolution: Option<Resolution>,
    /// `/backups/info`.
    pub backups: Option<Backups>,
}

/// Parse a Supervisor reply (`{"result":"ok","data":{...}}`).
pub fn parse<T: DeserializeOwned>(json: &str) -> Result<T, String> {
    let e: Envelope<T> =
        serde_json::from_str(json).map_err(|_| "reply is not the expected JSON".to_string())?;
    if e.result != "ok" {
        return Err("reply result is not ok".into());
    }
    e.data.ok_or_else(|| "reply has no data".into())
}

/// Fill one part of a snapshot from an endpoint's body.
pub fn parse_into(snap: &mut Snapshot, ep: Endpoint, body: &str) -> Result<(), String> {
    match ep {
        Endpoint::Info => snap.info = Some(parse(body)?),
        Endpoint::HostInfo => snap.host = Some(parse(body)?),
        Endpoint::OsInfo => snap.os = Some(parse(body)?),
        Endpoint::CoreInfo => snap.core = Some(parse(body)?),
        Endpoint::SupervisorInfo => snap.supervisor = Some(parse(body)?),
        Endpoint::ResolutionInfo => snap.resolution = Some(parse(body)?),
        Endpoint::BackupsInfo => snap.backups = Some(parse(body)?),
    }
    Ok(())
}

/// Milliseconds since the epoch for an ISO 8601 / RFC 3339 time such as
/// `2026-12-14T03:00:00.123456+00:00` or `...Z`. None when it isn't one.
pub fn iso_ms(s: &str) -> Option<i64> {
    let s = s.trim();
    let b = s.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b' ') {
        return None;
    }
    let num = |r: std::ops::Range<usize>| -> Option<i64> {
        let t = s.get(r)?;
        if t.bytes().all(|c| c.is_ascii_digit()) {
            t.parse().ok()
        } else {
            None
        }
    };
    let (y, mo, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (h, mi, se) = (num(11..13)?, num(14..16)?, num(17..19)?);
    if b[13] != b':' || b[16] != b':' || !(1..=12).contains(&mo) || !(1..=31).contains(&d) {
        return None;
    }
    if h > 23 || mi > 59 || se > 60 {
        return None;
    }
    let mut rest = &s[19..];
    let mut frac_ms = 0;
    if let Some(r) = rest.strip_prefix('.') {
        let n = r.bytes().take_while(u8::is_ascii_digit).count();
        if n == 0 {
            return None;
        }
        let digits = &r[..n];
        let ms3: String = digits.chars().chain("000".chars()).take(3).collect();
        frac_ms = ms3.parse::<i64>().ok()?;
        rest = &r[n..];
    }
    let offset_s = match rest {
        "" | "Z" | "z" => 0,
        // Bytes, not string slices: a multibyte character here must be a
        // plain "not a time", never a panic.
        o if o.len() == 6 && matches!(o.as_bytes()[0], b'+' | b'-') && o.as_bytes()[3] == b':' => {
            let oh: i64 = o.get(1..3)?.parse().ok()?;
            let om: i64 = o.get(4..6)?.parse().ok()?;
            let v = oh * 3600 + om * 60;
            if o.starts_with('-') { -v } else { v }
        }
        _ => return None,
    };
    // Days from the civil date (Howard Hinnant's algorithm).
    let y = if mo <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (mo + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let secs = days * 86_400 + h * 3600 + mi * 60 + se - offset_s;
    Some(secs * 1000 + frac_ms)
}

const DAY_MS: i64 = 24 * 3600 * 1000;

/// The distinct names, space separated. None when they do not fit in one
/// field: a cut list would read as "the rest is gone".
fn open_list(names: Vec<String>) -> Option<String> {
    let set: BTreeSet<String> = names.into_iter().collect();
    let list = set.into_iter().collect::<Vec<_>>().join(" ");
    (list.len() <= MAX_FIELD_VALUE).then_some(list)
}

/// The Supervisor poller.
pub struct Supervisor {
    interval: Duration,
    deadline: Duration,
    token_env: String,
    backup_max_age_days: u64,
    api: Box<dyn Transport>,
    updates: BTreeSet<String>,
    unhealthy: BTreeSet<String>,
    unsupported: BTreeSet<String>,
    issues: BTreeMap<String, Issue>,
    app_errors: BTreeSet<String>,
    backup_edge: Edge,
}

impl Supervisor {
    /// A poller. `token_env` names the environment variable holding the
    /// token; the value is read on each poll and never kept in a field.
    pub fn new(
        interval: Duration,
        token_env: String,
        backup_max_age_days: u64,
        api: Box<dyn Transport>,
    ) -> Supervisor {
        Supervisor {
            interval,
            deadline: interval.min(POLL_DEADLINE).max(MIN_POLL_DEADLINE),
            token_env,
            backup_max_age_days: backup_max_age_days.max(1),
            api,
            updates: BTreeSet::new(),
            unhealthy: BTreeSet::new(),
            unsupported: BTreeSet::new(),
            issues: BTreeMap::new(),
            app_errors: BTreeSet::new(),
            backup_edge: Edge::default(),
        }
    }

    /// The total time one poll may take: [`POLL_DEADLINE`], or the
    /// interval when that is shorter, but never under [`MIN_POLL_DEADLINE`].
    pub fn deadline(&self) -> Duration {
        self.deadline
    }

    /// Read every allowlisted endpoint within the poll's deadline.
    /// Failures are listed by path and status (a 403 means the role does
    /// not allow it), and an endpoint not reached before the deadline is
    /// listed as skipped; the rest of the snapshot is still filled.
    pub fn read(&self, token: &str) -> (Snapshot, Vec<String>) {
        let mut snap = Snapshot::default();
        let mut errs = Vec::new();
        let deadline = Instant::now() + self.deadline;
        for ep in Endpoint::ALL {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                errs.push(format!("{}: skipped, poll deadline reached", ep.path()));
                continue;
            }
            let res = self
                .api
                .get(ep, token, left)
                .and_then(|(status, body)| match status {
                    200 => parse_into(&mut snap, ep, &body),
                    401 | 403 => Err(format!("HTTP {status} (not allowed for this app's role)")),
                    s => Err(format!("HTTP {s}")),
                });
            if let Err(e) = res {
                errs.push(format!("{}: {}", ep.path(), cut(&e, 80)));
            }
        }
        (snap, errs)
    }

    /// Turn a snapshot into events: one sample, plus one event per change.
    pub fn assess(&mut self, snap: &Snapshot, device: &str, now_ms: i64, out: &mut Vec<Event>) {
        let ev = |sev: Severity, msg: String| {
            Event::new(device, Source::App, now_ms, sev, msg).with_field("app", "supervisor")
        };
        let mut sample = Event::new(
            device,
            Source::App,
            now_ms,
            Severity::Info,
            "supervisor sample",
        )
        .with_field("sample", "supervisor");

        if let Some(i) = &snap.info {
            if let Some(s) = &i.state {
                sample = sample.with_field("state", cut(s, 32));
            }
            if let Some(s) = i.supported {
                sample = sample.with_field("supported", s.to_string());
            }
        }
        if let Some(h) = &snap.host {
            if let (Some(t), Some(u)) = (h.disk_total, h.disk_used)
                && t > 0.0
            {
                sample = sample
                    .with_field("disk_total_gb", format!("{t:.1}"))
                    .with_field("disk_used_gb", format!("{u:.1}"))
                    .with_field("disk_used_pct", format!("{:.1}", u * 100.0 / t));
            }
            if let Some(k) = &h.kernel {
                sample = sample.with_field("kernel", cut(k, 64));
            }
            if let Some(b) = h.boot_timestamp {
                sample = sample.with_field("boot_ms", (b / 1000).to_string());
            }
        }
        if let Some(s) = &snap.supervisor
            && let Some(h) = s.healthy
        {
            sample = sample.with_field("healthy", h.to_string());
        }

        // Updates: one event when each appears.
        let mut now_updates = BTreeMap::new();
        let mut versioned = |what: String, v: &Versioned| {
            if v.update_available {
                let from = v.version.as_deref().unwrap_or("?");
                let to = v.version_latest.as_deref().unwrap_or("?");
                now_updates.insert(
                    format!("{what}|{to}"),
                    (what, cut(from, 40).to_string(), cut(to, 40).to_string()),
                );
            }
        };
        if let Some(v) = &snap.core {
            versioned("core".into(), v);
        }
        if let Some(v) = &snap.os {
            versioned("os".into(), v);
        }
        if let Some(s) = &snap.supervisor {
            versioned("supervisor".into(), &s.v);
            for a in &s.addons {
                versioned(format!("app {}", cut(&a.slug, 64)), &a.v);
            }
        }
        // Only forget an update whose source was read this time.
        let read_all = snap.core.is_some() && snap.os.is_some() && snap.supervisor.is_some();
        for (key, (what, from, to)) in &now_updates {
            if !self.updates.contains(key) {
                out.push(
                    ev(
                        Severity::Notice,
                        format!("{what} update available: {from} -> {to}"),
                    )
                    .with_field("component", what.clone())
                    .with_field("version", from.clone())
                    .with_field("version_latest", to.clone()),
                );
            }
        }
        self.updates.retain(|k| match k.split('|').next() {
            Some("core") => snap.core.is_none(),
            Some("os") => snap.os.is_none(),
            // the Supervisor's own and every app's
            _ => snap.supervisor.is_none(),
        });
        self.updates.extend(now_updates.keys().cloned());
        // Not all read: the last known count, said to be stale; with none
        // known, no count at all (0 would say there is nothing to do).
        if !read_all {
            sample = sample.with_field("updates_stale", "true");
        }
        if read_all || !self.updates.is_empty() {
            sample = sample.with_field("updates", self.updates.len().to_string());
        }

        // Apps in the error state.
        if let Some(s) = &snap.supervisor {
            let now_err: BTreeSet<String> = s
                .addons
                .iter()
                .filter(|a| a.state.as_deref() == Some("error"))
                .map(|a| cut(&a.slug, 64).to_string())
                .collect();
            for slug in now_err.difference(&self.app_errors) {
                out.push(
                    ev(
                        Severity::Warning,
                        format!("app {slug} is in the error state"),
                    )
                    .with_field("component", format!("app {slug}")),
                );
            }
            for slug in self.app_errors.difference(&now_err) {
                out.push(
                    ev(Severity::Notice, format!("app {slug} left the error state"))
                        .with_field("component", format!("app {slug}")),
                );
            }
            self.app_errors = now_err;
        }

        // The Supervisor's own repairs: unhealthy, unsupported, issues.
        if let Some(r) = &snap.resolution {
            let un: BTreeSet<String> = r.unhealthy.iter().map(|x| cut(x, 64).into()).collect();
            for x in un.difference(&self.unhealthy) {
                out.push(
                    ev(Severity::Warning, format!("supervisor unhealthy: {x}"))
                        .with_field("reason", x.clone()),
                );
            }
            for x in self.unhealthy.difference(&un) {
                out.push(
                    ev(
                        Severity::Notice,
                        format!("supervisor unhealthy cleared: {x}"),
                    )
                    .with_field("reason", x.clone()),
                );
            }
            self.unhealthy = un;

            let us: BTreeSet<String> = r.unsupported.iter().map(|x| cut(x, 64).into()).collect();
            for x in us.difference(&self.unsupported) {
                out.push(
                    ev(Severity::Notice, format!("supervisor unsupported: {x}"))
                        .with_field("reason", x.clone()),
                );
            }
            for x in self.unsupported.difference(&us) {
                out.push(
                    ev(
                        Severity::Notice,
                        format!("supervisor unsupported cleared: {x}"),
                    )
                    .with_field("reason", x.clone()),
                );
            }
            self.unsupported = us;

            let now_issues: BTreeMap<String, Issue> = r
                .issues
                .iter()
                .map(|i| (cut(&i.uuid, 64).to_string(), i.clone()))
                .collect();
            let issue_ev = |sev, verb: &str, i: &Issue| {
                let kind = cut(&i.kind, 64);
                let ctx = cut(&i.context, 32);
                let mut e = ev(sev, format!("supervisor issue {verb}: {kind} ({ctx})"))
                    .with_field("issue", kind)
                    .with_field("context", ctx);
                if let Some(r) = &i.reference {
                    e = e.with_field("reference", cut(r, 64));
                }
                e
            };
            for (id, i) in &now_issues {
                if !self.issues.contains_key(id) {
                    out.push(issue_ev(Severity::Warning, "added", i));
                }
            }
            for (id, i) in &self.issues {
                if !now_issues.contains_key(id) {
                    out.push(issue_ev(Severity::Notice, "cleared", i));
                }
            }
            self.issues = now_issues;
            sample = sample
                .with_field("issues", r.issues.len().to_string())
                .with_field("suggestions", r.suggestions.len().to_string())
                .with_field("unhealthy", r.unhealthy.len().to_string())
                .with_field("unsupported", r.unsupported.len().to_string());
            // What is open now, by type: Kora raises and closes from these
            // lists (FT-1851), as an "added" line can be folded into another
            // of its shape and nothing says "cleared" across a restart.
            for (field, names) in [
                (
                    "open_issues",
                    r.issues
                        .iter()
                        .map(|i| cut(&i.kind, 64).to_string())
                        .collect(),
                ),
                (
                    "open_unhealthy",
                    self.unhealthy.clone().into_iter().collect(),
                ),
                (
                    "open_unsupported",
                    self.unsupported.clone().into_iter().collect(),
                ),
            ] {
                if let Some(list) = open_list(names) {
                    sample = sample.with_field(field, list);
                }
            }
        }

        // Backups: the newest one's age.
        if let Some(b) = &snap.backups {
            let newest = b.backups.iter().filter_map(|x| iso_ms(&x.date)).max();
            let max_ms = i64::try_from(self.backup_max_age_days)
                .unwrap_or(i64::MAX / DAY_MS)
                .saturating_mul(DAY_MS);
            let stale = match newest {
                Some(t) => {
                    let age = (now_ms - t).max(0);
                    sample = sample.with_field("backup_age_h", (age / 3_600_000).to_string());
                    (age > max_ms).then(|| format!("no backup in {} days", age / DAY_MS))
                }
                None => Some("no backup found".to_string()),
            };
            match stale {
                Some(msg) => {
                    if self.backup_edge.bad(now_ms, DAY_MS) {
                        out.push(ev(Severity::Warning, msg).with_field("component", "backups"));
                    }
                }
                None => {
                    if self.backup_edge.good() {
                        out.push(
                            ev(Severity::Notice, "backup is recent again".into())
                                .with_field("component", "backups"),
                        );
                    }
                }
            }
        }
        out.push(sample);
    }
}

impl Poll for Supervisor {
    fn name(&self) -> &'static str {
        "supervisor"
    }

    fn interval(&self) -> Duration {
        self.interval
    }

    fn poll(&mut self, device: &str, now_ms: i64, out: &mut Vec<Event>) -> Result<(), String> {
        let token = match std::env::var(&self.token_env) {
            Ok(t) if !t.trim().is_empty() => t,
            // The variable's name only, never a value.
            _ => return Err(format!("{} is not set", cut(&self.token_env, 64))),
        };
        let (snap, errs) = self.read(token.trim());
        drop(token);
        self.assess(&snap, device, now_ms, out);
        if errs.is_empty() {
            Ok(())
        } else {
            Err(errs.join("; "))
        }
    }
}
