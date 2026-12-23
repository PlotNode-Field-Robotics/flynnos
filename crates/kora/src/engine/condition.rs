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

use super::*;
use crate::model::Unheard;
use kora_core::planner::plan_key;

/// The fingerprint prefix of a condition incident.
pub(super) const PREFIX: &str = "cond:";
/// A condition not said for this much reporting time is over: the reminder
/// is daily, so this is one and a half of them.
const UNHEARD_MS: i64 = 36 * 3600 * 1000;
/// Heartbeats further apart than this are a device that was away: that time
/// does not count.
const BEAT_GAP_MS: i64 = 15 * 60 * 1000;
/// Back within this long of clearing, it is the same trouble flapping.
const SETTLED_MS: i64 = 24 * 3600 * 1000;

impl Engine {
    /// The event's condition and subject, when it is about one. Only the
    /// Tentacle's own metrics events are believed, never a log line.
    pub(super) fn condition_of(e: &Event) -> Option<(&str, &str)> {
        if e.source != Source::Metrics {
            return None;
        }
        Some((e.field("condition")?, e.field("subject")?))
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
        if let Some(id) = open {
            if let Some(r) = self.incidents.get_mut(&id) {
                r.last_ms = r.last_ms.max(e.time_ms);
                r.count = r.count.saturating_add(1);
                r.severity = r.severity.max(e.severity);
                r.cause.message = clean(&e.message, 300);
                r.unheard = Unheard::default();
            }
            self.dirty.insert(id);
            return out;
        }
        let map = self.maps.get(&e.device).unwrap_or(&self.empty);
        let ctx = PlanContext {
            now_ms,
            roles: map.roles_for(e),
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
        if matching.is_empty() {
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
        let planned = self.planner.plan(e, &ctx);
        let reopens = old.as_ref().map_or(0, |r| r.reopens.saturating_add(1));
        let id = old.as_ref().map_or_else(
            || hash::id("cinc-", &[&fingerprint, &now_ms.to_string()]),
            |r| r.id.clone(),
        );
        let message = clean(&e.message, 300);
        let mut urgency = sev_urgency(e.severity);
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
            reopens,
            unheard: Unheard::default(),
        };
        let evidence = Self::evidence_of(&rec);
        rec.would_haves
            .extend(planned.plans.iter().map(|p| p.id.clone()));
        self.incidents.insert(id.clone(), rec);
        for plan in planned.plans {
            out.plans.push(plan.id.clone());
            let w = StoredWouldHave {
                ns: self.cfg.ns.to_string(),
                origin: Origin::Kora,
                received_ms: now_ms,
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
            if !r.is_open() || !r.fingerprint.starts_with(&prefix) {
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
