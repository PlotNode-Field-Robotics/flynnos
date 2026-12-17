//! "Show me" from the MCP side (FT-283): `get {"ids":["FT-21"],"show":true}`
//! appends one request line to `<data>/show/requests.jsonl`, the drop file the
//! Portal side of the service follows (`flynnosd::portal_show`), so Flynn's
//! open Portal tab turns to that item.
//!
//! This side holds no rules of its own about *what* may be shown: the path is
//! built from the item id (`/i/<ID>`) and checked with the Portal's own
//! allowlist ([`flynnos_portal_api::show::check`]) before it is written, so an
//! agent can never name a path, and nothing outside look-only pages is
//! reachable. The service checks again when it reads the line and the browser
//! a third time.
//!
//! Off is a no-op with a note, never an error: the service leaves
//! `<data>/show/off` while `[portal] show = false`, and with no `show` folder
//! or drop file there is no Portal reading requests. The drop file must be a
//! regular file owned by this user with no group or other bits (the same test
//! the service applies), opened without following a symlink. Requests are
//! limited here too: at least [`MIN_GAP`] apart and [`PER_HOUR`] an hour,
//! counted across every client of this process (the service's own limits
//! still apply on top). A show moves no data and is not written to the ledger.

use flynnos_portal_api::show::{ShowRequest, check};
use std::collections::VecDeque;
use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The folder in the data dir (the service makes it, mode 0700).
pub const SHOW_DIR: &str = "show";
/// The drop file in it (the service makes it, mode 0600).
pub const REQUESTS_FILE: &str = "requests.jsonl";
/// Present while `[portal] show = false`; the service writes and removes it.
pub const OFF_FILE: &str = "off";
/// At least this long between two requests from this process.
pub const MIN_GAP: Duration = Duration::from_secs(5);
/// At most this many requests an hour from this process.
pub const PER_HOUR: usize = 20;

/// What a show request came to.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// One line was appended; the page is this path.
    Sent { path: String },
    /// Nothing was written, and why (plain words for the caller).
    Skipped { why: String },
}

/// Where requests go and how often.
#[derive(Debug)]
pub struct ShowDrop {
    dir: PathBuf,
    seen: Mutex<VecDeque<Instant>>,
}

impl ShowDrop {
    /// The drop for the service whose data folder is `data`.
    pub fn new(data: &Path) -> ShowDrop {
        ShowDrop {
            dir: data.join(SHOW_DIR),
            seen: Mutex::new(VecDeque::new()),
        }
    }

    /// Ask for item `id` (as the Portal writes it, `FT-21`) to be shown.
    pub fn request(&self, id: &str, label: &str, agent: &str, session: &str) -> Outcome {
        self.request_at(Instant::now(), id, label, agent, session)
    }

    pub(crate) fn request_at(
        &self,
        now: Instant,
        id: &str,
        label: &str,
        agent: &str,
        session: &str,
    ) -> Outcome {
        let skip = |why: &str| Outcome::Skipped { why: why.into() };
        let path = format!("/i/{id}");
        // the Portal's allowlist, here as well as there
        let req = match ShowRequest::new(&path, label) {
            Ok(r) => r,
            Err(r) => {
                return skip(&format!(
                    "the Portal does not show this item ({}); nothing was sent",
                    r.code()
                ));
            }
        };
        debug_assert!(check(req.path()).is_ok());
        let off = self.dir.join(OFF_FILE);
        if std::fs::symlink_metadata(&off).is_ok() {
            return skip("Show me is off ([portal] show = false); nothing was sent");
        }
        let line = format!(
            "{}\n",
            serde_json::json!({
                "t": now_ms(),
                "session": session,
                "agent": agent,
                "path": req.path(),
                "label": req.label(),
            })
        );
        // the file is checked before the limiter counts this request
        let mut f = match self.open() {
            Ok(f) => f,
            Err(why) => return skip(&why),
        };
        {
            let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
            while seen
                .front()
                .is_some_and(|t| now.saturating_duration_since(*t) >= Duration::from_secs(3600))
            {
                seen.pop_front();
            }
            if seen
                .back()
                .is_some_and(|t| now.saturating_duration_since(*t) < MIN_GAP)
            {
                return skip("too soon after the last show; nothing was sent");
            }
            if seen.len() >= PER_HOUR {
                return skip("too many shows this hour; nothing was sent");
            }
            seen.push_back(now);
        }
        // one write call of one whole line: appends of this size do not mix
        match f.write_all(line.as_bytes()) {
            Ok(()) => Outcome::Sent {
                path: req.path().to_string(),
            },
            Err(e) => skip(&format!("the show file could not be written ({e})")),
        }
    }

