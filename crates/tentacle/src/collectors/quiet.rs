//! Routine journal lines that are dropped before the pipeline (FT-838):
//! the start and finish lines of chatty units (a timer every minute, a
//! D-Bus activated service every poll) and the open and close lines of
//! SSH and D-Bus sessions. They made most of Kora's event log and say
//! nothing a sample or the systemd collector does not.
//!
//! What is never dropped, whatever the lists say:
//! - anything at warning or above;
//! - any line whose text mentions a failure ([`NEVER_DROP`]): "failed",
//!   "start request repeated", "core dump", "invalid user", and so on.
//!
//! Two lists, both configurable (`[collectors.journal]`):
//! - `quiet_units`: units (globs) whose lifecycle lines from systemd are
//!   dropped: "Starting", "Started", "Finished", "Stopping", "Stopped",
//!   "Deactivated successfully", "Consumed ... CPU time", "Succeeded".
//! - `quiet_lines`: an identifier glob (`SYSLOG_IDENTIFIER`) and a
//!   message glob; a matching line at notice or below is dropped.
//!
//! After the "Failed with result" line of a system service that a short
//! timer starts, its next "Finished" or "Deactivated successfully" line
//! within an hour is sent even for a quiet unit: it is how Kora knows the
//! next run worked (FT-1870). At most one more line per failed run; every
//! other unit is as quiet as before.
//!
//! `extra_quiet_units` and `extra_quiet_lines` add to the defaults, so a
//! device's config names only its own chatty units.
//!
//! `quiet_user_managers` (on by default): the lifecycle lines of a
//! per-user systemd manager (identifier `systemd`, not PID 1), which
//! starts and stops two dozen user units for every SSH login.
//!
//! Inside a Home Assistant app (`platform = "ha_app"`, FT-1134, FT-1135)
//! every container line, whatever it says, arrives from the Docker journal
//! driver at error priority (stdout and stderr alike). For the checks here
//! such a line counts at the level it names itself (`INFO`, `WARNING`, ...,
//! [`level_word`]) and, with no level, as info. The line that is forwarded
//! keeps its own severity; only the drop decision looks at the real level.
//! Real warnings and errors, and anything in [`NEVER_DROP`], still pass.
//!
//! A few routine shapes are not in the lists (FT-1377), and are on in the
//! agent's filter ([`Quiet::with_routine_shapes`]): "Consumed ... CPU time",
//! the "Starting" line of a `systemd-run` unit (its "Started" line stays, it
//! names the command), a user manager's start-up and shutdown lines, and
//! "x: Deactivated successfully." of a unit that is meant to end: a scope, a
//! `run-p*-i*` unit, a oneshot or a job a timer starts. For any other
//! service that line may be the only record that it stopped, so it stays,
//! and so does everything about the fleet updater, which Kora reads.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use super::journal::level_word;
use super::systemd::UnitInventory;
use crate::update_quiet::TimerJobs;
use kora_core::glob::matches;
use kora_core::planner::{FLEET_UNIT, transient_unit};
use kora_core::{Event, Severity, Source};
use serde::Deserialize;

/// Text that keeps a line whatever the lists say (lower case).
pub const NEVER_DROP: &[&str] = &[
    "fail",
    "error",
    "repeated",
    "core",
    "dump",
    "denied",
    "invalid",
    "refused",
    "timed out",
    "timeout",
    "killed",
    "abort",
    "authenticating",
    // A connection that never logged in (scanners, brute force).
    "preauth",
    "watchdog",
    "panic",
];

/// The systemd lifecycle lines (after the `unit: ` prefix).
pub const LIFECYCLE: &[&str] = &[
    "Starting ",
    "Started ",
    "Finished ",
    "Stopping ",
    "Stopped ",
    "Deactivated successfully",
    "Consumed ",
    "Succeeded",
    "Created slice ",
    "Removed slice ",
    "Reached target ",
    "Stopped target ",
    "Listening on ",
    "Closed ",
    "Startup finished",
    "Activating special unit ",
    "Exiting",
];

