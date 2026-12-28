//! systemd failed units and restart loops, by polling `systemctl` (the
//! D-Bus fallback the design allows: it needs no D-Bus client and no async
//! runtime, and the journal collector already gives the live systemd
//! messages).
//!
//! Each poll lists the service units (`systemctl list-units --all
//! --output=json`) and reads `Id`, `ActiveState`, `Result`, `NRestarts` and
//! `Type` for them (`systemctl show`). A unit that turns `failed` gives an error
//! event in systemd's own words (`Failed with result '<result>'`); a unit
//! whose restart counter climbs by the threshold inside the window gives a
//! restart loop warning.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kora_core::planner::{FIELD_FAILED_SINCE_MS, Units};
use kora_core::reality::MAX_UNITS;

use kora_core::{Event, Severity, Source};
use serde::Deserialize;

use super::Poll;
use super::told::{Fact, Ledger, Receipt};
use crate::state_report::{StateInventory, UnitsSeen};
use crate::util::{due, run_cmd};

/// A list of units and when it was made, unix ms.
type Listed = (BTreeSet<String>, i64);

/// One timer as `systemctl show` gives it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TimerState {
    /// The timer unit.
    pub unit: String,
    /// The unit it starts.
    pub starts: String,
    /// When it last started it, unix ms, when systemd says.
    pub last_run_ms: Option<i64>,
    /// Enabled: it is meant to keep firing, whether or not it is running
    /// now. A disabled, masked, missing or one-off (transient) timer is not.
    pub watched: bool,
    /// Active: a stopped or failed timer is not.
    pub running: bool,
}

impl TimerState {
    /// The unit a silence report names: the timer, except a backup whose
    /// timer does not say so (then the job it starts, so the backup
    /// playbook sees it).
    pub fn report_as(&self) -> String {
        if !self.unit.contains("backup") && self.starts.contains("backup") {
            self.starts.clone()
        } else {
            self.unit.clone()
        }
    }
}

/// Days from 1970-01-01 to a date (Howard Hinnant's `days_from_civil`).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `Tue 2026-12-22 03:00:00 UTC` (systemctl run with `TZ=UTC`) to unix ms.
/// Anything else (`n/a`, empty, another zone) is `None`.
pub fn parse_utc_stamp(s: &str) -> Option<i64> {
    let mut it = s.split_whitespace();
    let (_, date, time, zone) = (it.next()?, it.next()?, it.next()?, it.next()?);
    if zone != "UTC" {
        return None;
    }
    let mut d = date.split('-').map(|x| x.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let mut t = time.split(':').map(|x| x.parse::<i64>().ok());
    let (h, min, sec) = (t.next()??, t.next()??, t.next()??);
    if !(1970..3000).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&day) {
        return None;
    }
    Some((days_from_civil(y, m, day) * 86_400 + h * 3600 + min * 60 + sec) * 1000)
}

/// Parse `systemctl show -p Id,ActiveState,UnitFileState,Unit,LastTriggerUSec`
/// for timers: blocks of `Key=value` lines separated by blank lines.
pub fn parse_timers(text: &str) -> Vec<TimerState> {
    let mut out = Vec::new();
    for block in text.split("\n\n") {
        let get = |key: &str| {
            block
                .lines()
                .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
                .unwrap_or("")
        };
        let unit = get("Id");
        if !unit.ends_with(".timer") || !unit_name_ok(unit) {
            continue;
        }
        let enabled = matches!(
            get("UnitFileState"),
            "enabled"
                | "enabled-runtime"
                | "static"
                | "generated"
                | "indirect"
                | "linked"
                | "alias"
        );
        let active = get("ActiveState");
        out.push(TimerState {
            unit: unit.to_string(),
            starts: get("Unit").to_string(),
            last_run_ms: parse_utc_stamp(get("LastTriggerUSec")),
            // a stopped or failed timer is still watched: that is a job
            // that stopped
            watched: enabled,
            running: active == "active",
        });
    }
    out
}

/// How often the timers are looked at.
const TIMER_LOOK_MS: i64 = 5 * 60 * 1000;
/// `systemctl show` for the timers takes about 0.1 s; one that takes this
/// long has failed, and must not hold the collector.
const TIMER_TIMEOUT: Duration = Duration::from_secs(10);
/// After this many failures in a row it is reported, and tried less often.
const TIMER_FAILS_SAID: u32 = 3;
/// How often it is then tried.
const TIMER_RETRY_MS: i64 = 60 * 60 * 1000;

