//! FlynnOS typed link graph (WP-2).
//!
//! A link is stored **once**, as its own record `LK-n`; the wording in both
//! directions comes from the link type, and the backlink side is a derived
//! index that is never written. This crate holds everything about links that
//! does not need the item store:
//!
//! - [`refs`]: what a link end is (`FT-7`, `url:`, `gh:`, `blob:`) and which
//!   namespaces are registered ([`refs::Namespaces`]);
//! - [`rules`]: the table of link types with wording, ends, cardinality and
//!   the acyclic flag ([`rules::LinkTable`]);
//! - [`index`]: the link records and the derived backlink index
//!   ([`index::LinkIndex`]), a pure fold target for a TRAIL projection;
//! - [`check`]: the checks, written as **pure functions** over a link view
//!   and a batch of effects, so the rules layer (K-2) can register them as
//!   rules without changing them. Nothing here writes.
//!
//! The store (`flynnos-items`) depends on this crate, not the other way: it
//! folds link events into a [`index::LinkIndex`] and calls the checks from
//! its planner and its commit path.
#![forbid(unsafe_code)]

pub mod check;
pub mod index;
pub mod refs;
pub mod rules;

pub use check::{Change, LinkProblem};
pub use index::{Dangling, LinkIndex, LinkRecord, Removal};
pub use refs::{Existence, Namespaces, Ref, Resolve};
pub use rules::{End, LinkRule, LinkTable, SetBy};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The id prefix of link records: `LK-n`.
pub const LINK_PREFIX: &str = "LK";

/// The body of a link event in the ledger. `from` is absent on a record
/// upcast from the old layout, where the link sat on its source item's
/// stream and the stream said where it came from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LinkBody {
    pub ty: String,
    /// canonical form of the far end (`FT-3`, `url:https://...`)
    pub to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
}

/// What a link carries beyond its ends and type (the optional parts of a
/// `link` op). `to_ext` replaces the item end when the far end is not an item.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LinkExtra {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_ext: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
}

impl LinkExtra {
    pub fn is_empty(&self) -> bool {
        *self == LinkExtra::default()
    }
}

pub const MAX_NOTE: usize = 500;
pub const MAX_FILENAME: usize = 255;
