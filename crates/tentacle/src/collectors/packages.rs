//! Packages: what an upgrade would do, without doing it (apt, dnf or
//! pacman, whichever the device has), plus "reboot required" and an
//! interrupted dpkg. Nothing here changes the system: apt runs `-s`
//! (simulate) without the lock and dnf reads its cache.
//!
//! The reports name the packages (FT-1455) and are said through
//! [`super::standing`], so a list that changes from day to day stays one
//! report. Where automatic security updates are on, a security update is
//! reported only once it has waited [`AUTO_GRACE_MS`]. On apt the reboot
//! flag and a stuck dpkg are looked at every [`QUICK_EVERY`] (FT-1392).
//!
//! pacman (FT-821 P3): `pacman -Qu` reads a sync database that may not have
//! been refreshed for months (a PiKVM's read-only root only syncs when its
//! own updater runs), so its count would be a stale list, not real
//! updates. The collector uses `checkupdates` (pacman-contrib), which
//! syncs into a throwaway database under `$TMPDIR` and leaves the root
//! alone. Without it, or when it fails, the count is reported as unknown
//! along with how old the sync database is, never as a number.
//!
//! Messages use the package managers' own words where a playbook matches
//! on them (`System restart required`, `dpkg was interrupted`, `have been
//! kept back`, `security update`).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use kora_core::{Event, Severity, Source};

use super::standing::{self, Standing};
use super::{Poll, cut};
use crate::util::{CmdOutput, due, run_cmd};

/// What a simulation found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pending {
    /// Packages an upgrade would install or upgrade.
    pub updates: u64,
    /// Of those, from a security source.
    pub security: u64,
    /// Packages held back.
    pub kept_back: u64,
    /// Error and warning lines from the tool (`E:` / `W:`).
    pub problems: Vec<String>,
    /// The update count could not be learned (pacman without a working
    /// `checkupdates`): `updates` means nothing and is not reported.
    pub updates_unknown: bool,
    /// The security count could not be learned: `security` means nothing.
    pub security_unknown: bool,
    /// How old the newest pacman sync database is, seconds (only when the
    /// count is unknown; `None` when there is no sync database).
    pub sync_db_age_s: Option<u64>,
    /// The names of the packages waiting (updates and held back), as far as the
    /// tool listed them: the standing facts are the same only when these are
    /// (FT-1385), not just their count.
    pub names: Vec<String>,
    /// The security updates waiting, as (name, new version).
    pub security_pkgs: Vec<(String, String)>,
    /// The held or kept back packages by name.
    pub held: Vec<String>,
}

/// The most package names kept for the facts key.
const MAX_NAMES: usize = 4000;

/// Parse `apt-get -s upgrade` output (stdout and stderr together).
pub fn parse_apt(text: &str) -> Pending {
    let mut p = Pending::default();
    let mut in_kept = false;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Inst ") {
            p.updates += 1;
            add_name(&mut p.names, rest.split_whitespace().next());
            if rest.to_ascii_lowercase().contains("security") {
                p.security += 1;
                if let Some(name) = rest.split_whitespace().next() {
                    let version = rest
                        .split_once('(')
                        .and_then(|(_, r)| r.split_whitespace().next())
                        .unwrap_or("");
                    add_security(&mut p.security_pkgs, name, version);
                }
            }
            in_kept = false;
            continue;
        }
        if line.starts_with("The following packages have been kept back") {
            in_kept = true;
            continue;
        }
        if in_kept {
            if line.starts_with(' ') {
                p.kept_back += line.split_whitespace().count() as u64;
                for n in line.split_whitespace() {
                    add_name(&mut p.names, Some(n));
                    add_name(&mut p.held, Some(n));
                }
                continue;
            }
            in_kept = false;
        }
        if (line.starts_with("E:") || line.starts_with("W:")) && p.problems.len() < 10 {
            p.problems.push(cut(line, 512).to_string());
        }
    }
    p
}

/// The apt result. A simulation that did not end with exit 0 (100, a signal)
/// says nothing about what waits: the counts are unknown, never zero.
pub fn apt_pending(o: &CmdOutput) -> Pending {
    let mut text = String::from_utf8_lossy(&o.stdout).into_owned();
    text.push('\n');
    text.push_str(&String::from_utf8_lossy(&o.stderr));
    let p = parse_apt(&text);
    if o.code == Some(0) {
        return p;
    }
    let code = o
        .code
        .map_or_else(|| "killed".to_string(), |c| format!("exit {c}"));
    let mut problems = p.problems;
    problems.push(format!("apt-get -s upgrade failed ({code})"));
    Pending {
        updates_unknown: true,
        security_unknown: true,
        problems,
        ..Pending::default()
    }
}

fn add_name(names: &mut Vec<String>, n: Option<&str>) {
    if let Some(n) = n
        && names.len() < MAX_NAMES
    {
        names.push(cut(n, 128).to_string());
    }
}

fn add_security(list: &mut Vec<(String, String)>, name: &str, version: &str) {
    if list.len() < MAX_NAMES && !list.iter().any(|(n, _)| n == name) {
        list.push((cut(name, 128).to_string(), cut(version, 128).to_string()));
    }
}

