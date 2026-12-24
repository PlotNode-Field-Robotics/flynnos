//! Content-addressed, write-once blob files.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use disc_sha256::Sha256;

use crate::error::{Error, Result};
use crate::id::BlobId;

/// How many leading bytes `put` keeps for media-type sniffing.
pub(crate) const HEAD_LEN: usize = 512;

/// Lock a mutex, ignoring poison. Every guarded value here is either a plain
/// counter or a cache of what is on disk, and each disk step is atomic, so a
/// panic in another thread cannot leave them half-updated in a way that
/// matters; refusing all later calls would be worse.
pub(crate) fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// What `put` learned about the bytes it stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PutOutcome {
    pub id: BlobId,
    pub size: u64,
    /// False when identical content was already stored (deduplicated).
    pub newly_stored: bool,
    /// The first bytes of the content (up to 512), for sniffing.
    pub head: Vec<u8>,
}

/// Blobs under `<root>/blobs/sha256/ab/<hex>`, temp files under `<root>/tmp`.
/// Blob files are never modified after the rename; they are made read-only.
///
/// `open` takes an exclusive lock on `<root>/LOCK` for the life of the value,
/// so two processes (or two opens) cannot use one store at once.
///
/// For the attachment store, use `AttachmentStore::put_blob` rather than
/// `put` here: it also refreshes the GC marker so a duplicate upload cannot
/// race a sweep.
#[derive(Debug)]
pub struct BlobStore {
    root: PathBuf,
    max_file: u64,
    max_total: u64,
    total: Mutex<u64>,
    /// Serialises "is it there / rename it in" against GC deletions.
    pub(crate) commit: Mutex<()>,
    _lock: File,
}

