mod common;
use common::*;
use flynnos_blobs::archive::{list_tar, list_tar_gz, list_zip};
use flynnos_blobs::{
    ArchiveError as E, ArchiveLimits, AttachOptions, AttachmentStore, Error, ManualClock,
    StoreConfig,
};
use std::io::Cursor;
use std::sync::Arc;

const DAY: u64 = 86_400;
const T0: u64 = 1_800_000_000;

fn open(d: &TempDir, c: &Arc<ManualClock>) -> AttachmentStore {
    AttachmentStore::open_with_clock(d.path(), StoreConfig::default(), c.clone()).unwrap()
}

fn attach(s: &AttachmentStore, b: &[u8], n: &str) -> flynnos_blobs::Attachment {
    s.attach(b, n, "", "t", &AttachOptions::default()).unwrap()
}

// ---- tar: metadata-only streams cannot dodge the caps ----

fn flood(typ: u8, count: usize) -> Vec<u8> {
    let mut t = Vec::new();
    for _ in 0..count {
        t.extend_from_slice(&tar_header("meta", 0, typ, ""));
    }
    t
}

#[test]
fn zero_size_global_header_flood_is_refused() {
    // The repro, at 128 MiB (the same shape as 512 MiB): size-0 'g' headers,
    // gzipped. It compresses about 100:1, under the ratio cap, so only the
    // metadata-run cap and the per-block checks stop it.
    let g = gzip(&flood(b'g', 256 * 1024));
    assert!(g.len() < 2 * 1024 * 1024, "the bomb is small: {}", g.len());
    let r = list_tar_gz(Cursor::new(&g), &ArchiveLimits::default());
    assert!(matches!(r, Err(E::Malformed(_))), "{r:?}");
}

#[test]
fn metadata_flood_every_kind_plain_and_gz() {
    for typ in *b"gKxL" {
        let t = flood(typ, 100);
        assert!(
            list_tar(Cursor::new(&t), &ArchiveLimits::default()).is_err(),
            "{}",
            typ as char
        );
        assert!(list_tar_gz(Cursor::new(gzip(&t)), &ArchiveLimits::default()).is_err());
    }
}

#[test]
fn interleaved_headers_hit_the_byte_and_ratio_caps() {
    // One real entry between metadata headers resets the run counter, so the
    // run cap alone would not stop this; the per-block checks must.
    let mut t = Vec::new();
    for i in 0..8000 {
        t.extend_from_slice(&tar_header("g", 0, b'g', ""));
        tar_entry(&mut t, &format!("f{i}"), b"", b'0', "");
    }
    tar_end(&mut t);
    let mut lim = ArchiveLimits {
        max_entries: 1_000_000,
        max_total_uncompressed: 2 * 1024 * 1024,
        ..ArchiveLimits::default()
    };
    assert!(matches!(
        list_tar(Cursor::new(&t), &lim),
        Err(E::TooLarge { .. })
    ));
    lim.max_total_uncompressed = u64::MAX;
    lim.max_ratio = 10;
    assert!(matches!(
        list_tar_gz(Cursor::new(gzip(&t)), &lim),
        Err(E::RatioTooHigh { .. })
    ));
}

#[test]
fn a_few_metadata_headers_are_fine() {
    let mut t = Vec::new();
    t.extend_from_slice(&tar_header("g", 0, b'g', ""));
    tar_entry(&mut t, "a", b"x", b'0', "");
    tar_end(&mut t);
    assert_eq!(
        list_tar(Cursor::new(&t), &ArchiveLimits::default())
            .unwrap()
            .entries
            .len(),
        1
    );
}

#[test]
fn tar_directory_with_data_is_malformed() {
    let mut t = Vec::new();
    tar_entry(&mut t, "d/", &[1u8; 600], b'5', "");
    tar_end(&mut t);
    assert!(matches!(
        list_tar(Cursor::new(&t), &ArchiveLimits::default()),
        Err(E::Malformed(_))
    ));
}

#[test]
fn zip_masked_central_directory_is_refused() {
    let mut z = Z::file("a", b"x");
    z.flags = 1 << 13;
    assert!(matches!(
        list_zip(&mut Cursor::new(zip(&[z])), &ArchiveLimits::default()),
        Err(E::Malformed(_))
    ));
}

#[test]
fn spec_default_limits() {
    let l = ArchiveLimits::default();
    assert_eq!(l.max_entries, 10_000);
    assert_eq!(l.max_total_uncompressed, 4 * 1024 * 1024 * 1024);
    assert_eq!(l.max_ratio, 100);
    let c = StoreConfig::default();
    assert_eq!(c.max_file_bytes, 512 * 1024 * 1024);
    assert_eq!(c.gc_grace_secs, 30 * DAY);
}

// ---- store ----

#[test]
fn second_open_of_the_same_store_is_refused() {
    let d = TempDir::new();
    let c = Arc::new(ManualClock::new(T0));
    let s = open(&d, &c);
    let e = AttachmentStore::open_with_clock(d.path(), StoreConfig::default(), c.clone());
    assert!(matches!(e, Err(Error::Locked)));
    drop(s);
    assert!(AttachmentStore::open_with_clock(d.path(), StoreConfig::default(), c).is_ok());
}

