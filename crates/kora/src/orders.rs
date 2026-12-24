//! Signed orders: the code path exists, and nothing calls it in this round.
//!
//! Kora's own Ed25519 key is made on ARCADE the first time Kora starts, at
//! `<data>/kora/kora-key.pk8` (PKCS#8, mode 0600), and never leaves the box.
//! [`KoraKey::draft`] turns a ready would-have into an [`Order`] and
//! [`KoraKey::sign`] signs kora-core's canonical bytes
//! ([`Order::signed_payload`]). Every playbook ships in warn mode and Kora
//! has no enforce switch yet, so no order is ever made or sent: a Tentacle's
//! `tentacle-act` would also refuse anything but `enforce` or an approved
//! `ask`.

use std::path::{Path, PathBuf};

use kora_core::wire::{Mode, ORDER_V, Order, WouldHave};
use ring::rand::SecureRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};

use crate::batch::hex;
use crate::files;

/// The key file's name inside `<data>/kora`.
pub const KEY_FILE: &str = "kora-key.pk8";
/// The longest an order may live.
pub const MAX_TTL_MS: i64 = 15 * 60_000;

/// Kora's signing key.
pub struct KoraKey {
    pair: Ed25519KeyPair,
    path: PathBuf,
}

impl std::fmt::Debug for KoraKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "KoraKey({})", self.public_hex())
    }
}

impl KoraKey {
    /// Load `<dir>/kora-key.pk8`, or make it (0600) when there is none. An
    /// existing key file is refused unless it is a regular file owned by the
    /// user Kora runs as with no group or other rights
    /// ([`files::check_private`]).
    pub fn load_or_create(dir: &Path) -> Result<KoraKey, String> {
        let path = dir.join(KEY_FILE);
        let pkcs8 = match files::read_private(&path, 4096, "Kora's key file") {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let rng = ring::rand::SystemRandom::new();
                let doc = Ed25519KeyPair::generate_pkcs8(&rng)
                    .map_err(|_| "cannot make Kora's key".to_string())?;
                files::write_atomic(&path, doc.as_ref())
                    .map_err(|e| format!("{}: {e}", path.display()))?;
                doc.as_ref().to_vec()
            }
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let pair = Ed25519KeyPair::from_pkcs8(&pkcs8)
            .map_err(|_| format!("{} is not an Ed25519 key", path.display()))?;
        Ok(KoraKey { pair, path })
    }

    /// The public key, 64 hex (what a Tentacle pins to check orders).
    pub fn public_hex(&self) -> String {
        hex(self.pair.public_key().as_ref())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The secret behind the tag of a name Kora cleans itself (FT-1378):
    /// a signature only the holder of the key can make, the same every time.
    pub(crate) fn name_secret(&self) -> Vec<u8> {
        self.pair.sign(b"kora/name-tag/1").as_ref().to_vec()
    }

    /// An unsigned order from a would-have, for `mode` (`enforce`, or an
    /// `ask` Flynn approved). Refused for a plan that is not ready (a check
    /// not passed, or anything blocked), an empty one, or a warn/observe
    /// mode.
    pub fn draft(
        &self,
        plan: &WouldHave,
        mode: Mode,
        now_ms: i64,
        ttl_ms: i64,
    ) -> Result<Order, String> {
        if !matches!(mode, Mode::Enforce | Mode::Ask) {
            return Err("only enforce or an approved ask makes an order".into());
        }
        if !plan.ready() {
            return Err("the plan is not ready (a check has not passed, or it is blocked)".into());
        }
        if plan.actions.is_empty() {
            return Err("the plan has no actions".into());
        }
        let mut nonce = [0u8; 16];
        ring::rand::SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| "no random source".to_string())?;
        let ttl = ttl_ms.clamp(1, MAX_TTL_MS);
        Ok(Order {
            v: ORDER_V,
            id: kora_core::hash::id("ord-", &[&plan.id, &now_ms.to_string(), &hex(&nonce)]),
            device: plan.device.clone(),
            issued_ms: now_ms,
            expires_ms: now_ms.saturating_add(ttl),
            playbook: plan.playbook.clone(),
            would_have: Some(plan.id.clone()),
            mode,
            actions: plan.actions.clone(),
            nonce: hex(&nonce),
            signature: Vec::new(),
        })
    }

    /// Sign an order: the signature covers kora-core's canonical bytes.
    pub fn sign(&self, mut order: Order) -> Result<Order, String> {
        // the device-side shape check first: never sign what a device must refuse
        order
            .check(&order.device.clone(), order.issued_ms)
            .map_err(|e| e.to_string())?;
        let payload = order.signed_payload().into_bytes()?;
        order.signature = self.pair.sign(&payload).as_ref().to_vec();
        Ok(order)
    }
}

/// Check an order's signature against Kora's public key (what
/// `tentacle-act` does on the device).
pub fn verify_order(public: &[u8], order: &Order) -> bool {
    let Ok(payload) = order.signed_payload().into_bytes() else {
        return false;
    };
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, public)
        .verify(&payload, &order.signature)
        .is_ok()
}

/// kora-core's `Order::signed_payload` is becoming fallible (core
/// hardening); this takes either shape, so the signing path builds against
/// both.
trait IntoBytes {
    fn into_bytes(self) -> Result<Vec<u8>, String>;
}

impl IntoBytes for Vec<u8> {
    fn into_bytes(self) -> Result<Vec<u8>, String> {
        Ok(self)
    }
}

impl<E: std::fmt::Display> IntoBytes for Result<Vec<u8>, E> {
    fn into_bytes(self) -> Result<Vec<u8>, String> {
        self.map_err(|e| e.to_string())
    }
}
