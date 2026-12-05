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

/// Blobs under `<root>/blobs/ab/cd/<hex>`, temp files under `<root>/tmp`.
/// Blob files are never modified after the rename; they are made read-only.
#[derive(Debug)]
pub struct BlobStore {
    root: PathBuf,
    max_file: u64,
    max_total: u64,
    total: Mutex<u64>,
}

impl BlobStore {
    /// Open (creating directories), delete stale temp files from a crash, and
    /// total up the stored bytes.
    pub fn open(root: impl AsRef<Path>, max_file: u64, max_total: u64) -> Result<BlobStore> {
        let root = root.as_ref().to_path_buf();
        fs::create_dir_all(root.join("blobs"))?;
        fs::create_dir_all(root.join("tmp"))?;
        for e in fs::read_dir(root.join("tmp"))? {
            // Anything in tmp/ is an unfinished write: nothing references it.
            let _ = fs::remove_file(e?.path());
        }
        let store = BlobStore {
            root,
            max_file,
            max_total,
            total: Mutex::new(0),
        };
        let mut sum = 0;
        for id in store.list()? {
            sum += fs::metadata(store.path_of(&id))?.len();
        }
        *store.total.lock().unwrap() = sum;
        Ok(store)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Bytes of all stored blobs.
    pub fn total_bytes(&self) -> u64 {
        *self.total.lock().unwrap()
    }

    pub(crate) fn path_of(&self, id: &BlobId) -> PathBuf {
        let h = id.hex();
        self.root
            .join("blobs")
            .join(&h[0..2])
            .join(&h[2..4])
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
    pub fn put(&self, mut src: impl Read) -> Result<PutOutcome> {
        let tmp_path = self.root.join("tmp").join(format!(
            "{}-{}-{}",
            std::process::id(),
            TMP_COUNTER.fetch_add(1, Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.subsec_nanos())
                .unwrap_or(0)
        ));
        let result = self.put_inner(&mut src, &tmp_path);
        if result.is_err() {
            let _ = fs::remove_file(&tmp_path);
        }
        result
    }

    fn put_inner(&self, src: &mut dyn Read, tmp_path: &Path) -> Result<PutOutcome> {
        let mut tmp = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(tmp_path)?;
        let mut hasher = Sha256::new();
        let mut head = Vec::with_capacity(HEAD_LEN);
        let mut buf = vec![0u8; 64 * 1024];
        let mut size: u64 = 0;
        let room_total = self.max_total.saturating_sub(self.total_bytes());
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
        let dest = self.path_of(&id);
        if dest.is_file() {
            // Dedup: the bytes are already here (costs no space, so the total
            // limit does not apply). Drop our copy.
            drop(tmp);
            fs::remove_file(tmp_path)?;
            return Ok(PutOutcome {
                id,
                size,
                newly_stored: false,
                head,
            });
        }
        if size > room_total {
            return Err(Error::StoreFull {
                limit: self.max_total,
            });
        }
        tmp.sync_all()?;
        let mut perm = tmp.metadata()?.permissions();
        perm.set_readonly(true);
        tmp.set_permissions(perm)?;
        drop(tmp);

        let dir = dest.parent().expect("blob path has a parent");
        let shard = dir.parent().expect("blob path has a shard parent");
        let blobs = shard.parent().expect("blob path has a blobs parent");
        let mut to_sync: Vec<&Path> = Vec::new();
        if !shard.is_dir() {
            fs::create_dir_all(shard)?;
            to_sync.push(blobs);
        }
        if !dir.is_dir() {
            fs::create_dir_all(dir)?;
            to_sync.push(shard);
        }
        fs::rename(tmp_path, &dest)?;
        sync_dir(dir)?;
        for d in to_sync {
            sync_dir(d)?;
        }
        *self.total.lock().unwrap() += size;
        Ok(PutOutcome {
            id,
            size,
            newly_stored: true,
            head,
        })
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
        for a in read_dirs(&self.root.join("blobs"))? {
            for b in read_dirs(&a)? {
                for e in fs::read_dir(&b)? {
                    let e = e?;
                    if let Some(id) = e.file_name().to_str().and_then(BlobId::from_hex) {
                        out.push(id);
                    }
                }
            }
        }
        out.sort();
        Ok(out)
    }

    /// Remove a blob. Used by GC and "forget"; callers decide when that is safe.
    pub(crate) fn delete(&self, id: &BlobId) -> Result<()> {
        let p = self.path_of(id);
        let size = match fs::metadata(&p) {
            Ok(m) => m.len(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        // Read-only files can still be unlinked on unix; on other systems
        // make it writable first.
        let mut perm = fs::metadata(&p)?.permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(false);
        let _ = fs::set_permissions(&p, perm);
        fs::remove_file(&p)?;
        if let Some(dir) = p.parent() {
            sync_dir(dir)?;
        }
        let mut t = self.total.lock().unwrap();
        *t = t.saturating_sub(size);
        Ok(())
    }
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
