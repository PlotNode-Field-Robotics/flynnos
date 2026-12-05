mod common;
use common::*;
use flynnos_blobs::archive::{list_tar, list_tar_gz, list_zip};
use flynnos_blobs::{ArchiveError as E, ArchiveKind, ArchiveLimits};
use std::io::Cursor;

fn lim() -> ArchiveLimits {
    ArchiveLimits::default()
}

fn zlist(b: &[u8]) -> Result<flynnos_blobs::ArchiveListing, E> {
    list_zip(&mut Cursor::new(b), &lim())
}

#[test]
fn zip_lists_entries() {
    let b = zip(&[
        Z::file("docs/", b""),
        Z::file("docs/a.txt", b"hello"),
        Z::file("inner.tar.gz", b"not opened"),
    ]);
    let l = zlist(&b).unwrap();
    assert_eq!(l.kind, ArchiveKind::Zip);
    assert_eq!(l.entries.len(), 3);
    assert!(l.entries[0].is_dir);
    assert_eq!(l.entries[1].path, "docs/a.txt");
    assert_eq!(l.entries[1].size, 5);
    assert!(
        l.entries[2].looks_like_archive,
        "listed, flagged, never opened"
    );
    assert_eq!(l.total_uncompressed, 5 + 10);
}

#[test]
fn zip_empty_archive_lists_nothing() {
    let l = zlist(&zip(&[])).unwrap();
    assert!(l.entries.is_empty());
}

#[test]
fn zip_bomb_ratio_refused() {
    // Central directory claims 100 MiB from 20 stored bytes.
    let mut z = Z::file("zeros", &[0u8; 20]);
    z.claim_usize = Some(100 * 1024 * 1024);
    assert!(matches!(zlist(&zip(&[z])), Err(E::RatioTooHigh { .. })));
}

#[test]
fn zip_total_size_cap() {
    let mut z = Z::file("big", &[1u8; 1000]);
    z.claim_usize = Some(3 * 1024 * 1024 * 1024 / 4 * 4);
    z.claim_csize = Some(3 * 1024 * 1024 * 1024 / 4 * 4);
    let b = zip(&[z]);
    // csize also lies, so the entry runs past the central directory.
    assert!(matches!(
        zlist(&b),
        Err(E::TooLarge { .. } | E::Overlap | E::RatioTooHigh { .. })
    ));
    let mut small = lim();
    small.max_total_uncompressed = 100;
    let b = zip(&[Z::file("a", &[1u8; 60]), Z::file("b", &[1u8; 60])]);
    assert!(matches!(
        list_zip(&mut Cursor::new(&b), &small),
        Err(E::TooLarge { limit: 100 })
    ));
}

#[test]
fn zip_entry_count_cap() {
    let mut small = lim();
    small.max_entries = 3;
    let zs: Vec<Z> = (0..4).map(|i| Z::file(&format!("f{i}"), b"x")).collect();
    assert!(matches!(
        list_zip(&mut Cursor::new(zip(&zs)), &small),
        Err(E::TooManyEntries { limit: 3 })
    ));
    let zs: Vec<Z> = (0..3).map(|i| Z::file(&format!("f{i}"), b"x")).collect();
    assert!(list_zip(&mut Cursor::new(zip(&zs)), &small).is_ok());
}

#[test]
fn zip_path_traversal_refused() {
    for bad in [
        "../evil",
        "a/../../evil",
        "/etc/passwd",
        "a\\..\\b",
        "\\windows\\x",
        "C:\\x",
        "c:/x",
    ] {
        let b = zip(&[Z::file(bad, b"x")]);
        assert!(
            matches!(zlist(&b), Err(E::UnsafePath(_))),
            "{bad} should be refused"
        );
    }
    // Dots inside names are fine.
    assert!(zlist(&zip(&[Z::file("a..b/c.d", b"x")])).is_ok());
    assert!(zlist(&zip(&[Z::file("./a", b"x")])).is_ok());
}

#[test]
fn zip_symlink_and_specials_refused() {
    let mut s = Z::file("link", b"/etc/passwd");
    s.ext_attr = 0o120777 << 16;
    assert!(matches!(zlist(&zip(&[s])), Err(E::Link(_))));
    let mut d = Z::file("dev", b"");
    d.ext_attr = 0o020666 << 16;
    assert!(matches!(zlist(&zip(&[d])), Err(E::SpecialFile(_))));
    // Same attribute bits from a non-Unix host are not a mode.
    let mut w = Z::file("fine", b"x");
    w.made_by = 0x0014;
    w.ext_attr = 0o120777 << 16;
    assert!(zlist(&zip(&[w])).is_ok());
}

