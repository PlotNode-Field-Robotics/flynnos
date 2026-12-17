//! "Show me" (Portal stage 7, FT-283): the drop file a show request is
//! written to, and the thread that reads it and puts each allowed show on the
//! Portal's `/events` stream as a `show` event.
//!
//! The file is `<data>/show/requests.jsonl` (the folder mode 0700, the file
//! 0600, both made here at start). One JSON object per line, at most
//! [`MAX_LINE`] bytes:
//!
//! ```text
//! {"t":1767225600000,"session":"s-1","agent":"claude","path":"/i/FT-21","label":"Pump A history"}
//! ```
//!
//! `path` is required and must pass `flynnos_portal_api::show::check` (the
//! look-only allowlist); `label` is optional plain text (cleaned and cut to 80
//! characters); `t` (milliseconds since the epoch), `session` and `agent` are
//! optional and only logged, except that a `t` more than [`MAX_AGE_MS`] away
//! from now drops the line. Unknown fields are ignored.
//!
//! The MCP side (the `get` tool's show flag, a follow-up ticket) appends a
//! line; anything else running as this service's own user could too, which is
//! why the rules are here and not there: the file must be a regular file
//! owned by this user with no group or other bits, reading starts at its end
//! (nothing written while the daemon was down is shown), a show needs
//! [`MIN_GAP`] since the last one and at most [`PER_HOUR`] go out an hour, and
//! each line is counted (`accepted`, `invalid`, `oversize`, `rate_limited`).
//! A show is a request to a browser, never a command: it is not written to the
//! ledger and moves no data; the browser checks the path again and Flynn can
//! pause following.

use crate::logging;
use flynnos_portal_api::show::Refusal;
use flynnos_portal_api::{Hub, ShowRequest};
use serde_json::Value;
use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The folder in the data dir.
pub const SHOW_DIR: &str = "show";
/// The drop file in it.
pub const REQUESTS_FILE: &str = "requests.jsonl";
/// The longest line read, in bytes (without the newline); a longer one is
/// skipped whole and counted as `oversize`.
pub const MAX_LINE: usize = 1024;
/// At least this long between two shows.
pub const MIN_GAP: Duration = Duration::from_secs(2);
/// At most this many shows in any hour.
pub const PER_HOUR: usize = 30;
/// A line whose `t` is further than this from now is dropped.
pub const MAX_AGE_MS: u64 = 60_000;
/// How often the file is looked at.
pub const POLL: Duration = Duration::from_millis(500);
/// At most this much is read in one look; the rest waits for the next.
const READ_CAP: usize = 64 * 1024;
/// Once everything is read and the file is bigger than this, it is emptied.
const TRIM_AT: u64 = 256 * 1024;
/// The counts are logged this often (when they changed).
const SUMMARY_EVERY: Duration = Duration::from_secs(600);
/// Dropped lines logged one by one per summary period; after that, counted
/// only (a flood of bad lines must not flood the log).
const DROP_LOGS: u32 = 20;

/// Leave (`off`) or remove the marker the MCP side reads to know `[portal]
/// show` is false (`flynnos_mcp::show::OFF_FILE`). A fault is a log line: the
/// MCP side then still has the drop file's absence or this service's own
/// refusal to rely on.
pub fn mark_off(data: &Path, off: bool) {
    let dir = data.join(SHOW_DIR);
    let marker = dir.join(flynnos_mcp::show::OFF_FILE);
    let r = if off {
        flynnos_platform::lock::create_private_dir(&dir).and_then(|_| {
            OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&marker)
                .map(|_| ())
        })
    } else {
        match fs::remove_file(&marker) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    };
    if let Err(e) = r {
        logging::warn(
            "portal show marker not updated",
            &[("reason", &e.to_string())],
        );
    }
}

/// What happened to the lines read so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub accepted: u64,
    pub invalid: u64,
    pub oversize: u64,
    pub rate_limited: u64,
}

/// The gap and the hourly cap.
#[derive(Default)]
struct Limiter {
    last: Option<Instant>,
    hour: VecDeque<Instant>,
}

