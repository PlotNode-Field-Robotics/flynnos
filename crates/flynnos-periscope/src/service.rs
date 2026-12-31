//! The poll loop on ARCADE: load the saved state, poll every interval, save
//! the state atomically (mode 0640, so the MCP hub's user, who must be in
//! this user's group, can read it for `brief`), append each new event to `events.jsonl`, and back off after
//! trouble. One log line per poll and one per event; never a secret.
//!
//! Stopping: std has no signal handling, so SIGTERM and SIGINT simply end
//! the process. Every file write is a temp file and a rename (or one
//! appended line), and the sleep is cut into one-second slices, so a stop
//! between polls loses nothing.
//!
//! Each token (one per GitHub owner, or the default) has its own schedule:
//! trouble on one token's repositories (a 401, 403, 429, 5xx or a network
//! error) backs off that token's repositories only, and a 401 reads that
//! token's file again; the other tokens' repositories keep their interval.

use crate::config::{
    Config, Secret, TokenId, open_nofollow, read_limited, read_token, read_tokens,
    read_webhook_secret,
};
use crate::https::{Authed, Transport, https};
use crate::{Event, Http, Periscope, Resp};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The longest wait after trouble, in seconds.
pub const BACKOFF_MAX_S: u64 = 15 * 60;
/// The longest `Retry-After` honoured, in seconds.
pub const RETRY_AFTER_MAX_S: u64 = 3600;
/// Mode of `state.json` and `events.jsonl`: the owner writes, the group (the
/// MCP hub's user must be in it) reads.
pub const FILE_MODE: u32 = 0o640;
/// Mode of the state directory.
pub const DIR_MODE: u32 = 0o750;
/// The saved state is small; a file larger than this is not ours.
pub const MAX_STATE_BYTES: u64 = 16 * 1024 * 1024;

/// What one poll's replies said, as the loop needs it. Only trouble that
/// says "slow down" counts; a 404, a redirect or a reply that does not parse
/// is that one repository's error, not a reason to stop polling the rest.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Trouble {
    /// A 401: the token is wrong or was replaced; read the file again.
    pub unauthorized: bool,
    /// A transport error, 401, 403, 429 or 5xx: wait longer.
    pub any: bool,
    /// The longest `Retry-After` (seconds) the replies asked for.
    pub retry_after_s: Option<u64>,
    /// A rate-limit reply (a 429, or a 403 that asks for a wait): GitHub's
    /// limit is per account and the tokens may share it, so every token
    /// backs off, not just this one.
    pub rate_limited: bool,
}

/// Whether a status asks the whole loop to back off.
pub fn backs_off(status: u16) -> bool {
    matches!(status, 401 | 403 | 429 | 500..=599)
}

impl Trouble {
    /// Add what one reply (or transport error) shows.
    pub fn note(&mut self, r: &Result<Resp, String>) {
        match r {
            Err(_) => self.any = true,
            Ok(resp) => {
                if resp.status == 401 {
                    self.unauthorized = true;
                }
                if resp.status == 429 || (resp.status == 403 && resp.retry_after_s.is_some()) {
                    self.rate_limited = true;
                }
                if backs_off(resp.status) {
                    self.any = true;
                    if matches!(resp.status, 403 | 429)
                        && let Some(s) = resp.retry_after_s
                    {
                        self.retry_after_s = self.retry_after_s.max(Some(s));
                    }
                }
            }
        }
    }
}

/// The token a request path `/repos/{owner}/…` is sent with, by `cfg`.
pub fn token_of_path(cfg: &Config, path: &str) -> Option<TokenId> {
    cfg.token_id(path.strip_prefix("/repos/")?)
}

/// Wraps a transport and notes, per token, the trouble its replies show.
pub struct Watch<'a> {
    pub inner: &'a mut dyn Http,
    pub cfg: &'a Config,
    pub trouble: BTreeMap<TokenId, Trouble>,
}

impl Http for Watch<'_> {
    fn get(&mut self, path: &str, etag: Option<&str>) -> Result<Resp, String> {
        let r = self.inner.get(path, etag);
        // A fine-grained token cannot read the check runs of a private
        // repository: that 403 (no wait asked, so not a rate limit) must not
        // slow every other read. The pull request's `ci` stays unread.
        if path.contains("/check-runs?")
            && matches!(&r, Ok(x) if x.status == 403 && x.retry_after_s.is_none())
        {
            return r;
        }
        if let Some(id) = token_of_path(self.cfg, path) {
            self.trouble.entry(id).or_default().note(&r);
        }
        r
    }
}

/// The next wait: the interval after a clean poll; after trouble, double
/// the last wait (at least the interval), up to [`BACKOFF_MAX_S`].
pub fn next_delay(interval_s: u64, last_s: u64, trouble: bool) -> u64 {
    if !trouble {
        return interval_s;
    }
    last_s
        .max(interval_s)
        .saturating_mul(2)
        .min(BACKOFF_MAX_S)
        .max(interval_s)
}

/// The wait after a poll: the interval when clean; after trouble the doubled
/// wait of [`next_delay`], and at least the `Retry-After` the server asked
/// for (cut to [`RETRY_AFTER_MAX_S`]).
pub fn delay_after(interval_s: u64, last_s: u64, t: &Trouble) -> u64 {
    let d = next_delay(interval_s, last_s, t.any);
    match t.retry_after_s {
        Some(r) if t.any => d.max(r.min(RETRY_AFTER_MAX_S)),
        _ => d,
    }
}

