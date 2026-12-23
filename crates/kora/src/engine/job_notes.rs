//! Saying on a row that a job of the device tool was at work (FT-1403,
//! [`crate::jobs`]). Words only: ids, fingerprints, pairing, score groups,
//! incidents, urgency and counts never read them.
//!
//! A row says it for its own line when it is stored. A row that counts up
//! says it too for a later repeat inside a job ("a later repeat: ..."), once
//! per job; a scored row is left as scored.

use super::*;

/// Most job notes on one row; the first ones stay.
const MAX_JOB_NOTES: usize = 3;
/// Most lines of users' units remembered; the oldest goes first.
const MAX_USER_LINES: usize = 2000;

impl Engine {
    /// A line of a user's unit: a job names the system's units, so one of the
    /// same name is not this one.
    pub(super) fn note_scope(&mut self, e: &Event) {
        let users = e
            .field("unit_scope")
            .is_some_and(|s| !s.is_empty() && s != "system");
        let Some(unit) = e.unit.as_deref().filter(|_| users) else {
            return;
        };
        let line = (e.device.clone(), unit.to_string(), e.time_ms);
        self.user_lines.push_back(line);
        while self.user_lines.len() > MAX_USER_LINES {
            self.user_lines.pop_front();
        }
    }

    fn users_line(&self, device: &str, unit: &str, at_ms: i64) -> bool {
        self.user_lines
            .iter()
            .any(|(d, u, t)| *t == at_ms && u == unit && d == device)
    }

    /// The jobs Kora knows of, replacing what she had.
    pub fn set_job_notes(&mut self, jobs: Vec<JobNote>) {
        self.jobs = jobs;
    }

    /// The system unit an incident is about, when it is about one (a ticket
    /// row's own plan names none).
    fn unit_of(&self, rec: &IncidentRecord) -> Option<String> {
        if rec.kind != IncidentKind::Events {
            return None;
        }
        let own = self.own_problem(rec);
        let unit = own.split_once("|unit:")?.1;
        // `user:1000:x.service` is another unit than the system's
        (!unit.contains(':')).then(|| unit.to_string())
    }

    /// Say the jobs at work at the time of a row that is being stored.
    pub(super) fn say_jobs(&self, w: &mut StoredWouldHave) {
        if self.cfg.ns != crate::model::REAL || !w.job_notes.is_empty() || self.jobs.is_empty() {
            return;
        }
        let rec = w.incident.as_deref().and_then(|i| self.incidents.get(i));
        // a row about several devices is not one job's doing
        if rec.is_some_and(|r| r.kind == IncidentKind::Cross) {
            return;
        }
        let unit = w.plan.trigger.unit.clone().or_else(|| {
            rec.filter(|_| w.plan.playbook == "open_ticket")
                .and_then(|r| self.unit_of(r))
        });
        let at_ms = w.plan.trigger.time_ms;
        let unit = unit.filter(|u| !self.users_line(&w.plan.device, u, at_ms));
        w.job_notes = self
            .jobs
            .iter()
            .filter_map(|j| j.says(&w.plan.device, unit.as_deref(), at_ms))
            .take(MAX_JOB_NOTES)
            .collect();
    }

    /// A row counted a later sighting: say a job that was at work then and is
    /// not on the row yet.
    pub(super) fn note_repeat(&mut self, row: &str, device: &str, unit: Option<&str>, at_ms: i64) {
        let unit = unit.filter(|u| !self.users_line(device, u, at_ms));
        let said: Vec<(String, String)> = self
            .jobs
            .iter()
            .filter_map(|j| Some((format!("job {} ", j.job), j.says(device, unit, at_ms)?)))
            .collect();
        if said.is_empty() || !self.mark_history(row).is_empty() {
            return;
        }
        let Some(mut w) = self.would_have(row).cloned() else {
            return;
        };
        let before = w.job_notes.len();
        for (job, words) in said {
            if w.job_notes.len() < MAX_JOB_NOTES && !w.job_notes.iter().any(|n| n.contains(&job)) {
                w.job_notes.push(format!("a later repeat: {words}"));
            }
        }
        if w.job_notes.len() > before {
            self.replace_would_have(w);
        }
    }

    /// [`Engine::note_repeat`] for a ticket row that counted `rec`.
    pub(super) fn note_problem_repeat(&mut self, row: &str, rec: &IncidentRecord) {
        if rec.kind != IncidentKind::Events || self.jobs.is_empty() {
            return;
        }
        let Some(device) = rec.devices.first() else {
            return;
        };
        let unit = self.unit_of(rec);
        self.note_repeat(row, device, unit.as_deref(), rec.last_ms);
    }
}
