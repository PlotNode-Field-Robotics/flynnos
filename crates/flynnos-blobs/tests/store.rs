mod common;
use common::*;
use flynnos_blobs::{
    AttachOptions, Attachment, AttachmentId, AttachmentStore, BlobId, BlobStore, Error,
    ManualClock, Origin, Preview, StoreConfig, gps_from_jpeg, sniff_media_type,
};
use std::io::Read;
use std::sync::Arc;

const DAY: u64 = 86_400;
/// A believable "now" (the store ignores clocks before mid 2026).
const T0: u64 = 1_800_000_000;

fn make_writable(p: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    #[cfg(not(unix))]
    {
        let mut perm = std::fs::metadata(p).unwrap().permissions();
        perm.set_readonly(false);
        std::fs::set_permissions(p, perm).unwrap();
    }
}

fn store_with(dir: &TempDir, clock: &Arc<ManualClock>, cfg: StoreConfig) -> AttachmentStore {
    AttachmentStore::open_with_clock(dir.path(), cfg, clock.clone()).unwrap()
}

fn attach(s: &AttachmentStore, bytes: &[u8], name: &str) -> Attachment {
    s.attach(bytes, name, "cap", "tester", &AttachOptions::default())
        .unwrap()
}

// ---- blob store ----

#[test]
fn put_roundtrip_hash_and_layout() {
    let d = TempDir::new();
    let b = BlobStore::open(d.path(), 1 << 20, 1 << 30).unwrap();
    let out = b.put_bytes(b"abc").unwrap();
    assert_eq!(
        out.id.to_string(),
        "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert!(out.newly_stored);
    assert_eq!(out.size, 3);
    let p = d
        .path()
        .join("blobs/sha256/ba/ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    assert!(p.is_file(), "sharded path");
    assert!(std::fs::metadata(&p).unwrap().permissions().readonly());
    let mut s = String::new();
    b.open_blob(&out.id)
        .unwrap()
        .read_to_string(&mut s)
        .unwrap();
    assert_eq!(s, "abc");
    assert!(b.verify(&out.id).unwrap());
    assert_eq!(b.total_bytes(), 3);
    assert_eq!(std::fs::read_dir(d.path().join("tmp")).unwrap().count(), 0);
}

#[test]
fn duplicate_content_is_stored_once() {
    let d = TempDir::new();
    let b = BlobStore::open(d.path(), 1 << 20, 1 << 30).unwrap();
    let a = b.put_bytes(b"same bytes").unwrap();
    let c = b.put_bytes(b"same bytes").unwrap();
    assert_eq!(a.id, c.id);
    assert!(a.newly_stored && !c.newly_stored);
    assert_eq!(b.list().unwrap().len(), 1);
    assert_eq!(b.total_bytes(), 10);
    assert_eq!(std::fs::read_dir(d.path().join("tmp")).unwrap().count(), 0);
}

#[test]
fn empty_file_is_a_blob() {
    let d = TempDir::new();
    let b = BlobStore::open(d.path(), 10, 100).unwrap();
    let o = b.put_bytes(b"").unwrap();
    assert_eq!(o.size, 0);
    assert!(b.contains(&o.id));
}

#[test]
fn streams_large_input_in_chunks() {
    struct Pattern(u64);
    impl Read for Pattern {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = buf.len().min(self.0 as usize).min(7777);
            for (i, b) in buf[..n].iter_mut().enumerate() {
                *b = (i % 251) as u8;
            }
            self.0 -= n as u64;
            Ok(n)
        }
    }
    let d = TempDir::new();
    let b = BlobStore::open(d.path(), 1 << 30, 1 << 30).unwrap();
    let o = b.put(Pattern(5 * 1024 * 1024 + 13)).unwrap();
    assert_eq!(o.size, 5 * 1024 * 1024 + 13);
    assert_eq!(o.head.len(), 512);
    assert!(b.verify(&o.id).unwrap());
}

#[test]
fn per_file_limit_leaves_nothing_behind() {
    let d = TempDir::new();
    let b = BlobStore::open(d.path(), 100, 1 << 30).unwrap();
    assert!(b.put_bytes(&[1u8; 100]).is_ok());
    let e = b.put_bytes(&[2u8; 101]).unwrap_err();
    assert!(matches!(e, Error::FileTooLarge { limit: 100 }));
    assert_eq!(b.list().unwrap().len(), 1);
    assert_eq!(std::fs::read_dir(d.path().join("tmp")).unwrap().count(), 0);
}

#[test]
fn total_limit_refuses_new_but_allows_duplicates() {
    let d = TempDir::new();
    let b = BlobStore::open(d.path(), 100, 150).unwrap();
    let first = b.put_bytes(&[1u8; 100]).unwrap();
    let e = b.put_bytes(&[2u8; 60]).unwrap_err();
    assert!(matches!(e, Error::StoreFull { limit: 150 }));
    assert!(b.put_bytes(&[3u8; 50]).is_ok());
    // Re-uploading existing bytes costs no space.
    assert!(!b.put_bytes(&[1u8; 100]).unwrap().newly_stored);
    assert_eq!(b.total_bytes(), 150);
    assert!(b.contains(&first.id));
}

#[test]
fn failed_read_leaves_nothing_behind() {
    struct Boom(bool);
    impl Read for Boom {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.0 {
                return Err(std::io::Error::other("disk on fire"));
            }
            self.0 = true;
            buf[..4].copy_from_slice(b"half");
            Ok(4)
        }
    }
    let d = TempDir::new();
    let b = BlobStore::open(d.path(), 100, 1000).unwrap();
    assert!(b.put(Boom(false)).is_err());
    assert!(b.list().unwrap().is_empty());
    assert_eq!(std::fs::read_dir(d.path().join("tmp")).unwrap().count(), 0);
}

