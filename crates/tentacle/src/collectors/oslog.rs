//! The macOS unified log (FT-821 M3, M6), read from a file.
//!
//! `log stream` refuses users outside the `admin` group, and the Tentacle
//! runs as the unprivileged `_tentacle`. So a separate root launchd job
//! (`dist/macos/org.flynnos.tentacle-oslog.plist`) runs only Apple's own
//! programs: `newsyslog` once at its start, then `/usr/bin/log` ([`argv`], with the fixed [`PREDICATE`]) and appends its
//! stdout to a file in a **root-owned** folder (`/var/db/tentacle-oslog`,
//! root:_tentacle 0750; the file 0640). The Tentacle's user can read the
//! file but can neither replace it nor put a link in its place, so root
//! never writes anywhere `_tentacle` chooses. No FlynnOS code runs as root.
//!
//! **Rotation is root's, by macOS's own newsyslog** (an
//! `/etc/newsyslog.d/` entry installed with the job): past its size it
//! renames the file to `<path>.0`, makes a new empty one and stops the old
//! `log` through its pid file; launchd starts a new `log`, which appends to
//! the new file. macOS runs newsyslog only about once an hour, so the job
//! also runs it on the file each time it starts (FT-1852), and its
//! `SoftResourceLimits.FileSize` ([`DEFAULT_CAP`]) makes a flood start it
//! again: a full file stops `log`, the next start rotates it, and lines are
//! read again within a minute. Lost: what was logged in between.
//!
//! **How the file is read ([`Tailer`]).** The Tentacle never writes,
//! renames or deletes it. It keeps an offset and the file's inode (saved in
//! a small cursor file, so a restart neither re-reads nor skips), reads at
//! most one chunk a pass, and keeps a half-written last line until its end
//! arrives. It follows rotation **by inode only**: it keeps reading its
//! open handle; once the path names a different file and has done so for
//! [`SETTLE`] (so the old `log` has been stopped), it reads its old file to
//! the end and moves to the new one at offset 0. After a restart, a cursor
//! whose inode is now `<path>.0` resumes there first. When the file was
//! rotated twice before its end was reached, `<path>.0` is a newer file that
//! was never read: it is read before the current one.
//!
//! Every file is opened with `O_NOFOLLOW | O_NONBLOCK` and checked on the
//! open descriptor itself (no window between check and use): a regular
//! file owned by root or by the Tentacle's own user and not writable by
//! group or others; anything else is refused.
//!
//! Each `logEvent` line becomes a [`Source::Journal`] event with
//! `os=macos`, so the existing playbooks see it and the Mac ones can
//! tell. [`parse_line`] has no cfg, so it is tested on Linux.

use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kora_core::{Event, Severity, Source};
use serde_json::Value;

use super::rollup::{Excuse, Rollup, RollupLine, Shape};
use super::{Collector, Sink, cut};
use crate::util::now_ms;

/// Longest unified-log line kept; a longer one is dropped.
pub const MAX_LINE: usize = 64 * 1024;

/// Most bytes read in one pass (the rest waits for the next pass, which
/// comes at once).
pub const CHUNK: usize = 256 * 1024;

/// Where the root job writes by default (a root-owned folder).
pub const DEFAULT_PATH: &str = "/var/db/tentacle-oslog/oslog.ndjson";

/// The root job's file size limit: newsyslog rotates the file well before
/// it, except in a flood between two of its hourly runs. Then `log` stops
/// here and the job's next start rotates the file.
pub const DEFAULT_CAP: u64 = 64 * 1024 * 1024;

/// What newsyslog renames the file to (the newest old file).
pub const ROTATED_SUFFIX: &str = ".0";
/// The one before it, which newsyslog keeps as well: read when two
/// rotations came before the reader got to the end of a file (FT-1863).
pub const OLDER_SUFFIX: &str = ".1";

/// How long the path must name a new file before the old one is read to
/// its end and left: newsyslog makes the new file, then stops the old
/// `log`.
pub const SETTLE: Duration = Duration::from_secs(2);

