//! What the publisher knows, as plain data, and how raw readings map to the
//! states Home Assistant shows. No I/O here.

/// A backup older than this is stale (a nightly job plus two hours of slack).
pub const STALE_AFTER_S: i64 = 26 * 3600;

/// The systemd units watched, in the order they are shown. Each is a
/// `<name>.service`.
pub const SERVICES: &[&str] = &[
    "flynnosd",
    "flynnos-preview",
    "vaultwarden",
    "caddy",
    "glances-api",
];

/// The two nightly jobs, as systemd services: (id used in entity names, unit).
pub const BACKUPS: &[(&str, &str)] = &[
    ("sea_backup", "sea-backup"),
    ("vaultwarden_backup", "vaultwarden-backup"),
];

/// What `systemctl show` said about one unit.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UnitShow {
    pub load: String,
    pub active: String,
    pub sub: String,
    /// systemd's `Result`: `success`, `exit-code`, `signal`, `timeout`, ...
    pub result: String,
    /// When the unit's main process last exited (epoch s), if it ever ran.
    pub last_exit: Option<i64>,
    /// systemd's `TriggeredBy`: the units (a `.socket`) that start it on
    /// demand; empty for a unit that is meant to run all the time.
    pub triggered_by: String,
}

/// A watched service as shown: the text and whether it is a problem.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceState {
    pub text: String,
    pub problem: bool,
}

impl ServiceState {
    /// `active (running)` is fine; so is a start in progress and a reload,
    /// and so is a socket-activated unit that is idle after a clean stop (or
    /// has not been needed since boot, like `flynnos-preview`). Everything
    /// else is a problem: failed, stopped, stopping, waiting to restart after
    /// a crash, or not installed.
    pub fn from_show(s: &UnitShow) -> ServiceState {
        if s.load == "not-found" {
            return ServiceState {
                text: "not installed".into(),
                problem: true,
            };
        }
        let ok = match (s.active.as_str(), s.sub.as_str()) {
            ("active", _) | ("reloading", _) => true,
            ("activating", sub) => sub.starts_with("start"),
            ("inactive", _) if !s.triggered_by.is_empty() && s.result == "success" => {
                return ServiceState {
                    text: "idle (starts on demand)".into(),
                    problem: false,
                };
            }
            _ => false,
        };
        ServiceState {
            text: format!("{} ({})", s.active, s.sub),
            problem: !ok,
        }
    }
}

/// The Sea (ticket) numbers. Counts only: no ticket text ever leaves the box.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SeaCounts {
    /// Tickets not closed.
    pub open: u32,
    /// Open tickets in the "needs Flynn" lane (waiting on the owner, or a
    /// question asked and not answered).
    pub waiting_on_flynn: u32,
    /// Open tickets whose status is in the active group (being worked on).
    pub active: u32,
    /// Questions with no answer yet that are not closed.
    pub unanswered_questions: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackupResult {
    Ok,
    Failed,
    Running,
    /// The unit exists and has never run.
    NeverRan,
    /// systemd could not be asked.
    Unknown,
    /// The unit is not installed (yet). Neutral: not a problem.
    NotInstalled,
}

impl BackupResult {
    pub fn text(self) -> &'static str {
        match self {
            BackupResult::Ok => "ok",
            BackupResult::Failed => "failed",
            BackupResult::Running => "running",
            BackupResult::NeverRan => "never ran",
            BackupResult::Unknown => "unknown",
            BackupResult::NotInstalled => "not installed",
        }
    }
}

/// One backup job as shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackupReport {
    pub result: BackupResult,
    /// The last time it succeeded (epoch s), when that is known.
    pub last_success: Option<i64>,
}

impl BackupReport {
    /// From the unit's `systemctl show` and, where there is a file to look at
    /// (the Sea backup folder), the newest backup file's time. A failed run
    /// installs nothing, so a file's time is a true "last success".
    pub fn from_show(show: Option<&UnitShow>, file_epoch: Option<i64>) -> BackupReport {
        let Some(s) = show else {
            return BackupReport {
                result: BackupResult::Unknown,
                last_success: file_epoch,
            };
        };
        if s.load == "not-found" {
            return BackupReport {
                result: BackupResult::NotInstalled,
                last_success: file_epoch,
            };
        }
        let from_unit = (s.result == "success").then_some(s.last_exit).flatten();
        let result = if matches!(s.active.as_str(), "active" | "activating" | "reloading") {
            BackupResult::Running
        } else if s.last_exit.is_none() && s.result == "success" {
            BackupResult::NeverRan
        } else if s.result == "success" {
            BackupResult::Ok
        } else {
            BackupResult::Failed
        };
        BackupReport {
            result,
            last_success: from_unit.max(file_epoch),
        }
    }

    /// The "backup stale" problem: older than 26 h. `None` when it cannot be
    /// judged (systemd could not be asked and there is no file).
    pub fn stale(&self, now: i64) -> Option<bool> {
        match (self.last_success, self.result) {
            (Some(t), _) => Some(now.saturating_sub(t) > STALE_AFTER_S),
            (None, BackupResult::Unknown | BackupResult::NotInstalled) => None,
            // it exists but has never succeeded
            (None, _) => Some(true),
        }
    }
}

/// How a piece of the Up list (F-046) is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpStatus {
    Up,
    Degraded,
    Down,
}

impl UpStatus {
    pub fn text(self) -> &'static str {
        match self {
            UpStatus::Up => "up",
            UpStatus::Degraded => "degraded",
            UpStatus::Down => "down",
        }
    }
}

/// One device or plugin on the Up list. `id` is already a short slug
/// (`[a-z0-9_]`, see [`slug`]); `name` is what a person reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpEntry {
    pub id: String,
    pub name: String,
    pub status: UpStatus,
    pub last_seen: Option<i64>,
}

