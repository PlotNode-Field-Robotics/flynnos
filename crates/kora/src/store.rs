//! Kora's event store: plain files under `<data>/kora/<ns>/`, apart from the
//! DISC ledger so device noise never floods the chain. The repository's
//! other stores are files too (no SQLite in the tree), so this is an
//! append-only JSON-lines store:
//!
//! ```text
//! events/2026-12-15.jsonl    raw events and heartbeats, one file per UTC day; capped per day,
//!                            gzipped once the day is over (.jsonl.gz), pruned
//! batches/2026-12-15.ids     batch ids taken that day (idempotency); pruned
//! incidents.jsonl            incident snapshots, newest line per id wins; compacted daily; kept
//! would_haves.jsonl          every would-have with its evidence; capped, kept 90 days
//! marks.jsonl                scorecard marks; kept
//! score_keys.json            (in `<data>/kora/`) the idempotency keys of applied scoring plans
//! state.json                 planner state, heartbeats, tickets, alert times
//! ```
//!
//! Raw events are kept `retention_days` (30 by default) and each day file
//! stops growing at `raw_mb_per_day` ([`Store::append_raw`] drops past it).
//! Would-haves are kept [`WOULD_HAVE_DAYS`] and the file stops growing at
//! [`MAX_WOULD_HAVES_BYTES`]; incidents and marks are kept for good, and
//! `incidents.jsonl` is rewritten once a day to the newest snapshot per id
//! ([`Store::compact_incidents`]). [`Store::prune`] runs on a schedule and
//! removes whole day files only.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::files;
use crate::model::{IncidentRecord, Mark, StoredWouldHave};

/// Milliseconds in a day.
pub const DAY_MS: i64 = 86_400_000;
/// Days a would-have is kept.
pub const WOULD_HAVE_DAYS: i64 = 90;
/// The largest `would_haves.jsonl` grows; past it a new would-have is kept
/// in memory only (and counted).
pub const MAX_WOULD_HAVES_BYTES: u64 = 256 << 20;

/// What [`Store::append_raw`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Appended {
    /// Written to the day file.
    Written,
    /// Not written: the day file is at its cap. Carries the lines dropped.
    OverCap(usize),
}

/// Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// A civil date to days since 1970-01-01.
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = i64::from(if m > 2 { m - 3 } else { m + 9 });
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The UTC date of an instant, `YYYY-MM-DD`.
pub fn utc_day(ms: i64) -> String {
    let (y, m, d) = civil_from_days(ms.div_euclid(DAY_MS));
    format!("{y:04}-{m:02}-{d:02}")
}

/// `YYYY-MM-DD` to a day number; `None` if it is not one.
pub fn parse_day(s: &str) -> Option<i64> {
    let mut it = s.split('-');
    let y: i64 = it.next()?.parse().ok()?;
    let m: u32 = it.next()?.parse().ok()?;
    let d: u32 = it.next()?.parse().ok()?;
    if it.next().is_some() || s.len() != 10 || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some(days_from_civil(y, m, d))
}

/// One raw line of the day files.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "snake_case")]
pub enum RawLine {
    /// An event as received.
    Event {
        batch: String,
        at_ms: i64,
        e: kora_core::Event,
        /// The watcher that saw it, when the event is about a watched
        /// device rather than the batch's own (FT-821).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        via: Option<String>,
    },
    /// A heartbeat as received.
    Heartbeat {
        batch: String,
        at_ms: i64,
        h: kora_core::Heartbeat,
    },
}

/// One namespace's files.
#[derive(Debug, Clone)]
pub struct Store {
    root: PathBuf,
    /// The most bytes one raw day file may hold.
    raw_cap: u64,
}

/// Damaged copies of a document kept aside.
const KEEP_BAD: usize = 3;

