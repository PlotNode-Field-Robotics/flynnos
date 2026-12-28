//! Mac updates, security posture, launchd jobs and the disk (FT-821 M5),
//! without root. One poller with its own schedule per check:
//!
//! * **launchd → `systemd`**, every poll (default 5 minutes):
//!   `launchctl print system/<label>` for a configured list of labels
//!   (ours, plus third-party daemons; never Apple's hundreds), read by
//!   [`parse_launchctl`]: state, run count, last exit. A run count that
//!   climbed by `restart_threshold` or more within `restart_window_s` with
//!   a failing last exit is a crash loop: an error event with
//!   `check = "launchd"`, `state = "crash_loop"` and the label as `unit`
//!   (Kora's `mac_launchd_crash_loop`). A listed label that is not loaded
//!   is a warning with `state = "missing"`.
//! * **Software updates → `packages`**, hourly: the cheap read of
//!   `/Library/Preferences/com.apple.SoftwareUpdate` ([`parse_su_prefs`]:
//!   updates available, last successful check). Daily (the first an hour
//!   after the start), and only on AC power: `softwareupdate --list` for
//!   the real list
//!   ([`parse_su_list`]). Waiting updates are an info event with
//!   `check = "softwareupdate"` and `state = "waiting"` (Kora's
//!   `mac_updates_waiting`), once a day while they wait and again when
//!   they change. What was said is kept in a file, so a restart does not
//!   say it again (FT-1393).
//! * **Security posture → `packages`**, daily: SIP (`csrutil status`),
//!   FileVault (`fdesetup isactive`), the application firewall
//!   (`socketfilterfw --getglobalstate`) and Gatekeeper (`spctl --status`)
//!   ([`parse_posture`]). Each one that is off is a warning with
//!   `check = "posture"`, `state = "off"` and `setting` naming it (Kora's
//!   `mac_posture_off`).
//! * **Disk → `smart`**, every 6 hours: `diskutil info /` gives the SMART
//!   status ([`parse_diskutil_smart`]). Anything but Verified (or "Not
//!   Supported") is an error with `check = "diskutil"` and `smart` holding
//!   the status (Kora's `mac_smart_failing` matches `Failing`). Only that
//!   one line of diskutil's output is read; disk ids and UUIDs never are.
//!
//! Every event carries `os = "macos"` (the pipeline stamps it too). Every
//! parser is a plain function with no cfg, tested on Linux; only
//! [`MacSystem::poll`] runs commands. Nothing here changes the Mac.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

use kora_core::{Event, Severity, Source};
use serde::{Deserialize, Serialize};

use super::Poll;
use crate::util::{Edge, due, run_cmd, write_atomic};

/// `launchctl`.
pub const LAUNCHCTL: &str = "/bin/launchctl";
/// `defaults`.
pub const DEFAULTS: &str = "/usr/bin/defaults";
/// `softwareupdate`.
pub const SOFTWAREUPDATE: &str = "/usr/sbin/softwareupdate";
/// `csrutil`.
pub const CSRUTIL: &str = "/usr/bin/csrutil";
/// `fdesetup`.
pub const FDESETUP: &str = "/usr/bin/fdesetup";
/// The application firewall's tool.
pub const SOCKETFILTERFW: &str = "/usr/libexec/ApplicationFirewall/socketfilterfw";
/// `spctl`.
pub const SPCTL: &str = "/usr/sbin/spctl";
/// `diskutil`.
pub const DISKUTIL: &str = "/usr/sbin/diskutil";
/// `pmset` (AC or battery, before the daily update list).
pub const PMSET: &str = "/usr/bin/pmset";
/// The software update preferences (`defaults read` takes it without
/// `.plist`).
pub const SU_PREFS: &str = "/Library/Preferences/com.apple.SoftwareUpdate";

const HOUR_MS: i64 = 3600 * 1000;
const DAY_MS: i64 = 24 * HOUR_MS;
const DISK_EVERY_MS: i64 = 6 * HOUR_MS;
const CMD_TIMEOUT: Duration = Duration::from_secs(20);
/// `softwareupdate --list` asks Apple's servers; it can take minutes.
const SU_LIST_TIMEOUT: Duration = Duration::from_secs(300);

