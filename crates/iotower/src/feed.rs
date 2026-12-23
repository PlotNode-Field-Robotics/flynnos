//! The pure core of the feed. Every call takes `now` (ms since 1970 UTC by
//! the bus clock), so behaviour is a function of its inputs.

use crate::entry::{Entry, Kind, Level, Record, Source};
use crate::redact::{MASK, Redactor, is_secret_key, redact_message};
use std::collections::{BTreeMap, VecDeque};

/// The knobs, with the defaults F-018 asks for (floor info).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// Entries kept in the ring.
    pub capacity: usize,
    /// Unacked pinned entries kept after they leave the ring.
    pub pinned_capacity: usize,
    /// An identical line within this long of the entry's first occurrence
    /// counts as a repeat (xN) instead of a new entry.
    pub dedupe_window_ms: i64,
    /// Token bucket per source: lines per second, and the burst it allows.
    pub rate_per_sec: u32,
    pub burst: u32,
    /// Lines below this level are not kept.
    pub floor: Level,
    /// Distinct sources tracked; more share one state under `iotower.overflow`.
    pub max_sources: usize,
    pub max_message_bytes: usize,
    pub max_fields: usize,
    pub max_field_bytes: usize,
    /// Bytes of message, fields and source kept in the ring, in total.
    pub max_bytes: usize,
    /// A source quiet this long (with a full bucket and no open notice) may
    /// be retired when `max_sources` is reached; its counts go to
    /// `iotower.retired`.
    pub idle_ms: i64,
    /// Ring places a source may hold, by exact source name (FT-1713): past
    /// its share it loses its own oldest entry, so a source that strangers
    /// can write to never scrolls the others out.
    pub source_caps: BTreeMap<String, usize>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            capacity: 5000,
            pinned_capacity: 500,
            dedupe_window_ms: 10_000,
            rate_per_sec: 50,
            burst: 200,
            floor: Level::Info,
            max_sources: 256,
            max_message_bytes: 2048,
            max_fields: 32,
            max_field_bytes: 512,
            max_bytes: 8 << 20,
            idle_ms: 3_600_000,
            source_caps: BTreeMap::new(),
        }
    }
}

/// What happened to one record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// A new entry.
    Added { seq: u64 },
    /// Folded into an existing entry, now shown as xcount.
    Repeated { seq: u64, count: u64 },
    /// Below the level floor; not kept.
    BelowFloor,
    /// The source's rate limit dropped it; `notice` is the visible
    /// "N lines dropped" entry (`new_notice` when this drop made it).
    Dropped { notice: u64, new_notice: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AckOutcome {
    Acked,
    AlreadyAcked,
    NotPinned,
    NotFound,
}

/// Which entries a query wants. Empty `sources` means every source.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    /// Source prefixes (`arcade` covers `arcade.power`).
    pub sources: Vec<String>,
    /// Only this level and louder.
    pub min_level: Option<Level>,
    /// Only pinned, unacked entries.
    pub unacked_only: bool,
    /// Case-insensitive text the message must contain.
    pub text: Option<String>,
}

impl Filter {
    pub fn matches(&self, e: &Entry) -> bool {
        (self.sources.is_empty() || self.sources.iter().any(|p| e.source.under(p)))
            && self.min_level.is_none_or(|l| e.level >= l)
            && (!self.unacked_only || e.unacked())
            && self
                .text
                .as_ref()
                .is_none_or(|t| e.message.to_lowercase().contains(&t.to_lowercase()))
    }
}

/// The answer to [`Feed::tail`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tail {
    /// Without `since`: the newest matching entries, oldest first.
    /// With `since`: entries changed after `since`, in the order they changed.
    pub entries: Vec<Entry>,
    /// Pass back as `since` to get what changes next.
    pub cursor: u64,
    /// More entries matched than `limit`.
    pub more: bool,
}

/// Counts for one source (lifetime, since the bus started).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SourceSummary {
    pub source: String,
    /// Lines kept, by level (repeats included), quietest first: trace,
    /// debug, info, warn, error.
    pub lines: [u64; 5],
    /// Lines the rate limit dropped.
    pub dropped: u64,
    /// Lines below the floor.
    pub below_floor: u64,
    /// Pinned entries not yet acked (retained ones).
    pub unacked: u64,
    /// Bus time of the latest line.
    pub last_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    pub cursor: u64,
    pub floor: Level,
    pub retained: usize,
    pub unacked: u64,
    /// Lines kept, by level, over all sources.
    pub lines: [u64; 5],
    pub dropped: u64,
    /// Entries that left the ring, and unacked pins lost past `pinned_capacity`.
    pub evicted: u64,
    pub pins_lost: u64,
    pub sources: Vec<SourceSummary>,
}

#[derive(Clone, Debug)]
struct SourceState {
    /// milli-tokens: one line costs 1000
    tokens: u64,
    refilled_ms: i64,
    /// the open "N lines dropped" entry, until a line gets through again
    notice: Option<u64>,
    /// the latest line entry, for dedupe
    last_line: Option<u64>,
    stats: SourceSummary,
}

/// The feed.
#[derive(Clone, Debug)]
pub struct Feed {
    cfg: Config,
    ring: VecDeque<Entry>,
    /// unacked pinned entries that left the ring, oldest first
    kept: VecDeque<Entry>,
    next_seq: u64,
    cursor: u64,
    states: BTreeMap<Source, SourceState>,
    /// per-prefix floors (longest prefix wins)
    floors: BTreeMap<String, Level>,
    evicted: u64,
    pins_lost: u64,
    /// approximate bytes held by the ring
    ring_bytes: usize,
    /// counts of sources retired while idle
    retired: SourceSummary,
    /// open private key blocks, per source
    redactor: Redactor,
}

const RETIRED: &str = "iotower.retired";

/// Text is cut to this many times its kept size before it is redacted.
const PRE_CUT: usize = 4;

