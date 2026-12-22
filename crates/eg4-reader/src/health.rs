//! A per-device health level: the "Up" status.
//!
//! The F-046 plugin health levels are not in this repository yet, so this is the
//! simple three-level shape they are expected to take: up, degraded, down.
//! The clock is passed in, so the rules are plain functions of time.

use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    /// Reachable and the live data is fresh. Only now are values shown as live.
    Up,
    /// Answered recently but not fresh (a few missed polls).
    Degraded,
    /// No data for a long time, or never.
    Down,
}

impl Health {
    pub fn as_str(self) -> &'static str {
        match self {
            Health::Up => "up",
            Health::Degraded => "degraded",
            Health::Down => "down",
        }
    }
}

/// How long without data before Degraded turns into Down.
pub const DOWN_AFTER: Duration = Duration::from_secs(300);

/// This many failed polls in a row end Up, however long the poll interval is.
pub const FAILED_POLLS: u32 = 3;

#[derive(Debug)]
pub struct HealthTracker {
    poll: Duration,
    last_ok: Option<Instant>,
    errors: u32,
}

impl HealthTracker {
    pub fn new(poll: Duration) -> Self {
        HealthTracker {
            poll,
            last_ok: None,
            errors: 0,
        }
    }

    pub fn ok(&mut self, now: Instant) {
        self.last_ok = Some(now);
        self.errors = 0;
    }

    pub fn error(&mut self) {
        self.errors = self.errors.saturating_add(1);
    }

    pub fn consecutive_errors(&self) -> u32 {
        self.errors
    }

    /// Fresh means a good read within three polls (and at least 15 s), and
    /// fewer than [`FAILED_POLLS`] failed polls since.
    pub fn level(&self, now: Instant) -> Health {
        let Some(t) = self.last_ok else {
            return Health::Down;
        };
        let age = now.saturating_duration_since(t);
        let fresh = (self.poll * 3).max(Duration::from_secs(15));
        if age <= fresh && self.errors < FAILED_POLLS {
            Health::Up
        } else if age <= DOWN_AFTER {
            Health::Degraded
        } else {
            Health::Down
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels() {
        let t0 = Instant::now();
        let mut h = HealthTracker::new(Duration::from_secs(5));
        assert_eq!(h.level(t0), Health::Down, "never read");
        h.ok(t0);
        assert_eq!(h.level(t0), Health::Up);
        assert_eq!(h.level(t0 + Duration::from_secs(15)), Health::Up);
        assert_eq!(h.level(t0 + Duration::from_secs(16)), Health::Degraded);
        assert_eq!(h.level(t0 + Duration::from_secs(300)), Health::Degraded);
        assert_eq!(h.level(t0 + Duration::from_secs(301)), Health::Down);
        h.error();
        h.error();
        assert_eq!(h.consecutive_errors(), 2);
        h.ok(t0 + Duration::from_secs(400));
        assert_eq!(h.consecutive_errors(), 0);
    }

    #[test]
    fn slow_polls_widen_the_fresh_window() {
        let t0 = Instant::now();
        let mut h = HealthTracker::new(Duration::from_secs(30));
        h.ok(t0);
        assert_eq!(h.level(t0 + Duration::from_secs(90)), Health::Up);
        assert_eq!(h.level(t0 + Duration::from_secs(91)), Health::Degraded);
    }

    #[test]
    fn three_failed_polls_in_a_row_end_up_even_with_a_long_poll_interval() {
        let t0 = Instant::now();
        let mut h = HealthTracker::new(Duration::from_secs(3600));
        h.ok(t0);
        h.error();
        h.error();
        assert_eq!(h.level(t0 + Duration::from_secs(120)), Health::Up);
        h.error();
        assert_eq!(h.level(t0 + Duration::from_secs(180)), Health::Degraded);
    }

    #[test]
    fn names() {
        assert_eq!(Health::Up.as_str(), "up");
        assert_eq!(Health::Degraded.as_str(), "degraded");
        assert_eq!(Health::Down.as_str(), "down");
    }
}
