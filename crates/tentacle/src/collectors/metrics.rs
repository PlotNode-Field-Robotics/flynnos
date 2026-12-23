//! Metrics from /proc and /sys: pressure (PSI) for cpu, io and memory,
//! /proc/meminfo, the load average, disk fill per mounted file system and
//! hwmon temperatures.
//!
//! Each poll sends samples (`fields.sample` = `metrics`, `disk`,
//! `temperature`), which the pipeline does not deduplicate and which feed
//! its trend and disk-full detectors ([`crate::conditions`]), plus a warning
//! when a sensor crosses its threshold.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use kora_core::{Event, Severity, Source};

use super::{Poll, cut};
use crate::conditions::FIELD_MOUNT_KEY;
use crate::util::Edge;

/// One PSI line's averages.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Pressure {
    /// avg10.
    pub avg10: f64,
    /// avg60.
    pub avg60: f64,
    /// avg300.
    pub avg300: f64,
}

/// Parse a /proc/pressure file: (`some`, `full`).
pub fn parse_psi(text: &str) -> (Option<Pressure>, Option<Pressure>) {
    let mut some = None;
    let mut full = None;
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let kind = parts.next();
        let mut p = Pressure::default();
        for kv in parts {
            if let Some((k, v)) = kv.split_once('=') {
                let v: f64 = v.parse().unwrap_or(0.0);
                match k {
                    "avg10" => p.avg10 = v,
                    "avg60" => p.avg60 = v,
                    "avg300" => p.avg300 = v,
                    _ => {}
                }
            }
        }
        match kind {
            Some("some") => some = Some(p),
            Some("full") => full = Some(p),
            _ => {}
        }
    }
    (some, full)
}

/// Parse /proc/meminfo into kB values.
pub fn parse_meminfo(text: &str) -> BTreeMap<String, u64> {
    text.lines()
        .filter_map(|l| {
            let (k, rest) = l.split_once(':')?;
            let v = rest.split_whitespace().next()?.parse().ok()?;
            Some((k.trim().to_string(), v))
        })
        .collect()
}

/// Parse /proc/loadavg: (1, 5, 15 minutes).
pub fn parse_loadavg(text: &str) -> Option<(f64, f64, f64)> {
    let mut p = text.split_whitespace();
    Some((
        p.next()?.parse().ok()?,
        p.next()?.parse().ok()?,
        p.next()?.parse().ok()?,
    ))
}

/// File systems worth reporting (local, on a block device or ZFS).
pub const FS_TYPES: &[&str] = &[
    "ext2", "ext3", "ext4", "xfs", "btrfs", "vfat", "exfat", "ntfs", "ntfs3", "fuseblk", "f2fs",
    "zfs", "jfs", "reiserfs", "bcachefs",
];

/// One mount.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
    /// The source device.
    pub source: String,
    /// The mount point.
    pub target: String,
    /// The file system type.
    pub fstype: String,
    /// The file system itself is read-only.
    pub read_only: bool,
}

/// Parse /proc/self/mountinfo, keeping local file systems, one entry per
/// source device.
///
/// Read-only is what the file system itself says (the options after ` - `),
/// not the mount's own options: under `ProtectSystem=strict` the Tentacle
/// sees every disk mounted `ro` while the host writes to it.
///
/// Of a source's mount points the one showing the whole file system is kept
/// (not a bind mount of a folder in it). A mount point hidden under a later
/// mount is left out: `statvfs` there would answer for the other one.
pub fn parse_mountinfo(text: &str) -> Vec<Mount> {
    struct Line<'a> {
        root: String,
        target: String,
        fstype: &'a str,
        source: &'a str,
        read_only: bool,
    }
    let lines: Vec<Line<'_>> = text
        .lines()
        .filter_map(|line| {
            // `id parent major:minor root target options [optional]... -
            // fstype source super-options`
            let (mount, fs) = line.split_once(" - ")?;
            let mut m = mount.split(' ').skip(3);
            let (root, target) = (m.next()?, m.next()?);
            let mut f = fs.split(' ');
            let (fstype, source, options) = (f.next()?, f.next()?, f.next()?);
            Some(Line {
                root: unescape_octal(root),
                target: unescape_octal(target),
                fstype,
                source,
                read_only: options.split(',').any(|o| o == "ro"),
            })
        })
        .collect();
    // the last mount on a target is the one that is seen there
    let top: BTreeMap<&str, usize> = lines
        .iter()
        .enumerate()
        .map(|(i, l)| (l.target.as_str(), i))
        .collect();
    let mut best: BTreeMap<&str, usize> = BTreeMap::new();
    let rank = |i: usize| (lines[i].root != "/", lines[i].root.len(), i);
    for (i, l) in lines.iter().enumerate() {
        if !FS_TYPES.contains(&l.fstype) || top.get(l.target.as_str()) != Some(&i) {
            continue;
        }
        let kept = best.entry(l.source).or_insert(i);
        if rank(i) < rank(*kept) {
            *kept = i;
        }
    }
    let mut kept: Vec<usize> = best.into_values().collect();
    kept.sort_unstable();
    kept.into_iter()
        .map(|i| {
            let l = &lines[i];
            Mount {
                source: l.source.to_string(),
                target: l.target.clone(),
                fstype: l.fstype.to_string(),
                read_only: l.read_only,
            }
        })
        .collect()
}