/// An entity id fragment from any text: lower case letters and digits, other
/// runs become one `_`.
pub fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('_') && !out.is_empty() {
            out.push('_');
        }
    }
    out.trim_end_matches('_').to_string()
}

/// The 30 s group: service states.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServicesSnapshot {
    /// (unit name without `.service`, state; `None` when systemd could not be asked)
    pub units: Vec<(&'static str, Option<ServiceState>)>,
}

/// The 60 s group: everything else.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusSnapshot {
    pub version: &'static str,
    /// Short build id of the installed FlynnOS update, when known.
    pub build: Option<String>,
    pub uptime_s: u64,
    pub sea: Option<SeaCounts>,
    pub sea_backup: BackupReport,
    pub vaultwarden_backup: BackupReport,
    pub apt_upgrades: Option<u32>,
    pub reboot_required: Option<bool>,
    pub last_update: Option<i64>,
    pub up: Vec<UpEntry>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn show(active: &str, sub: &str) -> UnitShow {
        UnitShow {
            load: "loaded".into(),
            active: active.into(),
            sub: sub.into(),
            result: "success".into(),
            last_exit: None,
            triggered_by: String::new(),
        }
    }

    #[test]
    fn service_states_map() {
        let st = |a, s| ServiceState::from_show(&show(a, s));
        assert!(!st("active", "running").problem);
        assert_eq!(st("active", "running").text, "active (running)");
        assert!(!st("active", "exited").problem);
        assert!(!st("reloading", "reload").problem);
        assert!(!st("activating", "start").problem, "a start in progress");
        assert!(st("activating", "auto-restart").problem, "crash loop");
        assert!(st("failed", "failed").problem);
        assert!(st("inactive", "dead").problem);
        assert!(st("deactivating", "stop-sigterm").problem);
        let missing = ServiceState::from_show(&UnitShow {
            load: "not-found".into(),
            active: "inactive".into(),
            sub: "dead".into(),
            ..UnitShow::default()
        });
        assert!(missing.problem);
        assert_eq!(missing.text, "not installed");
        // a socket-activated unit not needed since boot is fine; one whose
        // last run failed is not
        let mut idle = show("inactive", "dead");
        idle.triggered_by = "flynnos-preview.socket".into();
        let st = ServiceState::from_show(&idle);
        assert!(!st.problem);
        assert_eq!(st.text, "idle (starts on demand)");
        idle.result = "exit-code".into();
        assert!(ServiceState::from_show(&idle).problem);
        idle.result = "success".into();
        idle.active = "failed".into();
        assert!(ServiceState::from_show(&idle).problem);
    }

    fn done(result: &str, exit: Option<i64>) -> UnitShow {
        UnitShow {
            load: "loaded".into(),
            active: "inactive".into(),
            sub: "dead".into(),
            result: result.into(),
            last_exit: exit,
            triggered_by: String::new(),
        }
    }

    #[test]
    fn backup_results_map() {
        let r = |s: Option<UnitShow>, f| BackupReport::from_show(s.as_ref(), f);
        let ok = r(Some(done("success", Some(1000))), None);
        assert_eq!((ok.result, ok.last_success), (BackupResult::Ok, Some(1000)));
        let failed = r(Some(done("exit-code", Some(2000))), None);
        assert_eq!(failed.result, BackupResult::Failed);
        assert_eq!(failed.last_success, None, "a failed run is not a success");
        // a failed run, but last night's file is there: that is the last success
        assert_eq!(
            r(Some(done("exit-code", Some(2000))), Some(900)).last_success,
            Some(900)
        );
        // the newer of unit time and file time
        assert_eq!(
            r(Some(done("success", Some(1000))), Some(1500)).last_success,
            Some(1500)
        );
        assert_eq!(
            r(Some(done("success", None)), None).result,
            BackupResult::NeverRan
        );
        let mut running = done("success", Some(1000));
        running.active = "activating".into();
        running.sub = "start".into();
        let running = r(Some(running), None);
        assert_eq!(running.result, BackupResult::Running);
        assert_eq!(running.last_success, Some(1000), "the run before this one");
        let missing = UnitShow {
            load: "not-found".into(),
            active: "inactive".into(),
            sub: "dead".into(),
            ..UnitShow::default()
        };
        let none_yet = r(Some(missing), None);
        assert_eq!(none_yet.result, BackupResult::NotInstalled);
        assert_eq!(none_yet.result.text(), "not installed");
        assert_eq!(
            none_yet.stale(1000),
            None,
            "not installed is neutral, not stale"
        );
        let gone = r(None, Some(42));
        assert_eq!(
            (gone.result, gone.last_success),
            (BackupResult::Unknown, Some(42))
        );
    }

    #[test]
    fn stale_after_26_hours() {
        let at = |t| BackupReport {
            result: BackupResult::Ok,
            last_success: Some(t),
        };
        let now = 1_000_000;
        assert_eq!(
            at(now - 26 * 3600).stale(now),
            Some(false),
            "exactly 26 h is not stale"
        );
        assert_eq!(at(now - 26 * 3600 - 1).stale(now), Some(true));
        assert_eq!(at(now - 60).stale(now), Some(false));
        let never = BackupReport {
            result: BackupResult::NeverRan,
            last_success: None,
        };
        assert_eq!(never.stale(now), Some(true));
        let unknown = BackupReport {
            result: BackupResult::Unknown,
            last_success: None,
        };
        assert_eq!(unknown.stale(now), None);
    }

    #[test]
    fn slugs() {
        assert_eq!(slug("EG4 inverter #1"), "eg4_inverter_1");
        assert_eq!(slug("--Home Assistant--"), "home_assistant");
        assert_eq!(slug("ok"), "ok");
    }
}