/// Approximate bytes an entry holds.
fn esize(e: &Entry) -> usize {
    96 + e.message.len()
        + e.source.as_str().len()
        + e.fields
            .iter()
            .map(|(k, v)| k.len() + v.len() + 16)
            .sum::<usize>()
}

const OVERFLOW: &str = "iotower.overflow";
const MAX_FLOOR_OVERRIDES: usize = 64;

fn cut(s: &mut String, max: usize) {
    if s.len() > max {
        let mut i = max.saturating_sub('\u{2026}'.len_utf8());
        while !s.is_char_boundary(i) {
            i -= 1;
        }
        s.truncate(i);
        s.push('\u{2026}');
    }
}

/// Control characters (ANSI escapes and the like) become U+FFFD; tabs and
/// newlines stay.
fn clean_text(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_control() && c != '\n' && c != '\t' {
                '\u{FFFD}'
            } else {
                c
            }
        })
        .collect()
}

fn drop_message(n: u64) -> String {
    if n == 1 {
        "1 line dropped (rate limit)".into()
    } else {
        format!("{n} lines dropped (rate limit)")
    }
}

impl Feed {
    pub fn new(cfg: Config) -> Feed {
        Feed {
            cfg,
            ring: VecDeque::new(),
            kept: VecDeque::new(),
            next_seq: 1,
            cursor: 0,
            states: BTreeMap::new(),
            floors: BTreeMap::new(),
            evicted: 0,
            pins_lost: 0,
            ring_bytes: 0,
            redactor: Redactor::default(),
            retired: SourceSummary {
                source: RETIRED.into(),
                ..Default::default()
            },
        }
    }

    pub fn config(&self) -> &Config {
        &self.cfg
    }

    /// The cursor: bumped by every change.
    pub fn cursor(&self) -> u64 {
        self.cursor
    }

    pub fn floor(&self) -> Level {
        self.cfg.floor
    }

    pub fn set_floor(&mut self, l: Level) {
        self.cfg.floor = l;
    }

    /// A floor for one source prefix (`None` removes it). At most 64.
    pub fn set_source_floor(&mut self, prefix: &str, l: Option<Level>) -> bool {
        match l {
            None => {
                self.floors.remove(prefix);
                true
            }
            Some(l) => {
                if self.floors.len() >= MAX_FLOOR_OVERRIDES && !self.floors.contains_key(prefix) {
                    return false;
                }
                self.floors.insert(prefix.to_owned(), l);
                true
            }
        }
    }

    /// The floor for a source: the longest matching prefix, else the global one.
    pub fn floor_for(&self, s: &Source) -> Level {
        self.floors
            .iter()
            .filter(|(p, _)| s.under(p))
            .max_by_key(|(p, _)| p.len())
            .map_or(self.cfg.floor, |(_, l)| *l)
    }

    fn bump(&mut self) -> u64 {
        self.cursor += 1;
        self.cursor
    }

    fn state_key(&mut self, s: &Source, now: i64) -> Source {
        if !self.states.contains_key(s) && self.states.len() >= self.cfg.max_sources {
            self.retire_idle(now);
        }
        if self.states.contains_key(s) || self.states.len() < self.cfg.max_sources {
            s.clone()
        } else {
            Source::sanitize(OVERFLOW)
        }
    }

    /// Retire sources quiet for `idle_ms` with nothing pending: their counts
    /// move to `iotower.retired` and their slot is free again.
    fn retire_idle(&mut self, now: i64) {
        let full = u64::from(self.cfg.burst) * 1000;
        let rate = u64::from(self.cfg.rate_per_sec);
        let idle = self.cfg.idle_ms;
        let gone: Vec<Source> = self
            .states
            .iter()
            .filter(|(k, st)| {
                let refill = u64::try_from(now.saturating_sub(st.refilled_ms))
                    .unwrap_or(0)
                    .saturating_mul(rate);
                k.as_str() != OVERFLOW
                    && now.saturating_sub(st.stats.last_ms.max(st.refilled_ms)) >= idle
                    // a full bucket closes any rate-limit notice
                    && st.tokens.saturating_add(refill) >= full
            })
            .map(|(k, _)| k.clone())
            .collect();
        for k in gone {
            if let Some(st) = self.states.remove(&k) {
                let r = &mut self.retired;
                for (a, b) in r.lines.iter_mut().zip(st.stats.lines) {
                    *a += b;
                }
                r.dropped += st.stats.dropped;
                r.below_floor += st.stats.below_floor;
                r.last_ms = r.last_ms.max(st.stats.last_ms);
            }
        }
    }

    fn state(&mut self, key: &Source, now: i64) -> &mut SourceState {
        let full = u64::from(self.cfg.burst) * 1000;
        self.states
            .entry(key.clone())
            .or_insert_with(|| SourceState {
                tokens: full,
                refilled_ms: now,
                notice: None,
                last_line: None,
                stats: SourceSummary {
                    source: key.as_str().to_owned(),
                    ..Default::default()
                },
            })
    }

    /// Find a retained entry.
    pub fn get(&self, seq: u64) -> Option<&Entry> {
        let find = |q: &VecDeque<Entry>| q.binary_search_by_key(&seq, |e| e.seq).ok();
        find(&self.ring)
            .map(|i| &self.ring[i])
            .or_else(|| find(&self.kept).map(|i| &self.kept[i]))
    }

    fn get_mut(&mut self, seq: u64) -> Option<&mut Entry> {
        if let Ok(i) = self.ring.binary_search_by_key(&seq, |e| e.seq) {
            return self.ring.get_mut(i);
        }
        match self.kept.binary_search_by_key(&seq, |e| e.seq) {
            Ok(i) => self.kept.get_mut(i),
            Err(_) => None,
        }
    }

