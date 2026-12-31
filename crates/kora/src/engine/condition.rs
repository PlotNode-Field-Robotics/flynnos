//! Conditions (FT-1558, FT-1562): a disk that is nearly full, memory that
//! stays short, a scheduled job that stopped. The Tentacle says `over` when
//! it starts and `cleared` when it ends (events with `condition`, `subject`
//! and `state` fields). Kora keeps exactly one open incident per device,
//! condition and subject in between: numbers that change in the message and
//! reminders add to it, and only `cleared` closes it (a quiet window does
//! not).
//!
//! `cleared` can be lost (lost state, a reinstall, a downgrade), so there is
//! a second way out: the Tentacle says a condition that lasts again once a
//! day, and one that goes without that for [`UNHEARD_MS`] of the device's
//! reporting time is closed as no longer reported.
//!
//! **Late messages (FT-1785).** A message Kora refused is kept by the device
//! and sent again, maybe after newer ones about the same thing. Kora
//! remembers the last one she took for each condition and drops an older
//! one, so a late `cleared` closes nothing that started again and a late
//! `over` opens nothing that is over.
//!
//! **Which is older.** A Tentacle numbers what it says ([`FIELD_ORDER`]), and
//! when this message and the last one taken both have one, the number is all
//! that counts: clocks do not matter, and another epoch (the device lost its
//! state) is taken. Otherwise (an older Tentacle, or the summary of folded
//! lines) the device's own time decides,
//! as sent, never pulled back to Kora's clock: older than the last one and
//! the last one not later than the batch's send time. When what was last
//! heard is later than that, the clock was set back and the message is
//! taken. One case is still dropped without numbers: a clock set back while
//! the device was offline, with the message sent after the new clock passed
//! the last one heard.
//!
//! **A count that went back** (the state folder restored, and a clock too
//! slow to make up for it). A held message was made long before it is sent;
//! a new one is not. So the second lower number of a device that was made
//! within [`FRESH_MS`] of being sent **and after Kora took the highest
//! number** (her receive time less the message's age, which needs no right
//! clock), later and higher than the first, with no number at or past the
//! highest taken in between, means that the count went back: that message is
//! taken and the device's marks are forgotten. A held message of a few
//! minutes' age was made before the highest one was, so it never counts.
//!
//! **Accepted (FT-1912): the first new message after such a restore is
//! dropped**, and when it is a `cleared`, its incident may wait for the
//! [`UNHEARD_MS`] close. One lower number cannot be told for sure from a held
//! message whose device clock was stepped back before it was sent, and acting
//! on it could close an incident that is on. Being late to close is the
//! smaller harm.

use super::*;
use crate::model::Unheard;
use kora_core::planner::plan_key;
use kora_core::wire::FIELD_ORDER;

/// The fingerprint prefix of a condition incident.
pub(super) const PREFIX: &str = "cond:";
/// Most conditions whose last message is remembered; the one heard longest
/// ago goes first.
const MAX_HEARD: usize = 4096;

/// A message sent this soon after it was made was not held back.
const FRESH_MS: i64 = 10 * 60 * 1000;
/// A device clock put right between making and sending, this much at most.
const FRESH_SLACK_MS: i64 = 60 * 1000;
/// Most lines about late messages waiting to be logged.
const MAX_LATE_NOTES: usize = 256;
/// Most devices and conditions whose late drops are logged apart.
const MAX_LATE_LINES: usize = 256;
/// One line per device and condition about late drops, this often at most.
const LATE_LINE_MS: i64 = 3600 * 1000;

/// The last message taken about one condition: its time on the device's
/// clock, when Kora took it, and the device's number for it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Heard {
    said_ms: i64,
    at_ms: i64,
    #[serde(default)]
    order: Option<(String, u64)>,
}

