//! The service's own cgroup use against its limits (FT-2016): tasks and
//! memory. A value that was not read is `None`, never zero.

use crate::memory::ProcessMemory;
use serde_json::{Value, json};
use std::path::Path;

/// What `@system` says when the kernel's memory controller is off for the
/// service: a limit written in the unit does nothing then (FT-1913).
pub const NOT_ENFORCED: &str = "limit not enforced on this machine";

/// From this share of a limit on, [`warnings`] says so.
const WARN_PCT: u128 = 80;

/// One limit as the cgroup file has it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limit {
    At(u64),
    /// The file says `max`: there is no limit.
    NoLimit,
}

impl Limit {
    fn parse(text: &str) -> Option<Limit> {
        match text.trim() {
            "max" => Some(Limit::NoLimit),
            n => n.parse().ok().map(Limit::At),
        }
    }

    fn number(self) -> Option<u64> {
        match self {
            Limit::At(n) => Some(n),
            Limit::NoLimit => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ServiceLimits {
    pub tasks_current: Option<u64>,
    pub tasks_max: Option<Limit>,
    pub memory_current: Option<u64>,
    pub memory_high: Option<Limit>,
    pub memory_max: Option<Limit>,
    /// File cache the kernel can take back (`memory.stat` `inactive_file`).
    pub memory_inactive_file: Option<u64>,
    /// The process's own resident memory, read only when the cgroup has no
    /// memory figure.
    pub memory_process: Option<u64>,
    /// `Some(false)`: the machine or the unit has no memory controller.
    pub memory_enforced: Option<bool>,
}

/// The cgroup v2 path of this process from `/proc/self/cgroup`, only when it
/// is a systemd service's own. A login session or a shell has other limits
/// than FlynnOS, so it is not read.
fn own_service(text: &str) -> Option<&str> {
    let path = text
        .lines()
        .find_map(|l| l.strip_prefix("0::/"))?
        .trim_end();
    (path.ends_with(".service") && path.split('/').all(|c| c != "..")).then_some(path)
}

/// Read the limits of this process's service under `root` (`/` on a real
/// machine). `None` when there is nothing to read.
pub(crate) fn read(root: &Path, read: impl Fn(&Path) -> Option<String>) -> Option<ServiceLimits> {
    let cgroup = read(&root.join("proc/self/cgroup"))?;
    let dir = root.join("sys/fs/cgroup").join(own_service(&cgroup)?);
    let number = |f: &str| read(&dir.join(f))?.trim().parse::<u64>().ok();
    let limit = |f: &str| Limit::parse(&read(&dir.join(f))?);
    let mut l = ServiceLimits {
        tasks_current: number("pids.current"),
        tasks_max: limit("pids.max"),
        memory_current: number("memory.current"),
        memory_high: limit("memory.high"),
        memory_max: limit("memory.max"),
        memory_inactive_file: read(&dir.join("memory.stat")).and_then(|t| {
            let n = t.lines().find_map(|l| l.strip_prefix("inactive_file "))?;
            n.trim().parse().ok()
        }),
        memory_process: None,
        memory_enforced: None,
    };
    if l.memory_max.is_some() || l.memory_high.is_some() {
        l.memory_enforced = Some(true);
    } else if self::read_controllers(root, &read).is_some() {
        // cgroup v2 is there and the service has no memory limit file
        l.memory_enforced = Some(false);
    }
    if l.memory_current.is_none() {
        l.memory_process = ProcessMemory::read(root, &read).and_then(|m| m.resident);
    }
    (l != ServiceLimits::default()).then_some(l)
}

/// The controllers the machine's cgroup tree has.
fn read_controllers(root: &Path, read: &impl Fn(&Path) -> Option<String>) -> Option<String> {
    read(&root.join("sys/fs/cgroup/cgroup.controllers"))
}

impl ServiceLimits {
    /// The `service_limits` block of `@system`. A limit is a number, `"max"`
    /// (none set) or null (not read). Memory's `pct` is against `memory.max`,
    /// else against `memory.high`.
    pub(crate) fn json(&self) -> Value {
        let limit = |l: Option<Limit>| match l {
            Some(Limit::At(n)) => json!(n),
            Some(Limit::NoLimit) => json!("max"),
            None => Value::Null,
        };
        let pct = |used: Option<u64>, of: Option<u64>| {
            let p = crate::model::pct(used?, of?)?;
            Some((p * 10.0).round() / 10.0)
        };
        let number = |l: Option<Limit>| l.and_then(Limit::number);
        let ceiling = number(self.memory_max).or(number(self.memory_high));
        let current = self.memory_current.or(self.memory_process);
        let mut out = json!({
            "tasks": {
                "current": self.tasks_current,
                "max": limit(self.tasks_max),
                "pct": pct(self.tasks_current, number(self.tasks_max)),
            },
            "memory": {
                "current_bytes": current,
                "inactive_file_bytes": self.memory_inactive_file,
                "high_bytes": limit(self.memory_high),
                "max_bytes": limit(self.memory_max),
                "pct": pct(current, ceiling),
            },
        });
        let m = &mut out["memory"];
        if self.memory_current.is_none() && self.memory_process.is_some() {
            m["current_from"] = json!("process resident memory");
        }
        if self.memory_enforced == Some(false) {
            m["enforced"] = json!(false);
            m["note"] = json!(NOT_ENFORCED);
        }
        out
    }
}

/// Plain-words lines for an `@system` snapshot whose tasks or memory are at or
/// above 80% of the limit. Empty when they are not, or were not read. Memory
/// is counted without the reclaimable file cache, when that was read. Also a
/// line when the newest backup is old, missing or cannot be seen.
pub fn warnings(snapshot: &Value) -> Vec<String> {
    let num = |p: &str| snapshot.pointer(p).and_then(Value::as_u64);
    let close = |used: u64, of: u64| of > 0 && u128::from(used) * 100 >= u128::from(of) * WARN_PCT;
    let mut out = Vec::new();
    if let (Some(used), Some(of)) = (
        num("/service_limits/tasks/current"),
        num("/service_limits/tasks/max"),
    ) && close(used, of)
    {
        out.push(format!(
            "FlynnOS is using {used} of {of} tasks: close to its limit"
        ));
    }
    if let (Some(used), Some(of)) = (
        num("/service_limits/memory/current_bytes"),
        num("/service_limits/memory/max_bytes").or(num("/service_limits/memory/high_bytes")),
    ) {
        let cache = num("/service_limits/memory/inactive_file_bytes").unwrap_or(0);
        let used = used.saturating_sub(cache);
        if close(used, of) {
            out.push(format!(
                "FlynnOS is using {} of {} MiB of memory: close to its limit",
                used >> 20,
                of >> 20
            ));
        }
    }
    out.extend(backup_warning(snapshot));
    out
}

/// The nightly backup may not be older than this (docs/design/backups.md).
const BACKUP_STALE_MS: u64 = 36 * 3_600_000;

/// A warning when the newest backup is old, missing or cannot be seen. Silent
/// only for a fresh one, before the first look, and on macOS, where no backup
/// is collected. Both times are the snapshot's own.
fn backup_warning(snapshot: &Value) -> Option<String> {
    if snapshot["source"] == "macos" {
        return None;
    }
    if snapshot["backup"].is_null() {
        // collected and still null: the folder is not there or not readable
        snapshot.pointer("/collected_ms/backup")?;
        return Some(
            "no backup can be seen: the backup folder is missing or cannot be read".into(),
        );
    }
    let Some(made) = snapshot
        .pointer("/backup/modified_ms")
        .and_then(Value::as_u64)
    else {
        return Some("there is no backup in the backup folder".into());
    };
    let age = snapshot["at_ms"].as_u64()?.saturating_sub(made);
    (age > BACKUP_STALE_MS).then(|| {
        format!(
            "the newest backup is {} hours old: the nightly backup is not running",
            age / 3_600_000
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    const UNIT: &str = "system.slice/example.service";

    /// A synthetic `/proc/self/cgroup` and the service's cgroup files.
    fn tree(name: &str, cgroup: &str, files: &[(&str, &str)]) -> PathBuf {
        let root = std::env::temp_dir().join(format!("limits-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let dir = root.join("sys/fs/cgroup").join(UNIT);
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir_all(root.join("proc/self")).unwrap();
        fs::write(root.join("proc/self/cgroup"), cgroup).unwrap();
        for (f, body) in files {
            fs::write(dir.join(f), body).unwrap();
        }
        root
    }

    fn take(root: PathBuf) -> Option<ServiceLimits> {
        let l = read(&root, |p| fs::read_to_string(p).ok());
        let _ = fs::remove_dir_all(root);
        l
    }

    fn snap(l: ServiceLimits) -> Value {
        json!({"service_limits": l.json()})
    }

    #[test]
    fn numbers_pct_and_warnings_at_80() {
        let l = take(tree(
            "full",
            &format!("0::/{UNIT}\n"),
            &[
                ("pids.current", "52\n"),
                ("pids.max", "64\n"),
                ("memory.current", "741343232\n"),
                ("memory.high", "671088640\n"),
                ("memory.max", "805306368\n"),
            ],
        ))
        .unwrap();
        let j = l.json();
        assert_eq!(j["tasks"], json!({"current": 52, "max": 64, "pct": 81.3}));
        assert_eq!(j["memory"]["pct"], 92.1);
        assert_eq!(j["memory"]["high_bytes"], 671_088_640u64);
        assert_eq!(
            warnings(&snap(l)),
            [
                "FlynnOS is using 52 of 64 tasks: close to its limit",
                "FlynnOS is using 707 of 768 MiB of memory: close to its limit",
            ]
        );
    }

    #[test]
    fn file_cache_does_not_light_the_warning() {
        let files = [
            ("memory.current", "760000000\n"),
            ("memory.max", "805306368\n"),
            (
                "memory.stat",
                "anon 100000000\ninactive_file 600000000\nactive_file 5\n",
            ),
        ];
        let l = take(tree("cache", &format!("0::/{UNIT}\n"), &files)).unwrap();
        assert_eq!(l.json()["memory"]["inactive_file_bytes"], 600_000_000u64);
        assert!(warnings(&snap(l)).is_empty());
        // unread memory.stat: the whole count is what there is to go by
        let l = take(tree("nostat", &format!("0::/{UNIT}\n"), &files[..2])).unwrap();
        assert_eq!(warnings(&snap(l)).len(), 1);
    }

    #[test]
    fn the_line_starts_exactly_at_80() {
        let at = |used| ServiceLimits {
            tasks_current: Some(used),
            tasks_max: Some(Limit::At(100)),
            ..Default::default()
        };
        assert!(warnings(&snap(at(79))).is_empty());
        assert_eq!(warnings(&snap(at(80))).len(), 1);
    }

    #[test]
    fn max_means_no_limit() {
        let l = take(tree(
            "max",
            &format!("0::/{UNIT}\n"),
            &[
                ("pids.current", "60000\n"),
                ("pids.max", "max\n"),
                ("memory.current", "900\n"),
                ("memory.high", "1000\n"),
                ("memory.max", "max\n"),
            ],
        ))
        .unwrap();
        let j = l.json();
        assert_eq!(j["tasks"]["max"], "max");
        assert_eq!(j["tasks"]["pct"], Value::Null);
        // no hard limit: the soft one is the ceiling
        assert_eq!(j["memory"]["max_bytes"], "max");
        assert_eq!(j["memory"]["pct"], 90.0);
        assert_eq!(warnings(&snap(l)).len(), 1);
    }

    #[test]
    fn missing_files_are_null_not_zero() {
        let l = take(tree(
            "some",
            &format!("0::/{UNIT}\n"),
            &[("pids.current", "9\n"), ("memory.max", "junk\n")],
        ))
        .unwrap();
        let j = l.json();
        assert_eq!(j["tasks"], json!({"current": 9, "max": null, "pct": null}));
        assert_eq!(j["memory"]["current_bytes"], Value::Null);
        assert_eq!(j["memory"]["max_bytes"], Value::Null);
        assert!(warnings(&snap(l)).is_empty());
        let none = take(tree("none", &format!("0::/{UNIT}\n"), &[]));
        assert_eq!(none, None);
    }

    #[test]
    fn no_memory_controller_falls_back_to_the_process_and_says_so() {
        let root = tree(
            "off",
            &format!("0::/{UNIT}\n"),
            &[("pids.current", "35\n"), ("pids.max", "512\n")],
        );
        fs::write(
            root.join("sys/fs/cgroup/cgroup.controllers"),
            "cpuset cpu io pids\n",
        )
        .unwrap();
        fs::write(root.join("proc/self/status"), "VmRSS:\t  2048 kB\n").unwrap();
        let l = take(root).unwrap();
        let m = &l.json()["memory"];
        assert_eq!(m["current_bytes"], 2_097_152u64);
        assert_eq!(m["current_from"], "process resident memory");
        assert_eq!(m["enforced"], false);
        assert_eq!(m["note"], NOT_ENFORCED);
        assert_eq!(m["max_bytes"], Value::Null);
        assert_eq!(m["pct"], Value::Null);
        assert!(warnings(&snap(l)).is_empty());
    }

    #[test]
    fn only_a_service_cgroup_is_read() {
        for cgroup in [
            "0::/user.slice/user-1000.slice/session-3.scope\n",
            "0::/\n",
            "0::/system.slice/../example.service\n",
            "4:memory:/system.slice/example.service\n",
        ] {
            let files = [("pids.current", "1\n")];
            assert_eq!(take(tree("other", cgroup, &files)), None, "{cgroup}");
        }
        assert!(warnings(&json!({"service_limits": null})).is_empty());
    }

    #[test]
    fn a_backup_that_cannot_be_seen_or_is_old_is_a_warning() {
        const H: u64 = 3_600_000;
        let at = 1000 * H;
        let snap = |backup: Value| json!({"source": "linux", "at_ms": at, "collected_ms": {"backup": at}, "backup": backup});
        assert_eq!(
            warnings(&snap(Value::Null)),
            ["no backup can be seen: the backup folder is missing or cannot be read"]
        );
        assert_eq!(
            warnings(&snap(json!({"date": null, "modified_ms": null}))),
            ["there is no backup in the backup folder"]
        );
        assert_eq!(
            warnings(&snap(json!({"modified_ms": at - 37 * H}))),
            ["the newest backup is 37 hours old: the nightly backup is not running"]
        );
        assert!(warnings(&snap(json!({"modified_ms": at - 36 * H}))).is_empty());
        // not looked yet, or a machine that collects no backup
        assert!(warnings(&json!({"source": "linux", "at_ms": 0, "backup": null})).is_empty());
        let mut mac = snap(Value::Null);
        mac["source"] = json!("macos");
        assert!(warnings(&mac).is_empty());
    }
}
