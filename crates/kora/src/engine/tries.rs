//! Kora counts the tries (FT-1372). The planner's own count is dropped when an
//! incident closes (30 minutes of quiet), so every return of a problem was
//! "attempt 1" and she never asked for a person. She keeps her own count, per
//! device and problem (for a unit or container playbook: the unit, whatever
//! the line said), saved with her state, and hands it to the planner.
//!
//! Only for a playbook that would change something (a record has nothing to
//! try twice). In warn mode nothing is run, so there is no result to count. A
//! try is counted when the playbook's cooldown since the **last counted try**
//! has passed and the problem is still seen, or when it returns after its
//! check said it was gone. A line inside the cooldown moves nothing, so a
//! fault that goes on reaches `max_tries`: the planner then escalates once
//! (asks for a person) and stays quiet. **The ask ends the episode**: after a
//! quiet of [`Engine::episode_quiet_ms`] the next return starts at try 1 with
//! a new row. Before the ask, the count starts over only after [`PROBLEM_QUIET_MS`] with nothing seen. If the unit's row is gone while the problem goes on, the same try is planned
//! again, so there is a row.
//!
//! Action mode: a try will be counted by what its remedy did. That result
//! belongs in [`Engine::note_tries`]; today only warn-mode playbooks of real
//! devices are counted here.

use super::problems::{UNIT_PLAYBOOKS, unit_key};
use super::rows::row_key;
use super::*;
use kora_core::planner::{PlanOutcome, Track, plan_key};
use kora_core::playbook::Playbook;

/// Most problems counted; the one unseen longest goes first.
const MAX_TRIES: usize = 2000;
/// The quiet that ends an episode of a problem whose row counts up.
const ROW_EPISODE_QUIET_MS: i64 = 48 * 60 * 60 * 1000;
/// Verbs that change nothing.
///
/// A playbook marked `count_returns` is record only and counted all the same
/// (FT-1371).
const RECORD_VERBS: &[&str] = &["record", "alert", "ticket", "verify", "run_maintenance"];

/// What Kora counted for one problem.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct Tries {
    /// The planner's count: plans made, the escalation one of them.
    #[serde(default)]
    tries: u32,
    /// When the last try was counted.
    #[serde(default)]
    tried_ms: i64,
    /// When a line of it was last seen.
    #[serde(default)]
    seen_ms: i64,
    /// Its check said it was gone: the next line is a return.
    #[serde(default)]
    recovered: bool,
    /// She has asked for a person.
    #[serde(default)]
    asked: bool,
    /// The planner's key, which a unit of another scope can share.
    #[serde(default)]
    track: String,
}

/// One playbook's problem, for one event.
pub(super) struct Counted {
    playbook: String,
    /// Kora's name for the problem.
    name: String,
    /// The planner's key for it ([`kora_core::planner`]'s own format).
    track: String,
    /// The key of its unit's row, where it has one.
    row: Option<String>,
    max_tries: u32,
}

fn counted_playbook(pb: &Playbook) -> bool {
    pb.count_returns
        || pb
            .pause
            .iter()
            .chain(&pb.remedy)
            .any(|s| !RECORD_VERBS.contains(&s.verb.as_str()))
}

impl Engine {
    /// Has this playbook nothing to try? Then no tries are counted for it, and
    /// its row has no ask by count that would end an episode.
    pub(super) fn record_only(&self, playbook: &str) -> bool {
        self.planner
            .playbooks()
            .iter()
            .any(|p| p.id == playbook && !counted_playbook(p))
    }

    /// How long a problem must be quiet, after an ask for a person (or on the
    /// row of a record), before
    /// its next return is a new episode with a new row. A row that counts up
    /// (a unit's or container's, with tickets off) stays visible, so it takes
    /// two days: with less, a unit failing every hour, or daily, made a row
    /// again and again. A problem with no such row, or with tickets on
    /// (FT-1871), has nothing that would show the return but a new one: its
    /// incident window.
    pub(super) fn episode_quiet_ms(&self, playbook: &str, counting_row: bool) -> i64 {
        let window = self.hold_ms(&[playbook.to_string()]);
        if counting_row {
            window.max(ROW_EPISODE_QUIET_MS)
        } else {
            window
        }
    }

