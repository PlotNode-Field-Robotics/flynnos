//! The pipeline, in order (design v2 section 3; FT-792):
//!
//! 1. **normalise** into a [`kora_core::Event`] (device id, sizes within
//!    the wire limits);
//! 2. **scrub** the message and every field value with a stateful
//!    [`Scrubber`] per source, which keeps each unit's or container's lines
//!    apart, before anything else sees the text;
//! 3. **strip the unit prefix** (`foo.service: `, `sshd[123]: `) so the
//!    template is about the message, not who wrote it;
//! 4. **Drain**: learn the template and set its id;
//! 5. **fingerprint and deduplicate**: identical events inside the window
//!    become the first one at once, then one summary with the count;
//! 6. the **local detectors**: a never-seen template (after a warm-up),
//!    disk and memory trends that will cross the threshold, and what is
//!    true for a while ([`crate::conditions`]): a full disk, short memory,
//!    a scheduled job that stopped;
//! 7. the **local playbooks**: kora-core's planner over the starter pack,
//!    so the Tentacle still knows what it would do while ARCADE is away.
//!    Plans are only ever recorded ([`Out::WouldHave`]); nothing here runs
//!    anything;
//! 8. then the caller **spools** what comes out.
//!
//! Samples (`fields.sample`) skip Drain and deduplication: they are
//! measurements, not log lines.
//!
//! Log text is data, never instructions: an event only ever fills argument
//! slots in a playbook's fixed steps (kora-core's planner refuses anything
//! else), and plans are recorded, never run.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;

use kora_core::detect::{
    Finding, Rarity, RarityVerdict, TrendVerdict, detector_template, time_to_threshold,
};
use kora_core::drain::Change;
use kora_core::names::clean_name;
use kora_core::planned::{FIELD_AFTER_WINDOW, FIELD_PLANNED, MAX_WINDOW_MS, Window};
use kora_core::planner::{
    FIELD_CLEAN_REMOVAL, FIELD_STOP_TIMEOUT, FIELD_TIMER_JOB, FIELD_UPDATE_STARTED_MS,
    PlannerState, SuppressReason, Units, confirm_checks_for,
};
use kora_core::reality::{FIELD_CHECKS, encode_checks};
use kora_core::wire::{MAX_FIELD_KEY, MAX_FIELD_VALUE, MAX_FIELDS, MAX_ID, MAX_MESSAGE};
use kora_core::{
    DependencyMap, Drain, Event, PlanContext, Planner, Scrubber, Severity, Source, WouldHave,
};
use serde::{Deserialize, Serialize};

use crate::collectors::metrics::{
    FIELD_DISK_FROM, FIELD_DISK_HOLD, FIELD_LIST_CUT, FIELD_ZFS_QUIET,
};
use crate::collectors::standing;
use crate::conditions::{self, Conditions, DiskSample, FIELD_MOUNT_KEY, Said};
use crate::config::RunMode;
use crate::util::due;

/// What comes out of the pipeline. Short-lived (handed straight to the
/// spool), so the size difference between the variants does not matter.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum Out {
    /// An event to spool and push.
    Event(Event),
    /// A plan the Tentacle would have run (warn mode).
    WouldHave(WouldHave),
}

/// Pipeline settings.
#[derive(Debug, Clone)]
pub struct Settings {
    /// The device id.
    pub device: String,
    /// The device's roles.
    pub roles: BTreeSet<String>,
    /// What feeds what.
    pub deps: DependencyMap,
    /// observe or warn.
    pub mode: RunMode,
    /// The deduplication window.
    pub dedup_window_ms: i64,
    /// No new-template findings before this long after the first start.
    pub warmup_ms: i64,
    /// Trend threshold, percent.
    pub trend_threshold: f64,
    /// A disk this full or fuller is reported ([`crate::conditions`]).
    pub disk_full_pct: f64,
    /// Report a trend only when it crosses within this long.
    pub trend_horizon_ms: i64,
    /// The operating system every event is stamped with (`os` field), when
    /// set: `macos` on a Mac (FT-832 item 4), so every event from a Mac,
    /// the Tentacle's own and its findings included, carries `os = macos`
    /// and kora-core's planner never gives it a Linux act or pause step.
    pub os: Option<String>,
    /// The file the installer writes when a Tentacle update starts
    /// ([`crate::update_quiet`]); `None` turns the update quiet off.
    pub update_marker: Option<PathBuf>,
    /// The file planned work leaves ([`crate::planned_marker`], FT-1367);
    /// `None` turns the planned-work quiet off.
    pub planned_marker: Option<PathBuf>,
    /// Who must own that file: root on a device.
    pub planned_owner: crate::planned_marker::Owner,
    /// Where systemd unit files live, to learn which services a timer
    /// starts (a timer job that failed is restarted at most once).
    pub unit_dirs: Vec<PathBuf>,
    /// The units loaded on this device, filled by the systemd collector.
    /// `None` means no unit list is kept (a Mac, tests): the planner then
    /// checks only the shape of a unit name. With one, a missing or stale
    /// list makes the planner leave every unit step out (FT-1354).
    pub units: Option<crate::collectors::systemd::UnitInventory>,
    /// Answers the confirm checks of the playbooks an event matches, from
    /// this device (FT-1367). `None` (a Mac, tests): no check is answered,
    /// so every one reads as not run.
    pub prober: Option<crate::probe::Prober>,
    /// `/sys`: where an unmounted drive is traced to the USB port it hangs
    /// on, so a clean unmount excuses only that port's disconnect
    /// (FT-1367). `None`: no drive is traced and none is excused.
    pub sys_root: Option<PathBuf>,
}

impl Settings {
    /// Defaults for a device.
    pub fn new(device: &str) -> Settings {
        Settings {
            device: device.to_string(),
            roles: BTreeSet::new(),
            deps: DependencyMap::default(),
            mode: RunMode::Warn,
            dedup_window_ms: 30_000,
            warmup_ms: 24 * 3600 * 1000,
            trend_threshold: 95.0,
            disk_full_pct: 90.0,
            trend_horizon_ms: 7 * 24 * 3600 * 1000,
            os: None,
            update_marker: None,
            planned_marker: None,
            planned_owner: crate::planned_marker::Owner::Root,
            unit_dirs: Vec::new(),
            units: None,
            prober: None,
            sys_root: None,
        }
    }
}

