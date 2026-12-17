//! Mac metrics (FT-821 M4): load, memory, swap, uptime, macOS's memory
//! pressure level, disk fill and thermal limits, all without root.
//!
//! * `sysctl vm.loadavg hw.memsize vm.swapusage kern.boottime
//!   kern.memorystatus_vm_pressure_level` ([`parse_sysctl`]);
//! * `vm_stat` for free memory ([`parse_vm_stat`]);
//! * `statvfs` on the configured mounts (the same call as on Linux);
//! * `pmset -g therm` for thermal warnings and a capped CPU speed
//!   ([`parse_therm`]). No temperatures: those need root (`powermetrics`).
//!
//! Every event carries `os = "macos"`. The system sample has `sample =
//! "metrics"`, like the Linux one, so Kora's trends read both. Problems
//! (memory pressure, a full disk, a thermal limit) are reported when they
//! start and reminded every 6 hours. Every parser is a plain function, so
//! it is tested on Linux.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use kora_core::{Event, Severity, Source};

use super::{Poll, cut};
use crate::util::{Edge, run_cmd};

/// The sysctl names read.
pub const SYSCTL_NAMES: &[&str] = &[
    "vm.loadavg",
    "hw.memsize",
    "vm.swapusage",
    "kern.boottime",
    "kern.memorystatus_vm_pressure_level",
];

/// The programs, by absolute path (no `PATH` lookup).
pub const SYSCTL: &str = "/usr/sbin/sysctl";
/// `vm_stat`.
pub const VM_STAT: &str = "/usr/bin/vm_stat";
/// `pmset`.
pub const PMSET: &str = "/usr/bin/pmset";

const CMD_TIMEOUT: Duration = Duration::from_secs(10);
const REMIND_MS: i64 = 6 * 3600 * 1000;

/// What `sysctl` gave.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sysctl {
    /// Load averages over 1, 5 and 15 minutes.
    pub load: Option<(f64, f64, f64)>,
    /// Physical memory, bytes.
    pub mem_bytes: Option<u64>,
    /// Swap total and used, bytes.
    pub swap: Option<(u64, u64)>,
    /// Boot time, unix seconds.
    pub boot_s: Option<i64>,
    /// macOS memory pressure: 1 normal, 2 warn, 4 critical.
    pub pressure: Option<u32>,
}

/// `2048.00M` to bytes (K, M, G, T; a plain number is bytes).
fn size_bytes(s: &str) -> Option<u64> {
    let s = s.trim();
    let (num, mult) = match s.chars().last()? {
        'K' => (&s[..s.len() - 1], 1024.0),
        'M' => (&s[..s.len() - 1], 1024.0 * 1024.0),
        'G' => (&s[..s.len() - 1], 1024.0 * 1024.0 * 1024.0),
        'T' => (&s[..s.len() - 1], 1024.0 * 1024.0 * 1024.0 * 1024.0),
        _ => (s, 1.0),
    };
    let v: f64 = num.parse().ok()?;
    if !v.is_finite() || v < 0.0 || v * mult > u64::MAX as f64 {
        return None;
    }
    Some((v * mult) as u64)
}

/// Parse `sysctl NAME...` output (`name: value` lines).
pub fn parse_sysctl(text: &str) -> Sysctl {
    let mut out = Sysctl::default();
    for line in text.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let v = v.trim();
        match k.trim() {
            "vm.loadavg" => {
                let n: Vec<f64> = v
                    .trim_matches(|c| c == '{' || c == '}' || c == ' ')
                    .split_whitespace()
                    .filter_map(|x| x.parse().ok())
                    .filter(|x: &f64| x.is_finite() && *x >= 0.0)
                    .collect();
                if n.len() >= 3 {
                    out.load = Some((n[0], n[1], n[2]));
                }
            }
            "hw.memsize" => out.mem_bytes = v.parse().ok(),
            "vm.swapusage" => {
                // total = 2048.00M  used = 690.75M  free = 1357.25M  (encrypted)
                let mut total = None;
                let mut used = None;
                let w: Vec<&str> = v.split_whitespace().collect();
                for i in 0..w.len().saturating_sub(2) {
                    if w[i + 1] == "=" {
                        match w[i] {
                            "total" => total = size_bytes(w[i + 2]),
                            "used" => used = size_bytes(w[i + 2]),
                            _ => {}
                        }
                    }
                }
                if let (Some(t), Some(u)) = (total, used) {
                    out.swap = Some((t, u));
                }
            }
            "kern.boottime" => {
                // { sec = 1797400000, usec = 243950 } Tue Jul 14 ...
                out.boot_s = v
                    .split_once("sec =")
                    .and_then(|(_, r)| r.split(',').next())
                    .and_then(|x| x.trim().parse().ok());
            }
            "kern.memorystatus_vm_pressure_level" => out.pressure = v.parse().ok(),
            _ => {}
        }
    }
    out
}