/// Parse /proc/self/mounts, for when mountinfo cannot be read: one entry
/// per source. Nothing is called read-only, because the options here are the
/// sandbox's, and a disk wrongly taken as read-only is never reported full.
/// (Disc images and squashfs are not in [`FS_TYPES`] at all.)
pub fn parse_mounts(text: &str) -> Vec<Mount> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for line in text.lines() {
        let mut p = line.split_whitespace();
        let (Some(src), Some(tgt), Some(fs)) = (p.next(), p.next(), p.next()) else {
            continue;
        };
        if !FS_TYPES.contains(&fs) {
            continue;
        }
        if !seen.insert(src.to_string()) {
            continue;
        }
        out.push(Mount {
            source: src.to_string(),
            target: unescape_octal(tgt),
            fstype: fs.to_string(),
            read_only: false,
        });
    }
    out
}

fn unescape_octal(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\'
            && i + 4 <= b.len()
            && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c))
            && let Ok(v) = u8::from_str_radix(&String::from_utf8_lossy(&b[i + 1..i + 4]), 8)
        {
            out.push(v);
            i += 4;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Read the hwmon temperatures under `<sys>/class/hwmon`: sensor key
/// (`temp_<chip>_<label>`) to Celsius.
pub fn read_hwmon(sys_root: &Path) -> BTreeMap<String, f64> {
    let mut out = BTreeMap::new();
    let Ok(dirs) = std::fs::read_dir(sys_root.join("class/hwmon")) else {
        return out;
    };
    let mut dirs: Vec<PathBuf> = dirs.filter_map(|d| d.ok().map(|d| d.path())).collect();
    dirs.sort();
    for d in dirs.into_iter().take(64) {
        let chip = std::fs::read_to_string(d.join("name"))
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let Ok(files) = std::fs::read_dir(&d) else {
            continue;
        };
        let mut names: Vec<String> = files
            .filter_map(|f| f.ok().and_then(|f| f.file_name().into_string().ok()))
            .filter(|n| n.starts_with("temp") && n.ends_with("_input"))
            .collect();
        names.sort();
        for n in names.into_iter().take(32) {
            let idx = n.trim_start_matches("temp").trim_end_matches("_input");
            let Some(milli) = std::fs::read_to_string(d.join(&n))
                .ok()
                .and_then(|s| s.trim().parse::<i64>().ok())
            else {
                continue;
            };
            let label = std::fs::read_to_string(d.join(format!("temp{idx}_label")))
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|_| idx.to_string());
            let key = sensor_key(&chip, &label);
            out.insert(key, milli as f64 / 1000.0);
        }
    }
    out
}

/// `temp_<chip>_<label>` with only `a-z 0-9 _`.
pub fn sensor_key(chip: &str, label: &str) -> String {
    let clean = |s: &str| -> String {
        s.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '_'
                }
            })
            .collect::<String>()
            .trim_matches('_')
            .to_string()
    };
    cut(&format!("temp_{}_{}", clean(chip), clean(label)), 60).to_string()
}

fn pct(used: f64, total: f64) -> f64 {
    if total <= 0.0 {
        0.0
    } else {
        (used / total * 1000.0).round() / 10.0
    }
}

/// The metrics poller.
pub struct Metrics {
    proc_root: PathBuf,
    sys_root: PathBuf,
    interval: Duration,
    disk_sample_every: Duration,
    last_disk_sample_ms: Option<i64>,
    temp_warn_c: f64,
    temp_edges: BTreeMap<String, Edge>,
    statvfs: fn(&Path) -> Result<crate::sys::FsStat, String>,
}

impl Metrics {
    /// A poller.
    pub fn new(
        proc_root: PathBuf,
        sys_root: PathBuf,
        interval: Duration,
        disk_sample_every: Duration,
        temp_warn_c: f64,
    ) -> Metrics {
        Metrics {
            proc_root,
            sys_root,
            interval,
            disk_sample_every,
            last_disk_sample_ms: None,
            temp_warn_c,
            temp_edges: BTreeMap::new(),
            statvfs: crate::sys::statvfs,
        }
    }

    /// Ask `f`, not the system, how full a mount is (tests).
    pub fn with_statvfs(mut self, f: fn(&Path) -> Result<crate::sys::FsStat, String>) -> Metrics {
        self.statvfs = f;
        self
    }

