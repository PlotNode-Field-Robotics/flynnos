//! The collector: a source, a schedule, the latest snapshot and the history
//! rings. `tick(now_ms)` is the only thing that reads the source, and the
//! time is always passed in, so tests drive it with a fake clock.

use crate::COMPONENT;
use crate::model::{CpuTimes, Metric, Snapshot};
use crate::ring::Ring;
use crate::schedule::Schedule;
use crate::source::{Source, platform_source};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// Samples kept per sparkline. At the default intervals that is two minutes
/// of CPU and five of memory and temperature.
pub const HISTORY: usize = 60;

/// What the System panel shows that this collector does not gather yet
/// (other components own them or they come later). Listed in the output so a
/// reader knows they are missing on purpose.
pub const NOT_COLLECTED: [&str; 6] = [
    "updates",
    "top_processes",
    "devices",
    "knowledge",
    "last_backup",
    "plugins",
];

pub struct Collector {
    source: Box<dyn Source>,
    schedule: Schedule,
    snap: Snapshot,
    prev_cpu: Option<CpuTimes>,
    cpu_hist: Ring<f64>,
    mem_hist: Ring<f64>,
    temp_hist: Ring<f64>,
    collected_ms: BTreeMap<Metric, u64>,
    last_tick_ms: Option<u64>,
}

impl Collector {
    pub fn new(source: Box<dyn Source>, schedule: Schedule) -> Self {
        Collector {
            source,
            schedule,
            snap: Snapshot::default(),
            prev_cpu: None,
            cpu_hist: Ring::new(HISTORY),
            mem_hist: Ring::new(HISTORY),
            temp_hist: Ring::new(HISTORY),
            collected_ms: BTreeMap::new(),
            last_tick_ms: None,
        }
    }

