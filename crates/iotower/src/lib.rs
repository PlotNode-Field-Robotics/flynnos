//! I/O TOWER: the unified log feed (M-2, F-018 item 5). One in-process bus that every
//! source writes to and that the Logs lens and MCP (`logs.tail`,
//! `logs.summary`) read from.
//!
//! - [`Record`]: what a source sends (time, hierarchical [`Source`] like
//!   `arcade.power` or `plugin.<id>`, [`Level`], message, fields).
//! - [`Feed`]: the pure core. Every call takes `now`, so it is deterministic
//!   and fully unit-tested. It applies, in order: redaction, size bounds, the
//!   level floor (default info), dedupe of identical repeats into one entry
//!   shown as xN within a window, and a per-source token bucket whose drops
//!   show as one visible "N lines dropped" entry. Errors are pinned until
//!   acked. Retention is a bounded ring; unacked pinned errors outlive the
//!   ring in a second bounded list.
//! - [`LogBus`]: the thread-safe wrapper with an injected [`Clock`] and an
//!   optional [`Persist`] hook for warn and above. This crate never writes a
//!   store itself.
//! - Adapters behind features: `journald` (journalctl JSON through an
//!   injectable runner) and `usb` (a diff of `/sys/bus/usb/devices`).
//!
//! It runs inside GRID (gridd, currently flynnosd) as one shared bus. Like
//! `disc` and `trail`, it is a named system part, so the crate has no
//! `flynnos-` prefix; its display name is in [`NAME`].

#![forbid(unsafe_code)]

mod bus;
mod entry;
mod feed;
pub mod redact;

#[cfg(feature = "journald")]
pub mod journald;
#[cfg(feature = "usb")]
pub mod usb;

pub use bus::{Clock, LogBus, ManualClock, Persist, SystemClock};
pub use entry::{Entry, Kind, Level, Record, Source, SourceError};
pub use feed::{AckOutcome, Config, Feed, Filter, Outcome, SourceSummary, Summary, Tail};
pub use redact::{MASK, Redactor, redact_message};

/// The display name of the feed, in one place.
pub const NAME: &str = "I/O TOWER";
