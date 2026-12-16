//! The macOS unified log (FT-821 M3), read from a file.
//!
//! `log stream` refuses users outside the `admin` group, and the Tentacle
//! runs as the unprivileged `_tentacle`. So a separate root launchd job
//! runs only Apple's own `/usr/bin/log` ([`argv`], with the fixed
//! [`PREDICATE`]) and its stdout goes to a file owned by `_tentacle`
//! (0600, capped by launchd's file size limit). No FlynnOS code runs as
//! root.
//!
//! **How the file is read ([`Tailer`]).** The Tentacle never truncates or
//! rewrites the file, so it can never drop a byte a concurrent writer is
//! appending. It keeps an offset, reads at most one chunk a pass, and
//! keeps a half-written last line until its end arrives. The position is
//! saved in a small cursor file (inode and the start of the first line
//! not yet whole; written, synced, then renamed into place) only after
//! the pass's lines were handed on, so a restart never skips a line and
//! re-reads at most the last pass. A file that shrinks under it (cut or
//! replaced in place) is read again from its start. To keep the file
//! small it **rotates by rename**: once it has read everything, the
//! offset is past `rotate_at` and the path is still the file it reads
//! (same inode), it renames the file to `<path>.old`.
//! The writer still holds the same inode and carries on appending there;
//! the Tentacle keeps reading it by its open handle. When the writer
//! exits (at the file size limit, or for any other reason) launchd starts
//! a new one, which creates a fresh file at `path`. Only then, with the
//! old writer gone, the Tentacle reads `.old` to its end, deletes it and
//! moves to the new file at offset 0. A `.old` that cannot be deleted is
//! reported and tried again after a growing pause; reading goes on with
//! the new file. While the Tentacle is down the file is the spool, up to
//! launchd's cap.
//!
//! The file is opened with `O_NOFOLLOW` and must be a regular file owned
//! by root or by the Tentacle's own user and not writable by group or
//! others; anything else is refused.
//!
//! **For the launchd job (M6), to check there:**
//! * The job must open its output with `O_APPEND`: a restarted `log`
//!   writes into a file that may still hold unread lines, and without
//!   `O_APPEND` it would write over them from offset 0. Check that
//!   `StandardOutPath` is opened in append mode; if not, run Apple's
//!   `log` through `/bin/sh -c 'exec /usr/bin/log … >> FILE'`.
//! * The job needs a file size limit (`SoftResourceLimits.FileSize`):
//!   after a rotation the old `log` keeps appending to `.old` until it
//!   exits, and only the limit makes it exit; without one `.old` grows
//!   for ever.
//! * Rotation costs a gap: after the old `log` dies at the size limit,
//!   launchd waits `ThrottleInterval` before the new one, and `log stream`
//!   starts at "now". Keep the cap large enough that this is rare.
//! * `log stream` writing to a file (not a terminal) may buffer its
//!   output, so lines can arrive late or cut mid-line. The tailer copes
//!   with cut lines; how late they arrive is to be measured on a Mac.
//!
//! Each `logEvent` line becomes a [`Source::Journal`] event with
//! `os=macos`, so the existing playbooks see it and the Mac ones can
//! tell. [`parse_line`] has no cfg, so it is tested on Linux.

use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

use kora_core::{Event, Severity, Source};
use serde_json::Value;

use super::{Collector, Sink, cut};
use crate::util::now_ms;

/// Longest unified-log line kept; a longer one is dropped.
pub const MAX_LINE: usize = 64 * 1024;

/// Most bytes read in one pass (the rest waits for the next pass, which
/// comes at once).
pub const CHUNK: usize = 256 * 1024;

/// Where the root job writes by default.
pub const DEFAULT_PATH: &str = "/var/db/tentacle/oslog.ndjson";

/// The default cap, matching the launchd job's file size limit. The
/// tailer rotates at half of it.
pub const DEFAULT_CAP: u64 = 64 * 1024 * 1024;