    pub fn source_kind(&self) -> &'static str {
        self.source.kind()
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.snap
    }

    pub fn cpu_history(&self) -> Vec<f64> {
        self.cpu_hist.to_vec()
    }

    pub fn mem_history(&self) -> Vec<f64> {
        self.mem_hist.to_vec()
    }

    pub fn temp_history(&self) -> Vec<f64> {
        self.temp_hist.to_vec()
    }

    /// Collect whatever is due at `now_ms`. Returns the metrics collected.
    pub fn tick(&mut self, now_ms: u64) -> Vec<Metric> {
        let due = self.schedule.due(now_ms);
        if due.is_empty() {
            return due;
        }
        self.source.begin(now_ms);
        self.last_tick_ms = Some(now_ms);
        for &m in &due {
            self.collect(m);
            self.collected_ms.insert(m, now_ms);
        }
        due
    }

    fn collect(&mut self, m: Metric) {
        let s = &mut self.source;
        match m {
            Metric::Cpu => {
                let now = s.cpu_times();
                self.snap.cpu_pct = match (now, self.prev_cpu) {
                    (Some(n), Some(p)) => n.pct_since(&p),
                    _ => None,
                };
                if now.is_some() {
                    self.prev_cpu = now;
                }
                if let Some(p) = self.snap.cpu_pct {
                    self.cpu_hist.push(p);
                }
                self.snap.load = s.load();
            }
            Metric::Memory => {
                self.snap.memory = s.memory();
                if let Some(p) = self.snap.memory.and_then(|m| m.pct()) {
                    self.mem_hist.push(p);
                }
            }
            Metric::Temp => {
                self.snap.temp_c = s.temp_c();
                if let Some(t) = self.snap.temp_c {
                    self.temp_hist.push(t);
                }
            }
            Metric::Power => self.snap.power = s.power(),
            Metric::Disk => self.snap.disk = s.disk(),
            Metric::Net => self.snap.net = s.net(),
            Metric::Uptime => self.snap.uptime_s = s.uptime_s(),
            Metric::FailedUnits => self.snap.failed_units = s.failed_units(),
            Metric::Clock => self.snap.clock_synced = s.clock_synced(),
            Metric::Os => self.snap.os = s.os(),
        }
    }

    /// The status as JSON, the shape GRID's (gridd, currently flynnosd) `/system` and the MCP tool
    /// `system.status` return. Every value is null until collected or where
    /// the platform does not provide it. `history` adds the sparkline rings
    /// (oldest first).
    pub fn json(&self, history: bool) -> Value {
        let s = &self.snap;
        let r1 = |v: f64| (v * 10.0).round() / 10.0;
        let opt = |v: Option<f64>| v.map(r1);
        let flags = |f: &crate::throttle::Flags| {
            json!({
                "under_voltage": f.under_voltage,
                "freq_capped": f.freq_capped,
                "throttled": f.throttled,
                "soft_temp_limit": f.soft_temp_limit,
            })
        };
        let mut out = json!({
            "component": COMPONENT,
            "source": self.source.kind(),
            "at_ms": self.last_tick_ms,
            "cpu": {"pct": opt(s.cpu_pct), "load": s.load.map(|l| l.map(|x| (x * 100.0).round() / 100.0))},
            "memory": s.memory.map(|m| json!({"used_bytes": m.used_bytes, "total_bytes": m.total_bytes, "pct": opt(m.pct())})),
            "disk": s.disk.as_ref().map(|d| json!({"path": d.path, "used_bytes": d.used_bytes, "total_bytes": d.total_bytes, "avail_bytes": d.avail_bytes, "pct": opt(d.pct())})),
            "temp": {"soc_c": opt(s.temp_c)},
            "power": s.power.map(|p| json!({
                "ok": p.ok_now(),
                "raw": format!("0x{:x}", p.raw),
                "now": flags(&p.now),
                "since_boot": flags(&p.since_boot),
            })),
            "uptime_s": s.uptime_s,
            "os": s.os.as_ref().map(|o| json!({"name": o.name, "kernel": o.kernel, "arch": o.arch})),
            "net": s.net.as_ref().map(|n| n.iter().map(|i| json!({"name": i.name, "up": i.up})).collect::<Vec<_>>()),
            "failed_units": s.failed_units.as_ref().map(|u| json!({"count": u.len(), "names": u})),
            "clock": {"synced": s.clock_synced},
            "collected_ms": self.collected_ms.iter().map(|(m, t)| (m.name().to_string(), json!(t))).collect::<serde_json::Map<_, _>>(),
            "not_collected": NOT_COLLECTED,
        });
        if history {
            let h = |r: &Ring<f64>| r.iter().map(|&v| r1(v)).collect::<Vec<_>>();
            out["history"] = json!({
                "capacity": HISTORY,
                "cpu_pct": h(&self.cpu_hist),
                "memory_pct": h(&self.mem_hist),
                "temp_c": h(&self.temp_hist),
            });
        }
        out
    }
}

/// A millisecond wall clock, injected so tests control time.
pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

/// The real clock: milliseconds since the Unix epoch.
pub fn system_clock() -> Clock {
    Arc::new(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    })
}

/// The shared, thread-safe handle: GRID (gridd, currently flynnosd) ticks it from its poll thread;
/// readers (the `/system` route, the MCP tool) take a JSON copy.
pub struct SystemStatus {
    inner: Mutex<Collector>,
    clock: Clock,
}

impl SystemStatus {
    pub fn new(source: Box<dyn Source>, schedule: Schedule, clock: Clock) -> Self {
        SystemStatus {
            inner: Mutex::new(Collector::new(source, schedule)),
            clock,
        }
    }

    /// This machine's source, the default schedule and the wall clock.
    pub fn platform() -> Self {
        SystemStatus::new(platform_source(), Schedule::default(), system_clock())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Collector> {
        // A panic in a source must not take the status down with it.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Collect whatever is due now.
    pub fn refresh(&self) -> Vec<Metric> {
        let now = (self.clock)();
        self.lock().tick(now)
    }

    pub fn json(&self, history: bool) -> Value {
        self.lock().json(history)
    }

    /// Refresh, then return the JSON (for callers with no poll thread).
    pub fn refresh_json(&self, history: bool) -> Value {
        let now = (self.clock)();
        let mut c = self.lock();
        c.tick(now);
        c.json(history)
    }
}

impl std::fmt::Debug for SystemStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SystemStatus")
            .field("source", &self.lock().source_kind())
            .finish_non_exhaustive()
    }
}