/// A look at the timers and when it was made, unix ms.
type TimerLook = (i64, Vec<TimerState>);

/// The units loaded on this device, as the last poll saw them (FT-1354).
/// The systemd collector fills it; the pipeline reads it for every plan, so
/// no `systemctl` call is made per event. It goes stale: a list older than
/// `max_age_ms` (or never filled) reads as [`Units::Unknown`], and the
/// planner then makes no unit step.
#[derive(Debug, Clone)]
pub struct UnitInventory {
    inner: Arc<Mutex<Option<Listed>>>,
    max_age_ms: i64,
    /// The last look at the timers, for the job-silence check (FT-1562).
    timers: Arc<Mutex<Option<TimerLook>>>,
    /// Whether reading the timers keeps failing; `None` until known.
    unread: Arc<Mutex<Option<bool>>>,
    /// The loaded services of `Type=oneshot`, as the last poll saw them.
    oneshots: Arc<Mutex<BTreeSet<String>>>,
}

impl UnitInventory {
    /// An empty inventory whose list is good for `max_age_ms`.
    pub fn new(max_age_ms: i64) -> UnitInventory {
        UnitInventory {
            inner: Arc::new(Mutex::new(None)),
            max_age_ms,
            timers: Arc::default(),
            unread: Arc::default(),
            oneshots: Arc::default(),
        }
    }

    /// Replace the oneshot services.
    pub fn set_oneshots(&self, units: BTreeSet<String>) {
        if let Ok(mut g) = self.oneshots.lock() {
            *g = units;
        }
    }

    /// Is this a service the last poll saw as `Type=oneshot`?
    pub fn is_oneshot(&self, unit: &str) -> bool {
        self.oneshots.lock().is_ok_and(|g| g.contains(unit))
    }

    /// Replace the timers (a look made at `at_ms`).
    pub fn set_timers(&self, timers: Vec<TimerState>, at_ms: i64) {
        if let Ok(mut g) = self.timers.lock() {
            *g = Some((at_ms, timers));
        }
        self.set_unread(false);
    }

    /// Record whether reading the timers keeps failing.
    pub fn set_unread(&self, unread: bool) {
        if let Ok(mut g) = self.unread.lock() {
            *g = Some(unread);
        }
    }

    /// Whether reading the timers keeps failing, when known.
    pub fn timers_unread(&self) -> Option<bool> {
        self.unread.lock().ok().and_then(|g| *g)
    }

    /// The last look at the timers, if one was made after `after_ms`.
    pub fn timers_since(&self, after_ms: i64) -> Option<(i64, Vec<TimerState>)> {
        let g = self.timers.lock().ok()?;
        g.as_ref().filter(|(at, _)| *at != after_ms).cloned()
    }

    /// Replace the list (a poll that listed these units at `at_ms`).
    pub fn set(&self, units: BTreeSet<String>, at_ms: i64) {
        if let Ok(mut g) = self.inner.lock() {
            *g = Some((units, at_ms));
        }
    }

    /// Forget the list (a poll that failed): the next read is unknown.
    pub fn clear(&self) {
        if let Ok(mut g) = self.inner.lock() {
            *g = None;
        }
    }

    /// What is known at `now_ms`: the list when it is fresh, else unknown.
    /// A list stamped in the future (a clock that stepped back) is not
    /// trusted either.
    pub fn units_at(&self, now_ms: i64) -> Units {
        match self.inner.lock() {
            Ok(g) => match g.as_ref() {
                Some((u, at))
                    if *at <= now_ms.saturating_add(60_000)
                        && now_ms.saturating_sub(*at) <= self.max_age_ms =>
                {
                    Units::Known(u.clone())
                }
                _ => Units::Unknown,
            },
            Err(_) => Units::Unknown,
        }
    }
}

/// One unit as `systemctl show` gives it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnitState {
    /// The unit name.
    pub id: String,
    /// `active`, `failed`...
    pub active: String,
    /// `success`, `exit-code`, `signal`...
    pub result: String,
    /// How many times systemd restarted it.
    pub restarts: u64,
    /// When it last changed state, as systemd words it: another value is
    /// another failure.
    pub since: String,
}

#[derive(Deserialize)]
struct ListedUnit {
    unit: String,
    #[serde(default)]
    active: String,
}

