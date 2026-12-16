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
}

impl Quiet {
    /// A filter from the two lists (defaults plus extras, already joined).
    pub fn new(units: Vec<String>, lines: Vec<QuietLine>) -> Quiet {
        Quiet { units, lines }
    }

    /// Is `e` (as the journal collector made it) a routine line to drop?
    pub fn drops(&self, e: &Event) -> bool {
        if e.severity >= Severity::Warning {
            return false;
        }
        let lower = e.message.to_ascii_lowercase();
        if NEVER_DROP.iter().any(|w| lower.contains(w)) {
            return false;
        }
        if e.source == Source::Systemd
            && let Some(unit) = e.unit.as_deref()
            && self.units.iter().any(|g| matches(g, unit))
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
    fn empty_lists_drop_nothing() {
        let q = Quiet::default();
        assert!(!q.drops(&sys(
            "systemd-timedated.service",
            Severity::Info,
            "Started systemd-timedated.service."
        )));
    }
}
