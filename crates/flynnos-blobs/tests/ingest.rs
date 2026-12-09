mod common;
use common::*;
use flynnos_blobs::{
    AttachmentStore, BlobId, Error, IngestOptions, ManualClock, Origin, StoreConfig, ingest,
    ingest_and_attach,
};
use std::io::Read;
use std::sync::Arc;

const T0: u64 = 1_800_000_000;

fn store(d: &TempDir, cfg: StoreConfig) -> AttachmentStore {
    AttachmentStore::open_with_clock(d.path(), cfg, Arc::new(ManualClock::new(T0))).unwrap()
}

fn tmp_files(d: &TempDir) -> usize {
    std::fs::read_dir(d.path().join("tmp")).unwrap().count()
}

#[test]
fn ingest_returns_ref_type_and_size_and_is_idempotent() {
    let d = TempDir::new();
    let s = store(&d, StoreConfig::default());
    let png = data("pic.png");
    let opts = IngestOptions {
        origin: Origin::Outside,
        ..IngestOptions::default()
    };
    let a = ingest(&s, &png[..], &opts).unwrap();
    assert_eq!(a.blob, BlobId::of(&png));
    assert_eq!(a.media_type, "image/png");
    assert_eq!(a.size, png.len() as u64);
    assert!(a.newly_stored);
    assert_eq!(a.origin, Origin::Outside);
    let b = ingest(&s, &png[..], &opts).unwrap();
    assert_eq!(b.blob, a.blob);
    assert!(!b.newly_stored);
    assert_eq!(s.list_blobs().unwrap().len(), 1);
    assert_eq!(tmp_files(&d), 0);
}

#[test]
fn type_comes_from_the_bytes_not_the_name() {
    let d = TempDir::new();
    let s = store(&d, StoreConfig::default());
    let svg = b"<svg><script>1</script></svg>";
    let (got, att) = ingest_and_attach(
        &s,
        &svg[..],
        "holiday.png",
        "",
        "tester",
        &IngestOptions::default(),
    )
    .unwrap();
    assert_eq!(got.media_type, "text/plain");
    assert_eq!(att.media_type, "text/plain");
    assert_eq!(att.blob, got.blob);
    assert_eq!(s.refcount(&got.blob), 1);
}

#[test]
fn attach_keeps_the_origin_on_the_record() {
    let d = TempDir::new();
    let s = store(&d, StoreConfig::default());
    let opts = IngestOptions {
        origin: Origin::WebClip,
        ..IngestOptions::default()
    };
    let (_, att) =
        ingest_and_attach(&s, &b"clipped words"[..], "clip.txt", "", "ext", &opts).unwrap();
    assert_eq!(att.origin, Origin::WebClip);
    assert_eq!(s.get(att.id).unwrap().origin, Origin::WebClip);
}

#[test]
fn over_the_limit_is_refused_and_leaves_nothing() {
    let d = TempDir::new();
    let cfg = StoreConfig {
        max_upload_bytes: 100,
        ..StoreConfig::default()
    };
    let s = store(&d, cfg);
    // exactly the limit is fine
    ingest(&s, &[7u8; 100][..], &IngestOptions::default()).unwrap();
    // one more is not, and the stream stops early
    let mut big = std::io::repeat(1u8); // endless
    let r = ingest(&s, (&mut big).take(u64::MAX), &IngestOptions::default());
    assert!(
        matches!(r, Err(Error::FileTooLarge { limit: 100 })),
        "{r:?}"
    );
    let r = ingest(&s, &[9u8; 101][..], &IngestOptions::default());
    assert!(matches!(r, Err(Error::FileTooLarge { limit: 100 })));
    assert_eq!(s.list_blobs().unwrap().len(), 1);
    assert_eq!(tmp_files(&d), 0);
}

#[test]
fn a_declared_length_over_the_limit_is_refused_unread() {
    struct Boom;
    impl Read for Boom {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            panic!("must not be read");
        }
    }
    let d = TempDir::new();
    let cfg = StoreConfig {
        max_upload_bytes: 10,
        ..StoreConfig::default()
    };
    let s = store(&d, cfg);
    let opts = IngestOptions {
        declared_len: Some(11),
        ..IngestOptions::default()
    };
    assert!(matches!(
        ingest(&s, Boom, &opts),
        Err(Error::FileTooLarge { limit: 10 })
    ));
    // a client that declares small and sends big is still stopped
    let opts = IngestOptions {
        declared_len: Some(5),
        ..IngestOptions::default()
    };
    assert!(matches!(
        ingest(&s, &[0u8; 50][..], &opts),
        Err(Error::FileTooLarge { limit: 10 })
    ));
}

#[test]
fn the_store_file_limit_still_caps_a_larger_upload_limit() {
    let d = TempDir::new();
    let cfg = StoreConfig {
        max_upload_bytes: 1000,
        max_file_bytes: 20,
        ..StoreConfig::default()
    };
    let s = store(&d, cfg);
    assert_eq!(flynnos_blobs::upload_limit(&s), 20);
    let r = ingest(&s, &[1u8; 21][..], &IngestOptions::default());
    assert!(matches!(r, Err(Error::FileTooLarge { limit: 20 })));
}

#[test]
fn uploads_are_outside_data_unless_marked_own() {
    assert_eq!(IngestOptions::default().origin, Origin::Outside);
    let d = TempDir::new();
    let s = store(&d, StoreConfig::default());
    let (got, att) = ingest_and_attach(
        &s,
        &b"some words"[..],
        "n.txt",
        "",
        "t",
        &IngestOptions::default(),
    )
    .unwrap();
    assert_eq!((got.origin, att.origin), (Origin::Outside, Origin::Outside));
    let own = IngestOptions {
        origin: Origin::Own,
        ..IngestOptions::default()
    };
    let (_, att) = ingest_and_attach(&s, &b"my words"[..], "m.txt", "", "t", &own).unwrap();
    assert_eq!(att.origin, Origin::Own);
}

#[test]
fn bad_text_is_refused_before_anything_is_stored() {
    let d = TempDir::new();
    let s = store(&d, StoreConfig::default());
    let long = "x".repeat(flynnos_blobs::MAX_CAPTION + 1);
    let o = IngestOptions::default();
    for (name, cap, by) in [
        ("", "", "t"),
        ("a.txt", long.as_str(), "t"),
        ("a.txt", "", "bad\nby"),
    ] {
        let r = ingest_and_attach(&s, &b"orphan?"[..], name, cap, by, &o);
        assert!(matches!(r, Err(Error::Invalid(_))), "{name:?}");
    }
    assert_eq!(s.list_blobs().unwrap().len(), 0, "no orphan blob");
    assert_eq!(s.total_blob_bytes(), 0);
}

#[test]
fn an_empty_upload_is_invalid() {
    let d = TempDir::new();
    let s = store(&d, StoreConfig::default());
    let r = ingest(&s, &b""[..], &IngestOptions::default());
    assert!(matches!(r, Err(Error::Invalid(_))));
}
