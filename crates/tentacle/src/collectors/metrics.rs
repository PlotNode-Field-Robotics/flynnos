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

use crate::util::run_cmd;
use kora_core::{Event, Severity, Source};

use super::{Poll, cut};
use crate::conditions::{DISK_CLEAR_MARGIN_PCT, FIELD_MOUNT_KEY};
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
                read_only: says_read_only(options),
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

/// Do a file system's own options (after ` - `) say it is read-only? Since
/// Linux 6.12 ext4's `errors=remount-ro` no longer sets `ro` there; later
/// kernels say `emergency_ro`, and `shutdown` takes no write either.
pub fn says_read_only(options: &str) -> bool {
    options
        .split(',')
        .any(|o| matches!(o, "ro" | "emergency_ro" | "shutdown"))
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

/// One ZFS pool, from `zpool list -Hp -o name,size,alloc,free` (bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Zpool {
    /// The pool's name.
    pub name: String,
    /// Bytes in use.
    pub alloc: u64,
    /// Bytes free.
    pub free: u64,
}

/// Parse the output of [`ZPOOL_LIST`]. A line that is not four tab-separated
/// values with numbers (a faulted pool says `-`) is left out.
pub fn parse_zpool(text: &str) -> BTreeMap<String, Zpool> {
    text.lines()
        .filter_map(|l| {
            let mut f = l.split('\t');
            let name = f.next()?;
            let _size: u64 = f.next()?.trim().parse().ok()?;
            let alloc = f.next()?.trim().parse().ok()?;
            let free = f.next()?.trim().parse().ok()?;
            let p = Zpool {
                name: name.to_string(),
                alloc,
                free,
            };
            Some((p.name.clone(), p))
        })
        .collect()
}

impl Zpool {
    /// Percent of the pool that is allocated (`zpool list`'s CAP).
    pub fn used_pct(&self) -> f64 {
        pct(self.alloc as f64, self.alloc as f64 + self.free as f64)
    }
}

/// The unprivileged pool listing.
pub const ZPOOL_LIST: &[&str] = &["zpool", "list", "-Hp", "-o", "name,size,alloc,free"];
/// Its time limit.
const ZPOOL_LIMIT: Duration = Duration::from_secs(10);
/// Disk sample rounds a `zpool` that worked before may fail while ZFS disks
/// are simply not sampled: fewer than the rounds after which a disk that is
/// not sampled counts as unmounted.
const ZPOOL_HOLD_ROUNDS: u32 = 5;

fn zpool_list() -> Result<String, String> {
    let argv: Vec<String> = ZPOOL_LIST.iter().map(|s| (*s).to_string()).collect();
    let o = run_cmd(&argv, ZPOOL_LIMIT)?;
    if o.code != Some(0) {
        return Err(format!(
            "zpool list: exit {}",
            o.code.map_or("unknown".into(), |c| c.to_string())
        ));
    }
    Ok(String::from_utf8_lossy(&o.stdout).into_owned())
}

/// Has a dataset clearly less room than its neighbours, as with a quota?
/// `others` is the most any other mounted dataset of the pool has free:
/// without a quota they all have the same, after slop and parity.
pub fn short_of_room(avail: u64, pool: &Zpool, others: u64) -> bool {
    let room = others.min(pool.free);
    avail < room - room / 4
}

/// Which of a pool's mounts stands for it is the least by this: `/`, else the
/// pool's own dataset, else the shortest mount point.
pub fn pool_order<'a>(target: &'a str, source: &str, pool: &str) -> (bool, bool, usize, &'a str) {
    (target != "/", source != pool, target.len(), target)
}

/// The pool a ZFS mount source (`pool/dataset`, `pool/ds@snap`) is in.
pub fn pool_of(source: &str) -> &str {
    source.split(['/', '@']).next().unwrap_or(source)
}

