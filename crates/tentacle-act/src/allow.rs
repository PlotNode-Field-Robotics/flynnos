//! The compiled-in allowlist: which verbs this helper runs, how each
//! argument is checked, and the exact argv each one becomes.
//!
//! | verb | arguments | runs |
//! |---|---|---|
//! | `restart_unit`, `start_unit`, `stop_unit` | unit | `systemctl --no-ask-password <restart/start/stop> -- <unit>` |
//! | `reset_failed_unit` | unit | `systemctl --no-ask-password reset-failed -- <unit>` |
//! | `restart_container`, `start_container`, `stop_container` | container | `docker <restart/start/stop> -- <name>` |
//! | `pause` | `docker`, container / `unit`, unit | `docker stop -- <name>` / `systemctl stop -- <unit>` |
//! | `mount` | mount point | `mount -- <mount point>` (from fstab) |
//! | `wait_for_device` | uuid, duration (at most 10m) | waits for `/dev/disk/by-uuid/<uuid>`; runs nothing |
//! | `dpkg_configure` | none | `dpkg --configure -a` |
//! | `apt_simulate` | none | `apt-get -s upgrade` (changes nothing) |
//! | `time_sync` | none | `chronyc -a makestep` |
//! | `verify` | check and its argument | read-only: `mount_present`, `mount_missing`, `unit_active`, `container_running`, `container_stopped`, `container_healthy` |
//!
//! Argument checks:
//!
//! * a **unit** matches [`UNIT_PATTERN`]; one that a verb changes must also
//!   be on the config's `units` list and must not start with one of
//!   [`DENIED_UNITS`] (`sshd`, `ssh.`, `tentacle`, `systemd-`, `kvmd`, and
//!   the power, rescue and sleep units such as `reboot.`, `runlevel6.`,
//!   `shutdown.` and `suspend.`);
//! * a **container** matches [`CONTAINER_PATTERN`] and is on the config's
//!   `containers` list;
//! * a **mount point** is a plain absolute path (no `..`, no `//`, no
//!   trailing `/`) at or under one of the config's `mounts`;
//! * a **uuid** matches [`UUID_PATTERN`].
//!
//! Every other verb on kora-core's list (`reboot`, `apt_upgrade`,
//! `container_pull`, `run_maintenance`, the Kora-side `alert`, `ticket`
//! and `record`...) is refused here. Programs are named by absolute path;
//! nothing goes through a shell.

use std::sync::OnceLock;
use std::time::Duration;

use kora_core::Step;
use kora_core::dur::Dur;
use regex::Regex;

use crate::ActConfig;

/// A systemd unit name.
pub const UNIT_PATTERN: &str = r"^[A-Za-z0-9][A-Za-z0-9:_.@\-]{0,200}\.(service|socket|timer|mount|automount|path|target|swap)$";
/// A Docker container name.
pub const CONTAINER_PATTERN: &str = r"^[A-Za-z0-9][A-Za-z0-9_.\-]{0,127}$";
/// A file system UUID or label-style id as found under /dev/disk/by-uuid.
pub const UUID_PATTERN: &str = r"^[A-Za-z0-9][A-Za-z0-9\-]{0,63}$";
/// Longest `wait_for_device`.
pub const MAX_WAIT: Duration = Duration::from_secs(600);

/// `systemctl`.
pub const SYSTEMCTL: &str = "/usr/bin/systemctl";
/// `docker`.
pub const DOCKER: &str = "/usr/bin/docker";
/// `mount`.
pub const MOUNT: &str = "/usr/bin/mount";
/// `dpkg`.
pub const DPKG: &str = "/usr/bin/dpkg";
/// `apt-get`.
pub const APT_GET: &str = "/usr/bin/apt-get";
/// `chronyc`.
pub const CHRONYC: &str = "/usr/bin/chronyc";

/// Every verb this helper runs.
pub const VERBS: &[&str] = &[
    "restart_unit",
    "start_unit",
    "stop_unit",
    "reset_failed_unit",
    "restart_container",
    "start_container",
    "stop_container",
    "pause",
    "mount",
    "wait_for_device",
    "dpkg_configure",
    "apt_simulate",
    "time_sync",
    "verify",
];

/// A read-only check `verify:` can run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    /// The mount point is in /proc/self/mounts.
    MountPresent(String),
    /// The mount point is not in /proc/self/mounts.
    MountMissing(String),
    /// `systemctl is-active --quiet -- <unit>` exits 0.
    UnitActive(String),
    /// `docker inspect` says the container runs.
    ContainerRunning(String),
    /// `docker inspect` says the container does not run.
    ContainerStopped(String),
    /// `docker inspect` says the container is healthy.
    ContainerHealthy(String),
}

