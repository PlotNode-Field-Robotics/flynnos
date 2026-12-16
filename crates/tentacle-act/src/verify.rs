//! The ed25519 signature check on an order.
//!
//! Kora signs [`Order::signed_payload`] (the `kora-order/1` domain tag and
//! the compact JSON of every field but the signature) with her ed25519 key;
//! the signature travels as hex in the order's `signature` field. The
//! device pins Kora's 32-byte public key in its config.

use kora_core::Order;
use ring::signature::{ED25519, UnparsedPublicKey};

/// Length of an ed25519 signature.
pub const SIGNATURE_LEN: usize = 64;

/// Check an order's signature against Kora's pinned public key.
pub fn verify_order(order: &Order, kora_public_key: &[u8; 32]) -> Result<(), String> {
    if order.signature.is_empty() {
        return Err("order is not signed".into());
    }
    if order.signature.len() != SIGNATURE_LEN {
        return Err("signature has the wrong length".into());
    }
    let payload = Payload::bytes(order.signed_payload())?;
    verify_bytes(&payload, &order.signature, kora_public_key)
}

/// `Order::signed_payload` returns the bytes, or (in the hardened
/// kora-core) a `Result` of them; this reads either.
pub trait Payload {
    /// The bytes, or why there are none.
    fn bytes(self) -> Result<Vec<u8>, String>;
}

impl Payload for Vec<u8> {
    fn bytes(self) -> Result<Vec<u8>, String> {
        Ok(self)
    }
}

impl<E: std::fmt::Display> Payload for Result<Vec<u8>, E> {
    fn bytes(self) -> Result<Vec<u8>, String> {
        self.map_err(|e| format!("cannot build the signed payload: {e}"))
    }
}

/// Check an ed25519 signature over any bytes.
pub fn verify_bytes(msg: &[u8], sig: &[u8], public_key: &[u8; 32]) -> Result<(), String> {
    UnparsedPublicKey::new(&ED25519, public_key)
        .verify(msg, sig)
        .map_err(|_| "signature does not match Kora's key".to_string())
}