    /// Masks secrets and bounds sizes.
    fn sanitize(&mut self, mut r: Record) -> Record {
        // bound the work first: redaction runs on at most a few times the
        // kept size, then the result is cut to size
        let mut raw = std::mem::take(&mut r.message);
        cut(&mut raw, PRE_CUT * self.cfg.max_message_bytes);
        let mut msg = clean_text(&self.redactor.message(r.source.as_str(), &raw));
        cut(&mut msg, self.cfg.max_message_bytes);
        r.message = msg;
        let mut fields = BTreeMap::new();
        for (mut k, mut v) in std::mem::take(&mut r.fields) {
            if fields.len() >= self.cfg.max_fields {
                break;
            }
            cut(&mut k, 4096);
            cut(&mut v, PRE_CUT * self.cfg.max_field_bytes);
            let secret = is_secret_key(&k);
            let mut k = clean_text(&k);
            cut(&mut k, 64);
            let v = if secret {
                MASK.to_owned()
            } else {
                let mut v = clean_text(&redact_message(&v));
                cut(&mut v, self.cfg.max_field_bytes);
                v
            };
            fields.insert(k, v);
        }
        r.fields = fields;
        r
    }

    fn push(&mut self, mut e: Entry) {
        e.seq = self.next_seq;
        self.next_seq += 1;
        e.touched = self.bump();
        self.ring_bytes += esize(&e);
        let source = e.source.clone();
        self.ring.push_back(e);
        self.hold_to_cap(&source);
        while self.ring.len() > self.cfg.capacity.max(1)
            || (self.ring_bytes > self.cfg.max_bytes && self.ring.len() > 1)
        {
            let Some(old) = self.ring.pop_front() else {
                break;
            };
            self.retire(old);
        }
    }

    /// Drop the source's own oldest ring entry when it is over its share.
    fn hold_to_cap(&mut self, source: &Source) {
        let Some(&cap) = self.cfg.source_caps.get(source.as_str()) else {
            return;
        };
        let mut held = self
            .ring
            .iter()
            .enumerate()
            .filter(|x| x.1.source == *source);
        let Some((oldest, _)) = held.next() else {
            return;
        };
        if held.count() >= cap.max(1)
            && let Some(old) = self.ring.remove(oldest)
        {
            self.retire(old);
        }
    }

    /// Account for an entry that left the ring; an unacked pin is kept.
    fn retire(&mut self, old: Entry) {
        self.ring_bytes = self.ring_bytes.saturating_sub(esize(&old));
        self.evicted += 1;
        if old.unacked() {
            // `kept` stays in arrival order: a capped source's entry can
            // leave before an older one of another source
            let at = self.kept.partition_point(|k| k.seq < old.seq);
            self.kept.insert(at, old);
            while self.kept.len() > self.cfg.pinned_capacity {
                self.kept.pop_front();
                self.pins_lost += 1;
            }
        }
    }

    /// Take one record.
    pub fn ingest(&mut self, rec: Record, now: i64) -> Outcome {
        let rec = self.sanitize(rec);
        let key = self.state_key(&rec.source, now);
        if rec.level < self.floor_for(&rec.source) {
            self.state(&key, now).stats.below_floor += 1;
            return Outcome::BelowFloor;
        }
        let li = rec.level.index();

        // dedupe: identical to this source's latest line, inside the window
        let window = self.cfg.dedupe_window_ms;
        let last = self.state(&key, now).last_line;
        if let Some(seq) = last
            && let Some(e) = self.get(seq)
            && e.kind == Kind::Line
            && e.source == rec.source
            && e.level == rec.level
            && e.message == rec.message
            && e.fields == rec.fields
            && now.saturating_sub(e.first_ms) <= window
        {
            let t = self.bump();
            let e = self.get_mut(seq).expect("found above");
            e.count += 1;
            e.last_ms = now;
            e.touched = t;
            let count = e.count;
            let st = self.state(&key, now);
            st.stats.lines[li] += 1;
            st.stats.last_ms = now;
            return Outcome::Repeated { seq, count };
        }

        // rate limit: refill, then spend one token or drop
        let (rate, full) = (
            u64::from(self.cfg.rate_per_sec),
            u64::from(self.cfg.burst) * 1000,
        );
        let st = self.state(&key, now);
        let elapsed = u64::try_from(now.saturating_sub(st.refilled_ms)).unwrap_or(0);
        st.tokens = st
            .tokens
            .saturating_add(elapsed.saturating_mul(rate))
            .min(full);
        st.refilled_ms = st.refilled_ms.max(now);
        if st.tokens < 1000 {
            st.stats.dropped += 1;
            st.stats.last_ms = now;
            let open = st.notice;
            if let Some(n) = open {
                let t = self.bump();
                let in_ring = self.ring.front().is_some_and(|f| f.seq <= n);
                let before = self.get(n).map(esize);
                if let Some(e) = self.get_mut(n) {
                    let lines = match e.kind {
                        Kind::Dropped { lines } => lines + 1,
                        Kind::Line => 1,
                    };
                    e.kind = Kind::Dropped { lines };
                    e.message = drop_message(lines);
                    e.fields.insert("dropped".into(), lines.to_string());
                    e.count = 1;
                    e.last_ms = now;
                    e.touched = t;
                    if rec.level > e.level {
                        e.level = rec.level;
                    }
                    // a new dropped error pins the notice again, even if acked
                    if rec.level == Level::Error {
                        e.pinned = true;
                        e.acked = false;
                    }
                    let after = esize(e);
                    if in_ring && let Some(b) = before {
                        self.ring_bytes = (self.ring_bytes + after).saturating_sub(b);
                    }
                    return Outcome::Dropped {
                        notice: n,
                        new_notice: false,
                    };
                }
            }
            // a new notice: warn, or error when an error was dropped
            let level = rec.level.max(Level::Warn);
            let mut fields = BTreeMap::new();
            fields.insert("dropped".into(), "1".into());
            self.push(Entry {
                seq: 0,
                touched: 0,
                ts_ms: now,
                first_ms: now,
                last_ms: now,
                source: rec.source.clone(),
                level,
                message: drop_message(1),
                fields,
                count: 1,
                kind: Kind::Dropped { lines: 1 },
                pinned: level == Level::Error,
                acked: false,
            });
            let seq = self.next_seq - 1;
            self.state(&key, now).notice = Some(seq);
            return Outcome::Dropped {
                notice: seq,
                new_notice: true,
            };
        }
        st.tokens -= 1000;
        st.notice = None;
        st.stats.lines[li] += 1;
        st.stats.last_ms = now;

        self.push(Entry {
            seq: 0,
            touched: 0,
            ts_ms: rec.ts_ms.unwrap_or(now),
            first_ms: now,
            last_ms: now,
            pinned: rec.level == Level::Error,
            source: rec.source,
            level: rec.level,
            message: rec.message,
            fields: rec.fields,
            count: 1,
            kind: Kind::Line,
            acked: false,
        });
        let seq = self.next_seq - 1;
        self.state(&key, now).last_line = Some(seq);
        Outcome::Added { seq }
    }