#[test]
fn open_clears_stale_temp_files_and_recounts() {
    let d = TempDir::new();
    {
        let b = BlobStore::open(d.path(), 1000, 1000).unwrap();
        b.put_bytes(&[5u8; 40]).unwrap();
    }
    std::fs::write(
        d.path().join("tmp/9999-0-0"),
        b"half-written crash leftovers",
    )
    .unwrap();
    let b = BlobStore::open(d.path(), 1000, 1000).unwrap();
    assert_eq!(std::fs::read_dir(d.path().join("tmp")).unwrap().count(), 0);
    assert_eq!(b.total_bytes(), 40);
}

#[test]
fn verify_detects_bit_rot() {
    let d = TempDir::new();
    let b = BlobStore::open(d.path(), 1000, 1000).unwrap();
    let o = b.put_bytes(b"precious").unwrap();
    let p = d
        .path()
        .join("blobs/sha256")
        .join(&o.id.hex()[0..2])
        .join(o.id.hex());
    make_writable(&p);
    std::fs::write(&p, b"preciouz").unwrap();
    assert!(!b.verify(&o.id).unwrap());
}

#[test]
fn blob_id_parsing() {
    let id = BlobId::of(b"x");
    assert_eq!(id.to_string().parse::<BlobId>().unwrap(), id);
    for bad in [
        "",
        "sha256:",
        "sha256:zz",
        "md5:abcd",
        &id.hex(),
        &id.to_string().to_uppercase(),
    ] {
        assert!(bad.parse::<BlobId>().is_err(), "{bad}");
    }
}

#[test]
fn missing_blob_is_not_found() {
    let d = TempDir::new();
    let b = BlobStore::open(d.path(), 10, 10).unwrap();
    assert!(matches!(
        b.open_blob(&BlobId::of(b"nope")),
        Err(Error::NotFound(_))
    ));
}

// ---- sniffing ----