/// A lower number that was new when sent: maybe the device's count went back.
#[derive(Debug, Clone)]
pub(super) struct Behind {
    epoch: String,
    n: u64,
    /// When it was made, as Kora's time.
    made_ms: i64,
}

/// What the event being processed says of when it was made, on the device's
/// own terms.
#[derive(Debug, Clone)]
pub(super) struct Made {
    /// Its time as sent.
    time_ms: i64,
    order: Option<(String, u64)>,
    /// A daily sample, which is read after the lines of its own reading.
    sample: bool,
}

impl Made {
    pub(super) fn of(e: &Event) -> Made {
        let order = e
            .field(FIELD_ORDER)
            .and_then(|v| v.split_once(':'))
            .filter(|(epoch, _)| epoch.len() <= 16)
            .and_then(|(epoch, n)| Some((epoch.to_string(), n.parse().ok()?)));
        Made {
            time_ms: e.time_ms,
            order,
            sample: e.field("sample").is_some(),
        }
    }
}

/// A condition not said for this much reporting time is over: the reminder
/// is daily, so this is one and a half of them.
const UNHEARD_MS: i64 = 36 * 3600 * 1000;
/// Heartbeats further apart than this are a device that was away: that time
/// does not count.
const BEAT_GAP_MS: i64 = 15 * 60 * 1000;
/// Back within this long of clearing, it is the same trouble flapping.
const SETTLED_MS: i64 = 24 * 3600 * 1000;
/// A standing line said again sooner than this is the same saying: the
/// daily sample, its line and the agent's summary of the lines.
const SAME_SAYING_MS: i64 = 3600 * 1000;
/// The update list said something waits this recently: a preferences sample
/// that counts none (or has no count) does not close the line. The list is
/// read once a day.
const LISTED_MS: i64 = 36 * 3600 * 1000;

/// The playbooks for what a Mac says again for as long as it holds (and
/// again whenever its agent starts): kept like conditions.
pub(super) const POSTURE: &str = "mac_posture_off";
pub(super) const UPDATES: &str = "mac_updates_waiting";

/// The playbook and subject of a standing Mac line.
pub(super) fn standing_of(e: &Event) -> Option<(&'static str, &str)> {
    // what a Linux Tentacle keeps standing (FT-1455, FT-1392, FT-1438):
    // only its own collectors' sources, never a log line
    if let Some(kind) = e.field("standing") {
        let (playbook, subject) = match (e.source, kind) {
            (Source::Packages, "security") => ("security_updates_waiting", "security"),
            (Source::Packages, "held") => ("held_packages", "held"),
            (Source::Packages, "reboot") => ("reboot_needed", "reboot"),
            (Source::Packages, "dpkg") => ("dpkg_interrupted", "dpkg"),
            (Source::Packages, "updates_check") => ("updates_check_broken", "updates_check"),
            (Source::Smart, "smartctl") => ("smart_unreadable", "smartctl"),
            _ => return None,
        };
        return matches!(e.field("state"), Some("waiting" | "cleared"))
            .then_some((playbook, subject));
    }
    if e.source != Source::Packages || e.field("os") != Some("macos") {
        return None;
    }
    match (e.field("check")?, e.field("state")?) {
        ("posture", "off") => Some((POSTURE, e.field("setting")?)),
        ("softwareupdate", "waiting") => Some((UPDATES, "macos")),
        _ => None,
    }
}

/// The daily posture sample of a Mac.
pub(super) fn is_posture_sample(e: &Event) -> bool {
    e.source == Source::Packages
        && e.field("os") == Some("macos")
        && e.field("sample") == Some("posture")
}

/// The updates line as `softwareupdate --list` words it, with the names.
pub(super) fn is_update_list(e: &Event) -> bool {
    e.message.contains("update(s) waiting") && e.message.contains(": ")
}

