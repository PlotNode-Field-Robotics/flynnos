//! One hash a day of each day file kept beside the ledger (lane 5D): the
//! journal of refusals and advice, and the read log.
//!
//! Like a setting (`settings.rs`), it is a journal-only batch: no item record
//! and no new record type, only the engine record
//! `{"day_hash":{"day":"2026-01-02","file":"journal","sha256":"…","lines":7}}`
//! and the seal. A day and file that already have one get no second one, and
//! that is read from the ledger, so a restart does not write it again.

use crate::Tron;
use crate::principal::Principal;
use flynnos_items::model::View;
use flynnos_items::store::Failure;
use serde_json::{Value, json};

/// The receipt key.
pub const DAY_HASH_KEY: &str = "day_hash";

/// The agent the service writes the hash as.
pub const DAY_HASH_AGENT: &str = "flynnosd";

/// The files that may be hashed.
pub const DAY_HASH_FILES: [&str; 2] = ["journal", "reads"];

/// One day file's hash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DayHash {
    /// `YYYY-MM-DD` (UTC).
    pub day: String,
    /// One of [`DAY_HASH_FILES`].
    pub file: String,
    /// 64 lowercase hex digits.
    pub sha256: String,
    pub lines: u64,
}

impl DayHash {
    fn well_formed(&self) -> bool {
        let day = self.day.len() == 10
            && self.day.bytes().enumerate().all(|(i, b)| match i {
                4 | 7 => b == b'-',
                _ => b.is_ascii_digit(),
            });
        let sha = self.sha256.len() == 64
            && self
                .sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        day && sha && DAY_HASH_FILES.contains(&self.file.as_str())
    }
}

fn find(v: &View, day: &str, file: &str) -> Option<DayHash> {
    v.journal.values().rev().find_map(|j| {
        let h = j.blob.get(DAY_HASH_KEY)?;
        let text = |k: &str| h.get(k).and_then(Value::as_str);
        (text("day") == Some(day) && text("file") == Some(file)).then(|| DayHash {
            day: day.to_owned(),
            file: file.to_owned(),
            sha256: text("sha256").unwrap_or_default().to_owned(),
            lines: h.get("lines").and_then(Value::as_u64).unwrap_or(0),
        })
    })
}

impl<S: disc::Store> Tron<S>
where
    S::Error: std::fmt::Debug,
{
    /// The hash on record for `day`'s `file`.
    pub fn day_hash(&self, day: &str, file: &str) -> Option<DayHash> {
        self.reader.read(|v, _| find(v, day, file))
    }

    /// Record a day file's hash. `Ok(None)`: that day and file already have
    /// one, and nothing was written. Otherwise the write's journal number.
    pub fn record_day_hash(&self, h: &DayHash) -> Result<Option<u64>, Failure> {
        if !h.well_formed() {
            return Err(Failure {
                code: "invalid_argument",
                message: "not a day hash".into(),
                ..Default::default()
            });
        }
        // one at a time with the other journal-only writes
        let _one = self.settings.lock().unwrap_or_else(|e| e.into_inner());
        if self.day_hash(&h.day, &h.file).is_some() {
            return Ok(None);
        }
        let who = Principal::cli(DAY_HASH_AGENT, "day-hash");
        let blob = json!({
            DAY_HASH_KEY: {"day": h.day, "file": h.file, "sha256": h.sha256, "lines": h.lines},
        });
        let c = self
            .writer
            .journal_only(&who.actor(), &self.stamp(&who), blob)?;
        Ok(Some(c.no))
    }
}