/// The fixed predicate: kernel faults and errors and panic reports, APFS
/// and disk I/O errors, launchd crashes and throttling, power events
/// (sleep, wake, shutdown cause), software update failures and
/// authentication failures. Not "all errors", which is thousands a
/// minute.
///
/// Three kernel lines that filled the file within minutes are left out at
/// the source (FT-1852), each by its whole shape and only at `Error`: the
/// `SID ... fClientTask ... not found` line (whatever `log` puts for the
/// task), the QUIC flow statistics line and the Skywalk `ifflags` line.
pub const PREDICATE: &str = concat!(
    "(process == \"kernel\" AND (messageType == fault OR messageType == error",
    " OR eventMessage CONTAINS[c] \"panic\")",
    " AND NOT (messageType == error AND (",
    "eventMessage LIKE \"SID: 0x* task: <*> buffer: 0x* buffer->fClientTask = 0x* not found\"",
    " OR eventMessage LIKE \"necp_request_quic_netstats: req quic stats,",
    " necp_client flow_registration flow_stats missing for pid *\"",
    " OR eventMessage LIKE \"progress_indicators_for_interface - nstat get ifflags",
    " and progressdigest resulted in Skywalk error, ifflags=*\")))",
    " OR (subsystem == \"com.apple.apfs\" AND (messageType == error OR messageType == fault))",
    " OR (eventMessage CONTAINS[c] \"I/O error\")",
    " OR (process == \"launchd\" AND (eventMessage CONTAINS[c] \"crashed\"",
    " OR eventMessage CONTAINS[c] \"exited due to\"",
    " OR eventMessage CONTAINS[c] \"throttl\"))",
    " OR (process == \"powerd\" AND (eventMessage CONTAINS[c] \"sleep\"",
    " OR eventMessage CONTAINS[c] \"wake\" OR eventMessage CONTAINS[c] \"shutdown cause\"))",
    " OR (process == \"softwareupdated\" AND (messageType == error OR messageType == fault))",
    " OR ((process == \"sudo\" OR process == \"sshd\" OR process == \"loginwindow\")",
    " AND (eventMessage CONTAINS[c] \"fail\" OR eventMessage CONTAINS[c] \"incorrect\"))",
);

/// How long the quiet rules count before one summary line (seconds).
pub const QUIET_WINDOW_S: u64 = 300;

/// The Apple daemons whose own sandbox denials are known chatter on a
/// Mac in daily use (seen on a real MacBook: thousands a day, never a
/// problem). A denial from any other process stays.
const CHATTY_SANDBOX_DAEMONS: &[&str] = &[
    "contactsd",
    "imagent",
    "duetexpertd",
    "parsecd",
    "locationd",
    "findmybeaconingd",
    "UserEventAgent",
];

/// The places of Apple's own system files whose refused reads are chatter.
const SYSTEM_PATHS: &[&str] = &["/private/var/db/", "/Library/Apple/", "/System/"];

/// One built-in rule: identifier and message globs, and what else it asks.
/// It takes lines up to `upto`, never a fault (error).
fn rule(name: &str, identifier: &str, message: &str, upto: Severity, shape: Shape) -> RollupLine {
    RollupLine {
        name: name.into(),
        identifier: identifier.into(),
        message: message.into(),
        upto,
        level: Severity::Info,
        shape,
    }
}

