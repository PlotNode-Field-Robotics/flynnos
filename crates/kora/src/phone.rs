//! Kora's phone notices (FT-2014): the few incidents worth a buzz, sent to
//! the Home Assistant companion app. Off unless `[kora] phone = true`.
//!
//! **Only an allow-list is ever sent** ([`Class`]): an always-on device that
//! went quiet, storage hardware trouble, a service the map expects that is
//! not running, a disk that is nearly full, one notice for a problem on
//! several devices, and anything else Kora rates urgent (the old alert event
//! is off while this is on, so nothing urgent may be left without a way).
//! Updates and restarts go into one short digest a day. Everything else stays
//! in FlynnOS.
//!
//! **At night** (Flynn's rule, 2026-12-30) only a silent device, a disk
//! fault, a problem on several devices and a FlynnOS service failing
//! ([`WAKING_UNITS`]) wake him. Kora runs inside `flynnosd`: while
//! that is down she sends nothing. A dead FlynnOS is reported by the Home
//! Assistant watcher (`flynnos_down_notice`), outside this program.
//!
//! **One notice per loop.** A waking unit is followed by device and unit, not
//! by incident, until state reports show it running again. A notice that was
//! due is owed until Home Assistant takes it, for a day.
//!
//! **Before a notice goes:**
//! * it has been open on every look for [`HOLD_MS`] (hardware trouble goes
//!   at once);
//! * nobody is working on the device: no planned-work window
//!   ([`crate::windows`]) and no job of the device tool ([`crate::jobs`]),
//!   nor for [`SETTLE_MS`] after one (hardware trouble still goes);
//! * it is not snoozed, and at night (22:00 to 07:00) it is one that wakes;
//! * fewer than [`PER_HOUR`] notices went this hour.
//!
//! One notice per problem (the same tag replaces it), a reminder after four
//! hours for the ones that wake and a day for the rest, and a quiet "cleared"
//! when the problem is over.
//!
//! **The words are fixed**, with the device's name from its FlynnOS record.
//! No log text, no AI text (RL-52). A notice counts as sent only when Home
//! Assistant took it.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::model::{IncidentKind, IncidentRecord};
use crate::{Kora, Level, files, jobs, lock, windows};
use kora_core::wire::{IncidentEvent, Urgency};

/// How long a problem must have been there, on every look.
pub const HOLD_MS: i64 = 10 * 60 * 1000;
/// How long after work on a device ends it still counts as worked on.
pub const SETTLE_MS: i64 = 10 * 60 * 1000;
/// Most notices in one hour; past it, one summary.
pub const PER_HOUR: usize = 6;
const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 24 * HOUR_MS;
/// The day Flynn decides whether to keep Kora, by the alerts marked on her
/// page (F-149).
pub const DECIDE_ON: &str = "2027-01-14";
/// Most alerts kept for the page; the oldest go first.
const ALERTS_KEPT: usize = 500;
/// A send that was not confirmed is tried again after this, then after twice
/// as long each time, up to an hour.
const RETRY_MS: i64 = 5 * 60 * 1000;
/// Most sends in one tick: they run in Kora's tick thread.
const SENDS_PER_TICK: usize = 2;
/// Past this, the rest wait for the next tick.
const TICK_BUDGET: std::time::Duration = std::time::Duration::from_secs(10);
/// Quiet from this local hour...
const QUIET_FROM_H: i64 = 22;
/// ...until this one.
const QUIET_TO_H: i64 = 7;
/// The digest goes between these local seconds of the day (08:30 to 12:00).
const DIGEST_FROM_S: i64 = 8 * 3600 + 1800;
const DIGEST_TO_S: i64 = 12 * 3600;
/// The state file in Kora's folder.
const FILE: &str = "phone.json";

/// Playbooks for storage hardware and file system faults.
const DISK: &[&str] = &[
    "smart_worsening",
    "mac_smart_failing",
    "disk_io_errors",
    "ext4_errors",
    "fs_readonly",
    "usb_drive_dropped",
];
/// The closed list of units whose failing wakes (Flynn's rule: a FlynnOS
/// service down on ARCADE): the FlynnOS service, and the two in front of it
/// without which the Portal cannot be reached (Caddy and the resolver). A
/// restart loop, or an expected one that is not running, wakes; a single
/// failure it came back from does not. The other FlynnOS units do not wake.
pub const WAKING_UNITS: [&str; 3] = [
    "flynnosd.service",
    "caddy.service",
    "flynnos-resolver.service",
];
/// A unit with no failure line for this long may have recovered.
const LOOP_QUIET_MS: i64 = 5 * 60 * 1000;
/// ...and has, once every state report for this long had it active.
pub(crate) const LOOP_STEADY_MS: i64 = 2 * kora_core::expect::REPORT_EVERY_MS;
/// Unclean starts of `flynnosd` this close together are a crash loop.
const CRASH_WINDOW_MS: i64 = 10 * 60 * 1000;
/// This many of them.
const CRASHES: usize = 3;
/// The crash loop's own notice is not tried again sooner than this, also by
/// a new process.
const CRASH_AGAIN_MS: i64 = 10 * 60 * 1000;
/// The one key of "FlynnOS is looping or down": the crash count and the
/// loop seen in `flynnosd`'s lines are two inputs to the same notice.
const SELF_KEY: &str = "self:flynnosd";
/// What systemd's and the Tentacle's restart-loop lines say (the shapes of
/// the `restart_loop` playbook).
const LOOP_WORDS: [&str; 4] = [
    "restart loop",
    "restart counter is at",
    "too quickly",
    "start-limit-hit",
];
/// The loop lines after which systemd starts it no more: it stays down, and
/// quiet is not recovery.
const GAVE_UP_WORDS: [&str; 2] = ["too quickly", "start-limit-hit"];
/// Playbooks of the daily digest, with the words for each.
const DIGEST: &[(&str, &str)] = &[
    ("security_updates_waiting", "security updates waiting"),
    ("mac_updates_waiting", "updates waiting"),
    ("held_packages", "packages held back"),
    ("reboot_needed", "a restart needed"),
    ("disk_filling_trend", "a disk filling up"),
];

/// Where notices go (flynnosd: Home Assistant's REST API).
pub trait PhoneSink {
    /// Call `service` (such as `notify.mobile_app_x`) with `data`. `Ok` only
    /// when Home Assistant took it.
    fn send(&self, service: &str, data: &Value) -> Result<(), String>;

    /// The service is shutting down: start no more sends.
    fn stopping(&self) -> bool {
        false
    }
}

/// Is this line about one of [`WAKING_UNITS`]? By the line's unit, not its
/// words: the Tentacle's own loop line does not name the unit.
fn of_waking_unit(r: &IncidentRecord, e: &IncidentEvent) -> bool {
    r.units
        .get(&e.fingerprint)
        .is_some_and(|u| WAKING_UNITS.contains(&u.as_str()))
}

fn says(e: &IncidentEvent, words: &[&str]) -> bool {
    let m = e.message.to_ascii_lowercase();
    words.iter().any(|w| m.contains(w))
}

/// A waking unit that the map expects is not running.
fn waking_down(r: &IncidentRecord) -> bool {
    r.playbooks.iter().any(|p| p == kora_core::expect::PLAYBOOK)
        && r.events.iter().any(|e| of_waking_unit(r, e))
}

