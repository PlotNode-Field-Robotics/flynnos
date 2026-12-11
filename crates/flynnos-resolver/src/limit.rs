//! Per-source rate limiting: one token bucket per source address.
//!
//! A source over its rate gets no answer at all (silence cannot be turned
//! into a reflection). The table is capped, so a flood from spoofed
//! addresses cannot grow memory: when it is full, idle entries are dropped
//! first, and any new source after that shares one overflow bucket.

use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{Duration, Instant};

/// Most distinct sources tracked at once.
pub const MAX_SOURCES: usize = 4096;

#[derive(Debug, Clone, Copy)]
struct Bucket {
    tokens: f64,
    last: Instant,
}

#[derive(Debug)]
pub struct RateLimiter {
    rate: f64,
    burst: f64,
    max_sources: usize,
    buckets: HashMap<IpAddr, Bucket>,
    overflow: Option<Bucket>,
}

/// IPv6 sources count by their /64 (one host can use any address in it);
/// an IPv4-mapped address counts as its IPv4 address.
fn key(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => {
                let mut o = v6.octets();
                o[8..].fill(0);
                IpAddr::V6(o.into())
            }
        },
        v4 => v4,
    }
}

impl RateLimiter {
    /// `rate_per_s` queries a second, with room for a burst of `burst`.
    pub fn new(rate_per_s: u32, burst: u32) -> RateLimiter {
        RateLimiter::with_capacity(rate_per_s, burst, MAX_SOURCES)
    }

    pub fn with_capacity(rate_per_s: u32, burst: u32, max_sources: usize) -> RateLimiter {
        RateLimiter {
            rate: f64::from(rate_per_s.max(1)),
            burst: f64::from(burst.max(1)),
            max_sources: max_sources.max(1),
            buckets: HashMap::new(),
            overflow: None,
        }
    }

    /// Sources tracked right now.
    pub fn tracked(&self) -> usize {
        self.buckets.len()
    }

    fn take(rate: f64, burst: f64, b: &mut Bucket, now: Instant) -> bool {
        let dt = now.saturating_duration_since(b.last).as_secs_f64();
        b.tokens = (b.tokens + dt * rate).min(burst);
        b.last = now;
        if b.tokens >= 1.0 {
            b.tokens -= 1.0;
            true
        } else {
            false
        }
    }

    /// Whether the query from `ip` at `now` is within its rate.
    pub fn allow(&mut self, ip: IpAddr, now: Instant) -> bool {
        let (rate, burst) = (self.rate, self.burst);
        let k = key(ip);
        if !self.buckets.contains_key(&k) && self.buckets.len() >= self.max_sources {
            // a bucket idle long enough to be full again carries no state
            let idle = Duration::from_secs_f64(burst / rate);
            self.buckets
                .retain(|_, b| now.saturating_duration_since(b.last) < idle);
            if self.buckets.len() >= self.max_sources {
                let b = self.overflow.get_or_insert(Bucket {
                    tokens: burst,
                    last: now,
                });
                return Self::take(rate, burst, b, now);
            }
        }
        let b = self.buckets.entry(k).or_insert(Bucket {
            tokens: burst,
            last: now,
        });
        Self::take(rate, burst, b, now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn a_source_gets_its_burst_then_its_rate() {
        let mut l = RateLimiter::new(10, 5);
        let t0 = Instant::now();
        let a = ip("192.0.2.1");
        assert!((0..5).all(|_| l.allow(a, t0)));
        assert!(!l.allow(a, t0), "burst spent");
        // 100 ms later one token is back
        let t1 = t0 + Duration::from_millis(100);
        assert!(l.allow(a, t1));
        assert!(!l.allow(a, t1));
        // a long pause refills to the burst, not beyond
        let t2 = t1 + Duration::from_secs(60);
        assert!((0..5).all(|_| l.allow(a, t2)));
        assert!(!l.allow(a, t2));
    }

    #[test]
    fn sources_do_not_share_a_bucket() {
        let mut l = RateLimiter::new(1, 1);
        let t = Instant::now();
        assert!(l.allow(ip("192.0.2.1"), t));
        assert!(!l.allow(ip("192.0.2.1"), t));
        assert!(l.allow(ip("192.0.2.2"), t));
    }

    #[test]
    fn ipv6_counts_by_64_and_mapped_v4_by_its_v4() {
        let mut l = RateLimiter::new(1, 1);
        let t = Instant::now();
        assert!(l.allow(ip("2001:db8::1"), t));
        assert!(!l.allow(ip("2001:db8::2"), t), "same /64");
        assert!(l.allow(ip("2001:db8:0:1::1"), t), "another /64");
        assert!(l.allow(ip("192.0.2.9"), t));
        assert!(!l.allow(ip("::ffff:192.0.2.9"), t), "the same host");
    }

    #[test]
    fn the_table_is_capped_and_a_flood_shares_one_bucket() {
        let mut l = RateLimiter::with_capacity(1, 2, 4);
        let t = Instant::now();
        for i in 0..4u8 {
            assert!(l.allow(ip(&format!("192.0.2.{i}")), t));
        }
        assert_eq!(l.tracked(), 4);
        // a fifth, sixth... source at the same instant: nothing is idle yet,
        // so they share the overflow bucket (burst 2)
        let allowed = (10..30u8)
            .filter(|i| l.allow(ip(&format!("198.51.100.{i}")), t))
            .count();
        assert_eq!(allowed, 2);
        assert_eq!(l.tracked(), 4, "memory did not grow");
        // known sources are still served from their own buckets
        assert!(l.allow(ip("192.0.2.0"), t));
        // later the idle entries are dropped and a new source gets in
        let later = t + Duration::from_secs(10);
        assert!(l.allow(ip("198.51.100.99"), later));
        assert!(l.tracked() <= 4);
    }
}
