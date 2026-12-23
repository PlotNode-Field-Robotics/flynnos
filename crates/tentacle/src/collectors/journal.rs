//! The systemd journal, through a `journalctl -f -o json` child process
//! (no libsystemd). The cursor of the last handled entry is saved, so a
//! restart resumes with `--after-cursor`; a first start begins at
//! `--since now`.
//!
//! With a `directory` (the `ha_app` profile, FT-821 H2) it reads the
//! journal files there (`journalctl --directory`), which is the host
//! journal mounted read-only into a Home Assistant app, instead of the
//! journal of the system it runs on.
//!
//! Entries that systemd (PID 1) writes about a unit (`UNIT=` or
//! `USER_UNIT=`) become [`Source::Systemd`] events for that unit, so the
//! playbooks for failed units, restart loops and failed mounts see them.
//! Kernel entries (`_TRANSPORT=kernel`) are skipped while the kernel log
//! collector reads /dev/kmsg itself, and become [`Source::Kmsg`] events
//! when it cannot.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use kora_core::{Event, Severity, Source};
use serde_json::Value;

use super::quiet::{NEVER_DROP, Quiet, ha_line_is_info};
use super::rollup::Rollup;
use super::{Collector, Cursor, Sink, cut};
use crate::util::now_ms;

/// Longest journal line read.
pub const MAX_LINE: usize = 64 * 1024;

/// One parsed journal entry.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// The event.
    pub event: Event,
    /// Its `__CURSOR`.
    pub cursor: Option<String>,
    /// It came from the kernel.
    pub kernel: bool,
}

fn text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        // Binary or invalid UTF-8 values come as arrays of byte values.
        Value::Array(a) => {
            let bytes: Vec<u8> = a
                .iter()
                .filter_map(|x| x.as_u64().and_then(|n| u8::try_from(n).ok()))
                .collect();
            Some(String::from_utf8_lossy(&bytes).into_owned())
        }
        Value::Number(n) => Some(n.to_string()),
        // A field seen several times in one entry comes as an array of
        // strings; keep the first.
        _ => None,
    }
}

fn field(obj: &serde_json::Map<String, Value>, k: &str) -> Option<String> {
    let v = obj.get(k)?;
    if let Value::Array(a) = v
        && a.first().is_some_and(Value::is_string)
    {
        return a.first().and_then(text);
    }
    text(v)
}

/// The severity a log line names itself: an upper-case level word at the
/// start, after an optional time or date-time and an optional `[`: `13:16:38
/// INFO [x] ...`, `2026-01-02 03:04:05.678 WARNING (MainThread) ...`,
/// `ERROR: ...`. Container stdout is logged by the runtime at error level
/// whatever it says, so the word is the better guide (FT-874). Only exact
/// upper-case words count, so ordinary prose never matches.
///
/// Colour codes are skipped first: HA Core and the Supervisor log in
/// colour (`ESC[32m2026-... INFO ...`), and the scrubber only removes the
/// codes later, so without this their INFO and WARNING lines stayed at
/// the stream's error level.
pub fn level_word(msg: &str) -> Option<Severity> {
    let plain = strip_ansi(msg);
    let mut toks = plain.split_whitespace().peekable();
    // Tokens may sit in brackets (Jellyfin: `[2026-01-02 03:04:05.678
    // +00:00] [INF] ...`), and a time zone offset may follow the time.
    let bare = |t: &str| t.trim_start_matches('[').trim_end_matches(']').to_string();
    let is_clock = |t: &str| {
        let t = bare(t);
        t.len() >= 5
            && t.starts_with(|c: char| c.is_ascii_digit())
            && t.chars()
                .all(|c| c.is_ascii_digit() || matches!(c, ':' | '.' | ',' | '-' | 'T' | 'Z'))
            && (t.contains(':') || t.matches('-').count() == 2)
    };
    let is_offset = |t: &str| {
        let t = bare(t);
        t.len() == 6
            && t.starts_with(['+', '-'])
            && t.as_bytes()[3] == b':'
            && t.chars()
                .enumerate()
                .all(|(i, c)| i == 0 || i == 3 || c.is_ascii_digit())
    };
    // Up to a date and a time.
    for _ in 0..2 {
        if toks.peek().is_some_and(|t| is_clock(t)) {
            toks.next();
        }
    }
    if toks.peek().is_some_and(|t| is_offset(t)) {
        toks.next();
    }
    let raw = toks.next()?;
    // Servarr file-style lines: `2026-01-02 03:04:05.6|Warn|Component|msg`.
    if let Some((first, rest)) = raw.split_once('|')
        && is_clock(first)
        && let Some(level) = rest.split('|').next()
    {
        return servarr_level(level);
    }
    let bracketed = raw.starts_with('[') && raw.trim_end_matches(':').ends_with(']');
    let t = raw.trim_start_matches('[').trim_end_matches([']', ':']);
    // Servarr (Sonarr, Radarr, Prowlarr) console lines: `[Warn] HttpClient: ...`.
    // Title case, in brackets only, so prose never matches.
    if bracketed && let Some(s) = servarr_level(t) {
        return Some(s);
    }
    // qBittorrent: `(W) 2026-01-02T03:04:05 - ...` (N normal, I info, W warning,
    // C critical). The level comes first, in parentheses.
    if let Some(c) = t.strip_prefix('(').and_then(|x| x.strip_suffix(')')) {
        match c {
            "I" | "N" => return Some(Severity::Info),
            "W" => return Some(Severity::Warning),
            "C" => return Some(Severity::Critical),
            _ => {}
        }
    }
    Some(match t {
        "TRACE" | "DEBUG" | "VRB" | "DBG" => Severity::Debug,
        "INFO" | "INF" => Severity::Info,
        "NOTICE" => Severity::Notice,
        "WARNING" | "WARN" | "WRN" => Severity::Warning,
        "ERROR" | "ERR" => Severity::Error,
        "CRITICAL" | "FATAL" | "FTL" => Severity::Critical,
        _ => return None,
    })
}