    /// Ack a pinned entry: it leaves the pinned list.
    pub fn ack(&mut self, seq: u64) -> AckOutcome {
        let Some(e) = self.get(seq) else {
            return AckOutcome::NotFound;
        };
        if e.acked {
            return AckOutcome::AlreadyAcked;
        }
        if !e.pinned {
            return AckOutcome::NotPinned;
        }
        let t = self.bump();
        let e = self.get_mut(seq).expect("found above");
        e.acked = true;
        e.touched = t;
        // kept only for its pin: it may go now
        self.kept.retain(|e| e.unacked());
        AckOutcome::Acked
    }

    /// Ack every unacked entry the filter matches; returns how many.
    pub fn ack_all(&mut self, f: &Filter) -> usize {
        let seqs: Vec<u64> = self
            .iter()
            .filter(|e| e.unacked() && f.matches(e))
            .map(|e| e.seq)
            .collect();
        seqs.iter()
            .filter(|s| self.ack(**s) == AckOutcome::Acked)
            .count()
    }

    /// Pin any retained entry (it shows as unacked until acked).
    pub fn pin(&mut self, seq: u64) -> bool {
        let t = self.bump();
        match self.get_mut(seq) {
            Some(e) => {
                e.pinned = true;
                e.acked = false;
                e.touched = t;
                true
            }
            None => {
                self.cursor -= 1;
                false
            }
        }
    }

    /// Every retained entry, in arrival order.
    pub fn iter(&self) -> impl Iterator<Item = &Entry> {
        let (mut a, mut b) = (self.kept.iter().peekable(), self.ring.iter().peekable());
        std::iter::from_fn(move || match (a.peek(), b.peek()) {
            (Some(x), Some(y)) if x.seq < y.seq => a.next(),
            (Some(_), None) => a.next(),
            _ => b.next(),
        })
    }

    pub fn retained(&self) -> usize {
        self.ring.len() + self.kept.len()
    }

    /// Read the feed. `limit` is clamped to 1..=1000.
    pub fn tail(&self, f: &Filter, since: Option<u64>, limit: usize) -> Tail {
        let limit = limit.clamp(1, 1000);
        // a cursor from before a restart is ahead of this feed: start over
        let since = since.filter(|s| *s <= self.cursor);
        match since {
            None => {
                let all: Vec<&Entry> = self.iter().filter(|e| f.matches(e)).collect();
                let more = all.len() > limit;
                Tail {
                    entries: all[all.len().saturating_sub(limit)..]
                        .iter()
                        .map(|e| (*e).clone())
                        .collect(),
                    cursor: self.cursor,
                    more,
                }
            }
            Some(since) => {
                let mut ch: Vec<&Entry> = self
                    .iter()
                    .filter(|e| e.touched > since && f.matches(e))
                    .collect();
                ch.sort_by_key(|e| e.touched);
                let more = ch.len() > limit;
                ch.truncate(limit);
                let cursor = if more {
                    ch.last().map_or(since, |e| e.touched)
                } else {
                    self.cursor
                };
                Tail {
                    entries: ch.into_iter().cloned().collect(),
                    cursor,
                    more,
                }
            }
        }
    }

    /// How many retained entries match (changed after `since`, if given).
    pub fn count(&self, f: &Filter, since: Option<u64>) -> usize {
        let since = since.filter(|s| *s <= self.cursor);
        self.iter()
            .filter(|e| since.is_none_or(|s| e.touched > s) && f.matches(e))
            .count()
    }

