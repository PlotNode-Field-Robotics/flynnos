//! Mac battery and power (FT-821 M4), every 15 minutes by default, without
//! root.
//!
//! * `pmset -g batt`: AC or battery, percent, charging ([`parse_batt`]);
//! * `ioreg -rn AppleSmartBattery` as text: cycle count, the maximum
//!   against the design capacity, and the permanent-failure flag
//!   ([`parse_ioreg`]). Only those keys are read; the rest of the output
//!   (which holds the battery's serial number) is never kept or sent.
//!
//! The sample is a metrics event with `os = "macos"`, `check = "battery"`
//! and `sample = "battery"`. When the battery needs service (the
//! permanent-failure flag, or a maximum capacity under
//! `service_capacity_pct` of design) a warning with `service = "yes"` is
//! sent when it starts and once a day after: Kora's
//! `mac_battery_service` playbook matches it. A Mac with no battery sends
//! the power source only.

use std::collections::BTreeMap;
use std::time::Duration;

use kora_core::{Event, Severity, Source};

use super::Poll;
use crate::util::{Edge, run_cmd};

/// `pmset`.
pub const PMSET: &str = "/usr/bin/pmset";
/// `ioreg`.
pub const IOREG: &str = "/usr/sbin/ioreg";

/// The ioreg keys read; nothing else in its output is kept.
pub const IOREG_KEYS: &[&str] = &[
    "BatteryInstalled",
    "CycleCount",
    "DesignCapacity",
    "AppleRawMaxCapacity",
    "NominalChargeCapacity",
    "PermanentFailureStatus",
];

const CMD_TIMEOUT: Duration = Duration::from_secs(10);
const REMIND_MS: i64 = 24 * 3600 * 1000;

/// What `pmset -g batt` says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Batt {
    /// `AC Power`, `Battery Power` or `UPS Power`.
    pub source: Option<String>,
    /// Charge, percent (None without a battery).
    pub percent: Option<u32>,
    /// `charging`, `discharging`, `charged`, `AC attached`...
    pub state: Option<String>,
}

/// Parse `pmset -g batt`. The battery's `(id=...)` is never kept.
pub fn parse_batt(text: &str) -> Batt {
    let mut b = Batt::default();
    for line in text.lines() {
        if let Some(r) = line.split_once("drawing from '").map(|(_, r)| r) {
            b.source = r.split('\'').next().map(str::to_string);
            continue;
        }
        let l = line.trim_start();
        if !l.starts_with("-InternalBattery") {
            continue;
        }
        // -InternalBattery-0 (id=1234567)	80%; AC attached; not charging present: true
        let after = l.split_once('\t').map_or(l, |(_, r)| r);
        let mut parts = after.split(';');
        if let Some(p) = parts.next() {
            b.percent = p
                .trim()
                .strip_suffix('%')
                .and_then(|n| n.trim().parse().ok())
                .filter(|n| *n <= 100);
        }
        if let Some(s) = parts.next() {
            let s = s.trim();
            if !s.is_empty() && s.len() <= 40 {
                b.state = Some(s.to_string());
            }
        }
    }
    b
}

/// Parse `ioreg -rn AppleSmartBattery`: the top-level `"Key" = value`
/// lines for [`IOREG_KEYS`] only (numbers, and Yes/No as 1/0).
pub fn parse_ioreg(text: &str) -> BTreeMap<&'static str, u64> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let l = line.trim();
        let Some(rest) = l.strip_prefix('"') else {
            continue;
        };
        let Some((key, value)) = rest.split_once("\" = ") else {
            continue;
        };
        let Some(k) = IOREG_KEYS.iter().find(|k| **k == key) else {
            continue;
        };
        if out.contains_key(k) {
            continue; // the first (top-level) one wins
        }
        let v = match value.trim() {
            "Yes" => Some(1),
            "No" => Some(0),
            n => n.parse().ok(),
        };
        if let Some(v) = v {
            out.insert(*k, v);
        }
    }
    out
}