/// A Servarr level name (`Trace`, `Debug`, `Info`, `Warn`, `Error`, `Fatal`).
fn servarr_level(t: &str) -> Option<Severity> {
    Some(match t {
        "Trace" | "Debug" => Severity::Debug,
        "Info" => Severity::Info,
        "Warn" => Severity::Warning,
        "Error" => Severity::Error,
        "Fatal" => Severity::Critical,
        _ => return None,
    })
}

/// `s` without terminal escape sequences (CSI such as `ESC[1;32m`, and
/// two-byte escapes). Borrowed when there are none.
pub fn strip_ansi(s: &str) -> std::borrow::Cow<'_, str> {
    if !s.contains('\u{1b}') {
        return std::borrow::Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        // CSI: parameters and intermediates, then one final byte. Any
        // other escape is two bytes (or a lone ESC at the end): dropped.
        if it.next() == Some('[') {
            for c in it.by_ref() {
                if ('@'..='~').contains(&c) {
                    break;
                }
            }
        }
    }
    std::borrow::Cow::Owned(out)
}

/// The path a `*.mount` unit name stands for: `mnt-media.mount` is
/// `/mnt/media`, `-.mount` is `/`, and `\x2d` is a literal dash (systemd's
/// own escaping). None for any other unit, or an escape it cannot read.
pub fn mount_path(unit: &str) -> Option<String> {
    let name = unit.strip_suffix(".mount")?;
    if name.is_empty() {
        return None;
    }
    if name == "-" {
        return Some("/".to_string());
    }
    let mut out = String::from("/");
    let mut it = name.chars();
    while let Some(c) = it.next() {
        match c {
            '-' => out.push('/'),
            '\\' => {
                if it.next() != Some('x') {
                    return None;
                }
                let hex: String = it.by_ref().take(2).collect();
                let b = u8::from_str_radix(&hex, 16).ok().filter(u8::is_ascii)?;
                out.push(char::from(b));
            }
            c => out.push(c),
        }
    }
    Some(out)
}

/// The unit a systemd entry is about, only when systemd itself wrote it
/// (FT-1369). `UNIT=` and `USER_UNIT=` are ordinary sender-set fields, so
/// the `SYSLOG_IDENTIFIER` ("systemd") is no proof: any program can claim
/// it. What a sender cannot set are journald's own `_`-fields, from the
/// kernel's credentials of the sending process. Real entries (seen with
/// `journalctl -o json` on a server and a media box):
/// - the system manager: `_PID=1`, `_SYSTEMD_UNIT=init.scope`, with `UNIT=`;
/// - a user manager: `_COMM=systemd`, `_SYSTEMD_UNIT=user@<uid>.service`,
///   `_SYSTEMD_USER_UNIT=init.scope`, `_UID=<uid>`, with `USER_UNIT=`.
///
/// The second part is the scope: `system`, or `user:<uid>` (FT-1369).
///
/// Anything else (a forged `UNIT=`) gives None, and the line stays an
/// ordinary journal line of its real unit.
pub fn trusted_unit(obj: &serde_json::Map<String, Value>) -> Option<(String, String)> {
    let unit_of = field(obj, "_SYSTEMD_UNIT");
    if field(obj, "_PID").as_deref() == Some("1") && unit_of.as_deref() == Some("init.scope") {
        return field(obj, "UNIT").map(|u| (u, "system".to_string()));
    }
    let uid = unit_of
        .as_deref()
        .and_then(|u| u.strip_prefix("user@"))
        .and_then(|u| u.strip_suffix(".service"))
        .filter(|u| !u.is_empty() && u.bytes().all(|b| b.is_ascii_digit()));
    if let Some(uid) = uid
        && field(obj, "_COMM").as_deref() == Some("systemd")
        && field(obj, "_SYSTEMD_USER_UNIT").as_deref() == Some("init.scope")
        && field(obj, "_UID").as_deref() == Some(uid)
    {
        return field(obj, "USER_UNIT").map(|u| (u, format!("user:{uid}")));
    }
    None
}

