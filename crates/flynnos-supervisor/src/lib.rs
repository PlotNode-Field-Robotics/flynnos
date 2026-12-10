//! FlynnOS worker supervisor, phase 1 (FT-198; F-059.1, F-059.5, F-062.2).
//!
//! A no-AI supervisor as a state machine. Nothing here starts a process, reads
//! a clock or touches the ledger; every function is pure, so replaying the same
//! event list always gives the same state.
//!
//! * [`machine`]: the job states (`queued`, `claimed`, `running`, `reporting`,
//!   `verified`, `failed`, `waiting_owner`, `abandoned`), the [`Event`]s that
//!   move a job between them, lease expiry and the retry rules, and
//!   [`replay`].
//! * [`evidence`]: the "lie detector". [`check`] judges a worker's claim only
//!   against observed [`Facts`] (the PR exists and is open or merged, CI ran
//!   and passed, the diff is not empty, the ticket links the PR). Anything not
//!   observed counts as not verified. The author never merges its own work.
//! * [`record`]: the shape of the chain record each transition would write
//!   ([`Record`]). Phase 2 writes them; this crate only builds them.
//!
//! Deferred to later phases: the runner that starts `claude -p`, the daemon
//! wiring, the selector, the watchdog and circuit breaker, daily caps and
//! account switching.

pub mod evidence;
pub mod machine;
pub mod record;

pub use evidence::{Ci, Facts, PrFact, PrState, Reason, TicketFact, TicketState, Verdict, check};
pub use machine::{
    Event, Job, Millis, ReplayError, Report, State, TransitionError, apply, replay, tick,
};
pub use record::{Record, replay_with_records, step};