    /// Before planning for an event: put Kora's counts in the planner.
    pub(super) fn recall_tries(
        &mut self,
        e: &Event,
        matching: &[String],
        now_ms: i64,
    ) -> Vec<Counted> {
        if self.cfg.ns != crate::model::REAL {
            return Vec::new();
        }
        let unit = unit_key(
            &e.device,
            e.unit.as_deref(),
            e.field("unit_scope"),
            e.container.as_deref(),
        );
        let counted: Vec<(Counted, i64)> = self
            .planner
            .playbooks()
            .iter()
            .filter(|p| matching.contains(&p.id) && p.mode == Mode::Warn && counted_playbook(p))
            .map(|p| {
                let key = plan_key(p, e);
                let unit = unit
                    .clone()
                    .filter(|_| UNIT_PLAYBOOKS.contains(&p.id.as_str()));
                let row = unit
                    .as_ref()
                    .filter(|_| !self.tickets_live)
                    .map(|u| row_key(&p.id, false, u));
                let scope = e.field("unit_scope").filter(|s| *s != "system");
                let what = unit.unwrap_or_else(|| match scope {
                    Some(s) => format!("{}|{s}|{key}", e.device),
                    None => format!("{}|{key}", e.device),
                });
                let c = Counted {
                    playbook: p.id.clone(),
                    name: format!("{}|{what}", p.id),
                    track: format!("{}|{}|{key}", p.id, e.device),
                    row,
                    max_tries: p.max_tries,
                };
                (c, p.cooldown.ms())
            })
            .collect();
        if counted.is_empty() {
            return Vec::new();
        }
        let mut state = self.planner.state().clone();
        let mut changed = false;
        for (c, cooldown) in &counted {
            let quiet = self.episode_quiet_ms(&c.playbook, c.row.is_some());
            let Some(t) = self.tries.get(&c.name) else {
                // a user's unit and the system's of one name share the
                // planner's key: neither takes the other's count. A count
                // from before this version, which nobody claims, stands,
                // unless it had asked and has been quiet since.
                let spent = state.tracks.get(&c.track).is_some_and(|t| {
                    t.tries > c.max_tries && now_ms.saturating_sub(t.last_ms) > quiet
                });
                if spent || self.tries.values().any(|o| o.track == c.track) {
                    changed |= state.tracks.remove(&c.track).is_some();
                }
                continue;
            };
            let unseen = now_ms.saturating_sub(t.seen_ms);
            // a device's ask counts too, said on the unit's row; a count past
            // the limit has asked, whatever version stored it
            let asked = t.asked
                || t.tries > c.max_tries
                || c.row
                    .as_deref()
                    .and_then(|k| self.rows.get(k))
                    .and_then(|r| self.would_have(&r.wh))
                    .is_some_and(|w| w.plan.escalated);
            if unseen > PROBLEM_QUIET_MS || (asked && unseen > quiet) {
                changed |= state.tracks.remove(&c.track).is_some();
                self.tries.remove(&c.name);
                continue;
            }
            let row_gone = t.tries > 0
                && c.row
                    .as_deref()
                    .is_some_and(|k| self.open_row(k, None, now_ms).is_none());
            // the planner plans again once `last_ms` is a cooldown old
            let last_ms = if t.recovered || row_gone {
                now_ms.saturating_sub(*cooldown)
            } else {
                t.tried_ms
            };
            let track = Track {
                last_ms,
                tries: t.tries.saturating_sub(u32::from(row_gone)),
            };
            changed |= state.tracks.insert(c.track.clone(), track) != Some(track);
        }
        if changed {
            // the version is the one just read, so this cannot fail
            let _ = self.planner.set_state(state);
        }
        counted.into_iter().map(|(c, _)| c).collect()
    }

    /// After planning: keep the counts, and say them on the plans.
    pub(super) fn note_tries(&mut self, counted: &[Counted], out: &mut PlanOutcome, now_ms: i64) {
        for c in counted {
            let track = self.planner.state().tracks.get(&c.track).copied();
            let plan = out.plans.iter_mut().find(|p| p.playbook == c.playbook);
            let gone = plan.as_ref().is_some_and(|p| {
                p.preconditions
                    .iter()
                    .any(|x| x.outcome == CheckOutcome::Failed)
            });
            let asks = plan.as_ref().is_some_and(|p| p.escalated);
            if gone {
                if let Some(t) = self.tries.get_mut(&c.name) {
                    t.recovered = true;
                }
                continue;
            }
            // the daily word on a failure already planned (FT-1393): seen,
            // and no try
            if plan.is_none()
                && out
                    .suppressed
                    .iter()
                    .any(|s| s.playbook == c.playbook && matches!(s.reason, SuppressReason::Repeat))
            {
                if let Some(t) = self.tries.get_mut(&c.name) {
                    t.seen_ms = now_ms;
                }
                continue;
            }
            if let Some(p) = plan {
                say_tries(p);
            } else if !out.suppressed.iter().any(|s| {
                s.playbook == c.playbook
                    && matches!(
                        s.reason,
                        SuppressReason::Cooldown { .. }
                            | SuppressReason::Escalated
                            | SuppressReason::Superseded { .. }
                    )
            }) {
                // planned work explains it: not a sighting
                continue;
            }
            let Some(track) = track.filter(|t| t.tries > 0) else {
                continue;
            };
            self.tries.insert(
                c.name.clone(),
                Tries {
                    tries: track.tries,
                    // the planner moves it only when it makes a plan
                    tried_ms: track.last_ms,
                    seen_ms: now_ms,
                    recovered: false,
                    asked: asks || self.tries.get(&c.name).is_some_and(|t| t.asked),
                    track: c.track.clone(),
                },
            );
        }
        while self.tries.len() > MAX_TRIES {
            let Some(oldest) = self
                .tries
                .iter()
                .min_by_key(|(_, t)| t.seen_ms)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.tries.remove(&oldest);
        }
    }
}

/// The words of a later report. They say how often the problem came back and
/// never that a fix was tried: in warn mode nothing is run, and some problems
/// have no fix that could be (FT-1371).
pub(super) fn say_tries(p: &mut WouldHave) {
    let before = p.attempt.saturating_sub(1);
    if p.escalated {
        let reports = if before == 1 { "report" } else { "reports" };
        p.explain = format!(
            "{} It is still happening after {before} {reports}: a person needs to look.",
            p.explain
        );
        p.notes.retain(|n| !n.ends_with("; escalating"));
        p.notes.push(format!(
            "still happening after {before} counted {reports}; asks for a person (warn mode: nothing was run)"
        ));
    } else if p.attempt > 1 {
        p.explain = format!("{} It happened again: time {}.", p.explain, p.attempt);
    }
}
