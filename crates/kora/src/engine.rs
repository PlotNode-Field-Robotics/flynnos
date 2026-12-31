//! One namespace's brain: the central planner (warn mode), the incident
//! engine (kora-core's grouper with each device's dependency map, plus
//! cross-device grouping and silence incidents), and what it keeps.
//!
//! The real devices and the Proving Ground lab each get their own
//! [`Engine`] over their own [`Store`], so lab data never mixes with real
//! devices.
//!
//! Nothing here runs anything: a plan is a [`WouldHave`], stored with its
//! evidence. Every verb in it comes from a playbook's fixed lists
//! (kora-core); log text only ever fills checked argument slots.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use kora_core::expect::{FIELD_EXPECTED, PLAYBOOK as EXPECTED_PLAYBOOK, StateReport};
use kora_core::hash;
use kora_core::incident::{DependencyMap, IncidentGrouper, ItemKind};
use kora_core::planned::Window;
use kora_core::planner::{FLEET_EXIT_BAD_FILES, Suppressed, own_updater_failure};
use kora_core::planner::{PlanContext, Planner, PlannerState, SuppressReason, Units, plan_key};
use kora_core::reality::{DeviceUnits, FIELD_CHECKS, UnitReport, decode_checks};
use kora_core::wire::{
    Cause, CheckOutcome, Event, Evidence, IncidentEvent, Mode, Severity, Source, Step, Urgency,
    WOULD_HAVE_V, WouldHave,
};
use serde::{Deserialize, Serialize};

use crate::digest::{Digest, Notice};
use crate::jobs::JobNote;
use crate::model::{IncidentKind, IncidentRecord, MAX_RETURNS, Mark, Origin, StoredWouldHave};
use crate::store::Store;

mod clock;
mod condition;
mod expected;
mod floods;
mod job_notes;
mod probes;
mod problems;
mod repeats;
mod rows;
mod settings;
mod sudo;
mod supervisor;
mod tries;

pub use expected::StateTaken;
pub(crate) use problems::readable;
pub use problems::{PROBLEM_QUIET_MS, Problem};
use problems::{UNIT_PLAYBOOKS, unit_key};
pub use repeats::{RAISE_HOURS, THIN_HOURS};

/// Would-haves kept in memory (all are on disk).
pub const RECENT_WOULD_HAVES: usize = 5000;
/// Closed incidents kept in memory (all are on disk).
pub const RECENT_CLOSED: usize = 2000;
/// Evidence lines stored with a would-have.
pub const EVIDENCE_LINES: usize = 12;
/// The message of a silence event. Stable, so the fingerprint (and the
/// planner's cooldown key) is the same every time a device goes quiet.
pub const SILENCE_MESSAGE: &str = "heartbeat missing: the Tentacle stopped sending heartbeats";

/// The event a silent device is planned by.
fn silence_event(device: &str, now_ms: i64) -> Event {
    Event::new(
        device,
        Source::App,
        now_ms,
        Severity::Critical,
        SILENCE_MESSAGE,
    )
}

/// Failed runs of the fleet updater in a row before Kora speaks up: about
/// 3 hours of its 30 minute timer.
pub const UPDATER_FAILS: u32 = 6;

/// Failed runs further apart than this are not "in a row". A run may take up
/// to its 2 hour start timeout.
const UPDATER_GAP_MS: i64 = 3 * 60 * 60 * 1000;

/// What Kora keeps about one device's fleet updater.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct UpdaterRuns {
    #[serde(default)]
    failed: u32,
    #[serde(default)]
    last_fail_ms: i64,
    #[serde(default)]
    told_failing: bool,
    #[serde(default)]
    told_refused: bool,
}

/// The device name on Kora's own incidents ([`Engine::open_self`]).
pub const SELF_DEVICE: &str = "kora";
/// The playbook a silence event plans with.
pub const SILENCE_PLAYBOOK: &str = "heartbeat_missing";

/// What the engine needs to know.
#[derive(Debug, Clone)]
pub struct EngineCfg {
    /// `real` or `lab`.
    pub ns: &'static str,
    pub window_ms: i64,
    pub cross_min_devices: usize,
}

/// Add the returns `new` of one incident, keeping the newest.
fn merge_returns(all: &mut BTreeMap<String, Vec<i64>>, id: &str, new: &[i64]) {
    if new.is_empty() {
        return;
    }
    let list = all.entry(id.to_string()).or_default();
    list.extend(new);
    list.sort_unstable();
    list.dedup();
    let over = list.len().saturating_sub(MAX_RETURNS);
    list.drain(..over);
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Saved {
    /// The fleet updater's failed runs, by device (FT-1356). Kora counts
    /// them herself (an updater that cannot reach FlynnOS files nothing), and
    /// the count must outlast a restart: an update restarts her too.
    #[serde(default)]
    updater: BTreeMap<String, UpdaterRuns>,
    /// [`Engine::returns_of`], so that a return is still known when its
    /// closed incident has left memory (FT-1402).
    #[serde(default)]
    returns: BTreeMap<String, Vec<i64>>,
    #[serde(default)]
    planner: Option<PlannerState>,
    /// The unit lists devices told her (FT-1367); they age by themselves.
    #[serde(default)]
    units: DeviceUnits,
    /// The open ticket suggestions (FT-1436). `None`: a state file from
    /// before they were kept.
    #[serde(default)]
    problems: Option<Vec<Problem>>,
    /// What each incident is about, by incident id.
    #[serde(default)]
    own: BTreeMap<String, String>,
    /// When each device's update list last said something waits.
    #[serde(default)]
    listed: BTreeMap<String, i64>,
    /// The hours in which each app logged errors (FT-1850).
    #[serde(default)]
    repeats: BTreeMap<String, repeats::AppErrors>,
    /// When this server last started.
    #[serde(default)]
    starts: Vec<i64>,
    /// The time of the newest supervisor sample handled, by device.
    #[serde(default)]
    sampled: BTreeMap<String, i64>,
    /// Each device's present boot (FT-1864).
    #[serde(default)]
    boots: BTreeMap<String, probes::Boot>,
    /// What each device's network probes said lately.
    #[serde(default)]
    net: BTreeMap<String, probes::NetWatch>,
    /// The row of each failing unit ([`rows`]).
    #[serde(default)]
    rows: BTreeMap<String, rows::Row>,
    /// Planner tries used by repeats that have no row of their own.
    #[serde(default)]
    folded: Vec<rows::Folded>,
    /// The tries Kora counted for each problem ([`tries`]).
    #[serde(default)]
    tries: BTreeMap<String, tries::Tries>,
    /// What each device's clock read lately ([`clock`]).
    #[serde(default)]
    clocks: BTreeMap<String, clock::ClockWatch>,
    /// The counts of routine summaries, by device and name (FT-1800).
    #[serde(default)]
    counts: BTreeMap<String, BTreeMap<String, floods::Counted>>,
    /// The last condition message taken (FT-1785).
    #[serde(default)]
    heard: BTreeMap<String, condition::Heard>,
    #[serde(default)]
    late_dropped: u64,
    /// The incidents of replaced rows (FT-1911).
    #[serde(default)]
    past_rows: BTreeMap<String, Vec<String>>,
    /// The unit files installed on each device (FT-1374).
    #[serde(default)]
    installed: DeviceUnits,
    /// The timers of each device's expected items, and since when a part of
    /// its state reports has been unknown (FT-1863).
    #[serde(default)]
    watch: BTreeMap<String, expected::Kept>,
}

/// What a reopened incident keeps from before it came back.
#[derive(Debug, Clone)]
struct Alias {
    /// The record's id.
    id: String,
    /// Events counted before it came back.
    base_count: u64,
    /// Its events before it came back.
    base_events: Vec<IncidentEvent>,
}

/// The most events a reopened incident keeps.
const MAX_REOPENED_EVENTS: usize = 30;
/// Most grouper-to-record links kept.
const MAX_ALIASES: usize = 2000;
/// The digest is written at most this often.
const DIGEST_SAVE_EVERY: std::time::Duration = std::time::Duration::from_secs(30);
const DIGEST_FILE: &str = "digest.json";

#[derive(Debug, Default)]
struct CrossTrack {
    /// device to last time the class was seen there.
    devices: BTreeMap<String, i64>,
    /// The open cross-device incident for this class.
    open: Option<String>,
}

/// What processing one event did.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Outcome {
    /// Incidents opened or changed (ids).
    pub touched: Vec<String>,
    /// Would-haves made (ids).
    pub plans: Vec<String>,
}

impl Drop for Engine {
    /// The digest is written at most every few seconds while running; the
    /// last changes go to disk when the namespace closes.
    fn drop(&mut self) {
        if self.digest_dirty {
            let _ = self.store.save_json(DIGEST_FILE, &self.digest);
        }
    }
}