/// Parse `vm_stat`: the page size and every `Pages <what>: N.` count.
pub fn parse_vm_stat(text: &str) -> (Option<u64>, BTreeMap<String, u64>) {
    let mut page = None;
    let mut counts = BTreeMap::new();
    for line in text.lines() {
        if let Some(r) = line.split_once("page size of ").map(|(_, r)| r) {
            page = r.split_whitespace().next().and_then(|n| n.parse().ok());
            continue;
        }
        if let Some((k, v)) = line.split_once(':')
            && let Some(what) = k.trim().strip_prefix("Pages ")
            && let Ok(n) = v.trim().trim_end_matches('.').parse::<u64>()
        {
            counts.insert(what.to_string(), n);
        }
    }
    (page, counts)
}

/// Free memory from `vm_stat`, bytes: free, inactive and speculative
/// pages (what macOS can hand out without paging).
pub fn available_bytes(page: u64, counts: &BTreeMap<String, u64>) -> u64 {
    ["free", "inactive", "speculative"]
        .iter()
        .filter_map(|k| counts.get(*k))
        .fold(0u64, |a, n| a.saturating_add(n.saturating_mul(page)))
}

/// What `pmset -g therm` says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Therm {
    /// A thermal warning level is recorded.
    pub thermal_warning: Option<u32>,
    /// A performance warning level is recorded.
    pub performance_warning: Option<u32>,
    /// The CPU speed limit, percent (100 is no limit).
    pub cpu_speed_limit: Option<u32>,
}

fn last_number(s: &str) -> Option<u32> {
    s.split(|c: char| !c.is_ascii_digit())
        .rfind(|w| !w.is_empty())
        .and_then(|w| w.parse().ok())
}

/// Parse `pmset -g therm`. "Note: No ... has been recorded" lines mean
/// nothing is wrong.
pub fn parse_therm(text: &str) -> Therm {
    let mut t = Therm::default();
    for line in text.lines() {
        let l = line.trim();
        let lower = l.to_ascii_lowercase();
        if lower.starts_with("note: no ") {
            continue;
        }
        if lower.contains("thermal warning level") {
            t.thermal_warning = last_number(l);
        } else if lower.contains("performance warning level") {
            t.performance_warning = last_number(l);
        } else if l.starts_with("CPU_Speed_Limit") {
            t.cpu_speed_limit = l.split_once('=').and_then(|(_, v)| v.trim().parse().ok());
        }
    }
    t
}

fn pct(used: f64, total: f64) -> f64 {
    if total <= 0.0 {
        0.0
    } else {
        (used / total * 1000.0).round() / 10.0
    }
}

/// The system sample from the parsed outputs (`os=macos`,
/// `sample=metrics`).
pub fn system_sample(
    device: &str,
    now_ms: i64,
    s: &Sysctl,
    vm: Option<(u64, &BTreeMap<String, u64>)>,
) -> Event {
    let mut e = Event::new(
        device,
        Source::Metrics,
        now_ms,
        Severity::Info,
        "metrics sample",
    )
    .with_field("os", "macos")
    .with_field("sample", "metrics");
    if let Some((l1, l5, l15)) = s.load {
        e = e
            .with_field("load1", l1.to_string())
            .with_field("load5", l5.to_string())
            .with_field("load15", l15.to_string());
    }
    if let Some(total) = s.mem_bytes {
        e = e.with_field("mem_total_kb", (total / 1024).to_string());
        if let Some((page, counts)) = vm {
            let avail = available_bytes(page, counts).min(total);
            e = e
                .with_field("mem_available_kb", (avail / 1024).to_string())
                .with_field(
                    "mem_used_pct",
                    pct((total - avail) as f64, total as f64).to_string(),
                );
        }
    }
    if let Some((t, u)) = s.swap
        && t > 0
    {
        e = e.with_field("swap_used_pct", pct(u as f64, t as f64).to_string());
    }
    if let Some(b) = s.boot_s {
        let up = (now_ms / 1000).saturating_sub(b).max(0);
        e = e.with_field("uptime_s", up.to_string());
    }
    if let Some(p) = s.pressure {
        e = e.with_field("memory_pressure", pressure_name(p));
    }
    e
}

/// macOS's pressure level as a word.
pub fn pressure_name(level: u32) -> &'static str {
    match level {
        1 => "normal",
        2 => "warn",
        4 => "critical",
        _ => "unknown",
    }
}

/// One poll's readings.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Readings {
    /// `sysctl`.
    pub sysctl: Sysctl,
    /// `vm_stat`: the page size and the page counts.
    pub vm: Option<(u64, BTreeMap<String, u64>)>,
    /// `pmset -g therm`.
    pub therm: Therm,
    /// `statvfs` per mount.
    pub disks: Vec<(String, crate::sys::FsStat)>,
}

/// The Mac metrics poller.
pub struct MacMetrics {
    interval: Duration,
    mounts: Vec<String>,
    disk_warn_pct: f64,
    disk_edges: BTreeMap<String, Edge>,
    pressure_edge: Edge,
    therm_edge: Edge,
}

impl MacMetrics {
    /// A poller over `mounts`.
    pub fn new(interval: Duration, mounts: Vec<String>, disk_warn_pct: f64) -> MacMetrics {
        MacMetrics {
            interval,
            mounts,
            disk_warn_pct,
            disk_edges: BTreeMap::new(),
            pressure_edge: Edge::default(),
            therm_edge: Edge::default(),
        }
    }

