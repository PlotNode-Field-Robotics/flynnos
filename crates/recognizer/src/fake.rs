//! The virtual ARCADE twin: a [`Source`] with scripted values for tests, CI
//! and UI work on a machine that is not the box. All values are synthetic.
//!
//! The script is a list of [`Frame`]s; each collector tick moves to the next
//! frame (wrapping). CPU counters are accumulated so the collector's
//! "busy since the last sample" arithmetic sees exactly the scripted
//! percentage when CPU is sampled every tick.

use crate::limits::{Limit, ServiceLimits};
use crate::model::{Backup, CpuTimes, Disk, Memory, NetIf, OsInfo, ProcRow, TopProcs};
use crate::source::Source;
use crate::throttle::Throttle;

/// What changes from tick to tick.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub cpu_pct: f64,
    pub mem_used_bytes: u64,
    pub temp_c: f64,
    /// `vcgencmd get_throttled` bits.
    pub throttle_raw: u32,
    pub failed_units: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct FakeSource {
    pub frames: Vec<Frame>,
    pub mem_total_bytes: u64,
    pub disk: Disk,
    pub os: OsInfo,
    pub net: Vec<NetIf>,
    pub load: [f64; 3],
    pub clock_synced: bool,
    /// Packages the OS could upgrade (`None`: not collected here).
    pub updates: Option<u32>,
    /// The processes shown by `top_processes`.
    pub top: Option<TopProcs>,
    /// The newest backup's date and its age in hours at each tick.
    pub backup: Option<(String, u64)>,
    /// The service's own limits (`None`: not collected here).
    pub limits: Option<ServiceLimits>,
    /// Uptime at the first tick.
    pub uptime_at_start_s: u64,
    idx: usize,
    started_ms: Option<u64>,
    now_ms: u64,
    cpu: CpuTimes,
}

const GIB: u64 = 1024 * 1024 * 1024;
/// Counter units per tick for the scripted CPU times.
const TICK_UNITS: u64 = 10_000;

fn proc_row(name: &str, cpu_pct: f64, rss_mib: u64) -> ProcRow {
    ProcRow {
        name: name.into(),
        cpu_pct,
        rss_bytes: rss_mib * 1024 * 1024,
    }
}

impl FakeSource {
    /// A source that plays `frames` with neutral static values.
    pub fn new(frames: Vec<Frame>) -> Self {
        assert!(!frames.is_empty(), "a fake source needs at least one frame");
        FakeSource {
            frames,
            mem_total_bytes: 8 * GIB,
            disk: Disk {
                path: "/".into(),
                total_bytes: 64 * GIB,
                used_bytes: 38 * GIB,
                avail_bytes: 23 * GIB,
            },
            os: OsInfo {
                name: Some("Pi OS 13 (sample)".into()),
                kernel: Some("6.12.0-sample".into()),
                arch: "aarch64".into(),
            },
            net: vec![
                NetIf {
                    name: "eth0".into(),
                    up: true,
                },
                NetIf {
                    name: "wlan0".into(),
                    up: true,
                },
            ],
            load: [0.42, 0.37, 0.31],
            clock_synced: true,
            updates: Some(7),
            top: Some(TopProcs {
                by_cpu: vec![
                    proc_row("flynnos-mcp", 12.4, 180),
                    proc_row("gridd", 4.1, 96),
                    proc_row("sshd", 0.6, 12),
                ],
                by_mem: vec![
                    proc_row("flynnos-mcp", 12.4, 180),
                    proc_row("gridd", 4.1, 96),
                    proc_row("systemd-journal", 0.0, 44),
                ],
                total: 143,
            }),
            backup: Some(("2026-12-05".into(), 14)),
            limits: Some(ServiceLimits {
                tasks_current: Some(39),
                tasks_max: Some(Limit::At(256)),
                memory_current: Some(GIB / 4),
                memory_high: Some(Limit::NoLimit),
                memory_max: Some(Limit::At(GIB * 3 / 4)),
                memory_inactive_file: Some(GIB / 16),
                memory_process: None,
                memory_enforced: Some(true),
            }),
            uptime_at_start_s: 12 * 86_400 + 4 * 3_600,
            idx: 0,
            started_ms: None,
            now_ms: 0,
            cpu: CpuTimes::default(),
        }
    }

    /// The ARCADE twin from the main-view mockup: a Pi on arm64 with 8 GB,
    /// a quiet CPU, a warm SoC, and an under-voltage that happened since boot
    /// but is not happening now.
    pub fn arcade() -> Self {
        let cpu = [12.0, 18.0, 23.0, 31.0, 27.0, 23.0, 15.0, 9.0, 14.0, 23.0];
        let frames = cpu
            .iter()
            .enumerate()
            .map(|(i, &c)| Frame {
                cpu_pct: c,
                mem_used_bytes: (33 * GIB + (i as u64 % 3) * GIB / 10) / 10,
                temp_c: 55.0 + (i % 4) as f64,
                throttle_raw: 0x5_0000,
                failed_units: Vec::new(),
            })
            .collect();
        FakeSource::new(frames)
    }

    fn frame(&self) -> &Frame {
        &self.frames[self.idx % self.frames.len()]
    }
}

impl Source for FakeSource {
    fn kind(&self) -> &'static str {
        "fake"
    }

    fn begin(&mut self, now_ms: u64) {
        match self.started_ms {
            None => self.started_ms = Some(now_ms),
            Some(_) => self.idx = (self.idx + 1) % self.frames.len(),
        }
        self.now_ms = now_ms;
        let busy = (self.frame().cpu_pct.clamp(0.0, 100.0) * TICK_UNITS as f64 / 100.0) as u64;
        self.cpu.total += TICK_UNITS;
        self.cpu.busy += busy;
    }

    fn cpu_times(&mut self) -> Option<CpuTimes> {
        Some(self.cpu)
    }

    fn load(&mut self) -> Option<[f64; 3]> {
        Some(self.load)
    }

    fn memory(&mut self) -> Option<Memory> {
        Some(Memory {
            total_bytes: self.mem_total_bytes,
            used_bytes: self.frame().mem_used_bytes.min(self.mem_total_bytes),
        })
    }

    fn disk(&mut self) -> Option<Disk> {
        Some(self.disk.clone())
    }

    fn temp_c(&mut self) -> Option<f64> {
        Some(self.frame().temp_c)
    }

    fn power(&mut self) -> Option<Throttle> {
        Some(Throttle::decode(self.frame().throttle_raw))
    }

    fn uptime_s(&mut self) -> Option<u64> {
        let since = self
            .now_ms
            .saturating_sub(self.started_ms.unwrap_or(self.now_ms))
            / 1000;
        Some(self.uptime_at_start_s + since)
    }

    fn os(&mut self) -> Option<OsInfo> {
        Some(self.os.clone())
    }

    fn net(&mut self) -> Option<Vec<NetIf>> {
        Some(self.net.clone())
    }

    fn failed_units(&mut self) -> Option<Vec<String>> {
        Some(self.frame().failed_units.clone())
    }

    fn clock_synced(&mut self) -> Option<bool> {
        Some(self.clock_synced)
    }

    fn top_processes(&mut self) -> Option<TopProcs> {
        self.top.clone()
    }

    fn updates(&mut self) -> Option<u32> {
        self.updates
    }

    fn service_limits(&mut self) -> Option<ServiceLimits> {
        self.limits
    }

    fn backup(&mut self) -> Option<Backup> {
        self.backup.as_ref().map(|(date, hours)| Backup {
            date: Some(date.clone()),
            modified_ms: Some(self.now_ms.saturating_sub(hours * 3_600_000)),
        })
    }
}