/// A container's name, only when the Docker daemon wrote the entry through
/// its journald log driver (FT-1369): `_COMM=dockerd` and
/// `_SYSTEMD_UNIT=docker.service`, which a sender cannot set. A
/// `CONTAINER_NAME=` from any other program is ignored.
pub fn trusted_container(obj: &serde_json::Map<String, Value>) -> Option<String> {
    if field(obj, "_COMM").as_deref() == Some("dockerd")
        && field(obj, "_SYSTEMD_UNIT").as_deref() == Some("docker.service")
    {
        return field(obj, "CONTAINER_NAME");
    }
    None
}

/// More words that mean a real failure, beside [`NEVER_DROP`] (lower case).
const FAILURE_WORDS: &[&str] = &[
    "exception",
    "traceback",
    "unable",
    "cannot",
    "can't",
    "could not",
    "couldn't",
    "unreachable",
    "not found",
    "no such",
    "crash",
    "fatal",
    "segfault",
    "segmentation",
    "out of memory",
    "unauthorized",
    "forbidden",
    "permission",
    "reset by peer",
    "broken pipe",
    "no space",
    "read-only",
    "corrupt",
    "lost connection",
    "unavailable",
];

/// Phrases that name a failure without any of the words above (lower case).
const FAILURE_PHRASES: &[&str] = &[
    "address already in use",
    "too many open files",
    "no route to host",
    "name or service not known",
    "temporary failure in name resolution",
    "deadline exceeded",
    "sigkill",
    "sigsegv",
    "sigabrt",
    "sigbus",
    "stack trace",
    "stacktrace",
    "stack backtrace",
    "goroutine ",
    "oomkilled",
    "oom-kill",
    "oom_kill",
];

/// Does `lower` say a program ended with a non-zero number: "exit code 3",
/// "exited with 137", "exit status 1", "status=2/INVALIDARGUMENT"?
fn nonzero_exit(lower: &str) -> bool {
    for key in ["exit code", "exited with", "exit status", "status="] {
        let mut from = 0;
        while let Some(i) = lower[from..].find(key) {
            let rest = &lower[from + i + key.len()..];
            let rest = rest.trim_start_matches([' ', ':', '=']);
            let rest = rest.strip_prefix("code ").unwrap_or(rest);
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            if !digits.is_empty() && digits.parse::<u64>().is_ok_and(|n| n != 0) {
                return true;
            }
            from += i + key.len();
        }
    }
    false
}

/// A Python traceback frame: `File "...", line N`.
pub fn python_frame(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    let t = lower.trim_start();
    let Some(rest) = t.strip_prefix("file \"") else {
        return false;
    };
    rest.split_once("\", line ")
        .is_some_and(|(_, n)| n.starts_with(|c: char| c.is_ascii_digit()))
}

/// The last line of a Python traceback: `package.SomeError: text` or
/// `SomeException: text`, one dotted name with no spaces before the colon.
fn exception_line(lower: &str) -> bool {
    let Some((name, _)) = lower.trim_start().split_once(':') else {
        return false;
    };
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.'))
        && (name.ends_with("error") || name.ends_with("exception"))
}

/// Does the text name a failure? A line from the error stream that does
/// stays an error even when it names no level. Beyond the words in
/// [`NEVER_DROP`] and [`FAILURE_WORDS`]: whole phrases (a port in use, too
/// many open files, no route to host, a deadline exceeded), kill signals,
/// `ECONN...` errors, the start of a stack trace, an out-of-memory kill and
/// a non-zero exit number.
pub fn names_a_failure(msg: &str) -> bool {
    let lower = strip_ansi(msg).to_ascii_lowercase();
    if NEVER_DROP
        .iter()
        .chain(FAILURE_WORDS)
        .chain(FAILURE_PHRASES)
        .any(|w| lower.contains(w))
        || nonzero_exit(&lower)
        || exception_line(&lower)
    {
        return true;
    }
    // Whole tokens, so "room" and "zoom" are not "oom".
    lower
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .any(|t| {
            matches!(t, "oom" | "died" | "terminated")
                || t.starts_with("econn")
                || t.starts_with("enotfound")
        })
}

