//! Attachment records + blobs + refcounts + grace-period GC.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use crate::archive::{ArchiveError, list_archive};
use crate::blob::{BlobStore, sync_dir, write_atomic};
use crate::clock::{Clock, SystemClock};
use crate::config::StoreConfig;
use crate::error::{Error, Result};
use crate::exif::gps_from_jpeg;
use crate::id::BlobId;
use crate::preview::Preview;
use crate::record::{Attachment, AttachmentId, clean_filename};
use crate::sniff::sniff_media_type;
use crate::thumb::{is_image, make_thumbnail};

/// Per-attach choices.
#[derive(Debug, Clone, Default)]
pub struct AttachOptions {
    /// Store the photo's GPS position in the record. Default false: GPS is
    /// reported by previews but not kept (F-009: only for place-tied tickets).
    pub keep_gps: bool,
}

/// What a GC sweep did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GcReport {
    pub deleted: Vec<BlobId>,
    pub bytes_freed: u64,
    /// Unreferenced blobs still inside their grace period.
    pub waiting: usize,
}

#[derive(Default)]
struct State {
    records: BTreeMap<AttachmentId, Attachment>,
    refs: HashMap<BlobId, u32>,
    next_id: u64,
}

/// Blobs plus attachment records. Records are files under `records/` (the
/// encoded form of [`Attachment`]); when tickets move into DISC the same
/// bytes go there instead. Reference counts are rebuilt from the records at
/// open, so they cannot drift.
///
/// Unreferenced blobs are tracked by a marker file under `gc/` holding the
/// time they became unreferenced. [`AttachmentStore::gc`] deletes a blob only
/// when its marker is at least `gc_grace_secs` old.
pub struct AttachmentStore {
    root: PathBuf,
    blobs: BlobStore,
    cfg: StoreConfig,
    clock: Arc<dyn Clock>,
    state: Mutex<State>,
    /// Uploads hold this shared while they store and link; GC holds it
    /// exclusively, so GC never deletes a blob an upload is about to link.
    gc_lock: RwLock<()>,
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
        let blobs = BlobStore::open(&root, cfg.max_file_bytes, cfg.max_total_bytes)?;
        fs::create_dir_all(root.join("records"))?;
        fs::create_dir_all(root.join("gc"))?;
        let mut st = State::default();
        for e in fs::read_dir(root.join("records"))? {
            let e = e?;
            let name = e.file_name();
            let name = name.to_string_lossy();
            if name.ends_with(".tmp") {
                let _ = fs::remove_file(e.path());
                continue;
            }
            if !name.ends_with(".rec") {
                continue;
            }
            let a = Attachment::decode(&fs::read(e.path())?)?;
            *st.refs.entry(a.blob).or_insert(0) += 1;
            st.next_id = st.next_id.max(a.id.0 + 1);
            st.records.insert(a.id, a);
        }
        // Ids are never reused, even after the newest record is deleted.
        if let Ok(b) = fs::read(root.join("next_id"))
            && let Ok(arr) = <[u8; 8]>::try_from(b.as_slice())
        {
            st.next_id = st.next_id.max(u64::from_le_bytes(arr));
        }
        st.next_id = st.next_id.max(1);
        Ok(AttachmentStore {
            root,
            blobs,
            cfg,
            clock,
            state: Mutex::new(st),
            gc_lock: RwLock::new(()),
        })
    }

    pub fn blobs(&self) -> &BlobStore {
        &self.blobs
    }

    pub fn config(&self) -> &StoreConfig {
        &self.cfg
    }

    fn record_path(&self, id: AttachmentId) -> PathBuf {
        self.root.join("records").join(format!("{:016x}.rec", id.0))
    }

    fn marker_path(&self, b: &BlobId) -> PathBuf {
        self.root.join("gc").join(b.hex())
    }

    /// Store `src` and attach it. The name is for display; the media type is
    /// sniffed from the bytes.
    pub fn attach(
        &self,
        src: impl Read,
        filename: &str,
        caption: &str,
        added_by: &str,
        opts: &AttachOptions,
    ) -> Result<Attachment> {
        let filename = clean_filename(filename)?;
        let _g = self.gc_lock.read().unwrap();
        let put = self.blobs.put(src)?;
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
        let _g = self.gc_lock.read().unwrap();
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
        let gps = if opts.keep_gps && media == "image/jpeg" {
            gps_from_jpeg(self.blobs.open_blob(&blob)?).map(|g| (g.lat_microdeg, g.lon_microdeg))
        } else {
            None
        };
        let mut st = self.state.lock().unwrap();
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
            gps_microdeg: gps,
        };
        // Order matters for crashes: bump next_id first (a lost id is
        // harmless, a reused one is not), then the record.
        write_atomic(&self.root.join("next_id"), &(id.0 + 1).to_le_bytes())?;
        st.next_id = id.0 + 1;
        write_atomic(&self.record_path(id), &rec.encode())?;
        *st.refs.entry(blob).or_insert(0) += 1;
        let _ = fs::remove_file(self.marker_path(&blob));
        st.records.insert(id, rec.clone());
        Ok(rec)
    }

    /// Remove an attachment record ("delete = unlink"). The blob stays until
    /// GC finds it unreferenced past the grace period.
    pub fn unlink(&self, id: AttachmentId) -> Result<()> {
        let _g = self.gc_lock.read().unwrap();
        let mut st = self.state.lock().unwrap();
        let rec = st
            .records
            .get(&id)
            .cloned()
            .ok_or_else(|| Error::NotFound(id.to_string()))?;
        fs::remove_file(self.record_path(id))?;
        sync_dir(&self.root.join("records"))?;
        st.records.remove(&id);
        let left = {
            let c = st.refs.entry(rec.blob).or_insert(1);
            *c = c.saturating_sub(1);
            *c
        };
        if left == 0 {
            st.refs.remove(&rec.blob);
            write_atomic(
                &self.marker_path(&rec.blob),
                &self.clock.now_secs().to_le_bytes(),
            )?;
        }
        Ok(())
    }

    pub fn get(&self, id: AttachmentId) -> Option<Attachment> {
        self.state.lock().unwrap().records.get(&id).cloned()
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

    /// How many records point at this blob.
    pub fn refcount(&self, blob: &BlobId) -> u32 {
        self.state
            .lock()
            .unwrap()
            .refs
            .get(blob)
            .copied()
            .unwrap_or(0)
    }

    /// Sweep unreferenced blobs. A blob that has no records and whose marker
    /// is at least `gc_grace_secs` old is deleted. A blob with no records and
    /// no marker (for example, stored but never attached before a crash) gets
    /// a marker now, so its grace period starts at the first sweep that sees it.
    pub fn gc(&self) -> Result<GcReport> {
        let _g = self.gc_lock.write().unwrap();
        let st = self.state.lock().unwrap();
        let now = self.clock.now_secs();
        let mut rep = GcReport::default();
        for b in self.blobs.list()? {
            let mp = self.marker_path(&b);
            if st.refs.get(&b).copied().unwrap_or(0) > 0 {
                let _ = fs::remove_file(&mp);
                continue;
            }
            let since = fs::read(&mp)
                .ok()
                .and_then(|v| <[u8; 8]>::try_from(v.as_slice()).ok())
                .map(u64::from_le_bytes);
            match since {
                Some(t) if now.saturating_sub(t) >= self.cfg.gc_grace_secs => {
                    rep.bytes_freed += self.blobs.size_of(&b)?;
                    self.blobs.delete(&b)?;
                    let _ = fs::remove_file(&mp);
                    rep.deleted.push(b);
                }
                Some(_) => rep.waiting += 1,
                None => {
                    write_atomic(&mp, &now.to_le_bytes())?;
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
        Ok(rep)
    }

    /// Deliberate "forget": remove every record for the blob and the blob
    /// itself now, with no grace period. Returns how many records went.
    pub fn purge(&self, blob: &BlobId) -> Result<usize> {
        let _g = self.gc_lock.write().unwrap();
        let mut st = self.state.lock().unwrap();
        let ids: Vec<AttachmentId> = st
            .records
            .values()
            .filter(|r| r.blob == *blob)
            .map(|r| r.id)
            .collect();
        for id in &ids {
            fs::remove_file(self.record_path(*id))?;
            st.records.remove(id);
        }
        sync_dir(&self.root.join("records"))?;
        st.refs.remove(blob);
        self.blobs.delete(blob)?;
        let _ = fs::remove_file(self.marker_path(blob));
        Ok(ids.len())
    }

    /// Preview of an attachment's blob.
    pub fn preview(&self, id: AttachmentId) -> Result<Preview> {
        let rec = self
            .get(id)
            .ok_or_else(|| Error::NotFound(id.to_string()))?;
        self.preview_blob(&rec.blob, &rec.media_type)
    }

    /// Preview of a stored blob of the given (sniffed) media type.
    pub fn preview_blob(&self, blob: &BlobId, media_type: &str) -> Result<Preview> {
        if is_image(media_type) {
            let f = self.blobs.open_blob(blob)?;
            return match make_thumbnail(
                f,
                media_type,
                self.cfg.thumb_max_dim,
                self.cfg.max_image_pixels,
                self.cfg.max_image_alloc,
            ) {
                Ok(thumbnail) => {
                    let gps = if media_type == "image/jpeg" {
                        gps_from_jpeg(self.blobs.open_blob(blob)?)
                    } else {
                        None
                    };
                    Ok(Preview::Image { thumbnail, gps })
                }
                Err(Error::Image(m)) => Ok(Preview::ImageRefused(m)),
                Err(e) => Err(e),
            };
        }
        match media_type {
            "application/zip" | "application/x-tar" | "application/gzip" => {
                let mut f = self.blobs.open_blob(blob)?;
                f.rewind()?;
                match list_archive(f, media_type, &self.cfg.archive) {
                    Ok(l) => Ok(Preview::Archive(l)),
                    Err(ArchiveError::NotAnArchive) if media_type == "application/gzip" => {
                        Ok(Preview::None)
                    }
                    Err(e) => Ok(Preview::ArchiveRefused(e)),
                }
            }
            "application/pdf" => Ok(Preview::Deferred(
                "PDF page count and text run in a sandboxed helper, not built yet",
            )),
            _ => Ok(Preview::None),
        }
    }
}