impl Limiter {
    fn allow(&mut self, now: Instant) -> bool {
        while self
            .hour
            .front()
            .is_some_and(|t| now.saturating_duration_since(*t) >= Duration::from_secs(3600))
        {
            self.hour.pop_front();
        }
        if self
            .last
            .is_some_and(|l| now.saturating_duration_since(l) < MIN_GAP)
            || self.hour.len() >= PER_HOUR
        {
            return false;
        }
        self.last = Some(now);
        self.hour.push_back(now);
        true
    }
}

/// One line, read.
#[derive(Debug, PartialEq, Eq)]
struct Line {
    req: ShowRequest,
    session: String,
    agent: String,
}

/// Why a line was dropped as `invalid`.
#[derive(Debug, PartialEq, Eq)]
enum Bad {
    NotUtf8,
    NotJson,
    /// A field of the wrong type, or no `path`.
    Shape,
    Stale,
    Path(Refusal),
}

impl Bad {
    fn code(&self) -> &'static str {
        match self {
            Bad::NotUtf8 => "not_utf8",
            Bad::NotJson => "not_json",
            Bad::Shape => "shape",
            Bad::Stale => "stale",
            Bad::Path(r) => r.code(),
        }
    }
}

/// An optional string field: absent is `""`, anything else not a string is
/// a bad shape.
fn text(o: &serde_json::Map<String, Value>, k: &str) -> Result<String, Bad> {
    match o.get(k) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(s)) => Ok(s.clone()),
        Some(_) => Err(Bad::Shape),
    }
}

/// Read one line (without its newline). `Ok(None)`: a blank line.
fn parse(line: &[u8], now_ms: u64) -> Result<Option<Line>, Bad> {
    let s = std::str::from_utf8(line).map_err(|_| Bad::NotUtf8)?;
    if s.trim().is_empty() {
        return Ok(None);
    }
    let v: Value = serde_json::from_str(s).map_err(|_| Bad::NotJson)?;
    let o = v.as_object().ok_or(Bad::Shape)?;
    let Some(Value::String(path)) = o.get("path") else {
        return Err(Bad::Shape);
    };
    match o.get("t") {
        None | Some(Value::Null) => {}
        Some(t) => {
            let t = t.as_u64().ok_or(Bad::Shape)?;
            if t.abs_diff(now_ms) > MAX_AGE_MS {
                return Err(Bad::Stale);
            }
        }
    }
    let label = text(o, "label")?;
    // only for the log: cleaned and cut like a label, shorter
    let short = |s: String| {
        flynnos_portal_api::show::clean_label(&s)
            .chars()
            .take(64)
            .collect::<String>()
    };
    let session = short(text(o, "session")?);
    let agent = short(text(o, "agent")?);
    let req = ShowRequest::new(path, &label).map_err(Bad::Path)?;
    Ok(Some(Line {
        req,
        session,
        agent,
    }))
}

/// Following the end of the drop file.
struct Tail {
    path: PathBuf,
    /// The file being followed (device, inode).
    id: Option<(u64, u64)>,
    pos: u64,
    /// The start of a line not yet ended (at most [`MAX_LINE`] bytes).
    partial: Vec<u8>,
    /// In a line that was too long: drop until its newline.
    skipping: bool,
}

impl Tail {
    fn restart(&mut self, id: (u64, u64), pos: u64) {
        self.id = Some(id);
        self.pos = pos;
        self.partial.clear();
        self.skipping = false;
    }

    /// Split `bytes` into whole lines; the end of a line not yet written
    /// waits in `partial`.
    fn feed(&mut self, bytes: &[u8], counts: &mut Counts, lines: &mut Vec<Vec<u8>>) {
        for piece in bytes.split_inclusive(|b| *b == b'\n') {
            let (body, ends) = match piece.strip_suffix(b"\n") {
                Some(b) => (b, true),
                None => (piece, false),
            };
            if !self.skipping {
                if self.partial.len() + body.len() > MAX_LINE {
                    counts.oversize += 1;
                    self.partial.clear();
                    self.skipping = true;
                } else {
                    self.partial.extend_from_slice(body);
                }
            }
            if ends {
                if !self.skipping {
                    lines.push(std::mem::take(&mut self.partial));
                }
                self.skipping = false;
            }
        }
    }
}

/// The drop file's folder and file are this user's and private, or why not.
fn private(meta: &fs::Metadata, what: &str, uid: u32) -> Result<(), String> {
    if meta.file_type().is_symlink() {
        return Err(format!("{what} is a symlink"));
    }
    if meta.uid() != uid {
        return Err(format!("{what} is not owned by this service's user"));
    }
    if meta.mode() & 0o077 != 0 {
        return Err(format!("{what} is open to other users (chmod go-rwx)"));
    }
    Ok(())
}