/// Parse `systemctl list-units --output=json`: the unit names.
pub fn parse_list(json: &[u8]) -> Result<Vec<String>, String> {
    let units: Vec<ListedUnit> =
        serde_json::from_slice(json).map_err(|_| "systemctl list-units: not JSON".to_string())?;
    Ok(units
        .into_iter()
        .map(|u| u.unit)
        .filter(|u| crate::collectors::systemd::unit_name_ok(u))
        .collect())
}

/// The services, sockets and timers that `list-units --output=json` shows
/// as active.
pub fn parse_active(json: &[u8]) -> BTreeSet<String> {
    let units: Vec<ListedUnit> = serde_json::from_slice(json).unwrap_or_default();
    units
        .into_iter()
        .filter(|u| matches!(u.active.as_str(), "active" | "reloading") && watched(&u.unit))
        .map(|u| u.unit)
        .collect()
}

fn watched(unit: &str) -> bool {
    [".service", ".socket", ".timer"]
        .iter()
        .any(|s| unit.ends_with(s))
}

/// Every name of each block of `systemctl show -p Id,Names,...` that `keep`
/// takes: a unit is also asked for by its other names (`sshd.service`).
pub fn names_where(text: &str, keep: impl Fn(&str) -> bool) -> BTreeSet<String> {
    text.split("\n\n")
        .filter(|b| b.lines().any(&keep))
        .flat_map(|b| {
            b.lines()
                .filter_map(|l| l.strip_prefix("Id=").or_else(|| l.strip_prefix("Names=")))
                .flat_map(str::split_whitespace)
        })
        .map(str::to_string)
        .collect()
}

/// Every name of the one-shot services in `systemctl show` output that are
/// meant to end. One with `RemainAfterExit=yes` (`wg-quick@`) stays active,
/// so it can be watched like any other.
pub fn plain_oneshots(text: &str) -> BTreeSet<String> {
    let kept: Vec<&str> = text
        .split("\n\n")
        .filter(|b| !b.lines().any(|l| l == "RemainAfterExit=yes"))
        .collect();
    names_where(&kept.join("\n\n"), |l| l == "Type=oneshot")
}

/// The unit files in `systemctl list-unit-files --no-legend`.
pub fn parse_unit_files(text: &str) -> BTreeSet<String> {
    text.lines()
        .filter_map(|l| l.split_whitespace().next())
        .filter(|u| watched(u) && unit_name_ok(u))
        .map(str::to_string)
        .collect()
}

/// Only plain unit names are passed back to systemctl.
pub fn unit_name_ok(u: &str) -> bool {
    !u.is_empty()
        && u.len() <= 256
        && !u.starts_with('-')
        && u.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'@' | b':' | b'\\')
        })
}

/// Parse `systemctl show -p Id,ActiveState,Result,NRestarts` (and the state
/// change stamps): blocks of `Key=value` lines separated by blank lines.
pub fn parse_show(text: &str) -> Vec<UnitState> {
    let mut out = Vec::new();
    let mut cur = UnitState::default();
    let mut any = false;
    for line in text.lines().chain(std::iter::once("")) {
        if line.trim().is_empty() {
            if any && !cur.id.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            cur = UnitState::default();
            any = false;
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            any = true;
            match k {
                "Id" => cur.id = v.to_string(),
                "ActiveState" => cur.active = v.to_string(),
                "Result" => cur.result = v.to_string(),
                "NRestarts" => cur.restarts = v.parse().unwrap_or(0),
                "StateChangeTimestamp" | "StateChangeTimestampMonotonic" => {
                    cur.since.push_str(v);
                    cur.since.push(';');
                }
                _ => {}
            }
        }
    }
    out
}

/// The units `systemctl show -p Id,...,Type` gives as `Type=oneshot`.
pub fn parse_oneshots(text: &str) -> BTreeSet<String> {
    text.split("\n\n")
        .filter(|b| b.lines().any(|l| l == "Type=oneshot"))
        .filter_map(|b| b.lines().find_map(|l| l.strip_prefix("Id=")))
        .map(str::to_string)
        .collect()
}

/// A unit still failed is said again after this long.
const FAILED_AGAIN_MS: i64 = 24 * 3600 * 1000;
/// What the poller remembers between polls.
#[derive(Debug, Default)]
pub struct Tracker {
    failed: BTreeSet<String>,
    restarts: BTreeMap<String, VecDeque<(i64, u64)>>,
    looping: BTreeSet<String>,
    first: bool,
    /// The failed units already told, and when.
    said: Ledger,
    /// The receipts for the events of the last update.
    receipts: Vec<(usize, Receipt)>,
}

