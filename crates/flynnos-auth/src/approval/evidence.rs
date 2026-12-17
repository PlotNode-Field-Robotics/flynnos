//! Re-checking a stored approval (FT-317, custody: orientation stage 9).
//!
//! The record keeps the raw `authenticatorData`, `clientDataJSON` and
//! signature. [`recheck`] redoes the parts of the passkey check that do not
//! depend on the moment: the signature over
//! `authenticatorData || SHA-256(clientDataJSON)` with the passkey's public
//! key, the challenge (derived again from the stored plan hash and nonce),
//! the type, origin and RP ID hash, the UP and UV flags and the counter, and
//! that the stored plan bytes still hash to the plan hash. No
//! clock: expiry and counter ordering were judged when it was approved.

use super::model::Approval;
use super::service::{ApprovalError, derive_challenge, plan_intact};
use crate::secret::ct_eq;
use flynnos_webauthn::{Error, PublicKey, RelyingParty, authdata, b64, client_data};

/// Re-verify `record`'s evidence with the passkey key stored in the
/// evidence itself (`alg` and `public_key`, copied at approval time). This
/// keeps working after the passkey is revoked or a recovery link replaces
/// every passkey.
///
/// The stored key is only as trustworthy as the store: someone who can
/// write the auth dir can replace key and signature together. When the key
/// is known from somewhere independent (the enrolment record, a backup),
/// prefer [`recheck`] with that key.
pub fn recheck_stored(record: &Approval) -> Result<(), ApprovalError> {
    let ev = record.evidence.as_ref().ok_or(ApprovalError::NoEvidence)?;
    let raw = b64::decode(&ev.public_key).ok_or(Error::BadKey)?;
    let key = PublicKey::from_stored(&ev.alg, &raw)?;
    recheck(record, &key)
}

/// Re-verify `record`'s evidence with the public key of the passkey it
/// names (`evidence.credential_id`). `Ok` means: this key signed, with user
/// verification, an assertion over exactly this record's plan hash and
/// nonce, for this relying party, and the plan bytes stored in the record
/// still hash to that plan hash
/// ([`ApprovalError::PlanBytesMismatch`] otherwise).
pub fn recheck(record: &Approval, key: &PublicKey) -> Result<(), ApprovalError> {
    let ev = record.evidence.as_ref().ok_or(ApprovalError::NoEvidence)?;
    plan_intact(record)?;
    let nonce = record.nonce.as_deref().ok_or(ApprovalError::NoEvidence)?;
    let auth_raw = b64::decode(&ev.authenticator_data).ok_or(Error::BadAuthData)?;
    let client_raw = b64::decode(&ev.client_data_json).ok_or(Error::BadClientData)?;
    let sig = b64::decode(&ev.signature).ok_or(Error::BadSignature)?;

    let cd = client_data::parse(&client_raw)?;
    if cd.kind != "webauthn.get" {
        return Err(Error::WrongType.into());
    }
    let got = b64::decode(&cd.challenge).ok_or(Error::ChallengeMismatch)?;
    if !ct_eq(&got, &derive_challenge(&record.plan_hash, nonce)) {
        return Err(Error::ChallengeMismatch.into());
    }
    // the stored origin must belong to the stored RP ID, and be what the
    // browser reported
    RelyingParty::new(&ev.rp_id, &ev.origin)?;
    if cd.origin != ev.origin {
        return Err(Error::WrongOrigin.into());
    }
    if cd.cross_origin == Some(true) || cd.top_origin.is_some() {
        return Err(Error::CrossOrigin.into());
    }

    let auth = authdata::parse(&auth_raw, false)?;
    if !ct_eq(&auth.rp_id_hash, &disc_sha256::sha256(ev.rp_id.as_bytes())) {
        return Err(Error::RpIdHash.into());
    }
    if !auth.user_present() {
        return Err(Error::UserNotPresent.into());
    }
    if !auth.user_verified() {
        return Err(Error::UserNotVerified.into());
    }
    if auth.counter != ev.counter {
        return Err(Error::BadAuthData.into());
    }

    let mut msg = auth_raw;
    msg.extend_from_slice(&disc_sha256::sha256(&client_raw));
    if !key.verify(&msg, &sig) {
        return Err(Error::BadSignature.into());
    }
    Ok(())
}
