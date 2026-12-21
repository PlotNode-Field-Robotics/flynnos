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
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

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
    // a number of seconds is under 20 characters: read 64 bytes at most
    let mut text = String::new();
    std::fs::File::open(marker)
        .ok()?
        .take(64)
        .read_to_string(&mut text)
        .ok()?;
    let secs: i64 = text.trim().parse().ok()?;
    (0..=i64::MAX / 1000).contains(&secs).then(|| secs * 1000)
}

/// Most `*.timer` files read in one scan.
const MAX_TIMERS: usize = 2000;

/// The service each `*.timer` in these folders starts: `Unit=` when the
/// timer names one, else the timer's own name with `.service` (`foo@.timer`
/// gives the template `foo@.service`). Only `.timer` files count toward
/// the limit.
pub fn timer_jobs(dirs: &[PathBuf]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut timers = 0usize;
    'dirs: for dir in dirs {
        let Ok(rd) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(stem) = name.strip_suffix(".timer") else {
                continue;
            };
            timers += 1;
            if timers > MAX_TIMERS {
                break 'dirs;
            }
            let mut text = String::new();
            if let Ok(f) = std::fs::File::open(entry.path()) {
                let _ = f.take(64 * 1024).read_to_string(&mut text);
            }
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

/// Is `unit` started by a timer in `jobs`? An instance of a template
/// (`foo@bar.service`) is, when the template (`foo@.service`) is.
pub fn is_timer_job(jobs: &BTreeSet<String>, unit: &str) -> bool {
    jobs.contains(unit)
        || unit
            .split_once('@')
            .is_some_and(|(prefix, _)| jobs.contains(&format!("{prefix}@.service")))
}

/// The timer list, read from the unit files at most once per `ttl`.
#[derive(Debug)]
pub struct TimerJobs {
    dirs: Vec<PathBuf>,
    ttl: Duration,
    cache: Mutex<Option<(Instant, BTreeSet<String>)>>,
}

impl TimerJobs {
    /// A cache over these folders.
    pub fn new(dirs: Vec<PathBuf>, ttl: Duration) -> TimerJobs {
        TimerJobs {
            dirs,
            ttl,
            cache: Mutex::new(None),
        }
    }

    /// Is `unit` a timer job? Reads the folders again only when the cached
    /// list is older than the time to live.
    pub fn is_job(&self, unit: &str) -> bool {
        if self.dirs.is_empty() {
            return false;
        }
        let Ok(mut g) = self.cache.lock() else {
            return false;
        };
        let stale = g.as_ref().is_none_or(|(at, _)| at.elapsed() >= self.ttl);
        if stale {
            *g = Some((Instant::now(), timer_jobs(&self.dirs)));
        }
        g.as_ref().is_some_and(|(_, j)| is_timer_job(j, unit))
    }
}