/// Schema version of [`PipelineState`].
pub const STATE_V: u32 = 1;

/// What the pipeline saves across restarts.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PipelineState {
    /// [`STATE_V`].
    pub v: u32,
    /// When this device's Tentacle first started (for the warm-up).
    pub started_ms: i64,
    /// The Drain state, as kora-core serialises it.
    pub drain: String,
    /// Template counts.
    pub rarity: Rarity,
    /// Planner cooldowns and tries.
    pub planner: PlannerState,
    /// What planned work kept quiet, to be looked at when it ends
    /// (FT-1367). The work itself restarts the Tentacle, so this must
    /// survive a restart.
    #[serde(default)]
    pub deferred: Vec<Deferred>,
    /// The disk and memory history the trend check needs (FT-1362). A
    /// Tentacle is restarted by every release, so without this a device
    /// would never hold 24 hours of samples. Absent in files an older
    /// Tentacle wrote.
    #[serde(default)]
    pub series: BTreeMap<String, Series>,
    /// What is full, short or silent now, and each job's rhythm (FT-1558,
    /// FT-1562). Absent in files an older Tentacle wrote.
    #[serde(default)]
    pub conditions: Conditions,
}

#[derive(Debug, Clone)]
struct Pending {
    first: Event,
    opened_ms: i64,
    repeats: u64,
    first_repeat_ms: i64,
}

/// One disk or memory history: a sample every 10 minutes or so.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Series {
    /// (time ms, percent used), oldest first.
    pub points: VecDeque<(i64, f64)>,
    /// When a trend warning was last raised for it.
    pub last_alert_ms: Option<i64>,
}

/// Points kept per trend series (one per 10 minutes: 50 hours).
const SERIES_POINTS: usize = 300;
const SERIES_STEP_MS: i64 = 10 * 60 * 1000;
/// A trend needs a day of history (FT-1362): a straight line through a few
/// samples reads one download or one build as "full in 3 days".
pub const TREND_MIN_SPAN_MS: i64 = 24 * 3600 * 1000;
/// And at least this many samples inside that day, so a history with holes
/// says nothing.
const TREND_MIN_POINTS: usize = 100;
/// Silence longer than this (the device was off or asleep) starts the
/// history again: a line across the hole would be a guess.
const TREND_GAP_MS: i64 = 3 * 3600 * 1000;
/// The current value must already be this high, or nothing is said.
pub const TREND_FLOOR_PCT: f64 = 85.0;
/// Most histories kept or restored.
const MAX_SERIES: usize = 64;
/// Does a sampling interval allow a trend at all? A trend needs
/// [`TREND_MIN_POINTS`] samples in a day, one per 10 minutes at most, and
/// no silence over [`TREND_GAP_MS`]. Returns what is wrong, for the start-up
/// log.
pub fn trend_sampling_problem(what: &str, interval_s: u64) -> Option<String> {
    let step_ms = i64::try_from(interval_s.saturating_mul(1000))
        .unwrap_or(i64::MAX)
        .max(SERIES_STEP_MS);
    let per_day = TREND_MIN_SPAN_MS / step_ms;
    if step_ms > TREND_GAP_MS {
        Some(format!(
            "{what} is sampled every {interval_s} s, longer than the {} h a trend history may have a hole: trend warnings can never fire",
            TREND_GAP_MS / 3_600_000
        ))
    } else if per_day < i64::try_from(TREND_MIN_POINTS).unwrap_or(i64::MAX) {
        Some(format!(
            "{what} is sampled every {interval_s} s, which gives {per_day} samples a day; a trend needs {TREND_MIN_POINTS}: trend warnings can never fire"
        ))
    } else {
        None
    }
}
const TREND_REPEAT_MS: i64 = 6 * 3600 * 1000;
/// Most fingerprints held for deduplication at once.
pub const MAX_PENDING: usize = 4096;

/// How long after a clean unmount a USB disconnect still counts as the
/// drive being taken off in an orderly way.
pub const CLEAN_REMOVAL_MS: i64 = 5 * 60 * 1000;

/// Counters for the heartbeat and the logs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    /// Events in.
    pub events_in: u64,
    /// Events folded into a count.
    pub deduplicated: u64,
    /// Things the scrubber removed.
    pub redactions: u64,
    /// Plans recorded.
    pub would_haves: u64,
}

/// The pipeline.
pub struct Pipeline {
    s: Settings,
    scrubbers: BTreeMap<Source, Scrubber>,
    /// The secret behind the tag of a name the scrubber changes (FT-1378).
    name_key: Vec<u8>,
    drain: Drain,
    rarity: Rarity,
    planner: Planner,
    started_ms: i64,
    pending: BTreeMap<String, Pending>,
    series: BTreeMap<String, Series>,
    conditions: Conditions,
    /// Something started or ended since the state was last saved.
    unsaved: bool,
    /// When the timers last looked at were looked at.
    timers_seen_ms: i64,
    /// Units whose stop just timed out, by unit, when (FT-1356).
    stop_timeouts: BTreeMap<String, i64>,
    /// When clean unmounts were read in the kernel log, newest last
    /// (FT-1367).
    clean_unmounts: VecDeque<(i64, String)>,
    /// Events a planned-work window kept quiet, to be looked at again when
    /// the window ends: the one still true then is reported (FT-1367).
    deferred: Vec<Deferred>,
    timers: crate::update_quiet::TimerJobs,
    /// Counters.
    pub stats: Stats,
}

/// An event that planned work explained, and when that work ends.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Deferred {
    event: Event,
    end_ms: i64,
}

/// How far a window's writer's clock may be ahead of this one's.
const WINDOW_SLACK_MS: i64 = 5 * 60 * 1000;
/// Most quieted events held for the end of a window.
const MAX_DEFERRED: usize = 16;

