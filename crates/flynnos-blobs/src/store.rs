//! Attachment records + blobs + refcounts + grace-period GC.
//!
//! Records are plain files under `records/` for now. The ticket spec
//! (docs/design/tickets-spec.md section 6) makes blob and attachment records
//! ledger events (WP-8a); the encoded bytes of [`Attachment`] are meant to move
//! there unchanged, and this directory is then only a cache or a migration source.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::blob::{BlobStore, PutOutcome, lock, sync_dir, write_atomic};
use crate::clock::{Clock, SystemClock};
use crate::config::StoreConfig;
use crate::error::{Error, Result};
use crate::exif::gps_from_jpeg;
use crate::id::BlobId;
use crate::preview::Gate;
#[cfg(any(test, feature = "in-process-preview"))]
use crate::preview::{Preview, make_preview};
use crate::record::{Attachment, AttachmentId, MAGIC, VERSION, check_text, clean_filename};
use crate::sniff::sniff_media_type;

/// Per-attach choices.
#[derive(Debug, Clone, Default)]
pub struct AttachOptions {
    /// Store the photo's GPS position in the record. Default false: GPS is
    /// reported by previews but not kept (F-009: only for place-tied tickets).
    pub keep_gps: bool,
    /// Where the content came from; kept on the record and shown with the
    /// outside label (FT-293). Default `Own`.
    pub origin: crate::origin::Origin,
}

/// What a GC sweep did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GcReport {
    pub deleted: Vec<BlobId>,
    pub bytes_freed: u64,
    /// Unreferenced blobs still inside their grace period.
    pub waiting: usize,
    /// The clock was below `min_sane_time` or reported itself unsynced, so
    /// nothing was deleted.
    pub clock_untrusted: bool,
    /// A quarantined record could not be read well enough to tell which blob
    /// it points at, so nothing was deleted until it is dealt with.
    pub quarantine_blocked: bool,
}

/// A record file that could not be decoded at open. It was moved aside to
/// `records/quarantine/`, not deleted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quarantined {
    pub file: PathBuf,
    pub reason: String,
}

#[derive(Default)]
struct State {
    records: BTreeMap<AttachmentId, Attachment>,
    /// Live (not forgotten) records per blob.
    refs: HashMap<BlobId, u32>,
    next_id: u64,
}

/// Blobs plus attachment records. Reference counts are rebuilt from the
/// records at open, so they cannot drift.
///
/// Unreferenced blobs are tracked by a marker file under `gc/` holding the
/// time they became unreferenced. [`AttachmentStore::gc`] deletes a blob only
/// when its marker is at least `gc_grace_secs` old and the clock is believable.
///
/// Lock order, everywhere: blob commit lock, then state lock.
pub struct AttachmentStore {
    root: PathBuf,
    blobs: BlobStore,
    cfg: StoreConfig,
    clock: Arc<dyn Clock>,
    state: Mutex<State>,
    #[cfg_attr(not(any(test, feature = "in-process-preview")), allow(dead_code))]
    previews: Gate,
    quarantined: Vec<Quarantined>,
    /// Blobs named by quarantined records whose header was readable. They
    /// count as referenced, so GC never deletes them.
    pinned: HashSet<BlobId>,
    /// Some quarantined record names no readable blob: GC deletes nothing.
    quarantine_blocks_gc: bool,
}

impl AttachmentStore {
    pub fn open(root: impl AsRef<Path>, cfg: StoreConfig) -> Result<Self> {
        Self::open_with_clock(root, cfg, Arc::new(SystemClock))
    }

