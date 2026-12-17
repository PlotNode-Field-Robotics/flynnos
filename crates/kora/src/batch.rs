//! The signed batch a Tentacle posts to Kora (`kora-batch/1`).
//!
//! ```text
//! POST /kora/v1/ingest
//! Kora-Key:       <64 hex: the Tentacle's Ed25519 public key>
//! Kora-Signature: <128 hex: Ed25519 over BATCH_DOMAIN followed by the exact body bytes>
//! Content-Type:   application/json
//!
//! {"v":1,"device":"DV-13","batch_id":"b-...","sent_ms":...,
//!  "events":[Event...],"heartbeats":[Heartbeat...],"would_haves":[WouldHave...]}
//! ```
//!
//! The signature covers the raw body, so there is no canonical-JSON step to
//! get wrong on either side. The type, its caps and its shape check live in
//! `kora_core::batch` (shared with the Tentacle, FT-815) and are re-exported
//! here; this module adds the hex helpers and the signature check.

pub use kora_core::batch::{
    BATCH_DOMAIN, BATCH_V, Batch, MAX_BATCH_ID, MAX_BODY, MAX_EVENTS, MAX_HEARTBEATS, MAX_SKEW_MS,
    MAX_WOULD_HAVES, check_would_have, valid_batch_id, valid_device,
};

/// Lower-case hex.
pub fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// Hex to bytes; `None` for odd length or a non-hex character.
pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| s.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok()))
        .collect()
}

/// A Tentacle public key as hex (32 bytes, 64 hex). `None` otherwise.
pub fn parse_key(s: &str) -> Option<[u8; 32]> {
    let v = unhex(s.trim())?;
    v.try_into().ok()
}

/// The short fingerprint a person reads to tell keys apart: the first 16
/// hex of SHA-256 over the key.
pub fn key_fingerprint(key: &[u8; 32]) -> String {
    let d = ring::digest::digest(&ring::digest::SHA256, key);
    hex(&d.as_ref()[..8])
}

/// Check an Ed25519 signature over [`BATCH_DOMAIN`] + `body`.
pub fn verify(key: &[u8; 32], body: &[u8], signature: &[u8]) -> bool {
    let mut msg = Vec::with_capacity(BATCH_DOMAIN.len() + body.len());
    msg.extend_from_slice(BATCH_DOMAIN);
    msg.extend_from_slice(body);
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key)
        .verify(&msg, signature)
        .is_ok()
}

/// Sign a body as a Tentacle would (tests, and the Tentacle crate may use
/// it): the hex signature for the `Kora-Signature` header.
pub fn sign(pair: &ring::signature::Ed25519KeyPair, body: &[u8]) -> String {
    let mut msg = Vec::with_capacity(BATCH_DOMAIN.len() + body.len());
    msg.extend_from_slice(BATCH_DOMAIN);
    msg.extend_from_slice(body);
    hex(pair.sign(&msg).as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trip_and_ids() {
        assert_eq!(
            unhex(&hex(&[0, 1, 254, 255])).unwrap(),
            vec![0, 1, 254, 255]
        );
        assert!(unhex("abc").is_none());
        assert!(unhex("zz").is_none());
        assert!(valid_device("DV-13"));
        assert!(!valid_device("DV-"));
        assert!(!valid_device("dv-1"));
        assert!(!valid_device("DV-1x"));
        assert!(valid_batch_id("b-1.2_3"));
        assert!(!valid_batch_id("b 1"));
    }
}