/// The quiet rules for the Mac's routine chatter (FT-1377), as roll-up
/// rules: each matching line is **counted** and one summary event per window
/// says how many came ([`Rollup`]), so nothing is dropped unseen. Only these
/// are taken:
/// - `powerd` assertion bookkeeping ("Process X Created/Released ...
///   Assertion ...", and in the `assertions` category "Process X Summary
///   Prevent.../UserIsActive/NoIdleSleepAssertion ...") and "Cancelling
///   notification display wake";
/// - a sandbox or System Policy denial from one of
///   [`CHATTY_SANDBOX_DAEMONS`] for a `mach-lookup` of a `com.apple.*`
///   service or a `user-preference-read/write` of a `com.apple.*` domain, and
///   a System Policy file read, by one of them or `findmydeviced`, of a path
///   in [`SYSTEM_PATHS`], with or without the kernel's "N duplicate
///   report(s) for" prefix. The summary names the processes;
/// - four kernel lines that repeat all day (network statistics, QUIC flow
///   statistics, `host_statistics64` size, an `SID` task line). [`PREDICATE`]
///   now keeps all but the size line out of the file; their rules still
///   count what an older job writes;
/// - `sshd`'s "send failed: Invalid argument" from the name resolver, which
///   comes with every login.
///
/// Real sleep and wake lines ("Entering Sleep", the wake reason, the
/// shutdown cause), every other denial, every fault and any line that
/// mentions a failure ([`super::quiet::NEVER_DROP`]) outside the excused
/// part of its own shape ([`Excuse`]) are not taken.
pub fn quiet_rules() -> Vec<RollupLine> {
    let mut v = Vec::new();
    let excused = |excuse| Shape {
        excuse,
        ..Shape::default()
    };
    for (msg, excuse) in [
        ("Process * Created *Assertion *", Excuse::ProcessName),
        ("Process * Released *Assertion *", Excuse::ProcessName),
        ("Cancelling notification display wake*", Excuse::None),
    ] {
        let shape = excused(excuse);
        v.push(rule(
            "mac power assertions",
            "powerd",
            msg,
            Severity::Notice,
            shape,
        ));
    }
    for msg in [
        "Process * Summary Prevent*",
        "Process * Summary UserIsActive *",
        "Process * Summary NoIdleSleepAssertion *",
    ] {
        let shape = Shape {
            category: Some("assertions"),
            ..excused(Excuse::ProcessName)
        };
        v.push(rule(
            "mac power assertions",
            "powerd",
            msg,
            Severity::Notice,
            shape,
        ));
    }
    // The kernel logs its chatter at "Error", which the oslog collector reads
    // as a warning.
    let mut denial = |line: String, without: Option<&'static str>| {
        for pre in ["", "* duplicate report* for "] {
            let shape = Shape {
                without,
                ..excused(Excuse::AppleService)
            };
            v.push(rule(
                "mac sandbox denials",
                "kernel",
                &format!("{pre}{line}"),
                Severity::Warning,
                shape,
            ));
        }
    };
    for d in CHATTY_SANDBOX_DAEMONS {
        for op in [
            "mach-lookup com.apple.*",
            "user-preference-read com.apple.*",
            "user-preference-write com.apple.*",
        ] {
            denial(format!("Sandbox: {d}(*) deny(1) {op}"), None);
        }
        denial(
            format!("System Policy: {d}(*) deny(1) mach-lookup com.apple.*"),
            None,
        );
    }
    // File reads: only of Apple's own system places. The data volume, with
    // the user's files, is also under /System/.
    for d in CHATTY_SANDBOX_DAEMONS.iter().chain(&["findmydeviced"]) {
        for op in ["file-read-data", "file-read-metadata"] {
            for path in SYSTEM_PATHS {
                denial(
                    format!("System Policy: {d}(*) deny(1) {op} {path}*"),
                    Some("/System/Volumes/"),
                );
            }
        }
    }
    for (name, msg, excuse) in [
        (
            "mac kernel network statistics",
            "progress_indicators_for_interface - nstat get ifflags and progressdigest resulted in Skywalk error, ifflags=*",
            Excuse::Phrase("resulted in skywalk error"),
        ),
        (
            "mac kernel quic statistics",
            "necp_request_quic_netstats: req quic stats, necp_client flow_registration flow_stats missing for pid *",
            // what follows is process ids and names
            Excuse::After("flow_stats missing for pid "),
        ),
        (
            "mac kernel vm statistics size",
            "vm: host_statistics64() count is larger than expected (actual:* > *). This is most likely a *",
            Excuse::After("this is most likely a "),
        ),
        (
            "mac kernel SID task lines",
            "SID: 0x* task: <decode: mismatch for [%p] got [SCALAR private sz:*]> buffer: *",
            Excuse::None,
        ),
    ] {
        v.push(rule(
            name,
            "kernel",
            msg,
            Severity::Warning,
            excused(excuse),
        ));
    }
    v.push(rule(
        "mac ssh resolver lines",
        "sshd",
        "send failed: Invalid argument",
        Severity::Warning,
        Shape {
            subsystem: Some("com.apple.network.libinfo"),
            category: Some("si_destination_compare"),
            without: None,
            excuse: Excuse::Phrase("send failed: invalid argument"),
        },
    ));
    v
}