/// The package one advisory line names, as (name, `[epoch:]version-release`):
/// dnf4 puts `name-[epoch:]version-release.arch` last, dnf5 puts it before
/// the date and time it was issued. A header names none.
fn advisory_package(line: &str) -> Option<(&str, &str)> {
    // any architecture: `riscv64`, `armv6hl`, `i586` and whatever comes next
    let arch_like = |a: &str| {
        a.starts_with(|c: char| c.is_ascii_lowercase())
            && a.len() <= 16
            && a.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    };
    line.split_whitespace().find_map(|word| {
        let (nevr, arch) = word.rsplit_once('.')?;
        if !arch_like(arch) {
            return None;
        }
        let release = nevr.rfind('-')?;
        let version = nevr.get(..release)?.rfind('-')?;
        let (name, rest) = (nevr.get(..version)?, nevr.get(version + 1..)?);
        (!name.is_empty() && rest.starts_with(|c: char| c.is_ascii_digit())).then_some((name, rest))
    })
}

/// The packages `dnf updateinfo list --security` names (dnf4 and dnf5).
pub fn dnf_security_pkgs(text: &str) -> Vec<(String, String)> {
    let mut v = Vec::new();
    for (name, version) in text.lines().filter_map(advisory_package) {
        add_security(&mut v, name, version);
    }
    v
}

/// The package names `dnf check-update` lists (same lines as [`parse_dnf_check`]).
pub fn dnf_check_names(text: &str) -> Vec<String> {
    let mut v = Vec::new();
    for l in text.lines() {
        let cols: Vec<&str> = l.split_whitespace().collect();
        if cols.len() == 3 && cols[0].contains('.') && !l.starts_with(' ') {
            add_name(&mut v, Some(cols[0]));
        }
    }
    v
}

/// The package names `checkupdates` lists (same lines as [`parse_pacman`]).
pub fn pacman_names(text: &str) -> Vec<String> {
    let mut v = Vec::new();
    for l in text.lines() {
        let l = strip_ansi(l);
        if l.contains(" -> ") {
            add_name(&mut v, l.split_whitespace().next());
        }
    }
    v
}

/// Parse `dnf check-update` (exit 100 when there are updates): one
/// package per line of three columns.
pub fn parse_dnf_check(text: &str) -> u64 {
    text.lines()
        .filter(|l| {
            let cols: Vec<&str> = l.split_whitespace().collect();
            cols.len() == 3 && cols[0].contains('.') && !l.starts_with(' ')
        })
        .count() as u64
}

/// Parse `dnf updateinfo list --security`: one advisory per line.
pub fn parse_dnf_security(text: &str) -> u64 {
    text.lines()
        .filter(|l| advisory_package(l).is_some())
        .count() as u64
}

/// The dnf result. A `check-update` that failed (any code but 0, none, and
/// 100, some) is an unknown count, never no updates (FT-1582); the same for
/// the security list, which `updateinfo` gives (`Err`: it did not run).
pub fn dnf_pending(check: &CmdOutput, security: Result<CmdOutput, String>) -> Pending {
    let why = |what: &str, o: &CmdOutput| {
        let said = String::from_utf8_lossy(&o.stderr);
        let said = said.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
        let code = o
            .code
            .map_or_else(|| "killed".to_string(), |c| format!("exit {c}"));
        format!("dnf {what} failed ({code}): {}", cut(said.trim(), 400))
    };
    if !matches!(check.code, Some(0 | 100)) {
        return Pending {
            updates_unknown: true,
            security_unknown: true,
            problems: vec![why("check-update", check)],
            ..Pending::default()
        };
    }
    let text = String::from_utf8_lossy(&check.stdout);
    let mut p = Pending {
        updates: parse_dnf_check(&text),
        names: dnf_check_names(&text),
        ..Pending::default()
    };
    match security {
        Ok(o) if o.code == Some(0) => {
            let text = String::from_utf8_lossy(&o.stdout);
            p.security_pkgs = dnf_security_pkgs(&text);
            p.security = match p.security_pkgs.len() {
                0 => parse_dnf_security(&text),
                n => n as u64,
            };
        }
        Ok(o) => {
            p.security_unknown = true;
            p.problems.push(why("updateinfo", &o));
        }
        Err(e) => {
            p.security_unknown = true;
            p.problems.push(format!("dnf updateinfo: {}", cut(&e, 400)));
        }
    }
    p
}

/// The packages `checkupdates` marks `[ignored]`: held back by `IgnorePkg`.
pub fn pacman_held(text: &str) -> Vec<String> {
    let mut v = Vec::new();
    for l in text.lines() {
        let l = strip_ansi(l);
        if l.contains(" -> ") && l.trim_end().ends_with("[ignored]") {
            add_name(&mut v, l.split_whitespace().next());
        }
    }
    v
}

