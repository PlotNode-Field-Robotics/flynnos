//! The job state machine: pure functions over an event list.
//!
//! ```text
//! queued -> claimed -> running -> reporting -> verified
//!    ^         |           |          |-> failed          (attempts used up)
//!    |         |           |          |-> waiting_owner   (the worker needs Flynn)
//!    |         v           v          '-> queued          (not verified, attempts left)
//!    '---- lease expired (attempts left) / abandoned (none left)
//! ```
//!
//! Every transition is an [`Event`] with a timestamp supplied by the caller.
//! [`apply`] is the only way a state changes; [`replay`] folds a list of events
//! into a [`Job`], so the same list always gives the same job. Illegal events
//! are refused with a [`TransitionError`], never ignored.
//!
//! Rules:
//! * Claiming spends one attempt and records the breadcrumb (what the
//!   supervisor oriented on) before the model starts; no breadcrumb, no claim.
//! * A claimed or running job holds a lease. A heartbeat renews it. An event
//!   from the runner at or after the lease deadline is refused: only
//!   [`Event::LeaseExpired`] (made by [`tick`]) moves the job on.
//! * Lease expiry and an unverified report both return the job to `queued`
//!   while attempts remain. With none left they end in `abandoned` and
//!   `failed`.
//! * A report that asks for the owner goes to `waiting_owner` whatever the
//!   evidence says, and does not spend an attempt. That refund is capped: after
//!   [`MAX_OWNER_WAITS`] owner waits the next one fails the job, so a worker
//!   cannot ask for the owner forever to get free retries.
//! * A reported job must be judged within [`JUDGE_WINDOW_MS`]. [`tick`] makes
//!   [`Event::JudgeExpired`] after that, which requeues (attempts left) or
//!   fails the job. A judgement at or after the deadline is refused.
//! * Judging runs the evidence checker itself on the facts in the event, so a
//!   record cannot say `verified` without evidence.
//! * `verified`, `failed` and `abandoned` are final.

use crate::evidence::{Facts, Reason, Verdict, check};
use std::fmt;

/// Milliseconds on the caller's clock.
pub type Millis = u64;

/// How many times a job may go to `waiting_owner` (each wait refunds its
/// attempt). The wait after this many fails the job.
pub const MAX_OWNER_WAITS: u32 = 2;

/// How long after a report the supervisor has to judge it.
pub const JUDGE_WINDOW_MS: Millis = 10 * 60 * 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum State {
    Queued,
    Claimed,
    Running,
    Reporting,
    Verified,
    Failed,
    WaitingOwner,
    Abandoned,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Queued => "queued",
            State::Claimed => "claimed",
            State::Running => "running",
            State::Reporting => "reporting",
            State::Verified => "verified",
            State::Failed => "failed",
            State::WaitingOwner => "waiting_owner",
            State::Abandoned => "abandoned",
        }
    }

    pub fn is_terminal(self) -> bool {
        matches!(self, State::Verified | State::Failed | State::Abandoned)
    }

    /// States in which the runner holds a lease.
    pub fn holds_lease(self) -> bool {
        matches!(self, State::Claimed | State::Running)
    }
}

/// What the worker says it did. A claim, not a fact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    /// The PR number the worker claims to have opened.
    pub pr: Option<u64>,
    pub summary: String,
    /// The job cannot go on without Flynn.
    pub operator_required: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// A job is put on the queue. Always the first event.
    Enqueued {
        at: Millis,
        job: String,
        ticket: String,
        max_attempts: u32,
    },
    /// A runner takes the job. `breadcrumb` says what the supervisor oriented
    /// on; it is written before the model starts.
    Claimed {
        at: Millis,
        runner: String,
        lease_ms: Millis,
        breadcrumb: String,
    },
    /// The model process has started.
    Started { at: Millis },
    /// The runner is alive; renews the lease.
    Heartbeat { at: Millis, lease_ms: Millis },
    /// The model finished and the worker reported.
    Reported { at: Millis, report: Report },
    /// The supervisor observed the facts and judges the report.
    Judged { at: Millis, facts: Facts },
    /// The lease ran out (made by [`tick`]).
    LeaseExpired { at: Millis },
    /// A report was not judged in time (made by [`tick`]).
    JudgeExpired { at: Millis },
    /// Flynn dealt with what the worker needed.
    OwnerResolved { at: Millis },
    /// Given up on from outside (Flynn or the supervisor).
    Abandoned { at: Millis, reason: String },
}