impl Engine {
    /// The posture sample carries all four settings, so it, not the lines,
    /// decides what is open: the Tentacle folds the "is off" lines of one
    /// minute into one. Each setting that is off (and not accepted) is raised
    /// as its own condition, each that is on closes.
    pub(super) fn posture_sample(&mut self, e: &Event, now_ms: i64) -> Outcome {
        self.standing_cleared(e, now_ms);
        let mut out = Outcome::default();
        for name in crate::config::POSTURE_SETTINGS {
            if e.field(name) != Some("off") || self.is_accepted(&e.device, name) {
                continue;
            }
            let line = Event::new(
                &e.device,
                Source::Packages,
                e.time_ms,
                Severity::Warning,
                format!("macOS security setting {name} is off"),
            )
            .with_field("os", "macos")
            .with_field("check", "posture")
            .with_field("state", "off")
            .with_field("setting", *name);
            let one = self.condition(&line, POSTURE, name, now_ms);
            out.plans.extend(one.plans);
            out.touched.extend(one.touched);
        }
        out
    }

    /// The daily sample says a standing line no longer holds: close it.
    pub(super) fn standing_cleared(&mut self, e: &Event, now_ms: i64) {
        if e.source != Source::Packages || e.field("os") != Some("macos") {
            return;
        }
        let mut over: Vec<String> = match e.field("sample") {
            Some("posture") => e
                .fields
                .iter()
                .filter(|(_, v)| v.as_str() == "on")
                .map(|(name, _)| format!("{PREFIX}{}:{POSTURE}:{name}", e.device))
                .collect(),
            Some("softwareupdate")
                if e.field("available") == Some("0")
                    && self
                        .listed
                        .get(&e.device)
                        .is_none_or(|t| now_ms.saturating_sub(*t) > LISTED_MS) =>
            {
                vec![format!("{PREFIX}{}:{UPDATES}:macos", e.device)]
            }
            _ => return,
        };
        // a sample that comes late says nothing about what was heard since
        over.retain(|fingerprint| !self.came_late(fingerprint, e.time_ms, now_ms));
        for r in self.incidents.values_mut() {
            if r.is_open() && over.contains(&r.fingerprint) {
                r.closed_ms = Some(now_ms);
                r.last_ms = e.time_ms.max(r.opened_ms);
                self.dirty.insert(r.id.clone());
            }
        }
    }

    /// The send time, on the device's clock, of the batch whose events are
    /// processed next; None for what Kora says herself.
    pub fn set_sent(&mut self, sent_ms: Option<i64>) {
        self.sent_ms = sent_ms;
    }