/// Units whose lifecycle lines are dropped by default: D-Bus activated
/// helpers that start for every query and stop seconds later, and the
/// per-login session units.
pub fn default_units() -> Vec<String> {
    [
        "systemd-timedated.service",
        "systemd-hostnamed.service",
        "systemd-localed.service",
        "dbus-org.freedesktop.*",
        "session-*.scope",
        "user@*.service",
        "user-runtime-dir@*.service",
        "user-*.slice",
        "systemd-tmpfiles-clean.service",
        "sysstat-collect.service",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

/// One routine line: who wrote it and what it says (both globs).
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct QuietLine {
    /// `SYSLOG_IDENTIFIER` glob, for example `sshd*`.
    pub identifier: String,
    /// Message glob, for example `Connection closed by * port *`.
    pub message: String,
}

impl QuietLine {
    fn new(identifier: &str, message: &str) -> QuietLine {
        QuietLine {
            identifier: identifier.into(),
            message: message.into(),
        }
    }
}

/// Routine session lines dropped by default. A successful SSH login
/// ("Accepted ...") is kept: one line per login, and it matters.
pub fn default_lines() -> Vec<QuietLine> {
    vec![
        QuietLine::new("dbus-daemon", "[system] Activating via systemd: *"),
        QuietLine::new("dbus-daemon", "[system] Successfully activated service *"),
        QuietLine::new("systemd-logind", "New session *"),
        QuietLine::new("systemd-logind", "Session * logged out*"),
        QuietLine::new("systemd-logind", "Removed session *"),
        QuietLine::new("sshd*", "Connection closed by * port *"),
        QuietLine::new("sshd*", "Received disconnect from *"),
        QuietLine::new("sshd*", "Disconnected from user *"),
        QuietLine::new("sshd*", "pam_unix(sshd:session): session opened for user *"),
        QuietLine::new("sshd*", "pam_unix(sshd:session): session closed for user *"),
        // sudo to root: the COMMAND= line of the same call says what ran.
        QuietLine::new(
            "sudo",
            "pam_unix(sudo:session): session opened for user root(uid=0) by *",
        ),
        QuietLine::new(
            "sudo",
            "pam_unix(sudo:session): session opened for user root by *",
        ),
        QuietLine::new(
            "sudo",
            "pam_unix(sudo:session): session closed for user root",
        ),
        // The session of a user's own systemd manager, one per login.
        QuietLine::new(
            "(systemd)",
            "pam_unix(systemd-user:session): session opened for user *",
        ),
        QuietLine::new(
            "systemd",
            "pam_unix(systemd-user:session): session opened for user *",
        ),
        QuietLine::new(
            "(sd-pam)",
            "pam_unix(systemd-user:session): session closed for user *",
        ),
        QuietLine::new(
            "systemd",
            "pam_unix(systemd-user:session): session closed for user *",
        ),
        // cron's session around a job: the CMD line says what ran.
        QuietLine::new("CRON", "pam_unix(cron:session): session opened for user *"),
        QuietLine::new("CRON", "pam_unix(cron:session): session closed for user *"),
        // BlueZ's media proxy, started at every login: what it found and
        // lost. Its errors are other texts and stay.
        QuietLine::new("mpris-proxy", "Bluetooth * found"),
        QuietLine::new("mpris-proxy", "Bluetooth * removed"),
        QuietLine::new("mpris-proxy", "Bluetooth * ignored"),
        QuietLine::new("mpris-proxy", "org.bluez appeared"),
        QuietLine::new("mpris-proxy", "org.bluez disappeared"),
        QuietLine::new("mpris-proxy", "player * at * found"),
        QuietLine::new("mpris-proxy", "player * at * disappear"),
        QuietLine::new("mpris-proxy", "Player * created"),
    ]
}

/// The filter.
#[derive(Debug, Clone, Default)]
pub struct Quiet {
    units: Vec<String>,
    lines: Vec<QuietLine>,
    user_managers: bool,
    ssh_sources: Vec<String>,
    warn_only_apps: Vec<String>,
    ha_app: bool,
    routine_shapes: bool,
    timer_jobs: Option<Arc<TimerJobs>>,
    inventory: Option<UnitInventory>,
    /// Units whose last run failed, by name: when.
    failed: Arc<Mutex<BTreeMap<String, i64>>>,
}

/// Most failed units whose next good line is waited for.
const MAX_FAILED: usize = 64;
/// How long it is waited for.
const FAILED_FOR_MS: i64 = 60 * 60 * 1000;

/// Routine Home Assistant Supervisor lines (identifier `hassio_supervisor`),
/// dropped at info and below even when a check or endpoint name inside them
/// holds a never-drop word ("Run check for dns_server_failed/dns_server",
/// "/core/info access from ..._tentacle"). Only these fixed shapes: the
/// periodic system checks, autofix and evaluation passes, host information
/// reloads, update-data fetches, backup file counts and the Tentacle's own
/// info polls (the seven fixed paths it reads, no other). A restart, stop, download or any other Supervisor line is
/// not here (FT-1135).
pub const HA_SUPERVISOR_ROUTINE: &[&str] = &[
    "*INFO (*) [supervisor.resolution.checks.base] Run check for *",
    "*INFO (*) [supervisor.resolution.check] Starting system checks with state *",
    "*INFO (*) [supervisor.resolution.check] System checks complete*",
    "*INFO (*) [supervisor.resolution.evaluate] Starting system evaluation with state *",
    "*INFO (*) [supervisor.resolution.evaluate] System evaluation complete*",
    "*INFO (*) [supervisor.resolution.fixup] Starting system autofix at state *",
    "*INFO (*) [supervisor.resolution.fixup] System autofix complete*",
    "*INFO (*) [supervisor.host.*] Updating *information*",
    "*INFO (*) [supervisor.host.manager] Host information reload completed*",
    "*INFO (*) [supervisor.updater] Fetching update data from *",
    "*INFO (*) [supervisor.backups.manager] Found * backup files*",
    "*INFO (*) [supervisor.api.middleware.security] /info access from *_flynnos_tentacle*",
    "*INFO (*) [supervisor.api.middleware.security] /host/info access from *_flynnos_tentacle*",
    "*INFO (*) [supervisor.api.middleware.security] /os/info access from *_flynnos_tentacle*",
    "*INFO (*) [supervisor.api.middleware.security] /core/info access from *_flynnos_tentacle*",
    "*INFO (*) [supervisor.api.middleware.security] /supervisor/info access from *_flynnos_tentacle*",
    "*INFO (*) [supervisor.api.middleware.security] /resolution/info access from *_flynnos_tentacle*",
    "*INFO (*) [supervisor.api.middleware.security] /backups/info access from *_flynnos_tentacle*",
];

/// Characters that may trail a message and are ignored by every check.
const TRAILING: [char; 4] = [' ', '\t', '\r', '\n'];

/// How an SSH daemon words a connection it ended before login, ahead of
/// the peer address (FT-1134).
const SSH_ENDED: &[&str] = &["Connection closed by ", "Connection reset by "];

/// Container identifiers on a Home Assistant host: the Docker journal driver
/// tags a container's lines with its name (apps `app_*`, older Supervisors
/// `addon_*`, the Supervisor's own containers `hassio_*`, and Core).
const HA_CONTAINER_IDENTIFIERS: &[&str] = &["app_*", "addon_*", "hassio_*", "homeassistant"];

/// The SSH app's identifiers on a Home Assistant host: the built-in SSH
/// add-on (`core_ssh`) and the community one (`a0d7b954_ssh`), under the
/// current (`app_`) and the older (`addon_`) Supervisor naming (FT-1134).
const HA_SSH_IDENTIFIERS: &[&str] = &[
    "app_core_ssh",
    "addon_core_ssh",
    "app_a0d7b954_ssh",
    "addon_a0d7b954_ssh",
];

/// This Tentacle app's own container (`app_<hash>_flynnos_tentacle`).
const HA_OWN_APP_IDENTIFIERS: &[&str] = &["app_*_flynnos_tentacle", "addon_*_flynnos_tentacle"];

/// The Tentacle's own startup and status lines (`tentacle: ...` on stderr,
/// which Docker logs at error priority): they are not incidents. A push
/// failure ("push to Kora failed ...") and every other line stay (FT-1134).
pub const TENTACLE_OWN_ROUTINE: &[&str] = &[
    "tentacle: started: *",
    "tentacle: stopped",
    "tentacle: device public key: *",
    "tentacle: made a new device key; *",
    "tentacle: push to Kora works again after *",
];

/// Is `msg` exactly `Connection closed by ADDR port N` (or `reset by`),
/// with an optional ` [preauth]`, where ADDR is one word that matches the
/// glob `src`? A user name ("authenticating user root 192.0.2.10"), extra
/// words before or after the port, or any other text make it a different
/// line, so it is kept.
fn ssh_ended_from(msg: &str, src: &str) -> bool {
    SSH_ENDED.iter().any(|p| {
        msg.strip_prefix(p)
            .and_then(|rest| rest.split_once(" port "))
            .is_some_and(|(peer, tail)| {
                let port = tail.strip_suffix(" [preauth]").unwrap_or(tail);
                !peer.is_empty()
                    && !peer.contains(char::is_whitespace)
                    && matches(src, peer)
                    && !port.is_empty()
                    && port.bytes().all(|b| b.is_ascii_digit())
            })
    })
}

/// `msg` without the `unit: ` systemd puts in front of it.
fn after_unit<'a>(msg: &'a str, unit: &str) -> &'a str {
    msg.strip_prefix(unit)
        .and_then(|m| m.strip_prefix(": "))
        .unwrap_or(msg)
}

/// A unit `systemd-run` made: `run-p<pid>-i<id>.service`.
fn is_run_unit(unit: &str) -> bool {
    unit.starts_with("run-p")
        && unit.contains("-i")
        && unit.ends_with(".service")
        && transient_unit(unit)
}

/// A routine lifecycle line of a unit (FT-1377): what CPU it used, the
/// "Starting" of a `systemd-run` unit, and the clean end of a unit that is
/// `meant_to_end`. A failed unit, a failed result and a restart loop are
/// other texts. The fleet updater's lines stay: Kora closes its incidents on
/// them.
fn is_routine_unit_line(unit: &str, msg: &str, meant_to_end: bool) -> bool {
    if unit == FLEET_UNIT {
        return false;
    }
    let msg = after_unit(msg, unit);
    let service_or_scope = unit.ends_with(".service") || unit.ends_with(".scope");
    (service_or_scope && msg.starts_with("Consumed ") && msg.contains(" CPU time"))
        || (meant_to_end && msg == "Deactivated successfully.")
        || (is_run_unit(unit) && msg.starts_with("Starting "))
}

