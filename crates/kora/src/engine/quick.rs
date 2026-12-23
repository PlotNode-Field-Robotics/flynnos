//! A job on a short timer that fails once and works on its next run is not
//! news (FT-1870). Server only; report only.
//!
//! The Tentacle says how often a failed unit's timer fires
//! ([`FIELD_TIMER_EVERY_S`], only when that is [`SHORT_TIMER_S`] or less). The
//! first such failure is held: no incident, no suggestion, and the device's
//! own copy waits with it. It is planned for when the next run fails too, or
//! when it is the [`TOLD_FAILS`]th failed run within an hour. A good run
//! (systemd's "Finished" or "Deactivated successfully" line, which the
//! Tentacle sends after a failure even for a quiet unit), or no further
//! failure, drops it. Once told, the unit's failures are planned for as any
//! other until it has not failed for an hour.
//!
//! Every other unit (a slow timer, a service that is meant to run) is not
//! looked at here.

use super::problems::unit_key;
use super::*;
use kora_core::planner::{FIELD_TIMER_EVERY_S, SHORT_TIMER_S};

const HOUR_MS: i64 = 60 * 60 * 1000;
/// Added to two timer periods: how long the next run may take to fail (the
/// longest start timeout of a short job here).
const RUN_SLACK_MS: i64 = 10 * 60 * 1000;
/// Lines closer than this are about the same run (the journal's and the
/// Tentacle's own look at the unit).
const SAME_RUN_MS: i64 = 30 * 1000;
/// This many failed runs within an hour are told, good runs between or not.
const TOLD_FAILS: usize = 3;
/// Most units remembered; the one that failed longest ago goes first.
const MAX_JOBS: usize = 256;
/// Most dropped failures remembered per unit, for a late device copy.
const MAX_DROPPED: usize = 4;
const PLAYBOOK: &str = "unit_failed";

/// One unit on a short timer that failed within the last hour.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct QuickJob {
    /// The failed runs of the last hour.
    #[serde(default)]
    fails: Vec<i64>,
    /// The newest of them.
    #[serde(default)]
    last_ms: i64,
    /// No good run seen since.
    #[serde(default)]
    open: bool,
    #[serde(default)]
    told: bool,
    /// The failure waiting for the next run.
    #[serde(default)]
    held: Option<Event>,
    /// The device's own suggestion for it.
    #[serde(default)]
    copy: Option<WouldHave>,
    /// Dropped failures (fingerprint, time): their device copy goes too.
    #[serde(default)]
    dropped: Vec<(String, i64)>,
}

impl QuickJob {
    fn drop_held(&mut self) {
        if let Some(h) = self.held.take() {
            self.dropped.push((h.fingerprint, h.time_ms));
            let over = self.dropped.len().saturating_sub(MAX_DROPPED);
            self.dropped.drain(..over);
        }
        self.copy = None;
    }
}

impl Engine {
    /// The outcome of a line about a short job that is not to be planned for
    /// yet. `None`: plan it as usual.
    pub(super) fn quick_gate(&mut self, e: &Event, now_ms: i64) -> Option<Outcome> {
        if e.source != Source::Systemd {
            return None;
        }
        let key = unit_key(&e.device, e.unit.as_deref(), e.field("unit_scope"), None)?;
        if e.message.starts_with("Finished ") || e.message.ends_with("Deactivated successfully.") {
            if let Some(j) = self.quick.get_mut(&key)
                && e.time_ms >= j.last_ms
            {
                j.open = false;
                j.drop_held();
            }
            return None;
        }
        let every_s: u64 = e.field(FIELD_TIMER_EVERY_S)?.parse().ok()?;
        let matching: Vec<&str> = self
            .planner
            .matching(e, &PlanContext::default())
            .into_iter()
            .filter(|m| !OBSERVE_ONLY_CLASSES.contains(m))
            .collect();
        if every_s > SHORT_TIMER_S || matching != [PLAYBOOK] {
            return None;
        }
        let t = e.time_ms;
        self.quick
            .retain(|_, j| t.saturating_sub(j.last_ms) < HOUR_MS);
        let window = i64::try_from(every_s)
            .unwrap_or_default()
            .saturating_mul(2000)
            .saturating_add(RUN_SLACK_MS);
        let j = self.quick.entry(key).or_default();
        let since = t.saturating_sub(j.last_ms);
        // the same run said again; the unit poll never counts as a new one
        if j.last_ms != 0
            && since < window
            && (since < SAME_RUN_MS || e.field("seen_by") == Some("systemctl"))
        {
            return (!j.told).then(Outcome::default);
        }
        j.fails.retain(|f| t.saturating_sub(*f) < HOUR_MS);
        if j.fails.is_empty() {
            j.told = false;
            j.open = false;
        }
        let again = j.open && since <= window;
        j.fails.push(t);
        let over = j.fails.len().saturating_sub(TOLD_FAILS);
        j.fails.drain(..over);
        j.last_ms = t;
        j.open = true;
        if !again {
            j.drop_held();
        }
        let tell = j.told || again || j.fails.len() >= TOLD_FAILS;
        let held = if tell {
            j.told = true;
            j.held.take()
        } else {
            j.held = Some(e.clone());
            None
        };
        let copy = j.copy.take_if(|_| tell);
        while self.quick.len() > MAX_JOBS {
            let Some(oldest) = self
                .quick
                .iter()
                .min_by_key(|(_, j)| j.last_ms)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.quick.remove(&oldest);
        }
        if !tell {
            return Some(Outcome::default());
        }
        let held = held?;
        // the held run first, so the device's copy of it pairs with its row
        let mut out = self.process(&held, now_ms);
        if let Some(copy) = copy {
            self.take_tentacle_plan(copy, now_ms);
        }
        let this = self.process(e, now_ms);
        out.plans.extend(this.plans);
        for id in this.touched {
            if !out.touched.contains(&id) {
                out.touched.push(id);
            }
        }
        Some(out)
    }

    /// A device's own suggestion for a failure that is held or was dropped.
    /// True: it is dealt with.
    pub(super) fn quick_holds_copy(&mut self, p: &WouldHave) -> bool {
        if p.playbook != PLAYBOOK {
            return false;
        }
        let same = |fp: &str, t: i64| fp == p.trigger.fingerprint && t == p.trigger.time_ms;
        for j in self
            .quick
            .iter_mut()
            .filter(|(k, _)| k.split('|').next() == Some(p.device.as_str()))
            .map(|(_, j)| j)
        {
            if j.held
                .as_ref()
                .is_some_and(|h| same(&h.fingerprint, h.time_ms))
            {
                j.copy = Some(p.clone());
                return true;
            }
            if j.dropped.iter().any(|(f, t)| same(f, *t)) {
                return true;
            }
        }
        false
    }
}
