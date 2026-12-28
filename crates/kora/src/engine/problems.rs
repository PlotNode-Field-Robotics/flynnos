//! One `open_ticket` suggestion per problem, not per incident (FT-1436).
//!
//! A problem is the incident's **own** problem: the device with the unit,
//! disk, container or setting and the playbook (the playbooks about one
//! unit's health share one problem per unit), or, when there is none, the
//! incident's fingerprint. A row names one problem, or, for a cross-device
//! incident, the problems of all its members. A cross-device incident counts
//! on a row only when that row already names every one of them. Else its
//! own row takes the new ones in place (names and evidence, appended to
//! `would_haves.jsonl` under the same id), and it gets a new row when it has
//! none yet, its row was scored (a scored row is not changed) or its row is
//! full. So no problem goes without a row naming its device and unit.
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
pub(super) const UNIT_PLAYBOOKS: &[&str] = &[
    "unit_failed",
    "restart_loop",
    "openrc_service_crashed",
    "openrc_respawn_loop",
    "mac_launchd_crash_loop",
    "container_died",
    "container_unhealthy",
    // FT-1872: a PiKVM unit failing says two lines, and failing again is the
    // same problem
    "kvmd_down",
    // FT-1374: not running is the same unit's trouble
    "expected_missing",
];

impl Problem {
    /// Its `open_ticket` row and the incidents counted on it.
    pub(super) fn counted_on_row(&self) -> Option<(&str, &[String])> {
        self.wh.as_deref().map(|w| (w, self.incidents.as_slice()))
    }
}

/// One open suggestion. Every field has a default: a state file that lacks
/// one must still load.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Problem {
    /// The problems it names: never more than fit in the row's evidence.
    #[serde(default)]
    names: Vec<String>,
    /// The fingerprints of the incidents it was started or counted for (not
    /// for a cross-device one), oldest first.
    #[serde(default)]
    lines: Vec<String>,
    /// Its incidents, oldest first.
    #[serde(default)]
    incidents: Vec<String>,
    /// The cross-device incident it was started for, if one.
    #[serde(default)]
    cross: Option<String>,
    /// Its `open_ticket` would-have (none when act mode started it).
    #[serde(default)]
    wh: Option<String>,
    /// The fingerprint its ticket is filed under.
    #[serde(default)]
    fingerprint: String,
    #[serde(default)]
    pub count: u64,
    #[serde(default)]
    pub last_ms: i64,
    #[serde(default = "low")]
    urgency: Urgency,
}

fn low() -> Urgency {
    Urgency::Low
}

/// What an incident is about, to find its row by.
struct About {
    /// The problems that a row must name: the incident's own, or all the
    /// members' of a cross-device one.
    names: Vec<String>,
    /// Its fingerprint (not for a cross-device one).
    line: Option<String>,
    incidents: Vec<String>,
    /// How much it adds to a row's count: the lines of a repeating app
    /// (FT-1850), else one.
    times: u64,
}

impl Problem {
    fn holds(&self, a: &About) -> bool {
        a.names.iter().all(|n| self.names.contains(n)) || self.holds_line(a)
    }

    /// An incident with no problem name but its line is the one seen as that
    /// line before. A named one is not: the same words for another disk.
    fn holds_line(&self, a: &About) -> bool {
        a.line
            .as_ref()
            .is_some_and(|l| a.names.first() == Some(l) && self.lines.contains(l))
    }

    /// Is this the row that `a` replaces: the same problems, or one single
    /// problem seen as the same line?
    fn same_as(&self, a: &About) -> bool {
        (self.names.len() == a.names.len() && a.names.iter().all(|n| self.names.contains(n)))
            || (self.names.len() == 1 && self.holds_line(a))
    }
}

/// Add `item` as the newest, dropping the oldest past the cap.
fn push_bounded(list: &mut Vec<String>, item: String) {
    list.retain(|x| *x != item);
    list.push(item);
    if list.len() > MAX_PARTS {
        list.drain(..list.len() - MAX_PARTS);
    }
}

/// A problem's name as a person reads it: "DV-4 x.service".
pub(crate) fn readable(name: &str) -> String {
    match name.split_once('|') {
        Some((device, what)) => {
            let what = what.strip_prefix("unit:").unwrap_or(what);
            let what = what.strip_prefix("container:").unwrap_or(what);
            format!("{device} {what}")
        }
        None => name.to_string(),
    }
}

