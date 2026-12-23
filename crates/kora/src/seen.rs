//! The batch ids already taken (idempotency), kept by the day they came in
//! so that the oldest day goes first, never all of them at once (FT-1569).
//! The key is `device/batch id`: a batch sent again with a new send time is
//! still the same batch.

use std::collections::{BTreeMap, HashSet};

#[derive(Debug)]
pub(crate) struct SeenBatches {
    days: BTreeMap<i64, HashSet<String>>,
    len: usize,
    cap: usize,
}

impl SeenBatches {
    pub(crate) fn new(days: BTreeMap<i64, HashSet<String>>, cap: usize) -> SeenBatches {
        let len = days.values().map(HashSet::len).sum();
        SeenBatches { days, len, cap }
    }

    pub(crate) fn contains(&self, key: &str) -> bool {
        self.days.values().any(|d| d.contains(key))
    }

    /// Remember `key` under `day`, dropping days before `keep_from`, then
    /// whole days from the oldest while over the cap. Today is never
    /// dropped: when it alone fills the cap, the new id is left out.
    pub(crate) fn insert(&mut self, day: i64, keep_from: i64, key: String) {
        while let Some((&oldest, set)) = self.days.first_key_value() {
            if oldest >= day || (oldest >= keep_from && self.len < self.cap) {
                break;
            }
            self.len -= set.len();
            self.days.remove(&oldest);
        }
        if self.len < self.cap && self.days.entry(day).or_default().insert(key) {
            self.len += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cap_drops_the_oldest_day_only() {
        let mut s = SeenBatches::new(BTreeMap::new(), 4);
        for (day, id) in [(1, "a"), (1, "b"), (2, "c"), (2, "d")] {
            s.insert(day, 0, id.into());
        }
        s.insert(3, 0, "e".into());
        assert!(!s.contains("a") && !s.contains("b"), "the oldest day went");
        assert!(s.contains("c") && s.contains("d") && s.contains("e"));
        // days past the keep window go too
        s.insert(5, 3, "f".into());
        assert!(!s.contains("c") && s.contains("e") && s.contains("f"));
        // today alone over the cap: what is known stays known
        let mut s = SeenBatches::new(BTreeMap::new(), 2);
        for id in ["a", "b", "c"] {
            s.insert(1, 0, id.into());
        }
        assert!(s.contains("a") && s.contains("b") && !s.contains("c"));
    }
}
