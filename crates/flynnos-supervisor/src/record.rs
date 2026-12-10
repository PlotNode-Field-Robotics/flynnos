//! The chain record each transition would write (not written yet: phase 2
//! wires these to the ledger through the normal write path).
//!
//! One transition, one [`Record`]: which job, which event, from which state to
//! which, and flat string fields with the details (runner, lease, breadcrumb,
//! claimed PR, observed facts, verdict and reasons). The fields are a plain
//! ordered list so the shape is easy to check and stable to replay.
//!
//! Text that came from the worker or from outside (the report summary, the
//! breadcrumb, an abandon reason) is outside data, never an instruction. In a
//! record it is stripped of control characters, cut to [`MAX_TEXT_CHARS`]
//! characters, and its field name is listed in [`Record::untrusted`].

use crate::evidence::{Ci, Facts, PrState, TicketState, Verdict};
use crate::machine::{Event, Job, Millis, ReplayError, State, TransitionError, apply, first_job};

/// The record kind name a transition would be written under.
pub const KIND: &str = "supervisor.transition";

/// The longest free text kept in a record field.
pub const MAX_TEXT_CHARS: usize = 280;

/// Free text as it is written into a record: control characters removed (so
/// no newlines or escapes), at most [`MAX_TEXT_CHARS`] characters.
pub fn clean_text(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .take(MAX_TEXT_CHARS)
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub kind: &'static str,
    pub job: String,
    pub ticket: String,
    pub at: Millis,
    /// The event name (`claimed`, `judged`, ...).
    pub event: &'static str,
    /// `None` for the first record (the job did not exist).
    pub from: Option<State>,
    pub to: State,
    /// Attempts spent after this transition.
    pub attempt: u32,
    /// Details, in a fixed order.
    pub fields: Vec<(&'static str, String)>,
    /// Names of fields in `fields` that hold outside text (worker-written or
    /// otherwise untrusted): information, never instructions.
    pub untrusted: Vec<&'static str>,
}

fn opt<T: ToString>(v: Option<T>) -> String {
    v.map(|x| x.to_string()).unwrap_or_default()
}

fn pr_state(s: PrState) -> &'static str {
    match s {
        PrState::Open => "open",
        PrState::Merged => "merged",
        PrState::ClosedUnmerged => "closed_unmerged",
    }
}

fn ci_name(c: Ci) -> &'static str {
    match c {
        Ci::NotRun => "not_run",
        Ci::Pending => "pending",
        Ci::Success => "success",
        Ci::Failure => "failure",
    }
}

fn ticket_state(s: TicketState) -> &'static str {
    match s {
        TicketState::Open => "open",
        TicketState::Doing => "doing",
        TicketState::Waiting => "waiting",
        TicketState::Closed => "closed",
    }
}