/// The saved state file as text: opened once without following a symlink,
/// a regular file (checked on the open file), at most [`MAX_STATE_BYTES`].
pub fn read_state_text(path: &Path) -> Option<String> {
    let file = open_nofollow(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    String::from_utf8(read_limited(file, MAX_STATE_BYTES).ok()??).ok()
}

/// The saved watcher, or a fresh one when the file is missing or unreadable.
pub fn load_state(cfg: &Config) -> Periscope {
    let v: Value = read_state_text(&cfg.state_file())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    Periscope::from_json(cfg.repos.clone(), &v)
}

/// Make the state directory (mode 0750) and tighten it if it already
/// exists and is ours.
pub fn make_state_dir(dir: &Path) -> std::io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(DIR_MODE)
        .create(dir)?;
    // the umask may have cut the mode, and an older directory may be wider;
    // not being the owner is not fatal
    let _ = fs::set_permissions(dir, fs::Permissions::from_mode(DIR_MODE));
    Ok(())
}

/// Write `bytes` to `path` through a temp file and a rename, mode 0640.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("state");
    let tmp = path.with_file_name(format!(".{name}.tmp"));
    let _ = fs::remove_file(&tmp);
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(FILE_MODE)
        .open(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    // the umask may have cut the mode; the hub's user (in our group) must read it
    fs::set_permissions(&tmp, fs::Permissions::from_mode(FILE_MODE))?;
    fs::rename(&tmp, path)
}

/// Save the watcher to `state.json`.
pub fn save_state(cfg: &Config, p: &Periscope) -> std::io::Result<()> {
    let mut text = p.to_json().to_string();
    text.push('\n');
    write_atomic(&cfg.state_file(), text.as_bytes())
}

/// Append one JSON line per event to `events.jsonl` (mode 0640). Each line
/// carries the event's dedupe `key`; delivery is at least once (a crash
/// between the append and the state save can repeat a line), so readers
/// dedupe on `key`.
pub fn append_events(cfg: &Config, events: &[Event]) -> std::io::Result<()> {
    if events.is_empty() {
        return Ok(());
    }
    let mut text = String::new();
    for e in events {
        text.push_str(&e.to_json().to_string());
        text.push('\n');
    }
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(FILE_MODE)
        .open(cfg.events_file())?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    fs::set_permissions(cfg.events_file(), fs::Permissions::from_mode(FILE_MODE))
}

/// One poll of the repositories whose token is in `due`, its files and its
/// log lines. Returns the trouble seen, for every token in `due`.
pub fn poll_once(
    cfg: &Config,
    p: &mut Periscope,
    http: &mut dyn Http,
    now_ms: i64,
    due: &BTreeSet<TokenId>,
) -> BTreeMap<TokenId, Trouble> {
    let mut w = Watch {
        inner: http,
        cfg,
        trouble: due
            .iter()
            .map(|id| (id.clone(), Trouble::default()))
            .collect(),
    };
    let polled = cfg
        .repos
        .iter()
        .filter(|c| cfg.token_id(&c.repo).is_some_and(|id| due.contains(&id)))
        .count();
    // the job reads of this poll: its share of the hourly headroom, so
    // tokens on their own schedules never add up past the cap
    p.set_job_budget(cfg.job_budget_for(polled));
    p.set_detail_budget(cfg.detail_budget_for(polled));
    let before: BTreeMap<String, Option<String>> = p
        .state
        .iter()
        .map(|(r, s)| (r.clone(), s.error.clone()))
        .collect();
    let events = p.poll_where(&mut w, now_ms, &|c| {
        cfg.token_id(&c.repo).is_some_and(|id| due.contains(&id))
    });
    // Bosun (FT-1123): merges the deployed build now holds
    if let Some(deployed) = cfg
        .ledger
        .as_ref()
        .and_then(|l| l.deploy_state.as_deref())
        .and_then(read_state_text)
        .and_then(|t| crate::parse_stamp(&t))
    {
        let live = p.check_deployed(&mut w, &deployed, now_ms);
        for t in &live {
            println!("periscope: live {} (PR #{} of {})", t.ticket, t.pr, t.repo);
        }
    }
    let mut trouble = w.trouble;
    trouble.retain(|id, _| due.contains(id));
    let errors = p
        .state
        .iter()
        .filter(|(r, s)| s.error.is_some() && cfg.token_id(r).is_some_and(|id| due.contains(&id)))
        .count();
    println!(
        "periscope: poll repos={polled} new_events={} errors={errors}",
        events.len()
    );
    // a repository's error is logged when it changes, not on every poll
    for (repo, st) in &p.state {
        let was = before.get(repo).cloned().flatten();
        match (&st.error, &was) {
            (Some(now), prev) if prev.as_ref() != Some(now) => {
                println!("periscope: repo {repo}: {}", crate::clean(now));
            }
            (None, Some(_)) => println!("periscope: repo {repo}: ok again"),
            _ => {}
        }
    }
    for e in &events {
        println!("periscope: event {}", e.line());
    }
    // the writes this poll calls for, queued before the state that marks
    // these events seen is saved: a stop in between re-derives them, and
    // the outbox skips what it already holds
    crate::deliver::queue(cfg, p, &events, now_ms);
    if let Err(e) = append_events(cfg, &events) {
        eprintln!("periscope: cannot append events.jsonl ({:?})", e.kind());
    }
    if let Err(e) = save_state(cfg, p) {
        eprintln!("periscope: cannot save state.json ({:?})", e.kind());
    }
    trouble
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// Sleep `s` seconds in one-second slices.
fn sleep_s(s: u64) {
    let end = Instant::now() + Duration::from_secs(s);
    while Instant::now() < end {
        std::thread::sleep(Duration::from_secs(1).min(end - Instant::now()));
    }
}

/// When one token's repositories are polled next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    pub id: TokenId,
    /// The last wait, for the doubling backoff.
    pub delay_s: u64,
    /// Seconds on the loop's clock.
    pub due_s: u64,
    /// When its repositories were last polled (seconds on the loop's
    /// clock), for the webhook's gap; `None` before the first poll.
    pub last_s: Option<u64>,
    /// The last poll met trouble (an error, or a rate limit): a webhook
    /// does not hurry it, even when the interval is so long that its wait
    /// did not grow past the interval.
    pub trouble: bool,
}