/// A waking unit is in a restart loop.
fn waking_loop(r: &IncidentRecord) -> bool {
    r.playbooks.iter().any(|p| p == "restart_loop")
        && r.events
            .iter()
            .any(|e| of_waking_unit(r, e) && says(e, &LOOP_WORDS))
}

/// What the incidents say now about one waking unit on one device.
#[derive(Debug, Clone, Default)]
struct UnitSeen {
    /// The loop as these incidents have it.
    now: Loop,
    /// An open incident says it loops or is down: worth remembering.
    failing: bool,
    /// Expected, and not running.
    down: bool,
}

/// One waking unit that looped or went down, until it is shown to be back.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Loop {
    device: String,
    unit: String,
    /// The incident to open.
    incident: String,
    /// The last failure line about it, in any incident.
    last_ms: i64,
    /// How many failure lines.
    lines: u64,
    /// systemd said it starts it no more.
    gave_up: bool,
}

/// What a remembered loop means now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LoopNow {
    /// Still failing as far as can be told; `unsure` when only silence since
    /// one line, which proves neither.
    Failing { down: bool, unsure: bool },
    /// Its repeated lines stopped: nothing more to say, but not shown back.
    Quiet,
    /// Running in every report: it is over.
    Back,
    /// Nothing heard for a day: forgotten, without saying it is over.
    Forgotten,
}

fn loop_now(l: &Loop, down: bool, steady: bool, now_ms: i64) -> LoopNow {
    let age = now_ms.saturating_sub(l.last_ms);
    if down {
        return LoopNow::Failing {
            down,
            unsure: false,
        };
    }
    let quiet = age > LOOP_QUIET_MS;
    if quiet && steady {
        LoopNow::Back
    } else if age > DAY_MS {
        LoopNow::Forgotten
    } else if quiet && !l.gave_up && l.lines >= 2 {
        LoopNow::Quiet
    } else {
        LoopNow::Failing {
            down,
            unsure: quiet,
        }
    }
}

/// Add what one incident says about the waking units of its device.
fn see_units(units: &mut BTreeMap<String, UnitSeen>, r: &IncidentRecord, now_ms: i64) {
    let looped = r.playbooks.iter().any(|p| p == "restart_loop");
    let expected = r.playbooks.iter().any(|p| p == kora_core::expect::PLAYBOOK);
    let Some(device) = r.devices.first() else {
        return;
    };
    for e in &r.events {
        let Some(unit) = r.units.get(&e.fingerprint) else {
            continue;
        };
        if !of_waking_unit(r, e) {
            continue;
        }
        let failing = r.is_open() && (expected || (looped && says(e, &LOOP_WORDS)));
        // old history says nothing about a loop now
        if !failing && now_ms.saturating_sub(e.last_ms) > HOUR_MS {
            continue;
        }
        let u = units.entry(format!("loop:{device}:{unit}")).or_default();
        u.now.device.clone_from(device);
        u.now.unit.clone_from(unit);
        u.now.last_ms = u.now.last_ms.max(e.last_ms);
        u.now.lines = u.now.lines.saturating_add(e.count);
        u.now.gave_up |= says(e, &GAVE_UP_WORDS);
        u.down |= expected && r.is_open();
        if failing {
            u.failing = true;
            u.now.incident.clone_from(&r.id);
        }
    }
}

/// The key one unit's loop is told under.
fn notice_key(device: &str, unit: &str) -> String {
    if unit == WAKING_UNITS[0] {
        SELF_KEY.to_string()
    } else {
        format!("loop:{device}:{unit}")
    }
}

/// The kinds of problem that may reach the phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Class {
    Silent,
    Disk,
    Service,
    Full,
    Several,
    /// One of [`WAKING_UNITS`] is in a restart loop or not running. A dead
    /// `flynnosd` is reported from outside.
    Core,
    /// Urgent, and none of the above.
    Urgent,
}

impl Class {
    /// Worth waking somebody.
    fn wakes(self) -> bool {
        matches!(
            self,
            Class::Silent | Class::Disk | Class::Several | Class::Core
        )
    }

    /// Does the incident closing mean the problem is over? A hardware
    /// fault's incident closes when its lines stop, which proves nothing.
    fn can_clear(self) -> bool {
        !matches!(self, Class::Disk | Class::Urgent)
    }

    fn title(self, who: &str) -> String {
        match self {
            Class::Silent => format!("{who}: not answering"),
            Class::Disk => format!("{who}: disk trouble"),
            Class::Service => format!("{who}: a service is down"),
            Class::Full => format!("{who}: a disk is nearly full"),
            Class::Several => format!("{who}: the same problem"),
            Class::Urgent => format!("{who}: urgent problem"),
            Class::Core => format!("{who}: FlynnOS may be out of reach"),
        }
    }

    fn what_is_wrong(self) -> &'static str {
        match self {
            Class::Silent => "Not answering",
            Class::Disk => "Disk trouble",
            Class::Service => "A service is down",
            Class::Full => "A disk is nearly full",
            Class::Several => "The same problem on several devices",
            Class::Core => "FlynnOS may be out of reach",
            Class::Urgent => "Urgent problem",
        }
    }

    /// The one short thing to do, on the row of the Portal page. Advice from
    /// the kind of problem, never a guessed cause.
    fn first_step(self) -> &'static str {
        match self {
            Class::Silent => "Check it has power and network",
            Class::Disk => "Check the disk and its cable",
            Class::Service => "Check the service on it",
            Class::Full => "Free up space on it",
            Class::Several => "Check the router and internet",
            Class::Core => "Check it on this device",
            Class::Urgent => "Check the device",
        }
    }

    /// What to do, as the Portal page says it: the reader is already there,
    /// so it does not send them to Kora or FlynnOS.
    fn on_the_page(self) -> &'static str {
        match self {
            Class::Disk => "Storage reported a fault. Check the disk and its cable.",
            Class::Service => "Something that should be running is not.",
            Class::Several => "Check the router and internet first.",
            Class::Urgent => "Kora rates this urgent. Check the device.",
            other => other.what_to_do(),
        }
    }

    fn what_to_do(self) -> &'static str {
        match self {
            Class::Silent => "No sign of life for 10 minutes. Check its power and network.",
            Class::Disk => {
                "Storage reported a fault. Open Kora, then check the disk and its cable."
            }
            Class::Service => "Something that should be running is not. Open Kora to see what.",
            Class::Full => "Free some space or add a disk.",
            Class::Several => "Check the router and internet first, then open Kora.",
            Class::Urgent => "Kora rates a problem urgent. Open FlynnOS to see what it is.",
            Class::Core => {
                "A service FlynnOS needs is down or keeps restarting. Check it on this device."
            }
        }
    }

    /// Which class an incident is, if it may reach the phone at all.
    /// `server`: the incident's device may be ARCADE, where [`WAKING_UNITS`]
    /// wake.
    fn of(r: &IncidentRecord, sleepy: &[String], server: bool) -> Option<Class> {
        let has = |p: &str| r.playbooks.iter().any(|x| x == p);
        match r.kind {
            IncidentKind::Silence => {
                (!r.devices.iter().all(|d| sleepy.contains(d))).then_some(Class::Silent)
            }
            IncidentKind::Cross => (r.urgency == Urgency::Urgent).then_some(Class::Several),
            IncidentKind::Events => {
                if DISK.iter().any(|p| has(p)) {
                    Some(Class::Disk)
                } else if server && (waking_loop(r) || waking_down(r)) {
                    Some(Class::Core)
                } else if has(kora_core::expect::PLAYBOOK) {
                    Some(Class::Service)
                } else if has("disk_full") {
                    Some(Class::Full)
                } else if r.urgency == Urgency::Urgent {
                    Some(Class::Urgent)
                } else {
                    None
                }
            }
        }
    }
}

