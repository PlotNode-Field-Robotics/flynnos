//! DISC: an append-only, hash-chained ledger.
//!
//! The record format is a 105-byte header (137 with a basis) followed by the
//! payload. Integers are big-endian and fixed width. The chain hash covers the canonical header
//! bytes, never the stored bytes.
//!
//! Rules: zero dependencies, no build script, no unsafe code, the clock
//! and the hash function are injected (time arrives in `Ctx`, the hash through
//! the `Digest` trait). The
//! shipped SHA-256 lives in a separate crate (`disc-sha256`).
//! DISC never reads payloads, except for the seal it writes itself.
//!
//! `append_in_place` extends a `State` without copying it and undoes a refused
//! batch exactly; `append` is the pure form (clone, then in place). The state
//! holds headers in compact rows (and gives them back as [`Header`]) and
//! keeps indexes by `seq`, chain hash, kind, stream and sealed payload hash,
//! updated per record, so a lookup never scans the ledger.
//!
//! TODO(stand-in): label `owner` needs a basis that is
//! the digest of the signed approval envelope. DISC cannot see envelopes yet, so for now a basis
//! is accepted only if it equals the `phash` of a non-seal record in an
//! earlier sealed batch. Open question for the Store design: is an envelope a
//! ledger record (then `phash` is right) or a blob held by the store beside
//! the ledger (then DISC needs a blob lookup and an envelope verifier)?
//!
//! TODO: the seal payload will gain an `ext`
//! bitmask for the idempotency key and the saga step label. Not built yet; the
//! seal payload below is exactly the 45 bytes of the envelope.
//!
//! TODO: header flag b3, "holds private details
//! about other people". Until it is decided, flags b3..b7 are reserved and a
//! header that sets them is refused.
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod append;
#[cfg(test)]
mod compact_tests;
mod digest;
mod header;
mod index;
mod seal;
mod state;
mod store;
#[cfg(test)]
mod testutil;

pub use append::{Ctx, Draft, Refusal, append, append_in_place};
pub use digest::{Digest, TAG_CHAIN, TAG_PAYLOAD, chain_hash, payload_hash};
pub use header::{
    BASE_LEN, BASIS_LEN, FLAG_BASIS, FLAG_CLAMPED, FLAG_CREDENTIAL, FormatError, Header,
    LABEL_AI_GUESS, LABEL_DOCUMENT, LABEL_OUTSIDE, LABEL_OWNER, LABEL_RESEARCH, Record, VERSION,
};
pub use seal::{SEAL_KIND, SEAL_LEN, SEAL_SV, Seal};
pub use state::{
    Head, PayloadError, PayloadFault, State, VerifyError, VerifyKind, decode_all, encode_all,
    replay, replay_owned, step_checks, verify_chain,
};
pub use store::{
    PayloadSource, Store, StoreFault, load, load_released, persist, persist_new,
    persist_new_deferred,
};