#[test]
fn sniffs_by_magic_not_extension() {
    assert_eq!(sniff_media_type(&data("pic.png")), "image/png");
    assert_eq!(sniff_media_type(&data("photo-gps.jpg")), "image/jpeg");
    assert_eq!(sniff_media_type(&data("photo.webp")), "image/webp");
    assert_eq!(sniff_media_type(&data("small.gif")), "image/gif");
    assert_eq!(sniff_media_type(b"%PDF-1.7\n"), "application/pdf");
    assert_eq!(sniff_media_type(b"PK\x03\x04rest"), "application/zip");
    assert_eq!(sniff_media_type(&[0x1f, 0x8b, 8, 0]), "application/gzip");
    let mut t = vec![0u8; 512];
    t[257..262].copy_from_slice(b"ustar");
    assert_eq!(sniff_media_type(&t), "application/x-tar");
    assert_eq!(sniff_media_type(b"hello\nworld\ttab"), "text/plain");
    assert_eq!(sniff_media_type(&[0, 1, 2, 3]), "application/octet-stream");
    assert_eq!(sniff_media_type(b""), "application/octet-stream");
    // A cut multi-byte char at the end of the head is still text.
    assert_eq!(sniff_media_type(&"héllo".as_bytes()[..2]), "text/plain");
}

#[test]
fn attach_ignores_extension() {
    let d = TempDir::new();
    let s = store_with(&d, &Arc::new(ManualClock::new(T0)), StoreConfig::default());
    let a = attach(&s, &data("pic.png"), "totally-text.txt");
    assert_eq!(a.media_type, "image/png");
    let a = attach(&s, b"plain words", "looks-like.png");
    assert_eq!(a.media_type, "text/plain");
}

// ---- records ----

fn sample() -> Attachment {
    Attachment {
        id: AttachmentId(42),
        blob: BlobId::of(b"x"),
        filename: "invoice – März.pdf".into(),
        media_type: "application/pdf".into(),
        size: 123_456,
        caption: "the \"oil\" one\nline 2".into(),
        added_by: "claude".into(),
        added_at: 1_700_000_000,
        gps_microdeg: Some((-12_500_000, 45_250_000)),
        forgotten: false,
        added_at_untrusted: true,
        origin: Origin::WebClip,
    }
}

#[test]
fn record_roundtrip() {
    let a = sample();
    assert_eq!(Attachment::decode(&a.encode()).unwrap(), a);
    let mut b = sample();
    b.gps_microdeg = None;
    b.forgotten = true;
    b.caption.clear();
    assert_eq!(Attachment::decode(&b.encode()).unwrap(), b);
}

#[test]
fn version_1_records_still_decode_as_outside() {
    // A real version 1 record, written by an independent script and checked
    // in as fixed bytes (RL-80).
    let v1 = include_bytes!("data/attachment-v1.rec");
    let want = Attachment {
        id: AttachmentId(7),
        blob: BlobId::of(b"fixture-v1"),
        filename: "manual.pdf".into(),
        media_type: "application/pdf".into(),
        size: 1234,
        caption: "old record".into(),
        added_by: "claude".into(),
        added_at: 1_700_000_000,
        gps_microdeg: None,
        forgotten: false,
        added_at_untrusted: true,
        origin: Origin::Outside,
    };
    assert_eq!(Attachment::decode(v1).unwrap(), want);
    // and a store opened over a directory holding it loads it, unquarantined
    let d = TempDir::new();
    std::fs::create_dir_all(d.path().join("records")).unwrap();
    std::fs::write(d.path().join("records").join(format!("{:016x}.rec", 7)), v1).unwrap();
    let s = store_with(&d, &Arc::new(ManualClock::new(T0)), StoreConfig::default());
    assert!(s.quarantined().is_empty());
    assert_eq!(s.get(AttachmentId(7)).unwrap(), want);
    // re-encoded it is version 2 and keeps the label
    assert_eq!(Attachment::decode(&want.encode()).unwrap(), want);
    // and a new record keeps its origin
    assert_eq!(
        Attachment::decode(&sample().encode()).unwrap().origin,
        Origin::WebClip
    );
}

#[test]
fn attach_keeps_the_origin_label() {
    let d = TempDir::new();
    let s = store_with(&d, &Arc::new(ManualClock::new(T0)), StoreConfig::default());
    let opts = AttachOptions {
        origin: Origin::PdfText,
        ..AttachOptions::default()
    };
    let a = s
        .attach(&b"clip text"[..], "c.txt", "", "t", &opts)
        .unwrap();
    assert_eq!(a.origin, Origin::PdfText);
    assert_eq!(s.get(a.id).unwrap().origin, Origin::PdfText);
    assert_eq!(attach(&s, b"mine", "m.txt").origin, Origin::Own);
}

