//! Packages: what an upgrade would do, without doing it (apt, dnf or
//! pacman, whichever the device has), plus "reboot required" and an
//! interrupted dpkg. Nothing here changes the system: apt runs `-s`
//! (simulate) without the lock and dnf reads its cache.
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

use std::path::{Path, PathBuf};
use std::time::Duration;

use kora_core::{Event, Severity, Source};

use super::{Poll, cut};
use crate::util::{CmdOutput, run_cmd};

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

fn add_name(names: &mut Vec<String>, n: Option<&str>) {
    if let Some(n) = n
        && names.len() < MAX_NAMES
    {
        names.push(cut(n, 128).to_string());
    }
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
        .filter(|l| l.split_whitespace().count() >= 3 && !l.starts_with("Last metadata"))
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
            p.security = parse_dnf_security(&String::from_utf8_lossy(&o.stdout));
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

/// Events for one poll.
pub fn events(
    device: &str,
    now_ms: i64,
    mgr: Manager,
    p: &Pending,
    reboot: bool,
    dpkg_interrupted: bool,
) -> Vec<Event> {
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
    // dnf has no sync database: its failure is in `problems`.
    if p.updates_unknown && mgr != Manager::Dnf {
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
    if p.security > 0 {
        out.push(
            Event::new(
                device,
                Source::Packages,
                now_ms,
                Severity::Warning,
                format!("{} security updates pending", p.security),
            )
            .with_field("security", p.security.to_string()),
        );
    }
    if p.kept_back > 0 {
        out.push(
            Event::new(
                device,
                Source::Packages,
                now_ms,
                Severity::Notice,
                format!("{} packages have been kept back", p.kept_back),
            )
            .with_field("kept_back", p.kept_back.to_string()),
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
    if reboot {
        out.push(Event::new(
            device,
            Source::Packages,
            now_ms,
            Severity::Warning,
            "*** System restart required ***",
        ));
    }
    if dpkg_interrupted {
        out.push(Event::new(
            device,
            Source::Packages,
            now_ms,
            Severity::Error,
            "dpkg was interrupted, you must manually run 'dpkg --configure -a' to correct the problem.",
        ));
    }
    out
}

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
        }
    }

    /// Remember the standing facts told in `path` (FT-1385).
    pub fn with_memory(mut self, path: PathBuf) -> Packages {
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

    fn dpkg_interrupted(&self) -> bool {
        std::fs::read_dir(self.at("/var/lib/dpkg/updates"))
            .map(|mut d| d.next().is_some())
            .unwrap_or(false)
    }

    fn reboot_required(&self, mgr: Manager, t: Duration) -> bool {
        match mgr {
            Manager::Apt => {
                self.at("/var/run/reboot-required").exists()
                    || self.at("/run/reboot-required").exists()
            }
            Manager::Dnf => run_cmd(&["needs-restarting".into(), "-r".into()], t)
                .is_ok_and(|o| o.code == Some(1)),
            Manager::Pacman => {
                let rel = std::fs::read_to_string(self.proc_root.join("sys/kernel/osrelease"))
                    .unwrap_or_default();
                let rel = rel.trim();
                !rel.is_empty() && !Path::new(&self.at("/usr/lib/modules")).join(rel).exists()
            }
        }
    }
}

impl Poll for Packages {
    fn name(&self) -> &'static str {
        "packages"
    }

    fn interval(&self) -> Duration {
        self.interval
    }

    fn poll(&mut self, device: &str, now_ms: i64, out: &mut Vec<Event>) -> Result<(), String> {
        let Some(mgr) = self.manager() else {
            return Ok(());
        };
        let t = Duration::from_secs(300);
        let s = |v: &[&str]| -> Vec<String> { v.iter().map(|x| (*x).to_string()).collect() };
        let pending = match mgr {
            Manager::Apt => {
                let o = run_cmd(
                    &s(&["apt-get", "-s", "-o", "Debug::NoLocking=1", "upgrade"]),
                    t,
                )?;
                let mut text = String::from_utf8_lossy(&o.stdout).into_owned();
                text.push('\n');
                text.push_str(&String::from_utf8_lossy(&o.stderr));
                parse_apt(&text)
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
        if let Some(f) = &self.facts {
            if !pending.security_unknown {
                f.set("security", now_ms, pending.security);
            }
            if !pending.updates_unknown {
                f.set("updates", now_ms, pending.updates);
            }
        }
        let reboot = self.reboot_required(mgr, t);
        let dpkg = mgr == Manager::Apt && self.dpkg_interrupted();
        let mut evs = events(device, now_ms, mgr, &pending, reboot, dpkg);
        // A restart is not news: the facts told less than a day ago and still
        // the same are not told again. Anything else in the poll still is.
        let key = facts_key(&pending, reboot);
        let first = std::mem::replace(&mut self.first_poll, false);
        let old = self.remembered();
        if first && already_told(old.as_ref().map(|(k, t)| (k.as_str(), *t)), &key, now_ms) {
            evs.retain(|e| !is_standing(e));
        } else {
            self.remember(&key, now_ms);
        }
        out.extend(evs);
        Ok(())
    }
}