/// A launchd job as `launchctl print` shows it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaunchJob {
    /// `running`, `waiting`, `not running`...
    pub state: Option<String>,
    /// How many times launchd started it.
    pub runs: Option<u64>,
    /// The last exit code; None when it never exited.
    pub last_exit: Option<i64>,
    /// The signal that ended it last, if one did.
    pub last_signal: Option<String>,
}

impl LaunchJob {
    /// Did it last end badly (a non-zero exit or a signal)?
    pub fn failing(&self) -> bool {
        self.last_exit.is_some_and(|c| c != 0) || self.last_signal.is_some()
    }
}

/// Parse `launchctl print system/<label>`: only the job's own top-level
/// `key = value` lines (one tab in), never its paths or environment.
pub fn parse_launchctl(text: &str) -> LaunchJob {
    let mut j = LaunchJob::default();
    for line in text.lines() {
        // the job's own keys sit one tab in; nested blocks sit deeper
        let Some(l) = line.strip_prefix('\t') else {
            continue;
        };
        if l.starts_with('\t') {
            continue;
        }
        let Some((k, v)) = l.split_once(" = ") else {
            continue;
        };
        let v = v.trim();
        match k {
            "state" if j.state.is_none() && v.len() <= 40 => j.state = Some(v.to_string()),
            "runs" if j.runs.is_none() => j.runs = v.parse().ok(),
            "last exit code" if j.last_exit.is_none() => {
                // "78: EX_CONFIG", "0", "(never exited)"
                j.last_exit = v.split(':').next().and_then(|n| n.trim().parse().ok());
            }
            "last terminating signal" if j.last_signal.is_none() => {
                j.last_signal = Some(super::cut(v, 64).to_string());
            }
            _ => {}
        }
    }
    j
}

/// What the software update preferences say.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SuPrefs {
    /// `LastUpdatesAvailable`.
    pub available: Option<u64>,
    /// `LastRecommendedUpdatesAvailable`.
    pub recommended: Option<u64>,
    /// `LastSuccessfulDate`, as written (`2026-01-02 03:04:05 +0000`).
    pub last_success: Option<String>,
}

/// Parse `defaults read /Library/Preferences/com.apple.SoftwareUpdate`
/// (old-style plist text): three top-level keys only.
pub fn parse_su_prefs(text: &str) -> SuPrefs {
    let mut p = SuPrefs::default();
    for line in text.lines() {
        // top-level keys are indented four spaces
        let Some(l) = line.strip_prefix("    ") else {
            continue;
        };
        if l.starts_with(' ') {
            continue;
        }
        let Some((k, v)) = l.split_once(" = ") else {
            continue;
        };
        let v = v.trim().trim_end_matches(';').trim().trim_matches('"');
        match k {
            "LastUpdatesAvailable" => p.available = v.parse().ok(),
            "LastRecommendedUpdatesAvailable" => p.recommended = v.parse().ok(),
            "LastSuccessfulDate" if v.len() <= 40 => p.last_success = Some(v.to_string()),
            _ => {}
        }
    }
    p
}

/// One update `softwareupdate --list` names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    /// Its label (`macOS Sequoia 15.3.1-24D70`).
    pub label: String,
    /// It asks for a restart.
    pub restart: bool,
    /// Apple recommends it.
    pub recommended: bool,
}

/// Parse `softwareupdate --list`: the `* Label:` lines and the details
/// line under each. "No new software available." gives none.
pub fn parse_su_list(text: &str) -> Vec<Update> {
    let mut out: Vec<Update> = Vec::new();
    for line in text.lines() {
        let l = line.trim();
        if let Some(label) = l.strip_prefix("* Label:") {
            let label = label.trim();
            if !label.is_empty() {
                out.push(Update {
                    label: super::cut(label, 128).to_string(),
                    restart: false,
                    recommended: false,
                });
            }
        } else if l.starts_with("Title:")
            && let Some(u) = out.last_mut()
        {
            let lower = l.to_ascii_lowercase();
            u.restart = lower.contains("action: restart");
            u.recommended = lower.contains("recommended: yes");
        }
    }
    out
}

