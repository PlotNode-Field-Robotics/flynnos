//! The collector: a source, a schedule, the latest snapshot and the history
//! rings. `tick(now_ms)` is the only thing that reads the source, and the
//! time is always passed in, so tests drive it with a fake clock.

use crate::COMPONENT;
use crate::model::{CpuTimes, Metric, NetIf, Snapshot};
use crate::redact;
use crate::ring::Ring;
use crate::schedule::Schedule;
use crate::source::{Source, platform_source};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, RwLock, TryLockError};

/// Samples kept per sparkline. At the default intervals that is two minutes
/// of CPU and five of memory and temperature.
pub const HISTORY: usize = 60;

/// What the System panel shows that this collector does not gather yet
/// (other components own them or they come later). Listed in the output so a
/// reader knows they are missing on purpose.
pub const NOT_COLLECTED: [&str; 0] = [];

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

    /// The polling interval of `m` in this collector's schedule.
    pub fn every_ms(&self, m: Metric) -> Option<u64> {
        self.schedule
            .entries()
            .iter()
            .find(|e| e.metric == m)
            .map(|e| e.every_ms)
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
            Metric::Net => {
                self.snap.net = s.net().map(|v| {
                    v.into_iter()
                        .map(|i| NetIf {
                            name: redact::ifname(&i.name),
                            up: i.up,
                        })
                        .collect()
                })
            }
            Metric::Uptime => self.snap.uptime_s = s.uptime_s(),
            Metric::FailedUnits => {
                self.snap.failed_units = s
                    .failed_units()
                    .map(|v| v.iter().map(|u| redact::unit(u)).collect())
            }
            Metric::Clock => self.snap.clock_synced = s.clock_synced(),
            Metric::Os => self.snap.os = s.os(),
            Metric::TopProcs => self.snap.top = s.top_processes(),
            Metric::Updates => self.snap.updates = s.updates(),
            Metric::Backup => self.snap.backup = s.backup(),
            Metric::ServiceLimits => self.snap.service_limits = s.service_limits(),
        }
    }

    /// The status as JSON, the shape GRID's (gridd, currently flynnosd)
    /// `/system` and the MCP registry read `get {"ids":["@system"]}` return. Every value is null until collected or where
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
            "top_processes": s.top.as_ref().map(|t| {
                let row = |r: &crate::model::ProcRow| json!({"name": r.name, "cpu_pct": r1(r.cpu_pct), "rss_bytes": r.rss_bytes});
                json!({
                    "total": t.total,
                    "by_cpu": t.by_cpu.iter().map(row).collect::<Vec<_>>(),
                    "by_mem": t.by_mem.iter().map(row).collect::<Vec<_>>(),
                })
            }),
            "updates": s.updates.map(|n| json!({"pending": n})),
            "backup": s.backup.as_ref().map(|b| json!({"date": b.date, "modified_ms": b.modified_ms})),
            // the Knowledge Store is not built yet (F-034): say so, not null
            "knowledge": {"built": false},
            "collected_ms": self.collected_ms.iter().map(|(m, t)| (m.name().to_string(), json!(t))).collect::<serde_json::Map<_, _>>(),
            "service_limits": s.service_limits.as_ref().map(|l| {
                let mut v = l.json();
                // the service's last periodic trim, once there was one
                if let Some(t) = crate::alloc::last_trim() {
                    v["memory"]["last_trim"] = t.json();
                }
                v
            }),
            // what could not be read here is named, not made up
            "not_collected": NOT_COLLECTED.iter().copied()
                .chain(s.service_limits.is_none().then_some("service_limits"))
                .collect::<Vec<_>>(),
        });
        if history {
            let h = |r: &Ring<f64>| r.iter().map(|&v| r1(v)).collect::<Vec<_>>();
            // The sample window of each series: one sample per interval of
            // its metric, at most `capacity` samples.
            let window = |m: Metric, r: &Ring<f64>| {
                let every = self.every_ms(m);
                json!({
                    "every_ms": every,
                    "samples": r.len(),
                    "span_ms": every.map(|e| e.saturating_mul(r.len().saturating_sub(1) as u64)),
                    "max_span_ms": every.map(|e| e.saturating_mul(HISTORY as u64 - 1)),
                })
            };
            out["history"] = json!({
                "capacity": HISTORY,
                "cpu_pct": h(&self.cpu_hist),
                "memory_pct": h(&self.mem_hist),
                "temp_c": h(&self.temp_hist),
                "window": {
                    "cpu_pct": window(Metric::Cpu, &self.cpu_hist),
                    "memory_pct": window(Metric::Memory, &self.mem_hist),
                    "temp_c": window(Metric::Temp, &self.temp_hist),
                },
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

/// The shared, thread-safe handle. GRID (gridd, currently flynnosd) ticks
/// it from its poll thread; each tick that collects something publishes a
/// new JSON snapshot. Readers (the `/system` route, the MCP `@system` registry) only clone
/// the published snapshot: they never take the collector's lock, so a slow
/// command in a source can never stall them.
pub struct SystemStatus {
    inner: Mutex<Collector>,
    published: RwLock<Arc<Value>>,
    clock: Clock,
    kind: &'static str,
}

impl SystemStatus {
    pub fn new(source: Box<dyn Source>, schedule: Schedule, clock: Clock) -> Self {
        let c = Collector::new(source, schedule);
        SystemStatus {
            published: RwLock::new(Arc::new(c.json(true))),
            kind: c.source_kind(),
            inner: Mutex::new(c),
            clock,
        }
    }

    /// This machine's source, the default schedule and the wall clock.
    pub fn platform() -> Self {
        SystemStatus::new(platform_source(), Schedule::default(), system_clock())
    }

    pub fn source_kind(&self) -> &'static str {
        self.kind
    }

    fn publish(&self, c: &Collector) {
        let v = Arc::new(c.json(true));
        *self.published.write().unwrap_or_else(|e| e.into_inner()) = v;
    }

    fn tick_and_publish(&self, c: &mut Collector) -> Vec<Metric> {
        let due = c.tick((self.clock)());
        if !due.is_empty() {
            self.publish(c);
        }
        due
    }

    /// Collect whatever is due now and publish it (the poll thread). Waits
    /// for a tick already running elsewhere.
    pub fn refresh(&self) -> Vec<Metric> {
        // A panic in a source must not take the status down with it.
        let mut c = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        self.tick_and_publish(&mut c)
    }

    /// Collect what is due if no other tick is running, without waiting for
    /// one that is. For readers with no poll thread (the MCP server).
    pub fn try_refresh(&self) -> Vec<Metric> {
        match self.inner.try_lock() {
            Ok(mut c) => self.tick_and_publish(&mut c),
            Err(TryLockError::Poisoned(e)) => self.tick_and_publish(&mut e.into_inner()),
            Err(TryLockError::WouldBlock) => Vec::new(),
        }
    }

    /// The last published snapshot (never waits on a source).
    pub fn snapshot(&self) -> Arc<Value> {
        self.published
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// The last published snapshot as JSON, with or without the history.
    pub fn json(&self, history: bool) -> Value {
        let mut v = (*self.snapshot()).clone();
        if !history && let Some(o) = v.as_object_mut() {
            o.remove("history");
        }
        v
    }

    /// `try_refresh`, then the published JSON.
    pub fn refresh_json(&self, history: bool) -> Value {
        self.try_refresh();
        self.json(history)
    }
}

impl std::fmt::Debug for SystemStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SystemStatus")
            .field("source", &self.kind)
            .finish_non_exhaustive()
    }
}