/// Parse one line of `journalctl -o json`. None when it is not an entry.
pub fn parse_line(device: &str, line: &[u8]) -> Option<Entry> {
    let v: Value = serde_json::from_slice(line).ok()?;
    let obj = v.as_object()?;
    let message = field(obj, "MESSAGE")?;
    let priority = field(obj, "PRIORITY")
        .and_then(|p| p.trim().parse::<u8>().ok())
        .unwrap_or(6);
    let time_ms = field(obj, "__REALTIME_TIMESTAMP")
        .and_then(|t| t.parse::<i64>().ok())
        .map_or_else(now_ms, |us| us / 1000);
    let transport = field(obj, "_TRANSPORT").unwrap_or_default();
    let identifier = field(obj, "SYSLOG_IDENTIFIER");
    let pid = field(obj, "_PID");
    // `UNIT=`, `USER_UNIT=` and `CONTAINER_NAME=` are written by the
    // sender, so any local program can set them (FT-1369). They count only
    // when journald's own `_`-fields (which a sender cannot set) show the
    // real systemd or the real Docker daemon wrote the entry.
    let about = trusted_unit(obj);
    let container = trusted_container(obj);
    let kernel = transport == "kernel";
    // `scope` says whose systemd the unit is: `system`, or `user:<uid>` for a
    // user's own manager, which can run a unit named like a system one.
    let (source, unit, scope) = if kernel {
        (Source::Kmsg, None, None)
    } else if let Some((u, scope)) = about {
        (Source::Systemd, Some(u), Some(scope))
    } else {
        let u = field(obj, "_SYSTEMD_UNIT");
        let scope = u.is_some().then(|| "system".to_string());
        (Source::Journal, u, scope)
    };
    let mut severity = Severity::from_syslog(priority);
    let mut guessed = false;
    // A container's or service's own stdout: the line's own level word
    // wins over the stream's level (not for the kernel or systemd itself).
    let own_stream = !kernel
        && source == Source::Journal
        && (container.is_some() || matches!(transport.as_str(), "stdout" | "stderr" | "journal"));
    if own_stream && let Some(s) = level_word(&message) {
        severity = s;
    } else if container.is_some() && severity == Severity::Error && !names_a_failure(&message) {
        // The Docker journal driver logs every stderr line at error whatever
        // it says (FT-1361). A line that names no level and no failure
        // ("pack_3917 volt=[...]") is not an error. It is still forwarded,
        // as info, and marked so the count of such lines stays visible.
        severity = Severity::Info;
        guessed = true;
    }
    // FT-1432: a Home Assistant app's routine line that Docker logged at
    // error and that did not come through as a named container's line (the
    // guess above already makes those info, and marks them). `_SYSTEMD_UNIT` is journald's own, so only the Docker daemon's
    // entries count.
    if severity >= Severity::Warning
        && source == Source::Journal
        && field(obj, "_SYSTEMD_UNIT").as_deref() == Some("docker.service")
        && identifier
            .as_deref()
            .is_some_and(|i| ha_line_is_info(i, &message))
    {
        severity = Severity::Info;
    }
    let mut e = Event::new(
        device,
        source,
        time_ms,
        severity,
        cut(&message, kora_core::wire::MAX_MESSAGE),
    );
    if let Some(u) = unit.filter(|u| !u.is_empty() && u.len() <= kora_core::wire::MAX_ID) {
        // A mount unit names its path (FT-1160): the playbooks need `mount`.
        if let Some(path) = mount_path(&u) {
            e = e.with_field("mount", cut(&path, 200));
        }
        e = e.with_unit(u);
        if let Some(scope) = scope {
            e = e.with_field("unit_scope", scope);
        }
    }
    if let Some(c) = container.filter(|c| !c.is_empty() && c.len() <= kora_core::wire::MAX_ID) {
        e = e.with_container(c);
    }
    if guessed {
        e = e.with_field("level_guess", "stream_error_no_level");
    }
    if let Some(i) = identifier {
        e = e.with_field("identifier", cut(&i, 128));
    }
    if let Some(p) = pid {
        e = e.with_field("pid", cut(&p, 16));
    }
    if !transport.is_empty() {
        e = e.with_field("transport", cut(&transport, 16));
    }
    Some(Entry {
        event: e,
        cursor: field(obj, "__CURSOR"),
        kernel,
    })
}

/// What the last lines of each container said about their level, so the
/// lines of a traceback take the level of the line that opened it. The
/// Docker log driver logs every stderr line as an error, and Home
/// Assistant prints a `WARNING` followed by a traceback of bare lines: one
/// warning is not a dozen errors. Bounded: at most [`TRACE_CONTAINERS`].
#[derive(Debug, Default)]
pub struct TraceContext {
    /// container -> its previous line, if that line can still open or
    /// continue a traceback.
    last: std::collections::BTreeMap<String, Prev>,
}