/// What a user's own systemd manager says around every login and logout
/// (FT-1377). Its start-up lines carry no `USER_UNIT`, so they arrive as
/// lines of `user@<uid>.service`.
fn is_user_manager_routine(e: &Event, msg: &str) -> bool {
    let field = |k: &str| e.fields.get(k).map(String::as_str);
    if field("identifier") != Some("systemd") || field("pid").is_none_or(|p| p == "1") {
        return false;
    }
    let unit = e.unit.as_deref().unwrap_or("");
    let user_manager = match e.source {
        Source::Systemd => field("unit_scope").is_some_and(|s| s.starts_with("user:")),
        Source::Journal => unit.starts_with("user@") && unit.ends_with(".service"),
        _ => false,
    };
    if !user_manager {
        return false;
    }
    let msg = after_unit(msg, unit);
    matches!(
        msg,
        "Queued start job for default target default.target."
            | "Activating special unit exit.target..."
            | "Created slice session.slice - User Core Session Slice."
            | "Removed slice session.slice - User Core Session Slice."
            | "Created slice User Core Session Slice."
            | "Removed slice User Core Session Slice."
    ) || msg
        .strip_prefix("Startup finished in ")
        .and_then(|r| r.strip_suffix('.'))
        .is_some_and(|t| !t.is_empty() && !t.contains([':', ';']))
}

/// A line a Home Assistant app container wrote that names itself routine,
/// whatever stream level Docker gave it (FT-1432): the SSH add-on's accepted
/// logins and clean disconnects, and s6-overlay's `s6-rc: info:` lines and
/// the `info:` lines its start-up programs write under their own path
/// (`/package/admin/s6-overlay/libexec/preinit: info: ...`). A failed or
/// refused login and s6's warnings are other texts.
pub fn ha_line_is_info(identifier: &str, message: &str) -> bool {
    let plain = super::journal::strip_ansi(message);
    let msg = plain.trim_end_matches(TRAILING);
    let s6_info = msg.starts_with("s6-rc: info: ")
        || msg.split_once(": info: ").is_some_and(|(by, _)| {
            by.starts_with("/package/admin/s6-overlay") && !by.contains(' ')
        });
    if s6_info {
        return HA_CONTAINER_IDENTIFIERS
            .iter()
            .any(|g| matches(g, identifier));
    }
    if !HA_SSH_IDENTIFIERS.contains(&identifier) {
        return false;
    }
    let disconnected_user = matches("Disconnected from user * port *", msg)
        && msg.ends_with(|c: char| c.is_ascii_digit());
    disconnected_user
        || [
            "Accepted publickey for * from * port * ssh2*",
            "Accepted password for * from * port * ssh2",
            "Accepted keyboard-interactive/pam for * from * port * ssh2",
            "Received disconnect from * port *:11: disconnected by user",
        ]
        .iter()
        .any(|g| matches(g, msg))
}

impl Quiet {
    /// The filter the agent runs: the journal section's lists, its quiet
    /// options, and the HA app rules when the platform is `ha_app`. The
    /// agent and the tests build it the same way (FT-1134).
    pub fn from_config(j: &crate::config::JournalCfg, ha_app: bool) -> Quiet {
        Quiet::new(
            j.quiet_units
                .iter()
                .chain(&j.extra_quiet_units)
                .cloned()
                .collect(),
            j.quiet_lines
                .iter()
                .chain(&j.extra_quiet_lines)
                .cloned()
                .collect(),
        )
        .with_user_managers(j.quiet_user_managers)
        .with_ha_app(ha_app)
        .with_ssh_sources(j.quiet_ssh_sources.clone())
        .with_warn_only_apps(j.warn_only_apps.clone())
        .with_routine_shapes(true)
    }

    /// One line for the startup log: whether the HA app rules are on and
    /// how many SSH sources are set. A count only, never the addresses
    /// (FT-1134).
    pub fn summary(&self) -> String {
        format!(
            "quiet: ha_app={} ssh_sources={}",
            if self.ha_app { "yes" } else { "no" },
            self.ssh_sources.len()
        )
    }

    /// A filter from the two lists (defaults plus extras, already joined).
    pub fn new(units: Vec<String>, lines: Vec<QuietLine>) -> Quiet {
        Quiet {
            units,
            lines,
            user_managers: false,
            ssh_sources: Vec::new(),
            warn_only_apps: Vec::new(),
            ha_app: false,
            routine_shapes: false,
            timer_jobs: None,
            inventory: None,
            failed: Arc::default(),
        }
    }

    /// Learn which services a timer starts, from the unit files.
    pub fn with_timer_jobs(mut self, jobs: TimerJobs) -> Quiet {
        self.timer_jobs = Some(Arc::new(jobs));
        self
    }

    /// Learn which services are oneshot, from the systemd collector.
    pub fn with_inventory(mut self, inventory: UnitInventory) -> Quiet {
        self.inventory = Some(inventory);
        self
    }

    /// Is `unit` one that is meant to end? Unknown is no.
    fn is_meant_to_end(&self, e: &Event, unit: &str) -> bool {
        if unit.ends_with(".scope") || is_run_unit(unit) {
            return true;
        }
        // the timers and oneshots known are the system's, not a user's
        e.fields.get("unit_scope").map(String::as_str) == Some("system")
            && unit.ends_with(".service")
            && (self.timer_jobs.as_ref().is_some_and(|j| j.is_job(unit))
                || self.inventory.as_ref().is_some_and(|i| i.is_oneshot(unit)))
    }

    /// Notes a unit's failed run, and says whether `e` is the first good end
    /// of a run after one (FT-1870).
    fn ends_a_failure(&self, e: &Event) -> bool {
        let (Source::Systemd, Some(unit)) = (e.source, e.unit.as_deref()) else {
            return false;
        };
        let short_timer_service = unit.ends_with(".service")
            && e.fields.get("unit_scope").is_none_or(|s| s == "system")
            && self
                .inventory
                .as_ref()
                .is_some_and(|i| i.timer_every_s(unit).is_some());
        if !short_timer_service {
            return false;
        }
        let msg = after_unit(e.message.trim_end_matches(TRAILING), unit);
        let Ok(mut failed) = self.failed.lock() else {
            return false;
        };
        if msg.starts_with("Failed with result") {
            failed.insert(unit.to_string(), e.time_ms);
            if failed.len() > MAX_FAILED
                && let Some(oldest) = failed.iter().min_by_key(|(_, t)| **t)
            {
                let oldest = oldest.0.clone();
                failed.remove(&oldest);
            }
            return false;
        }
        (msg.starts_with("Finished ") || msg == "Deactivated successfully.")
            && failed
                .remove(unit)
                .is_some_and(|t| e.time_ms.saturating_sub(t) <= FAILED_FOR_MS)
    }

    /// Also drop the fixed routine shapes of the module text (FT-1377).
    pub fn with_routine_shapes(mut self, on: bool) -> Quiet {
        self.routine_shapes = on;
        self
    }