#[test]
fn clock_before_the_floor_deletes_nothing() {
    let d = TempDir::new();
    let c = Arc::new(ManualClock::new(100)); // no RTC: 1970
    let s = open(&d, &c);
    let a = attach(&s, b"doomed", "x");
    s.unlink(a.id).unwrap();
    c.advance(1000 * DAY);
    let r = s.gc().unwrap();
    assert!(r.clock_untrusted && r.deleted.is_empty());
    // Clock gets set (NTP): grace starts at the first sweep that can tell time.
    c.set(T0);
    let r = s.gc().unwrap();
    assert!(!r.clock_untrusted && r.deleted.is_empty());
    c.advance(30 * DAY - 1);
    assert!(s.gc().unwrap().deleted.is_empty());
    c.advance(1);
    assert_eq!(s.gc().unwrap().deleted, vec![a.blob]);
}

#[test]
fn duplicate_upload_refreshes_the_marker() {
    let d = TempDir::new();
    let c = Arc::new(ManualClock::new(T0));
    let s = open(&d, &c);
    let a = attach(&s, b"again and again", "x");
    s.unlink(a.id).unwrap();
    c.advance(30 * DAY - 10);
    // Upload the same bytes again, then attach by hash a little later: a
    // sweep in between must not take the blob.
    let o = s.put_bytes(b"again and again").unwrap();
    assert!(!o.newly_stored);
    c.advance(100);
    assert!(s.gc().unwrap().deleted.is_empty());
    let b = s
        .attach_existing(&o.id, "x", "", "t", &AttachOptions::default())
        .unwrap();
    assert_eq!(s.refcount(&b.blob), 1);
}

#[test]
fn new_orphan_upload_is_not_swept_before_its_grace() {
    let d = TempDir::new();
    let c = Arc::new(ManualClock::new(T0));
    let s = open(&d, &c);
    let o = s.put_bytes(b"uploaded, attach pending").unwrap();
    c.advance(30 * DAY - 1);
    assert!(s.gc().unwrap().deleted.is_empty());
    c.advance(1);
    assert_eq!(s.gc().unwrap().deleted, vec![o.id]);
}

#[test]
fn unreadable_records_are_quarantined_not_fatal() {
    let d = TempDir::new();
    let c = Arc::new(ManualClock::new(T0));
    {
        let s = open(&d, &c);
        attach(&s, b"good", "g.txt");
    }
    std::fs::write(d.path().join("records/00000000000000ff.rec"), b"garbage").unwrap();
    let s = open(&d, &c);
    assert_eq!(s.list().len(), 1);
    assert_eq!(s.quarantined().len(), 1);
    assert!(s.quarantined()[0].reason.contains("00000000000000ff.rec"));
    assert!(s.quarantined()[0].file.is_file());
    assert!(!d.path().join("records/00000000000000ff.rec").exists());
}

#[test]
fn leftover_temp_files_are_cleaned_at_open() {
    let d = TempDir::new();
    let c = Arc::new(ManualClock::new(T0));
    drop(open(&d, &c));
    for p in ["gc/.1.2.tmp", ".3.4.tmp", "records/.5.6.tmp", "tmp/77-0-0"] {
        std::fs::write(d.path().join(p), b"x").unwrap();
    }
    drop(open(&d, &c));
    for p in ["gc/.1.2.tmp", ".3.4.tmp", "records/.5.6.tmp", "tmp/77-0-0"] {
        assert!(!d.path().join(p).exists(), "{p}");
    }
}

#[test]
fn over_long_text_is_rejected_not_cut() {
    let d = TempDir::new();
    let s = open(&d, &Arc::new(ManualClock::new(T0)));
    let long = "c".repeat(flynnos_blobs::MAX_CAPTION + 1);
    let r = s.attach(&b"x"[..], "a", &long, "t", &AttachOptions::default());
    assert!(matches!(r, Err(Error::Invalid(_))));
    let r = s.attach(
        &b"x"[..],
        "a",
        "",
        &"b".repeat(300),
        &AttachOptions::default(),
    );
    assert!(matches!(r, Err(Error::Invalid(_))));
    let r = s.attach(
        &b"x"[..],
        &"n".repeat(300),
        "",
        "t",
        &AttachOptions::default(),
    );
    assert!(matches!(r, Err(Error::Invalid(_))));
    assert!(s.list().is_empty());
    assert!(
        s.list_blobs().unwrap().is_empty(),
        "rejected before storing"
    );
}

#[test]
fn quota_total_is_exact_after_gc_and_dedup() {
    let d = TempDir::new();
    let c = Arc::new(ManualClock::new(T0));
    let cfg = StoreConfig {
        max_file_bytes: 100,
        max_total_bytes: 100,
        ..StoreConfig::default()
    };
    let s = AttachmentStore::open_with_clock(d.path(), cfg, c.clone()).unwrap();
    let a = attach(&s, &[1u8; 100], "a");
    assert!(s.put_bytes(&[2u8; 1]).is_err());
    s.unlink(a.id).unwrap();
    c.advance(30 * DAY);
    s.gc().unwrap();
    assert_eq!(s.total_blob_bytes(), 0);
    assert!(s.put_bytes(&[2u8; 100]).is_ok());
}

#[test]
fn concurrent_previews_all_complete() {
    let d = TempDir::new();
    let s = Arc::new(open(&d, &Arc::new(ManualClock::new(T0))));
    let a = attach(&s, &data("pic.png"), "p.png");
    let hs: Vec<_> = (0..6)
        .map(|_| {
            let s = s.clone();
            std::thread::spawn(move || s.preview(a.id).unwrap())
        })
        .collect();
    for h in hs {
        assert!(matches!(
            h.join().unwrap(),
            flynnos_blobs::Preview::Image { .. }
        ));
    }
}
