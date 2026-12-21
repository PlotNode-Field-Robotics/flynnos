//! What the planner needs to know about this device that only the device
//! can tell it (FT-1356):
//!
//! - **A Tentacle update is going on.** The installer (`dist/install.sh`)
//!   writes the unix time, in seconds, to a marker file just before it
//!   restarts the service. kora-core's planner then stays quiet about the
//!   noise an update makes, for [`kora_core::planner::UPDATE_QUIET_MS`]
//!   only. A missing, unreadable or odd marker means no update: the
//!   default is to report.
//! - **Which service units a timer starts**, read from the unit files, so
//!   a timer job that failed on its own error is not restarted over and
//!   over.
//!
//! Both are plain reads; nothing here changes the device.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Where the installer leaves the marker (a tmpfs, so a reboot clears it).
pub const DEFAULT_MARKER: &str = "/run/tentacle-update";

/// The folders systemd reads unit files from.
pub fn default_unit_dirs() -> Vec<PathBuf> {
    [
        "/etc/systemd/system",
        "/run/systemd/system",
        "/usr/lib/systemd/system",
        "/lib/systemd/system",
    ]
    .iter()
    .map(PathBuf::from)
    .collect()
}

/// When the installer started, unix ms, from the marker file. `None` when
/// there is no marker or it is not a plain number of seconds.
pub fn update_started_ms(marker: &Path) -> Option<i64> {
    let text = std::fs::read_to_string(marker).ok()?;
    let secs: i64 = text.trim().parse().ok()?;
    (0..=i64::MAX / 1000).contains(&secs).then(|| secs * 1000)
}

/// The service each `*.timer` in these folders starts: `Unit=` when the
/// timer names one, else the timer's own name with `.service`.
pub fn timer_jobs(dirs: &[PathBuf]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for dir in dirs {
        let Ok(rd) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in rd.flatten().take(2000) {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(stem) = name.strip_suffix(".timer") else {
                continue;
            };
            let text = std::fs::read_to_string(entry.path()).unwrap_or_default();
            let named = text
                .lines()
                .filter_map(|l| l.trim().strip_prefix("Unit="))
                .map(|v| v.trim().to_string())
                .next_back()
                .filter(|v| !v.is_empty());
            out.insert(named.unwrap_or_else(|| format!("{stem}.service")));
        }
    }
    out
}
