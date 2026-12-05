//! Rebuilding a turn from the ledger: a stub.
//!
//! The ring is memory only, so after a restart (or once a turn is pushed
//! out) the Flight recorder needs the ledger. Today the ledger records only
//! committed batches (an apply, a claim, a comment) with their receipt and
//! principal; it does not record reads, failed calls, plans that were never
//! applied, call timings or turn ids. A replay can therefore only bring back
//! the [`crate::Kind::ApplyResult`] marks, not a turn's timeline. Until the
//! ledger (or a side journal) carries activity records, the only
//! implementation is [`NoLedgerReplay`]; the follow-up is issue #101.

use crate::event::{Event, TurnId};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplayError {
    /// The source has no activity records to rebuild from.
    Unsupported,
}

/// A source that can bring back the events of a turn.
pub trait Replay {
    fn replay_turn(&self, turn: TurnId) -> Result<Vec<Event>, ReplayError>;
}

/// The ledger today: not enough to replay a turn.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoLedgerReplay;

impl Replay for NoLedgerReplay {
    fn replay_turn(&self, _turn: TurnId) -> Result<Vec<Event>, ReplayError> {
        Err(ReplayError::Unsupported)
    }
}
