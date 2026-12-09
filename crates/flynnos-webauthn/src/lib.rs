//! A small WebAuthn relying-party verifier for the FlynnOS Portal (F-065.5).
//!
//! Why our own: no maintained pure-Rust relying-party library fits (see the
//! PR for the survey): `webauthn-rs` links OpenSSL, the `passkey` crates are
//! client side, and the closest pure-Rust server crate depends on aws-lc.
//! This crate is small on purpose so a person can read all of it.
//!
//! Scope: one relying party, Flynn's own passkeys, ES256 and EdDSA,
//! attestation `none` or self (no trust chains), user verification always
//! required. No HTTP, no storage, no clock, no randomness: callers pass
//! `now_ms` and random bytes, so every rule is testable.
//!
//! The HTTP stage must ask the browser for attestation `"none"` (the
//! `attestation` option of `navigator.credentials.create`), set
//! `userVerification: "required"`, and list only ES256 (-7) and EdDSA (-8) in
//! `pubKeyCredParams`. This crate refuses anything else regardless.
//!
//! - [`cbor`]: the CBOR subset WebAuthn uses. Fuzzed.
//! - [`client_data`]: clientDataJSON. Fuzzed.
//! - [`authdata`], [`key`]: authenticatorData and COSE keys.
//! - [`challenge`]: server-held single-use challenges.
//! - [`verify`]: [`verify_registration`] and [`verify_assertion`].
//! - [`fixture`]: record a real device's answers once, replay them in CI.
//! - `synth` (feature `test-util`): a software authenticator for tests.
//!
//! Invariants a reviewer should check:
//! 1. A stored challenge is removed from the book before anything else is
//!    checked. A stateless sign-in challenge (`StatelessChallenges`) is
//!    recorded as used only after a fully valid answer.
//! 2. The signature is over `authenticatorData || SHA-256(raw clientDataJSON)`
//!    with the stored key, never a key from the request.
//! 3. The origin is compared as an exact string against configuration.
//! 4. UP and UV are required on every ceremony.
//! 5. [`VerifiedAssertion`] can only be made by `verify_assertion`.

#![forbid(unsafe_code)]

pub mod authdata;
pub mod b64;
pub mod cbor;
pub mod challenge;
pub mod client_data;
pub mod error;
pub mod fixture;
pub mod key;
pub mod verify;

#[cfg(any(test, feature = "test-util"))]
pub mod synth;

#[cfg(test)]
mod ceremony_tests;

pub use challenge::{ChallengeBook, ChallengeSource, Issued, Purpose, StatelessChallenges};
pub use error::Error;
pub use key::PublicKey;
pub use verify::{
    AssertionInput, Attestation, Registered, RegistrationInput, RelyingParty, StoredCredential,
    VerifiedAssertion, verify_assertion, verify_registration,
};
