//! The values a source returns and the latest snapshot the collector keeps.

use crate::limits::ServiceLimits;
use crate::throttle::Throttle;

/// What the schedule polls. Each metric has its own interval and phase so
/// they do not all fire on the same tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Metric {
    Cpu,
    Memory,
    Temp,
    Power,
    Disk,
    Net,
    Uptime,
    FailedUnits,
    Clock,
    Os,
    TopProcs,
    Updates,
    Backup,
    ServiceLimits,
}

impl Metric {
    pub const ALL: [Metric; 14] = [
        Metric::Cpu,
        Metric::Memory,
        Metric::Temp,
        Metric::Power,
        Metric::Disk,
        Metric::Net,
        Metric::Uptime,
        Metric::FailedUnits,
        Metric::Clock,
        Metric::Os,
        Metric::TopProcs,
        Metric::Updates,
        Metric::Backup,
        Metric::ServiceLimits,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Metric::Cpu => "cpu",
            Metric::Memory => "memory",
            Metric::Temp => "temp",
            Metric::Power => "power",
            Metric::Disk => "disk",
            Metric::Net => "net",
            Metric::Uptime => "uptime",
            Metric::FailedUnits => "failed_units",
            Metric::Clock => "clock",
            Metric::Os => "os",
            Metric::TopProcs => "top_processes",
            Metric::Updates => "updates",
            Metric::Backup => "backup",
            Metric::ServiceLimits => "service_limits",
        }
    }
}

/// Cumulative CPU time counters (any unit, as long as both are the same).
/// The busy share between two samples is the CPU percentage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct CpuTimes {
    pub busy: u64,
    pub total: u64,
}

impl CpuTimes {
    /// Busy percentage between `prev` and `self`, or None if no time passed
    /// or the counters went backwards (a reset).
    pub fn pct_since(&self, prev: &CpuTimes) -> Option<f64> {
        let dt = self.total.checked_sub(prev.total)?;
        let db = self.busy.checked_sub(prev.busy)?;
        if dt == 0 || db > dt {
            return None;
        }
        Some(db as f64 * 100.0 / dt as f64)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Memory {
    pub total_bytes: u64,
    pub used_bytes: u64,
}

impl Memory {
    pub fn pct(&self) -> Option<f64> {
        pct(self.used_bytes, self.total_bytes)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Disk {
    pub path: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
    /// Space an unprivileged user can still write (what `df` shows as Avail).
    pub avail_bytes: u64,
}

impl Disk {
    /// Used share as `df` computes it: used / (used + avail).
    pub fn pct(&self) -> Option<f64> {
        pct(
            self.used_bytes,
            self.used_bytes.saturating_add(self.avail_bytes),
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct OsInfo {
    /// e.g. "Debian GNU/Linux 13 (trixie)" or "macOS 26.1".
    pub name: Option<String>,
    pub kernel: Option<String>,
    pub arch: String,
}

/// A network interface and whether its link is up. Names only: no addresses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetIf {
    pub name: String,
    pub up: bool,
}

/// One process as the System panel shows it. The name is the kernel's short
/// command name (`comm`), never the command line, so no argument, path or
/// secret can leave with it.
#[derive(Clone, Debug, PartialEq)]
pub struct ProcRow {
    pub name: String,
    /// Share of one core since the last sample (100 = one full core).
    pub cpu_pct: f64,
    pub rss_bytes: u64,
}

/// The busiest processes now: by CPU and by memory.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TopProcs {
    pub by_cpu: Vec<ProcRow>,
    pub by_mem: Vec<ProcRow>,
    /// Processes seen in this sample.
    pub total: u32,
}

/// The newest Sea backup file: its name's date and its modified time. Never
/// a path and never the file's contents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Backup {
    /// `YYYY-MM-DD` from the file name, `None` when the folder has no backup.
    pub date: Option<String>,
    /// When the file was written (ms since the epoch).
    pub modified_ms: Option<u64>,
}

/// The latest value of every metric (None until first collected, or where the
/// platform does not provide it), and when each was last collected.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub cpu_pct: Option<f64>,
    pub load: Option<[f64; 3]>,
    pub memory: Option<Memory>,
    pub disk: Option<Disk>,
    pub temp_c: Option<f64>,
    pub power: Option<Throttle>,
    pub uptime_s: Option<u64>,
    pub os: Option<OsInfo>,
    pub net: Option<Vec<NetIf>>,
    pub failed_units: Option<Vec<String>>,
    pub clock_synced: Option<bool>,
    pub top: Option<TopProcs>,
    /// Packages the OS says it could upgrade.
    pub updates: Option<u32>,
    pub backup: Option<Backup>,
    pub service_limits: Option<ServiceLimits>,
}

pub(crate) fn pct(part: u64, whole: u64) -> Option<f64> {
    (whole > 0).then(|| part as f64 * 100.0 / whole as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_pct_between_samples() {
        let a = CpuTimes {
            busy: 100,
            total: 1000,
        };
        let b = CpuTimes {
            busy: 125,
            total: 1100,
        };
        assert_eq!(b.pct_since(&a), Some(25.0));
        assert_eq!(a.pct_since(&a), None, "no time passed");
        assert_eq!(a.pct_since(&b), None, "counters went backwards");
    }

    #[test]
    fn disk_pct_like_df() {
        let d = Disk {
            path: "/".into(),
            total_bytes: 100,
            used_bytes: 60,
            avail_bytes: 35,
        };
        let p = d.pct().unwrap();
        assert!((p - 63.157).abs() < 0.01);
        assert_eq!(
            Memory {
                total_bytes: 0,
                used_bytes: 0
            }
            .pct(),
            None
        );
    }

    #[test]
    fn metric_names_unique() {
        let mut n: Vec<_> = Metric::ALL.iter().map(|m| m.name()).collect();
        n.sort();
        n.dedup();
        assert_eq!(n.len(), Metric::ALL.len());
    }
}
