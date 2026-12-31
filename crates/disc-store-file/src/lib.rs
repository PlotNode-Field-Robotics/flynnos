//! DISC storage behind the core's [`disc::Store`] trait .
//!
//! The store keeps opaque byte records in order. A record's number (`seq`) is
//! its position: the first record ever appended is 0, then 1, with no gaps.
//! The store never looks inside a record, so it stays kind-agnostic like DISC.
//! Records go in as an all-or-nothing batch (DISC's batch plus its seal), so a
//! crash can lose a whole batch but never keep half of one.
//!
//! Two stores implement the trait here: [`MemStore`] (tests, no disk) and
//! [`FileStore`] (one append-only file). A SQLite store may follow later
//! and would implement the same trait; nothing in the trait is file-shaped.
//!
//! Both implement the core's byte-level [`disc::Store`] (`len`, `read`,
//! `append_batch`, `sync`) with `Error = StoreError`.
//!
//! # File format (version 1, all integers big-endian)
//!
//! ```text
//! file  = magic frame*
//! magic = "DISCSEG1"                           8 bytes
//! frame = count u32 | body_len u32 | crc u32 | body
//! body  = ( len u32 | record bytes )*count
//! ```
//!
//! `crc` is CRC-32 (IEEE) over `count || body_len || body`. A frame is one
//! batch and is written with a single `write` call.
//!
//! # Sync policy
//!
//! [`SyncPolicy::Always`] (the default, [`SyncPolicy::default`]) calls
//! `fdatasync` after every batch, so a batch that `append_batch` reported as
//! written survives a power cut. [`SyncPolicy::Batched`] trades a bounded
//! window of loss for speed: it syncs once `max_batches` calls of
//! `append_batch` (frames) have been written since the last sync, or when the
//! oldest unsynced frame is `max_delay` old, whichever comes first (checked on
//! each write: there is no background thread, so an idle store keeps its last
//! frames unsynced until the next write, an explicit [`Store::sync`], drop
//! (best effort), or the next [`FileStore::open`] of the file, which syncs what
//! it finds). A frame is one `append_batch` call, and `disc::persist_new` can
//! put several DISC batches (each with its own seal) in one call, so the loss
//! bound is in frames, not in DISC batches. A power cut may lose at most the
//! unsynced frames, see [`FileStore::pending_batches`]; the loss is always a
//! suffix of whole frames or a torn tail, which recovery handles, because
//! the file is only appended to. Caveat: some file systems may write later
//! pages before earlier ones; then a power cut can leave damage that is not a
//! clean tail, and open reports it as [`StoreError::Corrupt`] instead of
//! guessing. Use `Always` when that risk is not acceptable.
//!
//! A failed `fdatasync` (under any policy, also from [`Store::sync`]) poisons
//! the store: after a failed sync the kernel may have dropped the dirty pages,
//! so a retry that succeeds proves nothing. Frames written but not confirmed
//! durable stay in the file; under `Batched` that can include earlier frames
//! whose `append_batch` already returned `Ok`. Reopen, read `len`, and bring
//! the store back in step with the ledger by `disc::persist_new`. Caveat on
//! Linux: after an `fsync` failure, a reopen can read stale page cache that is
//! not on disk, so reconciling against what the reopened file shows can be
//! wrong. The only truly safe recovery is to rewrite the ledger into a new
//! file, or to treat the store as failed.
//! [`SyncPolicy::Manual`] never syncs by itself: the caller decides when
//! with [`Store::sync`]; a power cut may then lose the newest batches (and
//! leave a torn tail, see below). Creating a new file also syncs its parent
//! directory so the file itself survives. Data safety is only as good as the
//! disk honouring `fdatasync`.
//!
//! # Torn writes
//!
//! On open the whole file is scanned frame by frame. A frame at the end of
//! the file that is incomplete, or whose CRC is wrong, is a torn tail (a
//! crash during a write). It is never half-read: [`Recovery::Refuse`] fails
//! with [`StoreError::TornTail`] and leaves the file alone;
//! [`Recovery::TruncateTornTail`] cuts the file back to the last whole frame.
//! A bad frame with more data after it is [`StoreError::Corrupt`]: that is
//! damage, not a torn write, and it is never repaired automatically. That
//! includes a damaged length field that makes a middle frame seem to run to or
//! past the end of the file: the bytes after its start are searched, and one
//! whole valid frame among them means `Corrupt`, not a torn tail. Caveat
//! for truncation: any damage to the very last frame (its length field, or a
//! bad CRC on an otherwise whole frame) looks like a torn tail, so truncating
//! drops that whole frame, a batch that may have been written fully; use
//! `Refuse` and look first when that matters.
//!
//! One writer at a time: there is no file lock here (the kernel's single writer holds the lock).

