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
//! `extra_quiet_units` and `extra_quiet_lines` add to the defaults, so a
//! device's config names only its own chatty units.
//!
//! `quiet_user_managers` (on by default): the lifecycle lines of a
//! per-user systemd manager (identifier `systemd`, not PID 1), which
//! starts and stops two dozen user units for every SSH login.

use kora_core::glob::matches;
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
}

/// Routine Home Assistant Supervisor lines (identifier `hassio_supervisor`),
/// dropped at info and below even when a check or endpoint name inside them
/// holds a never-drop word ("Run check for dns_server_failed/dns_server",
/// "/core/info access from ..._tentacle"). Only these fixed shapes: the
/// periodic system checks, autofix and evaluation passes, host information
/// reloads, update-data fetches, backup file counts and the Tentacle's own
/// info polls. A restart, stop, download or any other Supervisor line is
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
    "*INFO (*) [supervisor.api.middleware.security] /*/info access from *_flynnos_tentacle*",
];

/// How an SSH daemon words a connection it ended before login, ahead of
/// the peer address (FT-1134).
const SSH_ENDED: &[&str] = &["Connection closed by ", "Connection reset by "];

impl Quiet {
    /// A filter from the two lists (defaults plus extras, already joined).
    pub fn new(units: Vec<String>, lines: Vec<QuietLine>) -> Quiet {
        Quiet {
            units,
            lines,
            user_managers: false,
            ssh_sources: Vec::new(),
            warn_only_apps: Vec::new(),
        }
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

    fn is_ha_supervisor_routine(e: &Event) -> bool {
        e.fields.get("identifier").map(String::as_str) == Some("hassio_supervisor")
            && HA_SUPERVISOR_ROUTINE.iter().any(|g| matches(g, &e.message))
    }

    /// Also drop the SSH "connection closed or reset before login" lines
    /// from these peer addresses (globs), even though `[preauth]` normally
    /// keeps them: a health check that connects and leaves (FT-1134). The
    /// addresses come from the device's config, never from code. A line
    /// that names a user ("authenticating user", "invalid user") is kept.
    pub fn with_ssh_sources(mut self, sources: Vec<String>) -> Quiet {
        self.ssh_sources = sources.into_iter().filter(|s| !s.is_empty()).collect();
        self
    }

    fn is_quiet_ssh_source(&self, e: &Event) -> bool {
        if self.ssh_sources.is_empty() {
            return false;
        }
        let Some(ident) = e.fields.get("identifier") else {
            return false;
        };
        if !matches("sshd*", ident) {
            return false;
        }
        self.ssh_sources.iter().any(|src| {
            SSH_ENDED
                .iter()
                .any(|p| matches(&format!("{p}{src} port *"), &e.message))
        })
    }

    /// Also drop the lifecycle lines of per-user systemd managers.
    pub fn with_user_managers(mut self, on: bool) -> Quiet {
        self.user_managers = on;
        self
    }

    /// Is `e` (as the journal collector made it) a routine line to drop?
    pub fn drops(&self, e: &Event) -> bool {
        if e.severity >= Severity::Warning {
            return false;
        }
        if self.is_quiet_ssh_source(e)
            || self.is_warn_only_app(e)
            || Self::is_ha_supervisor_routine(e)
        {
            return true;
        }
        let lower = e.message.to_ascii_lowercase();
        if NEVER_DROP.iter().any(|w| lower.contains(w)) {
            return false;
        }
        let user_manager = self.user_managers
            && e.fields.get("identifier").map(String::as_str) == Some("systemd")
            && e.fields.get("pid").is_some_and(|p| p != "1");
        if e.source == Source::Systemd
            && let Some(unit) = e.unit.as_deref()
            && (user_manager || self.units.iter().any(|g| matches(g, unit)))
        {
            let msg = e
                .message
                .strip_prefix(unit)
                .and_then(|m| m.strip_prefix(": "))
                .unwrap_or(&e.message);
            if LIFECYCLE.iter().any(|p| msg.starts_with(p)) {
                return true;
            }
        }
        if let Some(ident) = e.fields.get("identifier") {
            return self
                .lines
                .iter()
                .any(|l| matches(&l.identifier, ident) && matches(&l.message, &e.message));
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
}
