//! Used nonces, so a replayed order is refused.
//!
//! * [`NonceStore::open`] first takes an exclusive `flock` on
//!   `<dir>/nonces.lock` and holds it for the store's whole life, so the
//!   load, the claim, the save **and the run** of one order never overlap
//!   with another `tentacle-act`: two copies of one order cannot both run,
//!   and no save is lost to a last-writer-wins rename.
//! * Each nonce is kept until its order would have expired anyway.
//! * Saving writes a fresh temporary file (unique name, `create_new`,
//!   `O_NOFOLLOW`, 0600), fsyncs it, renames it over the store and fsyncs
//!   the directory, all before any action runs.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Most nonces kept; the oldest-expiring go first past this.
pub const MAX_NONCES: usize = 10_000;
/// The lock file's name, next to the store.
pub const LOCK_FILE: &str = "nonces.lock";

/// The nonce store.
#[derive(Debug, Default)]
pub struct NonceStore {
    path: Option<PathBuf>,
    /// nonce -> expires_ms
    seen: BTreeMap<String, i64>,
    /// Held (locked) for as long as the store lives.
    lock: Option<File>,
}

#[cfg(unix)]
fn nofollow(o: &mut std::fs::OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt;
    o.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .mode(0o600);
}

#[cfg(not(unix))]
fn nofollow(_o: &mut std::fs::OpenOptions) {}

impl NonceStore {
    /// A store kept only in memory (tests, dry runs).
    pub fn in_memory() -> NonceStore {
        NonceStore::default()
    }

    /// Lock, then load the store at `path`. Blocks while another
    /// `tentacle-act` holds the lock. A missing file is an empty store; a
    /// file that does not parse is an error (refusing is safer than
    /// forgetting).
    pub fn open(path: PathBuf) -> Result<NonceStore, String> {
        let dir = path
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .ok_or("nonce file has no directory")?;
        let mut o = std::fs::OpenOptions::new();
        o.read(true).write(true).create(true).truncate(false);
        nofollow(&mut o);
        let lock = o
            .open(dir.join(LOCK_FILE))
            .map_err(|e| format!("cannot open the nonce lock: {}", e.kind()))?;
        lock.lock()
            .map_err(|e| format!("cannot lock the nonce store: {}", e.kind()))?;
        let mut o = std::fs::OpenOptions::new();
        o.read(true);
        nofollow(&mut o);
        let seen = match o.open(&path) {
            Ok(f) => {
                let mut bytes = Vec::new();
                f.take(16 * 1024 * 1024)
                    .read_to_end(&mut bytes)
                    .map_err(|e| format!("cannot read the nonce file: {}", e.kind()))?;
                serde_json::from_slice::<BTreeMap<String, i64>>(&bytes)
                    .map_err(|_| "nonce file does not parse".to_string())?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(format!("cannot read the nonce file: {}", e.kind())),
        };
        Ok(NonceStore {
            path: Some(path),
            seen,
            lock: Some(lock),
        })
    }

    /// The old name for [`NonceStore::open`].
    pub fn load(path: PathBuf) -> Result<NonceStore, String> {
        NonceStore::open(path)
    }

    /// Has this nonce been used?
    pub fn seen(&self, nonce: &str) -> bool {
        self.seen.contains_key(nonce)
    }

    /// Record a nonce. `Ok(false)` when it was already used. Expired
    /// entries are dropped first; the store is saved before returning.
    pub fn claim(&mut self, nonce: &str, expires_ms: i64, now_ms: i64) -> Result<bool, String> {
        self.seen.retain(|_, exp| *exp >= now_ms);
        if self.seen.contains_key(nonce) {
            return Ok(false);
        }
        while self.seen.len() >= MAX_NONCES {
            let oldest = self
                .seen
                .iter()
                .min_by_key(|(_, exp)| **exp)
                .map(|(k, _)| k.clone());
            match oldest {
                Some(k) => {
                    self.seen.remove(&k);
                }
                None => break,
            }
        }
        self.seen.insert(nonce.to_string(), expires_ms);
        self.save()?;
        Ok(true)
    }

    fn save(&self) -> Result<(), String> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        debug_assert!(self.lock.is_some(), "a file-backed store is always locked");
        let bytes =
            serde_json::to_vec(&self.seen).map_err(|_| "cannot encode nonces".to_string())?;
        let dir = path.parent().unwrap_or(Path::new("/"));
        static N: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let tmp = dir.join(format!(
            ".nonces.{}.{}.{}.tmp",
            std::process::id(),
            nanos,
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        nofollow(&mut o);
        let mut f = o
            .open(&tmp)
            .map_err(|e| format!("cannot write the nonce file: {}", e.kind()))?;
        let written = f.write_all(&bytes).and_then(|()| f.sync_all());
        drop(f);
        if let Err(e) = written {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("cannot write the nonce file: {}", e.kind()));
        }
        if let Err(e) = std::fs::rename(&tmp, path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("cannot save the nonce file: {}", e.kind()));
        }
        // Make the rename itself durable.
        File::open(dir)
            .and_then(|d| d.sync_all())
            .map_err(|e| format!("cannot sync the nonce directory: {}", e.kind()))
    }
}