/// The root job's command line: Apple's `log`, nothing else.
pub fn argv(predicate: &str) -> Vec<String> {
    [
        "/usr/bin/log",
        "stream",
        "--style",
        "ndjson",
        "--level",
        "default",
        "--predicate",
        predicate,
    ]
    .iter()
    .map(|s| (*s).to_string())
    .collect()
}

/// The severity for a unified-log `messageType`.
pub fn severity(message_type: &str) -> Severity {
    match message_type {
        "Fault" => Severity::Error,
        "Error" => Severity::Warning,
        "Info" => Severity::Info,
        "Debug" => Severity::Debug,
        _ => Severity::Notice,
    }
}

fn digits(s: &str, n: usize) -> Option<i64> {
    if s.len() != n || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// Days since 1970-01-01 for a civil date (proleptic Gregorian), with
/// checked arithmetic.
fn days_from_civil(y: i64, m: i64, d: i64) -> Option<i64> {
    let y = if m <= 2 { y.checked_sub(1)? } else { y };
    let era = y.div_euclid(400);
    let yoe = y.checked_sub(era.checked_mul(400)?)?;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era.checked_mul(146_097)?
        .checked_add(doe)?
        .checked_sub(719_468)
}

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        2 if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Parse `log`'s timestamp, `2026-12-16 03:19:02.976543-0700`, to Unix
/// milliseconds. Every part has its fixed number of digits (so no sign,
/// no overflow); anything out of range is None, never a panic.
pub fn parse_time(s: &str) -> Option<i64> {
    let s = s.trim();
    let (date, rest) = s.split_once(' ')?;
    let mut d = date.split('-');
    let y = digits(d.next()?, 4)?;
    let mo = digits(d.next()?, 2)?;
    let da = digits(d.next()?, 2)?;
    if d.next().is_some() || !(1..=12).contains(&mo) || da < 1 || da > days_in_month(y, mo) {
        return None;
    }
    // The zone is the last 5 bytes: +hhmm or -hhmm.
    let split = rest.len().checked_sub(5)?;
    if !rest.is_char_boundary(split) {
        return None;
    }
    let (clock, zone) = rest.split_at(split);
    let sign = match zone.as_bytes().first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let zh = digits(zone.get(1..3)?, 2)?;
    let zm = digits(zone.get(3..5)?, 2)?;
    if zh > 23 || zm > 59 {
        return None;
    }
    let (hms, frac) = clock.split_once('.').unwrap_or((clock, ""));
    let mut t = hms.split(':');
    let h = digits(t.next()?, 2)?;
    let mi = digits(t.next()?, 2)?;
    let se = digits(t.next()?, 2)?;
    if t.next().is_some() || h > 23 || mi > 59 || se > 60 {
        return None;
    }
    if frac.len() > 9 || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let ms: i64 = frac
        .bytes()
        .chain(std::iter::repeat(b'0'))
        .take(3)
        .fold(0, |a, b| a * 10 + i64::from(b - b'0'));
    let secs = days_from_civil(y, mo, da)?
        .checked_mul(86_400)?
        .checked_add(h * 3600 + mi * 60 + se)?
        .checked_sub(sign * (zh * 3600 + zm * 60))?;
    secs.checked_mul(1000)?.checked_add(ms)
}

fn str_field<'a>(o: &'a serde_json::Map<String, Value>, k: &str) -> Option<&'a str> {
    o.get(k).and_then(Value::as_str).filter(|s| !s.is_empty())
}