#![forbid(unsafe_code)]

use disc::{PayloadSource, Store};
use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{Duration, Instant};

const MAGIC: [u8; 8] = *b"DISCSEG1";
const FRAME_HEADER: u64 = 12;

/// Errors from a [`Store`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreError {
    /// The operating system refused (text of the I/O error).
    Io(String),
    /// The file does not start with the DISC segment magic.
    BadMagic,
    /// The last frame is incomplete or fails its CRC: `valid_len` bytes at the
    /// front are whole frames, the file is `file_len` bytes long.
    TornTail { valid_len: u64, file_len: u64 },
    /// A frame that is not the last one is damaged, at this byte offset.
    Corrupt { offset: u64 },
    /// A batch of zero records.
    EmptyBatch,
    /// A record or batch is too big for the u32 length fields.
    TooLarge,
    /// An earlier write failed; reopen the store to recover.
    Poisoned,
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Io(e) => write!(f, "i/o error: {e}"),
            StoreError::BadMagic => write!(f, "not a DISC segment file (bad magic)"),
            StoreError::TornTail {
                valid_len,
                file_len,
            } => write!(
                f,
                "torn tail: {valid_len} bytes are whole frames, file is {file_len} bytes"
            ),
            StoreError::Corrupt { offset } => write!(f, "corrupt frame at byte {offset}"),
            StoreError::EmptyBatch => write!(f, "a batch needs at least one record"),
            StoreError::TooLarge => write!(f, "record or batch too large"),
            StoreError::Poisoned => write!(f, "an earlier write failed; reopen the store"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<io::Error> for StoreError {
    fn from(e: io::Error) -> StoreError {
        StoreError::Io(e.to_string())
    }
}

/// An in-memory [`Store`] for tests. It has a payload source like
/// [`FileStore`], so a state over it releases its payloads as the server's
/// does: code that reads `records()[..].payload` fails here too (FT-1913).
#[derive(Debug, Default)]
pub struct MemStore {
    records: Arc<RwLock<Vec<Vec<u8>>>>,
}

/// A clone is its own store, not a second handle on this one.
impl Clone for MemStore {
    fn clone(&self) -> MemStore {
        MemStore {
            records: Arc::new(RwLock::new(read_mem(&self.records).clone())),
        }
    }
}

struct MemReader(Arc<RwLock<Vec<Vec<u8>>>>);

impl PayloadSource for MemReader {
    fn record_bytes(&self, seq: u64) -> Option<Vec<u8>> {
        read_mem(&self.0).get(usize::try_from(seq).ok()?).cloned()
    }

    fn durable_len(&self) -> u64 {
        read_mem(&self.0).len() as u64
    }
}

// An append cannot leave the list half-changed, so a poisoned lock still reads.
fn read_mem(r: &RwLock<Vec<Vec<u8>>>) -> RwLockReadGuard<'_, Vec<Vec<u8>>> {
    r.read().unwrap_or_else(PoisonError::into_inner)
}

impl MemStore {
    /// An empty store.
    pub fn new() -> MemStore {
        MemStore::default()
    }
}

impl Store for MemStore {
    type Error = StoreError;

    fn append_batch(&mut self, records: &[Vec<u8>]) -> Result<(), StoreError> {
        if records.is_empty() {
            return Err(StoreError::EmptyBatch);
        }
        self.records
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .extend(records.iter().cloned());
        Ok(())
    }