/// Reads the drop file and publishes what passes.
pub struct ShowWatcher {
    hub: Arc<Hub>,
    tail: Tail,
    limiter: Limiter,
    counts: Counts,
    uid: u32,
    /// The last reason the file was not read (logged once per change).
    refused: Option<String>,
    logged: Counts,
    summary_at: Instant,
    drop_logs: u32,
}

impl ShowWatcher {
    /// Make `<data>/show/` (0700) and the empty drop file (0600) if they are
    /// not there, and start following the file at its end.
    pub fn open(data: &Path, hub: Arc<Hub>) -> Result<ShowWatcher, String> {
        let dir = data.join(SHOW_DIR);
        flynnos_platform::lock::create_private_dir(&dir)
            .map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
        let uid = flynnos_mcp::hub::euid();
        let meta = fs::symlink_metadata(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        if !meta.is_dir() {
            return Err(format!("{} is not a folder", dir.display()));
        }
        private(&meta, &dir.display().to_string(), uid)?;
        let path = dir.join(REQUESTS_FILE);
        match OpenOptions::new()
            .append(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("cannot make {}: {e}", path.display())),
        }
        let mut w = ShowWatcher {
            hub,
            tail: Tail {
                path,
                id: None,
                pos: 0,
                partial: Vec::new(),
                skipping: false,
            },
            limiter: Limiter::default(),
            counts: Counts::default(),
            uid,
            refused: None,
            logged: Counts::default(),
            summary_at: Instant::now(),
            drop_logs: 0,
        };
        // start at the end: nothing written before this start is shown
        let (file, _) = w.open_checked()?;
        let meta = file
            .metadata()
            .map_err(|e| format!("{}: {e}", w.tail.path.display()))?;
        w.tail.restart((meta.dev(), meta.ino()), meta.len());
        Ok(w)
    }

    /// The counts so far.
    pub fn counts(&self) -> Counts {
        self.counts
    }

    /// The drop file, open for reading, if it is still this user's private
    /// regular file (checked before and after opening, so a swap between
    /// the two is caught).
    fn open_checked(&self) -> Result<(File, fs::Metadata), String> {
        let p = &self.tail.path;
        let name = p.display().to_string();
        let before = fs::symlink_metadata(p).map_err(|e| format!("{name}: {e}"))?;
        private(&before, &name, self.uid)?;
        if !before.is_file() {
            return Err(format!("{name} is not a regular file"));
        }
        let file = File::open(p).map_err(|e| format!("{name}: {e}"))?;
        let after = file.metadata().map_err(|e| format!("{name}: {e}"))?;
        if (after.dev(), after.ino()) != (before.dev(), before.ino()) {
            return Err(format!("{name} changed while it was opened"));
        }
        Ok((file, after))
    }

    /// Look at the file once: read what was added, publish what passes.
    pub fn poll(&mut self) {
        let now_ms = u64::try_from(logging::now_ms()).unwrap_or(0);
        self.poll_at(Instant::now(), now_ms);
    }

    fn poll_at(&mut self, now: Instant, now_ms: u64) {
        let oversize = self.counts.oversize;
        let lines = match self.read_new() {
            Ok(lines) => {
                if self.refused.take().is_some() {
                    logging::info("portal show file readable again", &[]);
                }
                lines
            }
            Err(e) => {
                if self.refused.as_deref() != Some(e.as_str()) {
                    logging::warn("portal show file not read", &[("reason", &e)]);
                    self.refused = Some(e);
                }
                Vec::new()
            }
        };
        if self.counts.oversize > oversize {
            self.dropped("oversize");
        }
        for line in lines {
            self.take(&line, now, now_ms);
        }
        self.summary(now);
    }