/// Remove a leading `<unit>: `, `<identifier>[<pid>]: ` or
/// `<identifier>: ` from a message.
pub fn strip_unit_prefix<'a>(msg: &'a str, unit: Option<&str>, ident: Option<&str>) -> &'a str {
    let mut names: Vec<&str> = Vec::new();
    if let Some(u) = unit {
        names.push(u);
        if let Some((base, _)) = u.rsplit_once('.') {
            names.push(base);
        }
    }
    if let Some(i) = ident {
        names.push(i);
    }
    for n in names {
        if n.is_empty() {
            continue;
        }
        let Some(rest) = msg.strip_prefix(n) else {
            continue;
        };
        if let Some(r) = rest.strip_prefix(": ") {
            return r;
        }
        if let Some(r) = rest.strip_prefix('[')
            && let Some((pid, after)) = r.split_once(']')
            && !pid.is_empty()
            && pid.bytes().all(|b| b.is_ascii_digit())
            && let Some(after) = after.strip_prefix(": ")
        {
            return after;
        }
    }
    msg
}

/// The USB port a block device hangs on (`1-2`, `1-2.3`), from its sysfs
/// path, while it is still there. `None` for anything that is not on USB
/// or cannot be traced.
pub fn usb_port_of_block(sys_root: &std::path::Path, name: &str) -> Option<String> {
    if name.is_empty()
        || name.len() > 32
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return None;
    }
    let real = std::fs::canonicalize(sys_root.join("class/block").join(name)).ok()?;
    real.components()
        .filter_map(|c| c.as_os_str().to_str())
        .rfind(|c| {
            let mut it = c.splitn(2, '-');
            let (bus, rest) = (it.next().unwrap_or(""), it.next().unwrap_or(""));
            !bus.is_empty()
                && bus.bytes().all(|b| b.is_ascii_digit())
                && !rest.is_empty()
                && rest
                    .split('.')
                    .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        })
        .map(str::to_string)
}

/// The tag of a cleaned name: HMAC-SHA256 under the device's own secret.
fn name_tag(key: &[u8], name: &str) -> String {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, key);
    let tag = ring::hmac::sign(&key, name.as_bytes());
    crate::util::hex(&tag.as_ref()[..kora_core::names::TAG_LEN / 2])
}

fn clean_id(s: &str) -> String {
    let c: String = s.chars().filter(|c| !c.is_control()).collect();
    crate::collectors::cut(&c, MAX_ID).to_string()
}

/// What a ZFS pool's sample carries for the pipeline alone.
#[derive(Debug, Default)]
struct DiskZfs {
    /// Full read-only datasets, NUL between the mounts.
    held: Option<String>,
    /// The dataset whose figure the sample has.
    from: Option<String>,
}

impl Pipeline {
    /// A fresh pipeline with the embedded starter playbooks.
    pub fn new(s: Settings, now_ms: i64) -> Result<Pipeline, String> {
        let planner = Planner::starter().map_err(|e| e.to_string())?;
        let s_dirs = s.unit_dirs.clone();
        Ok(Pipeline {
            s,
            scrubbers: BTreeMap::new(),
            name_key: Vec::new(),
            drain: Drain::default(),
            rarity: Rarity::default(),
            planner,
            started_ms: now_ms,
            pending: BTreeMap::new(),
            series: BTreeMap::new(),
            conditions: Conditions::default(),
            unsaved: false,
            timers_seen_ms: 0,
            stop_timeouts: BTreeMap::new(),
            clean_unmounts: VecDeque::new(),
            deferred: Vec::new(),
            timers: crate::update_quiet::TimerJobs::new(s_dirs, std::time::Duration::from_secs(60)),
            stats: Stats::default(),
        })
    }

    /// Set the secret for the tags of cleaned unit and container names
    /// (made from the device key, so they stay the same over restarts).
    pub fn set_name_key(&mut self, key: &[u8]) {
        self.name_key = key.to_vec();
    }

    /// The playbook modes (id to mode), for the order gate.
    pub fn playbook_modes(&self) -> BTreeMap<String, kora_core::wire::Mode> {
        self.planner
            .playbooks()
            .iter()
            .map(|p| (p.id.clone(), p.mode))
            .collect()
    }

    /// Restore saved state. An unreadable part is dropped (and said so)
    /// rather than stopping the Tentacle.
    pub fn restore(&mut self, st: PipelineState) -> Vec<String> {
        let mut problems = Vec::new();
        if st.v != STATE_V {
            problems.push(format!(
                "pipeline state version {} unknown; starting fresh",
                st.v
            ));
            return problems;
        }
        self.started_ms = st.started_ms;
        match Drain::from_json(&st.drain) {
            Ok(d) => self.drain = d,
            Err(e) => problems.push(format!("drain state dropped: {e}")),
        }
        self.rarity = st.rarity;
        if let Err(e) = self.planner.set_state(st.planner) {
            problems.push(format!("planner state dropped: {e}"));
        }
        // bounded: a state file is not trusted to be small
        self.deferred = st
            .deferred
            .into_iter()
            .take(MAX_DEFERRED)
            .map(|mut d| {
                d.event.message = crate::collectors::cut(&d.event.message, 2048).to_string();
                d.event
                    .fields
                    .retain(|k, v| k.len() <= 64 && v.len() <= 1024);
                d
            })
            .collect();
        self.conditions = st.conditions;
        self.conditions.bound();
        // The trend histories: only well-formed ones, oldest first.
        self.series.clear();
        for (k, mut sr) in st.series.into_iter().take(MAX_SERIES) {
            sr.points.retain(|(_, v)| v.is_finite());
            let sorted = sr
                .points
                .iter()
                .zip(sr.points.iter().skip(1))
                .all(|(a, b)| a.0 < b.0);
            if k.len() > MAX_ID || !sorted {
                problems.push("a trend history was not in order; dropped".to_string());
                continue;
            }
            while sr.points.len() > SERIES_POINTS {
                sr.points.pop_front();
            }
            // An alert time later than the newest sample (plus an hour of
            // slack) cannot be true: a damaged or edited file. Taking it
            // would silence the warning for good.
            if let Some(a) = sr.last_alert_ms
                && sr
                    .points
                    .back()
                    .is_none_or(|(t, _)| a > t.saturating_add(3_600_000))
            {
                problems.push("a trend alert time was in the future; dropped".to_string());
                sr.last_alert_ms = None;
            }
            self.series.insert(k, sr);
        }
        problems
    }

