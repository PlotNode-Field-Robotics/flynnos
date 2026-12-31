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
/// A loop whose lines repeated, and then stopped for this long, has
/// recovered and no longer wakes.
const LOOP_QUIET_MS: i64 = 5 * 60 * 1000;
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

/// Has the loop stopped? Only where its lines repeated and then went quiet.
/// One line alone (the Tentacle's poll says a loop once) tells nothing, and a
/// unit systemd gave up on is down however quiet it is.
fn loop_recovered(r: &IncidentRecord, now_ms: i64) -> bool {
    let lines = || r.events.iter().filter(|e| of_waking_unit(r, e));
    !lines().any(|e| says(e, &GAVE_UP_WORDS))
        && lines().map(|e| e.count).sum::<u64>() >= 2
        && lines()
            .map(|e| e.last_ms)
            .max()
            .is_some_and(|t| now_ms.saturating_sub(t) > LOOP_QUIET_MS)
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

    /// What to do, as the Portal page says it: the reader is already there,
    /// so it does not send them to Kora or FlynnOS.
    fn on_the_page(self) -> &'static str {
        match self {
            Class::Disk => "Storage reported a fault. Check the disk and its cable.",
            Class::Service => "Something that should be running is not.",
            Class::Several => "Check the router and internet first.",
            Class::Urgent => "Kora rates this urgent. The line from the device says what it saw.",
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
    /// Told without [`HOLD_MS`]: the incident itself already waited.
    at_once: bool,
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
            .and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string()));
        match read {
            Ok(s) => (s, None),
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
    portal.map(|p| format!("{p}/kora?id={incident}"))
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
    if now.ms < st.retry_after_ms {
        return Vec::new();
    }
    let night = now.day_s >= QUIET_FROM_H * 3600 || now.day_s < QUIET_TO_H * 3600;
    let mut out = Vec::new();

    let mut room = PER_HOUR.saturating_sub(st.hour.len());
    let mut held = 0usize;
    // the ones that wake go first, should the hour be nearly full
    let mut ordered: Vec<&Fact> = facts.iter().collect();
    ordered.sort_by_key(|f| (!f.class.wakes(), f.key.clone()));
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
        let again = match st.sent.get(&f.key) {
            None => false,
            Some(s) => {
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
            true,
        );
        let s = Sent {
            incident: f.incident.clone(),
            class: f.class,
            who: f.who.clone(),
            at_ms: now.ms,
        };
        out.push((n, Done::Sent(f.key.clone(), s)));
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
    out
}

/// Home Assistant took a notice: remember it. Each one counts in the hour.
fn went(st: &mut State, done: Done, now_ms: i64) {
    st.failures = 0;
    st.hour.push(now_ms);
    match done {
        Done::Sent(key, s) => {
            st.sent.insert(key, s);
        }
        Done::Cleared(key) => {
            st.sent.remove(&key);
            st.cleared.insert(key, now_ms);
        }
        Done::More => st.more_ms = now_ms,
        Done::Digest(day) => st.digest_day = day,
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
    fn phone_facts(&self, now_ms: i64) -> (Vec<Fact>, Vec<String>, BTreeSet<String>) {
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
        let mut digest: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
        for r in &all {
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
            let down = class == Class::Core && waking_down(r);
            if class == Class::Core && !down && loop_recovered(r, now_ms) {
                continue;
            }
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
                    // down for ten minutes before its incident opened
                    at_once: down,
                    who,
                    devices: r.devices.clone(),
                    urgency: r.urgency,
                },
            );
        }
        let lines = digest
            .into_iter()
            .map(|(words, who)| {
                let who: Vec<String> = who.into_iter().collect();
                format!("{}: {words}", who.join(", "))
            })
            .collect();
        let alive = all
            .iter()
            .filter(|r| r.is_open())
            .map(|r| r.fingerprint.clone())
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
                let had = !st.snoozed.is_empty();
                st.snoozed.clear();
                had
            };
            if had {
                self.phone_save_or_warn();
            }
            return;
        };
        let (facts, digest, alive) = self.phone_facts(now_ms);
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
        let started = std::time::Instant::now();
        for (data, done) in due.into_iter().take(SENDS_PER_TICK) {
            if sink.stopping() || started.elapsed() >= TICK_BUDGET {
                break;
            }
            let title = data["title"].as_str().unwrap_or("").to_string();
            match sink.send(service, &data) {
                Ok(()) => {
                    if let Done::Sent(_, s) = &done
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
            std::iter::once(r)
                .chain(several)
                .map(|r| {
                    let s = Snooze {
                        until_ms: until,
                        urgency: r.urgency,
                        devices: r.devices.len(),
                    };
                    (r.fingerprint.clone(), s)
                })
                .collect()
        };
        let before = {
            let mut st = lock_state(&self.phone);
            let before = st.snoozed.clone();
            for (key, s) in stops {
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