    fn read(&self, seq: u64) -> Result<Option<Vec<u8>>, StoreError> {
        Ok(usize::try_from(seq)
            .ok()
            .and_then(|i| read_mem(&self.records).get(i).cloned()))
    }

    fn len(&self) -> Result<u64, StoreError> {
        Ok(read_mem(&self.records).len() as u64)
    }

    fn sync(&mut self) -> Result<(), StoreError> {
        Ok(())
    }

    fn payload_source(&self) -> Option<Arc<dyn PayloadSource>> {
        Some(Arc::new(MemReader(Arc::clone(&self.records))))
    }
}

/// When [`FileStore`] syncs to disk by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SyncPolicy {
    /// `fdatasync` after every batch. The safe default.
    #[default]
    Always,
    /// `fdatasync` once `max_batches` batches (at least 1) are unsynced, or the
    /// oldest unsynced batch is at least `max_delay` old. At most that many
    /// whole batches can be lost to a power cut.
    Batched {
        max_batches: u32,
        max_delay: Duration,
    },
    /// Only when the caller calls [`Store::sync`].
    Manual,
}

/// What [`FileStore::open`] does with a torn tail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recovery {
    /// Fail with [`StoreError::TornTail`] and leave the file untouched.
    Refuse,
    /// Cut the file back to the last whole frame.
    TruncateTornTail,
}

#[derive(Debug, Default)]
struct Index {
    /// `(byte offset, length)` of every record's bytes in the file.
    spans: Vec<(u64, u32)>,
    /// How many of them are known to be synced.
    durable: usize,
}

/// Reads records by position (`pread`), so it moves no cursor and any number
/// of readers can run beside the writer. It keeps the file open, not its path.
#[cfg(unix)]
struct Reader {
    file: File,
    index: Arc<RwLock<Index>>,
}

#[cfg(unix)]
impl PayloadSource for Reader {
    fn record_bytes(&self, seq: u64) -> Option<Vec<u8>> {
        use std::os::unix::fs::FileExt;
        let i = usize::try_from(seq).ok()?;
        let (offset, len) = *read_index(&self.index).spans.get(i)?;
        // the length was inside the file when it was indexed
        let mut buf = vec![0u8; len as usize];
        self.file.read_exact_at(&mut buf, offset).ok()?;
        Some(buf)
    }

    fn durable_len(&self) -> u64 {
        read_index(&self.index).durable as u64
    }
}

// A panic cannot leave the index half-changed, so a poisoned lock still reads.
fn read_index(i: &RwLock<Index>) -> RwLockReadGuard<'_, Index> {
    i.read().unwrap_or_else(PoisonError::into_inner)
}

fn write_index(i: &RwLock<Index>) -> RwLockWriteGuard<'_, Index> {
    i.write().unwrap_or_else(PoisonError::into_inner)
}

/// An append-only segment file (format in the crate docs).
#[derive(Debug)]
pub struct FileStore {
    file: File,
    policy: SyncPolicy,
    /// Where every record lies, shared with the payload readers.
    index: Arc<RwLock<Index>>,
    /// Length of the file: the end of the last whole frame.
    end: u64,
    poisoned: bool,
    /// Batches written since the last sync.
    pending: u32,
    /// When the oldest of those was written.
    pending_since: Option<Instant>,
}