/// The battery's maximum capacity as a percent of its design, one
/// decimal. None when either is missing or zero.
pub fn capacity_pct(io: &BTreeMap<&'static str, u64>) -> Option<f64> {
    let max = io
        .get("AppleRawMaxCapacity")
        .or_else(|| io.get("NominalChargeCapacity"))
        .copied()?;
    let design = *io.get("DesignCapacity")?;
    if max == 0 || design == 0 {
        return None;
    }
    Some((max as f64 / design as f64 * 1000.0).round() / 10.0)
}

/// The Mac power poller.
pub struct MacPower {
    interval: Duration,
    service_capacity_pct: f64,
    edge: Edge,
}

impl MacPower {
    /// A poller; a capacity under `service_capacity_pct` of design means
    /// the battery needs service.
    pub fn new(interval: Duration, service_capacity_pct: f64) -> MacPower {
        MacPower {
            interval,
            service_capacity_pct,
            edge: Edge::default(),
        }
    }

    /// The events for one reading (no commands run here). `io` is None on
    /// a Mac with no battery.
    pub fn events(
        &mut self,
        device: &str,
        now_ms: i64,
        batt: &Batt,
        io: Option<&BTreeMap<&'static str, u64>>,
        out: &mut Vec<Event>,
    ) {
        let mut e = Event::new(
            device,
            Source::Metrics,
            now_ms,
            Severity::Info,
            "battery sample",
        )
        .with_field("os", "macos")
        .with_field("check", "battery")
        .with_field("sample", "battery");
        if let Some(s) = &batt.source {
            e = e.with_field("power_source", s.clone());
        }
        if let Some(p) = batt.percent {
            e = e.with_field("percent", p.to_string());
        }
        if let Some(s) = &batt.state {
            e = e.with_field("state", s.clone());
        }
        let installed = io.is_some_and(|m| m.get("BatteryInstalled") != Some(&0));
        let (cap, cycles, failed) = match io {
            Some(m) if installed => (
                capacity_pct(m),
                m.get("CycleCount").copied(),
                m.get("PermanentFailureStatus").is_some_and(|v| *v != 0),
            ),
            _ => (None, None, false),
        };
        if let Some(c) = cap {
            e = e.with_field("capacity_pct", c.to_string());
        }
        if let Some(c) = cycles {
            e = e.with_field("cycle_count", c.to_string());
        }
        out.push(e);
        if !installed {
            return;
        }
        let worn = cap.is_some_and(|c| c < self.service_capacity_pct);
        if failed || worn {
            if self.edge.bad(now_ms, REMIND_MS) {
                let why = if failed {
                    "the battery reports a permanent failure".to_string()
                } else {
                    format!(
                        "{}% of design capacity",
                        cap.map_or_else(|| "?".into(), |c| c.to_string())
                    )
                };
                let mut w = Event::new(
                    device,
                    Source::Metrics,
                    now_ms,
                    Severity::Warning,
                    format!(
                        "battery needs service: {why}, {} cycles",
                        cycles.map_or_else(|| "?".into(), |c| c.to_string())
                    ),
                )
                .with_field("os", "macos")
                .with_field("check", "battery")
                .with_field("service", "yes");
                if let Some(c) = cap {
                    w = w.with_field("capacity_pct", c.to_string());
                }
                out.push(w);
            }
        } else {
            self.edge.good();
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

impl Poll for MacPower {
    fn name(&self) -> &'static str {
        "mac_power"
    }

    fn interval(&self) -> Duration {
        self.interval
    }

    fn poll(&mut self, device: &str, now_ms: i64, out: &mut Vec<Event>) -> Result<(), String> {
        let batt = parse_batt(&stdout_of(&[PMSET, "-g", "batt"])?);
        // No AppleSmartBattery (a desktop Mac): ioreg prints nothing.
        let io = stdout_of(&[IOREG, "-rn", "AppleSmartBattery"])
            .ok()
            .map(|t| parse_ioreg(&t))
            .filter(|m| !m.is_empty());
        self.events(device, now_ms, &batt, io.as_ref(), out);
        Ok(())
    }
}