/// What one allowed action does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Run this argv (absolute program path, no shell).
    Exec(Vec<String>),
    /// Wait until this path exists, at most this long.
    WaitForPath(String, Duration),
    /// A read-only check.
    Verify(Check),
}

/// An allowed action, ready to run.
pub type ActionPlan = Action;

impl Action {
    /// The longest this action can take: a program's time limit plus the
    /// few seconds kept for its output, a wait's limit plus its slack, a
    /// check's own limit.
    pub fn budget(&self) -> Duration {
        match self {
            Action::Exec(_) => crate::run::EXEC_TIMEOUT + Duration::from_secs(5),
            Action::WaitForPath(_, d) => *d + Duration::from_secs(5),
            Action::Verify(_) => Duration::from_secs(35),
        }
    }

    /// A one-line description for the result.
    pub fn describe(&self) -> String {
        match self {
            Action::Exec(argv) => argv.join(" "),
            Action::WaitForPath(p, d) => format!("wait for {p} up to {}s", d.as_secs()),
            Action::Verify(c) => format!("verify {c:?}"),
        }
    }
}

fn re(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    // The patterns are constants covered by the tests.
    cell.get_or_init(|| Regex::new(pat).expect("allowlist pattern compiles"))
}

/// Is this a unit name the helper accepts?
pub fn unit_ok(s: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, UNIT_PATTERN).is_match(s)
}

/// Units the helper never touches, whatever the config says: anything
/// whose name starts with one of these. `kvmd` (FT-829): restarting or
/// stopping kvmd-otg drops the USB keyboard, mouse and drive of the machine
/// a PiKVM controls.
pub const DENIED_UNITS: &[&str] = &[
    "sshd",
    "ssh.",
    "ssh@",
    "tentacle",
    "systemd-",
    "dbus",
    "init.",
    "kvmd",
    // FT-1443: the power targets. Starting or restarting one reboots, halts
    // or powers off the machine. (`systemd-reboot`, `-poweroff`, `-halt`,
    // `-kexec` and the rest are already covered by `systemd-`.)
    "reboot.",
    "poweroff.",
    "halt.",
    "kexec.",
    "ctrl-alt-del.",
    "soft-reboot.",
    // Their old runlevel aliases, and everything else that takes the box
    // down or off the network: shutdown, rescue, emergency and sleep.
    "runlevel0.",
    "runlevel6.",
    "shutdown.",
    "rescue.",
    "emergency.",
    "suspend.",
    "hibernate.",
    "hybrid-sleep.",
    "suspend-then-hibernate.",
    "sleep.",
];

/// Is this unit on the never-touch list?
pub fn unit_denied(s: &str) -> bool {
    DENIED_UNITS.iter().any(|p| s.starts_with(p))
}

/// Is this a well-formed container name (list membership is separate)?
pub fn container_name_ok(s: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, CONTAINER_PATTERN).is_match(s)
}

/// Is this a well-formed uuid?
pub fn uuid_ok(s: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, UUID_PATTERN).is_match(s)
}

/// A plain absolute path, normalised: starts with `/`, no empty, `.` or
/// `..` parts, safe characters only, no trailing slash (except `/`).
pub fn normal_path(s: &str) -> Option<String> {
    if !s.starts_with('/') || s.len() > 256 {
        return None;
    }
    if s == "/" {
        return Some("/".into());
    }
    let trimmed = s.strip_suffix('/').unwrap_or(s);
    let mut out = String::new();
    for part in trimmed.split('/').skip(1) {
        if part.is_empty() || part == "." || part == ".." {
            return None;
        }
        if !part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'@' | b'+'))
        {
            return None;
        }
        out.push('/');
        out.push_str(part);
    }
    Some(out)
}