impl FileStore {
    /// Open `path`, creating it (with its header) when it does not exist, and
    /// scan it. See the crate docs for torn-tail handling.
    pub fn open(
        path: &Path,
        policy: SyncPolicy,
        recovery: Recovery,
    ) -> Result<FileStore, StoreError> {
        let existed = path.exists();
        let file = OpenOptions::new()
            .read(true)
            .append(true)
            .create(true)
            .open(path)?;
        let file_len = file.metadata()?.len();
        let mut store = FileStore {
            file,
            policy,
            index: Arc::default(),
            end: 0,
            poisoned: false,
            pending: 0,
            pending_since: None,
        };
        if file_len == 0 {
            store.write_header()?;
            if !existed {
                sync_parent(path)?;
            }
            return Ok(store);
        }
        match store.scan(file_len) {
            Ok(()) => {
                // Whatever an earlier run left unsynced is made durable now.
                store.file.sync_all()?;
                store.mark_durable();
                Ok(store)
            }
            Err(StoreError::TornTail {
                valid_len,
                file_len,
            }) => {
                if recovery == Recovery::Refuse {
                    return Err(StoreError::TornTail {
                        valid_len,
                        file_len,
                    });
                }
                store.file.set_len(valid_len)?;
                store.end = valid_len;
                if valid_len == 0 {
                    store.write_header()?;
                } else {
                    store.file.sync_all()?;
                }
                store.mark_durable();
                Ok(store)
            }
            Err(e) => Err(e),
        }
    }

    /// Open an existing file for reading only: no create, no header write, no
    /// truncation, no sync, so it works on a read-only file or file system
    /// (a verifier, a backup check). The whole file is scanned as in
    /// [`FileStore::open`] with [`Recovery::Refuse`]; a missing file is an
    /// I/O error and a zero-length one is [`StoreError::TornTail`] (never
    /// "empty, fine"). The returned store only reads: appends fail.
    pub fn open_read_only(path: &Path) -> Result<FileStore, StoreError> {
        let file = OpenOptions::new().read(true).open(path)?;
        let file_len = file.metadata()?.len();
        let mut store = FileStore {
            file,
            policy: SyncPolicy::Manual,
            index: Arc::default(),
            end: 0,
            poisoned: true,
            pending: 0,
            pending_since: None,
        };
        store.scan(file_len)?;
        Ok(store)
    }

    /// [`FileStore::open_read_only`], but a torn tail is left in the file and
    /// ignored: the store reads the whole frames before it. For starting on a
    /// full disk, where the tail cannot be copied aside and cut. A file torn
    /// before its header is still [`StoreError::TornTail`].
    pub fn open_read_only_before_torn_tail(path: &Path) -> Result<FileStore, StoreError> {
        let file = OpenOptions::new().read(true).open(path)?;
        let file_len = file.metadata()?.len();
        let mut store = FileStore {
            file,
            policy: SyncPolicy::Manual,
            index: Arc::default(),
            end: 0,
            poisoned: true,
            pending: 0,
            pending_since: None,
        };
        match store.scan(file_len) {
            Err(StoreError::TornTail { .. }) if store.end > 0 => Ok(store),
            other => other.map(|()| store),
        }
    }

    /// The sync policy in force.
    pub fn policy(&self) -> SyncPolicy {
        self.policy
    }

    /// Change the sync policy. Batches already written stay pending until the
    /// new policy (or [`Store::sync`]) syncs them.
    pub fn set_policy(&mut self, policy: SyncPolicy) {
        self.policy = policy;
    }

    /// Frames (`append_batch` calls) written but not yet confirmed synced: 0
    /// right after a successful sync, and not reset by a failed one.
    pub fn pending_batches(&self) -> u32 {
        self.pending
    }

    fn sync_now(&mut self) -> io::Result<()> {
        if let Err(e) = self.file.sync_data() {
            self.poisoned = true;
            return Err(e);
        }
        self.pending = 0;
        self.pending_since = None;
        Ok(())
    }

    /// Every indexed record is on stable storage (call right after a sync).
    fn mark_durable(&self) {
        let mut i = write_index(&self.index);
        i.durable = i.spans.len();
    }

    /// Does the policy want a sync now, after one more batch was written?
    fn due(&self) -> bool {
        match self.policy {
            SyncPolicy::Always => true,
            SyncPolicy::Manual => false,
            SyncPolicy::Batched {
                max_batches,
                max_delay,
            } => {
                self.pending >= max_batches.max(1)
                    || self.pending_since.is_some_and(|t| t.elapsed() >= max_delay)
            }
        }
    }

