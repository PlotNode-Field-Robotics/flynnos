//! The staggered polling schedule. Pure: the caller passes the time.
//!
//! Each metric has an interval and a phase. A metric is due at every
//! `k * every + phase`; metrics that share an interval get different phases so
//! the expensive ones (commands, statvfs) do not land on the same tick. The
//! first call after creation makes every metric due, so the first snapshot is
//! complete.

use crate::model::Metric;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub metric: Metric,
    pub every_ms: u64,
    pub phase_ms: u64,
    next_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Schedule {
    entries: Vec<Entry>,
}

impl Default for Schedule {
    /// The intervals the System panel needs: fast for the sparklines, slow
    /// for what rarely changes or costs a command.
    fn default() -> Self {
        Schedule::new(&[
            (Metric::Cpu, 2_000, 0),
            (Metric::Memory, 5_000, 1_000),
            (Metric::Temp, 5_000, 3_000),
            (Metric::Power, 10_000, 7_000),
            (Metric::Disk, 30_000, 11_000),
            (Metric::Net, 15_000, 4_000),
            (Metric::Uptime, 60_000, 13_000),
            (Metric::FailedUnits, 60_000, 29_000),
            (Metric::Clock, 60_000, 43_000),
            (Metric::Os, 3_600_000, 17_000),
            (Metric::TopProcs, 5_000, 4_000),
            (Metric::Updates, 10_000, 23_000),
            (Metric::Backup, 300_000, 31_000),
            (Metric::ServiceLimits, 10_000, 8_000),
        ])
    }
}

impl Schedule {
    /// `(metric, every_ms, phase_ms)`. A zero interval is raised to 1 ms; the
    /// phase is taken modulo the interval.
    pub fn new(spec: &[(Metric, u64, u64)]) -> Self {
        Schedule {
            entries: spec
                .iter()
                .map(|&(metric, every, phase)| {
                    let every_ms = every.max(1);
                    Entry {
                        metric,
                        every_ms,
                        phase_ms: phase % every_ms,
                        next_ms: None,
                    }
                })
                .collect(),
        }
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The first slot of `e` strictly after `now`.
    fn slot_after(e: &Entry, now: u64) -> u64 {
        if now < e.phase_ms {
            return e.phase_ms;
        }
        let k = (now - e.phase_ms) / e.every_ms + 1;
        e.phase_ms.saturating_add(k.saturating_mul(e.every_ms))
    }

    /// The metrics due at `now`, in schedule order, and move each to its next
    /// slot. A metric that missed several slots (a long pause) is due once.
    /// Time going backwards re-anchors the metric rather than stalling it.
    pub fn due(&mut self, now_ms: u64) -> Vec<Metric> {
        let mut out = Vec::new();
        for e in &mut self.entries {
            let due = match e.next_ms {
                None => true,
                Some(n) => now_ms >= n || n > Self::slot_after(e, now_ms),
            };
            if due {
                out.push(e.metric);
                e.next_ms = Some(Self::slot_after(e, now_ms));
            }
        }
        out
    }

    /// The earliest time anything is due (None before the first `due`, when
    /// everything is due at once).
    pub fn next_due(&self) -> Option<u64> {
        self.entries.iter().map(|e| e.next_ms).min().flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_call_collects_everything() {
        let mut s = Schedule::default();
        assert_eq!(s.next_due(), None);
        assert_eq!(s.due(123_456), Metric::ALL.to_vec());
        assert!(s.due(123_456).is_empty());
    }

    #[test]
    fn staggered_slots() {
        let mut s = Schedule::new(&[(Metric::Cpu, 1000, 0), (Metric::Memory, 1000, 500)]);
        s.due(0);
        assert_eq!(s.next_due(), Some(500));
        assert!(s.due(499).is_empty());
        assert_eq!(s.due(500), [Metric::Memory]);
        assert_eq!(s.due(1000), [Metric::Cpu]);
        assert_eq!(s.due(1700), [Metric::Memory]);
        // A long pause: each is due once, then back on its own slots.
        assert_eq!(s.due(10_250), [Metric::Cpu, Metric::Memory]);
        assert_eq!(s.due(10_500), [Metric::Memory]);
        assert_eq!(s.due(11_000), [Metric::Cpu]);
    }

    #[test]
    fn default_spreads_the_slow_metrics() {
        // Over an hour of 1 s ticks, no tick collects more than three metrics
        // and the per-metric counts match their intervals.
        let mut s = Schedule::default();
        s.due(0);
        let mut counts = std::collections::BTreeMap::new();
        let mut worst = 0;
        for t in 1..=3600 {
            let d = s.due(t * 1000);
            worst = worst.max(d.len());
            for m in d {
                *counts.entry(m).or_insert(0) += 1;
            }
        }
        assert!(worst <= 3, "{worst} metrics on one tick");
        assert_eq!(counts[&Metric::Cpu], 1800);
        assert_eq!(counts[&Metric::Memory], 720);
        assert_eq!(counts[&Metric::Disk], 120);
        assert_eq!(counts[&Metric::FailedUnits], 60);
        assert_eq!(counts[&Metric::Os], 1);
        assert_eq!(counts[&Metric::TopProcs], 720);
        assert_eq!(
            counts[&Metric::Updates],
            360,
            "cheap: it only reads shared state"
        );
        assert_eq!(counts[&Metric::Backup], 12);
        assert_eq!(counts[&Metric::ServiceLimits], 360);
    }

    #[test]
    fn clock_going_back_reanchors() {
        let mut s = Schedule::new(&[(Metric::Cpu, 1000, 0)]);
        s.due(100_000);
        assert!(s.due(100_500).is_empty());
        // The clock steps back an hour: due now, then every second from there.
        assert_eq!(s.due(50_000), [Metric::Cpu]);
        assert!(s.due(50_400).is_empty());
        assert_eq!(s.due(51_000), [Metric::Cpu]);
    }
}