/// "This unit (or container) of this device", with the scope of a unit that
/// is not the system's: `x.service` of a user is another unit.
pub(super) fn unit_key(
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
pub(super) fn plan_problem(p: &WouldHave, scope: Option<&str>) -> String {
    // a standing Mac line is a condition now: a record from before must give
    // the name its condition has, or it would be suggested once more
    let subject = match p.playbook.as_str() {
        condition::POSTURE => p.key.strip_prefix("setting="),
        condition::UPDATES => Some("macos"),
        _ => None,
    };
    if let Some(s) = subject {
        return format!("{}{}:{}:{s}", condition::PREFIX, p.device, p.playbook);
    }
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
    /// Write down what an incident is about, from a line of it: once, and
    /// again (`refresh`) when the record reopens or the same line is said
    /// about something else (the same words for another disk).
    pub(super) fn note_own(&mut self, id: &str, e: &Event, matching: &[String], refresh: bool) {
        if !refresh && self.own.contains_key(id) {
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
            let pb = self.planner.playbooks().iter().find(|p| {
                matching.contains(&p.id) && !OBSERVE_ONLY_CLASSES.contains(&p.id.as_str())
            })?;
            Some(format!("{}|{}|{}", e.device, pb.id, plan_key(pb, e)))
        });
        if let Some(own) = own {
            self.own.insert(id.to_string(), own);
        }
    }

    /// The incident's own problem.
    pub(super) fn own_problem(&self, r: &IncidentRecord) -> String {
        // a condition, a silence: the fingerprint says all of it
        if r.kind != IncidentKind::Events
            || r.fingerprint.starts_with(condition::PREFIX)
            || Self::is_repeating(r)
            || Self::is_flood(r)
        {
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

    /// The members of a cross-device incident.
    pub(super) fn members(&self, cross: &str) -> Vec<&IncidentRecord> {
        self.incidents
            .values()
            .filter(|r| r.cross.as_deref() == Some(cross))
            .collect()
    }

    /// The problems of a cross-device incident's members.
    fn member_problems(&self, cross: &str) -> BTreeSet<String> {
        self.members(cross)
            .into_iter()
            .map(|r| self.own_problem(r))
            .collect()
    }

    /// One line per problem in `names` with what its member says, and how
    /// many more members of `cross` these names leave out.
    pub(super) fn member_lines(&self, cross: &str, names: &[String]) -> Vec<String> {
        let members = self.members(cross);
        let mut lines: Vec<String> = names
            .iter()
            .map(
                |n| match members.iter().find(|r| self.own_problem(r) == *n) {
                    Some(r) => format!("{}: {}", readable(n), clean(&r.cause.message, 150)),
                    None => readable(n),
                },
            )
            .collect();
        let more = self
            .member_problems(cross)
            .iter()
            .filter(|n| !names.contains(n))
            .count();
        if more > 0 {
            lines.push(format!("and {more} more"));
        }
        lines
    }

    /// Each member of a cross-device incident, for a ticket body.
    pub(crate) fn member_list(&self, cross: &str) -> Vec<String> {
        let names: Vec<String> = self.member_problems(cross).into_iter().collect();
        let shown = names.len().min(MAX_PARTS);
        self.member_lines(cross, &names[..shown])
    }

    /// The problems any row started for this cross-device incident names.
    fn named_for(&self, cross: &str) -> BTreeSet<&String> {
        self.problems
            .iter()
            .filter(|p| p.cross.as_deref() == Some(cross))
            .flat_map(|p| &p.names)
            .collect()
    }

    /// The newest row started for this cross-device incident.
    fn row_of(&self, cross: &str) -> Option<usize> {
        self.problems
            .iter()
            .rposition(|p| p.cross.as_deref() == Some(cross))
    }

    fn about(&self, rec: &IncidentRecord) -> About {
        let mut incidents = vec![rec.id.clone()];
        if rec.kind == IncidentKind::Cross {
            let mut names = self.member_problems(&rec.id);
            if names.is_empty() {
                names.insert(rec.fingerprint.clone());
            }
            incidents.extend(self.members(&rec.id).iter().map(|r| r.id.clone()));
            return About {
                names: names.into_iter().collect(),
                line: None,
                incidents,
                times: 1,
            };
        }
        About {
            names: vec![self.own_problem(rec)],
            line: Some(rec.fingerprint.clone()),
            incidents,
            times: if Self::is_repeating(rec) {
                rec.count
            } else {
                1
            },
        }
    }

    fn count_on(&mut self, i: usize, about: About, now_ms: i64) -> String {
        let p = &mut self.problems[i];
        p.count = p.count.saturating_add(about.times);
        p.last_ms = now_ms;
        if let Some(line) = about.line {
            push_bounded(&mut p.lines, line);
        }
        for id in about.incidents {
            push_bounded(&mut p.incidents, id);
        }
        p.fingerprint.clone()
    }

    /// Is `rec` a repeat of an open suggestion? Then count it there and give
    /// the fingerprint that suggestion's ticket is under. `None`: it needs a
    /// suggestion of its own ([`Engine::start_problem`]). What a cross-device
    /// row takes in is left in `grown`.
    pub(crate) fn seen_again(
        &mut self,
        rec: &IncidentRecord,
        act: bool,
        now_ms: i64,
    ) -> Option<String> {
        self.grown = None;
        let about = self.about(rec);
        let own_row = (rec.kind == IncidentKind::Cross)
            .then(|| self.row_of(&rec.id))
            .flatten();
        if let Some(i) = own_row {
            let named = self.named_for(&rec.id);
            let missing: Vec<String> = about
                .names
                .iter()
                .filter(|n| !named.contains(n))
                .cloned()
                .collect();
            let p = &self.problems[i];
            if !missing.is_empty() || rec.urgency > p.urgency {
                let scored =
                    p.wh.as_deref()
                        .is_some_and(|w| !self.mark_history(w).is_empty());
                let room = MAX_PARTS.saturating_sub(p.names.len());
                if scored || (!missing.is_empty() && room == 0) {
                    return None;
                }
                let added: Vec<String> = missing.into_iter().take(room).collect();
                let p = &mut self.problems[i];
                p.names.extend(added.iter().cloned());
                p.urgency = p.urgency.max(rec.urgency);
                self.grown = Some(added);
                return Some(self.count_on(i, about, now_ms));
            }
        }
        // the row about the fewest other things, then the newest; a cross
        // row that filled up counts with the rows beside it
        let found = self
            .problems
            .iter()
            .enumerate()
            .filter(|(_, p)| p.holds(&about))
            .max_by_key(|(_, p)| (std::cmp::Reverse(p.names.len()), p.last_ms))
            .map(|(i, _)| i)
            .or(own_row);
        let i = found?;
        let p = &self.problems[i];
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
            if let Some(wh) = p.wh.clone() {
                self.note_problem_repeat(&wh, rec);
            }
        }
        Some(self.count_on(i, about, now_ms))
    }

    /// A new suggestion for `rec`'s problem, in place of an older one for the
    /// same. Gives the problems it names.
    pub(crate) fn start_problem(
        &mut self,
        rec: &IncidentRecord,
        wh: Option<String>,
        now_ms: i64,
    ) -> Vec<String> {
        let mut about = self.about(rec);
        let cross = (rec.kind == IncidentKind::Cross).then(|| rec.id.clone());
        // beside a full row, the next one names what that one could not
        if self
            .row_of(&rec.id)
            .is_some_and(|i| self.problems[i].names.len() >= MAX_PARTS)
        {
            let named = self.named_for(&rec.id);
            let rest: Vec<String> = about
                .names
                .iter()
                .filter(|n| !named.contains(n))
                .cloned()
                .collect();
            if !rest.is_empty() {
                about.names = rest;
            }
        }
        about.names.truncate(MAX_PARTS);
        let mut lines = Vec::new();
        let mut incidents = Vec::new();
        let (old, kept): (Vec<Problem>, Vec<Problem>) = std::mem::take(&mut self.problems)
            .into_iter()
            .partition(|p| p.same_as(&about));
        for p in old {
            if let Some(w) = &p.wh {
                self.keep_seen(w, p.count, p.last_ms);
            }
            for l in p.lines {
                push_bounded(&mut lines, l);
            }
            for i in p.incidents {
                push_bounded(&mut incidents, i);
            }
        }
        if let Some(line) = about.line {
            push_bounded(&mut lines, line);
        }
        for id in about.incidents {
            push_bounded(&mut incidents, id);
        }
        self.problems = kept;
        self.problems.push(Problem {
            names: about.names.clone(),
            lines,
            incidents,
            cross,
            wh,
            fingerprint: rec.fingerprint.clone(),
            count: about.times,
            last_ms: now_ms,
            urgency: rec.urgency,
        });
        while self.problems.len() > MAX_PROBLEMS {
            let Some(i) = (0..self.problems.len()).min_by_key(|i| self.problems[*i].last_ms) else {
                break;
            };
            let old = self.problems.remove(i);
            if let Some(w) = &old.wh {
                self.keep_seen(w, old.count, old.last_ms);
            }
        }
        about.names
    }

    /// The row of a cross-device incident took in more members: say so on
    /// its would-have (same id and time, a new line in the file).
    pub(super) fn refresh_row(&mut self, rec: &IncidentRecord, subject: &str) {
        let Some(p) = self.row_of(&rec.id).map(|i| &self.problems[i]) else {
            return;
        };
        let Some(mut w) = p.wh.as_deref().and_then(|w| self.would_have(w)).cloned() else {
            return;
        };
        w.evidence = self.member_lines(&rec.id, &p.names);
        w.plan.explain = format!("Warn mode: Kora would have opened a ticket: {subject}");
        w.plan.expected = format!("a ticket \"{subject}\" exists");
        w.plan.urgency = p.urgency;
        self.replace_would_have(w);
    }

    /// The row of a repeating app's incident shows the examples the incident
    /// has now. A scored row is left as scored.
    pub(super) fn refresh_examples(&mut self, incident: &str) {
        let Some(wh) = self
            .problems
            .iter()
            .find(|p| p.incidents.iter().any(|i| i == incident))
            .and_then(|p| p.wh.clone())
        else {
            return;
        };
        let Some(rec) = self.incidents.get(incident) else {
            return;
        };
        let evidence: Vec<String> = rec.events.iter().map(|e| clean(&e.message, 300)).collect();
        if !self.mark_history(&wh).is_empty() {
            return;
        }
        let Some(mut w) = self.would_have(&wh).cloned() else {
            return;
        };
        // the first line shown is the error failing now
        let first = evidence.first().cloned().unwrap_or_default();
        if w.evidence != evidence || w.plan.trigger.message != first {
            w.plan.trigger.message = first;
            w.evidence = evidence;
            self.replace_would_have(w);
        }
    }

    /// An incident that only counts (no output of its own) was said again.
    pub(super) fn count_repeat(&mut self, incident: &str, now_ms: i64) {
        self.count_lines(incident, 1, now_ms);
    }

    /// [`Engine::count_repeat`] for `n` sightings at once.
    pub(super) fn count_lines(&mut self, incident: &str, n: u64, now_ms: i64) {
        for p in &mut self.problems {
            if p.incidents.iter().any(|i| i == incident) {
                p.count = p.count.saturating_add(n);
                p.last_ms = now_ms;
            }
        }
        self.count_rows(incident, n, now_ms);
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

    #[test]
    fn a_state_file_lacking_any_one_field_still_loads() {
        let problem = serde_json::json!({
            "names": ["DV-4|unit:x.service"], "lines": ["dev:DV-4:x"], "incidents": ["inc-1"],
            "cross": "xinc-1",
            "wh": "wh-1", "fingerprint": "dev:DV-4:x", "count": 2, "last_ms": 1, "urgency": "high",
        });
        let whole = serde_json::json!({
            "updater": {}, "planner": null, "units": {"by": {}}, "held_silence": {},
            "repeats": {}, "starts": [], "sampled": {},
            "problems": [problem.clone()], "own": {}, "listed": {},
            "boots": {}, "net": {}, "rows": {}, "tries": {},
        });
        let loads =
            |v: &serde_json::Value| serde_json::from_value::<super::super::Saved>(v.clone());
        loads(&whole).expect("whole");
        for field in whole.as_object().unwrap().keys() {
            let mut v = whole.clone();
            v.as_object_mut().unwrap().remove(field);
            assert!(loads(&v).is_ok(), "without {field}");
        }
        for field in problem.as_object().unwrap().keys() {
            let mut v = whole.clone();
            v["problems"][0].as_object_mut().unwrap().remove(field);
            assert!(loads(&v).is_ok(), "without problems.{field}");
        }
    }
}