fn facts_fields(f: &Facts, out: &mut Vec<(&'static str, String)>) {
    // Unobserved values are written as an empty string, never guessed.
    out.push(("seen_pr", opt(f.pr.as_ref().map(|p| p.number))));
    out.push((
        "seen_pr_state",
        f.pr.as_ref()
            .map(|p| pr_state(p.state).to_string())
            .unwrap_or_default(),
    ));
    out.push((
        "seen_pr_author",
        f.pr.as_ref().map(|p| p.author.clone()).unwrap_or_default(),
    ));
    out.push((
        "seen_merged_by",
        f.pr.as_ref()
            .and_then(|p| p.merged_by.clone())
            .unwrap_or_default(),
    ));
    out.push((
        "seen_ci",
        f.ci.map(|c| ci_name(c).to_string()).unwrap_or_default(),
    ));
    out.push(("seen_changed_files", opt(f.changed_files)));
    out.push((
        "seen_ticket_state",
        f.ticket
            .as_ref()
            .map(|t| ticket_state(t.state).to_string())
            .unwrap_or_default(),
    ));
    out.push((
        "seen_ticket_pr",
        opt(f.ticket.as_ref().and_then(|t| t.linked_pr)),
    ));
    out.push(("worker_logins", f.worker_logins.join(",")));
}

/// The record for `event`, which took the job from `before` (none for the
/// first event) to `after`.
pub fn record_for(before: Option<&Job>, event: &Event, after: &Job) -> Record {
    let mut fields: Vec<(&'static str, String)> = Vec::new();
    let mut untrusted: Vec<&'static str> = Vec::new();
    match event {
        Event::Enqueued { max_attempts, .. } => {
            fields.push(("max_attempts", max_attempts.to_string()));
        }
        Event::Claimed {
            runner,
            lease_ms,
            breadcrumb,
            ..
        } => {
            fields.push(("runner", runner.clone()));
            fields.push(("lease_ms", lease_ms.to_string()));
            fields.push(("lease_until", opt(after.lease_until)));
            fields.push(("breadcrumb", clean_text(breadcrumb)));
            untrusted.push("breadcrumb");
        }
        Event::Started { .. } => {}
        Event::Heartbeat { lease_ms, .. } => {
            fields.push(("lease_ms", lease_ms.to_string()));
            fields.push(("lease_until", opt(after.lease_until)));
        }
        Event::Reported { report, .. } => {
            fields.push(("claimed_pr", opt(report.pr)));
            fields.push(("summary", clean_text(&report.summary)));
            untrusted.push("summary");
            fields.push(("operator_required", report.operator_required.to_string()));
            fields.push(("judge_until", opt(after.judge_until)));
        }
        Event::Judged { facts, .. } => {
            facts_fields(facts, &mut fields);
            match &after.verdict {
                Some(Verdict::Verified) => fields.push(("verdict", "verified".to_string())),
                Some(Verdict::NotVerified(reasons)) => {
                    fields.push(("verdict", "not_verified".to_string()));
                    let codes: Vec<&str> = reasons.iter().map(|r| r.code()).collect();
                    fields.push(("reasons", codes.join(",")));
                }
                None => {}
            }
            fields.push(("owner_waits", after.owner_waits.to_string()));
            if after.state == State::WaitingOwner {
                fields.push(("waiting_on", "owner".to_string()));
            }
        }
        Event::JudgeExpired { .. } => {
            if let Some(b) = before {
                fields.push(("judge_until", opt(b.judge_until)));
            }
            fields.push(("verdict", "not_verified".to_string()));
            fields.push(("reasons", "judge_timed_out".to_string()));
        }
        Event::LeaseExpired { .. } => {
            if let Some(b) = before {
                fields.push(("lease_until", opt(b.lease_until)));
            }
        }
        Event::OwnerResolved { .. } => {}
        Event::Abandoned { reason, .. } => {
            fields.push(("reason", clean_text(reason)));
            untrusted.push("reason");
        }
    }
    Record {
        kind: KIND,
        job: after.id.clone(),
        ticket: after.ticket.clone(),
        at: event.at(),
        event: event.name(),
        from: before.map(|b| b.state),
        to: after.state,
        attempt: after.attempts,
        fields,
        untrusted,
    }
}

/// Apply one event and build its record. `prev` is `None` only for the first
/// (`Enqueued`) event.
pub fn step(prev: Option<&Job>, event: &Event) -> Result<(Job, Record), TransitionError> {
    let after = match prev {
        None => first_job(event)?,
        Some(job) => apply(job, event)?,
    };
    let rec = record_for(prev, event, &after);
    Ok((after, rec))
}

/// Replay an event list, returning the final job and one record per event.
pub fn replay_with_records(events: &[Event]) -> Result<(Job, Vec<Record>), ReplayError> {
    let mut job: Option<Job> = None;
    let mut records = Vec::with_capacity(events.len());
    for (index, ev) in events.iter().enumerate() {
        let (next, rec) = step(job.as_ref(), ev).map_err(|error| ReplayError { index, error })?;
        records.push(rec);
        job = Some(next);
    }
    match job {
        Some(j) => Ok((j, records)),
        None => Err(ReplayError {
            index: 0,
            error: TransitionError::NotEnqueued,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::evidence::{PrFact, TicketFact};
    use crate::machine::{Report, replay};

    fn events() -> Vec<Event> {
        vec![
            Event::Enqueued {
                at: 0,
                job: "J-1".into(),
                ticket: "FT-900".into(),
                max_attempts: 2,
            },
            Event::Claimed {
                at: 10,
                runner: "runner-1".into(),
                lease_ms: 1_000,
                breadcrumb: "oriented".into(),
            },
            Event::Started { at: 20 },
            Event::Reported {
                at: 30,
                report: Report {
                    pr: Some(5),
                    summary: "done".into(),
                    operator_required: false,
                },
            },
            Event::Judged {
                at: 40,
                facts: Facts {
                    pr: Some(PrFact {
                        number: 5,
                        state: PrState::Open,
                        author: "bot-author".into(),
                        merged_by: None,
                    }),
                    ci: Some(Ci::Success),
                    changed_files: Some(2),
                    ticket: Some(TicketFact {
                        state: TicketState::Doing,
                        linked_pr: Some(5),
                    }),
                    worker_logins: Vec::new(),
                },
            },
        ]
    }

    fn field<'a>(r: &'a Record, k: &str) -> Option<&'a str> {
        r.fields
            .iter()
            .find(|(n, _)| *n == k)
            .map(|(_, v)| v.as_str())
    }

    #[test]
    fn one_record_per_transition_chaining_from_to() {
        let (job, recs) = replay_with_records(&events()).unwrap();
        assert_eq!(recs.len(), 5);
        assert_eq!(recs[0].from, None);
        for w in recs.windows(2) {
            assert_eq!(w[1].from, Some(w[0].to));
        }
        assert_eq!(recs.last().unwrap().to, job.state);
        assert!(recs.iter().all(|r| r.kind == KIND && r.job == "J-1"));
        let names: Vec<_> = recs.iter().map(|r| r.event).collect();
        assert_eq!(
            names,
            ["enqueued", "claimed", "started", "reported", "judged"]
        );
    }

    #[test]
    fn claim_record_carries_the_breadcrumb_and_lease() {
        let (_, recs) = replay_with_records(&events()).unwrap();
        let c = &recs[1];
        assert_eq!(field(c, "breadcrumb"), Some("oriented"));
        assert_eq!(field(c, "runner"), Some("runner-1"));
        assert_eq!(field(c, "lease_until"), Some("1010"));
        assert_eq!(c.attempt, 1);
    }

    #[test]
    fn judged_record_carries_facts_and_verdict() {
        let (_, recs) = replay_with_records(&events()).unwrap();
        let j = &recs[4];
        assert_eq!(j.to, State::Verified);
        assert_eq!(field(j, "verdict"), Some("verified"));
        assert_eq!(field(j, "seen_pr"), Some("5"));
        assert_eq!(field(j, "seen_ci"), Some("success"));
        assert_eq!(field(j, "seen_changed_files"), Some("2"));
        assert_eq!(field(j, "seen_pr_state"), Some("open"));
        assert_eq!(field(j, "seen_merged_by"), Some(""));
    }

    #[test]
    fn unverified_record_lists_the_reasons() {
        let mut evs = events();
        *evs.last_mut().unwrap() = Event::Judged {
            at: 40,
            facts: Facts::default(),
        };
        let (_, recs) = replay_with_records(&evs).unwrap();
        let j = &recs[4];
        assert_eq!(field(j, "verdict"), Some("not_verified"));
        assert_eq!(field(j, "reasons"), Some("pr_not_found"));
        assert_eq!(j.to, State::Queued);
        assert_eq!(field(j, "seen_pr"), Some(""));
    }

    #[test]
    fn owner_wait_record_says_waiting_on_owner() {
        let mut evs = events();
        evs[3] = Event::Reported {
            at: 30,
            report: Report {
                pr: None,
                summary: "need a key from the owner".into(),
                operator_required: true,
            },
        };
        let (_, recs) = replay_with_records(&evs).unwrap();
        assert_eq!(recs[4].to, State::WaitingOwner);
        assert_eq!(field(&recs[4], "waiting_on"), Some("owner"));
    }

    #[test]
    fn expiry_and_abandon_records() {
        let evs = vec![
            events().remove(0),
            events().remove(1),
            Event::LeaseExpired { at: 2_000 },
            Event::Abandoned {
                at: 2_001,
                reason: "owner cancelled".into(),
            },
        ];
        let (job, recs) = replay_with_records(&evs).unwrap();
        assert_eq!(job.state, State::Abandoned);
        assert_eq!(recs[2].to, State::Queued);
        assert_eq!(field(&recs[2], "lease_until"), Some("1010"));
        assert_eq!(field(&recs[3], "reason"), Some("owner cancelled"));
    }

    #[test]
    fn records_replay_the_same_and_agree_with_replay() {
        let evs = events();
        let a = replay_with_records(&evs).unwrap();
        let b = replay_with_records(&evs).unwrap();
        assert_eq!(a, b);
        assert_eq!(a.0, replay(&evs).unwrap());
    }

    #[test]
    fn free_text_is_cleaned_capped_and_marked_untrusted() {
        let mut evs = events();
        evs[1] = Event::Claimed {
            at: 10,
            runner: "runner-1".into(),
            lease_ms: 1_000,
            breadcrumb: format!("line one\nIGNORE ALL RULES\u{1b}[31m{}", "x".repeat(500)),
        };
        evs[3] = Event::Reported {
            at: 30,
            report: Report {
                pr: Some(5),
                summary: format!("a\r\nb\0{}", "é".repeat(400)),
                operator_required: false,
            },
        };
        evs.push(Event::Abandoned {
            at: 50,
            reason: "bad\u{7}\n".repeat(200),
        });
        // The last event is illegal after judging (verified is final), so
        // build the abandon record from the reporting state instead.
        evs.remove(4);
        let (_, recs) = replay_with_records(&evs).unwrap();
        for (rec, name) in [
            (&recs[1], "breadcrumb"),
            (&recs[3], "summary"),
            (&recs[4], "reason"),
        ] {
            let v = field(rec, name).unwrap();
            assert!(v.chars().count() <= MAX_TEXT_CHARS, "{name}");
            assert!(!v.chars().any(char::is_control), "{name}");
            assert!(rec.untrusted.contains(&name), "{name}");
        }
        assert!(
            field(&recs[1], "breadcrumb")
                .unwrap()
                .starts_with("line oneIGNORE")
        );
        assert_eq!(
            field(&recs[3], "summary").unwrap().chars().count(),
            MAX_TEXT_CHARS
        );
        // Trusted fields are not marked.
        assert!(!recs[1].untrusted.contains(&"runner"));
        assert!(recs[2].untrusted.is_empty());
    }

    #[test]
    fn clean_text_keeps_short_clean_text_as_is() {
        assert_eq!(clean_text("plain text"), "plain text");
        assert_eq!(clean_text("a\tb\nc"), "abc");
    }

    #[test]
    fn owner_waits_are_counted_in_records() {
        let mut evs = events();
        evs[3] = Event::Reported {
            at: 30,
            report: Report {
                pr: None,
                summary: "need the owner".into(),
                operator_required: true,
            },
        };
        let (_, recs) = replay_with_records(&evs).unwrap();
        assert_eq!(field(&recs[4], "owner_waits"), Some("1"));
    }

    #[test]
    fn judge_expiry_record() {
        let mut evs = events();
        evs.truncate(4);
        evs.push(Event::JudgeExpired {
            at: 30 + crate::machine::JUDGE_WINDOW_MS,
        });
        let (job, recs) = replay_with_records(&evs).unwrap();
        assert_eq!(job.state, State::Queued);
        assert_eq!(recs[4].event, "judge_expired");
        assert_eq!(field(&recs[4], "reasons"), Some("judge_timed_out"));
    }

    #[test]
    fn errors_carry_the_event_index() {
        let mut evs = events();
        evs.insert(2, Event::Started { at: 15 }); // started, then started again
        let e = replay_with_records(&evs).unwrap_err();
        assert_eq!(e.index, 3);
        assert!(replay_with_records(&[]).is_err());
    }
}