    /// The events for one set of readings (no commands run here).
    pub fn events(&mut self, device: &str, now_ms: i64, r: &Readings, out: &mut Vec<Event>) {
        let (s, therm, disks) = (&r.sysctl, &r.therm, &r.disks);
        let vm = r.vm.as_ref().map(|(p, c)| (*p, c));
        out.push(system_sample(device, now_ms, s, vm));
        let mac = |sev, msg: String| {
            Event::new(device, Source::Metrics, now_ms, sev, msg).with_field("os", "macos")
        };
        match s.pressure {
            Some(p @ (2 | 4)) => {
                if self.pressure_edge.bad(now_ms, REMIND_MS) {
                    let sev = if p == 4 {
                        Severity::Error
                    } else {
                        Severity::Warning
                    };
                    out.push(
                        mac(sev, format!("memory pressure is {}", pressure_name(p)))
                            .with_field("check", "memory_pressure")
                            .with_field("memory_pressure", pressure_name(p)),
                    );
                }
            }
            Some(_) if self.pressure_edge.good() => {
                out.push(
                    mac(Severity::Notice, "memory pressure is normal again".into())
                        .with_field("check", "memory_pressure"),
                );
            }
            _ => {}
        }
        let limited = therm.cpu_speed_limit.is_some_and(|l| l < 100)
            || therm.thermal_warning.is_some_and(|w| w > 0)
            || therm.performance_warning.is_some_and(|w| w > 0);
        if limited {
            if self.therm_edge.bad(now_ms, REMIND_MS) {
                let mut e = mac(
                    Severity::Warning,
                    format!(
                        "thermal limit: CPU speed limited to {}%",
                        therm.cpu_speed_limit.unwrap_or(100)
                    ),
                )
                .with_field("check", "thermal");
                if let Some(w) = therm.thermal_warning {
                    e = e.with_field("thermal_warning", w.to_string());
                }
                out.push(e);
            }
        } else if self.therm_edge.good() {
            out.push(
                mac(Severity::Notice, "thermal limit lifted".into()).with_field("check", "thermal"),
            );
        }
        for (mount, st) in disks {
            if st.total == 0 {
                continue;
            }
            let used = st.total.saturating_sub(st.free) as f64;
            let used_pct = pct(used, used + st.avail as f64);
            out.push(
                mac(Severity::Info, format!("disk sample {mount}"))
                    .with_field("sample", "disk")
                    .with_field("mount", cut(mount, 200))
                    .with_field("used_pct", used_pct.to_string())
                    .with_field("free_bytes", st.avail.to_string())
                    .with_field("inodes_free", st.inodes_free.to_string()),
            );
            let edge = self.disk_edges.entry(mount.clone()).or_default();
            if used_pct >= self.disk_warn_pct {
                if edge.bad(now_ms, REMIND_MS) {
                    let sev = if used_pct >= 98.0 {
                        Severity::Error
                    } else {
                        Severity::Warning
                    };
                    out.push(
                        mac(sev, format!("disk {mount} is {used_pct}% full"))
                            .with_field("mount", cut(mount, 200))
                            .with_field("used_pct", used_pct.to_string()),
                    );
                }
            } else if edge.good() {
                out.push(
                    mac(
                        Severity::Notice,
                        format!("disk {mount} is back under {}% full", self.disk_warn_pct),
                    )
                    .with_field("mount", cut(mount, 200)),
                );
            }
        }
    }
}

fn stdout_of(argv: &[&str]) -> Result<String, String> {
    let argv: Vec<String> = argv.iter().map(|s| (*s).to_string()).collect();
    let o = run_cmd(&argv, CMD_TIMEOUT)?;
    if o.code != Some(0) {
        return Err(format!("{} exited with {:?}", argv[0], o.code));
    }
    Ok(String::from_utf8_lossy(&o.stdout).into_owned())
}

impl Poll for MacMetrics {
    fn name(&self) -> &'static str {
        "mac_metrics"
    }

    fn interval(&self) -> Duration {
        self.interval
    }

    fn poll(&mut self, device: &str, now_ms: i64, out: &mut Vec<Event>) -> Result<(), String> {
        let mut argv = vec![SYSCTL];
        argv.extend_from_slice(SYSCTL_NAMES);
        let r = Readings {
            sysctl: parse_sysctl(&stdout_of(&argv)?),
            vm: stdout_of(&[VM_STAT])
                .ok()
                .map(|t| parse_vm_stat(&t))
                .and_then(|(p, c)| p.map(|p| (p, c))),
            // pmset may be missing on a stripped-down system: no thermal data.
            therm: stdout_of(&[PMSET, "-g", "therm"])
                .map(|t| parse_therm(&t))
                .unwrap_or_default(),
            disks: self
                .mounts
                .iter()
                .filter_map(|m| {
                    crate::sys::statvfs(Path::new(m))
                        .ok()
                        .map(|st| (m.clone(), st))
                })
                .collect(),
        };
        self.events(device, now_ms, &r, out);
        Ok(())
    }
}