    /// The whole lines added since the last look (a missing file is made
    /// again; a new or shorter file is read from its start).
    fn read_new(&mut self) -> Result<Vec<Vec<u8>>, String> {
        let p = self.tail.path.clone();
        if matches!(fs::symlink_metadata(&p), Err(e) if e.kind() == io::ErrorKind::NotFound) {
            // removed: make it again, empty, and follow that
            let _ = OpenOptions::new()
                .append(true)
                .create_new(true)
                .mode(0o600)
                .open(&p);
        }
        let (mut file, meta) = self.open_checked()?;
        let id = (meta.dev(), meta.ino());
        if self.tail.id != Some(id) || meta.len() < self.tail.pos {
            // replaced or cut short: what is in it now is new
            self.tail.restart(id, 0);
        }
        let mut lines = Vec::new();
        if meta.len() == self.tail.pos {
            return Ok(lines);
        }
        let name = p.display().to_string();
        file.seek(SeekFrom::Start(self.tail.pos))
            .map_err(|e| format!("{name}: {e}"))?;
        let mut buf = Vec::new();
        let n = file
            .take(READ_CAP as u64)
            .read_to_end(&mut buf)
            .map_err(|e| format!("{name}: {e}"))?;
        self.tail.pos += n as u64;
        self.tail.feed(&buf, &mut self.counts, &mut lines);
        // all read and no line half written: empty a big file so it does not
        // grow for ever (a line appended between the read and this is lost,
        // like any show the limits drop)
        if self.tail.pos == meta.len()
            && meta.len() > TRIM_AT
            && self.tail.partial.is_empty()
            && !self.tail.skipping
            && let Ok(f) = OpenOptions::new().write(true).open(&p)
            // the file we read is still the one opened now (not swapped for a link)
            && f.metadata().is_ok_and(|m| (m.dev(), m.ino()) == id)
            && f.set_len(0).is_ok()
        {
            self.tail.pos = 0;
        }
        Ok(lines)
    }

    fn dropped(&mut self, reason: &str) {
        if self.drop_logs < DROP_LOGS {
            self.drop_logs += 1;
            logging::info("portal show dropped", &[("reason", reason)]);
        }
    }

    fn take(&mut self, line: &[u8], now: Instant, now_ms: u64) {
        let l = match parse(line, now_ms) {
            Ok(Some(l)) => l,
            Ok(None) => return,
            Err(b) => {
                self.counts.invalid += 1;
                self.dropped(b.code());
                return;
            }
        };
        if !self.limiter.allow(now) {
            self.counts.rate_limited += 1;
            self.dropped("rate_limited");
            return;
        }
        self.counts.accepted += 1;
        let shown = self.hub.show(&l.req, now_ms);
        logging::info(
            "portal show",
            &[
                ("path", &shown.path),
                ("label", &shown.label),
                ("agent", &l.agent),
                ("session", &l.session),
                ("seq", &shown.seq.to_string()),
            ],
        );
    }

    /// The counts, every [`SUMMARY_EVERY`] when they changed.
    fn summary(&mut self, now: Instant) {
        if now.saturating_duration_since(self.summary_at) < SUMMARY_EVERY {
            return;
        }
        self.summary_at = now;
        let dropped_quietly = self.drop_logs >= DROP_LOGS;
        self.drop_logs = 0;
        if self.counts == self.logged {
            return;
        }
        self.logged = self.counts;
        let c = self.counts;
        logging::info(
            "portal show counts",
            &[
                ("accepted", &c.accepted.to_string()),
                ("invalid", &c.invalid.to_string()),
                ("oversize", &c.oversize.to_string()),
                ("rate_limited", &c.rate_limited.to_string()),
                (
                    "some_drops_not_logged",
                    if dropped_quietly { "yes" } else { "no" },
                ),
            ],
        );
    }
}