impl Tracker {
    /// An empty tracker. Units already failed at the first poll are still
    /// reported once.
    pub fn new() -> Tracker {
        Tracker {
            first: true,
            ..Tracker::default()
        }
    }

    /// Keep what was told of failed units in `path` across restarts
    /// (FT-1393). A file that is gone or damaged means nothing was told.
    #[must_use]
    pub fn with_memory(mut self, path: PathBuf) -> Tracker {
        self.said = Ledger::open(path);
        self
    }

    /// The receipts for events of the updates since last asked, by their
    /// place in `out`.
    pub fn take_receipts(&mut self) -> Vec<(usize, Receipt)> {
        std::mem::take(&mut self.receipts)
    }

    /// Compare a poll with the last one.
    pub fn update(
        &mut self,
        device: &str,
        now_ms: i64,
        units: &[UnitState],
        threshold: u32,
        window_ms: i64,
        out: &mut Vec<Event>,
    ) {
        let mut seen = BTreeSet::new();
        for u in units {
            seen.insert(u.id.clone());
            let failed = u.active == "failed";
            let new_here = failed && self.failed.insert(u.id.clone());
            // told less than a day ago, and it is still that same failure
            let what = format!("{}\n{}", u.result, u.since);
            let told = self
                .said
                .known(&u.id)
                .is_some_and(|f| f.what == what && !due(now_ms, f.at_ms, FAILED_AGAIN_MS));
            // a unit that fails while watched is always news; one found
            // failed or still failed only when it was not told lately
            if failed && ((new_here && !self.first) || !told) {
                let result = if u.result.is_empty() {
                    "failed"
                } else {
                    &u.result
                };
                let mut e = Event::new(
                    device,
                    Source::Systemd,
                    now_ms,
                    Severity::Error,
                    format!("Failed with result '{result}'."),
                )
                .with_unit(u.id.clone())
                .with_field("unit_scope", "system")
                .with_field("seen_by", "systemctl")
                .with_field("result", result.to_string());
                // the very failure that is already in the spool, said once
                // more: the planner makes no new plan of it. Without
                // systemd's stamp two failures cannot be told apart.
                // when it began, to know a plan made of this failure
                if let Some(t) = u.since.split(';').find_map(parse_utc_stamp) {
                    e = e.with_field(FIELD_FAILED_SINCE_MS, t.to_string());
                }
                if !u.since.is_empty() && self.said.kept(&u.id).is_some_and(|f| f.what == what) {
                    e = e.with_field("again", "yes");
                }
                let fact = Fact {
                    what,
                    at_ms: now_ms,
                };
                self.receipts.push((out.len(), self.said.tell(&u.id, fact)));
                out.push(e);
            }
            if !failed {
                self.said.forget(&u.id);
            }
            if !failed && self.failed.remove(&u.id) {
                out.push(
                    Event::new(
                        device,
                        Source::Systemd,
                        now_ms,
                        Severity::Notice,
                        "unit left the failed state",
                    )
                    .with_unit(u.id.clone())
                    .with_field("unit_scope", "system")
                    .with_field("seen_by", "systemctl"),
                );
            }
            let hist = self.restarts.entry(u.id.clone()).or_default();
            // a clock set back starts the history again (FT-1722)
            if hist.back().is_some_and(|(t, _)| *t > now_ms) {
                hist.clear();
            }
            hist.push_back((now_ms, u.restarts));
            while hist.front().is_some_and(|(t, _)| now_ms - *t > window_ms) && hist.len() > 1 {
                hist.pop_front();
            }
            let base = hist.front().map_or(u.restarts, |(_, n)| *n);
            let climbed = u.restarts.saturating_sub(base);
            if !self.first && climbed >= u64::from(threshold) {
                if self.looping.insert(u.id.clone()) {
                    out.push(
                        Event::new(
                            device,
                            Source::Systemd,
                            now_ms,
                            Severity::Warning,
                            format!("restart loop: {climbed} restarts in {}s", window_ms / 1000),
                        )
                        .with_unit(u.id.clone())
                        .with_field("unit_scope", "system")
                        .with_field("restarts", climbed.to_string())
                        .with_field("seen_by", "systemctl"),
                    );
                }
            } else if climbed == 0 {
                self.looping.remove(&u.id);
            }
        }
        self.failed.retain(|u| seen.contains(u));
        self.restarts.retain(|u, _| seen.contains(u));
        self.looping.retain(|u| seen.contains(u));
        self.said.retain(|u| seen.contains(u));
        self.first = false;
    }
}

