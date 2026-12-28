//! The spool: an on-disk queue with a size cap, so nothing is lost while
//! ARCADE is away and a restart loses nothing either.
//!
//! * Items are appended to `spool.jsonl`, one JSON line each:
//!   `{"seq":N,"sev":"warning","kind":"event","body":{...}}`.
//! * Over the cap, the **lowest-severity, oldest** item is dropped first
//!   (parked ones before others of their severity).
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
//! * An item Kora refuses is **parked** (FT-1570): it stays here, marked by
//!   `seq`, and is left out of batches. The refusals per **shape** (kind and
//!   source) are recorded too, and a held shape's items are left out as
//!   well. Both marks survive a restart. An older Tentacle skips the lines.
//! * On open the file is read back as bytes; a line that is damaged (torn
//!   by a power cut, not UTF-8, not JSON) is skipped and the lines after it
//!   are still read. A file that cannot be read to its end is kept beside
//!   the new one as `spool.jsonl.damaged` (FT-1578).
//! * An append that fails is cut off again, so the next record never joins
//!   onto half a line.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use kora_core::Severity;
use serde::{Deserialize, Serialize};

use crate::util::write_atomic;

/// The hard ceiling is this many times the cap.
pub const HARD_FACTOR: u64 = 4;

/// Longest line read back; a longer one is damage (a record is far smaller).
const MAX_SPOOL_LINE: u64 = 16 * 1024 * 1024;

/// How long the copy of a damaged file is kept.
const DAMAGED_KEPT: Duration = Duration::from_secs(30 * 24 * 3600);
const DAMAGED_FILE: &str = "spool.jsonl.damaged";

/// What was wrong with the file when it was opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Damage {
    /// Lines that were skipped.
    pub lines: u64,
    /// The file could not be read to its end.
    pub unread: bool,
    /// A copy of the file as it was is kept.
    pub kept: bool,
}

/// Date the copy from now, not from the last write to the file.
fn date_now(path: &Path) {
    date(path, SystemTime::now());
}

fn date(path: &Path, at: SystemTime) {
    if let Ok(f) = std::fs::OpenOptions::new().append(true).open(path) {
        let _ = f.set_modified(at);
    }
}

/// Remove the copy of a damaged file in `dir` once it is over 30 days old.
pub fn prune_damaged(dir: &Path, now: SystemTime) {
    let copy = dir.join(DAMAGED_FILE);
    let Ok(written) = std::fs::metadata(&copy).and_then(|m| m.modified()) else {
        return;
    };
    match now.duration_since(written) {
        Ok(age) if age > DAMAGED_KEPT => {
            let _ = std::fs::remove_file(copy);
        }
        Ok(_) => {}
        // dated by a clock since set back: its 30 days start now (FT-1722)
        Err(_) => date(&copy, now),
    }
}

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

/// Items parked (`park` true) or taken out of parking.
#[derive(Serialize, Deserialize)]
struct ParkLine {
    seqs: Vec<u64>,
    park: bool,
}

/// What Kora has refused, per shape.
#[derive(Serialize, Deserialize)]
struct ShapesLine {
    shapes: BTreeMap<String, Shape>,
}

/// Where one shape of item stands with Kora.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shape {
    /// Items parked since one of this shape was last delivered.
    pub refused: u32,
    /// Its items stay in the spool, out of the batches.
    pub held: bool,
}

/// Most shapes tracked; later ones share one. There are far fewer real ones:
/// this bounds what a strange spool file can make.
pub const MAX_SHAPES: usize = 64;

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
    /// Kind and source, worked out once.
    shape: String,
}

fn shape_name(kind: Kind, body: &serde_json::Value) -> String {
    let source = body["source"]
        .as_str()
        .or_else(|| body["trigger"]["source"].as_str())
        .unwrap_or("");
    let kind = match kind {
        Kind::Event => "event",
        Kind::WouldHave => "would_have",
    };
    format!("{kind}/{source}").chars().take(48).collect()
}

