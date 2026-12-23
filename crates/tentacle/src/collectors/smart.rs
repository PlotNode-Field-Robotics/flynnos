//! SMART, through `smartctl -j` on a schedule. Each poll reads every disk
//! (from the config, or `smartctl --scan -j`), sends one sample per disk,
//! and reports a counter that climbed since the last poll in smartd's own
//! words (`Device: /dev/sda, SMART Prefailure Attribute: 5
//! Reallocated_Sector_Ct changed from 0 to 8`). Serial numbers and WWNs
//! are never read into an event; a hash of them, which stays on the device,
//! tells one disk from another across restarts.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

use kora_core::{Event, Severity, Source};
use serde::{Deserialize, Serialize};

use super::standing::{self, Standing};
use super::{Poll, cut, not_present};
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
    serial_number: Option<String>,
    wwn: Option<serde_json::Value>,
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
    /// A hash of the serial number or WWN. Never put in an event.
    pub identity: Option<String>,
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

/// Which disk this is, as a hash of what only it has. None when it names
/// neither a serial number nor a WWN.
fn identity(r: &Report) -> Option<String> {
    let serial = r.serial_number.as_deref().unwrap_or_default();
    let wwn = r.wwn.as_ref().map(ToString::to_string).unwrap_or_default();
    if serial.is_empty() && wwn.is_empty() {
        return None;
    }
    let model = r.model_name.as_deref().unwrap_or_default();
    let text = format!("tentacle-smart\0{model}\0{serial}\0{wwn}");
    let hash = ring::digest::digest(&ring::digest::SHA256, text.as_bytes());
    Some(crate::util::hex(hash.as_ref()))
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
        identity: identity(&r),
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

/// Did smartctl fail to open the drive (bit 1 of its exit status) and so
/// learn nothing about its health? Then its own words for why.
pub fn open_failure(json: &[u8], r: &Reading) -> Option<String> {
    #[derive(Deserialize, Default)]
    struct Said {
        #[serde(default)]
        string: String,
    }
    #[derive(Deserialize, Default)]
    struct Tool {
        #[serde(default)]
        exit_status: u64,
        #[serde(default)]
        messages: Vec<Said>,
    }
    #[derive(Deserialize)]
    struct Reply {
        #[serde(default)]
        smartctl: Tool,
    }
    let tool = serde_json::from_slice::<Reply>(json).ok()?.smartctl;
    let blind = r.passed.is_none() && r.counters.is_empty() && r.nvme_critical.is_none();
    (tool.exit_status & 2 != 0 && blind).then(|| {
        let why = tool.messages.first().map(|m| m.string.as_str());
        cut(why.unwrap_or("the drive could not be opened"), 160).to_string()
    })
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

/// What is kept of a reading across restarts, so that a counter that rose
/// while the Tentacle was down is still seen (FT-1582). Health verdicts are
/// left out: a failing disk is said again after a restart.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Kept {
    model: Option<String>,
    power_on_hours: Option<u64>,
    counters: BTreeMap<String, (u32, String, bool, u64)>,
}

/// Largest memory file read back.
const MAX_MEMORY: u64 = 256 * 1024;

impl Kept {
    /// The earlier reading of the same disk this stands for. One with
    /// fewer hours now than then is not compared.
    fn before(&self, now: &Reading) -> Option<Reading> {
        (self.model == now.model && now.power_on_hours >= self.power_on_hours).then(|| Reading {
            device: now.device.clone(),
            model: self.model.clone(),
            identity: now.identity.clone(),
            // A reboot raises it: not a thing to report.
            power_cycles: None,
            power_on_hours: self.power_on_hours,
            counters: self.counters.clone(),
            // unknown, so that a verdict now is said
            passed: None,
            temp_c: None,
            nvme_critical: None,
            nvme_used_pct: None,
        })
    }
}

/// The SMART poller.
pub struct Smart {
    smartctl: String,
    devices: Vec<String>,
    interval: Duration,
    last: BTreeMap<String, Reading>,
    /// Where the counters are kept, what they are by disk identity, and
    /// what the file holds.
    memory: Option<PathBuf>,
    kept: BTreeMap<String, Kept>,
    written: BTreeMap<String, Kept>,
    /// Whether the tool is reported as not working (FT-1438), and the polls
    /// in a row that said so.
    standing: Standing,
    failed_polls: u32,
    degraded: Option<String>,
}

impl Smart {
    /// A poller.
    pub fn new(smartctl: String, devices: Vec<String>, interval: Duration) -> Smart {
        Smart {
            smartctl,
            devices,
            interval,
            last: BTreeMap::new(),
            memory: None,
            kept: BTreeMap::new(),
            written: BTreeMap::new(),
            standing: Standing::default(),
            failed_polls: 0,
            degraded: None,
        }
    }

    /// Keep the counters in `path` across restarts.
    #[must_use]
    pub fn with_memory(mut self, path: PathBuf) -> Smart {
        let mut text = Vec::new();
        if std::fs::File::open(&path)
            .is_ok_and(|f| f.take(MAX_MEMORY).read_to_end(&mut text).is_ok())
        {
            self.kept = serde_json::from_slice(&text).unwrap_or_default();
            self.written.clone_from(&self.kept);
        }
        self.standing = Standing::load(path.with_file_name("smart.tool.json"));
        self.memory = Some(path);
        self
    }

    /// A poll's outcome: a tool that did not work twice in a row is reported
    /// as that, not as a stalled collector, and taken back when it works.
    fn outcome(
        &mut self,
        device: &str,
        now_ms: i64,
        errors: &[String],
        out: &mut Vec<Event>,
    ) -> Result<(), String> {
        self.degraded = None;
        if errors.is_empty() {
            self.failed_polls = 0;
            self.standing
                .ended(standing::SMARTCTL, device, Source::Smart, now_ms, out);
            self.standing.save();
            return Ok(());
        }
        let why = errors.join("; ");
        // never installed here: nothing to report (FT-1385)
        let never = self.devices.is_empty()
            && self.kept.is_empty()
            && self.last.is_empty()
            && !self.standing.is_open(standing::SMARTCTL);
        if never && not_present(&why) {
            return Err(why);
        }
        self.failed_polls = self.failed_polls.saturating_add(1);
        // once may be chance: the early retry asks again
        if self.failed_polls < 2 && !self.standing.is_open(standing::SMARTCTL) {
            return Err(why);
        }
        let line = Event::new(
            device,
            Source::Smart,
            now_ms,
            Severity::Warning,
            format!("smartctl cannot check the drives: {}", cut(&why, 200)),
        );
        self.standing.holds(standing::SMARTCTL, line, out);
        self.standing.save();
        self.degraded = Some(why);
        Ok(())
    }

    fn remember(&mut self) {
        let Some(path) = &self.memory else { return };
        if self.kept != self.written
            && let Ok(text) = serde_json::to_vec(&self.kept)
            && crate::util::write_atomic(path, &text, 0o600).is_ok()
        {
            self.written.clone_from(&self.kept);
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

    fn degraded(&self) -> Option<String> {
        self.degraded.clone()
    }

    fn poll(&mut self, device: &str, now_ms: i64, out: &mut Vec<Event>) -> Result<(), String> {
        let t = Duration::from_secs(60);
        let targets: Vec<(String, String)> = if self.devices.is_empty() {
            let scan = run_cmd(&[self.smartctl.clone(), "--scan".into(), "-j".into()], t)
                .and_then(|o| parse_scan(&o.stdout));
            match scan {
                Ok(t) => t,
                Err(e) => return self.outcome(device, now_ms, &[e], out),
            }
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
            let ask = |argv: &[String]| {
                let o = run_cmd(argv, t)?;
                let r = parse_report(&o.stdout)?;
                match open_failure(&o.stdout, &r) {
                    Some(why) => Err(why),
                    None => Ok(r),
                }
            };
            let mut res = ask(&argv);
            // A SATA disk behind a USB bridge or an HBA is scanned as
            // `scsi` and then answers with no health data: ask it again
            // as `-d sat`.
            // Opening it as `scsi` may fail outright; `sat` may still work.
            if kind == "scsi"
                && !res
                    .as_ref()
                    .is_ok_and(|r| r.passed.is_some() || r.model.is_some())
            {
                let mut sat = argv.clone();
                if let Some(i) = sat.iter().position(|a| a == "scsi") {
                    sat[i] = "sat".into();
                }
                if let Ok(r) = ask(&sat)
                    && (r.passed.is_some() || r.model.is_some())
                {
                    res = Ok(r);
                }
            }
            match res {
                Ok(r) => {
                    // By the disk, not the name: two can swap names.
                    let prev = self
                        .last
                        .get(&dev)
                        .filter(|p| p.identity == r.identity)
                        .cloned()
                        .or_else(|| {
                            let kept = self.kept.get(r.identity.as_ref()?)?;
                            kept.before(&r)
                        });
                    out.extend(events(device, now_ms, &r, prev.as_ref()));
                    if let Some(id) = &r.identity {
                        let kept = Kept {
                            model: r.model.clone(),
                            power_on_hours: r.power_on_hours,
                            counters: r.counters.clone(),
                        };
                        self.kept.insert(id.clone(), kept);
                    }
                    self.last.insert(dev, r);
                }
                Err(e) => errors.push(format!("{dev}: {e}")),
            }
        }
        self.remember();
        self.outcome(device, now_ms, &errors, out)
    }
}