/// How long one `systemctl` call may take. The Tentacle runs under a
/// 10% CPU quota, a 64 MB memory cap and idle I/O priority, and it is
/// busiest in its first minute after a start (a rollout restarts it
/// twice, about 10 s apart): a call that answers in 12 ms by hand can wait
/// longer than 20 s then (FT-1109).
pub const CALL_TIMEOUT: Duration = Duration::from_secs(45);

/// Polls in a row that may time out before the collector is called
/// stalled. Each slow poll is counted, and reported when the next poll
/// answers, so no stall is hidden; only a one-off wait is not an alarm.
pub const STALL_AFTER: u32 = 3;

/// Wait this long after the Tentacle starts before the first poll, so the
/// start-up burst is over (journal catch-up, the other collectors' first
/// polls, the second restart of a rollout).
pub const STARTUP_DELAY: Duration = Duration::from_secs(20);

/// How often the installed unit files are looked at.
const INSTALLED_LOOK_MS: i64 = 10 * 60 * 1000;
/// Most unloaded services asked about their type.
const MAX_UNLOADED: usize = 1000;

/// The unit files, and the one-shot names among the services not loaded.
#[derive(Debug, Default)]
struct Installed {
    units: BTreeSet<String>,
    oneshot: BTreeSet<String>,
}

/// The systemd poller.
pub struct Systemd {
    systemctl: String,
    interval: Duration,
    threshold: u32,
    window_ms: i64,
    tracker: Tracker,
    /// Polls in a row that timed out.
    slow_in_a_row: u32,
    inventory: Option<UnitInventory>,
    /// Where the active units go for the state report (FT-1374).
    state: Option<StateInventory>,
    installed: Option<Installed>,
    installed_looked_ms: i64,
    /// Where the restart counts seen are kept, for the probe's check.
    facts: Option<crate::probe::Facts>,
    timers_looked_ms: i64,
    /// Looks at the timers that failed in a row.
    timers_failed: u32,
    /// The enabled timers of the last good look: asked about again even
    /// when `list-units` no longer lists a stopped one.
    known_timers: BTreeSet<String>,
}

impl Systemd {
    /// A poller.
    pub fn new(systemctl: String, interval: Duration, threshold: u32, window: Duration) -> Systemd {
        Systemd {
            systemctl,
            interval,
            threshold: threshold.max(1),
            window_ms: i64::try_from(window.as_millis()).unwrap_or(600_000),
            tracker: Tracker::new(),
            slow_in_a_row: 0,
            inventory: None,
            state: None,
            installed: None,
            installed_looked_ms: 0,
            facts: None,
            timers_looked_ms: 0,
            timers_failed: 0,
            known_timers: BTreeSet::new(),
        }
    }