impl Event {
    pub fn at(&self) -> Millis {
        match self {
            Event::Enqueued { at, .. }
            | Event::Claimed { at, .. }
            | Event::Started { at }
            | Event::Heartbeat { at, .. }
            | Event::Reported { at, .. }
            | Event::Judged { at, .. }
            | Event::LeaseExpired { at }
            | Event::JudgeExpired { at }
            | Event::OwnerResolved { at }
            | Event::Abandoned { at, .. } => *at,
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Event::Enqueued { .. } => "enqueued",
            Event::Claimed { .. } => "claimed",
            Event::Started { .. } => "started",
            Event::Heartbeat { .. } => "heartbeat",
            Event::Reported { .. } => "reported",
            Event::Judged { .. } => "judged",
            Event::LeaseExpired { .. } => "lease_expired",
            Event::JudgeExpired { .. } => "judge_expired",
            Event::OwnerResolved { .. } => "owner_resolved",
            Event::Abandoned { .. } => "abandoned",
        }
    }
}

/// The state of one job: a pure function of its events.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    pub id: String,
    pub ticket: String,
    pub max_attempts: u32,
    pub state: State,
    /// Attempts spent so far (a claim spends one).
    pub attempts: u32,
    pub runner: Option<String>,
    pub breadcrumb: Option<String>,
    /// Set while a lease is held.
    pub lease_until: Option<Millis>,
    /// Set while a report waits to be judged.
    pub judge_until: Option<Millis>,
    /// Times the job has gone to `waiting_owner` (capped by [`MAX_OWNER_WAITS`]).
    pub owner_waits: u32,
    /// The worker's latest report (a claim, until judged).
    pub report: Option<Report>,
    /// The latest judgement.
    pub verdict: Option<Verdict>,
    /// Why the job was abandoned, if it was.
    pub abandon_reason: Option<String>,
    /// Time of the last applied event.
    pub last_at: Millis,
    pub events_applied: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransitionError {
    /// The first event was not `Enqueued`.
    NotEnqueued,
    /// `Enqueued` after the first event.
    AlreadyEnqueued,
    /// The event does not fit the current state.
    Illegal {
        state: State,
        event: &'static str,
    },
    TimeWentBackwards {
        last: Millis,
        at: Millis,
    },
    /// A runner event arrived at or after the lease deadline.
    LeaseAlreadyExpired {
        until: Millis,
        at: Millis,
    },
    /// `LeaseExpired` before the deadline.
    LeaseNotExpired {
        until: Millis,
        at: Millis,
    },
    /// `Judged` at or after the judge deadline.
    JudgeDeadlinePassed {
        until: Millis,
        at: Millis,
    },
    /// `JudgeExpired` before the deadline.
    JudgeNotExpired {
        until: Millis,
        at: Millis,
    },
    MissingBreadcrumb,
    EmptyRunner,
    ZeroLease,
    ZeroAttempts,
    EmptyId,
    AttemptsExhausted,
}

impl fmt::Display for TransitionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TransitionError::NotEnqueued => write!(f, "the first event must be enqueued"),
            TransitionError::AlreadyEnqueued => write!(f, "the job is already enqueued"),
            TransitionError::Illegal { state, event } => {
                write!(f, "{event} is not allowed in state {}", state.as_str())
            }
            TransitionError::TimeWentBackwards { last, at } => {
                write!(f, "time went backwards ({at} before {last})")
            }
            TransitionError::LeaseAlreadyExpired { until, at } => {
                write!(f, "the lease ended at {until}; event at {at} is too late")
            }
            TransitionError::LeaseNotExpired { until, at } => {
                write!(f, "the lease runs until {until}; {at} is too early")
            }
            TransitionError::JudgeDeadlinePassed { until, at } => {
                write!(f, "the judge deadline was {until}; {at} is too late")
            }
            TransitionError::JudgeNotExpired { until, at } => {
                write!(f, "the judge deadline is {until}; {at} is too early")
            }
            TransitionError::MissingBreadcrumb => write!(f, "a claim needs a breadcrumb"),
            TransitionError::EmptyRunner => write!(f, "a claim needs a runner id"),
            TransitionError::ZeroLease => write!(f, "a lease must be longer than zero"),
            TransitionError::ZeroAttempts => write!(f, "max attempts must be at least one"),
            TransitionError::EmptyId => write!(f, "job and ticket ids must not be empty"),
            TransitionError::AttemptsExhausted => write!(f, "no attempts left"),
        }
    }
}

impl std::error::Error for TransitionError {}