/// Parse `pacman -Qu` or `checkupdates`: one `name old -> new` per line
/// (colour codes, if any, are ignored).
pub fn parse_pacman(text: &str) -> u64 {
    text.lines()
        .filter(|l| strip_ansi(l).contains(" -> "))
        .count() as u64
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\u{1b}' {
            // CSI: ESC [ ... final byte in @..~
            if it.next() == Some('[') {
                for c in it.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// What running `checkupdates` gave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checkupdates<'a> {
    /// Not installed (no pacman-contrib).
    Missing,
    /// It could not be run or timed out.
    Failed(&'a str),
    /// It ran: exit code, stdout, stderr.
    Ran {
        /// Exit code (0 updates, 2 none, anything else a failure).
        code: Option<i32>,
        /// One `name old -> new` per update.
        stdout: &'a str,
        /// Its complaints (`==> ERROR: ...`).
        stderr: &'a str,
    },
}

/// The pacman result: `checkupdates`' count when it worked, else "unknown"
/// with the sync database's age (and why `checkupdates` failed, if it did).
pub fn pacman_pending(check: Checkupdates<'_>, sync_db_age_s: Option<u64>) -> Pending {
    let unknown = |why: Option<String>| Pending {
        updates_unknown: true,
        sync_db_age_s,
        problems: why.into_iter().collect(),
        ..Pending::default()
    };
    match check {
        Checkupdates::Missing => unknown(None),
        Checkupdates::Failed(e) => unknown(Some(format!("checkupdates: {}", cut(e, 400)))),
        Checkupdates::Ran {
            code: Some(0),
            stdout,
            ..
        } => Pending {
            updates: parse_pacman(stdout),
            names: pacman_names(stdout),
            held: pacman_held(stdout),
            kept_back: pacman_held(stdout).len() as u64,
            ..Pending::default()
        },
        Checkupdates::Ran { code: Some(2), .. } => Pending::default(),
        Checkupdates::Ran { code, stderr, .. } => {
            let line = stderr
                .lines()
                .map(strip_ansi)
                .find(|l| !l.trim().is_empty())
                .unwrap_or_else(|| match code {
                    Some(c) => format!("exit {c}"),
                    None => "killed".to_string(),
                });
            unknown(Some(format!("checkupdates: {}", cut(line.trim(), 400))))
        }
    }
}

/// Age in seconds of the newest `*.db` in pacman's sync directory (the
/// last time anything synced it), or `None` when there is none.
pub fn sync_db_age_s(sync_dir: &Path, now_ms: i64) -> Option<u64> {
    let newest = std::fs::read_dir(sync_dir)
        .ok()?
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "db"))
        .filter_map(|e| e.metadata().ok()?.modified().ok())
        .max()?;
    let ms = newest
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_millis() as i64;
    Some((now_ms.saturating_sub(ms).max(0) / 1000) as u64)
}

/// A sync database older than this is called out (a week).
pub const SYNC_DB_STALE_S: u64 = 7 * 24 * 3600;

/// The package manager on this device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Manager {
    /// Debian, Ubuntu, Raspberry Pi OS.
    Apt,
    /// Fedora.
    Dnf,
    /// Arch.
    Pacman,
}

/// What a poll says besides the things that stand until someone acts: the
/// sample, the updates waiting, and the tool's own complaints.
fn base_events(device: &str, now_ms: i64, mgr: Manager, p: &Pending, reboot: bool) -> Vec<Event> {
    let name = match mgr {
        Manager::Apt => "apt",
        Manager::Dnf => "dnf",
        Manager::Pacman => "pacman",
    };
    let mut sample = Event::new(
        device,
        Source::Packages,
        now_ms,
        Severity::Info,
        "packages sample",
    )
    .with_field("sample", "packages")
    .with_field("manager", name);
    if p.updates_unknown {
        sample = sample.with_field("updates_known", "false");
        if let Some(age) = p.sync_db_age_s {
            sample = sample.with_field("sync_db_age_s", age.to_string());
        }
    } else {
        sample = sample
            .with_field("updates", p.updates.to_string())
            .with_field("kept_back", p.kept_back.to_string());
        if !p.security_unknown {
            sample = sample.with_field("security", p.security.to_string());
        }
    }
    let mut out = vec![sample.with_field("reboot_required", reboot.to_string())];
    // only pacman has a sync database: the others say why in `problems`.
    if p.updates_unknown && mgr == Manager::Pacman {
        match p.sync_db_age_s {
            Some(age) if age >= SYNC_DB_STALE_S => out.push(
                Event::new(
                    device,
                    Source::Packages,
                    now_ms,
                    Severity::Notice,
                    format!(
                        "{name} sync database is {} days old; update count unknown",
                        age / 86_400
                    ),
                )
                .with_field("sync_db_age_s", age.to_string()),
            ),
            Some(_) => {}
            None => out.push(Event::new(
                device,
                Source::Packages,
                now_ms,
                Severity::Notice,
                format!("{name} sync database not found; update count unknown"),
            )),
        }
    }
    if !p.updates_unknown && p.updates > 0 {
        out.push(
            Event::new(
                device,
                Source::Packages,
                now_ms,
                Severity::Notice,
                format!("{} updates pending", p.updates),
            )
            .with_field("updates", p.updates.to_string()),
        );
    }
    for line in &p.problems {
        out.push(Event::new(
            device,
            Source::Packages,
            now_ms,
            Severity::Warning,
            line.clone(),
        ));
    }
    out
}

