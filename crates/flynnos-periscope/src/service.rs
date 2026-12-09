//! The poll loop on ARCADE: load the saved state, poll every interval, save
//! the state atomically (mode 0640, so the MCP hub's user, who must be in
//! this user's group, can read it for `brief`), append each new event to `events.jsonl`, and back off after
//! trouble. One log line per poll and one per event; never a secret.
//!
//! Stopping: std has no signal handling, so SIGTERM and SIGINT simply end
//! the process. Every file write is a temp file and a rename (or one
//! appended line), and the sleep is cut into one-second slices, so a stop
//! between polls loses nothing.

use crate::config::{Config, MAX_REQUESTS_PER_HOUR, open_nofollow, read_limited, read_token};
use crate::https::Https;
use crate::{Event, Http, Periscope, Resp};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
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
}

/// Whether a status asks the whole loop to back off.
pub fn backs_off(status: u16) -> bool {
    matches!(status, 401 | 403 | 429 | 500..=599)
}

/// Wraps a transport and notes the trouble its replies show.
pub struct Watch<'a> {
    pub inner: &'a mut dyn Http,
    pub trouble: Trouble,
}

impl Http for Watch<'_> {
    fn get(&mut self, path: &str, etag: Option<&str>) -> Result<Resp, String> {
        let r = self.inner.get(path, etag);
        match &r {
            Err(_) => self.trouble.any = true,
            Ok(resp) => {
                if resp.status == 401 {
                    self.trouble.unauthorized = true;
                }
                if backs_off(resp.status) {
                    self.trouble.any = true;
                    if matches!(resp.status, 403 | 429)
                        && let Some(s) = resp.retry_after_s
                    {
                        self.trouble.retry_after_s = self.trouble.retry_after_s.max(Some(s));
                    }
                }
            }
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

/// One poll, its files and its log lines. Returns the trouble seen.
pub fn poll_once(cfg: &Config, p: &mut Periscope, http: &mut dyn Http, now_ms: i64) -> Trouble {
    let mut w = Watch {
        inner: http,
        trouble: Trouble::default(),
    };
    let before: BTreeMap<String, Option<String>> = p
        .state
        .iter()
        .map(|(r, s)| (r.clone(), s.error.clone()))
        .collect();
    let events = p.poll(&mut w, now_ms);
    let trouble = w.trouble;
    let errors = p.state.values().filter(|s| s.error.is_some()).count();
    println!(
        "periscope: poll repos={} new_events={} errors={errors}",
        cfg.repos.len(),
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

/// `flynnos-periscope run`: never returns unless the start fails.
pub fn run(cfg: &Config) -> Result<(), String> {
    let rate = crate::config::requests_per_hour(cfg.repos.len(), cfg.interval_s);
    if rate > MAX_REQUESTS_PER_HOUR {
        return Err(format!("{rate} requests an hour is over the limit"));
    }
    make_state_dir(&cfg.state_dir)
        .map_err(|e| format!("cannot make the state directory ({:?})", e.kind()))?;
    let mut https = Https::new(read_token(&cfg.token_file)?);
    let mut p = load_state(cfg);
    println!(
        "periscope: start repos={} interval_s={} saved_events={}",
        cfg.repos.len(),
        cfg.interval_s,
        p.events().count()
    );
    let mut delay = cfg.interval_s;
    loop {
        let t = poll_once(cfg, &mut p, &mut https, now_ms());
        if t.unauthorized {
            match read_token(&cfg.token_file) {
                Ok(tok) => {
                    https.set_token(tok);
                    println!("periscope: HTTP 401: token file read again");
                }
                Err(e) => eprintln!("periscope: HTTP 401 and {e}"),
            }
        }
        delay = delay_after(cfg.interval_s, delay, &t);
        if t.any {
            println!("periscope: trouble, next poll in {delay}s");
        }
        sleep_s(delay);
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
            token_file: dir.join("token"),
            repos: vec![RepoCfg::new("example/app", "core")],
        }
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
            let t = poll_once(&cfg, &mut p, &mut Canned(status), 1_000);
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
        let t = poll_once(&cfg, &mut p, &mut RunsOk(&mut ok), 1_000);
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
        let t = poll_once(&cfg, &mut p, &mut Canned(404), 1_000);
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
        let t = poll_once(&cfg, &mut p, &mut Junk, 2_000);
        assert!(!t.any);
        // a 503 does slow the loop
        let t = poll_once(&cfg, &mut p, &mut Canned(503), 3_000);
        assert!(t.any);
        assert_eq!(delay_after(60, 60, &t), 120);
        let _ = fs::remove_dir_all(&cfg.state_dir);
    }

    #[test]
    fn retry_after_is_a_minimum_backoff_on_403_and_429_only() {
        let cfg = tmp_cfg("retry");
        let mut p = Periscope::new(cfg.repos.clone());
        let t = poll_once(&cfg, &mut p, &mut Canned(429), 1_000);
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
        let t = poll_once(&cfg, &mut p, &mut Five, 2_000);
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
}
