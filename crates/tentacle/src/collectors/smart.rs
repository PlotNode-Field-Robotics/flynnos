//! SMART, through `smartctl -j` on a schedule. Each poll reads every disk
//! (from the config, or `smartctl --scan -j`), sends one sample per disk,
//! and reports a counter that climbed since the last poll in smartd's own
//! words (`Device: /dev/sda, SMART Prefailure Attribute: 5
//! Reallocated_Sector_Ct changed from 0 to 8`). Serial numbers and WWNs
//! are never read into an event.

use std::collections::BTreeMap;
use std::time::Duration;

use kora_core::{Event, Severity, Source};
use serde::Deserialize;

use super::{Poll, cut};
use crate::util::run_cmd;

/// The ATA attributes whose raw value is a counter worth watching.
pub const WATCHED: &[(u32, &str)] = &[
    (5, "realloc"),
    (187, "reported_uncorrect"),
    (188, "command_timeout"),
    (197, "pending"),
    (198, "uncorrectable"),
    (199, "crc"),
];

#[derive(Deserialize, Default)]
struct Raw {
    #[serde(default)]
    value: u64,
}

#[derive(Deserialize, Default)]
struct Flags {
    #[serde(default)]
    prefailure: bool,
}

#[derive(Deserialize)]
struct Attr {
    id: u32,
    #[serde(default)]
    name: String,
    #[serde(default)]
    raw: Raw,
    #[serde(default)]
    flags: Flags,
}

#[derive(Deserialize, Default)]
struct AtaAttrs {
    #[serde(default)]
    table: Vec<Attr>,
}

#[derive(Deserialize, Default)]
struct Nvme {
    #[serde(default)]
    critical_warning: u64,
    #[serde(default)]
    percentage_used: u64,
    #[serde(default)]
    media_errors: u64,
    #[serde(default)]
    unsafe_shutdowns: u64,
}

#[derive(Deserialize, Default)]
struct Status {
    passed: Option<bool>,
}

#[derive(Deserialize, Default)]
struct Temp {
    current: Option<i64>,
}

#[derive(Deserialize, Default)]
struct PowerOn {
    hours: Option<u64>,
}

#[derive(Deserialize, Default)]
struct DeviceInfo {
    #[serde(default)]
    name: String,
    #[serde(rename = "type", default)]
    kind: String,
}

#[derive(Deserialize)]
struct Report {
    #[serde(default)]
    device: DeviceInfo,
    model_name: Option<String>,
    #[serde(default)]
    smart_status: Status,
    #[serde(default)]
    temperature: Temp,
    power_cycle_count: Option<u64>,
    #[serde(default)]
    power_on_time: PowerOn,
    #[serde(default)]
    ata_smart_attributes: AtaAttrs,
    nvme_smart_health_information_log: Option<Nvme>,
}

/// One disk's reading.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reading {
    /// The device path (`/dev/sda`).
    pub device: String,
    /// The model, if known.
    pub model: Option<String>,
    /// SMART overall health passed.
    pub passed: Option<bool>,
    /// Temperature, Celsius.
    pub temp_c: Option<i64>,
    /// Power cycles.
    pub power_cycles: Option<u64>,
    /// Power-on hours.
    pub power_on_hours: Option<u64>,
    /// Watched counters by short name, with the attribute id, full name
    /// and whether it is a prefailure attribute.
    pub counters: BTreeMap<String, (u32, String, bool, u64)>,
    /// NVMe critical warning bits.
    pub nvme_critical: Option<u64>,
    /// NVMe percentage used.
    pub nvme_used_pct: Option<u64>,
}