/// One namespace.
pub struct Engine {
    pub cfg: EngineCfg,
    pub store: Store,
    planner: Planner,
    grouper: IncidentGrouper,
    maps: BTreeMap<String, DependencyMap>,
    empty: DependencyMap,
    /// Per device, the items of its map a Tentacle would not send.
    unsent: BTreeMap<String, Vec<(ItemKind, String)>>,
    /// The units loaded on each device, when Kora has been told (FT-1354,
    /// FT-1367). A device with no fresh list is `Units::Unknown`: Kora
    /// makes no unit step for it.
    units: DeviceUnits,
    /// The unit files installed on each device, from its state reports.
    installed: DeviceUnits,
    /// What the state reports said of each device's list ([`expected`]).
    watch: BTreeMap<String, expected::Watch>,
    /// Log lines about a list already said.
    said: BTreeSet<String>,
    /// Planned work registered on ARCADE ([`crate::windows`], FT-1367):
    /// only used to keep a silence plan quiet while the device's Tentacle
    /// is being replaced. Set by the caller before it processes anything.
    windows: Vec<Window>,
    /// What the device tool's jobs are doing ([`crate::jobs`], FT-1403):
    /// only ever said on a row. Set by the caller, as the windows are.
    jobs: Vec<JobNote>,
    /// Lines of users' units seen lately (device, unit, time): a job's unit
    /// is the system's. Not saved; a row already stored keeps what it says.
    user_lines: VecDeque<(String, String, i64)>,
    /// Saved: when incidents came back.
    returns: BTreeMap<String, Vec<i64>>,
    /// The fleet updater's failed runs in a row, by device.
    updater: BTreeMap<String, UpdaterRuns>,
    /// The security settings accepted as off, by device (FT-1437).
    accepted: BTreeMap<String, BTreeSet<String>>,
    /// The open ticket suggestions.
    problems: Vec<Problem>,
    /// Set when the last repeat changed a cross-device row: the members it
    /// took in (none when only its urgency went up).
    pub(crate) grown: Option<Vec<String>>,
    /// What each incident is about, by incident id.
    own: BTreeMap<String, String>,
    /// When each device's update list last said something waits.
    listed: BTreeMap<String, i64>,
    /// The error hours of each app ([`repeats`]).
    repeats: BTreeMap<String, repeats::AppErrors>,
    /// The latest starts of this server.
    starts: Vec<i64>,
    /// Waking unit on a device to (active since, last report that said so).
    active_units: BTreeMap<(String, String), (i64, i64)>,
    /// The newest supervisor sample handled, by device ([`supervisor`]).
    sampled: BTreeMap<String, i64>,
    boots: BTreeMap<String, probes::Boot>,
    net: BTreeMap<String, probes::NetWatch>,
    /// The row of each failing unit ([`rows`]).
    rows: BTreeMap<String, rows::Row>,
    /// Kora opens tickets: every row is kept.
    tickets_live: bool,
    /// Planner tries used by repeats that have no row of their own.
    folded: Vec<rows::Folded>,
    /// The tries counted for each problem ([`tries`]).
    tries: BTreeMap<String, tries::Tries>,
    clocks: BTreeMap<String, clock::ClockWatch>,
    /// The counts of routine summaries, by device and name ([`floods`]).
    counts: BTreeMap<String, BTreeMap<String, floods::Counted>>,
    /// The last condition message taken, by fingerprint ([`condition`]).
    heard: BTreeMap<String, condition::Heard>,
    /// The send time of the batch being processed ([`Engine::set_sent`]).
    sent_ms: Option<i64>,
    /// When the event being processed was made, as the device has it.
    made: Option<condition::Made>,
    /// Condition messages dropped as late, ever.
    pub late_dropped: u64,
    /// Late drops by device and condition: the last line, and those since.
    late_lines: BTreeMap<String, (i64, u64)>,
    late_notes: Vec<String>,
    /// Devices whose count may have gone back (FT-1785).
    behind: BTreeMap<String, condition::Behind>,
    /// The incidents counted on rows that were replaced, by their
    /// would-have: their returns stay with it (FT-1911).
    past_rows: BTreeMap<String, Vec<String>>,
    incidents: BTreeMap<String, IncidentRecord>,
    cross: BTreeMap<String, CrossTrack>,
    would_haves: VecDeque<StoredWouldHave>,
    marks: BTreeMap<String, Mark>,
    /// Every mark per target, oldest first (FT-1363): proof looks at who
    /// said `wrong`, not only at the newest mark.
    history: BTreeMap<String, Vec<Mark>>,
    dirty: BTreeSet<String>,
    /// Error lines no playbook explains and no open incident holds (FT-1360).
    digest: Digest,
    digest_dirty: bool,
    digest_saved: Option<std::time::Instant>,
    /// A grouper incident whose record is an older, closed incident of the
    /// same problem that came back (FT-1360): grouper id to record.
    alias: BTreeMap<String, Alias>,
    /// Would-haves not written to disk (file at its cap, or an error).
    pub unwritten_would_haves: u64,
    /// Things found wrong when the namespace opened (a damaged file kept
    /// aside); Kora logs them.
    pub open_warnings: Vec<String>,
}

fn sev_urgency(s: Severity) -> Urgency {
    match s {
        Severity::Critical => Urgency::High,
        Severity::Error => Urgency::Normal,
        _ => Urgency::Low,
    }
}

fn clean(s: &str, max: usize) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max)
        .collect()
}

/// The collector the Tentacle's own "running again" line names.
fn recovered_collector(e: &Event) -> Option<&str> {
    if e.source != Source::App || e.unit.is_some() {
        return None;
    }
    let c = e.field("collector")?;
    (e.message == format!("collector {c} running again")).then_some(c)
}

/// Playbook classes that only record (observe mode): notes, not problems.
pub const OBSERVE_ONLY_CLASSES: &[&str] = &["new_template"];

/// The playbook classes whose appearing on several devices at once has a
/// named shared cause (the router or DNS, the network link, the time source,
/// the VPN provider). Only these are raised to urgent across devices
/// (FT-1365); every other class keeps the urgency of its own incidents.
pub const SHARED_CAUSE_CLASSES: &[&str] = &[
    "dns_failing",
    "link_flapping",
    "clock_drift",
    "vpn_down_qbittorrent",
    // a shared power supply or a shared storage mount
    "pi_undervoltage",
    "mount_missing",
];

/// How urgent the same class on several devices at once is. `own` is the
/// urgency of the per-device incident that is part of it.
pub fn cross_urgency(class: &str, own: Urgency) -> Urgency {
    if SHARED_CAUSE_CLASSES.contains(&class) {
        Urgency::Urgent
    } else {
        own
    }
}

/// Is this incident one of those a cross-device incident of `class` over
/// `devices` takes in?
fn joins_cross(r: &IncidentRecord, class: &str, devices: &[String]) -> bool {
    r.kind == IncidentKind::Events
        && r.is_open()
        && r.playbooks.iter().any(|p| p == class)
        && r.devices.iter().any(|d| devices.contains(d))
}

/// The title of a cross-device incident for a playbook class.
pub fn cross_title(class: &str, n: usize) -> (String, Option<String>) {
    match class {
        "dns_failing" => (
            format!("router or DNS down: {n} devices cannot resolve names"),
            Some("router or DNS".into()),
        ),
        "link_flapping" => (
            format!("network down or flapping: {n} devices lost their link"),
            Some("router or switch".into()),
        ),
        "clock_drift" => (
            format!("time source down: {n} devices drifting"),
            Some("NTP server".into()),
        ),
        "vpn_down_qbittorrent" => (
            format!("VPN provider down: {n} devices"),
            Some("VPN".into()),
        ),
        other => (format!("{other} on {n} devices at once"), None),
    }
}

/// One line of `marks.jsonl` into the marks in memory. An undo removes the
/// owner's newest mark of that occurrence, so that what stood before it
/// (an agent's mark, an earlier one of his, or nothing) counts again.
fn keep(marks: &mut BTreeMap<String, Mark>, history: &mut BTreeMap<String, Vec<Mark>>, m: Mark) {
    let all = history.entry(m.target.clone()).or_default();
    if !m.undo {
        all.push(m.clone());
        if marks.get(&m.target).is_none_or(|old| m.replaces(old)) {
            marks.insert(m.target.clone(), m);
        }
        return;
    }
    let his = |o: &Mark| o.who == crate::model::Who::Flynn && o.of_return_ms == m.of_return_ms;
    if let Some(at) = all.iter().rposition(his) {
        all.remove(at);
    }
    marks.remove(&m.target);
    for o in all.iter() {
        if marks.get(&m.target).is_none_or(|old| o.replaces(old)) {
            marks.insert(m.target.clone(), o.clone());
        }
    }
}

impl Engine {
    /// Open the namespace: load what is on disk.
    pub fn open(cfg: EngineCfg, store: Store, planner: Planner) -> Engine {
        let mut planner = planner;
        let mut units = DeviceUnits::default();
        let mut updater = BTreeMap::new();
        let mut returns: BTreeMap<String, Vec<i64>> = BTreeMap::new();
        let mut problems = None;
        let mut own = BTreeMap::new();
        let mut listed = BTreeMap::new();
        let mut app_errors = BTreeMap::new();
        let mut starts = Vec::new();
        let mut sampled = BTreeMap::new();
        let mut boots = BTreeMap::new();
        let mut net = BTreeMap::new();
        let mut rows = BTreeMap::new();
        let mut folded = Vec::new();
        let mut clocks = BTreeMap::new();
        let mut counts = BTreeMap::new();
        let mut heard = BTreeMap::new();
        let mut late_dropped = 0;
        let mut past_rows = BTreeMap::new();
        let mut tries = BTreeMap::new();
        let mut installed = DeviceUnits::default();
        let mut watch = BTreeMap::new();
        if let Some(saved) = store.load_state::<Saved>() {
            if let Some(state) = saved.planner {
                let _ = planner.set_state(state);
            }
            units = saved.units;
            updater = saved.updater;
            returns = saved.returns;
            problems = saved.problems;
            own = saved.own;
            listed = saved.listed;
            app_errors = saved.repeats;
            starts = saved.starts;
            sampled = saved.sampled;
            boots = saved.boots;
            net = saved.net;
            rows = saved.rows;
            folded = saved.folded;
            clocks = saved.clocks;
            counts = saved.counts;
            heard = saved.heard;
            late_dropped = saved.late_dropped;
            past_rows = saved.past_rows;
            tries = saved.tries;
            installed = saved.installed;
            watch = saved
                .watch
                .into_iter()
                .map(|(d, k)| (d, expected::Watch::restored(k)))
                .collect();
        }
        let mut incidents = BTreeMap::new();
        let mut closed: Vec<IncidentRecord> = Vec::new();
        for r in store.load_incidents() {
            if r.is_open() {
                incidents.insert(r.id.clone(), r);
            } else {
                closed.push(r);
            }
        }
        let skip = closed.len().saturating_sub(RECENT_CLOSED);
        // those left out of memory still say when they came back
        for r in closed.iter().take(skip) {
            merge_returns(&mut returns, &r.id, &r.returned_ms);
        }
        for r in closed.into_iter().skip(skip) {
            incidents.insert(r.id.clone(), r);
        }
        let all = store.load_would_haves();
        let skip = all.len().saturating_sub(RECENT_WOULD_HAVES);
        let would_haves: VecDeque<StoredWouldHave> = all.into_iter().skip(skip).collect();
        let mut open_warnings = Vec::new();
        let store_digest: Digest = match store.load_json_checked(DIGEST_FILE) {
            Ok(d) => d.unwrap_or_default(),
            Err(w) => {
                open_warnings.push(w);
                Digest::default()
            }
        };
        let mut marks: BTreeMap<String, Mark> = BTreeMap::new();
        let mut history: BTreeMap<String, Vec<Mark>> = BTreeMap::new();
        for m in store.load_marks() {
            keep(&mut marks, &mut history, m);
        }
        let seed = problems.is_none();
        let mut engine = Engine {
            accepted: BTreeMap::new(),
            problems: problems.unwrap_or_default(),
            grown: None,
            own,
            listed,
            repeats: app_errors,
            starts,
            sampled,
            active_units: BTreeMap::new(),
            boots,
            net,
            rows,
            tickets_live: false,
            folded,
            tries,
            clocks,
            counts,
            heard,
            sent_ms: None,
            made: None,
            late_dropped,
            late_lines: BTreeMap::new(),
            late_notes: Vec::new(),
            behind: BTreeMap::new(),
            past_rows,
            grouper: IncidentGrouper::new(cfg.window_ms),
            cfg,
            store,
            planner,
            maps: BTreeMap::new(),
            empty: DependencyMap::default(),
            unsent: BTreeMap::new(),
            units,
            installed,
            watch,
            said: BTreeSet::new(),
            windows: Vec::new(),
            jobs: Vec::new(),
            user_lines: VecDeque::new(),
            updater,
            returns,
            incidents,
            cross: BTreeMap::new(),
            would_haves,
            marks,
            history,
            dirty: BTreeSet::new(),
            digest: store_digest,
            digest_dirty: false,
            digest_saved: None,
            alias: BTreeMap::new(),
            unwritten_would_haves: 0,
            open_warnings,
        };
        engine.restore_cross();
        if seed {
            engine.seed_problems();
        }
        engine
    }

