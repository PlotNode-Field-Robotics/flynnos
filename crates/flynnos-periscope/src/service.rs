//! The poll loop on ARCADE: load the saved state, poll every interval, save
//! the state atomically (mode 0644, so the MCP hub's user can read it for
//! `brief`), append each new event to `events.jsonl`, and back off after
//! trouble. One log line per poll and one per event; never a secret.
//!
//! Stopping: std has no signal handling, so SIGTERM and SIGINT simply end
//! the process. Every file write is a temp file and a rename (or one
//! appended line), and the sleep is cut into one-second slices, so a stop
//! between polls loses nothing.

use crate::config::{Config, read_token};
use crate::https::Https;
use crate::{Event, Http, Periscope, Resp};
use serde_json::Value;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The longest wait after trouble, in seconds.
pub const BACKOFF_MAX_S: u64 = 15 * 60;
/// The saved state is small; a file larger than this is not ours.
pub const MAX_STATE_BYTES: u64 = 16 * 1024 * 1024;

/// What one poll's replies said, as the loop needs it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Trouble {
    /// A 401: the token is wrong or was replaced; read the file again.
    pub unauthorized: bool,
    /// A 403 or 429 (rate limit), another non-2xx/304 status, or a
    /// transport error: wait longer.
    pub any: bool,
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
            Ok(resp) => match resp.status {
                200 | 304 => {}
                401 => {
                    self.trouble.unauthorized = true;
                    self.trouble.any = true;
                }
                _ => self.trouble.any = true,
            },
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

/// The saved watcher, or a fresh one when the file is missing or unreadable.
pub fn load_state(cfg: &Config) -> Periscope {
    let p = cfg.state_file();
    let v: Value = fs::metadata(&p)
        .ok()
        .filter(|m| m.len() <= MAX_STATE_BYTES)
        .and_then(|_| fs::read_to_string(&p).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    Periscope::from_json(cfg.repos.clone(), &v)
}

/// Write `bytes` to `path` through a temp file and a rename, mode 0644.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("state");
    let tmp = path.with_file_name(format!(".{name}.tmp"));
    let _ = fs::remove_file(&tmp);
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    // the umask may have cut the mode; the hub's user must read it
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o644))?;
    fs::rename(&tmp, path)
}

/// Save the watcher to `state.json`.
pub fn save_state(cfg: &Config, p: &Periscope) -> std::io::Result<()> {
    let mut text = p.to_json().to_string();
    text.push('\n');
    write_atomic(&cfg.state_file(), text.as_bytes())
}

/// Append one JSON line per event to `events.jsonl` (mode 0644).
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
        .mode(0o644)
        .open(cfg.events_file())?;
    f.write_all(text.as_bytes())?;
    f.sync_all()
}

/// One poll, its files and its log lines. Returns the trouble seen.
pub fn poll_once(cfg: &Config, p: &mut Periscope, http: &mut dyn Http, now_ms: i64) -> Trouble {
    let mut w = Watch {
        inner: http,
        trouble: Trouble::default(),
    };
    let events = p.poll(&mut w, now_ms);
    let trouble = w.trouble;
    let errors = p.state.values().filter(|s| s.error.is_some()).count();
    println!(
        "periscope: poll repos={} new_events={} errors={errors}",
        cfg.repos.len(),
        events.len()
    );
    for e in &events {
        println!("periscope: event {}", e.line());
    }
    if let Err(e) = append_events(cfg, &events) {
        eprintln!("periscope: cannot append events.jsonl ({:?})", e.kind());
    }
    if let Err(e) = save_state(cfg, p) {
        eprintln!("periscope: cannot save state.json ({:?})", e.kind());
    }
    Trouble {
        any: trouble.any || errors > 0,
        ..trouble
    }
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
    fs::create_dir_all(&cfg.state_dir)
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
        delay = next_delay(cfg.interval_s, delay, t.any);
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
            (0, false, true),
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
        // a poll that reads empty lists: clean, saved, mode 0644
        let mut ok = Canned(200);
        let t = poll_once(&cfg, &mut p, &mut RunsOk(&mut ok), 1_000);
        assert!(!t.any);
        let m = fs::metadata(cfg.state_file()).unwrap();
        assert_eq!(m.permissions().mode() & 0o777, 0o644);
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
        assert_eq!(Event::from_json(&v), Some(ev));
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
