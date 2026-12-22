//! Conditions (FT-1558, FT-1562): a disk that is nearly full, memory that
//! stays short, a scheduled job that stopped. The Tentacle says `over` when
//! it starts and `cleared` when it ends (events with `condition`, `subject`
//! and `state` fields). Kora keeps exactly one open incident per device,
//! condition and subject in between: numbers that change in the message and
//! reminders add to it, and only `cleared` closes it (a quiet window does
//! not).

use super::*;

/// The fingerprint prefix of a condition incident.
pub(super) const PREFIX: &str = "cond:";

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
                self.forget_tries(&id);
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
        let planned = self.planner.plan(e, &ctx);
        // the same trouble coming back reopens its incident (FT-1360)
        let old = self
            .incidents
            .values()
            .filter(|r| !r.is_open() && r.fingerprint == fingerprint)
            .max_by(|a, b| a.closed_ms.cmp(&b.closed_ms).then(a.id.cmp(&b.id)))
            .cloned();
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
            would_haves: old.map(|r| r.would_haves).unwrap_or_default(),
            cross: None,
            ticket: None,
            alerted_ms: None,
            reopens,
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
}