    /// Pick up the cross-device incidents left open, so that a device that
    /// joins after a restart joins them.
    fn restore_cross(&mut self) {
        for x in self.incidents.values() {
            if x.kind != IncidentKind::Cross || !x.is_open() {
                continue;
            }
            let Some(class) = x.playbooks.first() else {
                continue;
            };
            let track = self.cross.entry(class.clone()).or_default();
            track.open = Some(x.id.clone());
            track
                .devices
                .extend(x.devices.iter().map(|d| (d.clone(), x.last_ms)));
        }
    }

    /// Tell Kora which units are loaded on a device. Until she is told, her
    /// own plans for that device hold no unit step (the device's Tentacle
    /// makes its own plans from its own list and Kora keeps those as they
    /// come).
    pub fn set_device_units(&mut self, device: &str, units: BTreeSet<String>) {
        self.units.set_fixed(device, units);
    }

    /// Take the unit report from a device's heartbeat (FT-1367). Only the
    /// device's own heartbeat may be passed here.
    pub fn take_unit_report(&mut self, device: &str, report: &UnitReport, now_ms: i64) {
        self.units.apply(device, report, now_ms);
    }

    /// FT-1378: private names in the lists a device sent, held by their
    /// tagged form (the unit list and the installed unit files).
    pub fn rename_units(
        &mut self,
        device: &str,
        units: &[(String, String)],
        installed: &[(String, String)],
    ) {
        self.units.rename(device, units);
        self.installed.rename(device, installed);
    }

    /// A device's heartbeat had no unit report (an old Tentacle, a device
    /// without systemd, a rolled-back Tentacle): forget the list she held,
    /// so it is `Unknown` again at once.
    pub fn forget_device_units(&mut self, device: &str) {
        self.units.forget(device);
    }

    /// The planned work Kora knows of (FT-1367), replacing what she had.
    pub fn set_windows(&mut self, windows: Vec<Window>) {
        self.windows = windows;
    }

    /// Does planned work in force at `now_ms` still explain this silence?
    /// While it does, the caller opens no incident (FT-1678), for no longer
    /// than [`kora_core::planned::MAX_WINDOW_MS`] after the last heartbeat.
    pub(crate) fn silence_explained(&self, device: &str, now_ms: i64) -> bool {
        let e = silence_event(device, now_ms);
        self.windows
            .iter()
            .any(|w| w.device == device && w.active(now_ms) && w.explains(SILENCE_PLAYBOOK, &e))
    }

    /// Could this device be the FlynnOS server (ARCADE)? Not if its fresh
    /// unit list lacks `flynnosd`. With no list it cannot be ruled out.
    pub(crate) fn may_be_server(&self, device: &str, now_ms: i64) -> bool {
        match self.units_of(device, now_ms) {
            Units::Known(units) => units.contains(crate::phone::WAKING_UNITS[0]),
            _ => true,
        }
    }

    /// Has every state report of the last [`crate::phone::LOOP_STEADY_MS`] had this
    /// waking unit active?
    pub(crate) fn steady(&self, device: &str, unit: &str, now_ms: i64) -> bool {
        self.active_units
            .get(&(device.to_string(), unit.to_string()))
            .is_some_and(|(since, last)| {
                now_ms.saturating_sub(*since) >= crate::phone::LOOP_STEADY_MS
                    && now_ms.saturating_sub(*last) <= crate::phone::LOOP_STEADY_MS
            })
    }

    /// Note which waking units a live state report has active.
    pub(super) fn note_active_units(&mut self, device: &str, report: &StateReport, now_ms: i64) {
        let Some(items) = report.units.as_ref().and_then(|s| s.items.as_ref()) else {
            return;
        };
        for unit in crate::phone::WAKING_UNITS {
            let key = (device.to_string(), unit.to_string());
            if items.iter().any(|u| u == unit) {
                let (since, last) = self.active_units.entry(key).or_insert((now_ms, now_ms));
                if now_ms.saturating_sub(*last) > crate::phone::LOOP_STEADY_MS {
                    *since = now_ms;
                }
                *last = now_ms;
            } else {
                self.active_units.remove(&key);
            }
        }
    }

    /// What Kora knows about a device's units.
    fn units_of(&self, device: &str, now_ms: i64) -> Units {
        self.units.units(device, now_ms)
    }

    /// Set a device's dependency map.
    pub fn set_map(&mut self, device: &str, map: DependencyMap) {
        // judged here, once, and not while reports are taken under Kora's lock
        self.unsent
            .insert(device.to_string(), expected::unsent(map.expected()));
        self.maps.insert(device.to_string(), map);
    }

    pub fn incident(&self, id: &str) -> Option<&IncidentRecord> {
        self.incidents.get(id)
    }

    pub fn incident_mut(&mut self, id: &str) -> Option<&mut IncidentRecord> {
        self.dirty.insert(id.to_string());
        self.incidents.get_mut(id)
    }

    /// Incidents in memory: every open one and the recent closed ones.
    pub fn incidents(&self) -> impl Iterator<Item = &IncidentRecord> {
        self.incidents.values()
    }

    /// Would-haves in memory, oldest first.
    pub fn would_haves(&self) -> impl DoubleEndedIterator<Item = &StoredWouldHave> {
        self.would_haves.iter()
    }

    pub fn would_have(&self, id: &str) -> Option<&StoredWouldHave> {
        self.would_haves.iter().find(|w| w.plan.id == id)
    }

    pub fn marks(&self) -> &BTreeMap<String, Mark> {
        &self.marks
    }

    /// How many marks, and how many missed records among them, an agent
    /// wrote since `since_ms`.
    pub fn agent_marks_since(&self, by: &str, since_ms: i64) -> (u64, u64) {
        let (mut all, mut miss) = (0, 0);
        for m in self.history.values().flatten() {
            if m.who == crate::model::Who::Agent && m.by == by && m.at_ms >= since_ms {
                all += 1;
                if m.is_miss_record() {
                    miss += 1;
                }
            }
        }
        (all, miss)
    }

    /// Every mark of a target, oldest first.
    pub fn mark_history(&self, target: &str) -> &[Mark] {
        self.history.get(target).map_or(&[], Vec::as_slice)
    }

    /// Store several marks with one open of the file; none is kept in
    /// memory unless the write went through.
    pub fn add_marks(&mut self, ms: Vec<Mark>) -> Result<(), String> {
        self.store.append_marks(&ms)?;
        for m in ms {
            self.keep_mark(m);
        }
        Ok(())
    }

    fn keep_mark(&mut self, m: Mark) {
        keep(&mut self.marks, &mut self.history, m);
    }

    /// Store a mark (the newest per target wins).
    pub fn add_mark(&mut self, m: Mark) -> Result<(), String> {
        // every mark is kept in the file (history); the effective one is the
        // newest, and an agent's never takes the place of Flynn's (FT-1363)
        self.store.append_mark(&m)?;
        self.keep_mark(m);
        Ok(())
    }

    fn keep_would_have(&mut self, mut w: StoredWouldHave) {
        // a device's ask for a person is never merged under a plan of Kora's
        // that makes none. Said on the copy stored second, so what was stored
        // before pairs as it did.
        let pair = crate::score::pair_key(&w);
        let apart = self.would_haves.iter().any(|o| {
            let (dev, kora) = match w.origin {
                Origin::Tentacle => (&w, o),
                Origin::Kora => (o, &w),
            };
            o.origin != w.origin
                && dev.plan.escalated
                && !kora.plan.escalated
                && crate::score::pair_key(o) == pair
        });
        if apart {
            w.plan.notes.push(crate::score::APART.to_string());
        }
        self.say_jobs(&mut w);
        // FT-1363: a new log line is a note, not a suggestion: on real
        // devices it is no longer stored (old rows stay on disk, out of the
        // counts). The lab keeps them: it scores novelty.
        if self.cfg.ns == crate::model::REAL && w.plan.playbook == crate::model::NOTE_PLAYBOOK {
            return;
        }
        // past the file's cap, or on a write error, the in-memory copy
        // still serves; the count shows in the health view
        if !matches!(self.store.append_would_have(&w), Ok(true)) {
            self.unwritten_would_haves = self.unwritten_would_haves.saturating_add(1);
        }
        self.would_haves.push_back(w);
        while self.would_haves.len() > RECENT_WOULD_HAVES {
            self.would_haves.pop_front();
        }
    }

