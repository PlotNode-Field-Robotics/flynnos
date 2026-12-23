//! What is active here (FT-1374), told to Kora every few minutes with the
//! heartbeat: active services, sockets and timers, mount targets, and
//! containers with their name, state and health. Nothing else of a container
//! is ever kept: no labels, environment, command or image.
//!
//! The collectors fill a [`StateInventory`]; the [`StateReporter`] turns it
//! into a report. A section that was not read lately is **unknown**, never
//! empty; one this device does not have is left out
//! ([`kora_core::expect`]). Lists are bounded, and a name the scrubber would
//! change is left out (Kora knows, and does not call such a name missing).

use std::collections::BTreeSet;
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use kora_core::Scrubber;
use kora_core::expect::{
    ContainerState, MAX_ACTIVE_UNITS, MAX_CONTAINERS, MAX_MOUNTS, MAX_ONESHOTS, REPORT_EVERY_MS,
    Section, StateReport, container_sent, mount_sent, unit_sent,
};

use crate::collectors::systemd::UnitInventory;
use crate::unit_report::UnitReporter;

/// A container list older than this is unknown (it is read every minute).
pub const CONTAINERS_MAX_AGE_MS: i64 = 3 * 60 * 1000;
/// Longest mount table read.
const MAX_MOUNT_TABLE: u64 = 1024 * 1024;
/// A report may go this much early: heartbeats are not exactly on time.
const EARLY_MS: i64 = 5_000;

/// The active units of one poll, and the one-shot services.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnitsSeen {
    pub active: BTreeSet<String>,
    pub oneshot: BTreeSet<String>,
}

/// A value and when it was read, unix ms; `None`: the read failed.
type Look<T> = Arc<Mutex<Option<(i64, Option<T>)>>>;

fn put<T>(slot: &Look<T>, value: Option<T>, now_ms: i64) {
    if let Ok(mut g) = slot.lock() {
        *g = Some((now_ms, value));
    }
}

fn fresh<T: Clone>(slot: &Look<T>, now_ms: i64, max_age_ms: i64) -> Option<T> {
    let g = slot.lock().ok()?;
    let (at, value) = g.as_ref()?;
    // a stamp from the future (a clock that stepped back) is not trusted
    (*at <= now_ms.saturating_add(60_000) && now_ms.saturating_sub(*at) <= max_age_ms)
        .then(|| value.clone())?
}

/// What the collectors last read.
#[derive(Debug, Clone)]
pub struct StateInventory {
    units: Look<UnitsSeen>,
    containers: Look<Vec<ContainerState>>,
    /// The installed unit files (the systemd collector keeps them).
    pub installed: UnitInventory,
    installed_over: Arc<AtomicBool>,
    units_max_age_ms: i64,
}

impl StateInventory {
    /// An empty one, whose unit reads are good for `units_max_age_ms`.
    pub fn new(units_max_age_ms: i64) -> StateInventory {
        StateInventory {
            units: Arc::default(),
            containers: Arc::default(),
            installed: UnitInventory::new(units_max_age_ms),
            installed_over: Arc::default(),
            units_max_age_ms,
        }
    }

    /// A poll's units; `None`: it could not be read.
    pub fn set_units(&self, seen: Option<UnitsSeen>, now_ms: i64) {
        put(&self.units, seen, now_ms);
    }

    /// The containers; `None`: they could not be read.
    pub fn set_containers(&self, list: Option<Vec<ContainerState>>, now_ms: i64) {
        put(&self.containers, list, now_ms);
    }

    /// There are too many unit files to send (or no longer are).
    pub fn set_installed_over(&self, over: bool) {
        self.installed_over.store(over, Ordering::Relaxed);
    }

    /// The units, if read lately.
    pub fn units(&self, now_ms: i64) -> Option<UnitsSeen> {
        fresh(&self.units, now_ms, self.units_max_age_ms)
    }

    /// The containers, if read lately.
    pub fn containers(&self, now_ms: i64) -> Option<Vec<ContainerState>> {
        fresh(&self.containers, now_ms, CONTAINERS_MAX_AGE_MS)
    }
}

