//! The physical OK (G1, Portal stage 11; orientation stage 10): the pending
//! approval record for an agent-proposed power-equipment change, the
//! passkey signature bound to that exact change, its evidence, and its
//! single use (FT-314, FT-317, FT-319, the plan-binding part of FT-206;
//! RL-60, RL-55, RL-59).
//!
//! Pure library: no HTTP, no routes, no page (the routes are in
//! `flynnos-portal-api`, the page in `web/`).
//! Time is `now` in milliseconds, randomness is an [`Rng`](crate::Rng), the
//! passkey check is `flynnos-webauthn`, the store is one file in the auth
//! dir under its lock.
//!
//! - [`model`]: the stored records (`auth/approvals.json`, format 1).
//! - [`service`]: the flow: [`propose`], [`open`], [`challenge`],
//!   [`approve`], [`consume`], [`deny`], [`list_pending`].
//! - [`evidence`]: [`recheck`] and [`recheck_stored`], the signature
//!   checked again from the stored raw answer, without a clock (the latter
//!   with the passkey key kept in the evidence, so it survives the passkey
//!   being revoked or replaced).
//! - [`store`]: that file under the auth dir's lock.
//! - [`device`]: the approval device (FT-316): the one signed-in session
//!   (Flynn's iPhone) bound by the owner path, the only one that may open,
//!   approve or deny (`auth/approval_device.json`).
//!
//! Honest limit: this is a seatbelt, not a lock. While an agent has root on
//! ARCADE and admin on Home Assistant it could go around the executor; the
//! controller checking the signature itself is decided later.
//!
//! Invariants a reviewer should check (each has a named test in
//! `flow_tests`):
//!
//! 1. Only an agent proposes, and only a gated class (power equipment).
//!    Flynn's own actions are refused by [`propose`]: they never need an
//!    approval. The proposer is stamped from the verified principal, never
//!    from the agent's words, and can never be `flynn`.
//! 2. No case, no record: every safety-case field is required.
//! 3. Opening, approving and denying take a [`PortalPrincipal`]; an agent
//!    credential cannot become one. [`open`], [`approve`] and
//!    [`deny_signed`] also take a [`DeviceCheck`] and refuse anyone but the
//!    approval device themselves, first; [`ApprovalStore::update_on_device`]
//!    reads the binding in the same lock section as the decision.
//! 4. The challenge is derived, not random: `SHA-256("flynnos-approval-v1"
//!    || 0x00 || plan_hash || 0x00 || nonce)`, with a fresh nonce made when
//!    the record is opened. A signature for one record or plan never
//!    satisfies another.
//! 5. Approval is a fresh assertion: an enrolled passkey, user verified, the
//!    counter moving forward, the configured RP ID and origin. A session is
//!    never an approval.
//! 6. An opened record expires [`OPENED_TTL_MS`] after opening (at exactly
//!    that instant); an approval must be used within [`APPROVED_TTL_MS`].
//! 7. [`consume`] is single use under the store lock and needs the exact
//!    plan hash.
//! 8. The stored file fails closed on another format, a truncated file or
//!    an unknown field.
//! 9. Nothing returned for a page is token-shaped ([`crate::leak_scan`]),
//!    no text on it holds a control character, a format character (Cf), a
//!    default-ignorable code point or a line separator (`service::hidden`,
//!    from Unicode 16.0.0 data tables), and every argument key is plain
//!    ASCII (`[a-z][a-z0-9_]{0,63}`), so no two keys look alike.
//! 10. The record holds the canonical plan bytes, which must hash to the
//!     plan hash ([`propose`] refuses otherwise, and caps their size) and
//!     must be exactly the JCS text of what they parse to
//!     (`flynnos_items::canon::canonical`, the form TRON hashes; a repeated
//!     key or other key order is [`ApprovalError::PlanNotCanonical`]). The
//!     page's operations are parsed from those bytes, never taken from the
//!     agent's summary or case; [`open`], [`consume`] and [`recheck`] refuse
//!     a record whose stored bytes no longer hash to its plan hash. The
//!     executor must still pass TRON's own digest of the plan it runs to
//!     [`consume`], never a hash or bytes an agent sent.
//! 11. Approve and deny each sign their own challenge ([`Decision`]): a
//!     "no" signature can never be replayed as a "yes".
//!
//! [`PortalPrincipal`]: crate::portal_session::PortalPrincipal

pub mod device;
pub mod evidence;
pub mod model;
pub mod service;
pub mod store;

pub use device::{ApprovalDevice, DeviceBook, DeviceCheck, DeviceStore, SessionLimits};
pub use evidence::{recheck, recheck_stored};
pub use model::{
    Approval, ApprovalBook, ApprovalState, ChangeClass, Evidence, ProposedBy, SafetyCase,
};
pub use service::{
    ApprovalAnswer, ApprovalChallenge, ApprovalError, ApprovalView, Approved, Consumed, Decision,
    PendingRow, PlanOp, Proposed, SignedDenial, approve, challenge, challenge_for, consume, deny,
    deny_signed, derive_challenge, derive_decision_challenge, list_pending, needs_approval,
    note_deny_use, note_passkey_use, open, propose,
};
pub use store::ApprovalStore;

/// A proposal nobody has opened lapses after an hour.
pub const PENDING_TTL_MS: i64 = 60 * 60 * 1000;
/// Once opened, the page has two minutes for the signature.
pub const OPENED_TTL_MS: i64 = 120_000;
/// A signature is good for this long: the executor must [`consume`] it
/// within five minutes or ask again.
pub const APPROVED_TTL_MS: i64 = 5 * 60 * 1000;
/// Failed signatures one record may take; the last one denies it.
pub const MAX_APPROVE_TRIES: u32 = 5;
/// Live (pending, opened or approved) records at once, at most: an agent
/// cannot bury Flynn in requests.
pub const MAX_LIVE: usize = 20;
/// Closed records without evidence are dropped after this long. Records
/// with evidence are kept.
pub const KEEP_CLOSED_MS: i64 = 30 * crate::DAY_MS;
/// Length caps, in characters.
pub const MAX_SUMMARY: usize = 160;
pub const MAX_SHORT_FIELD: usize = 120;
pub const MAX_LONG_FIELD: usize = 2000;
pub const MAX_CITATION: usize = 200;
pub const MAX_CITATIONS: usize = 10;
/// The canonical plan text a proposal carries, at most this many bytes.
pub const MAX_PLAN_BYTES: usize = 16 * 1024;
/// The domain tag of the derived challenge (approve).
pub const CHALLENGE_TAG: &str = "flynnos-approval-v1";
/// The domain tag of the deny challenge: a "no" signature never fits "yes".
pub const DENY_CHALLENGE_TAG: &str = "flynnos-approval-deny-v1";

/// The plan hash of a change: lowercase hex SHA-256 of its canonical bytes.
///
/// For a device plan the canonical bytes are the JCS text TRON already
/// hashes for the plan's `digest`:
/// `flynnos_items::canon::canonical(&json!({"device_ops": ops}))` (see
/// `flynnos-tron/src/interim/devices.rs`). So `plan_hash(those bytes)` equals
/// that plan's `digest`, and the executor can pass the digest straight to
/// [`consume`]. No second canonical form is made here.
pub fn plan_hash(canonical: &[u8]) -> String {
    crate::secret::hex(&disc_sha256::sha256(canonical))
}

#[cfg(test)]
mod flow_tests;