#[test]
fn record_decode_rejects_damage_without_panicking() {
    let enc = sample().encode();
    for n in 0..enc.len() {
        assert!(Attachment::decode(&enc[..n]).is_err(), "prefix {n}");
    }
    let mut extra = enc.clone();
    extra.push(0);
    assert!(Attachment::decode(&extra).is_err());
    let mut bad = enc.clone();
    bad[0] = b'X';
    assert!(Attachment::decode(&bad).is_err());
    let mut bad = enc.clone();
    bad[4] = 9;
    assert!(Attachment::decode(&bad).is_err(), "unknown version");
    // A huge claimed length must not allocate or panic.
    let mut bad = enc.clone();
    bad[61..65].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(Attachment::decode(&bad).is_err());
    for i in 0..enc.len() {
        let mut m = enc.clone();
        m[i] ^= 0xff;
        let _ = Attachment::decode(&m);
    }
}

#[test]
fn filenames_are_reduced_to_a_base_name() {
    let d = TempDir::new();
    let s = store_with(&d, &Arc::new(ManualClock::new(T0)), StoreConfig::default());
    assert_eq!(attach(&s, b"x1", "../../etc/passwd").filename, "passwd");
    assert_eq!(attach(&s, b"x2", "C:\\Users\\me\\a.txt").filename, "a.txt");
    for bad in ["", "..", "a\0b", "dir/", "x\ny"] {
        let r = s.attach(&b"z"[..], bad, "", "t", &AttachOptions::default());
        assert!(matches!(r, Err(Error::Invalid(_))), "{bad:?}");
    }
}

// ---- refcount, GC, persistence ----

#[test]
fn same_bytes_two_attachments_one_blob() {
    let d = TempDir::new();
    let s = store_with(&d, &Arc::new(ManualClock::new(T0)), StoreConfig::default());
    let a = attach(&s, b"shared bytes", "one.txt");
    let b = attach(&s, b"shared bytes", "two.txt");
    assert_ne!(a.id, b.id);
    assert_eq!(a.blob, b.blob);
    assert_eq!(s.refcount(&a.blob), 2);
    assert_eq!(s.list_blobs().unwrap().len(), 1);
    s.unlink(a.id).unwrap();
    assert_eq!(s.refcount(&a.blob), 1);
    assert!(s.get(a.id).is_none());
    assert!(matches!(s.unlink(a.id), Err(Error::NotFound(_))));
}

#[test]
fn gc_waits_out_the_grace_period_exactly() {
    let d = TempDir::new();
    let clock = Arc::new(ManualClock::new(T0));
    let s = store_with(&d, &clock, StoreConfig::default());
    let a = attach(&s, b"going away", "x.txt");
    // Referenced blobs are never collected.
    clock.advance(30 * DAY);
    assert!(s.gc().unwrap().deleted.is_empty());

    s.unlink(a.id).unwrap();
    assert!(s.contains_blob(&a.blob), "unlink does not delete the blob");
    clock.advance(30 * DAY - 1);
    let r = s.gc().unwrap();
    assert!(r.deleted.is_empty());
    assert_eq!(r.waiting, 1);
    clock.advance(1);
    let r = s.gc().unwrap();
    assert_eq!(r.deleted, vec![a.blob]);
    assert_eq!(r.bytes_freed, 10);
    assert!(!s.contains_blob(&a.blob));
    assert_eq!(s.total_blob_bytes(), 0);
}

#[test]
fn relinking_during_grace_cancels_collection() {
    let d = TempDir::new();
    let clock = Arc::new(ManualClock::new(T0));
    let s = store_with(&d, &clock, StoreConfig::default());
    let a = attach(&s, b"second chance", "x.txt");
    s.unlink(a.id).unwrap();
    clock.advance(29 * DAY);
    let b = attach(&s, b"second chance", "again.txt");
    assert!(!s.gc().unwrap().deleted.contains(&b.blob));
    // Unlink again: the grace period restarts from this moment.
    s.unlink(b.id).unwrap();
    clock.advance(29 * DAY);
    assert!(s.gc().unwrap().deleted.is_empty());
    clock.advance(DAY);
    assert_eq!(s.gc().unwrap().deleted, vec![b.blob]);
}

