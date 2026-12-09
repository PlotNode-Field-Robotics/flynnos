//! FlynnOS sextant, Stage 2 (spec: `sextant-stage2.md` section 1, 5, 6).
//!
//! This crate is pure logic: no MCP, no async, no I/O except the small
//! append-only day-file store ([`store::FileStore`]). Time and randomness are
//! injected ([`flynnos_items::store::Clock`], [`flynnos_items::store::Rng`]) so
//! every rule is unit-testable with exact fixtures.
//!
//! - [`model`]: the persisted and in-memory types (section 1);
//! - [`store`]: [`store::OpStore`], the JSON-lines day files, line encode and
//!   decode, retention (section 1.1);
//! - [`state`]: [`state::Sextant`], the session, read-log and retraction-state
//!   holder, rebuilt by replaying the store (sections 5 and 6);
//! - [`retract`], [`gate`], [`footer`]: retractions, the freshness gate
//!   decision and the drift footer (sections 4, 8 and 9), pure functions;
//! - [`orient`]: the orientation event log behind `get @orientation` (FT-193);
//! - [`ojson`]: the ordered JSON writer for the brief text mirror (section 3.2).
#![forbid(unsafe_code)]

pub mod b64;
pub mod card;
pub mod footer;
pub mod gate;
pub mod model;
pub mod ojson;
pub mod orient;
pub mod retract;
pub mod rules;
pub mod state;
pub mod store;

#[cfg(test)]
mod tests;

pub use model::{
    Cause, Counters, Door, FailWhy, GateVerdict, Principal, RClass, RState, Resolved, Retraction,
    Seq, Session, SessionStatus, Shown,
};
pub use ojson::Ordered;
pub use state::{AckResult, Coverage, ReplayStats, Sextant, SextantConfig, Snapshot, Unacked};
pub use store::{FileStore, Line, MemOpStore, OpStore, SnapRec};
