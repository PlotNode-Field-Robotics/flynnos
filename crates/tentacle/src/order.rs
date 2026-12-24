//! The number a Tentacle puts on what it says about a condition (FT-1785), so
//! that Kora can tell a message that was held back from a newer one without
//! trusting a clock. It is `<epoch>:<n>`: `n` only goes up, over restarts and
//! crashes too, and the epoch is new when the file that keeps `n` is gone.

use std::hash::{BuildHasher, RandomState};
use std::path::{Path, PathBuf};

use kora_core::wire::FIELD_ORDER;
use kora_core::{Event, Source};

use crate::util::write_atomic;

/// The file, in the state folder.
const FILE: &str = "said_order";
/// Numbers are reserved on disk this many at a time.
const BLOCK: u64 = 1000;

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
            Some((epoch.to_string(), n.parse::<u64>().ok()?))
        });
        let (epoch, next) = kept.unwrap_or_else(|| {
            let n = RandomState::new().hash_one(crate::util::now_ms());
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
    pub fn stamp(&mut self, e: &mut Event) {
        if !is_ordered(e) || e.fields.contains_key(FIELD_ORDER) {
            return;
        }
        if self.next >= self.reserved {
            let reserved = self.next.saturating_add(BLOCK);
            let text = format!("{} {reserved}\n", self.epoch);
            if write_atomic(&self.path, text.as_bytes(), 0o600).is_err() {
                return;
            }
            self.reserved = reserved;
        }
        e.fields
            .insert(FIELD_ORDER.into(), format!("{}:{}", self.epoch, self.next));
        self.next += 1;
    }
}