impl Store {
    /// Open (and make) `root`.
    pub fn open(root: &Path) -> Result<Store, String> {
        for d in [
            root.to_path_buf(),
            root.join("events"),
            root.join("batches"),
        ] {
            files::ensure_dir(&d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        Ok(Store {
            root: root.to_path_buf(),
            raw_cap: u64::MAX,
        })
    }

    /// Cap each raw day file at `bytes`.
    pub fn with_raw_cap(mut self, bytes: u64) -> Store {
        self.raw_cap = bytes;
        self
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn err(&self, what: &str, e: std::io::Error) -> String {
        format!("kora store {what}: {e}")
    }

    /// Append raw lines to the day file of `at_ms`. When the lines would
    /// take the day file past its cap they are not written
    /// ([`Appended::OverCap`]); the caller counts the drop.
    pub fn append_raw(&self, at_ms: i64, lines: &[RawLine]) -> Result<Appended, String> {
        if lines.is_empty() {
            return Ok(Appended::Written);
        }
        let path = self
            .root
            .join("events")
            .join(format!("{}.jsonl", utc_day(at_ms)));
        let mut buf = Vec::new();
        for l in lines {
            serde_json::to_writer(&mut buf, l).map_err(|e| e.to_string())?;
            buf.push(b'\n');
        }
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .open(&path)
            .map_err(|e| self.err("events", e))?;
        let size = f.metadata().map_err(|e| self.err("events", e))?.len();
        if size.saturating_add(buf.len() as u64) > self.raw_cap {
            return Ok(Appended::OverCap(lines.len()));
        }
        f.write_all(&buf).map_err(|e| self.err("events", e))?;
        Ok(Appended::Written)
    }

    /// Remember a batch id as taken on the day of `at_ms`.
    pub fn record_batch(&self, at_ms: i64, id: &str) -> Result<(), String> {
        let path = self
            .root
            .join("batches")
            .join(format!("{}.ids", utc_day(at_ms)));
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .open(&path)
            .map_err(|e| self.err("batches", e))?;
        writeln!(f, "{id}").map_err(|e| self.err("batches", e))
    }

    /// The batch ids taken on the last `days` UTC days up to `now_ms`, by
    /// day number.
    pub fn load_batch_ids(&self, now_ms: i64, days: i64) -> BTreeMap<i64, HashSet<String>> {
        let mut out: BTreeMap<i64, HashSet<String>> = BTreeMap::new();
        let today = now_ms.div_euclid(DAY_MS);
        for d in (today - days + 1)..=today {
            let (y, m, dd) = civil_from_days(d);
            let path = self
                .root
                .join("batches")
                .join(format!("{y:04}-{m:02}-{dd:02}.ids"));
            // bytes, not text: one damaged line never hides the rest
            if let Ok(bytes) = std::fs::read(&path) {
                out.entry(d).or_default().extend(
                    bytes
                        .split(|b| *b == b'\n')
                        .filter_map(|l| std::str::from_utf8(l).ok())
                        .filter(|l| !l.is_empty())
                        .map(str::to_string),
                );
            }
        }
        out
    }

    /// The raw lines of one UTC day (tests and the lab): the gzipped day
    /// file once the day is over, then the plain one (a late line can
    /// land in a fresh plain file until the next daily run merges it).
    pub fn raw_day(&self, day: &str) -> Vec<RawLine> {
        let dir = self.root.join("events");
        let mut out = files::read_lines(&dir.join(format!("{day}.jsonl.gz")));
        out.extend(files::read_lines(&dir.join(format!("{day}.jsonl"))));
        out
    }

    /// Gzip every raw day file of a UTC day before the day of `now_ms`
    /// (FT-838: they shrink about 16 times). Today's file is never
    /// touched: it is still being appended to. Returns how many went.
    pub fn gzip_past_days(&self, now_ms: i64) -> Result<usize, String> {
        let today = now_ms.div_euclid(DAY_MS);
        let dir = self.root.join("events");
        let rd = std::fs::read_dir(&dir).map_err(|e| self.err("events", e))?;
        let mut done = 0;
        let mut first_err = None;
        for ent in rd.flatten() {
            let name = ent.file_name().to_string_lossy().to_string();
            let Some(stem) = name.strip_suffix(".jsonl") else {
                continue;
            };
            if !parse_day(stem).is_some_and(|d| d < today) {
                continue;
            }
            match files::gzip_file(&ent.path()) {
                Ok(()) => done += 1,
                Err(e) => {
                    first_err.get_or_insert_with(|| self.err(&format!("gzip {name}"), e));
                }
            }
        }
        match first_err {
            Some(e) => Err(format!("{e} ({done} other files gzipped)")),
            None => Ok(done),
        }
    }

    pub fn append_incident(&self, r: &IncidentRecord) -> Result<(), String> {
        files::append_line(&self.root.join("incidents.jsonl"), r)
            .map_err(|e| self.err("incidents", e))
    }

    /// Append a would-have. Past [`MAX_WOULD_HAVES_BYTES`] it is not
    /// written (`Ok(false)`).
    pub fn append_would_have(&self, w: &StoredWouldHave) -> Result<bool, String> {
        let path = self.root.join("would_haves.jsonl");
        let size = std::fs::metadata(&path).map_or(0, |m| m.len());
        if size >= MAX_WOULD_HAVES_BYTES {
            return Ok(false);
        }
        files::append_line(&path, w).map_err(|e| self.err("would_haves", e))?;
        Ok(true)
    }

    /// Drop would-haves received more than [`WOULD_HAVE_DAYS`] before
    /// `now_ms` (and damaged lines), rewriting the file atomically. Returns
    /// how many went.
    pub fn prune_would_haves(&self, now_ms: i64) -> Result<u64, String> {
        #[derive(Deserialize)]
        struct At {
            received_ms: i64,
        }
        let keep_from = now_ms.saturating_sub(WOULD_HAVE_DAYS.saturating_mul(DAY_MS));
        files::rewrite_lines(&self.root.join("would_haves.jsonl"), |l| {
            serde_json::from_slice::<At>(l).is_ok_and(|a| a.received_ms >= keep_from)
        })
        .map(|(_, dropped)| dropped)
        .map_err(|e| self.err("would_haves", e))
    }

    /// Rewrite `incidents.jsonl` to the newest snapshot of each id, in the
    /// order of those snapshots, atomically. Damaged lines go too. Returns
    /// how many lines went.
    pub fn compact_incidents(&self) -> Result<u64, String> {
        #[derive(Deserialize)]
        struct Id {
            id: String,
        }
        let path = self.root.join("incidents.jsonl");
        // first pass: the line number of each id's newest snapshot
        let mut newest: std::collections::HashMap<String, u64> = Default::default();
        let mut n = 0u64;
        files::for_each_line(&path, |l| {
            if let Ok(i) = serde_json::from_slice::<Id>(l) {
                newest.insert(i.id, n);
            }
            n += 1;
        })
        .map_err(|e| self.err("incidents", e))?;
        // second pass: keep only those lines
        let mut n = 0u64;
        files::rewrite_lines(&path, |l| {
            let keep = serde_json::from_slice::<Id>(l).is_ok_and(|i| newest.get(&i.id) == Some(&n));
            n += 1;
            keep
        })
        .map(|(_, dropped)| dropped)
        .map_err(|e| self.err("incidents", e))
    }

    pub fn append_mark(&self, m: &Mark) -> Result<(), String> {
        files::append_line(&self.root.join("marks.jsonl"), m).map_err(|e| self.err("marks", e))
    }

    /// Several marks, one open of the file (FT-1363).
    pub fn append_marks(&self, m: &[Mark]) -> Result<(), String> {
        files::append_lines(&self.root.join("marks.jsonl"), m).map_err(|e| self.err("marks", e))
    }

    /// Every incident, newest snapshot per id, in first-seen order.
    pub fn load_incidents(&self) -> Vec<IncidentRecord> {
        let all: Vec<IncidentRecord> = files::read_lines(&self.root.join("incidents.jsonl"));
        let mut order: Vec<String> = Vec::new();
        let mut by: std::collections::HashMap<String, IncidentRecord> = Default::default();
        for r in all {
            if !by.contains_key(&r.id) {
                order.push(r.id.clone());
            }
            by.insert(r.id.clone(), r);
        }
        order.into_iter().filter_map(|id| by.remove(&id)).collect()
    }

    /// Every would-have, in the order first written; a later line with the
    /// same id takes its place. One that started to ask for a person there is
    /// listed where that line is.
    pub fn load_would_haves(&self) -> Vec<StoredWouldHave> {
        let lines: Vec<StoredWouldHave> = files::read_lines(&self.root.join("would_haves.jsonl"));
        let mut at: BTreeMap<String, usize> = BTreeMap::new();
        let mut out: Vec<Option<StoredWouldHave>> = Vec::with_capacity(lines.len());
        for w in lines {
            if let Some(i) = at.get(&w.plan.id).copied()
                && let Some(old) = &mut out[i]
            {
                if old.plan.escalated || !w.plan.escalated {
                    *old = w;
                    continue;
                }
                out[i] = None;
            }
            at.insert(w.plan.id.clone(), out.len());
            out.push(Some(w));
        }
        out.into_iter().flatten().collect()
    }

    pub fn load_marks(&self) -> Vec<Mark> {
        files::read_lines(&self.root.join("marks.jsonl"))
    }

    /// Save a state document (`state.json`).
    pub fn save_state<T: Serialize>(&self, s: &T) -> Result<(), String> {
        let bytes = serde_json::to_vec(s).map_err(|e| e.to_string())?;
        files::write_atomic(&self.root.join("state.json"), &bytes).map_err(|e| self.err("state", e))
    }

    /// Save a small JSON document next to the state document.
    pub fn save_json<T: Serialize>(&self, name: &str, s: &T) -> Result<(), String> {
        let bytes = serde_json::to_vec(s).map_err(|e| e.to_string())?;
        files::write_atomic(&self.root.join(name), &bytes).map_err(|e| self.err(name, e))
    }

    /// Load a document saved by [`Store::save_json`]; `None` when missing or
    /// unreadable.
    pub fn load_json<T: serde::de::DeserializeOwned>(&self, name: &str) -> Option<T> {
        let b = files::read_capped(&self.root.join(name), 64 << 20).ok()?;
        serde_json::from_slice(&b).ok()
    }

    /// Load a document saved by [`Store::save_json`]: `Ok(None)` when it is
    /// not there; when it is damaged it is moved aside (`<name>.bad-<time>`)
    /// and the problem is returned to be logged.
    pub fn load_json_checked<T: serde::de::DeserializeOwned>(
        &self,
        name: &str,
    ) -> Result<Option<T>, String> {
        let path = self.root.join(name);
        let bytes = match files::read_capped(&path, 64 << 20) {
            Ok(b) => b,
            Err(_) if !path.exists() => return Ok(None),
            Err(e) => return Err(self.err(name, std::io::Error::other(e.to_string()))),
        };
        match serde_json::from_slice(&bytes) {
            Ok(v) => Ok(Some(v)),
            Err(e) => {
                let secs = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs());
                let aside = self.root.join(format!("{name}.bad-{secs}"));
                let moved = std::fs::rename(&path, &aside).is_ok();
                if moved {
                    self.prune_bad(name);
                }
                Err(format!(
                    "kora store: {name} is damaged ({e}); {}",
                    if moved {
                        "kept aside and started empty"
                    } else {
                        "could not be moved aside, started empty"
                    }
                ))
            }
        }
    }

    /// Keep at most [`KEEP_BAD`] damaged copies of `name`, the newest.
    fn prune_bad(&self, name: &str) {
        let prefix = format!("{name}.bad-");
        let Ok(rd) = std::fs::read_dir(&self.root) else {
            return;
        };
        let mut bad: Vec<(u64, std::path::PathBuf)> = rd
            .flatten()
            .filter_map(|e| {
                let f = e.file_name().to_string_lossy().into_owned();
                let n = f.strip_prefix(&prefix)?.parse::<u64>().ok()?;
                Some((n, e.path()))
            })
            .collect();
        bad.sort();
        let extra = bad.len().saturating_sub(KEEP_BAD);
        for (_, p) in bad.into_iter().take(extra) {
            let _ = std::fs::remove_file(p);
        }
    }

    /// Load the state document; `None` when missing or unreadable.
    pub fn load_state<T: serde::de::DeserializeOwned>(&self) -> Option<T> {
        let b = files::read_capped(&self.root.join("state.json"), 64 << 20).ok()?;
        serde_json::from_slice(&b).ok()
    }

    /// Remove raw day files (events and batch ids) older than
    /// `retention_days` before `now_ms`. Returns how many files went.
    pub fn prune(&self, now_ms: i64, retention_days: u32) -> usize {
        let keep_from = now_ms.div_euclid(DAY_MS) - i64::from(retention_days);
        let mut removed = 0;
        for sub in ["events", "batches"] {
            let Ok(rd) = std::fs::read_dir(self.root.join(sub)) else {
                continue;
            };
            for ent in rd.flatten() {
                let name = ent.file_name().to_string_lossy().to_string();
                let Some(stem) = name.split('.').next() else {
                    continue;
                };
                if parse_day(stem).is_some_and(|d| d < keep_from)
                    && std::fs::remove_file(ent.path()).is_ok()
                {
                    removed += 1;
                }
            }
        }
        removed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_damaged_document_is_kept_aside_and_only_three_copies_stay() {
        let dir = std::env::temp_dir().join(format!("kora-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::open(&dir).unwrap();
        for n in 1..=4u64 {
            std::fs::write(dir.join(format!("digest.json.bad-{n}")), b"x").unwrap();
        }
        std::fs::write(dir.join("digest.json"), b"{ not json").unwrap();
        let r: Result<Option<Vec<u8>>, String> = store.load_json_checked("digest.json");
        let msg = r.unwrap_err();
        assert!(msg.contains("damaged"), "{msg}");
        assert!(!dir.join("digest.json").exists(), "moved aside");
        let mut bad: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|f| f.starts_with("digest.json.bad-"))
            .collect();
        assert_eq!(bad.len(), 3, "{bad:?}");
        bad.sort();
        assert!(
            !bad.contains(&"digest.json.bad-1".to_string()),
            "oldest went"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn days_round_trip() {
        for d in [-1000, 0, 1, 20_000, 20_437] {
            let (y, m, dd) = civil_from_days(d);
            assert_eq!(days_from_civil(y, m, dd), d);
            assert_eq!(parse_day(&format!("{y:04}-{m:02}-{dd:02}")), Some(d));
        }
        assert_eq!(utc_day(0), "1970-01-01");
        assert_eq!(parse_day("2026-13-01"), None);
        assert_eq!(parse_day("x"), None);
    }

    #[test]
    fn past_days_are_gzipped_read_back_and_pruned() {
        let dir = std::env::temp_dir().join(format!("kora-gz-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let st = Store::open(&dir).unwrap();
        let day0 = 20_000 * DAY_MS + 1_000;
        let line = |n: u64| RawLine::Event {
            batch: format!("b-{n}"),
            at_ms: day0,
            e: kora_core::Event::new(
                "DV-0",
                kora_core::Source::App,
                day0,
                kora_core::Severity::Info,
                format!("line {n}"),
            ),
            via: None,
        };
        st.append_raw(day0, &[line(1), line(2)]).unwrap();
        st.append_raw(day0 + DAY_MS, &[line(3)]).unwrap();
        let d0 = utc_day(day0);
        let d1 = utc_day(day0 + DAY_MS);
        // On day 1, only day 0 is over.
        assert_eq!(st.gzip_past_days(day0 + DAY_MS).unwrap(), 1);
        let ev = dir.join("events");
        assert!(!ev.join(format!("{d0}.jsonl")).exists());
        assert!(ev.join(format!("{d0}.jsonl.gz")).exists());
        assert!(ev.join(format!("{d1}.jsonl")).exists(), "today stays plain");
        assert_eq!(st.raw_day(&d0).len(), 2, "read back through gzip");
        assert_eq!(st.raw_day(&d1).len(), 1);
        assert_eq!(
            st.gzip_past_days(day0 + DAY_MS).unwrap(),
            0,
            "nothing twice"
        );
        // A late line for day 0 after it was gzipped (a batch that waited
        // on the lock over midnight) lands in a fresh plain file: it is
        // read with the rest, then merged, never dropped.
        st.append_raw(day0, &[line(4)]).unwrap();
        assert_eq!(st.raw_day(&d0).len(), 3);
        assert_eq!(st.gzip_past_days(day0 + DAY_MS).unwrap(), 1);
        assert!(!ev.join(format!("{d0}.jsonl")).exists());
        assert_eq!(st.raw_day(&d0).len(), 3, "merged into the .gz");
        // Retention prunes the .gz like the plain file.
        assert!(st.prune(day0 + 3 * DAY_MS, 1) >= 1);
        assert!(!ev.join(format!("{d0}.jsonl.gz")).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