impl Slot {
    /// Polled at `now_s`; the next poll waits `delay_s`.
    pub fn polled(&mut self, now_s: u64, delay_s: u64) {
        self.last_s = Some(now_s);
        self.trouble = false;
        self.delay_s = delay_s;
        self.due_s = now_s + delay_s;
    }
}

/// One slot per token of `cfg`, all due at once.
pub fn slots(cfg: &Config) -> Vec<Slot> {
    cfg.token_files()
        .into_iter()
        .map(|(id, _)| Slot {
            id,
            delay_s: cfg.interval_s,
            due_s: 0,
            last_s: None,
            trouble: false,
        })
        .collect()
}

/// One turn of the loop at `now_s` (seconds on a monotonic clock): poll
/// the repositories of every token that is due, re-read through `reload`
/// the token of each one that got a 401 (only that one), and set each
/// polled token's next poll from its own trouble. A rate-limit reply on
/// any token backs off every token (polled now or not), since they may
/// share one account's limit. Returns the earliest `due_s`.
pub fn turn<T: Transport>(
    cfg: &Config,
    p: &mut Periscope,
    http: &mut Authed<T>,
    slots: &mut [Slot],
    now_s: u64,
    now_ms: i64,
    reload: &mut dyn FnMut(&TokenId) -> Result<Secret, String>,
) -> u64 {
    let due: BTreeSet<TokenId> = slots
        .iter()
        .filter(|s| s.due_s <= now_s)
        .map(|s| s.id.clone())
        .collect();
    if !due.is_empty() {
        let troubles = poll_once(cfg, p, http, now_ms, &due);
        let limited: Option<Trouble> = troubles
            .values()
            .filter(|t| t.rate_limited)
            .copied()
            .reduce(|a, b| Trouble {
                retry_after_s: a.retry_after_s.max(b.retry_after_s),
                ..a
            })
            .map(|t| Trouble {
                unauthorized: false,
                any: true,
                retry_after_s: t.retry_after_s,
                rate_limited: true,
            });
        if limited.is_some() {
            println!("periscope: rate limited: every token backs off");
        }
        for s in slots.iter_mut().filter(|s| !due.contains(&s.id)) {
            if let Some(g) = &limited {
                s.delay_s = delay_after(cfg.interval_s, s.delay_s, g);
                s.trouble = true;
                s.due_s = s.due_s.max(now_s + s.delay_s);
            }
        }
        for s in slots.iter_mut().filter(|s| due.contains(&s.id)) {
            let mut t = troubles.get(&s.id).copied().unwrap_or_default();
            if let Some(g) = &limited {
                t.any = true;
                t.retry_after_s = t.retry_after_s.max(g.retry_after_s);
            }
            let who = s.id.label();
            if t.unauthorized {
                match reload(&s.id) {
                    Ok(tok) => {
                        http.set_token(s.id.clone(), tok);
                        println!("periscope: HTTP 401 for {who}: token file read again");
                    }
                    Err(e) => eprintln!("periscope: HTTP 401 for {who} and {e}"),
                }
            }
            s.polled(now_s, delay_after(cfg.interval_s, s.delay_s, &t));
            s.trouble = t.any;
            if t.any {
                println!(
                    "periscope: trouble for {who}, its repositories next in {}s",
                    s.delay_s
                );
            }
        }
    }
    slots
        .iter()
        .map(|s| s.due_s)
        .min()
        .unwrap_or(now_s + cfg.interval_s)
}

/// A webhook delivery asked to look at the repositories of the tokens in
/// `ids`: bring each one's next poll forward to now, but never closer than
/// `gap_s` after its last poll, and not at all while it is backing off
/// (its last poll met trouble, or its wait was longer than the interval). Returns the earliest
/// `due_s`. The poll itself is unchanged, so a delivery adds no facts.
pub fn hurry(
    slots: &mut [Slot],
    ids: &BTreeSet<TokenId>,
    now_s: u64,
    interval_s: u64,
    gap_s: u64,
) -> u64 {
    for s in slots.iter_mut().filter(|s| ids.contains(&s.id)) {
        if s.trouble || s.delay_s > interval_s {
            continue;
        }
        let earliest = s.last_s.map_or(now_s, |last| (last + gap_s).max(now_s));
        s.due_s = s.due_s.min(earliest);
    }
    slots
        .iter()
        .map(|s| s.due_s)
        .min()
        .unwrap_or(now_s + interval_s)
}

/// Wait until `next` (seconds on the loop's clock since `start`), or less
/// when a webhook delivery brings a poll forward. With no webhook (the
/// sender gone) this is a plain sleep.
fn wait(cfg: &Config, start: Instant, mut next: u64, rx: &Receiver<String>, slots: &mut [Slot]) {
    let gap = cfg.poll_spacing_s();
    loop {
        let target = Duration::from_secs(next);
        let now = start.elapsed();
        if now >= target {
            return;
        }
        match rx.recv_timeout(target - now) {
            Ok(first) => {
                let mut ids = BTreeSet::new();
                for repo in std::iter::once(first).chain(rx.try_iter()) {
                    let watched = cfg.repos.iter().any(|c| c.repo.eq_ignore_ascii_case(&repo));
                    match cfg.token_id(&repo).filter(|_| watched) {
                        Some(id) => {
                            ids.insert(id);
                        }
                        None => println!("periscope: webhook for {repo}, which is not watched"),
                    }
                }
                next = hurry(slots, &ids, start.elapsed().as_secs(), cfg.interval_s, gap);
            }
            Err(RecvTimeoutError::Timeout) => return,
            Err(RecvTimeoutError::Disconnected) => {
                sleep_s(next.saturating_sub(start.elapsed().as_secs()));
                return;
            }
        }
    }
}