/// The mount targets in a `/proc/<pid>/mounts` table. An automount point
/// counts, mounted or idle: it is there as long as its automount unit is.
pub fn parse_mounts(table: &str) -> BTreeSet<String> {
    table
        .lines()
        .filter_map(|l| {
            let mut f = l.split(' ');
            let (_, target, _) = (f.next()?, f.next()?, f.next()?);
            Some(unescape(target))
        })
        .collect()
}

/// The table writes a space, tab, newline and backslash as `\ooo`.
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let oct = (b[i] == b'\\')
            .then(|| s.get(i + 1..i + 4))
            .flatten()
            .and_then(|o| u8::from_str_radix(o, 8).ok());
        match oct {
            Some(c) => {
                out.push(c);
                i += 4;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Makes the report for a heartbeat.
pub struct StateReporter {
    inventory: StateInventory,
    installed: UnitReporter,
    scrubber: Scrubber,
    systemd: bool,
    docker: bool,
    mounts_file: PathBuf,
    sent_ms: Option<i64>,
}

impl StateReporter {
    /// `systemd` and `docker`: whether those collectors are on.
    /// `mounts_file` is the mount table of the host (`/proc/1/mounts`).
    pub fn new(
        inventory: StateInventory,
        systemd: bool,
        docker: bool,
        mounts_file: PathBuf,
    ) -> StateReporter {
        StateReporter {
            installed: UnitReporter::new(inventory.installed.clone()),
            inventory,
            scrubber: Scrubber::default(),
            systemd,
            docker,
            mounts_file,
            sent_ms: None,
        }
    }

    fn mounts(&mut self) -> Section<String> {
        let mut text = String::new();
        let read = std::fs::File::open(&self.mounts_file)
            .and_then(|f| f.take(MAX_MOUNT_TABLE + 1).read_to_string(&mut text));
        if text.len() as u64 > MAX_MOUNT_TABLE {
            return Section::over();
        }
        if read.is_err() || text.is_empty() {
            return Section::default();
        }
        let list: Vec<String> = parse_mounts(&text)
            .into_iter()
            .filter(|m| mount_sent(&mut self.scrubber, m))
            .collect();
        if list.len() > MAX_MOUNTS {
            Section::over()
        } else {
            Section::of(list)
        }
    }

    fn names(&mut self, set: &BTreeSet<String>, max: usize) -> Option<Vec<String>> {
        let list: Vec<String> = set
            .iter()
            .filter(|u| unit_sent(&mut self.scrubber, u))
            .cloned()
            .collect();
        (list.len() <= max).then_some(list)
    }

    /// The report for a heartbeat sent at `now_ms`, or `None` when one went
    /// lately.
    pub fn report(&mut self, now_ms: i64) -> Option<StateReport> {
        if self
            .sent_ms
            .is_some_and(|t| (0..REPORT_EVERY_MS - EARLY_MS).contains(&(now_ms - t)))
        {
            return None;
        }
        self.sent_ms = Some(now_ms);
        let mut report = StateReport {
            mounts: Some(self.mounts()),
            ..StateReport::default()
        };
        if self.systemd {
            let section = match self.inventory.units(now_ms) {
                None => Section::default(),
                // without the whole one-shot list, a one-shot would be judged
                Some(u) => match (
                    self.names(&u.active, MAX_ACTIVE_UNITS),
                    self.names(&u.oneshot, MAX_ONESHOTS),
                ) {
                    (Some(active), Some(oneshot)) => {
                        report.oneshot = oneshot;
                        Section::of(active)
                    }
                    _ => Section::over(),
                },
            };
            report.units = Some(section);
            report.installed = self.installed.report(now_ms);
            report.installed_over = self.inventory.installed_over.load(Ordering::Relaxed);
        }
        if self.docker {
            let section = match self.inventory.containers(now_ms) {
                None => Section::default(),
                Some(list) => {
                    let list: Vec<ContainerState> = list
                        .into_iter()
                        .filter(|c| container_sent(&mut self.scrubber, &c.name))
                        .collect();
                    if list.len() > MAX_CONTAINERS {
                        Section::over()
                    } else {
                        Section::of(list)
                    }
                }
            };
            report.containers = Some(section);
        }
        Some(report)
    }
}
