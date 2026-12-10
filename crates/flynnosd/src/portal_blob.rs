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
//! lock (the service already holds it for uploads). The file is opened with
//! `O_NOFOLLOW` (a link is refused at the open, not checked beforehand), then
//! `fstat`ed on the open descriptor: it must be a plain file whose length is
//! the size the ledger recorded for the blob. Anything else is `NotFound`. The
//! route streams the open file in chunks, so nothing here reads a file whole.

use crate::portal_item::{VisibleBlob, visible_blob};
use flynnos_blobs::{BlobId, BlobStore};
use flynnos_items::store::ItemReader;
use flynnos_portal_api::{BlobAnswer, BlobFile, BlobSource};
use std::path::{Path, PathBuf};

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
        open_visible(&self.root, hex, vis)
    }
}

/// Open the stored file for a blob the ledger says may be served.
fn open_visible(root: &Path, hex: &str, vis: VisibleBlob) -> BlobAnswer {
    let Ok(id) = format!("sha256:{hex}").parse::<BlobId>() else {
        return BlobAnswer::NotFound;
    };
    let path = BlobStore::path_in(root, &id);
    // O_NOFOLLOW at the open, then look at the open descriptor, never the path
    let Ok(file) = flynnos_mcp::blobs::open_nofollow(&path) else {
        return BlobAnswer::NotFound;
    };
    let Ok(meta) = file.metadata() else {
        return BlobAnswer::NotFound;
    };
    if !meta.is_file() || meta.len() != vis.size {
        return BlobAnswer::NotFound;
    }
    BlobAnswer::Found(BlobFile {
        file,
        size: meta.len(),
        media_type: vis.mime,
        filename: vis.filename,
        show: vis.show,
    })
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

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pblob-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn vis(size: u64) -> VisibleBlob {
        VisibleBlob {
            mime: "text/plain".into(),
            size,
            filename: "note.txt".into(),
            show: true,
        }
    }

    fn place(root: &Path, hex: &str) -> PathBuf {
        let p = BlobStore::path_in(root, &format!("sha256:{hex}").parse::<BlobId>().unwrap());
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        p
    }

    #[test]
    fn a_plain_file_of_the_recorded_size_is_opened() {
        let root = scratch("ok");
        let hex = "cd".repeat(32);
        std::fs::write(place(&root, &hex), b"synthetic").unwrap();
        let BlobAnswer::Found(f) = open_visible(&root, &hex, vis(9)) else {
            panic!("not found")
        };
        assert_eq!((f.size, f.show, f.filename.as_str()), (9, true, "note.txt"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_size_that_differs_from_the_ledger_is_refused() {
        let root = scratch("size");
        let hex = "ef".repeat(32);
        std::fs::write(place(&root, &hex), b"synthetic").unwrap();
        for recorded in [0, 8, 10, 1 << 20] {
            assert!(
                matches!(
                    open_visible(&root, &hex, vis(recorded)),
                    BlobAnswer::NotFound
                ),
                "{recorded}"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_place_of_the_blob_file_is_refused() {
        let root = scratch("link");
        let outside = scratch("link-outside");
        std::fs::write(outside.join("secret.txt"), b"synthetic").unwrap();
        let hex = "12".repeat(32);
        // same length as the record, so only the link itself can be the reason
        std::os::unix::fs::symlink(outside.join("secret.txt"), place(&root, &hex)).unwrap();
        assert!(matches!(
            open_visible(&root, &hex, vis(9)),
            BlobAnswer::NotFound
        ));
        // a directory is refused too
        let hex2 = "34".repeat(32);
        std::fs::create_dir(place(&root, &hex2)).unwrap();
        assert!(matches!(
            open_visible(&root, &hex2, vis(0)),
            BlobAnswer::NotFound
        ));
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }
}