/// Events for one poll, with each standing thing as one plain line.
pub fn events(
    device: &str,
    now_ms: i64,
    mgr: Manager,
    p: &Pending,
    reboot: bool,
    dpkg_interrupted: bool,
) -> Vec<Event> {
    let mut out = base_events(device, now_ms, mgr, p, reboot);
    if p.security > 0 {
        out.push(
            security_line(
                device,
                now_ms,
                format!("{} security updates pending", p.security),
            )
            .with_field("security", p.security.to_string()),
        );
    }
    if p.kept_back > 0 {
        out.push(held_line(device, now_ms, p.kept_back, &[]));
    }
    if reboot {
        out.push(reboot_line(device, now_ms, &[]));
    }
    if dpkg_interrupted {
        out.push(dpkg_line(device, now_ms));
    }
    out
}

/// Most characters of package names in one line, by what they are.
const NAMES_SECURITY: usize = 80;
const NAMES_OTHER: usize = 45;
const NAMES_HELD: usize = 120;

/// `a, b, c and 4 more`: names in order, as many as fit in `max` characters
/// (always one), the rest counted.
pub fn name_list(names: &[String], max: usize) -> String {
    let mut sorted: Vec<&str> = names
        .iter()
        .map(|n| {
            // dnf's `name.arch`: the name is what is read
            let arch = [".x86_64", ".aarch64", ".noarch", ".i686", ".armv7hl"];
            arch.iter()
                .find_map(|a| n.strip_suffix(a))
                .unwrap_or(n.as_str())
        })
        .collect();
    sorted.sort_unstable();
    sorted.dedup();
    let mut out = String::new();
    for (i, n) in sorted.iter().enumerate() {
        if i > 0 && out.len() + 2 + n.len() > max {
            return format!("{out} and {} more", sorted.len() - i);
        }
        if i > 0 {
            out.push_str(", ");
        }
        out.push_str(cut(n, max));
    }
    out
}

fn security_line(device: &str, now_ms: i64, msg: String) -> Event {
    Event::new(device, Source::Packages, now_ms, Severity::Warning, msg)
}

/// The security report: the packages (`waiting`, by name; empty when the
/// tool named none), the other updates, and whether a reboot is waiting.
fn security_report(
    device: &str,
    now_ms: i64,
    p: &Pending,
    waiting: &[String],
    // whether automatic updates are on, and left these behind
    (auto, left_behind): (bool, bool),
    reboot: bool,
) -> Event {
    let n = match waiting.len() {
        0 => p.security,
        n => n as u64,
    };
    let mut msg = format!("{n} security updates pending");
    if !waiting.is_empty() {
        msg.push_str(&format!(": {}", name_list(waiting, NAMES_SECURITY)));
    }
    if left_behind {
        msg.push_str(" (automatic updates have not installed them)");
    }
    let others: Vec<String> = p
        .names
        .iter()
        .filter(|x| !p.held.contains(x))
        .filter(|x| {
            !p.security_pkgs
                .iter()
                .any(|(s, _)| x.as_str() == s || x.starts_with(&format!("{s}.")))
        })
        .cloned()
        .collect();
    if !others.is_empty() {
        let count = p.updates.saturating_sub(p.security).max(1);
        msg.push_str(&format!(
            ". Other updates: {count}: {}",
            name_list(&others, NAMES_OTHER)
        ));
    }
    if reboot {
        msg.push_str(". Reboot required");
    }
    security_line(device, now_ms, msg)
        .with_field("security", n.to_string())
        .with_field("auto_security", if auto { "on" } else { "off" })
}

fn held_line(device: &str, now_ms: i64, count: u64, names: &[String]) -> Event {
    let mut msg = format!("{count} packages have been kept back");
    if !names.is_empty() {
        msg.push_str(&format!(": {}", name_list(names, NAMES_HELD)));
    }
    Event::new(device, Source::Packages, now_ms, Severity::Notice, msg)
        .with_field("kept_back", count.to_string())
}

fn reboot_line(device: &str, now_ms: i64, packages: &[String]) -> Event {
    let mut msg = "*** System restart required ***".to_string();
    if !packages.is_empty() {
        msg.push_str(&format!(" for: {}", name_list(packages, NAMES_HELD)));
    }
    Event::new(device, Source::Packages, now_ms, Severity::Warning, msg)
}

fn dpkg_line(device: &str, now_ms: i64) -> Event {
    Event::new(
        device,
        Source::Packages,
        now_ms,
        Severity::Error,
        "dpkg was interrupted, you must manually run 'dpkg --configure -a' to correct the problem.",
    )
}

/// The packages `needs-restarting -r` lists as the reason (`  * kernel`).
pub fn needs_restarting_names(text: &str) -> Vec<String> {
    let mut v = Vec::new();
    for l in text.lines() {
        if let Some(n) = l.trim_start().strip_prefix("* ") {
            add_name(&mut v, n.split_whitespace().next());
        }
    }
    v
}

/// Is a `dpkg` or `apt` run holding dpkg's lock? Read from the kernel's lock
/// table, which needs no right to open the root-only lock files. `None`: it
/// cannot be told.
pub fn dpkg_locked(root: &Path, proc_root: &Path) -> Option<bool> {
    use std::os::unix::fs::MetadataExt;
    let inodes: Vec<String> = ["var/lib/dpkg/lock", "var/lib/dpkg/lock-frontend"]
        .iter()
        .filter_map(|f| std::fs::metadata(root.join(f)).ok())
        .map(|m| m.ino().to_string())
        .collect();
    if inodes.is_empty() {
        return None;
    }
    let locks = std::fs::read_to_string(proc_root.join("locks")).ok()?;
    // `1: POSIX ADVISORY WRITE 812 fd:00:1311 0 EOF`
    Some(locks.lines().any(|l| {
        l.split_whitespace().any(|w| {
            let mut p = w.split(':');
            let (major, minor, inode) = (p.next(), p.next(), p.next());
            major.is_some()
                && minor.is_some()
                && p.next().is_none()
                && inode.is_some_and(|i| inodes.iter().any(|x| x == i))
        })
    }))
}