    /// The lines to log about late drops since last asked: no content, one
    /// per device and condition an hour at most.
    pub fn take_late_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.late_notes)
    }

    /// Count a dropped late message about `fingerprint`
    /// (`cond:device:condition:subject`).
    fn note_late(&mut self, fingerprint: &str, now_ms: i64) {
        self.late_dropped = self.late_dropped.saturating_add(1);
        let mut parts = fingerprint.splitn(4, ':').skip(1);
        let mut name = || -> String {
            parts
                .next()
                .unwrap_or_default()
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .take(32)
                .collect()
        };
        let (device, condition) = (name(), name());
        let key = format!("{device}:{condition}");
        if self.late_lines.len() >= MAX_LATE_LINES
            && !self.late_lines.contains_key(&key)
            && let Some(oldest) = self
                .late_lines
                .iter()
                .min_by_key(|(_, (said_ms, _))| *said_ms)
                .map(|(k, _)| k.clone())
        {
            self.late_lines.remove(&oldest);
        }
        let (said_ms, since) = self.late_lines.entry(key).or_insert((0, 0));
        *since += 1;
        if *said_ms == 0 || !(0..LATE_LINE_MS).contains(&now_ms.saturating_sub(*said_ms)) {
            let line = format!(
                "kora: {device}: dropped {since} late {condition} message(s), older than one already taken"
            );
            (*said_ms, *since) = (now_ms, 0);
            self.late_note(line);
        }
    }

    fn late_note(&mut self, line: String) {
        if self.late_notes.len() < MAX_LATE_NOTES {
            self.late_notes.push(line);
        }
    }

    /// The highest number taken from `device` in `epoch`, and when Kora
    /// took it.
    fn highest(&self, device: &str, epoch: &str) -> Option<(u64, i64)> {
        let prefix = format!("{PREFIX}{device}:");
        self.heard
            .range(prefix.clone()..)
            .take_while(|(k, _)| k.starts_with(&prefix))
            .filter_map(|(_, h)| h.order.as_ref().map(|o| (o, h.at_ms)))
            .filter(|((e, _), _)| e == epoch)
            .map(|((_, n), at_ms)| (*n, at_ms))
            .max()
    }

    /// A lower number than the last: has the device's count gone back (see
    /// the module)? When it has, the marks of the device are forgotten.
    fn went_back(&mut self, device: &str, epoch: &str, n: u64, said_ms: i64, now_ms: i64) -> bool {
        let Some(age) = self.sent_ms.map(|sent| sent.saturating_sub(said_ms)) else {
            return false;
        };
        if !(-FRESH_SLACK_MS..=FRESH_MS).contains(&age) {
            return false;
        }
        // made before the highest was taken: held back, not a new count
        let made_ms = now_ms.saturating_sub(age);
        if self
            .highest(device, epoch)
            .is_some_and(|(_, taken_ms)| made_ms <= taken_ms)
        {
            return false;
        }
        match self.behind.get(device) {
            Some(b) if b.epoch == epoch && n > b.n && made_ms > b.made_ms => {}
            // the same one again, or an older one: the record stays
            Some(b) if b.epoch == epoch && (n >= b.n || made_ms <= b.made_ms) => return false,
            // none yet, or a newer message with a lower number (the count
            // went back again): this one is the record to go on from
            _ => {
                let epoch = epoch.to_string();
                let first = Behind { epoch, n, made_ms };
                self.behind.insert(device.to_string(), first);
                return false;
            }
        }
        self.behind.remove(device);
        let prefix = format!("{PREFIX}{device}:");
        for (k, h) in &mut self.heard {
            if k.starts_with(&prefix) {
                h.order = None;
            }
        }
        self.late_note(format!(
            "kora: {device}: its message numbers went back (a restored state folder?); following them again"
        ));
        true
    }

    /// Is this message about `fingerprint` older than the last one taken
    /// (see the module)? When it is not, it is remembered as the last.
    fn came_late(&mut self, fingerprint: &str, time_ms: i64, now_ms: i64) -> bool {
        let (said_ms, order, sample) = match &self.made {
            Some(m) => (m.time_ms, m.order.clone(), m.sample),
            None => (time_ms, None, false),
        };
        let device = fingerprint.split(':').nth(1).unwrap_or_default();
        let heard = self.heard.get(fingerprint);
        // the sample of a reading whose line was taken just now: the same
        // saying, and the line's mark stays
        if sample && heard.is_some_and(|h| h.said_ms == said_ms) {
            return false;
        }
        let last = heard.and_then(|h| h.order.clone());
        let late = match (&order, &last) {
            (Some((epoch, n)), Some((last_epoch, last_n))) if epoch == last_epoch => {
                n < last_n && !self.went_back(device, epoch, *n, said_ms, now_ms)
            }
            (Some(_), Some(_)) => false,
            _ => {
                let last = heard.map(|h| h.said_ms).or_else(|| {
                    // an incident from before this was remembered
                    self.incidents
                        .values()
                        .filter(|r| r.fingerprint == fingerprint)
                        .map(|r| r.last_ms)
                        .max()
                });
                matches!((last, self.sent_ms), (Some(last), Some(sent))
                    if said_ms < last && last <= sent)
            }
        };
        if late {
            self.note_late(fingerprint, now_ms);
            return true;
        }
        // a count that goes on past all that was taken did not go back
        if let Some((epoch, n)) = &order
            && self.behind.contains_key(device)
            && self.highest(device, epoch).is_none_or(|(top, _)| *n >= top)
        {
            self.behind.remove(device);
        }
        let heard = Heard {
            said_ms,
            at_ms: now_ms,
            order,
        };
        self.heard.insert(fingerprint.to_string(), heard);
        if self.heard.len() > MAX_HEARD
            && let Some(oldest) = self
                .heard
                .iter()
                .min_by_key(|(_, h)| h.at_ms)
                .map(|(k, _)| k.clone())
        {
            self.heard.remove(&oldest);
        }
        false
    }

    /// The newest plan Kora made for this standing line within its
    /// playbook's cooldown. The updates line changes its text (count,
    /// names), so any plan of its playbook on the device counts.
    fn recent_standing(
        &self,
        device: &str,
        playbook: &str,
        key: &str,
        now_ms: i64,
    ) -> Option<&StoredWouldHave> {
        let cooldown = self
            .planner
            .playbooks()
            .iter()
            .find(|p| p.id == playbook)?
            .cooldown
            .ms();
        self.would_haves.iter().rev().find(|w| {
            w.origin == Origin::Kora
                && w.plan.device == device
                && w.plan.playbook == playbook
                && (playbook == UPDATES || w.plan.key == key)
                && now_ms.saturating_sub(w.plan.at_ms) < cooldown
        })
    }

    /// A device's own copy of a standing plan that Kora will not show: the
    /// setting is accepted, or it repeats (a restarted agent) what she
    /// already planned.
    pub(super) fn unwanted_copy(&self, w: &StoredWouldHave, now_ms: i64) -> bool {
        let p = &w.plan;
        if p.playbook != POSTURE && p.playbook != UPDATES {
            return false;
        }
        let accepted = p.playbook == POSTURE
            && p.key
                .strip_prefix("setting=")
                .is_some_and(|s| self.is_accepted(&p.device, s));
        accepted
            || self
                .recent_standing(&p.device, &p.playbook, &p.key, now_ms)
                .is_some_and(|k| crate::score::pair_key(k) != crate::score::pair_key(w))
    }

    /// The event's condition and subject, when it is about one. Only the
    /// Tentacle's own metrics events are believed, never a log line.
    pub(super) fn condition_of(e: &Event) -> Option<(&str, &str)> {
        if e.source != Source::Metrics {
            return None;
        }
        // Kora's own conditions are not a device's to say
        let condition = e
            .field("condition")
            .filter(|c| *c != clock::CONDITION && *c != kora_core::expect::PLAYBOOK)?;
        Some((condition, e.field("subject")?))
    }

    /// Run one condition event. It never goes into the grouper, the digest
    /// or a cross-device incident: a full disk on three devices is three
    /// full disks.
    pub(super) fn condition(
        &mut self,
        e: &Event,
        condition: &str,
        subject: &str,
        now_ms: i64,
    ) -> Outcome {
        let mut out = Outcome::default();
        let fingerprint = format!("{PREFIX}{}:{condition}:{subject}", e.device);
        if self.came_late(&fingerprint, e.time_ms, now_ms) {
            return out;
        }
        let open = self
            .incidents
            .values()
            .find(|r| r.is_open() && r.fingerprint == fingerprint)
            .map(|r| r.id.clone());
        if e.field("state") == Some("cleared") {
            if let Some(id) = open {
                if let Some(r) = self.incidents.get_mut(&id) {
                    r.closed_ms = Some(now_ms);
                    r.last_ms = e.time_ms.max(r.opened_ms);
                }
                // the planner keeps its cooldown and tries: a condition
                // that flaps must not be suggested every time
                self.dirty.insert(id);
            }
            return out;
        }
        let standing = standing_of(e).is_some();
        if let Some(id) = open {
            let mut again = false;
            if let Some(r) = self.incidents.get_mut(&id) {
                if standing {
                    r.title = format!("{}: {}", e.device, clean(&e.message, 120));
                }
                again = !standing || e.time_ms.saturating_sub(r.last_ms) >= SAME_SAYING_MS;
                r.last_ms = r.last_ms.max(e.time_ms);
                if again {
                    r.count = r.count.saturating_add(1);
                }
                r.severity = r.severity.max(e.severity);
                r.cause.message = clean(&e.message, 300);
                r.unheard = Unheard::default();
            }
            if again {
                self.count_repeat(&id, now_ms);
            }
            self.dirty.insert(id);
            return out;
        }
        let map = self.maps.get(&e.device).unwrap_or(&self.empty);
        let ctx = PlanContext {
            now_ms,
            roles: map.roles_for(e),
            device_roles: map.all_roles(),
            units: self.units_of(&e.device, now_ms),
            checks: decode_checks(e.field(FIELD_CHECKS), now_ms),
            ..PlanContext::default()
        };
        let matching: Vec<String> = self
            .planner
            .matching(e, &ctx)
            .into_iter()
            .map(str::to_string)
            .collect();
        // a condition this Kora has no playbook for says nothing
        if matching.is_empty() && condition != clock::CONDITION {
            return out;
        }
        // the same trouble coming back reopens its incident (FT-1360); one
        // that was closed for going unreported gets a new record
        let old = self
            .incidents
            .values()
            .filter(|r| !r.is_open() && r.fingerprint == fingerprint)
            .filter(|r| r.unheard.ms <= UNHEARD_MS)
            .max_by(|a, b| a.closed_ms.cmp(&b.closed_ms).then(a.id.cmp(&b.id)))
            .cloned();
        let flapping = old
            .as_ref()
            .and_then(|r| r.closed_ms)
            .is_some_and(|c| now_ms.saturating_sub(c) < SETTLED_MS);
        if !flapping {
            // clear for a day or more: a new trouble, planned afresh
            let keys: Vec<(String, String)> = self
                .planner
                .playbooks()
                .iter()
                .filter(|p| matching.contains(&p.id))
                .map(|p| (p.id.clone(), plan_key(p, e)))
                .collect();
            for (playbook, key) in keys {
                self.planner.resolved(&playbook, &e.device, &key);
            }
        }
        // a standing line already planned for within the cooldown (an agent
        // restart, an update, an incident that had closed) is not planned again
        let recent = standing
            .then(|| {
                self.planner
                    .playbooks()
                    .iter()
                    .filter(|p| matching.contains(&p.id))
                    .find_map(|p| self.recent_standing(&e.device, &p.id, &plan_key(p, e), now_ms))
                    .map(|w| (w.plan.id.clone(), w.plan.urgency))
            })
            .flatten();
        let planned = match recent {
            Some(_) => Default::default(),
            None => self.planner.plan(e, &ctx),
        };
        let id = old.as_ref().map_or_else(
            || hash::id("cinc-", &[&fingerprint, &now_ms.to_string()]),
            |r| r.id.clone(),
        );
        let message = clean(&e.message, 300);
        let mut urgency = sev_urgency(e.severity);
        if let Some((_, u)) = &recent {
            urgency = urgency.max(*u);
        }
        for p in &planned.plans {
            urgency = urgency.max(p.urgency);
        }
        let mut rec = IncidentRecord {
            id: id.clone(),
            fingerprint: fingerprint.clone(),
            kind: IncidentKind::Events,
            devices: vec![e.device.clone()],
            title: format!("{}: {}", e.device, clean(&e.message, 120)),
            urgency,
            severity: e.severity,
            opened_ms: e.time_ms,
            last_ms: e.time_ms,
            closed_ms: None,
            count: 1,
            cause: Cause {
                fingerprint: e.fingerprint.clone(),
                node: None,
                message: message.clone(),
                suspect: None,
            },
            events: vec![IncidentEvent {
                fingerprint: e.fingerprint.clone(),
                node: None,
                first_ms: e.time_ms,
                last_ms: e.time_ms,
                count: 1,
                message,
            }],
            playbooks: matching,
            // kept only while it flaps, so the list does not grow for ever
            would_haves: old
                .as_ref()
                .filter(|_| flapping)
                .map(|r| r.would_haves.clone())
                .unwrap_or_default(),
            cross: None,
            // one ticket and one alert cooldown for the recurring trouble
            ticket: old.as_ref().and_then(|r| r.ticket.clone()),
            alerted_ms: old.as_ref().and_then(|r| r.alerted_ms),
            reopens: old.as_ref().map_or(0, |r| r.reopens),
            returned_ms: old
                .as_ref()
                .map(|r| r.returned_ms.clone())
                .unwrap_or_default(),
            unheard: Unheard::default(),
            units: Default::default(),
        };
        if old.is_some() {
            rec.came_back(now_ms);
        }
        let evidence = Self::evidence_of(&rec);
        rec.would_haves
            .extend(planned.plans.iter().map(|p| p.id.clone()));
        if let Some((id, _)) = recent
            && !rec.would_haves.contains(&id)
        {
            rec.would_haves.push(id);
        }
        self.incidents.insert(id.clone(), rec);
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
            self.keep_would_have(w);
        }
        out.touched.push(id.clone());
        self.dirty.insert(id);
        out
    }

    /// A heartbeat from `device`: count its reporting time against its open
    /// conditions, and close those that are no longer reported. Time the
    /// device was silent, or in planned work, does not count; nor, for
    /// silent jobs, time it said it cannot read its timers. Nor any time
    /// while the device is holding back a kind of item Kora refused
    /// (`held`, FT-1570): the reminder may be among them.
    pub fn device_reported(&mut self, device: &str, held: u64, now_ms: i64) {
        if held > 0 {
            return;
        }
        let planned = self
            .windows
            .iter()
            .any(|w| w.device == device && w.active(now_ms));
        let prefix = format!("{PREFIX}{device}:");
        let jobs = format!("{prefix}job_silent:");
        let unread = format!("{prefix}timers_unread:");
        let blind = self
            .incidents
            .values()
            .any(|r| r.is_open() && r.fingerprint.starts_with(&unread));
        let mut over = Vec::new();
        for r in self.incidents.values_mut() {
            // an expected item closes by what its reports say, never by age
            if !r.is_open()
                || !r.fingerprint.starts_with(&prefix)
                || expected::is_expected(&r.fingerprint)
            {
                continue;
            }
            let gap = now_ms.saturating_sub(r.unheard.beat_ms);
            r.unheard.beat_ms = now_ms;
            if planned
                || (blind && r.fingerprint.starts_with(&jobs))
                || !(1..=BEAT_GAP_MS).contains(&gap)
            {
                continue;
            }
            let before = r.unheard.ms;
            r.unheard.ms = before.saturating_add(gap);
            if r.unheard.ms > UNHEARD_MS {
                r.closed_ms = Some(now_ms);
                r.cause.message = clean(&format!("no longer reported: {}", r.cause.message), 300);
                over.push((r.fingerprint.clone(), r.playbooks.clone()));
            } else if before / 3_600_000 == r.unheard.ms / 3_600_000 {
                // saved once an hour, not at every heartbeat
                continue;
            }
            self.dirty.insert(r.id.clone());
        }
        for (fingerprint, playbooks) in over {
            // `cond:device:condition:subject`
            let subject = fingerprint.splitn(4, ':').nth(3).unwrap_or_default();
            let key: String = subject.chars().take(128).collect();
            for playbook in playbooks {
                self.planner
                    .resolved(&playbook, device, &format!("subject={key}"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::{DeviceDirectory, DeviceInfo, Kora, KoraConfig, Level};

    const T0: i64 = 1_800_000_000_000;
    const MIN: i64 = 60_000;

    struct Dir;

    impl DeviceDirectory for Dir {
        fn device(&self, _: &str) -> Option<DeviceInfo> {
            None
        }
    }

    #[test]
    fn a_late_drop_is_counted_and_logged_once_an_hour_without_content() {
        let dir = std::env::temp_dir().join(format!("kora-late-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = KoraConfig {
            enabled: true,
            ..KoraConfig::default()
        };
        let log: crate::Log = Arc::new(|_: Level, _: &str| {});
        let day = Arc::new(crate::store::utc_day);
        let kora = Kora::open(cfg, &dir, Arc::new(Dir), day, log, T0).unwrap();
        kora.with_real_mut(|e| {
            let say = |e: &mut Engine, state: &str, made: i64, now: i64| {
                let line = Event::new(
                    "DV-13",
                    Source::Metrics,
                    made,
                    Severity::Warning,
                    "disk /private is 91% full",
                )
                .with_field("condition", "disk_full")
                .with_field("subject", "/private")
                .with_field("state", state);
                e.set_sent(Some(now));
                e.process(&line, now);
            };
            say(e, "over", T0 + 10 * MIN, T0 + 10 * MIN);
            say(e, "cleared", T0, T0 + 11 * MIN);
            say(e, "cleared", T0, T0 + 12 * MIN);
            let lines = e.take_late_notes();
            assert_eq!(lines.len(), 1, "{lines:?}");
            assert!(
                lines[0].contains("DV-13") && lines[0].contains("disk_full"),
                "{lines:?}"
            );
            assert!(!lines[0].contains("private"), "{lines:?}");
            say(e, "cleared", T0, T0 + 80 * MIN);
            let lines = e.take_late_notes();
            assert!(lines[0].contains("dropped 2 late"), "{lines:?}");
            assert_eq!(e.late_dropped, 3);
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn late_drop_memory_is_capped_and_forgets_the_one_logged_longest_ago() {
        let dir = std::env::temp_dir().join(format!("kora-late-cap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = KoraConfig {
            enabled: true,
            ..KoraConfig::default()
        };
        let log: crate::Log = Arc::new(|_: Level, _: &str| {});
        let day = Arc::new(crate::store::utc_day);
        let kora = Kora::open(cfg, &dir, Arc::new(Dir), day, log, T0).unwrap();
        kora.with_real_mut(|e| {
            let drop_one = |e: &mut Engine, i: usize, at: i64| {
                e.note_late(&format!("cond:DV-13:kind{i}:subject"), at);
            };
            for i in 0..MAX_LATE_LINES {
                drop_one(e, i, T0 + i as i64);
            }
            assert_eq!(e.late_lines.len(), MAX_LATE_LINES);
            assert_eq!(e.late_notes.len(), MAX_LATE_NOTES);
            // one more: the first goes, and its line finds no room to wait
            drop_one(e, MAX_LATE_LINES, T0 + MIN);
            assert_eq!(e.late_lines.len(), MAX_LATE_LINES);
            assert!(!e.late_lines.contains_key("DV-13:kind0"));
            assert!(e.late_lines.contains_key("DV-13:kind1"));
            assert!(
                e.late_lines
                    .contains_key(&format!("DV-13:kind{MAX_LATE_LINES}"))
            );
            let waiting = e.take_late_notes();
            assert_eq!(waiting.len(), MAX_LATE_NOTES);
            assert!(
                !waiting
                    .iter()
                    .any(|l| l.contains(&format!(" kind{MAX_LATE_LINES} ")))
            );
            // once read, lines wait again
            drop_one(e, MAX_LATE_LINES + 1, T0 + 2 * MIN);
            assert_eq!(e.take_late_notes().len(), 1);
        });
        let _ = std::fs::remove_dir_all(&dir);
    }
}
