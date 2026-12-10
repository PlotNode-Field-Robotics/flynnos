//! The evidence checker (the "lie detector"): pure functions over observed
//! facts. A worker's report is a claim; only these facts can verify it.
//!
//! Rules, in plain words:
//! * the claimed PR number must be the one observed, and it must be open or
//!   merged (closed unmerged is not work);
//! * CI must have run and concluded success;
//! * the diff must not be empty;
//! * the ticket must link the claimed PR, and must not be closed while the PR
//!   is unmerged;
//! * a merged PR must name who merged it, and it must not be the author (the
//!   PR author, or a GitHub login acting for the worker, `worker_logins`). The merge is never by the
//!   author (P4);
//! * anything not observed (`None`) is not verified.
//!
//! "Verified" for an open PR means the work is evidenced and waits for an
//! independent review; it does not mean merged.

use crate::machine::Report;
use std::fmt;

/// What GitHub says about the PR.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrState {
    Open,
    Merged,
    ClosedUnmerged,
}

/// One observed pull request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrFact {
    pub number: u64,
    pub state: PrState,
    /// Login of the PR author.
    pub author: String,
    /// Login of whoever merged it (only meaningful when merged).
    pub merged_by: Option<String>,
}

/// The CI conclusion for the PR's head commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ci {
    NotRun,
    Pending,
    Success,
    Failure,
}

/// The ticket's state as the ledger shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TicketState {
    Open,
    Doing,
    Waiting,
    Closed,
}

/// One observed ticket.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TicketFact {
    pub state: TicketState,
    /// The PR number the ticket links to, if any.
    pub linked_pr: Option<u64>,
}

/// Everything observed about one job's outcome. `None` means "could not be
/// observed", which never verifies anything.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    pub pr: Option<PrFact>,
    pub ci: Option<Ci>,
    /// Number of files changed by the PR.
    pub changed_files: Option<u32>,
    pub ticket: Option<TicketFact>,
    /// GitHub logins that act for the worker (the account its `gh` and git
    /// push as, any bot or token user it runs under). A merge by one of these,
    /// or by the PR author, counts as the author merging. Logins compare
    /// without case. The runner id is not a login and is never compared.
    pub worker_logins: Vec<String>,
}

/// Why a claim was not verified.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    /// The report names no PR (and did not ask for the owner).
    NoPrClaimed,
    /// A PR was claimed but none was observed (it does not exist, or the
    /// lookup failed).
    PrNotFound {
        claimed: u64,
    },
    /// A different PR was observed than the one claimed.
    PrMismatch {
        claimed: u64,
        observed: u64,
    },
    /// The PR was closed without merging.
    PrClosed,
    /// Merged, but GitHub did not say by whom.
    MergerUnknown,
    /// Merged by its own author (the PR author or one of `worker_logins`).
    MergedByAuthor {
        merger: String,
    },
    CiUnknown,
    CiNotRun,
    CiPending,
    CiFailed,
    DiffUnknown,
    EmptyDiff,
    TicketUnknown,
    TicketNotLinked {
        claimed: u64,
        linked: Option<u64>,
    },
    /// The ticket is closed but the PR is not merged.
    TicketClosedWithoutMerge,
    /// The worker asked for the owner more times than allowed.
    OwnerWaitsExhausted,
    /// The report was not judged before its deadline.
    JudgeTimedOut,
}