/// One problem the phone may be told about, as it is now.
#[derive(Debug, Clone)]
struct Fact {
    /// The incident fingerprint: one notice per problem.
    key: String,
    incident: String,
    class: Class,
    /// Told without [`HOLD_MS`]: it already waited, or cannot.
    at_once: bool,
    /// Not known to be still so: told once, with no reminder.
    unsure: bool,
    /// Device names, from their records.
    who: String,
    devices: Vec<String>,
    urgency: Urgency,
}

/// The longest notices about one problem stay stopped, "Got it" included.
const SNOOZE_MAX_H: u32 = 24 * 30;

/// Stopped notices: until when, and how bad it was then. Worse ends it.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct Snooze {
    until_ms: i64,
    urgency: Urgency,
    devices: usize,
}

/// A notice that went.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Sent {
    incident: String,
    class: Class,
    who: String,
    at_ms: i64,
}

/// One problem notice Home Assistant took, kept for the page: what it was
/// about, how long it lasted, and whether Flynn says it was worth it. A
/// reminder, a "cleared", a summary and the digest are not alerts.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Alert {
    id: String,
    /// The problem, as [`State::sent`] names it.
    key: String,
    incident: String,
    class: Class,
    who: String,
    /// When it was handed over.
    at_ms: i64,
    /// When the problem was first seen.
    since_ms: i64,
    /// When it was first seen to be over.
    #[serde(default)]
    ended_ms: Option<i64>,
    /// The end shows the problem gone. A hardware fault's lines stopping
    /// does not.
    #[serde(default)]
    cleared: bool,
    /// It was over before Home Assistant took the notice.
    #[serde(default)]
    late: bool,
    /// Flynn's own mark. Kora's scoring and agents do not touch it.
    #[serde(default)]
    worth: Option<bool>,
}

/// What the phone has been told; `phone.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct State {
    /// When each problem was first seen, while it lasts.
    seen: BTreeMap<String, i64>,
    sent: BTreeMap<String, Sent>,
    /// When each problem last cleared (the alert cooldown).
    cleared: BTreeMap<String, i64>,
    /// Problem to the stop put on its notices.
    snoozed: BTreeMap<String, Snooze>,
    /// When the notices of the last hour went.
    hour: Vec<i64>,
    more_ms: i64,
    digest_day: String,
    retry_after_ms: i64,
    /// Sends in a row that were not confirmed.
    failures: u32,
    /// Notices that were due and have not been handed over yet.
    owed: BTreeMap<String, Owed>,
    /// The waking units that looped or went down and are not shown back.
    loops: BTreeMap<String, Loop>,
    /// The last line of each loop that is over: its incident can stay open a
    /// while, and must not start it again.
    over: BTreeMap<String, i64>,
    /// `flynnosd` is running: still set at a start means it did not stop.
    running: bool,
    /// The starts that found it still set.
    crashes: Vec<i64>,
    /// When the crash loop's notice was last tried.
    crash_tried_ms: i64,
    /// The alerts handed over, oldest first.
    alerts: Vec<Alert>,
    /// The number of the next one.
    next_alert: u64,
}

impl State {
    /// Keep one alert. A problem has one while it lasts: telling it again
    /// adds none.
    fn keep(&mut self, mut a: Alert) {
        if self
            .alerts
            .iter()
            .any(|x| x.key == a.key && x.ended_ms.is_none())
        {
            return;
        }
        self.next_alert += 1;
        a.id = format!("al-{}", self.next_alert);
        self.alerts.push(a);
        let over = self.alerts.len().saturating_sub(ALERTS_KEPT);
        self.alerts.drain(..over);
    }

    /// Notices sent before alerts were kept are alerts too.
    fn keep_sent(&mut self) {
        if self.next_alert > 0 {
            return;
        }
        let mut sent: Vec<(String, Sent)> = self.sent.clone().into_iter().collect();
        sent.sort_by_key(|(_, s)| s.at_ms);
        for (key, s) in sent {
            self.keep(Alert::of(key, &s, s.at_ms));
        }
    }
}

impl Alert {
    fn of(key: String, s: &Sent, since_ms: i64) -> Alert {
        Alert {
            id: String::new(),
            key,
            incident: s.incident.clone(),
            class: s.class,
            who: s.who.clone(),
            at_ms: s.at_ms,
            since_ms,
            ended_ms: None,
            cleared: false,
            late: false,
            worth: None,
        }
    }
}

/// A notice that was due and has not gone.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Owed {
    incident: String,
    class: Class,
    who: String,
    since_ms: i64,
}

impl State {
    /// The saved state, and why it could not be read if it is there but
    /// unreadable (then it starts empty, and open problems are told again).
    pub(crate) fn load(dir: &std::path::Path) -> (State, Option<String>) {
        let path = dir.join(FILE);
        if !path.exists() {
            return (State::default(), None);
        }
        let read = files::read_capped(&path, 1 << 20)
            .map_err(|e| e.to_string())
            .and_then(|b| serde_json::from_slice::<State>(&b).map_err(|e| e.to_string()));
        match read {
            Ok(mut s) => {
                s.keep_sent();
                (s, None)
            }
            Err(e) => (State::default(), Some(e)),
        }
    }
}

#[derive(Debug, Clone)]
enum Done {
    Sent(String, Sent),
    Cleared(String),
    More,
    Digest(String),
    Late(String),
}

struct Now<'a> {
    ms: i64,
    /// Seconds since local midnight.
    day_s: i64,
    day: &'a str,
    cooldown_ms: i64,
    /// Fingerprints of every open incident, told or not.
    alive: BTreeSet<String>,
}

/// One notification. `snooze` only for an incident's problem notice, whose
/// URL already has `?id=`.
fn notice(
    tag: &str,
    title: &str,
    message: &str,
    level: &str,
    url: Option<&str>,
    snooze: bool,
) -> Value {
    let mut data = json!({
        "tag": tag,
        "group": "kora",
        "push": {"interruption-level": level},
    });
    if let Some(u) = url {
        data["url"] = json!(u);
        if snooze {
            data["actions"] = json!([
                {"action": "URI", "title": "Open", "uri": u},
                {"action": "URI", "title": "Snooze", "uri": format!("{u}&do=snooze")},
            ]);
        }
    }
    json!({"title": title, "message": message, "data": data})
}

fn url_of(portal: Option<&str>, incident: &str) -> Option<String> {
    portal.map(|p| {
        if incident.is_empty() {
            format!("{p}/kora")
        } else {
            format!("{p}/kora?id={incident}")
        }
    })
}

fn tag_of(key: &str) -> String {
    format!("kora-{}", kora_core::hash::id("", &[key]))
}

