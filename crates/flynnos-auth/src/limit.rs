//! Token buckets for rate limits, keyed by a string (grant id, source
//! address). Time is a monotonic millisecond count the caller supplies (from
//! `Instant`), so a wall-clock jump never refills or drains a bucket. The map
//! is bounded: past `max_keys`, the fullest buckets (the idle ones) go first.

use std::collections::HashMap;

#[derive(Clone, Copy, Debug)]
struct Bucket {
    tokens: f64,
    at: u64,
}

#[derive(Debug)]
pub struct Limiter {
    per_ms: f64,
    burst: f64,
    max_keys: usize,
    buckets: HashMap<String, Bucket>,
}

impl Limiter {
    /// `per_minute` steady rate, `burst` at most at once.
    pub fn new(per_minute: u32, burst: u32, max_keys: usize) -> Limiter {
        Limiter {
            per_ms: f64::from(per_minute) / 60_000.0,
            burst: f64::from(burst.max(1)),
            max_keys: max_keys.max(1),
            buckets: HashMap::new(),
        }
    }

    fn refill(&self, b: &mut Bucket, now: u64) {
        let dt = now.saturating_sub(b.at) as f64;
        b.tokens = (b.tokens + dt * self.per_ms).min(self.burst);
        b.at = b.at.max(now);
    }

    /// Take one token for `key`. `Err(seconds)` to wait when empty.
    pub fn take(&mut self, key: &str, now: u64) -> Result<(), u64> {
        if !self.buckets.contains_key(key) && self.buckets.len() >= self.max_keys {
            self.evict(now);
        }
        let mut b = *self.buckets.get(key).unwrap_or(&Bucket {
            tokens: self.burst,
            at: now,
        });
        self.refill(&mut b, now);
        let r = if b.tokens >= 1.0 {
            b.tokens -= 1.0;
            Ok(())
        } else if self.per_ms <= 0.0 {
            Err(60)
        } else {
            Err((((1.0 - b.tokens) / self.per_ms) / 1000.0).ceil().max(1.0) as u64)
        };
        self.buckets.insert(key.to_string(), b);
        r
    }

    /// Would `take` succeed? (Does not take.)
    pub fn would_allow(&self, key: &str, now: u64) -> bool {
        match self.buckets.get(key) {
            None => true,
            Some(b) => {
                let mut b = *b;
                self.refill(&mut b, now);
                b.tokens >= 1.0
            }
        }
    }

    fn evict(&mut self, now: u64) {
        let mut v: Vec<(String, f64)> = self
            .buckets
            .iter()
            .map(|(k, b)| {
                let mut b = *b;
                self.refill(&mut b, now);
                (k.clone(), b.tokens)
            })
            .collect();
        v.sort_by(|a, b| b.1.total_cmp(&a.1));
        for (k, _) in v.into_iter().take(self.max_keys / 2 + 1) {
            self.buckets.remove(&k);
        }
    }

    pub fn len(&self) -> usize {
        self.buckets.len()
    }

    pub fn is_empty(&self) -> bool {
        self.buckets.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn burst_then_steady() {
        let mut l = Limiter::new(60, 3, 100);
        for _ in 0..3 {
            assert!(l.take("a", 0).is_ok());
        }
        assert_eq!(l.take("a", 0), Err(1));
        assert!(l.take("b", 0).is_ok(), "keys are separate");
        assert!(!l.would_allow("a", 500));
        assert!(l.take("a", 1000).is_ok());
        assert!(l.take("a", 1000).is_err());
    }

    #[test]
    fn time_going_back_does_not_refill() {
        let mut l = Limiter::new(60, 1, 100);
        assert!(l.take("a", 10_000).is_ok());
        assert!(l.take("a", 0).is_err());
        assert!(l.take("a", 10_500).is_err());
        assert!(l.take("a", 11_000).is_ok());
    }

    #[test]
    fn bounded_keys() {
        let mut l = Limiter::new(60, 2, 10);
        for i in 0..100 {
            let _ = l.take(&format!("k{i}"), 0);
        }
        assert!(l.len() <= 10);
    }
}