/// Is `path` at or under `root` (both normalised)?
fn under(path: &str, root: &str) -> bool {
    path == root
        || path
            .strip_prefix(root)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn mount_point(s: &str, cfg: &ActConfig) -> Result<String, String> {
    let n = normal_path(s).ok_or("mount point is not a plain absolute path")?;
    if n != s {
        return Err("mount point is not written in its plain form".into());
    }
    if cfg.mounts.iter().any(|root| under(&n, root)) {
        Ok(n)
    } else {
        Err("mount point is not under an allowed root".into())
    }
}

fn container(s: &str, cfg: &ActConfig) -> Result<String, String> {
    if !container_name_ok(s) {
        return Err("container name is malformed".into());
    }
    if !cfg.containers.iter().any(|c| c == s) {
        return Err("container is not on the allowed list".into());
    }
    Ok(s.to_string())
}

fn unit(s: &str) -> Result<String, String> {
    if unit_ok(s) {
        Ok(s.to_string())
    } else {
        Err("unit name is not allowed".into())
    }
}

/// A unit a verb may change: well formed, not denied, on the config list.
fn unit_to_change(s: &str, cfg: &ActConfig) -> Result<String, String> {
    let u = unit(s)?;
    if unit_denied(&u) {
        return Err("unit is on the never-touch list".into());
    }
    if !cfg.units.contains(&u) {
        return Err("unit is not on the allowed list".into());
    }
    Ok(u)
}

fn arity(step: &Step, n: usize) -> Result<(), String> {
    if step.args.len() == n {
        Ok(())
    } else {
        Err(format!("takes {n} argument(s), got {}", step.args.len()))
    }
}

fn systemctl(verb: &str, unit: String) -> Action {
    Action::Exec(vec![
        SYSTEMCTL.into(),
        "--no-ask-password".into(),
        verb.into(),
        "--".into(),
        unit,
    ])
}

fn docker(verb: &str, name: String) -> Action {
    Action::Exec(vec![DOCKER.into(), verb.into(), "--".into(), name])
}

/// Check one step against the allowlist and build what it runs.
pub fn plan(step: &Step, cfg: &ActConfig) -> Result<Action, String> {
    // kora-core's safe_arg already ran in Order::check; check again here so
    // this function is safe on its own.
    if step.args.iter().any(|a| !kora_core::wire::safe_arg(a)) {
        return Err("unsafe argument".into());
    }
    let a = &step.args;
    match step.verb.as_str() {
        v @ ("restart_unit" | "start_unit" | "stop_unit") => {
            arity(step, 1)?;
            let verb = v.trim_end_matches("_unit");
            Ok(systemctl(verb, unit_to_change(&a[0], cfg)?))
        }
        "reset_failed_unit" => {
            arity(step, 1)?;
            Ok(systemctl("reset-failed", unit_to_change(&a[0], cfg)?))
        }
        v @ ("restart_container" | "start_container" | "stop_container") => {
            arity(step, 1)?;
            let verb = v.trim_end_matches("_container");
            Ok(docker(verb, container(&a[0], cfg)?))
        }
        "pause" => {
            arity(step, 2)?;
            match a[0].as_str() {
                "docker" => Ok(docker("stop", container(&a[1], cfg)?)),
                "unit" => Ok(systemctl("stop", unit_to_change(&a[1], cfg)?)),
                _ => Err("pause kind is not allowed".into()),
            }
        }
        "mount" => {
            arity(step, 1)?;
            Ok(Action::Exec(vec![
                MOUNT.into(),
                "--".into(),
                mount_point(&a[0], cfg)?,
            ]))
        }
        "wait_for_device" => {
            arity(step, 2)?;
            if !uuid_ok(&a[0]) {
                return Err("uuid is malformed".into());
            }
            let d = Dur::parse(&a[1]).map_err(|_| "wait time is malformed".to_string())?;
            let d = Duration::from_secs(d.secs()).min(MAX_WAIT);
            Ok(Action::WaitForPath(
                format!("/dev/disk/by-uuid/{}", a[0]),
                d,
            ))
        }
        "dpkg_configure" => {
            arity(step, 0)?;
            Ok(Action::Exec(vec![
                DPKG.into(),
                "--configure".into(),
                "-a".into(),
            ]))
        }
        "apt_simulate" => {
            arity(step, 0)?;
            Ok(Action::Exec(vec![
                APT_GET.into(),
                "-s".into(),
                "upgrade".into(),
            ]))
        }
        "time_sync" => {
            arity(step, 0)?;
            Ok(Action::Exec(vec![
                CHRONYC.into(),
                "-a".into(),
                "makestep".into(),
            ]))
        }
        "verify" => {
            arity(step, 2)?;
            let check = match a[0].as_str() {
                "mount_present" => Check::MountPresent(mount_point(&a[1], cfg)?),
                "mount_missing" => Check::MountMissing(mount_point(&a[1], cfg)?),
                "unit_active" => Check::UnitActive(unit(&a[1])?),
                "container_running" => Check::ContainerRunning(container(&a[1], cfg)?),
                "container_stopped" => Check::ContainerStopped(container(&a[1], cfg)?),
                "container_healthy" => Check::ContainerHealthy(container(&a[1], cfg)?),
                _ => return Err("this check is not on the helper's list".into()),
            };
            Ok(Action::Verify(check))
        }
        _ => Err("verb is not on the helper's allowlist".into()),
    }
}