    /// One look at systemd: the units' states, or why not.
    fn look(&mut self, now_ms: i64) -> Result<Vec<UnitState>, String> {
        // One listing serves both: the services to watch and, for the
        // planner, every unit a restart could name (FT-1354). A unit that
        // failed and is no longer loaded is not in it.
        let listed = run_cmd(
            &[
                self.systemctl.clone(),
                "list-units".into(),
                "--all".into(),
                "--type=service,timer,socket,mount,path,target".into(),
                "--output=json".into(),
                "--no-pager".into(),
                "--plain".into(),
            ],
            CALL_TIMEOUT,
        )
        .and_then(|l| Ok((parse_list(&l.stdout)?, parse_active(&l.stdout))));
        let (all, mut active) = match listed {
            Ok(v) => v,
            Err(e) => {
                if let Some(inv) = &self.inventory {
                    inv.clear();
                }
                if let Some(state) = &self.state {
                    state.set_units(None, now_ms);
                }
                return Err(e);
            }
        };
        if let Some(inv) = &self.inventory {
            inv.set(all.iter().cloned().collect(), now_ms);
        }
        self.look_at_timers(now_ms, &all);
        let units: Vec<String> = all
            .into_iter()
            .filter(|u| u.ends_with(".service"))
            .collect();
        let mut states = Vec::new();
        let mut oneshots = BTreeSet::new();
        // by every name, for the state report
        let mut oneshot_names = BTreeSet::new();
        for chunk in units.chunks(100) {
            // UTC so the state-change time can be read
            let mut argv = vec![
                "/usr/bin/env".into(),
                "TZ=UTC".into(),
                self.systemctl.clone(),
                "show".into(),
                "--no-pager".into(),
                "--property=Id,ActiveState,Result,NRestarts,Type,Names,RemainAfterExit,\
                 StateChangeTimestamp,StateChangeTimestampMonotonic"
                    .into(),
                "--".into(),
            ];
            argv.extend(chunk.iter().cloned());
            let o = match run_cmd(&argv, CALL_TIMEOUT) {
                Ok(o) => o,
                Err(e) => {
                    if let Some(state) = &self.state {
                        state.set_units(None, now_ms);
                    }
                    return Err(e);
                }
            };
            let text = String::from_utf8_lossy(&o.stdout);
            states.extend(parse_show(&text));
            oneshots.extend(parse_oneshots(&text));
            oneshot_names.extend(plain_oneshots(&text));
            active.extend(names_where(&text, |l| {
                matches!(l, "ActiveState=active" | "ActiveState=reloading")
            }));
        }
        self.publish_state(now_ms, &units, active, oneshot_names);
        if let Some(inv) = &self.inventory {
            inv.set_oneshots(oneshots);
        }
        if let Some(f) = &self.facts {
            for u in &states {
                f.note_restarts(&u.id, now_ms, u.restarts);
            }
        }
        Ok(states)
    }

    /// Hand the state report this poll's active units, and every few
    /// minutes the installed unit files.
    fn publish_state(
        &mut self,
        now_ms: i64,
        loaded: &[String],
        active: BTreeSet<String>,
        mut oneshot: BTreeSet<String>,
    ) {
        let Some(state) = self.state.clone() else {
            return;
        };
        if self.installed.is_none()
            || !(0..INSTALLED_LOOK_MS).contains(&(now_ms - self.installed_looked_ms))
        {
            self.installed_looked_ms = now_ms;
            self.installed = self.look_at_installed(loaded);
        }
        match &self.installed {
            Some(i) => {
                oneshot.extend(i.oneshot.iter().cloned());
                // one too long to send whole is not sent: what it left out
                // would read as "not installed"
                state.set_installed_over(i.units.len() > MAX_UNITS);
                if i.units.len() <= MAX_UNITS {
                    state.installed.set(i.units.clone(), now_ms);
                } else {
                    state.installed.clear();
                }
            }
            None => state.installed.clear(),
        }
        state.set_units(Some(UnitsSeen { active, oneshot }), now_ms);
    }

    /// The unit files, and which of the services not loaded are one-shots.
    /// `None` when either could not be read.
    fn look_at_installed(&self, loaded: &[String]) -> Option<Installed> {
        let argv = [
            self.systemctl.as_str(),
            "list-unit-files",
            "--type=service,socket,timer",
            "--no-legend",
            "--no-pager",
        ]
        .map(String::from);
        let o = run_cmd(&argv, CALL_TIMEOUT)
            .ok()
            .filter(|o| o.code == Some(0))?;
        let units = parse_unit_files(&String::from_utf8_lossy(&o.stdout));
        if units.is_empty() {
            return None;
        }
        let loaded: BTreeSet<&String> = loaded.iter().collect();
        let unloaded: Vec<String> = units
            .iter()
            .filter(|u| u.ends_with(".service") && !u.ends_with("@.service"))
            .filter(|u| !loaded.contains(u))
            .take(MAX_UNLOADED)
            .cloned()
            .collect();
        let mut oneshot = BTreeSet::new();
        for chunk in unloaded.chunks(100) {
            let mut argv: Vec<String> = [
                self.systemctl.as_str(),
                "show",
                "--no-pager",
                "--property=Id,Type,Names,RemainAfterExit",
                "--",
            ]
            .map(String::from)
            .to_vec();
            argv.extend(chunk.iter().cloned());
            let o = run_cmd(&argv, CALL_TIMEOUT).ok()?;
            let text = String::from_utf8_lossy(&o.stdout);
            oneshot.extend(plain_oneshots(&text));
        }
        Some(Installed { units, oneshot })
    }