#[test]
fn grace_period_is_configurable() {
    let d = TempDir::new();
    let clock = Arc::new(ManualClock::new(T0));
    let cfg = StoreConfig {
        gc_grace_secs: 60,
        ..StoreConfig::default()
    };
    let s = store_with(&d, &clock, cfg);
    let a = attach(&s, b"short lived", "x");
    s.unlink(a.id).unwrap();
    clock.advance(59);
    assert!(s.gc().unwrap().deleted.is_empty());
    clock.advance(1);
    assert_eq!(s.gc().unwrap().deleted.len(), 1);
}

#[test]
fn orphan_blob_gets_a_grace_period_from_first_sight() {
    let d = TempDir::new();
    let clock = Arc::new(ManualClock::new(T0));
    let s = store_with(&d, &clock, StoreConfig::default());
    // Stored but never attached (for example, crash between put and link).
    let o = s.put_bytes(b"orphan").unwrap();
    assert_eq!(s.gc().unwrap().waiting, 1);
    clock.advance(30 * DAY - 1);
    assert!(s.gc().unwrap().deleted.is_empty());
    clock.advance(1);
    assert_eq!(s.gc().unwrap().deleted, vec![o.id]);
}

#[test]
fn attach_existing_by_hash_and_forget() {
    let d = TempDir::new();
    let s = store_with(&d, &Arc::new(ManualClock::new(T0)), StoreConfig::default());
    let o = s.put_bytes(&data("pic.png")).unwrap();
    let a = s
        .attach_existing(
            &o.id,
            "pic.png",
            "uploaded first",
            "me",
            &AttachOptions::default(),
        )
        .unwrap();
    assert_eq!(a.media_type, "image/png");
    let b = s
        .attach_existing(&o.id, "again.png", "", "me", &AttachOptions::default())
        .unwrap();
    assert!(
        s.attach_existing(
            &BlobId::of(b"absent"),
            "n",
            "",
            "me",
            &AttachOptions::default()
        )
        .is_err()
    );
    // Forget: the bytes go now, the records stay, marked forgotten.
    assert_eq!(s.forget(&o.id).unwrap(), 2);
    assert!(s.get(a.id).unwrap().forgotten && s.get(b.id).unwrap().forgotten);
    assert_eq!(s.get(a.id).unwrap().filename, "pic.png");
    assert!(!s.contains_blob(&o.id));
    assert_eq!(s.refcount(&o.id), 0);
    assert!(matches!(s.preview(a.id), Err(Error::Forgotten(_))));
    assert!(
        s.attach_existing(&o.id, "x", "", "me", &AttachOptions::default())
            .is_err()
    );
    // Forgetting twice is harmless; unlinking a tombstone works.
    assert_eq!(s.forget(&o.id).unwrap(), 0);
    s.unlink(a.id).unwrap();
}

#[test]
fn interrupted_forget_finishes_at_open() {
    let d = TempDir::new();
    let clock = Arc::new(ManualClock::new(T0));
    let blob;
    {
        let s = store_with(&d, &clock, StoreConfig::default());
        let a = attach(&s, b"secret thing", "s.txt");
        blob = a.blob;
    }
    // Simulate a crash right after the intent was written.
    std::fs::write(d.path().join("forget").join(blob.hex()), b"1").unwrap();
    let s = store_with(&d, &clock, StoreConfig::default());
    assert!(!s.contains_blob(&blob));
    assert!(s.list().iter().all(|r| r.forgotten));
    assert_eq!(s.refcount(&blob), 0);
    assert_eq!(
        std::fs::read_dir(d.path().join("forget")).unwrap().count(),
        0
    );
}