impl BlobStore {
    /// Open (creating directories), delete stale temp files from a crash, and
    /// total up the stored bytes.
    pub fn open(root: impl AsRef<Path>, max_file: u64, max_total: u64) -> Result<BlobStore> {
        let root = root.as_ref().to_path_buf();
        fs::create_dir_all(root.join("blobs").join("sha256"))?;
        fs::create_dir_all(root.join("tmp"))?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(root.join("LOCK"))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => return Err(Error::Locked),
            Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
        }
        clean_tmp_files(&root)?;
        for e in fs::read_dir(root.join("tmp"))? {
            // Anything in tmp/ is an unfinished write: nothing references it.
            let _ = fs::remove_file(e?.path());
        }
        let store = BlobStore {
            root,
            max_file,
            max_total,
            total: Mutex::new(0),
            commit: Mutex::new(()),
            _lock: lock,
        };
        store.recount()?;
        Ok(store)
    }

    /// Recompute the stored-bytes total from disk (cures any drift).
    pub(crate) fn recount(&self) -> Result<()> {
        let mut sum = 0;
        for id in self.list()? {
            sum += fs::metadata(self.path_of(&id))?.len();
        }
        *lock(&self.total) = sum;
        Ok(())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Bytes of all stored blobs.
    pub fn total_bytes(&self) -> u64 {
        *lock(&self.total)
    }

    /// Where blob `id` lives under a store rooted at `root`, for readers in
    /// other processes that must not take the store's lock. Open it without
    /// following links and check the bytes against the id.
    pub fn path_in(root: &Path, id: &BlobId) -> PathBuf {
        let h = id.hex();
        root.join("blobs").join("sha256").join(&h[0..2]).join(&h)
    }

    pub(crate) fn path_of(&self, id: &BlobId) -> PathBuf {
        let h = id.hex();
        self.root
            .join("blobs")
            .join("sha256")
            .join(&h[0..2])
            .join(&h)
    }

    pub fn contains(&self, id: &BlobId) -> bool {
        self.path_of(id).is_file()
    }

    /// Open a stored blob for reading (stream it; do not slurp big ones).
    pub fn open_blob(&self, id: &BlobId) -> Result<File> {
        File::open(self.path_of(id)).map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                Error::NotFound(id.to_string())
            } else {
                e.into()
            }
        })
    }

    /// Size on disk of a stored blob.
    pub fn size_of(&self, id: &BlobId) -> Result<u64> {
        Ok(self.open_blob(id)?.metadata()?.len())
    }

    /// Store everything `src` yields. Streams in 64 KiB chunks, so memory use
    /// does not depend on the file size. Refuses past the per-file limit (checked
    /// while streaming, so a huge input stops early) and, for new content, past
    /// the total limit.
    pub fn put(&self, src: impl Read) -> Result<PutOutcome> {
        self.put_then(src, |_| Ok(()))
    }

    /// Like `put`, and runs `after` while the commit lock is held, after the
    /// blob is in place (or found to be there already). GC deletions take the
    /// same lock, so whatever `after` does (such as refreshing a GC marker)
    /// cannot interleave with a sweep.
    pub(crate) fn put_then(
        &self,
        mut src: impl Read,
        after: impl FnOnce(&PutOutcome) -> Result<()>,
    ) -> Result<PutOutcome> {
        let tmp_path = self.root.join("tmp").join(format!(
            "{}-{}-{}",
            std::process::id(),
            TMP_COUNTER.fetch_add(1, Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.subsec_nanos())
                .unwrap_or(0)
        ));
        let result = self.put_inner(&mut src, &tmp_path, after);
        // On success the file was renamed away (or must go: dedup).
        let _ = fs::remove_file(&tmp_path);
        result
    }

    fn put_inner(
        &self,
        src: &mut dyn Read,
        tmp_path: &Path,
        after: impl FnOnce(&PutOutcome) -> Result<()>,
    ) -> Result<PutOutcome> {
        let mut tmp = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(tmp_path)?;
        let mut hasher = Sha256::new();
        let mut head = Vec::with_capacity(HEAD_LEN);
        let mut buf = vec![0u8; 64 * 1024];
        let mut size: u64 = 0;
        loop {
            let n = match src.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e.into()),
            };
            size += n as u64;
            if size > self.max_file {
                return Err(Error::FileTooLarge {
                    limit: self.max_file,
                });
            }
            if head.len() < HEAD_LEN {
                let take = (HEAD_LEN - head.len()).min(n);
                head.extend_from_slice(&buf[..take]);
            }
            hasher.update(&buf[..n]);
            tmp.write_all(&buf[..n])?;
        }
        let id = BlobId(hasher.finalize());
        tmp.sync_all()?;
        drop(tmp);
        let dest = self.path_of(&id);

        // Everything from here is one step as far as GC is concerned.
        let _g = lock(&self.commit);
        if dest.is_file() {
            // Dedup: the bytes are already here (costs no space, so the total
            // limit does not apply). Our copy is removed by the caller.
            let out = PutOutcome {
                id,
                size,
                newly_stored: false,
                head,
            };
            after(&out)?;
            return Ok(out);
        }
        // The quota is checked here, under the lock, against the live total.
        let mut total = lock(&self.total);
        if total.saturating_add(size) > self.max_total {
            return Err(Error::StoreFull {
                limit: self.max_total,
            });
        }
        make_read_only(tmp_path)?;
        let dir = dest.parent().expect("blob path has a parent");
        let algo = dir.parent().expect("blob path has an algorithm dir");
        let created = !dir.is_dir();
        if created {
            fs::create_dir_all(dir)?;
        }
        fs::rename(tmp_path, &dest)?;
        sync_dir(dir)?;
        if created {
            sync_dir(algo)?;
        }
        *total += size;
        drop(total);
        let out = PutOutcome {
            id,
            size,
            newly_stored: true,
            head,
        };
        after(&out)?;
        Ok(out)
    }

    /// Convenience for small in-memory data.
    pub fn put_bytes(&self, data: &[u8]) -> Result<PutOutcome> {
        self.put(data)
    }

    /// Re-hash a stored blob; false when the bytes no longer match the id.
    pub fn verify(&self, id: &BlobId) -> Result<bool> {
        let mut f = self.open_blob(id)?;
        let mut h = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
        }
        Ok(h.finalize() == id.0)
    }

    /// Every stored blob id (skips files that are not valid hex names).
    pub fn list(&self) -> Result<Vec<BlobId>> {
        let mut out = Vec::new();
        for a in read_dirs(&self.root.join("blobs").join("sha256"))? {
            for e in fs::read_dir(&a)? {
                let e = e?;
                if let Some(id) = e.file_name().to_str().and_then(BlobId::from_hex) {
                    out.push(id);
                }
            }
        }
        out.sort();
        Ok(out)
    }

    /// Delete the bytes of `id` for good and sync the directory, also when
    /// they are already gone (a crash may have come before the sync). The
    /// ledger must say the file is forgotten before this is called (F-103).
    pub fn forget(&self, id: &BlobId) -> Result<()> {
        let _g = lock(&self.commit);
        self.delete(id)?;
        if let Some(dir) = self.path_of(id).parent()
            && dir.is_dir()
        {
            sync_dir(dir)?;
        }
        Ok(())
    }

    /// Remove a blob. Used by GC and "forget"; callers decide when that is safe.
    pub(crate) fn delete(&self, id: &BlobId) -> Result<()> {
        let p = self.path_of(id);
        let size = match fs::metadata(&p) {
            Ok(m) => m.len(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        // Read-only files can be unlinked on unix; Windows needs them writable.
        #[cfg(windows)]
        {
            let mut perm = fs::metadata(&p)?.permissions();
            perm.set_readonly(false);
            let _ = fs::set_permissions(&p, perm);
        }
        fs::remove_file(&p)?;
        if let Some(dir) = p.parent() {
            sync_dir(dir)?;
        }
        let mut t = lock(&self.total);
        *t = t.saturating_sub(size);
        Ok(())
    }
}

fn make_read_only(p: &Path) -> io::Result<()> {
    let mut perm = fs::metadata(p)?.permissions();
    perm.set_readonly(true);
    fs::set_permissions(p, perm)
}

/// Remove leftovers of interrupted writes: everything in `tmp/`, and the
/// `.tmp` files `write_atomic` leaves next to its target (root, `gc/`,
/// `records/`).
pub(crate) fn clean_tmp_files(root: &Path) -> io::Result<()> {
    for dir in [root.to_path_buf(), root.join("gc"), root.join("records")] {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let n = e.file_name();
            let n = n.to_string_lossy();
            if n.starts_with('.') && n.ends_with(".tmp") && e.path().is_file() {
                let _ = fs::remove_file(e.path());
            }
        }
    }
    Ok(())
}

fn read_dirs(p: &Path) -> Result<Vec<PathBuf>> {
    let mut v = Vec::new();
    for e in fs::read_dir(p)? {
        let e = e?;
        if e.file_type()?.is_dir() {
            v.push(e.path());
        }
    }
    Ok(v)
}

/// fsync a directory so a rename or unlink inside it is durable.
pub(crate) fn sync_dir(p: &Path) -> io::Result<()> {
    File::open(p)?.sync_all()
}

/// Write `data` to `path` atomically: temp file in the same directory, fsync,
/// rename, directory fsync. For small metadata files.
pub(crate) fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    let dir = path.parent().expect("path has a parent");
    let tmp = dir.join(format!(
        ".{}.{}.tmp",
        std::process::id(),
        TMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let r = (|| {
        let mut f = File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)?;
        sync_dir(dir)
    })();
    if r.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    r
}
