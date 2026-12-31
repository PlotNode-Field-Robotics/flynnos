//! FlynnOS generic item store.
//!
//! Items (id, kind, fields checked by a pluggable [`schema::Schema`], links,
//! parent, version token, change history) over DISC append with a TRAIL
//! projection, in memory or in a file. Pure FlynnOS: no MCP, no plan ids, no
//! idempotency keys. The write-safety engine lives in a shared crate and plugs
//! in through [`engine`].
#![forbid(unsafe_code)]
// Failure carries the refusal as data (problems, conflicts); it is the rare path.
#![allow(clippy::result_large_err)]

pub mod blobs;
pub mod canon;
pub mod code_link;
pub mod engine;
pub mod gem;
pub mod ids;
pub mod journal_blob;
pub mod model;
pub mod plan;
pub mod query;
pub mod rec;
pub mod receipt;
pub mod registry;
pub mod schema;
pub mod size;
pub mod store;

/// The tag a Portal hand-off (Hand to Claude, the drop box) carries. Only a
/// Portal person (or the owner) may add it, and the brief's `handed` list is
/// the open ideas that hold it. The one definition: the Portal route, TRON's
/// check and the tickets brief all use this.
pub const HANDOFF_TAG: &str = "handoff";

pub use model::{Actor, View};
pub use plan::{Planned, Presented, Refused};
pub use registry::Registry;
pub use schema::{Schema, TestSchema};
pub use store::{ItemReader, ItemStore, ItemWriter, ManualClock, Stamp, SystemClock};

/// The tag that marks an item's photos and PDFs for Claude to read ("Read this
/// for me" on the Portal item page). Only a Portal person (or the owner) may
/// add it: it is Flynn's request, so an agent must not be able to plant one.
/// Agents may take it off when they are done. The one definition: the Portal
/// route, TRON's check and the GEM pages all use this name.
pub const READ_ME_TAG: &str = "read-me";

/// The kind of a mark (FT-715): Flynn's own highlight, note or favourite on a
/// GEM page. Only a Portal person (or the owner) may write one, so TRON's
/// check and the records plugin share this one name.
pub const MARK_KIND: &str = "mark";