    /// The state to save.
    pub fn state(&self) -> Result<PipelineState, String> {
        Ok(PipelineState {
            v: STATE_V,
            started_ms: self.started_ms,
            drain: self.drain.to_json().map_err(|e| e.to_string())?,
            rarity: self.rarity.clone(),
            planner: self.planner.state().clone(),
            deferred: self.deferred.clone(),
            series: self.series.clone(),
            conditions: self.conditions.clone(),
        })
    }

    /// Set the `os` field, when this pipeline has one, over whatever the
    /// collector wrote.
    fn stamp(&self, e: &mut Event, now_ms: i64) {
        if let Some(os) = &self.s.os {
            e.fields.insert("os".to_string(), os.clone());
        }
        // FT-1356: what the planner needs from this device, only for the
        // events it can matter for (a read of the marker and of the unit
        // files is not made for every journal line). Both fields are the
        // device's own; a log line cannot set them (they are written over).
        e.fields.remove(FIELD_UPDATE_STARTED_MS);
        e.fields.remove(FIELD_TIMER_JOB);
        // FT-1367: the check answers are this device's own, made after
        // this point; one that came in with a log line is not believed
        e.fields.remove(FIELD_CHECKS);
        // FT-1367: planned work is read from the root-owned marker below;
        // a log line cannot carry it, nor claim to be a second look
        e.fields.remove(FIELD_PLANNED);
        e.fields.remove(FIELD_AFTER_WINDOW);
        if (e.unit.is_some() || e.message.contains("stalled"))
            && let Some(path) = self.s.planned_marker.as_deref()
            && let Some(w) = crate::planned_marker::read(path, self.s.planned_owner, now_ms)
        {
            e.fields.insert(FIELD_PLANNED.to_string(), w.to_field());
        }
        let tentacle_unit = e.unit.as_deref().is_some_and(|u| u.starts_with("tentacle"));
        if (tentacle_unit || e.message.contains("stalled"))
            && let Some(ms) = self
                .s
                .update_marker
                .as_deref()
                .and_then(crate::update_quiet::update_started_ms)
        {
            e.fields
                .insert(FIELD_UPDATE_STARTED_MS.to_string(), ms.to_string());
        }
        if let Some(u) = e.unit.as_deref()
            && e.message
                .to_ascii_lowercase()
                .contains("result 'exit-code'")
            && self.timers.is_job(u)
        {
            e.fields
                .insert(FIELD_TIMER_JOB.to_string(), "yes".to_string());
        }
    }

    fn normalise(&self, mut e: Event, now_ms: i64) -> Event {
        e.v = kora_core::wire::EVENT_V;
        e.device = self.s.device.clone();
        e.count = e.count.max(1);
        e.message = crate::collectors::cut(&e.message, MAX_MESSAGE).to_string();
        e.unit = e.unit.as_deref().map(clean_id).filter(|u| !u.is_empty());
        e.container = e
            .container
            .as_deref()
            .map(clean_id)
            .filter(|c| !c.is_empty());
        if e.fields.len() > MAX_FIELDS
            || e.fields
                .iter()
                .any(|(k, v)| k.is_empty() || k.len() > MAX_FIELD_KEY || v.len() > MAX_FIELD_VALUE)
        {
            e.fields = e
                .fields
                .into_iter()
                .filter(|(k, _)| !k.is_empty() && k.len() <= MAX_FIELD_KEY)
                .take(MAX_FIELDS)
                .map(|(k, v)| {
                    let v = crate::collectors::cut(&v, MAX_FIELD_VALUE).to_string();
                    (k, v)
                })
                .collect();
        }
        self.stamp(&mut e, now_ms);
        e
    }