#[test]
fn survives_reopen_and_never_reuses_ids() {
    let d = TempDir::new();
    let clock = Arc::new(ManualClock::new(T0));
    let (a_id, b_id, blob);
    {
        let s = store_with(&d, &clock, StoreConfig::default());
        let a = attach(&s, b"first", "a.txt");
        let b = attach(&s, b"second", "b.txt");
        a_id = a.id;
        b_id = b.id;
        blob = b.blob;
        s.unlink(b.id).unwrap();
    }
    let s = store_with(&d, &clock, StoreConfig::default());
    assert_eq!(s.list().len(), 1);
    assert_eq!(s.get(a_id).unwrap().filename, "a.txt");
    assert_eq!(s.get(a_id).unwrap().added_at, T0);
    assert_eq!(s.refcount(&blob), 0);
    let c = attach(&s, b"third", "c.txt");
    assert!(c.id > b_id, "ids are never reused after a delete");
    // The unlink marker survived the restart too.
    clock.advance(30 * DAY);
    assert_eq!(s.gc().unwrap().deleted, vec![blob]);
}

#[test]
fn store_limits_come_from_config() {
    let d = TempDir::new();
    let cfg = StoreConfig {
        max_file_bytes: 10,
        max_total_bytes: 15,
        ..StoreConfig::default()
    };
    let s = store_with(&d, &Arc::new(ManualClock::new(T0)), cfg);
    assert!(matches!(
        s.attach(&[0u8; 11][..], "big", "", "t", &AttachOptions::default()),
        Err(Error::FileTooLarge { .. })
    ));
    attach(&s, &[1u8; 10], "a");
    assert!(matches!(
        s.attach(&[2u8; 10][..], "b", "", "t", &AttachOptions::default()),
        Err(Error::StoreFull { .. })
    ));
    assert_eq!(s.list().len(), 1);
}

// ---- previews ----

#[test]
fn png_thumbnail() {
    let d = TempDir::new();
    let s = store_with(&d, &Arc::new(ManualClock::new(T0)), StoreConfig::default());
    let a = attach(&s, &data("pic.png"), "pic.png");
    match s.preview(a.id).unwrap() {
        Preview::Image { thumbnail: t, gps } => {
            assert_eq!((t.orig_width, t.orig_height), (300, 200));
            assert_eq!((t.width, t.height), (256, 171));
            assert_eq!(&t.png[..8], b"\x89PNG\r\n\x1a\n");
            assert!(gps.is_none());
        }
        p => panic!("{p:?}"),
    }
}

#[test]
fn webp_and_gif_thumbnails() {
    let d = TempDir::new();
    let s = store_with(&d, &Arc::new(ManualClock::new(T0)), StoreConfig::default());
    for (file, w, h) in [("photo.webp", 640, 480), ("small.gif", 64, 48)] {
        let a = attach(&s, &data(file), file);
        match s.preview(a.id).unwrap() {
            Preview::Image { thumbnail: t, .. } => {
                assert_eq!((t.orig_width, t.orig_height), (w, h), "{file}");
                assert!(t.width <= 256 && t.height <= 256);
            }
            p => panic!("{file}: {p:?}"),
        }
    }
}

#[test]
fn jpeg_gps_is_reported_but_not_stored_by_default() {
    let d = TempDir::new();
    let s = store_with(&d, &Arc::new(ManualClock::new(T0)), StoreConfig::default());
    let bytes = data("photo-gps.jpg");
    assert!(bytes.windows(4).any(|w| w == b"Exif"), "fixture has EXIF");
    let a = attach(&s, &bytes, "photo.jpg");
    assert_eq!(a.gps_microdeg, None, "default: not stored");
    match s.preview(a.id).unwrap() {
        Preview::Image { thumbnail: t, gps } => {
            let g = gps.expect("gps reported");
            assert_eq!(g.lat_microdeg, 12_500_000);
            assert_eq!(g.lon_microdeg, -45_250_000);
            // The thumbnail carries no metadata at all.
            assert!(!t.png.windows(4).any(|w| w == b"Exif" || w == b"eXIf"));
            assert!(!t.png.windows(3).any(|w| w == b"GPS"));
            assert_eq!(t.orig_width, 640);
        }
        p => panic!("{p:?}"),
    }
    // Opt in, for a place-tied ticket.
    let on = AttachOptions {
        keep_gps: true,
        ..AttachOptions::default()
    };
    let b = s.attach(&bytes[..], "photo.jpg", "", "me", &on).unwrap();
    assert_eq!(b.gps_microdeg, Some((12_500_000, -45_250_000)));
}