    pub fn open_with_clock(
        root: impl AsRef<Path>,
        cfg: StoreConfig,
        clock: Arc<dyn Clock>,
    ) -> Result<Self> {
        let root = root.as_ref().to_path_buf();
        // Takes the LOCK file and clears leftover temp files.
        let blobs = BlobStore::open(&root, cfg.max_file_bytes, cfg.max_total_bytes)?;
        fs::create_dir_all(root.join("records"))?;
        fs::create_dir_all(root.join("gc"))?;
        fs::create_dir_all(root.join("forget"))?;
        crate::blob::clean_tmp_files(&root)?;
        let mut st = State::default();
        let mut reasons: HashMap<PathBuf, String> = HashMap::new();
        for e in fs::read_dir(root.join("records"))? {
            let e = e?;
            let name = e.file_name().to_string_lossy().into_owned();
            if !name.ends_with(".rec") {
                continue;
            }
            match Attachment::decode(&fs::read(e.path())?) {
                Ok(a) => {
                    if !a.forgotten {
                        *st.refs.entry(a.blob).or_insert(0) += 1;
                    }
                    st.next_id = st.next_id.max(a.id.0.saturating_add(1));
                    st.records.insert(a.id, a);
                }
                Err(err) => {
                    let qdir = root.join("records").join("quarantine");
                    fs::create_dir_all(&qdir)?;
                    let dest = qdir.join(&name);
                    fs::rename(e.path(), &dest)?;
                    reasons.insert(dest, format!("{name}: {err}"));
                }
            }
        }
        // Everything in quarantine, from this open and earlier ones, still
        // protects what it points at: a record we cannot read may be the only
        // reference to a blob.
        let mut quarantined = Vec::new();
        let mut pinned = HashSet::new();
        let mut blocks = false;
        let qdir = root.join("records").join("quarantine");
        if qdir.is_dir() {
            for e in fs::read_dir(&qdir)? {
                let path = e?.path();
                if !path.is_file() {
                    continue;
                }
                match blob_of_damaged(&fs::read(&path)?) {
                    Some(b) => {
                        pinned.insert(b);
                    }
                    None => blocks = true,
                }
                let reason = reasons
                    .remove(&path)
                    .unwrap_or_else(|| format!("{}: quarantined earlier", path.display()));
                quarantined.push(Quarantined { file: path, reason });
            }
            quarantined.sort_by(|a, b| a.file.cmp(&b.file));
        }
        // Ids are never reused, even after the newest record is deleted.
        if let Ok(b) = fs::read(root.join("next_id"))
            && let Ok(arr) = <[u8; 8]>::try_from(b.as_slice())
        {
            st.next_id = st.next_id.max(u64::from_le_bytes(arr));
        }
        st.next_id = st.next_id.max(1);
        let store = AttachmentStore {
            root,
            blobs,
            previews: Gate::new(cfg.max_concurrent_previews),
            cfg,
            clock,
            state: Mutex::new(st),
            quarantined,
            pinned,
            quarantine_blocks_gc: blocks,
        };
        store.replay_forgets()?;
        Ok(store)
    }

    pub fn config(&self) -> &StoreConfig {
        &self.cfg
    }

    /// Record files that were unreadable at open and were moved aside.
    pub fn quarantined(&self) -> &[Quarantined] {
        &self.quarantined
    }

    // ---- blob access (reads only; writes go through put_blob / attach) ----

    pub fn contains_blob(&self, id: &BlobId) -> bool {
        self.blobs.contains(id)
    }
    pub fn open_blob(&self, id: &BlobId) -> Result<fs::File> {
        self.blobs.open_blob(id)
    }
    pub fn verify_blob(&self, id: &BlobId) -> Result<bool> {
        self.blobs.verify(id)
    }
    pub fn list_blobs(&self) -> Result<Vec<BlobId>> {
        self.blobs.list()
    }
    pub fn total_blob_bytes(&self) -> u64 {
        self.blobs.total_bytes()
    }

    fn record_path(&self, id: AttachmentId) -> PathBuf {
        self.root.join("records").join(format!("{:016x}.rec", id.0))
    }

    fn marker_path(&self, b: &BlobId) -> PathBuf {
        self.root.join("gc").join(b.hex())
    }

    fn intent_path(&self, b: &BlobId) -> PathBuf {
        self.root.join("forget").join(b.hex())
    }

    /// Marker contents: when the blob became unreferenced, or 0 when the clock
    /// was not believable at the time (the first sweep with a good clock then
    /// starts the grace period).
    fn stamp(&self) -> u64 {
        if self.time_ok() {
            self.clock.now_secs()
        } else {
            0
        }
    }