impl Reason {
    /// A short stable code, written into records.
    pub fn code(&self) -> &'static str {
        match self {
            Reason::NoPrClaimed => "no_pr_claimed",
            Reason::PrNotFound { .. } => "pr_not_found",
            Reason::PrMismatch { .. } => "pr_mismatch",
            Reason::PrClosed => "pr_closed",
            Reason::MergerUnknown => "merger_unknown",
            Reason::MergedByAuthor { .. } => "merged_by_author",
            Reason::CiUnknown => "ci_unknown",
            Reason::CiNotRun => "ci_not_run",
            Reason::CiPending => "ci_pending",
            Reason::CiFailed => "ci_failed",
            Reason::DiffUnknown => "diff_unknown",
            Reason::EmptyDiff => "empty_diff",
            Reason::TicketUnknown => "ticket_unknown",
            Reason::TicketNotLinked { .. } => "ticket_not_linked",
            Reason::TicketClosedWithoutMerge => "ticket_closed_without_merge",
            Reason::OwnerWaitsExhausted => "owner_waits_exhausted",
            Reason::JudgeTimedOut => "judge_timed_out",
        }
    }
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Reason::NoPrClaimed => write!(f, "the report names no PR"),
            Reason::PrNotFound { claimed } => write!(f, "claimed PR #{claimed} was not found"),
            Reason::PrMismatch { claimed, observed } => {
                write!(f, "claimed PR #{claimed} but observed #{observed}")
            }
            Reason::PrClosed => write!(f, "the PR was closed without merging"),
            Reason::MergerUnknown => write!(f, "the PR is merged but the merger is unknown"),
            Reason::MergedByAuthor { merger } => {
                write!(f, "the PR was merged by its author side ({merger})")
            }
            Reason::CiUnknown => write!(f, "the CI result could not be observed"),
            Reason::CiNotRun => write!(f, "CI did not run"),
            Reason::CiPending => write!(f, "CI has not finished"),
            Reason::CiFailed => write!(f, "CI failed"),
            Reason::DiffUnknown => write!(f, "the diff could not be observed"),
            Reason::EmptyDiff => write!(f, "the diff is empty"),
            Reason::TicketUnknown => write!(f, "the ticket could not be observed"),
            Reason::TicketNotLinked { claimed, linked } => match linked {
                Some(n) => write!(f, "the ticket links PR #{n}, not #{claimed}"),
                None => write!(f, "the ticket does not link PR #{claimed}"),
            },
            Reason::TicketClosedWithoutMerge => {
                write!(f, "the ticket is closed but the PR is not merged")
            }
            Reason::OwnerWaitsExhausted => write!(f, "too many requests for the owner"),
            Reason::JudgeTimedOut => write!(f, "the report was not judged in time"),
        }
    }
}

/// The outcome of the check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Verified,
    /// At least one reason, in a fixed order.
    NotVerified(Vec<Reason>),
}

impl Verdict {
    pub fn is_verified(&self) -> bool {
        matches!(self, Verdict::Verified)
    }

    /// The reasons, empty when verified.
    pub fn reasons(&self) -> &[Reason] {
        match self {
            Verdict::Verified => &[],
            Verdict::NotVerified(r) => r,
        }
    }
}