/// The notices to send now, each with what to remember once it went. Changes
/// only what needs no send: when a problem was first seen, and old entries.
fn plan(
    st: &mut State,
    facts: &[Fact],
    busy: &BTreeSet<String>,
    digest: &[String],
    now: &Now<'_>,
    portal: Option<&str>,
) -> Vec<(Value, Done)> {
    let open: BTreeSet<&str> = facts.iter().map(|f| f.key.as_str()).collect();
    st.seen.retain(|k, _| open.contains(k.as_str()));
    for f in facts {
        st.seen.entry(f.key.clone()).or_insert(now.ms);
    }
    st.hour.retain(|t| now.ms.saturating_sub(*t) < HOUR_MS);
    st.cleared
        .retain(|_, t| now.ms.saturating_sub(*t) < now.cooldown_ms);
    // a problem is over only when no open incident has it: one that joined a
    // notice for several devices is no longer told by itself, but goes on
    let alive = |k: &str| open.contains(k) || now.alive.contains(k);
    // a snooze ends by its time, or with its problem
    st.snoozed.retain(|k, s| now.ms < s.until_ms && alive(k));
    // worse than when it was stopped: told again, at once
    for f in facts {
        if st
            .snoozed
            .get(&f.key)
            .is_some_and(|s| f.urgency > s.urgency || f.devices.len() > s.devices)
        {
            st.snoozed.remove(&f.key);
            st.sent.remove(&f.key);
        }
    }
    // a hardware fault's notice is remembered for a day after it went
    st.sent
        .retain(|k, s| alive(k) || s.class.can_clear() || now.ms.saturating_sub(s.at_ms) < DAY_MS);
    st.owed
        .retain(|_, o| now.ms.saturating_sub(o.since_ms) < DAY_MS);
    for a in &mut st.alerts {
        if a.ended_ms.is_none() && !alive(&a.key) {
            a.ended_ms = Some(now.ms);
            a.cleared = a.class.can_clear();
        }
    }
    let night = now.day_s >= QUIET_FROM_H * 3600 || now.day_s < QUIET_TO_H * 3600;
    let mut out = Vec::new();

    let mut room = PER_HOUR.saturating_sub(st.hour.len());
    let mut held = 0usize;
    // the ones that wake go first, should the hour be nearly full
    let mut ordered: Vec<&Fact> = facts.iter().collect();
    ordered.sort_by_key(|f| (!f.class.wakes(), f.key != SELF_KEY, f.key.clone()));
    for f in ordered {
        let hard = f.class == Class::Disk;
        let held_long_enough = hard
            || f.at_once
            || st
                .seen
                .get(&f.key)
                .is_some_and(|t| now.ms.saturating_sub(*t) >= HOLD_MS);
        if !held_long_enough
            || (!hard && f.devices.iter().any(|d| busy.contains(d)))
            || st.snoozed.contains_key(&f.key)
            || (night && !f.class.wakes())
            || st.cleared.contains_key(&f.key)
        {
            continue;
        }
        if f.key == SELF_KEY && now.ms.saturating_sub(st.crash_tried_ms) < CRASH_AGAIN_MS {
            continue;
        }
        let again = match st.sent.get(&f.key) {
            None => false,
            Some(s) => {
                if f.unsure {
                    continue;
                }
                let every = if f.class.wakes() { 4 * HOUR_MS } else { DAY_MS };
                if now.ms.saturating_sub(s.at_ms) < every {
                    continue;
                }
                true
            }
        };
        if room == 0 {
            held += 1;
            continue;
        }
        room -= 1;
        let title = f.class.title(&f.who);
        let title = if again {
            format!("Still: {title}")
        } else {
            title
        };
        let n = notice(
            &tag_of(&f.key),
            &title,
            f.class.what_to_do(),
            if f.class.wakes() {
                "time-sensitive"
            } else {
                "active"
            },
            url_of(portal, &f.incident).as_deref(),
            !f.incident.is_empty(),
        );
        let s = Sent {
            incident: f.incident.clone(),
            class: f.class,
            who: f.who.clone(),
            at_ms: now.ms,
        };
        out.push((n, Done::Sent(f.key.clone(), s)));
    }
    for (key, o) in &st.owed {
        if night || room == 0 || alive(key) || st.snoozed.contains_key(key) {
            continue;
        }
        room -= 1;
        let n = notice(
            &tag_of(key),
            &format!("Earlier: {}", o.class.title(&o.who)),
            "Kora could not send this when it happened. Open Kora to see if it is still so.",
            "active",
            url_of(portal, &o.incident).as_deref(),
            false,
        );
        out.push((n, Done::Late(key.clone())));
    }
    for (key, s) in &st.sent {
        if room > 0 && !alive(key) && s.class.can_clear() {
            room -= 1;
            let n = notice(
                &tag_of(key),
                &format!("Cleared: {}", s.class.title(&s.who)),
                "Kora no longer sees this problem.",
                "passive",
                url_of(portal, &s.incident).as_deref(),
                false,
            );
            out.push((n, Done::Cleared(key.clone())));
        }
    }
    if held > 0 && !night && now.ms.saturating_sub(st.more_ms) >= HOUR_MS {
        let n = notice(
            "kora-more",
            "Kora: more problems",
            &format!("{held} more are waiting. Open FlynnOS to see them."),
            "active",
            portal.map(|p| format!("{p}/kora")).as_deref(),
            false,
        );
        out.push((n, Done::More));
    }

    if (DIGEST_FROM_S..DIGEST_TO_S).contains(&now.day_s)
        && st.digest_day != now.day
        && !digest.is_empty()
        && room > 0
    {
        let n = notice(
            "kora-digest",
            "Kora today",
            &digest.join("\n"),
            "passive",
            portal.map(|p| format!("{p}/kora")).as_deref(),
            false,
        );
        out.push((n, Done::Digest(now.day.to_string())));
    }
    if now.ms < st.retry_after_ms {
        // due while Home Assistant is not taking them
        for (_, done) in &out {
            owe(st, done, now.ms);
        }
        return Vec::new();
    }
    out
}

/// A problem notice that could not be handed over: kept until it is, should
/// the problem end first. Not a reminder: that problem was told.
fn owe(st: &mut State, done: &Done, now_ms: i64) {
    if let Done::Sent(key, s) = done
        && !st.sent.contains_key(key)
    {
        st.owed.entry(key.clone()).or_insert_with(|| Owed {
            incident: s.incident.clone(),
            class: s.class,
            who: s.who.clone(),
            since_ms: now_ms,
        });
    }
}

/// Home Assistant took a notice: remember it. Each one counts in the hour.
fn went(st: &mut State, done: Done, now_ms: i64) {
    st.failures = 0;
    st.hour.push(now_ms);
    match done {
        Done::Sent(key, s) => {
            let since = st.seen.get(&key).copied().unwrap_or(now_ms);
            st.keep(Alert::of(key.clone(), &s, since));
            st.owed.remove(&key);
            st.sent.insert(key, s);
        }
        Done::Cleared(key) => {
            st.sent.remove(&key);
            st.cleared.insert(key, now_ms);
        }
        Done::More => st.more_ms = now_ms,
        Done::Digest(day) => st.digest_day = day,
        Done::Late(key) => {
            if let Some(o) = st.owed.remove(&key) {
                let s = Sent {
                    incident: o.incident,
                    class: o.class,
                    who: o.who,
                    at_ms: now_ms,
                };
                let mut a = Alert::of(key, &s, o.since_ms);
                a.ended_ms = Some(now_ms);
                a.late = true;
                st.keep(a);
            }
        }
    }
}