/// The four security settings; None when the answer was not understood.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Posture {
    /// System Integrity Protection.
    pub sip: Option<bool>,
    /// FileVault.
    pub filevault: Option<bool>,
    /// The application firewall.
    pub firewall: Option<bool>,
    /// Gatekeeper.
    pub gatekeeper: Option<bool>,
}

impl Posture {
    /// Each setting by name.
    pub fn settings(&self) -> [(&'static str, Option<bool>); 4] {
        [
            ("sip", self.sip),
            ("filevault", self.filevault),
            ("firewall", self.firewall),
            ("gatekeeper", self.gatekeeper),
        ]
    }
}

/// Parse the four posture answers (each command's stdout).
pub fn parse_posture(csrutil: &str, fdesetup: &str, firewall: &str, spctl: &str) -> Posture {
    let csr = csrutil.to_ascii_lowercase();
    let fw = firewall.to_ascii_lowercase();
    let gk = spctl.to_ascii_lowercase();
    Posture {
        sip: if csr.contains("status: enabled") {
            Some(true)
        } else if csr.contains("status: disabled") || csr.contains("status: unknown") {
            // "unknown (Custom Configuration)" means parts are off
            Some(false)
        } else {
            None
        },
        filevault: match fdesetup.trim() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        },
        firewall: if fw.contains("is enabled")
            || fw.contains("state = 1")
            || fw.contains("state = 2")
        {
            Some(true)
        } else if fw.contains("is disabled") || fw.contains("state = 0") {
            Some(false)
        } else {
            None
        },
        gatekeeper: if gk.contains("assessments enabled") {
            Some(true)
        } else if gk.contains("assessments disabled") {
            Some(false)
        } else {
            None
        },
    }
}

/// The `SMART Status:` of `diskutil info /` (`Verified`, `Failing`, `Not
/// Supported`...). Only that line is read.
pub fn parse_diskutil_smart(text: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let v = l.trim().strip_prefix("SMART Status:")?.trim();
        (!v.is_empty() && v.len() <= 40).then(|| v.to_string())
    })
}

/// Is the Mac on AC power (`pmset -g batt`)? A Mac with no battery is.
pub fn on_ac(pmset_batt: &str) -> bool {
    super::mac_power::parse_batt(pmset_batt).source.as_deref() != Some("Battery Power")
}

/// One launchd job's recent run counts.
#[derive(Debug, Default)]
struct Runs {
    /// (time, runs) readings inside the window.
    seen: Vec<(i64, u64)>,
    last_loop_ms: Option<i64>,
}

/// Largest memory of told updates read back.
const MAX_MEMORY: u64 = 64 * 1024;

/// What was last said about waiting updates.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Told {
    /// The count the preferences gave.
    count: Option<u64>,
    /// When a waiting line was last said, from either source.
    said_ms: i64,
    /// The updates `softwareupdate --list` named.
    list: Option<String>,
    /// When the list was last said.
    list_ms: i64,
}

/// When each check is due.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Checks {
    /// The update preferences.
    pub prefs: bool,
    /// The security posture.
    pub posture: bool,
    /// The disk.
    pub disk: bool,
    /// The real update list (which also needs AC power).
    pub list: bool,
}

/// The Mac system poller.
pub struct MacSystem {
    interval: Duration,
    labels: Vec<String>,
    restart_threshold: u64,
    restart_window_ms: i64,
    runs: BTreeMap<String, Runs>,
    /// Jobs that are not loaded.
    missing: BTreeMap<String, Edge>,
    last_prefs_ms: Option<i64>,
    last_list_ms: Option<i64>,
    told: Told,
    memory: Option<PathBuf>,
    last_posture_ms: Option<i64>,
    last_disk_ms: Option<i64>,
}

fn ev(device: &str, source: Source, now_ms: i64, sev: Severity, msg: String) -> Event {
    Event::new(device, source, now_ms, sev, msg).with_field("os", "macos")
}

impl MacSystem {
    /// A poller for these launchd labels.
    pub fn new(
        interval: Duration,
        labels: Vec<String>,
        restart_threshold: u64,
        restart_window: Duration,
    ) -> MacSystem {
        MacSystem {
            interval,
            labels,
            restart_threshold: restart_threshold.max(1),
            restart_window_ms: i64::try_from(restart_window.as_millis()).unwrap_or(i64::MAX),
            runs: BTreeMap::new(),
            missing: BTreeMap::new(),
            last_prefs_ms: None,
            last_list_ms: None,
            told: Told::default(),
            memory: None,
            last_posture_ms: None,
            last_disk_ms: None,
        }
    }

