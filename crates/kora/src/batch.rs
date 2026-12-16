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
//! get wrong on either side. Every item must name the batch's device. The
//! shapes are checked with kora-core's `check()` functions and the caps
//! below; anything wrong refuses the whole batch.

use kora_core::{Event, Heartbeat, WouldHave};
use serde::{Deserialize, Serialize};

/// Schema version of [`Batch`].
pub const BATCH_V: u32 = 1;
/// The domain tag in front of the body bytes a batch signature covers, so a
/// batch signature can never be replayed as an order signature or anything
/// else.
pub const BATCH_DOMAIN: &[u8] = b"kora-batch/1\n";
/// The largest body taken.
pub const MAX_BODY: usize = 4 * 1024 * 1024;
/// Most events in one batch.
pub const MAX_EVENTS: usize = 2000;
/// Most heartbeats in one batch.
pub const MAX_HEARTBEATS: usize = 16;
/// Most would-haves in one batch.
pub const MAX_WOULD_HAVES: usize = 256;
/// Longest batch id.
pub const MAX_BATCH_ID: usize = 128;
/// How far a batch's `sent_ms` may be from Kora's clock (a Tentacle that
/// was offline sends late, but not by more than this).
pub const MAX_SKEW_MS: i64 = 24 * 3_600_000;

/// One batch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Batch {
    /// Schema version, [`BATCH_V`].
    pub v: u32,
    /// The FlynnOS device id (`DV-13`).
    pub device: String,
    /// Unique per batch: a batch sent again (a retry) is taken once.
    pub batch_id: String,
    /// When the Tentacle sent it, unix ms.
    pub sent_ms: i64,
    #[serde(default)]
    pub events: Vec<Event>,
    #[serde(default)]
    pub heartbeats: Vec<Heartbeat>,
    #[serde(default)]
    pub would_haves: Vec<WouldHave>,
}

/// Is this a batch id we take? Letters, digits, `-`, `_`, `.`.
pub fn valid_batch_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_BATCH_ID
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// Is this a FlynnOS device id (`DV-13`)?
pub fn valid_device(s: &str) -> bool {
    s.len() > 3
        && s.len() <= 16
        && s.starts_with("DV-")
        && s[3..].bytes().all(|b| b.is_ascii_digit())
}

impl Batch {
    /// The shape check: known version, a device id, a batch id, sizes
    /// within the caps, every item valid by kora-core's own check and about
    /// the batch's device, and `sent_ms` near `now_ms`. The message never
    /// echoes item content.
    pub fn check(&self, now_ms: i64) -> Result<(), String> {
        if self.v != BATCH_V {
            return Err(format!("unknown batch version {}", self.v));
        }
        if !valid_device(&self.device) {
            return Err("device must be a FlynnOS device id like DV-13".into());
        }
        if !valid_batch_id(&self.batch_id) {
            return Err("bad batch_id".into());
        }
        if self.sent_ms.abs_diff(now_ms) > MAX_SKEW_MS.unsigned_abs() {
            return Err("sent_ms is too far from Kora's clock".into());
        }
        if self.events.len() > MAX_EVENTS
            || self.heartbeats.len() > MAX_HEARTBEATS
            || self.would_haves.len() > MAX_WOULD_HAVES
        {
            return Err("too many items in one batch".into());
        }
        for (i, e) in self.events.iter().enumerate() {
            e.check()
                .map_err(|err| format!("event {i}: {}", err.message))?;
            if e.device != self.device {
                return Err(format!("event {i} is about another device"));
            }
        }
        for (i, h) in self.heartbeats.iter().enumerate() {
            h.check()
                .map_err(|err| format!("heartbeat {i}: {}", err.message))?;
            if h.device != self.device {
                return Err(format!("heartbeat {i} is about another device"));
            }
        }
        for (i, w) in self.would_haves.iter().enumerate() {
            check_would_have(w).map_err(|m| format!("would_have {i}: {m}"))?;
            if w.device != self.device {
                return Err(format!("would_have {i} is about another device"));
            }
        }
        Ok(())
    }
}

/// kora-core has no `check()` for a [`WouldHave`] yet: the same kind of
/// caps, here.
fn check_would_have(w: &WouldHave) -> Result<(), String> {
    use kora_core::wire::{MAX_ID, MAX_MESSAGE, WOULD_HAVE_V, safe_arg};
    if w.v != WOULD_HAVE_V {
        return Err(format!("unknown would-have version {}", w.v));
    }
    let id_ok = |s: &str| !s.is_empty() && s.len() <= MAX_ID && !s.chars().any(char::is_control);
    if !id_ok(&w.id) || !id_ok(&w.playbook) || !id_ok(&w.key) {
        return Err("bad id, playbook or key".into());
    }
    if w.explain.len() > MAX_MESSAGE
        || w.expected.len() > MAX_MESSAGE
        || w.trigger.message.len() > MAX_MESSAGE
    {
        return Err("text too long".into());
    }
    if w.actions.len() > 64 || w.preconditions.len() > 64 || w.notes.len() > 64 {
        return Err("too many actions, preconditions or notes".into());
    }
    for s in &w.actions {
        if !kora_core::playbook::ACTION_VERBS.contains(&s.verb.as_str())
            && !kora_core::playbook::ESCALATE_VERBS.contains(&s.verb.as_str())
        {
            return Err("an action verb is not on the allowlist".into());
        }
        if s.args.len() > 16 || s.args.iter().any(|a| a != "<blocked>" && !safe_arg(a)) {
            return Err("an action argument is not safe".into());
        }
    }
    Ok(())
}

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
