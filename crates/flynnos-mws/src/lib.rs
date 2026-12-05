//! FlynnOS side of the shared MCP write-safety engine (`mws-engine`, S.A.W.
//! PR #545), over the DISC item store.
//!
//! This crate implements the engine's four plug-in traits for items:
//!
//! - [`ItemsMws`] is the [`mws_engine::domain::Domain`]: per-step validation
//!   against the engine's staged view, whole-list validation (cycles), item
//!   versions from the ledger's per-item counters, effects as serializable
//!   records ([`flynnos_items::rec::WriteRec`]), warnings and inverses.
//! - [`DiscJournal`] is the [`mws_engine::journal::Journal`] in `Atomic` mode:
//!   intent, effects and receipt land as one DISC batch, with the version and
//!   fence compare done inside the store lock.
//! - [`DiscHolds`] is the [`mws_engine::hold::HoldStore`]: holds are claims in
//!   the ledger and the fence is the item's claim generation.
//! - [`ConfigPrincipals`] is the [`mws_mcp::PrincipalSource`]: agent and
//!   session from `_meta`, configuration or the transport session, always
//!   `self_asserted`.
//!
//! ## Clock
//!
//! Every `now_ms` the engine passes (`Ctx`, `Expect`, hold calls) must be
//! wall-clock epoch milliseconds from the same clock as the
//! [`flynnos_items::ItemStore`]'s: hold expiries are stored in the ledger and
//! compared with it.
//!
//! Nothing here replaces the interim `plan`/`apply` in `flynnos-mcp`; the
//! server switches over once `mws-engine` ships its plan and `invoke_safe`.
//!
//! ## Step vocabulary (`flynnos-items/1`)
//!
//! | kind | target | args |
//! |---|---|---|
//! | `item.create` | none (use `as` to bind a handle) | `kind`, `fields`, `parent`, `links: [{type, to}]` |
//! | `item.update` | item id | `set`, `unset` |
//! | `item.move` | item id | `parent` (id, handle or null) |
//! | `item.link` | source id or handle | `type`, `to` |
//! | `item.unlink` | source id | `type`, `to` |
//! | `item.close` | item id | `resolution` |
//! | `item.reopen` | item id | none |
//!
//! Versions are the ledger's per-item counter as `v:N`. Staged states (what
//! the engine's staged view holds for a target) are the JSON that
//! [`domain::item_json`] documents.
#![forbid(unsafe_code)]
#![allow(clippy::result_large_err)]

pub mod batch;
pub mod domain;
pub mod holds;
pub mod journal;
pub mod principal;

pub use batch::Batches;
pub use domain::{ItemsMws, VOCABULARY_ID};
pub use holds::{DiscHolds, HoldFailure};
pub use journal::{ATOMIC_TAG, DiscJournal, OUTCOME_UNKNOWN, PREPARED_MISMATCH};
pub use principal::ConfigPrincipals;

use flynnos_items::Actor;
use mws_engine::principal::Principal;

/// The ledger actor for an engine principal.
pub(crate) fn actor_of(p: &Principal) -> Actor {
    Actor {
        agent: p.agent.clone(),
        session: p.session.clone(),
    }
}

/// `v:N`, as the interim server and the ledger count versions.
pub(crate) fn version_of(n: u32) -> mws_engine::version::Version {
    mws_engine::version::Version(format!("v:{n}"))
}

/// Host milliseconds (u64) as the ledger's signed milliseconds.
pub(crate) fn ms(n: u64) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}
