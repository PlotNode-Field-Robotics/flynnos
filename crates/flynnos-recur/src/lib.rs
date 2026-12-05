//! FlynnOS recurrence engine.
//!
//! Pure logic for recurring tickets: a [`Series`] has one or more triggers (a
//! calendar rule, a time since the last completion, a meter) and is due when
//! the first one fires. Only one instance is open at a time; when it closes,
//! [`plan_next`] computes the next one from the completion or from the
//! scheduled date.
//!
//! No I/O and no clock: every function takes `now` as an argument. Time zones
//! use `jiff` with its bundled database, so nothing is read from disk. Plain
//! structs; the `serde` feature derives (de)serialization.
//!
//! Limits, documented rather than hidden:
//! * Meter dates are projections from the rate between readings and are marked
//!   `estimated`; only calendar, since-done and already-reached meter dates are
//!   hard.
//! * A local time skipped by a DST jump moves forward; a repeated one uses the
//!   first. A day past month end clamps to the last day (Feb 29 yearly becomes
//!   Feb 28 in common years).
//! * Time zone rules come from the bundled database; a future rule change needs
//!   a dependency update.
#![forbid(unsafe_code)]

mod calendar;
mod edit;
mod engine;
mod meter;
mod types;

pub use edit::{Edit, Edited, OpenInstance, Scope, apply_edit, close};
pub use engine::{plan_next, refresh, validate};
pub use types::*;
