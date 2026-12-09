//! The two ceremonies. Order of work, for both:
//!
//! 1. Take the challenge out of the book (single use; burned even if the rest
//!    fails). Purpose and binding are checked here.
//! 2. clientDataJSON: type, challenge (constant-time, byte for byte), origin
//!    (exact string from config), no cross-origin framing.
//! 3. authenticatorData: RP ID hash, UP and UV set, backup flags sane.
//! 4. Signature over `authenticatorData || SHA-256(clientDataJSON)`.
//! 5. Assertion only: the sign counter.
//!
//! Policy (fixed, not configurable): user verification is always required
//! (Face ID / Touch ID, never a bare tap); only `none` and self attestation
//! are accepted, and attestation is never used as trust.

use crate::authdata::{self, AuthData};
use crate::b64;
use crate::cbor::{self, Value};
use crate::challenge::{ChallengeSource, Purpose};
use crate::client_data;
use crate::error::Error;
use crate::key::PublicKey;
use ring::digest::{SHA256, digest};

/// Constant-time equality (no early exit on the first difference).
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn sha256(data: &[u8]) -> [u8; 32] {
    digest(&SHA256, data).as_ref().try_into().unwrap()
}

/// The one relying party: the RP ID and the exact origin of the Portal.
#[derive(Clone, Debug)]
pub struct RelyingParty {
    rp_id: String,
    origin: String,
    rp_id_hash: [u8; 32],
}

impl RelyingParty {
    /// `origin` is `https://host[:port]` (or `http://localhost[:port]` for
    /// development): no path, no trailing slash. `rp_id` is that host or a
    /// parent domain of it. Both must be lowercase.
    pub fn new(rp_id: &str, origin: &str) -> Result<RelyingParty, Error> {
        let rest = origin
            .strip_prefix("https://")
            .or_else(|| origin.strip_prefix("http://localhost"))
            .ok_or(Error::BadConfig)?;
        let host_port = if origin.starts_with("https://") {
            rest
        } else {
            // `rest` is what follows "http://localhost": "" or ":port"
            if !rest.is_empty() && !rest.starts_with(':') {
                return Err(Error::BadConfig);
            }
            origin.strip_prefix("http://").unwrap()
        };
        let host = host_port.split(':').next().unwrap_or("");
        let port_ok = match host_port.split_once(':') {
            None => true,
            Some((_, p)) => !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()),
        };
        let clean = |s: &str| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
        };
        if !port_ok || !clean(host) || !clean(rp_id) {
            return Err(Error::BadConfig);
        }
        if host != rp_id && !host.ends_with(&format!(".{rp_id}")) {
            return Err(Error::BadConfig);
        }
        Ok(RelyingParty {
            rp_id: rp_id.to_string(),
            origin: origin.to_string(),
            rp_id_hash: sha256(rp_id.as_bytes()),
        })
    }

    pub fn rp_id(&self) -> &str {
        &self.rp_id
    }

    pub fn origin(&self) -> &str {
        &self.origin
    }
}

/// How the authenticator attested a new credential.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attestation {
    None,
    /// `packed` with no certificate: the credential key signed itself.
    SelfSigned,
}

/// A verified registration: store `credential_id` and `public_key`.
#[derive(Debug)]
#[non_exhaustive]
pub struct Registered {
    pub credential_id: Vec<u8>,
    pub public_key: PublicKey,
    pub counter: u32,
    pub aaguid: [u8; 16],
    pub backup_eligible: bool,
    pub backed_up: bool,
    pub attestation: Attestation,
}

/// Proof that an assertion verified. Other crates cannot build one (fields
/// are private and only [`verify_assertion`] makes it) and cannot edit one
/// after the check, so a function that takes `&VerifiedAssertion` knows a real
/// check happened, for this purpose and binding, just now. Not `Clone`.
#[derive(Debug)]
pub struct VerifiedAssertion {
    credential_id: Vec<u8>,
    new_counter: u32,
    backup_eligible: bool,
    backed_up: bool,
    purpose: Purpose,
    binding: String,
    at_ms: i64,
}