/// What the ZFS cache would give back when memory is wanted, in kB: its size
/// less its floor (`c_min`). The kernel counts the cache as used, so without
/// this a ZFS box looks short of memory. 0 where there is no ZFS.
pub fn arc_reclaimable_kb(arcstats: &str) -> u64 {
    let get = |name: &str| -> u64 {
        arcstats
            .lines()
            .find_map(|l| {
                let mut f = l.split_whitespace();
                (f.next()? == name).then(|| f.nth(1)?.parse().ok())?
            })
            .unwrap_or(0)
    };
    get("size").saturating_sub(get("c_min")) / 1024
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
    zpool: Box<dyn FnMut() -> Result<String, String> + Send>,
    /// `zpool` has answered since the start.
    zpool_worked: bool,
    /// Rounds in a row in which it did not.
    zpool_failures: u32,
    /// It was said that the figures are per dataset.
    zpool_said: bool,
    /// The fill that counts as nearly full.
    disk_limit: f64,
    /// This round's list of datasets was cut short.
    list_cut: bool,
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
            zpool: Box::new(zpool_list),
            zpool_worked: false,
            zpool_failures: 0,
            zpool_said: false,
            disk_limit: 90.0,
            list_cut: false,
        }
    }

    /// The configured fill that counts as nearly full.
    pub fn with_disk_limit(mut self, pct: f64) -> Metrics {
        self.disk_limit = pct;
        self
    }

    /// Ask `f`, not the system, how full a mount is (tests).
    pub fn with_statvfs(mut self, f: fn(&Path) -> Result<crate::sys::FsStat, String>) -> Metrics {
        self.statvfs = f;
        self
    }

    /// Ask `f`, not the `zpool` program, for the pool list (tests).
    pub fn with_zpool(
        mut self,
        f: impl FnMut() -> Result<String, String> + Send + 'static,
    ) -> Metrics {
        self.zpool = Box::new(f);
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
                let arc = self
                    .read("spl/kstat/zfs/arcstats")
                    .map_or(0, |t| arc_reclaimable_kb(&t));
                let avail = &avail.saturating_add(arc).min(*total);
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

/// The field on a pool's sample that lists its other datasets and their own
/// fill, `pct\0mount` pairs: a dataset's open report is kept and closed from
/// it. Taken off by the pipeline, never sent.
pub const FIELD_ZFS_QUIET: &str = "tentacle.zfs_quiet";
/// The field on the disk samples of a round whose list of disks or datasets
/// was cut short: a disk that is not in it may still be there. Taken off by
/// the pipeline, never sent.
pub const FIELD_LIST_CUT: &str = "tentacle.list_cut";
/// The field on a pool's sample that must end no report: a read-only dataset
/// is still nearly full. Taken off by the pipeline, never sent.
pub const FIELD_DISK_HOLD: &str = "tentacle.disk_hold";
/// The pipeline's own field on a pool's sample: the dataset whose figure it
/// is, when that is not the pool's mount. Removed there, never sent.
pub const FIELD_DISK_FROM: &str = "tentacle.disk_from";
/// Most datasets listed there.
const QUIET_MAX: usize = 256;

/// Most disks sampled in one round.
const MAX_DISKS: usize = 64;

/// What one disk sample stands for.
enum Figures {
    /// A file system, from `statvfs`.
    Fs,
    /// A whole ZFS pool, from `zpool list`.
    Pool {
        pool: Zpool,
        /// Its datasets that are not sampled.
        quiet: String,
        /// Read-only datasets left out of `fullest` that are still at or over
        /// the fill that ends a report, NUL between the mounts: a report about
        /// one of them does not end (FT-1857, FT-1863).
        held: String,
        /// `(fill, free, mount point)` of the fullest of those and of the
        /// mount itself, when that is fuller than the pool.
        fullest: Option<(f64, u64, String)>,
    },
    /// A dataset over the limit and fuller than its pool: at its quota.
    Quota,
    /// A ZFS dataset on its own, because the pool could not be read.
    Dataset,
}

impl Metrics {
    /// How full a mount is by its own figures, as `df` says it, and what it
    /// has free.
    fn own_fill(&self, target: &str) -> Option<(f64, u64)> {
        let st = (self.statvfs)(Path::new(target)).ok()?;
        let used = st.total.saturating_sub(st.free) as f64;
        (st.total > 0).then(|| (pct(used, used + st.avail as f64), st.avail))
    }

    /// The mounts to sample: one per file system, and one per ZFS pool when
    /// `zpool` answers, plus any dataset at its quota. A pool is sampled at
    /// `/` if it is mounted there, else at its root dataset's mount point,
    /// else at its shortest one, so that the name stays the same.
    fn by_pool(
        &mut self,
        device: &str,
        now_ms: i64,
        mounts: Vec<Mount>,
        out: &mut Vec<Event>,
    ) -> Vec<(Mount, Figures)> {
        let (zfs, rest): (Vec<Mount>, Vec<Mount>) =
            mounts.into_iter().partition(|m| m.fstype == "zfs");
        let mut all: Vec<(Mount, Figures)> = rest.into_iter().map(|m| (m, Figures::Fs)).collect();
        if zfs.is_empty() {
            return all;
        }
        let pools = (self.zpool)().and_then(|t| {
            let p = parse_zpool(&t);
            (!p.is_empty())
                .then_some(p)
                .ok_or_else(|| "zpool list named no pool".to_string())
        });
        let pools = match pools {
            Ok(p) => {
                self.zpool_worked = true;
                self.zpool_failures = 0;
                self.zpool_said = false;
                p
            }
            Err(why) => {
                self.zpool_failures = self.zpool_failures.saturating_add(1);
                // a moment's trouble: say nothing about the pools, so that a
                // full one is not taken for emptied by its datasets' figures
                if self.zpool_worked && self.zpool_failures <= ZPOOL_HOLD_ROUNDS {
                    return all;
                }
                if !self.zpool_said {
                    self.zpool_said = true;
                    out.push(Event::new(
                        device,
                        Source::Metrics,
                        now_ms,
                        Severity::Notice,
                        format!(
                            "ZFS pools cannot be read ({}): disk figures are per dataset, \
                             and a nearly full pool may look empty",
                            cut(&why, 120)
                        ),
                    ));
                }
                all.extend(zfs.into_iter().map(|m| (m, Figures::Dataset)));
                return all;
            }
        };
        let mut by_pool: BTreeMap<String, Vec<Mount>> = BTreeMap::new();
        for m in zfs {
            by_pool
                .entry(pool_of(&m.source).to_string())
                .or_default()
                .push(m);
        }
        for (name, mut list) in by_pool {
            let Some(pool) = pools.get(&name) else {
                all.extend(list.into_iter().map(|m| (m, Figures::Dataset)));
                continue;
            };
            let read_only = list.iter().all(|m| m.read_only);
            list.sort_by_cached_key(|m| {
                let (root, other, len, target) = pool_order(&m.target, &m.source, &name);
                (root, other, len, target.to_string())
            });
            let own: Vec<Option<(f64, u64)>> =
                list.iter().map(|m| self.own_fill(&m.target)).collect();
            let at_quota = |i: usize| {
                let Some((fill, avail)) = own[i] else {
                    return false;
                };
                let others = own
                    .iter()
                    .enumerate()
                    .filter(|(j, _)| *j != i)
                    .filter_map(|(_, o)| o.map(|o| o.1))
                    .max();
                // with no figures for the pool's mount, each full dataset
                // is said for itself
                fill >= self.disk_limit
                    && (own[0].is_none()
                        || fill > pool.used_pct()
                            && others.is_some_and(|o| short_of_room(avail, pool, o)))
            };
            let mut list = list.into_iter();
            let Some(mut first) = list.next() else {
                continue;
            };
            // what a reader of the pool's report must still be told of
            let mut fullest: Option<(f64, u64, String)> = None;
            let mut held: Vec<String> = Vec::new();
            let close_below = self.disk_limit - DISK_CLEAR_MARGIN_PCT;
            let mut see = |i: usize, m: &Mount| {
                let Some((fill, avail)) = own[i] else {
                    return;
                };
                if m.read_only {
                    // not reported; if a report was about it before it
                    // turned read-only, it is not emptied either
                    // (never a snapshot: none was writable to be reported)
                    if fill >= close_below
                        && fill > pool.used_pct()
                        && !m.source.contains('@')
                        && held.len() < QUIET_MAX
                    {
                        held.push(cut(&m.target, 400).to_string());
                    }
                } else if fill > fullest.as_ref().map_or(pool.used_pct(), |f| f.0) {
                    fullest = Some((fill, avail, m.target.clone()));
                }
            };
            see(0, &first);
            // the pool is read-only when all of it is
            first.read_only = read_only;
            let mut quiet = Vec::new();
            for (i, m) in list.enumerate().map(|(i, m)| (i + 1, m)) {
                let Some((fill, _)) = own[i] else {
                    continue;
                };
                if at_quota(i) {
                    all.push((m, Figures::Quota));
                    continue;
                }
                see(i, &m);
                if quiet.len() < 2 * QUIET_MAX {
                    quiet.push(fill.to_string());
                    quiet.push(cut(&m.target, 400).to_string());
                } else {
                    self.list_cut = true;
                }
            }
            let figures = Figures::Pool {
                pool: pool.clone(),
                quiet: quiet.join("\0"),
                held: held.join("\0"),
                fullest,
            };
            all.push((first, figures));
        }
        all
    }

    fn disks(&mut self, device: &str, now_ms: i64, mounts: Vec<Mount>, out: &mut Vec<Event>) {
        self.list_cut = false;
        let listed = self.by_pool(device, now_ms, mounts, out);
        let was_cut = self.list_cut || listed.len() > MAX_DISKS;
        for (m, figures) in listed.into_iter().take(MAX_DISKS) {
            let Ok(st) = (self.statvfs)(Path::new(&m.target)) else {
                continue;
            };
            if st.total == 0 {
                continue;
            }
            // Used as df shows it: total minus what is free for root.
            let used = st.total.saturating_sub(st.free) as f64;
            let usable = used + st.avail as f64;
            let own = pct(used, usable);
            // the pool's own dataset may be at a quota too
            let (used_pct, free) = match &figures {
                Figures::Pool {
                    fullest: Some(f), ..
                } => (f.0, f.1),
                // the root dataset's own `avail` leaves out parity and slop
                Figures::Pool { pool, .. } => (pool.used_pct(), pool.free.min(st.avail)),
                _ => (own, st.avail),
            };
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
            .with_field("free_bytes", free.to_string())
            .with_field("inodes_free", st.inodes_free.to_string());
            match figures {
                Figures::Fs => {}
                Figures::Quota => e = e.with_field("zfs", "dataset"),
                Figures::Pool {
                    quiet,
                    held,
                    fullest,
                    ..
                } => {
                    e = e.with_field("zfs", "pool");
                    if !held.is_empty() {
                        e = e.with_field(FIELD_DISK_HOLD, held);
                    }
                    if let Some((_, _, at)) = fullest.filter(|f| f.2 != m.target) {
                        e = e
                            .with_field("fullest", cut(&at, 200))
                            .with_field(FIELD_DISK_FROM, cut(&at, 400));
                    }
                    if !quiet.is_empty() {
                        e = e.with_field(FIELD_ZFS_QUIET, quiet);
                    }
                }
                Figures::Dataset => e = e.with_field("zfs", "per_dataset"),
            }
            if m.read_only {
                e = e.with_field("ro", "yes");
            }
            if was_cut {
                e = e.with_field(FIELD_LIST_CUT, "yes");
            }
            out.push(e);
        }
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
        if disk_samples {
            self.disks(device, now_ms, mounts, out);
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
