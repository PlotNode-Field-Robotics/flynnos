//! Attached files for the Portal (stage 8): the daemon's half of
//! `GET /api/v1/blob/<sha256 hex>`.
//!
//! [`StoreBlob`] answers "may this hash be served, and from which file?".
//! The rule is [`visible_blob`](crate::portal_item::visible_blob): the blob is
//! recorded and some live attachment to it sits on an item the item page may
//! show. A hash that nobody stored, one attached to nothing, and one attached
//! only to voided items or people records are all the same `NotFound`.
//!
//! The bytes are read from the blob store's own files
//! (`<data>/blobs/blobs/sha256/ab/<hex>`) by path, without taking the store's
//! lock (the service already holds it for uploads). A path that is not a plain
//! file (a link, a directory) is refused, and the route streams the open file
//! in chunks, so nothing here reads a file whole.

use crate::portal_item::visible_blob;
use flynnos_blobs::{BlobId, BlobStore};
use flynnos_items::store::ItemReader;
use flynnos_portal_api::{BlobAnswer, BlobFile, BlobSource};
use std::path::PathBuf;

/// The blob source over the item store's read model and the blob store's files.
pub struct StoreBlob<S: disc::Store>
where
    S::Error: std::fmt::Debug,
{
    reader: ItemReader<S>,
    /// The blob store's root (`<data>/blobs`).
    root: PathBuf,
}

impl<S: disc::Store> StoreBlob<S>
where
    S::Error: std::fmt::Debug,
{
    pub fn new(reader: ItemReader<S>, root: PathBuf) -> Self {
        StoreBlob { reader, root }
    }
}

impl<S: disc::Store + Send + Sync + 'static> BlobSource for StoreBlob<S>
where
    S::Error: std::fmt::Debug,
{
    fn blob(&self, hex: &str) -> BlobAnswer {
        let Some(vis) = self.reader.read(|v, _| visible_blob(v, hex)) else {
            return BlobAnswer::NotFound;
        };
        let Ok(id) = format!("sha256:{hex}").parse::<BlobId>() else {
            return BlobAnswer::NotFound;
        };
        let path = BlobStore::path_in(&self.root, &id);
        // a plain file only: never follow a link out of the store
        match std::fs::symlink_metadata(&path) {
            Ok(m) if m.is_file() => {}
            _ => return BlobAnswer::NotFound,
        }
        let Ok(file) = std::fs::File::open(&path) else {
            return BlobAnswer::NotFound;
        };
        let Ok(meta) = file.metadata() else {
            return BlobAnswer::NotFound;
        };
        if !meta.is_file() {
            return BlobAnswer::NotFound;
        }
        BlobAnswer::Found(BlobFile {
            file,
            size: meta.len(),
            media_type: vis.mime,
            filename: vis.filename,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use disc_store_file::MemStore;
    use flynnos_items::TestSchema;
    use flynnos_items::store::{CounterRng, ManualClock};
    use flynnos_tron::{Plugins, Principal, Tron, TronConfig};
    use serde_json::json;
    use std::sync::Arc;

    fn tron() -> Tron<MemStore> {
        Tron::boot(
            MemStore::new(),
            Plugins::schema_only(Arc::new(TestSchema::default().with_capture())),
            TronConfig::default(),
            Arc::new(ManualClock::new(10_000_000)),
            Arc::new(CounterRng::default()),
        )
        .unwrap()
    }

    /// With the capture-only schema there is no blob namespace, so a store
    /// with nothing recorded must answer every well formed hash the same way.
    #[test]
    fn a_hash_nobody_stored_is_not_found() {
        let t = tron();
        t.apply_inline(
            &Principal::mcp("desk-a", "desk-a-s1"),
            &json!([{"op": "capture", "title": "a note"}]),
            "key-blob-0001",
        )
        .unwrap();
        let dir = std::env::temp_dir().join(format!("pblob-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let hex = "ab".repeat(32);
        // even with a file on disk under that hash, an unrecorded blob is not served
        let p = BlobStore::path_in(&dir, &format!("sha256:{hex}").parse::<BlobId>().unwrap());
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, b"synthetic").unwrap();
        let src = StoreBlob::new(t.reader(), dir.clone());
        assert!(matches!(src.blob(&hex), BlobAnswer::NotFound));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
