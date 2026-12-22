//! The spool: an on-disk queue with a size cap, so nothing is lost while
//! ARCADE is away and a restart loses nothing either.
//!
//! * Items are appended to `spool.jsonl`, one JSON line each:
//!   `{"seq":N,"sev":"warning","kind":"event","body":{...}}`.
//! * Over the cap, the **lowest-severity, oldest** item is dropped first.
//!   Critical items are not dropped for the cap; they may take the spool
//!   over it, up to a **hard ceiling** of [`HARD_FACTOR`] times the cap.
//!   Past that (Kora gone for a long time and a flood of critical items)
//!   the oldest items go whatever their severity, counted in
//!   [`Spool::dropped_hard`] so the Tentacle reports it.
//! * Delivery is recorded at once as an `{"ack":[seq...]}` line, so a
//!   restart does not send delivered items again.
//! * Delivered and dropped items are removed by rewriting the
//!   file (temporary file, fsync, rename) once enough of it is dead, so
//!   the file never grows without bound.
//! * An item Kora refuses moves to `quarantine.jsonl` beside the spool
//!   (same line format, same permissions, FT-1570). It is capped at a
//!   quarter of the spool cap; over it the lowest-severity, oldest item is
//!   dropped first, critical ones last: that does delete, and is counted.
//! * How many items in a row were quarantined is recorded too, so a restart
//!   does not start the count again.
//! * On open the file is read back; a torn last line (power cut while
//!   writing) is skipped.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use kora_core::Severity;
use serde::{Deserialize, Serialize};

use crate::util::write_atomic;

/// The hard ceiling is this many times the cap.
pub const HARD_FACTOR: u64 = 4;

/// What an item is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A [`kora_core::Event`].
    Event,
    /// A [`kora_core::WouldHave`].
    WouldHave,
}

/// A delivery record: these items are gone.
#[derive(Serialize, Deserialize)]
struct AckLine {
    ack: Vec<u64>,
}

/// The batch being sent: its id stays the same across retries and
/// restarts, so Kora can take it once.
#[derive(Serialize, Deserialize)]
struct BatchLine {
    batch: String,
    seqs: Vec<u64>,
}

/// Items quarantined in a row with nothing delivered.
#[derive(Serialize, Deserialize)]
struct StreakLine {
    refused_streak: u32,
}

#[derive(Serialize, Deserialize)]
struct Line {
    seq: u64,
    sev: Severity,
    kind: Kind,
    body: serde_json::Value,
}

/// One spooled item.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// Its sequence number (increasing).
    pub seq: u64,
    /// Its severity (drop order).
    pub sev: Severity,
    /// What it is.
    pub kind: Kind,
    /// Its JSON.
    pub body: serde_json::Value,
    bytes: u64,
}

/// The spool.
pub struct Spool {
    path: Option<PathBuf>,
    cap: u64,
    items: BTreeMap<u64, Item>,
    /// (severity, seq) of droppable items, in drop order.
    order: BTreeSet<(Severity, u64)>,
    live_bytes: u64,
    file_bytes: u64,
    next_seq: u64,
    file: Option<File>,
    /// Items dropped over the cap since start (never critical ones).
    pub dropped: u64,
    /// Items dropped over the hard ceiling, critical ones included.
    pub dropped_hard: u64,
    batch: Option<(String, Vec<u64>)>,
    /// The quarantine lines of a spool kept only in memory.
    held: Vec<u8>,
    streak: u32,
    quarantine_len: u64,
    quarantine_dropped: u64,
}

/// The quarantine file is at most this fraction of the spool cap.
pub const QUARANTINE_DIVISOR: u64 = 4;

impl Spool {
    /// A spool kept only in memory (`--out` mode and tests).
    pub fn in_memory(cap: u64) -> Spool {
        Spool {
            path: None,
            cap,
            items: BTreeMap::new(),
            order: BTreeSet::new(),
            live_bytes: 0,
            file_bytes: 0,
            next_seq: 1,
            file: None,
            dropped: 0,
            dropped_hard: 0,
            batch: None,
            held: Vec::new(),
            streak: 0,
            quarantine_len: 0,
            quarantine_dropped: 0,
        }
    }