#[test]
fn gps_parser_is_bounded_and_forgiving() {
    let bytes = data("photo-gps.jpg");
    assert!(gps_from_jpeg(&bytes[..]).is_some());
    for n in 0..300 {
        let _ = gps_from_jpeg(&bytes[..n]); // truncated: no panic
    }
    for i in 0..300 {
        let mut m = bytes.clone();
        m[i] ^= 0xff;
        let _ = gps_from_jpeg(&m[..]);
    }
    assert!(gps_from_jpeg(&data("pic.png")[..]).is_none());
}

#[test]
fn oversized_and_damaged_images_are_refused_not_decoded() {
    let d = TempDir::new();
    let cfg = StoreConfig {
        max_image_pixels: 1000,
        ..StoreConfig::default()
    };
    let s = store_with(&d, &Arc::new(ManualClock::new(T0)), cfg);
    let a = attach(&s, &data("pic.png"), "pic.png");
    assert!(matches!(s.preview(a.id).unwrap(), Preview::ImageRefused(_)));

    let d2 = TempDir::new();
    let s = store_with(&d2, &Arc::new(ManualClock::new(T0)), StoreConfig::default());
    let jpg = data("photo-gps.jpg");
    let cut = attach(&s, &jpg[..jpg.len() / 2], "cut.jpg");
    // The JPEG decoder is lenient with a cut-off scan: either a partial
    // thumbnail or a refusal is fine, a panic or an error is not.
    assert!(matches!(
        s.preview(cut.id).unwrap(),
        Preview::Image { .. } | Preview::ImageRefused(_)
    ));
    let png = data("pic.png");
    let cut_png = attach(&s, &png[..png.len() / 2], "cut.png");
    assert!(matches!(
        s.preview(cut_png.id).unwrap(),
        Preview::ImageRefused(_)
    ));
    let mut junk = data("pic.png");
    junk.truncate(60);
    let j = attach(&s, &junk, "junk.png");
    assert!(matches!(s.preview(j.id).unwrap(), Preview::ImageRefused(_)));
}

#[test]
fn pdf_is_deferred_and_text_has_no_preview() {
    let d = TempDir::new();
    let s = store_with(&d, &Arc::new(ManualClock::new(T0)), StoreConfig::default());
    let p = attach(&s, b"%PDF-1.4\n%fake", "a.pdf");
    assert!(matches!(s.preview(p.id).unwrap(), Preview::Deferred(_)));
    let t = attach(&s, b"hello", "a.txt");
    assert_eq!(s.preview(t.id).unwrap(), Preview::None);
}

#[test]
fn archive_previews_list_or_refuse() {
    let d = TempDir::new();
    let s = store_with(&d, &Arc::new(ManualClock::new(T0)), StoreConfig::default());
    let ok = attach(&s, &zip(&[Z::file("a.txt", b"hi")]), "x.zip");
    assert_eq!(ok.media_type, "application/zip");
    match s.preview(ok.id).unwrap() {
        Preview::Archive(l) => assert_eq!(l.entries[0].path, "a.txt"),
        p => panic!("{p:?}"),
    }
    let evil = attach(&s, &zip(&[Z::file("../../x", b"hi")]), "evil.zip");
    assert!(matches!(
        s.preview(evil.id).unwrap(),
        Preview::ArchiveRefused(_)
    ));
    let mut t = Vec::new();
    tar_entry(&mut t, "a", b"hi", b'0', "");
    tar_end(&mut t);
    let tar = attach(&s, &t, "x.tar");
    assert_eq!(tar.media_type, "application/x-tar");
    assert!(matches!(s.preview(tar.id).unwrap(), Preview::Archive(_)));
    let tgz = attach(&s, &gzip(&t), "x.tgz");
    assert_eq!(tgz.media_type, "application/gzip");
    assert!(matches!(s.preview(tgz.id).unwrap(), Preview::Archive(_)));
    let plain_gz = attach(&s, &gzip(b"short text"), "x.gz");
    assert_eq!(s.preview(plain_gz.id).unwrap(), Preview::None);
}
