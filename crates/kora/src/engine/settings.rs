//! What the server config says about a device (FT-1437): it is off on
//! purpose, or a security setting may be off on it. A filter on the server
//! only: the raw events stay stored.

use super::*;

/// A device clock further ahead than this is not believed (FT-1569).
const AHEAD_MS: i64 = 5 * 60 * 1000;
const POSTURE: &str = condition::POSTURE;
/// A stored time is only pulled back when it is further ahead than this: a
/// server whose clock is behind at the start must not rewrite good times.
const STORED_AHEAD_MS: i64 = 24 * 3600 * 1000;

/// An event time from a clock that runs ahead becomes the receive time.
pub(super) fn not_ahead(t: i64, now_ms: i64) -> i64 {
    if t > now_ms.saturating_add(AHEAD_MS) {
        now_ms
    } else {
        t
    }
}

impl Engine {
    pub(super) fn is_accepted(&self, device: &str, setting: &str) -> bool {
        self.accepted
            .get(device)
            .is_some_and(|s| s.contains(setting))
    }

    /// Take the config's word at start: close the open incidents it says
    /// are no problem, each with the reason in its cause line. Also pulls
    /// times stored from a clock that ran ahead back to now.
    pub fn apply_settings(
        &mut self,
        off: &[String],
        accepted: &BTreeMap<String, BTreeSet<String>>,
        now_ms: i64,
    ) {
        self.accepted = accepted.clone();
        self.held_silence.retain(|d, _| !off.contains(d));
        let mut close: Vec<(String, &'static str)> = Vec::new();
        for r in self.incidents.values_mut().filter(|r| r.is_open()) {
            if r.last_ms > now_ms.saturating_add(STORED_AHEAD_MS) {
                r.last_ms = now_ms;
                r.opened_ms = r.opened_ms.min(now_ms);
                self.dirty.insert(r.id.clone());
            }
            let Some(device) = r.devices.first() else {
                continue;
            };
            if r.kind == IncidentKind::Silence && off.contains(device) {
                close.push((r.id.clone(), "the device is marked off on purpose"));
                continue;
            }
            let Some(set) = accepted.get(device) else {
                continue;
            };
            // the condition incident, or one an older Kora grouped
            let cond = set
                .iter()
                .any(|s| r.fingerprint == format!("{}{device}:{POSTURE}:{s}", condition::PREFIX));
            let grouped = r.kind == IncidentKind::Events
                && r.fingerprint.starts_with("dev:")
                && !r.events.is_empty()
                && r.events.iter().all(|e| {
                    set.iter()
                        .any(|s| e.message == format!("macOS security setting {s} is off"))
                });
            if cond || grouped {
                close.push((r.id.clone(), "the setting is accepted in the server config"));
            }
        }
        for (id, why) in close {
            let mut cross = None;
            if let Some(r) = self.incidents.get_mut(&id) {
                r.closed_ms = Some(now_ms);
                r.cause.message = clean(&format!("closed, {why}: {}", r.cause.message), 300);
                cross = r.cross.clone();
            }
            self.dirty.insert(id);
            // a cross-device incident with no open member left is over too
            if let Some(x) = cross
                && !self
                    .incidents
                    .values()
                    .any(|r| r.is_open() && r.cross.as_deref() == Some(x.as_str()))
                && let Some(r) = self.incidents.get_mut(&x)
            {
                r.closed_ms = Some(now_ms);
                self.dirty.insert(x);
            }
        }
    }
}
