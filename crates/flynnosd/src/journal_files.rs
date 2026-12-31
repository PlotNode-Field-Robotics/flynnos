//! The journal's day files under `<data>/journal/` (lane 5D), and the daily
//! hash of them and of the read log (`<data>/sextant/`).
//!
//! The files are kept as the read log's are: one `YYYY-MM-DD.jsonl` a UTC
//! day, and after `[sextant].retention_days` moved to `archive/` (or deleted
//! when `[sextant].archive` is false).
//!
//! All file work is on one thread. A call only puts its line on a bounded
//! queue; a full queue, a full disk or any other error loses lines, never
//! fails a call.

use crate::logging;
use disc_sha256::Sha256;
use flynnos_items::store::Clock;
use flynnos_mcp::journal::{Journal, Note, PlanWatch, shape};
use flynnos_platform::Shutdown;
use flynnos_sextant::store::{ARCHIVE_DIR, FileStore, OpStore, day_of, file_name};
use flynnos_tron::Tron;
use flynnos_tron::day_hash::DayHash;
use serde_json::json;
use std::collections::BTreeSet;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// The journal's directory under the data dir.
pub const JOURNAL_DIR: &str = "journal";
/// Lines waiting for the writer thread.
const QUEUE: usize = 1024;
/// A day's file stops growing here, so a loop of refusals cannot fill the disk.
const MAX_DAY_BYTES: u64 = 16 * 1024 * 1024;
/// A day is hashed once it has been over for this long, so a line being
/// appended across midnight is in.
const SETTLE_MS: i64 = 600_000;
/// How many days back a missed hash is still made (the service was down).
const LOOK_BACK_DAYS: i64 = 7;
/// How often the thread looks for a day to hash and files to move.
const PASS_EVERY: Duration = Duration::from_secs(600);
/// How long one wait for a line lasts, so a shutdown is noticed.
const WAIT: Duration = Duration::from_millis(500);

/// The journal the MCP cores write to.
pub struct DayJournal {
    tx: SyncSender<Note>,
    lost: Arc<AtomicU64>,
    plans: PlanWatch,
}