/// Does `apt-config dump APT::Periodic` say unattended upgrades run?
pub fn apt_periodic_on(dump: &str) -> bool {
    let value = |key: &str| {
        dump.lines().find_map(|l| {
            let (k, v) = l.split_once(' ')?;
            (k == key).then(|| v.trim().trim_end_matches(';').trim_matches('"').to_string())
        })
    };
    value("APT::Periodic::Enable").as_deref() != Some("0")
        && value("APT::Periodic::Unattended-Upgrade").is_some_and(|v| !v.is_empty() && v != "0")
}

/// Does `automatic.conf` say dnf-automatic installs what it finds?
pub fn dnf_applies(conf: &str) -> bool {
    conf.lines().any(|l| {
        l.split_once('=').is_some_and(|(k, v)| {
            k.trim() == "apply_updates"
                && matches!(v.trim().to_ascii_lowercase().as_str(), "yes" | "true" | "1")
        })
    })
}

/// How often an apt device is looked at for a half-done dpkg and a waiting
/// reboot (FT-1392). The package simulation still runs on its own interval.
pub const QUICK_EVERY: Duration = Duration::from_secs(180);
/// A half-done dpkg with nobody holding its lock for this long is stuck.
pub const DPKG_STUCK_MS: i64 = 10 * 60 * 1000;
/// With automatic security updates on, one is reported only after it has
/// waited this long: its daily run had its chance.
pub const AUTO_GRACE_MS: i64 = 36 * 3600 * 1000;
/// Most characters of why a check failed.
const WHY_MAX: usize = 120;

/// How long a restarted Tentacle stays quiet about standing facts it already
/// reported (FT-1385).
pub const STANDING_QUIET_MS: i64 = 24 * 3_600_000;