/// Parse one line of `log stream --style ndjson`. None for anything that
/// is not a log event with a message (the "Filtering the log data" header,
/// activity and signpost events, a cut line).
pub fn parse_line(device: &str, line: &[u8]) -> Option<Event> {
    let v: Value = serde_json::from_slice(line).ok()?;
    let o = v.as_object()?;
    if str_field(o, "eventType") != Some("logEvent") {
        return None;
    }
    let message = str_field(o, "eventMessage")?.trim();
    if message.is_empty() {
        return None;
    }
    let time_ms = str_field(o, "timestamp")
        .and_then(parse_time)
        .unwrap_or_else(now_ms);
    let sev = severity(str_field(o, "messageType").unwrap_or("Default"));
    let mut e = Event::new(
        device,
        Source::Journal,
        time_ms,
        sev,
        cut(message, kora_core::wire::MAX_MESSAGE),
    )
    .with_field("os", "macos");
    if let Some(p) = str_field(o, "processImagePath") {
        let name = p.rsplit('/').next().unwrap_or(p);
        if !name.is_empty() {
            e = e.with_field("identifier", cut(name, 128));
        }
    }
    if let Some(pid) = o.get("processID").and_then(Value::as_u64) {
        e = e.with_field("pid", pid.to_string());
    }
    if let Some(s) = str_field(o, "subsystem") {
        e = e.with_field("subsystem", cut(s, 128));
    }
    if let Some(c) = str_field(o, "category") {
        e = e.with_field("category", cut(c, 128));
    }
    if let Some(t) = str_field(o, "messageType") {
        e = e.with_field("level", cut(t, 16));
    }
    Some(e)
}

/// What one tailer pass found.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Pass {
    /// Whole lines, without the newline.
    pub lines: Vec<Vec<u8>>,
    /// Bytes skipped: a line longer than [`MAX_LINE`], or a cut last line
    /// of a finished file.
    pub skipped: u64,
    /// There is no file yet (the root job has not written).
    pub missing: bool,
    /// The pass stopped at [`CHUNK`]: more is waiting, read again now.
    pub more: bool,
}

/// The file being read.
#[derive(Debug)]
struct Current {
    file: File,
    ino: u64,
    offset: u64,
    /// When the path was first seen naming another file (rotated).
    moved_at: Option<std::time::Instant>,
}

