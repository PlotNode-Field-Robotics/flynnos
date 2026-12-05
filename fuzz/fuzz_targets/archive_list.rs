//! Archive listing on arbitrary bytes. Listing must never panic, hang or
//! allocate without bound, and whatever it accepts must obey the caps and the
//! path rules: no `..`, no absolute or drive paths, no NUL, at most
//! `max_entries` entries, total within the size cap.
#![no_main]

use std::io::Cursor;

use flynnos_blobs::archive::{list_tar, list_tar_gz, list_zip};
use flynnos_blobs::{ArchiveLimits, ArchiveListing};
use libfuzzer_sys::fuzz_target;

fn check(l: &ArchiveListing, lim: &ArchiveLimits) {
    assert!(l.entries.len() <= lim.max_entries);
    assert!(l.total_uncompressed <= lim.max_total_uncompressed);
    for e in &l.entries {
        assert!(!e.path.is_empty() && e.path.len() <= lim.max_path_len);
        assert!(!e.path.contains('\0'));
        assert!(!e.path.starts_with('/') && !e.path.starts_with('\\'));
        assert!(e.path.split(['/', '\\']).all(|c| c != ".."));
        let b = e.path.as_bytes();
        assert!(!(b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'));
    }
}

fuzz_target!(|data: &[u8]| {
    // Small caps keep each run fast and exercise the refusal paths.
    let lim = ArchiveLimits {
        max_entries: 64,
        max_total_uncompressed: 1 << 20,
        max_ratio: 50,
        max_path_len: 256,
        max_central_dir_bytes: 1 << 16,
    };
    if let Ok(l) = list_zip(&mut Cursor::new(data), &lim) {
        check(&l, &lim);
    }
    if let Ok(l) = list_tar(Cursor::new(data), &lim) {
        check(&l, &lim);
    }
    if let Ok(l) = list_tar_gz(Cursor::new(data), &lim) {
        check(&l, &lim);
    }
});