    /// The clock is at or past the floor and says it is synchronised.
    fn time_ok(&self) -> bool {
        self.clock.now_secs() >= self.cfg.min_sane_time && self.clock.synced()
    }

    /// Store bytes without attaching them (upload first, attach by hash later).
    /// A fresh GC marker is written when nothing references the blob, also when
    /// the bytes were already stored, so a sweep cannot remove it before the
    /// attach arrives.
    pub fn put_blob(&self, src: impl Read) -> Result<PutOutcome> {
        self.blobs.put_then(src, |out| {
            let st = lock(&self.state);
            if st.refs.get(&out.id).copied().unwrap_or(0) == 0 {
                write_atomic(&self.marker_path(&out.id), &self.stamp().to_le_bytes())?;
            }
            Ok(())
        })
    }

    pub fn put_bytes(&self, data: &[u8]) -> Result<PutOutcome> {
        self.put_blob(data)
    }

    /// Store `src` and attach it. The name is for display; the media type is
    /// sniffed from the bytes. The upload streams outside every lock.
    pub fn attach(
        &self,
        src: impl Read,
        filename: &str,
        caption: &str,
        added_by: &str,
        opts: &AttachOptions,
    ) -> Result<Attachment> {
        let filename = clean_filename(filename)?;
        check_text(caption, added_by)?;
        let put = self.put_blob(src)?;
        let media = sniff_media_type(&put.head);
        self.link(put.id, put.size, media, filename, caption, added_by, opts)
    }

    /// Attach a blob that is already stored (upload first, then attach by hash).
    pub fn attach_existing(
        &self,
        blob: &BlobId,
        filename: &str,
        caption: &str,
        added_by: &str,
        opts: &AttachOptions,
    ) -> Result<Attachment> {
        let filename = clean_filename(filename)?;
        check_text(caption, added_by)?;
        let mut f = self.blobs.open_blob(blob)?;
        let size = f.metadata()?.len();
        let mut head = Vec::new();
        (&mut f).take(512).read_to_end(&mut head)?;
        let media = sniff_media_type(&head);
        self.link(*blob, size, media, filename, caption, added_by, opts)
    }

    #[allow(clippy::too_many_arguments)]
    fn link(
        &self,
        blob: BlobId,
        size: u64,
        media: &str,
        filename: String,
        caption: &str,
        added_by: &str,
        opts: &AttachOptions,
    ) -> Result<Attachment> {
        // GC deletions hold the commit lock, so the blob cannot vanish between
        // this check and the record being written.
        let _c = lock(&self.blobs.commit);
        if self.intent_path(&blob).exists() {
            // A forget for this blob was interrupted: finish it first, so
            // nothing new attaches to bytes that are being removed.
            self.finish_forget(&blob)?;
        }
        if !self.blobs.contains(&blob) {
            return Err(Error::NotFound(format!("{blob} (removed; upload again)")));
        }
        let gps = if opts.keep_gps && media == "image/jpeg" {
            gps_from_jpeg(self.blobs.open_blob(&blob)?).map(|g| (g.lat_microdeg, g.lon_microdeg))
        } else {
            None
        };
        let mut st = lock(&self.state);
        let id = AttachmentId(st.next_id);
        let rec = Attachment {
            id,
            blob,
            filename,
            media_type: media.to_string(),
            size,
            caption: caption.to_string(),
            added_by: added_by.to_string(),
            added_at: self.clock.now_secs(),
            added_at_untrusted: !self.time_ok(),
            origin: opts.origin,
            gps_microdeg: gps,
            forgotten: false,
        };
        // Order matters for crashes: bump next_id first (a lost id is
        // harmless, a reused one is not), then the record.
        let next = id.0.saturating_add(1);
        write_atomic(&self.root.join("next_id"), &next.to_le_bytes())?;
        st.next_id = next;
        write_atomic(&self.record_path(id), &rec.encode())?;
        *st.refs.entry(blob).or_insert(0) += 1;
        let _ = fs::remove_file(self.marker_path(&blob));
        st.records.insert(id, rec.clone());
        Ok(rec)
    }