    /// Write a newer form of a would-have under the same id; the last line
    /// for an id is the one read back.
    fn replace_would_have(&mut self, w: StoredWouldHave) {
        if !matches!(self.store.append_would_have(&w), Ok(true)) {
            self.unwritten_would_haves = self.unwritten_would_haves.saturating_add(1);
        }
        if let Some(old) = self.would_haves.iter_mut().find(|o| o.plan.id == w.plan.id) {
            *old = w;
        }
    }

    /// Store a would-have a Tentacle sent (its own local rules).
    pub fn take_tentacle_plan(&mut self, mut plan: WouldHave, now_ms: i64) {
        plan.trigger.time_ms = settings::not_ahead(plan.trigger.time_ms, now_ms);
        // only Kora judges the list of what should run (FT-1374)
        if plan.playbook == EXPECTED_PLAYBOOK || self.would_have(&plan.id).is_some() {
            return;
        }
        let w = StoredWouldHave {
            ns: self.cfg.ns.to_string(),
            on_row: false,
            on_row_of: None,
            seen: None,
            job_notes: Vec::new(),
            origin: Origin::Tentacle,
            received_ms: now_ms,
            before_ms: None,
            before_at_ms: None,
            incident: None,
            evidence: Vec::new(),
            plan,
        };
        if self.unwanted_copy(&w, now_ms) || self.probe_holds_copy(&w.plan) {
            return;
        }
        self.keep_plan(w, None);
    }

    /// List a would-have on an incident, once.
    fn list_plan(&mut self, incident: &str, would_have: String) {
        if let Some(r) = self.incidents.get_mut(incident)
            && !r.would_haves.contains(&would_have)
        {
            r.would_haves.push(would_have);
        }
    }

    /// Drop a would-have from memory, as the cap on recent ones does. For
    /// tests.
    #[doc(hidden)]
    pub fn forget_would_have(&mut self, id: &str) {
        self.would_haves.retain(|w| w.plan.id != id);
    }

    /// Set the mode of every would-have in memory. For tests: no playbook
    /// the starter pack ships runs in `enforce` or `ask`.
    #[doc(hidden)]
    pub fn set_would_have_modes(&mut self, mode: Mode) {
        for w in &mut self.would_haves {
            w.plan.mode = mode;
        }
    }

    /// Does this incident's playbook run for real (`enforce` or `ask`)? This
    /// no longer decides tickets: in warn mode none is opened either way.
    pub fn acting(&self, rec: &IncidentRecord) -> bool {
        rec.would_haves.iter().any(|id| {
            self.would_have(id)
                .is_some_and(|w| matches!(w.plan.mode, Mode::Enforce | Mode::Ask))
        })
    }

    /// Is this incident spoken for by a cross-device one? Only while that
    /// one is open: a member held open longer speaks for itself again.
    pub fn spoken_for(&self, r: &IncidentRecord) -> bool {
        r.kind == IncidentKind::Events
            && r.cross
                .as_deref()
                .and_then(|x| self.incidents.get(x))
                .is_some_and(IncidentRecord::is_open)
    }

    /// Warn mode: record that Kora WOULD have opened a ticket, once per
    /// problem (FT-1436), as an `open_ticket` would-have with the subject she
    /// would have used. Nothing is written to FlynnOS.
    pub fn record_open_ticket(&mut self, rec: &IncidentRecord, subject: &str, now_ms: i64) {
        if !self.wants_ticket(rec) {
            return;
        }
        if self.seen_again(rec, false, now_ms).is_some() {
            if self.grown.is_some() {
                self.refresh_row(rec, subject);
            }
            return;
        }
        let mut id = hash::id("wh-ticket-", &[&rec.id]);
        if self.would_have(&id).is_some() {
            id = hash::id("wh-ticket-", &[&rec.id, &now_ms.to_string()]);
        }
        let names = self.start_problem(rec, Some(id.clone()), now_ms);
        // a cross-device row lists every member: its device and unit
        let mut evidence = Self::evidence_of(rec);
        if rec.kind == IncidentKind::Cross {
            evidence.extend(self.member_lines(&rec.id, &names));
        }
        // a repeating app's row outlives its counts: example lines only (the
        // row's own counter says how many)
        let repeating = Self::is_repeating(rec);
        if repeating {
            evidence = rec.events.iter().map(|e| clean(&e.message, 300)).collect();
        }
        let device = rec.devices.first().cloned().unwrap_or_default();
        let plan = WouldHave {
            v: WOULD_HAVE_V,
            id,
            device,
            playbook: "open_ticket".into(),
            mode: Mode::Warn,
            at_ms: now_ms,
            key: rec.fingerprint.clone(),
            urgency: rec.urgency,
            explain: format!("Warn mode: Kora would have opened a ticket: {subject}"),
            trigger: Evidence {
                fingerprint: rec.cause.fingerprint.clone(),
                source: Source::Metrics,
                template: None,
                message: evidence
                    .first()
                    .filter(|_| repeating)
                    .unwrap_or(&rec.cause.message)
                    .clone(),
                time_ms: rec.last_ms,
                count: if repeating { 1 } else { rec.count },
                unit: None,
                container: None,
            },
            preconditions: Vec::new(),
            actions: vec![Step {
                verb: "open_ticket".into(),
                args: Vec::new(),
            }],
            expected: format!("a ticket \"{subject}\" exists"),
            attempt: 1,
            escalated: false,
            blocked: Vec::new(),
            notes: Vec::new(),
        };
        let w = StoredWouldHave {
            ns: self.cfg.ns.to_string(),
            on_row: false,
            on_row_of: None,
            seen: None,
            job_notes: Vec::new(),
            origin: Origin::Kora,
            received_ms: now_ms,
            before_ms: None,
            before_at_ms: None,
            incident: Some(rec.id.clone()),
            evidence,
            plan,
        };
        self.keep_would_have(w);
    }

    /// FT-1563: would Kora file a ticket for this incident? Warn mode
    /// records what this says and act mode files by it. Always for silence
    /// and for a Critical incident; else one of its plans (for a
    /// cross-device incident, or one of its members') must count.
    pub fn wants_ticket(&self, rec: &IncidentRecord) -> bool {
        let wants = |r: &IncidentRecord| {
            r.kind == IncidentKind::Silence
                || Self::is_clock(r)
                || r.severity == Severity::Critical
                || Self::is_repeating(r)
                || Self::is_flood(r)
                || r.would_haves.iter().any(|id| {
                    self.would_have(id)
                        .is_some_and(|w| self.plan_wants_ticket(&w.plan))
                })
        };
        wants(rec)
            || (rec.kind == IncidentKind::Cross
                && self
                    .incidents
                    .values()
                    .any(|r| r.cross.as_deref() == Some(rec.id.as_str()) && wants(r)))
    }

    /// An app's repeating errors ([`repeats`]): no playbook, yet a problem.
    pub fn is_repeating(rec: &IncidentRecord) -> bool {
        rec.fingerprint.starts_with(repeats::PREFIX)
    }

    /// A plan counts when its problem is still there (no check failed) and
    /// its playbook escalates to a ticket. A record-only plan counts, and so
    /// does a blocked one: that is when a person is needed.
    fn plan_wants_ticket(&self, p: &WouldHave) -> bool {
        !p.preconditions
            .iter()
            .any(|c| c.outcome == CheckOutcome::Failed)
            && self
                .planner
                .playbooks()
                .iter()
                .any(|b| b.id == p.playbook && b.escalate.iter().any(|s| s.verb == "ticket"))
    }

    /// FT-1564: the Tentacle says a collector runs again. Its stall is over:
    /// close the incident that holds nothing else and forget the plan's
    /// cooldown and tries.
    fn collector_recovered(&mut self, device: &str, collector: &str, now_ms: i64) {
        let stalled = format!("collector {collector} stalled");
        self.planner.resolved(
            "collector_stalled",
            device,
            &format!("collector={collector}"),
        );
        let mut crosses = Vec::new();
        for r in self.incidents.values_mut() {
            if r.kind == IncidentKind::Events
                && r.is_open()
                && r.devices.iter().any(|d| d == device)
                && !r.events.is_empty()
                && r.events.iter().all(|e| e.message.starts_with(&stalled))
            {
                r.closed_ms = Some(now_ms);
                crosses.extend(r.cross.clone());
                self.dirty.insert(r.id.clone());
            }
        }
        // a cross-device incident with no open member left is over too
        for x in crosses {
            let open = |r: &IncidentRecord| r.is_open() && r.cross.as_deref() == Some(x.as_str());
            if self.incidents.values().any(open) {
                continue;
            }
            if let Some(r) = self.incidents.get_mut(&x) {
                r.closed_ms = Some(now_ms);
                self.dirty.insert(x);
            }
        }
    }

    fn evidence_of(rec: &IncidentRecord) -> Vec<String> {
        rec.events
            .iter()
            .take(EVIDENCE_LINES)
            .map(|ie| {
                format!(
                    "{}x {}{}",
                    ie.count,
                    clean(&ie.message, 300),
                    ie.node
                        .as_deref()
                        .map(|n| format!(" [{n}]"))
                        .unwrap_or_default()
                )
            })
            .collect()
    }