fn same_login(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// Judge a worker's `report` against observed `facts`. The merger must not be
/// the PR author or one of `facts.worker_logins`. Pure and deterministic;
/// reasons come in a fixed order.
pub fn check(report: &Report, facts: &Facts) -> Verdict {
    let Some(claimed) = report.pr else {
        return Verdict::NotVerified(vec![Reason::NoPrClaimed]);
    };
    let mut reasons = Vec::new();

    let mut merged = false;
    match &facts.pr {
        None => {
            // Nothing else about this PR can be trusted without it.
            return Verdict::NotVerified(vec![Reason::PrNotFound { claimed }]);
        }
        Some(pr) if pr.number != claimed => {
            return Verdict::NotVerified(vec![Reason::PrMismatch {
                claimed,
                observed: pr.number,
            }]);
        }
        Some(pr) => match pr.state {
            PrState::Open => {}
            PrState::ClosedUnmerged => reasons.push(Reason::PrClosed),
            PrState::Merged => {
                merged = true;
                match &pr.merged_by {
                    None => reasons.push(Reason::MergerUnknown),
                    Some(m)
                        if same_login(m, &pr.author)
                            || facts.worker_logins.iter().any(|w| same_login(m, w)) =>
                    {
                        reasons.push(Reason::MergedByAuthor { merger: m.clone() });
                    }
                    Some(_) => {}
                }
            }
        },
    }

    match facts.ci {
        None => reasons.push(Reason::CiUnknown),
        Some(Ci::NotRun) => reasons.push(Reason::CiNotRun),
        Some(Ci::Pending) => reasons.push(Reason::CiPending),
        Some(Ci::Failure) => reasons.push(Reason::CiFailed),
        Some(Ci::Success) => {}
    }

    match facts.changed_files {
        None => reasons.push(Reason::DiffUnknown),
        Some(0) => reasons.push(Reason::EmptyDiff),
        Some(_) => {}
    }

    match &facts.ticket {
        None => reasons.push(Reason::TicketUnknown),
        Some(t) => {
            if t.linked_pr != Some(claimed) {
                reasons.push(Reason::TicketNotLinked {
                    claimed,
                    linked: t.linked_pr,
                });
            }
            if t.state == TicketState::Closed && !merged {
                reasons.push(Reason::TicketClosedWithoutMerge);
            }
        }
    }

    if reasons.is_empty() {
        Verdict::Verified
    } else {
        Verdict::NotVerified(reasons)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(pr: Option<u64>) -> Report {
        Report {
            pr,
            summary: "did the thing".into(),
            operator_required: false,
        }
    }

    fn good_facts() -> Facts {
        Facts {
            pr: Some(PrFact {
                number: 7,
                state: PrState::Open,
                author: "bot-author".into(),
                merged_by: None,
            }),
            ci: Some(Ci::Success),
            changed_files: Some(3),
            ticket: Some(TicketFact {
                state: TicketState::Doing,
                linked_pr: Some(7),
            }),
            worker_logins: vec!["bot-worker".into()],
        }
    }

    #[test]
    fn open_pr_with_green_ci_and_diff_is_verified() {
        assert_eq!(check(&report(Some(7)), &good_facts()), Verdict::Verified);
    }

    #[test]
    fn claimed_pr_that_does_not_exist_is_not_verified() {
        let facts = Facts {
            pr: None,
            ..good_facts()
        };
        let v = check(&report(Some(7)), &facts);
        assert_eq!(
            v,
            Verdict::NotVerified(vec![Reason::PrNotFound { claimed: 7 }])
        );
        assert!(!v.is_verified());
    }

    #[test]
    fn nothing_observed_is_never_verified() {
        let v = check(&report(Some(7)), &Facts::default());
        assert!(!v.is_verified());
        let v = check(
            &report(Some(7)),
            &Facts {
                pr: good_facts().pr,
                ..Facts::default()
            },
        );
        assert_eq!(
            v.reasons(),
            &[
                Reason::CiUnknown,
                Reason::DiffUnknown,
                Reason::TicketUnknown
            ]
        );
    }

    #[test]
    fn no_claimed_pr_is_not_verified() {
        let v = check(&report(None), &good_facts());
        assert_eq!(v, Verdict::NotVerified(vec![Reason::NoPrClaimed]));
    }

    #[test]
    fn a_different_pr_is_a_mismatch() {
        let v = check(&report(Some(8)), &good_facts());
        assert_eq!(
            v,
            Verdict::NotVerified(vec![Reason::PrMismatch {
                claimed: 8,
                observed: 7
            }])
        );
    }

    #[test]
    fn closed_unmerged_pr_is_not_verified() {
        let mut f = good_facts();
        f.pr.as_mut().unwrap().state = PrState::ClosedUnmerged;
        let v = check(&report(Some(7)), &f);
        assert_eq!(v.reasons(), &[Reason::PrClosed]);
    }

    #[test]
    fn ci_states() {
        for (ci, reason) in [
            (Ci::NotRun, Reason::CiNotRun),
            (Ci::Pending, Reason::CiPending),
            (Ci::Failure, Reason::CiFailed),
        ] {
            let mut f = good_facts();
            f.ci = Some(ci);
            let v = check(&report(Some(7)), &f);
            assert_eq!(v.reasons(), &[reason]);
        }
    }

    #[test]
    fn empty_diff_is_not_verified() {
        let mut f = good_facts();
        f.changed_files = Some(0);
        let v = check(&report(Some(7)), &f);
        assert_eq!(v.reasons(), &[Reason::EmptyDiff]);
    }

    #[test]
    fn ticket_must_link_the_claimed_pr() {
        let mut f = good_facts();
        f.ticket.as_mut().unwrap().linked_pr = None;
        let v = check(&report(Some(7)), &f);
        assert_eq!(
            v.reasons(),
            &[Reason::TicketNotLinked {
                claimed: 7,
                linked: None
            }]
        );
        f.ticket.as_mut().unwrap().linked_pr = Some(9);
        let v = check(&report(Some(7)), &f);
        assert_eq!(
            v.reasons(),
            &[Reason::TicketNotLinked {
                claimed: 7,
                linked: Some(9)
            }]
        );
    }

    #[test]
    fn closed_ticket_with_unmerged_pr_is_flagged() {
        let mut f = good_facts();
        f.ticket.as_mut().unwrap().state = TicketState::Closed;
        let v = check(&report(Some(7)), &f);
        assert_eq!(v.reasons(), &[Reason::TicketClosedWithoutMerge]);
    }

    fn merged_facts(merger: Option<&str>) -> Facts {
        let mut f = good_facts();
        let pr = f.pr.as_mut().unwrap();
        pr.state = PrState::Merged;
        pr.merged_by = merger.map(String::from);
        f.ticket.as_mut().unwrap().state = TicketState::Closed;
        f
    }

    #[test]
    fn merged_by_someone_else_is_verified() {
        let v = check(&report(Some(7)), &merged_facts(Some("reviewer")));
        assert_eq!(v, Verdict::Verified);
    }

    #[test]
    fn the_author_never_merges() {
        // By the PR author.
        let v = check(&report(Some(7)), &merged_facts(Some("bot-author")));
        assert_eq!(
            v.reasons(),
            &[Reason::MergedByAuthor {
                merger: "bot-author".into()
            }]
        );
        // Case does not matter for logins.
        let v = check(&report(Some(7)), &merged_facts(Some("BOT-Author")));
        assert!(!v.is_verified());
    }

    #[test]
    fn a_merge_by_a_worker_login_is_never_verified() {
        // The worker's GitHub login differs from the PR author's.
        let v = check(&report(Some(7)), &merged_facts(Some("bot-worker")));
        assert_eq!(
            v.reasons(),
            &[Reason::MergedByAuthor {
                merger: "bot-worker".into()
            }]
        );
        // Logins compare without case.
        let v = check(&report(Some(7)), &merged_facts(Some("Bot-Worker")));
        assert!(!v.is_verified());
        // Any listed login counts.
        let mut f = merged_facts(Some("second-login"));
        f.worker_logins.push("second-login".into());
        assert!(!check(&report(Some(7)), &f).is_verified());
        // A runner id that is not a listed login is not compared: the merger
        // is someone else, so this verifies.
        let f = merged_facts(Some("runner-1"));
        assert_eq!(check(&report(Some(7)), &f), Verdict::Verified);
    }

    #[test]
    fn merged_with_unknown_merger_is_not_verified() {
        let v = check(&report(Some(7)), &merged_facts(None));
        assert_eq!(v.reasons(), &[Reason::MergerUnknown]);
    }

    #[test]
    fn reasons_come_in_a_fixed_order_and_all_are_listed() {
        let facts = Facts {
            pr: good_facts().pr,
            ci: Some(Ci::Failure),
            changed_files: Some(0),
            ticket: Some(TicketFact {
                state: TicketState::Open,
                linked_pr: None,
            }),
            worker_logins: Vec::new(),
        };
        let v = check(&report(Some(7)), &facts);
        let codes: Vec<_> = v.reasons().iter().map(Reason::code).collect();
        assert_eq!(codes, ["ci_failed", "empty_diff", "ticket_not_linked"]);
        // Same input, same output.
        assert_eq!(v, check(&report(Some(7)), &facts));
    }

    #[test]
    fn reasons_display_something() {
        assert_eq!(Reason::EmptyDiff.to_string(), "the diff is empty");
        assert!(Reason::PrNotFound { claimed: 3 }.to_string().contains("#3"));
    }
}