/// The spool.
pub struct Spool {
    path: Option<PathBuf>,
    cap: u64,
    items: BTreeMap<u64, Item>,
    /// (severity, not parked, seq) of droppable items, in drop order.
    order: BTreeSet<(Severity, bool, u64)>,
    parked: BTreeSet<u64>,
    live_bytes: u64,
    file_bytes: u64,
    next_seq: u64,
    file: Option<File>,
    /// Items dropped over the cap since start (never critical ones).
    pub dropped: u64,
    /// Items dropped over the hard ceiling, critical ones included.
    pub dropped_hard: u64,
    batch: Option<(String, Vec<u64>)>,
    shapes: BTreeMap<String, Shape>,
    /// A failed append left half a line that could not be cut off.
    torn: bool,
    /// An fsync failed: the next sync writes the whole file again.
    resync: bool,
    /// Lines skipped, and whether the file could not be read, at the open.
    skipped: u64,
    unread: bool,
    damage: Option<Damage>,
}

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
            parked: BTreeSet::new(),
            shapes: BTreeMap::new(),
            torn: false,
            resync: false,
            skipped: 0,
            unread: false,
            damage: None,
        }
    }

    /// Open (or create) the spool in `dir`.
    pub fn open(dir: &Path, cap: u64) -> Result<Spool, String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("spool dir: {}", e.kind()))?;
        let path = dir.join("spool.jsonl");
        let mut s = Spool::in_memory(cap);
        s.path = Some(path.clone());
        prune_damaged(dir, SystemTime::now());
        let copy = dir.join(DAMAGED_FILE);
        match File::open(&path) {
            Ok(f) => {
                if let Err(e) = s.read_back(BufReader::new(f)) {
                    // Rewriting now would delete what was not read.
                    std::fs::rename(&path, &copy).map_err(|e| format!("spool: {}", e.kind()))?;
                    date_now(&copy);
                    s.unread = true;
                    eprintln!(
                        "tentacle: spool: cannot read it all ({}); kept as spool.jsonl.damaged",
                        e.kind()
                    );
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("spool: {}", e.kind())),
        }
        s.settle_batch();
        if s.unread {
            s.damage = Some(Damage {
                lines: s.skipped,
                unread: true,
                kept: true,
            });
        } else if s.skipped > 0 {
            // A second name for the old file: it costs no room, and the
            // rewrite below puts a new file in its place.
            let _ = std::fs::remove_file(&copy);
            let kept = std::fs::hard_link(&path, &copy)
                .or_else(|_| std::fs::copy(&path, &copy).map(|_| ()))
                .is_ok();
            if kept {
                date_now(&copy);
            }
            s.damage = Some(Damage {
                lines: s.skipped,
                unread: false,
                kept,
            });
        }
        // Start clean: rewrite what was read (drops torn lines and dead items).
        s.compact()?;
        s.enforce_cap();
        Ok(s)
    }

    /// What was wrong with the file when it was opened, if anything.
    pub fn damage(&self) -> Option<Damage> {
        self.damage
    }

    /// Take in the lines of a spool file, skipping the damaged ones.
    fn read_back(&mut self, mut r: impl BufRead) -> std::io::Result<()> {
        let mut line = Vec::new();
        loop {
            line.clear();
            let n = (&mut r).take(MAX_SPOOL_LINE).read_until(b'\n', &mut line)?;
            if n == 0 {
                return Ok(());
            }
            self.file_bytes += n as u64;
            if !line.ends_with(b"\n") {
                // A torn last line, or a line too long to be a record.
                if n as u64 == MAX_SPOOL_LINE {
                    r.skip_until(b'\n')?;
                }
                self.skipped += 1;
                continue;
            }
            // A torn sector can leave NULs in front of a good line.
            let start = line.iter().position(|b| *b != 0).unwrap_or(line.len());
            match std::str::from_utf8(&line[start..]).map(str::trim_end) {
                // an empty line closes a half one; zeros alone are a loss
                Ok("") if start == 0 => {}
                Ok(text) if self.read_record(text, (line.len() - start) as u64) => {}
                _ => self.skipped += 1,
            }
        }
    }

    /// False for a line that is no record at all.
    fn read_record(&mut self, text: &str, bytes: u64) -> bool {
        if let Ok(a) = serde_json::from_str::<AckLine>(text) {
            for seq in a.ack {
                self.remove(seq);
            }
            self.settle_batch();
        } else if let Ok(p) = serde_json::from_str::<ParkLine>(text) {
            for seq in p.seqs {
                self.mark(seq, p.park);
            }
        } else if let Ok(r) = serde_json::from_str::<ShapesLine>(text) {
            self.shapes = r.shapes;
        } else if let Ok(b) = serde_json::from_str::<BatchLine>(text) {
            self.batch = Some((b.batch, b.seqs));
        } else if let Ok(l) = serde_json::from_str::<Line>(text) {
            if l.seq == u64::MAX || self.items.contains_key(&l.seq) {
                return true;
            }
            self.next_seq = self.next_seq.max(l.seq.saturating_add(1));
            self.insert(Item {
                seq: l.seq,
                sev: l.sev,
                kind: l.kind,
                shape: shape_name(l.kind, &l.body),
                body: l.body,
                bytes,
            });
        } else {
            return false;
        }
        true
    }

    fn insert(&mut self, it: Item) {
        self.live_bytes += it.bytes;
        if it.sev != Severity::Critical {
            self.order.insert((it.sev, true, it.seq));
        }
        self.items.insert(it.seq, it);
    }

    fn remove(&mut self, seq: u64) -> Option<Item> {
        let it = self.items.remove(&seq)?;
        self.live_bytes -= it.bytes;
        let parked = self.parked.remove(&seq);
        self.order.remove(&(it.sev, !parked, seq));
        Some(it)
    }

    /// Set or clear an item's parked mark, in memory.
    fn mark(&mut self, seq: u64, park: bool) {
        let Some(sev) = self.items.get(&seq).map(|i| i.sev) else {
            return;
        };
        if park {
            self.parked.insert(seq);
        } else {
            self.parked.remove(&seq);
        }
        if sev != Severity::Critical {
            self.order.remove(&(sev, park, seq));
            self.order.insert((sev, !park, seq));
        }
    }

    /// Park items (Kora refused them) or take them out again. A write that
    /// fails only costs the mark over a restart.
    pub fn set_parked(&mut self, seqs: &[u64], park: bool) {
        for seq in seqs {
            self.mark(*seq, park);
        }
        self.record(&ParkLine {
            seqs: seqs.to_vec(),
            park,
        });
    }

    fn record(&mut self, mark: &impl Serialize) {
        if let Ok(mut text) = serde_json::to_string(mark) {
            text.push('\n');
            let _ = self.append(&text);
            let _ = self.sync();
        }
    }

    /// The parked items, oldest first.
    pub fn parked(&self) -> impl Iterator<Item = &Item> {
        self.parked.iter().filter_map(|s| self.items.get(s))
    }

    /// Whether the spool has this item.
    pub fn holds(&self, seq: u64) -> bool {
        self.items.contains_key(&seq)
    }

    /// Whether this item is parked.
    pub fn is_parked(&self, seq: u64) -> bool {
        self.parked.contains(&seq)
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
            shape: shape_name(kind, &line.body),
            body: line.body,
            bytes,
        });
        self.enforce_cap();
        // The item is stored: a rewrite that fails must not be answered as
        // a failed push, or it would be pushed twice.
        if let Err(e) = self.maybe_compact() {
            eprintln!("tentacle: spool: {e}");
        }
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
            let before = f.metadata().map(|m| m.len());
            // Close a half line an earlier append left.
            let start = if self.torn { "\n" } else { "" };
            if let Err(e) = f
                .write_all(start.as_bytes())
                .and_then(|()| f.write_all(text.as_bytes()))
            {
                self.torn = !before.is_ok_and(|n| f.set_len(n).is_ok());
                return Err(format!("spool write: {}", e.kind()));
            }
            self.torn = false;
        }
        self.file_bytes += text.len() as u64;
        Ok(())
    }

    fn enforce_cap(&mut self) {
        while self.live_bytes > self.cap {
            let Some(&(_, _, seq)) = self.order.iter().next() else {
                // Only critical items left: keep them, up to the ceiling.
                break;
            };
            self.remove(seq);
            self.dropped += 1;
        }
        let hard = self.cap.saturating_mul(HARD_FACTOR);
        while self.live_bytes > hard {
            // Critical ones are all that is left: parked ones go first.
            let oldest = self.items.keys().next();
            let Some(&seq) = self.parked.first().or(oldest) else {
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

    /// The shape of a spooled item: its kind and its source.
    pub fn shape_of<'a>(&self, it: &'a Item) -> &'a str {
        if self.shapes.len() >= MAX_SHAPES && !self.shapes.contains_key(&it.shape) {
            return "other";
        }
        &it.shape
    }

    /// Where a shape stands.
    pub fn shape(&self, name: &str) -> Shape {
        self.shapes.get(name).copied().unwrap_or_default()
    }

    /// Whether any item of this shape is in the spool.
    pub fn has_shape(&self, name: &str) -> bool {
        self.items.values().any(|i| self.shape_of(i) == name)
    }

    /// The shapes whose items are held.
    pub fn held_shapes(&self) -> Vec<String> {
        self.shapes
            .iter()
            .filter(|(_, s)| s.held)
            .map(|(n, _)| n.clone())
            .collect()
    }

    /// Record where a shape stands. A write that fails only costs it over a
    /// restart.
    pub fn set_shape(&mut self, name: &str, shape: Shape) {
        if self.shape(name) == shape {
            return;
        }
        if shape == Shape::default() {
            self.shapes.remove(name);
        } else {
            self.shapes.insert(name.to_string(), shape);
        }
        self.record(&ShapesLine {
            shapes: self.shapes.clone(),
        });
    }

    /// Whether this item may go in a batch.
    pub fn open_to_send(&self, it: &Item) -> bool {
        !self.is_parked(it.seq)
            && (!self.shapes.values().any(|s| s.held) || !self.shape(self.shape_of(it)).held)
    }

    /// The oldest `n` items that may go in a batch.
    pub fn peek_open(&self, n: usize) -> Vec<&Item> {
        self.items
            .values()
            .filter(|i| self.open_to_send(i))
            .take(n)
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
        let _ = self.sync();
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
        if !self.parked.is_empty()
            && let Ok(t) = serde_json::to_string(&ParkLine {
                seqs: self.parked.iter().copied().collect(),
                park: true,
            })
        {
            out.extend_from_slice(t.as_bytes());
            out.push(b'\n');
        }
        if !self.shapes.is_empty()
            && let Ok(t) = serde_json::to_string(&ShapesLine {
                shapes: self.shapes.clone(),
            })
        {
            out.extend_from_slice(t.as_bytes());
            out.push(b'\n');
        }
        // The old handle is kept until the new file is in place, so that a
        // failed rewrite leaves `sync` something to flush.
        write_atomic(&path, &out, 0o600)?;
        self.file = None;
        self.torn = false;
        self.file_bytes = out.len() as u64;
        Ok(())
    }

    /// Flush and fsync the file. After a failed fsync the system may have
    /// thrown the written pages away, so the next call writes all of it
    /// again.
    pub fn sync(&mut self) -> Result<(), String> {
        if self.resync {
            self.compact()?;
            self.resync = false;
        } else if let Some(f) = self.file.as_mut()
            && let Err(e) = f.flush().and_then(|()| f.sync_data())
        {
            self.resync = true;
            return Err(format!("spool sync: {}", e.kind()));
        }
        Ok(())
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

#[cfg(test)]
mod prune_tests {
    use super::*;

    #[test]
    fn a_copy_dated_by_a_wrong_clock_still_goes_after_its_30_days() {
        let dir = std::env::temp_dir().join(format!("tentacle-prune-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let copy = dir.join(DAMAGED_FILE);
        std::fs::write(&copy, "x").unwrap();
        let now = SystemTime::now();
        date(&copy, now + Duration::from_secs(48 * 3600));
        prune_damaged(&dir, now);
        assert!(copy.exists(), "its days start now");
        prune_damaged(&dir, now + DAMAGED_KEPT + Duration::from_secs(60));
        assert!(!copy.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