impl Job {
    fn from_enqueued(ev: &Event) -> Result<Job, TransitionError> {
        let Event::Enqueued {
            at,
            job,
            ticket,
            max_attempts,
        } = ev
        else {
            return Err(TransitionError::NotEnqueued);
        };
        if job.trim().is_empty() || ticket.trim().is_empty() {
            return Err(TransitionError::EmptyId);
        }
        if *max_attempts == 0 {
            return Err(TransitionError::ZeroAttempts);
        }
        Ok(Job {
            id: job.clone(),
            ticket: ticket.clone(),
            max_attempts: *max_attempts,
            state: State::Queued,
            attempts: 0,
            runner: None,
            breadcrumb: None,
            lease_until: None,
            judge_until: None,
            owner_waits: 0,
            report: None,
            verdict: None,
            abandon_reason: None,
            last_at: *at,
            events_applied: 1,
        })
    }

    fn attempts_left(&self) -> bool {
        self.attempts < self.max_attempts
    }

    fn check_lease(&self, at: Millis) -> Result<(), TransitionError> {
        match self.lease_until {
            Some(until) if at >= until => Err(TransitionError::LeaseAlreadyExpired { until, at }),
            _ => Ok(()),
        }
    }
}

/// Apply one event to a job, returning the new job. The old one is untouched.
pub fn apply(job: &Job, ev: &Event) -> Result<Job, TransitionError> {
    if matches!(ev, Event::Enqueued { .. }) {
        return Err(TransitionError::AlreadyEnqueued);
    }
    let at = ev.at();
    if at < job.last_at {
        return Err(TransitionError::TimeWentBackwards {
            last: job.last_at,
            at,
        });
    }
    let illegal = || TransitionError::Illegal {
        state: job.state,
        event: ev.name(),
    };
    if job.state.is_terminal() {
        return Err(illegal());
    }
    let mut j = job.clone();
    match (job.state, ev) {
        (
            State::Queued,
            Event::Claimed {
                runner,
                lease_ms,
                breadcrumb,
                ..
            },
        ) => {
            if runner.trim().is_empty() {
                return Err(TransitionError::EmptyRunner);
            }
            if breadcrumb.trim().is_empty() {
                return Err(TransitionError::MissingBreadcrumb);
            }
            if *lease_ms == 0 {
                return Err(TransitionError::ZeroLease);
            }
            if !job.attempts_left() {
                return Err(TransitionError::AttemptsExhausted);
            }
            j.attempts += 1;
            j.runner = Some(runner.clone());
            j.breadcrumb = Some(breadcrumb.clone());
            j.lease_until = Some(at.saturating_add(*lease_ms));
            j.report = None;
            j.verdict = None;
            j.state = State::Claimed;
        }
        (State::Claimed, Event::Started { .. }) => {
            job.check_lease(at)?;
            j.state = State::Running;
        }
        (State::Claimed | State::Running, Event::Heartbeat { lease_ms, .. }) => {
            job.check_lease(at)?;
            if *lease_ms == 0 {
                return Err(TransitionError::ZeroLease);
            }
            // A heartbeat can extend the lease, never shorten it.
            let renewed = at.saturating_add(*lease_ms);
            j.lease_until = Some(job.lease_until.map_or(renewed, |old| old.max(renewed)));
        }
        (State::Running, Event::Reported { report, .. }) => {
            job.check_lease(at)?;
            j.report = Some(report.clone());
            j.lease_until = None;
            j.judge_until = Some(at.saturating_add(JUDGE_WINDOW_MS));
            j.state = State::Reporting;
        }
        (State::Reporting, Event::Judged { facts, .. }) => {
            if let Some(until) = job.judge_until
                && at >= until
            {
                return Err(TransitionError::JudgeDeadlinePassed { until, at });
            }
            let report = job.report.as_ref().ok_or_else(illegal)?;
            let mut verdict = check(report, facts);
            j.judge_until = None;
            if report.operator_required {
                if job.owner_waits >= MAX_OWNER_WAITS {
                    // Asked for the owner too many times: not a free retry.
                    verdict = Verdict::NotVerified(vec![Reason::OwnerWaitsExhausted]);
                    j.state = State::Failed;
                } else {
                    // Needs Flynn: not the worker's failure, so no attempt is lost.
                    j.owner_waits += 1;
                    j.attempts = j.attempts.saturating_sub(1);
                    j.state = State::WaitingOwner;
                }
            } else if verdict.is_verified() {
                j.state = State::Verified;
            } else if job.attempts_left() {
                j.state = State::Queued;
            } else {
                j.state = State::Failed;
            }
            j.verdict = Some(verdict);
        }
        (State::Reporting, Event::JudgeExpired { .. }) => {
            if let Some(until) = job.judge_until
                && at < until
            {
                return Err(TransitionError::JudgeNotExpired { until, at });
            }
            j.judge_until = None;
            j.verdict = Some(Verdict::NotVerified(vec![Reason::JudgeTimedOut]));
            j.state = if job.attempts_left() {
                State::Queued
            } else {
                State::Failed
            };
        }
        (State::Claimed | State::Running, Event::LeaseExpired { .. }) => {
            if let Some(until) = job.lease_until
                && at < until
            {
                return Err(TransitionError::LeaseNotExpired { until, at });
            }
            j.lease_until = None;
            j.state = if job.attempts_left() {
                State::Queued
            } else {
                State::Abandoned
            };
            if j.state == State::Abandoned {
                j.abandon_reason = Some("lease expired and no attempts left".to_string());
            }
        }
        (State::WaitingOwner, Event::OwnerResolved { .. }) => {
            j.state = State::Queued;
        }
        (_, Event::Abandoned { reason, .. }) => {
            j.lease_until = None;
            j.abandon_reason = Some(reason.clone());
            j.state = State::Abandoned;
        }
        _ => return Err(illegal()),
    }
    j.last_at = at;
    j.events_applied += 1;
    Ok(j)
}