    /// Every few minutes, when each timer last fired. A call that keeps
    /// failing is noted in the inventory (the pipeline reports it), shown as
    /// a degraded collector, and tried only hourly: until it works no
    /// stopped job can be noticed.
    fn look_at_timers(&mut self, now_ms: i64, all: &[String]) {
        let Some(inv) = self.inventory.clone() else {
            return;
        };
        let every = if self.timers_failed >= TIMER_FAILS_SAID {
            TIMER_RETRY_MS
        } else {
            TIMER_LOOK_MS
        };
        if now_ms >= self.timers_looked_ms && now_ms - self.timers_looked_ms < every {
            return;
        }
        self.timers_looked_ms = now_ms;
        let mut names = self.known_timers.clone();
        names.extend(all.iter().filter(|u| u.ends_with(".timer")).cloned());
        let timers = if names.is_empty() {
            Some(Vec::new())
        } else {
            // UTC so the times can be read without knowing the zone
            let mut argv: Vec<String> = [
                "/usr/bin/env",
                "TZ=UTC",
                self.systemctl.as_str(),
                "show",
                "--no-pager",
                "--property=Id,ActiveState,UnitFileState,Unit,LastTriggerUSec",
                "--",
            ]
            .map(String::from)
            .to_vec();
            argv.extend(names);
            match run_cmd(&argv, TIMER_TIMEOUT) {
                Ok(o) if o.code == Some(0) => {
                    Some(parse_timers(&String::from_utf8_lossy(&o.stdout)))
                }
                _ => None,
            }
        };
        let Some(timers) = timers else {
            self.timers_failed = self.timers_failed.saturating_add(1);
            if self.timers_failed >= TIMER_FAILS_SAID {
                inv.set_unread(true);
            }
            return;
        };
        self.timers_failed = 0;
        self.known_timers = timers
            .iter()
            .filter(|t| t.watched)
            .map(|t| t.unit.clone())
            .collect();
        inv.set_timers(timers, now_ms);
    }

    /// Account for one poll's outcome: a call that timed out is counted
    /// and tolerated up to [`STALL_AFTER`] polls in a row; any other
    /// failure, or the last straw, is an error. A good poll after slow
    /// ones leaves one info event saying how many were slow.
    fn settle(
        &mut self,
        device: &str,
        now_ms: i64,
        r: Result<Vec<UnitState>, String>,
        out: &mut Vec<Event>,
    ) -> Result<Option<Vec<UnitState>>, String> {
        match r {
            Ok(states) => {
                if self.slow_in_a_row > 0 {
                    out.push(
                        Event::new(
                            device,
                            Source::Systemd,
                            now_ms,
                            Severity::Info,
                            format!(
                                "systemctl was slow: {} poll(s) timed out before it answered",
                                self.slow_in_a_row
                            ),
                        )
                        .with_field("slow_polls", self.slow_in_a_row.to_string())
                        .with_field("seen_by", "systemctl"),
                    );
                    self.slow_in_a_row = 0;
                }
                Ok(Some(states))
            }
            Err(e) if e.contains("timed out") => {
                self.slow_in_a_row += 1;
                if self.slow_in_a_row >= STALL_AFTER {
                    Err(format!("{e} ({} polls in a row)", self.slow_in_a_row))
                } else {
                    Ok(None)
                }
            }
            Err(e) => {
                // Any other failure ends the run of slow polls.
                self.slow_in_a_row = 0;
                Err(e)
            }
        }
    }

    /// Keep what was told of failed units in `path` (FT-1393).
    #[must_use]
    pub fn with_memory(mut self, path: PathBuf) -> Systemd {
        self.tracker = std::mem::take(&mut self.tracker).with_memory(path);
        self
    }

    /// Keep the restart counts of each poll in `facts` (FT-1566).
    #[must_use]
    pub fn with_facts(mut self, facts: crate::probe::Facts) -> Systemd {
        self.facts = Some(facts);
        self
    }

    /// Also publish the active and installed units, for the state report.
    #[must_use]
    pub fn with_state(mut self, state: StateInventory) -> Systemd {
        self.state = Some(state);
        self
    }

    /// Also publish every loaded unit to this inventory on each poll.
    #[must_use]
    pub fn with_inventory(mut self, inventory: UnitInventory) -> Systemd {
        self.inventory = Some(inventory);
        self
    }
}