    /// Run one event through the planner and the incident engine. `now_ms`
    /// is the planner's clock (receive time for real devices, the event's
    /// own time in a replay).
    pub fn process(&mut self, e: &Event, now_ms: i64) -> Outcome {
        // kept from before the clamp below, for what came late (FT-1785)
        let before = self.made.replace(condition::Made::of(e));
        let mut out = self.process_made(e, now_ms);
        out.touched.extend(self.note_count(e, now_ms));
        self.made = before;
        out
    }

    fn process_made(&mut self, e: &Event, now_ms: i64) -> Outcome {
        let time_ms = settings::not_ahead(e.time_ms, now_ms);
        let held;
        // only Kora says that an expected item is missing (FT-1374)
        let e = if time_ms == e.time_ms && !e.fields.contains_key(FIELD_EXPECTED) {
            e
        } else {
            let mut own = Event {
                time_ms,
                ..e.clone()
            };
            own.fields.remove(FIELD_EXPECTED);
            held = own;
            &held
        };
        self.note_scope(e);
        if let Some(out) = self.probe_gate(e, now_ms) {
            return out;
        }
        if e.source == Source::App && e.field("sample") == Some("supervisor") {
            return self.supervisor_sample(e, now_ms);
        }
        if condition::is_posture_sample(e) {
            return self.posture_sample(e, now_ms);
        }
        if let Some((playbook, subject)) = condition::standing_of(e) {
            if playbook == condition::POSTURE && self.is_accepted(&e.device, subject) {
                return Outcome::default();
            }
            if playbook == condition::UPDATES && condition::is_update_list(e) {
                self.listed.insert(e.device.clone(), now_ms);
            }
            return self.condition(e, playbook, subject, now_ms);
        }
        self.standing_cleared(e, now_ms);
        if let Some((condition, subject)) = Self::condition_of(e) {
            return self.condition(e, condition, subject, now_ms);
        }
        if let Some(c) = recovered_collector(e) {
            self.collector_recovered(&e.device, c, now_ms);
            return Outcome::default();
        }
        // a refused sudo, unless another playbook has something to say about
        // the line (a refused command can itself be news)
        if let Some(denial) = sudo::denial(e) {
            let asked = e.clone().with_field("sudo_user", "x");
            let others = self.planner.matching(&asked, &PlanContext::default());
            if others
                .iter()
                .all(|m| *m == sudo::SUDO || OBSERVE_ONLY_CLASSES.contains(m))
            {
                return self.sudo_denied(e, denial, now_ms);
            }
        }
        let mut out = Outcome::default();
        let map = self.maps.get(&e.device).unwrap_or(&self.empty);
        let ctx = PlanContext {
            now_ms,
            roles: map.roles_for(e),
            device_roles: map.all_roles(),
            units: self.units_of(&e.device, now_ms),
            // the answers the device's own Tentacle gave, while fresh
            checks: decode_checks(e.field(FIELD_CHECKS), now_ms),
            ..PlanContext::default()
        };
        let matching: Vec<String> = self
            .planner
            .matching(e, &ctx)
            .into_iter()
            .map(str::to_string)
            .collect();
        let counted = self.recall_tries(e, &matching, now_ms);
        let mut planned = self.planner.plan(e, &ctx);
        self.note_tries(&counted, &mut planned, now_ms);
        let map = self.maps.get(&e.device).unwrap_or(&self.empty);
        // FT-1356: a failed run of our own updater is only a record. The
        // count of runs in a row is what may raise an incident.
        if own_updater_failure(e) {
            self.note_updater_run(e, now_ms, &mut out);
            self.count_suppressed(e, &planned.suppressed, None, now_ms);
            for plan in planned.plans {
                out.plans.push(plan.id.clone());
                let w = StoredWouldHave {
                    ns: self.cfg.ns.to_string(),
                    on_row: false,
                    on_row_of: None,
                    seen: None,
                    job_notes: Vec::new(),
                    origin: Origin::Kora,
                    received_ms: now_ms,
                    before_ms: None,
                    before_at_ms: None,
                    incident: None,
                    evidence: Vec::new(),
                    plan,
                };
                self.keep_plan(w, e.field("unit_scope"));
            }
            return out;
        }
        // chatter is stored raw and goes no further
        if matching.is_empty() && e.severity < Severity::Error {
            return out;
        }
        // an error line no playbook explains is not an incident of its own
        // (FT-1360): it joins an open incident it belongs to, else it is
        // counted in the device's "unexplained errors" digest. Notes (a
        // playbook that only records, like new_template) are not problems and
        // are counted there too.
        let notes_only = !matching.is_empty()
            && matching
                .iter()
                .all(|m| OBSERVE_ONLY_CLASSES.contains(&m.as_str()));
        if notes_only || (matching.is_empty() && !Self::joins_open(&self.grouper, map, e)) {
            let notice = self.digest.note(e, now_ms);
            self.digest_dirty = true;
            self.count_suppressed(e, &planned.suppressed, None, now_ms);
            for plan in planned.plans {
                out.plans.push(plan.id.clone());
                let w = StoredWouldHave {
                    ns: self.cfg.ns.to_string(),
                    on_row: false,
                    on_row_of: None,
                    seen: None,
                    job_notes: Vec::new(),
                    origin: Origin::Kora,
                    received_ms: now_ms,
                    before_ms: None,
                    before_at_ms: None,
                    incident: None,
                    evidence: Vec::new(),
                    plan,
                };
                self.keep_plan(w, e.field("unit_scope"));
            }
            if notice != Notice::None {
                self.record_critical_notice(e, notice, now_ms);
            }
            // one that keeps coming back is said once, for the app (FT-1850)
            out.touched.extend(self.note_app_error(e, now_ms));
            return out;
        }
        let core = self.grouper.ingest(map, e).clone();
        let core_id = core.id.clone();
        let fingerprint = format!("dev:{}:{}", e.device, core.cause.fingerprint);
        // the id of the record: the grouper's own, or the older closed one
        // of the same problem when it came back
        let mut reopened = false;
        let id = match self.alias.get(&core_id) {
            Some(a) => a.id.clone(),
            None if self.incidents.contains_key(&core_id) => core_id.clone(),
            None => {
                let old = self.earlier(&core_id, &fingerprint, e, &matching);
                match old {
                    Some(old_id) => {
                        if self.alias.len() >= MAX_ALIASES {
                            self.alias.clear();
                        }
                        let (base_count, base_events) = self
                            .incidents
                            .get(&old_id)
                            .map(|r| (r.count, r.events.clone()))
                            .unwrap_or_default();
                        self.alias.insert(
                            core_id.clone(),
                            Alias {
                                id: old_id.clone(),
                                base_count,
                                base_events,
                            },
                        );
                        reopened = self.incidents.get(&old_id).is_some_and(|r| !r.is_open());
                        old_id
                    }
                    None => core_id.clone(),
                }
            }
        };
        let (base_count, base_events) = self
            .alias
            .get(&core_id)
            .map(|a| (a.base_count, a.base_events.clone()))
            .unwrap_or_default();
        let rec = self
            .incidents
            .entry(id.clone())
            .or_insert_with(|| IncidentRecord {
                id: id.clone(),
                fingerprint: fingerprint.clone(),
                kind: IncidentKind::Events,
                devices: vec![e.device.clone()],
                title: String::new(),
                urgency: Urgency::Low,
                severity: core.severity,
                opened_ms: core.opened_ms,
                last_ms: core.last_ms,
                closed_ms: None,
                count: 0,
                cause: core.cause.clone(),
                events: Vec::new(),
                playbooks: Vec::new(),
                would_haves: Vec::new(),
                cross: None,
                ticket: None,
                alerted_ms: None,
                reopens: 0,
                returned_ms: Vec::new(),
                unheard: Default::default(),
                units: Default::default(),
            });
        if reopened {
            // it starts again with the weight of this occurrence, not the
            // worst it ever had
            rec.urgency = Urgency::Low;
            rec.alerted_ms = None;
            // and on its own: the cross incident it was once part of is over
            // for it, unless it joins one again below
            rec.cross = None;
        }
        rec.opened_ms = if base_count > 0 {
            rec.opened_ms.min(core.opened_ms)
        } else {
            core.opened_ms
        };
        rec.last_ms = core.last_ms;
        rec.count = base_count.saturating_add(core.count);
        // an incident held open keeps the worst it had; one that came back
        // starts with the weight of this occurrence
        rec.severity = if reopened {
            core.severity
        } else {
            rec.severity.max(core.severity)
        };
        rec.cause = core.cause.clone();
        let mut events = core.events.clone();
        for old in base_events {
            if events.len() >= MAX_REOPENED_EVENTS {
                break;
            }
            if !events.iter().any(|x| x.fingerprint == old.fingerprint) {
                events.push(old);
            }
        }
        rec.events = events;
        if let Some(unit) = &e.unit {
            rec.units.insert(e.fingerprint.clone(), unit.clone());
        }
        let was_closed = rec.closed_ms.take().is_some();
        // one closed by something else while the grouper still held it is
        // back too
        if was_closed {
            rec.came_back(now_ms);
        }
        for p in &matching {
            if !rec.playbooks.contains(p) {
                rec.playbooks.push(p.clone());
            }
        }
        let mut urg = rec.urgency.max(sev_urgency(core.severity));
        for p in &planned.plans {
            urg = urg.max(p.urgency);
        }
        rec.urgency = urg;
        let cause = core.cause.suspect.as_deref().map_or_else(
            || clean(&core.cause.message, 120),
            |s| format!("{s} (suspected): {}", clean(&core.cause.message, 100)),
        );
        rec.title = format!("{}: {cause}", e.device);
        let evidence = Self::evidence_of(rec);
        out.touched.push(id.clone());
        self.dirty.insert(id.clone());
        self.note_own(&id, e, &matching, was_closed);
        for plan in planned.plans {
            out.plans.push(plan.id.clone());
            let w = StoredWouldHave {
                ns: self.cfg.ns.to_string(),
                on_row: false,
                on_row_of: None,
                seen: None,
                job_notes: Vec::new(),
                origin: Origin::Kora,
                received_ms: now_ms,
                before_ms: None,
                before_at_ms: None,
                incident: Some(id.clone()),
                evidence: evidence.clone(),
                plan,
            };
            let row = self.keep_plan(w, e.field("unit_scope"));
            self.list_plan(&id, row);
        }
        self.count_suppressed(e, &planned.suppressed, Some(&id), now_ms);
        // the same problem on several devices at once
        for class in &matching {
            let own = self.incidents.get(&id).map_or(Urgency::Low, |r| r.urgency);
            if let Some(x) = self.cross_note(class, &e.device, e.time_ms, e.severity, own) {
                if let Some(r) = self.incidents.get_mut(&id) {
                    r.cross = Some(x.clone());
                }
                if !out.touched.contains(&x) {
                    out.touched.push(x);
                }
            }
        }
        out
    }

