//! The number a Tentacle puts on what it says about a condition (FT-1785), so
//! that Kora can tell a message that was held back from a newer one without
//! trusting a clock. It is `<epoch>:<n>`: `n` only goes up, over restarts and
//! crashes too, and the epoch is new when the file that keeps `n` is gone.
//!
//! `n` is never below the clock in milliseconds, so that a file put back from
//! an older copy (a restored image or snapshot) still goes past what was said.
//! A clock that is behind, or far wrong, only leaves `n` counting by one.

use std::hash::{BuildHasher, RandomState};
use std::path::{Path, PathBuf};

use kora_core::wire::{FIELD_ORDER, MAX_FIELDS};
use kora_core::{Event, Source};

use crate::util::{now_ms, write_durable};

/// The file, in the state folder.
const FILE: &str = "said_order";
/// Numbers are reserved on disk this many at a time: an hour of the clock,
/// so the file is written at most about hourly.
const BLOCK: u64 = 3_600_000;
/// No number or clock reading from here up is believed: far past any date,
/// and far below where counting could overflow.
const CEILING: u64 = 1 << 53;

/// Whether Kora keeps a state by events like this one: a condition, a
/// standing line, or a sample or check that ends one.
pub fn is_ordered(e: &Event) -> bool {
    ["condition", "standing"]
        .iter()
        .any(|f| e.fields.contains_key(*f))
        || (e.source == Source::Packages
            && ["check", "sample"]
                .iter()
                .any(|f| e.fields.contains_key(*f)))
}

/// The counter.
#[derive(Debug)]
pub struct Order {
    path: PathBuf,
    epoch: String,
    next: u64,
    /// Numbers below this are written down as used.
    reserved: u64,
}

impl Order {
    /// Read the counter in `dir`, or start a new epoch.
    pub fn open(dir: &Path) -> Order {
        let path = dir.join(FILE);
        let kept = std::fs::read_to_string(&path).ok().and_then(|t| {
            let (epoch, n) = t.trim().split_once(' ')?;
            let n = n.parse::<u64>().ok().filter(|n| *n < CEILING)?;
            Some((epoch.to_string(), n))
        });
        let (epoch, next) = kept.unwrap_or_else(|| {
            let n = RandomState::new().hash_one(now_ms());
            (format!("{:08x}", n & 0xffff_ffff), 0)
        });
        Order {
            path,
            epoch,
            next,
            reserved: next,
        }
    }

    /// Number `e`, if it is one Kora keeps a state by and has no number yet.
    /// None is put on while the file cannot be written: a number that could
    /// be used again is worse than none.
    /// An event with no room for another field gets none either.
    pub fn stamp(&mut self, e: &mut Event) {
        self.stamp_at(e, now_ms());
    }

    /// [`Order::stamp`] with the clock given.
    pub fn stamp_at(&mut self, e: &mut Event, clock_ms: i64) {
        if !is_ordered(e) || e.fields.contains_key(FIELD_ORDER) || e.fields.len() >= MAX_FIELDS {
            return;
        }
        let clock = u64::try_from(clock_ms).ok().filter(|t| *t < CEILING);
        let n = self.next.max(clock.unwrap_or(0));
        if n >= self.reserved {
            let reserved = n.saturating_add(BLOCK);
            let text = format!("{} {reserved}\n", self.epoch);
            if write_durable(&self.path, text.as_bytes(), 0o600).is_err() {
                return;
            }
            self.reserved = reserved;
        }
        e.fields
            .insert(FIELD_ORDER.into(), format!("{}:{n}", self.epoch));
        self.next = n.saturating_add(1);
    }
}