/// The fixed predicate: kernel faults and errors and panic reports, APFS
/// and disk I/O errors, launchd crashes and throttling, power events
/// (sleep, wake, shutdown cause), software update failures and
/// authentication failures. Not "all errors", which is thousands a
/// minute.
pub const PREDICATE: &str = concat!(
    "(process == \"kernel\" AND (messageType == fault OR messageType == error",
    " OR eventMessage CONTAINS[c] \"panic\"))",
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
    /// Something to show in the collector state (a `.old` that cannot be
    /// deleted); reading goes on.
    pub problem: Option<String>,
}

/// The file being read.
#[derive(Debug)]
struct Current {
    file: File,
    ino: u64,
    offset: u64,
    /// Renamed to `.old`: the writer may still append to it.
    rotated: bool,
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

/// Reads the file the root job appends to, by offset, rotating by rename
/// (see the module doc). Call [`Tailer::commit`] once the lines of a pass
/// are handed on, to save the position.
#[derive(Debug)]
pub struct Tailer {
    path: PathBuf,
    old: PathBuf,
    cursor: Option<PathBuf>,
    rotate_at: u64,
    cur: Option<Current>,
    /// The start of a line whose end has not arrived yet.
    carry: Vec<u8>,
    saved: Option<(u64, u64)>,
    /// A finished `.old` that could not be deleted: when to try again,
    /// and the pause after that.
    old_retry: Option<(std::time::Instant, Duration)>,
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
    /// A tailer for `path` that renames it to `<path>.old` once it has
    /// read past `rotate_at` bytes. `cursor`, when given, is where the
    /// position is saved between runs.
    pub fn new(path: PathBuf, rotate_at: u64, cursor: Option<PathBuf>) -> Tailer {
        let mut old = path.clone().into_os_string();
        old.push(".old");
        Tailer {
            path,
            old: PathBuf::from(old),
            cursor,
            rotate_at: rotate_at.max(1),
            cur: None,
            carry: Vec::new(),
            saved: None,
            old_retry: None,
        }
    }

    fn load_cursor(&self) -> Option<(u64, u64)> {
        let text = std::fs::read_to_string(self.cursor.as_ref()?).ok()?;
        let mut w = text.split_whitespace();
        if w.next()? != "v1" {
            return None;
        }
        Some((w.next()?.parse().ok()?, w.next()?.parse().ok()?))
    }

    /// Save the position: the start of the line not yet whole (so a
    /// restart reads that line again from its start). Written to a
    /// temporary file, synced, then renamed over the cursor. Call it once
    /// the lines of the last pass were handed on.
    pub fn commit(&mut self) {
        let (Some(path), Some(c)) = (&self.cursor, &self.cur) else {
            return;
        };
        let now = (c.ino, c.offset.saturating_sub(self.carry.len() as u64));
        if self.saved == Some(now) {
            return;
        }
        let mut tmp = path.clone().into_os_string();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        let write = || -> std::io::Result<()> {
            use std::io::Write;
            let mut f = File::create(&tmp)?;
            f.write_all(format!("v1 {} {}\n", now.0, now.1).as_bytes())?;
            f.sync_all()?;
            std::fs::rename(&tmp, path)
        };
        if write().is_ok() {
            self.saved = Some(now);
        }
    }