impl Poll for Systemd {
    fn name(&self) -> &'static str {
        "systemd"
    }

    fn interval(&self) -> Duration {
        self.interval
    }

    fn startup_delay(&self) -> Duration {
        STARTUP_DELAY
    }

    fn degraded(&self) -> Option<String> {
        let slow = (self.slow_in_a_row > 0).then(|| {
            format!(
                "slow: systemctl timed out on {} poll(s) in a row",
                self.slow_in_a_row
            )
        });
        let timers = (self.timers_failed >= TIMER_FAILS_SAID)
            .then(|| "cannot read the timers: stopped jobs are not noticed".to_string());
        let why: Vec<String> = slow.into_iter().chain(timers).collect();
        (!why.is_empty()).then(|| why.join("; "))
    }

    fn poll(&mut self, device: &str, now_ms: i64, out: &mut Vec<Event>) -> Result<(), String> {
        let r = self.look(now_ms);
        if let Some(states) = self.settle(device, now_ms, r, out)? {
            self.tracker
                .update(device, now_ms, &states, self.threshold, self.window_ms, out);
        }
        Ok(())
    }

    fn receipts(&mut self) -> Vec<(usize, Receipt)> {
        self.tracker.take_receipts()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn poller() -> Systemd {
        Systemd::new(
            "systemctl".into(),
            Duration::from_secs(30),
            3,
            Duration::from_secs(600),
        )
    }

    fn slow() -> Result<Vec<UnitState>, String> {
        Err("systemctl: timed out after 45s".into())
    }

    #[test]
    fn a_slow_poll_is_counted_and_only_the_third_in_a_row_is_a_stall() {
        let mut p = poller();
        let mut out = Vec::new();
        assert_eq!(p.settle("DV-0", 1, slow(), &mut out), Ok(None));
        assert_eq!(p.settle("DV-0", 2, slow(), &mut out), Ok(None));
        assert!(out.is_empty());
        let e = p.settle("DV-0", 3, slow(), &mut out).unwrap_err();
        assert!(
            e.contains("timed out") && e.contains("3 polls in a row"),
            "{e}"
        );
    }

    #[test]
    fn a_good_poll_after_slow_ones_says_how_many_were_slow() {
        let mut p = poller();
        let mut out = Vec::new();
        let _ = p.settle("DV-0", 1, slow(), &mut out);
        let _ = p.settle("DV-0", 2, slow(), &mut out);
        let got = p.settle("DV-0", 3, Ok(Vec::new()), &mut out).unwrap();
        assert_eq!(got, Some(Vec::new()));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].severity, Severity::Info);
        assert_eq!(
            out[0].fields.get("slow_polls").map(String::as_str),
            Some("2")
        );
        // The count starts again: one more slow poll is not yet a stall.
        assert_eq!(p.settle("DV-0", 4, slow(), &mut out), Ok(None));
    }

    #[test]
    fn a_failure_that_is_not_a_timeout_is_a_stall_at_once() {
        let mut p = poller();
        let mut out = Vec::new();
        let e = p
            .settle(
                "DV-0",
                1,
                Err("systemctl list-units: not JSON".into()),
                &mut out,
            )
            .unwrap_err();
        assert_eq!(e, "systemctl list-units: not JSON");
        let e = p
            .settle(
                "DV-0",
                2,
                Err("systemctl: cannot start: NotFound".into()),
                &mut out,
            )
            .unwrap_err();
        assert!(e.contains("cannot start"));
    }

    #[test]
    fn a_slow_poll_does_not_report_the_collector_healthy() {
        let mut p = poller();
        let mut out = Vec::new();
        assert_eq!(p.degraded(), None);
        let _ = p.settle("DV-0", 1, slow(), &mut out);
        assert!(p.degraded().unwrap().starts_with("slow:"));
        // A different failure ends the run, so the count does not carry on.
        let _ = p.settle(
            "DV-0",
            2,
            Err("systemctl: cannot start: NotFound".into()),
            &mut out,
        );
        assert_eq!(p.degraded(), None);
        let _ = p.settle("DV-0", 3, slow(), &mut out);
        let _ = p.settle("DV-0", 4, Ok(Vec::new()), &mut out);
        assert_eq!(p.degraded(), None);
    }

    #[test]
    fn the_collector_waits_out_the_start_up_burst() {
        assert_eq!(poller().startup_delay(), STARTUP_DELAY);
    }
}