/// Parse `smartctl -j -a <dev>`.
pub fn parse_report(json: &[u8]) -> Result<Reading, String> {
    let r: Report = serde_json::from_slice(json).map_err(|_| "smartctl: not JSON".to_string())?;
    if r.device.name.is_empty() {
        return Err("smartctl: no device in the reply".into());
    }
    let mut counters = BTreeMap::new();
    for a in &r.ata_smart_attributes.table {
        if let Some((_, short)) = WATCHED.iter().find(|(id, _)| *id == a.id) {
            counters.insert(
                (*short).to_string(),
                (a.id, a.name.clone(), a.flags.prefailure, a.raw.value),
            );
        }
    }
    let mut out = Reading {
        device: r.device.name.clone(),
        model: r.model_name.clone(),
        passed: r.smart_status.passed,
        temp_c: r.temperature.current,
        power_cycles: r.power_cycle_count,
        power_on_hours: r.power_on_time.hours,
        counters,
        nvme_critical: None,
        nvme_used_pct: None,
    };
    if let Some(n) = r.nvme_smart_health_information_log {
        out.nvme_critical = Some(n.critical_warning);
        out.nvme_used_pct = Some(n.percentage_used);
        out.counters.insert(
            "media_errors".into(),
            (0, "media_errors".into(), true, n.media_errors),
        );
        out.counters.insert(
            "unsafe_shutdowns".into(),
            (0, "unsafe_shutdowns".into(), false, n.unsafe_shutdowns),
        );
    }
    Ok(out)
}

/// Parse `smartctl --scan -j`: (device, type) pairs.
pub fn parse_scan(json: &[u8]) -> Result<Vec<(String, String)>, String> {
    #[derive(Deserialize)]
    struct Scan {
        #[serde(default)]
        devices: Vec<DeviceInfo>,
    }
    let s: Scan =
        serde_json::from_slice(json).map_err(|_| "smartctl --scan: not JSON".to_string())?;
    Ok(s.devices
        .into_iter()
        .filter(|d| dev_path_ok(&d.name))
        .map(|d| (d.name, d.kind))
        .collect())
}

/// A plain /dev path: `/dev/` then letters, digits, `_`, `-` and `/`, no `..`.
pub fn dev_path_ok(p: &str) -> bool {
    p.strip_prefix("/dev/").is_some_and(|rest| {
        !rest.is_empty()
            && !rest.contains("..")
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'/'))
    })
}

/// Events for one reading, compared with the previous one.
pub fn events(device: &str, now_ms: i64, r: &Reading, prev: Option<&Reading>) -> Vec<Event> {
    let mut out = Vec::new();
    let mut sample = Event::new(
        device,
        Source::Smart,
        now_ms,
        Severity::Info,
        format!("smart sample {}", r.device),
    )
    .with_field("sample", "smart")
    .with_field("device_path", cut(&r.device, 64));
    if let Some(m) = &r.model {
        sample = sample.with_field("model", cut(m, 64));
    }
    if let Some(p) = r.passed {
        sample = sample.with_field("passed", p.to_string());
    }
    if let Some(t) = r.temp_c {
        sample = sample.with_field("temp_c", t.to_string());
    }
    if let Some(p) = r.power_cycles {
        sample = sample.with_field("power_cycles", p.to_string());
    }
    if let Some(h) = r.power_on_hours {
        sample = sample.with_field("power_on_hours", h.to_string());
    }
    if let Some(u) = r.nvme_used_pct {
        sample = sample.with_field("percentage_used", u.to_string());
    }
    for (k, (_, _, _, v)) in &r.counters {
        sample = sample.with_field(k.clone(), v.to_string());
    }
    out.push(sample);
    if r.passed == Some(false) && prev.is_none_or(|p| p.passed != Some(false)) {
        out.push(
            Event::new(
                device,
                Source::Smart,
                now_ms,
                Severity::Critical,
                format!(
                    "Device: {}, SMART overall-health self-assessment test result: FAILED",
                    r.device
                ),
            )
            .with_field("device_path", cut(&r.device, 64)),
        );
    }
    if let Some(c) = r.nvme_critical
        && c != 0
        && prev.and_then(|p| p.nvme_critical) != Some(c)
    {
        out.push(
            Event::new(
                device,
                Source::Smart,
                now_ms,
                Severity::Critical,
                format!("Device: {}, NVMe critical warning {c:#x}", r.device),
            )
            .with_field("device_path", cut(&r.device, 64)),
        );
    }
    if let Some(p) = prev {
        for (k, (id, name, prefail, v)) in &r.counters {
            let Some((_, _, _, old)) = p.counters.get(k) else {
                continue;
            };
            if v > old {
                let kind = if *prefail { "Prefailure" } else { "Usage" };
                let label = if *id > 0 {
                    format!("{id} {name}")
                } else {
                    name.clone()
                };
                out.push(
                    Event::new(
                        device,
                        Source::Smart,
                        now_ms,
                        if *prefail {
                            Severity::Warning
                        } else {
                            Severity::Notice
                        },
                        format!(
                            "Device: {}, SMART {kind} Attribute: {label} changed from {old} to {v}",
                            r.device
                        ),
                    )
                    .with_field("device_path", cut(&r.device, 64))
                    .with_field("attribute", cut(k, 32))
                    .with_field("from", old.to_string())
                    .with_field("to", v.to_string()),
                );
            }
        }
        if let (Some(a), Some(b)) = (p.power_cycles, r.power_cycles)
            && b > a
        {
            out.push(
                Event::new(
                    device,
                    Source::Smart,
                    now_ms,
                    Severity::Notice,
                    format!("Device: {}, power cycles changed from {a} to {b}", r.device),
                )
                .with_field("device_path", cut(&r.device, 64)),
            );
        }
    }
    out
}