    /// Keep what was said about waiting updates in `path` across restarts
    /// (FT-1393). A file that is gone or damaged means nothing was said.
    #[must_use]
    pub fn with_memory(mut self, path: PathBuf) -> MacSystem {
        let mut text = Vec::new();
        if std::fs::File::open(&path)
            .is_ok_and(|f| f.take(MAX_MEMORY).read_to_end(&mut text).is_ok())
        {
            self.told = serde_json::from_slice(&text).unwrap_or_default();
        }
        self.memory = Some(path);
        self
    }

    fn remember(&self) {
        if let Some(path) = &self.memory
            && let Ok(text) = serde_json::to_vec(&self.told)
        {
            let _ = write_atomic(path, &text, 0o600);
        }
    }

    /// Which checks are due at `now_ms`; those are taken as done, but for
    /// the list, which is done only once it ran. A clock set back makes a
    /// check due, never a wait as long as the step (FT-1722).
    pub fn take_due(&mut self, now_ms: i64) -> Checks {
        let take = |last: &mut Option<i64>, every: i64| {
            let is = last.is_none_or(|t| due(now_ms, t, every));
            if is {
                *last = Some(now_ms);
            }
            is
        };
        let prefs = take(&mut self.last_prefs_ms, HOUR_MS);
        let posture = take(&mut self.last_posture_ms, DAY_MS);
        let disk = take(&mut self.last_disk_ms, DISK_EVERY_MS);
        // first an hour after the start
        let first_list = now_ms.saturating_sub(DAY_MS - HOUR_MS);
        let last_list = *self.last_list_ms.get_or_insert(first_list);
        Checks {
            prefs,
            posture,
            disk,
            list: due(now_ms, last_list, DAY_MS),
        }
    }

    /// The events for one launchd reading (None: the label is not loaded).
    pub fn launchd_events(
        &mut self,
        device: &str,
        now_ms: i64,
        label: &str,
        job: Option<&LaunchJob>,
        out: &mut Vec<Event>,
    ) {
        let Some(job) = job else {
            // said when it goes, then once a day while it stays gone
            let edge = self.missing.entry(label.to_string()).or_default();
            if !edge.bad(now_ms, DAY_MS) {
                return;
            }
            out.push(
                ev(
                    device,
                    Source::Systemd,
                    now_ms,
                    Severity::Warning,
                    format!("launchd job {label} is not loaded"),
                )
                .with_unit(label)
                .with_field("check", "launchd")
                .with_field("state", "missing"),
            );
            return;
        };
        if let Some(edge) = self.missing.get_mut(label) {
            edge.good();
        }
        let Some(runs) = job.runs else {
            return;
        };
        let window = self.restart_window_ms;
        let r = self.runs.entry(label.to_string()).or_default();
        // readings from after now are from a clock since set back
        r.seen
            .retain(|(t, _)| (0..=window).contains(&(now_ms - *t)));
        r.seen.push((now_ms, runs));
        let first = r.seen.first().map_or(runs, |(_, n)| *n);
        let climbed = runs.saturating_sub(first);
        // one report per window while it loops
        let quiet = r.last_loop_ms.is_none_or(|t| due(now_ms, t, window));
        if climbed >= self.restart_threshold && job.failing() && quiet {
            r.last_loop_ms = Some(now_ms);
            let how = match (&job.last_signal, job.last_exit) {
                (Some(s), _) => format!("signal {s}"),
                (None, Some(c)) => format!("exit code {c}"),
                (None, None) => "a failure".into(),
            };
            let mut e = ev(
                device,
                Source::Systemd,
                now_ms,
                Severity::Error,
                format!(
                    "launchd job {label} restarted {climbed} times in {} min, last ended with {how}",
                    window / 60_000
                ),
            )
            .with_unit(label)
            .with_field("check", "launchd")
            .with_field("state", "crash_loop")
            .with_field("restarts", climbed.to_string());
            if let Some(c) = job.last_exit {
                e = e.with_field("exit_code", c.to_string());
            }
            out.push(e);
        }
    }