#[derive(Debug, Clone, Copy)]
struct Prev {
    /// Level of the line that opened the traceback.
    level: Severity,
    /// A traceback header was seen: its body is coming.
    inside: bool,
    /// The traceback's exception line was seen; a chain line or a new
    /// header may still follow.
    closed: bool,
    /// When the previous line was logged.
    time_ms: i64,
}

const TRACE_CONTAINERS: usize = 64;
/// A traceback header borrows a level only from the line right before it,
/// and each of its lines follows the one before within this gap.
const TRACE_GAP_MS: i64 = 5_000;

impl TraceContext {
    /// Settle the level of a container line that has no level word of its
    /// own, from the line that opened its traceback. Only the line right
    /// before a traceback header opens it: any other line, or a gap of more
    /// than a few seconds, clears the container's entry, so a crash that
    /// follows an old warning keeps its own (error) level.
    pub fn apply(&mut self, e: &mut Event) {
        let Some(c) = e.container.clone() else {
            return;
        };
        if e.source != Source::Journal {
            return;
        }
        if let Some(s) = level_word(&e.message) {
            // Only a warning or an error opens a traceback; an info or
            // debug line before one is unrelated to it.
            if s < Severity::Warning {
                self.last.remove(&c);
                return;
            }
            if self.last.len() >= TRACE_CONTAINERS && !self.last.contains_key(&c) {
                self.last.clear();
            }
            self.last.insert(
                c,
                Prev {
                    level: s,
                    inside: false,
                    closed: false,
                    time_ms: e.time_ms,
                },
            );
            return;
        }
        let Some(mut prev) = self.last.remove(&c) else {
            return;
        };
        let gap = e.time_ms - prev.time_ms;
        if !(0..=TRACE_GAP_MS).contains(&gap) {
            return;
        }
        let msg = e.message.trim_end();
        let blank = msg.trim().is_empty();
        let head = msg.trim() == "Traceback (most recent call last):";
        let chain = msg.starts_with("The above exception was the direct cause")
            || msg.starts_with("During handling of the above exception");
        let frame_or_body = python_frame(msg) || msg.starts_with([' ', '\t']) || chain || blank;
        if !(head || prev.inside || (prev.closed && (blank || chain))) {
            // Not a traceback line, or a body with no header before it: the
            // previous line did not open one.
            return;
        }
        // The exception line closes a traceback: not indented, after a body.
        // It keeps its own level, so a crash is never hidden, and the entry
        // stays "closed" for a blank line, a chain line or a new header.
        let closing = prev.inside && !frame_or_body && !head;
        prev.time_ms = e.time_ms;
        if closing {
            prev.inside = false;
            prev.closed = true;
        } else if blank && prev.closed {
            // A blank line after the exception: still the same chain.
        } else {
            prev.inside = true;
            prev.closed = false;
        }
        self.last.insert(c, prev);
        if prev.level >= Severity::Error {
            // The traceback of a real error is the error's own detail.
            if e.severity < Severity::Error {
                e.severity = Severity::Error;
                e.fields.remove("level_guess");
            }
        } else if !closing && e.severity > prev.level {
            e.severity = prev.level;
            e.fields
                .insert("level_guess".into(), "traceback_context".into());
        }
    }
}

/// The journalctl argv: follow, JSON, the files in `directory` when one
/// is given (else the system journal), and resume after `cursor` or start
/// now.
pub fn argv(journalctl: &str, directory: Option<&Path>, cursor: Option<&str>) -> Vec<String> {
    let mut a = vec![
        journalctl.to_string(),
        "--follow".into(),
        "--output=json".into(),
        "--no-pager".into(),
        "--quiet".into(),
    ];
    if let Some(d) = directory {
        a.push(format!("--directory={}", d.display()));
    }
    match cursor {
        Some(c) => a.push(format!("--after-cursor={c}")),
        None => a.push("--since=now".into()),
    }
    a
}

/// The journal collector.
pub struct Journal {
    journalctl: String,
    directory: Option<PathBuf>,
    cursor: Option<String>,
    /// True while the kernel log collector reads /dev/kmsg itself.
    kmsg_live: Arc<AtomicBool>,
    /// Routine lines dropped before the pipeline (FT-838).
    quiet: Quiet,
    /// Chatty lines counted into one summary per window (FT-874).
    rollup: Rollup,
    /// Levels of the lines that opened each container's traceback.
    trace: TraceContext,
}

impl Journal {
    /// A collector resuming after `cursor`, reading the journal files in
    /// `directory` when one is given.
    pub fn new(
        journalctl: String,
        directory: Option<PathBuf>,
        cursor: Option<String>,
        kmsg_live: Arc<AtomicBool>,
    ) -> Journal {
        Journal {
            journalctl,
            directory,
            cursor,
            kmsg_live,
            quiet: Quiet::default(),
            rollup: Rollup::default(),
            trace: TraceContext::default(),
        }
    }