    /// Forward only warnings and worse from these apps (globs on the
    /// container name or the syslog identifier): a media server or a
    /// container whose info lines are noise (FT-1119). Everything below
    /// warning is dropped, including lines that mention a failure at info.
    /// Names come from the device's config, never from code.
    pub fn with_warn_only_apps(mut self, apps: Vec<String>) -> Quiet {
        self.warn_only_apps = apps.into_iter().filter(|s| !s.is_empty()).collect();
        self
    }

    fn is_warn_only_app(&self, e: &Event) -> bool {
        if self.warn_only_apps.is_empty() {
            return false;
        }
        let ident = e.fields.get("identifier");
        self.warn_only_apps.iter().any(|g| {
            e.container.as_deref().is_some_and(|c| matches(g, c))
                || ident.is_some_and(|i| matches(g, i))
        })
    }

    fn is_ha_supervisor_routine(e: &Event, msg: &str) -> bool {
        e.fields.get("identifier").map(String::as_str) == Some("hassio_supervisor")
            && HA_SUPERVISOR_ROUTINE.iter().any(|g| matches(g, msg))
    }

    /// Also drop the SSH "connection closed or reset before login" lines
    /// from these peer addresses (globs), even though `[preauth]` normally
    /// keeps them: a health check that connects and leaves (FT-1134). The
    /// addresses come from the device's config, never from code. A line
    /// that names a user ("authenticating user", "invalid user") is kept,
    /// and so is any line that is not exactly `Connection closed by ADDR
    /// port N` with an optional ` [preauth]` after it.
    pub fn with_ssh_sources(mut self, sources: Vec<String>) -> Quiet {
        self.ssh_sources = sources.into_iter().filter(|s| !s.is_empty()).collect();
        self
    }

    /// Run inside a Home Assistant app (`platform = "ha_app"`): container
    /// lines count at the level they name (info when none), the SSH add-on
    /// counts as an SSH daemon, and the Tentacle app's own startup and
    /// status lines are routine (FT-1134, FT-1135).
    pub fn with_ha_app(mut self, on: bool) -> Quiet {
        self.ha_app = on;
        self
    }

    /// A line the Docker journal driver wrote for a container (HA app).
    fn is_container_line(e: &Event) -> bool {
        e.source == Source::Journal
            && (e.container.is_some()
                || e.unit.as_deref() == Some("docker.service")
                || e.fields
                    .get("identifier")
                    .is_some_and(|i| HA_CONTAINER_IDENTIFIERS.iter().any(|g| matches(g, i))))
    }

    /// The severity the drop checks use. In an HA app a container line at
    /// error (the stream's level, which every stdout and stderr line gets)
    /// counts as the level the message names, or info when it names none.
    /// On any platform a container line or a warn-only app's line takes the
    /// level its message names, and keeps the event's own level when it
    /// names none (FT-1119: Servarr `[Warn]`, qBittorrent `(W)`, gluetun
    /// `WARN` on a plain Linux box). Anything else, including a real
    /// warning from another source, keeps its level.
    fn effective_severity(&self, e: &Event) -> Severity {
        if self.ha_app && e.severity == Severity::Error && Self::is_container_line(e) {
            level_word(&e.message).unwrap_or(Severity::Info)
        } else if Self::is_container_line(e) || self.is_warn_only_app(e) {
            level_word(&e.message).unwrap_or(e.severity)
        } else {
            e.severity
        }
    }

    fn is_ssh_identifier(&self, ident: &str) -> bool {
        matches("sshd*", ident) || (self.ha_app && HA_SSH_IDENTIFIERS.contains(&ident))
    }

    fn is_quiet_ssh_source(&self, e: &Event, msg: &str) -> bool {
        if self.ssh_sources.is_empty() {
            return false;
        }
        let Some(ident) = e.fields.get("identifier") else {
            return false;
        };
        if !self.is_ssh_identifier(ident) {
            return false;
        }
        self.ssh_sources.iter().any(|src| ssh_ended_from(msg, src))
    }

    /// The Tentacle app's own startup and status lines (HA app only).
    fn is_own_app_routine(&self, e: &Event, msg: &str) -> bool {
        self.ha_app
            && e.fields
                .get("identifier")
                .is_some_and(|i| HA_OWN_APP_IDENTIFIERS.iter().any(|g| matches(g, i)))
            && TENTACLE_OWN_ROUTINE.iter().any(|g| matches(g, msg))
    }

    /// Also drop the lifecycle lines of per-user systemd managers.
    pub fn with_user_managers(mut self, on: bool) -> Quiet {
        self.user_managers = on;
        self
    }