/// A send that was not confirmed: it may or may not have arrived, so it counts
/// in the hour, and the next try waits longer each time.
fn not_confirmed(st: &mut State, now_ms: i64) {
    st.failures = st.failures.saturating_add(1);
    st.hour.push(now_ms);
    let wait = RETRY_MS.saturating_mul(1 << (st.failures - 1).min(4));
    st.retry_after_ms = now_ms.saturating_add(wait.min(HOUR_MS));
}

impl Kora {
    /// The problems the phone may be told about, the digest's lines, and the
    /// fingerprints of every open incident.
    fn phone_facts(
        &self,
        now_ms: i64,
        state: &std::sync::Mutex<State>,
    ) -> (Vec<Fact>, Vec<String>, BTreeSet<String>) {
        let name = |d: &str| {
            let n = self
                .directory
                .device(d)
                .map(|i| i.name)
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| d.to_string());
            crate::enrol_safe(&n, 40)
        };
        let g = lock(&self.inner);
        let all: Vec<&IncidentRecord> = g.real.incidents().collect();
        // a problem on several devices lasts while any of its members does
        let lasting_cross: BTreeSet<&str> = all
            .iter()
            .filter(|r| r.kind == IncidentKind::Cross && r.urgency == Urgency::Urgent)
            .filter(|x| {
                x.is_open()
                    || all
                        .iter()
                        .any(|m| m.is_open() && m.cross.as_deref() == Some(x.id.as_str()))
            })
            .map(|r| r.id.as_str())
            .collect();
        let mut facts: BTreeMap<String, Fact> = BTreeMap::new();
        let mut units: BTreeMap<String, UnitSeen> = BTreeMap::new();
        let mut digest: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
        for r in &all {
            if r.kind == IncidentKind::Events
                && r.devices.iter().any(|d| g.real.may_be_server(d, now_ms))
            {
                see_units(&mut units, r, now_ms);
            }
            if r.is_open() {
                for (p, words) in DIGEST {
                    if r.playbooks.iter().any(|x| x == p) {
                        digest
                            .entry(words)
                            .or_default()
                            .extend(r.devices.iter().map(|d| name(d)));
                    }
                }
            }
            let lasting = if r.kind == IncidentKind::Cross {
                lasting_cross.contains(r.id.as_str())
            } else {
                r.is_open()
                    && !r
                        .cross
                        .as_deref()
                        .is_some_and(|x| lasting_cross.contains(x))
            };
            if !lasting {
                continue;
            }
            let server = r.devices.iter().any(|d| g.real.may_be_server(d, now_ms));
            let Some(class) = Class::of(r, &self.cfg.sleepy_devices, server) else {
                continue;
            };
            // a loop is told per unit, below. An urgent incident that holds
            // more than the loop's own lines is told as urgent too.
            let class = if class != Class::Core {
                class
            } else if r.urgency == Urgency::Urgent && !r.events.iter().all(|e| of_waking_unit(r, e))
            {
                Class::Urgent
            } else {
                continue;
            };
            let who = if class == Class::Several {
                format!("{} devices", r.devices.len())
            } else {
                r.devices
                    .iter()
                    .map(|d| name(d))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            facts.insert(
                r.fingerprint.clone(),
                Fact {
                    key: r.fingerprint.clone(),
                    incident: r.id.clone(),
                    class,
                    at_once: false,
                    unsure: false,
                    who,
                    devices: r.devices.clone(),
                    urgency: r.urgency,
                },
            );
        }
        let mut alive: BTreeSet<String> = all
            .iter()
            .filter(|r| r.is_open())
            .map(|r| r.fingerprint.clone())
            .collect();
        let mut st = lock_state(state);
        for (key, u) in &units {
            let new = st.over.get(key).is_none_or(|t| u.now.last_ms > *t);
            if u.failing && new && !st.loops.contains_key(key) {
                st.loops.insert(key.clone(), u.now.clone());
            }
            if let Some(l) = st.loops.get_mut(key) {
                l.last_ms = l.last_ms.max(u.now.last_ms);
                l.lines = l.lines.max(u.now.lines);
                l.gave_up |= u.now.gave_up;
                if u.failing {
                    l.incident = u.now.incident.clone();
                }
            }
        }
        // another incident that is wholly about looping units is the same
        // loop, not a second notice. Never an urgent one.
        for r in &all {
            let covered = !r.events.is_empty()
                && r.devices.first().is_some_and(|d| {
                    r.events.iter().all(|e| {
                        r.units
                            .get(&e.fingerprint)
                            .is_some_and(|u| st.loops.contains_key(&format!("loop:{d}:{u}")))
                    })
                });
            if covered
                && r.urgency != Urgency::Urgent
                && facts
                    .get(&r.fingerprint)
                    .is_some_and(|f| f.class == Class::Service)
            {
                facts.remove(&r.fingerprint);
            }
        }
        let mut gone = Vec::new();
        let mut forgotten = Vec::new();
        for (key, l) in &st.loops {
            let down = units.get(key).is_some_and(|u| u.down);
            let steady = g.real.steady(&l.device, &l.unit, now_ms);
            let told_as = notice_key(&l.device, &l.unit);
            match loop_now(l, down, steady, now_ms) {
                LoopNow::Failing { down, unsure } => {
                    facts.insert(
                        told_as.clone(),
                        Fact {
                            key: told_as.clone(),
                            incident: l.incident.clone(),
                            class: Class::Core,
                            // down for ten minutes before its incident opened
                            at_once: down,
                            unsure,
                            who: name(&l.device),
                            devices: vec![l.device.clone()],
                            urgency: Urgency::Normal,
                        },
                    );
                    alive.insert(told_as);
                }
                LoopNow::Quiet => {
                    alive.insert(told_as);
                }
                LoopNow::Back => gone.push(key.clone()),
                LoopNow::Forgotten => forgotten.push(key.clone()),
            }
        }
        for key in gone {
            if let Some(l) = st.loops.remove(&key) {
                st.over.insert(key, l.last_ms);
            }
        }
        for key in forgotten {
            if let Some(l) = st.loops.remove(&key) {
                st.sent.remove(&notice_key(&l.device, &l.unit));
                st.over.insert(key, l.last_ms);
            }
        }
        st.over
            .retain(|_, t| now_ms.saturating_sub(*t) < 2 * DAY_MS);
        st.crashes
            .retain(|t| now_ms.saturating_sub(*t) < CRASH_WINDOW_MS);
        let looping = st.crashes.len() >= CRASHES
            || (st.sent.contains_key(SELF_KEY) && !st.crashes.is_empty());
        if looping {
            // fewer than that, after the notice: not proven again, so no
            // reminder from the count
            let proven = st.crashes.len() >= CRASHES;
            let f = facts.entry(SELF_KEY.to_string()).or_insert_with(|| Fact {
                key: SELF_KEY.to_string(),
                incident: String::new(),
                class: Class::Core,
                at_once: true,
                unsure: !proven,
                who: "The server".to_string(),
                devices: Vec::new(),
                urgency: Urgency::Normal,
            });
            // the count shows it now, whatever the lines can tell, and it
            // goes during planned work too
            if proven {
                f.at_once = true;
                f.unsure = false;
                f.devices.clear();
            }
            alive.insert(SELF_KEY.to_string());
        }
        drop(st);
        let lines = digest
            .into_iter()
            .map(|(words, who)| {
                let who: Vec<String> = who.into_iter().collect();
                format!("{}: {words}", who.join(", "))
            })
            .collect();
        (facts.into_values().collect(), lines, alive)
    }