/// Follow the drop file until `shutdown`.
pub fn run(mut w: ShowWatcher, shutdown: flynnos_platform::Shutdown) {
    while !shutdown.sleep(POLL) {
        w.poll();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;

    const NOW_MS: u64 = 1_767_225_600_000;

    struct T {
        base: PathBuf,
        hub: Arc<Hub>,
    }

    impl Drop for T {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.base);
        }
    }

    fn t(tag: &str) -> T {
        let base = std::env::temp_dir().join(format!("fdshow-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        T {
            base,
            hub: Arc::new(Hub::new(7)),
        }
    }

    impl T {
        fn watcher(&self) -> ShowWatcher {
            ShowWatcher::open(&self.base, Arc::clone(&self.hub)).unwrap()
        }

        fn file(&self) -> PathBuf {
            self.base.join(SHOW_DIR).join(REQUESTS_FILE)
        }

        fn append(&self, text: &str) {
            let mut f = OpenOptions::new().append(true).open(self.file()).unwrap();
            f.write_all(text.as_bytes()).unwrap();
        }
    }

    fn line(path: &str, label: &str) -> String {
        format!(
            "{}\n",
            serde_json::json!({"t": NOW_MS, "session": "s-1", "agent": "claude", "path": path, "label": label})
        )
    }

    #[test]
    fn the_off_marker_is_left_and_removed_and_a_missing_one_is_no_fault() {
        let t = t("off");
        let marker = t.base.join(SHOW_DIR).join(flynnos_mcp::show::OFF_FILE);
        // removing a marker that was never there is not a fault
        mark_off(&t.base, false);
        assert!(!marker.exists());
        assert!(
            !t.base.join(SHOW_DIR).exists(),
            "no folder made for nothing"
        );
        // off: the marker is there, private, and the folder is too
        mark_off(&t.base, true);
        assert!(marker.is_file());
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&marker), 0o600);
        assert_eq!(mode(&t.base.join(SHOW_DIR)), 0o700);
        // leaving it twice changes nothing
        mark_off(&t.base, true);
        assert!(marker.is_file());
        // on again: the marker is gone, and so is no error the second time
        mark_off(&t.base, false);
        assert!(!marker.exists());
        mark_off(&t.base, false);
        assert!(!marker.exists());
        // the folder stays, so a watcher can still open it
        assert!(t.base.join(SHOW_DIR).is_dir());
    }

    #[test]
    fn a_line_becomes_a_show_and_nothing_else_is_written() {
        let t = t("one");
        let mut w = t.watcher();
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&t.base.join(SHOW_DIR)), 0o700);
        assert_eq!(mode(&t.file()), 0o600);
        t.append(&line("/i/FT-21", "Pump A\nhistory"));
        w.poll_at(Instant::now(), NOW_MS);
        let s = t.hub.last_show().expect("shown");
        assert_eq!(s.path, "/i/FT-21");
        assert_eq!(s.label, "Pump A history");
        assert_eq!(s.seq, NOW_MS);
        assert_eq!(w.counts().accepted, 1);
        // a show is never a change: the ledger head is where it was
        assert_eq!(t.hub.head(), 7);
        // and nothing but the drop file's folder is in the data dir
        let names: Vec<_> = fs::read_dir(&t.base)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from(SHOW_DIR)]);
    }

    #[test]
    fn reading_starts_at_the_end_of_the_file() {
        let t = t("end");
        drop(t.watcher());
        // written while no one was reading
        t.append(&line("/search", "old"));
        let mut w = t.watcher();
        w.poll_at(Instant::now(), NOW_MS);
        assert_eq!(t.hub.last_show(), None);
        assert_eq!(w.counts(), Counts::default());
        t.append(&line("/assets", "new"));
        w.poll_at(Instant::now(), NOW_MS);
        assert_eq!(t.hub.last_show().unwrap().path, "/assets");
    }

    #[test]
    fn bad_lines_are_dropped_and_counted() {
        let t = t("bad");
        let mut w = t.watcher();
        let now = Instant::now();
        for (text, why) in [
            (line("/security", "passkeys"), "refused"),
            (line("/approve/pl-1", "ok it"), "approval"),
            (line("/views?sheet=install", ""), "sheet"),
            (line("https://evil.example/", ""), "not_a_path"),
            ("not json\n".to_string(), "not_json"),
            ("[1,2]\n".to_string(), "shape"),
            ("{\"label\":\"no path\"}\n".to_string(), "shape"),
            ("{\"path\":7}\n".to_string(), "shape"),
            ("{\"path\":\"/\",\"label\":{}}\n".to_string(), "shape"),
            (
                format!("{{\"path\":\"/\",\"t\":{}}}\n", NOW_MS - MAX_AGE_MS - 1),
                "stale",
            ),
            ("\u{ff}\u{fe}\n".to_string(), "not_json"),
        ] {
            let before = w.counts().invalid;
            t.append(&text);
            w.poll_at(now, NOW_MS);
            assert_eq!(w.counts().invalid, before + 1, "{why}: {text}");
        }
        // bytes that are not UTF-8 at all
        let mut f = OpenOptions::new().append(true).open(t.file()).unwrap();
        f.write_all(b"{\"path\":\"/\xff\"}\n").unwrap();
        w.poll_at(now, NOW_MS);
        assert_eq!(w.counts().invalid, 12);
        // blank lines are nothing
        t.append("\n  \n");
        w.poll_at(now, NOW_MS);
        assert_eq!(w.counts().invalid, 12);
        assert_eq!(t.hub.last_show(), None);
        assert_eq!(w.counts().accepted, 0);
        // a good line still goes through after all that
        t.append(&line("/github", ""));
        w.poll_at(now, NOW_MS);
        assert_eq!(t.hub.last_show().unwrap().path, "/github");
    }

    #[test]
    fn the_reasons_are_the_check_codes() {
        let p = |s: &str| parse(s.as_bytes(), NOW_MS).map(|l| l.map(|l| l.req.path().to_string()));
        assert_eq!(
            p(r#"{"path":"/security"}"#),
            Err(Bad::Path(Refusal::Refused))
        );
        assert_eq!(
            p(r#"{"path":"/approval/x","label":"go"}"#),
            Err(Bad::Path(Refusal::Approval))
        );
        assert_eq!(p(r#"{"path":"/","t":-1}"#), Err(Bad::Shape));
        assert_eq!(p(r#"{"path":"/","agent":3}"#), Err(Bad::Shape));
        // no t, extra fields: fine
        assert_eq!(
            p(r#"{"path":"/views?kind=task","extra":[1]}"#),
            Ok(Some("/views?kind=task".to_string()))
        );
        assert_eq!(p("   "), Ok(None));
        assert_eq!(Bad::Path(Refusal::Sheet).code(), "sheet");
    }

    #[test]
    fn a_long_line_is_skipped_whole() {
        let t = t("long");
        let mut w = t.watcher();
        let now = Instant::now();
        let long = format!(
            "{{\"path\":\"/\",\"label\":\"{}\"}}\n",
            "x".repeat(MAX_LINE)
        );
        // written in two pieces, as a slow writer might
        let (a, b) = long.split_at(MAX_LINE / 2);
        t.append(a);
        w.poll_at(now, NOW_MS);
        t.append(b);
        w.poll_at(now, NOW_MS);
        assert_eq!(w.counts().oversize, 1);
        assert_eq!(t.hub.last_show(), None);
        // the next line is read as usual
        t.append(&line("/search", "next"));
        w.poll_at(now, NOW_MS);
        assert_eq!(t.hub.last_show().unwrap().label, "next");
        // a line of exactly the cap is fine
        let (head, end) = (r#"{"path":"/assets","label":""#, r#""}"#);
        let exact = format!(
            "{head}{}{end}",
            "y".repeat(MAX_LINE - head.len() - end.len())
        );
        assert_eq!(exact.len(), MAX_LINE);
        t.append(&format!("{exact}\n"));
        w.poll_at(now + MIN_GAP, NOW_MS);
        assert_eq!(t.hub.last_show().unwrap().path, "/assets");
        assert_eq!(w.counts().oversize, 1);
    }

    #[test]
    fn a_half_written_line_waits_for_its_end() {
        let t = t("half");
        let mut w = t.watcher();
        let full = line("/views?kind=task", "tasks");
        let (a, b) = full.split_at(10);
        t.append(a);
        w.poll_at(Instant::now(), NOW_MS);
        assert_eq!(t.hub.last_show(), None);
        assert_eq!(w.counts(), Counts::default());
        t.append(b);
        w.poll_at(Instant::now(), NOW_MS);
        assert_eq!(t.hub.last_show().unwrap().path, "/views?kind=task");
    }

    #[test]
    fn shows_are_spaced_and_capped_per_hour() {
        let t = t("rate");
        let mut w = t.watcher();
        let start = Instant::now();
        t.append(&line("/", "one"));
        t.append(&line("/search", "two, too soon"));
        w.poll_at(start, NOW_MS);
        assert_eq!(w.counts().accepted, 1);
        assert_eq!(w.counts().rate_limited, 1);
        assert_eq!(t.hub.last_show().unwrap().label, "one");
        // one every gap, up to the hourly cap
        for i in 1..PER_HOUR as u32 + 4 {
            t.append(&line("/assets", "again"));
            w.poll_at(start + MIN_GAP * i, NOW_MS);
        }
        assert_eq!(w.counts().accepted, PER_HOUR as u64);
        assert_eq!(w.counts().rate_limited, 1 + 4);
        // an hour after the first, there is room again
        t.append(&line("/github", "later"));
        w.poll_at(start + Duration::from_secs(3600) + MIN_GAP, NOW_MS);
        assert_eq!(t.hub.last_show().unwrap().path, "/github");
    }

    #[test]
    fn a_file_cut_short_or_replaced_is_read_from_its_start() {
        let t = t("cut");
        let mut w = t.watcher();
        let now = Instant::now();
        t.append(&line("/", "first"));
        w.poll_at(now, NOW_MS);
        // cut to nothing, then written again
        fs::OpenOptions::new()
            .write(true)
            .open(t.file())
            .unwrap()
            .set_len(0)
            .unwrap();
        // seen short, so what comes next is read from the start
        w.poll_at(now, NOW_MS);
        t.append(&line("/search", "after the cut"));
        w.poll_at(now + MIN_GAP, NOW_MS);
        assert_eq!(t.hub.last_show().unwrap().label, "after the cut");
        // removed: made again, empty, and followed
        fs::remove_file(t.file()).unwrap();
        w.poll_at(now + MIN_GAP * 2, NOW_MS);
        assert!(t.file().exists());
        t.append(&line("/assets", "new file"));
        w.poll_at(now + MIN_GAP * 3, NOW_MS);
        assert_eq!(t.hub.last_show().unwrap().label, "new file");
        assert_eq!(w.counts().accepted, 3);
    }

    #[test]
    fn a_file_open_to_others_or_a_symlink_is_not_read() {
        let t = t("perm");
        let mut w = t.watcher();
        let now = Instant::now();
        fs::set_permissions(t.file(), fs::Permissions::from_mode(0o622)).unwrap();
        t.append(&line("/", "held back"));
        w.poll_at(now, NOW_MS);
        assert_eq!(t.hub.last_show(), None);
        assert!(w.refused.as_deref().unwrap().contains("other users"));
        // put right: read again (from where it was)
        fs::set_permissions(t.file(), fs::Permissions::from_mode(0o600)).unwrap();
        w.poll_at(now, NOW_MS);
        assert_eq!(w.refused, None);
        assert_eq!(t.hub.last_show().unwrap().label, "held back");
        // a symlink in its place is never followed
        let elsewhere = t.base.join("elsewhere.jsonl");
        fs::write(&elsewhere, line("/github", "via a link")).unwrap();
        fs::set_permissions(&elsewhere, fs::Permissions::from_mode(0o600)).unwrap();
        fs::remove_file(t.file()).unwrap();
        std::os::unix::fs::symlink(&elsewhere, t.file()).unwrap();
        w.poll_at(now + MIN_GAP, NOW_MS);
        assert!(w.refused.as_deref().unwrap().contains("symlink"));
        assert_eq!(t.hub.last_show().unwrap().label, "held back");
        // and a folder open to others refuses the start
        let t2 = self::t("perm-dir");
        let dir = t2.base.join(SHOW_DIR);
        fs::create_dir_all(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(ShowWatcher::open(&t2.base, Arc::clone(&t2.hub)).is_err());
    }

    #[test]
    fn a_big_file_is_emptied_once_read() {
        let t = t("trim");
        let mut w = t.watcher();
        let now = Instant::now();
        // blank lines are skipped without a count, so they fill it cheaply
        t.append(&"\n".repeat(TRIM_AT as usize + 10));
        for i in 0..10u32 {
            w.poll_at(now + Duration::from_millis(u64::from(i)), NOW_MS);
        }
        assert_eq!(fs::metadata(t.file()).unwrap().len(), 0);
        t.append(&line("/", "after the trim"));
        w.poll_at(now, NOW_MS);
        assert_eq!(t.hub.last_show().unwrap().label, "after the trim");
    }

    #[test]
    fn the_counts_are_summed_up_now_and_then() {
        let t = t("sum");
        let mut w = t.watcher();
        let now = Instant::now();
        t.append("garbage\n");
        w.poll_at(now, NOW_MS);
        assert_eq!(w.logged, Counts::default());
        w.poll_at(now + SUMMARY_EVERY, NOW_MS);
        assert_eq!(w.logged.invalid, 1);
    }
}
