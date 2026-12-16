//! The macOS unified log (FT-821 M3), read from a file.
//!
//! `log stream` refuses users outside the `admin` group, and the Tentacle
//! runs as the unprivileged `_tentacle`. So a separate root launchd job
//! runs only Apple's own `/usr/bin/log` ([`argv`], with the fixed
//! [`PREDICATE`]) and its stdout goes to a file owned by `_tentacle`
//! (0600, capped by launchd). No FlynnOS code runs as root.
//!
//! This collector tails that file: each pass reads what is there and
//! truncates it ([`Tailer`]). The writer appends, so its next line lands
//! at the new end. Lines are never read twice; a line cut in half by a
//! pass is kept until its end arrives. While the Tentacle is down the
//! file is the spool, up to its cap; a file somehow larger than the cap
//! is read from its last `cap` bytes, and what was skipped is reported.
//!
//! Each `logEvent` line becomes a [`Source::Journal`] event with
//! `os=macos`, so the existing playbooks see it and the Mac ones can
//! tell. [`parse_line`] has no cfg, so it is tested on Linux.

use std::fs::OpenOptions;
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::time::Duration;

use kora_core::{Event, Severity, Source};
use serde_json::Value;

use super::{Collector, Sink, cut};
use crate::util::now_ms;

/// Longest unified-log line kept; a longer one is dropped.
pub const MAX_LINE: usize = 64 * 1024;

/// Where the root job writes by default.
pub const DEFAULT_PATH: &str = "/var/db/tentacle/oslog.ndjson";

/// The default cap, matching the launchd job's file size limit.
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

/// Days since 1970-01-01 for a civil date (proleptic Gregorian).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Parse `log`'s timestamp, `2026-12-16 03:19:02.976543-0700`, to Unix
/// milliseconds.
pub fn parse_time(s: &str) -> Option<i64> {
    let s = s.trim();
    let (date, rest) = s.split_once(' ')?;
    let mut d = date.split('-');
    let y: i64 = d.next()?.parse().ok()?;
    let mo: i64 = d.next()?.parse().ok()?;
    let da: i64 = d.next()?.parse().ok()?;
    if d.next().is_some() || !(1..=12).contains(&mo) || !(1..=31).contains(&da) {
        return None;
    }
    // The zone is the last 5 characters: +hhmm or -hhmm.
    if rest.len() < 13 || !rest.is_char_boundary(rest.len() - 5) {
        return None;
    }
    let (clock, zone) = rest.split_at(rest.len() - 5);
    let sign = match zone.as_bytes()[0] {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let zh: i64 = zone.get(1..3)?.parse().ok()?;
    let zm: i64 = zone.get(3..5)?.parse().ok()?;
    let (hms, frac) = clock.split_once('.').unwrap_or((clock, ""));
    let mut t = hms.split(':');
    let h: i64 = t.next()?.parse().ok()?;
    let mi: i64 = t.next()?.parse().ok()?;
    let se: i64 = t.next()?.parse().ok()?;
    if t.next().is_some() || h > 23 || mi > 59 || se > 60 {
        return None;
    }
    let ms: i64 = if frac.is_empty() {
        0
    } else {
        if !frac.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let f3: String = frac.chars().chain("000".chars()).take(3).collect();
        f3.parse().ok()?
    };
    let secs = days_from_civil(y, mo, da) * 86_400 + h * 3600 + mi * 60 + se
        - sign * (zh * 3600 + zm * 60);
    Some(secs * 1000 + ms)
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
    /// Bytes skipped: over the cap, or a line longer than [`MAX_LINE`].
    pub skipped: u64,
    /// The file is not there (the root job has not written yet).
    pub missing: bool,
}

/// Reads and truncates the file the root job appends to.
#[derive(Debug)]
pub struct Tailer {
    path: PathBuf,
    cap: u64,
    /// The start of a line whose end has not arrived yet.
    carry: Vec<u8>,
}

impl Tailer {
    /// A tailer for `path` that reads at most `cap` bytes a pass.
    pub fn new(path: PathBuf, cap: u64) -> Tailer {
        Tailer {
            path,
            cap: cap.max(1),
            carry: Vec::new(),
        }
    }

    /// Read everything the file holds, truncate it, and return the whole
    /// lines (with any line left over from the last pass in front).
    pub fn pass(&mut self) -> std::io::Result<Pass> {
        let mut f = match OpenOptions::new().read(true).write(true).open(&self.path) {
            Ok(f) => f,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                return Ok(Pass {
                    missing: true,
                    ..Pass::default()
                });
            }
            Err(e) => return Err(e),
        };
        let mut out = Pass::default();
        let size = f.metadata()?.len();
        if size == 0 {
            return Ok(out);
        }
        // Larger than the cap: keep the newest `cap` bytes.
        let start = size.saturating_sub(self.cap);
        if start > 0 {
            f.seek(SeekFrom::Start(start))?;
            out.skipped += start;
        }
        let mut buf = Vec::new();
        loop {
            let room = self.cap.saturating_sub(buf.len() as u64);
            (&mut f).take(room).read_to_end(&mut buf)?;
            let len = f.metadata()?.len();
            let pos = start + buf.len() as u64;
            if len <= pos {
                break;
            }
            if buf.len() as u64 >= self.cap {
                // Still growing past the cap: what is beyond is lost.
                out.skipped += len - pos;
                break;
            }
        }
        // Truncate straight away, so the next pass never sees these bytes
        // again; the writer appends at the new end.
        f.set_len(0)?;

        if start > 0 {
            // The read began mid-file: drop the cut line and anything
            // carried, which no longer joins up.
            out.skipped += self.carry.len() as u64;
            self.carry.clear();
            match buf.iter().position(|&b| b == b'\n') {
                Some(i) => {
                    out.skipped += i as u64 + 1;
                    buf.drain(..=i);
                }
                None => {
                    out.skipped += buf.len() as u64;
                    buf.clear();
                }
            }
        }
        let mut data = std::mem::take(&mut self.carry);
        data.extend_from_slice(&buf);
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
        Ok(out)
    }
}

/// The collector.
pub struct Oslog {
    tailer: Tailer,
    interval: Duration,
}

impl Oslog {
    /// Tail `path` every `interval`, at most `cap` bytes a pass.
    pub fn new(path: PathBuf, cap: u64, interval: Duration) -> Oslog {
        Oslog {
            tailer: Tailer::new(path, cap),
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
                .map_err(|e| format!("unified log file: {}", e.kind()))?;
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
                            "unified log: {} bytes skipped (over the cap or an overlong line)",
                            p.skipped
                        ),
                    )
                    .with_field("os", "macos")
                    .with_field("identifier", "tentacle"),
                );
            }
            if !sink.sleep(self.interval) {
                return Ok(());
            }
        }
    }
}