    /// The devices somebody is working on, or just was.
    fn worked_on(&self, now_ms: i64) -> BTreeSet<String> {
        let during = |start: i64, end: i64| {
            now_ms >= start.saturating_sub(kora_core::planned::START_SKEW_MS)
                && now_ms < end.saturating_add(SETTLE_MS)
        };
        windows::read_all(&self.dir, now_ms)
            .into_iter()
            .filter(|w| during(w.start_ms, w.end_ms))
            .map(|w| w.device)
            .chain(
                jobs::read_all(&self.dir, now_ms)
                    .into_iter()
                    .filter(|j| during(j.start_ms, j.end_ms))
                    .map(|j| j.device),
            )
            .collect()
    }

    /// Send what is due to the phone. Nothing unless `[kora] phone` is on.
    /// Called after [`Kora::tick`]; the send is outside every lock.
    pub fn phone_tick(&self, now_ms: i64, sink: &dyn PhoneSink) {
        let Some(service) = self.cfg.phone_service.as_deref().filter(|_| self.cfg.phone) else {
            // switched off: a stop from before must not mute anything later
            let had = {
                let mut st = lock_state(&self.phone);
                let had = !st.snoozed.is_empty() || !st.owed.is_empty();
                st.snoozed.clear();
                st.owed.clear();
                had
            };
            if had {
                self.phone_save_or_warn();
            }
            return;
        };
        let (facts, digest, alive) = self.phone_facts(now_ms, &self.phone);
        let busy = self.worked_on(now_ms);
        let offset = self.home_offset.get().map_or(0, |f| f(now_ms));
        let day = (self.day)(now_ms);
        let now = Now {
            ms: now_ms,
            day_s: (now_ms.div_euclid(1000) + i64::from(offset)).rem_euclid(86_400),
            day: &day,
            cooldown_ms: i64::from(self.cfg.alert_cooldown_min).saturating_mul(60_000),
            alive,
        };
        let due = plan(
            &mut lock_state(&self.phone),
            &facts,
            &busy,
            &digest,
            &now,
            self.cfg.portal_url.as_deref(),
        );
        // saved before the send: a process that dies in it has still tried
        if due
            .iter()
            .any(|(_, d)| matches!(d, Done::Sent(k, _) if k == SELF_KEY))
        {
            lock_state(&self.phone).crash_tried_ms = now_ms;
        }
        self.phone_save_or_warn();
        let started = std::time::Instant::now();
        let mut due = due.into_iter().enumerate();
        while let Some((n, (data, done))) = due.next() {
            if n >= SENDS_PER_TICK {
                break;
            }
            if sink.stopping() || started.elapsed() >= TICK_BUDGET {
                break;
            }
            let title = data["title"].as_str().unwrap_or("").to_string();
            match sink.send(service, &data) {
                Ok(()) => {
                    if let Done::Sent(_, s) = &done
                        && !s.incident.is_empty()
                        && let Some(r) = lock(&self.inner).real.incident_mut(&s.incident)
                    {
                        r.alerted_ms = Some(now_ms);
                    }
                    went(&mut lock_state(&self.phone), done, now_ms);
                    // at once: a restart must not send it again
                    self.phone_save_or_warn();
                    self.log(
                        Level::Info,
                        &format!("kora: phone notice handed to Home Assistant: {title}"),
                    );
                }
                Err(e) => {
                    let first = {
                        let mut st = lock_state(&self.phone);
                        owe(&mut st, &done, now_ms);
                        for (_, (_, rest)) in due.by_ref() {
                            owe(&mut st, &rest, now_ms);
                        }
                        not_confirmed(&mut st, now_ms);
                        st.failures == 1
                    };
                    if first {
                        self.log(
                            Level::Warn,
                            &format!(
                                "kora: phone notice not confirmed by Home Assistant \
                                 (tried again later): {e}"
                            ),
                        );
                    }
                    break;
                }
            }
        }
        self.phone_save_or_warn();
    }

    /// The fixed words for an incident (the Portal page), for the kinds the
    /// phone is told about: what is wrong and what to do.
    pub(crate) fn advice(
        &self,
        r: &IncidentRecord,
        server: bool,
    ) -> Option<(&'static str, &'static str)> {
        Class::of(r, &self.cfg.sleepy_devices, server).map(|c| (c.what_is_wrong(), c.on_the_page()))
    }

    /// Kora's page: what is wrong now, by the very rule that picks what may
    /// go to the phone, and the alerts that went. Reading it changes nothing:
    /// the facts are worked out on a copy of the phone's state.
    pub fn page_view(&self, now_ms: i64) -> Value {
        let copy = std::sync::Mutex::new(lock_state(&self.phone).clone());
        let (facts, _, mut alive) = self.phone_facts(now_ms, &copy);
        let st = lock_state(&copy);
        alive.extend(facts.iter().map(|f| f.key.clone()));
        let on = self.phone_on();
        let (heard, mut wrong) = {
            let g = lock(&self.inner);
            let wrong: Vec<(i64, Value)> = facts
                .iter()
                .map(|f| {
                    let since = g
                        .real
                        .incident(&f.incident)
                        .map(|r| r.opened_ms)
                        .or_else(|| st.seen.get(&f.key).copied())
                        .or_else(|| st.crashes.first().copied())
                        .unwrap_or(now_ms);
                    let snoozed = st
                        .snoozed
                        .get(&f.key)
                        .filter(|s| {
                            on && s.until_ms > now_ms
                                && f.urgency <= s.urgency
                                && f.devices.len() <= s.devices
                        })
                        .map(|s| s.until_ms);
                    let row = json!({
                        "key": tag_of(&f.key),
                        "incident": f.incident,
                        "who": f.who,
                        "what": f.class.what_is_wrong(),
                        "first": f.class.first_step(),
                        "todo": f.class.on_the_page(),
                        "since_ms": since,
                        "snoozed_until": snoozed,
                    });
                    (since, row)
                })
                .collect();
            (g.hb.values().map(|h| h.last_ms).max(), wrong)
        };
        wrong.sort_by_key(|(since, _)| std::cmp::Reverse(*since));
        let alerts: Vec<Value> = st
            .alerts
            .iter()
            .rev()
            .map(|a| {
                json!({
                    "id": a.id,
                    "incident": a.incident,
                    "who": a.who,
                    "what": a.class.what_is_wrong(),
                    "at_ms": a.at_ms,
                    "since_ms": a.since_ms,
                    "ongoing": a.ended_ms.is_none() && alive.contains(&a.key),
                    "ended_ms": a.ended_ms,
                    "cleared": a.cleared,
                    "late": a.late,
                    "worth": a.worth,
                })
            })
            .collect();
        let ingest_off = self
            .ingest_off
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some();
        json!({
            "now_ms": now_ms,
            "heard_ms": heard,
            "ingest": if ingest_off { "off" } else { "on" },
            "phone": on,
            "wrong": wrong.into_iter().map(|(_, row)| row).collect::<Vec<_>>(),
            "alerts": alerts,
            "decide_on": DECIDE_ON,
            "undelivered": self.phone_owed(),
        })
    }