    /// A Critical line no playbook explains is news the first time and when
    /// it returns after a quiet spell: Kora would have opened a ticket for it
    /// (warn mode: recorded, nothing written), never one per line.
    fn record_critical_notice(&mut self, e: &Event, notice: Notice, now_ms: i64) {
        let kind = match notice {
            Notice::First => "first seen",
            _ => "back after a quiet spell",
        };
        let subject = format!(
            "Kora: {}: critical line no playbook explains ({kind}): {}",
            e.device,
            clean(&e.message, 120)
        );
        let id = hash::id(
            "wh-ticket-",
            &[&e.device, &e.fingerprint, kind, &e.time_ms.to_string()],
        );
        if self.would_have(&id).is_some() {
            return;
        }
        let plan = WouldHave {
            v: WOULD_HAVE_V,
            id,
            device: e.device.clone(),
            playbook: "open_ticket".into(),
            mode: Mode::Warn,
            at_ms: now_ms,
            key: format!("unexplained:{}:{}", e.device, e.fingerprint),
            urgency: Urgency::High,
            explain: format!("Warn mode: Kora would have opened a ticket: {subject}"),
            trigger: Evidence {
                fingerprint: e.fingerprint.clone(),
                source: e.source,
                template: None,
                message: clean(&e.message, 300),
                time_ms: e.time_ms,
                count: e.count,
                unit: e.unit.clone(),
                container: e.container.clone(),
            },
            preconditions: Vec::new(),
            actions: vec![Step {
                verb: "open_ticket".into(),
                args: Vec::new(),
            }],
            expected: format!("a ticket \"{subject}\" exists"),
            attempt: 1,
            escalated: false,
            blocked: Vec::new(),
            notes: Vec::new(),
        };
        self.keep_would_have(StoredWouldHave {
            ns: self.cfg.ns.to_string(),
            on_row: false,
            on_row_of: None,
            seen: None,
            job_notes: Vec::new(),
            origin: Origin::Kora,
            received_ms: now_ms,
            before_ms: None,
            before_at_ms: None,
            incident: None,
            evidence: Vec::new(),
            plan,
        });
    }

    /// Would the grouper put this event into an incident that is open now
    /// (the same device, within the window, the same line or a related
    /// node)? Mirrors the grouper's own test, without changing it.
    fn joins_open(grouper: &IncidentGrouper, map: &DependencyMap, e: &Event) -> bool {
        let node = map.node_for(e).map(str::to_string);
        grouper.open().iter().any(|inc| {
            inc.device == e.device
                && e.time_ms.saturating_sub(inc.last_ms) <= grouper.window_ms
                && inc.last_ms.saturating_sub(e.time_ms) <= grouper.window_ms
                && inc.events.iter().any(|ie| {
                    ie.fingerprint == e.fingerprint
                        || match (&node, &ie.node) {
                            (Some(a), Some(b)) => map.related(a, b),
                            _ => false,
                        }
                })
        })
    }

    /// How long an events incident stays open while quiet: the window, or
    /// longer when one of its playbooks says so (`incident = "group by ...
    /// for 1d"`).
    fn hold_ms(&self, playbooks: &[String]) -> i64 {
        self.planner
            .playbooks()
            .iter()
            .filter(|p| playbooks.contains(&p.id))
            .filter_map(|p| p.incident.as_ref().map(|r| r.window.ms()))
            .fold(self.cfg.window_ms, i64::max)
    }

    /// The record a new grouper incident carries on: the same line's closed
    /// incident that came back, or one still held open that the grouper no
    /// longer knows (after a restart, or inside a playbook's longer window,
    /// for the same value of its field).
    fn earlier(
        &self,
        core_id: &str,
        fingerprint: &str,
        e: &Event,
        matching: &[String],
    ) -> Option<String> {
        let grouped: BTreeSet<&str> = self
            .grouper
            .open()
            .iter()
            .filter(|i| i.id != core_id)
            .map(|i| {
                self.alias
                    .get(&i.id)
                    .map_or(i.id.as_str(), |a| a.id.as_str())
            })
            .collect();
        let same_field = |r: &IncidentRecord| {
            let quiet = e.time_ms.saturating_sub(r.last_ms);
            self.planner.playbooks().iter().any(|p| {
                matching.contains(&p.id)
                    && p.incident
                        .as_ref()
                        .is_some_and(|i| e.field(&i.field).is_some() && quiet <= i.window.ms())
                    && r.would_haves
                        .iter()
                        .filter_map(|id| self.would_have(id))
                        .any(|w| w.plan.playbook == p.id && w.plan.key == plan_key(p, e))
            })
        };
        self.incidents
            .values()
            .filter(|r| r.kind == IncidentKind::Events && r.devices.contains(&e.device))
            .filter(|r| {
                if !r.is_open() {
                    return r.fingerprint == fingerprint;
                }
                !grouped.contains(r.id.as_str())
                    && r.fingerprint.starts_with("dev:")
                    && ((r.fingerprint == fingerprint
                        && e.time_ms.saturating_sub(r.last_ms) <= self.hold_ms(&r.playbooks))
                        || same_field(r))
            })
            .max_by(|a, b| {
                (a.is_open(), a.closed_ms)
                    .cmp(&(b.is_open(), b.closed_ms))
                    .then(a.id.cmp(&b.id))
            })
            .map(|r| r.id.clone())
    }

    /// The unexplained-errors digest (FT-1360).
    pub fn digest(&self) -> &Digest {
        &self.digest
    }

    /// Open incidents made before the digest existed: error lines no
    /// playbook explained. They move into the digest (counts, first and last
    /// seen, sample) and close, once, so old noise does not stay open.
    /// Returns how many were retired.
    pub fn retire_unexplained(&mut self, now_ms: i64) -> usize {
        let ids: Vec<String> = self
            .incidents
            .values()
            .filter(|r| {
                r.kind == IncidentKind::Events
                    && r.is_open()
                    // no playbook, or only notes (a playbook that just records):
                    // neither is a problem, so the template, count and sample
                    // go to the digest
                    && r.playbooks.iter().all(|p| OBSERVE_ONLY_CLASSES.contains(&p.as_str()))
                    && r.cross.is_none()
                    && r.fingerprint.starts_with("dev:")
            })
            .map(|r| r.id.clone())
            .collect();
        for id in &ids {
            let Some(r) = self.incidents.get_mut(id) else {
                continue;
            };
            let device = r.devices.first().cloned().unwrap_or_default();
            // an event does not keep its own severity in an incident: the
            // cause's line gets the incident's, any other line is at least
            // Error. A Critical incident of several lines marks them all, so
            // a Critical line is never lost.
            let many = r.events.len() > 1;
            if r.events.is_empty() {
                self.digest.note_row(
                    &device,
                    &r.cause.fingerprint,
                    &clean(&r.cause.message, crate::digest::SAMPLE_CHARS),
                    r.severity,
                    r.count.max(1),
                    r.opened_ms
                        .min(now_ms.saturating_add(crate::digest::CLOCK_SLACK_MS)),
                    r.last_ms
                        .min(now_ms.saturating_add(crate::digest::CLOCK_SLACK_MS)),
                );
            }
            for ie in &r.events {
                let sev = if !many
                    || r.severity == Severity::Critical
                    || ie.fingerprint == r.cause.fingerprint
                {
                    r.severity
                } else {
                    Severity::Error
                };
                self.digest.note_row(
                    &device,
                    &ie.fingerprint,
                    &clean(&ie.message, crate::digest::SAMPLE_CHARS),
                    sev,
                    ie.count.max(1),
                    ie.first_ms
                        .min(now_ms.saturating_add(crate::digest::CLOCK_SLACK_MS)),
                    ie.last_ms
                        .min(now_ms.saturating_add(crate::digest::CLOCK_SLACK_MS)),
                );
            }
            r.closed_ms = Some(now_ms);
            self.dirty.insert(id.clone());
        }
        if !ids.is_empty() {
            self.digest_dirty = true;
        }
        ids.len()
    }