    /// The drop file, open for appending, if it is this user's private
    /// regular file and no symlink. A missing file means no Portal is
    /// reading requests: nothing is created here.
    fn open(&self) -> Result<std::fs::File, String> {
        let uid = crate::hub::euid();
        let none = || "no Portal is reading show requests here; nothing was sent".to_string();
        let bad =
            |what: &str| format!("the show {what} is not private to this user; nothing was sent");
        let dm = match std::fs::symlink_metadata(&self.dir) {
            Ok(m) => m,
            Err(_) => return Err(none()),
        };
        if !dm.is_dir() || dm.uid() != uid || dm.mode() & 0o077 != 0 {
            return Err(bad("folder"));
        }
        let f = OpenOptions::new()
            .append(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(self.dir.join(REQUESTS_FILE))
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::NotFound => none(),
                _ => bad("file"),
            })?;
        let m = f.metadata().map_err(|_| bad("file"))?;
        if !m.is_file() || m.uid() != uid || m.mode() & 0o077 != 0 {
            return Err(bad("file"));
        }
        Ok(f)
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn setup(name: &str) -> (PathBuf, ShowDrop) {
        let data = std::env::temp_dir().join(format!("flynnos-show-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let dir = data.join(SHOW_DIR);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let f = dir.join(REQUESTS_FILE);
        std::fs::write(&f, "").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
        let d = ShowDrop::new(&data);
        (data, d)
    }

    fn lines(data: &Path) -> Vec<String> {
        std::fs::read_to_string(data.join(SHOW_DIR).join(REQUESTS_FILE))
            .unwrap()
            .lines()
            .map(String::from)
            .collect()
    }

    #[test]
    fn writes_one_valid_line_and_limits_rate() {
        let (data, d) = setup("one");
        let t0 = Instant::now();
        let o = d.request_at(t0, "FT-21", "Pump A\u{202e} history", "claude", "s-1");
        assert_eq!(
            o,
            Outcome::Sent {
                path: "/i/FT-21".into()
            }
        );
        let l = lines(&data);
        assert_eq!(l.len(), 1);
        let v: serde_json::Value = serde_json::from_str(&l[0]).unwrap();
        assert_eq!(v["path"], "/i/FT-21");
        assert_eq!(v["label"], "Pump A history");
        assert_eq!(v["agent"], "claude");
        assert!(l[0].len() < 1024);
        // too soon, then fine again after the gap
        assert!(matches!(
            d.request_at(t0 + Duration::from_secs(1), "FT-22", "", "", ""),
            Outcome::Skipped { .. }
        ));
        assert_eq!(lines(&data).len(), 1);
        assert!(matches!(
            d.request_at(t0 + Duration::from_secs(6), "FT-22", "", "", ""),
            Outcome::Sent { .. }
        ));
        // the hourly cap
        for i in 0..PER_HOUR {
            let _ = d.request_at(
                t0 + Duration::from_secs(10 + 6 * i as u64),
                "FT-1",
                "",
                "",
                "",
            );
        }
        assert_eq!(lines(&data).len(), PER_HOUR);
        assert!(matches!(
            d.request_at(t0 + Duration::from_secs(600), "FT-1", "", "", ""),
            Outcome::Skipped { .. }
        ));
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn refuses_what_the_allowlist_refuses() {
        let (data, d) = setup("refuse");
        let t0 = Instant::now();
        // an id that would reach another page or carry a query is refused
        for bad in [
            "../security",
            "FT-1?sheet=x",
            "ft-1",
            "FT-1/x",
            "FT-1#a",
            "",
            "approve",
        ] {
            assert!(
                matches!(d.request_at(t0, bad, "", "", ""), Outcome::Skipped { .. }),
                "{bad}"
            );
        }
        assert!(lines(&data).is_empty());
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn off_marker_missing_file_and_loose_modes_are_no_ops() {
        let (data, d) = setup("off");
        let t0 = Instant::now();
        let dir = data.join(SHOW_DIR);
        std::fs::write(dir.join(OFF_FILE), "").unwrap();
        assert!(matches!(
            d.request_at(t0, "FT-1", "", "", ""),
            Outcome::Skipped { .. }
        ));
        std::fs::remove_file(dir.join(OFF_FILE)).unwrap();
        let f = dir.join(REQUESTS_FILE);
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(
            d.request_at(t0, "FT-1", "", "", ""),
            Outcome::Skipped { .. }
        ));
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::remove_file(&f).unwrap();
        assert!(matches!(
            d.request_at(t0, "FT-1", "", "", ""),
            Outcome::Skipped { .. }
        ));
        // no file was made
        assert!(!f.exists());
        // a symlink is not followed
        let target = data.join("elsewhere");
        std::fs::write(&target, "").unwrap();
        std::os::unix::fs::symlink(&target, &f).unwrap();
        assert!(matches!(
            d.request_at(t0, "FT-1", "", "", ""),
            Outcome::Skipped { .. }
        ));
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "");
        let _ = std::fs::remove_dir_all(&data);
    }
}
