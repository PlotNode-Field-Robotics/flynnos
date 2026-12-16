//! Packages: what an upgrade would do, without doing it (apt, dnf or
//! pacman, whichever the device has), plus "reboot required" and an
//! interrupted dpkg. Nothing here changes the system: apt runs `-s`
//! (simulate) without the lock, dnf and pacman read their caches.
//!
//! Messages use the package managers' own words where a playbook matches
//! on them (`System restart required`, `dpkg was interrupted`, `have been
//! kept back`, `security update`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use kora_core::{Event, Severity, Source};

use super::{Poll, cut};
use crate::util::run_cmd;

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
}

/// Parse `apt-get -s upgrade` output (stdout and stderr together).
pub fn parse_apt(text: &str) -> Pending {
    let mut p = Pending::default();
    let mut in_kept = false;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Inst ") {
            p.updates += 1;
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

/// Parse `pacman -Qu`: one package per line.
pub fn parse_pacman(text: &str) -> u64 {
    text.lines().filter(|l| l.contains(" -> ")).count() as u64
}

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
    let mut out = vec![
        Event::new(
            device,
            Source::Packages,
            now_ms,
            Severity::Info,
            "packages sample",
        )
        .with_field("sample", "packages")
        .with_field("manager", name)
        .with_field("updates", p.updates.to_string())
        .with_field("security", p.security.to_string())
        .with_field("kept_back", p.kept_back.to_string())
        .with_field("reboot_required", reboot.to_string()),
    ];
    if p.updates > 0 {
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

/// The packages poller.
pub struct Packages {
    root: PathBuf,
    proc_root: PathBuf,
    interval: Duration,
}

impl Packages {
    /// A poller. `root` is `/` (tests point it elsewhere).
    pub fn new(root: PathBuf, proc_root: PathBuf, interval: Duration) -> Packages {
        Packages {
            root,
            proc_root,
            interval,
        }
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
                )
                .map(|o| parse_dnf_security(&String::from_utf8_lossy(&o.stdout)))
                .unwrap_or(0);
                Pending {
                    updates: parse_dnf_check(&String::from_utf8_lossy(&o.stdout)),
                    security: sec,
                    ..Pending::default()
                }
            }
            Manager::Pacman => {
                let o = run_cmd(&s(&["pacman", "-Qu"]), t)?;
                Pending {
                    updates: parse_pacman(&String::from_utf8_lossy(&o.stdout)),
                    ..Pending::default()
                }
            }
        };
        let reboot = self.reboot_required(mgr, t);
        let dpkg = mgr == Manager::Apt && self.dpkg_interrupted();
        out.extend(events(device, now_ms, mgr, &pending, reboot, dpkg));
        Ok(())
    }
}
