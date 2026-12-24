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
//! remembers the device time of the last one she took for each condition and
//! drops an older one, so a late `cleared` closes nothing that started again
//! and a late `over` opens nothing that is over. A clock that was set back
//! is told apart by the batch's send time: when what was last heard is later
//! than the time this batch was sent, on the same clock, the clock went
//! back, and the message is taken and becomes the new mark.

use super::*;
use crate::model::Unheard;
use kora_core::planner::plan_key;

/// The fingerprint prefix of a condition incident.
pub(super) const PREFIX: &str = "cond:";
/// Most conditions whose last message is remembered; the one heard longest
/// ago goes first.
const MAX_HEARD: usize = 4096;

/// The last message taken about one condition: its time on the device's
/// clock, and when Kora took it.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub(super) struct Heard {
    said_ms: i64,
    at_ms: i64,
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

    /// Is this message about `fingerprint` older than the last one taken
    /// (see the module)? When it is not, it is remembered as the last.
    fn came_late(&mut self, fingerprint: &str, time_ms: i64, now_ms: i64) -> bool {
        let last = self.heard.get(fingerprint).map(|h| h.said_ms).or_else(|| {
            // an incident from before this was remembered
            self.incidents
                .values()
                .filter(|r| r.fingerprint == fingerprint)
                .map(|r| r.last_ms)
                .max()
        });
        if let (Some(last), Some(sent)) = (last, self.sent_ms)
            && time_ms < last
            && last <= sent
        {
            return true;
        }
        let heard = Heard {
            said_ms: time_ms,
            at_ms: now_ms,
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