    fn write_frame(&mut self, frame: &[u8]) -> io::Result<()> {
        #[cfg(test)]
        if let Some(n) = hook::take_full_disk() {
            self.file.write_all(&frame[..n.min(frame.len())])?;
            return Err(io::ErrorKind::StorageFull.into());
        }
        self.file.write_all(frame)
    }

    fn write_header(&mut self) -> Result<(), StoreError> {
        self.file.write_all(&MAGIC)?;
        self.file.sync_all()?;
        self.end = MAGIC.len() as u64;
        Ok(())
    }

    /// Read every frame, filling `index` and `end` frame by frame, so after a
    /// torn-tail error they describe exactly the whole frames before it.
    fn scan(&mut self, file_len: u64) -> Result<(), StoreError> {
        let mut r = BufReader::new(&self.file);
        r.seek(SeekFrom::Start(0))?;
        let mut magic = [0u8; 8];
        let have = file_len.min(8) as usize;
        r.read_exact(&mut magic[..have])?;
        if magic[..have] != MAGIC[..have] {
            return Err(StoreError::BadMagic);
        }
        if file_len < 8 {
            return Err(StoreError::TornTail {
                valid_len: 0,
                file_len,
            });
        }
        write_index(&self.index).spans.clear();
        self.end = 8;
        let mut pos = 8u64;
        while pos < file_len {
            let torn = StoreError::TornTail {
                valid_len: pos,
                file_len,
            };
            if file_len - pos < FRAME_HEADER {
                // Too short for a header, so no whole frame can follow either.
                return Err(torn);
            }
            let mut head = [0u8; 12];
            r.read_exact(&mut head)?;
            let count = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
            let body_len = u32::from_be_bytes([head[4], head[5], head[6], head[7]]);
            let crc = u32::from_be_bytes([head[8], head[9], head[10], head[11]]);
            let frame_end = pos + FRAME_HEADER + u64::from(body_len);
            if frame_end > file_len {
                return Err(if whole_frame_after(&mut r, pos, file_len)? {
                    StoreError::Corrupt { offset: pos }
                } else {
                    torn
                });
            }
            let mut body = vec![0u8; body_len as usize];
            r.read_exact(&mut body)?;
            if frame_crc(count, body_len, &body) != crc {
                return Err(
                    if frame_end == file_len && !whole_frame_after(&mut r, pos, file_len)? {
                        torn
                    } else {
                        StoreError::Corrupt { offset: pos }
                    },
                );
            }
            let corrupt = StoreError::Corrupt { offset: pos };
            if count == 0 {
                return Err(corrupt);
            }
            let mut at = 0usize;
            for _ in 0..count {
                let Some(len_bytes) = body.get(at..at + 4) else {
                    return Err(corrupt);
                };
                let len =
                    u32::from_be_bytes([len_bytes[0], len_bytes[1], len_bytes[2], len_bytes[3]]);
                let start = at + 4;
                let Some(stop) = start.checked_add(len as usize) else {
                    return Err(corrupt);
                };
                if stop > body.len() {
                    return Err(corrupt);
                }
                write_index(&self.index)
                    .spans
                    .push((pos + FRAME_HEADER + start as u64, len));
                at = stop;
            }
            if at != body.len() {
                return Err(corrupt);
            }
            pos = frame_end;
            self.end = pos;
        }
        Ok(())
    }
}

impl Store for FileStore {
    type Error = StoreError;

