//! One `open_ticket` suggestion per problem, not per incident (FT-1436).
//!
//! A problem is the incident's **own** problem: the device with the unit,
//! disk, container or setting and the playbook (the playbooks about one
//! unit's health share one problem per unit), or, when there is none, the
//! incident's fingerprint. A cross-device incident's problem is the class
//! with that set of devices and their own problems: the same set again is a
//! repeat, another set is a new problem. What else an incident happens to
//! touch never becomes part of its row.
//!
//! The same problem again counts on the open suggestion (how often, last
//! seen) and makes no new row, in warn and act mode alike; in act mode the
//! repeat goes to the problem's ticket. A row that was scored (right, wrong
//! or noise) goes on counting too: the owner has judged that problem.
//!
//! A new suggestion only comes when the urgency went up, or the earlier
//! problem was really over: in act mode the ticket sink sees to that (it
//! writes a new ticket when the old one is closed); in warn mode, when no
//! incident of it is open and nothing was seen of it for [`PROBLEM_QUIET_MS`].

use super::*;

/// Warn mode: a problem resolved and unseen this long is over. Eight days,
/// so a weekly job that fails again is the same problem, and so is anything
/// daily (the macOS updates line, a nightly unit).
pub const PROBLEM_QUIET_MS: i64 = 8 * 24 * 3600 * 1000;
/// Most problems remembered; the one unseen longest goes first.
const MAX_PROBLEMS: usize = 2000;
/// Most keys, and most incidents, kept for one problem (the newest).
const MAX_PARTS: usize = 64;

/// The playbooks whose problem is "this unit (or container) is unhealthy",
/// whatever the line said: one problem per unit.
const UNIT_PLAYBOOKS: &[&str] = &[
    "unit_failed",
    "restart_loop",
    "openrc_service_crashed",
    "openrc_respawn_loop",
    "mac_launchd_crash_loop",
    "container_died",
    "container_unhealthy",
];

/// One open suggestion.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Problem {
    /// The problems it stands for, oldest first.
    keys: Vec<String>,
    /// Its incidents, oldest first.
    incidents: Vec<String>,
    /// The incident that started it, and how often it had come back then:
    /// a later return of the same record is another occurrence.
    born: String,
    #[serde(default)]
    born_reopens: u32,
    /// Its `open_ticket` would-have (none when act mode started it).
    #[serde(default)]
    wh: Option<String>,
    /// The fingerprint its ticket is filed under.
    fingerprint: String,
    pub count: u64,
    pub last_ms: i64,
    urgency: Urgency,
}

/// Add `item` as the newest, dropping the oldest past the cap.
fn push_bounded(list: &mut Vec<String>, item: String) {
    list.retain(|x| *x != item);
    list.push(item);
    if list.len() > MAX_PARTS {
        list.drain(..list.len() - MAX_PARTS);
    }
}

/// "This unit (or container) of this device", with the scope of a unit that
/// is not the system's: `x.service` of a user is another unit.
fn unit_key(
    device: &str,
    unit: Option<&str>,
    scope: Option<&str>,
    container: Option<&str>,
) -> Option<String> {
    let scope = scope.filter(|s| !s.is_empty() && *s != "system");
    match (unit, scope, container) {
        (Some(u), Some(s), _) => Some(format!("{device}|unit:{s}:{u}")),
        (Some(u), None, _) => Some(format!("{device}|unit:{u}")),
        (None, _, Some(c)) => Some(format!("{device}|container:{c}")),
        _ => None,
    }
}

/// The problem one plan is about.
fn plan_problem(p: &WouldHave, scope: Option<&str>) -> String {
    let unit = UNIT_PLAYBOOKS
        .contains(&p.playbook.as_str())
        .then(|| {
            let t = &p.trigger;
            unit_key(&p.device, t.unit.as_deref(), scope, t.container.as_deref())
        })
        .flatten();
    unit.unwrap_or_else(|| format!("{}|{}|{}", p.device, p.playbook, p.key))
}

