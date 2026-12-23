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
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kora_core::planner::{SHORT_TIMER_S, Units};

use kora_core::{Event, Severity, Source};
use serde::Deserialize;

use super::Poll;
use crate::util::run_cmd;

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
    /// How often it fires, in seconds, when that is [`SHORT_TIMER_S`] or
    /// less (FT-1870).
    pub every_s: Option<u64>,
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

/// Parse `systemctl show -p Id,ActiveState,UnitFileState,Unit,LastTriggerUSec,...`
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
            every_s: short_every_s(block),
        });
    }
    out
}

/// The shortest period among a timer's `TimersCalendar=` and
/// `TimersMonotonic=` lines, when it is [`SHORT_TIMER_S`] or less.
fn short_every_s(block: &str) -> Option<u64> {
    block
        .lines()
        .filter_map(|l| {
            let (key, spec) = l
                .strip_prefix("TimersCalendar={ ")
                .or_else(|| l.strip_prefix("TimersMonotonic={ "))?
                .split_once(" ; ")?
                .0
                .split_once('=')?;
            match key {
                "OnCalendar" => calendar_every_s(spec),
                "OnUnitActiveUSec" | "OnUnitInactiveUSec" => span_s(spec),
                _ => None,
            }
        })
        .filter(|s| *s <= SHORT_TIMER_S)
        .min()
}

/// The period of a calendar spec as systemd prints it (`*-*-* 00..02:*:00`,
/// `*-*-* *:00/5:00`), from its minute field. A spec for fixed hours is not
/// short: after its last run there, hours pass.
fn calendar_every_s(spec: &str) -> Option<u64> {
    let time = spec.split_whitespace().find(|t| t.contains(':'))?;
    let (hour, rest) = time.split_once(':')?;
    let minute = rest.split(':').next()?;
    if hour.split(',').all(|h| h.parse::<u64>().is_ok()) {
        return None;
    }
    if let Some((_, step)) = minute.split_once('/') {
        return step
            .parse::<u64>()
            .ok()
            .map(|m| m.max(1).saturating_mul(60));
    }
    if minute == "*" {
        return Some(60);
    }
    let mut at: Vec<u64> = minute
        .split(',')
        .map(|m| m.parse().ok().filter(|m| *m < 60))
        .collect::<Option<_>>()?;
    at.sort_unstable();
    let wrap = at.first()? + 60 - at.last()?;
    let gap = at.windows(2).map(|w| w[1] - w[0]).fold(wrap, u64::max);
    Some(gap * 60)
}

/// A time span as systemd prints it (`1min 30s`), in seconds.
fn span_s(span: &str) -> Option<u64> {
    span.split_whitespace().try_fold(0u64, |total, part| {
        let at = part.find(|c: char| !c.is_ascii_digit() && c != '.')?;
        let (n, unit) = part.split_at(at);
        let each = match unit {
            "us" | "ms" => 0,
            "s" => 1,
            "min" => 60,
            "h" => 3600,
            "d" => 86_400,
            "w" => 7 * 86_400,
            "month" => 30 * 86_400,
            "y" => 365 * 86_400,
            _ => return None,
        };
        // only seconds come with a fraction
        let n: u64 = n.split('.').next()?.parse().ok()?;
        Some(total.saturating_add(n.saturating_mul(each)))
    })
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

    /// How often a short timer starts `unit` (FT-1870), when the last look
    /// at the timers says so.
    pub fn timer_every_s(&self, unit: &str) -> Option<u64> {
        let g = self.timers.lock().ok()?;
        let (_, timers) = g.as_ref()?;
        timers
            .iter()
            .filter(|t| t.watched && t.running && t.starts == unit)
            .filter_map(|t| t.every_s)
            .min()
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
}

#[derive(Deserialize)]
struct ListedUnit {
    unit: String,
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

/// Only plain unit names are passed back to systemctl.
pub fn unit_name_ok(u: &str) -> bool {
    !u.is_empty()
        && u.len() <= 256
        && !u.starts_with('-')
        && u.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'@' | b':' | b'\\')
        })
}

/// Parse `systemctl show -p Id,ActiveState,Result,NRestarts`: blocks of
/// `Key=value` lines separated by blank lines.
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

/// What the poller remembers between polls.
#[derive(Debug, Default)]
pub struct Tracker {
    failed: BTreeSet<String>,
    restarts: BTreeMap<String, VecDeque<(i64, u64)>>,
    looping: BTreeSet<String>,
    first: bool,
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
            if failed && self.failed.insert(u.id.clone()) {
                let result = if u.result.is_empty() {
                    "failed"
                } else {
                    &u.result
                };
                out.push(
                    Event::new(
                        device,
                        Source::Systemd,
                        now_ms,
                        Severity::Error,
                        format!("Failed with result '{result}'."),
                    )
                    .with_unit(u.id.clone())
                    .with_field("unit_scope", "system")
                    .with_field("seen_by", "systemctl")
                    .with_field("result", result.to_string()),
                );
            } else if !failed && self.failed.remove(&u.id) {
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
        .and_then(|l| parse_list(&l.stdout));
        let all = match listed {
            Ok(v) => v,
            Err(e) => {
                if let Some(inv) = &self.inventory {
                    inv.clear();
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
        for chunk in units.chunks(100) {
            let mut argv = vec![
                self.systemctl.clone(),
                "show".into(),
                "--no-pager".into(),
                "--property=Id,ActiveState,Result,NRestarts,Type".into(),
                "--".into(),
            ];
            argv.extend(chunk.iter().cloned());
            let o = run_cmd(&argv, CALL_TIMEOUT)?;
            let text = String::from_utf8_lossy(&o.stdout);
            states.extend(parse_show(&text));
            oneshots.extend(parse_oneshots(&text));
        }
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
                "--property=Id,ActiveState,UnitFileState,Unit,LastTriggerUSec,TimersCalendar,TimersMonotonic",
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

    /// Keep the restart counts of each poll in `facts` (FT-1566).
    #[must_use]
    pub fn with_facts(mut self, facts: crate::probe::Facts) -> Systemd {
        self.facts = Some(facts);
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