    /// Open the file to read: a `.old` left by a rotation first, else the
    /// file itself, at the saved offset when the saved inode is the same.
    fn open(&mut self) -> std::io::Result<bool> {
        let saved = self.load_cursor();
        let at = |ino: u64, len: u64| match saved {
            Some((i, off)) if i == ino && off <= len => off,
            _ => 0,
        };
        if let Some((f, ino)) = open_checked(&self.old)? {
            let fresh = open_checked(&self.path)?;
            if fresh
                .as_ref()
                .is_some_and(|(_, i)| saved.is_some_and(|s| s.0 == *i))
            {
                // We had already moved on to the new file: .old is done.
                drop(f);
                self.remove_old();
            } else {
                let len = f.metadata()?.len();
                self.cur = Some(Current {
                    file: f,
                    ino,
                    offset: at(ino, len),
                    rotated: true,
                });
                return Ok(true);
            }
        }
        match open_checked(&self.path)? {
            Some((f, ino)) => {
                let len = f.metadata()?.len();
                self.cur = Some(Current {
                    file: f,
                    ino,
                    offset: at(ino, len),
                    rotated: false,
                });
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// Delete a finished `.old`. On failure, try again later with a
    /// growing pause (1 minute up to 1 hour) instead of every pass.
    fn remove_old(&mut self) -> Option<String> {
        match std::fs::remove_file(&self.old) {
            Ok(()) => {
                self.old_retry = None;
                None
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                self.old_retry = None;
                None
            }
            Err(e) => {
                let pause = self.old_retry.map_or(Duration::from_secs(60), |(_, p)| {
                    (p * 2).min(Duration::from_secs(3600))
                });
                self.old_retry = Some((std::time::Instant::now() + pause, pause));
                Some(format!(
                    "cannot delete the finished .old file: {}",
                    e.kind()
                ))
            }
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
    /// and rotate or move on to a new file when it is safe. The position
    /// is saved by [`Tailer::commit`], not here.
    pub fn pass(&mut self) -> std::io::Result<Pass> {
        let mut out = Pass::default();
        if self
            .old_retry
            .is_some_and(|(at, _)| std::time::Instant::now() >= at)
            && self.cur.as_ref().is_some_and(|c| !c.rotated)
        {
            out.problem = self.remove_old();
        }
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
            let here = ino_at(&self.path);
            if !c.rotated && here != Some(c.ino) {
                // The file at the path is no longer the one we read (gone,
                // or replaced): treat ours as finished once a new writer
                // has made the next file.
                c.rotated = true;
            }
            if c.rotated {
                // A new file at `path` means launchd started a new writer,
                // so the old one has exited: read ours to its true end,
                // then move on to the new file.
                if here.is_some_and(|i| i != c.ino) {
                    let m = Self::read_at(c, CHUNK, &mut buf)?;
                    if m == CHUNK {
                        out.more = true;
                    } else {
                        self.split(&buf, &mut out);
                        // A cut last line of a finished file never ends.
                        out.skipped += self.carry.len() as u64;
                        self.carry.clear();
                        self.cur = None;
                        if let Some(p) = self.remove_old() {
                            out.problem = Some(p);
                        }
                        // Open the new file now, so commit() saves it.
                        if let Some((f, ino)) = open_checked(&self.path)? {
                            self.cur = Some(Current {
                                file: f,
                                ino,
                                offset: 0,
                                rotated: false,
                            });
                        }
                        out.more = true;
                        return Ok(out);
                    }
                }
            } else if c.offset >= self.rotate_at
                && c.file.metadata()?.len() == c.offset
                && self.old.symlink_metadata().is_err()
                && ino_at(&self.path) == Some(c.ino)
            {
                // Everything read and the path is still our file: rename.
                // The writer keeps its handle and appends to the renamed
                // file, which we keep reading.
                std::fs::rename(&self.path, &self.old)?;
                c.rotated = true;
            }
        }
        self.split(&buf, &mut out);
        Ok(out)
    }
}

/// The collector.
pub struct Oslog {
    tailer: Tailer,
    interval: Duration,
}

impl Oslog {
    /// Tail `path` every `interval`, rotating it at half of `cap`; the
    /// position is saved in `cursor`.
    pub fn new(path: PathBuf, cap: u64, interval: Duration, cursor: Option<PathBuf>) -> Oslog {
        Oslog {
            tailer: Tailer::new(path, cap / 2, cursor),
            interval,
        }
    }
}

impl Collector for Oslog {
    fn name(&self) -> &'static str {
        "oslog"
    }

    fn run(&mut self, sink: &mut Sink) -> Result<(), String> {
        loop {
            if sink.stopped() {
                return Ok(());
            }
            let p = self
                .tailer
                .pass()
                .map_err(|e| format!("unified log file: {e}"))?;
            if p.missing {
                sink.set_idle("no unified log file yet (the oslog launchd job writes it)");
            }
            for line in &p.lines {
                if let Some(e) = parse_line(sink.device(), line) {
                    sink.emit(e);
                }
            }
            if p.skipped > 0 {
                let device = sink.device().to_string();
                sink.emit(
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
            if let Some(problem) = &p.problem {
                sink.set_error(problem);
            }
            // The lines are handed on: now save the position.
            self.tailer.commit();
            if !p.more && !sink.sleep(self.interval) {
                return Ok(());
            }
        }
    }
}