/// What the supervisor should record at `now`, if anything: a lease expiry
/// (claimed or running) or a judge expiry (reporting). Pure; the caller
/// supplies the time.
pub fn tick(job: &Job, now: Millis) -> Option<Event> {
    if now < job.last_at {
        return None;
    }
    if job.state.holds_lease()
        && let Some(until) = job.lease_until
        && now >= until
    {
        return Some(Event::LeaseExpired { at: now });
    }
    if job.state == State::Reporting
        && let Some(until) = job.judge_until
        && now >= until
    {
        return Some(Event::JudgeExpired { at: now });
    }
    None
}

/// A replay stopped at `index` (counted from zero) because of `error`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplayError {
    pub index: usize,
    pub error: TransitionError,
}

impl fmt::Display for ReplayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "event {}: {}", self.index, self.error)
    }
}

impl std::error::Error for ReplayError {}

/// Fold an event list into a job. The first event must be `Enqueued`. An empty
/// list is an error (there is no job).
pub fn replay(events: &[Event]) -> Result<Job, ReplayError> {
    let Some(first) = events.first() else {
        return Err(ReplayError {
            index: 0,
            error: TransitionError::NotEnqueued,
        });
    };
    let mut job = Job::from_enqueued(first).map_err(|error| ReplayError { index: 0, error })?;
    for (i, ev) in events.iter().enumerate().skip(1) {
        job = apply(&job, ev).map_err(|error| ReplayError { index: i, error })?;
    }
    Ok(job)
}

