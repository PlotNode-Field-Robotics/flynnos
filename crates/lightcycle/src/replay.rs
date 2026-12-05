//! Rebuilding a turn after it left the ring: a stub.
//!
//! The ring is memory only, so after a restart (or once a turn is pushed
//! out) the Flight recorder needs a record on disk. Decided: replay data
//! lives in a **separate local activity journal** (bounded, append-only,
//! shape-only events like the live ones), **not in DISC**: the ledger keeps
//! only committed batches and does not record reads, failed calls, plans
//! never applied, call timings or turn ids, and activity should not grow it.
//! The journal is not written yet, so the only implementation is
//! [`NoActivityJournal`]; the follow-up is issue #101.

use crate::event::{Event, TurnId};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplayError {
    /// There is no activity journal to rebuild from.
    Unsupported,
}

/// A source that can bring back the events of a turn (the activity journal).
pub trait Replay {
    fn replay_turn(&self, turn: TurnId) -> Result<Vec<Event>, ReplayError>;
}

/// No activity journal yet: nothing to replay.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoActivityJournal;

impl Replay for NoActivityJournal {
    fn replay_turn(&self, _turn: TurnId) -> Result<Vec<Event>, ReplayError> {
        Err(ReplayError::Unsupported)
    }
}