    fn scrub(&mut self, mut e: Event) -> Event {
        // Each unit or container is a writer of its own: a key block or a
        // split secret of one must not reach into another's lines.
        let writer = match (&e.unit, &e.container) {
            (None, None) => e.fields.get("identifier").cloned().unwrap_or_default(),
            (unit, container) => format!(
                "{}\0{}",
                unit.as_deref().unwrap_or(""),
                container.as_deref().unwrap_or("")
            ),
        };
        let sc = self.scrubbers.entry(e.source).or_default();
        let s = sc.scrub_stream(&writer, &e.message);
        self.stats.redactions += u64::from(s.redactions.total());
        e.message = s.text;
        for name in [&mut e.unit, &mut e.container].into_iter().flatten() {
            if let Some(clean) = clean_name(name, |n| name_tag(&self.name_key, n)) {
                *name = clean;
                self.stats.redactions += 1;
            }
        }
        for v in e.fields.values_mut() {
            // Plain integers (counts, exit codes) cannot hide a secret.
            // Anything with a dot can be an address, so it is scrubbed.
            if !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
                continue;
            }
            let s = sc.scrub_field(&writer, v);
            self.stats.redactions += u64::from(s.redactions.total());
            *v = crate::collectors::cut(&s.text, MAX_FIELD_VALUE).to_string();
        }
        e
    }

    /// Run one collected event through the pipeline.
    pub fn process(&mut self, raw: Event, now_ms: i64) -> Vec<Out> {
        // a clock set back: the warm-up is counted from now, not from a
        // time still to come (FT-1722)
        self.started_ms = self.started_ms.min(now_ms);
        self.stats.events_in += 1;
        let mut outs = Vec::new();
        // the disk sample's mount before scrubbing: kept here, never sent
        let mut raw = raw;
        let mount_key = raw.fields.remove(FIELD_MOUNT_KEY);
        let quiet = raw.fields.remove(FIELD_ZFS_QUIET);
        let list_cut = raw.fields.remove(FIELD_LIST_CUT).is_some();
        let zfs = DiskZfs {
            held: raw.fields.remove(FIELD_DISK_HOLD),
            from: raw.fields.remove(FIELD_DISK_FROM),
        };
        let e = self.normalise(raw, now_ms);
        let mut e = self.scrub(e);
        let stripped = strip_unit_prefix(
            &e.message,
            e.unit.as_deref(),
            e.fields.get("identifier").map(String::as_str),
        );
        if stripped.len() != e.message.len() {
            e.message = stripped.to_string();
        }
        self.forget_recovered(&e);
        self.mark_stop_timeout(&mut e, now_ms);
        self.mark_clean_removal(&mut e, now_ms);
        let sample = e.fields.contains_key("sample");
        if sample {
            e.refresh_fingerprint();
            self.levels(&e, mount_key.as_deref(), &zfs, now_ms, &mut outs);
            if list_cut {
                self.conditions.disk_list_was_cut();
            }
            if let Some(q) = quiet {
                self.quiet_datasets(e.time_ms, &q, now_ms, &mut outs);
            }
            self.trends(&e, now_ms, &mut outs);
            self.emit(e, now_ms, &mut outs);
            return outs;
        }
        if self.standing_line(&e) {
            self.say_standing(e, now_ms, &mut outs);
            return outs;
        }
        let m = self.drain.add(&e.message);
        let e = e.with_template(m.id.clone());
        let verdict = self.rarity.observe(&m.id);
        let mut finding = None;
        if verdict == RarityVerdict::New
            && m.change == Change::New
            && now_ms - self.started_ms >= self.s.warmup_ms
        {
            finding = Some(
                Finding::NewTemplate {
                    template: m.id.clone(),
                    text: m.template.clone(),
                }
                .to_event(&self.s.device, e.time_ms),
            );
        }
        self.admit(e, now_ms, &mut outs);
        if let Some(f) = finding {
            self.admit(f, now_ms, &mut outs);
        }
        outs
    }

    /// A line a collector keeps as standing ([`standing`]). Only the
    /// collectors' own sources can carry one, never a log line.
    fn standing_line(&self, e: &Event) -> bool {
        matches!(e.source, Source::Packages | Source::Smart)
            && e.fields.contains_key(standing::FIELD_STANDING)
    }

    /// Send a standing line. Its words change (names, counts), so what it is
    /// comes from its kind and state; one already said is sent and not
    /// planned again.
    fn say_standing(&mut self, e: Event, now_ms: i64, outs: &mut Vec<Out>) {
        let field = |k: &str| e.fields.get(k).cloned().unwrap_or_default();
        let (kind, state) = (field(standing::FIELD_STANDING), field("state"));
        let mut e = e.with_template(detector_template(&["standing", &kind, &state]));
        if e.fields.contains_key(standing::FIELD_AGAIN) {
            self.stamp(&mut e, now_ms);
            self.answer_checks(&mut e, now_ms);
            outs.push(Out::Event(e));
            return;
        }
        if e.fields.contains_key(standing::FIELD_FRESH)
            && let Some(playbook) = standing::playbook_of(&kind)
        {
            self.planner
                .resolved(playbook, &self.s.device, &e.fingerprint);
        }
        self.emit(e, now_ms, outs);
    }

    /// FT-1356: remember a unit whose stop timed out (systemd says so in its
    /// own words), and set `stop_timeout=yes` on the `Failed with result
    /// 'timeout'` that follows it within two minutes. A start timeout has no
    /// stop line before it, so it is never marked. A log line cannot set the
    /// field itself: it is taken off first.
    fn mark_stop_timeout(&mut self, e: &mut Event, now_ms: i64) {
        e.fields.remove(FIELD_STOP_TIMEOUT);
        let Some(unit) = e.unit.clone() else {
            return;
        };
        let m = e.message.to_ascii_lowercase();
        if m.contains("timed out") && (m.contains("'stop-") || m.contains("stopping timed out")) {
            if self.stop_timeouts.len() >= 256 {
                self.stop_timeouts.clear();
            }
            self.stop_timeouts.insert(unit, now_ms);
        } else if m.contains("result 'timeout'")
            && self
                .stop_timeouts
                .get(&unit)
                .is_some_and(|t| now_ms >= *t && now_ms - *t <= 120_000)
        {
            e.fields
                .insert(FIELD_STOP_TIMEOUT.to_string(), "yes".to_string());
        }
    }

    /// FT-1367: remember a clean unmount in the kernel log (ext4 and XFS say
    /// so in their own words), and set `clean_removal=yes` on a `USB
    /// disconnect` that follows one within [`CLEAN_REMOVAL_MS`]. A drive that
    /// just vanishes prints no unmount line, so a real drop is never marked.
    /// A log line cannot set the field itself: it is taken off first.
    fn mark_clean_removal(&mut self, e: &mut Event, now_ms: i64) {
        e.fields.remove(FIELD_CLEAN_REMOVAL);
        // only the kernel's own words count: the kernel ring buffer, or a
        // journal entry whose transport the journal itself says is the
        // kernel. A syslog line any user can write (`logger -t kernel`)
        // carries neither.
        let kernel = e.source == Source::Kmsg
            || (e.source == Source::Journal
                && e.fields.get("transport").map(String::as_str) == Some("kernel"));
        if !kernel {
            return;
        }
        let m = e.message.to_ascii_lowercase();
        if m.contains("unmounting filesystem") && (m.starts_with("ext4-fs") || m.starts_with("xfs"))
        {
            // which drive: the name in the first parentheses, traced to
            // the USB port it hangs on while it is still there
            let port = m
                .split_once('(')
                .and_then(|(_, r)| r.split_once(')'))
                .map(|(n, _)| n.trim().to_string())
                .and_then(|n| {
                    self.s
                        .sys_root
                        .as_deref()
                        .and_then(|root| usb_port_of_block(root, &n))
                });
            if let Some(port) = port {
                self.clean_unmounts.push_back((now_ms, port));
                while self.clean_unmounts.len() > 16 {
                    self.clean_unmounts.pop_front();
                }
            }
        } else if m.contains("usb disconnect")
            && let Some(gone) = m
                .strip_prefix("usb ")
                .and_then(|r| r.split(':').next())
                .map(str::trim)
            && self.clean_unmounts.iter().any(|(t, port)| {
                now_ms >= *t
                    && now_ms - *t <= CLEAN_REMOVAL_MS
                    && (port == gone || port.starts_with(&format!("{gone}.")))
            })
        {
            e.fields
                .insert(FIELD_CLEAN_REMOVAL.to_string(), "yes".to_string());
        }
    }

    /// Deduplicate, then emit.
    fn admit(&mut self, mut e: Event, now_ms: i64, outs: &mut Vec<Out>) {
        // findings made here (new template, trend) are stamped too
        self.stamp(&mut e, now_ms);
        if let Some(p) = self.pending.get_mut(&e.fingerprint) {
            if !due(now_ms, p.opened_ms, self.s.dedup_window_ms) {
                if p.repeats == 0 {
                    p.first_repeat_ms = e.time_ms;
                }
                p.repeats += 1;
                self.stats.deduplicated += 1;
                return;
            }
            // The window passed and tick() has not run yet: close it now.
            if let Some(p) = self.pending.remove(&e.fingerprint) {
                self.close(p, now_ms, outs);
            }
        }
        if self.pending.len() >= MAX_PENDING
            && let Some(oldest) = self
                .pending
                .iter()
                .min_by_key(|(_, p)| p.opened_ms)
                .map(|(k, _)| k.clone())
            && let Some(p) = self.pending.remove(&oldest)
        {
            self.close(p, now_ms, outs);
        }
        self.pending.insert(
            e.fingerprint.clone(),
            Pending {
                first: e.clone(),
                opened_ms: now_ms,
                repeats: 0,
                first_repeat_ms: e.time_ms,
            },
        );
        self.emit(e, now_ms, outs);
    }

    /// Close a dedup window: one summary event for the repeats. The local
    /// planner sees the same event, with the same count, that Kora gets (the
    /// repeats after the first line, which was delivered alone), so a
    /// `min_count` means the same thing in both places.
    fn close(&mut self, p: Pending, now_ms: i64, outs: &mut Vec<Out>) {
        if p.repeats == 0 {
            return;
        }
        let mut summary = p.first;
        summary.count = p.repeats;
        summary.time_ms = p.first_repeat_ms;
        // it says again what was said before: Kora goes by its time, as a
        // number given now would make it the newest (FT-1785)
        if crate::order::is_ordered(&summary)
            && (summary.fields.len() < MAX_FIELDS
                || summary.fields.contains_key(kora_core::wire::FIELD_ORDER))
        {
            summary
                .fields
                .insert(kora_core::wire::FIELD_ORDER.into(), String::new());
        }
        let checks = self.answer_checks(&mut summary, now_ms);
        outs.push(Out::Event(summary.clone()));
        self.plan(&summary, now_ms, &checks, outs);
    }

    fn emit(&mut self, mut e: Event, now_ms: i64, outs: &mut Vec<Out>) {
        self.stamp(&mut e, now_ms);
        let checks = self.answer_checks(&mut e, now_ms);
        outs.push(Out::Event(e.clone()));
        self.plan(&e, now_ms, &checks, outs);
    }

    fn roles_of(&self, e: &Event) -> BTreeSet<String> {
        let mut roles = self.s.roles.clone();
        roles.extend(self.s.deps.roles_for(e));
        roles
    }

    /// FT-1367: answer, from this device, the confirm checks of the
    /// playbooks the event matches, and stamp the answers on the event
    /// ([`FIELD_CHECKS`]) so Kora's plan sees them too. A check that cannot
    /// be answered is left out (read as not run, never as yes).
    fn answer_checks(&self, e: &mut Event, now_ms: i64) -> BTreeMap<String, bool> {
        e.fields.remove(FIELD_CHECKS);
        let Some(prober) = &self.s.prober else {
            return BTreeMap::new();
        };
        let ctx = PlanContext {
            now_ms,
            roles: self.roles_of(e),
            ..PlanContext::default()
        };
        let wanted = confirm_checks_for(&self.planner, e, &ctx);
        if wanted.is_empty() {
            return BTreeMap::new();
        }
        let answers = prober.answers(&wanted, now_ms);
        if !answers.is_empty() {
            e.fields
                .insert(FIELD_CHECKS.to_string(), encode_checks(now_ms, &answers));
        }
        answers.into_iter().collect()
    }

    fn plan(
        &mut self,
        e: &Event,
        now_ms: i64,
        checks: &BTreeMap<String, bool>,
        outs: &mut Vec<Out>,
    ) {
        if self.s.mode != RunMode::Warn {
            return;
        }
        let roles = self.roles_of(e);
        let ctx = PlanContext {
            now_ms,
            roles,
            checks: checks.clone(),
            units: self
                .s
                .units
                .as_ref()
                .map_or(Units::Unchecked, |i| i.units_at(now_ms)),
            ..PlanContext::default()
        };
        let planned = self.planner.plan(e, &ctx);
        // FT-1367: what planned work kept quiet is looked at again when
        // the work ends
        if planned.suppressed.iter().any(|s| {
            (s.playbook == "unit_failed" || s.playbook == "collector_stalled")
                && matches!(s.reason, SuppressReason::Planned { .. })
        }) && let Some(w) = e
            .field(FIELD_PLANNED)
            .and_then(|v| Window::from_field(v, &e.device))
            && self.deferred.len() < MAX_DEFERRED
            && !self.deferred.iter().any(|d| {
                d.event.unit == e.unit && d.event.field("collector") == e.field("collector")
            })
        {
            self.deferred.push(Deferred {
                event: e.clone(),
                end_ms: w.end_ms,
            });
        }
        for wh in planned.plans {
            self.stats.would_haves += 1;
            outs.push(Out::WouldHave(wh));
        }
    }

    /// A collector that says it runs again no longer needs a look at the end
    /// of the window. Only the Tentacle's own line counts (not a log line).
    fn forget_recovered(&mut self, e: &Event) {
        if e.source == Source::App
            && e.unit.is_none()
            && e.message.contains("running again")
            && let Some(c) = e.field("collector")
        {
            let c = c.to_string();
            self.planner.resolved(
                "collector_stalled",
                &self.s.device,
                &format!("collector={c}"),
            );
            self.deferred.retain(|d| {
                !(d.event.unit.is_none() && d.event.field("collector") == Some(c.as_str()))
            });
        }
    }

    /// The window of an event the planned work ended: if the unit is still
    /// failed, say so again, as a plain event with no window on it.
    fn end_of_windows(&mut self, now_ms: i64, outs: &mut Vec<Out>) {
        // No window ends further ahead than the longest one: such an end was
        // set by a clock since set back, and is due (FT-1722).
        let over = |end_ms: i64| {
            end_ms <= now_ms || end_ms.saturating_sub(now_ms) > MAX_WINDOW_MS + WINDOW_SLACK_MS
        };
        if !self.deferred.iter().any(|d| over(d.end_ms)) {
            return;
        }
        let due: Vec<Deferred> = {
            let (due, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.deferred)
                .into_iter()
                .partition(|d| over(d.end_ms));
            self.deferred = keep;
            due
        };
        for d in due {
            let mut e = d.event;
            // only what is still true. A unit is asked of this device, never
            // assumed; a collector is still stalled when no "running again"
            // arrived (that line drops it from the list, see `process`).
            // `None`: could not be checked (breaker open, no systemctl, slow,
            // the unit is still changing state). That is never "fine": it is
            // reported, and says so.
            let answer = match e.unit.clone() {
                Some(unit) => self
                    .s
                    .prober
                    .as_ref()
                    .and_then(|p| p.answer(&format!("unit_failed:{unit}"), now_ms)),
                None => e.field("collector").map(|_| true),
            };
            if answer == Some(false) {
                continue;
            }
            let note = if answer.is_some() {
                "still failed when the planned work ended"
            } else {
                "could not check when the planned work ended"
            };
            e.fields.remove(FIELD_PLANNED);
            e.fields
                .insert(FIELD_AFTER_WINDOW.to_string(), "yes".to_string());
            e.time_ms = now_ms;
            e.message = format!("{} ({note})", e.message);
            let checks = self.answer_checks(&mut e, now_ms);
            outs.push(Out::Event(e.clone()));
            self.plan(&e, now_ms, &checks, outs);
        }
    }

    /// Send what started or ended. A change is planned for once; a reminder
    /// is only sent.
    fn say(&mut self, said: Vec<Said>, now_ms: i64, outs: &mut Vec<Out>) {
        for Said {
            mut event,
            reminder,
            fresh,
        } in said
        {
            self.unsaved = true;
            if reminder {
                self.stamp(&mut event, now_ms);
                outs.push(Out::Event(event));
                continue;
            }
            // a new trouble, not one flapping back: the local planner
            // forgets the last episode, so this one is planned
            if fresh && let Some(subject) = event.field("subject") {
                let key = format!("subject={subject}");
                let ids: &[&str] = match event.field("condition") {
                    Some(conditions::DISK_FULL) => &["disk_full"],
                    Some(conditions::MEMORY_SHORT) => &["memory_short"],
                    Some(conditions::TIMERS_UNREAD) => &["timers_unread"],
                    _ => &["backup_silent", "timer_missed"],
                };
                for id in ids {
                    self.planner.resolved(id, &self.s.device, &key);
                }
            }
            self.emit(event, now_ms, outs);
        }
    }

    /// Has something started or ended since the last call? The state is then
    /// worth saving at once: a lost "over" would never be said to end.
    pub fn take_unsaved(&mut self) -> bool {
        std::mem::take(&mut self.unsaved)
    }

    fn levels(
        &mut self,
        e: &Event,
        mount_key: Option<&str>,
        zfs: &DiskZfs,
        now_ms: i64,
        outs: &mut Vec<Out>,
    ) {
        let mut said = Vec::new();
        let number = |k: &str| e.fields.get(k).and_then(|v| v.parse::<f64>().ok());
        let device = self.s.device.clone();
        match e.fields.get("sample").map(String::as_str) {
            Some("metrics") => {
                // A Mac keeps memory full on purpose (cache, compression):
                // its own memory-pressure reading says when it is short.
                if self.s.os.as_deref() == Some("macos") {
                    if let Some(level) = e.fields.get("memory_pressure") {
                        self.conditions
                            .memory_pressure(&device, e.time_ms, level, &mut said);
                    }
                } else if let Some(v) = number("mem_used_pct") {
                    self.conditions
                        .memory_used(&device, e.time_ms, v, &mut said);
                }
            }
            Some("disk") => {
                if let (Some(mount), Some(used_pct)) = (e.fields.get("mount"), number("used_pct")) {
                    let key = mount_key.unwrap_or(mount);
                    let held = zfs
                        .held
                        .as_deref()
                        .is_some_and(|h| self.conditions.disk_was_about(key, h));
                    let d = DiskSample {
                        mount,
                        key,
                        used_pct,
                        read_only: e.fields.get("ro").map(String::as_str) == Some("yes"),
                        partial: held
                            || e.fields.get("zfs").map(String::as_str) == Some("per_dataset"),
                        pool: e.fields.get("zfs").map(String::as_str) == Some("pool"),
                        fullest: e.fields.get("fullest").map(String::as_str),
                    };
                    self.conditions
                        .disk(&device, e.time_ms, d, self.s.disk_full_pct, &mut said);
                    // also while a read-only dataset holds the report: the
                    // figure may be of another one, which it is then about too
                    let of = zfs.from.as_deref().unwrap_or(key);
                    self.conditions
                        .disk_is_about(key, of, used_pct, self.s.disk_full_pct);
                }
            }
            _ => {}
        }
        self.say(said, now_ms, outs);
    }

    /// The datasets of a pool that had no sample of their own: an open
    /// report about one is kept, and closed, from these figures.
    fn quiet_datasets(&mut self, t: i64, list: &str, now_ms: i64, outs: &mut Vec<Out>) {
        let mut said = Vec::new();
        let mut it = list.split('\0');
        while let (Some(pct), Some(mount)) = (it.next(), it.next()) {
            if let Ok(used_pct) = pct.parse() {
                self.conditions.disk_if_known(
                    &self.s.device,
                    t,
                    mount,
                    used_pct,
                    self.s.disk_full_pct,
                    &mut said,
                );
            }
        }
        self.say(said, now_ms, outs);
    }

    /// The scheduled jobs: looked at when the systemd collector has a new
    /// list of the timers.
    fn jobs(&mut self, now_ms: i64, outs: &mut Vec<Out>) {
        if let Some(unread) = self.s.units.as_ref().and_then(|i| i.timers_unread()) {
            let mut said = Vec::new();
            self.conditions
                .timers_unread(&self.s.device, now_ms, unread, &mut said);
            self.say(said, now_ms, outs);
        }
        let Some((at, timers)) = self
            .s
            .units
            .as_ref()
            .and_then(|i| i.timers_since(self.timers_seen_ms))
        else {
            return;
        };
        self.timers_seen_ms = at;
        let mut said = Vec::new();
        let key = &self.name_key;
        let mut scrub =
            |name: &str| clean_name(name, |n| name_tag(key, n)).unwrap_or_else(|| name.to_string());
        self.conditions
            .timers(&self.s.device, at, &timers, &mut scrub, &mut said);
        self.say(said, now_ms, outs);
    }

    fn trends(&mut self, e: &Event, now_ms: i64, outs: &mut Vec<Out>) {
        let (metric, subject, value) = match e.fields.get("sample").map(String::as_str) {
            Some("metrics") => match e
                .fields
                .get("mem_used_pct")
                .and_then(|v| v.parse::<f64>().ok())
            {
                Some(v) => ("mem_used_pct", "memory".to_string(), v),
                None => return,
            },
            Some("disk") => match (
                e.fields.get("mount"),
                e.fields.get("used_pct").and_then(|v| v.parse::<f64>().ok()),
            ) {
                (Some(m), Some(v)) => ("disk_used_pct", m.clone(), v),
                _ => return,
            },
            _ => return,
        };
        // FT-1579: a Mac keeps memory full on purpose, so its use rising is
        // no leak; its own pressure reading says when it is short.
        if metric == "mem_used_pct" && self.s.os.as_deref() == Some("macos") {
            return;
        }
        let key = format!("{metric}|{subject}");
        let threshold = self.s.trend_threshold;
        let horizon = self.s.trend_horizon_ms;
        if !self.series.contains_key(&key) && self.series.len() >= MAX_SERIES {
            return;
        }
        let series = self.series.entry(key).or_default();
        // Too soon after the last point, either way round: a small step back
        // of the clock is waited out, a large one starts again below
        // (FT-1582: it used to stall until the clock caught up).
        if series
            .points
            .back()
            .is_some_and(|(t, _)| (e.time_ms - *t).abs() < SERIES_STEP_MS)
        {
            return;
        }
        // A clock that went back, or a long silence: start the history again,
        // and say so once, so a missing trend has an explanation.
        let restarted = series
            .points
            .back()
            .filter(|(t, _)| e.time_ms <= *t || e.time_ms - *t > TREND_GAP_MS)
            .map(|(t, _)| e.time_ms - *t);
        if let Some(gap) = restarted {
            series.points.clear();
            series.last_alert_ms = None;
            let why = if gap <= 0 {
                "the clock went back".to_string()
            } else {
                format!("no sample for {} h", gap / 3_600_000)
            };
            let note = Event::new(
                &self.s.device,
                Source::Metrics,
                e.time_ms,
                Severity::Info,
                format!("trend history for {metric} on {subject} restarted: {why}"),
            )
            .with_field("detector", "trend_history")
            .with_field("metric", metric.to_string())
            .with_field("subject", subject.clone())
            .with_template(detector_template(&["trend_history", metric, &subject]));
            outs.push(Out::Event(note));
        }
        series.points.push_back((e.time_ms, value));
        while series.points.len() > SERIES_POINTS {
            series.points.pop_front();
        }
        // Already reported as full or short: "it will be" adds nothing.
        let already = if metric == "mem_used_pct" {
            self.conditions.memory_is_short()
        } else {
            self.conditions.disk_is_full(&subject)
        };
        if already {
            return;
        }
        // Nothing is said until a day of samples exists, and not while the
        // value is under the floor: a trend that cannot matter yet is noise.
        if value < TREND_FLOOR_PCT {
            return;
        }
        let day_start = e.time_ms - TREND_MIN_SPAN_MS;
        let pts: Vec<(i64, f64)> = series
            .points
            .iter()
            .copied()
            .filter(|(t, _)| *t >= day_start)
            .collect();
        let spans_a_day = series
            .points
            .front()
            .is_some_and(|(t, _)| e.time_ms - *t >= TREND_MIN_SPAN_MS - SERIES_STEP_MS);
        if !spans_a_day || pts.len() < TREND_MIN_POINTS {
            return;
        }
        if let TrendVerdict::Rising { eta_ms, .. } =
            time_to_threshold(&pts, threshold, e.time_ms, 0.8)
            && eta_ms <= horizon
            && series
                .last_alert_ms
                .is_none_or(|t| now_ms - t >= TREND_REPEAT_MS)
        {
            series.last_alert_ms = Some(now_ms);
            let f = Finding::Trend {
                metric: metric.to_string(),
                subject,
                threshold,
                eta_ms,
            }
            .to_event(&self.s.device, e.time_ms);
            self.admit(f, now_ms, outs);
        }
    }

    /// Close every dedup window older than the window.
    pub fn tick(&mut self, now_ms: i64) -> Vec<Out> {
        self.started_ms = self.started_ms.min(now_ms);
        let mut outs = Vec::new();
        let due: Vec<String> = self
            .pending
            .iter()
            .filter(|(_, p)| due(now_ms, p.opened_ms, self.s.dedup_window_ms))
            .map(|(k, _)| k.clone())
            .collect();
        for k in due {
            if let Some(p) = self.pending.remove(&k) {
                self.close(p, now_ms, &mut outs);
            }
        }
        self.end_of_windows(now_ms, &mut outs);
        self.jobs(now_ms, &mut outs);
        outs
    }

    /// Close every window (on shutdown).
    pub fn flush(&mut self, now_ms: i64) -> Vec<Out> {
        let mut outs = Vec::new();
        let all = std::mem::take(&mut self.pending);
        for (_, p) in all {
            self.close(p, now_ms, &mut outs);
        }
        outs
    }
}