#[test]
fn zip_overlapping_entries_refused() {
    // Second entry's header points into the middle of the first.
    let a = Z::file("a", &[7u8; 200]);
    let mut b = Z::file("b", &[7u8; 200]);
    b.lho_override = Some(40);
    assert_eq!(zlist(&zip(&[a.clone(), b])), Err(E::Overlap));
    // Two entries pointing at the same data (the overlap-bomb shape).
    let mut c = Z::file("c", &[7u8; 200]);
    c.lho_override = Some(0);
    assert_eq!(zlist(&zip(&[a, c])), Err(E::Overlap));
}

#[test]
fn zip_entry_running_into_central_directory_refused() {
    let mut z = Z::file("a", b"hi");
    z.claim_csize = Some(5000);
    z.claim_usize = Some(5000);
    assert_eq!(zlist(&zip(&[z])), Err(E::Overlap));
}

#[test]
fn zip_truncated_never_panics() {
    let b = zip(&[Z::file("a.txt", b"hello"), Z::file("b.txt", b"world")]);
    for n in 0..b.len() {
        let r = zlist(&b[..n]);
        assert!(r.is_err(), "prefix of {n} bytes must not list");
    }
    assert!(zlist(&b).is_ok());
}

#[test]
fn zip_garbage_is_not_an_archive() {
    assert_eq!(
        zlist(b"hello world, this is plain text!"),
        Err(E::NotAnArchive)
    );
    assert_eq!(zlist(b""), Err(E::NotAnArchive));
}

#[test]
fn zip_byte_flips_never_panic() {
    let b = zip(&[Z::file("a/b.txt", b"hello"), Z::file("c.txt", b"world")]);
    for i in 0..b.len() {
        for v in [0x00u8, 0xff, 0x41] {
            let mut m = b.clone();
            m[i] = v;
            let _ = zlist(&m);
        }
    }
}

#[test]
fn zip_encrypted_is_flagged() {
    let mut z = Z::file("secret", b"xx");
    z.flags = 1;
    assert!(zlist(&zip(&[z])).unwrap().entries[0].encrypted);
}

// ---- tar ----

fn tlist(b: &[u8]) -> Result<flynnos_blobs::ArchiveListing, E> {
    list_tar(Cursor::new(b), &lim())
}

#[test]
fn tar_lists_entries() {
    let mut t = Vec::new();
    tar_entry(&mut t, "d/", b"", b'5', "");
    tar_entry(&mut t, "d/a.txt", b"hello", b'0', "");
    tar_entry(&mut t, "d/inner.zip", &[0u8; 700], b'0', "");
    tar_end(&mut t);
    let l = tlist(&t).unwrap();
    assert_eq!(l.kind, ArchiveKind::Tar);
    assert_eq!(l.entries.len(), 3);
    assert!(l.entries[0].is_dir);
    assert_eq!(l.entries[2].size, 700);
    assert!(l.entries[2].looks_like_archive);
    assert_eq!(l.total_uncompressed, 705);
}

#[test]
fn tar_traversal_links_and_specials_refused() {
    for bad in ["../x", "/abs/x", "a/../../x", "C:\\x"] {
        let mut t = Vec::new();
        tar_entry(&mut t, bad, b"x", b'0', "");
        tar_end(&mut t);
        assert!(matches!(tlist(&t), Err(E::UnsafePath(_))), "{bad}");
    }
    let mut t = Vec::new();
    tar_entry(&mut t, "l", b"", b'2', "/etc/passwd");
    tar_end(&mut t);
    assert!(matches!(tlist(&t), Err(E::Link(_))));
    let mut t = Vec::new();
    tar_entry(&mut t, "h", b"", b'1', "other");
    tar_end(&mut t);
    assert!(matches!(tlist(&t), Err(E::Link(_))));
    let mut t = Vec::new();
    tar_entry(&mut t, "dev", b"", b'3', "");
    tar_end(&mut t);
    assert!(matches!(tlist(&t), Err(E::SpecialFile(_))));
}

#[test]
fn tar_truncated_data_and_header() {
    let mut t = Vec::new();
    tar_entry(&mut t, "a", &[1u8; 1500], b'0', "");
    tar_end(&mut t);
    assert_eq!(tlist(&t[..512 + 700]), Err(E::Truncated));
    assert_eq!(tlist(&t[..100]), Err(E::NotAnArchive));
    for n in 0..t.len() {
        let _ = tlist(&t[..n]); // never panics
    }
}

#[test]
fn tar_bad_checksum_and_garbage() {
    let mut t = Vec::new();
    tar_entry(&mut t, "a", b"x", b'0', "");
    t[10] ^= 1;
    assert_eq!(tlist(&t), Err(E::NotAnArchive));
    let mut t = Vec::new();
    tar_entry(&mut t, "a", b"x", b'0', "");
    tar_entry(&mut t, "b", b"x", b'0', "");
    t[1024 + 10] ^= 1;
    assert!(matches!(tlist(&t), Err(E::Malformed(_))));
    assert_eq!(tlist(b"just some text"), Err(E::NotAnArchive));
    assert_eq!(tlist(&[7u8; 512]), Err(E::NotAnArchive));
    assert_eq!(tlist(b""), Err(E::NotAnArchive));
}

