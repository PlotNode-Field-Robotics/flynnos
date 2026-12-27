//! How old a command is, by a clock that goes on while the host is suspended.
//!
//! `Instant` stands still during a suspend on Linux, so a command queued across
//! one would look fresh. The second reading is `/proc/uptime`: the kernel's
//! boot-time clock, which counts suspend and which setting the wall clock does
//! not move. No unsafe code and no dependency. The age is the larger of the
//! two. On Linux a clock that cannot be read makes the age unbounded, so the
//! command is refused. Elsewhere (bench use; the add-on is Linux) only
//! `Instant` is used.
//!
//! The age starts when this program reads the message. A command that waited in
//! the broker or in an unread MQTT socket is stamped then, so it looks fresh.

use std::time::{Duration, Instant};

/// Time since the host started, suspend included.
pub fn boot_time() -> Option<Duration> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    parse_uptime(&std::fs::read_to_string("/proc/uptime").ok()?)
}

fn parse_uptime(text: &str) -> Option<Duration> {
    let secs: f64 = text.split_whitespace().next()?.parse().ok()?;
    Duration::try_from_secs_f64(secs).ok()
}

/// The age from both clocks: `mono` elapsed on `Instant`, and the boot clock's
/// readings at the start and now.
pub fn age(mono: Duration, then: Option<Duration>, now: Option<Duration>) -> Duration {
    match (then, now) {
        (Some(a), Some(b)) => mono.max(b.saturating_sub(a)),
        (None, None) if !cfg!(target_os = "linux") => mono,
        _ => Duration::MAX,
    }
}

/// A point in time on both clocks.
#[derive(Clone, Copy, Debug)]
pub struct Stamp {
    mono: Instant,
    boot: Option<Duration>,
}

impl Stamp {
    pub fn now() -> Stamp {
        Instant::now().into()
    }

    /// How long ago this was, at `now`.
    pub fn age(&self, now: Instant) -> Duration {
        age(
            now.saturating_duration_since(self.mono),
            self.boot,
            boot_time(),
        )
    }

    /// True once this point has passed, on either clock.
    pub fn passed(&self) -> bool {
        match (self.boot, boot_time()) {
            (Some(at), Some(now)) => now > at || Instant::now() > self.mono,
            (None, None) if !cfg!(target_os = "linux") => Instant::now() > self.mono,
            _ => true,
        }
    }
}

#[cfg(test)]
impl Stamp {
    /// As one taken before a suspend: `Instant` says now, the boot clock not.
    pub(crate) fn before_suspend() -> Stamp {
        Stamp {
            mono: Instant::now(),
            boot: Some(Duration::ZERO),
        }
    }
}

/// `mono` is now or earlier; the boot clock is read now.
impl From<Instant> for Stamp {
    fn from(mono: Instant) -> Stamp {
        Stamp {
            mono,
            boot: boot_time(),
        }
    }
}

impl std::ops::Add<Duration> for Stamp {
    type Output = Stamp;
    fn add(self, d: Duration) -> Stamp {
        Stamp {
            mono: self.mono + d,
            boot: self.boot.map(|b| b.saturating_add(d)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_spent_suspended_counts() {
        let s = Duration::from_secs;
        // 1 s awake, an hour suspended.
        assert_eq!(age(s(1), Some(s(100)), Some(s(3701))), s(3601));
        // A boot clock that reads coarser or earlier never lowers the age.
        assert_eq!(age(s(7), Some(s(100)), Some(s(106))), s(7));
        assert_eq!(age(s(7), Some(s(100)), Some(s(90))), s(7));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_clock_that_cannot_be_read_makes_the_command_old() {
        let s = Duration::from_secs;
        assert_eq!(age(s(0), None, Some(s(1))), Duration::MAX);
        assert_eq!(age(s(0), Some(s(1)), None), Duration::MAX);
        assert_eq!(age(s(0), None, None), Duration::MAX);
        assert!(boot_time().is_some_and(|t| t > s(0)));
        assert_eq!(
            parse_uptime("12.50 3.00\n"),
            Some(Duration::from_millis(12_500))
        );
        assert_eq!(parse_uptime("-1 0"), None);
        assert_eq!(parse_uptime(""), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_deadline_passes_while_suspended() {
        let mut d = Stamp::now() + Duration::from_secs(3600);
        assert!(!d.passed());
        // As after a suspend: `Instant` has not moved, the boot clock is past it.
        d.boot = Some(Duration::ZERO);
        assert!(d.passed());
    }
}