    /// Is `e` (as the journal collector made it) a routine line to drop?
    pub fn drops(&self, e: &Event) -> bool {
        if self.ends_a_failure(e) {
            return false;
        }
        if self.effective_severity(e) >= Severity::Warning {
            return false;
        }
        // Every check reads the message without its trailing space, tab,
        // CR or LF: container stdout and some daemons end a line with one,
        // and an exact shape would never match it (FT-1134). The line that
        // is forwarded keeps its text as it was.
        let msg = e.message.trim_end_matches(TRAILING);
        if self.is_quiet_ssh_source(e, msg)
            // A line whose level was only guessed (an error stream line that
            // named no level) is never dropped just for being from a
            // warn-only app: it may be a real failure (FT-1361).
            || (self.is_warn_only_app(e) && !e.fields.contains_key("level_guess"))
            || Self::is_ha_supervisor_routine(e, msg)
            || self.is_own_app_routine(e, msg)
            // before the never-drop words: the session slice is called
            // "User Core Session Slice"
            || (self.routine_shapes && self.user_managers && is_user_manager_routine(e, msg))
        {
            return true;
        }
        let lower = msg.to_ascii_lowercase();
        if NEVER_DROP.iter().any(|w| lower.contains(w)) {
            return false;
        }
        let user_manager = self.user_managers
            && e.fields.get("identifier").map(String::as_str) == Some("systemd")
            && e.fields.get("pid").is_some_and(|p| p != "1");
        if self.routine_shapes
            && e.source == Source::Systemd
            && let Some(unit) = e.unit.as_deref()
            && is_routine_unit_line(unit, msg, self.is_meant_to_end(e, unit))
        {
            return true;
        }
        if e.source == Source::Systemd
            && let Some(unit) = e.unit.as_deref()
            && (user_manager || self.units.iter().any(|g| matches(g, unit)))
        {
            let msg = msg
                .strip_prefix(unit)
                .and_then(|m| m.strip_prefix(": "))
                .unwrap_or(msg);
            if LIFECYCLE.iter().any(|p| msg.starts_with(p)) {
                return true;
            }
        }
        if let Some(ident) = e.fields.get("identifier") {
            return self
                .lines
                .iter()
                .any(|l| matches(&l.identifier, ident) && matches(&l.message, msg));
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quiet() -> Quiet {
        let mut units = default_units();
        units.push("drive-watch.service".into());
        Quiet::new(units, default_lines())
    }

    fn sys(unit: &str, sev: Severity, msg: &str) -> Event {
        Event::new("DV-0", Source::Systemd, 1, sev, msg)
            .with_unit(unit)
            .with_field("identifier", "systemd")
    }

    fn line(ident: &str, sev: Severity, msg: &str) -> Event {
        Event::new("DV-0", Source::Journal, 1, sev, msg).with_field("identifier", ident)
    }

    #[test]
    fn routine_lifecycle_lines_of_quiet_units_are_dropped() {
        let q = quiet();
        for m in [
            "Starting systemd-timedated.service - Time & Date Service...",
            "Started systemd-timedated.service - Time & Date Service.",
            "systemd-timedated.service: Deactivated successfully.",
            "Starting Time & Date Service...",
        ] {
            assert!(
                q.drops(&sys("systemd-timedated.service", Severity::Info, m)),
                "{m}"
            );
        }
        assert!(q.drops(&sys(
            "drive-watch.service",
            Severity::Info,
            "Finished drive-watch.service - Log drive presence."
        )));
        assert!(q.drops(&sys(
            "drive-watch.service",
            Severity::Info,
            "drive-watch.service: Consumed 21ms CPU time."
        )));
        assert!(q.drops(&sys(
            "session-12.scope",
            Severity::Info,
            "Started session-12.scope - Session 12 of User someone."
        )));
    }

    #[test]
    fn failures_and_warnings_are_never_dropped() {
        let q = quiet();
        for (sev, m) in [
            (Severity::Warning, "Starting drive-watch.service..."),
            (
                Severity::Error,
                "drive-watch.service: Failed with result 'exit-code'.",
            ),
            (
                Severity::Info,
                "drive-watch.service: Failed with result 'exit-code'.",
            ),
            (
                Severity::Info,
                "drive-watch.service: Start request repeated too quickly.",
            ),
            (
                Severity::Notice,
                "drive-watch.service: Main process exited, code=dumped, status=11/SEGV",
            ),
            (Severity::Info, "Stopped drive-watch.service (core dumped)."),
            (
                Severity::Warning,
                "drive-watch.service: Got notification message from PID 9, but reception only permitted for main PID 8",
            ),
        ] {
            assert!(!q.drops(&sys("drive-watch.service", sev, m)), "{m}");
        }
    }

    #[test]
    fn other_units_and_other_lines_are_kept() {
        let q = quiet();
        assert!(!q.drops(&sys(
            "nginx.service",
            Severity::Info,
            "Started nginx.service - A web server."
        )));
        assert!(!q.drops(&sys(
            "drive-watch.service",
            Severity::Info,
            "Reloading drive-watch.service"
        )));
        // A non-systemd source naming a quiet unit is not a lifecycle line.
        let mut e = sys("systemd-timedated.service", Severity::Info, "Started x");
        e.source = Source::Journal;
        e.fields.insert("identifier".into(), "something".into());
        assert!(!q.drops(&e));
    }

    #[test]
    fn session_lines_are_dropped_but_logins_and_bad_auth_kept() {
        let q = quiet();
        assert!(q.drops(&line(
            "dbus-daemon",
            Severity::Info,
            "[system] Activating via systemd: service name='org.freedesktop.timedate1' unit='dbus-org.freedesktop.timedate1.service'"
        )));
        assert!(q.drops(&line(
            "sshd-session",
            Severity::Info,
            "Connection closed by <ip4:1> port 5"
        )));
        assert!(q.drops(&line(
            "systemd-logind",
            Severity::Info,
            "New session 7 of user someone."
        )));
        assert!(!q.drops(&line(
            "sshd",
            Severity::Info,
            "Accepted publickey for someone from <ip4:1> port 5 ssh2"
        )));
        assert!(!q.drops(&line(
            "sshd",
            Severity::Info,
            "Connection closed by authenticating user root <ip4:1> port 5 [preauth]"
        )));
        assert!(!q.drops(&line(
            "sshd",
            Severity::Info,
            "Connection closed by invalid user admin <ip4:1> port 5 [preauth]"
        )));
        assert!(!q.drops(&line(
            "sshd-session",
            Severity::Info,
            "Connection closed by <ip4:1> port 5 [preauth]"
        )));
        assert!(!q.drops(&line(
            "sshd",
            Severity::Warning,
            "Connection closed by <ip4:1> port 5"
        )));
    }

    #[test]
    fn ssh_lines_from_a_configured_source_are_dropped_even_before_login() {
        let q = quiet().with_ssh_sources(vec!["192.0.2.10".into()]);
        for m in [
            "Connection closed by 192.0.2.10 port 40222 [preauth]",
            "Connection reset by 192.0.2.10 port 40223 [preauth]",
            "Connection closed by 192.0.2.10 port 40224",
        ] {
            assert!(q.drops(&line("sshd-session", Severity::Info, m)), "{m}");
        }
        // Other peers, named users and worse severities are kept.
        for (sev, m) in [
            (
                Severity::Info,
                "Connection closed by 192.0.2.99 port 40222 [preauth]",
            ),
            (
                Severity::Info,
                "Connection closed by authenticating user root 192.0.2.10 port 5 [preauth]",
            ),
            (
                Severity::Info,
                "Connection closed by invalid user admin 192.0.2.10 port 5 [preauth]",
            ),
            (
                Severity::Warning,
                "Connection closed by 192.0.2.10 port 40222 [preauth]",
            ),
            (
                Severity::Info,
                "Accepted publickey for someone from 192.0.2.10 port 5 ssh2",
            ),
        ] {
            assert!(!q.drops(&line("sshd-session", sev, m)), "{m}");
        }
        // Not sshd: kept. No sources configured: kept.
        assert!(!q.drops(&line(
            "other",
            Severity::Info,
            "Connection closed by 192.0.2.10 port 1 [preauth]"
        )));
        assert!(!quiet().drops(&line(
            "sshd-session",
            Severity::Info,
            "Connection closed by 192.0.2.10 port 1 [preauth]"
        )));
    }

    #[test]
    fn user_manager_lifecycle_is_dropped_but_not_pid_1() {
        let q = quiet().with_user_managers(true);
        let user = |unit: &str, m: &str| sys(unit, Severity::Info, m).with_field("pid", "4242");
        assert!(q.drops(&user(
            "paths.target",
            "Reached target paths.target - Paths."
        )));
        assert!(q.drops(&user(
            "gpg-agent.socket",
            "Listening on gpg-agent.socket - agent."
        )));
        assert!(q.drops(&user(
            "app.slice",
            "Created slice app.slice - User Application Slice."
        )));
        assert!(!q.drops(&user(
            "app.service",
            "app.service: Failed with result 'exit-code'."
        )));
        // PID 1 about a unit not in the list is kept.
        let pid1 = sys(
            "paths.target",
            Severity::Info,
            "Reached target paths.target - Paths.",
        )
        .with_field("pid", "1");
        assert!(!q.drops(&pid1));
        // Off: kept.
        assert!(!quiet().drops(&user(
            "paths.target",
            "Reached target paths.target - Paths."
        )));
    }

    #[test]
    fn empty_lists_drop_nothing() {
        let q = Quiet::default();
        assert!(!q.drops(&sys(
            "systemd-timedated.service",
            Severity::Info,
            "Started systemd-timedated.service."
        )));
    }

    #[test]
    fn warn_only_apps_forward_only_warnings_and_errors() {
        let q = quiet().with_warn_only_apps(vec!["example-media".into(), "example-app-*".into()]);
        let c = |name: &str, sev: Severity, m: &str| {
            Event::new("DV-0", Source::Journal, 1, sev, m)
                .with_container(name)
                .with_field("identifier", name)
        };
        // Info and below are dropped, even with a failure word in them.
        for (name, sev, m) in [
            ("example-app-one", Severity::Info, "request served in 3 ms"),
            ("example-app-two", Severity::Debug, "cache warm"),
            ("example-app-one", Severity::Notice, "listening on :8080"),
            (
                "example-app-one",
                Severity::Info,
                "retry after failed fetch",
            ),
        ] {
            assert!(q.drops(&c(name, sev, m)), "{m}");
        }
        // The identifier alone (a native service) matches too.
        assert!(q.drops(&line("example-media", Severity::Info, "scan done")));
        // Warnings and errors are forwarded.
        for sev in [Severity::Warning, Severity::Error, Severity::Critical] {
            assert!(!q.drops(&c("example-app-one", sev, "disk almost full")));
            assert!(!q.drops(&line("example-media", sev, "transcode failed")));
        }
        // Other apps are untouched, and so is a box with no names set.
        assert!(!q.drops(&c("other-app", Severity::Info, "request served")));
        assert!(!quiet().drops(&c("example-app-one", Severity::Info, "request served")));
    }

    #[test]
    fn routine_supervisor_lines_drop_but_restarts_and_failures_stay() {
        let q = quiet();
        let sup = |sev: Severity, m: &str| line("hassio_supervisor", sev, m);
        for m in [
            "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.resolution.checks.base] Run check for dns_server_failed/dns_server",
            "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.resolution.check] Starting system checks with state running",
            "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.resolution.check] System checks complete",
            "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.resolution.evaluate] Starting system evaluation with state running",
            "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.resolution.evaluate] System evaluation complete",
            "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.resolution.fixup] Starting system autofix at state running",
            "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.resolution.fixup] System autofix complete",
            "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.host.sound] Updating PulseAudio information",
            "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.host.network] Updating local network information",
            "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.host.manager] Host information reload completed",
            "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.updater] Fetching update data from https://example.test/stable.json",
            "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.backups.manager] Found 3 backup files",
            "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.api.middleware.security] /core/info access from aaaa1111_flynnos_tentacle",
            "\u{1b}[32m2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.api.middleware.security] /os/info access from aaaa1111_flynnos_tentacle\u{1b}[0m",
        ] {
            assert!(q.drops(&sup(Severity::Info, m)), "{m}");
        }
        // Kept: restarts, stops, downloads, other apps' access, any
        // warning or error, and the same text from another identifier.
        for (sev, m) in [
            (
                Severity::Info,
                "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.docker.manager] Stopping homeassistant application",
            ),
            (
                Severity::Info,
                "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.homeassistant.core] Restarting Home Assistant Core",
            ),
            (
                Severity::Info,
                "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.homeassistant.core] Downloading Home Assistant Core image, 40%",
            ),
            (
                Severity::Info,
                "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.apps.addon] Out of memory in app_example_one, OOM",
            ),
            (
                Severity::Info,
                "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.api.middleware.security] /core/info access from core_example",
            ),
            (
                Severity::Info,
                "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.resolution.check] System checks failed",
            ),
            (
                Severity::Warning,
                "2026-01-02 03:04:05.678 WARNING (MainThread) [supervisor.resolution.checks.base] Run check for free_space/system",
            ),
            (
                Severity::Error,
                "2026-01-02 03:04:05.678 ERROR (MainThread) [supervisor.resolution.fixup] System autofix complete",
            ),
        ] {
            assert!(!q.drops(&sup(sev, m)), "{m}");
        }
        assert!(!q.drops(&line(
            "other",
            Severity::Info,
            "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.resolution.check] System checks complete"
        )));
    }

    /// A container line as the Docker journal driver writes it on Home
    /// Assistant: error priority whatever the line says (the event as
    /// `journal::parse_line` makes it, so the severity is the stream's).
    fn ha(ident: &str, sev: Severity, msg: &str) -> Event {
        Event::new("DV-0", Source::Journal, 1, sev, msg)
            .with_unit("docker.service")
            .with_field("identifier", ident)
            .with_field("pid", "646")
            .with_field("transport", "journal")
    }

    fn ha_quiet() -> Quiet {
        quiet()
            .with_ha_app(true)
            .with_ssh_sources(vec!["192.0.2.10".into()])
    }

    #[test]
    fn ha_ssh_app_preauth_closes_from_the_health_check_are_dropped_at_error_priority() {
        let q = ha_quiet();
        for ident in [
            "app_core_ssh",
            "addon_core_ssh",
            "app_a0d7b954_ssh",
            "addon_a0d7b954_ssh",
        ] {
            for m in [
                "Connection closed by 192.0.2.10 port 59434 [preauth]",
                "Connection reset by 192.0.2.10 port 59434 [preauth]",
                "Connection closed by 192.0.2.10 port 59434",
            ] {
                assert!(q.drops(&ha(ident, Severity::Error, m)), "{ident} {m}");
            }
        }
    }

    #[test]
    fn ha_ssh_lines_that_could_be_real_alerts_are_kept() {
        let q = ha_quiet();
        let ssh = |sev: Severity, m: &str| ha("app_core_ssh", sev, m);
        for (sev, m) in [
            // Another peer.
            (
                Severity::Error,
                "Connection closed by 192.0.2.99 port 59434 [preauth]",
            ),
            // A user is named.
            (
                Severity::Error,
                "Connection closed by authenticating user root 192.0.2.10 port 59434 [preauth]",
            ),
            (
                Severity::Error,
                "Connection closed by invalid user admin 192.0.2.10 port 59434 [preauth]",
            ),
            // Extra text after the port: a forged line cannot ride along.
            (
                Severity::Error,
                "Connection closed by 192.0.2.10 port 59434 [preauth] Failed password for root",
            ),
            (
                Severity::Error,
                "Connection closed by 192.0.2.10 port 59434 extra port 1",
            ),
            (
                Severity::Error,
                "Connection closed by 192.0.2.10 port abc [preauth]",
            ),
            // Not a connection end.
            (
                Severity::Error,
                "Accepted publickey for someone from 192.0.2.10 port 59434 ssh2",
            ),
            (
                Severity::Error,
                "Failed password for root from 192.0.2.10 port 59434 ssh2",
            ),
            // A line that names its own level above info is kept.
            (
                Severity::Error,
                "ERROR: Connection closed by 192.0.2.10 port 59434 [preauth]",
            ),
            (
                Severity::Error,
                "WARNING Connection closed by 192.0.2.10 port 59434 [preauth]",
            ),
            // A real warning or worse priority.
            (
                Severity::Warning,
                "Connection closed by 192.0.2.10 port 59434 [preauth]",
            ),
            (
                Severity::Critical,
                "Connection closed by 192.0.2.10 port 59434 [preauth]",
            ),
        ] {
            assert!(!q.drops(&ssh(sev, m)), "{m}");
        }
        // Another container with the same words is not the SSH app.
        assert!(!q.drops(&ha(
            "app_example_one",
            Severity::Error,
            "Connection closed by 192.0.2.10 port 59434 [preauth]"
        )));
        // Off the ha_app platform nothing changes: the add-on name is not
        // an SSH daemon and error priority is error.
        let plain = quiet().with_ssh_sources(vec!["192.0.2.10".into()]);
        assert!(!plain.drops(&ha(
            "app_core_ssh",
            Severity::Error,
            "Connection closed by 192.0.2.10 port 59434 [preauth]"
        )));
        // No sources configured: kept even in an HA app.
        assert!(!quiet().with_ha_app(true).drops(&ha(
            "app_core_ssh",
            Severity::Error,
            "Connection closed by 192.0.2.10 port 59434 [preauth]"
        )));
    }

    #[test]
    fn ha_container_lines_count_at_their_own_level() {
        let q = quiet()
            .with_ha_app(true)
            .with_warn_only_apps(vec!["app_example_*".into()]);
        // No level word: info, so a warn-only app's line is dropped.
        assert!(q.drops(&ha(
            "app_example_one",
            Severity::Error,
            "request served in 3 ms"
        )));
        // A level word says what it is.
        assert!(q.drops(&ha(
            "app_example_one",
            Severity::Error,
            "2026-01-02 03:04:05 INFO retry after failed fetch"
        )));
        // Real warnings and errors pass, by the word or by the priority.
        assert!(!q.drops(&ha(
            "app_example_one",
            Severity::Error,
            "2026-01-02 03:04:05 ERROR cannot reach database"
        )));
        assert!(!q.drops(&ha(
            "app_example_one",
            Severity::Warning,
            "request served in 3 ms"
        )));
        // Outside an HA app a plain error line from the same app is kept.
        let plain = quiet().with_warn_only_apps(vec!["app_example_*".into()]);
        assert!(!plain.drops(&ha(
            "app_example_one",
            Severity::Error,
            "request served in 3 ms"
        )));
        // A line that is not a container line keeps its priority.
        assert!(!q.drops(&line(
            "someservice",
            Severity::Error,
            "request served in 3 ms"
        )));
    }

    #[test]
    fn ha_failure_words_still_keep_a_level_less_container_line() {
        // NEVER_DROP applies to the generic lists even when the line counts
        // as info.
        let mut q = quiet().with_ha_app(true);
        q.lines.push(QuietLine::new("app_example_one", "*"));
        assert!(q.drops(&ha("app_example_one", Severity::Error, "all fine")));
        assert!(!q.drops(&ha(
            "app_example_one",
            Severity::Error,
            "connection refused by upstream"
        )));
    }

    #[test]
    fn the_tentacle_apps_own_startup_and_status_lines_are_dropped_in_an_ha_app() {
        let q = quiet().with_ha_app(true);
        let own = |sev: Severity, m: &str| ha("app_20a8162f_flynnos_tentacle", sev, m);
        for m in [
            "tentacle: started: device DV-0, warn mode, collectors journal,metrics,network,supervisor",
            "tentacle: stopped",
            "tentacle: device public key: 0000000000000000000000000000000000000000000000000000000000000000 (fingerprint 0000000000000000)",
            "tentacle: push to Kora works again after 3 failed tries over 120s",
        ] {
            assert!(q.drops(&own(Severity::Error, m)), "{m}");
        }
        // The older Supervisor naming too.
        assert!(q.drops(&ha(
            "addon_20a8162f_flynnos_tentacle",
            Severity::Error,
            "tentacle: started: device DV-0, warn mode, collectors journal"
        )));
        // Failures and anything else from the app are kept.
        for (sev, m) in [
            (
                Severity::Error,
                "tentacle: push to Kora failed: connection refused",
            ),
            (
                Severity::Error,
                "tentacle: push to Kora still failing (9 tries over 300s): timed out",
            ),
            (
                Severity::Error,
                "tentacle: cannot save the pipeline state: denied",
            ),
            (
                Severity::Error,
                "tentacle: no [kora] in the config: spooling only",
            ),
            (Severity::Warning, "tentacle: started: device DV-0"),
        ] {
            assert!(!q.drops(&own(sev, m)), "{m}");
        }
        // The same words from another container, or outside an HA app, stay.
        assert!(!q.drops(&ha(
            "app_example_one",
            Severity::Error,
            "tentacle: started: device DV-0, warn mode, collectors journal"
        )));
        assert!(!quiet().drops(&ha(
            "app_20a8162f_flynnos_tentacle",
            Severity::Error,
            "tentacle: started: device DV-0, warn mode, collectors journal"
        )));
    }

    #[test]
    fn ha_supervisor_routine_lines_drop_at_error_priority_and_real_errors_stay() {
        let q = quiet().with_ha_app(true);
        let sup = |sev: Severity, m: &str| ha("hassio_supervisor", sev, m);
        // Docker logs the Supervisor's stdout at error priority; the word
        // INFO in the line (colour codes or not) is its real level.
        for m in [
            "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.resolution.checks.base] Run check for dns_server_failed/dns_server",
            "\u{1b}[32m2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.updater] Fetching update data from https://example.test/stable.json\u{1b}[0m",
            "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.api.middleware.security] /core/info access from aaaa1111_flynnos_tentacle",
        ] {
            assert!(q.drops(&sup(Severity::Error, m)), "{m}");
        }
        for (sev, m) in [
            (
                Severity::Error,
                "2026-01-02 03:04:05.678 ERROR (MainThread) [supervisor.resolution.fixup] System autofix complete",
            ),
            (
                Severity::Error,
                "2026-01-02 03:04:05.678 WARNING (MainThread) [supervisor.resolution.checks.base] Run check for free_space/system",
            ),
            (
                Severity::Error,
                "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.docker.manager] Stopping homeassistant application",
            ),
            (
                Severity::Error,
                "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.api.middleware.security] /core/info access from core_example",
            ),
        ] {
            assert!(!q.drops(&sup(sev, m)), "{m}");
        }
    }

    /// A warn-only container line as the NUC's journald driver writes it:
    /// priority 6 whatever the line says.
    fn nuc(name: &str, msg: &str) -> Event {
        Event::new("DV-0", Source::Journal, 1, Severity::Info, msg)
            .with_container(name)
            .with_field("identifier", name)
            .with_field("transport", "journal")
    }

    #[test]
    fn warn_only_containers_keep_their_named_warnings_on_a_plain_box() {
        let q = quiet().with_warn_only_apps(
            [
                "jellyfin",
                "qbittorrent",
                "sonarr",
                "radarr",
                "gluetun",
                "prowlarr",
            ]
            .map(String::from)
            .to_vec(),
        );
        let kept = [
            ("prowlarr", "[Error] Cardigann: indexer failed"),
            ("prowlarr", "[Warn] HttpClient: HTTP Error - Res: 503"),
            ("sonarr", "[Warn] DownloadClientCheck: slow"),
            ("radarr", "[Fatal] Bootstrap: cannot start"),
            ("sonarr", "2026-01-02 03:04:05.6|Warn|ImportDecisionMaker|x"),
            ("qbittorrent", "(W) 2026-01-02T03:04:05 - Peer banned"),
            ("qbittorrent", "(C) 2026-01-02T03:04:05 - I/O error"),
            ("gluetun", "2026-01-02T03:04:05Z WARN [dns] retrying"),
            ("gluetun", "2026-01-02T03:04:05Z ERROR [vpn] tunnel down"),
            (
                "jellyfin",
                "[2026-01-02 03:04:05.678 +00:00] [WRN] [3] App: slow",
            ),
            (
                "jellyfin",
                "[2026-01-02 03:04:05.678 +00:00] [ERR] [3] App: boom",
            ),
        ];
        for (app, m) in kept {
            assert!(!q.drops(&nuc(app, m)), "{m}");
        }
        let dropped = [
            ("prowlarr", "[Info] Bootstrap: started"),
            ("prowlarr", "[Debug] x"),
            ("sonarr", "[Trace] x"),
            ("radarr", "2026-01-02 03:04:05.6|Info|Housekeeper|ran"),
            ("qbittorrent", "(N) 2026-01-02T03:04:05 - WebUI started"),
            ("qbittorrent", "(I) 2026-01-02T03:04:05 - detail"),
            ("gluetun", "2026-01-02T03:04:05Z INFO [vpn] connected"),
            ("gluetun", "2026-01-02T03:04:05Z DEBUG [x] y"),
            (
                "jellyfin",
                "[2026-01-02 03:04:05.678 +00:00] [INF] [3] App: ok",
            ),
            // No level word: the stream's level (info here) stands.
            ("sonarr", "plain text, no level"),
        ];
        for (app, m) in dropped {
            assert!(q.drops(&nuc(app, m)), "{m}");
        }
        // Prose that merely starts with the word is not a level.
        assert_eq!(level_word("Warn me later"), None);
        assert_eq!(level_word("Error budget left"), None);
    }

    #[test]
    fn the_named_level_wins_on_a_plain_box_for_events_not_yet_re_levelled() {
        let q = quiet().with_warn_only_apps(vec!["sonarr".into()]);
        // An event whose stream level is error but whose line says Info.
        let mut e = nuc("sonarr", "[Info] Housekeeping done");
        e.severity = Severity::Error;
        assert!(q.drops(&e));
        // A level-less error line stays an error.
        let mut e = nuc("sonarr", "boom");
        e.severity = Severity::Error;
        assert!(!q.drops(&e));
    }

    /// Container stdout and some daemons end a line with a space, a tab or
    /// a carriage return; every drop rule must still match (FT-1134).
    const TAILS: [&str; 5] = [" ", "  ", "\t", "\r", " \r\n"];

    #[test]
    fn trailing_whitespace_does_not_defeat_the_ssh_source_rule() {
        let q = ha_quiet();
        for tail in TAILS {
            for m in [
                "Connection closed by 192.0.2.10 port 59434 [preauth]",
                "Connection reset by 192.0.2.10 port 59434 [preauth]",
                "Connection closed by 192.0.2.10 port 59434",
            ] {
                let e = ha("app_core_ssh", Severity::Error, &format!("{m}{tail}"));
                assert!(q.drops(&e), "{m:?} + {tail:?}");
            }
        }
        // Still exact: a user name, extra words or another peer stay.
        for m in [
            "Connection closed by authenticating user root 192.0.2.10 port 5 [preauth]",
            "Connection closed by 192.0.2.99 port 5 [preauth]",
            "Connection closed by 192.0.2.10 port 5 [preauth] extra",
        ] {
            for tail in TAILS {
                let e = ha("app_core_ssh", Severity::Error, &format!("{m}{tail}"));
                assert!(!q.drops(&e), "{m:?} + {tail:?}");
            }
        }
        // The forwarded text is not changed by the check.
        let e = ha(
            "app_core_ssh",
            Severity::Error,
            "Connection closed by 192.0.2.99 port 5 [preauth] ",
        );
        assert!(!q.drops(&e));
        assert_eq!(
            e.message,
            "Connection closed by 192.0.2.99 port 5 [preauth] "
        );
    }

    #[test]
    fn trailing_whitespace_does_not_defeat_the_own_app_rule() {
        let q = quiet().with_ha_app(true);
        for tail in TAILS {
            for m in [
                "tentacle: stopped",
                "tentacle: started: device DV-0, warn mode",
            ] {
                let e = ha(
                    "app_20a8162f_flynnos_tentacle",
                    Severity::Error,
                    &format!("{m}{tail}"),
                );
                assert!(q.drops(&e), "{m:?} + {tail:?}");
            }
            let e = ha(
                "app_20a8162f_flynnos_tentacle",
                Severity::Error,
                &format!("tentacle: push to Kora failed: refused{tail}"),
            );
            assert!(!q.drops(&e), "{tail:?}");
        }
    }

    #[test]
    fn trailing_whitespace_does_not_defeat_the_supervisor_rule() {
        let q = quiet().with_ha_app(true);
        for tail in TAILS {
            let routine = format!(
                "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.host.manager] Host information reload completed{tail}"
            );
            assert!(
                q.drops(&ha("hassio_supervisor", Severity::Error, &routine)),
                "{tail:?}"
            );
            let poll = format!(
                "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.api.middleware.security] /core/info access from aaaa1111_flynnos_tentacle{tail}"
            );
            assert!(
                q.drops(&ha("hassio_supervisor", Severity::Error, &poll)),
                "{tail:?}"
            );
            let restart = format!(
                "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.docker.manager] Stopping homeassistant application{tail}"
            );
            assert!(
                !q.drops(&ha("hassio_supervisor", Severity::Error, &restart)),
                "{tail:?}"
            );
        }
    }

    #[test]
    fn trailing_whitespace_does_not_defeat_configured_line_rules() {
        // The batmon and mosquitto rules the HA profile ships end in an
        // exact tail, so a trailing space defeated them.
        let q = Quiet::new(
            Vec::new(),
            vec![
                QuietLine::new(
                    "*_core_mosquitto",
                    "*Saving in-memory database to /data//mosquitto.db.",
                ),
                QuietLine::new("*_batmon", "*INFO [sampling] connected bms *"),
                QuietLine::new("sshd*", "Connection closed by * port *"),
            ],
        )
        .with_ha_app(true);
        for tail in TAILS {
            for (ident, m) in [
                (
                    "app_core_mosquitto",
                    "1767225600: Saving in-memory database to /data//mosquitto.db.",
                ),
                (
                    "app_aaaa1111_batmon",
                    "2026-01-02 03:04:05 INFO [sampling] connected bms 1",
                ),
                ("sshd-session", "Connection closed by 192.0.2.10 port 5"),
            ] {
                let e = ha(ident, Severity::Error, &format!("{m}{tail}"));
                assert!(q.drops(&e), "{ident} {m:?} + {tail:?}");
            }
        }
        let kept = ha(
            "app_core_mosquitto",
            Severity::Error,
            "1767225600: Saving failed ",
        );
        assert!(!q.drops(&kept));
    }

    #[test]
    fn trailing_whitespace_does_not_defeat_the_lifecycle_rule() {
        let q = quiet();
        for tail in TAILS {
            for m in [
                "Started session-12.scope - Session 12 of User someone.",
                "session-12.scope: Deactivated successfully.",
            ] {
                let e = sys("session-12.scope", Severity::Info, &format!("{m}{tail}"));
                assert!(q.drops(&e), "{m:?} + {tail:?}");
            }
            let kept = sys(
                "session-12.scope",
                Severity::Info,
                &format!("session-12.scope: Failed with result 'exit-code'.{tail}"),
            );
            assert!(!q.drops(&kept), "{tail:?}");
        }
    }

    #[test]
    fn the_startup_summary_counts_sources_and_never_names_them() {
        assert_eq!(quiet().summary(), "quiet: ha_app=no ssh_sources=0");
        let q = quiet().with_ha_app(true).with_ssh_sources(vec![
            "192.0.2.10".into(),
            String::new(),
            "192.0.2.11".into(),
        ]);
        let s = q.summary();
        assert_eq!(s, "quiet: ha_app=yes ssh_sources=2");
        assert!(!s.contains("192.0.2"));
    }
}