#[test]
fn tar_huge_declared_size_refused_without_reading() {
    // Header says 1 TiB follows; refuse before skipping anything.
    let mut t = Vec::new();
    t.extend_from_slice(&tar_header("big", 1 << 40, b'0', ""));
    assert!(matches!(tlist(&t), Err(E::TooLarge { .. })));
}

#[test]
fn tar_entry_cap() {
    let mut small = lim();
    small.max_entries = 2;
    let mut t = Vec::new();
    for i in 0..3 {
        tar_entry(&mut t, &format!("f{i}"), b"x", b'0', "");
    }
    tar_end(&mut t);
    assert!(matches!(
        list_tar(Cursor::new(&t), &small),
        Err(E::TooManyEntries { limit: 2 })
    ));
}

#[test]
fn tar_gnu_long_name_and_pax_path() {
    let long = format!("{}/file.txt", "d".repeat(150));
    let mut t = Vec::new();
    tar_entry(
        &mut t,
        "././@LongLink",
        format!("{long}\0").as_bytes(),
        b'L',
        "",
    );
    tar_entry(&mut t, "short", b"hi", b'0', "");
    let body = {
        let content = format!(" path={}\n", "p".repeat(120));
        let mut n = content.len() + 3;
        if format!("{n}{content}").len() != n {
            n = format!("{n}{content}").len();
        }
        format!("{n}{content}")
    };
    tar_entry(&mut t, "PaxHeader", body.as_bytes(), b'x', "");
    tar_entry(&mut t, "short2", b"yo", b'0', "");
    tar_end(&mut t);
    let l = tlist(&t).unwrap();
    assert_eq!(l.entries[0].path, long);
    assert_eq!(l.entries[1].path, "p".repeat(120));
}

#[test]
fn tar_pax_traversal_refused() {
    let content = " path=../../x\n";
    let n = content.len() + 2;
    let body = format!("{n}{content}");
    assert_eq!(body.len(), n);
    let mut t = Vec::new();
    tar_entry(&mut t, "PaxHeader", body.as_bytes(), b'x', "");
    tar_entry(&mut t, "ok", b"x", b'0', "");
    tar_end(&mut t);
    assert!(matches!(tlist(&t), Err(E::UnsafePath(_))));
}

// ---- tar.gz ----

#[test]
fn targz_lists_and_counts_compressed() {
    let mut t = Vec::new();
    tar_entry(&mut t, "a.txt", b"hello hello hello", b'0', "");
    tar_end(&mut t);
    let g = gzip(&t);
    let l = list_tar_gz(Cursor::new(&g), &lim()).unwrap();
    assert_eq!(l.kind, ArchiveKind::TarGz);
    assert_eq!(l.entries[0].path, "a.txt");
    assert!(l.total_compressed.unwrap() > 0);
}

#[test]
fn targz_bomb_stops_on_ratio() {
    // 40 MiB of zeros inside one tar entry compresses to roughly 40 KiB.
    let size = 40 * 1024 * 1024;
    let mut t = Vec::new();
    tar_entry(&mut t, "zeros", &vec![0u8; size], b'0', "");
    tar_end(&mut t);
    let g = gzip(&t);
    assert!(g.len() < size / 200);
    assert!(matches!(
        list_tar_gz(Cursor::new(&g), &lim()),
        Err(E::RatioTooHigh { .. })
    ));
}

#[test]
fn targz_bomb_stops_on_total_cap() {
    let mut small = lim();
    small.max_total_uncompressed = 1024 * 1024;
    small.max_ratio = u64::MAX;
    let mut t = Vec::new();
    tar_entry(&mut t, "zeros", &vec![0u8; 4 * 1024 * 1024], b'0', "");
    tar_end(&mut t);
    assert!(matches!(
        list_tar_gz(Cursor::new(gzip(&t)), &small),
        Err(E::TooLarge { .. })
    ));
}

#[test]
fn gzip_that_is_not_a_tar() {
    let g = gzip(b"just a compressed text file, nothing else here");
    assert_eq!(list_tar_gz(Cursor::new(&g), &lim()), Err(E::NotAnArchive));
    assert_eq!(
        list_tar_gz(Cursor::new(b"not gzip at all".as_slice()), &lim()),
        Err(E::NotAnArchive)
    );
}

#[test]
fn targz_truncated() {
    let mut t = Vec::new();
    tar_entry(&mut t, "a", &vec![9u8; 100_000], b'0', "");
    tar_entry(&mut t, "b", &vec![8u8; 100_000], b'0', "");
    tar_end(&mut t);
    let g = gzip(&t);
    let r = list_tar_gz(Cursor::new(&g[..g.len() / 2]), &lim());
    assert_eq!(r, Err(E::Truncated));
    for n in (0..g.len()).step_by(7) {
        let _ = list_tar_gz(Cursor::new(&g[..n]), &lim());
    }
}