    /// Note `class` (a playbook id) on `device` at `t`; returns the open
    /// cross-device incident it belongs to, if there is one now.
    fn cross_note(
        &mut self,
        class: &str,
        device: &str,
        t: i64,
        sev: Severity,
        own: Urgency,
    ) -> Option<String> {
        let window = self.cfg.window_ms;
        let min = self.cfg.cross_min_devices.max(2);
        let track = self.cross.entry(class.to_string()).or_default();
        track.devices.insert(device.to_string(), t);
        let newest = track.devices.values().copied().max().unwrap_or(t);
        track.devices.retain(|_, last| newest - *last <= window);
        let n = track.devices.len();
        let devices: Vec<String> = track.devices.keys().cloned().collect();
        if let Some(x) = track.open.clone()
            && self.incidents.get(&x).is_some_and(IncidentRecord::is_open)
        {
            let (title, _) = cross_title(class, n.max(1));
            if let Some(r) = self.incidents.get_mut(&x) {
                for d in &devices {
                    if !r.devices.contains(d) {
                        r.devices.push(d.clone());
                    }
                }
                r.last_ms = r.last_ms.max(t);
                r.count = r.count.saturating_add(1);
                r.severity = r.severity.max(sev);
                r.urgency = r.urgency.max(cross_urgency(class, own));
                r.title = cross_title(class, r.devices.len()).0;
                let _ = title;
            }
            self.dirty.insert(x.clone());
            return Some(x);
        }
        if n < min {
            return None;
        }
        // (`track` is looked up again below: the members are read in between)
        let first = track.devices.values().copied().min().unwrap_or(t);
        let id = hash::id("xinc-", &[class, &first.to_string()]);
        let (title, suspect) = cross_title(class, n);
        // one ticket for each set of devices and problems, not one per class
        let members: Vec<&IncidentRecord> = self
            .incidents
            .values()
            .filter(|r| joins_cross(r, class, &devices))
            .collect();
        let set = self.set_problem(class, &members);
        // as urgent as its most urgent member: one of them may have no row
        // of its own yet, and this one must then be worth one
        let urgency = members
            .iter()
            .map(|r| r.urgency)
            .fold(cross_urgency(class, own), Urgency::max);
        let fp = format!("cross:{class}:{}", hash::id("", &[&set]));
        let rec = IncidentRecord {
            id: id.clone(),
            fingerprint: fp.clone(),
            kind: IncidentKind::Cross,
            devices: devices.clone(),
            title: title.clone(),
            urgency,
            severity: sev,
            opened_ms: first,
            last_ms: t,
            closed_ms: None,
            count: n as u64,
            cause: Cause {
                fingerprint: fp,
                node: None,
                message: title,
                suspect,
            },
            events: Vec::new(),
            playbooks: vec![class.to_string()],
            would_haves: Vec::new(),
            cross: None,
            ticket: None,
            alerted_ms: None,
            reopens: 0,
            returned_ms: Vec::new(),
            unheard: Default::default(),
            units: Default::default(),
        };
        self.cross.entry(class.to_string()).or_default().open = Some(id.clone());
        // the per-device incidents of this class join it
        for r in self.incidents.values_mut() {
            if joins_cross(r, class, &devices) {
                r.cross = Some(id.clone());
                self.dirty.insert(r.id.clone());
            }
        }
        self.incidents.insert(id.clone(), rec);
        self.dirty.insert(id.clone());
        Some(id)
    }

    /// A device's Tentacle went quiet: open a silence incident (once) and
    /// plan with the heartbeat playbook. A sleepy device (a laptop that
    /// sleeps or leaves home) gets a high, not urgent, incident and no plan:
    /// its silence is a ticket only, and the heartbeat playbook is written
    /// for Linux boxes. Returns the incident id when one was opened now.
    pub fn open_silence(
        &mut self,
        device: &str,
        now_ms: i64,
        last_ms: i64,
        interval_ms: i64,
        sleepy: bool,
    ) -> Option<String> {
        if self.incidents.values().any(|r| {
            r.kind == IncidentKind::Silence && r.is_open() && r.devices.iter().any(|d| d == device)
        }) {
            return None;
        }
        let quiet_s = (now_ms.saturating_sub(last_ms).max(0) / 1000).to_string();
        let mut e = silence_event(device, now_ms)
            .with_field("quiet_s", quiet_s.clone())
            .with_field("interval_s", (interval_ms / 1000).to_string());
        // planned work since the last heartbeat did not bring the device
        // back: the caller waited for it (FT-1678)
        let after_work = self.windows.iter().any(|w| {
            w.device == device
                && w.end_ms > last_ms
                && w.start_ms <= now_ms
                && w.explains(SILENCE_PLAYBOOK, &e)
        });
        if after_work {
            e = e.with_field(kora_core::planned::FIELD_AFTER_WINDOW, "yes");
        }
        let ctx = PlanContext {
            now_ms,
            units: self.units_of(device, now_ms),
            ..PlanContext::default()
        };
        let plans = if sleepy {
            Vec::new()
        } else {
            self.planner.plan(&e, &ctx).plans
        };
        let id = hash::id("sinc-", &[device, &now_ms.to_string()]);
        let quiet_min = now_ms.saturating_sub(last_ms).max(0) / 60_000;
        let title = if sleepy {
            format!(
                "{device}: not seen for {} days (a sleepy device)",
                quiet_min / (24 * 60)
            )
        } else {
            format!("{device}: Tentacle silent, no heartbeat for {quiet_min}m")
        };
        let mut rec = IncidentRecord {
            id: id.clone(),
            fingerprint: format!("silence:{device}"),
            kind: IncidentKind::Silence,
            devices: vec![device.to_string()],
            title: title.clone(),
            urgency: if sleepy {
                Urgency::High
            } else {
                Urgency::Urgent
            },
            severity: Severity::Critical,
            opened_ms: now_ms,
            last_ms: now_ms,
            closed_ms: None,
            count: 1,
            cause: Cause {
                fingerprint: e.fingerprint.clone(),
                node: None,
                message: title.clone(),
                suspect: None,
            },
            events: Vec::new(),
            playbooks: vec![SILENCE_PLAYBOOK.to_string()],
            would_haves: Vec::new(),
            cross: None,
            ticket: None,
            alerted_ms: None,
            reopens: 0,
            returned_ms: Vec::new(),
            unheard: Default::default(),
            units: Default::default(),
        };
        let mut evidence = vec![format!(
            "last heartbeat {quiet_s}s ago, every {}s expected",
            interval_ms / 1000
        )];
        if after_work {
            evidence.push("still silent after waiting for planned work".into());
        }
        for plan in plans {
            rec.would_haves.push(plan.id.clone());
            let w = StoredWouldHave {
                ns: self.cfg.ns.to_string(),
                on_row: false,
                on_row_of: None,
                seen: None,
                job_notes: Vec::new(),
                origin: Origin::Kora,
                received_ms: now_ms,
                before_ms: None,
                before_at_ms: None,
                incident: Some(id.clone()),
                evidence: evidence.clone(),
                plan,
            };
            self.keep_would_have(w);
        }
        self.incidents.insert(id.clone(), rec);
        self.dirty.insert(id.clone());
        Some(id)
    }

    /// Kora's own trouble (for example the raw store over its daily cap):
    /// one incident under the fingerprint `kora:<what>`, opened unless one
    /// is open already. It is critical (so it gets a ticket) and not urgent
    /// (no phone alert), and closes once quiet for a window like any events
    /// incident. Returns the id when one was opened now.
    pub fn open_self(&mut self, what: &str, title: &str, now_ms: i64) -> Option<String> {
        let fingerprint = format!("kora:{what}");
        if self
            .incidents
            .values()
            .any(|r| r.fingerprint == fingerprint && r.is_open())
        {
            return None;
        }
        let id = hash::id("kinc-", &[&fingerprint, &now_ms.to_string()]);
        let rec = IncidentRecord {
            id: id.clone(),
            fingerprint: fingerprint.clone(),
            kind: IncidentKind::Events,
            devices: vec![SELF_DEVICE.to_string()],
            title: title.to_string(),
            urgency: Urgency::High,
            severity: Severity::Critical,
            opened_ms: now_ms,
            last_ms: now_ms,
            closed_ms: None,
            count: 1,
            cause: Cause {
                fingerprint,
                node: None,
                message: title.to_string(),
                suspect: Some("Kora on ARCADE".into()),
            },
            events: Vec::new(),
            playbooks: Vec::new(),
            would_haves: Vec::new(),
            cross: None,
            ticket: None,
            alerted_ms: None,
            reopens: 0,
            returned_ms: Vec::new(),
            unheard: Default::default(),
            units: Default::default(),
        };
        self.incidents.insert(id.clone(), rec);
        self.dirty.insert(id.clone());
        Some(id)
    }

    /// Follow the fleet updater's runs by what systemd (PID 1) writes about
    /// its unit: [`UPDATER_FAILS`] failed runs in a row raise one incident,
    /// a release whose files do not check out raises one at once, and a run
    /// that ends well closes them and starts the count again. The unit's own
    /// output is in another journal namespace, so it is not used; neither is
    /// the unit poll, which repeats the journal's line and sees "left the
    /// failed state" as soon as the next run only starts.
    fn note_updater_run(&mut self, e: &Event, now_ms: i64, out: &mut Outcome) {
        if e.field("seen_by") == Some("systemctl")
            || e.field("unit_scope").is_some_and(|s| s != "system")
        {
            return;
        }
        let msg = e.message.as_str();
        let device = e.device.clone();
        let failing = format!("updater:{device}");
        let refused = format!("updater-refused:{device}");
        if msg.contains("Deactivated successfully") || msg.starts_with("Finished ") {
            self.updater.remove(&device);
            for r in self.incidents.values_mut() {
                if r.is_open() && (r.fingerprint == failing || r.fingerprint == refused) {
                    r.closed_ms = Some(now_ms);
                    r.last_ms = now_ms;
                    self.dirty.insert(r.id.clone());
                }
            }
            return;
        }
        let bad_files = msg.contains("Main process exited")
            && msg.contains(&format!("status={FLEET_EXIT_BAD_FILES}/"));
        let failed = msg.contains("Failed with result");
        if !bad_files && !failed {
            return;
        }
        let runs = self.updater.entry(device.clone()).or_default();
        if bad_files {
            if runs.told_refused {
                return;
            }
            runs.told_refused = true;
            out.touched.extend(self.open_updater(
                &refused,
                &format!(
                    "{device}: the fleet updater refused a release, its files do not check out"
                ),
                e,
                now_ms,
            ));
            return;
        }
        // runs far apart were not "in a row": a good run between them was
        // not seen
        if e.time_ms.saturating_sub(runs.last_fail_ms) > UPDATER_GAP_MS {
            runs.failed = 0;
        }
        runs.failed = runs.failed.saturating_add(1);
        runs.last_fail_ms = e.time_ms;
        if runs.failed >= UPDATER_FAILS && !runs.told_failing && !runs.told_refused {
            runs.told_failing = true;
            out.touched.extend(self.open_updater(
                &failing,
                &format!(
                    "{device}: the fleet updater keeps failing ({UPDATER_FAILS} runs in a row)"
                ),
                e,
                now_ms,
            ));
        }
    }