impl VerifiedAssertion {
    pub fn credential_id(&self) -> &[u8] {
        &self.credential_id
    }
    /// Store this as the credential's new counter.
    pub fn new_counter(&self) -> u32 {
        self.new_counter
    }
    pub fn backup_eligible(&self) -> bool {
        self.backup_eligible
    }
    pub fn backed_up(&self) -> bool {
        self.backed_up
    }
    pub fn purpose(&self) -> Purpose {
        self.purpose
    }
    pub fn binding(&self) -> &str {
        &self.binding
    }
    /// The `now_ms` the check ran at.
    pub fn at_ms(&self) -> i64 {
        self.at_ms
    }
}

pub struct RegistrationInput<'a> {
    pub challenge_id: &'a str,
    /// The enrol link id (or session id) the challenge was bound to.
    pub binding: &'a str,
    pub client_data_json: &'a [u8],
    pub attestation_object: &'a [u8],
}

pub struct AssertionInput<'a> {
    pub challenge_id: &'a str,
    /// `SignIn` or `Reauth`; `Register` never verifies an assertion.
    pub purpose: Purpose,
    pub binding: &'a str,
    /// The credential id the browser says it used.
    pub credential_id: &'a [u8],
    pub authenticator_data: &'a [u8],
    pub client_data_json: &'a [u8],
    pub signature: &'a [u8],
}

pub struct StoredCredential<'a> {
    pub credential_id: &'a [u8],
    pub public_key: &'a PublicKey,
    /// The last counter we saved (0 if the authenticator never counts).
    pub counter: u32,
}

/// Steps 1 and 2 shared by both ceremonies. Returns the hash to sign over.
#[allow(clippy::too_many_arguments)] // flat on purpose: each is checked in turn
fn check_client_data<S: ChallengeSource + ?Sized>(
    rp: &RelyingParty,
    book: &mut S,
    now_ms: i64,
    challenge_id: &str,
    purpose: Purpose,
    binding: &str,
    raw: &[u8],
    want_type: &str,
) -> Result<[u8; 32], Error> {
    let want = book.open(challenge_id, purpose, binding, now_ms)?;
    let cd = client_data::parse(raw)?;
    if cd.kind != want_type {
        return Err(Error::WrongType);
    }
    let got = b64::decode(&cd.challenge).ok_or(Error::ChallengeMismatch)?;
    if !ct_eq(&got, &want) {
        return Err(Error::ChallengeMismatch);
    }
    if cd.origin != rp.origin {
        return Err(Error::WrongOrigin);
    }
    if cd.cross_origin == Some(true) || cd.top_origin.is_some() {
        return Err(Error::CrossOrigin);
    }
    Ok(sha256(raw))
}

/// Steps 3: RP ID hash, UP, UV, backup flags.
fn check_flags(rp: &RelyingParty, a: &AuthData) -> Result<(), Error> {
    if !ct_eq(&a.rp_id_hash, &rp.rp_id_hash) {
        return Err(Error::RpIdHash);
    }
    if !a.user_present() {
        return Err(Error::UserNotPresent);
    }
    if !a.user_verified() {
        return Err(Error::UserNotVerified);
    }
    if a.backed_up() && !a.backup_eligible() {
        return Err(Error::BadBackupFlags);
    }
    Ok(())
}

fn signed_message(auth_data: &[u8], client_hash: &[u8; 32]) -> Vec<u8> {
    let mut m = Vec::with_capacity(auth_data.len() + 32);
    m.extend_from_slice(auth_data);
    m.extend_from_slice(client_hash);
    m
}