    fn append_batch(&mut self, records: &[Vec<u8>]) -> Result<(), StoreError> {
        if self.poisoned {
            return Err(StoreError::Poisoned);
        }
        if records.is_empty() {
            return Err(StoreError::EmptyBatch);
        }
        let count = u32::try_from(records.len()).map_err(|_| StoreError::TooLarge)?;
        let mut body = Vec::new();
        let mut spans = Vec::with_capacity(records.len());
        for r in records {
            let len = u32::try_from(r.len()).map_err(|_| StoreError::TooLarge)?;
            body.extend_from_slice(&len.to_be_bytes());
            spans.push((body.len() as u64, len));
            body.extend_from_slice(r);
        }
        let body_len = u32::try_from(body.len()).map_err(|_| StoreError::TooLarge)?;
        let mut frame = Vec::with_capacity(12 + body.len());
        frame.extend_from_slice(&count.to_be_bytes());
        frame.extend_from_slice(&body_len.to_be_bytes());
        frame.extend_from_slice(&frame_crc(count, body_len, &body).to_be_bytes());
        frame.extend_from_slice(&body);

        if let Err(e) = self.write_frame(&frame) {
            self.poisoned = true;
            // Cut our own unfinished, never acknowledged write off again, so
            // the next start has no torn tail to copy aside (on a full disk
            // it could not). If this fails too, the next open finds the tail.
            let _ = self
                .file
                .set_len(self.end)
                .and_then(|()| self.file.sync_data());
            return Err(e.into());
        }
        let written = {
            self.pending = self.pending.saturating_add(1);
            self.pending_since.get_or_insert_with(Instant::now);
            if self.due() { self.sync_now() } else { Ok(()) }
        };
        if let Err(e) = written {
            // The frame is whole in the file but not known to be durable.
            self.poisoned = true;
            return Err(e.into());
        }
        let base = self.end + FRAME_HEADER;
        write_index(&self.index)
            .spans
            .extend(spans.into_iter().map(|(off, len)| (base + off, len)));
        self.end += frame.len() as u64;
        // nothing pending: the sync above covered this frame
        if self.pending == 0 {
            self.mark_durable();
        }
        Ok(())
    }

    fn read(&self, seq: u64) -> Result<Option<Vec<u8>>, StoreError> {
        let span = usize::try_from(seq)
            .ok()
            .and_then(|i| read_index(&self.index).spans.get(i).copied());
        let Some((offset, len)) = span else {
            return Ok(None);
        };
        let mut f = &self.file;
        f.seek(SeekFrom::Start(offset))?;
        let mut buf = vec![0u8; len as usize];
        f.read_exact(&mut buf)?;
        Ok(Some(buf))
    }

    fn len(&self) -> Result<u64, StoreError> {
        Ok(read_index(&self.index).spans.len() as u64)
    }

    fn sync(&mut self) -> Result<(), StoreError> {
        if self.poisoned {
            return Err(StoreError::Poisoned);
        }
        self.sync_now()?;
        self.mark_durable();
        Ok(())
    }

    #[cfg(unix)]
    fn payload_source(&self) -> Option<Arc<dyn PayloadSource>> {
        // no handle to spare: the payloads stay in memory
        let file = self.file.try_clone().ok()?;
        Some(Arc::new(Reader {
            file,
            index: Arc::clone(&self.index),
        }))
    }
}

impl Drop for FileStore {
    /// Best effort: do not leave batches unsynced just because the store went
    /// away. Errors cannot be reported from here; call [`Store::sync`] first
    /// when they matter.
    fn drop(&mut self) {
        if self.pending > 0 && !self.poisoned {
            #[cfg(test)]
            hook::record(hook::Event::DropSync);
            let _ = self.file.sync_data();
        }
    }
}

/// Sync the directory that holds `path`, so a new file's entry is durable.
/// Platforms that cannot open a directory skip this.
fn sync_parent(path: &Path) -> Result<(), StoreError> {
    let dir = parent_dir(path);
    #[cfg(test)]
    hook::record(hook::Event::SyncDir(dir.to_path_buf()));
    if let Ok(d) = File::open(dir) {
        d.sync_all()?;
    }
    Ok(())
}

/// The directory to sync for `path`: its parent, or `.` for a bare file name.
fn parent_dir(path: &Path) -> &Path {
    match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    }
}

/// Test seam: what the OS cannot show a test (a directory fsync, the sync on
/// drop) is recorded per thread, so tests can see that it was asked for. No
/// effect outside `cfg(test)`.
#[cfg(test)]
mod hook {
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::vec::Vec;

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub(crate) enum Event {
        SyncDir(PathBuf),
        DropSync,
    }