    /// One updater incident: it gets a ticket (in warn mode, the would-be
    /// one), no playbook and so no step, and stays open until a good run.
    /// None when one is open already.
    fn open_updater(
        &mut self,
        fingerprint: &str,
        title: &str,
        e: &Event,
        now_ms: i64,
    ) -> Option<String> {
        if self
            .incidents
            .values()
            .any(|r| r.fingerprint == fingerprint && r.is_open())
        {
            return None;
        }
        let id = hash::id("uinc-", &[fingerprint, &now_ms.to_string()]);
        let rec = IncidentRecord {
            id: id.clone(),
            fingerprint: fingerprint.to_string(),
            kind: IncidentKind::Events,
            devices: vec![e.device.clone()],
            title: title.to_string(),
            urgency: Urgency::High,
            severity: Severity::Critical,
            opened_ms: now_ms,
            last_ms: now_ms,
            closed_ms: None,
            count: 1,
            cause: Cause {
                fingerprint: fingerprint.to_string(),
                node: None,
                message: clean(&e.message, 300),
                suspect: Some(
                    "see journalctl --namespace=flynnos for flynnos-tentacle-fleet".into(),
                ),
            },
            events: Vec::new(),
            playbooks: Vec::new(),
            would_haves: Vec::new(),
            cross: None,
            ticket: None,
            alerted_ms: None,
            reopens: 0,
            returned_ms: Vec::new(),
            unheard: Default::default(),
            units: Default::default(),
        };
        self.incidents.insert(id.clone(), rec);
        self.dirty.insert(id.clone());
        Some(id)
    }

    /// The device sent a heartbeat again: close its silence incident.
    pub fn close_silence(&mut self, device: &str, now_ms: i64) -> Option<String> {
        let id = self
            .incidents
            .values()
            .find(|r| {
                r.kind == IncidentKind::Silence
                    && r.is_open()
                    && r.devices.iter().any(|d| d == device)
            })?
            .id
            .clone();
        let fp =
            Event::new(device, Source::App, 0, Severity::Critical, SILENCE_MESSAGE).fingerprint;
        self.planner.resolved(SILENCE_PLAYBOOK, device, &fp);
        if let Some(r) = self.incidents.get_mut(&id) {
            r.closed_ms = Some(now_ms);
            r.last_ms = now_ms;
        }
        self.dirty.insert(id.clone());
        Some(id)
    }

    /// The problem of incident `id` is over: forget the planner's tries.
    fn forget_tries(&mut self, id: &str) {
        let folded = self.folded_tries(id);
        let keys: Vec<(String, String, String)> = self
            .would_haves
            .iter()
            .filter(|w| w.incident.as_deref() == Some(id))
            .map(|w| {
                (
                    w.plan.playbook.clone(),
                    w.plan.device.clone(),
                    w.plan.key.clone(),
                )
            })
            .chain(folded)
            .collect();
        for (pb, device, key) in keys {
            self.planner.resolved(&pb, &device, &key);
        }
    }

    /// Close incidents that have been quiet for a whole window, and forget
    /// the planner's tries for their keys. Returns the closed ids.
    pub fn close_stale(&mut self, now_ms: i64) -> Vec<String> {
        let mut closed = Vec::new();
        self.retire_unexplained(now_ms);
        self.close_quiet_repeats(now_ms);
        self.close_quiet_floods(now_ms);
        for core in self.grouper.close_stale(now_ms) {
            let rid = self
                .alias
                .remove(&core.id)
                .map_or_else(|| core.id.clone(), |a| a.id);
            let held = self.incidents.get(&rid).is_some_and(|r| {
                now_ms.saturating_sub(r.last_ms) <= self.hold_ms(&r.playbooks)
                    && self.hold_ms(&r.playbooks) > self.cfg.window_ms
            });
            if let Some(r) = self.incidents.get_mut(&rid)
                && r.is_open()
                && !held
            {
                r.closed_ms = Some(now_ms);
                closed.push(rid);
            }
        }
        let window = self.cfg.window_ms;
        let holds: BTreeMap<String, i64> = self
            .incidents
            .values()
            .filter(|r| r.is_open() && r.kind == IncidentKind::Events)
            .map(|r| (r.id.clone(), self.hold_ms(&r.playbooks)))
            .collect();
        for r in self.incidents.values_mut() {
            if r.kind == IncidentKind::Cross
                && r.is_open()
                && now_ms.saturating_sub(r.last_ms) > window
            {
                r.closed_ms = Some(now_ms);
                closed.push(r.id.clone());
            }
            // an events incident no grouper holds (after a restart) closes too
            // (not an updater incident: only a good run closes that)
            if r.kind == IncidentKind::Events
                && r.is_open()
                // a condition ends when the device says so, not by quiet
                && !r.fingerprint.starts_with(condition::PREFIX)
                && !r.fingerprint.starts_with("updater")
                // ends after a day without the error
                && !Self::is_repeating(r)
                // and these after hours without the flood
                && !Self::is_flood(r)
                && now_ms.saturating_sub(r.last_ms) > holds.get(&r.id).copied().unwrap_or(window)
            {
                r.closed_ms = Some(now_ms);
                closed.push(r.id.clone());
            }
        }
        closed.sort();
        closed.dedup();
        for id in &closed {
            self.forget_tries(id);
            self.dirty.insert(id.clone());
        }
        // keep memory bounded: drop the oldest closed incidents
        let closed_ids: Vec<(i64, String)> = self
            .incidents
            .values()
            .filter(|r| !r.is_open())
            .map(|r| (r.closed_ms.unwrap_or(0), r.id.clone()))
            .collect();
        if closed_ids.len() > RECENT_CLOSED {
            let mut v = closed_ids;
            v.sort();
            let drop = v.len() - RECENT_CLOSED;
            for (_, id) in v.into_iter().take(drop) {
                if !self.dirty.contains(&id) {
                    self.keep_returns(&id);
                    self.incidents.remove(&id);
                }
            }
        }
        closed
    }

    /// Keep when `id` came back, apart from the incident itself.
    fn keep_returns(&mut self, id: &str) {
        let Some(new) = self.incidents.get(id).map(|r| r.returned_ms.clone()) else {
            return;
        };
        merge_returns(&mut self.returns, id, &new);
    }

    /// When the incident `id` came back, oldest first, also when it has left
    /// memory.
    pub fn returns_of(&self, id: &str) -> Vec<i64> {
        let mut out = self.returns.get(id).cloned().unwrap_or_default();
        if let Some(r) = self.incidents.get(id) {
            out.extend(&r.returned_ms);
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Drop an incident from memory, as the cap on closed ones does. For
    /// tests.
    #[doc(hidden)]
    pub fn forget_incident(&mut self, id: &str) {
        self.incidents.remove(id);
    }

    /// Write changed incidents and the planner state.
    pub fn flush(&mut self) -> Result<(), String> {
        let ids: Vec<String> = std::mem::take(&mut self.dirty).into_iter().collect();
        for id in &ids {
            self.keep_returns(id);
        }
        // bounded: only those of a suggestion still in memory
        if self.past_rows.len() > RECENT_WOULD_HAVES / 2 {
            let kept: BTreeSet<&str> = self
                .would_haves
                .iter()
                .map(|w| w.plan.id.as_str())
                .collect();
            self.past_rows.retain(|wh, _| kept.contains(wh.as_str()));
        }
        // bounded: only those a suggestion still in memory is about
        if self.returns.len() > RECENT_WOULD_HAVES {
            let folded = self.counted_incidents();
            let used: BTreeSet<String> = self
                .would_haves
                .iter()
                .filter_map(|w| w.incident.as_deref())
                .chain(folded.values().flatten().copied())
                .map(str::to_string)
                .collect();
            self.returns.retain(|id, _| used.contains(id));
        }
        let mut first_err = None;
        for id in ids {
            if let Some(r) = self.incidents.get(&id)
                && let Err(e) = self.store.append_incident(r)
            {
                first_err.get_or_insert(e);
            }
        }
        let saved = Saved {
            planner: Some(self.planner.state().clone()),
            units: self.units.clone(),
            updater: self.updater.clone(),
            returns: self.returns.clone(),
            problems: Some(self.problems.clone()),
            own: self
                .own
                .iter()
                .filter(|(id, _)| self.incidents.contains_key(*id))
                .map(|(id, own)| (id.clone(), own.clone()))
                .collect(),
            listed: self.listed.clone(),
            repeats: self.repeats.clone(),
            starts: self.starts.clone(),
            sampled: self.sampled.clone(),
            boots: self.boots.clone(),
            net: self.net.clone(),
            rows: self.rows.clone(),
            folded: self.folded.clone(),
            tries: self.tries.clone(),
            clocks: self.clocks.clone(),
            counts: self.counts.clone(),
            heard: self.heard.clone(),
            late_dropped: self.late_dropped,
            past_rows: self.past_rows.clone(),
            installed: self.installed.clone(),
            watch: self
                .watch
                .iter()
                .filter_map(|(d, w)| w.kept().map(|k| (d.clone(), k)))
                .collect(),
        };
        if let Err(e) = self.store.save_state(&saved) {
            first_err.get_or_insert(e);
        }
        // the digest changes with every unexplained line: written at most
        // every DIGEST_SAVE_EVERY, and not again until it changes
        if self.digest_dirty
            && self
                .digest_saved
                .is_none_or(|t| t.elapsed() >= DIGEST_SAVE_EVERY)
        {
            match self.store.save_json(DIGEST_FILE, &self.digest) {
                Ok(()) => {
                    self.digest_dirty = false;
                    self.digest_saved = Some(std::time::Instant::now());
                }
                Err(e) => {
                    first_err.get_or_insert(e);
                }
            }
        }
        first_err.map_or(Ok(()), Err)
    }
}