    /// Drop the routine lines `quiet` names.
    pub fn with_quiet(mut self, quiet: Quiet) -> Journal {
        self.quiet = quiet;
        self
    }

    /// Count the chatty lines `rollup` names into one summary per window.
    pub fn with_rollup(mut self, rollup: Rollup) -> Journal {
        self.rollup = rollup;
        self
    }
}

/// Emit the roll-up's summaries when the window is over (or `force`).
fn flush_rollup(rollup: &mut Rollup, sink: &mut Sink, force: bool) {
    if !rollup.active() {
        return;
    }
    for e in rollup.flush(sink.device(), now_ms(), force) {
        sink.emit(e);
    }
}

impl Collector for Journal {
    fn name(&self) -> &'static str {
        "journal"
    }

    fn run(&mut self, sink: &mut Sink) -> Result<(), String> {
        let a = argv(
            &self.journalctl,
            self.directory.as_deref(),
            self.cursor.as_deref(),
        );
        let mut child = crate::util::no_systemd_env(&mut Command::new(&a[0]))
            .args(&a[1..])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("journalctl: cannot start: {}", e.kind()))?;
        let out = child.stdout.take().ok_or("journalctl: no output pipe")?;
        // Kills journalctl on stop (which ends the read below) and when
        // this function returns.
        let stopper = ChildGuard::new(child, sink.stop_flag());
        let mut reader = BufReader::with_capacity(64 * 1024, out);
        let mut line = Vec::with_capacity(4096);
        sink.set_ok();
        loop {
            line.clear();
            let n = read_capped(&mut reader, &mut line, MAX_LINE)
                .map_err(|e| format!("journalctl: read: {}", e.kind()))?;
            if n == 0 {
                break;
            }
            // A summary is due once its window is over; journalctl blocks
            // between lines, so on a quiet box it may come with the next.
            flush_rollup(&mut self.rollup, sink, false);
            let Some(mut entry) = parse_line(sink.device(), &line) else {
                continue;
            };
            self.trace.apply(&mut entry.event);
            if let Some(c) = &entry.cursor {
                self.cursor = Some(c.clone());
            }
            if entry.kernel && self.kmsg_live.load(Ordering::Relaxed) {
                continue;
            }
            if self.quiet.drops(&entry.event) {
                continue;
            }
            if self.rollup.add(&entry.event, now_ms()) {
                continue;
            }
            sink.emit_raw(entry.event, entry.cursor.map(Cursor::Journal));
        }
        drop(stopper);
        flush_rollup(&mut self.rollup, sink, true);
        if sink.stopped() {
            Ok(())
        } else {
            Err("journalctl exited".into())
        }
    }
}