/// `flynnos-periscope run`: never returns unless the start fails.
pub fn run(cfg: &Config) -> Result<(), String> {
    cfg.check_tokens()?;
    cfg.check_rate()?;
    make_state_dir(&cfg.state_dir)
        .map_err(|e| format!("cannot make the state directory ({:?})", e.kind()))?;
    let (tx, rx) = mpsc::channel::<String>();
    // the webhook intake, when configured: a failure here stops the start
    // (a bad secret file or a taken port should be seen, not skipped)
    let hooks = match &cfg.webhook {
        Some(w) => {
            let secret = read_webhook_secret(&w.secret_file)?;
            let at = crate::webhook::serve(w.listen, &secret, tx)?;
            format!("on {at}, min_gap_s={}", cfg.poll_spacing_s())
        }
        None => {
            drop(tx);
            "off".to_string()
        }
    };
    let mut http = https(read_tokens(cfg)?);
    let mut p = load_state(cfg);
    let mut session: Option<String> = None;
    let mut slots = slots(cfg);
    println!(
        "periscope: start repos={} tokens={} interval_s={} saved_events={} job_reads={} ledger={} webhook={hooks}",
        cfg.repos.len(),
        slots.len(),
        cfg.interval_s,
        p.events().count(),
        cfg.job_budget(),
        if cfg.ledger.is_some() { "on" } else { "off" }
    );
    let mut reload = |id: &TokenId| match cfg.token_path(id) {
        Some(path) => read_token(path),
        None => Err("no token file for it".to_string()),
    };
    let start = Instant::now();
    loop {
        let now_s = start.elapsed().as_secs();
        let next = turn(
            cfg,
            &mut p,
            &mut http,
            &mut slots,
            now_s,
            now_ms(),
            &mut reload,
        );
        // the ledger writes waiting (none unless `[ledger]` is set)
        crate::deliver::turn(cfg, &mut p, &mut session, now_ms());
        wait(cfg, start, next, &rx, &mut slots);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RepoCfg;
    use serde_json::json;

    #[test]
    fn backoff_doubles_to_fifteen_minutes_and_resets() {
        assert_eq!(next_delay(60, 60, false), 60);
        assert_eq!(next_delay(60, 60, true), 120);
        assert_eq!(next_delay(60, 120, true), 240);
        assert_eq!(next_delay(60, 480, true), 900);
        assert_eq!(next_delay(60, 900, true), 900);
        assert_eq!(next_delay(60, 900, false), 60);
        assert_eq!(next_delay(3600, 3600, true), 3600);
    }

    struct Canned(u16);
    impl Http for Canned {
        fn get(&mut self, _: &str, _: Option<&str>) -> Result<Resp, String> {
            match self.0 {
                0 => Err("connection failed".into()),
                s => Ok(Resp {
                    status: s,
                    etag: None,
                    body: if s == 200 { "[]".into() } else { String::new() },
                    retry_after_s: if matches!(s, 403 | 429) {
                        Some(120)
                    } else {
                        None
                    },
                }),
            }
        }
    }

    fn tmp_cfg(name: &str) -> Config {
        let dir = std::env::temp_dir().join(format!("periscope-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Config {
            interval_s: 60,
            state_dir: dir.clone(),
            token_file: Some(dir.join("token")),
            tokens: vec![],
            repos: vec![RepoCfg::new("example/app", "core")],
            ledger: None,
            webhook: None,
        }
    }

    /// One poll of every repository of a one-token (default) config.
    fn once(cfg: &Config, p: &mut Periscope, http: &mut dyn Http, now_ms: i64) -> Trouble {
        let due = BTreeSet::from([TokenId::Default]);
        let mut t = poll_once(cfg, p, http, now_ms, &due);
        assert_eq!(t.len(), 1);
        t.remove(&TokenId::Default).unwrap()
    }

    #[test]
    fn a_forbidden_check_run_list_slows_nothing() {
        let cfg = tmp_cfg("checks403");
        // a 403 that asks for no wait: a permission, not a rate limit
        struct Forbidden;
        impl Http for Forbidden {
            fn get(&mut self, _: &str, _: Option<&str>) -> Result<Resp, String> {
                Ok(Resp {
                    status: 403,
                    etag: None,
                    body: String::new(),
                    retry_after_s: None,
                })
            }
        }
        let mut inner = Forbidden;
        let mut w = Watch {
            inner: &mut inner,
            cfg: &cfg,
            trouble: BTreeMap::new(),
        };
        let _ = w.get(
            "/repos/example/app/commits/abc1234/check-runs?per_page=100",
            None,
        );
        assert!(w.trouble.is_empty());
        let _ = w.get("/repos/example/app/releases?per_page=5", None);
        assert!(w.trouble.values().all(|t| t.any));
    }

    #[test]
    fn statuses_become_trouble() {
        let cfg = tmp_cfg("trouble");
        for (status, unauth, any) in [
            (401, true, true),
            (403, false, true),
            (429, false, true),
            (500, false, true),
            (502, false, true),
            (503, false, true),
            (0, false, true),
            // one repository's own problem is not a reason to slow down
            (404, false, false),
            (301, false, false),
            (302, false, false),
            (410, false, false),
            (422, false, false),
        ] {
            let mut p = Periscope::new(cfg.repos.clone());
            let t = once(&cfg, &mut p, &mut Canned(status), 1_000);
            assert_eq!(t.unauthorized, unauth, "{status}");
            assert_eq!(t.any, any, "{status}");
        }
        let _ = fs::remove_dir_all(&cfg.state_dir);
    }

    #[test]
    fn the_state_is_written_readable_and_read_back() {
        let cfg = tmp_cfg("state");
        let mut p = Periscope::new(cfg.repos.clone());
        let ev = Event {
            repo: "example/app".into(),
            team: "core".into(),
            at_ms: 5,
            seen_ms: 9,
            kind: crate::EventKind::Release { tag: "v1".into() },
        };
        // a poll that reads empty lists: clean, saved, mode 0640
        let mut ok = Canned(200);
        let t = once(&cfg, &mut p, &mut RunsOk(&mut ok), 1_000);
        assert!(!t.any);
        let m = fs::metadata(cfg.state_file()).unwrap();
        assert_eq!(m.permissions().mode() & 0o777, 0o640);
        assert!(!cfg.state_dir.join(".state.json.tmp").exists());
        let back = load_state(&cfg);
        assert_eq!(back.to_json(), p.to_json());
        // events append one JSON line each
        append_events(&cfg, std::slice::from_ref(&ev)).unwrap();
        append_events(&cfg, std::slice::from_ref(&ev)).unwrap();
        let text = fs::read_to_string(cfg.events_file()).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        let v: Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(Event::from_json(&v), Some(ev.clone()));
        assert_eq!(
            v["key"],
            json!(ev.key()),
            "each line carries its dedupe key"
        );
        let m = fs::metadata(cfg.events_file()).unwrap();
        assert_eq!(m.permissions().mode() & 0o777, 0o640);
        // a broken file starts fresh
        fs::write(cfg.state_file(), "{broken").unwrap();
        assert_eq!(load_state(&cfg).events().count(), 0);
        assert_eq!(
            load_state(&cfg).to_json()["periscope"],
            json!(2),
            "fresh, not failed"
        );
        let _ = fs::remove_dir_all(&cfg.state_dir);
    }

    #[test]
    fn a_failing_repo_does_not_hold_the_others_at_backoff() {
        let cfg = tmp_cfg("per-repo");
        let mut p = Periscope::new(cfg.repos.clone());
        // 404: the repo records an error, the loop is not troubled
        let t = once(&cfg, &mut p, &mut Canned(404), 1_000);
        assert!(!t.any && !t.unauthorized);
        assert!(p.state["example/app"].error.is_some());
        assert_eq!(delay_after(60, 60, &t), 60, "the normal interval goes on");
        // a reply that does not parse is per repository too
        struct Junk;
        impl Http for Junk {
            fn get(&mut self, _: &str, _: Option<&str>) -> Result<Resp, String> {
                Ok(Resp {
                    status: 200,
                    etag: None,
                    body: "not json".into(),
                    retry_after_s: None,
                })
            }
        }
        let t = once(&cfg, &mut p, &mut Junk, 2_000);
        assert!(!t.any);
        // a 503 does slow the loop
        let t = once(&cfg, &mut p, &mut Canned(503), 3_000);
        assert!(t.any);
        assert_eq!(delay_after(60, 60, &t), 120);
        let _ = fs::remove_dir_all(&cfg.state_dir);
    }

    #[test]
    fn retry_after_is_a_minimum_backoff_on_403_and_429_only() {
        let cfg = tmp_cfg("retry");
        let mut p = Periscope::new(cfg.repos.clone());
        let t = once(&cfg, &mut p, &mut Canned(429), 1_000);
        assert_eq!(t.retry_after_s, Some(120));
        assert_eq!(delay_after(60, 60, &t), 120);
        let long = Trouble {
            any: true,
            retry_after_s: Some(500),
            ..Trouble::default()
        };
        assert_eq!(delay_after(60, 60, &long), 500, "above the doubled wait");
        let huge = Trouble {
            retry_after_s: Some(999_999),
            ..long
        };
        assert_eq!(delay_after(60, 60, &huge), RETRY_AFTER_MAX_S);
        let clean = Trouble {
            any: false,
            retry_after_s: Some(500),
            unauthorized: false,
            rate_limited: false,
        };
        assert_eq!(delay_after(60, 900, &clean), 60);
        // a Retry-After on a 503 is not read
        struct Five;
        impl Http for Five {
            fn get(&mut self, _: &str, _: Option<&str>) -> Result<Resp, String> {
                Ok(Resp {
                    status: 503,
                    etag: None,
                    body: String::new(),
                    retry_after_s: Some(500),
                })
            }
        }
        let t = once(&cfg, &mut p, &mut Five, 2_000);
        assert!(t.any);
        assert_eq!(t.retry_after_s, None);
        let _ = fs::remove_dir_all(&cfg.state_dir);
    }

    #[test]
    fn the_state_dir_is_0750_and_a_symlinked_state_file_is_not_read() {
        let cfg = tmp_cfg("dir");
        let dir = cfg.state_dir.join("nested/state");
        make_state_dir(&dir).unwrap();
        assert_eq!(
            fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o750
        );
        // an old, wider directory is tightened
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        make_state_dir(&dir).unwrap();
        assert_eq!(
            fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o750
        );
        // a good state file read through a symlink is refused: fresh state
        let real = cfg.state_dir.join("real.json");
        fs::write(&real, "{\"periscope\": 2, \"seen\": [\"k\"]}").unwrap();
        assert!(read_state_text(&real).is_some());
        let link = cfg.state_dir.join("state.json");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(read_state_text(&link).is_none());
        assert_eq!(load_state(&cfg).to_json()["seen"], json!([]));
        // a directory and a FIFO-free oversize check
        assert!(read_state_text(&cfg.state_dir).is_none());
        let _ = fs::remove_dir_all(&cfg.state_dir);
    }

    /// Serves `[]` for the pull and release lists and an empty run list.
    struct RunsOk<'a>(&'a mut Canned);
    impl Http for RunsOk<'_> {
        fn get(&mut self, path: &str, etag: Option<&str>) -> Result<Resp, String> {
            let mut r = self.0.get(path, etag)?;
            if path.contains("/actions/runs") {
                r.body = "{\"workflow_runs\": []}".into();
            }
            Ok(r)
        }
    }

    const ORG: &str = "example-org";
    const USER: &str = "example-user";

    fn org() -> TokenId {
        TokenId::Owner(ORG.into())
    }
    fn user() -> TokenId {
        TokenId::Owner(USER.into())
    }

    /// Two owners, each with its own token file (never read here: the
    /// tokens are handed in, synthetic).
    fn two_cfg(name: &str) -> Config {
        let mut cfg = tmp_cfg(name);
        cfg.token_file = None;
        cfg.tokens = vec![
            crate::config::OwnerToken {
                owner: ORG.into(),
                token_file: cfg.state_dir.join("org"),
            },
            crate::config::OwnerToken {
                owner: "Example-User".into(),
                token_file: cfg.state_dir.join("user"),
            },
        ];
        cfg.repos = vec![
            RepoCfg::new("example-org/app", "core"),
            RepoCfg::new("example-user/tool", "lab"),
        ];
        cfg.check_tokens().unwrap();
        cfg
    }

    fn two_tokens() -> crate::config::Tokens {
        let mut t = crate::config::Tokens::new([org(), user()]);
        t.set(org(), Secret::new("tok-SYNTHETIC-ORG"));
        t.set(user(), Secret::new("tok-SYNTHETIC-USER"));
        t
    }

    /// A transport that answers by token and records, per request, the
    /// owner in the path and the (synthetic) token it carried.
    struct ByToken {
        /// token text -> status (0: a network error); 200 otherwise
        status: BTreeMap<&'static str, u16>,
        sent: Vec<(String, String)>,
    }
    impl ByToken {
        fn new(status: &[(&'static str, u16)]) -> ByToken {
            ByToken {
                status: status.iter().copied().collect(),
                sent: Vec::new(),
            }
        }
        fn owners(&self) -> BTreeSet<String> {
            self.sent.iter().map(|(o, _)| o.clone()).collect()
        }
    }
    impl Transport for ByToken {
        fn send(&mut self, path: &str, _: Option<&str>, token: &Secret) -> Result<Resp, String> {
            let owner = path["/repos/".len()..].split('/').next().unwrap();
            self.sent
                .push((owner.to_string(), token.expose().to_string()));
            let s = self.status.get(token.expose()).copied().unwrap_or(200);
            if s == 0 {
                return Err("connection failed".into());
            }
            let body = match s {
                200 if path.contains("/actions/runs") => "{\"workflow_runs\": []}".into(),
                200 => "[]".into(),
                _ => String::new(),
            };
            Ok(Resp {
                status: s,
                etag: None,
                body,
                retry_after_s: None,
            })
        }
    }

    fn no_reload(_: &TokenId) -> Result<Secret, String> {
        panic!("no 401 here")
    }

    #[test]
    fn each_repo_is_read_with_its_owners_token() {
        let cfg = two_cfg("route");
        let mut p = Periscope::new(cfg.repos.clone());
        let mut http = Authed::new(two_tokens(), ByToken::new(&[]));
        let mut slots = slots(&cfg);
        assert_eq!(slots.len(), 2);
        let next = turn(
            &cfg,
            &mut p,
            &mut http,
            &mut slots,
            0,
            1_000,
            &mut no_reload,
        );
        assert_eq!(next, 60);
        let sent = &http.inner().sent;
        assert_eq!(
            sent.len(),
            14,
            "six lists and the workflow list for each of the two repos"
        );
        for (owner, tok) in sent {
            let want = if owner == ORG {
                "tok-SYNTHETIC-ORG"
            } else {
                "tok-SYNTHETIC-USER"
            };
            assert_eq!(tok, want, "{owner}");
        }
        assert!(p.state.values().all(|s| s.error.is_none()));
        let _ = fs::remove_dir_all(&cfg.state_dir);
    }

    #[test]
    fn one_tokens_trouble_backs_off_only_its_own_repos() {
        // (a 429 is a rate limit, which backs off every token: see below)
        for bad in [503, 500, 403, 0] {
            let cfg = two_cfg(&format!("iso-{bad}"));
            let mut p = Periscope::new(cfg.repos.clone());
            let mut http = Authed::new(two_tokens(), ByToken::new(&[("tok-SYNTHETIC-USER", bad)]));
            let mut slots = slots(&cfg);
            // t=0: both polled; the user's token is in trouble
            let next = turn(
                &cfg,
                &mut p,
                &mut http,
                &mut slots,
                0,
                1_000,
                &mut no_reload,
            );
            assert_eq!(next, 60, "{bad}");
            let by_id = |s: &[Slot], id: &TokenId| s.iter().find(|x| &x.id == id).unwrap().clone();
            assert_eq!(by_id(&slots, &org()).due_s, 60, "{bad}");
            assert_eq!(by_id(&slots, &user()).due_s, 120, "{bad}");
            assert!(p.state["example-user/tool"].error.is_some());
            let user_polled = p.state["example-user/tool"].polled_ms;
            // t=60: only the org's repos are read
            http.inner_mut().sent.clear();
            let next = turn(
                &cfg,
                &mut p,
                &mut http,
                &mut slots,
                60,
                61_000,
                &mut no_reload,
            );
            assert_eq!(next, 120, "{bad}");
            assert_eq!(http.inner().owners(), BTreeSet::from([ORG.to_string()]));
            assert_eq!(p.state["example-org/app"].polled_ms, Some(61_000));
            assert_eq!(p.state["example-user/tool"].polled_ms, user_polled);
            // t=120: both due again; the user's trouble goes on and doubles
            http.inner_mut().sent.clear();
            turn(
                &cfg,
                &mut p,
                &mut http,
                &mut slots,
                120,
                121_000,
                &mut no_reload,
            );
            assert_eq!(
                http.inner().owners(),
                BTreeSet::from([ORG.to_string(), USER.to_string()])
            );
            assert_eq!(by_id(&slots, &org()).due_s, 180, "{bad}");
            assert_eq!(by_id(&slots, &user()).due_s, 120 + 240, "{bad}");
            let _ = fs::remove_dir_all(&cfg.state_dir);
        }
    }

    #[test]
    fn a_rate_limit_on_one_token_backs_off_every_token() {
        let cfg = two_cfg("limit");
        let mut p = Periscope::new(cfg.repos.clone());
        let mut http = Authed::new(two_tokens(), ByToken::new(&[("tok-SYNTHETIC-USER", 503)]));
        let mut slots = super::slots(&cfg);
        let due = |s: &[Slot], id: &TokenId| s.iter().find(|x| &x.id == id).unwrap().due_s;
        // t=0: the user's token has a 5xx: only it backs off
        turn(
            &cfg,
            &mut p,
            &mut http,
            &mut slots,
            0,
            1_000,
            &mut no_reload,
        );
        assert_eq!((due(&slots, &org()), due(&slots, &user())), (60, 120));
        // t=60: the org's token hits the rate limit; the user's, not polled
        // now, is pushed back too (its doubled wait from now)
        http.inner_mut().status.insert("tok-SYNTHETIC-ORG", 429);
        http.inner_mut().status.remove("tok-SYNTHETIC-USER");
        http.inner_mut().sent.clear();
        turn(
            &cfg,
            &mut p,
            &mut http,
            &mut slots,
            60,
            61_000,
            &mut no_reload,
        );
        assert_eq!(http.inner().owners(), BTreeSet::from([ORG.to_string()]));
        assert_eq!(due(&slots, &org()), 180);
        assert_eq!(due(&slots, &user()), 60 + 240);
        let _ = fs::remove_dir_all(&cfg.state_dir);
        // a 403 without a wait is a permission problem: per token only
        let cfg = two_cfg("limit-403");
        let mut p = Periscope::new(cfg.repos.clone());
        let mut http = Authed::new(two_tokens(), ByToken::new(&[("tok-SYNTHETIC-ORG", 403)]));
        let mut slots = super::slots(&cfg);
        turn(
            &cfg,
            &mut p,
            &mut http,
            &mut slots,
            0,
            1_000,
            &mut no_reload,
        );
        assert_eq!((due(&slots, &org()), due(&slots, &user())), (120, 60));
        let _ = fs::remove_dir_all(&cfg.state_dir);
    }

    #[test]
    fn a_rate_limited_403_is_told_from_a_forbidden_one() {
        let ok = |status, retry| -> Result<Resp, String> {
            Ok(Resp {
                status,
                etag: None,
                body: String::new(),
                retry_after_s: retry,
            })
        };
        let mut t = Trouble::default();
        t.note(&ok(403, None));
        assert!(t.any && !t.rate_limited);
        t.note(&ok(403, Some(30)));
        assert!(t.rate_limited);
        let mut t = Trouble::default();
        t.note(&ok(429, None));
        assert!(t.rate_limited);
        let mut t = Trouble::default();
        t.note(&ok(503, Some(30)));
        t.note(&Err("connection failed".into()));
        assert!(t.any && !t.rate_limited);
    }

    #[test]
    fn a_401_reads_only_that_tokens_file_again() {
        let cfg = two_cfg("reauth");
        let mut p = Periscope::new(cfg.repos.clone());
        let mut http = Authed::new(two_tokens(), ByToken::new(&[("tok-SYNTHETIC-USER", 401)]));
        let mut slots = slots(&cfg);
        let reloaded: std::cell::RefCell<Vec<TokenId>> = Default::default();
        let mut reload = |id: &TokenId| {
            reloaded.borrow_mut().push(id.clone());
            // the path is the one the config names for that owner
            assert_eq!(
                cfg.token_path(id),
                Some(cfg.state_dir.join("user").as_path())
            );
            Ok(Secret::new("tok-SYNTHETIC-USER-NEW"))
        };
        turn(&cfg, &mut p, &mut http, &mut slots, 0, 1_000, &mut reload);
        assert_eq!(*reloaded.borrow(), vec![user()]);
        // the next poll of the user's repo carries the new token, the org's
        // the old one
        http.inner_mut().sent.clear();
        turn(
            &cfg,
            &mut p,
            &mut http,
            &mut slots,
            120,
            121_000,
            &mut reload,
        );
        let toks: BTreeSet<(String, String)> = http.inner().sent.iter().cloned().collect();
        assert_eq!(
            toks,
            BTreeSet::from([
                (ORG.to_string(), "tok-SYNTHETIC-ORG".to_string()),
                (USER.to_string(), "tok-SYNTHETIC-USER-NEW".to_string()),
            ])
        );
        assert_eq!(
            *reloaded.borrow(),
            vec![user()],
            "the new token is not refused"
        );
        let _ = fs::remove_dir_all(&cfg.state_dir);
    }

    #[test]
    fn trouble_is_counted_against_the_token_of_the_path() {
        let cfg = two_cfg("watch");
        assert_eq!(
            token_of_path(&cfg, "/repos/Example-User/tool/pulls"),
            Some(user())
        );
        assert_eq!(token_of_path(&cfg, "/repos/example-org/app"), Some(org()));
        assert_eq!(token_of_path(&cfg, "/repos/example-other/x"), None);
        assert_eq!(token_of_path(&cfg, "/user"), None);
        let _ = fs::remove_dir_all(&cfg.state_dir);
    }

    /// Every repository always has unfinished runs, so every poll would
    /// read job lists if its budget let it; counts every request.
    struct Busy {
        sent: usize,
        jobs: usize,
    }
    impl Transport for Busy {
        fn send(&mut self, path: &str, _: Option<&str>, _: &Secret) -> Result<Resp, String> {
            self.sent += 1;
            let body = if path.contains("/jobs") {
                self.jobs += 1;
                "{\"jobs\": []}".to_string()
            } else if path.contains("/actions/runs") {
                let runs: Vec<serde_json::Value> = (1..=5)
                    .map(|i| {
                        json!({"id": i, "name": "ci", "head_branch": "f", "event": "push",
                                   "status": "in_progress", "conclusion": null,
                                   "created_at": "2026-01-10T12:00:00Z",
                                   "updated_at": "2026-01-10T12:00:00Z", "html_url": ""})
                    })
                    .collect();
                json!({"workflow_runs": runs}).to_string()
            } else {
                "[]".to_string()
            };
            Ok(Resp {
                status: 200,
                etag: None,
                body,
                retry_after_s: None,
            })
        }
    }

    /// Three owners' tokens on drifted schedules: the job reads of each
    /// poll are its share of the headroom, so an hour stays within the cap.
    fn drifted(repos: usize, interval_s: u64, name: &str) -> (usize, usize) {
        let owners = ["example-a", "example-b", "example-c"];
        let mut cfg = tmp_cfg(name);
        cfg.token_file = None;
        cfg.interval_s = interval_s;
        cfg.tokens = owners
            .iter()
            .map(|o| crate::config::OwnerToken {
                owner: (*o).into(),
                token_file: cfg.state_dir.join(o),
            })
            .collect();
        cfg.repos = (0..repos)
            .map(|i| RepoCfg::new(&format!("{}/r{i}", owners[i % 3]), "core"))
            .collect();
        cfg.check_tokens().unwrap();
        cfg.check_rate().unwrap();
        let mut tokens =
            crate::config::Tokens::new(owners.iter().map(|o| TokenId::Owner((*o).into())));
        for o in owners {
            tokens.set(TokenId::Owner(o.into()), Secret::new("tok-SYNTHETIC"));
        }
        let mut p = Periscope::new(cfg.repos.clone());
        let mut http = Authed::new(tokens, Busy { sent: 0, jobs: 0 });
        let mut slots = slots(&cfg);
        for (k, s) in slots.iter_mut().enumerate() {
            s.due_s = k as u64 * 23; // drifted apart
        }
        for now_s in 0..3600 {
            if slots.iter().any(|s| s.due_s <= now_s) {
                turn(
                    &cfg,
                    &mut p,
                    &mut http,
                    &mut slots,
                    now_s,
                    1_000,
                    &mut no_reload,
                );
            }
        }
        let _ = fs::remove_dir_all(&cfg.state_dir);
        (http.inner().sent, http.inner().jobs)
    }

    #[test]
    fn drifted_tokens_stay_within_the_hourly_cap() {
        // 15 repositories, 3 owners, every 85 s: the lists alone are near
        // the cap; a whole job budget per poll per token would pass it
        let (sent, _) = drifted(15, 85, "drift-tight");
        assert!(
            sent as u64 <= crate::config::MAX_REQUESTS_PER_HOUR,
            "{sent}"
        );
        // with room to spare the jobs are read, and the cap still holds
        let (sent, jobs) = drifted(15, 300, "drift-room");
        assert!(jobs > 0);
        assert!(
            sent as u64 <= crate::config::MAX_REQUESTS_PER_HOUR,
            "{sent}"
        );
    }

    #[test]
    fn a_webhook_only_brings_a_poll_forward_within_the_gap() {
        let a = TokenId::Owner("example-org".into());
        let b = TokenId::Default;
        // both polled at 100 with a 60 s interval: due at 160
        let mut slots = vec![
            Slot {
                id: a.clone(),
                delay_s: 60,
                due_s: 160,
                last_s: Some(100),
                trouble: false,
            },
            Slot {
                id: b.clone(),
                delay_s: 60,
                due_s: 160,
                last_s: Some(100),
                trouble: false,
            },
        ];
        let ids = BTreeSet::from([a.clone()]);
        // a delivery at 105: not before 100 + 30
        assert_eq!(hurry(&mut slots, &ids, 105, 60, 30), 130);
        assert_eq!(slots[0].due_s, 130);
        assert_eq!(slots[1].due_s, 160, "the other token is untouched");
        // a delivery at 140: now
        let mut s2 = vec![Slot {
            id: a.clone(),
            delay_s: 60,
            due_s: 160,
            last_s: Some(100),
            trouble: false,
        }];
        assert_eq!(hurry(&mut s2, &ids, 140, 60, 30), 140);
        // never later than it already was
        let mut s3 = vec![Slot {
            id: a.clone(),
            delay_s: 60,
            due_s: 120,
            last_s: Some(60),
            trouble: false,
        }];
        assert_eq!(hurry(&mut s3, &ids, 61, 60, 30), 90);
        // a token backing off is not hurried
        let mut s4 = vec![Slot {
            id: a.clone(),
            delay_s: 240,
            due_s: 340,
            last_s: Some(100),
            trouble: false,
        }];
        assert_eq!(hurry(&mut s4, &ids, 150, 60, 30), 340);
        // no token named: nothing moves
        let mut s5 = slots.clone();
        assert_eq!(hurry(&mut s5, &BTreeSet::new(), 150, 60, 30), 130);
        assert_eq!(s5, slots);
        // never polled yet: now
        let mut s6 = vec![Slot {
            id: a.clone(),
            delay_s: 60,
            due_s: 50,
            last_s: None,
            trouble: false,
        }];
        assert_eq!(hurry(&mut s6, &ids, 20, 60, 30), 20);
    }

    #[test]
    fn a_token_in_trouble_is_not_hurried_even_with_a_long_interval() {
        let a = TokenId::Default;
        let ids = BTreeSet::from([a.clone()]);
        // interval 900: the backoff cap equals the interval, so the wait
        // alone cannot tell; the flag does
        let mut slots = vec![Slot {
            id: a,
            delay_s: 900,
            due_s: 1000,
            last_s: Some(100),
            trouble: true,
        }];
        assert_eq!(hurry(&mut slots, &ids, 500, 900, 30), 1000);
        slots[0].polled(1000, 900);
        assert!(!slots[0].trouble);
        assert_eq!(hurry(&mut slots, &ids, 1100, 900, 30), 1100);
    }

    #[test]
    fn a_burst_of_webhooks_never_polls_faster_than_the_gap() {
        let a = TokenId::Default;
        let ids = BTreeSet::from([a.clone()]);
        let mut slots = vec![Slot {
            id: a,
            delay_s: 60,
            due_s: 0,
            last_s: None,
            trouble: false,
        }];
        let mut polls = Vec::new();
        // a delivery every second for ten minutes; poll whenever due
        for now in 0..600u64 {
            hurry(&mut slots, &ids, now, 60, 30);
            if slots[0].due_s <= now {
                polls.push(now);
                slots[0].polled(now, 60);
            }
        }
        assert!(polls.windows(2).all(|w| w[1] - w[0] >= 30), "{polls:?}");
        assert_eq!(polls.len(), 20);
    }
}