    /// Remove an attachment record ("delete = unlink"). The blob stays until
    /// GC finds it unreferenced past the grace period.
    pub fn unlink(&self, id: AttachmentId) -> Result<()> {
        let mut st = lock(&self.state);
        let rec = st
            .records
            .get(&id)
            .cloned()
            .ok_or_else(|| Error::NotFound(id.to_string()))?;
        fs::remove_file(self.record_path(id))?;
        sync_dir(&self.root.join("records"))?;
        st.records.remove(&id);
        if rec.forgotten {
            return Ok(());
        }
        let left = {
            let c = st.refs.entry(rec.blob).or_insert(1);
            *c = c.saturating_sub(1);
            *c
        };
        if left == 0 {
            st.refs.remove(&rec.blob);
            write_atomic(&self.marker_path(&rec.blob), &self.stamp().to_le_bytes())?;
        }
        Ok(())
    }

    pub fn get(&self, id: AttachmentId) -> Option<Attachment> {
        lock(&self.state).records.get(&id).cloned()
    }

    pub fn list(&self) -> Vec<Attachment> {
        self.state
            .lock()
            .unwrap()
            .records
            .values()
            .cloned()
            .collect()
    }

    /// How many live (not forgotten) records point at this blob.
    pub fn refcount(&self, blob: &BlobId) -> u32 {
        self.state
            .lock()
            .unwrap()
            .refs
            .get(blob)
            .copied()
            .unwrap_or(0)
    }

    /// Sweep unreferenced blobs. A blob with no live records is deleted when
    /// its marker is at least `gc_grace_secs` old and the clock is believable
    /// (at or past `min_sane_time`). A blob with no marker, or a marker stamped
    /// while the clock was not believable, gets a marker with the current time
    /// as soon as a sweep runs with a believable clock; until then nothing is
    /// deleted.
    pub fn gc(&self) -> Result<GcReport> {
        let _c = lock(&self.blobs.commit);
        let st = lock(&self.state);
        let now = self.clock.now_secs();
        let floor = self.cfg.min_sane_time;
        let sane = self.time_ok();
        let mut rep = GcReport {
            clock_untrusted: !sane,
            quarantine_blocked: self.quarantine_blocks_gc,
            ..GcReport::default()
        };
        let may_delete = sane && !self.quarantine_blocks_gc;
        for b in self.blobs.list()? {
            let mp = self.marker_path(&b);
            if st.refs.get(&b).copied().unwrap_or(0) > 0 {
                let _ = fs::remove_file(&mp);
                continue;
            }
            if self.pinned.contains(&b) {
                // Referenced by a record we could not fully read.
                continue;
            }
            let since = fs::read(&mp)
                .ok()
                .and_then(|v| <[u8; 8]>::try_from(v.as_slice()).ok())
                .map(u64::from_le_bytes);
            match since {
                Some(t) if t >= floor => {
                    if may_delete && now.saturating_sub(t) >= self.cfg.gc_grace_secs {
                        rep.bytes_freed += self.blobs.size_of(&b)?;
                        self.blobs.delete(&b)?;
                        let _ = fs::remove_file(&mp);
                        rep.deleted.push(b);
                    } else {
                        rep.waiting += 1;
                    }
                }
                // Unknown start: begin the grace period now if we can tell
                // the time, otherwise record "unknown".
                _ => {
                    let stamp = if sane { now } else { 0 };
                    if since != Some(stamp) {
                        write_atomic(&mp, &stamp.to_le_bytes())?;
                    }
                    rep.waiting += 1;
                }
            }
        }
        // Markers whose blob is gone.
        for e in fs::read_dir(self.root.join("gc"))? {
            let e = e?;
            if let Some(b) = e.file_name().to_str().and_then(BlobId::from_hex)
                && !self.blobs.contains(&b)
            {
                let _ = fs::remove_file(e.path());
            }
        }
        self.blobs.recount()?;
        Ok(rep)
    }