/// Open `p` for reading, refusing a link, anything but a regular file, a
/// file owned by anyone but root or this user, and a file group or others
/// may write. None when it is not there.
pub fn open_checked(p: &Path) -> std::io::Result<Option<(File, u64)>> {
    let mut o = OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // No link; and a FIFO put in its place must not block the open.
        o.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let f = match o.open(p) {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let m = f.metadata()?;
    if !m.file_type().is_file() {
        return Err(std::io::Error::new(
            ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if m.uid() != 0 && m.uid() != crate::sys::euid() {
            return Err(std::io::Error::new(
                ErrorKind::PermissionDenied,
                "owned by another user",
            ));
        }
        if m.mode() & 0o022 != 0 {
            return Err(std::io::Error::new(
                ErrorKind::PermissionDenied,
                "writable by group or others",
            ));
        }
        Ok(Some((f, m.ino())))
    }
    #[cfg(not(unix))]
    {
        Ok(Some((f, 0)))
    }
}

/// Reads the file the root job appends to, by offset, following
/// newsyslog's rotation by inode (see the module doc). Call
/// [`Tailer::commit`] once the lines of a pass are handed on, to save the
/// position.
#[derive(Debug)]
pub struct Tailer {
    path: PathBuf,
    rotated: PathBuf,
    older: PathBuf,
    cursor: Option<PathBuf>,
    settle: Duration,
    cur: Option<Current>,
    /// The start of a line whose end has not arrived yet.
    carry: Vec<u8>,
    handed: Option<(u64, u64)>,
}

/// The inode at `p`, without following a link.
fn ino_at(p: &Path) -> Option<u64> {
    let m = p.symlink_metadata().ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(m.ino())
    }
    #[cfg(not(unix))]
    {
        let _ = m;
        Some(0)
    }
}

impl Tailer {
    /// A tailer for `path` (rotated by root to `<path>.0`). `cursor`, when
    /// given, is where the position is saved between runs.
    pub fn new(path: PathBuf, cursor: Option<PathBuf>) -> Tailer {
        let beside = |suffix: &str| {
            let mut p = path.clone().into_os_string();
            p.push(suffix);
            PathBuf::from(p)
        };
        Tailer {
            rotated: beside(ROTATED_SUFFIX),
            older: beside(OLDER_SUFFIX),
            path,
            cursor,
            settle: SETTLE,
            cur: None,
            carry: Vec::new(),
            handed: None,
        }
    }

    /// The same with another settle time (tests).
    pub fn with_settle(mut self, settle: Duration) -> Tailer {
        self.settle = settle;
        self
    }

    fn load_cursor(&self) -> Option<(u64, u64)> {
        let text = std::fs::read_to_string(self.cursor.as_ref()?).ok()?;
        let mut w = text.split_whitespace();
        if w.next()? != "v1" {
            return None;
        }
        Some((w.next()?.parse().ok()?, w.next()?.parse().ok()?))
    }

    /// The position to save, when it moved since the last call: the start
    /// of the line not yet whole (so a restart reads that line again from
    /// its start).
    pub fn position(&mut self) -> Option<Mark> {
        let (Some(path), Some(c)) = (&self.cursor, &self.cur) else {
            return None;
        };
        let now = (c.ino, c.offset.saturating_sub(self.carry.len() as u64));
        if self.handed == Some(now) {
            return None;
        }
        self.handed = Some(now);
        Some(Mark {
            cursor: path.clone(),
            ino: now.0,
            offset: now.1,
        })
    }

    /// Save the position now. Call it only once the lines of the last pass
    /// are safe.
    pub fn commit(&mut self) {
        if let Some(m) = self.position()
            && !m.save()
        {
            self.handed = None;
        }
    }

    /// The file to read after `done`: the next newer one by name. When
    /// `done` has no name left (rotated past), the oldest rotated file
    /// written no earlier than `since`, else the file itself.
    fn after(&self, done: u64, since: Option<std::time::SystemTime>) -> &PathBuf {
        let chain = [&self.older, &self.rotated, &self.path];
        if let Some(k) = chain.iter().position(|p| ino_at(p) == Some(done)) {
            return chain
                .into_iter()
                .skip(k + 1)
                .find(|p| ino_at(p).is_some())
                .unwrap_or(&self.path);
        }
        let unread = |p: &&PathBuf| {
            p.symlink_metadata()
                .is_ok_and(|m| since.is_some_and(|s| m.modified().is_ok_and(|t| t >= s)))
        };
        chain.into_iter().take(2).find(unread).unwrap_or(&self.path)
    }

    /// Open the file to read: a rotated one when the saved position is in
    /// it (we stopped before reaching its end), else the file itself, at
    /// the saved offset when the saved inode is the same. When the saved
    /// file is gone (rotated past), a newer rotated file comes first.
    fn open(&mut self) -> std::io::Result<bool> {
        // What was read may be ahead of what is saved.
        let saved = self.handed.or_else(|| self.load_cursor());
        let at = |ino: u64, len: u64| match saved {
            Some((i, off)) if i == ino && off <= len => off,
            _ => 0,
        };
        // When the position was saved: what was written since is unread.
        let saved_at = self
            .cursor
            .as_ref()
            .and_then(|c| c.metadata().ok())
            .and_then(|m| m.modified().ok());
        let first = match saved {
            Some((s_ino, _)) => [&self.path, &self.rotated, &self.older]
                .into_iter()
                .find(|p| ino_at(p) == Some(s_ino))
                .unwrap_or_else(|| self.after(s_ino, saved_at)),
            None => &self.path,
        };
        match open_checked(first)? {
            Some((f, ino)) => {
                let len = f.metadata()?.len();
                self.cur = Some(Current {
                    file: f,
                    ino,
                    offset: at(ino, len),
                    moved_at: None,
                });
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// Read up to `max` bytes at the current offset into `buf`.
    fn read_at(c: &mut Current, max: usize, buf: &mut Vec<u8>) -> std::io::Result<usize> {
        c.file.seek(SeekFrom::Start(c.offset))?;
        let start = buf.len();
        (&mut c.file).take(max as u64).read_to_end(buf)?;
        let n = buf.len() - start;
        c.offset += n as u64;
        Ok(n)
    }

    fn split(&mut self, buf: &[u8], out: &mut Pass) {
        let mut data = std::mem::take(&mut self.carry);
        data.extend_from_slice(buf);
        let mut rest: &[u8] = &data;
        while let Some(i) = rest.iter().position(|&b| b == b'\n') {
            let line = &rest[..i];
            rest = &rest[i + 1..];
            if line.len() > MAX_LINE {
                out.skipped += line.len() as u64 + 1;
            } else if !line.is_empty() {
                out.lines.push(line.to_vec());
            }
        }
        if rest.len() > MAX_LINE {
            out.skipped += rest.len() as u64;
        } else {
            self.carry = rest.to_vec();
        }
    }

    /// One pass: read at most [`CHUNK`] new bytes, return the whole lines,
    /// and move on to a new file once the path has named it for
    /// [`SETTLE`]. The position is saved by [`Tailer::commit`], not here.
    pub fn pass(&mut self) -> std::io::Result<Pass> {
        let mut out = Pass::default();
        if self.cur.is_none() && !self.open()? {
            out.missing = true;
            return Ok(out);
        }
        let mut buf = Vec::new();
        let Some(c) = self.cur.as_mut() else {
            return Ok(out);
        };
        // A file that shrank was cut or replaced in place: start again at
        // its beginning (the cut line, if any, cannot join up).
        if c.file.metadata()?.len() < c.offset {
            c.offset = 0;
            out.skipped += self.carry.len() as u64;
            self.carry.clear();
        }
        let n = Self::read_at(c, CHUNK, &mut buf)?;
        out.more = n == CHUNK;
        if !out.more {
            // Rotated: the path names another file. Only once it has for
            // `settle` is the old writer surely stopped; until then keep
            // reading ours.
            let here = ino_at(&self.path);
            if here.is_some_and(|i| i != c.ino) {
                let now = std::time::Instant::now();
                let since = *c.moved_at.get_or_insert(now);
                if now.duration_since(since) >= self.settle {
                    let m = Self::read_at(c, CHUNK, &mut buf)?;
                    if m == CHUNK {
                        out.more = true;
                    } else {
                        let done = c.ino;
                        let since = c.file.metadata()?.modified().ok();
                        self.split(&buf, &mut out);
                        // A cut last line of a finished file never ends.
                        out.skipped += self.carry.len() as u64;
                        self.carry.clear();
                        self.cur = None;
                        // Open the next file now, so commit() saves it.
                        let next = self.after(done, since);
                        if let Some((f, ino)) = open_checked(next)? {
                            self.cur = Some(Current {
                                file: f,
                                ino,
                                offset: 0,
                                moved_at: None,
                            });
                        }
                        out.more = true;
                        return Ok(out);
                    }
                }
            } else {
                c.moved_at = None;
            }
        }
        self.split(&buf, &mut out);
        Ok(out)
    }
}

/// A read position: in which file (by inode), and where.
#[derive(Debug, Clone)]
pub struct Mark {
    cursor: PathBuf,
    ino: u64,
    offset: u64,
}

impl Mark {
    /// Write the cursor file: a temporary file, synced, then renamed.
    fn save(&self) -> bool {
        let text = format!("v1 {} {}\n", self.ino, self.offset);
        crate::util::write_atomic(&self.cursor, text.as_bytes(), 0o600).is_ok()
    }
}

/// Most positions waiting to be saved; past this the newest takes the
/// last one's place.
const MAX_MARKS: usize = 256;

/// The positions the collector has read to, each with how many events it had
/// handed over by then. The agent saves one only when that many are on disk
/// (FT-1577).
#[derive(Debug, Clone, Default)]
pub struct Positions(Arc<Mutex<VecDeque<(u64, Mark)>>>);

impl Positions {
    fn add(&self, sent: u64, mark: Mark) {
        if let Ok(mut q) = self.0.lock() {
            if q.len() >= MAX_MARKS {
                q.pop_back();
            }
            q.push_back((sent, mark));
        }
    }

    /// Is a position waiting to be saved?
    pub fn waiting(&self) -> bool {
        self.0.lock().is_ok_and(|q| !q.is_empty())
    }

    /// The first `handled` events are on disk: save the newest position that
    /// covers no more than those.
    pub fn commit(&self, handled: u64) {
        let Ok(mut q) = self.0.lock() else { return };
        let n = q.iter().take_while(|(sent, _)| *sent <= handled).count();
        if n > 0 && q.get(n - 1).is_some_and(|(_, m)| m.save()) {
            q.drain(..n);
        }
    }
}

/// The collector.
pub struct Oslog {
    tailer: Tailer,
    positions: Positions,
    interval: Duration,
    /// Routine chatter, counted into summaries (FT-1377).
    rollup: Rollup,
}

impl Oslog {
    /// Tail `path` every `interval`; the position is saved in `cursor`.
    pub fn new(path: PathBuf, interval: Duration, cursor: Option<PathBuf>) -> Oslog {
        Oslog {
            tailer: Tailer::new(path, cursor),
            positions: Positions::default(),
            interval,
            rollup: Rollup::new(quiet_rules(), false, QUIET_WINDOW_S),
        }
    }
}

/// Emit the quiet rules' summaries when their window is over (or `force`).
fn flush_quiet(rollup: &mut Rollup, sink: &mut Sink, force: bool) {
    for e in rollup.flush(sink.device(), now_ms(), force) {
        sink.emit(e.with_field("os", "macos"));
    }
}

impl Collector for Oslog {
    fn name(&self) -> &'static str {
        "oslog"
    }

    fn positions(&self) -> Option<Positions> {
        Some(self.positions.clone())
    }

    fn run(&mut self, sink: &mut Sink) -> Result<(), String> {
        loop {
            if sink.stopped() {
                flush_quiet(&mut self.rollup, sink, true);
                return Ok(());
            }
            let p = self
                .tailer
                .pass()
                .map_err(|e| format!("unified log file: {e}"))?;
            if p.missing {
                sink.set_idle("no unified log file yet (the oslog launchd job writes it)");
            }
            let mut handed_over = true;
            for line in &p.lines {
                if let Some(e) = parse_line(sink.device(), line) {
                    if self.rollup.add(&e, now_ms()) {
                        continue;
                    }
                    handed_over &= sink.emit_kept(e);
                }
            }
            flush_quiet(&mut self.rollup, sink, false);
            if p.skipped > 0 {
                let device = sink.device().to_string();
                handed_over &= sink.emit_kept(
                    Event::new(
                        device,
                        Source::Journal,
                        now_ms(),
                        Severity::Warning,
                        format!(
                            "unified log: {} bytes skipped (an overlong or cut line)",
                            p.skipped
                        ),
                    )
                    .with_field("os", "macos")
                    .with_field("identifier", "tentacle"),
                );
            }
            // The lines are handed on. The agent saves the position once
            // they are on disk.
            if handed_over && let Some(mark) = self.tailer.position() {
                self.positions.add(sink.sent(), mark);
            }
            if !p.more && !sink.sleep(self.interval) {
                flush_quiet(&mut self.rollup, sink, true);
                return Ok(());
            }
        }
    }
}