impl Journal for DayJournal {
    fn note(&self, line: Note) {
        self.plans.saw(&line);
        if self.tx.try_send(line).is_err() {
            self.lost.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn plans(&self) -> Option<&PlanWatch> {
        Some(&self.plans)
    }
}

/// The side that owns the files.
pub struct Writer {
    rx: Receiver<Note>,
    lost: Arc<AtomicU64>,
    reported: u64,
    data: PathBuf,
    clock: Arc<dyn Clock>,
    keep_days: u32,
    archive: bool,
    /// `None` after an error, until it opens again.
    store: Option<FileStore>,
    /// The day being written and the bytes in its file.
    today: (i64, u64),
    /// Days and files known to have their hash in the ledger.
    hashed: BTreeSet<(i64, &'static str)>,
}

/// The journal and its writer. Nothing is opened until a line is written.
pub fn open(
    data: &Path,
    keep_days: u32,
    archive: bool,
    clock: Arc<dyn Clock>,
) -> (Arc<DayJournal>, Writer) {
    let (tx, rx) = sync_channel(QUEUE);
    let lost = Arc::new(AtomicU64::new(0));
    let journal = Arc::new(DayJournal {
        tx,
        lost: Arc::clone(&lost),
        plans: PlanWatch::default(),
    });
    let writer = Writer {
        rx,
        lost,
        reported: 0,
        data: data.to_path_buf(),
        clock,
        keep_days,
        archive,
        store: None,
        today: (i64::MIN, 0),
        hashed: BTreeSet::new(),
    };
    (journal, writer)
}

/// One line as stored: short keys, shape only.
fn text(n: Note) -> String {
    let n = shape(n);
    json!({
        "t": n.t, "s": n.s, "w": n.w, "tool": n.tool, "ms": n.ms,
        "code": n.code, "ids": n.ids, "kind": n.kind.as_str(),
    })
    .to_string()
}

/// The SHA-256 (hex) and line count of a file, read a block at a time.
fn hash_file(path: &Path) -> io::Result<(String, u64)> {
    let mut f = File::open(path)?;
    let mut sha = Sha256::new();
    let mut block = vec![0u8; 64 * 1024];
    let mut lines = 0u64;
    loop {
        let n = f.read(&mut block)?;
        if n == 0 {
            break;
        }
        sha.update(&block[..n]);
        lines += block[..n].iter().filter(|b| **b == b'\n').count() as u64;
    }
    let hex = sha.finalize().iter().map(|b| format!("{b:02x}")).collect();
    Ok((hex, lines))
}

impl Writer {
    fn dir(&self) -> PathBuf {
        self.data.join(JOURNAL_DIR)
    }

    fn append(&mut self, line: &str) -> io::Result<()> {
        let day = day_of(self.clock.now_ms());
        if self.today.0 != day {
            let len = std::fs::metadata(self.dir().join(file_name(day))).map_or(0, |m| m.len());
            self.today = (day, len);
        }
        let bytes = line.len() as u64 + 1;
        if self.today.1 + bytes > MAX_DAY_BYTES {
            return Err(io::Error::other("the day's journal is full"));
        }
        if self.store.is_none() {
            self.store = Some(FileStore::open(self.dir(), Arc::clone(&self.clock))?);
        }
        let Some(store) = self.store.as_mut() else {
            return Err(io::Error::other("no journal store"));
        };
        store.append(line)?;
        self.today.1 += bytes;
        Ok(())
    }

    fn write(&mut self, n: Note) {
        if self.append(&text(n)).is_err() {
            // opening afresh ends a half-written line before the next one
            self.store = None;
            self.lost.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Write every line waiting now.
    pub fn drain(&mut self) {
        // at most a queue's worth, so a busy caller cannot hold the thread
        for _ in 0..QUEUE {
            match self.rx.try_recv() {
                Ok(n) => self.write(n),
                Err(_) => break,
            }
        }
    }

    /// Put the hash of each finished day file that has none in the ledger.
    pub fn hash_days<S>(&mut self, tron: &Tron<S>)
    where
        S: disc::Store,
        S::Error: std::fmt::Debug,
    {
        let settled = day_of(self.clock.now_ms() - SETTLE_MS);
        let first = settled - LOOK_BACK_DAYS;
        self.hashed.retain(|(day, _)| *day >= first);
        let sources = [
            ("journal", self.dir()),
            ("reads", crate::sextant::dir(&self.data)),
        ];
        for day in first..settled {
            let name = file_name(day);
            for (file, dir) in &sources {
                if self.hashed.contains(&(day, *file)) {
                    continue;
                }
                let live = dir.join(&name);
                let path = if live.is_file() {
                    live
                } else {
                    dir.join(ARCHIVE_DIR).join(&name)
                };
                if !path.is_file() {
                    continue;
                }
                let day_text = name.trim_end_matches(".jsonl").to_owned();
                if tron.day_hash(&day_text, file).is_some() {
                    self.hashed.insert((day, *file));
                    continue;
                }
                let done =
                    hash_file(&path)
                        .map_err(|e| e.to_string())
                        .and_then(|(sha256, lines)| {
                            tron.record_day_hash(&DayHash {
                                day: day_text.clone(),
                                file: (*file).to_owned(),
                                sha256,
                                lines,
                            })
                            .map_err(|e| e.message)
                        });
                match done {
                    Ok(_) => {
                        self.hashed.insert((day, *file));
                    }
                    Err(e) => logging::warn(
                        "day hash not recorded; it is tried again",
                        &[("day", &day_text), ("file", file), ("error", &e)],
                    ),
                }
            }
        }
    }

    /// Move (or delete) the journal files past retention.
    pub fn maintain(&mut self) {
        if !self.dir().is_dir() {
            return;
        }
        let now = self.clock.now_ms();
        let done = FileStore::open(self.dir(), Arc::clone(&self.clock)).and_then(|mut s| {
            if self.archive {
                s.archive(now, self.keep_days)
            } else {
                s.prune(now, self.keep_days)
            }
        });
        if let Err(e) = done {
            logging::warn("journal files not moved", &[("error", &e.to_string())]);
        }
    }

    fn pass<S>(&mut self, tron: &Tron<S>)
    where
        S: disc::Store,
        S::Error: std::fmt::Debug,
    {
        // hashed before they can be moved or deleted
        self.hash_days(tron);
        self.maintain();
        let lost = self.lost.load(Ordering::Relaxed);
        if lost > self.reported {
            logging::warn(
                "journal lines lost",
                &[("count", &(lost - self.reported).to_string())],
            );
            self.reported = lost;
        }
    }

    fn run<S>(mut self, tron: &Tron<S>, shutdown: &Shutdown)
    where
        S: disc::Store,
        S::Error: std::fmt::Debug,
    {
        let mut passed: Option<Instant> = None;
        while !shutdown.is_requested() {
            if passed.is_none_or(|at| at.elapsed() >= PASS_EVERY) {
                self.pass(tron);
                passed = Some(Instant::now());
            }
            match self.rx.recv_timeout(WAIT) {
                Ok(n) => self.write(n),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        self.drain();
        if let Some(store) = self.store.as_mut()
            && let Err(e) = store.sync()
        {
            logging::warn("journal not synced", &[("error", &e.to_string())]);
        }
    }
}

/// Run the writer until shutdown.
pub fn spawn<S>(
    writer: Writer,
    tron: Arc<Tron<S>>,
    shutdown: Shutdown,
) -> io::Result<JoinHandle<()>>
where
    S: disc::Store + Send + Sync + 'static,
    S::Error: std::fmt::Debug,
{
    std::thread::Builder::new()
        .name("journal".into())
        .spawn(move || writer.run(&tron, &shutdown))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testutil::tmpdir;
    use disc_store_file::MemStore;
    use flynnos_items::ManualClock;
    use flynnos_items::store::CounterRng;
    use flynnos_mcp::journal::Kind;
    use flynnos_tron::TronConfig;
    use std::fs;

    const DAY: i64 = 86_400_000;
    /// 2027-01-15, at 08:00 UTC.
    const NOW: i64 = 1_800_000_000_000;

    fn boot(clock: Arc<ManualClock>) -> Tron<MemStore> {
        let mut b = flynnos_tron::Plugins::builder();
        b.add(flynnos_tickets::plugin(flynnos_tickets::computed::utc_day()))
            .unwrap();
        Tron::boot(
            MemStore::new(),
            b.build(),
            TronConfig::default(),
            clock,
            Arc::new(CounterRng::default()),
        )
        .unwrap()
    }

    fn note(code: &str) -> Note {
        Note {
            t: NOW,
            s: Some("s-1-ab12".into()),
            w: None,
            tool: "apply".into(),
            ms: 3,
            code: Some(code.into()),
            ids: vec!["FT-1".into()],
            kind: Kind::Refused,
        }
    }

    fn day_name(ms: i64) -> String {
        file_name(day_of(ms))
    }

    #[test]
    fn a_line_holds_shape_only() {
        let data = tmpdir("journal-shape");
        let clock = Arc::new(ManualClock::new(NOW));
        let (journal, mut writer) = open(&data, 90, true, clock);
        let mut n = note("conflict");
        n.s = Some("some words said aloud".into());
        n.w = Some("more words".into());
        n.tool = "Not A Tool".into();
        n.code = Some("a sentence of text".into());
        n.ids = vec!["FT-2".into(), "the secret phrase".into()];
        journal.note(n);
        writer.drain();
        let got = fs::read_to_string(data.join(JOURNAL_DIR).join(day_name(NOW))).unwrap();
        for bad in ["words", "sentence", "secret", "Not A Tool"] {
            assert!(!got.contains(bad), "{got}");
        }
        assert!(got.contains("FT-2") && got.contains("\"kind\":\"refused\""));
    }

    #[test]
    fn a_disk_that_cannot_be_written_loses_lines_and_nothing_else() {
        let data = tmpdir("journal-broken");
        // the journal's directory cannot be made: a file is in the way
        fs::write(data.join(JOURNAL_DIR), "x").unwrap();
        let clock = Arc::new(ManualClock::new(NOW));
        let (journal, mut writer) = open(&data, 90, true, clock);
        for _ in 0..QUEUE + 5 {
            journal.note(note("conflict"));
        }
        assert_eq!(
            writer.lost.load(Ordering::Relaxed),
            5,
            "the queue is bounded"
        );
        writer.drain();
        assert_eq!(writer.lost.load(Ordering::Relaxed), QUEUE as u64 + 5);
        // and it starts again once it can
        fs::remove_file(data.join(JOURNAL_DIR)).unwrap();
        journal.note(note("conflict"));
        writer.drain();
        assert!(data.join(JOURNAL_DIR).join(day_name(NOW)).is_file());
    }

    #[test]
    fn each_finished_day_is_hashed_once_across_restarts() {
        let data = tmpdir("journal-hash");
        let clock = Arc::new(ManualClock::new(NOW));
        let tron = boot(Arc::clone(&clock));
        let (journal, mut writer) = open(&data, 90, true, clock.clone());
        journal.note(note("conflict"));
        journal.note(note("not_found"));
        writer.drain();
        let reads = crate::sextant::dir(&data);
        fs::create_dir_all(&reads).unwrap();
        fs::write(reads.join(day_name(NOW)), "{}\n").unwrap();
        let day = day_name(NOW).trim_end_matches(".jsonl").to_owned();

        // the day is not over
        writer.hash_days(&tron);
        assert_eq!(tron.day_hash(&day, "journal"), None);

        clock.advance(DAY);
        writer.hash_days(&tron);
        let got = tron.day_hash(&day, "journal").unwrap();
        let bytes = fs::read(data.join(JOURNAL_DIR).join(day_name(NOW))).unwrap();
        let hex: String = disc_sha256::sha256(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!((got.sha256.as_str(), got.lines), (hex.as_str(), 2));
        assert_eq!(tron.day_hash(&day, "reads").unwrap().lines, 1);

        // a restarted service writes nothing more
        let count = || tron.reader().read(|v, _| v.journal.len());
        let before = count();
        let (_journal, mut again) = open(&data, 90, true, clock);
        again.hash_days(&tron);
        assert_eq!(count(), before);
    }

    #[test]
    fn old_files_move_to_the_archive_and_are_still_hashed() {
        let data = tmpdir("journal-archive");
        let clock = Arc::new(ManualClock::new(NOW));
        let tron = boot(Arc::clone(&clock));
        let (journal, mut writer) = open(&data, 1, true, clock.clone());
        journal.note(note("conflict"));
        writer.drain();
        clock.advance(3 * DAY);
        writer.maintain();
        let dir = data.join(JOURNAL_DIR);
        assert!(!dir.join(day_name(NOW)).exists());
        assert!(dir.join(ARCHIVE_DIR).join(day_name(NOW)).is_file());
        writer.hash_days(&tron);
        let day = day_name(NOW).trim_end_matches(".jsonl").to_owned();
        assert_eq!(tron.day_hash(&day, "journal").unwrap().lines, 1);
    }
}