/// Read one line, keeping at most `max` bytes of it (the rest is skipped).
pub fn read_capped(r: &mut impl BufRead, out: &mut Vec<u8>, max: usize) -> std::io::Result<usize> {
    let mut total = 0usize;
    loop {
        let (done, used) = {
            let buf = match r.fill_buf() {
                Ok(b) => b,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            if buf.is_empty() {
                return Ok(total);
            }
            match buf.iter().position(|b| *b == b'\n') {
                Some(i) => {
                    let room = max.saturating_sub(out.len());
                    out.extend_from_slice(&buf[..i.min(room)]);
                    (true, i + 1)
                }
                None => {
                    let room = max.saturating_sub(out.len());
                    out.extend_from_slice(&buf[..buf.len().min(room)]);
                    (false, buf.len())
                }
            }
        };
        r.consume(used);
        total += used;
        if done {
            return Ok(total);
        }
    }
}

/// Owns a child process: kills it when the Tentacle stops, and when
/// dropped.
pub struct ChildGuard {
    child: Arc<Mutex<Child>>,
    done: Arc<AtomicBool>,
}

impl ChildGuard {
    /// Watch `child`; kill it once `stop` is set.
    pub fn new(child: Child, stop: Arc<AtomicBool>) -> ChildGuard {
        let child = Arc::new(Mutex::new(child));
        let done = Arc::new(AtomicBool::new(false));
        let (c, d) = (Arc::clone(&child), Arc::clone(&done));
        std::thread::spawn(move || {
            while !d.load(Ordering::Relaxed) {
                if stop.load(Ordering::Relaxed) {
                    if let Ok(mut ch) = c.lock() {
                        let _ = ch.kill();
                    }
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        });
        ChildGuard { child, done }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Relaxed);
        if let Ok(mut ch) = self.child.lock() {
            let _ = ch.kill();
            let _ = ch.wait();
        }
    }
}

#[cfg(test)]
mod mount_tests {
    use super::*;

    #[test]
    fn mount_units_name_their_path() {
        assert_eq!(mount_path("mnt-media.mount").as_deref(), Some("/mnt/media"));
        assert_eq!(mount_path("-.mount").as_deref(), Some("/"));
        assert_eq!(
            mount_path("mnt-my\\x2ddisk.mount").as_deref(),
            Some("/mnt/my-disk")
        );
        assert_eq!(mount_path("nginx.service"), None);
        assert_eq!(mount_path(".mount"), None);
        assert_eq!(mount_path("a\\y41.mount"), None);
        assert_eq!(mount_path("a\\xzz.mount"), None);
    }

    #[test]
    fn a_mount_failure_from_systemd_carries_the_mount() {
        let line = serde_json::json!({
            "MESSAGE": "Failed to mount /mnt/media.", "PRIORITY": "3",
            "SYSLOG_IDENTIFIER": "systemd", "_PID": "1", "UNIT": "mnt-media.mount",
            "_SYSTEMD_UNIT": "init.scope",
        });
        let e = parse_line("DV-0", line.to_string().as_bytes())
            .unwrap()
            .event;
        assert_eq!(e.unit.as_deref(), Some("mnt-media.mount"));
        assert_eq!(
            e.fields.get("mount").map(String::as_str),
            Some("/mnt/media")
        );
        // not a mount unit: no mount field
        let other = serde_json::json!({
            "MESSAGE": "boom", "SYSLOG_IDENTIFIER": "systemd", "_PID": "1", "UNIT": "ssh.service",
            "_SYSTEMD_UNIT": "init.scope",
        });
        let e = parse_line("DV-0", other.to_string().as_bytes())
            .unwrap()
            .event;
        assert!(!e.fields.contains_key("mount"));
    }
}

#[cfg(test)]
mod level_tests {
    use super::*;

    fn entry(transport: &str, prio: &str, container: bool, msg: &str) -> Entry {
        let mut v = serde_json::json!({
            "PRIORITY": prio, "_TRANSPORT": transport,
            "SYSLOG_IDENTIFIER": "addon_example", "MESSAGE": msg,
        });
        if container {
            // As the Docker daemon's journald log driver writes it.
            v["CONTAINER_NAME"] = "addon_example".into();
            v["_COMM"] = "dockerd".into();
            v["_SYSTEMD_UNIT"] = "docker.service".into();
        }
        parse_line("DV-0", v.to_string().as_bytes()).unwrap()
    }

    #[test]
    fn level_words_are_read_after_a_time() {
        for (m, want) in [
            (
                "13:16:38 INFO [sampling] connected bms pack_1!",
                Severity::Info,
            ),
            (
                "2026-01-02 03:04:05.678 WARNING (MainThread) [x] slow",
                Severity::Warning,
            ),
            ("2026-01-02T03:04:05Z ERROR boom", Severity::Error),
            ("DEBUG: detail", Severity::Debug),
            ("[CRITICAL] down", Severity::Critical),
            ("INFO", Severity::Info),
            // Jellyfin (Serilog) short levels, bracketed time and offset.
            (
                "[2026-01-02 03:04:05.678 -07:00] [INF] [12] App: started",
                Severity::Info,
            ),
            (
                "[2026-01-02 03:04:05.678 +00:00] [WRN] [3] App: slow",
                Severity::Warning,
            ),
            (
                "[2026-01-02 03:04:05.678 -07:00] [ERR] [3] App: boom",
                Severity::Error,
            ),
            ("[03:04:05] [DBG] x", Severity::Debug),
            ("[FTL] gone", Severity::Critical),
        ] {
            assert_eq!(level_word(m), Some(want), "{m}");
        }
        for m in [
            "Information received",
            "info lower case",
            "No matching connection for device",
            "the ERROR was",
            "",
            "13:16:38",
        ] {
            assert_eq!(level_word(m), None, "{m}");
        }
    }

    #[test]
    fn colour_codes_do_not_hide_the_level_word() {
        for (m, want) in [
            (
                "\u{1b}[32m2026-01-02 03:04:05.678-00:00 INFO (MainThread) [supervisor.api] /host/info access\u{1b}[0m",
                Severity::Info,
            ),
            (
                "\u{1b}[33m2026-01-02 03:04:05.678-00:00 WARNING (MainThread) [x] slow\u{1b}[0m",
                Severity::Warning,
            ),
            (
                "\u{1b}[1;31m2026-01-02 03:04:05.678 ERROR (MainThread) [x] failed\u{1b}[0m",
                Severity::Error,
            ),
            ("\u{1b}[0m\u{1b}[36mDEBUG\u{1b}[0m detail", Severity::Debug),
        ] {
            assert_eq!(level_word(m), Some(want), "{m:?}");
        }
        assert_eq!(
            level_word("\u{1b}[31mTraceback (most recent call last):"),
            None
        );
        assert_eq!(strip_ansi("plain"), "plain");
        assert_eq!(strip_ansi("\u{1b}[1;32mok\u{1b}[0m\u{1b}"), "ok");
    }

    #[test]
    fn a_coloured_container_line_sent_as_bytes_takes_its_level() {
        // journalctl -o json sends a message with control characters as
        // an array of byte values.
        let msg = "\u{1b}[32m2026-01-02 03:04:05.678-00:00 INFO (MainThread) [x] fine\u{1b}[0m";
        let bytes: Vec<u8> = msg.bytes().collect();
        let v = serde_json::json!({
            "PRIORITY": "3", "_TRANSPORT": "journal",
            "SYSLOG_IDENTIFIER": "hassio_supervisor",
            "CONTAINER_NAME": "hassio_supervisor", "MESSAGE": bytes,
            "_COMM": "dockerd", "_SYSTEMD_UNIT": "docker.service",
        });
        let e = parse_line("DV-0", v.to_string().as_bytes()).unwrap();
        assert_eq!(e.event.severity, Severity::Info);
    }

    #[test]
    fn container_stdout_takes_the_line_level_not_the_stream_level() {
        let e = entry(
            "journal",
            "3",
            true,
            "13:16:38 INFO [sampling] connected bms pack_1!",
        );
        assert_eq!(e.event.severity, Severity::Info);
        let e = entry("stdout", "3", true, "13:16:38 WARNING [x] retrying");
        assert_eq!(e.event.severity, Severity::Warning);
        // A real error stays an error, and one the stream under-reported goes up.
        assert_eq!(
            entry("journal", "3", true, "13:16:38 ERROR [x] failed")
                .event
                .severity,
            Severity::Error
        );
        assert_eq!(
            entry("stdout", "6", true, "13:16:38 ERROR [x] failed")
                .event
                .severity,
            Severity::Error
        );
        // No level word and no failure in the text: not an error (FT-1361),
        // and the event says its level was a guess, so it stays countable.
        let e = entry("journal", "3", true, "No matching connection for device");
        assert_eq!(e.event.severity, Severity::Info);
        assert_eq!(
            e.event.fields.get("level_guess").map(String::as_str),
            Some("stream_error_no_level")
        );
    }

    #[test]
    fn kernel_and_syslog_lines_keep_their_priority() {
        assert_eq!(
            entry("kernel", "3", false, "INFO fake").event.severity,
            Severity::Error
        );
        assert_eq!(
            entry("syslog", "3", false, "INFO fake").event.severity,
            Severity::Error
        );
    }

    #[test]
    fn app_level_forms_set_the_forwarded_severity() {
        for (m, want) in [
            ("[Error] Cardigann: indexer failed", Severity::Error),
            ("[Warn] HttpClient: HTTP Error", Severity::Warning),
            ("[Fatal] Bootstrap: dead", Severity::Critical),
            ("[Info] Bootstrap: started", Severity::Info),
            ("[Debug] x", Severity::Debug),
            ("2026-01-02 03:04:05.6|Warn|Comp|msg", Severity::Warning),
            ("(W) 2026-01-02T03:04:05 - banned", Severity::Warning),
            ("(C) 2026-01-02T03:04:05 - io", Severity::Critical),
            ("(N) 2026-01-02T03:04:05 - started", Severity::Info),
            (
                "2026-01-02T03:04:05Z WARN [dns] retrying",
                Severity::Warning,
            ),
            ("2026-01-02T03:04:05Z ERROR [vpn] down", Severity::Error),
        ] {
            // The docker journald driver: priority 6 for every line.
            assert_eq!(entry("journal", "6", true, m).event.severity, want, "{m}");
        }
        assert_eq!(
            entry("journal", "6", true, "Warn me later").event.severity,
            Severity::Info
        );
    }

    #[test]
    fn a_plain_unit_stdout_line_takes_its_bracketed_level_like_any_level_word() {
        // Chosen behaviour: any service's own stdout (not only a container's)
        // takes the level it names, as upper-case words already do. The
        // stream level stands when no level is named, and kernel and syslog
        // lines never take it.
        assert_eq!(
            entry("stdout", "6", false, "[Warn] cache is cold")
                .event
                .severity,
            Severity::Warning
        );
        assert_eq!(
            entry("stdout", "3", false, "[Info] cache warmed")
                .event
                .severity,
            Severity::Info
        );
        assert_eq!(
            entry("stdout", "3", false, "cache is cold").event.severity,
            Severity::Error
        );
        assert_eq!(
            entry("syslog", "6", false, "[Warn] cache is cold")
                .event
                .severity,
            Severity::Info
        );
    }
}