    std::thread_local! {
        static EVENTS: RefCell<Vec<Event>> = const { RefCell::new(Vec::new()) };
    }

    std::thread_local! {
        static FULL_DISK: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    }

    /// Make this thread's next frame write stop after `n` bytes, as a full
    /// disk does.
    pub(crate) fn full_disk_after(n: usize) {
        FULL_DISK.set(Some(n));
    }

    pub(crate) fn take_full_disk() -> Option<usize> {
        FULL_DISK.take()
    }

    pub(crate) fn record(e: Event) {
        EVENTS.with(|v| v.borrow_mut().push(e));
    }

    /// Everything recorded on this thread since the last call.
    pub(crate) fn take() -> Vec<Event> {
        EVENTS.with(|v| std::mem::take(&mut *v.borrow_mut()))
    }
}

/// Is there a whole, valid frame anywhere after the start of the bad frame at
/// `pos`? Then the bad frame was not the last write: its length is damaged and
/// good history follows it. Runs only on the way to a torn-tail error.
///
/// One frame is enough; the frames are not required to chain up to the end of
/// the file, because a crash can tear the last frame of a file whose middle is
/// already damaged, and that file must not be cut either. A false alarm needs
/// bytes inside a really torn frame that have a sane shape and also match a
/// 32-bit CRC: about one in four billion per offset that gets as far as the
/// CRC, unless a record itself holds a copy of a frame. It is acceptable
/// because it only makes open refuse a file that a person can then look at; it
/// never loses data.
fn whole_frame_after(
    r: &mut BufReader<&File>,
    pos: u64,
    file_len: u64,
) -> Result<bool, StoreError> {
    let from = pos + 1;
    r.seek(SeekFrom::Start(from))?;
    let mut rest = Vec::new();
    r.take(file_len - from).read_to_end(&mut rest)?;
    Ok((0..rest.len()).any(|at| starts_with_whole_frame(&rest[at..])))
}

/// Do these bytes start with a whole frame: a header, a body that fits and is
/// exactly `count` (at least one) records, and the right CRC? The shape is
/// checked first: it fails within a few bytes for nearly every wrong offset,
/// so the CRC is seldom computed.
fn starts_with_whole_frame(bytes: &[u8]) -> bool {
    let word = |b: &[u8], at: usize| -> Option<u32> {
        let w = b.get(at..)?.first_chunk::<4>()?;
        Some(u32::from_be_bytes(*w))
    };
    let (Some(count), Some(body_len), Some(crc)) = (word(bytes, 0), word(bytes, 4), word(bytes, 8))
    else {
        return false;
    };
    let after_header = &bytes[FRAME_HEADER as usize..];
    let Some(body) = after_header.get(..body_len as usize) else {
        return false;
    };
    // Every record takes at least its 4-byte length.
    if count == 0 || u64::from(count) * 4 > u64::from(body_len) {
        return false;
    }
    let mut left = body;
    for _ in 0..count {
        let Some(len) = word(left, 0) else {
            return false;
        };
        let Some(next) = left[4..].get(len as usize..) else {
            return false;
        };
        left = next;
    }
    left.is_empty() && frame_crc(count, body_len, body) == crc
}

fn frame_crc(count: u32, body_len: u32, body: &[u8]) -> u32 {
    let mut c = Crc32::new();
    c.update(&count.to_be_bytes());
    c.update(&body_len.to_be_bytes());
    c.update(body);
    c.finish()
}

/// CRC-32 (IEEE 802.3, reflected, poly 0xEDB88320).
struct Crc32(u32);

impl Crc32 {
    fn new() -> Crc32 {
        Crc32(0xFFFF_FFFF)
    }

    fn update(&mut self, data: &[u8]) {
        for &b in data {
            self.0 ^= u32::from(b);
            for _ in 0..8 {
                let mask = (self.0 & 1).wrapping_neg();
                self.0 = (self.0 >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
    }

    fn finish(&self) -> u32 {
        !self.0
    }
}

#[cfg(all(test, unix))]
mod payload_tests;

#[cfg(test)]
mod tests;
