//! Used nonces, so a replayed order is refused. Each nonce is kept until
//! its order would have expired anyway; the store is saved (write to a
//! temporary file, then rename) before any action runs.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;

/// Most nonces kept; the oldest-expiring go first past this.
pub const MAX_NONCES: usize = 10_000;

/// The nonce store.
#[derive(Debug, Default)]
pub struct NonceStore {
    path: Option<PathBuf>,
    /// nonce -> expires_ms
    seen: BTreeMap<String, i64>,
}

impl NonceStore {
    /// A store kept only in memory (tests, dry runs).
    pub fn in_memory() -> NonceStore {
        NonceStore::default()
    }

    /// Load the store at `path`. A missing file is an empty store; a file
    /// that does not parse is an error (refusing is safer than forgetting).
    pub fn load(path: PathBuf) -> Result<NonceStore, String> {
        let seen = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice::<BTreeMap<String, i64>>(&bytes)
                .map_err(|_| "nonce file does not parse".to_string())?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(format!("cannot read the nonce file: {}", e.kind())),
        };
        Ok(NonceStore {
            path: Some(path),
            seen,
        })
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
        let bytes =
            serde_json::to_vec(&self.seen).map_err(|_| "cannot encode nonces".to_string())?;
        let tmp = path.with_extension("tmp");
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts
            .open(&tmp)
            .map_err(|e| format!("cannot write the nonce file: {}", e.kind()))?;
        f.write_all(&bytes)
            .and_then(|()| f.sync_all())
            .map_err(|e| format!("cannot write the nonce file: {}", e.kind()))?;
        std::fs::rename(&tmp, path).map_err(|e| format!("cannot save the nonce file: {}", e.kind()))
    }
}
