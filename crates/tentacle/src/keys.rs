//! The device key (ed25519). Generated on first run from the OS random
//! source, stored as PKCS#8 in `<state_dir>/device.key` with mode 0600,
//! and never printed; only the public key is shown, for enrolment.

use std::path::Path;

use ring::rand::SystemRandom;
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};

use crate::util::hex;

/// The key file name inside the state directory.
pub const KEY_FILE: &str = "device.key";

/// The device key.
pub struct DeviceKey {
    pair: Ed25519KeyPair,
}

impl std::fmt::Debug for DeviceKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "DeviceKey({})", self.public_hex())
    }
}

impl DeviceKey {
    /// Load the key from `dir`, or make one if there is none. Returns the
    /// key and whether it was just created.
    pub fn load_or_create(dir: &Path) -> Result<(DeviceKey, bool), String> {
        let path = dir.join(KEY_FILE);
        match std::fs::read(&path) {
            Ok(bytes) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    if let Ok(m) = std::fs::metadata(&path)
                        && m.permissions().mode() & 0o077 != 0
                    {
                        // Tighten it rather than refuse to start.
                        let _ =
                            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
                    }
                }
                let pair = Ed25519KeyPair::from_pkcs8(&bytes)
                    .map_err(|_| "device key file is not a valid key".to_string())?;
                Ok((DeviceKey { pair }, false))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                std::fs::create_dir_all(dir).map_err(|e| format!("state dir: {}", e.kind()))?;
                let doc = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
                    .map_err(|_| "cannot generate the device key".to_string())?;
                let mut o = std::fs::OpenOptions::new();
                o.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    o.mode(0o600);
                }
                use std::io::Write;
                let mut f = o
                    .open(&path)
                    .map_err(|e| format!("device key: {}", e.kind()))?;
                f.write_all(doc.as_ref())
                    .and_then(|()| f.sync_all())
                    .map_err(|e| format!("device key: {}", e.kind()))?;
                let pair = Ed25519KeyPair::from_pkcs8(doc.as_ref())
                    .map_err(|_| "device key: bad key".to_string())?;
                Ok((DeviceKey { pair }, true))
            }
            Err(e) => Err(format!("device key: {}", e.kind())),
        }
    }

    /// A key from a fixed seed (tests only; never for a real device).
    pub fn from_seed(seed: [u8; 32]) -> DeviceKey {
        // A 32-byte seed always makes a key.
        DeviceKey {
            pair: Ed25519KeyPair::from_seed_unchecked(&seed).expect("32-byte seed"),
        }
    }

    /// The public key, 64 hex characters.
    pub fn public_hex(&self) -> String {
        hex(self.pair.public_key().as_ref())
    }

    /// The public key bytes.
    pub fn public(&self) -> [u8; 32] {
        let mut k = [0u8; 32];
        k.copy_from_slice(self.pair.public_key().as_ref());
        k
    }

    /// Sign `msg`.
    pub fn sign(&self, msg: &[u8]) -> Vec<u8> {
        self.pair.sign(msg).as_ref().to_vec()
    }
}

/// Check an ed25519 signature.
pub fn verify(public: &[u8; 32], msg: &[u8], sig: &[u8]) -> bool {
    UnparsedPublicKey::new(&ED25519, public)
        .verify(msg, sig)
        .is_ok()
}
