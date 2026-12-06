//! FlynnOS side of the shared MCP write-safety engine (`mws-engine`, S.A.W.
//! main after PR 626), over the kernel's item store. Moved from the removed
//! `flynnos-mws` crate. Only TRON builds these (the journal and the holds
//! hold its writer), and until the engine drives writes (WP-12) it hands
//! them out only in `conformance` builds: the journal appends whatever
//! batch it is handed.
//!
//! - [`ItemsMws`] is the [`mws_engine::domain::Domain`]: per-step validation
//!   against the engine's staged view, whole-list validation (cycles), item
//!   versions from the ledger's per-item counters, effects as serializable
//!   records ([`flynnos_items::rec::WriteRec`]), warnings and inverses.
//!   `prepare` is stateless: it folds the batch's `earlier` records over the
//!   live state.
//! - [`DiscJournal`] is the [`mws_engine::journal::Journal`] in `Atomic`
//!   mode: intent, effects and receipt land as one DISC batch, with the
//!   version, fence and loop checks decided by [`crate::core::decide`]
//!   inside the store lock.
//! - [`DiscHolds`] is the [`mws_engine::hold::HoldStore`]: holds are claims
//!   in the ledger and the fence is the item's claim generation.
//! - [`ConfigPrincipals`] is the [`mws_engine::principal::PrincipalSource`]:
//!   agent and session from `_meta`, configuration or the transport session,
//!   always `self_asserted`.
//!
//! ## Clock
//!
//! Every `now_ms` the engine passes (`Ctx`, `Expect`, hold calls) must be
//! wall-clock epoch milliseconds from the same clock as the item store's:
//! hold expiries are stored in the ledger and compared with it.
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
//! Versions are the ledger's per-item counter as `v:N`. Staged states are
//! the JSON that [`domain::item_json`] documents.

pub mod domain;
pub mod holds;
pub mod journal;
pub mod principal;

pub use domain::{ItemsMws, VOCABULARY_ID};
pub use holds::DiscHolds;
pub use journal::{ATOMIC_TAG, DiscJournal};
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

/// The kernel principal of an engine caller. The engine's callers are MCP
/// agents with self-asserted names (F-007), so that is what they are stamped
/// as, per commit.
pub(crate) fn caller_of(p: &Principal) -> crate::Principal {
    crate::Principal::mcp(p.agent.clone(), p.session.clone())
}

/// Host milliseconds (u64) as the ledger's signed milliseconds.
pub(crate) fn ms(n: u64) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}