    /// Open (or create) the spool in `dir`.
    pub fn open(dir: &Path, cap: u64) -> Result<Spool, String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("spool dir: {}", e.kind()))?;
        let path = dir.join("spool.jsonl");
        let mut s = Spool::in_memory(cap);
        s.path = Some(path.clone());
        match File::open(&path) {
            Ok(f) => {
                let mut r = BufReader::new(f);
                let mut line = String::new();
                loop {
                    line.clear();
                    match r.read_line(&mut line) {
                        Ok(0) => break,
                        Ok(n) => {
                            s.file_bytes += n as u64;
                            if !line.ends_with('\n') {
                                // Torn last line.
                                continue;
                            }
                            if let Ok(a) = serde_json::from_str::<AckLine>(line.trim_end()) {
                                for seq in a.ack {
                                    s.remove(seq);
                                }
                                s.settle_batch();
                            } else if let Ok(r) =
                                serde_json::from_str::<StreakLine>(line.trim_end())
                            {
                                s.streak = r.refused_streak;
                            } else if let Ok(b) = serde_json::from_str::<BatchLine>(line.trim_end())
                            {
                                s.batch = Some((b.batch, b.seqs));
                            } else if let Ok(l) = serde_json::from_str::<Line>(line.trim_end())
                                && l.seq != u64::MAX
                                && !s.items.contains_key(&l.seq)
                            {
                                s.next_seq = s.next_seq.max(l.seq.saturating_add(1));
                                s.insert(Item {
                                    seq: l.seq,
                                    sev: l.sev,
                                    kind: l.kind,
                                    body: l.body,
                                    bytes: n as u64,
                                });
                            }
                        }
                        Err(_) => break,
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("spool: {}", e.kind())),
        }
        s.settle_batch();
        s.quarantine_len = s.quarantined().len() as u64;
        // Start clean: rewrite what was read (drops torn lines and dead items).
        s.compact()?;
        s.enforce_cap();
        Ok(s)
    }

    fn insert(&mut self, it: Item) {
        self.live_bytes += it.bytes;
        if it.sev != Severity::Critical {
            self.order.insert((it.sev, it.seq));
        }
        self.items.insert(it.seq, it);
    }

    fn remove(&mut self, seq: u64) -> Option<Item> {
        let it = self.items.remove(&seq)?;
        self.live_bytes -= it.bytes;
        self.order.remove(&(it.sev, it.seq));
        Some(it)
    }

    /// Add an item. Returns its sequence number.
    pub fn push(
        &mut self,
        kind: Kind,
        sev: Severity,
        body: serde_json::Value,
    ) -> Result<u64, String> {
        let seq = self.next_seq;
        self.next_seq += 1;
        let line = Line {
            seq,
            sev,
            kind,
            body,
        };
        let mut text =
            serde_json::to_string(&line).map_err(|_| "spool: cannot encode".to_string())?;
        text.push('\n');
        let bytes = text.len() as u64;
        self.append(&text)?;
        self.insert(Item {
            seq,
            sev,
            kind,
            body: line.body,
            bytes,
        });
        self.enforce_cap();
        self.maybe_compact()?;
        Ok(seq)
    }

    fn append(&mut self, text: &str) -> Result<(), String> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        if self.file.is_none() {
            let mut o = std::fs::OpenOptions::new();
            o.append(true).create(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                o.mode(0o600);
            }
            self.file = Some(o.open(path).map_err(|e| format!("spool: {}", e.kind()))?);
        }
        if let Some(f) = self.file.as_mut() {
            f.write_all(text.as_bytes())
                .map_err(|e| format!("spool write: {}", e.kind()))?;
        }
        self.file_bytes += text.len() as u64;
        Ok(())
    }

    fn enforce_cap(&mut self) {
        while self.live_bytes > self.cap {
            let Some(&(_, seq)) = self.order.iter().next() else {
                // Only critical items left: keep them, up to the ceiling.
                break;
            };
            self.remove(seq);
            self.dropped += 1;
        }
        let hard = self.cap.saturating_mul(HARD_FACTOR);
        while self.live_bytes > hard {
            let Some(&seq) = self.items.keys().next() else {
                break;
            };
            self.remove(seq);
            self.dropped_hard += 1;
        }
    }

    /// The oldest `n` items, oldest first.
    pub fn peek(&self, n: usize) -> Vec<&Item> {
        self.items.values().take(n).collect()
    }

    /// Remove items that were delivered.
    pub fn ack(&mut self, seqs: &[u64]) -> Result<(), String> {
        let gone: Vec<u64> = seqs
            .iter()
            .copied()
            .filter(|s| self.remove(*s).is_some())
            .collect();
        if gone.is_empty() {
            return Ok(());
        }
        // Record the delivery so a restart does not send them again.
        let mut text = serde_json::to_string(&AckLine { ack: gone })
            .map_err(|_| "spool: cannot encode".to_string())?;
        text.push('\n');
        self.append(&text)?;
        self.settle_batch();
        self.maybe_compact()
    }

    /// Move items to quarantine: written there first, then removed from the
    /// spool. Returns how many quarantined items the size cap dropped. On
    /// error nothing is removed.
    pub fn quarantine(&mut self, seqs: &[u64]) -> Result<u64, String> {
        let mut lines: Vec<(Severity, Vec<u8>)> = self
            .quarantined_bytes()?
            .split(|b| *b == b'\n')
            .filter_map(|l| {
                let parsed: Line = serde_json::from_slice(l).ok()?;
                Some((parsed.sev, l.to_vec()))
            })
            .collect();
        for it in seqs.iter().filter_map(|s| self.items.get(s)) {
            let l = Line {
                seq: it.seq,
                sev: it.sev,
                kind: it.kind,
                body: it.body.clone(),
            };
            let text = serde_json::to_vec(&l).map_err(|_| "spool: cannot encode".to_string())?;
            lines.push((it.sev, text));
        }
        let cap = self.cap / QUARANTINE_DIVISOR;
        let mut size: u64 = lines.iter().map(|(_, l)| l.len() as u64 + 1).sum();
        let mut lost = 0;
        while size > cap {
            // The first of the lowest severity is the oldest of it.
            let Some(i) = (0..lines.len()).min_by_key(|i| (lines[*i].0, *i)) else {
                break;
            };
            size -= lines.remove(i).1.len() as u64 + 1;
            lost += 1;
        }
        let mut out = Vec::new();
        for (_, l) in &lines {
            out.extend_from_slice(l);
            out.push(b'\n');
        }
        match self.quarantine_path() {
            Some(p) => write_atomic(&p, &out, 0o600)?,
            None => self.held = out,
        }
        self.quarantine_len = lines.len() as u64;
        self.quarantine_dropped += lost;
        self.ack(seqs)?;
        Ok(lost)
    }

    /// Items in quarantine now.
    pub fn quarantine_len(&self) -> u64 {
        self.quarantine_len
    }

    /// Items the quarantine's size cap has dropped since start.
    pub fn quarantine_dropped(&self) -> u64 {
        self.quarantine_dropped
    }

    /// Items quarantined in a row with nothing delivered.
    pub fn refused_streak(&self) -> u32 {
        self.streak
    }

    /// Record that count. A write that fails only costs it over a restart.
    pub fn set_refused_streak(&mut self, n: u32) {
        if n == self.streak {
            return;
        }
        self.streak = n;
        if let Ok(mut text) = serde_json::to_string(&StreakLine { refused_streak: n }) {
            text.push('\n');
            let _ = self.append(&text);
            self.sync();
        }
    }

    fn quarantine_path(&self) -> Option<PathBuf> {
        Some(self.path.as_ref()?.with_file_name("quarantine.jsonl"))
    }

    fn quarantined_bytes(&self) -> Result<Vec<u8>, String> {
        let Some(p) = self.quarantine_path() else {
            return Ok(self.held.clone());
        };
        match std::fs::read(p) {
            Ok(b) => Ok(b),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(format!("quarantine: {}", e.kind())),
        }
    }

    /// The bodies in quarantine, oldest first.
    pub fn quarantined(&self) -> Vec<serde_json::Value> {
        self.quarantined_bytes()
            .unwrap_or_default()
            .split(|b| *b == b'\n')
            .filter_map(|l| serde_json::from_slice::<Line>(l).ok())
            .map(|l| l.body)
            .collect()
    }

    /// Forget the batch once none of its items is waiting any more.
    fn settle_batch(&mut self) {
        if let Some((_, seqs)) = &self.batch
            && !seqs.iter().any(|s| self.items.contains_key(s))
        {
            self.batch = None;
        }
    }

    /// The batch being sent (id and items still waiting), if any.
    pub fn batch(&self) -> Option<(String, Vec<u64>)> {
        let (id, seqs) = self.batch.as_ref()?;
        let live: Vec<u64> = seqs
            .iter()
            .copied()
            .filter(|s| self.items.contains_key(s))
            .collect();
        if live.is_empty() {
            None
        } else {
            Some((id.clone(), live))
        }
    }

    /// Record the batch being sent, durably, before it goes out.
    pub fn set_batch(&mut self, id: &str, seqs: &[u64]) -> Result<(), String> {
        let mut text = serde_json::to_string(&BatchLine {
            batch: id.to_string(),
            seqs: seqs.to_vec(),
        })
        .map_err(|_| "spool: cannot encode".to_string())?;
        text.push('\n');
        self.append(&text)?;
        self.sync();
        self.batch = Some((id.to_string(), seqs.to_vec()));
        Ok(())
    }

    /// Forget the batch (Kora did not take it; its items go again under a
    /// new id).
    pub fn clear_batch(&mut self) {
        self.batch = None;
    }

    /// Items by sequence number.
    pub fn get(&self, seq: u64) -> Option<&Item> {
        self.items.get(&seq)
    }

    fn maybe_compact(&mut self) -> Result<(), String> {
        let dead = self.file_bytes.saturating_sub(self.live_bytes);
        if self.path.is_some()
            && (dead > self.cap / 2 || (self.items.is_empty() && self.file_bytes > 0))
        {
            self.compact()?;
        }
        Ok(())
    }

    /// Rewrite the file with only the live items.
    pub fn compact(&mut self) -> Result<(), String> {
        let Some(path) = self.path.clone() else {
            return Ok(());
        };
        let mut out = Vec::with_capacity(usize::try_from(self.live_bytes).unwrap_or(0));
        for it in self.items.values() {
            let l = Line {
                seq: it.seq,
                sev: it.sev,
                kind: it.kind,
                body: it.body.clone(),
            };
            if let Ok(t) = serde_json::to_string(&l) {
                out.extend_from_slice(t.as_bytes());
                out.push(b'\n');
            }
        }
        if let Some((id, seqs)) = &self.batch
            && let Ok(t) = serde_json::to_string(&BatchLine {
                batch: id.clone(),
                seqs: seqs.clone(),
            })
        {
            out.extend_from_slice(t.as_bytes());
            out.push(b'\n');
        }
        if self.streak > 0
            && let Ok(t) = serde_json::to_string(&StreakLine {
                refused_streak: self.streak,
            })
        {
            out.extend_from_slice(t.as_bytes());
            out.push(b'\n');
        }
        self.file = None;
        write_atomic(&path, &out, 0o600)?;
        self.file_bytes = out.len() as u64;
        Ok(())
    }

    /// Flush and fsync the file.
    pub fn sync(&mut self) {
        if let Some(f) = self.file.as_mut() {
            let _ = f.flush();
            let _ = f.sync_data();
        }
    }

    /// Items waiting.
    pub fn depth(&self) -> u64 {
        self.items.len() as u64
    }

    /// Bytes waiting.
    pub fn bytes(&self) -> u64 {
        self.live_bytes
    }

    /// How full, percent of the cap.
    pub fn fill_pct(&self) -> u64 {
        self.live_bytes
            .saturating_mul(100)
            .checked_div(self.cap)
            .unwrap_or(100)
    }
}