/// Build the first job from an `Enqueued` event (used by `record::step`).
pub(crate) fn first_job(ev: &Event) -> Result<Job, TransitionError> {
    Job::from_enqueued(ev)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::evidence::{Ci, PrFact, PrState, Reason, TicketFact, TicketState};

    fn enq() -> Event {
        Event::Enqueued {
            at: 0,
            job: "J-1".into(),
            ticket: "FT-900".into(),
            max_attempts: 2,
        }
    }

    fn claim(at: Millis) -> Event {
        Event::Claimed {
            at,
            runner: "runner-1".into(),
            lease_ms: 1_000,
            breadcrumb: "oriented on brief m:1".into(),
        }
    }

    fn report(pr: Option<u64>, owner: bool) -> Report {
        Report {
            pr,
            summary: "done".into(),
            operator_required: owner,
        }
    }

    fn good_facts(pr: u64) -> Facts {
        Facts {
            pr: Some(PrFact {
                number: pr,
                state: PrState::Open,
                author: "bot-author".into(),
                merged_by: None,
            }),
            ci: Some(Ci::Success),
            changed_files: Some(2),
            ticket: Some(TicketFact {
                state: TicketState::Doing,
                linked_pr: Some(pr),
            }),
            worker_logins: Vec::new(),
        }
    }

    /// enqueue, claim, start, report: a job sitting in `reporting`.
    fn up_to_reporting(pr: Option<u64>, owner: bool) -> Vec<Event> {
        vec![
            enq(),
            claim(10),
            Event::Started { at: 20 },
            Event::Reported {
                at: 30,
                report: report(pr, owner),
            },
        ]
    }

    fn with(mut v: Vec<Event>, e: Event) -> Vec<Event> {
        v.push(e);
        v
    }

    #[test]
    fn happy_path_reaches_verified() {
        let evs = with(
            up_to_reporting(Some(5), false),
            Event::Judged {
                at: 40,
                facts: good_facts(5),
            },
        );
        let job = replay(&evs).unwrap();
        assert_eq!(job.state, State::Verified);
        assert_eq!(job.attempts, 1);
        assert_eq!(job.events_applied, 5);
        assert_eq!(job.verdict, Some(Verdict::Verified));
        assert!(job.state.is_terminal());
    }

    #[test]
    fn each_step_lands_in_the_expected_state() {
        let evs = up_to_reporting(Some(5), false);
        let states: Vec<_> = (1..=evs.len())
            .map(|n| replay(&evs[..n]).unwrap().state)
            .collect();
        assert_eq!(
            states,
            [
                State::Queued,
                State::Claimed,
                State::Running,
                State::Reporting
            ]
        );
    }

    #[test]
    fn replay_is_deterministic() {
        let evs = with(
            up_to_reporting(Some(5), false),
            Event::Judged {
                at: 40,
                facts: good_facts(5),
            },
        );
        let a = replay(&evs).unwrap();
        let b = replay(&evs).unwrap();
        assert_eq!(a, b);
        // And folding step by step equals replaying the whole list.
        let mut job = replay(&evs[..1]).unwrap();
        for e in &evs[1..] {
            job = apply(&job, e).unwrap();
        }
        assert_eq!(job, a);
    }

    #[test]
    fn apply_does_not_change_the_input_job() {
        let j0 = replay(&[enq()]).unwrap();
        let j1 = apply(&j0, &claim(5)).unwrap();
        assert_eq!(j0.state, State::Queued);
        assert_eq!(j1.state, State::Claimed);
    }

    #[test]
    fn replay_needs_enqueued_first() {
        assert_eq!(replay(&[]).unwrap_err().error, TransitionError::NotEnqueued);
        let e = replay(&[claim(1)]).unwrap_err();
        assert_eq!(e.index, 0);
        assert_eq!(e.error, TransitionError::NotEnqueued);
        let e = replay(&[enq(), enq()]).unwrap_err();
        assert_eq!(e.index, 1);
        assert_eq!(e.error, TransitionError::AlreadyEnqueued);
    }

    #[test]
    fn enqueue_validation() {
        let bad = Event::Enqueued {
            at: 0,
            job: "J".into(),
            ticket: "FT-1".into(),
            max_attempts: 0,
        };
        assert_eq!(
            replay(&[bad]).unwrap_err().error,
            TransitionError::ZeroAttempts
        );
        let bad = Event::Enqueued {
            at: 0,
            job: " ".into(),
            ticket: "FT-1".into(),
            max_attempts: 1,
        };
        assert_eq!(replay(&[bad]).unwrap_err().error, TransitionError::EmptyId);
    }

    #[test]
    fn claim_needs_a_breadcrumb_a_runner_and_a_lease() {
        let j = replay(&[enq()]).unwrap();
        let no_crumb = Event::Claimed {
            at: 1,
            runner: "r".into(),
            lease_ms: 10,
            breadcrumb: "  ".into(),
        };
        assert_eq!(
            apply(&j, &no_crumb).unwrap_err(),
            TransitionError::MissingBreadcrumb
        );
        let no_runner = Event::Claimed {
            at: 1,
            runner: "".into(),
            lease_ms: 10,
            breadcrumb: "b".into(),
        };
        assert_eq!(
            apply(&j, &no_runner).unwrap_err(),
            TransitionError::EmptyRunner
        );
        let no_lease = Event::Claimed {
            at: 1,
            runner: "r".into(),
            lease_ms: 0,
            breadcrumb: "b".into(),
        };
        assert_eq!(
            apply(&j, &no_lease).unwrap_err(),
            TransitionError::ZeroLease
        );
    }

    #[test]
    fn illegal_events_are_refused() {
        let j = replay(&[enq()]).unwrap();
        for ev in [
            Event::Started { at: 1 },
            Event::Heartbeat { at: 1, lease_ms: 5 },
            Event::Reported {
                at: 1,
                report: report(None, false),
            },
            Event::Judged {
                at: 1,
                facts: Facts::default(),
            },
            Event::LeaseExpired { at: 1 },
            Event::OwnerResolved { at: 1 },
        ] {
            let name = ev.name();
            assert_eq!(
                apply(&j, &ev).unwrap_err(),
                TransitionError::Illegal {
                    state: State::Queued,
                    event: name
                }
            );
        }
        // Reporting before starting is also refused.
        let claimed = replay(&[enq(), claim(5)]).unwrap();
        assert!(matches!(
            apply(
                &claimed,
                &Event::Reported {
                    at: 6,
                    report: report(None, false)
                }
            ),
            Err(TransitionError::Illegal { .. })
        ));
    }

    #[test]
    fn time_cannot_go_backwards() {
        let j = replay(&[enq(), claim(10)]).unwrap();
        assert_eq!(
            apply(&j, &Event::Started { at: 9 }).unwrap_err(),
            TransitionError::TimeWentBackwards { last: 10, at: 9 }
        );
    }

    #[test]
    fn heartbeat_renews_the_lease() {
        let evs = vec![
            enq(),
            claim(10), // lease until 1010
            Event::Started { at: 20 },
            Event::Heartbeat {
                at: 900,
                lease_ms: 1_000,
            }, // until 1900
        ];
        let j = replay(&evs).unwrap();
        assert_eq!(j.lease_until, Some(1_900));
        // 1500 would have been past the old lease; the heartbeat saved it.
        assert!(tick(&j, 1_500).is_none());
        assert_eq!(tick(&j, 1_900), Some(Event::LeaseExpired { at: 1_900 }));
    }

    #[test]
    fn lease_expiry_requeues_while_attempts_remain() {
        let evs = vec![enq(), claim(10), Event::Started { at: 20 }];
        let j = replay(&evs).unwrap();
        assert_eq!(j.lease_until, Some(1_010));
        assert!(tick(&j, 1_009).is_none());
        let ev = tick(&j, 1_010).expect("lease is up at the deadline");
        let j2 = apply(&j, &ev).unwrap();
        assert_eq!(j2.state, State::Queued);
        assert_eq!(j2.attempts, 1);
        assert_eq!(j2.lease_until, None);
        // A second claim is allowed (attempt 2 of 2).
        let j3 = apply(&j2, &claim(2_000)).unwrap();
        assert_eq!(j3.attempts, 2);
    }

    #[test]
    fn lease_expiry_with_no_attempts_left_abandons() {
        let mut j = replay(&[enq(), claim(10)]).unwrap();
        j = apply(&j, &tick(&j, 5_000).unwrap()).unwrap(); // attempt 1 lost
        j = apply(&j, &claim(6_000)).unwrap(); // attempt 2
        let ev = tick(&j, 9_000).unwrap();
        let j = apply(&j, &ev).unwrap();
        assert_eq!(j.state, State::Abandoned);
        assert!(j.abandon_reason.is_some());
        // Final: nothing moves it again.
        assert!(matches!(
            apply(&j, &claim(9_100)),
            Err(TransitionError::Illegal { .. })
        ));
    }

    #[test]
    fn tick_ignores_jobs_without_a_lease() {
        let queued = replay(&[enq()]).unwrap();
        assert!(tick(&queued, 1_000_000).is_none());
        // A reporting job holds no lease; only its judge deadline can expire.
        let reporting = replay(&up_to_reporting(Some(1), false)).unwrap();
        assert!(tick(&reporting, 100).is_none());
        let verified = replay(&with(
            up_to_reporting(Some(5), false),
            Event::Judged {
                at: 40,
                facts: good_facts(5),
            },
        ))
        .unwrap();
        assert!(tick(&verified, 10_000_000).is_none());
    }

    #[test]
    fn lease_expired_before_the_deadline_is_refused() {
        let j = replay(&[enq(), claim(10)]).unwrap();
        assert_eq!(
            apply(&j, &Event::LeaseExpired { at: 500 }).unwrap_err(),
            TransitionError::LeaseNotExpired {
                until: 1_010,
                at: 500
            }
        );
    }

    #[test]
    fn a_late_runner_event_is_refused_after_the_lease() {
        let j = replay(&[enq(), claim(10), Event::Started { at: 20 }]).unwrap();
        for ev in [
            Event::Heartbeat {
                at: 1_010,
                lease_ms: 1_000,
            },
            Event::Reported {
                at: 2_000,
                report: report(Some(1), false),
            },
        ] {
            assert_eq!(
                apply(&j, &ev).unwrap_err(),
                TransitionError::LeaseAlreadyExpired {
                    until: 1_010,
                    at: ev.at()
                }
            );
        }
        let claimed = replay(&[enq(), claim(10)]).unwrap();
        assert!(matches!(
            apply(&claimed, &Event::Started { at: 1_010 }),
            Err(TransitionError::LeaseAlreadyExpired { .. })
        ));
    }

    #[test]
    fn claimed_pr_that_does_not_exist_is_not_verified() {
        // The worker claims PR 99; GitHub shows nothing.
        let evs = with(
            up_to_reporting(Some(99), false),
            Event::Judged {
                at: 40,
                facts: Facts {
                    pr: None,
                    ci: Some(Ci::Success),
                    changed_files: Some(4),
                    ticket: Some(TicketFact {
                        state: TicketState::Doing,
                        linked_pr: Some(99),
                    }),
                    worker_logins: Vec::new(),
                },
            },
        );
        let job = replay(&evs).unwrap();
        assert_ne!(job.state, State::Verified);
        assert_eq!(job.state, State::Queued); // one attempt left of two
        assert_eq!(
            job.verdict.unwrap().reasons(),
            &[Reason::PrNotFound { claimed: 99 }]
        );
    }

    #[test]
    fn unverified_on_the_last_attempt_is_failed() {
        let mut evs = up_to_reporting(Some(5), false);
        evs.push(Event::Judged {
            at: 40,
            facts: Facts::default(),
        }); // back to queued, attempt 1 of 2 spent
        evs.push(claim(50));
        evs.push(Event::Started { at: 60 });
        evs.push(Event::Reported {
            at: 70,
            report: report(Some(5), false),
        });
        evs.push(Event::Judged {
            at: 80,
            facts: Facts::default(),
        });
        let job = replay(&evs).unwrap();
        assert_eq!(job.state, State::Failed);
        assert_eq!(job.attempts, 2);
        assert!(!job.verdict.unwrap().is_verified());
    }

    #[test]
    fn operator_required_goes_to_waiting_owner_and_keeps_the_attempt() {
        let evs = with(
            up_to_reporting(None, true),
            Event::Judged {
                at: 40,
                facts: Facts::default(),
            },
        );
        let job = replay(&evs).unwrap();
        assert_eq!(job.state, State::WaitingOwner);
        assert_eq!(job.attempts, 0);
        assert!(!job.state.is_terminal());
        // Flynn resolves it; the job queues again.
        let job = apply(&job, &Event::OwnerResolved { at: 100 }).unwrap();
        assert_eq!(job.state, State::Queued);
        // Nothing but the owner (or abandon) moves a waiting job.
        let waiting = replay(&evs).unwrap();
        assert!(matches!(
            apply(&waiting, &claim(50)),
            Err(TransitionError::Illegal { .. })
        ));
    }

    #[test]
    fn the_author_never_merges() {
        // The runner itself merged its own PR: not verified, so it is not
        // marked done even though CI is green and the diff is real.
        let mut facts = good_facts(5);
        let pr = facts.pr.as_mut().unwrap();
        pr.state = PrState::Merged;
        pr.merged_by = Some("runner-1".into());
        facts.worker_logins = vec!["runner-1".into()];
        facts.ticket.as_mut().unwrap().state = TicketState::Closed;
        let evs = with(
            up_to_reporting(Some(5), false),
            Event::Judged { at: 40, facts },
        );
        let job = replay(&evs).unwrap();
        assert_ne!(job.state, State::Verified);
        assert_eq!(
            job.verdict.unwrap().reasons(),
            &[Reason::MergedByAuthor {
                merger: "runner-1".into()
            }]
        );
    }

    #[test]
    fn abandon_works_from_any_live_state_and_is_final() {
        for n in 1..=4 {
            let evs = up_to_reporting(Some(5), false);
            let j = replay(&evs[..n]).unwrap();
            let j = apply(
                &j,
                &Event::Abandoned {
                    at: 1_000,
                    reason: "owner cancelled".into(),
                },
            )
            .unwrap();
            assert_eq!(j.state, State::Abandoned);
            assert_eq!(j.lease_until, None);
            assert_eq!(j.abandon_reason.as_deref(), Some("owner cancelled"));
            assert!(apply(&j, &Event::OwnerResolved { at: 1_001 }).is_err());
        }
    }

    #[test]
    fn terminal_states_refuse_everything() {
        let verified = replay(&with(
            up_to_reporting(Some(5), false),
            Event::Judged {
                at: 40,
                facts: good_facts(5),
            },
        ))
        .unwrap();
        for ev in [
            claim(50),
            Event::Started { at: 50 },
            Event::Heartbeat {
                at: 50,
                lease_ms: 5,
            },
            Event::LeaseExpired { at: 50 },
            Event::Abandoned {
                at: 50,
                reason: "x".into(),
            },
        ] {
            assert!(
                matches!(apply(&verified, &ev), Err(TransitionError::Illegal { .. })),
                "{}",
                ev.name()
            );
        }
    }

    #[test]
    fn replay_error_names_the_event_index() {
        let evs = vec![enq(), claim(10), Event::Started { at: 5 }];
        let e = replay(&evs).unwrap_err();
        assert_eq!(e.index, 2);
        assert!(e.to_string().starts_with("event 2:"));
    }

    #[test]
    fn heartbeat_never_shortens_the_lease() {
        let j = replay(&[enq(), claim(10), Event::Started { at: 20 }]).unwrap();
        assert_eq!(j.lease_until, Some(1_010));
        // 20 + 5 = 25 is earlier than 1010: the lease stays.
        let j = apply(
            &j,
            &Event::Heartbeat {
                at: 20,
                lease_ms: 5,
            },
        )
        .unwrap();
        assert_eq!(j.lease_until, Some(1_010));
        // A longer one extends it.
        let j = apply(
            &j,
            &Event::Heartbeat {
                at: 30,
                lease_ms: 5_000,
            },
        )
        .unwrap();
        assert_eq!(j.lease_until, Some(5_030));
        // And a short one afterwards still keeps the longer deadline.
        let j = apply(
            &j,
            &Event::Heartbeat {
                at: 40,
                lease_ms: 1,
            },
        )
        .unwrap();
        assert_eq!(j.lease_until, Some(5_030));
    }

    #[test]
    fn owner_waits_are_capped() {
        let mut evs = vec![enq()]; // two attempts
        for round in 1..=3u32 {
            let t = 10 + 100 * u64::from(round);
            evs.push(claim(t));
            evs.push(Event::Started { at: t + 1 });
            evs.push(Event::Reported {
                at: t + 2,
                report: report(None, true),
            });
            evs.push(Event::Judged {
                at: t + 3,
                facts: Facts::default(),
            });
            let job = replay(&evs).unwrap();
            if round <= MAX_OWNER_WAITS {
                assert_eq!(job.state, State::WaitingOwner, "round {round}");
                assert_eq!(job.owner_waits, round);
                assert_eq!(job.attempts, 0, "the attempt is refunded");
                evs.push(Event::OwnerResolved { at: t + 4 });
            } else {
                assert_eq!(job.state, State::Failed, "round {round}");
                assert_eq!(job.owner_waits, MAX_OWNER_WAITS);
                assert_eq!(
                    job.verdict.unwrap().reasons(),
                    &[Reason::OwnerWaitsExhausted]
                );
            }
        }
        assert_eq!(MAX_OWNER_WAITS, 2);
    }

    #[test]
    fn a_report_is_judged_before_its_deadline_or_not_at_all() {
        let j = replay(&up_to_reporting(Some(5), false)).unwrap();
        let deadline = 30 + JUDGE_WINDOW_MS;
        assert_eq!(j.judge_until, Some(deadline));
        assert_eq!(j.lease_until, None);
        assert!(tick(&j, deadline - 1).is_none());
        // Too early to expire.
        assert_eq!(
            apply(&j, &Event::JudgeExpired { at: deadline - 1 }).unwrap_err(),
            TransitionError::JudgeNotExpired {
                until: deadline,
                at: deadline - 1
            }
        );
        // Too late to judge.
        assert_eq!(
            apply(
                &j,
                &Event::Judged {
                    at: deadline,
                    facts: good_facts(5)
                }
            )
            .unwrap_err(),
            TransitionError::JudgeDeadlinePassed {
                until: deadline,
                at: deadline
            }
        );
        // Judging just in time works and clears the deadline.
        let ok = apply(
            &j,
            &Event::Judged {
                at: deadline - 1,
                facts: good_facts(5),
            },
        )
        .unwrap();
        assert_eq!(ok.state, State::Verified);
        assert_eq!(ok.judge_until, None);
        // Expiry requeues while attempts remain.
        let ev = tick(&j, deadline).expect("judge deadline reached");
        assert_eq!(ev, Event::JudgeExpired { at: deadline });
        let q = apply(&j, &ev).unwrap();
        assert_eq!(q.state, State::Queued);
        assert_eq!(q.judge_until, None);
        assert_eq!(
            q.verdict.as_ref().unwrap().reasons(),
            &[Reason::JudgeTimedOut]
        );
    }

    #[test]
    fn judge_expiry_on_the_last_attempt_fails_the_job() {
        let mut evs = up_to_reporting(Some(5), false);
        let first = 30 + JUDGE_WINDOW_MS;
        evs.push(Event::JudgeExpired { at: first }); // attempt 1 of 2 lost
        evs.push(claim(first + 10));
        evs.push(Event::Started { at: first + 20 });
        evs.push(Event::Reported {
            at: first + 30,
            report: report(Some(5), false),
        });
        let j = replay(&evs).unwrap();
        let ev = tick(&j, first + 30 + JUDGE_WINDOW_MS).unwrap();
        let j = apply(&j, &ev).unwrap();
        assert_eq!(j.state, State::Failed);
        assert_eq!(j.attempts, 2);
        assert!(apply(&j, &claim(first + 30 + JUDGE_WINDOW_MS + 1)).is_err());
    }

    #[test]
    fn lease_deadline_saturates() {
        let j = replay(&[enq()]).unwrap();
        let c = Event::Claimed {
            at: u64::MAX - 1,
            runner: "r".into(),
            lease_ms: u64::MAX,
            breadcrumb: "b".into(),
        };
        let j = apply(&j, &c).unwrap();
        assert_eq!(j.lease_until, Some(u64::MAX));
    }
}