    /// Flynn's mark on one alert: worth it, not, or (`None`) no mark.
    pub fn phone_mark(&self, id: &str, worth: Option<bool>) -> Result<(), String> {
        let find = |st: &mut State, worth| {
            let a = st.alerts.iter_mut().find(|a| a.id == id)?;
            Some(std::mem::replace(&mut a.worth, worth))
        };
        let before = find(&mut lock_state(&self.phone), worth).ok_or("no such alert")?;
        if let Err(e) = self.phone_save() {
            find(&mut lock_state(&self.phone), before);
            return Err(format!("could not be saved, so nothing changed: {e}"));
        }
        Ok(())
    }

    /// Are phone notices switched on?
    pub(crate) fn phone_on(&self) -> bool {
        self.cfg.phone && self.cfg.phone_service.is_some()
    }

    /// Until when notices about this problem are stopped, if they are.
    pub(crate) fn phone_snoozed(&self, fingerprint: &str, now_ms: i64) -> Option<i64> {
        if !self.phone_on() {
            return None;
        }
        lock_state(&self.phone)
            .snoozed
            .get(fingerprint)
            .map(|s| s.until_ms)
            .filter(|t| *t > now_ms)
    }

    /// `flynnosd` started. A start that finds the last run never stopped
    /// is counted; [`CRASHES`] of them in [`CRASH_WINDOW_MS`] are a crash
    /// loop, which the next [`Kora::phone_tick`] tells at once. It is kept
    /// on disk, so a process that dies young still adds to it.
    pub fn phone_started(&self, now_ms: i64) {
        if !self.cfg.phone {
            return;
        }
        {
            let mut st = lock_state(&self.phone);
            if st.running {
                st.crashes.push(now_ms);
            }
            st.running = true;
            st.crashes
                .retain(|t| now_ms.saturating_sub(*t) < CRASH_WINDOW_MS);
        }
        self.phone_save_or_warn();
    }

    /// `flynnosd` is stopping in order (a restart, an update).
    pub fn phone_stopped(&self) {
        if !self.cfg.phone {
            return;
        }
        lock_state(&self.phone).running = false;
        self.phone_save_or_warn();
    }

    /// The notices that are due and that Home Assistant has not taken: what
    /// is wrong, on which device, since when. Empty while sends work.
    pub(crate) fn phone_owed(&self) -> Vec<Value> {
        let st = lock_state(&self.phone);
        if st.failures == 0 {
            return Vec::new();
        }
        st.owed
            .values()
            .map(|o| {
                json!({
                    "incident": o.incident,
                    "title": o.class.title(&o.who),
                    "since_ms": o.since_ms,
                })
            })
            .collect()
    }

    /// Stop notices about an incident's problem for `hours` (0: tell me
    /// again), or with `None` as long as it lasts ("Got it"); 30 days at
    /// most. For a member of a problem on several devices, that notice stops
    /// too. An error when notices are off or the stop could not be saved.
    pub fn phone_snooze(
        &self,
        incident: &str,
        hours: Option<u32>,
        now_ms: i64,
    ) -> Result<i64, String> {
        if !self.phone_on() {
            return Err("phone notices are off, so there is nothing to stop".into());
        }
        let hours = hours.unwrap_or(SNOOZE_MAX_H).min(SNOOZE_MAX_H);
        let until = now_ms.saturating_add(i64::from(hours) * HOUR_MS);
        let stops: Vec<(String, Snooze)> = {
            let g = lock(&self.inner);
            let r = g.real.incident(incident).ok_or("no such incident")?;
            let several = r
                .cross
                .as_deref()
                .and_then(|x| g.real.incident(x))
                .filter(|x| x.urgency == Urgency::Urgent);
            let stop = |urgency, devices| Snooze {
                until_ms: until,
                urgency,
                devices,
            };
            // its loop is told by unit, so that is stopped too
            let loops = r.devices.iter().flat_map(|d| {
                r.units
                    .values()
                    .filter(|u| WAKING_UNITS.contains(&u.as_str()))
                    .map(move |u| (notice_key(d, u), stop(r.urgency, 1)))
            });
            std::iter::once(r)
                .chain(several)
                .map(|r| (r.fingerprint.clone(), stop(r.urgency, r.devices.len())))
                .chain(loops)
                .collect()
        };
        let before = {
            let mut st = lock_state(&self.phone);
            let before = st.snoozed.clone();
            for (key, s) in stops {
                st.owed.remove(&key);
                if hours == 0 {
                    st.snoozed.remove(&key);
                } else {
                    st.snoozed.insert(key, s);
                }
            }
            before
        };
        if let Err(e) = self.phone_save() {
            lock_state(&self.phone).snoozed = before;
            return Err(format!("could not be saved, so nothing changed: {e}"));
        }
        self.log(
            Level::Info,
            &format!("kora: phone notices for {incident} stopped for {hours} hour(s)"),
        );
        Ok(until)
    }

    fn phone_save(&self) -> Result<(), String> {
        // held over the write: two writers must not cross
        let st = lock_state(&self.phone);
        let bytes = serde_json::to_vec(&*st).map_err(|e| e.to_string())?;
        files::write_atomic(&self.dir.join(FILE), &bytes).map_err(|e| e.to_string())
    }

    fn phone_save_or_warn(&self) {
        if let Err(e) = self.phone_save() {
            self.log(Level::Warn, &format!("kora: phone state not saved: {e}"));
        }
    }
}

