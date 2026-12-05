//! FlynnOS recurrence engine.
//!
//! Pure logic for recurring tickets: a [`Series`] has one or more triggers (a
//! calendar rule, a time since the last completion, a meter) and is due when
//! the first one fires. Only one instance is open at a time; when it closes,
//! [`plan_next`] computes the next one after the previous anchor date.
//!
//! No I/O and no clock: every function takes `now` as an argument. Time zones
//! use `jiff` with its bundled database, so nothing is read from disk. Plain
//! structs; the `serde` feature derives (de)serialization in the stored format
//! frozen by `docs/design/tickets-spec.md` section 7 (`"daily"`, `"P6M"`,
//! `"SA"`), with a `v` version tag, defaults for missing fields and unknown
//! fields ignored.
//!
//! One instance is open at a time: closing it yields exactly one next instance
//! (spec 7 rule 1); the missed styles only choose which date it gets.
//!
//! `End::Until` and estimates: only hard dates (calendar, since-done, a reached
//! meter) end a series. A meter estimate is a guess, so while only estimates
//! exist, or an estimate falls before the limit, the series stays open.
//!
//! Limits, documented rather than hidden:
//! * Meter dates are projections from the rate between readings and are marked
//!   `estimated`; only calendar, since-done and already-reached meter dates are
//!   hard.
//! * A local time skipped by a DST jump moves forward; a repeated one uses the
//!   first. A day taken from the start date clamps to month end (Jan 31
//!   monthly gives Feb 28; Feb 29 yearly gives Feb 28 in common years); a day
//!   typed in `by_month_day` is never clamped.
//! * The home time zone (decision F-013: America/Phoenix by default) is
//!   chosen by the caller and passed in `Series::tz`; the engine has none.
//! * Time zone rules come from the bundled database; a future rule change needs
//!   a dependency update.
#![forbid(unsafe_code)]

mod calendar;
mod edit;
mod engine;
mod meter;
mod types;

pub use edit::{
    Edit, Edited, EffectiveDue, Note, OpenInstance, Resolution, Scope, apply_edit, close,
    close_notes,
};
pub use engine::{plan_next, refresh, validate};
pub use types::*;
