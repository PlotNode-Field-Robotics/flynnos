//! The device key (ed25519). Generated on first run from the OS random
//! source, stored as PKCS#8 in `<state_dir>/device.key` with mode 0600,
//! and never printed; only the public key is shown, for enrolment.
//!
//! A device with a read-only root (the PiKVM) sets `key_file` instead: the
//! key is written once at install with `tentacle keygen --out PATH`, and
//! the Tentacle only ever reads it. With `key_file` set it never makes a
//! key on its own; a missing or unsafe file stops it with a clear error.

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
        match read_private(&path, false) {
            Ok(pair) => Ok((DeviceKey { pair }, false)),
            Err(Missing) => {
                std::fs::create_dir_all(dir).map_err(|e| format!("state dir: {}", e.kind()))?;
                Ok((DeviceKey::create_new(&path)?, true))
            }
            Err(Bad(e)) => Err(e),
        }
    }

    /// Load the key from the fixed file `path` (the `key_file` setting,
    /// for a device whose root file system is read-only). It never makes
    /// a key: a missing file is an error, and so is one that is not a
    /// regular file, is not owned by this user or root, or has any mode
    /// other than 0600 or 0400.
    pub fn load_file(path: &Path) -> Result<DeviceKey, String> {
        match read_private(path, true) {
            Ok(pair) => Ok(DeviceKey { pair }),
            Err(Missing) => Err(format!(
                "device key {} is missing; key_file is set, so the Tentacle never makes a key \
                 on its own: write one once at install with `tentacle keygen --out {}`",
                path.display(),
                path.display()
            )),
            Err(Bad(e)) => Err(e),
        }
    }

    /// The key a config names: `key_file` when it is set (never made
    /// here), otherwise `<state_dir>/device.key` (made on first use).
    /// Returns the key and whether it was just created.
    pub fn for_config(
        state_dir: &Path,
        key_file: Option<&Path>,
    ) -> Result<(DeviceKey, bool), String> {
        match key_file {
            Some(p) => Ok((DeviceKey::load_file(p)?, false)),
            None => DeviceKey::load_or_create(state_dir),
        }
    }

    /// Make a new key at `path` (mode 0600), for `tentacle keygen`. It
    /// refuses to replace a file that is already there.
    pub fn create_new(path: &Path) -> Result<DeviceKey, String> {
        let dir = match path.parent() {
            Some(d) if !d.as_os_str().is_empty() => d,
            _ => Path::new("."),
        };
        let name = path
            .file_name()
            .ok_or_else(|| format!("device key {}: not a file path", path.display()))?
            .to_string_lossy()
            .into_owned();
        if std::fs::symlink_metadata(path).is_ok() {
            return Err(format!(
                "device key {} already exists; it is never replaced",
                path.display()
            ));
        }
        let doc = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
            .map_err(|_| "cannot generate the device key".to_string())?;
        // Write a private temporary file, then link it into place: the
        // link fails rather than replace a key that appeared meanwhile,
        // and a crash never leaves half a key.
        let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
        }
        use std::io::Write;
        let mut f = o
            .open(&tmp)
            .map_err(|e| format!("device key {}: {}", path.display(), e.kind()))?;
        // The mode given to open() is cut by the umask; set it on the open
        // file (fchmod) so a strict umask can't leave an unreadable key.
        #[cfg(unix)]
        let written = {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(std::fs::Permissions::from_mode(0o600))
        };
        #[cfg(not(unix))]
        let written = Ok(());
        let written = written
            .and_then(|()| f.write_all(doc.as_ref()))
            .and_then(|()| f.sync_all());
        drop(f);
        let linked = written.and_then(|()| std::fs::hard_link(&tmp, path));
        let _ = std::fs::remove_file(&tmp);
        linked.map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => format!(
                "device key {} already exists; it is never replaced",
                path.display()
            ),
            k => format!("device key {}: {k}", path.display()),
        })?;
        if let Ok(d) = std::fs::File::open(dir) {
            let _ = d.sync_all();
        }
        let pair = Ed25519KeyPair::from_pkcs8(doc.as_ref())
            .map_err(|_| "device key: bad key".to_string())?;
        Ok(DeviceKey { pair })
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

    /// The short fingerprint Kora lists a waiting key under and
    /// `flynnosd owner kora accept` takes: the first 16 hex of SHA-256
    /// over the public key (the same as Kora's `key_fingerprint`).
    pub fn fingerprint(&self) -> String {
        fingerprint(&self.public())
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

/// Why a key file could not be read.
enum ReadErr {
    /// There is no file.
    Missing,
    /// There is one, but it can't be used (the message says why).
    Bad(String),
}
use ReadErr::{Bad, Missing};

/// Read and parse a private key file without following a link. Others
/// must have no access to it; with `strict` (a fixed `key_file`) it must
/// also be owned by this user or root and be exactly 0600 or 0400.
fn read_private(path: &Path, strict: bool) -> Result<Ed25519KeyPair, ReadErr> {
    use std::io::Read;
    let shown = path.display();
    let mut o = std::fs::OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
    }
    let mut f = match o.open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(Missing),
        Err(e) => {
            // O_NOFOLLOW on a link fails with ELOOP.
            let link = std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
            return Err(Bad(if link {
                format!("device key {shown} is a symbolic link; it must be a regular file")
            } else {
                format!("device key {shown}: {}", e.kind())
            }));
        }
    };
    // Check the file that was opened, not the path again.
    let m = f
        .metadata()
        .map_err(|e| Bad(format!("device key {shown}: {}", e.kind())))?;
    if !m.is_file() {
        return Err(Bad(format!("device key {shown} is not a regular file")));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let mode = m.permissions().mode() & 0o7777;
        if strict {
            let me = crate::sys::euid();
            if m.uid() != me && m.uid() != 0 {
                return Err(Bad(format!(
                    "device key {shown} is owned by user {}; it must be owned by the user the \
                     Tentacle runs as ({me}) or root",
                    m.uid()
                )));
            }
            if mode != 0o600 && mode != 0o400 {
                return Err(Bad(format!(
                    "device key {shown} has mode {mode:04o}; it must be 0600 or 0400"
                )));
            }
        } else if mode & 0o077 != 0 {
            return Err(Bad(format!(
                "device key {shown} is readable or writable by others; fix it to 0600 or make a new key"
            )));
        }
    }
    #[cfg(not(unix))]
    let _ = strict;
    // A PKCS#8 ed25519 key is under 100 bytes; never read a huge file.
    let mut bytes = Vec::new();
    (&mut f)
        .take(4096)
        .read_to_end(&mut bytes)
        .map_err(|e| Bad(format!("device key {shown}: {}", e.kind())))?;
    Ed25519KeyPair::from_pkcs8(&bytes)
        .map_err(|_| Bad(format!("device key file {shown} is not a valid key")))
}

/// The short fingerprint of a public key: the first 16 hex of SHA-256.
pub fn fingerprint(public: &[u8; 32]) -> String {
    let d = ring::digest::digest(&ring::digest::SHA256, public);
    hex(&d.as_ref()[..8])
}

/// Check an ed25519 signature.
pub fn verify(public: &[u8; 32], msg: &[u8], sig: &[u8]) -> bool {
    UnparsedPublicKey::new(&ED25519, public)
        .verify(msg, sig)
        .is_ok()
}