fn lock_state(m: &std::sync::Mutex<State>) -> std::sync::MutexGuard<'_, State> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOON: i64 = 12 * 3600;
    const T0: i64 = 1_800_000_000_000;

    fn fact(key: &str, class: Class) -> Fact {
        Fact {
            key: key.into(),
            incident: format!("inc-{key}"),
            class,
            at_once: false,
            unsure: false,
            who: "box".into(),
            devices: vec!["DV-1".into()],
            urgency: Urgency::Normal,
        }
    }

    fn look(st: &mut State, facts: &[Fact], ms: i64, day_s: i64) -> Vec<(Value, Done)> {
        let now = Now {
            ms,
            day_s,
            day: "2030-01-01",
            cooldown_ms: 2 * HOUR_MS,
            alive: BTreeSet::new(),
        };
        plan(st, facts, &BTreeSet::new(), &[], &now, Some("https://p"))
    }

    fn send_all(st: &mut State, out: Vec<(Value, Done)>, ms: i64) -> Vec<String> {
        out.into_iter()
            .map(|(n, d)| {
                went(st, d, ms);
                n["title"].as_str().unwrap().to_string()
            })
            .collect()
    }

    #[test]
    fn a_reminder_that_could_not_be_sent_is_not_owed() {
        let mut st = State::default();
        let f = [fact("a", Class::Disk)];
        let out = look(&mut st, &f, T0, NOON);
        assert_eq!(send_all(&mut st, out, T0), ["box: disk trouble"]);
        // the reminder falls due while Home Assistant is not taking notices
        let later = T0 + 4 * HOUR_MS;
        not_confirmed(&mut st, later);
        assert!(look(&mut st, &f, later, NOON).is_empty());
        // it ends before the retry: it was told, so nothing is "Earlier"
        let out = look(&mut st, &[], later + HOUR_MS, NOON);
        assert!(send_all(&mut st, out, later + HOUR_MS).is_empty());
    }

    #[test]
    fn a_problem_waits_the_hold_is_told_once_and_cleared() {
        let mut st = State::default();
        let f = [fact("a", Class::Silent)];
        assert!(look(&mut st, &f, T0, NOON).is_empty());
        assert!(look(&mut st, &f, T0 + HOLD_MS - 1, NOON).is_empty());
        let out = look(&mut st, &f, T0 + HOLD_MS, NOON);
        assert_eq!(out[0].0["data"]["url"], "https://p/kora?id=inc-a");
        assert_eq!(send_all(&mut st, out, T0 + HOLD_MS), ["box: not answering"]);
        assert!(look(&mut st, &f, T0 + HOUR_MS, NOON).is_empty());
        let out = look(&mut st, &f, T0 + HOLD_MS + 4 * HOUR_MS, NOON);
        assert_eq!(
            send_all(&mut st, out, T0 + 5 * HOUR_MS),
            ["Still: box: not answering"]
        );
        let out = look(&mut st, &[], T0 + 6 * HOUR_MS, NOON);
        assert_eq!(
            send_all(&mut st, out, T0 + 6 * HOUR_MS),
            ["Cleared: box: not answering"]
        );
        assert!(look(&mut st, &[], T0 + 7 * HOUR_MS, NOON).is_empty());
    }

    #[test]
    fn a_blip_is_never_told() {
        let mut st = State::default();
        let f = [fact("a", Class::Service)];
        assert!(look(&mut st, &f, T0, NOON).is_empty());
        assert!(look(&mut st, &[], T0 + 60_000, NOON).is_empty());
        // back again: the hold starts over
        assert!(look(&mut st, &f, T0 + HOLD_MS, NOON).is_empty());
    }

    #[test]
    fn at_night_only_what_wakes_and_hardware_at_once() {
        let mut st = State::default();
        let f = [fact("full", Class::Full), fact("disk", Class::Disk)];
        let night = 23 * 3600;
        let out = look(&mut st, &f, T0, night);
        assert_eq!(send_all(&mut st, out, T0), ["box: disk trouble"]);
        assert!(look(&mut st, &f, T0 + HOLD_MS, night).is_empty());
        let out = look(&mut st, &f, T0 + HOUR_MS, NOON);
        assert_eq!(
            send_all(&mut st, out, T0 + HOUR_MS),
            ["box: a disk is nearly full"]
        );
        // a hardware incident that closed proves nothing: no "cleared"
        let out = look(
            &mut st,
            &[fact("full", Class::Full)],
            T0 + 2 * HOUR_MS,
            NOON,
        );
        assert!(out.is_empty());
    }

    #[test]
    fn work_on_the_device_and_a_snooze_hold_it_back() {
        let mut st = State::default();
        let f = [fact("a", Class::Silent)];
        let busy: BTreeSet<String> = ["DV-1".to_string()].into();
        let at = |ms| Now {
            ms,
            day_s: NOON,
            day: "2030-01-01",
            cooldown_ms: 0,
            alive: BTreeSet::new(),
        };
        assert!(plan(&mut st, &f, &busy, &[], &at(T0), None).is_empty());
        assert!(plan(&mut st, &f, &busy, &[], &at(T0 + HOLD_MS), None).is_empty());
        st.snoozed.insert(
            "a".into(),
            Snooze {
                until_ms: T0 + DAY_MS,
                urgency: Urgency::Normal,
                devices: 1,
            },
        );
        assert!(look(&mut st, &f, T0 + HOUR_MS, NOON).is_empty());
        st.snoozed.clear();
        assert_eq!(look(&mut st, &f, T0 + HOUR_MS, NOON).len(), 1);
    }

    #[test]
    fn a_storm_is_capped_with_one_summary() {
        let mut st = State::default();
        let f: Vec<Fact> = (0..9).map(|i| fact(&i.to_string(), Class::Disk)).collect();
        let out = look(&mut st, &f, T0, NOON);
        let titles = send_all(&mut st, out, T0);
        assert_eq!(titles.len(), PER_HOUR + 1);
        assert_eq!(titles[PER_HOUR], "Kora: more problems");
        assert!(look(&mut st, &f, T0 + 60_000, NOON).is_empty());
    }

    #[test]
    fn the_digest_goes_once_a_morning_and_only_with_something() {
        let mut st = State::default();
        let at = |ms, day_s| Now {
            ms,
            day_s,
            day: "2030-01-01",
            cooldown_ms: 0,
            alive: BTreeSet::new(),
        };
        let lines = ["box: updates waiting".to_string()];
        let none = BTreeSet::new();
        assert!(plan(&mut st, &[], &none, &[], &at(T0, 9 * 3600), None).is_empty());
        assert!(plan(&mut st, &[], &none, &lines, &at(T0, 8 * 3600), None).is_empty());
        let out = plan(&mut st, &[], &none, &lines, &at(T0, 9 * 3600), None);
        assert_eq!(send_all(&mut st, out, T0), ["Kora today"]);
        assert!(
            plan(
                &mut st,
                &[],
                &none,
                &lines,
                &at(T0 + 60_000, 9 * 3600),
                None
            )
            .is_empty()
        );
    }

    #[test]
    fn a_problem_that_only_joined_another_notice_is_not_cleared() {
        let mut st = State::default();
        let f = [fact("a", Class::Service)];
        look(&mut st, &f, T0, NOON);
        let out = look(&mut st, &f, T0 + HOLD_MS, NOON);
        send_all(&mut st, out, T0 + HOLD_MS);
        // no longer told by itself, but its incident is still open
        let now = Now {
            ms: T0 + 2 * HOUR_MS,
            day_s: NOON,
            day: "2030-01-01",
            cooldown_ms: 0,
            alive: ["a".to_string()].into(),
        };
        assert!(plan(&mut st, &[], &BTreeSet::new(), &[], &now, None).is_empty());
        assert!(st.sent.contains_key("a"));
    }

    #[test]
    fn only_a_problem_notice_can_snooze_and_every_url_is_whole() {
        let mut st = State::default();
        let f: Vec<Fact> = (0..7).map(|i| fact(&i.to_string(), Class::Disk)).collect();
        let out = look(&mut st, &f, T0, NOON);
        assert_eq!(
            out[0].0["data"]["actions"][1]["uri"],
            "https://p/kora?id=inc-0&do=snooze"
        );
        let more = &out.last().unwrap().0["data"];
        assert_eq!(more["url"], "https://p/kora");
        assert!(more.get("actions").is_none());
        let f = [fact("s", Class::Silent)];
        let mut st = State::default();
        look(&mut st, &f, T0, NOON);
        let out = look(&mut st, &f, T0 + HOLD_MS, NOON);
        send_all(&mut st, out, T0 + HOLD_MS);
        let out = look(&mut st, &[], T0 + HOUR_MS, NOON);
        assert_eq!(out[0].0["data"]["url"], "https://p/kora?id=inc-s");
        assert!(out[0].0["data"].get("actions").is_none());
    }

    #[test]
    fn unconfirmed_sends_wait_longer_each_time_and_count_in_the_hour() {
        let mut st = State::default();
        let waits: Vec<i64> = (0..6)
            .map(|_| {
                not_confirmed(&mut st, T0);
                (st.retry_after_ms - T0) / 60_000
            })
            .collect();
        assert_eq!(waits, [5, 10, 20, 40, 60, 60]);
        assert_eq!(st.hour.len(), 6);
    }
}