    /// Deliberate "forget" (owner only, decided by the caller): remove the
    /// bytes now, no grace period. The attachment records stay, marked
    /// `forgotten`, so tickets still show what was there. Returns how many
    /// records were marked.
    ///
    /// Crash safe: an intent file is written first, and `open` finishes any
    /// forget that was interrupted. Calling it again also finishes it.
    pub fn forget(&self, blob: &BlobId) -> Result<usize> {
        let _c = lock(&self.blobs.commit);
        write_atomic(&self.intent_path(blob), b"1")?;
        self.finish_forget(blob)
    }

    fn replay_forgets(&self) -> Result<()> {
        let _c = lock(&self.blobs.commit);
        for e in fs::read_dir(self.root.join("forget"))? {
            if let Some(b) = e?.file_name().to_str().and_then(BlobId::from_hex) {
                self.finish_forget(&b)?;
            }
        }
        Ok(())
    }

    /// Caller holds the commit lock. Idempotent.
    fn finish_forget(&self, blob: &BlobId) -> Result<usize> {
        let mut st = lock(&self.state);
        let ids: Vec<AttachmentId> = st
            .records
            .values()
            .filter(|r| r.blob == *blob && !r.forgotten)
            .map(|r| r.id)
            .collect();
        let mut done = 0;
        let mut failure = None;
        for id in ids {
            let mut rec = st.records[&id].clone();
            rec.forgotten = true;
            match write_atomic(&self.record_path(id), &rec.encode()) {
                Ok(()) => {
                    st.records.insert(id, rec);
                    done += 1;
                }
                Err(e) => {
                    failure = Some(e);
                    break;
                }
            }
        }
        // Whatever happened, the counts follow the records.
        let live = st
            .records
            .values()
            .filter(|r| r.blob == *blob && !r.forgotten)
            .count() as u32;
        if live == 0 {
            st.refs.remove(blob);
        } else {
            st.refs.insert(*blob, live);
        }
        if let Some(e) = failure {
            return Err(e.into());
        }
        self.blobs.delete(blob)?;
        let _ = fs::remove_file(self.marker_path(blob));
        let _ = fs::remove_file(self.intent_path(blob));
        sync_dir(&self.root.join("forget"))?;
        Ok(done)
    }

    /// Preview of an attachment's blob, in this process: for tests only
    /// (feature `in-process-preview`); real previews run in the jailed
    /// `flynnos-preview` worker. Waits for a preview slot first, then
    /// checks the record is not forgotten, then opens the file, so a forget
    /// that lands while waiting is honoured.
    #[cfg(any(test, feature = "in-process-preview"))]
    pub fn preview(&self, id: AttachmentId) -> Result<Preview> {
        let _permit = self.previews.acquire();
        let rec = self
            .get(id)
            .ok_or_else(|| Error::NotFound(id.to_string()))?;
        if rec.forgotten {
            return Err(Error::Forgotten(id.to_string()));
        }
        make_preview(self.blobs.open_blob(&rec.blob)?, &rec.media_type, &self.cfg)
    }

    /// Preview of a stored blob of the given (sniffed) media type. At most
    /// `max_concurrent_previews` run at once; others wait.
    #[cfg(any(test, feature = "in-process-preview"))]
    pub fn preview_blob(&self, blob: &BlobId, media_type: &str) -> Result<Preview> {
        let _permit = self.previews.acquire();
        make_preview(self.blobs.open_blob(blob)?, media_type, &self.cfg)
    }
}

/// For a record that failed to decode: the blob hash it names, if its header
/// is a readable version 1 or 2 one (magic, version, id, then the 32 byte hash).
fn blob_of_damaged(bytes: &[u8]) -> Option<BlobId> {
    if bytes.get(0..4)? != MAGIC || !matches!(*bytes.get(4)?, 1..=VERSION) {
        return None;
    }
    let h: [u8; 32] = bytes.get(13..45)?.try_into().ok()?;
    Some(BlobId(h))
}