/// The SMART poller.
pub struct Smart {
    smartctl: String,
    devices: Vec<String>,
    interval: Duration,
    last: BTreeMap<String, Reading>,
}

impl Smart {
    /// A poller.
    pub fn new(smartctl: String, devices: Vec<String>, interval: Duration) -> Smart {
        Smart {
            smartctl,
            devices,
            interval,
            last: BTreeMap::new(),
        }
    }
}

impl Poll for Smart {
    fn name(&self) -> &'static str {
        "smart"
    }

    fn interval(&self) -> Duration {
        self.interval
    }

    fn poll(&mut self, device: &str, now_ms: i64, out: &mut Vec<Event>) -> Result<(), String> {
        let t = Duration::from_secs(60);
        let targets: Vec<(String, String)> = if self.devices.is_empty() {
            let o = run_cmd(&[self.smartctl.clone(), "--scan".into(), "-j".into()], t)?;
            parse_scan(&o.stdout)?
        } else {
            self.devices
                .iter()
                .map(|d| (d.clone(), String::new()))
                .collect()
        };
        let mut errors = Vec::new();
        for (dev, kind) in targets.into_iter().take(32) {
            if !dev_path_ok(&dev) {
                continue;
            }
            let mut argv = vec![self.smartctl.clone(), "-j".into(), "-a".into()];
            if !kind.is_empty()
                && kind
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b',' || b == b'_')
            {
                argv.push("-d".into());
                argv.push(kind.clone());
            }
            argv.push("--".into());
            argv.push(dev.clone());
            // smartctl's exit code is a bit mask that is non-zero for
            // disk problems too; the JSON is what counts.
            let mut res = run_cmd(&argv, t).and_then(|o| parse_report(&o.stdout));
            // A SATA disk behind a USB bridge or an HBA is scanned as
            // `scsi` and then answers with no health data: ask it again
            // as `-d sat`.
            if kind == "scsi"
                && res
                    .as_ref()
                    .is_ok_and(|r| r.passed.is_none() && r.model.is_none())
            {
                let mut sat = argv.clone();
                if let Some(i) = sat.iter().position(|a| a == "scsi") {
                    sat[i] = "sat".into();
                }
                if let Ok(r) = run_cmd(&sat, t).and_then(|o| parse_report(&o.stdout))
                    && (r.passed.is_some() || r.model.is_some())
                {
                    res = Ok(r);
                }
            }
            match res {
                Ok(r) => {
                    out.extend(events(device, now_ms, &r, self.last.get(&dev)));
                    self.last.insert(dev, r);
                }
                Err(e) => errors.push(format!("{dev}: {e}")),
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }
}