/// The standing facts of a poll as one line: how many updates, security
/// updates and held packages wait, which packages they are, whether a reboot
/// is waiting, and whether the count is unknown. Equal lines are the same facts.
pub fn facts_key(p: &Pending, reboot: bool) -> String {
    // The names, not just the count: one update swapped for another is news.
    let mut names = p.names.clone();
    names.sort();
    names.dedup();
    let mut h: u64 = 0xcbf2_9ce4_8422_2325; // FNV-1a
    for n in &names {
        for b in n.bytes().chain(std::iter::once(0)) {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    format!(
        "updates={} security={} kept_back={} reboot={} unknown={} names={h:016x}",
        p.updates, p.security, p.kept_back, reboot, p.updates_unknown
    )
}

/// Is this event a standing fact (something that stays true until someone
/// acts) rather than new trouble? Updates waiting, held packages, a reboot
/// waiting, an old sync database. An interrupted dpkg and the tools' own
/// problem lines are not standing.
pub fn is_standing(e: &Event) -> bool {
    let m = e.message.as_str();
    m.ends_with("updates pending")
        || m.ends_with("have been kept back")
        || m == "*** System restart required ***"
        || (m.contains("sync database") && m.ends_with("update count unknown"))
}

/// Should a Tentacle that has just started stay quiet about its standing
/// facts? Yes when it told the same ones less than a day ago: `remembered`
/// is the stored `(facts, time)`.
pub fn already_told(remembered: Option<(&str, i64)>, key: &str, now_ms: i64) -> bool {
    remembered.is_some_and(|(k, t)| k == key && now_ms >= t && now_ms - t < STANDING_QUIET_MS)
}

/// The packages poller.
pub struct Packages {
    root: PathBuf,
    proc_root: PathBuf,
    interval: Duration,
    facts: Option<crate::probe::Facts>,
    /// Where the standing facts last told are kept, so a restart does not
    /// tell them again (FT-1385).
    memory: Option<PathBuf>,
    first_poll: bool,
    /// What is said and not yet taken back.
    standing: Standing,
    last_full_ms: Option<i64>,
    /// Why the last check of what waits failed, if it did.
    degraded: Option<String>,
    /// Since when dpkg has been half done with no lock held, and the last
    /// look.
    unlocked_since_ms: Option<i64>,
    looked_ms: i64,
}

impl Packages {
    /// A poller. `root` is `/` (tests point it elsewhere).
    pub fn new(root: PathBuf, proc_root: PathBuf, interval: Duration) -> Packages {
        Packages {
            root,
            proc_root,
            interval,
            facts: None,
            memory: None,
            first_poll: true,
            standing: Standing::default(),
            last_full_ms: None,
            degraded: None,
            unlocked_since_ms: None,
            looked_ms: 0,
        }
    }

    /// Remember the standing facts told in `path` (FT-1385).
    pub fn with_memory(mut self, path: PathBuf) -> Packages {
        self.standing = Standing::load(path.with_file_name("packages.standing.json"));
        self.memory = Some(path);
        self
    }

    fn remembered(&self) -> Option<(String, i64)> {
        let text = std::fs::read_to_string(self.memory.as_ref()?).ok()?;
        let (key, at) = text.trim_end().rsplit_once('\n')?;
        Some((key.to_string(), at.parse().ok()?))
    }

    fn remember(&self, key: &str, now_ms: i64) {
        if let Some(p) = &self.memory {
            let _ = crate::util::write_atomic(p, format!("{key}\n{now_ms}\n").as_bytes(), 0o600);
        }
    }

    /// Also tell the check prober what each poll found (FT-1367), so the
    /// `security_updates_pending` and `updates_pending` checks are answered
    /// from this poll and never by running the package manager again.
    #[must_use]
    pub fn with_facts(mut self, facts: crate::probe::Facts) -> Packages {
        self.facts = Some(facts);
        self
    }

    fn at(&self, p: &str) -> PathBuf {
        self.root.join(p.trim_start_matches('/'))
    }

    /// Which manager is installed.
    pub fn manager(&self) -> Option<Manager> {
        if self.at("/usr/bin/apt-get").exists() {
            Some(Manager::Apt)
        } else if self.at("/usr/bin/dnf").exists() {
            Some(Manager::Dnf)
        } else if self.at("/usr/bin/pacman").exists() {
            Some(Manager::Pacman)
        } else {
            None
        }
    }

    fn dpkg_half_done(&self) -> bool {
        std::fs::read_dir(self.at("/var/lib/dpkg/updates"))
            .map(|mut d| d.next().is_some())
            .unwrap_or(false)
    }

    /// Is a reboot waiting, and for which packages? `None`: cannot be told.
    fn reboot_required(&self, mgr: Manager, t: Duration) -> Option<(bool, Vec<String>)> {
        match mgr {
            Manager::Apt => {
                let here = self.at("/var/run/reboot-required").exists()
                    || self.at("/run/reboot-required").exists();
                let mut names = Vec::new();
                if here {
                    let mut text = String::new();
                    if let Ok(f) = std::fs::File::open(self.at("/run/reboot-required.pkgs")) {
                        let _ = f.take(16 * 1024).read_to_string(&mut text);
                    }
                    for n in text.lines().map(str::trim).filter(|n| !n.is_empty()) {
                        add_name(&mut names, Some(n));
                    }
                }
                Some((here, names))
            }
            Manager::Dnf => {
                let o = run_cmd(&["needs-restarting".into(), "-r".into()], t).ok()?;
                match o.code {
                    Some(0) => Some((false, Vec::new())),
                    Some(1) => Some((
                        true,
                        needs_restarting_names(&String::from_utf8_lossy(&o.stdout)),
                    )),
                    _ => None,
                }
            }
            Manager::Pacman => {
                let rel = std::fs::read_to_string(self.proc_root.join("sys/kernel/osrelease"))
                    .unwrap_or_default();
                let rel = rel.trim();
                let gone =
                    !rel.is_empty() && !Path::new(&self.at("/usr/lib/modules")).join(rel).exists();
                Some((
                    gone,
                    if gone {
                        vec!["kernel".into()]
                    } else {
                        Vec::new()
                    },
                ))
            }
        }
    }

    /// Does the device install security updates by itself? `None`: the
    /// setting could not be read this time.
    fn auto_security(&self, mgr: Manager) -> Option<bool> {
        // an enabled timer is a link in timers.target.wants; a masked one is
        // a link to /dev/null
        let timer = |name: &str| {
            let wants = format!("/etc/systemd/system/timers.target.wants/{name}");
            let masked = std::fs::read_link(self.at(&format!("/etc/systemd/system/{name}")))
                .is_ok_and(|t| t == Path::new("/dev/null"));
            !masked && std::fs::symlink_metadata(self.at(&wants)).is_ok()
        };
        match mgr {
            Manager::Apt => {
                if !self.at("/usr/bin/unattended-upgrade").exists()
                    || !timer("apt-daily-upgrade.timer")
                {
                    return Some(false);
                }
                let bin = self.at("/usr/bin/apt-config");
                let argv = [
                    bin.to_string_lossy().into_owned(),
                    "dump".into(),
                    "APT::Periodic".into(),
                ];
                let o = run_cmd(&argv, Duration::from_secs(30)).ok()?;
                (o.code == Some(0)).then(|| apt_periodic_on(&String::from_utf8_lossy(&o.stdout)))
            }
            Manager::Dnf => {
                if timer("dnf-automatic-install.timer") {
                    return Some(true);
                }
                if !timer("dnf-automatic.timer") && !timer("dnf5-automatic.timer") {
                    return Some(false);
                }
                match std::fs::read_to_string(self.at("/etc/dnf/automatic.conf")) {
                    Ok(c) => Some(dnf_applies(&c)),
                    // no file of its own: dnf's default applies nothing
                    Err(e) => (e.kind() == std::io::ErrorKind::NotFound).then_some(false),
                }
            }
            Manager::Pacman => Some(false),
        }
    }

    /// The security, held and (dnf, pacman) reboot reports of a full poll.
    fn standing_of_poll(
        &mut self,
        device: &str,
        now_ms: i64,
        mgr: Manager,
        p: &Pending,
        reboot: Option<(bool, Vec<String>)>,
        out: &mut Vec<Event>,
    ) {
        let waiting_reboot = reboot.as_ref().is_some_and(|(r, _)| *r);
        if !p.security_unknown && !p.updates_unknown {
            if p.security == 0 {
                self.standing.waited(&[], now_ms, 0, AUTO_GRACE_MS);
                self.standing
                    .ended(standing::SECURITY, device, Source::Packages, now_ms, out);
            } else {
                let read = self.auto_security(mgr);
                let auto = self.standing.auto(read);
                // by name: a newer version of one still waiting is as old
                let names: Vec<String> = p.security_pkgs.iter().map(|(n, _)| n.clone()).collect();
                // a poll counts as its own interval at most: time off is not
                // time the daily run had
                let gap_max = i64::try_from(self.interval.as_millis())
                    .unwrap_or(i64::MAX)
                    .saturating_add(3_600_000);
                // a count with no names says nothing about their ages
                let old = if names.is_empty() {
                    Vec::new()
                } else {
                    self.standing.waited(&names, now_ms, gap_max, AUTO_GRACE_MS)
                };
                let mut waiting: Vec<String> = names
                    .iter()
                    .zip(old)
                    .filter(|(_, old)| !auto || *old)
                    .map(|(n, _)| n.clone())
                    .collect();
                let left_behind = auto && !waiting.is_empty();
                // an open report is not over while any still waits
                if waiting.is_empty() && self.standing.is_open(standing::SECURITY) {
                    waiting.clone_from(&names);
                }
                // a count with no names cannot be aged: said as it stands
                if !waiting.is_empty() || names.is_empty() {
                    let line = security_report(
                        device,
                        now_ms,
                        p,
                        &waiting,
                        (auto, left_behind),
                        waiting_reboot,
                    );
                    self.standing.holds(standing::SECURITY, line, out);
                }
            }
        } else {
            self.standing.still(standing::SECURITY, now_ms, out);
        }
        if !p.updates_unknown {
            if p.kept_back > 0 {
                let line = held_line(device, now_ms, p.kept_back, &p.held);
                self.standing.holds(standing::HELD, line, out);
            } else {
                self.standing
                    .ended(standing::HELD, device, Source::Packages, now_ms, out);
            }
        } else {
            self.standing.still(standing::HELD, now_ms, out);
        }
        // apt's flag is looked at every few minutes, in `quick`
        if mgr != Manager::Apt {
            match reboot {
                Some((here, names)) => self.tell_reboot(device, now_ms, here, &names, out),
                None => self.standing.still(standing::REBOOT, now_ms, out),
            }
        }
    }

    fn tell_reboot(
        &mut self,
        device: &str,
        now_ms: i64,
        here: bool,
        names: &[String],
        out: &mut Vec<Event>,
    ) {
        if here {
            let line = reboot_line(device, now_ms, names);
            self.standing.holds(standing::REBOOT, line, out);
        } else {
            self.standing
                .ended(standing::REBOOT, device, Source::Packages, now_ms, out);
        }
    }

    /// The cheap look at an apt device (FT-1392): the reboot flag, and a
    /// dpkg run left half done. While dpkg's lock is held a run is in
    /// progress, not broken.
    fn quick(&mut self, device: &str, now_ms: i64, out: &mut Vec<Event>) {
        if let Some((here, names)) = self.reboot_required(Manager::Apt, Duration::ZERO) {
            self.tell_reboot(device, now_ms, here, &names, out);
        }
        // a long gap (asleep, off) says nothing about the time between
        if now_ms < self.looked_ms || now_ms - self.looked_ms > DPKG_STUCK_MS {
            self.unlocked_since_ms = None;
        }
        self.looked_ms = now_ms;
        if !self.dpkg_half_done() {
            self.unlocked_since_ms = None;
            self.standing
                .ended(standing::DPKG, device, Source::Packages, now_ms, out);
            return;
        }
        match dpkg_locked(&self.root, &self.proc_root) {
            Some(false) => {
                let since = *self.unlocked_since_ms.get_or_insert(now_ms);
                if now_ms - since >= DPKG_STUCK_MS {
                    let line = dpkg_line(device, now_ms);
                    self.standing.holds(standing::DPKG, line, out);
                }
            }
            _ => {
                self.unlocked_since_ms = None;
                self.standing.still(standing::DPKG, now_ms, out);
            }
        }
    }

    /// Is the package simulation due? Only an apt device is polled more
    /// often than that.
    fn full_due(&self, mgr: Manager, now_ms: i64) -> bool {
        let every = i64::try_from(self.interval.as_millis()).unwrap_or(i64::MAX);
        mgr != Manager::Apt
            || self
                .last_full_ms
                .is_none_or(|last| due(now_ms, last, every))
    }

    /// Say that the check itself is broken once two polls in a row failed
    /// (one may be a held lock or the network), and take it back when a
    /// check works.
    fn tell_check(
        &mut self,
        device: &str,
        now_ms: i64,
        mgr: Manager,
        p: &Pending,
        out: &mut Vec<Event>,
    ) {
        let unknown = p.updates_unknown || p.security_unknown;
        // unknown with nothing to say (no `checkupdates`) is how that
        // device is, not a check that broke
        let why = p.problems.first().filter(|_| unknown);
        self.degraded = why.map(|w| cut(w, WHY_MAX).to_string());
        let Some(why) = self.degraded.clone() else {
            if !unknown {
                self.standing.check_worked();
                self.standing
                    .ended(standing::CHECK, device, Source::Packages, now_ms, out);
            }
            return;
        };
        if self.standing.check_failed() < 2 && !self.standing.is_open(standing::CHECK) {
            return;
        }
        let tool = match mgr {
            Manager::Apt => "apt-get",
            Manager::Dnf => "dnf",
            Manager::Pacman => "checkupdates",
        };
        // the tool's words stay out of the message: they change, and may
        // be words another report is known by
        let line = Event::new(
            device,
            Source::Packages,
            now_ms,
            Severity::Warning,
            format!("this device can't check for updates ({tool} failed)"),
        )
        .with_field("why", why);
        self.standing.holds(standing::CHECK, line, out);
    }
}

impl Poll for Packages {
    fn name(&self) -> &'static str {
        "packages"
    }

    fn interval(&self) -> Duration {
        match self.manager() {
            Some(Manager::Apt) => self.interval.min(QUICK_EVERY),
            _ => self.interval,
        }
    }

    fn poll(&mut self, device: &str, now_ms: i64, out: &mut Vec<Event>) -> Result<(), String> {
        let Some(mgr) = self.manager() else {
            return Ok(());
        };
        if self.full_due(mgr, now_ms) {
            self.last_full_ms = Some(now_ms);
            self.full(mgr, device, now_ms, out);
        }
        if mgr == Manager::Apt {
            self.quick(device, now_ms, out);
        }
        self.standing.save();
        // a check that fails is reported as itself, not as a stall
        Ok(())
    }

    fn degraded(&self) -> Option<String> {
        self.degraded.clone()
    }
}

impl Packages {
    /// Ask the package manager what an upgrade would do. `Err`: it did not
    /// run (not there, or out of time).
    fn simulate(&self, mgr: Manager, now_ms: i64) -> Result<Pending, String> {
        let t = Duration::from_secs(300);
        let s = |v: &[&str]| -> Vec<String> { v.iter().map(|x| (*x).to_string()).collect() };
        let pending = match mgr {
            Manager::Apt => {
                let o = run_cmd(
                    &[
                        self.at("/usr/bin/apt-get").to_string_lossy().into_owned(),
                        "-s".into(),
                        "-o".into(),
                        "Debug::NoLocking=1".into(),
                        "upgrade".into(),
                    ],
                    t,
                )?;
                apt_pending(&o)
            }
            Manager::Dnf => {
                let o = run_cmd(&s(&["dnf", "-q", "--cacheonly", "check-update"]), t)?;
                let sec = run_cmd(
                    &s(&[
                        "dnf",
                        "-q",
                        "--cacheonly",
                        "updateinfo",
                        "list",
                        "--security",
                    ]),
                    t,
                );
                dnf_pending(&o, sec)
            }
            Manager::Pacman => {
                let age = sync_db_age_s(&self.at("/var/lib/pacman/sync"), now_ms);
                let bin = self.at("/usr/bin/checkupdates");
                if !bin.exists() {
                    pacman_pending(Checkupdates::Missing, age)
                } else {
                    match run_cmd(&[bin.to_string_lossy().into_owned()], t) {
                        Ok(o) => pacman_pending(
                            Checkupdates::Ran {
                                code: o.code,
                                stdout: &String::from_utf8_lossy(&o.stdout),
                                stderr: &String::from_utf8_lossy(&o.stderr),
                            },
                            age,
                        ),
                        Err(e) => pacman_pending(Checkupdates::Failed(&e), age),
                    }
                }
            }
        };
        Ok(pending)
    }

    /// One full check, and everything it says.
    fn full(&mut self, mgr: Manager, device: &str, now_ms: i64, out: &mut Vec<Event>) {
        let t = Duration::from_secs(300);
        let pending = self.simulate(mgr, now_ms).unwrap_or_else(|e| Pending {
            updates_unknown: true,
            security_unknown: true,
            problems: vec![e],
            ..Pending::default()
        });
        if let Some(f) = &self.facts {
            if !pending.security_unknown {
                f.set("security", now_ms, pending.security);
            }
            if !pending.updates_unknown {
                f.set("updates", now_ms, pending.updates);
            }
        }
        let reboot = self.reboot_required(mgr, t);
        let here = reboot.as_ref().is_some_and(|(r, _)| *r);
        let mut evs = base_events(device, now_ms, mgr, &pending, here);
        // A restart is not news: the facts told less than a day ago and still
        // the same are not told again. Anything else in the poll still is.
        let key = facts_key(&pending, here);
        let first = std::mem::replace(&mut self.first_poll, false);
        let old = self.remembered();
        if first && already_told(old.as_ref().map(|(k, t)| (k.as_str(), *t)), &key, now_ms) {
            evs.retain(|e| !is_standing(e));
        } else {
            self.remember(&key, now_ms);
        }
        out.extend(evs);
        self.standing_of_poll(device, now_ms, mgr, &pending, reboot, out);
        self.tell_check(device, now_ms, mgr, &pending, out);
    }
}
