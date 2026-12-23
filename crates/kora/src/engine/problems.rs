//! One `open_ticket` suggestion per problem, not per incident (FT-1436).
//!
//! A problem is named by its keys: the incident's fingerprint and, for each
//! of its plans, the device with the unit or container (for the playbooks
//! about one unit's health) or the device with the playbook and its plan
//! key. The same problem again counts on the open suggestion (how often,
//! last seen) and makes no new row, in warn and act mode alike; in act mode
//! the repeat goes to the problem's ticket.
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
    keys: BTreeSet<String>,
    incidents: BTreeSet<String>,
    /// Its `open_ticket` would-have (none when act mode started it).
    #[serde(default)]
    wh: Option<String>,
    /// The fingerprint its ticket is filed under.
    fingerprint: String,
    pub count: u64,
    pub last_ms: i64,
    urgency: Urgency,
}

fn bounded(set: &mut BTreeSet<String>) {
    while set.len() > MAX_PARTS {
        set.pop_first();
    }
}

impl Engine {
    fn problem_keys(&self, rec: &IncidentRecord) -> BTreeSet<String> {
        let mut keys = BTreeSet::from([rec.fingerprint.clone()]);
        let add = |r: &IncidentRecord, keys: &mut BTreeSet<String>| {
            for w in r.would_haves.iter().filter_map(|id| self.would_have(id)) {
                let p = &w.plan;
                let unit = UNIT_PLAYBOOKS
                    .contains(&p.playbook.as_str())
                    .then(|| {
                        let u = p.trigger.unit.as_ref().map(|u| format!("unit:{u}"));
                        u.or_else(|| {
                            p.trigger
                                .container
                                .as_ref()
                                .map(|c| format!("container:{c}"))
                        })
                    })
                    .flatten();
                keys.insert(match unit {
                    Some(u) => format!("{}|{u}", p.device),
                    // the list of waiting updates changes; the problem does not
                    None if p.playbook == condition::UPDATES => {
                        format!("{}|{}", p.device, p.playbook)
                    }
                    None => format!("{}|{}|{}", p.device, p.playbook, p.key),
                });
            }
        };
        add(rec, &mut keys);
        if rec.kind == IncidentKind::Cross {
            for r in self.incidents.values() {
                if r.cross.as_deref() == Some(rec.id.as_str()) {
                    keys.insert(r.fingerprint.clone());
                    add(r, &mut keys);
                }
            }
        }
        keys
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
        let mut keys = self.problem_keys(rec);
        let (i, p) = self
            .problems
            .iter()
            .enumerate()
            .filter(|(_, p)| !p.keys.is_disjoint(&keys))
            .max_by_key(|(_, p)| p.last_ms)?;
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
        p.keys.append(&mut keys);
        p.incidents.insert(rec.id.clone());
        bounded(&mut p.keys);
        bounded(&mut p.incidents);
        Some(p.fingerprint.clone())
    }

    /// A new suggestion for `rec`'s problem, in place of any older one.
    pub(crate) fn start_problem(&mut self, rec: &IncidentRecord, wh: Option<String>, now_ms: i64) {
        let mut keys = self.problem_keys(rec);
        let mut incidents = BTreeSet::from([rec.id.clone()]);
        let old: Vec<Problem>;
        (old, self.problems) = std::mem::take(&mut self.problems)
            .into_iter()
            .partition(|p| !p.keys.is_disjoint(&keys));
        for mut p in old {
            keys.append(&mut p.keys);
            incidents.append(&mut p.incidents);
        }
        bounded(&mut keys);
        bounded(&mut incidents);
        self.problems.push(Problem {
            keys,
            incidents,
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
            if p.incidents.contains(incident) {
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