    /// The events for the update preferences (hourly). Waiting updates
    /// are reported once a day while they wait.
    pub fn prefs_events(&mut self, device: &str, now_ms: i64, p: &SuPrefs, out: &mut Vec<Event>) {
        let n = p.available.unwrap_or(0);
        let mut e = ev(
            device,
            Source::Packages,
            now_ms,
            Severity::Info,
            "software update sample".into(),
        )
        .with_field("check", "softwareupdate")
        .with_field("sample", "softwareupdate")
        .with_field("available", n.to_string());
        if let Some(r) = p.recommended {
            e = e.with_field("recommended", r.to_string());
        }
        if let Some(d) = &p.last_success {
            e = e.with_field("last_check", d.clone());
        }
        out.push(e);
        let before = self.told.clone();
        if n == 0 {
            self.told = Told::default();
        } else if self.told.count != Some(n) || due(now_ms, self.told.said_ms, DAY_MS) {
            self.told.count = Some(n);
            self.waiting(device, now_ms, &format!("{n} macOS update(s) waiting"), out);
        }
        if self.told != before {
            self.remember();
        }
    }

    /// The events for the real update list (daily, on AC).
    pub fn list_events(
        &mut self,
        device: &str,
        now_ms: i64,
        list: &[Update],
        out: &mut Vec<Event>,
    ) {
        let before = self.told.clone();
        if list.is_empty() {
            self.told.list = None;
        } else {
            let mut all: Vec<String> = list
                .iter()
                .map(|u| format!("{}{}", u.label, if u.restart { "*" } else { "" }))
                .collect();
            all.sort();
            let key = super::cut(&all.join("\n"), 4096).to_string();
            // the list is the better news: said even if the prefs were today
            if self.told.list.as_ref() != Some(&key) || due(now_ms, self.told.list_ms, DAY_MS) {
                let names: Vec<&str> = list.iter().take(5).map(|u| u.label.as_str()).collect();
                let restart = list.iter().any(|u| u.restart);
                let msg = format!(
                    "{} macOS update(s) waiting{}: {}",
                    list.len(),
                    if restart { " (restart needed)" } else { "" },
                    names.join(", ")
                );
                self.told.list = Some(key);
                self.told.list_ms = now_ms;
                self.waiting(device, now_ms, &msg, out);
            }
        }
        if self.told != before {
            self.remember();
        }
    }

    fn waiting(&mut self, device: &str, now_ms: i64, msg: &str, out: &mut Vec<Event>) {
        self.told.said_ms = now_ms;
        out.push(
            ev(
                device,
                Source::Packages,
                now_ms,
                Severity::Info,
                msg.to_string(),
            )
            .with_field("check", "softwareupdate")
            .with_field("state", "waiting"),
        );
    }

    /// The events for one posture reading (daily).
    pub fn posture_events(&self, device: &str, now_ms: i64, p: &Posture, out: &mut Vec<Event>) {
        let mut sample = ev(
            device,
            Source::Packages,
            now_ms,
            Severity::Info,
            "security posture sample".into(),
        )
        .with_field("check", "posture")
        .with_field("sample", "posture");
        for (name, on) in p.settings() {
            let v = match on {
                Some(true) => "on",
                Some(false) => "off",
                None => "unknown",
            };
            sample = sample.with_field(name, v);
        }
        out.push(sample);
        for (name, on) in p.settings() {
            if on == Some(false) {
                out.push(
                    ev(
                        device,
                        Source::Packages,
                        now_ms,
                        Severity::Warning,
                        format!("macOS security setting {name} is off"),
                    )
                    .with_field("check", "posture")
                    .with_field("state", "off")
                    .with_field("setting", name),
                );
            }
        }
    }

