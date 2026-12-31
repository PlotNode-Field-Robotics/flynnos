//! The operational store (spec section 1.1, C-2): JSON-lines day files.
//!
//! One flat JSON object per line, short keys, append-only, one file per UTC
//! day (`YYYY-MM-DD.jsonl`). Operational data, off the chain.

use crate::model::{Door, GateVerdict, RClass, Seq};
use flynnos_items::store::Clock;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub const MS_PER_DAY: i64 = 86_400_000;

/// The folder under the store's own where [`OpStore::archive`] puts expired day
/// files. It is never replayed and nothing here deletes from it (FT-1913).
pub const ARCHIVE_DIR: &str = "archive";

// ---------------------------------------------------------------- days

/// UTC day number (days since 1970-01-01) of a millisecond timestamp.
pub fn day_of(ms: i64) -> i64 {
    ms.div_euclid(MS_PER_DAY)
}

/// (year, month, day) of a day number (proleptic Gregorian).
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Day number of a civil date.
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if m > 2 { m - 3 } else { m + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `2026-12-08.jsonl`
pub fn file_name(day: i64) -> String {
    let (y, m, d) = civil_from_days(day);
    format!("{y:04}-{m:02}-{d:02}.jsonl")
}

/// The inverse of [`file_name`]; `None` for any other file name.
pub fn parse_file_name(name: &str) -> Option<i64> {
    let stem = name.strip_suffix(".jsonl")?;
    let b = stem.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let num = |s: &str| -> Option<i64> {
        if s.bytes().all(|c| c.is_ascii_digit()) {
            s.parse().ok()
        } else {
            None
        }
    };
    let y = num(&stem[0..4])?;
    let m = num(&stem[5..7])? as u32;
    let d = num(&stem[8..10])? as u32;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let day = days_from_civil(y, m, d);
    (file_name(day) == name).then_some(day)
}

// ---------------------------------------------------------------- trait

pub trait OpStore: Send {
    /// Append one line (no trailing newline in `line`).
    fn append(&mut self, line: &str) -> io::Result<()>;
    /// Every stored line, oldest day first, in append order.
    fn replay(&self, f: &mut dyn FnMut(&str)) -> io::Result<()>;
    /// Delete day files older than `keep_days` days before `now_ms`'s day.
    /// Returns how many were removed.
    fn prune(&mut self, now_ms: i64, keep_days: u32) -> io::Result<usize>;
    /// Like [`OpStore::prune`], but keeps the files: each moves, unchanged, to
    /// the archive, which is never replayed. Returns how many were moved.
    fn archive(&mut self, now_ms: i64, keep_days: u32) -> io::Result<usize>;
    /// (files, bytes) in the archive; (0, 0) when there is none or it cannot
    /// be read.
    fn archive_totals(&self) -> (u64, u64);
    /// Where the log stands now (FT-1913): today's UTC day number and how
    /// many lines that day's file holds, so the last line written is line
    /// `n` of it (0: nothing yet today). A restart does not reset it.
    fn position(&mut self) -> io::Result<(i64, u64)>;
    /// Make everything appended so far durable (day roll, shutdown).
    fn sync(&mut self) -> io::Result<()> {
        Ok(())
    }
}

// ---------------------------------------------------------------- FileStore

pub struct FileStore {
    dir: PathBuf,
    clock: Arc<dyn Clock>,
    cur: Option<(i64, File)>,
    /// The lines in `cur`'s file.
    lines: u64,
}

impl FileStore {
    /// Opens (creating if needed) `dir`.
    pub fn open(dir: impl Into<PathBuf>, clock: Arc<dyn Clock>) -> io::Result<FileStore> {
        let dir = dir.into();
        fs::create_dir_all(&dir)?;
        Ok(FileStore {
            dir,
            clock,
            cur: None,
            lines: 0,
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn day_files(&self) -> io::Result<Vec<(i64, PathBuf)>> {
        let mut v = Vec::new();
        for e in fs::read_dir(&self.dir)? {
            let e = e?;
            let name = e.file_name();
            let Some(name) = name.to_str() else { continue };
            if let Some(day) = parse_file_name(name) {
                v.push((day, e.path()));
            }
        }
        v.sort();
        Ok(v)
    }

    /// The day files older than `keep_days` days before `now_ms`'s day.
    fn expired(&self, now_ms: i64, keep_days: u32) -> io::Result<Vec<(i64, PathBuf)>> {
        let cutoff = day_of(now_ms) - i64::from(keep_days);
        let mut v = self.day_files()?;
        v.retain(|(day, _)| *day < cutoff);
        Ok(v)
    }

    fn open_day(&self, day: i64) -> io::Result<File> {
        let path = self.dir.join(file_name(day));
        let mut f = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(path)?;
        // A torn tail (crash mid-line) must not glue onto the next line.
        let len = f.metadata()?.len();
        if len > 0 {
            f.seek(SeekFrom::Start(len - 1))?;
            let mut last = [0u8; 1];
            f.read_exact(&mut last)?;
            if last[0] != b'\n' {
                f.write_all(b"\n")?;
            }
        }
        Ok(f)
    }

    /// Today's file, opened and counted when it is not the one at hand.
    fn today(&mut self) -> io::Result<i64> {
        let day = day_of(self.clock.now_ms());
        if self.cur.as_ref().map(|(d, _)| *d) != Some(day) {
            if let Some((_, old)) = self.cur.take() {
                old.sync_all()?;
            }
            let mut f = self.open_day(day)?;
            self.lines = count_lines(&mut f)?;
            self.cur = Some((day, f));
        }
        Ok(day)
    }
}

/// How many newlines `f` holds, read in pieces so a big day costs no memory.
fn count_lines(f: &mut File) -> io::Result<u64> {
    f.seek(SeekFrom::Start(0))?;
    let mut buf = [0u8; 8192];
    let mut n = 0;
    loop {
        match f.read(&mut buf) {
            Ok(0) => return Ok(n),
            Ok(len) => n += buf[..len].iter().filter(|b| **b == b'\n').count() as u64,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

impl OpStore for FileStore {
    fn append(&mut self, line: &str) -> io::Result<()> {
        self.today()?;
        let Some((_, f)) = self.cur.as_mut() else {
            return Err(io::Error::other("no open day file"));
        };
        let mut buf = String::with_capacity(line.len() + 1);
        buf.push_str(line);
        buf.push('\n');
        let written = f.write_all(buf.as_bytes()).and_then(|()| f.flush());
        match written {
            Ok(()) => self.lines += 1,
            // part of the line may be there: open, mend and count again
            Err(_) => self.cur = None,
        }
        written
    }

    fn position(&mut self) -> io::Result<(i64, u64)> {
        let day = self.today()?;
        Ok((day, self.lines))
    }

    fn replay(&self, f: &mut dyn FnMut(&str)) -> io::Result<()> {
        for (_, path) in self.day_files()? {
            let mut r = io::BufReader::new(File::open(path)?);
            let mut raw = Vec::new();
            loop {
                raw.clear();
                if r.read_until(b'\n', &mut raw)? == 0 {
                    break;
                }
                while matches!(raw.last(), Some(b'\n' | b'\r')) {
                    raw.pop();
                }
                // Non-UTF-8 junk is skipped like any other unparsable line.
                if let Ok(s) = std::str::from_utf8(&raw)
                    && !s.is_empty()
                {
                    f(s);
                }
            }
        }
        Ok(())
    }

    fn prune(&mut self, now_ms: i64, keep_days: u32) -> io::Result<usize> {
        let mut n = 0;
        for (_, path) in self.expired(now_ms, keep_days)? {
            fs::remove_file(path)?;
            n += 1;
        }
        Ok(n)
    }

    fn archive(&mut self, now_ms: i64, keep_days: u32) -> io::Result<usize> {
        let old = self.expired(now_ms, keep_days)?;
        if old.is_empty() {
            return Ok(0);
        }
        let to = self.dir.join(ARCHIVE_DIR);
        fs::create_dir_all(&to).map_err(|e| at(&to, e))?;
        let mut n = 0;
        // one file that will not move must not hold back the others
        let mut failed = None;
        for (day, path) in old {
            match free_name(&to, day).and_then(|dest| fs::rename(&path, dest)) {
                Ok(()) => n += 1,
                Err(e) => failed = Some(at(&path, e)),
            }
        }
        failed.map_or(Ok(n), Err)
    }

    fn archive_totals(&self) -> (u64, u64) {
        let Ok(entries) = fs::read_dir(self.dir.join(ARCHIVE_DIR)) else {
            return (0, 0);
        };
        entries
            .flatten()
            .filter_map(|e| e.metadata().ok())
            .filter(|m| m.is_file())
            .fold((0, 0), |(n, bytes), m| (n + 1, bytes + m.len()))
    }

    fn sync(&mut self) -> io::Result<()> {
        match self.cur.as_ref() {
            Some((_, f)) => f.sync_all(),
            None => Ok(()),
        }
    }
}

/// A name in `dir` for `day`'s file that nothing has yet: `2026-12-08.jsonl`,
/// else `2026-12-08.1.jsonl` and so on (a clock set back can write a day twice).
/// The archive is never written over.
fn free_name(dir: &Path, day: i64) -> io::Result<PathBuf> {
    let first = file_name(day);
    let stem = first.trim_end_matches(".jsonl");
    let mut path = dir.join(&first);
    let mut n = 0u32;
    while path.try_exists()? {
        n += 1;
        path = dir.join(format!("{stem}.{n}.jsonl"));
    }
    Ok(path)
}

/// `e`, saying which path it was about.
fn at(path: &Path, e: io::Error) -> io::Error {
    io::Error::new(e.kind(), format!("{}: {e}", path.display()))
}

// ---------------------------------------------------------------- MemOpStore

/// In-memory store for tests. Clones share the same lines, so a "restart" is
/// a new [`crate::Sextant`] over a clone of the same `MemOpStore`.
#[derive(Clone)]
pub struct MemOpStore {
    days: Arc<Mutex<BTreeMap<i64, Vec<String>>>>,
    archived: Arc<Mutex<BTreeMap<i64, Vec<String>>>>,
    clock: Arc<dyn Clock>,
    failing: Arc<AtomicBool>,
}

impl MemOpStore {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        MemOpStore {
            days: Arc::default(),
            archived: Arc::default(),
            clock,
            failing: Arc::default(),
        }
    }

    /// Make every later append fail (to test the degraded flag).
    pub fn set_failing(&self, on: bool) {
        self.failing.store(on, Ordering::SeqCst);
    }

    /// Append a line straight into a given day (tests: old data, junk lines).
    pub fn push_raw(&self, day: i64, line: &str) {
        self.lock().entry(day).or_default().push(line.to_string());
    }

    /// All lines, oldest day first.
    pub fn lines(&self) -> Vec<String> {
        self.lock().values().flatten().cloned().collect()
    }

    pub fn days(&self) -> Vec<i64> {
        self.lock().keys().copied().collect()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<i64, Vec<String>>> {
        self.days.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl OpStore for MemOpStore {
    fn append(&mut self, line: &str) -> io::Result<()> {
        if self.failing.load(Ordering::SeqCst) {
            return Err(io::Error::other("injected append failure"));
        }
        let day = day_of(self.clock.now_ms());
        self.lock().entry(day).or_default().push(line.to_string());
        Ok(())
    }

    fn replay(&self, f: &mut dyn FnMut(&str)) -> io::Result<()> {
        for l in self.lines() {
            f(&l);
        }
        Ok(())
    }

    fn prune(&mut self, now_ms: i64, keep_days: u32) -> io::Result<usize> {
        let cutoff = day_of(now_ms) - i64::from(keep_days);
        let mut g = self.lock();
        let old: Vec<i64> = g.keys().copied().filter(|d| *d < cutoff).collect();
        for d in &old {
            g.remove(d);
        }
        Ok(old.len())
    }

    fn archive(&mut self, now_ms: i64, keep_days: u32) -> io::Result<usize> {
        let cutoff = day_of(now_ms) - i64::from(keep_days);
        let mut g = self.lock();
        let kept = g.split_off(&cutoff);
        let old = std::mem::replace(&mut *g, kept);
        let n = old.len();
        let mut a = self.archived.lock().unwrap_or_else(|e| e.into_inner());
        for (day, lines) in old {
            a.entry(day).or_default().extend(lines);
        }
        Ok(n)
    }

    fn position(&mut self) -> io::Result<(i64, u64)> {
        let day = day_of(self.clock.now_ms());
        let n = self.lock().get(&day).map_or(0, |v| v.len() as u64);
        Ok((day, n))
    }

    fn archive_totals(&self) -> (u64, u64) {
        let a = self.archived.lock().unwrap_or_else(|e| e.into_inner());
        let bytes = a.values().flatten().map(|l| l.len() as u64 + 1).sum();
        (a.len() as u64, bytes)
    }
}

// ---------------------------------------------------------------- lines

/// The `st` field of an `x` line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RStep {
    Delivered,
    Acked,
    Superseded,
}

impl RStep {
    fn code(self) -> &'static str {
        match self {
            RStep::Delivered => "d",
            RStep::Acked => "a",
            RStep::Superseded => "s",
        }
    }

    fn parse(s: &str) -> Option<RStep> {
        match s {
            "d" => Some(RStep::Delivered),
            "a" => Some(RStep::Acked),
            "s" => Some(RStep::Superseded),
            _ => None,
        }
    }
}

/// Written on first delivery so a restart can rebuild the retraction.
/// (Spec lists `c i sv nv q`; `sm ch wa is by` are added so replay is exact.)
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RDetail {
    pub class: RClass,
    pub item: u64,
    pub seen_v: u32,
    pub now_v: u32,
    pub seq: Seq,
    pub seen_m: Seq,
    pub changed: Vec<String>,
    pub was: String,
    pub is: String,
    pub by: String,
}

/// The fields of an `n` line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapRec {
    pub s: String,
    pub a: String,
    pub d: Door,
    pub c: String,
    pub created: i64,
    pub last_call: i64,
    pub last_brief: Option<i64>,
    pub cursor: Option<Seq>,
    pub focus: Option<String>,
    pub focus_ms: Option<i64>,
    pub wake: Option<String>,
    pub key_fp: Option<String>,
    pub briefs: u32,
    pub calls: u32,
    pub writes: u32,
}

/// One persisted line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    /// `s`: session minted.
    Mint {
        s: String,
        a: String,
        d: Door,
        c: String,
        t: i64,
        /// The SSH key fingerprint the session signed in with (Stage 6);
        /// absent in older lines.
        kf: Option<String>,
        /// Minted by the briefing inside a gate refusal (`"o":"g"`, FT-193);
        /// absent in older lines, which then count as the agent's own brief.
        gate: bool,
    },
    /// `b`: brief delivered.
    Brief {
        s: String,
        /// `None`: the ledger was empty (no seq to point at; seq 0 is real).
        m: Option<Seq>,
        t: i64,
        f: Option<String>,
        w: Option<String>,
        /// Delivered by a gate refusal's briefing (`"o":"g"`, FT-193).
        gate: bool,
    },
    /// `r`: item shown.
    Shown { s: String, i: u64, v: u32, m: Seq },
    /// `m`: the model the session says it is (RL-77), its own line so that
    /// older lines and older readers are unaffected (they skip it).
    Model { s: String, md: String },
    /// `w`: what the session is bound to and was served. An absent field
    /// leaves what is on record; older readers skip the line.
    Bind {
        s: String,
        /// The work order's number.
        w: Option<u64>,
        /// The session that issued the order.
        p: Option<String>,
        /// The harness's own session id.
        cl: Option<String>,
        /// The rules version served.
        rv: Option<String>,
        /// The hash of the brief served.
        bh: Option<String>,
    },
    /// `d`: the session's card is on a receipt; older readers skip the line.
    Card { s: String },
    /// `x`: retraction state change.
    Retract {
        s: String,
        r: String,
        st: RStep,
        t: i64,
        detail: Option<Box<RDetail>>,
    },
    /// `c`: call touch.
    Touch { s: String, t: i64, w: bool },
    /// `n`: whole-session snapshot (extension, idempotent). Written only to
    /// carry a long-lived session across the retention prune; replay sets
    /// the session to exactly these values.
    Snap(Box<SnapRec>),
    /// `f`: instrumentation failure.
    Fail {
        a: String,
        o: String,
        y: String,
        t: i64,
    },
    /// `g`: the gate decided on a write (FT-193, format `z` 1): `y` is `r`
    /// (refused) or `w` (warned).
    Gate {
        a: String,
        o: String,
        y: GateVerdict,
        t: i64,
    },
    /// `h`: gate recording began at `t` (FT-193, format `z` 1). Written once
    /// when a store first opens without one, and re-stated in today's file
    /// when retention is about to prune the day it sits in, so "gate counts
    /// are complete since `t`" survives.
    GateOn { t: i64 },
}

impl Line {
    /// When the line says it happened (a session snapshot and a read-log
    /// row carry no event time).
    pub fn at(&self) -> Option<i64> {
        match self {
            Line::Mint { t, .. }
            | Line::Brief { t, .. }
            | Line::Retract { t, .. }
            | Line::Touch { t, .. }
            | Line::Fail { t, .. }
            | Line::Gate { t, .. }
            | Line::GateOn { t } => Some(*t),
            Line::Shown { .. }
            | Line::Snap(_)
            | Line::Model { .. }
            | Line::Bind { .. }
            | Line::Card { .. } => None,
        }
    }
}

fn put(m: &mut Map<String, Value>, k: &str, v: impl Into<Value>) {
    m.insert(k.to_string(), v.into());
}

impl Line {
    /// Flat JSON, short keys, no newline.
    pub fn encode(&self) -> String {
        let mut m = Map::new();
        match self {
            Line::Mint {
                s,
                a,
                d,
                c,
                t,
                kf,
                gate,
            } => {
                put(&mut m, "k", "s");
                put(&mut m, "s", s.as_str());
                put(&mut m, "a", a.as_str());
                put(&mut m, "d", d.as_str());
                put(&mut m, "c", c.as_str());
                put(&mut m, "t", *t);
                if let Some(v) = kf {
                    put(&mut m, "kf", v.as_str());
                }
                if *gate {
                    put(&mut m, "o", "g");
                }
            }
            Line::Brief {
                s,
                m: mk,
                t,
                f,
                w,
                gate,
            } => {
                put(&mut m, "k", "b");
                put(&mut m, "s", s.as_str());
                if let Some(mk) = mk {
                    put(&mut m, "m", *mk);
                }
                put(&mut m, "t", *t);
                if let Some(f) = f {
                    put(&mut m, "f", f.as_str());
                }
                if let Some(w) = w {
                    put(&mut m, "w", w.as_str());
                }
                if *gate {
                    put(&mut m, "o", "g");
                }
            }
            Line::Model { s, md } => {
                put(&mut m, "k", "m");
                put(&mut m, "s", s.as_str());
                put(&mut m, "md", md.as_str());
            }
            Line::Bind {
                s,
                w,
                p,
                cl,
                rv,
                bh,
            } => {
                put(&mut m, "k", "w");
                put(&mut m, "s", s.as_str());
                if let Some(w) = w {
                    put(&mut m, "w", *w);
                }
                for (k, v) in [("p", p), ("cl", cl), ("rv", rv), ("bh", bh)] {
                    if let Some(v) = v {
                        put(&mut m, k, v.as_str());
                    }
                }
            }
            Line::Card { s } => {
                put(&mut m, "k", "d");
                put(&mut m, "s", s.as_str());
            }
            Line::Shown { s, i, v, m: mk } => {
                put(&mut m, "k", "r");
                put(&mut m, "s", s.as_str());
                put(&mut m, "i", *i);
                put(&mut m, "v", *v);
                put(&mut m, "m", *mk);
            }
            Line::Retract {
                s,
                r,
                st,
                t,
                detail,
            } => {
                put(&mut m, "k", "x");
                put(&mut m, "s", s.as_str());
                put(&mut m, "r", r.as_str());
                put(&mut m, "st", st.code());
                put(&mut m, "t", *t);
                if let Some(d) = detail {
                    put(&mut m, "c", d.class.as_str());
                    put(&mut m, "i", d.item);
                    put(&mut m, "sv", d.seen_v);
                    put(&mut m, "nv", d.now_v);
                    put(&mut m, "q", d.seq);
                    put(&mut m, "sm", d.seen_m);
                    put(
                        &mut m,
                        "ch",
                        Value::Array(d.changed.iter().map(|c| Value::from(c.as_str())).collect()),
                    );
                    put(&mut m, "wa", d.was.as_str());
                    put(&mut m, "is", d.is.as_str());
                    put(&mut m, "by", d.by.as_str());
                }
            }
            Line::Touch { s, t, w } => {
                put(&mut m, "k", "c");
                put(&mut m, "s", s.as_str());
                put(&mut m, "t", *t);
                if *w {
                    put(&mut m, "w", 1);
                }
            }
            Line::Snap(x) => {
                put(&mut m, "k", "n");
                put(&mut m, "s", x.s.as_str());
                put(&mut m, "a", x.a.as_str());
                put(&mut m, "d", x.d.as_str());
                put(&mut m, "c", x.c.as_str());
                put(&mut m, "t", x.created);
                put(&mut m, "l", x.last_call);
                if let Some(v) = x.last_brief {
                    put(&mut m, "lb", v);
                }
                if let Some(v) = x.cursor {
                    put(&mut m, "m", v);
                }
                if let Some(v) = &x.focus {
                    put(&mut m, "f", v.as_str());
                }
                if let Some(v) = x.focus_ms {
                    put(&mut m, "ft", v);
                }
                if let Some(v) = &x.wake {
                    put(&mut m, "w", v.as_str());
                }
                if let Some(v) = &x.key_fp {
                    put(&mut m, "kf", v.as_str());
                }
                put(&mut m, "nb", x.briefs);
                put(&mut m, "nc", x.calls);
                put(&mut m, "nw", x.writes);
            }
            Line::Fail { a, o, y, t } => {
                put(&mut m, "k", "f");
                put(&mut m, "a", a.as_str());
                put(&mut m, "o", o.as_str());
                put(&mut m, "y", y.as_str());
                put(&mut m, "t", *t);
            }
            Line::Gate { a, o, y, t } => {
                put(&mut m, "k", "g");
                put(&mut m, "a", a.as_str());
                put(&mut m, "o", o.as_str());
                put(
                    &mut m,
                    "y",
                    match y {
                        GateVerdict::Refused => "r",
                        GateVerdict::Warned => "w",
                    },
                );
                put(&mut m, "t", *t);
                put(&mut m, "z", 1);
            }
            Line::GateOn { t } => {
                put(&mut m, "k", "h");
                put(&mut m, "t", *t);
                put(&mut m, "z", 1);
            }
        }
        Value::Object(m).to_string()
    }

    /// `None` for an unparsable line (torn tail), an unknown `k` (a newer
    /// writer) or a line missing a required field.
    pub fn decode(line: &str) -> Option<Line> {
        let Value::Object(m) = serde_json::from_str::<Value>(line).ok()? else {
            return None;
        };
        let st = |k: &str| m.get(k).and_then(Value::as_str).map(str::to_string);
        let u = |k: &str| m.get(k).and_then(Value::as_u64);
        let t = m.get("t").and_then(Value::as_i64);
        match m.get("k")?.as_str()? {
            "s" => Some(Line::Mint {
                s: st("s")?,
                a: st("a")?,
                d: Door::parse(m.get("d")?.as_str()?).unwrap_or(Door::Local),
                c: st("c").unwrap_or_default(),
                t: t?,
                kf: st("kf"),
                gate: st("o").as_deref() == Some("g"),
            }),
            "b" => Some(Line::Brief {
                s: st("s")?,
                m: u("m"),
                t: t?,
                f: st("f"),
                w: st("w"),
                gate: st("o").as_deref() == Some("g"),
            }),
            "m" => Some(Line::Model {
                s: st("s")?,
                md: st("md")?,
            }),
            "w" => Some(Line::Bind {
                s: st("s")?,
                w: u("w"),
                p: st("p"),
                cl: st("cl"),
                rv: st("rv"),
                bh: st("bh"),
            }),
            "d" => Some(Line::Card { s: st("s")? }),
            "r" => Some(Line::Shown {
                s: st("s")?,
                i: u("i")?,
                v: u32::try_from(u("v")?).ok()?,
                m: u("m")?,
            }),
            "x" => {
                let detail = match u("i") {
                    Some(item) => Some(Box::new(RDetail {
                        class: RClass::parse(m.get("c")?.as_str()?)?,
                        item,
                        seen_v: u32::try_from(u("sv")?).ok()?,
                        now_v: u32::try_from(u("nv")?).ok()?,
                        seq: u("q")?,
                        seen_m: u("sm").unwrap_or(0),
                        changed: m
                            .get("ch")
                            .and_then(Value::as_array)
                            .map(|a| {
                                a.iter()
                                    .filter_map(|v| v.as_str().map(str::to_string))
                                    .collect()
                            })
                            .unwrap_or_default(),
                        was: st("wa").unwrap_or_default(),
                        is: st("is").unwrap_or_default(),
                        by: st("by").unwrap_or_default(),
                    })),
                    None => None,
                };
                Some(Line::Retract {
                    s: st("s")?,
                    r: st("r")?,
                    st: RStep::parse(m.get("st")?.as_str()?)?,
                    t: t?,
                    detail,
                })
            }
            "c" => Some(Line::Touch {
                s: st("s")?,
                t: t?,
                w: u("w") == Some(1),
            }),
            "n" => Some(Line::Snap(Box::new(SnapRec {
                s: st("s")?,
                a: st("a")?,
                d: Door::parse(m.get("d")?.as_str()?).unwrap_or(Door::Local),
                c: st("c").unwrap_or_default(),
                created: t?,
                last_call: m.get("l").and_then(Value::as_i64)?,
                last_brief: m.get("lb").and_then(Value::as_i64),
                cursor: u("m"),
                focus: st("f"),
                focus_ms: m.get("ft").and_then(Value::as_i64),
                wake: st("w"),
                key_fp: st("kf"),
                briefs: u32::try_from(u("nb")?).ok()?,
                calls: u32::try_from(u("nc")?).ok()?,
                writes: u32::try_from(u("nw")?).ok()?,
            }))),
            "f" => Some(Line::Fail {
                a: st("a")?,
                o: st("o")?,
                y: st("y")?,
                t: t?,
            }),
            // a `g` or `h` line of a format this reader does not know is
            // skipped (and so counted in `ReplayStats::skipped`)
            "g" | "h" if m.get("z").is_some_and(|z| z.as_u64() != Some(1)) => None,
            "h" => Some(Line::GateOn { t: t? }),
            "g" => Some(Line::Gate {
                a: st("a")?,
                o: st("o")?,
                y: match m.get("y")?.as_str()? {
                    "r" => GateVerdict::Refused,
                    "w" => GateVerdict::Warned,
                    _ => return None,
                },
                t: t?,
            }),
            _ => None,
        }
    }
}