impl Engine {
    /// Write down, once, what an incident made from `e` is about.
    pub(super) fn note_own(
        &mut self,
        id: &str,
        e: &Event,
        matching: &[String],
        planned: &[WouldHave],
    ) {
        if self.own.contains_key(id) {
            return;
        }
        let unit = matching
            .iter()
            .any(|m| UNIT_PLAYBOOKS.contains(&m.as_str()))
            .then(|| {
                unit_key(
                    &e.device,
                    e.unit.as_deref(),
                    e.field("unit_scope"),
                    e.container.as_deref(),
                )
            })
            .flatten();
        let own = unit.or_else(|| {
            planned
                .first()
                .map(|p| plan_problem(p, e.field("unit_scope")))
        });
        if let Some(own) = own {
            self.own.insert(id.to_string(), own);
        }
    }

    /// The incident's own problem.
    pub(super) fn own_problem(&self, r: &IncidentRecord) -> String {
        // a condition, a silence: the fingerprint says all of it
        if r.kind != IncidentKind::Events || r.fingerprint.starts_with(condition::PREFIX) {
            return r.fingerprint.clone();
        }
        if let Some(own) = self.own.get(&r.id) {
            return own.clone();
        }
        // a record from before this version
        r.would_haves
            .iter()
            .find_map(|id| self.would_have(id))
            .map_or_else(|| r.fingerprint.clone(), |w| plan_problem(&w.plan, None))
    }

    /// The problems a cross-device class and its members add up to.
    pub(super) fn set_problem(&self, class: &str, members: &[&IncidentRecord]) -> String {
        let set: BTreeSet<String> = members.iter().map(|r| self.own_problem(r)).collect();
        let set: Vec<String> = set.into_iter().collect();
        format!("cross|{class}|{}", set.join(" + "))
    }

    fn members(&self, cross: &str) -> Vec<&IncidentRecord> {
        self.incidents
            .values()
            .filter(|r| r.cross.as_deref() == Some(cross))
            .collect()
    }

    fn problem_keys(&self, rec: &IncidentRecord) -> Vec<String> {
        if rec.kind == IncidentKind::Cross {
            let class = rec.playbooks.first().map_or("", String::as_str);
            return vec![self.set_problem(class, &self.members(&rec.id))];
        }
        let own = self.own_problem(rec);
        let mut keys = vec![rec.fingerprint.clone()];
        if own != rec.fingerprint {
            keys.push(own);
        }
        keys
    }

    /// Is this suggestion about `rec`: the same incident, the same problem,
    /// or (for a cross-device incident) the row its first member has just
    /// started for this same trouble?
    fn is_about(&self, p: &Problem, rec: &IncidentRecord, keys: &[String]) -> bool {
        p.incidents.contains(&rec.id)
            || p.keys.iter().any(|k| keys.contains(k))
            || (rec.kind == IncidentKind::Cross
                && self.incidents.get(&p.born).is_some_and(|b| {
                    b.is_open()
                        && b.reopens == p.born_reopens
                        && b.cross.as_deref() == Some(rec.id.as_str())
                }))
    }

    /// Is `rec` a repeat of an open suggestion? Then count it there and give
    /// the fingerprint that suggestion's ticket is under. `None`: it needs a
    /// suggestion of its own ([`Engine::start_problem`]).
    pub(crate) fn seen_again(
        &mut self,
        rec: &IncidentRecord,
        act: bool,
        now_ms: i64,
    ) -> Option<String> {
        let keys = self.problem_keys(rec);
        let (i, p) = self
            .problems
            .iter()
            .enumerate()
            .filter(|(_, p)| self.is_about(p, rec, &keys))
            .max_by_key(|(_, p)| (p.incidents.contains(&rec.id), p.last_ms))?;
        if rec.urgency > p.urgency {
            return None;
        }
        if !act {
            // no row to count on: warn mode has not said it yet
            p.wh.as_deref().and_then(|w| self.would_have(w))?;
            let others = || p.incidents.iter().filter_map(|id| self.incidents.get(id));
            let still_open = others().any(|r| r.id != rec.id && r.is_open());
            let last = others()
                .filter_map(|r| r.closed_ms)
                .fold(p.last_ms, i64::max);
            if !still_open && now_ms.saturating_sub(last) > PROBLEM_QUIET_MS {
                return None;
            }
        }
        let p = &mut self.problems[i];
        p.count = p.count.saturating_add(1);
        p.last_ms = now_ms;
        for k in keys {
            push_bounded(&mut p.keys, k);
        }
        push_bounded(&mut p.incidents, rec.id.clone());
        Some(p.fingerprint.clone())
    }