    /// The events for one disk reading.
    pub fn disk_events(
        &self,
        device: &str,
        now_ms: i64,
        smart: Option<&str>,
        out: &mut Vec<Event>,
    ) {
        let Some(s) = smart else {
            return;
        };
        let ok = s == "Verified" || s == "Not Supported";
        let (sev, msg) = if ok {
            (Severity::Info, format!("disk SMART status {s}"))
        } else {
            (
                Severity::Error,
                format!("the Mac's disk SMART status is {s}"),
            )
        };
        let mut e = ev(device, Source::Smart, now_ms, sev, msg)
            .with_field("check", "diskutil")
            .with_field("smart", s);
        if ok {
            e = e.with_field("sample", "smart");
        }
        out.push(e);
    }
}

/// Run a command; its stdout as text, whatever its exit code (some of
/// these answer "off" with a non-zero code).
fn stdout_any(argv: &[&str], timeout: Duration) -> Result<String, String> {
    let argv: Vec<String> = argv.iter().map(|s| (*s).to_string()).collect();
    let o = run_cmd(&argv, timeout)?;
    if o.code.is_none() {
        return Err(format!("{} did not finish", argv[0]));
    }
    Ok(String::from_utf8_lossy(&o.stdout).into_owned())
}

impl Poll for MacSystem {
    fn name(&self) -> &'static str {
        "mac_system"
    }

    fn interval(&self) -> Duration {
        self.interval
    }

    fn poll(&mut self, device: &str, now_ms: i64, out: &mut Vec<Event>) -> Result<(), String> {
        let mut problems: Vec<String> = Vec::new();
        for label in self.labels.clone() {
            let target = format!("system/{label}");
            let argv = [LAUNCHCTL.to_string(), "print".into(), target];
            match run_cmd(&argv, CMD_TIMEOUT) {
                Ok(o) if o.code == Some(0) => {
                    let job = parse_launchctl(&String::from_utf8_lossy(&o.stdout));
                    self.launchd_events(device, now_ms, &label, Some(&job), out);
                }
                // launchctl print exits non-zero for a label it does not know
                Ok(o) if o.code.is_some() => self.launchd_events(device, now_ms, &label, None, out),
                Ok(_) => problems.push(format!("launchctl print {label} did not finish")),
                Err(e) => problems.push(e),
            }
        }
        let checks = self.take_due(now_ms);
        if checks.prefs {
            match stdout_any(&[DEFAULTS, "read", SU_PREFS], CMD_TIMEOUT) {
                Ok(t) => self.prefs_events(device, now_ms, &parse_su_prefs(&t), out),
                Err(e) => problems.push(e),
            }
        }
        if checks.posture {
            let get = |argv: &[&str]| stdout_any(argv, CMD_TIMEOUT).unwrap_or_default();
            let p = parse_posture(
                &get(&[CSRUTIL, "status"]),
                &get(&[FDESETUP, "isactive"]),
                &get(&[SOCKETFILTERFW, "--getglobalstate"]),
                // spctl writes its answer to stderr on some versions
                &{
                    let argv = [SPCTL.to_string(), "--status".into()];
                    run_cmd(&argv, CMD_TIMEOUT).map_or_else(
                        |_| String::new(),
                        |o| {
                            let mut s = String::from_utf8_lossy(&o.stdout).into_owned();
                            s.push_str(&String::from_utf8_lossy(&o.stderr));
                            s
                        },
                    )
                },
            );
            self.posture_events(device, now_ms, &p, out);
        }
        if checks.disk {
            match stdout_any(&[DISKUTIL, "info", "/"], CMD_TIMEOUT) {
                Ok(t) => self.disk_events(device, now_ms, parse_diskutil_smart(&t).as_deref(), out),
                Err(e) => problems.push(e),
            }
        }
        // The slow one last, and first an hour after the start (so a
        // starting or stopping Tentacle never waits on Apple's servers).
        if checks.list {
            // only on AC: the list asks Apple's servers and wakes the radio
            let ac = stdout_any(&[PMSET, "-g", "batt"], CMD_TIMEOUT).is_ok_and(|t| on_ac(&t));
            if ac {
                self.last_list_ms = Some(now_ms);
                match stdout_any(&[SOFTWAREUPDATE, "--list"], SU_LIST_TIMEOUT) {
                    Ok(t) => {
                        let list = parse_su_list(&t);
                        self.list_events(device, now_ms, &list, out);
                    }
                    Err(e) => problems.push(e),
                }
            }
        }
        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems.join("; "))
        }
    }
}
