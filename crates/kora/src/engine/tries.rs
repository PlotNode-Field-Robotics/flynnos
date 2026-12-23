//! Kora counts the tries (FT-1372). The planner's own count is dropped when an
//! incident closes (30 minutes of quiet), so every return of a problem was
//! "attempt 1" and she never asked for a person. She keeps her own count, per
//! device and problem (for a unit or container playbook: the unit, whatever
//! the line said), saved with her state, and hands it to the planner.
//!
//! Only for a playbook that would change something (a record has nothing to
//! try twice). In warn mode nothing is run, so there is no result to count:
//! a try is a problem that **came back**, after the playbook's cooldown with
//! nothing seen of it, or after its check said it was gone. Lines that keep
//! coming are one try. Past `max_tries` the planner escalates once (asks for
//! a person) and then stays quiet. The count starts over after
//! [`PROBLEM_QUIET_MS`] with nothing seen, when the problem is over.
//!
//! Action mode: a try will be counted by what its remedy did. That result
//! belongs in [`Engine::note_tries`]; today only warn-mode playbooks of real
//! devices are counted here.

use super::problems::{UNIT_PLAYBOOKS, unit_key};
use super::*;
use kora_core::planner::{PlanOutcome, Track, plan_key};
use kora_core::playbook::Playbook;

/// Most problems counted; the one unseen longest goes first.
const MAX_TRIES: usize = 2000;
/// Verbs that change nothing.
const RECORD_VERBS: &[&str] = &["record", "alert", "ticket", "verify"];

/// What Kora counted for one problem.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct Tries {
    /// The planner's count: plans made, the escalation one of them.
    #[serde(default)]
    tries: u32,
    /// When a line of it was last seen.
    #[serde(default)]
    seen_ms: i64,
    /// Its check said it was gone: the next line is a return.
    #[serde(default)]
    recovered: bool,
}

/// One playbook's problem, for one event.
pub(super) struct Counted {
    playbook: String,
    /// Kora's name for the problem.
    name: String,
    /// The planner's key for it ([`kora_core::planner`]'s own format).
    track: String,
}

fn changes_something(pb: &Playbook) -> bool {
    pb.pause
        .iter()
        .chain(&pb.remedy)
        .any(|s| !RECORD_VERBS.contains(&s.verb.as_str()))
}

impl Engine {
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
            .filter(|p| matching.contains(&p.id) && p.mode == Mode::Warn && changes_something(p))
            .map(|p| {
                let key = plan_key(p, e);
                let what = unit
                    .clone()
                    .filter(|_| UNIT_PLAYBOOKS.contains(&p.id.as_str()))
                    .unwrap_or_else(|| format!("{}|{key}", e.device));
                let c = Counted {
                    playbook: p.id.clone(),
                    name: format!("{}|{what}", p.id),
                    track: format!("{}|{}|{key}", p.id, e.device),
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
            let Some(t) = self.tries.get(&c.name) else {
                // a count the planner holds from before this version stands
                continue;
            };
            let unseen = now_ms.saturating_sub(t.seen_ms);
            if unseen > PROBLEM_QUIET_MS {
                changed |= state.tracks.remove(&c.track).is_some();
                self.tries.remove(&c.name);
                continue;
            }
            // the planner plans again once `last_ms` is a cooldown old
            let last_ms = if t.recovered {
                now_ms.saturating_sub(*cooldown)
            } else if unseen >= *cooldown {
                t.seen_ms
            } else {
                now_ms
            };
            let track = Track {
                last_ms,
                tries: t.tries,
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
            let tries = self.planner.state().tracks.get(&c.track).map(|t| t.tries);
            let plan = out.plans.iter_mut().find(|p| p.playbook == c.playbook);
            let gone = plan.as_ref().is_some_and(|p| {
                p.preconditions
                    .iter()
                    .any(|x| x.outcome == CheckOutcome::Failed)
            });
            if gone {
                if let Some(t) = self.tries.get_mut(&c.name) {
                    t.recovered = true;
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
            let Some(tries) = tries.filter(|t| *t > 0) else {
                continue;
            };
            self.tries.insert(
                c.name.clone(),
                Tries {
                    tries,
                    seen_ms: now_ms,
                    recovered: false,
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

/// The words of a later try.
fn say_tries(p: &mut WouldHave) {
    let before = p.attempt.saturating_sub(1);
    if p.escalated {
        let times = if before == 1 { "try" } else { "tries" };
        p.explain = format!(
            "{} It is back after {before} {times}: a person needs to look, the same fix is not planned again.",
            p.explain
        );
        p.notes.retain(|n| !n.ends_with("; escalating"));
        p.notes.push(format!(
            "came back after {before} counted {times}; asks for a person (warn mode: nothing was run)"
        ));
    } else if p.attempt > 1 {
        p.explain = format!("{} It came back: try {}.", p.explain, p.attempt);
    }
}