pub fn verify_registration<S: ChallengeSource + ?Sized>(
    rp: &RelyingParty,
    book: &mut S,
    now_ms: i64,
    input: &RegistrationInput<'_>,
) -> Result<Registered, Error> {
    let hash = check_client_data(
        rp,
        book,
        now_ms,
        input.challenge_id,
        Purpose::Register,
        input.binding,
        input.client_data_json,
        "webauthn.create",
    )?;
    let obj = cbor::decode(input.attestation_object)?;
    let fmt = obj
        .get_text("fmt")
        .and_then(Value::as_text)
        .ok_or(Error::BadCbor)?;
    let stmt = obj.get_text("attStmt").ok_or(Error::BadCbor)?;
    let raw_auth = obj
        .get_text("authData")
        .and_then(Value::as_bytes)
        .ok_or(Error::BadCbor)?;
    let auth = authdata::parse(raw_auth, true)?;
    check_flags(rp, &auth)?;
    let attested = auth.attested.as_ref().ok_or(Error::BadAuthData)?;
    let attestation = match (fmt, stmt) {
        ("none", Value::Map(m)) if m.is_empty() => Attestation::None,
        ("packed", Value::Map(_)) => {
            // Self attestation only: no certificate chain, no ECDAA.
            if stmt.get_text("x5c").is_some() || stmt.get_text("ecdaaKeyId").is_some() {
                return Err(Error::UnsupportedAttestation);
            }
            let alg = stmt
                .get_text("alg")
                .and_then(Value::as_int)
                .ok_or(Error::BadCbor)?;
            let sig = stmt
                .get_text("sig")
                .and_then(Value::as_bytes)
                .ok_or(Error::BadCbor)?;
            if alg != attested.public_key.cose_alg() {
                return Err(Error::UnsupportedAlgorithm);
            }
            if !attested
                .public_key
                .verify(&signed_message(raw_auth, &hash), sig)
            {
                return Err(Error::BadSignature);
            }
            Attestation::SelfSigned
        }
        _ => return Err(Error::UnsupportedAttestation),
    };
    book.finish(input.challenge_id, now_ms)?;
    Ok(Registered {
        credential_id: attested.credential_id.clone(),
        public_key: attested.public_key.clone(),
        counter: auth.counter,
        aaguid: attested.aaguid,
        backup_eligible: auth.backup_eligible(),
        backed_up: auth.backed_up(),
        attestation,
    })
}

/// Counter rule. Authenticators that do not count (Apple synced passkeys)
/// report 0 forever: 0 after 0 is fine. Anything else must strictly increase;
/// 0 after a non-zero value counts as a decrease.
fn counter_ok(stored: u32, new: u32) -> bool {
    (stored == 0 && new == 0) || new > stored
}

pub fn verify_assertion<S: ChallengeSource + ?Sized>(
    rp: &RelyingParty,
    book: &mut S,
    now_ms: i64,
    input: &AssertionInput<'_>,
    stored: &StoredCredential<'_>,
) -> Result<VerifiedAssertion, Error> {
    if input.purpose == Purpose::Register {
        return Err(Error::ChallengeWrongPurpose);
    }
    let hash = check_client_data(
        rp,
        book,
        now_ms,
        input.challenge_id,
        input.purpose,
        input.binding,
        input.client_data_json,
        "webauthn.get",
    )?;
    if !ct_eq(input.credential_id, stored.credential_id) {
        return Err(Error::WrongCredential);
    }
    let auth = authdata::parse(input.authenticator_data, false)?;
    check_flags(rp, &auth)?;
    if !stored.public_key.verify(
        &signed_message(input.authenticator_data, &hash),
        input.signature,
    ) {
        return Err(Error::BadSignature);
    }
    // Only after the signature: a forger cannot probe the counter rule.
    if !counter_ok(stored.counter, auth.counter) {
        return Err(Error::CounterRegressed);
    }
    book.finish(input.challenge_id, now_ms)?;
    Ok(VerifiedAssertion {
        credential_id: stored.credential_id.to_vec(),
        new_counter: auth.counter,
        backup_eligible: auth.backup_eligible(),
        backed_up: auth.backed_up(),
        purpose: input.purpose,
        binding: input.binding.to_string(),
        at_ms: now_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relying_party_config() {
        assert!(RelyingParty::new("portal.example.test", "https://portal.example.test").is_ok());
        assert!(RelyingParty::new("example.test", "https://portal.example.test:8443").is_ok());
        assert!(RelyingParty::new("localhost", "http://localhost:5173").is_ok());
        for (id, o) in [
            ("a.test", "http://a.test"),
            ("a.test", "https://a.test/"),
            ("a.test", "https://b.test"),
            ("a.test", "https://xa.test"),
            ("A.test", "https://A.test"),
            ("a.test", "https://a.test:"),
            ("a.test", "https://a.test:80x"),
            ("localhost", "http://localhost.evil.test"),
            ("", "https://"),
        ] {
            assert_eq!(
                RelyingParty::new(id, o).err(),
                Some(Error::BadConfig),
                "{id} {o}"
            );
        }
    }

    #[test]
    fn counter_rule() {
        assert!(counter_ok(0, 0));
        assert!(counter_ok(0, 1));
        assert!(counter_ok(5, 6));
        assert!(!counter_ok(5, 5));
        assert!(!counter_ok(5, 4));
        assert!(!counter_ok(5, 0));
    }
}