    fn read(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.proc_root.join(name)).ok()
    }

    /// The system sample.
    pub fn system_sample(&self, device: &str, now_ms: i64) -> Event {
        let mut e = Event::new(
            device,
            Source::Metrics,
            now_ms,
            Severity::Info,
            "metrics sample",
        )
        .with_field("sample", "metrics");
        for what in ["cpu", "io", "memory"] {
            if let Some(t) = self.read(&format!("pressure/{what}")) {
                let (some, full) = parse_psi(&t);
                if let Some(s) = some {
                    e = e
                        .with_field(format!("psi_{what}_some_avg10"), s.avg10.to_string())
                        .with_field(format!("psi_{what}_some_avg60"), s.avg60.to_string())
                        .with_field(format!("psi_{what}_some_avg300"), s.avg300.to_string());
                }
                if let Some(f) = full
                    && what != "cpu"
                {
                    e = e.with_field(format!("psi_{what}_full_avg60"), f.avg60.to_string());
                }
            }
        }
        if let Some(t) = self.read("meminfo") {
            let m = parse_meminfo(&t);
            if let (Some(total), Some(avail)) = (m.get("MemTotal"), m.get("MemAvailable")) {
                e = e
                    .with_field("mem_total_kb", total.to_string())
                    .with_field("mem_available_kb", avail.to_string())
                    .with_field(
                        "mem_used_pct",
                        pct(total.saturating_sub(*avail) as f64, *total as f64).to_string(),
                    );
            }
            if let (Some(total), Some(free)) = (m.get("SwapTotal"), m.get("SwapFree"))
                && *total > 0
            {
                e = e.with_field(
                    "swap_used_pct",
                    pct(total.saturating_sub(*free) as f64, *total as f64).to_string(),
                );
            }
        }
        if let Some((l1, l5, l15)) = self.read("loadavg").as_deref().and_then(parse_loadavg) {
            e = e
                .with_field("load1", l1.to_string())
                .with_field("load5", l5.to_string())
                .with_field("load15", l15.to_string());
        }
        e
    }
}

impl Poll for Metrics {
    fn name(&self) -> &'static str {
        "metrics"
    }

    fn interval(&self) -> Duration {
        self.interval
    }

    fn poll(&mut self, device: &str, now_ms: i64, out: &mut Vec<Event>) -> Result<(), String> {
        out.push(self.system_sample(device, now_ms));
        let remind = 6 * 3600 * 1000;
        let mounts = match self.read("self/mountinfo") {
            Some(t) => parse_mountinfo(&t),
            None => self
                .read("self/mounts")
                .map(|t| parse_mounts(&t))
                .unwrap_or_default(),
        };
        // Disk samples go out every `disk_sample_every` (FT-838); the
        // pipeline judges from them whether a disk is full (FT-1558).
        let disk_samples = self.last_disk_sample_ms.is_none_or(|t| {
            now_ms.saturating_sub(t) >= self.disk_sample_every.as_millis() as i64 || now_ms < t
        });
        if disk_samples {
            self.last_disk_sample_ms = Some(now_ms);
        }
        for m in mounts.into_iter().take(64) {
            let Ok(st) = (self.statvfs)(Path::new(&m.target)) else {
                continue;
            };
            if st.total == 0 {
                continue;
            }
            // Used as df shows it: total minus what is free for root.
            let used = st.total.saturating_sub(st.free) as f64;
            let usable = used + st.avail as f64;
            let used_pct = pct(used, usable);
            if disk_samples {
                let mut e = Event::new(
                    device,
                    Source::Metrics,
                    now_ms,
                    Severity::Info,
                    format!("disk sample {}", m.target),
                )
                .with_field("sample", "disk")
                .with_field("mount", cut(&m.target, 200))
                .with_field(FIELD_MOUNT_KEY, cut(&m.target, 400))
                .with_field("fstype", m.fstype.clone())
                .with_field("used_pct", used_pct.to_string())
                .with_field("free_bytes", st.avail.to_string())
                .with_field("inodes_free", st.inodes_free.to_string());
                if m.read_only {
                    e = e.with_field("ro", "yes");
                }
                out.push(e);
            }
        }
        let temps = read_hwmon(&self.sys_root);
        if !temps.is_empty() {
            let mut e = Event::new(
                device,
                Source::Metrics,
                now_ms,
                Severity::Info,
                "temperature sample",
            )
            .with_field("sample", "temperature");
            for (k, c) in temps.iter().take(40) {
                e = e.with_field(k.clone(), c.to_string());
            }
            out.push(e);
            for (k, c) in &temps {
                let edge = self.temp_edges.entry(k.clone()).or_default();
                if *c >= self.temp_warn_c {
                    if edge.bad(now_ms, remind) {
                        out.push(
                            Event::new(
                                device,
                                Source::Metrics,
                                now_ms,
                                Severity::Warning,
                                format!("temperature {k} is {c}C, above {}C", self.temp_warn_c),
                            )
                            .with_field("sensor", k.clone())
                            .with_field("temp_c", c.to_string()),
                        );
                    }
                } else {
                    edge.good();
                }
            }
        }
        Ok(())
    }
}