    /// Counts per source and level, and what is unacked.
    pub fn summary(&self) -> Summary {
        // unacked by the entry's own source; entries whose source has no
        // state (overflow or retired) go to the overflow or retired row
        let mut by_src: BTreeMap<&str, u64> = BTreeMap::new();
        for e in self.iter().filter(|e| e.unacked()) {
            *by_src.entry(e.source.as_str()).or_default() += 1;
        }
        let total: u64 = by_src.values().sum();
        let mut rows: Vec<SourceSummary> = self
            .states
            .values()
            .map(|st| {
                let mut out = st.stats.clone();
                out.unacked = by_src.get(out.source.as_str()).copied().unwrap_or(0);
                out
            })
            .collect();
        let assigned: u64 = rows.iter().map(|r| r.unacked).sum();
        let mut retired = self.retired.clone();
        let busy = |r: &SourceSummary| r.lines.iter().sum::<u64>() + r.dropped + r.below_floor > 0;
        if let Some(o) = rows.iter_mut().find(|r| r.source == OVERFLOW) {
            o.unacked += total - assigned;
        } else {
            retired.unacked = total - assigned;
        }
        if busy(&retired) || retired.unacked > 0 {
            rows.push(retired);
        }
        let mut lines = [0u64; 5];
        let mut dropped = 0;
        for r in &rows {
            for (t, n) in lines.iter_mut().zip(r.lines) {
                *t += n;
            }
            dropped += r.dropped;
        }
        Summary {
            cursor: self.cursor,
            floor: self.cfg.floor,
            retained: self.retained(),
            unacked: total,
            lines,
            dropped,
            evicted: self.evicted,
            pins_lost: self.pins_lost,
            sources: rows,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(s: &str) -> Source {
        Source::new(s).unwrap()
    }
    fn rec(s: &str, l: Level, m: &str) -> Record {
        Record::new(src(s), l, m)
    }
    fn small() -> Config {
        Config {
            capacity: 10,
            pinned_capacity: 3,
            dedupe_window_ms: 1000,
            rate_per_sec: 2,
            burst: 3,
            ..Config::default()
        }
    }

    #[test]
    fn floor_defaults_to_info_and_can_be_set_per_source() {
        let mut f = Feed::new(Config::default());
        assert_eq!(f.floor(), Level::Info);
        assert_eq!(
            f.ingest(rec("usb", Level::Debug, "x"), 0),
            Outcome::BelowFloor
        );
        assert!(matches!(
            f.ingest(rec("usb", Level::Info, "x"), 0),
            Outcome::Added { .. }
        ));
        f.set_source_floor("arcade", Some(Level::Debug));
        f.set_source_floor("arcade.power", Some(Level::Error));
        assert!(matches!(
            f.ingest(rec("arcade.fan", Level::Debug, "d"), 0),
            Outcome::Added { .. }
        ));
        assert_eq!(
            f.ingest(rec("arcade.power", Level::Warn, "w"), 0),
            Outcome::BelowFloor
        );
        // `arcade` does not cover `arcadia`
        assert_eq!(
            f.ingest(rec("arcadia", Level::Debug, "d"), 0),
            Outcome::BelowFloor
        );
        f.set_source_floor("arcade", None);
        assert_eq!(
            f.ingest(rec("arcade.fan", Level::Debug, "d"), 0),
            Outcome::BelowFloor
        );
        f.set_floor(Level::Warn);
        assert_eq!(
            f.ingest(rec("mcp", Level::Info, "i"), 0),
            Outcome::BelowFloor
        );
        let s = f.summary();
        let usb = s.sources.iter().find(|s| s.source == "usb").unwrap();
        assert_eq!(usb.below_floor, 1);
        assert_eq!(usb.lines[Level::Info.index()], 1);
    }

    #[test]
    fn identical_repeats_fold_into_one_entry_within_the_window() {
        let mut f = Feed::new(small());
        let a = f.ingest(rec("usb", Level::Info, "hub reset"), 0);
        let Outcome::Added { seq } = a else { panic!() };
        assert_eq!(
            f.ingest(rec("usb", Level::Info, "hub reset"), 500),
            Outcome::Repeated { seq, count: 2 }
        );
        assert_eq!(
            f.ingest(rec("usb", Level::Info, "hub reset"), 1000),
            Outcome::Repeated { seq, count: 3 }
        );
        let e = f.get(seq).unwrap();
        assert_eq!((e.count, e.first_ms, e.last_ms), (3, 0, 1000));
        // past the window from the first: a new entry
        assert!(matches!(
            f.ingest(rec("usb", Level::Info, "hub reset"), 1001),
            Outcome::Added { .. }
        ));
        // repeats do not spend rate tokens: 3 burst, two used so far
        assert!(matches!(
            f.ingest(rec("usb", Level::Info, "other"), 1001),
            Outcome::Added { .. }
        ));
        // lines count every repeat
        assert_eq!(f.summary().lines[Level::Info.index()], 5);
    }

    #[test]
    fn only_exact_repeats_from_the_same_source_fold() {
        let mut f = Feed::new(Config::default());
        let base = rec("mcp", Level::Warn, "slow").field("tool", "find");
        f.ingest(base.clone(), 0);
        // different level, message, fields or source: new entries
        for r in [
            rec("mcp", Level::Error, "slow").field("tool", "find"),
            rec("mcp", Level::Warn, "slower").field("tool", "find"),
            rec("mcp", Level::Warn, "slow").field("tool", "get"),
            rec("tron", Level::Warn, "slow").field("tool", "find"),
        ] {
            assert!(matches!(f.ingest(r, 1), Outcome::Added { .. }));
        }
        // the same line again is not a repeat: another line came between
        assert!(matches!(f.ingest(base, 2), Outcome::Added { .. }));
        assert_eq!(f.retained(), 6);
    }

    #[test]
    fn rate_limit_drops_into_one_visible_notice_and_recovers() {
        let mut f = Feed::new(small()); // burst 3, 2 per second
        for i in 0..3 {
            assert!(matches!(
                f.ingest(rec("usb", Level::Info, &format!("l{i}")), 0),
                Outcome::Added { .. }
            ));
        }
        let Outcome::Dropped {
            notice,
            new_notice: true,
        } = f.ingest(rec("usb", Level::Info, "l3"), 0)
        else {
            panic!()
        };
        for i in 4..10 {
            assert_eq!(
                f.ingest(rec("usb", Level::Info, &format!("l{i}")), 0),
                Outcome::Dropped {
                    notice,
                    new_notice: false
                }
            );
        }
        let n = f.get(notice).unwrap();
        assert_eq!(n.kind, Kind::Dropped { lines: 7 });
        assert_eq!(n.message, "7 lines dropped (rate limit)");
        assert_eq!(n.level, Level::Warn);
        assert_eq!(n.fields["dropped"], "7");
        // other sources have their own bucket
        assert!(matches!(
            f.ingest(rec("mcp", Level::Info, "fine"), 0),
            Outcome::Added { .. }
        ));
        // half a second refills one token at 2/s: a line gets through and
        // closes the notice; the next drop opens a new one
        assert!(matches!(
            f.ingest(rec("usb", Level::Info, "back"), 500),
            Outcome::Added { .. }
        ));
        assert!(matches!(
            f.ingest(rec("usb", Level::Info, "again"), 500),
            Outcome::Dropped {
                new_notice: true,
                ..
            }
        ));
        let s = f.summary();
        assert_eq!(s.dropped, 8);
        let usb = s.sources.iter().find(|s| s.source == "usb").unwrap();
        assert_eq!(usb.dropped, 8);
        assert_eq!(usb.lines[Level::Info.index()], 4);
    }

    #[test]
    fn a_dropped_error_makes_the_notice_an_error_and_pins_it() {
        let mut f = Feed::new(Config {
            burst: 1,
            ..small()
        });
        f.ingest(rec("arcade.power", Level::Info, "ok"), 0);
        let Outcome::Dropped { notice, .. } = f.ingest(rec("arcade.power", Level::Info, "a"), 0)
        else {
            panic!()
        };
        assert!(!f.get(notice).unwrap().pinned);
        f.ingest(rec("arcade.power", Level::Error, "brownout"), 0);
        let n = f.get(notice).unwrap();
        assert_eq!((n.level, n.pinned), (Level::Error, true));
        assert_eq!(f.summary().unacked, 1);
    }

    #[test]
    fn errors_are_pinned_until_acked() {
        let mut f = Feed::new(Config::default());
        let Outcome::Added { seq: e1 } = f.ingest(rec("tron", Level::Error, "a"), 0) else {
            panic!()
        };
        let Outcome::Added { seq: w } = f.ingest(rec("tron", Level::Warn, "b"), 0) else {
            panic!()
        };
        let Outcome::Added { seq: e2 } = f.ingest(rec("usb", Level::Error, "c"), 0) else {
            panic!()
        };
        assert_eq!(f.summary().unacked, 2);
        let only = Filter {
            unacked_only: true,
            ..Filter::default()
        };
        let t = f.tail(&only, None, 10);
        assert_eq!(
            t.entries.iter().map(|e| e.seq).collect::<Vec<_>>(),
            [e1, e2]
        );
        assert_eq!(f.ack(w), AckOutcome::NotPinned);
        assert_eq!(f.ack(e1), AckOutcome::Acked);
        assert_eq!(f.ack(e1), AckOutcome::AlreadyAcked);
        assert_eq!(f.ack(999), AckOutcome::NotFound);
        assert_eq!(f.summary().unacked, 1);
        // pin any entry by hand
        assert!(f.pin(w));
        assert!(!f.pin(999));
        assert_eq!(f.summary().unacked, 2);
        let usb = Filter {
            sources: vec!["usb".into()],
            ..Filter::default()
        };
        assert_eq!(f.ack_all(&usb), 1);
        assert_eq!(f.ack_all(&Filter::default()), 1);
        assert_eq!(f.summary().unacked, 0);
    }

    #[test]
    fn arrival_order_holds_across_sources_and_source_times_are_kept() {
        let mut f = Feed::new(Config::default());
        f.ingest(rec("journal", Level::Info, "j1").at(900), 1000);
        f.ingest(rec("usb", Level::Info, "u1"), 1001);
        f.ingest(rec("journal", Level::Info, "j2").at(800), 1002);
        f.ingest(rec("mcp", Level::Info, "m1"), 1003);
        let t = f.tail(&Filter::default(), None, 10);
        let got: Vec<(&str, i64)> = t
            .entries
            .iter()
            .map(|e| (e.message.as_str(), e.ts_ms))
            .collect();
        assert_eq!(got, [("j1", 900), ("u1", 1001), ("j2", 800), ("m1", 1003)]);
        let seqs: Vec<u64> = t.entries.iter().map(|e| e.seq).collect();
        assert!(seqs.windows(2).all(|w| w[0] < w[1]));
        // per-source filter is by prefix
        let j = Filter {
            sources: vec!["journal".into()],
            ..Filter::default()
        };
        assert_eq!(f.tail(&j, None, 10).entries.len(), 2);
    }

    #[test]
    fn tail_without_since_is_the_newest_and_since_follows_changes() {
        let mut f = Feed::new(Config::default());
        for i in 0..5 {
            f.ingest(rec("usb", Level::Info, &format!("l{i}")), i);
        }
        let t = f.tail(&Filter::default(), None, 2);
        assert_eq!(
            t.entries
                .iter()
                .map(|e| e.message.as_str())
                .collect::<Vec<_>>(),
            ["l3", "l4"]
        );
        assert!(t.more);
        let c = t.cursor;
        assert!(f.tail(&Filter::default(), Some(c), 10).entries.is_empty());
        // a repeat of l4 and a new line: both come back, in change order
        f.ingest(rec("usb", Level::Info, "l4"), 10);
        f.ingest(rec("usb", Level::Info, "l5"), 10);
        let t2 = f.tail(&Filter::default(), Some(c), 10);
        assert_eq!(
            t2.entries
                .iter()
                .map(|e| (e.message.as_str(), e.count))
                .collect::<Vec<_>>(),
            [("l4", 2), ("l5", 1)]
        );
        assert!(!t2.more);
        // paging with since: the cursor stops at the last entry returned
        let p1 = f.tail(&Filter::default(), Some(0), 4);
        assert!(p1.more);
        let p2 = f.tail(&Filter::default(), Some(p1.cursor), 4);
        let mut all: Vec<u64> = p1
            .entries
            .iter()
            .chain(&p2.entries)
            .map(|e| e.seq)
            .collect();
        all.sort_unstable();
        assert_eq!(all, (1..=6).collect::<Vec<_>>());
        assert!(!p2.more);
        // limit is clamped
        assert_eq!(f.tail(&Filter::default(), None, 0).entries.len(), 1);
    }

    #[test]
    fn filters_by_level_and_text() {
        let mut f = Feed::new(Config::default());
        f.ingest(rec("usb", Level::Info, "Device Added"), 0);
        f.ingest(rec("usb", Level::Warn, "device slow"), 0);
        f.ingest(rec("usb", Level::Error, "gone"), 0);
        let warn = Filter {
            min_level: Some(Level::Warn),
            ..Filter::default()
        };
        assert_eq!(f.tail(&warn, None, 10).entries.len(), 2);
        let text = Filter {
            text: Some("DEVICE".into()),
            ..Filter::default()
        };
        assert_eq!(f.tail(&text, None, 10).entries.len(), 2);
    }

    #[test]
    fn the_ring_is_bounded_and_unacked_errors_outlive_it_up_to_a_bound() {
        let cfg = Config {
            capacity: 4,
            pinned_capacity: 2,
            rate_per_sec: 1000,
            burst: 1000,
            ..Config::default()
        };
        let mut f = Feed::new(cfg);
        let mut errs = Vec::new();
        for i in 0..3 {
            if let Outcome::Added { seq } = f.ingest(rec("tron", Level::Error, &format!("e{i}")), 0)
            {
                errs.push(seq);
            }
        }
        for i in 0..20 {
            f.ingest(rec("usb", Level::Info, &format!("l{i}")), 0);
        }
        // 4 in the ring plus the 2 newest unacked errors; the oldest pin is lost
        assert_eq!(f.retained(), 6);
        let s = f.summary();
        assert_eq!((s.pins_lost, s.unacked, s.evicted), (1, 2, 19));
        assert!(f.get(errs[0]).is_none());
        // kept errors still come back in order, first
        let t = f.tail(&Filter::default(), None, 100);
        assert_eq!(t.entries[0].seq, errs[1]);
        assert_eq!(t.entries[1].seq, errs[2]);
        // an ack lets a kept error go
        assert_eq!(f.ack(errs[1]), AckOutcome::Acked);
        assert_eq!(f.retained(), 5);
        // lines remember all, retention does not
        assert_eq!(s.lines[Level::Info.index()], 20);
    }

    #[test]
    fn messages_and_fields_are_masked_and_bounded() {
        let cfg = Config {
            max_message_bytes: 16,
            max_fields: 2,
            max_field_bytes: 8,
            ..Config::default()
        };
        let mut f = Feed::new(cfg);
        let r = rec("mcp", Level::Info, "Bearer abcdefghijklmnop more text here")
            .field("api_token", "s3cr3t")
            .field("b", "0123456789abcdef")
            .field("c", "dropped");
        let Outcome::Added { seq } = f.ingest(r, 0) else {
            panic!()
        };
        let e = f.get(seq).unwrap();
        assert!(e.message.len() <= 16, "{}", e.message);
        assert!(!e.message.contains("abcdef"));
        assert!(e.message.ends_with('\u{2026}'));
        assert_eq!(e.fields.len(), 2);
        assert_eq!(e.fields["api_token"], MASK);
        assert!(e.fields["b"].len() <= 8);
        // ANSI escapes do not reach the feed
        let Outcome::Added { seq } = f.ingest(rec("mcp", Level::Info, "\u{1b}[31mred"), 0) else {
            panic!()
        };
        assert!(!f.get(seq).unwrap().message.contains('\u{1b}'));
    }

    #[test]
    fn too_many_sources_share_one_overflow_state() {
        let mut f = Feed::new(Config {
            max_sources: 2,
            ..Config::default()
        });
        for s in ["a", "b", "c", "d"] {
            f.ingest(rec(s, Level::Error, "x"), 0);
        }
        let s = f.summary();
        let names: Vec<&str> = s.sources.iter().map(|s| s.source.as_str()).collect();
        assert_eq!(names, ["a", "b", "iotower.overflow"]);
        assert_eq!(s.sources[2].lines[Level::Error.index()], 2);
        assert_eq!(s.sources[2].unacked, 2);
        // entries keep their own source
        assert!(f.iter().any(|e| e.source.as_str() == "d"));
    }

    #[test]
    fn source_names() {
        assert!(Source::new("arcade.power").is_ok());
        assert!(Source::new("plugin.tickets-2").is_ok());
        for bad in ["", "Arcade", "a..b", ".a", "a b", "a.b.c.d.e.f.g"] {
            assert!(Source::new(bad).is_err(), "{bad}");
        }
        assert_eq!(Source::sanitize("Getty@tty1").as_str(), "getty-tty1");
        assert_eq!(Source::sanitize("..").as_str(), "unknown");
        assert_eq!(Source::sanitize(&"x".repeat(100)).as_str().len(), 64);
        let p = src("plugin");
        assert_eq!(p.child("my.plugin").as_str(), "plugin.my-plugin");
        assert_eq!(src("arcade.power").top(), "arcade");
        assert!(src("arcade.power").under("arcade"));
        assert!(!src("arcadia").under("arcade"));
        assert!(src("x").under(""));
    }

    #[test]
    fn level_names_round_trip_and_order() {
        for l in Level::ALL {
            assert_eq!(Level::parse(l.as_str()), Some(l));
        }
        assert!(Level::Error > Level::Warn && Level::Info > Level::Debug);
        assert_eq!(Level::parse("loud"), None);
    }
    #[test]
    fn an_acked_drop_notice_pins_again_when_another_error_is_dropped() {
        let mut f = Feed::new(Config {
            burst: 1,
            ..small()
        });
        f.ingest(rec("arcade.power", Level::Info, "ok"), 0);
        let Outcome::Dropped { notice, .. } = f.ingest(rec("arcade.power", Level::Error, "e1"), 0)
        else {
            panic!()
        };
        assert_eq!(f.ack(notice), AckOutcome::Acked);
        assert_eq!(f.summary().unacked, 0);
        f.ingest(rec("arcade.power", Level::Error, "e2"), 0);
        let n = f.get(notice).unwrap();
        assert!(n.unacked());
        assert_eq!(n.kind, Kind::Dropped { lines: 2 });
        assert_eq!(f.summary().unacked, 1);
    }

    #[test]
    fn idle_sources_retire_and_free_their_slot() {
        let mut f = Feed::new(Config {
            max_sources: 2,
            idle_ms: 1000,
            ..Config::default()
        });
        f.ingest(rec("a", Level::Info, "x"), 0);
        f.ingest(rec("b", Level::Error, "y"), 0);
        // not idle yet: c overflows
        f.ingest(rec("c", Level::Info, "z"), 500);
        let names = |f: &Feed| {
            f.summary()
                .sources
                .iter()
                .map(|s| s.source.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&f), ["a", "b", "iotower.overflow"]);
        // a and b are quiet past idle_ms: d gets a slot of its own
        f.ingest(rec("d", Level::Info, "w"), 5000);
        let s = f.summary();
        assert!(names(&f).contains(&"d".to_string()), "{:?}", names(&f));
        let retired = s
            .sources
            .iter()
            .find(|r| r.source == "iotower.retired")
            .unwrap();
        assert_eq!(retired.lines[Level::Info.index()], 1);
        assert_eq!(retired.lines[Level::Error.index()], 1);
        // b's unacked error is still counted
        assert_eq!(s.unacked, 1);
        assert_eq!(s.lines.iter().sum::<u64>(), 4);
    }

    #[test]
    fn a_capped_source_loses_only_its_own_oldest_and_kept_stays_in_order() {
        let mut f = Feed::new(Config {
            capacity: 6,
            rate_per_sec: 1000,
            burst: 1000,
            source_caps: [("noisy".to_string(), 2)].into(),
            ..Config::default()
        });
        f.ingest(rec("tron", Level::Error, "old"), 0);
        for i in 0..4 {
            f.ingest(rec("noisy", Level::Error, &format!("n{i}")), 0);
        }
        let held = f.ring.iter().filter(|e| e.source.as_str() == "noisy");
        assert_eq!(held.count(), 2);
        for i in 0..5 {
            f.ingest(rec("usb", Level::Info, &format!("u{i}")), 0);
        }
        // noisy errors left the ring before the older one did: every unacked
        // error is still there, in arrival order, and found by its number
        let t = f.tail(&Filter::default(), None, 100);
        let seqs: Vec<u64> = t.entries.iter().map(|e| e.seq).collect();
        assert!(seqs.windows(2).all(|w| w[0] < w[1]), "{seqs:?}");
        assert!(seqs.iter().all(|s| f.get(*s).is_some()));
        assert_eq!(f.summary().unacked, 5);
    }

    #[test]
    fn the_ring_has_a_byte_cap() {
        let mut f = Feed::new(Config {
            max_bytes: 4000,
            rate_per_sec: 1000,
            burst: 1000,
            ..Config::default()
        });
        for i in 0..50 {
            f.ingest(
                rec("usb", Level::Info, &format!("{i} {}", "x".repeat(500))),
                0,
            );
        }
        assert!(f.retained() < 10, "{}", f.retained());
        assert!(f.summary().evicted > 40);
    }

    #[test]
    fn a_cursor_from_before_a_restart_starts_over_and_count_has_no_limit() {
        let mut f = Feed::new(Config {
            rate_per_sec: 10_000,
            burst: 10_000,
            ..Config::default()
        });
        for i in 0..1500 {
            f.ingest(rec("usb", Level::Info, &i.to_string()), 0);
        }
        assert_eq!(f.count(&Filter::default(), None), 1500);
        assert_eq!(f.count(&Filter::default(), Some(1400)), 100);
        // a cursor past this feed's: treated as no cursor
        let t = f.tail(&Filter::default(), Some(999_999), 5);
        assert_eq!(t.entries.last().unwrap().message, "1499");
        assert_eq!(f.count(&Filter::default(), Some(999_999)), 1500);
    }

    #[test]
    fn a_secret_key_longer_than_the_key_cap_is_still_masked() {
        let mut f = Feed::new(Config::default());
        let key = format!("{}_password", "x".repeat(80));
        let Outcome::Added { seq } =
            f.ingest(rec("mcp", Level::Info, "m").field(key, "hunter2"), 0)
        else {
            panic!()
        };
        let e = f.get(seq).unwrap();
        assert!(e.fields.values().all(|v| v == MASK), "{:?}", e.fields);
    }
    #[test]
    fn a_source_with_a_drop_notice_retires_once_its_bucket_refills() {
        let mut f = Feed::new(Config {
            max_sources: 1,
            idle_ms: 1000,
            burst: 1,
            rate_per_sec: 1,
            ..Config::default()
        });
        f.ingest(rec("a", Level::Info, "x"), 0);
        assert!(matches!(
            f.ingest(rec("a", Level::Info, "y"), 0),
            Outcome::Dropped { .. }
        ));
        f.ingest(rec("b", Level::Info, "z"), 10_000);
        let names: Vec<String> = f.summary().sources.into_iter().map(|s| s.source).collect();
        assert!(names.contains(&"b".to_string()), "{names:?}");
        assert!(!names.contains(&"a".to_string()), "{names:?}");
    }

    #[test]
    fn huge_text_is_cut_before_it_is_redacted() {
        let mut f = Feed::new(Config {
            max_message_bytes: 100,
            ..Config::default()
        });
        let big = format!("password={} {}", "S".repeat(50), "x".repeat(1_000_000));
        let Outcome::Added { seq } = f.ingest(rec("mcp", Level::Info, &big), 0) else {
            panic!()
        };
        let e = f.get(seq).unwrap();
        assert!(e.message.len() <= 100);
        assert!(!e.message.contains("SSSS"), "{}", e.message);
    }
}