    /// A new suggestion for `rec`'s problem, in place of any older one.
    pub(crate) fn start_problem(&mut self, rec: &IncidentRecord, wh: Option<String>, now_ms: i64) {
        let new_keys = self.problem_keys(rec);
        let about: Vec<bool> = self
            .problems
            .iter()
            .map(|p| self.is_about(p, rec, &new_keys))
            .collect();
        let mut keys = Vec::new();
        let mut incidents = Vec::new();
        let mut kept = Vec::new();
        for (p, about) in std::mem::take(&mut self.problems).into_iter().zip(about) {
            if about {
                for k in p.keys {
                    push_bounded(&mut keys, k);
                }
                for i in p.incidents {
                    push_bounded(&mut incidents, i);
                }
            } else {
                kept.push(p);
            }
        }
        for k in new_keys {
            push_bounded(&mut keys, k);
        }
        push_bounded(&mut incidents, rec.id.clone());
        self.problems = kept;
        self.problems.push(Problem {
            keys,
            incidents,
            born: rec.id.clone(),
            born_reopens: rec.reopens,
            wh,
            fingerprint: rec.fingerprint.clone(),
            count: 1,
            last_ms: now_ms,
            urgency: rec.urgency,
        });
        while self.problems.len() > MAX_PROBLEMS {
            let Some(i) = (0..self.problems.len()).min_by_key(|i| self.problems[*i].last_ms) else {
                break;
            };
            self.problems.remove(i);
        }
    }

    /// An incident that only counts (no output of its own) was said again.
    pub(super) fn count_repeat(&mut self, incident: &str, now_ms: i64) {
        for p in &mut self.problems {
            if p.incidents.iter().any(|i| i == incident) {
                p.count = p.count.saturating_add(1);
                p.last_ms = now_ms;
            }
        }
    }

    /// The suggestion behind an `open_ticket` would-have, if still open.
    pub fn problem_of(&self, would_have: &str) -> Option<&Problem> {
        self.problems
            .iter()
            .find(|p| p.wh.as_deref() == Some(would_have))
    }

    /// The first start of this version: the suggestions already on disk are
    /// open problems, so their repeats count on them.
    pub(super) fn seed_problems(&mut self) {
        let rows: Vec<(String, String, i64, Urgency)> = self
            .would_haves
            .iter()
            .filter(|w| w.origin == Origin::Kora && w.plan.playbook == "open_ticket")
            .filter_map(|w| {
                let i = w.incident.clone()?;
                Some((w.plan.id.clone(), i, w.plan.at_ms, w.plan.urgency))
            })
            .collect();
        for (wh, incident, at_ms, urgency) in rows {
            let Some(mut rec) = self.incidents.get(&incident).cloned() else {
                continue;
            };
            rec.urgency = urgency;
            let at_ms = at_ms.max(rec.last_ms);
            self.start_problem(&rec, Some(wh), at_ms);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cap_drops_the_oldest_entry() {
        let mut list = Vec::new();
        // names that sort the other way round from their age
        for n in (0..=MAX_PARTS).rev() {
            push_bounded(&mut list, format!("{n:03}"));
        }
        assert_eq!(list.len(), MAX_PARTS);
        assert_eq!(list.first().map(String::as_str), Some("063"));
        assert_eq!(list.last().map(String::as_str), Some("000"));
    }
}
